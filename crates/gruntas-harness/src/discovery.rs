//! The Claude Code and Codex sessions already running when gruntas was
//! installed (W1 D5, R-BRD-6): found from this user's processes and the
//! transcripts they write, read-only, on this machine's board only.
//!
//! - `System`: this user's processes, from `/proc` on Linux and
//!   `proc_pidinfo` on macOS, with no privileges.
//! - `Claude` and `Codex`: their transcripts under each config home, a
//!   bounded head of each (`transcript_head`), no symlink followed out of a
//!   home, malformed lines passed over.
//! - `Matcher`: each process matched to the transcripts in its working
//!   directory written while it lived, in the last day, by start time: a
//!   transcript is the latest-started live process's that had started by
//!   its first entry. A process that resumed a session (`--resume`,
//!   `codex resume`) and has none that way takes the latest written there
//!   since it started. When a process still has more than one, each is a
//!   row.
//!
//! Nothing read is executed or expanded, and nothing found is published:
//! discovered sessions exist only in the board `gruntas status` prints.

use crate::board::{Discovery, Process, Processes, Transcript, TranscriptReader, discovered};
use gruntas_client::board::Session;
use std::path::{Path, PathBuf};

/// How far back a transcript may have been written to be matched: a day.
pub const RECENT: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);
/// How much earlier than its process a transcript's first entry may say it
/// started: two clocks read a moment apart.
const SLACK: jiff::SignedDuration = jiff::SignedDuration::from_secs(5);
/// The most transcripts looked at in one home.
const MOST_FILES: usize = 4096;

/// One harness's reader and the config homes it reads.
pub struct Source {
    pub reader: Box<dyn TranscriptReader>,
    pub homes: Vec<PathBuf>,
}

/// The discovery `gruntas status` runs: processes, matched to the
/// transcripts of each `Source`.
pub struct Matcher {
    pub processes: Box<dyn Processes>,
    pub sources: Vec<Source>,
    /// This machine's shown name, for the rows.
    pub machine_name: String,
}

impl Discovery for Matcher {
    fn discover(&self, registered: &[String], now: jiff::Timestamp) -> Vec<Session> {
        let procs = self.processes.list();
        let mut out: Vec<Session> = Vec::new();
        for source in &self.sources {
            let mine: Vec<&Process> = procs
                .iter()
                .filter(|p| {
                    source.reader.process_names().contains(&p.name.as_str()) && p.cwd.is_some()
                })
                .collect();
            if mine.is_empty() {
                continue;
            }
            let since = now - RECENT;
            let transcripts: Vec<Transcript> = source
                .homes
                .iter()
                .flat_map(|h| source.reader.recent(h, since))
                .filter_map(|p| source.reader.read(&p))
                .collect();
            for t in matched(&mine, transcripts) {
                if registered.contains(&t.session_id) || out.iter().any(|s| s.id == t.session_id) {
                    continue;
                }
                out.push(discovered(&t, source.reader.harness(), &self.machine_name));
            }
        }
        out
    }
}

/// The transcripts of `transcripts` that `procs` wrote, matched by start
/// time against each one's first entry: a transcript is the
/// latest-started live process's in its directory that had started by
/// then, and only when it was written since that process started. A
/// process that resumed a session (`Process::resumes`) and that none is
/// matched to that way takes the latest written in its directory since it
/// started that is no other's. Any other transcript is no one's: its
/// session is over, even if a new process started there since.
pub fn matched(procs: &[&Process], transcripts: Vec<Transcript>) -> Vec<Transcript> {
    let written = |t: &Transcript| t.modified.or(t.started);
    let mut taken: Vec<Option<u32>> = transcripts
        .iter()
        .map(|t| {
            let cwd = t.cwd.as_deref()?;
            let first = t.started.or(t.modified)?;
            let p = procs
                .iter()
                .filter(|p| p.cwd.as_deref() == Some(cwd) && p.started <= first + SLACK)
                .max_by_key(|p| p.started)?;
            written(t)
                .is_some_and(|w| w + SLACK >= p.started)
                .then_some(p.pid)
        })
        .collect();
    for p in procs {
        if !p.resumes() || taken.contains(&Some(p.pid)) {
            continue;
        }
        let latest = transcripts
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                taken[*i].is_none()
                    && t.cwd.as_deref() == p.cwd.as_deref()
                    && written(t).is_some_and(|w| w + SLACK >= p.started)
            })
            .max_by_key(|(_, t)| written(t))
            .map(|(i, _)| i);
        if let Some(i) = latest {
            taken[i] = Some(p.pid);
        }
    }
    transcripts
        .into_iter()
        .zip(taken)
        .filter_map(|(t, p)| p.map(|_| t))
        .collect()
}

