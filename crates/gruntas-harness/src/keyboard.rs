//! Leaving room for the person at the keyboard (FL14). Taking work from
//! other machines is on by default, and stays on only if the machine never
//! stutters under the person using it. So, never a setting to find: a
//! machine is **attended** while a person has used it in the last
//! `ATTENDED_FOR` — by the OS's input-idle time (`idle`), or a session
//! with a person attending that moved lately (`sessions_attended`). While
//! it is:
//!
//! - the heavy commands gruntas runs start at the lowest CPU and IO
//!   priority (`lowest`): nice 19 and the idle IO class on Linux, the
//!   background policy on macOS (`taskpolicy -b`), below-normal on
//!   Windows;
//! - its announcement offers less (`reserve`): 2 cores and 4 GiB fewer (1
//!   core on a machine with 4 or fewer), so placement finds it busy sooner,
//!   and says `attended`, which ranks it after an unattended machine.
//!
//! Every reading is quick and never fails: one it cannot make counts as
//! not attended.

use std::path::Path;
use std::time::Duration;

/// How recently a person must have used the machine for it to be attended.
pub const ATTENDED_FOR: Duration = Duration::from_secs(5 * 60);

/// The memory held back for the person while the machine is attended.
pub const RESERVE_MEMORY: u64 = 4 << 30;

/// The cores and memory held back for the person on a machine of `cores`:
/// 2 cores, 1 on a machine with 4 or fewer, and `RESERVE_MEMORY`.
pub fn reserve(cores: u32) -> (u32, u64) {
    (if cores <= 4 { 1 } else { 2 }, RESERVE_MEMORY)
}

/// `capacity` as an attended machine offers it: less the reserve, the
/// cores never below one.
pub fn reserved(
    mut capacity: gruntas_client::presence::Capacity,
) -> gruntas_client::presence::Capacity {
    let (cores, memory) = reserve(capacity.cores);
    capacity.cores = capacity.cores.saturating_sub(cores).max(1);
    capacity.free_memory = capacity.free_memory.saturating_sub(memory);
    capacity
}

/// How long since the person last used the machine, from `loginctl
/// show-user`'s `IdleHint` and `IdleSinceHint` (microseconds since the
/// epoch) at `now_us`: none where nothing on the machine keeps them (an
/// `IdleSinceHint` of 0), which is unknown, not active.
pub fn idle_from_loginctl(text: &str, now_us: u64) -> Option<Duration> {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
    };
    let since: u64 = value("IdleSinceHint")?
        .trim()
        .parse()
        .ok()
        .filter(|s| *s > 0)?;
    match value("IdleHint")?.trim() {
        "yes" => Some(Duration::from_micros(now_us.saturating_sub(since))),
        "no" => Some(Duration::ZERO),
        _ => None,
    }
}

/// How long since the last input, from `ioreg -c IOHIDSystem`'s
/// `HIDIdleTime` (nanoseconds), on macOS.
pub fn idle_from_ioreg(text: &str) -> Option<Duration> {
    let line = text.lines().find(|l| l.contains("\"HIDIdleTime\""))?;
    let ns: u64 = line.rsplit('=').next()?.trim().parse().ok()?;
    Some(Duration::from_nanos(ns))
}

/// How long since the last input on Windows, from `GetTickCount` now and
/// `GetLastInputInfo`'s tick, both wrapping at 2^32 ms.
pub fn idle_from_ticks(now: u32, last_input: u32) -> Duration {
    Duration::from_millis(u64::from(now.wrapping_sub(last_input)))
}

/// How long since the person last used this machine, as its OS says; none
/// where it cannot say.
pub fn idle() -> Option<Duration> {
    idle_here()
}

#[cfg(target_os = "linux")]
fn idle_here() -> Option<Duration> {
    // SAFETY: getuid cannot fail and touches no memory.
    let uid = unsafe { libc::getuid() };
    let out = quick(&[
        "loginctl",
        "show-user",
        &uid.to_string(),
        "-p",
        "IdleHint",
        "-p",
        "IdleSinceHint",
    ])?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_micros() as u64;
    idle_from_loginctl(&out, now)
}

#[cfg(target_os = "macos")]
fn idle_here() -> Option<Duration> {
    idle_from_ioreg(&quick(&["ioreg", "-c", "IOHIDSystem", "-d", "4"])?)
}

