//! A single command on whichever machine has room (FL25): `gruntas_run`.
//! Delegation moves a whole agent turn; often an agent only needs a test
//! suite or a build run somewhere with room while it keeps working. Nothing
//! rewrites the agent's own tool calls: this is a tool it chooses to call.
//!
//! **Placed as a task is** (`placement`, `TaskSpec::exec`): the same pick,
//! waiting for room (FL09) and run again once on a lost machine (FL11), but
//! with no model and no agent slot, and on the person's own machines alone.
//! The job is a task's (`handoff::pack_job`: the caller's state, uncommitted
//! changes and unpushed commits included), its prompt the command line.
//!
//! **On the machine that runs it** (`commands`'s `exec`): admitted as a
//! `run` is (accepting, on mains power, a trusted clone of the repository),
//! the job applied in a fresh worktree, then the command run there with no
//! agent and no model (`run`): `bash -c` in the caller's directory, holding
//! a build slot once the memory has room for it (FL02), at the lowest
//! priority while a person is at the keyboard (FL14), capped where Linux
//! lets it be when it is a heavy one (FL15), its peak memory measured
//! (FL16), for at most
//! `MAX_RUN`. It runs as the person's OS user, unsandboxed, as a person
//! running it there would: only for a repository that machine trusts, and
//! only from one of the person's own machines (`threat-model.md`).
//!
//! **What comes back** (`Log`): the result is logged in a synced session the
//! machine registers for the run, as a child's is, so the supervisor follows
//! it as it follows a child: one `item.completed` whose text is the answer
//! (`summary`: how it ended, then the last `TAIL_LINES` lines of its output),
//! the `turn.completed` with its time and peak memory, and the `task.result`
//! naming a transport of its artifacts: the files under the globs the call
//! listed (`artifacts`), and nothing else of the worktree, which is removed.
//! The supervisor copies them into the caller's working tree (`copy_back`).

use super::handoff::{self, Bundle, Untracked, BUNDLE_V1, MAX_JOB};
use crate::permissions::glob::Glob;
use crate::protocol::{Item, LogBody, LogEvent, TurnStatus, Usage};
use crate::worktree::setup::{run_in, Ended, Run};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// How many of the output's last lines the answer carries.
pub const TAIL_LINES: usize = 100;
/// The most of them it carries, in bytes: a line of a megabyte does not
/// fill the answer.
const TAIL_BYTES: usize = 32 * 1024;
/// How long a command may run, its wait for a build slot included, before
/// it is stopped with all it started.
pub const MAX_RUN: Duration = Duration::from_secs(2 * 60 * 60);
/// The most files the artifacts' globs bring back, and the most entries
/// their walk reads.
const MAX_ARTIFACT_FILES: usize = 1000;
const MAX_WALKED: usize = 200_000;
/// How long the run's session's lease lasts, and how often it is renewed.
const LEASE: u64 = 120;
const RENEW_EVERY: Duration = Duration::from_secs(40);
/// How long a result that could not be stored is tried again: past a lease
/// this machine holds and lost the token of, which lapses in `LEASE`.
const STORE_FOR: Duration = Duration::from_secs(5 * 60);

/// `RENEW_EVERY`, unless a debug build's test set
/// `GRUNTAS_TEST_RUN_RENEW_SECS`: it shortens it, never lengthens it, and a
/// release build reads nothing.
fn renew_every() -> Duration {
    let set = std::env::var("GRUNTAS_TEST_RUN_RENEW_SECS").ok().and_then(|s| s.parse::<u64>().ok()).filter(|s| cfg!(debug_assertions) && *s > 0);
    set.map_or(RENEW_EVERY, |s| Duration::from_secs(s).min(RENEW_EVERY))
}

/// A command run: its answer, and what the result line says.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    /// How it ended, on the first line, then its output's last lines.
    pub summary: String,
    pub peak_memory_bytes: Option<u64>,
    pub took: Duration,
}

/// A command run here (`placement::Fleet::run_exec_local`): its answer, and
/// the artifacts copied into the caller's working tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub summary: String,
    pub peak_memory_bytes: Option<u64>,
    pub applied: Vec<String>,
}

