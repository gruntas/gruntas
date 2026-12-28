//! How much memory each kind of build and task really needs (FL16), learned
//! on this machine from its own runs, never synced: it is the machine's
//! own measurement.
//!
//! **A kind** is the repository's normalised origin and the command family
//! the heavy list matches (`github.com/acme/app cargo test`), or, for a
//! task another machine handed this one, the origin and `task`.
//!
//! **A run** is its peak memory, average cores, duration and exit status;
//! `sizes.json` in gruntas's home keeps the last `KEEP` of each kind, its
//! writers taking `flock` on `sizes.json.lock` as `usage.json`'s do, so
//! several gruntas processes writing at once lose none.
//!
//! **The learned size** (`learned`) is, of the last `LAST` qualifying runs'
//! peaks, the larger of the 95th percentile and the most, plus a quarter,
//! rounded up to `ROUND`, and `FLOOR` at least. Only passing runs and runs
//! stopped at their memory cap qualify; a run that failed within
//! `QUICK_FAIL` counts for nothing.
//!
//! **Running** (`Running`): a heavy command or a task under way here leaves
//! a record of its kind's size in `sizes.running/` while it runs, which the
//! announcement's bookable memory subtracts (FL17).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The file, in gruntas's home.
pub const FILE: &str = "sizes.json";
/// The runs kept of each kind.
pub const KEEP: usize = 50;
/// The qualifying runs a learned size is taken from.
pub const LAST: usize = 20;
/// No learned size is less.
pub const FLOOR: u64 = 1 << 30;
/// A learned size is rounded up to a multiple of this.
pub const ROUND: u64 = 512 << 20;
/// A run that failed within this counts for nothing.
pub const QUICK_FAIL: Duration = Duration::from_secs(10);
/// What a kind with no history is taken to need (FL17).
pub const UNKNOWN: u64 = 2 << 30;
/// Under this much free memory a machine takes no task, however little it
/// needs.
pub const LEAST_FREE: u64 = 2 << 30;
/// The family a task another machine handed this one is recorded as.
pub const TASK: &str = "task";

/// One run of a kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// The most memory its process tree held, in bytes.
    pub peak: u64,
    /// Its average cores: CPU time over wall time; 0 where not known.
    #[serde(default)]
    pub cores: f64,
    pub duration_ms: u64,
    /// Its exit code; -1 for a signal.
    pub status: i32,
    /// Stopped at its memory cap (FL15).
    #[serde(default)]
    pub capped: bool,
    /// When it ended, in ms since the epoch.
    pub at_ms: i64,
}

impl Run {
    /// Whether it says anything of what its kind needs (see the module's
    /// docs).
    pub fn qualifies(&self) -> bool {
        self.status == 0 || (self.capped && Duration::from_millis(self.duration_ms) >= QUICK_FAIL)
    }
}

/// Each kind's runs, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    pub kinds: BTreeMap<String, Vec<Run>>,
}

/// The kind of `command` run in the repository `origin`: its family as the
/// heavy list `list` matches it (`cargo test`); none for a command it does
/// not match.
pub fn command_kind(origin: &str, command: &str, list: &[String]) -> Option<String> {
    let family = list.iter().filter(|e| crate::builds::listed(command, std::slice::from_ref(e))).max_by_key(|e| e.split_whitespace().count())?;
    Some(format!("{origin} {family}"))
}

/// The kind of a task another machine handed this one, in `origin`.
pub fn task_kind(origin: &str) -> String {
    format!("{origin} {TASK}")
}

/// The learned size of a kind with `runs` (see the module's docs); none
/// with no qualifying run.
pub fn learned(runs: &[Run]) -> Option<u64> {
    let mut peaks: Vec<u64> = runs.iter().filter(|r| r.qualifies()).map(|r| r.peak).collect();
    peaks = peaks.split_off(peaks.len().saturating_sub(LAST));
    if peaks.is_empty() {
        return None;
    }
    peaks.sort_unstable();
    // The nearest rank.
    let p95 = peaks[(peaks.len() * 95).div_ceil(100).saturating_sub(1)];
    let most = *peaks.last()?;
    let with_margin = p95.max(most).saturating_add(p95.max(most) / 4);
    Some(with_margin.div_ceil(ROUND).saturating_mul(ROUND).max(FLOOR))
}

