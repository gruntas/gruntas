//! Keeping this machine awake while it runs a task another machine handed
//! it, and saying so before it sleeps (FL10). A laptop that sleeps in the
//! middle of a delegated turn loses the turn and its tokens, and the
//! supervisor learns of it only after a minute of silence.
//!
//! **Awake** (`Awake::hold`). While a delegated child runs, the daemon holds
//! the OS's idle-sleep inhibitor, without root (`inhibitor`): on Linux a
//! systemd-logind `idle` inhibitor (`systemd-inhibit --what=idle`), never a
//! `sleep` one, so the person can still suspend on purpose; on macOS a
//! power assertion against idle sleep (`caffeinate -i`). The first hold
//! takes it and the last one's end lets it go. Each inhibitor ends with the
//! daemon's process, should the daemon go without letting it go. Windows
//! runs no delegated child (sync is the Unix build's), so it has none.
//!
//! **Asleep** (`watch`, Linux). The daemon holds a short `delay` inhibitor
//! on sleep and follows logind's `PrepareForSleep` (`gdbus monitor` on the
//! system bus, as the person). Told the machine is about to sleep, it
//! publishes a last announcement saying `asleep` and only then lets the
//! delay go; told it woke, it takes the delay again and publishes awake.
//! Where `gdbus` or `systemd-inhibit` is missing, nothing is said, and a
//! sleeping machine is found gone after a minute, as before.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// What `inhibitor` and `delay` say the inhibitor is for, as `systemd-inhibit
/// --list` shows it.
const WHO: &str = "gruntas";

/// The command that holds `os`'s idle-sleep inhibitor for as long as it
/// runs, ending with process `pid` (`linux`, `macos`); none for an OS
/// gruntas has none for.
pub fn inhibitor(os: &str, pid: u32) -> Option<Vec<String>> {
    let v = |args: &[&str]| args.iter().map(|s| s.to_string()).collect();
    match os {
        "linux" => Some(v(&["systemd-inhibit", "--what=idle", "--mode=block", &format!("--who={WHO}"), "--why=Running a task from another of your machines", "tail", &format!("--pid={pid}"), "-f", "/dev/null"])),
        "macos" => Some(v(&["caffeinate", "-i", "-w", &pid.to_string()])),
        _ => None,
    }
}

/// The command that holds Linux's `delay` inhibitor on sleep, ending with
/// process `pid`: the time logind gives to announce the sleep first.
pub fn delay(pid: u32) -> Vec<String> {
    ["systemd-inhibit", "--what=sleep", "--mode=delay", &format!("--who={WHO}"), "--why=Telling your other machines this one sleeps", "tail", &format!("--pid={pid}"), "-f", "/dev/null"].iter().map(|s| s.to_string()).collect()
}

/// A process holding an inhibitor, ended when dropped.
pub struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `argv` run with nothing in or out; none when it cannot start, which
/// never fails the daemon.
pub fn spawn(argv: &[String]) -> Option<Process> {
    let (program, args) = argv.split_first()?;
    Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok().map(Process)
}

/// Takes the inhibitor: what holds it until dropped, or none.
pub type Start = Box<dyn Fn() -> Option<Box<dyn Send>> + Send + Sync>;

/// The inhibitor, held while any `Hold` is.
pub struct Awake {
    start: Start,
    held: Mutex<(usize, Option<Box<dyn Send>>)>,
}

/// Keeps the machine awake until it is dropped.
pub struct Hold(Arc<Awake>);

impl Drop for Hold {
    fn drop(&mut self) {
        let mut held = self.0.held.lock().unwrap_or_else(|e| e.into_inner());
        held.0 = held.0.saturating_sub(1);
        if held.0 == 0 {
            held.1 = None;
        }
    }
}

impl Awake {
    /// An inhibitor taken by `start`: a test's seam.
    pub fn with(start: Start) -> Arc<Awake> {
        Arc::new(Awake { start, held: Mutex::default() })
    }