/// The first line of a command's answer: `exit code 0`.
fn ended_line(e: &Ended) -> String {
    match e {
        Ended::Exited(code) => format!("exit code {code}"),
        Ended::Signal(n) => format!("killed by signal {n}"),
        Ended::Capped(bytes) => format!("stopped at its {} memory cap", crate::memcap::human(*bytes)),
        Ended::TimedOut => format!("stopped after {} h, the most a command runs", MAX_RUN.as_secs() / 3600),
        Ended::Interrupted => "stopped".into(),
        Ended::NotStarted(why) => format!("could not be started: {why}"),
    }
}

/// The exit code an answer's first line names; none for a command killed,
/// stopped or never started.
pub fn exit_code(summary: &str) -> Option<i32> {
    summary.lines().next()?.strip_prefix("exit code ")?.trim().parse().ok()
}

/// The output's last `TAIL_LINES` lines, at most `TAIL_BYTES` of them, with
/// terminal escapes and other control characters but tabs taken out.
pub fn tail(output: &[u8]) -> String {
    let text = plain(&String::from_utf8_lossy(output));
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let last = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
    if last.len() <= TAIL_BYTES {
        return last;
    }
    let mut start = last.len() - TAIL_BYTES;
    while !last.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &last[start..])
}

/// `s` with ANSI escape sequences dropped, a carriage return read as the
/// line it starts again, and every other control character but a newline
/// and a tab dropped.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                // CSI: parameters, then one final byte.
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: to BEL or ST.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => {
                let start = out.rfind('\n').map_or(0, |i| i + 1);
                out.truncate(start);
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Runs `command` in `dir`, the worktree's directory the caller works in,
/// as the module's docs say: how it ended and its output's last lines, its
/// peak memory and its time. `origin` names the repository, which a heavy
/// command's learned size is kept under (FL16).
pub fn run(command: &str, dir: &Path, builds: Option<&crate::builds::Builds>, home: Option<&Path>, origin: &str) -> Ran {
    let began = Instant::now();
    let deadline = began + MAX_RUN;
    let mut env: Vec<(String, String)> = builds.map(|b| b.share.clone()).unwrap_or_default();
    env.push(("GRUNTAS_RUN".into(), "1".into()));
    let kind = home.and_then(|_| crate::sizes::command_kind(origin, command, &crate::builds::BuildsConfig::default().heavy_list()));
    let size = home.zip(kind.as_deref()).and_then(|(h, k)| crate::sizes::size(h, k)).unwrap_or(crate::sizes::UNKNOWN);
    // Why it waited, each reason once, at the top of its output.
    let mut waited = String::new();
    let mut ended = None;
    // Every command takes a build slot: it is a build or a test, or it
    // would have run where it was asked.
    let _slot = match builds.and_then(|b| b.pool.as_ref()) {
        Some(pool) => match crate::builds::wait_for_slot(pool, &crate::builds::Memory::now, size, &|| Instant::now() >= deadline, &mut |why| waited.push_str(&why)) {
            Ok(Some(slot)) => Some(slot),
            Ok(None) => {
                ended = Some(Ended::TimedOut);
                None
            }
            // A pool that cannot be had runs it anyway, as bash does.
            Err(_) => None,
        },
        None => None,
    };
    let _booked = home.map(|h| crate::sizes::Running::book(h, size));
    let started = Instant::now();
    let (ended, output, measured) = match ended {
        Some(e) => (e, Vec::new(), None),
        None => {
            let lowest = crate::keyboard::attended_now();
            // Capped as a heavy command is (FL15): a build or a test run.
            let cap = builds.filter(|_| crate::builds::heavy(command) && crate::memcap::unavailable().is_none()).and_then(|b| crate::children::memory_bytes().map(|total| crate::memcap::cap(total, b.max_memory)));
            let (e, out, _, m) = run_in(None, command, dir, &env, deadline, &|| false, Run { lowest, cap, measure: true });
            (e, out, m)
        }
    };
    if let (Some(home), Some(kind), Some((peak, cpu))) = (home, kind.as_deref(), measured) {
        let took = started.elapsed();
        let (status, capped) = match &ended {
            Ended::Exited(code) => (*code, false),
            Ended::Capped(_) => (-1, true),
            _ => (-1, false),
        };
        let cores = cpu.map_or(0.0, |c| c.as_secs_f64() / took.as_secs_f64().max(0.001));
        let at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let _ = crate::sizes::record(home, kind, crate::sizes::Run { peak, cores, duration_ms: took.as_millis() as u64, status, capped, at_ms });
    }
    let mut out = waited.into_bytes();
    out.extend(output);
    let summary = format!("{}\n{}", ended_line(&ended), tail(&out));
    Ran { summary: summary.trim_end().to_string(), peak_memory_bytes: measured.map(|(peak, _)| peak).filter(|p| *p > 0), took: began.elapsed() }
}

/// Why `globs` are not artifacts a call may list; none when they are.
/// Relative, inside the working directory, and globs `Glob` reads.
pub fn check_artifacts(globs: &[String]) -> Result<(), String> {
    use gruntas_client::host_command::{MAX_ARTIFACTS, MAX_ARTIFACT_GLOB};
    if globs.len() > MAX_ARTIFACTS {
        return Err(format!("at most {MAX_ARTIFACTS} artifact globs"));
    }
    for g in globs {
        let t = g.trim();
        if t.is_empty() || t.len() > MAX_ARTIFACT_GLOB || t.chars().any(char::is_control) {
            return Err(format!("{g:?} is not an artifact glob: 1 to {MAX_ARTIFACT_GLOB} printable bytes"));
        }
        if t.starts_with('/') || t.starts_with('~') || t.split('/').any(|s| s == "..") {
            return Err(format!("{g:?} reaches outside the working directory: artifacts are paths inside it, like target/junit.xml or coverage/**"));
        }
        Glob::new(t).map_err(|e| format!("{g:?}: {e}"))?;
    }
    Ok(())
}

/// The directory a glob's walk starts in, relative to the working
/// directory: its segments before the first with a wildcard; none (the
/// directory itself) for a glob of a name alone, which matches at any depth.
fn walk_root(glob: &str) -> PathBuf {
    let glob = glob.trim().trim_start_matches("./");
    if !glob.contains('/') {
        return PathBuf::new();
    }
    let segments: Vec<&str> = glob.split('/').collect();
    let literal = segments[..segments.len() - 1].iter().take_while(|s| !s.contains(['*', '?', '[', '{'])).copied();
    literal.filter(|s| !s.is_empty() && *s != ".").collect()
}

/// The files under `dir` (the command's working directory, in the worktree
/// whose top is `top`) that `globs` name, as a result carries them: paths
/// from the repository's top, never a link, nothing in `.git` or a
/// directory gruntas never hands between machines (`.claude`, `.codex`,
/// `.gruntas`). Past `MAX_JOB` bytes, `MAX_ARTIFACT_FILES` files or
/// `MAX_WALKED` entries it fails, naming the limit.
pub fn artifacts(top: &Path, dir: &Path, globs: &[String]) -> Result<Vec<Untracked>, String> {
    check_artifacts(globs)?;
    let compiled: Vec<Glob> = globs.iter().filter_map(|g| Glob::new(g).ok()).collect();
    let mut roots: Vec<PathBuf> = globs.iter().map(|g| walk_root(g)).collect();
    roots.sort();
    roots.dedup();
    // A root inside another is walked with it.
    let roots: Vec<PathBuf> = roots.iter().filter(|r| !roots.iter().any(|o| o != *r && r.starts_with(o))).cloned().collect();
    let sub = dir.strip_prefix(top).map(Path::to_path_buf).unwrap_or_default();
    let (mut found, mut bytes, mut walked) = (Vec::new(), 0u64, 0usize);
    for root in roots {
        let mut stack = vec![root];
        while let Some(rel) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(dir.join(&rel)) else { continue };
            for e in entries.flatten() {
                walked += 1;
                if walked > MAX_WALKED {
                    return Err(format!("the artifacts' globs reach more than {MAX_WALKED} files and directories: name them more narrowly"));
                }
                let name = e.file_name();
                let path = rel.join(&name);
                let Ok(t) = e.file_type() else { continue };
                if name.eq_ignore_ascii_case(".git") || crate::permissions::scope::fenced_dir(&sub.join(&path)).is_some() {
                    continue;
                }
                if t.is_dir() {
                    stack.push(path);
                } else if t.is_file() && compiled.iter().any(|g| g.matches(&path)) {
                    let meta = e.metadata().map_err(|err| format!("{}: {err}", path.display()))?;
                    bytes += meta.len();
                    if bytes > MAX_JOB {
                        return Err(format!("the artifacts come to more than {} MiB, so they cannot be returned", MAX_JOB >> 20));
                    }
                    if found.len() >= MAX_ARTIFACT_FILES {
                        return Err(format!("the artifacts' globs name more than {MAX_ARTIFACT_FILES} files: name them more narrowly"));
                    }
                    let content = std::fs::read(e.path()).map_err(|err| format!("{}: {err}", path.display()))?;
                    #[cfg(unix)]
                    let executable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
                    #[cfg(not(unix))]
                    let executable = false;
                    let from_top = sub.join(&path).to_string_lossy().replace('\\', "/");
                    found.push(Untracked { path: from_top, executable, bytes: content });
                }
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    Ok(found)
}

/// A relative path that stays inside the tree it is joined to, and out of
/// `.git` and every directory gruntas never hands between machines.
fn inside(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) if !n.eq_ignore_ascii_case(".git") => out.push(n),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty() && crate::permissions::scope::fenced_dir(&out).is_none()).then_some(out)
}

/// `result`'s artifacts written into the working tree `cwd` is in, at their
/// paths from its top: a file there is replaced whole (a new file renamed
/// over it), a link replaced rather than followed, and no directory on the
/// way may be a link. The paths written, from the top.
pub fn copy_back(result: &Bundle, cwd: &Path) -> Result<Vec<String>, String> {
    if result.untracked.is_empty() {
        return Ok(Vec::new());
    }
    let out = gruntas_api::git::query(cwd).and_then(|mut c| c.args(["rev-parse", "--show-toplevel"]).output()).map_err(|e| format!("git rev-parse: {e}"))?;
    if !out.status.success() {
        return Err(format!("{} is not in a git repository", cwd.display()));
    }
    let top = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let mut written = Vec::new();
    for f in &result.untracked {
        let rel = inside(&f.path).ok_or_else(|| format!("the result names {:?}, which is not a path inside the working tree gruntas writes", f.path))?;
        let mut at = top.clone();
        let parts: Vec<_> = rel.components().collect();
        for c in &parts[..parts.len() - 1] {
            at.push(c);
            match at.symlink_metadata() {
                Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(format!("{} is not a directory, so {} was not written", at.display(), f.path)),
                Ok(_) => {}
                Err(_) => std::fs::create_dir(&at).map_err(|e| format!("create {}: {e}", at.display()))?,
            }
        }
        let path = top.join(&rel);
        if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is a directory, so the artifact {} was not written over it", path.display(), f.path));
        }
        let tmp = path.with_file_name(format!(".{}.gruntas-{}", rel.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), gruntas_store::new_id()));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, if f.executable { 0o755 } else { 0o644 });
        use std::io::Write as _;
        let wrote = o.open(&tmp).and_then(|mut w| w.write_all(&f.bytes)).and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = wrote {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("write {}: {e}", path.display()));
        }
        written.push(f.path.clone());
    }
    Ok(written)
}

