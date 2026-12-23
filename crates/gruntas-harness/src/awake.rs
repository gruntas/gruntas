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
//! **Asleep** (`watch`). Told the machine is about to sleep, the daemon
//! publishes a last announcement saying `asleep` before it lets the sleep
//! go on; told it woke, it publishes awake.
//!
//! - Linux: it holds a short `delay` inhibitor on sleep and follows
//!   logind's `PrepareForSleep` (`gdbus monitor` on the system bus, as the
//!   person), letting the delay go once it has spoken, and taking it again
//!   on wake. Where `gdbus` or `systemd-inhibit` is missing, nothing is
//!   said.
//! - macOS: it registers for the system's power messages
//!   (`IORegisterForSystemPower`, as the person, on a run loop of its own),
//!   and acknowledges a coming sleep (`IOAllowPowerChange`) only once it
//!   has spoken; macOS waits up to 30 s for that.
//!
//! Elsewhere, or where neither can be had, a sleeping machine is found
//! gone after a minute, as before.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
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
        "linux" => Some(v(&[
            "systemd-inhibit",
            "--what=idle",
            "--mode=block",
            &format!("--who={WHO}"),
            "--why=Running a task from another of your machines",
            "tail",
            &format!("--pid={pid}"),
            "-f",
            "/dev/null",
        ])),
        "macos" => Some(v(&["caffeinate", "-i", "-w", &pid.to_string()])),
        _ => None,
    }
}

/// The command that holds Linux's `delay` inhibitor on sleep, ending with
/// process `pid`: the time logind gives to announce the sleep first.
pub fn delay(pid: u32) -> Vec<String> {
    [
        "systemd-inhibit",
        "--what=sleep",
        "--mode=delay",
        &format!("--who={WHO}"),
        "--why=Telling your other machines this one sleeps",
        "tail",
        &format!("--pid={pid}"),
        "-f",
        "/dev/null",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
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
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    guard(&mut cmd, false);
    cmd.spawn().ok().map(Process)
}

/// Nothing past stdio reaches `cmd`'s process: a descriptor this process
/// holds without `O_CLOEXEC` (the gate's `flock` on its lock file, which a
/// test binary inherits) would otherwise be held for as long as the child
/// lives. With `with_parent`, the child is also killed when the thread that
/// spawns it ends, so it never outlives this process however it ends
/// (Linux's `PR_SET_PDEATHSIG`); only for a child whose spawning thread
/// lives as long as it does.
fn guard(cmd: &mut Command, with_parent: bool) {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: prctl, getppid, raise and `cloexec_past_stdio` are
        // async-signal-safe and touch no memory of the parent's; they run in
        // the child between fork and exec.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(cmd, move || {
                if with_parent {
                    if libc::prctl(
                        libc::PR_SET_PDEATHSIG,
                        libc::SIGKILL as libc::c_ulong,
                        0,
                        0,
                        0,
                    ) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    // The parent may have gone before the signal was asked for.
                    if libc::getppid() != parent {
                        libc::raise(libc::SIGKILL);
                    }
                }
                crate::sandbox::cloexec_past_stdio();
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (cmd, with_parent);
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
        Arc::new(Awake {
            start,
            held: Mutex::default(),
        })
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
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .is_some()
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

/// What one of macOS's system power messages asks of the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMessage {
    /// May the machine sleep (idle sleep asking)? Yes: a delegated child's
    /// own inhibitor is what says no.
    Allow,
    /// It will sleep: say asleep, then let it.
    AsleepThenAllow,
    /// It woke: say awake.
    Awake,
    /// Nothing to say or answer.
    Ignore,
}

/// IOKit's `kIOMessageCanSystemSleep`, `kIOMessageSystemWillSleep` and
/// `kIOMessageSystemHasPoweredOn` (`iokit_common_msg`: `0xE0000000 | n`).
pub const CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
pub const SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
pub const SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

/// What `message`, a system power message, asks.
pub fn power_message(message: u32) -> PowerMessage {
    match message {
        CAN_SYSTEM_SLEEP => PowerMessage::Allow,
        SYSTEM_WILL_SLEEP => PowerMessage::AsleepThenAllow,
        SYSTEM_HAS_POWERED_ON => PowerMessage::Awake,
        _ => PowerMessage::Ignore,
    }
}

impl Sleep {
    /// One of macOS's system power messages: a coming sleep is said, and
    /// only then let go on (`allow`); a wake is said.
    pub fn on_power(&self, message: u32, allow: impl FnOnce()) {
        match power_message(message) {
            PowerMessage::Allow => allow(),
            PowerMessage::AsleepThenAllow => {
                (self.say)(true);
                allow();
            }
            PowerMessage::Awake => (self.say)(false),
            PowerMessage::Ignore => {}
        }
    }
}

/// Follows the OS's word that the machine sleeps or woke, on a thread of
/// its own, until `stop` (see the module's docs): logind's on Linux, the
/// system power messages on macOS; nothing elsewhere.
pub fn watch(sleep: Sleep, stop: Arc<AtomicBool>) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::thread::Builder::new()
            .name("gruntas-sleep".into())
            .spawn(move || macos::follow(sleep, &stop));
    }
    #[cfg(not(target_os = "macos"))]
    linux(sleep, stop);
}

