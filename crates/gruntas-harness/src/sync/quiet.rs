//! Whether a started session's running turn has hung: nothing said by it
//! for `start_engine::QUIET`, waiting on nobody, and none of its commands
//! running on.
//!
//! **What it says** is every frame of its turn (`Watch::heard`): text, a
//! call, a result, its subagents' states. **Waiting on the person**, a
//! question or a permission open, is never hung, however long.
//!
//! **A long command** says nothing until it ends, so its processes are
//! looked at: those started since the turn's first tool call (its harness
//! and MCP servers were up before that), in the session's worktree or under
//! a process that is. Any processor time used, any output written (Linux
//! counts it; elsewhere writing it is processor time) and any process come
//! or gone since the last look is the command running on. So a command that
//! only waits (a prompt nobody sees, a lock, a dead connection) is quiet,
//! and one that ticks over, as a server run in the foreground may, is not.

use crate::protocol::{ItemKind, LiveEvent, StreamLine};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

/// Each of a turn's commands' processes, by its pid: the processor time it
/// has used and the bytes it has written.
type Commands = BTreeMap<u32, (u64, u64)>;

/// One running turn, watched.
pub(super) struct Watch {
    worktree: PathBuf,
    /// How long it may be quiet.
    most: Duration,
    /// When it last said something, or its commands last ran on.
    last: Instant,
    /// Its requests waiting on the person.
    asking: HashSet<String>,
    /// Its first tool call: its commands started since.
    since: Option<SystemTime>,
    /// Its commands as last looked at, since it last said something.
    seen: Option<Commands>,
    look: fn(&Path, SystemTime) -> Commands,
}

impl Watch {
    pub fn new(worktree: &Path, most: Duration) -> Watch {
        Watch { worktree: worktree.canonicalize().unwrap_or_else(|_| worktree.to_path_buf()), most, last: Instant::now(), asking: HashSet::new(), since: None, seen: None, look: commands }
    }

    /// The turn said `line`.
    pub fn heard(&mut self, line: &StreamLine) {
        (self.last, self.seen) = (Instant::now(), None);
        match line {
            StreamLine::Live(LiveEvent::ApprovalRequested(r)) => drop(self.asking.insert(r.request_id.clone())),
            StreamLine::Live(LiveEvent::ApprovalResolved { request_id, .. }) => drop(self.asking.remove(request_id)),
            StreamLine::Live(LiveEvent::ItemStarted { item: ItemKind::ToolCall { .. }, .. }) => drop(self.since.get_or_insert_with(SystemTime::now)),
            _ => {}
        }
    }

    /// Whether it has hung, as it stands now.
    pub fn hung(&mut self) -> bool {
        if !self.asking.is_empty() {
            self.last = Instant::now();
            return false;
        }
        let now = self.since.map(|t| (self.look)(&self.worktree, t)).unwrap_or_default();
        if self.seen.as_ref().is_some_and(|before| *before != now) {
            self.last = Instant::now();
        }
        self.seen = Some(now);
        self.last.elapsed() >= self.most
    }
}

/// A process as the system gives it.
struct Process {
    parent: u32,
    started: SystemTime,
    cpu: u64,
    written: u64,
}

/// How much earlier than it was a process's start may read, at most. macOS
/// gives it in whole seconds; on Linux it is the sum of two times, each
/// in whole seconds ([`linux_start`]).
const EARLY: Duration = if cfg!(target_os = "linux") { LINUX_EARLY } else { Duration::from_secs(1) };
const LINUX_EARLY: Duration = Duration::from_secs(2);

/// A process's start on Linux: `boot`, the second the machine started in,
/// and `ticks` after it, `per_sec` a second.
#[cfg(any(target_os = "linux", test))]
fn linux_start(boot: u64, ticks: u64, per_sec: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(boot + ticks / per_sec)
}

/// The processes started since `since` that run in `worktree`, or under
/// one that does.
fn commands(worktree: &Path, since: SystemTime) -> Commands {
    let all = processes();
    let inside = |pid: u32| cwd(pid).is_some_and(|d| d.starts_with(worktree));
    let its = |pid: &u32| {
        let up = std::iter::successors(Some(*pid), |p| all.get(p).map(|x| x.parent).filter(|x| *x > 1));
        up.take(64).any(inside)
    };
    all.iter().filter(|(pid, p)| p.started + EARLY >= since && its(pid)).map(|(pid, p)| (*pid, (p.cpu, p.written))).collect()
}

