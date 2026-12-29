//! A step's command as it runs (OC13): started once, and outliving the
//! daemon that started it, since a deploy cut in the middle is worse than one
//! that ends unwatched. So nothing of it hangs on this process:
//!
//! - it runs in a session of its own, and on Linux in a user scope of its
//!   own, as a service that stops ends all that its control group holds;
//! - it writes to a file (`OUTPUT`), not to a pipe that would break under it;
//! - the shell around it writes how it ended (`END`);
//! - its processes hold the lock of `OUTPUT` by the descriptor they write to,
//!   so a daemon started since tells one that runs from one that was killed,
//!   whatever its process ids are now.
//!
//! **Never twice**: `OUTPUT` is made as it starts, and a run that has one is
//! not started again (`start`).
//!
//! It runs as the person, outside any sandbox, with their environment as the
//! daemon has it, in the commit's own checkout. It takes no build slot: the
//! person just approved it, and it would wait behind their agents' builds.

use crate::detached::{command_line, scoped, Scope};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The runs, in `check::DIR` in gruntas's home.
const RUNS: &str = "runs";
const OUTPUT: &str = "output";
const END: &str = "end";
const PID: &str = "pid";
/// How much of the output's end is read back.
const TAIL: u64 = 64 * 1024;
/// Past this much, what was written so far is let go.
const MOST: u64 = 256 << 20;

/// Runs `$1`, then says in `$2` how it ended, whole or not at all.
const AROUND: &str = r#"bash -c "$1"; code=$?; printf '%s' "$code" > "$2.new" && mv "$2.new" "$2"; exit "$code""#;

/// Whether a scope can be had here, tried with one that runs nothing: a step
/// is started once, so it can't be found out by the step itself.
fn can_scope() -> bool {
    let probe = || {
        let line = command_line(&["true".to_string()], &format!("gruntas-step-probe-{}", gruntas_store::new_id()), Scope::Plain);
        let null = std::process::Stdio::null;
        std::process::Command::new(&line[0]).args(&line[1..]).stdin(null()).stdout(null()).stderr(null()).status().is_ok_and(|s| s.success())
    };
    scoped(&crate::memcap::seen()) && probe()
}

/// How a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Running,
    /// Its exit code.
    Ended(i32),
    /// It was killed before it could say how it ended.
    Gone,
    /// It was never started.
    Never,
}

/// The run of one approval.
pub struct Run {
    dir: PathBuf,
}

impl Run {
    pub fn of(home: &Path, id: &str) -> Run {
        Run { dir: home.join(super::check::DIR).join(RUNS).join(id) }
    }