/// The history in `home`; empty where there is none or it does not read.
pub fn read(home: &Path) -> History {
    std::fs::read(home.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Each kind's learned size, from the history in `home`.
pub fn sizes(home: &Path) -> BTreeMap<String, u64> {
    read(home).kinds.iter().filter_map(|(k, runs)| learned(runs).map(|s| (k.clone(), s))).collect()
}

/// The learned size of `kind` in `home`'s history.
pub fn size(home: &Path, kind: &str) -> Option<u64> {
    read(home).kinds.get(kind).and_then(|runs| learned(runs))
}

/// `run` added to `kind`'s history in `home`, its oldest past `KEEP` let
/// go, under the file's lock.
pub fn record(home: &Path, kind: &str, run: Run) -> Result<(), String> {
    let _lock = crate::usage::lock(&home.join(format!("{FILE}.lock")))?;
    let mut h = read(home);
    let runs = h.kinds.entry(kind.to_string()).or_default();
    runs.push(run);
    let over = runs.len().saturating_sub(KEEP);
    runs.drain(..over);
    let raw = serde_json::to_vec(&h).map_err(|e| e.to_string())?;
    crate::usage::replace(&home.join(FILE), &raw).map_err(|e| format!("write {}: {e}", home.join(FILE).display()))
}

/// The directory a running heavy command or task leaves its size in.
fn running_dir(home: &Path) -> PathBuf {
    home.join("sizes.running")
}

/// A heavy command or task under way here, its kind's size counted against
/// the machine's bookable memory until dropped (FL17).
pub struct Running(Option<PathBuf>);

impl Running {
    /// `bytes` booked here for as long as the guard lives; nothing where it
    /// cannot be written.
    pub fn book(home: &Path, bytes: u64) -> Running {
        let dir = running_dir(home);
        let path = dir.join(format!("{}-{}", std::process::id(), gruntas_store::new_id()));
        let ok = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, bytes.to_string())).is_ok();
        Running(ok.then_some(path))
    }
}