/// This user's processes, as the operating system lists them: their
/// executable's name, working directory and start time.
pub struct System;

impl Processes for System {
    fn list(&self) -> Vec<Process> {
        list_processes()
    }
}

#[cfg(target_os = "linux")]
fn list_processes() -> Vec<Process> {
    // SAFETY: getuid takes nothing and cannot fail.
    let me = unsafe { libc::getuid() };
    let Some(boot) = boot_time() else {
        return Vec::new();
    };
    // SAFETY: sysconf with a valid name only reads.
    let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .unwrap_or(100)
        .max(1);
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let dir = e.path();
            use std::os::unix::fs::MetadataExt;
            if std::fs::metadata(&dir).ok()?.uid() != me {
                return None;
            }
            let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
            let (open, close) = (stat.find('(')?, stat.rfind(')')?);
            // `starttime`, the 22nd field: the 20th after the name's `)`.
            let start: u64 = stat
                .get(close + 1..)?
                .split_whitespace()
                .nth(19)?
                .parse()
                .ok()?;
            let started =
                jiff::Timestamp::from_second(i64::try_from(boot + start / ticks).ok()?).ok()?;
            let exe = std::fs::read_link(dir.join("exe")).ok();
            let name = exe_name(
                stat.get(open + 1..close)?,
                &std::fs::read(dir.join("cmdline")).unwrap_or_default(),
                exe.as_deref(),
            );
            let cwd = std::fs::read_link(dir.join("cwd")).ok();
            let args = std::fs::read(dir.join("cmdline"))
                .unwrap_or_default()
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            Some(Process {
                pid,
                name,
                cwd,
                started,
                args,
            })
        })
        .collect()
}

/// When the machine booted, in seconds since the epoch: `btime` in
/// `/proc/stat`.
#[cfg(target_os = "linux")]
fn boot_time() -> Option<u64> {
    std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
}

#[cfg(target_os = "macos")]
fn list_processes() -> Vec<Process> {
    // SAFETY: getuid takes nothing and cannot fail.
    let me = unsafe { libc::getuid() };
    let mut pids = vec![0 as libc::c_int; 8192];
    let size = i32::try_from(pids.len() * std::mem::size_of::<libc::c_int>()).unwrap_or(i32::MAX);
    // SAFETY: the buffer is valid for `size` bytes; the call writes at most
    // that many and returns how many pids it wrote.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(n).unwrap_or(0).min(pids.len()));
    pids.into_iter()
        .filter(|p| *p > 0)
        .filter_map(|pid| {
            // SAFETY: zeroed is a valid proc_bsdinfo, a plain C struct.
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let len = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
            // SAFETY: `info` is valid for `len` bytes.
            let got = unsafe {
                libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), len)
            };
            if got != len || info.pbi_uid != me {
                return None;
            }
            let comm: String = info
                .pbi_comm
                .iter()
                .take_while(|c| **c != 0)
                .map(|c| *c as u8 as char)
                .collect();
            let started =
                jiff::Timestamp::from_second(i64::try_from(info.pbi_start_tvsec).ok()?).ok()?;
            // SAFETY: zeroed is a valid proc_vnodepathinfo.
            let mut vp: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
            let vlen = i32::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
            // SAFETY: `vp` is valid for `vlen` bytes.
            let cwd = (unsafe {
                libc::proc_pidinfo(
                    pid,
                    libc::PROC_PIDVNODEPATHINFO,
                    0,
                    (&raw mut vp).cast(),
                    vlen,
                )
            } == vlen)
                .then(|| {
                    let raw = &vp.pvi_cdir.vip_path;
                    let bytes: Vec<u8> = raw
                        .iter()
                        .flatten()
                        .take_while(|c| **c != 0)
                        .map(|c| *c as u8)
                        .collect();
                    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
                })
                .filter(|p| !p.as_os_str().is_empty());
            let raw = macos_args(pid);
            let args = raw
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            Some(Process {
                pid: u32::try_from(pid).ok()?,
                name: exe_name(&comm, &raw, macos_path(pid).as_deref()),
                cwd,
                started,
                args,
            })
        })
        .collect()
}