/// `result`'s artifacts as a result bundle for session `session`.
pub fn bundle(session: &str, artifacts: Vec<Untracked>) -> Bundle {
    Bundle { v: BUNDLE_V1, trust: None, session: session.to_string(), base: String::new(), subdir: String::new(), diff: Vec::new(), untracked: artifacts, transcript: None, commits: Vec::new(), prompt: String::new() }
}

/// The repository `dir` is in, normalised, for a learned size's kind
/// (FL16): its origin, else the directory.
fn origin_of(dir: &Path) -> String {
    gruntas_client::project::remote_url(dir).map_or_else(|| dir.display().to_string(), |(o, _)| o)
}

/// `command` run here (`Fleet::run_exec_local`) as on another machine: the
/// job packed from `cwd`'s state and applied in a fresh worktree of its
/// repository under `worktrees`, the command run there, its artifacts copied
/// into `cwd`'s working tree, and the worktree removed. `state`: the
/// checkout as it runs on it (`handoff::pack_own_job`).
pub fn local(cwd: &Path, command: &str, globs: &[String], worktrees: &Path, builds: Option<&crate::builds::Builds>, home: Option<&Path>, state: Option<&crate::worktree::frozen::Frozen>) -> Result<Local, String> {
    let id = gruntas_store::new_id();
    let job = handoff::pack_own_job(cwd, &id, command, false, state)?;
    let out = gruntas_api::git::query(cwd).and_then(|mut c| c.args(["rev-parse", "--show-toplevel"]).output()).map_err(|e| format!("git rev-parse: {e}"))?;
    let top = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let handoff::JobApplied { applied: handoff::Applied { worktree, held, cwd: dir }, .. } = handoff::apply_job(&job, &top, worktrees)?;
    let ran = run(command, &dir, builds, home, &origin_of(&top));
    let found = artifacts(&worktree.path, &dir, globs);
    let _ = crate::worktree::discard(&worktree);
    drop(held);
    let mut summary = ran.summary;
    let applied = match found.and_then(|files| copy_back(&bundle(&id, files), cwd)) {
        Ok(applied) => applied,
        Err(why) => {
            summary.push_str(&format!("\n\nIts artifacts did not come back: {why}"));
            Vec::new()
        }
    };
    Ok(Local { summary, peak_memory_bytes: ran.peak_memory_bytes, applied })
}