    /// This machine's: the OS inhibitor `inhibitor` names for it, ending
    /// with this process.
    pub fn system() -> Arc<Awake> {
        static SYSTEM: OnceLock<Arc<Awake>> = OnceLock::new();
        SYSTEM
            .get_or_init(|| {
                Awake::with(Box::new(|| {
                    let argv = inhibitor(std::env::consts::OS, std::process::id())?;
                    spawn(&argv).map(|p| Box::new(p) as Box<dyn Send>)
                }))
            })
            .clone()
    }

    /// Kept awake until the hold is dropped: the first hold takes the
    /// inhibitor, and one that could not be taken is tried again by the
    /// next.
    pub fn hold(self: &Arc<Self>) -> Hold {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.0 += 1;
        if held.1.is_none() {
            held.1 = (self.start)();
        }
        Hold(self.clone())
    }

    /// Whether the inhibitor is held now.
    pub fn held(&self) -> bool {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).1.is_some()
    }
}

/// What a line `gdbus monitor` prints says of logind's `PrepareForSleep`:
/// about to sleep (`true`), or awake again (`false`); none for any other.
pub fn prepare_for_sleep(line: &str) -> Option<bool> {
    let (_, args) = line.split_once("org.freedesktop.login1.Manager.PrepareForSleep")?;
    match args.trim() {
        "(true,)" => Some(true),
        "(false,)" => Some(false),
        _ => None,
    }
}

/// How long the last announcement before sleep may take: within logind's
/// default 5 s for a delay inhibitor.
pub const SAY_ASLEEP: Duration = Duration::from_secs(3);

/// What the sleep watcher needs: told the machine is about to sleep (`true`)
/// or awake (`false`), it says so, returning once it has or gave up; and the
/// delay inhibitor, held until dropped.
pub struct Sleep {
    pub say: Box<dyn Fn(bool) + Send + Sync>,
    pub delay: Box<dyn Fn() -> Option<Box<dyn Send>> + Send + Sync>,
}

impl Sleep {
    /// One line of the bus: the machine about to sleep is said asleep, the
    /// delay held until it was and then let go; awake, the delay is taken
    /// again and it is said awake.
    pub fn on(&self, line: &str, delay: &mut Option<Box<dyn Send>>) {
        match prepare_for_sleep(line) {
            Some(true) => {
                (self.say)(true);
                *delay = None;
            }
            Some(false) => {
                if delay.is_none() {
                    *delay = (self.delay)();
                }
                (self.say)(false);
            }
            None => {}
        }
    }
}