#[cfg(target_os = "linux")]
fn processes() -> BTreeMap<u32, Process> {
    let boot: u64 = std::fs::read_to_string("/proc/stat").ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())).unwrap_or_default();
    // SAFETY: sysconf with a valid name only reads.
    let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100).max(1);
    let Ok(entries) = std::fs::read_dir("/proc") else { return BTreeMap::new() };
    let read = |e: std::fs::DirEntry| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        // After the name's `)`: the state, the parent, …; the 14th to the
        // 17th field are its time and its ended children's, the 22nd its
        // start.
        let f: Vec<u64> = stat.get(stat.rfind(')')? + 2..)?.split_whitespace().map(|x| x.parse().unwrap_or_default()).collect();
        let written = std::fs::read_to_string(e.path().join("io")).ok().and_then(|io| io.lines().find_map(|l| l.strip_prefix("wchar: ")?.trim().parse().ok())).unwrap_or_default();
        let started = linux_start(boot, *f.get(19)?, ticks);
        Some((pid, Process { parent: u32::try_from(*f.get(1)?).ok()?, started, cpu: f.get(11..15)?.iter().sum(), written }))
    };
    entries.flatten().filter_map(read).collect()
}

#[cfg(target_os = "linux")]
fn cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// What `proc_pidinfo` answers of `pid` for `flavor`; none for a process
/// gone, or another user's.
#[cfg(target_os = "macos")]
fn info<T>(pid: u32, flavor: libc::c_int) -> Option<T> {
    let len = i32::try_from(std::mem::size_of::<T>()).ok()?;
    // SAFETY: only used for the plain C structs `proc_pidinfo` fills, for
    // which zeroed is valid.
    let mut out: T = unsafe { std::mem::zeroed() };
    // SAFETY: `out` is valid for `len` bytes; the call writes at most that
    // many and returns how many.
    let got = unsafe { libc::proc_pidinfo(i32::try_from(pid).ok()?, flavor, 0, (&raw mut out).cast(), len) };
    (got == len).then_some(out)
}

#[cfg(target_os = "macos")]
fn processes() -> BTreeMap<u32, Process> {
    let mut pids = vec![0 as libc::c_int; 8192];
    let size = i32::try_from(pids.len() * std::mem::size_of::<libc::c_int>()).unwrap_or(i32::MAX);
    // SAFETY: the buffer is valid for `size` bytes; the call writes at most
    // that many and returns how many pids it wrote.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(n).unwrap_or(0).min(pids.len()));
    let read = |pid: libc::c_int| {
        let pid = u32::try_from(pid).ok().filter(|p| *p > 0)?;
        let b: libc::proc_bsdinfo = info(pid, libc::PROC_PIDTBSDINFO)?;
        let t: libc::proc_taskinfo = info(pid, libc::PROC_PIDTASKINFO)?;
        // Its own unit, only ever compared.
        Some((pid, Process { parent: b.pbi_ppid, started: SystemTime::UNIX_EPOCH + Duration::from_secs(b.pbi_start_tvsec), cpu: t.pti_total_user + t.pti_total_system, written: 0 }))
    };
    pids.into_iter().filter_map(read).collect()
}