/// The synced session a command run for another machine logs its result
/// in (see the module's docs): registered by this machine, its lease held,
/// and renewed, until it is dropped.
pub struct Log {
    pub id: String,
    lease: std::sync::Arc<Lease>,
    writer: super::store::Writer,
    /// The session's log on this machine, when it has one.
    local: Option<crate::log::SessionLog>,
    /// The last event logged, which the next names as its parent.
    last: Option<String>,
}

/// The lease a run's session is written under.
struct Lease {
    api: std::sync::Arc<gruntas_api::Client>,
    session: String,
    device: String,
    env: &'static str,
    /// Its token and its fence. Held through a renewal, so nothing writes
    /// with a token being replaced, and none follows the release.
    held: std::sync::Mutex<(String, u64)>,
    stop: std::sync::atomic::AtomicBool,
}

impl Lease {
    /// Kept for `LEASE` more, or taken again when it lapsed meanwhile: the
    /// network was gone, or the machine slept. Nothing once given back.
    fn renew(&self) -> Result<(), gruntas_api::Error> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        if self.stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        let l = match self.api.renew_lease(&self.session, &self.device, &held.0, LEASE, self.env) {
            Err(e) if e.code() == "lease_stale" => self.api.acquire_lease(&self.session, &self.device, LEASE, self.env)?,
            other => other?,
        };
        // A renewal names no token: its holder has it.
        if !l.token.is_empty() {
            held.0 = l.token;
        }
        held.1 = l.fence;
        Ok(())
    }

    fn now(&self) -> (String, u64) {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Waits before a write is tried again, the lease renewed or taken
    /// again. False when no wait helps: the session is gone, or this device
    /// may not write. A lease held is waited for: it may be this device's
    /// own, whose token was lost with the answer that carried it.
    fn again(&self) -> bool {
        std::thread::sleep(Duration::from_secs(3));
        self.renew().err().is_none_or(|e| e.retryable() || e.code() == "lease_held")
    }

    /// A sealed bundle stored under the session, tried until `until`.
    fn put_transport(&self, sealed: &[u8], until: Instant) -> Result<gruntas_api::sync::Transport, gruntas_api::Error> {
        loop {
            match self.api.put_transport(&self.session, sealed, &self.now().0) {
                Err(e) if (e.retryable() || e.code() == "lease_stale") && Instant::now() < until && self.again() => {}
                other => return other,
            }
        }
    }
}

