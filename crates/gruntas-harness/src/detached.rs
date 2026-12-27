//! Tasks in processes of their own (OC07): a task another machine handed
//! this one, a delegated task that runs here and a backlog task's runner
//! each run in a `gruntas` started for that one task, never in the server
//! or in the agent's session that asked for it. Stopping, restarting or
//! killing either leaves the task running, and the next server finds it
//! again.
//!
//! **Out of the server's reach.** A service manager stops a service with
//! every process in its control group, however far each has detached
//! itself, so on Linux a task is started in a transient user scope of its
//! own (`systemd-run --user --scope`, `scoped`): a control group beside the
//! server's, which the server's end does not touch. Where there is no user
//! manager (a container, a server started from cron) a session of its own
//! is enough, as nothing stops a control group there; so it is on macOS,
//! where launchd ends only its job's process group. A scope that cannot be
//! had starts the task without one, and says so. The scope ends with the
//! task (`end_unit`), and what its commands left in the background with it;
//! where there is none, nothing holds those, and they run on.
//!
//! **Killed before the server.** On Linux a task's processes offer
//! themselves to the kernel's out-of-memory killer first
//! (`yield_memory`): a build that takes too much is what goes, not the
//! server that would say so.
//!
//! **The record.** Each has a directory, `tasks/<id>/` in gruntas's home:
//! `record.json` (`Record`), what it is and how it ended; `live`, locked by
//! the process for its whole life, so that it lives is the lock held,
//! whatever killed it and whoever has its pid since (`alive`); the request
//! it was started with, removed once read; and its answer, its result and
//! its output. The id is the command's that asked for it, so a command
//! delivered again to a restarted server finds its task under way rather
//! than starting a second (`hand_over`).
//!
//! **Followed.** The server reads the records as it starts and every
//! `EVERY` (`follow`): a task whose process is gone with no end recorded is
//! `Lost`, said to the session that asked for it and, for a backlog task,
//! in the backlog. What is asked of the task's own session (`ping`, an
//! interrupt, a message) goes to the task's own socket (`socket_of`).

use crate::protocol::{BudgetLimits, ModelRef, PermissionMode};
use gruntas_client::host_command::{session_id_shaped, ExecTask, HostAnswer, RunTask};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The directory of the tasks' own, in gruntas's home.
pub const DIR: &str = "tasks";
const RECORD: &str = "record.json";
const LIVE: &str = "live";
const REQUEST: &str = "request.json";
const ANSWER: &str = "answer.json";
const RESULT: &str = "result.json";
const LOG: &str = "log";

/// How often the server looks for a task whose process is gone: well
/// inside the minute it has to say so.
pub const EVERY: Duration = Duration::from_secs(10);
/// How long a process just started has to take its record up.
pub const START_WAIT: Duration = Duration::from_secs(30);
/// How long an ended task's record is kept, and how many at most.
const KEPT_MS: i64 = 7 * 24 * 3_600_000;
const MOST_KEPT: usize = 200;
/// How readily the kernel kills a task's processes when memory runs short:
/// from -1000, never, to 1000, first. A user's services run at 200.
const OOM_SCORE: i32 = 500;

/// What a task's process was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A `run` from another of the person's machines.
    Run,
    /// An `exec` from one.
    Exec,
    /// A delegated task placed on this machine.
    Local,
    /// The runner of a backlog task, whose id is the record's.
    Backlog,
}

/// How a task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum How {
    /// Its process ended by itself. What its work came to is its result's
    /// to say.
    Over,
    /// Its process went with nothing said.
    Lost,
    /// The person, or the session that asked, stopped it.
    Canceled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ended {
    pub at_ms: i64,
    pub how: How,
    /// Why, for one lost.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// One task, as its directory keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    /// A few words, shown to the person.
    pub description: String,
    pub started_ms: i64,
    /// The process, once it took the record up: for the person to read.
    /// Whether it runs is `alive`'s to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The session on this machine that asked for it, told when it is lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The session the task runs in, once it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The socket its process answers for that session on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// Why it has not begun: this machine has no room for it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

impl Record {
    pub fn new(id: &str, kind: Kind, description: &str) -> Record {
        let description = description.lines().next().unwrap_or_default().chars().take(80).collect();
        Record { id: id.into(), kind, description, started_ms: now_ms(), pid: None, asked_by: None, session: None, socket: None, waiting: None, ended: None }
    }
}

/// What a task's process is asked to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Work {
    /// `host`: this machine's name, as its answers say it.
    Run { host: String, task: RunTask },
    Exec { host: String, task: ExecTask },
    Local(Local),
}