/// logind's `PrepareForSleep`, as `gdbus monitor` prints it.
#[cfg(not(target_os = "macos"))]
fn linux(sleep: Sleep, stop: Arc<AtomicBool>) {
    if std::env::consts::OS != "linux" {
        return;
    }
    follow_bus(
        &[
            "gdbus",
            "monitor",
            "--system",
            "--dest",
            "org.freedesktop.login1",
            "--object-path",
            "/org/freedesktop/login1",
        ],
        sleep,
        stop,
    );
}

/// The lines `bus` (a program and its arguments) prints, followed on a
/// thread of its own until `stop`. The bus is guarded (`guard`): it dies
/// with this process and holds none of its descriptors past stdio, so a
/// test or daemon that ends without stopping it leaves nothing behind.
#[cfg(not(target_os = "macos"))]
fn follow_bus(bus: &[&str], sleep: Sleep, stop: Arc<AtomicBool>) {
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::Ordering;
    let Some((program, args)) = bus.split_first() else {
        return;
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // This thread reads the bus until it ends, so the bus may die with it.
    guard(&mut cmd, true);
    let _ = std::thread::Builder::new()
        .name("gruntas-sleep".into())
        .spawn(move || {
            let mut delay = (sleep.delay)();
            let Ok(mut bus) = cmd.spawn() else { return };
            let Some(out) = bus.stdout.take() else { return };
            let bus = Arc::new(Mutex::new(Process(bus)));
            // The bus is read blocking: ended from beside it once told to stop.
            let (ender, stopping) = (bus.clone(), stop.clone());
            let _ = std::thread::Builder::new()
                .name("gruntas-sleep-stop".into())
                .spawn(move || {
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

/// The system power messages, through IOKit and CoreFoundation, linked as
/// the frameworks every Mac has.
#[cfg(target_os = "macos")]
mod macos {
    use super::Sleep;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    type IoConnect = u32;
    type IoObject = u32;
    type NotificationPort = *mut c_void;
    type Callback =
        extern "C" fn(refcon: *mut c_void, service: IoObject, message: u32, argument: *mut c_void);

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IORegisterForSystemPower(
            refcon: *mut c_void,
            port: *mut NotificationPort,
            callback: Callback,
            notifier: *mut IoObject,
        ) -> IoConnect;
        fn IODeregisterForSystemPower(notifier: *mut IoObject) -> i32;
        fn IONotificationPortGetRunLoopSource(port: NotificationPort) -> *mut c_void;
        fn IONotificationPortDestroy(port: NotificationPort);
        fn IOServiceClose(connect: IoConnect) -> i32;
        fn IOAllowPowerChange(kernel_port: IoConnect, notification: isize) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRunInMode(
            mode: *const c_void,
            seconds: f64,
            return_after_source_handled: u8,
        ) -> i32;
        static kCFRunLoopDefaultMode: *const c_void;
    }

    /// What the callback is handed: the root port to answer on, and what
    /// says asleep or awake.
    struct Ctx {
        root: AtomicU32,
        sleep: Sleep,
    }

    extern "C" fn callback(
        refcon: *mut c_void,
        _service: IoObject,
        message: u32,
        argument: *mut c_void,
    ) {
        // SAFETY: `refcon` is the `Ctx` `registered` keeps alive until it
        // has deregistered, after which no message comes.
        let ctx = unsafe { &*(refcon as *const Ctx) };
        let root = ctx.root.load(Ordering::SeqCst);
        ctx.sleep.on_power(message, || {
            // SAFETY: `root` is the port IORegisterForSystemPower gave,
            // still open; `argument` is the message's notification id.
            unsafe { IOAllowPowerChange(root, argument as isize) };
        });
    }

    /// Registered for the system power messages, the run loop turned until
    /// `stop`, then deregistered. Nothing when the registration is refused.
    pub(super) fn follow(sleep: Sleep, stop: &AtomicBool) {
        let ctx = Box::new(Ctx {
            root: AtomicU32::new(0),
            sleep,
        });
        let refcon = &*ctx as *const Ctx as *mut c_void;
        let (mut port, mut notifier): (NotificationPort, IoObject) = (std::ptr::null_mut(), 0);
        // SAFETY: the out-pointers are this frame's; `refcon` outlives the
        // registration (dropped after it is undone, below).
        let root = unsafe { IORegisterForSystemPower(refcon, &mut port, callback, &mut notifier) };
        if root == 0 || port.is_null() {
            return;
        }
        ctx.root.store(root, Ordering::SeqCst);
        // SAFETY: the port's source added to this thread's run loop, in the
        // mode it is then run in; the run loop and its mode are
        // CoreFoundation's own.
        unsafe {
            CFRunLoopAddSource(
                CFRunLoopGetCurrent(),
                IONotificationPortGetRunLoopSource(port),
                kCFRunLoopDefaultMode,
            )
        };
        while !stop.load(Ordering::SeqCst) {
            // SAFETY: runs this thread's run loop for at most a second.
            // kCFRunLoopRunFinished (1): no source left, so no message
            // comes; it waits rather than spin.
            if unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0, 0) } == 1 {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        // SAFETY: what the registration made, undone in reverse.
        unsafe {
            IODeregisterForSystemPower(&mut notifier);
            IOServiceClose(root);
            IONotificationPortDestroy(port);
        }
        drop(ctx);
    }

    /// FL10: this Mac registers for its power messages as the person, and
    /// lets the registration go when told to stop.
    #[cfg(test)]
    #[test]
    fn fl10_a_mac_registers_for_its_power_messages_and_lets_go() {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = said.clone();
        let sleep = Sleep {
            say: Box::new(move |a| s.lock().unwrap().push(a)),
            delay: Box::new(|| None),
        };
        let (st, began) = (stop.clone(), std::time::Instant::now());
        let t = std::thread::spawn(move || follow(sleep, &st));
        std::thread::sleep(std::time::Duration::from_millis(300));
        stop.store(true, Ordering::SeqCst);
        t.join().unwrap();
        assert!(
            began.elapsed() < std::time::Duration::from_secs(3),
            "let go within a turn of its run loop: {:?}",
            began.elapsed()
        );
        assert!(said.lock().unwrap().is_empty(), "nothing said while awake");
        // Registered: a port came back (the same call, checked alone).
        let mut port: NotificationPort = std::ptr::null_mut();
        let mut notifier: IoObject = 0;
        extern "C" fn nothing(_: *mut c_void, _: IoObject, _: u32, _: *mut c_void) {}
        // SAFETY: as in `follow`, undone at once.
        let root = unsafe {
            IORegisterForSystemPower(std::ptr::null_mut(), &mut port, nothing, &mut notifier)
        };
        assert!(
            root != 0 && !port.is_null(),
            "IORegisterForSystemPower refused"
        );
        unsafe {
            IODeregisterForSystemPower(&mut notifier);
            IOServiceClose(root);
            IONotificationPortDestroy(port);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// FL10: the inhibitor each OS holds, root-free, ending with the
    /// daemon: an idle one on Linux (never `sleep`), `caffeinate -i` on
    /// macOS, none on another.
    #[test]
    fn fl10_each_os_holds_its_idle_inhibitor_ending_with_the_daemon() {
        let linux = inhibitor("linux", 4242).unwrap();
        assert_eq!(
            &linux[..4],
            [
                "systemd-inhibit",
                "--what=idle",
                "--mode=block",
                "--who=gruntas"
            ]
        );
        assert_eq!(&linux[5..], ["tail", "--pid=4242", "-f", "/dev/null"]);
        assert_eq!(
            inhibitor("macos", 4242).unwrap(),
            ["caffeinate", "-i", "-w", "4242"]
        );
        assert_eq!(inhibitor("windows", 4242), None);
        assert_eq!(
            &delay(7)[..3],
            ["systemd-inhibit", "--what=sleep", "--mode=delay"]
        );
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
        assert_eq!(
            (live.load(Ordering::SeqCst), awake.held()),
            (1, true),
            "still a child running"
        );
        drop(second);
        assert_eq!(
            (live.load(Ordering::SeqCst), awake.held()),
            (0, false),
            "let go with the last"
        );
        let _again = awake.hold();
        assert_eq!(
            taken.load(Ordering::SeqCst),
            2,
            "taken again by the next child"
        );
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

    /// FL10: macOS's system power messages: idle sleep asking is let go on
    /// at once, a coming sleep is said asleep before it is let go on, a wake
    /// is said awake, and any other message asks nothing.
    #[test]
    fn fl10_a_macs_coming_sleep_is_said_before_it_is_allowed() {
        assert_eq!(
            (CAN_SYSTEM_SLEEP, SYSTEM_WILL_SLEEP, SYSTEM_HAS_POWERED_ON),
            (0xE000_0270, 0xE000_0280, 0xE000_0300)
        );
        let said: Arc<Mutex<Vec<String>>> = Arc::default();
        let s = said.clone();
        let sleep = Sleep {
            say: Box::new(move |asleep| s.lock().unwrap().push(format!("said asleep: {asleep}"))),
            delay: Box::new(|| None),
        };
        let allowed = |m: u32| {
            let a = said.clone();
            sleep.on_power(m, move || a.lock().unwrap().push(format!("allowed {m:#x}")));
        };
        for m in [
            CAN_SYSTEM_SLEEP,
            SYSTEM_WILL_SLEEP,
            0xE000_0320,
            SYSTEM_HAS_POWERED_ON,
        ] {
            allowed(m);
        }
        assert_eq!(
            said.lock().unwrap().as_slice(),
            [
                "allowed 0xe0000270",
                "said asleep: true",
                "allowed 0xe0000280",
                "said asleep: false"
            ]
        );
    }

    /// FL10: logind's PrepareForSleep as `gdbus monitor` prints it: asleep
    /// is said before the delay is let go, and awake once it is taken
    /// again.
    #[test]
    fn fl10_prepare_for_sleep_says_asleep_before_the_delay_goes() {
        assert_eq!(
            prepare_for_sleep(
                "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)"
            ),
            Some(true)
        );
        assert_eq!(
            prepare_for_sleep(
                "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)"
            ),
            Some(false)
        );
        assert_eq!(
            prepare_for_sleep(
                "/org/freedesktop/login1: org.freedesktop.login1.Manager.SessionNew ('3', objectpath '/x')"
            ),
            None
        );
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
        sleep.on(
            "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)",
            &mut delay,
        );
        sleep.on(
            "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)",
            &mut delay,
        );
        assert_eq!(
            said.lock().unwrap().as_slice(),
            [
                "delay taken",
                "said asleep: true",
                "delay let go",
                "delay taken",
                "said asleep: false"
            ]
        );
    }
    /// The logind watcher's bus (`gdbus monitor`) never outlives the process
    /// that started it, nor holds what that process held open: a test or
    /// daemon that ends without stopping it once left it re-parented to
    /// init, holding the gate's lock file. Run in a child of this test that
    /// opens a descriptor without close-on-exec, starts the watcher on a
    /// stand-in bus that records itself, and exits without stopping it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_sleep_watchers_bus_dies_with_its_process_and_holds_nothing_of_it() {
        const CHILD: &str = "GRUNTAS_AWAKE_BUS_CHILD";
        if let Ok(dir) = std::env::var(CHILD) {
            let dir = std::path::PathBuf::from(dir);
            let held = dir.join("held");
            std::fs::write(&held, "").unwrap();
            let c = std::ffi::CString::new(held.to_str().unwrap()).unwrap();
            // As `flock(1)` hands its lock to the gate: inherited by exec.
            // SAFETY: a NUL-terminated path this frame owns.
            let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY) };
            assert!(fd > 2);
            let script = format!(
                "readlink /proc/$$/fd/* > {d}/fds.tmp; mv {d}/fds.tmp {d}/fds; echo $$ > {d}/pid.tmp; mv {d}/pid.tmp {d}/pid; exec sleep 300",
                d = dir.display()
            );
            follow_bus(
                &["sh", "-c", &script],
                Sleep {
                    say: Box::new(|_| {}),
                    delay: Box::new(|| None),
                },
                Arc::default(),
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !dir.join("pid").exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            // Ends as a test binary does: the watcher never told to stop.
            std::process::exit(0);
        }
        let dir = std::env::temp_dir().join(format!(
            "gruntas-awake-bus-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let out = Command::new("/proc/self/exe")
            .args(["--exact", "awake::tests::the_sleep_watchers_bus_dies_with_its_process_and_holds_nothing_of_it", "--nocapture", "--test-threads=1"])
            .env(CHILD, &dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pid = std::fs::read_to_string(dir.join("pid"))
            .expect("the stand-in bus started")
            .trim()
            .to_string();
        let fds = std::fs::read_to_string(dir.join("fds")).unwrap();
        let held = fds.contains(dir.join("held").to_str().unwrap());
        // Gone, or a zombie its new parent has yet to reap: not running.
        let running = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|s| {
                    s.rsplit_once(')')
                        .map(|(_, r)| !r.trim_start().starts_with('Z'))
                })
                .unwrap_or(false)
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while running() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let alive = running();
        if alive {
            // SAFETY: a signal to the stand-in this test started.
            unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!alive, "the bus {pid} outlived the process that started it");
        assert!(!held, "the bus held its parent's descriptor: {fds}");
    }
}