impl Log {
    /// A new session for a run of `command` in `cwd`, its root event stored.
    pub fn open(a: &super::announce::Announcer, signing: &gruntas_client::e2e::SigningKey, command: &str, cwd: &Path) -> Result<Log, String> {
        let title: String = format!("run: {}", command.lines().next().unwrap_or_default()).chars().take(80).collect();
        let made = super::fleet::register(a, signing, &title)?;
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let relay = gruntas_api::relay_env(&a.api.base_url, &env);
        let me = a.device.to_string();
        let lease = a.api.acquire_lease(&made.id, &me, LEASE, relay).map_err(|e| format!("{}: {}", e.code(), e.fix()))?;
        let writer = super::store::Writer::take_up(a.api.clone(), made.keys, &made.id, made.wrapped, made.index, lease.fence)?;
        let mut log = Log::held(a, made.id, lease, writer, None);
        log.push(LogBody::SessionStarted { cwd: cwd.display().to_string(), gruntas_version: env!("CARGO_PKG_VERSION").into(), protocol_version: crate::protocol::PROTOCOL_VERSION, parent_session_id: None, agent: None, attendance: Some(crate::protocol::Attendance::Unattended), started_by_session_id: None, fenced: false });
        log.flush()?;
        Ok(log)
    }

    /// The log of the session `id`, which a process of this machine's was
    /// killed in (OC08), taken up again to say how it ended: what it had
    /// logged here and not yet stored goes first.
    pub fn again(a: &super::announce::Announcer, sessions: &Path, id: &str) -> Result<Log, String> {
        let s = a.api.show_sync_session(id).map_err(|e| e.fix())?;
        let keys = super::store::open_session_key(&s, id, &a.keys, &a.chain, gruntas_client::session_record::Signer::EverHeld)?;
        let index = super::store::open_index(&keys, id, &s.sealed_index)?;
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let lease = a.api.acquire_lease(id, &a.device.to_string(), LEASE, gruntas_api::relay_env(&a.api.base_url, &env)).map_err(|e| format!("{}: {}", e.code(), e.fix()))?;
        let writer = super::store::Writer::take_up(a.api.clone(), keys, id, s.wrapped_key, index, lease.fence)?;
        let (local, events) = crate::log::SessionLog::open(sessions, id).map_err(|e| e.message().to_string())?;
        let stored = writer.stored_ids();
        let mut log = Log::held(a, id.to_string(), lease, writer, Some(local));
        for e in events.iter().filter(|e| !stored.contains(&e.id)) {
            log.writer.push(serde_json::to_value(e).map_err(|e| e.to_string())?);
        }
        Ok(log)
    }