/// A delegated task placed here, as its process runs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Local {
    pub prompt: String,
    pub model: ModelRef,
    /// The mode it was asked to run in; none: this machine's own.
    pub mode: Option<PermissionMode>,
    pub budget: BudgetLimits,
    pub cwd: PathBuf,
    /// The uncommitted changes that are its asker's own (`crate::own`);
    /// none: all of them.
    pub only: Option<Vec<String>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The directory of the task `id` in `home`: none for an id that is no
/// name for one.
pub fn dir(home: &Path, id: &str) -> Option<PathBuf> {
    session_id_shaped(id).then(|| home.join(DIR).join(id))
}

/// `rec`'s directory made in `home` with it, and `work` beside it for its
/// process to read: the directory, and whether it was made now. One that is
/// there already is left as it is.
pub fn create(home: &Path, rec: &Record, work: Option<&Work>) -> Result<(PathBuf, bool), String> {
    let dir = dir(home, &rec.id).ok_or_else(|| format!("{:?} is no task id", rec.id))?;
    let root = home.join(DIR);
    let failed = |e: std::io::Error| format!("{} could not be made: {e}", dir.display());
    gruntas_api::home::make(&root)?;
    use std::os::unix::fs::DirBuilderExt as _;
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok((dir, false)),
        Err(e) => return Err(failed(e)),
    }
    // The request first: a record is a task to be followed.
    if let Some(w) = work {
        write(&dir, REQUEST, w)?;
    }
    write(&dir, RECORD, rec)?;
    Ok((dir, true))
}

fn write<T: Serialize>(dir: &Path, file: &str, v: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    crate::daemon::registry::write_private(dir, file, &bytes).map_err(|e| format!("{} could not be written: {e}", dir.join(file).display()))
}

fn load<T: serde::de::DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(dir.join(file)).ok()?).ok()
}

/// The record in `dir`.
pub fn read(dir: &Path) -> Option<Record> {
    load(dir, RECORD)
}

/// The record in `dir` changed by `f`, one writer at a time: the task's own
/// process and the server both write it.
pub fn update(dir: &Path, f: impl FnOnce(&mut Record)) -> Result<(), String> {
    let _one = crate::usage::lock(&dir.join("record.lock"))?;
    let mut rec = read(dir).ok_or_else(|| format!("{} holds no task", dir.display()))?;
    f(&mut rec);
    write(dir, RECORD, &rec)
}

/// Every task in `home`, oldest first.
pub fn all(home: &Path) -> Vec<(PathBuf, Record)> {
    let Ok(entries) = std::fs::read_dir(home.join(DIR)) else { return Vec::new() };
    let mut out: Vec<(PathBuf, Record)> = entries.flatten().filter_map(|e| read(&e.path()).map(|r| (e.path(), r))).collect();
    out.sort_by(|a, b| a.1.started_ms.cmp(&b.1.started_ms).then_with(|| a.1.id.cmp(&b.1.id)));
    out
}

/// A task's record held by the process that runs it, for as long as this
/// lives: the kernel lets the lock go with the process, however it ends.
pub struct Live {
    _lock: std::fs::File,
    dir: PathBuf,
}

impl Live {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Its end, said before the lock is let go. The process's last act:
    /// what its commands left running in its scope is stopped with it, as
    /// nothing else would (`end_unit`).
    pub fn end(self) {
        let _ = update(&self.dir, |r| {
            r.waiting = None;
            r.ended.get_or_insert(Ended { at_ms: now_ms(), how: How::Over, why: String::new() });
        });
        let dir = self.dir.clone();
        drop(self);
        // Not waited for: this process is in that scope too.
        end_unit(&dir, &["--no-block"]);
    }
}