/// A task of `size` admitted to this machine's `memory` (OC07): booked for
/// as long as the guard lives, or why it has no room
/// (`builds::Memory::no_room`). One at a time across every gruntas here, so
/// of tasks that come together each sees what the ones before it booked.
#[cfg(unix)]
pub fn admit(home: &Path, size: u64, memory: &dyn Fn() -> crate::builds::Memory) -> Result<Running, String> {
    // Without the lock it is still weighed: only the race is not closed.
    let _one = crate::usage::lock(&home.join("sizes.admit.lock")).ok();
    match memory().no_room(booked(home, &crate::daemon::registry::alive), size) {
        Some(why) => Err(why),
        None => Ok(Running::book(home, size)),
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The sizes booked by what runs here now: each record whose process still
/// runs, as `alive` says of its pid; the others are swept.
pub fn booked(home: &Path, alive: &dyn Fn(u32) -> bool) -> u64 {
    let Ok(entries) = std::fs::read_dir(running_dir(home)) else { return 0 };
    let mut total = 0u64;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let pid = name.split_once('-').and_then(|(p, _)| p.parse::<u32>().ok());
        match pid {
            Some(pid) if alive(pid) => total = total.saturating_add(std::fs::read_to_string(e.path()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)),
            _ => {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    total
}

/// The memory of the process tree `pid` leads now, and its CPU time so far
/// where it is known: the scope's own (`memory.peak`, `cpu.stat`) when it
/// runs in a capped one (FL15), else the resident memory of its session's
/// processes; on macOS, of its process group's, as `ps` reports them.
/// None elsewhere.
pub fn sample(pid: u32) -> Option<(u64, Option<Duration>)> {
    #[cfg(target_os = "linux")]
    {
        let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?.trim().to_string();
        if path.contains("gruntas-setup-") {
            let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
            let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok();
            let peak = read("memory.peak").or_else(|| read("memory.current")).and_then(|s| s.trim().parse().ok())?;
            let cpu = read("cpu.stat").and_then(|s| s.lines().find_map(|l| l.strip_prefix("usage_usec ")?.trim().parse::<u64>().ok())).map(Duration::from_micros);
            return Some((peak, cpu));
        }
        // SAFETY: sysconf touches no memory.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
        let mut rss = 0u64;
        for e in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(stat) = e.file_name().to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())).and_then(|n| std::fs::read_to_string(format!("/proc/{n}/stat")).ok()) else { continue };
            // After the command's name, which may hold spaces: state, ppid,
            // pgrp, session …, rss is the 22nd field from there.
            let Some((_, rest)) = stat.rsplit_once(')') else { continue };
            let f: Vec<&str> = rest.split_whitespace().collect();
            if f.get(3).and_then(|s| s.parse::<u32>().ok()) == Some(pid) {
                rss = rss.saturating_add(f.get(21).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0).saturating_mul(page));
            }
        }
        Some((rss, None))
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("ps").args(["-A", "-o", "pgid=", "-o", "rss="]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        Some((rss_of_group(&String::from_utf8_lossy(&out.stdout), pid), None))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// The resident memory of process group `pgid`, in bytes, from `ps -o
/// pgid= -o rss=`'s lines (kilobytes).
pub fn rss_of_group(ps: &str, pgid: u32) -> u64 {
    ps.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?.parse::<u32>().ok()?, w.next()?.parse::<u64>().ok()?))
        })
        .filter(|(g, _)| *g == pgid)
        .map(|(_, kb)| kb.saturating_mul(1024))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1 << 30;
    const M: u64 = 1 << 20;

    /// OC07: five tasks that come together to a machine with room for two
    /// are admitted twice, each booking what the next is weighed against; a
    /// machine under memory pressure admits none, whatever it has free; and
    /// one that ends lets its room go.
    #[cfg(unix)]
    #[test]
    fn oc07_tasks_are_admitted_only_while_their_size_fits() {
        let home = std::env::temp_dir().join(format!("gruntas-admit-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let free = || crate::builds::Memory { available: Some(10 * G), total: Some(16 * G), pressure: Some(0.0) };
        let mut held: Vec<Running> = Vec::new();
        let mut refused = Vec::new();
        for _ in 0..5 {
            match admit(&home, 4 * G, &free) {
                Ok(r) => held.push(r),
                Err(why) => refused.push(why),
            }
        }
        assert_eq!((held.len(), refused.len()), (2, 3));
        assert_eq!(refused[0], "it has 2.0 GiB of memory to give, and the task needs 4.0 GiB");
        held.pop();
        assert!(admit(&home, 4 * G, &free).is_ok());
        let pressed = || crate::builds::Memory { pressure: Some(35.0), ..free() };
        assert_eq!(admit(&home, 1, &pressed).err().unwrap(), "its memory is under pressure (35% stalled)");
        let low = || crate::builds::Memory { available: Some(G), ..free() };
        assert!(admit(&home, 1, &low).err().unwrap().contains("1.0 GiB of memory free"));
        // A machine that says nothing of its memory is not held to it.
        assert!(admit(&home, 4 * G, &crate::builds::Memory::default).is_ok());
        let _ = std::fs::remove_dir_all(&home);
    }

    fn run(peak: u64, status: i32, secs: u64) -> Run {
        Run { peak, cores: 0.0, duration_ms: secs * 1000, status, capped: false, at_ms: 0 }
    }

    /// FL16: the learned size, as the rule has it: the larger of the 95th
    /// percentile and the most of the last 20 qualifying peaks, plus a
    /// quarter, rounded up to 512 MB, 1 GB at least; a failure counts for
    /// nothing, a quick one or not, and a capped run counts unless quick.
    #[test]
    fn fl16_the_learned_size_follows_the_rule() {
        let table: &[(&str, Vec<Run>, Option<u64>)] = &[
            ("none", vec![], None),
            ("only failures", vec![run(8 * G, 1, 60), run(9 * G, 2, 5)], None),
            ("small is the floor", vec![run(100 * M, 0, 30)], Some(G)),
            ("a quarter more, up to 512M", vec![run(3 * G, 0, 30)], Some(4 * G)),
            ("rounded up", vec![run(2 * G + 100 * M, 0, 30)], Some(3 * G)),
            ("the most", vec![run(2 * G, 0, 30), run(6 * G, 0, 30), run(G, 0, 30)], Some(15 * G / 2)),
            ("a quick pass counts", vec![run(4 * G, 0, 2)], Some(5 * G)),
            ("a failure does not", vec![run(2 * G, 0, 30), run(20 * G, 1, 30)], Some(5 * G / 2)),
            ("a capped run does", vec![run(2 * G, 0, 30), Run { capped: true, status: -1, ..run(8 * G, -1, 30) }], Some(10 * G)),
            ("a quick capped one does not", vec![run(2 * G, 0, 30), Run { capped: true, status: -1, ..run(8 * G, -1, 3) }], Some(5 * G / 2)),
        ];
        for (what, runs, want) in table {
            assert_eq!(learned(runs), *want, "{what}");
        }
        // Only the last 20 count: an old outlier ages out.
        let mut runs = vec![run(30 * G, 0, 30)];
        runs.extend((0..20).map(|_| run(2 * G, 0, 30)));
        assert_eq!(learned(&runs), Some(5 * G / 2));
    }

    /// FL16: a command's kind is its repository and the heavy list's
    /// family; one the list does not match has none.
    #[test]
    fn fl16_a_kind_is_the_origin_and_the_family() {
        let list = crate::builds::BuildsConfig::default().heavy_list();
        assert_eq!(command_kind("github.com/acme/app", "RUSTFLAGS=-D cargo test --workspace", &list).as_deref(), Some("github.com/acme/app cargo test"));
        assert_eq!(command_kind("github.com/acme/app", "npm run build", &list).as_deref(), Some("github.com/acme/app npm run build"));
        assert_eq!(command_kind("github.com/acme/app", "ls -la", &list), None);
        assert_eq!(task_kind("github.com/acme/app"), "github.com/acme/app task");
    }

    /// FL16: writers at once lose no run; at most `KEEP` of a kind are
    /// kept, the newest; and the file is gruntas's home's alone.
    #[test]
    fn fl16_concurrent_writers_lose_no_run() {
        let home = std::env::temp_dir().join(format!("gruntas-fl16-{}", gruntas_store::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let home = home.clone();
                std::thread::spawn(move || {
                    for i in 0..5 {
                        record(&home, "k", run((t * 10 + i) as u64, 0, 30)).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(read(&home).kinds["k"].len(), 40);
        for i in 0..20 {
            record(&home, "k", run(1000 + i, 0, 30)).unwrap();
        }
        let runs = &read(&home).kinds["k"];
        assert_eq!((runs.len(), runs.last().unwrap().peak), (KEEP, 1019));
        assert_eq!(size(&home, "k"), Some(G));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// FL16: a process group's resident memory from `ps`, as macOS reads
    /// it.
    #[test]
    fn fl16_a_process_groups_memory_from_ps() {
        assert_eq!(rss_of_group("  41  1024\n  41 2048\n  7 999999\n garbage\n", 41), 3 << 20);
        assert_eq!(rss_of_group("", 41), 0);
    }

    /// FL17: what runs here books its size until it ends; a record whose
    /// process is gone is swept.
    #[test]
    fn fl17_what_runs_books_its_size_until_it_ends() {
        let home = std::env::temp_dir().join(format!("gruntas-fl17-{}", gruntas_store::new_id()));
        let mine = std::process::id();
        let alive = move |p: u32| p == mine;
        let a = Running::book(&home, 3 * G);
        let b = Running::book(&home, G);
        std::fs::write(home.join("sizes.running/1-gone"), (5 * G).to_string()).unwrap();
        assert_eq!(booked(&home, &alive), 4 * G);
        assert!(!home.join("sizes.running/1-gone").exists(), "swept");
        drop(a);
        assert_eq!(booked(&home, &alive), G);
        drop(b);
        assert_eq!(booked(&home, &alive), 0);
        let _ = std::fs::remove_dir_all(&home);
    }
}