/// Process `pid`'s executable's path, as `proc_pidpath` gives it.
#[cfg(target_os = "macos")]
fn macos_path(pid: libc::c_int) -> Option<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = u32::try_from(buf.len()).ok()?;
    // SAFETY: the buffer is valid for `len` bytes; the call writes at most
    // that many and returns how many.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), len) };
    buf.truncate(usize::try_from(n).ok().filter(|n| *n > 0)?);
    Some(PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
}

/// Process `pid`'s arguments, NUL-separated as `/proc/<pid>/cmdline` has
/// them, from `sysctl(KERN_PROCARGS2)`: its argument count, its executable's
/// path and padding, then the arguments. The buffer is the kernel's own
/// most (`KERN_ARGMAX`): it copies arguments and environment whole, or
/// refuses.
#[cfg(target_os = "macos")]
fn macos_args(pid: libc::c_int) -> Vec<u8> {
    static ARGMAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let most = *ARGMAX.get_or_init(|| {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut max: libc::c_int = 0;
        let mut len: libc::size_t = std::mem::size_of::<libc::c_int>();
        // SAFETY: `mib` names two integers and `max` is valid for `len`.
        let ok = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&raw mut max).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0;
        usize::try_from(max)
            .ok()
            .filter(|m| ok && *m > 0)
            .unwrap_or(1 << 20)
            .min(16 << 20)
    });
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buf = vec![0u8; most];
    let mut size: libc::size_t = buf.len();
    // SAFETY: `mib` names three integers, `buf` is valid for `size` bytes,
    // and the call writes at most that many, saying how many in `size`.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    if !ok || size < 4 {
        return Vec::new();
    }
    buf.truncate(size.min(most));
    let argc = usize::try_from(i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]])).unwrap_or(0);
    let rest = &buf[4..];
    // Past the executable's path and the NULs that pad it.
    let Some(end) = rest.iter().position(|b| *b == 0) else {
        return Vec::new();
    };
    let Some(start) = rest[end..].iter().position(|b| *b != 0).map(|i| end + i) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for arg in rest[start..].split(|b| *b == 0).take(argc) {
        out.extend_from_slice(arg);
        out.push(0);
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn list_processes() -> Vec<Process> {
    Vec::new()
}

/// A process's executable's name: `claude`, `codex`. Its own name, unless
/// it is the interpreter an npm-installed harness runs under, whose first
/// argument names the script, or Claude Code's native build, whose file is
/// named by its version under `…/claude/versions/`.
pub fn exe_name(comm: &str, cmdline: &[u8], exe: Option<&Path>) -> String {
    if exe.is_some_and(|e| e.to_string_lossy().contains("/claude/versions/")) {
        return "claude".into();
    }
    let args: Vec<&[u8]> = cmdline
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .collect();
    let base = |a: &[u8]| {
        String::from_utf8_lossy(a)
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    match comm {
        "node" | "bun" | "MainThread" | "node-MainThread" => args
            .get(1)
            .map(|a| base(a))
            .filter(|b| matches!(b.as_str(), "claude" | "codex" | "cli.js"))
            .map(|b| if b == "cli.js" { "claude".into() } else { b })
            .unwrap_or_else(|| comm.to_string()),
        _ => args
            .first()
            .map(|a| base(a))
            .filter(|b| b == "claude" || b == "codex")
            .unwrap_or_else(|| comm.to_string()),
    }
}

/// The regular files under `dir`, `depth` levels down, written since
/// `since`, at most `MOST_FILES`: no symlink followed, nothing outside
/// `home` (R-BRD-6).
fn files(home: &Path, dir: &Path, depth: usize, ext: &str, since: jiff::Timestamp) -> Vec<PathBuf> {
    // The starting directory must be inside the home, itself no symlink
    // out of it; below it, no symlink is followed at all.
    let (Ok(root), Ok(start)) = (std::fs::canonicalize(home), std::fs::canonicalize(dir)) else {
        return Vec::new();
    };
    if !start.starts_with(&root)
        || std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut todo = vec![(start, depth)];
    while let Some((d, left)) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            if out.len() >= MOST_FILES {
                return out;
            }
            let p = e.path();
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() && left > 0 {
                todo.push((p, left - 1));
            } else if m.is_file()
                && left == 0
                && p.extension().is_some_and(|x| x == ext)
                && m.modified()
                    .ok()
                    .and_then(|t| jiff::Timestamp::try_from(t).ok())
                    .is_some_and(|t| t >= since)
            {
                out.push(p);
            }
        }
    }
    out
}

