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
//! `EVERY` (`follow`): a task whose process is gone with no end recorded was
//! killed. What is asked of the task's own session (`ping`, an interrupt, a
//! message) goes to the task's own socket (`socket_of`).
//!
//! **It comes back once** (OC08, `tend`). A killed task whose agent can go on
//! (`resumable`: its work is kept beside its record, and what it was doing is
//! in its worktree and its session's log) is `Back`: after `COOL` a new
//! process is started for it, which waits for the room any task waits for
//! and only then starts the agent again (`begin`), where it stopped. A
//! process killed before that lost nothing and is started again, `STARTS`
//! times at most; killed after it, the task is `Lost`, for good, said to
//! the session that asked and, for a backlog task, in the backlog. A
//! command (`Kind::Exec`) has no agent to go on, and is lost at once.
//!
//! **A backend killed takes its task's process with it** (`go_too`). The
//! kernel kills the largest process, which is the agent's and not the
//! `gruntas` that runs it: that one then ends as if killed too, saying
//! nothing, so the task comes back the one way.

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
/// The request again, less any key, for as long as the task may come back.
const WORK: &str = "work.json";
const ANSWER: &str = "answer.json";
const RESULT: &str = "result.json";
const LOG: &str = "log";

/// How often the server looks for a task whose process is gone: well
/// inside the minute it has to say so.
pub const EVERY: Duration = Duration::from_secs(10);
/// How long a process just started has to take its record up.
pub const START_WAIT: Duration = Duration::from_secs(30);
/// How long a killed task waits before a process is started for it again
/// (OC08): what killed it was the machine as it was then.
pub const COOL: Duration = Duration::from_secs(10);
/// How many processes a killed task is given to begin again in.
const STARTS: u32 = 5;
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

/// A killed task on its way back, or back (OC08).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Back {
    /// When its process was found gone, and why it was.
    pub at_ms: i64,
    pub why: String,
    /// The processes started for it since, and when the last was.
    #[serde(default)]
    pub starts: u32,
    #[serde(default)]
    pub started_ms: i64,
    /// When its agent went on: killed after this, it is lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begun_ms: Option<i64>,
    /// The task it goes on as on another machine, where this one had no room
    /// for it: found by it again (`placement::Placer::start_as`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<String>,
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
    /// The worktree its agent works in, once it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The worktree a backlog task's result lands in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    /// It was killed, and comes or came back (OC08).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
    /// The socket its process answers for that session on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,
    /// Why it has not begun: this machine has no room for it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

/// Where a backlog task's result lands: the worktree, and the directory in
/// it the task was asked for in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Landing {
    pub worktree: PathBuf,
    pub cwd: PathBuf,
}

impl Record {
    pub fn new(id: &str, kind: Kind, description: &str) -> Record {
        let description = description.lines().next().unwrap_or_default().chars().take(80).collect();
        Record { id: id.into(), kind, description, started_ms: now_ms(), pid: None, asked_by: None, session: None, worktree: None, landing: None, back: None, socket: None, waiting: None, ended: None }
    }

    /// Whether a process started for it may still be on its way.
    fn starting(&self, now_ms: i64) -> bool {
        let since = self.back.as_ref().map_or(self.started_ms, |b| b.started_ms);
        self.pid.is_none() && now_ms.saturating_sub(since) < START_WAIT.as_millis() as i64
    }

    /// Its agent went on after a kill (OC08): the next is its last.
    pub fn resumed(&self) -> bool {
        self.back.as_ref().is_some_and(|b| b.begun_ms.is_some())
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
    /// A backlog task's runner, on this account when it was released onto
    /// one, started in `cwd`.
    Backlog { instance: Option<String>, cwd: PathBuf },
}

impl Work {
    /// As it is kept for the task to come back with: with no key in it. The
    /// job was read before there was anything to come back to.
    fn kept(&self) -> Option<Work> {
        match self {
            Work::Run { host, task } => {
                let mut task = task.clone();
                task.job.key = String::new();
                task.history = None;
                Some(Work::Run { host: host.clone(), task })
            }
            Work::Exec { .. } => None,
            w => Some(w.clone()),
        }
    }