#[cfg(target_os = "macos")]
fn cwd(pid: u32) -> Option<PathBuf> {
    let v: libc::proc_vnodepathinfo = info(pid, libc::PROC_PIDVNODEPATHINFO)?;
    let bytes: Vec<u8> = v.pvi_cdir.vip_path.iter().flatten().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    Some(PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())).filter(|p| !p.as_os_str().is_empty())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn processes() -> BTreeMap<u32, Process> {
    BTreeMap::new()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn cwd(_pid: u32) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{ApprovalDecision, ApprovalRequest};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn call() -> StreamLine {
        StreamLine::Live(LiveEvent::ItemStarted { session_id: "s".into(), turn_id: "t".into(), item_id: "i".into(), item: ItemKind::ToolCall { call_id: "c".into(), name: "Bash".into() } })
    }

    const MIN: Duration = Duration::from_secs(60);

    /// `n` looks a minute apart: whether any found it hung.
    async fn looks(w: &mut Watch, n: u32) -> bool {
        for _ in 0..n {
            tokio::time::advance(MIN).await;
            if w.hung() {
                return true;
            }
        }
        false
    }

    /// OC04: a turn that says nothing for 15 minutes has hung, and not
    /// before; anything it says starts the count again. One waiting on the
    /// person never has, and is counted from their answer.
    #[tokio::test(start_paused = true)]
    async fn oc04_a_turn_quiet_for_15_minutes_has_hung_unless_it_waits_on_the_person() {
        let mut w = Watch::new(Path::new("/nowhere"), super::super::start_engine::QUIET);
        assert!(!looks(&mut w, 14).await);
        w.heard(&StreamLine::Live(LiveEvent::Notice { session_id: "s".into(), turn_id: "t".into(), text: "x".into() }));
        assert!(!looks(&mut w, 14).await);
        assert!(looks(&mut w, 1).await);
        let ask = ApprovalRequest { session_id: "s".into(), turn_id: "t".into(), request_id: "r".into(), tool: "Bash".into(), input: serde_json::json!({}), summary: "x".into(), reason: String::new(), remember: Vec::new(), questions: Vec::new() };
        w.heard(&StreamLine::Live(LiveEvent::ApprovalRequested(ask)));
        assert!(!looks(&mut w, 600).await, "ten hours, waiting on the person");
        w.heard(&StreamLine::Live(LiveEvent::ApprovalResolved { session_id: "s".into(), turn_id: "t".into(), request_id: "r".into(), decision: ApprovalDecision::Allow }));
        assert!(!looks(&mut w, 14).await);
        assert!(looks(&mut w, 1).await);
    }

    /// OC04: a command that uses the processor or writes output is running
    /// on, for hours; one that stops doing either has hung 15 minutes on.
    #[tokio::test(start_paused = true)]
    async fn oc04_a_long_command_that_runs_on_has_not_hung() {
        static USED: AtomicU64 = AtomicU64::new(0);
        static STEP: AtomicU64 = AtomicU64::new(1);
        let mut w = Watch { look: |_, _| Commands::from([(7, (USED.fetch_add(STEP.load(Ordering::SeqCst), Ordering::SeqCst), 0))]), ..Watch::new(Path::new("/nowhere"), super::super::start_engine::QUIET) };
        w.heard(&call());
        assert!(!looks(&mut w, 300).await, "five hours at work");
        STEP.store(0, Ordering::SeqCst);
        assert!(!looks(&mut w, 14).await);
        assert!(looks(&mut w, 2).await, "it stopped");
    }

    /// OC04: a command that starts as the turn's first call is made is never
    /// read as from before it, wherever in their seconds Linux's boot and
    /// the call fall.
    #[test]
    fn oc04_a_command_started_with_the_call_is_its_on_linux() {
        for boot_ms in (1_000_000..1_001_000_u64).step_by(50) {
            for up_ms in (5_000..6_000_u64).step_by(50) {
                let call = SystemTime::UNIX_EPOCH + Duration::from_millis(boot_ms + up_ms);
                let read = linux_start(boot_ms / 1000, up_ms / 10, 100);
                assert!(read <= call && read + LINUX_EARLY >= call, "booted at {boot_ms} ms, called {up_ms} ms on");
            }
        }
    }

    /// OC04: a real command is found by its directory, or by the directory
    /// of what started it, and seen running on when it works or writes; one
    /// that only sleeps is seen as it was, and one started before the
    /// turn's first call is not its.
    #[test]
    fn oc04_a_commands_processes_are_found_and_seen_running_on() {
        let dir = std::env::temp_dir().join(format!("gruntas-quiet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let since = SystemTime::now();
        let run = |script: &str| std::process::Command::new("sh").args(["-c", script]).current_dir(&dir).stdout(std::process::Stdio::null()).spawn().unwrap();
        // Its directory changed, and its work done by a child of its shell.
        let (mut asleep, mut busy, mut writes) = (run("sleep 60; :"), run("(cd / && while :; do :; done); :"), run("while :; do echo x; sleep 0.2; done"));
        std::thread::sleep(Duration::from_millis(700));
        let of = |c: &std::process::Child| {
            let all = processes();
            let under = |pid: &u32| std::iter::successors(Some(*pid), |p| all.get(p).map(|x| x.parent).filter(|x| *x > 1)).any(|p| p == c.id());
            commands(&dir, since).into_iter().filter(|(pid, _)| under(pid)).collect::<Commands>()
        };
        let before = [of(&asleep), of(&busy), of(&writes)];
        std::thread::sleep(Duration::from_millis(700));
        let after = [of(&asleep), of(&busy), of(&writes)];
        let earlier = commands(&dir, since + Duration::from_secs(60));
        for c in [&mut asleep, &mut busy, &mut writes] {
            // Its children first: the shell alone would leave them running.
            let _ = std::process::Command::new("pkill").args(["-P", &c.id().to_string()]).status();
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(before[0].len() >= 2 && before[1].len() >= 2, "the shell and its child: {before:?}");
        assert_eq!(before[0], after[0], "asleep");
        assert_ne!(before[1], after[1], "at work");
        assert_ne!(before[2], after[2], "writing");
        assert!(earlier.is_empty(), "started before the call: {earlier:?}");
    }
}