/// What a transcript at `path` says, its file's write time with it, and
/// whether it named its session itself (else its file's name stands in).
fn transcript(path: &Path) -> Option<(Transcript, bool)> {
    let modified = std::fs::symlink_metadata(path)
        .ok()?
        .modified()
        .ok()
        .and_then(|t| jiff::Timestamp::try_from(t).ok());
    let head = crate::transcript_head::read(path)?;
    let named = head.session_id.is_some();
    let session_id = head
        .session_id
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))?;
    Some((
        Transcript {
            session_id,
            cwd: head.cwd.map(PathBuf::from),
            first_prompt: head.first_prompt,
            started: head.started,
            modified,
            path: path.to_path_buf(),
        },
        named,
    ))
}

/// Claude Code's transcripts: `<home>/projects/<dir>/<session>.jsonl`.
pub struct Claude;

impl TranscriptReader for Claude {
    fn harness(&self) -> &'static str {
        "claude"
    }

    fn process_names(&self) -> &[&'static str] {
        &["claude"]
    }

    fn recent(&self, home: &Path, since: jiff::Timestamp) -> Vec<PathBuf> {
        // A subagent's transcript (`agent-….jsonl`) carries its parent's
        // session id: the parent's own is the session.
        files(home, &home.join("projects"), 1, "jsonl", since)
            .into_iter()
            .filter(|p| {
                !p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("agent-"))
            })
            .collect()
    }

    fn read(&self, path: &Path) -> Option<Transcript> {
        transcript(path).map(|(t, _)| t)
    }
}

/// Codex's rollouts: `<home>/sessions/YYYY/MM/DD/rollout-….jsonl`.
pub struct Codex;