    /// `command` started in `at`. Refused when this run was started before.
    pub fn start(&self, command: &str, at: &Path) -> Result<(), String> {
        crate::log::private_dir(&self.dir).map_err(|e| e.to_string())?;
        let mut open = std::fs::OpenOptions::new();
        // Appended to, so what is let go of it (`trim`) leaves no hole.
        open.append(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let output = open.open(self.dir.join(OUTPUT)).map_err(|e| format!("its output can't be kept: {e}"))?;
        output.try_lock().map_err(|e| e.to_string())?;
        let too = output.try_clone().map_err(|e| e.to_string())?;
        let line = self.line(command, if can_scope() { Scope::Plain } else { Scope::None });
        let mut c = std::process::Command::new(&line[0]);
        c.args(&line[1..]).current_dir(at);
        c.stdin(std::process::Stdio::null()).stdout(output).stderr(too);
        #[cfg(unix)]
        // SAFETY: setsid and `cloexec_past_stdio` are async-signal-safe and
        // touch no memory of the parent's; they run in the child between
        // fork and exec, after its stdio is in place.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut c, || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                crate::sandbox::cloexec_past_stdio();
                Ok(())
            });
        }
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        let _ = std::fs::write(self.dir.join(PID), child.id().to_string());
        // Reaped when it is over; its end is read from the file.
        let _ = std::thread::Builder::new().name("ship-step".into()).spawn(move || child.wait());
        Ok(())
    }

    /// The command line that runs `command` and keeps how it ended.
    fn line(&self, command: &str, scope: Scope) -> Vec<String> {
        let id = self.dir.file_name().unwrap_or_default().to_string_lossy();
        let argv = ["bash", "-c", AROUND, "gruntas-step", command, &self.dir.join(END).display().to_string()].map(String::from);
        command_line(&argv, &format!("gruntas-step-{id}"), scope)
    }

    fn end(&self) -> Option<i32> {
        std::fs::read_to_string(self.dir.join(END)).ok()?.trim().parse().ok()
    }

    /// Whether a process of it still has its output open.
    fn held(&self) -> bool {
        std::fs::File::open(self.dir.join(OUTPUT)).is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    }

    pub fn look(&self) -> Look {
        if let Some(code) = self.end() {
            return Look::Ended(code);
        }
        match (self.dir.join(OUTPUT).exists(), self.held()) {
            (false, _) => Look::Never,
            (true, true) => Look::Running,
            // It may have ended between the two looks.
            (true, false) => self.end().map_or(Look::Gone, Look::Ended),
        }
    }

    /// What it wrote, less all but its end.
    pub fn output(&self) -> Vec<u8> {
        let read = || {
            let mut f = std::fs::File::open(self.dir.join(OUTPUT))?;
            let from = f.metadata()?.len().saturating_sub(TAIL);
            f.seek(SeekFrom::Start(from))?;
            let mut out = Vec::new();
            f.take(TAIL).read_to_end(&mut out).map(|_| out)
        };
        read().unwrap_or_else(|_: std::io::Error| Vec::new())
    }

    /// What it wrote let go, when that is too much for a disk to keep.
    pub fn trim(&self) {
        let at = self.dir.join(OUTPUT);
        if std::fs::metadata(&at).is_ok_and(|m| m.len() > MOST) {
            let _ = std::fs::OpenOptions::new().write(true).open(&at).and_then(|f| f.set_len(0));
        }
    }

    /// Whatever still runs of it stopped: only while a process has its
    /// output open, as its group's number is anyone's after.
    pub fn stop(&self) {
        let pid = std::fs::read_to_string(self.dir.join(PID)).ok().and_then(|p| p.trim().parse::<i32>().ok());
        if let Some(pid) = pid.filter(|p| *p > 1 && self.held()) {
            #[cfg(unix)]
            // SAFETY: a signal to a process group; it touches no memory.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
            #[cfg(not(unix))]
            let _ = pid;
        }
    }

    /// Nothing of it kept, once how it ended was said. What it left running,
    /// like a server it restarted, goes on, as from a terminal.
    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn until(run: &Run, is: impl Fn(Look) -> bool) -> Look {
        for _ in 0..500 {
            if is(run.look()) {
                return run.look();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("still {:?}", run.look())
    }

    /// OC13: a run says how it ended to whoever looks, one that was killed
    /// is told from one that runs, and none starts twice.
    #[test]
    fn oc13_a_run_is_followed_by_its_files_and_starts_once() {
        let home = std::env::temp_dir().join(format!("gruntas-oc13-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let run = Run::of(&home, "a");
        assert_eq!(run.look(), Look::Never);
        run.start("echo \"it's\" on; echo bad >&2; while [ ! -f go ]; do sleep 0.05; done; exit 3", &home).unwrap();
        // Another daemon's look: nothing but the files.
        assert_eq!(Run::of(&home, "a").look(), Look::Running);
        std::fs::write(home.join("go"), "").unwrap();
        assert_eq!(until(&Run::of(&home, "a"), |l| l != Look::Running), Look::Ended(3));
        assert_eq!(String::from_utf8(run.output()).unwrap(), "it's on\nbad\n");
        assert!(run.start("echo again", &home).is_err(), "never twice");
        run.clear();
        assert_eq!(run.look(), Look::Never);

        let line = run.line("make deploy", Scope::Plain).join(" ");
        assert!(line.starts_with("systemd-run --user --scope --quiet --unit=gruntas-step-a -- bash -c "), "outside the daemon's service: {line}");

        let killed = Run::of(&home, "b");
        killed.start("sleep 60", &home).unwrap();
        assert_eq!(killed.look(), Look::Running);
        killed.stop();
        assert_eq!(until(&killed, |l| l != Look::Running), Look::Gone);

        // What it leaves running still has its output open as it is let go.
        let left = Run::of(&home, "c");
        left.start("sleep 30 & echo $! > left", &home).unwrap();
        assert_eq!(until(&left, |l| l != Look::Running), Look::Ended(0));
        assert!(left.held());
        left.clear();
        std::thread::sleep(Duration::from_millis(300));
        let pid: i32 = std::fs::read_to_string(home.join("left")).unwrap().trim().parse().unwrap();
        // SAFETY: a signal to the process this test started; it touches no
        // memory.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0, "it was still running");
        let _ = std::fs::remove_dir_all(&home);
    }
}