#[cfg(windows)]
fn idle_here() -> Option<Duration> {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(plii: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }
    let mut info = LastInputInfo {
        size: std::mem::size_of::<LastInputInfo>() as u32,
        time: 0,
    };
    // SAFETY: `info` is a LASTINPUTINFO with its size set, as the call asks;
    // GetTickCount takes nothing.
    let (ok, now) = unsafe { (GetLastInputInfo(&mut info), GetTickCount()) };
    (ok != 0).then(|| idle_from_ticks(now, info.time))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn idle_here() -> Option<Duration> {
    None
}

/// `argv`'s output when it runs and exits 0 within a second; none else.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn quick(argv: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let (program, args) = argv.split_first()?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let began = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => {
                let mut out = String::new();
                child
                    .stdout
                    .take()?
                    .take(1 << 20)
                    .read_to_string(&mut out)
                    .ok()?;
                return Some(out);
            }
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if began.elapsed() >= Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Whether a session with a person attending moved in the last
/// `ATTENDED_FOR`: one the daemon in `daemon` has registered, not marked
/// unattended, whose transcript was written that recently.
#[cfg(unix)]
pub fn sessions_attended(daemon: &Path) -> bool {
    let registry = crate::daemon::registry::Registry::read(daemon);
    registry
        .sessions()
        .filter(|r| r.attendance != Some(crate::protocol::Attendance::Unattended))
        .filter_map(|r| r.transcript_path.as_deref())
        .filter_map(|t| std::fs::metadata(t).and_then(|m| m.modified()).ok())
        .any(|at| at.elapsed().is_ok_and(|d| d < ATTENDED_FOR))
}

/// No daemon keeps sessions off Unix.
#[cfg(not(unix))]
pub fn sessions_attended(_daemon: &Path) -> bool {
    false
}

/// Whether a person used this machine in the last `ATTENDED_FOR`: its
/// input-idle time `idle`, where known, or an attended session in the
/// daemon's directory `daemon` that moved lately.
pub fn attended_by(idle: Option<Duration>, daemon: Option<&Path>) -> bool {
    idle.is_some_and(|d| d < ATTENDED_FOR) || daemon.is_some_and(sessions_attended)
}

/// Whether a person uses this machine now (`attended_by` over the OS's
/// reading).
pub fn attended(daemon: Option<&Path>) -> bool {
    attended_by(idle(), daemon)
}

/// `attended`, the sessions those of this user's daemon. A debug build's
/// tests pin it with `GRUNTAS_TEST_ATTENDED=yes|no`, as `GRUNTAS_TEST_POWER`
/// pins the power; a release build reads the machine alone.
pub fn attended_now() -> bool {
    if cfg!(debug_assertions) {
        match std::env::var("GRUNTAS_TEST_ATTENDED").as_deref() {
            Ok("yes") => return true,
            Ok("no") => return false,
            _ => {}
        }
    }
    #[cfg(unix)]
    let daemon = crate::daemon::dir(&gruntas_api::home::process_env).ok();
    #[cfg(not(unix))]
    let daemon: Option<std::path::PathBuf> = None;
    attended(daemon.as_deref())
}

/// Whether a backend started for a turn yields to the person (FL14): a
/// task another machine handed this one, with a person at the keyboard now.
/// Read as the process starts: a niceness raised can't be lowered again
/// without privileges, so one started unattended keeps its priority.
pub fn yields(delegated: bool) -> bool {
    delegated && attended_now()
}