    /// The arguments its process is started with, and where.
    fn command<'a>(&'a self, id: &'a str) -> (Vec<&'a str>, &'a Path) {
        match self {
            Work::Backlog { instance, cwd } => (["backlog", "run", id].into_iter().chain(instance.as_deref()).collect(), cwd),
            Work::Local(l) => (vec!["host", "task", id], &l.cwd),
            Work::Run { .. } | Work::Exec { .. } => (vec!["host", "task", id], Path::new("/")),
        }
    }
}

/// A delegated task placed here, as its process runs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Local {
    pub prompt: String,
    pub model: ModelRef,
    /// The mode it was asked to run in; none: this machine's own.
    pub mode: Option<PermissionMode>,
    /// The mode what asked for it named or was in, which another machine it
    /// goes on on holds it to, as one sent there at first is.
    #[serde(default)]
    pub asked: Option<PermissionMode>,
    pub budget: BudgetLimits,
    pub cwd: PathBuf,
    /// The checkout as it starts from it (`TaskSpec::state`).
    pub state: Option<crate::worktree::frozen::Frozen>,
    /// It will run commands (`placement::TaskSpec::commands`), wherever it
    /// goes on.
    #[serde(default)]
    pub commands: bool,
    /// What it needs of its machine (`placement::TaskSpec::needs`), wherever
    /// it goes on.
    #[serde(default)]
    pub needs: Vec<String>,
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

pub(crate) fn write<T: Serialize>(dir: &Path, file: &str, v: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    crate::daemon::registry::write_private(dir, file, &bytes).map_err(|e| format!("{} could not be written: {e}", dir.join(file).display()))
}

pub(crate) fn load<T: serde::de::DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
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
    _lock: Lock,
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
        forget_work(&self.dir);
        let dir = self.dir.clone();
        let unit = read(&dir).map(|r| unit_now(&r));
        drop(self);
        // Not waited for: this process is in that scope too.
        if let Some(unit) = unit {
            end_unit(&dir, &unit, &["--no-block"]);
        }
    }
}