    /// The session `id`, whose lease `got` is held, and renewed, until this
    /// is dropped.
    fn held(a: &super::announce::Announcer, id: String, got: gruntas_api::sync::Lease, writer: super::store::Writer, local: Option<crate::log::SessionLog>) -> Log {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let lease = std::sync::Arc::new(Lease {
            api: a.api.clone(),
            session: id.clone(),
            device: a.device.to_string(),
            env: gruntas_api::relay_env(&a.api.base_url, &env),
            held: std::sync::Mutex::new((got.token, got.fence)),
            stop: std::sync::atomic::AtomicBool::new(false),
        });
        // Renewed while the command runs, which may be hours.
        let l = lease.clone();
        let _ = std::thread::Builder::new().name("gruntas-run-lease".into()).spawn(move || {
            let (every, mut since) = (renew_every(), Instant::now());
            while !l.stop.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(250));
                if since.elapsed() < every {
                    continue;
                }
                since = Instant::now();
                if let Err(e) = l.renew() {
                    eprintln!("gruntas: a command's session could not be kept ({}); trying again", e.code());
                }
            }
        });
        Log { id, lease, writer, local, last: None }
    }

    fn push(&mut self, body: LogBody) {
        if let Some(local) = &mut self.local {
            match local.append(body) {
                Ok(e) => self.writer.push(serde_json::to_value(e).unwrap_or_default()),
                Err(e) => eprintln!("gruntas: a task's end was not logged here: {}", e.message()),
            }
            return;
        }
        let id = gruntas_store::new_id();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let ev = LogEvent { id: id.clone(), parent_id: self.last.replace(id), session_id: self.id.clone(), time_ms: at, body };
        if let Ok(v) = serde_json::to_value(ev) {
            self.writer.push(v);
        }
    }

    fn flush(&mut self) -> Result<(), String> {
        let (token, fence) = self.lease.now();
        self.writer.refence(fence)?;
        self.writer.flush(&token)
    }

    /// The run's answer logged, as a child's turn ends: its text, its time
    /// and peak memory, and its artifacts' transport, stored under this
    /// session, when there are any. Artifacts that cannot be stored are
    /// said in the text; the answer still comes back.
    pub fn finish(self, ran: &Ran, artifacts: Result<Vec<Untracked>, String>) -> Result<(), String> {
        let mut summary = ran.summary.clone();
        let until = Instant::now() + STORE_FOR;
        let stored = match artifacts {
            Ok(files) if files.is_empty() => None,
            Ok(files) => {
                let key: [u8; 32] = gruntas_client::e2e::random();
                let sealed = gruntas_client::e2e::seal_transport(&key, &crate::daemon::ws::uuid(&self.id), &bundle(&self.id, files).encode());
                match self.lease.put_transport(&sealed, until) {
                    Ok(t) => Some((t.slug, handoff::key_hex(&key))),
                    Err(e) => {
                        summary.push_str(&format!("\n\nIts artifacts did not come back: they could not be stored ({}): {}", e.code(), e.fix()));
                        None
                    }
                }
            }
            Err(why) => {
                summary.push_str(&format!("\n\nIts artifacts did not come back: {why}"));
                None
            }
        };
        let (transport, key) = stored.unzip();
        self.over(until, summary, (Usage::default(), ran.took, ran.peak_memory_bytes), |turn_id| LogBody::TaskResult { turn_id, transport, key, against: String::new(), denied: Vec::new(), error: None })
    }

    /// The end of a task that went on elsewhere (OC08), logged as its
    /// child's bridge logs one that ended here: `done`'s answer, and what
    /// its worktree now holds against the job's state.
    pub fn finish_task(self, task: &super::commands::TaskRun, done: &super::placement::Outcome) -> Result<(), String> {
        let until = Instant::now() + STORE_FOR;
        let stored = || -> Result<Option<(String, String)>, String> {
            let b = handoff::pack_result(Path::new(&task.worktree), &task.snapshot, &self.id)?;
            if b.diff.is_empty() && b.untracked.is_empty() {
                return Ok(None);
            }
            let key: [u8; 32] = gruntas_client::e2e::random();
            let sealed = gruntas_client::e2e::seal_transport(&key, &crate::daemon::ws::uuid(&self.id), &b.encode());
            let t = self.lease.put_transport(&sealed, until).map_err(|e| format!("the result could not be stored ({}): {}", e.code(), e.fix()))?;
            Ok(Some((t.slug, handoff::key_hex(&key))))
        };
        let (transport, key) = stored()?.unzip();
        let denied = task.denied.iter().chain(&done.denied).cloned().collect();
        let against = task.snapshot.clone();
        self.over(until, done.summary.clone(), (done.usage, Duration::ZERO, done.peak_memory_bytes), |turn_id| LogBody::TaskResult { turn_id, transport, key, against, denied, error: None })
    }

    /// A turn that ended logged: its answer `summary`, what it took, and
    /// its `result`, tried until `until`.
    fn over(mut self, until: Instant, summary: String, (usage, took, peak): (Usage, Duration, Option<u64>), result: impl FnOnce(String) -> LogBody) -> Result<(), String> {
        let turn_id = gruntas_store::new_id();
        self.push(LogBody::ItemCompleted { turn_id: turn_id.clone(), item_id: gruntas_store::new_id(), item: Item::AssistantText { text: summary } });
        self.push(LogBody::TurnCompleted { turn_id: turn_id.clone(), status: TurnStatus::Completed, usage, duration_ms: took.as_millis() as u64, reported_cost_usd: None, reported_tokens: None, error: None, peak_memory_bytes: peak });
        self.push(result(turn_id));
        // Tried again for a while: the answer is what the run was for.
        loop {
            match self.flush() {
                Ok(()) => return Ok(()),
                Err(_) if Instant::now() < until && self.lease.again() => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.lease.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.lease.api.release_lease(&self.id, &self.lease.now().0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch directory of the test's own, removed first.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-exec-{name}-{}-{}", std::process::id(), gruntas_store::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    /// FL25: the answer's first line says how the command ended, and the
    /// exit code reads back from it; a command killed has none.
    #[test]
    fn fl25_the_answer_names_the_exit_code() {
        assert_eq!(exit_code(&format!("{}\nok", ended_line(&Ended::Exited(3)))), Some(3));
        assert_eq!(exit_code(&ended_line(&Ended::Exited(0))), Some(0));
        assert_eq!(exit_code(&ended_line(&Ended::Signal(9))), None);
        assert_eq!(exit_code(&ended_line(&Ended::NotStarted("no bash".into()))), None);
    }

    /// FL25: the tail is the last 100 lines, without terminal escapes, a
    /// progress bar's carriage returns read as the line they redraw.
    #[test]
    fn fl25_the_tail_is_the_last_hundred_lines_in_plain_text() {
        let out: String = (1..=150).map(|n| format!("line {n}\n")).collect();
        let t = tail(out.as_bytes());
        assert_eq!(t.lines().count(), TAIL_LINES);
        assert!(t.starts_with("line 51\n") && t.ends_with("line 150"), "{t}");
        assert_eq!(tail(b"\x1b[31mFAILED\x1b[0m a\r\n10%\r50%\r100%\ndone\x07\n"), "FAILED a\n100%\ndone");
        assert!(tail(&vec![b'x'; 100_000]).len() <= TAIL_BYTES + 3);
    }

    /// FL25: artifact globs stay inside the working directory.
    #[test]
    fn fl25_artifact_globs_stay_inside_the_working_directory() {
        assert!(check_artifacts(&["target/nextest/junit.xml".into(), "coverage/**".into(), "*.log".into()]).is_ok());
        for bad in ["/etc/passwd", "../other/x", "a/../../b", "~/x", "", "{a,b"] {
            assert!(check_artifacts(&[bad.to_string()]).is_err(), "{bad}");
        }
        assert_eq!(walk_root("target/nextest/*.xml"), PathBuf::from("target/nextest"));
        assert_eq!(walk_root("coverage/**"), PathBuf::from("coverage"));
        assert_eq!(walk_root("*.log"), PathBuf::new());
        assert_eq!(walk_root("**/junit.xml"), PathBuf::new());
    }

    /// FL25: only the files the globs name are taken, gitignored ones too,
    /// never a link, nor anything in `.git` or a fenced directory; paths
    /// are from the repository's top.
    #[test]
    fn fl25_artifacts_are_the_named_files_alone() {
        let tmp = scratch("artifacts");
        let top = tmp.as_path();
        let dir = top.join("app");
        for f in ["app/target/junit.xml", "app/target/debug/big.bin", "app/src/main.rs", "app/.claude/settings.json", "app/.git/config", "app/report.log"] {
            std::fs::create_dir_all(top.join(f).parent().unwrap()).unwrap();
            std::fs::write(top.join(f), f).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", dir.join("target/link.xml")).unwrap();
        let got = artifacts(top, &dir, &["target/*.xml".into(), "*.log".into(), "*.json".into()]).unwrap();
        let paths: Vec<&str> = got.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["app/report.log", "app/target/junit.xml"]);
        assert_eq!(got[1].bytes, b"app/target/junit.xml");
    }

    /// FL25: artifacts are written into the caller's tree at their paths,
    /// over a file that is there, and never outside it or through a link.
    #[test]
    fn fl25_copy_back_writes_inside_the_tree_alone() {
        let tmp = scratch("copy");
        let top = tmp.join("repo");
        std::fs::create_dir_all(&top).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&top).args(args).output().unwrap().status.success());
        git(&["init", "-q"]);
        std::fs::create_dir_all(top.join("target")).unwrap();
        std::fs::write(top.join("target/junit.xml"), "old").unwrap();
        let file = |path: &str| Untracked { path: path.into(), executable: false, bytes: b"new".to_vec() };
        let wrote = copy_back(&bundle("s", vec![file("target/junit.xml"), file("out/a.txt")]), &top).unwrap();
        assert_eq!(wrote, ["target/junit.xml", "out/a.txt"]);
        assert_eq!(std::fs::read_to_string(top.join("target/junit.xml")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(top.join("out/a.txt")).unwrap(), "new");
        for bad in ["../escape", "/abs", ".git/hooks/pre-commit", ".claude/settings.json"] {
            assert!(copy_back(&bundle("s", vec![file(bad)]), &top).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            let outside = tmp.join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, top.join("linked")).unwrap();
            assert!(copy_back(&bundle("s", vec![file("linked/x")]), &top).is_err());
            assert!(!outside.join("x").exists());
        }
    }

    /// FL25: a command runs in its directory, and its answer is its exit
    /// code and its output's end, with its peak memory where measured.
    #[test]
    #[cfg(unix)]
    fn fl25_a_command_runs_and_answers() {
        let tmp = scratch("run");
        std::fs::write(tmp.join("marker"), "here").unwrap();
        let ran = run("cat marker; echo; echo to-stderr >&2; exit 4", &tmp, None, None, "github.com/acme/app");
        assert_eq!(exit_code(&ran.summary), Some(4), "{}", ran.summary);
        assert!(ran.summary.contains("here") && ran.summary.contains("to-stderr"), "{}", ran.summary);
    }
}