/// This process takes the record in `dir` up; refused when another has it.
pub fn claim(dir: &Path) -> Result<Live, String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = dir.join(LIVE);
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Tried for a moment: `alive` holds the lock for an instant as it looks.
    let mut tries = 0;
    while let Err(e) = file.try_lock() {
        tries += 1;
        if tries > 20 {
            return Err(format!("another process runs the task in {}: {e}", dir.display()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    update(dir, |r| r.pid = Some(std::process::id()))?;
    Ok(Live { _lock: file, dir: dir.to_path_buf() })
}

/// The request in `dir`, read once: it names the key its job is sealed
/// with, which nothing needs again.
pub fn take_work(dir: &Path) -> Result<Work, String> {
    let work = load(dir, REQUEST).ok_or_else(|| format!("{} holds no request a task's process can read", dir.display()))?;
    let _ = std::fs::remove_file(dir.join(REQUEST));
    Ok(work)
}

/// Whether a process runs the task in `dir` now.
pub fn alive(dir: &Path) -> bool {
    match std::fs::OpenOptions::new().write(true).open(dir.join(LIVE)) {
        Ok(f) => matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        Err(_) => false,
    }
}

/// Whether the task of `rec`, in `dir`, has no process any more and said no
/// end: one just started has `START_WAIT` to take its record up.
pub fn gone(dir: &Path, rec: &Record, now_ms: i64) -> bool {
    let starting = rec.pid.is_none() && now_ms.saturating_sub(rec.started_ms) < START_WAIT.as_millis() as i64;
    // Read again once the lock is seen free: a process says its end before
    // it lets go.
    rec.ended.is_none() && !starting && !alive(dir) && read(dir).is_some_and(|r| r.ended.is_none())
}

/// The task that runs `session` in `home`, and where it is.
pub fn of_session(home: &Path, session: &str) -> Option<(PathBuf, Record)> {
    all(home).into_iter().rev().find(|(_, r)| r.session.as_deref() == Some(session))
}

/// The socket to reach `session` on when a task's own process runs it; none
/// for the server's own sessions.
pub fn socket_of(home: Option<&Path>, session: &str) -> Option<PathBuf> {
    let (dir, rec) = of_session(home?, session)?;
    rec.socket.filter(|_| alive(&dir))
}

/// The directory under the server's that tasks' own sockets are in: short,
/// as a socket's path must be.
const SOCKETS: &str = "t";

/// Where the task in `dir` listens, in a directory of its own under the
/// server's directory `server`, made now: what a daemon keeps beside its
/// socket is then the task's, never the server's.
pub fn socket(server: &Path, dir: &Path) -> Result<PathBuf, String> {
    let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // The end of an id is random; its start is a time, or may be.
    let own = server.join(SOCKETS).join(id.rsplit('-').next().unwrap_or(&id));
    gruntas_api::home::make(&server.join(SOCKETS))?;
    gruntas_api::home::make(&own)?;
    let path = own.join("s");
    if path.as_os_str().len() > crate::daemon::SOCKET_PATH_MAX {
        return Err(format!("{} is too long for a unix socket. Set XDG_RUNTIME_DIR to a shorter directory", path.display()));
    }
    Ok(path)
}

/// The directory `socket` made, gone with all its daemon kept there.
pub fn drop_socket(path: &Path) {
    if let Some(own) = path.parent().filter(|d| d.parent().and_then(Path::file_name).is_some_and(|n| n == SOCKETS)) {
        let _ = std::fs::remove_dir_all(own);
    }
}

/// What another machine that follows `session` is told of its process: that
/// it serves, or that it is gone. None when no task's process ran it.
pub fn serving(home: Option<&Path>, session: &str) -> Option<bool> {
    of_session(home?, session).map(|(dir, _)| alive(&dir))
}

// ---- Starting one ----

/// Whether a task can be given a control group of its own here, from what
/// the machine shows (`memcap::seen`): on Linux, with a systemd user
/// manager to make a scope. It needs no memory controller, as a capped one
/// does.
pub fn scoped(seen: &crate::memcap::Seen) -> bool {
    seen.os == "linux" && !seen.container && seen.unified && seen.user_controllers.is_some() && seen.systemd_run
}

/// The scope a task runs in.
pub fn unit(id: &str) -> String {
    format!("gruntas-task-{id}")
}

/// How a task's process is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// In a scope that goes on when one process in it is killed for want of
    /// memory: a compiler that took too much fails its build, and the agent
    /// that ran it reads why.
    Kept,
    /// In a scope, with nothing said of that: systemd before 253 does not
    /// know the setting for a scope, and does the same without it.
    Plain,
    /// In none.
    None,
}

/// The command line that runs `argv` for the task `id`, as `scope` says.
pub fn command_line(argv: &[String], id: &str, scope: Scope) -> Vec<String> {
    if scope == Scope::None {
        return argv.to_vec();
    }
    let mut v: Vec<String> = ["systemd-run", "--user", "--scope", "--quiet"].iter().map(|s| s.to_string()).collect();
    v.push(format!("--unit={}", unit(id)));
    if scope == Scope::Kept {
        v.extend(["-p".to_string(), "OOMPolicy=continue".into()]);
    }
    v.push("--".into());
    v.extend(argv.iter().cloned());
    v
}

/// Starts tasks' processes from this gruntas's binary.
#[derive(Debug, Clone)]
pub struct Starter {
    /// The `gruntas` that runs them.
    pub exe: PathBuf,
    /// gruntas's home, which the records are in.
    pub home: PathBuf,
    /// Each in a scope of its own (`scoped`).
    pub scope: bool,
}

impl Starter {
    pub fn new(exe: PathBuf, home: PathBuf) -> Starter {
        Starter { exe, home, scope: scoped(&crate::memcap::seen()) }
    }

    /// `gruntas <args>` started in `cwd` for the task in `dir`, and waited
    /// for until it took the record up. A scope that does not start is done
    /// without.
    pub fn start(&self, dir: &Path, args: &[&str], cwd: &Path) -> Result<(), String> {
        if self.scope {
            let tried = self.start_with(dir, args, cwd, Scope::Kept).or_else(|_| self.start_with(dir, args, cwd, Scope::Plain));
            let Err(e) = tried else { return Ok(()) };
            eprintln!("gruntas: task {} has no scope of its own ({e}): it is started without one, so stopping the server's service stops it too", dir.file_name().unwrap_or_default().to_string_lossy());
        }
        self.start_with(dir, args, cwd, Scope::None)
    }

    fn start_with(&self, dir: &Path, args: &[&str], cwd: &Path, scope: Scope) -> Result<(), String> {
        let id = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let argv: Vec<String> = std::iter::once(self.exe.display().to_string()).chain(args.iter().map(|a| a.to_string())).collect();
        let line = command_line(&argv, &id, scope);
        let rest: Vec<&str> = line[1..].iter().map(String::as_str).collect();
        let mut child = crate::daemon::spawn_detached_in(Path::new(&line[0]), &rest, cwd, &dir.join(LOG))?;
        let until = Instant::now() + START_WAIT;
        loop {
            if read(dir).is_some_and(|r| r.pid.is_some()) {
                // Reaped when it ends, which may be hours from now.
                let _ = std::thread::Builder::new().name("gruntas-task".into()).spawn(move || child.wait());
                return Ok(());
            }
            if let Ok(Some(status)) = child.try_wait() {
                // It may have taken the record up and ended between the two.
                if read(dir).is_some_and(|r| r.pid.is_some()) {
                    return Ok(());
                }
                return Err(format!("its process ended before it began ({status}): {}", last_said(dir)));
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("its process did not begin within {} s", START_WAIT.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The last line of a task's output, for the reason it did not start.
fn last_said(dir: &Path) -> String {
    let log = std::fs::read(dir.join(LOG)).unwrap_or_default();
    let text = String::from_utf8_lossy(&log[log.len().saturating_sub(4096)..]).into_owned();
    text.lines().map(str::trim).rfind(|l| !l.is_empty()).map_or_else(|| "it said nothing".into(), |l| l.chars().take(300).collect())
}

/// This process, and what it starts, offered to the kernel's out-of-memory
/// killer before the server (Linux; a process may always raise its own).
pub fn yield_memory() {
    #[cfg(target_os = "linux")]
    {
        let path = "/proc/self/oom_score_adj";
        let now = std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let _ = std::fs::write(path, oom_score(now).to_string());
    }
}

/// The score a task's process takes, from the one it was started with:
/// never lower, which only root may set.
pub fn oom_score(now: i32) -> i32 {
    now.max(OOM_SCORE)
}

/// The runner of the backlog task `task` started in `cwd` (`gruntas backlog
/// run <task> [<instance>]`), as a task of its own: `asked_by`, the session
/// here that queued it, is told when it is lost. One let go here before may
/// be started again.
pub fn start_runner(s: &Starter, task: &str, description: &str, asked_by: Option<String>, instance: Option<&str>, cwd: &Path) -> Result<(), String> {
    let rec = Record { asked_by, ..Record::new(task, Kind::Backlog, description) };
    let (mut dir, fresh) = create(&s.home, &rec, None)?;
    if !fresh {
        if alive(&dir) {
            return Err("it already runs on this machine".into());
        }
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        dir = create(&s.home, &rec, None)?.0;
    }
    let args: Vec<&str> = ["backlog", "run", task].into_iter().chain(instance).collect();
    s.start(&dir, &args, cwd).inspect_err(|e| {
        lose(&dir, &format!("it did not start: {e}"));
    })
}

// ---- A task another machine sent ----

/// The task `work` that the command `id` asked for, handed to a process of
/// its own, and its answer told once there is one. The command delivered
/// again (the server restarted before it answered) finds the task started
/// and is told the same.
pub fn hand_over(s: &Starter, id: &str, work: &Work, tell: &dyn Fn(HostAnswer)) {
    let failed = |why: String| tell(HostAnswer::refused("host_failed", format!("the task could not be given a process of its own: {why}")));
    let rec = match work {
        Work::Run { .. } => Record::new(id, Kind::Run, "a task from another machine"),
        Work::Exec { .. } => Record::new(id, Kind::Exec, "a command from another machine"),
        Work::Local(_) => return failed("it is this machine's own".into()),
    };
    let (dir, fresh) = match create(&s.home, &rec, Some(work)) {
        Ok(d) => d,
        Err(e) => return failed(e),
    };
    if fresh && let Err(e) = s.start(&dir, &["host", "task", id], Path::new("/")) {
        lose(&dir, &format!("it did not start: {e}"));
        return failed(e);
    }
    loop {
        if let Some(a) = answer(&dir) {
            return tell(a);
        }
        let over = read(&dir).is_none_or(|r| r.ended.is_some() || gone(&dir, &r, now_ms()));
        if over {
            // Said between the two reads.
            return match answer(&dir) {
                Some(a) => tell(a),
                None => failed(format!("it ended without an answer: {}", last_said(&dir))),
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The answer the task in `dir` gives the machine that sent it: the first
/// is the one kept.
pub fn keep_answer(dir: &Path, a: &HostAnswer) {
    if let HostAnswer::Started { session_id } = a {
        let _ = update(dir, |r| r.session = Some(session_id.clone()));
    }
    if answer(dir).is_none()
        && let Err(e) = write(dir, ANSWER, a)
    {
        eprintln!("gruntas: a task's answer was not kept: {e}");
    }
}

fn answer(dir: &Path) -> Option<HostAnswer> {
    load(dir, ANSWER)
}

/// What a task placed here came to, kept for whoever asked for it to read,
/// that session or a later one.
pub fn keep_result<T: Serialize>(dir: &Path, r: &T) -> Result<(), String> {
    write(dir, RESULT, r)
}

/// The result kept in `dir`.
pub fn result<T: serde::de::DeserializeOwned>(dir: &Path) -> Option<T> {
    load(dir, RESULT)
}

// ---- Following ----

/// The task in `dir` ended lost, saying `why`; whether this said it, and
/// not another before it.
fn lose(dir: &Path, why: &str) -> bool {
    let mut said = false;
    let _ = update(dir, |r| {
        if r.ended.is_none() {
            r.ended = Some(Ended { at_ms: now_ms(), how: How::Lost, why: why.into() });
            said = true;
        }
    });
    drop_request(dir);
    said
}

/// The request of a task that ended before its process read it, removed: it
/// names the key its job is sealed with, and the record is kept for days.
fn drop_request(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(REQUEST));
}

/// The task in `dir` stopped: its process and all it started asked to end,
/// and recorded canceled.
pub fn stop(dir: &Path) {
    let Some(rec) = read(dir) else { return };
    let _ = update(dir, |r| {
        r.ended.get_or_insert(Ended { at_ms: now_ms(), how: How::Canceled, why: String::new() });
    });
    drop_request(dir);
    if !alive(dir) {
        return;
    }
    end_unit(dir, &[]);
    if let Some(pid) = rec.pid.and_then(|p| libc::pid_t::try_from(p).ok()).filter(|p| *p > 1) {
        // SAFETY: signals the group of a process seen alive just now by the
        // lock it holds; it leads its own session, so the group is its own.
        unsafe { libc::kill(-pid, libc::SIGTERM) };
    }
}

/// What is left in the scope of the task in `dir` stopped (`systemctl
/// --user stop`, with `how`): the backend a killed process leaves behind
/// goes on working for nobody, and so does what a finished one's commands
/// left in the background. Nothing where it had no scope, on macOS or with
/// no user manager: there what they left runs on. Nor where the server is in
/// it, started by a gruntas the task ran: it is every session's here.
fn end_unit(dir: &Path, how: &[&str]) {
    let (true, Some(id)) = (cfg!(target_os = "linux"), dir.file_name().map(|n| n.to_string_lossy().into_owned())) else { return };
    let server = dir.ancestors().nth(2).and_then(crate::daemon::state::read).and_then(|s| s.pid);
    if server.and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()).is_some_and(|c| in_unit(&c, &id)) {
        return;
    }
    let _ = std::process::Command::new("systemctl").arg("--user").arg("stop").args(how).arg(format!("{}.scope", unit(&id))).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

/// Whether a process whose `/proc/<pid>/cgroup` reads `cgroup` is in the
/// scope of the task `id`, or below it.
fn in_unit(cgroup: &str, id: &str) -> bool {
    let scope = format!("{}.scope", unit(id));
    cgroup.lines().any(|l| l.split('/').any(|part| part == scope))
}

/// Why the process of the task `id` is gone, as well as can be told.
fn why_gone(id: &str) -> String {
    let oom = cfg!(target_os = "linux") && crate::memcap::was_capped(&unit(id));
    if oom { "its process was killed when the machine's memory ran out".into() } else { "its process is gone: it was killed, or the machine restarted".into() }
}

/// One look at the tasks in `home`: each whose process is gone with no end
/// said is recorded lost, and told `lost` once, whoever looks. Then the
/// old ended ones are let go.
pub fn sweep(home: &Path, now_ms: i64, lost: &dyn Fn(&Record)) {
    let tasks = all(home);
    for (dir, rec) in &tasks {
        if gone(dir, rec, now_ms) && lose(dir, &why_gone(&rec.id)) {
            end_unit(dir, &[]);
            rec.socket.iter().for_each(|s| drop_socket(s));
            if let Some(r) = read(dir) {
                lost(&r);
            }
        }
    }
    let ended: Vec<&(PathBuf, Record)> = tasks.iter().filter(|(_, r)| r.ended.is_some()).collect();
    let over = ended.len().saturating_sub(MOST_KEPT);
    for (n, (dir, r)) in ended.iter().enumerate() {
        if n < over || r.ended.as_ref().is_some_and(|e| now_ms.saturating_sub(e.at_ms) > KEPT_MS) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// How a lost task is said to the session that asked for it.
pub fn lost_line(r: &Record) -> String {
    let why = r.ended.as_ref().map(|e| e.why.as_str()).filter(|w| !w.is_empty()).unwrap_or("its process is gone");
    format!("Task {} ({}) was lost: {why}. It did not finish, and nothing of it landed here.", r.id, r.description)
}

/// Follows the tasks in `home` for the server whose directory is `daemon`,
/// on a thread of its own, until the process ends: those an earlier server
/// left running are named, then every `EVERY` one whose process is gone is
/// recorded lost and said to the session here that asked for it. The
/// backlog is every machine's to read, so `settle` says there which of this
/// machine's tasks have no process: once as the server starts, since they
/// may have gone with the last one or with the machine, and whenever a
/// runner is lost; again until it could (it answers whether it did).
pub fn follow(home: PathBuf, daemon: PathBuf, settle: Box<dyn Fn() -> bool + Send>) {
    let run = move || {
        let found: Vec<String> = all(&home).iter().filter(|(d, r)| r.ended.is_none() && alive(d)).map(|(_, r)| r.id.clone()).collect();
        if !found.is_empty() {
            eprintln!("gruntas: following {} task{} started before this server: {}", found.len(), if found.len() == 1 { "" } else { "s" }, found.join(", "));
        }
        let owed = std::cell::Cell::new(true);
        let mut wait = EVERY;
        let mut next = Instant::now();
        loop {
            sweep(&home, now_ms(), &|r| {
                eprintln!("gruntas: {}", lost_line(r));
                if let Some(s) = &r.asked_by {
                    let _ = crate::sync::god::inbox::notify(&daemon, s, &lost_line(r));
                }
                owed.set(owed.get() || r.kind == Kind::Backlog);
            });
            if owed.get() && Instant::now() >= next {
                // A registry not reached is asked again, less and less often.
                if settle() {
                    owed.set(false);
                    wait = EVERY;
                } else {
                    next = Instant::now() + wait;
                    wait = (wait * 2).min(Duration::from_secs(300));
                }
            }
            std::thread::sleep(EVERY);
        }
    };
    if let Err(e) = std::thread::Builder::new().name("gruntas-tasks".into()).spawn(run) {
        eprintln!("gruntas: tasks in processes of their own are not followed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-detached-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The process that held `live` gone, its lock with it. Another test's
    /// child, forked while it was held, has the lock too until it execs.
    fn killed(live: Live) {
        let dir = live.dir().to_path_buf();
        drop(live);
        let until = Instant::now() + Duration::from_secs(5);
        while alive(&dir) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// OC07: on Linux with a user manager a task runs in a scope of its own,
    /// so the server's control group is not its; anywhere else, plainly.
    #[test]
    fn oc07_a_task_runs_in_a_scope_beside_the_servers() {
        let linux = crate::memcap::Seen { os: "linux", container: false, unified: true, user_controllers: Some("cpu pids\n".into()), systemd_run: true };
        assert!(scoped(&linux), "with no memory controller too: a scope is all it needs");
        for no in [crate::memcap::Seen { container: true, ..linux.clone() }, crate::memcap::Seen { user_controllers: None, ..linux.clone() }, crate::memcap::Seen { systemd_run: false, ..linux.clone() }, crate::memcap::Seen { os: "macos", ..linux }] {
            assert!(!scoped(&no), "{no:?}");
        }
        let argv = vec!["/bin/gruntas".to_string(), "host".into(), "task".into(), "t".into()];
        assert_eq!(command_line(&argv, "t", Scope::Kept).join(" "), "systemd-run --user --scope --quiet --unit=gruntas-task-t -p OOMPolicy=continue -- /bin/gruntas host task t");
        assert_eq!(command_line(&argv, "t", Scope::Plain).join(" "), "systemd-run --user --scope --quiet --unit=gruntas-task-t -- /bin/gruntas host task t");
        assert_eq!(command_line(&argv, "t", Scope::None), argv);
    }

    /// OC07: a task's processes are offered to the out-of-memory killer
    /// before a user's services, never made harder to kill.
    #[test]
    fn oc07_a_task_is_killed_before_the_server() {
        assert_eq!((oom_score(0), oom_score(200), oom_score(900)), (500, 500, 900));
    }

    /// OC07: a task whose process is killed reads as lost at the next look,
    /// once, saying why; one that runs, one just started and one that said
    /// its end do not.
    #[test]
    fn oc07_a_task_whose_process_is_gone_is_lost_once() {
        let home = home("lost");
        let make = |started_ms: i64| {
            let id = gruntas_store::new_id();
            let rec = Record { started_ms, asked_by: Some("s".into()), ..Record::new(&id, Kind::Local, "tidy\nthe docs") };
            create(&home, &rec, None).unwrap().0
        };
        let now = now_ms();
        let (running, starting, never, over) = (make(now), make(now), make(now - 60_000), make(now));
        let held = claim(&running).unwrap();
        assert!(alive(&running) && claim(&running).is_err(), "one process a task");
        claim(&over).unwrap().end();
        let lost = std::cell::RefCell::new(Vec::new());
        let look = |at: i64| sweep(&home, at, &|r| lost.borrow_mut().push(r.id.clone()));
        look(now);
        let id = |d: &Path| read(d).unwrap().id;
        assert_eq!(*lost.borrow(), [id(&never)], "the one that never began");
        // Its process killed: the lock goes with it, and nothing is said.
        killed(held);
        look(now);
        look(now);
        assert_eq!(*lost.borrow(), [id(&never), id(&running)], "said once each");
        let r = read(&running).unwrap();
        assert_eq!(r.ended.as_ref().map(|e| e.how), Some(How::Lost));
        assert!(lost_line(&r).starts_with(&format!("Task {} (tidy) was lost: its process is gone", r.id)), "{}", lost_line(&r));
        assert_eq!(read(&starting).unwrap().ended, None, "one just started has time to");
        assert_eq!(read(&over).unwrap().ended.map(|e| e.how), Some(How::Over));
        const { assert!(EVERY.as_secs() < 60) };
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC07: a session a task's process runs is reached on that process's
    /// socket while it lives, and is said gone once it is not.
    #[test]
    fn oc07_a_tasks_session_is_reached_in_its_own_process() {
        let home = home("session");
        let id = gruntas_store::new_id();
        let (dir, fresh) = create(&home, &Record::new(&id, Kind::Run, "x"), None).unwrap();
        assert!(fresh && !create(&home, &Record::new(&id, Kind::Run, "again"), None).unwrap().1, "the command delivered again finds it");
        let live = claim(&dir).unwrap();
        update(&dir, |r| r.socket = Some("/run/t.sock".into())).unwrap();
        keep_answer(&dir, &HostAnswer::Started { session_id: "s-1".into() });
        keep_answer(&dir, &HostAnswer::refused("late", "a second answer"));
        assert_eq!(answer(&dir), Some(HostAnswer::Started { session_id: "s-1".into() }));
        assert_eq!((serving(Some(&home), "s-1"), serving(Some(&home), "other")), (Some(true), None));
        assert_eq!(socket_of(Some(&home), "s-1"), Some("/run/t.sock".into()));
        killed(live);
        assert_eq!((serving(Some(&home), "s-1"), socket_of(Some(&home), "s-1")), (Some(false), None));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC07: a process that ends before it takes its record up is a start
    /// that failed, with what it said; a scope that cannot be had is done
    /// without. A process that took it up outlives its starter's wait.
    #[test]
    fn oc07_a_process_that_does_not_begin_is_said() {
        let home = home("start");
        let script = home.join("fake");
        std::fs::write(&script, "#!/bin/sh\necho 'no such task' >&2\nexit 3\n").unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s = Starter { exe: script, home: home.clone(), scope: false };
        let id = gruntas_store::new_id();
        let work = Work::Exec { host: "desk".into(), task: serde_json::from_value(serde_json::json!({"origin": "o", "job": {"session": "s", "transport": "t", "key": "k"}, "requestedBy": "d", "notAfterMs": 1})).unwrap() };
        let told = std::cell::RefCell::new(Vec::new());
        hand_over(&s, &id, &work, &|a| told.borrow_mut().push(a));
        assert!(matches!(&told.borrow()[..], [HostAnswer::Refused { code, message }] if code == "host_failed" && message.contains("no such task")), "{told:?}");
        assert_eq!(read(&dir(&home, &id).unwrap()).unwrap().ended.map(|e| e.how), Some(How::Lost));
        // The key its job is sealed with does not stay with its record, nor
        // with one stopped before its process read it.
        assert!(take_work(&dir(&home, &id).unwrap()).is_err());
        let stopped = create(&home, &Record::new(&gruntas_store::new_id(), Kind::Run, "x"), Some(&work)).unwrap().0;
        stop(&stopped);
        assert!(!stopped.join(REQUEST).exists() && read(&stopped).unwrap().ended.map(|e| e.how) == Some(How::Canceled));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC07: a task's scope is not stopped with the server in it.
    #[test]
    fn oc07_a_scope_that_holds_the_server_is_told() {
        let at = |scope: &str| format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/{scope}\n");
        assert!(in_unit(&at("gruntas-task-t-1.scope"), "t-1") && in_unit(&at("gruntas-task-t-1.scope/build"), "t-1"));
        assert!(!in_unit(&at("gruntas-task-t-12.scope"), "t-1") && !in_unit(&at("gruntas-host.service"), "t-1"));
    }

    /// OC07: what a finished task left running in its scope goes with it
    /// (Linux, where there is a user manager).
    #[test]
    fn oc07_a_finished_task_leaves_nothing_in_its_scope() {
        let manager = std::process::Command::new("systemctl").args(["--user", "show-environment"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !cfg!(target_os = "linux") || !manager {
            eprintln!("skipped: no systemd user manager here");
            return;
        }
        let home = home("scope");
        let id = gruntas_store::new_id();
        let dir = create(&home, &Record::new(&id, Kind::Local, "x"), None).unwrap().0;
        let live = claim(&dir).unwrap();
        let line = command_line(&["/bin/sleep".to_string(), "300".into()], &id, Scope::Plain);
        let mut left = std::process::Command::new(&line[0]).args(&line[1..]).spawn().unwrap();
        let cgroup = format!("/proc/{}/cgroup", left.id());
        let within = |what: &str, mut is: Box<dyn FnMut() -> bool + '_>| {
            let until = Instant::now() + Duration::from_secs(20);
            while !is() {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        within("no scope", Box::new(|| std::fs::read_to_string(&cgroup).is_ok_and(|c| in_unit(&c, &id))));
        live.end();
        within("it runs on", Box::new(|| left.try_wait().unwrap().is_some()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