impl TranscriptReader for Codex {
    fn harness(&self) -> &'static str {
        "codex"
    }

    fn process_names(&self) -> &[&'static str] {
        &["codex"]
    }

    fn recent(&self, home: &Path, since: jiff::Timestamp) -> Vec<PathBuf> {
        files(home, &home.join("sessions"), 3, "jsonl", since)
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("rollout-"))
            })
            .collect()
    }

    fn read(&self, path: &Path) -> Option<Transcript> {
        // A rollout names its session in its `session_meta` line; one
        // without it (malformed, or not a rollout) is nothing.
        transcript(path).filter(|(_, named)| *named).map(|(t, _)| t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::FixedProcesses;

    fn now() -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    fn scratch(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("gruntas-discovery-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn claude_line(session: &str, cwd: &Path, at: jiff::Timestamp, prompt: &str) -> String {
        serde_json::json!({"type": "user", "sessionId": session, "cwd": cwd, "timestamp": at.to_string(), "message": {"role": "user", "content": prompt}}).to_string() + "\n"
    }

    fn process(pid: u32, name: &str, cwd: &Path, started: jiff::Timestamp) -> Process {
        Process {
            pid,
            name: name.into(),
            cwd: Some(cwd.to_path_buf()),
            started,
            args: vec![name.into()],
        }
    }

    fn matcher(procs: Vec<Process>, sources: Vec<Source>) -> Matcher {
        Matcher {
            processes: Box::new(FixedProcesses(procs)),
            sources,
            machine_name: "arch".into(),
        }
    }

    /// W1-08: a Claude Code session running is found with its title; a
    /// registered one is not found twice; one whose process is gone is not
    /// found.
    #[test]
    fn w1_08_a_running_claude_code_session_is_found_with_its_title() {
        let d = scratch("claude");
        let (home, repo) = (d.join("home/.claude"), d.join("repo"));
        std::fs::create_dir_all(home.join("projects/-repo")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let started = now() - jiff::SignedDuration::from_mins(10);
        std::fs::write(
            home.join("projects/-repo/s-1.jsonl"),
            claude_line(
                "s-1",
                &repo,
                started + jiff::SignedDuration::from_secs(3),
                "add points to checkout\nmore",
            ),
        )
        .unwrap();
        std::fs::write(
            home.join("projects/-repo/s-2.jsonl"),
            claude_line("s-2", &repo, started, "registered already"),
        )
        .unwrap();
        std::fs::write(home.join("projects/-repo/broken.jsonl"), "{{{ not json\n").unwrap();
        let m = matcher(
            vec![
                process(10, "claude", &repo, started),
                process(11, "bash", &repo, started),
            ],
            vec![Source {
                reader: Box::new(Claude),
                homes: vec![home.clone()],
            }],
        );
        let found = m.discover(&["s-2".to_string()], now());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            (
                found[0].id.as_str(),
                found[0].title.as_deref(),
                found[0].harness.as_deref()
            ),
            ("s-1", Some("add points to checkout"), Some("claude"))
        );
        assert!(found[0].live);
        let none = matcher(
            Vec::new(),
            vec![Source {
                reader: Box::new(Claude),
                homes: vec![home],
            }],
        )
        .discover(&[], now());
        assert!(none.is_empty(), "no process, nothing found");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// W1-08: two processes in one directory: each transcript is matched by
    /// start time, and one written before either started is not.
    #[test]
    fn w1_08_two_processes_in_one_directory_are_told_apart_by_start_time() {
        let d = scratch("two");
        let (home, repo) = (d.join("home/.claude"), d.join("repo"));
        std::fs::create_dir_all(home.join("projects/-repo")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let t0 = now() - jiff::SignedDuration::from_hours(2);
        let one = process(10, "claude", &repo, t0);
        let two = process(
            11,
            "claude",
            &repo,
            t0 + jiff::SignedDuration::from_hours(1),
        );
        let t = |id: &str, started: jiff::Timestamp, modified: jiff::Timestamp| Transcript {
            session_id: id.into(),
            cwd: Some(repo.clone()),
            first_prompt: Some(id.into()),
            started: Some(started),
            modified: Some(modified),
            path: PathBuf::new(),
        };
        let ts = vec![
            t(
                "first",
                t0 + jiff::SignedDuration::from_secs(2),
                t0 + jiff::SignedDuration::from_mins(30),
            ),
            t("second", t0 + jiff::SignedDuration::from_mins(61), now()),
            t(
                "stale",
                t0 - jiff::SignedDuration::from_hours(5),
                t0 - jiff::SignedDuration::from_hours(4),
            ),
        ];
        let ids: Vec<String> = matched(&[&one, &two], ts.clone())
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        assert_eq!(
            ids,
            ["first", "second"],
            "the stale transcript was written before either started"
        );
        // The later process alone: the first transcript, written before it
        // started, is not its.
        let ids: Vec<String> = matched(&[&two], ts)
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        assert_eq!(ids, ["second"]);
        // The first process gone, its transcript last written after the
        // second started: its session is over, and is not the second's,
        // which has its own.
        let late = vec![
            t(
                "first",
                t0 + jiff::SignedDuration::from_secs(2),
                t0 + jiff::SignedDuration::from_mins(90),
            ),
            t("second", t0 + jiff::SignedDuration::from_mins(61), now()),
        ];
        let ids: Vec<String> = matched(&[&two], late)
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        assert_eq!(ids, ["second"], "a finished session never reads as running");
        // A process resumed on an older session: that one, written since.
        let resumed = vec![t("old", t0 - jiff::SignedDuration::from_hours(3), now())];
        let back = Process {
            args: vec!["claude".into(), "--resume".into()],
            ..two.clone()
        };
        let ids: Vec<String> = matched(&[&back], resumed.clone())
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        assert_eq!(ids, ["old"]);
        // A fresh process, not yet prompted, where a session just ended:
        // the ended one is not its.
        let ids: Vec<String> = matched(&[&two], resumed)
            .into_iter()
            .map(|t| t.session_id)
            .collect();
        assert!(
            ids.is_empty(),
            "an ended session never reads as running: {ids:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// W1-08 (R-BRD-6): a symlink out of the home is not followed.
    #[cfg(unix)]
    #[test]
    fn w1_08_a_symlink_out_of_the_home_is_not_followed() {
        let d = scratch("symlink");
        let (home, outside, repo) = (d.join("home/.claude"), d.join("outside"), d.join("repo"));
        std::fs::create_dir_all(home.join("projects")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let started = now() - jiff::SignedDuration::from_mins(5);
        std::fs::write(
            outside.join("leak.jsonl"),
            claude_line("leak", &repo, started, "secret elsewhere"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, home.join("projects/-repo")).unwrap();
        std::fs::create_dir_all(home.join("projects/-real")).unwrap();
        std::os::unix::fs::symlink(
            outside.join("leak.jsonl"),
            home.join("projects/-real/linked.jsonl"),
        )
        .unwrap();
        let m = matcher(
            vec![process(10, "claude", &repo, started)],
            vec![Source {
                reader: Box::new(Claude),
                homes: vec![home],
            }],
        );
        assert!(m.discover(&[], now()).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// W1-09: a Codex rollout yields its directory, first prompt and start;
    /// a malformed one yields nothing, without error; a `codex` process is
    /// matched to its rollout and titled.
    #[test]
    fn w1_09_codex_rollouts_are_read_and_matched() {
        let d = scratch("codex");
        let (home, repo) = (d.join("home/.codex"), d.join("repo"));
        let day = home.join("sessions/2026/12/14");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let started = now() - jiff::SignedDuration::from_mins(20);
        let rollout = [
            serde_json::json!({"timestamp": started.to_string(), "type": "session_meta", "payload": {"id": "0199-abc", "timestamp": started.to_string(), "cwd": repo}}).to_string(),
            serde_json::json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "# AGENTS.md instructions for the repo"}]}}).to_string(),
            serde_json::json!({"type": "event_msg", "payload": {"type": "user_message", "message": "bump rails to 8.1"}}).to_string(),
        ]
        .join("\n");
        std::fs::write(
            day.join("rollout-2026-12-14T10-00-00-0199-abc.jsonl"),
            rollout,
        )
        .unwrap();
        std::fs::write(
            day.join("rollout-2026-12-14T10-01-00-bad.jsonl"),
            "\u{0}\u{1} garbage {{\n",
        )
        .unwrap();
        let paths = Codex.recent(&home, now() - RECENT);
        assert_eq!(paths.len(), 2);
        let read: Vec<Transcript> = paths.iter().filter_map(|p| Codex.read(p)).collect();
        assert_eq!(read.len(), 1, "the malformed rollout yields nothing");
        assert_eq!(
            (
                read[0].session_id.as_str(),
                read[0].cwd.as_deref(),
                read[0].first_prompt.as_deref()
            ),
            ("0199-abc", Some(repo.as_path()), Some("bump rails to 8.1"))
        );
        assert_eq!(
            read[0].started,
            Some(started),
            "its start, from its first entry"
        );
        let m = matcher(
            vec![process(
                20,
                "codex",
                &repo,
                started - jiff::SignedDuration::from_secs(1),
            )],
            vec![Source {
                reader: Box::new(Codex),
                homes: vec![home],
            }],
        );
        let found = m.discover(&[], now());
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].title.as_deref(), found[0].harness.as_deref()),
            (Some("bump rails to 8.1"), Some("codex"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_npm_installed_harness_is_named_by_its_script() {
        assert_eq!(
            exe_name(
                "node",
                b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0-p\0",
                None
            ),
            "claude"
        );
        assert_eq!(
            exe_name("node", b"node\0/home/u/.npm/bin/codex\0", None),
            "codex"
        );
        assert_eq!(exe_name("node", b"node\0server.js\0", None), "node");
        assert_eq!(exe_name("claude", b"claude\0--resume\0", None), "claude");
        // Claude Code's native build, started by its full path (an IDE).
        assert_eq!(
            exe_name(
                "2.1.40",
                b"/home/u/.local/share/claude/versions/2.1.40\0",
                Some(Path::new("/home/u/.local/share/claude/versions/2.1.40"))
            ),
            "claude"
        );
        assert_eq!(exe_name("2.1.40", b"", None), "2.1.40");
    }

    /// The process table lists this test's own process, with its directory.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_system_process_table_lists_this_process() {
        let me = std::process::id();
        let procs = System.list();
        let here = procs
            .iter()
            .find(|p| p.pid == me)
            .unwrap_or_else(|| panic!("this process is listed: {} found", procs.len()));
        assert_eq!(
            here.cwd
                .as_deref()
                .map(|c| std::fs::canonicalize(c).unwrap()),
            Some(std::fs::canonicalize(std::env::current_dir().unwrap()).unwrap())
        );
        assert!(
            here.started <= jiff::Timestamp::now()
                && here.started > jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24)
        );
    }

    /// W1-08 (D5): what this machine publishes is the same with discovered
    /// sessions as without: its board, byte for byte, and its announced
    /// capacity. Discovery writes nothing to the daemon's directory.
    #[cfg(unix)]
    #[test]
    fn w1_08_discovered_sessions_are_never_published() {
        use crate::protocol::{Activity, PluginHarness, Registration};
        let d = scratch("published");
        let (daemon, home, repo) = (d.join("daemon"), d.join("home/.claude"), d.join("repo"));
        for p in [&daemon, &home.join("projects/-repo"), &repo] {
            std::fs::create_dir_all(p).unwrap();
        }
        let (mut tasks, mut registry) = (
            crate::daemon::tasks::Tasks::default(),
            crate::daemon::registry::Registry::default(),
        );
        let r = Activity::Register(Registration {
            session_id: "registered".into(),
            harness: PluginHarness::Claude,
            harness_pid: None,
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: None,
        });
        tasks.apply(&r, "2026-12-14T12:00:00Z");
        registry.apply(&r);
        tasks.save(&daemon).unwrap();
        registry.save(&daemon).unwrap();
        let device =
            gruntas_client::e2e::DeviceId::parse("00112233445566778899aabbccddeeff").unwrap();
        let published = |b: gruntas_client::status::Board| {
            serde_json::to_vec(&gruntas_client::status::Board {
                published_at: String::new(),
                ..b
            })
            .unwrap()
        };
        let files = || {
            let mut f: Vec<_> = std::fs::read_dir(&daemon)
                .unwrap()
                .flatten()
                .map(|e| (e.file_name(), std::fs::read(e.path()).unwrap()))
                .collect();
            f.sort();
            f
        };
        let (board, before) = (
            published(crate::sync::boards::board(&daemon, &device)),
            files(),
        );
        let pool = || {
            (
                crate::slots::Pool::new(d.join("run"), "builds", 2),
                crate::slots::Pool::new(d.join("run"), "agents", 4),
            )
        };
        let (b, a) = pool();
        let capacity = crate::sync::announce::capacity(&b, &a, Some(&daemon)).agent_slots;
        let started = now() - jiff::SignedDuration::from_mins(5);
        std::fs::write(
            home.join("projects/-repo/found.jsonl"),
            claude_line("found", &repo, started, "found running"),
        )
        .unwrap();
        let m = matcher(
            vec![process(10, "claude", &repo, started)],
            vec![Source {
                reader: Box::new(Claude),
                homes: vec![home],
            }],
        );
        assert_eq!(
            m.discover(&["registered".to_string()], now()).len(),
            1,
            "one discovered"
        );
        assert_eq!(
            published(crate::sync::boards::board(&daemon, &device)),
            board,
            "the board is byte-identical"
        );
        assert_eq!(files(), before, "nothing written beside the daemon");
        let (b, a) = pool();
        assert_eq!(
            crate::sync::announce::capacity(&b, &a, Some(&daemon)).agent_slots,
            capacity,
            "the announcement's slots are the same"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// W1-08 (informational, not gating): discovery over 1,000 transcripts.
    #[test]
    fn w1_08_discovery_over_a_thousand_transcripts() {
        let d = scratch("thousand");
        let (home, repo) = (d.join("home/.claude"), d.join("repo"));
        std::fs::create_dir_all(&repo).unwrap();
        let started = now() - jiff::SignedDuration::from_hours(1);
        for i in 0..1000 {
            let dir = home.join(format!("projects/-p{}", i % 50));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("s-{i}.jsonl")),
                claude_line(
                    &format!("s-{i}"),
                    &repo,
                    started + jiff::SignedDuration::from_secs(i),
                    &format!("prompt {i}"),
                ),
            )
            .unwrap();
        }
        let m = matcher(
            vec![process(10, "claude", &repo, started)],
            vec![Source {
                reader: Box::new(Claude),
                homes: vec![home],
            }],
        );
        let at = std::time::Instant::now();
        let found = m.discover(&[], now());
        eprintln!(
            "discovery over 1,000 transcripts: {:?}, {} found",
            at.elapsed(),
            found.len()
        );
        assert_eq!(found.len(), 1000);
        let _ = std::fs::remove_dir_all(&d);
    }
}