/// `cmd` set to start at the lowest CPU and IO priority (see the module's
/// docs).
pub fn lowest(cmd: &mut std::process::Command) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    // SAFETY: setpriority and the ioprio syscall touch no memory of the
    // parent's and are async-signal-safe; they run in the child between
    // fork and exec, on the child itself.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(cmd, || {
            #[cfg(target_os = "linux")]
            {
                libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                // IOPRIO_WHO_PROCESS (1), the idle class (3) in the top bits.
                libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
            }
            #[cfg(target_os = "macos")]
            {
                libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG);
            }
            Ok(())
        });
    }
    #[cfg(windows)]
    {
        // BELOW_NORMAL_PRIORITY_CLASS.
        std::os::windows::process::CommandExt::creation_flags(cmd, 0x0000_4000);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FL14: the idle time as each OS reports it, read without fail: an
    /// unset hint, or output it does not know, is no reading.
    #[test]
    fn fl14_each_os_idle_reading_is_seam_tested() {
        let now = 1_790_000_000_000_000u64;
        assert_eq!(
            idle_from_loginctl("IdleHint=yes\nIdleSinceHint=1789999940000000\n", now),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            idle_from_loginctl("IdleHint=no\nIdleSinceHint=1789999000000000\n", now),
            Some(Duration::ZERO),
            "in use now"
        );
        assert_eq!(
            idle_from_loginctl("IdleHint=no\nIdleSinceHint=0\n", now),
            None,
            "nothing keeps the hint: unknown"
        );
        assert_eq!(idle_from_loginctl("garbage", now), None);
        let ioreg = "    | |   \"HIDIdleTime\" = 4123456789\n    | |   \"HIDIdleTimeX\" = 1\n";
        assert_eq!(
            idle_from_ioreg(ioreg),
            Some(Duration::from_nanos(4_123_456_789))
        );
        assert_eq!(idle_from_ioreg("no such key"), None);
        assert_eq!(idle_from_ticks(10_000, 4_000), Duration::from_secs(6));
        assert_eq!(
            idle_from_ticks(1_000, u32::MAX - 999),
            Duration::from_secs(2),
            "across the wrap"
        );
        // This machine's reading, whatever it is, is no error.
        let _ = idle();
    }

    /// FL14: attended by recent input, or by a session with a person
    /// attending that moved lately; not by old input, or none known.
    #[cfg(unix)]
    #[test]
    fn fl14_attended_by_recent_input_or_an_attended_session() {
        assert!(attended_by(Some(Duration::from_secs(30)), None));
        assert!(!attended_by(Some(Duration::from_secs(600)), None));
        assert!(!attended_by(None, None));
        let dir = std::env::temp_dir().join(format!("gruntas-fl14-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("t.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let reg = |attendance| crate::protocol::Registration {
            session_id: "s".into(),
            harness: crate::protocol::PluginHarness::Claude,
            harness_pid: None,
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: Some(transcript.display().to_string()),
            attendance,
        };
        let mut r = crate::daemon::registry::Registry::default();
        r.apply(&crate::protocol::Activity::Register(reg(Some(
            crate::protocol::Attendance::Unattended,
        ))));
        r.save(&dir).unwrap();
        assert!(
            !attended_by(None, Some(&dir)),
            "an unattended session is no person"
        );
        let mut r = crate::daemon::registry::Registry::default();
        r.apply(&crate::protocol::Activity::Register(reg(None)));
        r.save(&dir).unwrap();
        assert!(
            attended_by(None, Some(&dir)),
            "an attended session that moved now"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// FL14: the reserve, and an attended machine's capacity less it.
    #[cfg(unix)]
    #[test]
    fn fl14_an_attended_machine_offers_less_and_reads_busy_sooner() {
        assert_eq!(
            (reserve(4), reserve(8)),
            ((1, RESERVE_MEMORY), (2, RESERVE_MEMORY))
        );
        let c = gruntas_client::presence::Capacity {
            cores: 8,
            load_1m: 6.5,
            free_memory: 6 << 30,
            memory_pressure: None,
            build_slots: Default::default(),
            agent_slots: Default::default(),
        };
        assert_eq!(
            crate::sync::placement::busy(&c),
            None,
            "unattended, it has room"
        );
        let r = reserved(c);
        assert_eq!((r.cores, r.free_memory), (6, 2 << 30));
        assert_eq!(
            crate::sync::placement::busy(&r).as_deref(),
            Some("load 6.5 on 6 cores"),
            "attended, it is busy"
        );
        assert_eq!(
            reserved(gruntas_client::presence::Capacity { cores: 1, ..c }).cores,
            1,
            "never below one"
        );
    }

    /// FL14: a command set to the lowest priority starts at nice 19; one
    /// not, at the parent's.
    #[cfg(target_os = "linux")]
    #[test]
    fn fl14_a_command_set_lowest_starts_at_nice_19() {
        let nice = |low: bool| {
            let mut cmd = std::process::Command::new("sh");
            cmd.args(["-c", "cut -d' ' -f19 /proc/self/stat"]);
            if low {
                lowest(&mut cmd);
            }
            String::from_utf8(cmd.output().unwrap().stdout)
                .unwrap()
                .trim()
                .to_string()
        };
        assert_eq!(nice(true), "19");
        assert_ne!(nice(false), "19");
    }
}