/// What an ended task was asked is not kept: nothing comes back to it. The
/// request, there still when the task ended before its process read it,
/// names the key its job is sealed with, and the record is kept for days.
fn forget_work(dir: &Path) {
    for f in [REQUEST, WORK] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

/// This process takes the record in `dir` up; refused when another has it.
pub fn claim(dir: &Path) -> Result<Live, String> {
    let file = hold(dir)?;
    update(dir, |r| r.pid = Some(std::process::id()))?;
    Ok(Live { _lock: file, dir: dir.to_path_buf() })
}

/// A file's lock, let go as this is dropped, or with the process. Unlocked,
/// not only closed: a child another thread is forking has a copy of the
/// descriptor until it execs, and would keep the lock that long.
pub struct Lock(std::fs::File);

impl Lock {
    /// The lock of `file`, at once or not at all.
    pub(crate) fn of(file: std::fs::File) -> Result<Lock, (std::fs::File, std::fs::TryLockError)> {
        match file.try_lock() {
            Ok(()) => Ok(Lock(file)),
            Err(e) => Err((file, e)),
        }
    }

    /// The lock of `file` shared with others that have it so: none while one
    /// has it alone.
    pub(crate) fn shared(file: std::fs::File) -> Option<Lock> {
        file.try_lock_shared().ok().map(|()| Lock(file))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The lock that says a process lives for what `dir` keeps, held for as
/// long as this is; refused when another holds it.
pub(crate) fn hold(dir: &Path) -> Result<Lock, String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = dir.join(LIVE);
    let mut file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // Tried for a moment: `alive` holds the lock for an instant as it looks.
    let mut tries = 0;
    loop {
        let e = match Lock::of(file) {
            Ok(lock) => return Ok(lock),
            Err((f, e)) => {
                file = f;
                e
            }
        };
        tries += 1;
        if tries > 20 {
            return Err(format!("another process runs the task in {}: {e}", dir.display()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The request in `dir`, read once: it names the key its job is sealed
/// with, which nothing needs again. What the task needs to come back with is
/// kept without it (`Work::kept`), and is what a later process reads.
pub fn take_work(dir: &Path) -> Result<Work, String> {
    let Some(work) = load::<Work>(dir, REQUEST) else {
        return load(dir, WORK).ok_or_else(|| format!("{} holds no request a task's process can read", dir.display()));
    };
    if let Some(kept) = work.kept() {
        write(dir, WORK, &kept)?;
    }
    let _ = std::fs::remove_file(dir.join(REQUEST));
    Ok(work)
}

/// Whether a process runs the task in `dir` now.
pub fn alive(dir: &Path) -> bool {
    held(dir)
}

/// Whether a process holds the lock of `dir` (`hold`).
pub(crate) fn held(dir: &Path) -> bool {
    match std::fs::OpenOptions::new().write(true).open(dir.join(LIVE)) {
        Ok(f) => matches!(Lock::of(f), Err((_, std::fs::TryLockError::WouldBlock))),
        Err(_) => false,
    }
}

/// Whether the task of `rec`, in `dir`, has no process any more, said no end
/// and does not come back: one just started has `START_WAIT` to take its
/// record up.
pub fn gone(dir: &Path, rec: &Record, now_ms: i64) -> bool {
    fell(dir, rec, now_ms) && !comes_back(dir, rec)
}

/// Whether the task of `rec`, in `dir`, has no process and said no end.
fn fell(dir: &Path, rec: &Record, now_ms: i64) -> bool {
    // Read again once the lock is seen free: a process says its end before
    // it lets go.
    rec.ended.is_none() && !rec.starting(now_ms) && !alive(dir) && read(dir).is_some_and(|r| r.ended.is_none())
}

/// Whether the task of `rec`, in `dir`, killed now, comes back (OC08): its
/// agent did not go on after a kill before, and has something to go on from.
fn comes_back(dir: &Path, rec: &Record) -> bool {
    !rec.resumed() && rec.back.as_ref().is_none_or(|b| b.starts < STARTS) && resumable(dir, rec)
}

/// Whether what the task of `rec`, in `dir`, was asked is kept for it to go
/// on with. One from another machine goes on in the session it answered
/// with: before that its sender took it elsewhere.
fn resumable(dir: &Path, rec: &Record) -> bool {
    match rec.kind {
        Kind::Run => rec.session.is_some() && dir.join(WORK).is_file(),
        Kind::Local | Kind::Backlog => dir.join(WORK).is_file() || dir.join(REQUEST).is_file(),
        Kind::Exec => false,
    }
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
/// it serves, or that it is gone. One that was killed and comes back (OC08)
/// serves. None when no task's process ran it.
pub fn serving(home: Option<&Path>, session: &str) -> Option<bool> {
    of_session(home?, session).map(|(dir, r)| alive(&dir) || r.ended.is_none() && (r.starting(now_ms()) || comes_back(&dir, &r)))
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

/// The scope the task of `rec` runs in now: one of its own for each process
/// started for it, as a scope that was killed keeps its name for a while.
fn unit_now(rec: &Record) -> String {
    match rec.back.as_ref().map_or(0, |b| b.starts) {
        0 => unit(&rec.id),
        n => format!("{}-{n}", unit(&rec.id)),
    }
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

/// The command line that runs `argv` in the scope `unit`, as `scope` says.
pub fn command_line(argv: &[String], unit: &str, scope: Scope) -> Vec<String> {
    if scope == Scope::None {
        return argv.to_vec();
    }
    let mut v: Vec<String> = ["systemd-run", "--user", "--scope", "--quiet"].iter().map(|s| s.to_string()).collect();
    v.push(format!("--unit={unit}"));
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
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let unit = read(dir).map_or_else(|| unit(&name), |r| unit_now(&r));
        self.start_in(dir, &unit, args, cwd, &|| read(dir).is_some_and(|r| r.pid.is_some()))
    }

    /// `start`, in the scope `unit`, with `dir` keeping its output, until it
    /// has `begun`.
    pub fn start_in(&self, dir: &Path, unit: &str, args: &[&str], cwd: &Path, begun: &dyn Fn() -> bool) -> Result<(), String> {
        if self.scope {
            let tried = self.start_with(dir, (unit, Scope::Kept), args, cwd, begun).or_else(|_| self.start_with(dir, (unit, Scope::Plain), args, cwd, begun));
            let Err(e) = tried else { return Ok(()) };
            eprintln!("gruntas: {unit} has no scope of its own ({e}): it is started without one, so stopping the server's service stops it too");
        }
        self.start_with(dir, (unit, Scope::None), args, cwd, begun)
    }

    fn start_with(&self, dir: &Path, (unit, scope): (&str, Scope), args: &[&str], cwd: &Path, begun: &dyn Fn() -> bool) -> Result<(), String> {
        let argv: Vec<String> = std::iter::once(self.exe.display().to_string()).chain(args.iter().map(|a| a.to_string())).collect();
        let line = command_line(&argv, unit, scope);
        let rest: Vec<&str> = line[1..].iter().map(String::as_str).collect();
        let mut child = crate::daemon::spawn_detached_in(Path::new(&line[0]), &rest, cwd, &dir.join(LOG))?;
        let until = Instant::now() + START_WAIT;
        loop {
            if begun() {
                // Reaped when it ends, which may be hours from now.
                let _ = std::thread::Builder::new().name("gruntas-task".into()).spawn(move || child.wait());
                return Ok(());
            }
            if let Ok(Some(status)) = child.try_wait() {
                // It may have begun and ended between the two.
                if begun() {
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
    let work = Work::Backlog { instance: instance.map(Into::into), cwd: cwd.into() };
    let (mut dir, fresh) = create(&s.home, &rec, Some(&work))?;
    if !fresh {
        if alive(&dir) || read(&dir).is_some_and(|r| r.ended.is_none() && comes_back(&dir, &r)) {
            return Err("it already runs on this machine".into());
        }
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        dir = create(&s.home, &rec, Some(&work))?.0;
    }
    let (args, cwd) = work.command(task);
    s.start(&dir, &args, cwd).inspect_err(|e| {
        lose(&dir, &format!("it did not start: {e}"));
    })
}

// ---- This process, a task's own ----

/// The directory of the task this process runs, while a kill of its backend
/// is a kill of it.
static MINE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// This process runs the task in `dir`, and goes with its backend
/// (`go_too`).
pub fn mine(dir: &Path) {
    *MINE.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
}

/// The task this process runs.
pub fn own() -> Option<PathBuf> {
    MINE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// This process's task is over: what it stops now is its own doing.
pub fn winding_up() {
    MINE.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// The task in `dir`, where this process may start its agent now: there is
/// room for it. From here a kill counts, and from here its processes offer
/// themselves to the out-of-memory killer (`yield_memory`): one that only
/// waits would be the first to go, and free nothing.
pub fn begin(dir: &Path) {
    let _ = update(dir, |r| {
        r.waiting = None;
        if let Some(b) = &mut r.back {
            b.begun_ms.get_or_insert(now_ms());
        }
    });
    yield_memory();
}

/// The session and worktree this process's task works in, kept for it to
/// come back to: nothing in any other process.
pub fn works_in(session: &str, worktree: &Path) {
    if let Some(dir) = own() {
        let _ = update(&dir, |r| (r.session, r.worktree) = (Some(session.into()), Some(worktree.display().to_string())));
    }
}

/// `status` is how a backend of this process's ended with nobody asking it
/// to: killed by a signal, in a process of a task that can come back, it
/// takes this process with it (see the module's docs).
pub fn backend_ended(status: Option<std::process::ExitStatus>) {
    use std::os::unix::process::ExitStatusExt as _;
    if status.and_then(|s| s.signal()).is_some() {
        go_too();
    }
}

/// This process ends as one that was killed does, with all it started and
/// nothing said, when it runs a task that comes back from that; one that
/// was stopped, or is over, goes on.
pub fn go_too() {
    let Some(dir) = own() else { return };
    if read(&dir).is_none_or(|r| r.ended.is_some() || !resumable(&dir, &r)) {
        return;
    }
    eprintln!("gruntas: this task's agent was killed, so its process ends with it");
    crate::group::kill_all();
    // SAFETY: ends the process at once, running nothing of it.
    unsafe { libc::_exit(137) }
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
        Work::Local(_) | Work::Backlog { .. } => return failed("it is this machine's own".into()),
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
pub fn lose(dir: &Path, why: &str) -> bool {
    let mut said = false;
    let _ = update(dir, |r| {
        if r.ended.is_none() {
            r.ended = Some(Ended { at_ms: now_ms(), how: How::Lost, why: why.into() });
            r.waiting = None;
            said = true;
        }
    });
    forget_work(dir);
    said
}

/// The task in `dir` stopped: its process and all it started asked to end,
/// and recorded canceled.
pub fn stop(dir: &Path) {
    let Some(rec) = read(dir) else { return };
    let _ = update(dir, |r| {
        r.ended.get_or_insert(Ended { at_ms: now_ms(), how: How::Canceled, why: String::new() });
    });
    forget_work(dir);
    if !alive(dir) {
        return;
    }
    end_unit(dir, &unit_now(&rec), &[]);
    if let Some(pid) = rec.pid.and_then(|p| libc::pid_t::try_from(p).ok()).filter(|p| *p > 1) {
        // SAFETY: signals the group of a process seen alive just now by the
        // lock it holds; it leads its own session, so the group is its own.
        unsafe { libc::kill(-pid, libc::SIGTERM) };
    }
}

/// What is left in `unit`, the scope of the task in `dir`, stopped
/// (`systemctl --user stop`, with `how`): the backend a killed process
/// leaves behind goes on working for nobody, and so does what a finished
/// one's commands left in the background. Nothing where it had no scope, on
/// macOS or with no user manager: there what they left runs on. Nor where
/// the server is in it, started by a gruntas the task ran: it is every
/// session's here.
fn end_unit(dir: &Path, unit: &str, how: &[&str]) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let server = dir.ancestors().nth(2).and_then(crate::daemon::state::read).and_then(|s| s.pid);
    if server.and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()).is_some_and(|c| in_unit(&c, unit)) {
        return;
    }
    let _ = std::process::Command::new("systemctl").arg("--user").arg("stop").args(how).arg(format!("{unit}.scope")).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
}

/// Whether a process whose `/proc/<pid>/cgroup` reads `cgroup` is in the
/// scope `unit`, or below it.
fn in_unit(cgroup: &str, unit: &str) -> bool {
    let scope = format!("{unit}.scope");
    cgroup.lines().any(|l| l.split('/').any(|part| part == scope))
}

/// Why the process that ran in the scope `unit` is gone, as well as can be
/// told.
fn why_gone(unit: &str) -> String {
    let oom = cfg!(target_os = "linux") && crate::memcap::was_capped(unit);
    if oom { "its process was killed when the machine's memory ran out".into() } else { "its process is gone: it was killed, or the machine restarted".into() }
}

/// What one look at a task came to (`tend`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tended {
    /// It was killed, and comes back.
    Fell(Record),
    /// A process was started for it again.
    Back(Record),
    /// It is lost, for good.
    Lost(Record),
}

/// One look at the task in `dir`, by whoever looks: one that was killed is
/// recorded so and, `COOL` later, given a process again; one that cannot
/// come back, or was killed again once its agent had gone on, is recorded
/// lost. Each is told once, to the one that did it.
pub fn tend(s: &Starter, dir: &Path, now_ms: i64) -> Option<Tended> {
    let falls = || read(dir).filter(|r| fell(dir, r, now_ms));
    falls()?;
    // One looks at a time, and one starts it.
    let one = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("tend.lock")).ok()?;
    let _one = Lock::of(one).ok()?;
    let rec = falls()?;
    let tidy = |unit: &str| {
        end_unit(dir, unit, &[]);
        rec.socket.iter().for_each(|s| drop_socket(s));
    };
    let unit = unit_now(&rec);
    let lost = |why: String| lose(dir, &why).then(|| read(dir).map(Tended::Lost)).flatten();
    if !comes_back(dir, &rec) {
        let why = why_gone(&unit);
        tidy(&unit);
        return lost(match &rec.back {
            Some(b) if b.begun_ms.is_some() => format!("{why}, a second time: it was resumed once ({}), and is not started a third time", b.why),
            Some(b) => format!("{why}, {} times before it could go on", b.starts),
            None => why,
        });
    }
    let Some(back) = rec.back.clone().filter(|_| rec.pid.is_none()) else {
        // Found gone now: the first time, or while it waited for room.
        let why = why_gone(&unit);
        tidy(&unit);
        let was = rec.back.clone().unwrap_or(Back { at_ms: 0, why: why.clone(), starts: 0, started_ms: 0, begun_ms: None, away: None });
        update(dir, |r| {
            r.back = Some(Back { at_ms: now_ms, started_ms: 0, ..was });
            (r.pid, r.socket) = (None, None);
            r.waiting = Some(format!("{why}. It goes on where it stopped once there is room for it"));
        })
        .ok()?;
        return read(dir).filter(|_| rec.back.is_none()).map(Tended::Fell);
    };
    if now_ms.saturating_sub(back.at_ms) < COOL.as_millis() as i64 {
        return None;
    }
    update(dir, |r| {
        if let Some(b) = &mut r.back {
            (b.starts, b.started_ms) = (b.starts + 1, now_ms);
        }
    })
    .ok()?;
    let work = load::<Work>(dir, WORK).or_else(|| load(dir, REQUEST)).ok_or_else(|| "what it was asked is gone".to_string());
    let started = work.and_then(|w| {
        let (args, cwd) = w.command(&rec.id);
        s.start(dir, &args, cwd)
    });
    match started {
        Ok(()) => read(dir).map(Tended::Back),
        Err(e) => lost(format!("{}, and it could not be started again: {e}", back.why)),
    }
}

/// One look at every task in `s`'s home (`tend`), each thing that came of it
/// told to `said`. Then the old ended ones are let go.
pub fn sweep(s: &Starter, now_ms: i64, said: &dyn Fn(&Tended)) {
    let tasks = all(&s.home);
    for (dir, _) in &tasks {
        if let Some(t) = tend(s, dir, now_ms) {
            said(&t);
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
    let left = r.worktree.as_ref().map(|w| format!(" What it had done is in the worktree {w}.")).unwrap_or_default();
    format!("Task {} ({}) was lost: {why}. It did not finish, and nothing of it landed here.{left}", r.id, r.description)
}

/// Follows the tasks in `s`'s home for the server whose directory is
/// `daemon`, on a thread of its own, until the process ends: those an
/// earlier server left running are named, then every `EVERY` each is looked
/// at (`tend`). A lost one is said to the session here that asked for it,
/// by its handle where it has one (`crate::handles`). The
/// backlog is every machine's to read, so `settle` says there which of this
/// machine's tasks have no process: once as the server starts, since they
/// may have gone with the last one or with the machine, and whenever a
/// runner is lost; again until it could (it answers whether it did).
pub fn follow(s: Starter, daemon: PathBuf, settle: Box<dyn Fn() -> bool + Send>) {
    let run = move || {
        let found: Vec<String> = all(&s.home).iter().filter(|(d, r)| r.ended.is_none() && alive(d)).map(|(_, r)| r.id.clone()).collect();
        if !found.is_empty() {
            eprintln!("gruntas: following {} task{} started before this server: {}", found.len(), if found.len() == 1 { "" } else { "s" }, found.join(", "));
        }
        let owed = std::cell::Cell::new(true);
        let mut wait = EVERY;
        let mut next = Instant::now();
        loop {
            sweep(&s, now_ms(), &|t| match t {
                Tended::Fell(r) => eprintln!("gruntas: task {} ({}) was killed: {}", r.id, r.description, r.waiting.as_deref().unwrap_or_default()),
                Tended::Back(r) => eprintln!("gruntas: task {} ({}) is started again", r.id, r.description),
                Tended::Lost(r) => {
                    eprintln!("gruntas: {}", lost_line(r));
                    if let Some(to) = r.asked_by.as_ref().filter(|_| crate::handles::find(&s.home, &r.id).is_none()) {
                        let _ = crate::sync::god::inbox::notify(&daemon, to, &lost_line(r));
                    }
                    owed.set(owed.get() || r.kind == Kind::Backlog);
                }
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

    /// OC08: a lock let go is free at once, even while a child being forked
    /// has a copy of its descriptor.
    #[test]
    fn oc08_a_lock_let_go_is_free_whoever_has_a_copy() {
        let home = home("copy");
        let lock = hold(&home).unwrap();
        // What a fork makes of it: another descriptor of the same open file.
        let copy = lock.0.try_clone().unwrap();
        assert!(held(&home));
        drop(lock);
        assert!(!held(&home));
        drop(copy);
        let _ = std::fs::remove_dir_all(&home);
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
        assert_eq!(command_line(&argv, &unit("t"), Scope::Kept).join(" "), "systemd-run --user --scope --quiet --unit=gruntas-task-t -p OOMPolicy=continue -- /bin/gruntas host task t");
        assert_eq!(command_line(&argv, &unit("t"), Scope::Plain).join(" "), "systemd-run --user --scope --quiet --unit=gruntas-task-t -- /bin/gruntas host task t");
        assert_eq!(command_line(&argv, &unit("t"), Scope::None), argv);
        // One started again has a scope of its own: the first keeps its name.
        let back = Back { at_ms: 1, why: "killed".into(), starts: 1, started_ms: 1, begun_ms: None, away: None };
        assert_eq!(unit_now(&Record { back: Some(back), ..Record::new("t", Kind::Local, "x") }), "gruntas-task-t-1");
    }

    /// OC07: a task's processes are offered to the out-of-memory killer
    /// before a user's services, never made harder to kill.
    #[test]
    fn oc07_a_task_is_killed_before_the_server() {
        assert_eq!((oom_score(0), oom_score(200), oom_score(900)), (500, 500, 900));
    }

    /// OC07: a task whose process is killed, with nothing kept to come back
    /// with, reads as lost at the next look, once, saying why; one that runs,
    /// one just started and one that said its end do not.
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
        let s = Starter { exe: "/nonexistent".into(), home: home.clone(), scope: false };
        let look = |at: i64| sweep(&s, at, &|t| match t {
            Tended::Lost(r) => lost.borrow_mut().push(r.id.clone()),
            t => panic!("{t:?}"),
        });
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

    /// A starter whose `gruntas` takes a task's record up, as its process
    /// does, and lives for as long as `alive` is there.
    fn starter(home: &Path) -> Starter {
        let script = home.join("fake");
        // perl, for its flock: macOS has no command of that name.
        std::fs::write(&script, r#"#!/usr/bin/env perl
use Fcntl ":flock";
(my $home = $0) =~ s{/[^/]*$}{};
my $dir = "$home/tasks/$ARGV[2]";
open(my $s, ">>", "$home/started"); print $s "@ARGV\n"; close $s;
open(my $live, ">", "$dir/live"); flock($live, LOCK_EX);
open(my $r, "<", "$dir/record.json"); my $rec = <$r>; close $r;
$rec =~ s/"startedMs"/"pid":$$,"startedMs"/;
open(my $w, ">", "$dir/record.new"); print $w $rec; close $w; rename("$dir/record.new", "$dir/record.json");
while (-e "$home/alive") { select(undef, undef, undef, 0.05); }
"#).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.join("alive"), "").unwrap();
        Starter { exe: script, home: home.into(), scope: false }
    }

    fn local(home: &Path) -> Work {
        Work::Local(Local { prompt: "p".into(), model: ModelRef { instance: "claude".into(), model: "sonnet".into() }, mode: None, asked: None, budget: Default::default(), cwd: home.into(), state: None, commands: false, needs: Vec::new() })
    }

    /// Waits for the lock of `dir` to be let go, as it is a moment after its
    /// process was killed.
    fn dies(dir: &Path) {
        let until = Instant::now() + Duration::from_secs(10);
        while alive(dir) {
            assert!(Instant::now() < until, "its process lives");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// OC08: a killed task falls, is given a process again once the machine
    /// has cooled, and is lost for good at its second kill, said once; one
    /// killed before its agent went on is only started again; and nothing
    /// asks after it as gone meanwhile.
    #[test]
    fn oc08_a_killed_task_comes_back_once() {
        let home = home("back");
        let s = starter(&home);
        let id = gruntas_store::new_id();
        let work = local(&home);
        let (dir, _) = create(&home, &Record::new(&id, Kind::Local, "tidy the docs"), Some(&work)).unwrap();
        let live = claim(&dir).unwrap();
        assert_eq!(take_work(&dir), Ok(work.clone()));
        update(&dir, |r| (r.session, r.worktree) = (Some("s-1".into()), Some("/w/1".into()))).unwrap();
        let cool = COOL.as_millis() as i64;
        let now = now_ms();
        assert_eq!(tend(&s, &dir, now), None, "it runs");
        drop(live);
        dies(&dir);
        let rec = read(&dir).unwrap();
        assert!(!gone(&dir, &rec, now) && serving(Some(&home), "s-1") == Some(true), "it comes back: nobody takes it for lost");
        let Some(Tended::Fell(fell)) = tend(&s, &dir, now) else { panic!("it fell") };
        assert!(fell.waiting.unwrap().contains("was killed") && !gone(&dir, &read(&dir).unwrap(), now));
        assert_eq!(tend(&s, &dir, now + cool - 1), None, "the machine cools first");
        assert!(matches!(tend(&s, &dir, now + cool), Some(Tended::Back(_))));
        assert!(alive(&dir) && std::fs::read_to_string(home.join("started")).unwrap() == format!("host task {id}\n"));
        assert_eq!(take_work(&dir), Ok(work), "with what it was asked");
        let kill = |dir: &Path| {
            let pid = read(dir).unwrap().pid.unwrap();
            // SAFETY: a signal to the process this test started.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            dies(dir);
        };
        // Killed as it waited for room: nothing was lost by it.
        kill(&dir);
        assert_eq!(tend(&s, &dir, now + cool), None);
        assert!(matches!(tend(&s, &dir, now + 2 * cool), Some(Tended::Back(_))));
        // Its agent goes on now: the next kill is the last.
        update(&dir, |r| r.back.as_mut().unwrap().begun_ms = Some(now)).unwrap();
        kill(&dir);
        assert!(gone(&dir, &read(&dir).unwrap(), now + 2 * cool));
        let Some(Tended::Lost(lost)) = tend(&s, &dir, now + 2 * cool + START_WAIT.as_millis() as i64) else { panic!("it is lost") };
        let said = lost_line(&lost);
        assert!(said.contains("a second time: it was resumed once") && said.contains("is not started a third time") && said.ends_with("What it had done is in the worktree /w/1."), "{said}");
        assert_eq!(tend(&s, &dir, now + 9 * cool), None, "said once");
        assert_eq!(serving(Some(&home), "s-1"), Some(false));
        assert!(!dir.join(WORK).exists(), "nothing comes back to it");
        assert_eq!(std::fs::read_to_string(home.join("started")).unwrap().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: what a task comes back with names no key; a task from another
    /// machine comes back only once it answered with its session, a command
    /// never, and one that was stopped not at all.
    #[test]
    fn oc08_only_an_agents_task_comes_back_and_with_no_key() {
        let home = home("which");
        let s = Starter { exe: "/nonexistent".into(), home: home.clone(), scope: false };
        let key = "ab".repeat(32);
        let run = Work::Run { host: "desk".into(), task: serde_json::from_value(serde_json::json!({"origin": "o", "model": {"instance": "claude", "model": "sonnet"}, "job": {"session": "s", "transport": "t", "key": key}, "requestedBy": "d", "notAfterMs": 1})).unwrap() };
        let exec = Work::Exec { host: "desk".into(), task: serde_json::from_value(serde_json::json!({"origin": "o", "job": {"session": "s", "transport": "t", "key": key}, "requestedBy": "d", "notAfterMs": 1})).unwrap() };
        let after = |kind: Kind, work: &Work, then: &dyn Fn(&Path)| {
            let (dir, _) = create(&home, &Record::new(&gruntas_store::new_id(), kind, "x"), Some(work)).unwrap();
            let live = claim(&dir).unwrap();
            assert_eq!(take_work(&dir).as_ref(), Ok(work), "read whole, once");
            assert!(!dir.join(REQUEST).exists() && !std::fs::read_to_string(dir.join(WORK)).unwrap_or_default().contains(&key));
            then(&dir);
            drop(live);
            dies(&dir);
            tend(&s, &dir, now_ms())
        };
        let started = |dir: &Path| keep_answer(dir, &HostAnswer::Started { session_id: "s-1".into() });
        assert!(matches!(after(Kind::Run, &run, &started), Some(Tended::Fell(_))));
        assert!(matches!(after(Kind::Run, &run, &|_| {}), Some(Tended::Lost(_))), "its sender took it elsewhere");
        assert!(matches!(after(Kind::Exec, &exec, &started), Some(Tended::Lost(_))));
        assert_eq!(after(Kind::Local, &local(&home), &|dir| update(dir, |r| r.ended = Some(Ended { at_ms: 1, how: How::Canceled, why: String::new() })).unwrap()), None);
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
        let own = unit("t-1");
        assert!(in_unit(&at("gruntas-task-t-1.scope"), &own) && in_unit(&at("gruntas-task-t-1.scope/build"), &own));
        assert!(!in_unit(&at("gruntas-task-t-12.scope"), &own) && !in_unit(&at("gruntas-host.service"), &own));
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
        let line = command_line(&["/bin/sleep".to_string(), "300".into()], &unit(&id), Scope::Plain);
        let mut left = std::process::Command::new(&line[0]).args(&line[1..]).spawn().unwrap();
        let cgroup = format!("/proc/{}/cgroup", left.id());
        let within = |what: &str, mut is: Box<dyn FnMut() -> bool + '_>| {
            let until = Instant::now() + Duration::from_secs(20);
            while !is() {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        within("no scope", Box::new(|| std::fs::read_to_string(&cgroup).is_ok_and(|c| in_unit(&c, &unit(&id)))));
        live.end();
        within("it runs on", Box::new(|| left.try_wait().unwrap().is_some()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