/// Follows logind's `PrepareForSleep` on a thread of its own, on Linux,
/// until `stop` (see the module's docs); nothing elsewhere, or where
/// `gdbus` cannot run.
pub fn watch(sleep: Sleep, stop: Arc<AtomicBool>) {
    if std::env::consts::OS != "linux" {
        return;
    }
    let _ = std::thread::Builder::new().name("gruntas-sleep".into()).spawn(move || {
        let mut delay = (sleep.delay)();
        let Ok(mut bus) = Command::new("gdbus").args(["monitor", "--system", "--dest", "org.freedesktop.login1", "--object-path", "/org/freedesktop/login1"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return };
        let Some(out) = bus.stdout.take() else { return };
        let bus = Arc::new(Mutex::new(Process(bus)));
        // The bus is read blocking: ended from beside it once told to stop.
        let (ender, stopping) = (bus.clone(), stop.clone());
        let _ = std::thread::Builder::new().name("gruntas-sleep-stop".into()).spawn(move || {
            while !stopping.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(1));
            }
            let mut p = ender.lock().unwrap_or_else(|e| e.into_inner());
            let _ = p.0.kill();
        });
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if stop.load(Ordering::SeqCst) {
                break;
            }
            sleep.on(&line, &mut delay);
        }
        drop(bus);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// FL10: the inhibitor each OS holds, root-free, ending with the
    /// daemon: an idle one on Linux (never `sleep`), `caffeinate -i` on
    /// macOS, none on another.
    #[test]
    fn fl10_each_os_holds_its_idle_inhibitor_ending_with_the_daemon() {
        let linux = inhibitor("linux", 4242).unwrap();
        assert_eq!(&linux[..4], ["systemd-inhibit", "--what=idle", "--mode=block", "--who=gruntas"]);
        assert_eq!(&linux[5..], ["tail", "--pid=4242", "-f", "/dev/null"]);
        assert_eq!(inhibitor("macos", 4242).unwrap(), ["caffeinate", "-i", "-w", "4242"]);
        assert_eq!(inhibitor("windows", 4242), None);
        assert_eq!(&delay(7)[..3], ["systemd-inhibit", "--what=sleep", "--mode=delay"]);
    }

    /// FL10: the inhibitor is held while any child runs, taken once by the
    /// first and let go with the last.
    #[test]
    fn fl10_the_inhibitor_is_held_while_any_child_runs() {
        struct Taken(Arc<AtomicUsize>);
        impl Drop for Taken {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let (live, taken) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (l, t) = (live.clone(), taken.clone());
        let awake = Awake::with(Box::new(move || {
            l.fetch_add(1, Ordering::SeqCst);
            t.fetch_add(1, Ordering::SeqCst);
            Some(Box::new(Taken(l.clone())) as Box<dyn Send>)
        }));
        assert!(!awake.held());
        let first = awake.hold();
        let second = awake.hold();
        assert!(awake.held());
        drop(first);
        assert_eq!((live.load(Ordering::SeqCst), awake.held()), (1, true), "still a child running");
        drop(second);
        assert_eq!((live.load(Ordering::SeqCst), awake.held()), (0, false), "let go with the last");
        let _again = awake.hold();
        assert_eq!(taken.load(Ordering::SeqCst), 2, "taken again by the next child");
    }

    /// FL10: an inhibitor that cannot start (no systemd-inhibit) is no
    /// error, and is tried again.
    #[test]
    fn fl10_an_inhibitor_that_cannot_start_is_no_error() {
        assert!(spawn(&["gruntas-no-such-inhibitor".to_string()]).is_none());
        let awake = Awake::with(Box::new(|| None));
        let _h = awake.hold();
        assert!(!awake.held());
    }

    /// FL10: logind's PrepareForSleep as `gdbus monitor` prints it: asleep
    /// is said before the delay is let go, and awake once it is taken
    /// again.
    #[test]
    fn fl10_prepare_for_sleep_says_asleep_before_the_delay_goes() {
        assert_eq!(prepare_for_sleep("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)"), Some(true));
        assert_eq!(prepare_for_sleep("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)"), Some(false));
        assert_eq!(prepare_for_sleep("/org/freedesktop/login1: org.freedesktop.login1.Manager.SessionNew ('3', objectpath '/x')"), None);
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        struct Delay(Arc<Mutex<Vec<String>>>);
        impl Drop for Delay {
            fn drop(&mut self) {
                self.0.lock().unwrap().push("delay let go".into());
            }
        }
        let (s, d) = (said.clone(), said.clone());
        let sleep = Sleep {
            say: Box::new(move |asleep| s.lock().unwrap().push(format!("said asleep: {asleep}"))),
            delay: Box::new(move || {
                d.lock().unwrap().push("delay taken".into());
                Some(Box::new(Delay(d.clone())) as Box<dyn Send>)
            }),
        };
        let mut delay = (sleep.delay)();
        sleep.on("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)", &mut delay);
        sleep.on("/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)", &mut delay);
        assert_eq!(said.lock().unwrap().as_slice(), ["delay taken", "said asleep: true", "delay let go", "delay taken", "said asleep: false"]);
    }
}
