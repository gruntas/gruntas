//! What a session delegated, kept where it outlives the gruntas-mcp that
//! delegated it (OC08): the delegating side of a task, as `crate::detached`
//! is the running side.
//!
//! **The record.** Each has a directory, `handles/<id>/` in gruntas's home,
//! by the id `gruntas_delegate` answered: `handle.json` (`Handle`), whose it
//! is, where it stands and what came of it; `spec.json`, the task as it was
//! asked (`TaskSpec`); once another machine runs it, `placed.json` and `job`,
//! the child and the state it was sent, which its result is landed with; and
//! `live`, locked by the process that drives it.
//!
//! **Driven by one process.** The gruntas-mcp that was asked places the task,
//! follows it and lands its result (`placement::Placer`), and holds `live`
//! while it does. When it goes, killed or restarted, the lock goes with it:
//! the server, at its next look, or the next gruntas-mcp asked for the task,
//! starts a process that takes it up (`gruntas host handle <id>`), which
//! follows the same child, or the same process here, rather than starting
//! the task again. A backlog task has a runner of its own and no driver: the
//! backlog says how it ended.
//!
//! **Its end is heard once.** What came of it is kept (`End`), so any later
//! collect answers it, and the session that delegated it is woken with it
//! (`tell`): a message in the inbox its harness reads, or a prompt to a
//! session gruntas runs. A collect that answers the end is that session
//! hearing it (`heard`), and nothing more is sent; while one waits
//! (`collecting`), nobody else says it, in any process. A message nobody took is
//! sent again under the same id, which the reader acts on once: by whoever
//! drove the task, then by the server for as long as the record is kept, so
//! a session away as its task ended hears of it when it is back. One started
//! from a sentence is the start path's (`sync::start`) to run and to take up
//! again when it was cut short: its end is never what starts it a second
//! time (`say`).

use crate::detached::{hold, held, load, write, Lock, Starter};
use crate::sync::direction;
use crate::sync::god::{inbox, run, Target};
use crate::sync::handoff::Bundle;
use crate::sync::placement::{JobAt, TaskSpec};
use gruntas_client::direction::SessionState;
use gruntas_client::host_command::{refusal, session_id_shaped, HostAnswer};
use gruntas_client::protocol::{Origin, OriginKind};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The directory of the handles, in gruntas's home.
pub const DIR: &str = "handles";
const HANDLE: &str = "handle.json";
const SPEC: &str = "spec.json";
const PLACED: &str = "placed.json";
const JOB: &str = "job";
/// Held alone by who tells the end, and shared by the collects that wait.
const TELL: &str = "tell.lock";

/// How long a handle just made, or given a driver, has to be taken up.
const TAKE_UP: Duration = Duration::from_secs(30);
/// How many processes a handle is given to drive it, the first included.
const DRIVERS: u32 = 6;
/// How often the backlog is asked after the tasks queued in it from here.
const BACKLOG_EVERY: Duration = Duration::from_secs(30);
/// How long an ended handle is kept, and how many at most.
const KEPT_MS: i64 = 7 * 24 * 3_600_000;
const MOST_KEPT: usize = 256;
/// How much of an outcome a session is woken with; `gruntas_collect` has it
/// all.
const TOLD_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// An agent's task.
    Task,
    /// `gruntas_run`'s command, whose answer is a command's.
    Run,
    /// A task in the backlog, which has a runner of its own.
    Backlog,
}

/// What came of a delegated task, as `gruntas_collect` answers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct End {
    pub at_ms: i64,
    /// `done`, `unfinished`, `failed`, `lost` or `canceled`.
    pub status: String,
    pub text: String,
    #[serde(default)]
    pub data: serde_json::Value,
}

impl End {
    pub fn new(status: &str, text: impl Into<String>, data: serde_json::Value) -> End {
        End { at_ms: now_ms(), status: status.into(), text: text.into(), data }
    }
}

/// One delegated task, as its directory keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handle {
    pub id: String,
    pub kind: Kind,
    pub description: String,
    /// The session here that delegated it, woken with its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    pub started_ms: i64,
    /// Where it is, in words, while it goes: `running on desk`, `waiting for
    /// room: …`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// Asked to stop: whoever drives it stops it.
    #[serde(default)]
    pub cancel: bool,
    /// The processes that were to drive it, and when the last was.
    #[serde(default)]
    pub drivers: u32,
    #[serde(default)]
    pub driven_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<End>,
    /// The message its session is woken with, by its id in the inbox.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// When its session heard of its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_ms: Option<i64>,
}

impl Handle {
    pub fn new(id: &str, kind: Kind, description: &str, asked_by: Option<String>) -> Handle {
        let now = now_ms();
        Handle { id: id.into(), kind, description: description.into(), asked_by, started_ms: now, at: String::new(), cancel: false, drivers: 1, driven_ms: now, ended: None, message: gruntas_store::new_id(), heard_ms: None }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn dir(home: &Path, id: &str) -> Option<PathBuf> {
    session_id_shaped(id).then(|| home.join(DIR).join(id))
}

/// The handle `id` in `home`, and where it is.
pub fn find(home: &Path, id: &str) -> Option<(PathBuf, Handle)> {
    let dir = dir(home, id)?;
    read(&dir).map(|h| (dir, h))
}

pub fn read(dir: &Path) -> Option<Handle> {
    load(dir, HANDLE)
}

/// The task as it was asked; none for a backlog task's.
pub fn spec(dir: &Path) -> Option<TaskSpec> {
    load(dir, SPEC)
}

/// `h` kept in `home`, with the task it is of: its directory.
pub fn create(home: &Path, h: &Handle, spec: Option<&TaskSpec>) -> Result<PathBuf, String> {
    let dir = dir(home, &h.id).ok_or_else(|| format!("{:?} is no task id", h.id))?;
    gruntas_api::home::make(&home.join(DIR))?;
    gruntas_api::home::make(&dir)?;
    // The task first: a handle is one to be driven.
    if let Some(s) = spec {
        write(&dir, SPEC, s)?;
    }
    write(&dir, HANDLE, h)?;
    Ok(dir)
}

/// The handle in `dir` changed by `f`, one writer at a time.
pub fn update(dir: &Path, f: impl FnOnce(&mut Handle)) -> Result<Handle, String> {
    let _one = crate::usage::lock(&dir.join("handle.lock"))?;
    let mut h = read(dir).ok_or_else(|| format!("{} holds no delegated task", dir.display()))?;
    f(&mut h);
    write(dir, HANDLE, &h)?;
    Ok(h)
}

/// Every handle in `home`, oldest first.
pub fn all(home: &Path) -> Vec<(PathBuf, Handle)> {
    let Ok(entries) = std::fs::read_dir(home.join(DIR)) else { return Vec::new() };
    let mut out: Vec<(PathBuf, Handle)> = entries.flatten().filter_map(|e| read(&e.path()).map(|h| (e.path(), h))).collect();
    out.sort_by(|a, b| a.1.started_ms.cmp(&b.1.started_ms).then_with(|| a.1.id.cmp(&b.1.id)));
    out
}

// ---- Driving ----

/// This process drives the handle in `dir` for as long as this lives;
/// refused when another does.
pub fn drive(dir: &Path) -> Result<Lock, String> {
    hold(dir)
}

/// Whether a process drives the handle in `dir`, or was just made to.
pub fn driven(dir: &Path, h: &Handle) -> bool {
    held(dir) || now_ms().saturating_sub(h.driven_ms) < TAKE_UP.as_millis() as i64 && h.drivers > 1
}

/// The child on another machine that runs the task `id`, and the state it
/// was sent, kept as it starts: what a later driver follows it by.
pub fn placed(home: &Path, id: &str, at: &JobAt, job: &Bundle) {
    let kept = || -> Result<(), String> {
        let dir = dir(home, id).ok_or("no task id")?;
        gruntas_api::home::make(&home.join(DIR))?;
        gruntas_api::home::make(&dir)?;
        crate::daemon::registry::write_private(&dir, JOB, &job.encode()).map_err(|e| e.to_string())?;
        write(&dir, PLACED, at)
    };
    if let Err(e) = kept() {
        eprintln!("gruntas: where task {id} runs was not kept: {e}");
    }
}

/// What `placed` kept of the task `id`.
pub fn placed_at(home: &Path, id: &str) -> Option<(JobAt, Bundle)> {
    let dir = dir(home, id)?;
    let at: JobAt = load(&dir, PLACED)?;
    let bytes = std::fs::read(dir.join(JOB)).ok()?;
    let job = Bundle::decode(&bytes, &at.job_session).ok()?;
    Some((at, job))
}

/// The child of the task `id` is not followed any more: it ended, or the
/// task goes elsewhere.
pub fn unplaced(home: &Path, id: &str) {
    if let Some(dir) = dir(home, id) {
        for f in [PLACED, JOB] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        // All there was, for a task nobody's handle is of.
        let _ = std::fs::remove_dir(dir);
    }
}

/// A process of its own started to drive the handle in `dir`, whose driver
/// went: whether one now does. A command that ran here went with the
/// gruntas-mcp that ran it, and one that no process manages to drive is not
/// tried for ever: both are ended, lost.
pub fn take_up(s: &Starter, dir: &Path) -> bool {
    let Some(h) = read(dir).filter(|h| h.ended.is_none() && h.kind != Kind::Backlog) else { return false };
    if driven(dir, &h) {
        return true;
    }
    let lost = |why: &str| {
        end(dir, End::new("lost", format!("Task {} ({}) was lost: {why}.", h.id, h.description), serde_json::json!({ "status": "lost", "task_id": h.id })));
        false
    };
    if h.kind == Kind::Run && placed_at(&s.home, &h.id).is_none() {
        return lost("its command ran in the gruntas-mcp that was asked for it, which ended before it did");
    }
    if h.drivers >= DRIVERS {
        return lost("each process that followed it ended before it did");
    }
    let Some(spec) = spec(dir) else { return lost("what it was asked is not kept") };
    let mut mine = false;
    let _ = update(dir, |now| {
        // Of two that look at once, one starts it.
        mine = now.drivers == h.drivers;
        if mine {
            (now.drivers, now.driven_ms) = (now.drivers + 1, now_ms());
        }
    });
    if !mine {
        return true;
    }
    let unit = format!("gruntas-handle-{}-{}", h.id, h.drivers);
    let cwd = if spec.cwd.is_dir() { spec.cwd.as_path() } else { Path::new("/") };
    match s.start_in(dir, &unit, &["host", "handle", &h.id], cwd, &|| held(dir) || read(dir).is_none_or(|h| h.ended.is_some())) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("gruntas: task {} is not followed: {e}", h.id);
            let _ = update(dir, |h| h.driven_ms = 0);
            false
        }
    }
}

// ---- Its end ----

/// What came of the handle in `dir`, kept: the first is the one that stands.
pub fn end(dir: &Path, e: End) {
    let _ = update(dir, |h| {
        // Stopped by the session itself: it knows.
        if e.status == "canceled" && h.cancel {
            h.heard_ms.get_or_insert(e.at_ms);
        }
        h.ended.get_or_insert(e);
        h.at.clear();
    });
    for f in [SPEC, PLACED, JOB] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

/// The session that delegated it heard the end of the handle in `dir`.
pub fn heard(dir: &Path) {
    let _ = update(dir, |h| {
        h.heard_ms.get_or_insert(now_ms());
    });
}

/// A collect waits for the end of the handle in `dir` for as long as this
/// lives: its session hears the end from that, and `tell` leaves it alone,
/// in every process. None when the end is being told already.
pub fn collecting(dir: &Path) -> Option<Lock> {
    Lock::shared(tell_lock(dir).ok()?)
}

fn tell_lock(dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(TELL))
}

/// How sessions here are reached.
#[derive(Debug, Clone)]
pub struct Post {
    /// gruntas's home.
    pub home: PathBuf,
    /// The server's directory, which the inboxes are in.
    pub daemon: PathBuf,
    pub sessions: PathBuf,
    pub version: String,
    /// How long an inbox's reader has to say it took the message.
    pub wait: Duration,
}

impl Post {
    /// The sessions of `home`, whose server's directory is `daemon`.
    pub fn new(home: PathBuf, daemon: PathBuf, sessions: PathBuf, version: String) -> Post {
        Post { home, daemon, sessions, version, wait: inbox::ACK_WAIT }
    }
}

/// What a session is woken with: which task, what came of it, and how to
/// read all of it.
pub fn told(h: &Handle, e: &End) -> String {
    let mut text = e.text.trim().to_string();
    if let Some((at, _)) = text.char_indices().nth(TOLD_CHARS) {
        text.truncate(at);
        text.push('…');
    }
    let came = match e.status.as_str() {
        "done" => "is done",
        "unfinished" => "ended, and is not done",
        "lost" => "was lost",
        "canceled" => "was stopped",
        _ => "failed",
    };
    format!("The task you delegated, {} ({}), {came}.\n\n{text}\n\ngruntas_collect with task_id {} answers this in full.", h.id, h.description, h.id)
}

/// The session that delegated the ended handle in `dir` woken with its end,
/// unless it has heard, or a collect of it waits: whether it has now.
pub fn tell(p: &Post, dir: &Path) -> bool {
    // Heard already: whoever has the lock now, there is nothing to wait for.
    if read(dir).is_some_and(|h| h.heard_ms.is_some()) {
        return true;
    }
    // One tells at a time, whichever process it is in, and none while a
    // collect waits.
    let Ok(one) = tell_lock(dir) else { return false };
    let Ok(_one) = Lock::of(one) else { return false };
    let Some(h) = read(dir) else { return true };
    let (Some(e), None) = (&h.ended, h.heard_ms) else { return h.heard_ms.is_some() };
    let Some(session) = &h.asked_by else {
        // Nobody to wake: its end waits to be collected.
        return true;
    };
    let origin = Origin { kind: OriginKind::Agent, session_id: None, device: e.data["machine"].as_str().map(Into::into), attendance: None, via: None, role: None };
    let text = told(&h, e);
    let answer = match run::target_in(&p.daemon, &p.sessions, session) {
        Ok(Target::Inbox { unread }) => {
            let m = inbox::Steer::Message { id: h.message.clone(), text, origin, at: jiff::Timestamp::now().to_string() };
            inbox::deliver_in(&p.daemon, session, &m, p.wait, unread)
        }
        Ok(Target::GruntasRun) => say(p, session, &crate::neutral::steer_framed(&text, &origin)),
        Err(refused) => refused,
    };
    match answer {
        HostAnswer::Delivered { .. } => {
            heard(dir);
            true
        }
        // Said no to, by its reader: the same message is never read again,
        // so the next is a new one.
        HostAnswer::Refused { .. } if inbox::refused(&p.daemon, session, &h.message) => {
            let _ = update(dir, |h| h.message = gruntas_store::new_id());
            false
        }
        _ => false,
    }
}

/// `text` given to `session`, one gruntas runs. Started from a sentence, it
/// takes it in a turn that runs; else the server's start path begins one for
/// it (`direction::told`), once nothing of the session is to be taken up
/// again, and never beside that. One the person stopped, or whose harness
/// died, begins nothing more: its end waits to be collected.
fn say(p: &Post, session: &str, text: &str) -> HostAnswer {
    let socket = crate::detached::socket_of(Some(&p.home), session).unwrap_or_else(|| p.daemon.join(crate::daemon::SOCKET));
    let wake = |begins| run::wake(&socket, &p.version, &p.sessions, session, text, begins);
    let taken = || HostAnswer::Delivered { session: session.to_string() };
    match direction::state_in(&p.daemon, session) {
        Ok(None) => wake(true),
        Ok(Some(SessionState::Ended | SessionState::Failed)) => taken(),
        Ok(Some(_)) => match wake(false) {
            HostAnswer::Refused { code, .. } if code == refusal::NOTHING_RUNNING && direction::told(session, text) => taken(),
            answer => answer,
        },
        Err(e) => HostAnswer::refused("host_failed", e),
    }
}

// ---- Following ----

/// How the backlog tasks of these ids ended: those that have.
pub type BacklogEnds = Box<dyn Fn(&[String]) -> Vec<(String, End)> + Send>;

/// When a session that did not take a message is tried again.
#[derive(Default)]
struct Tries(HashMap<String, (u32, Instant)>);

impl Tries {
    fn due(&self, id: &str) -> bool {
        self.0.get(id).is_none_or(|(_, next)| Instant::now() >= *next)
    }

    fn failed(&mut self, id: &str) {
        let n = self.0.get(id).map_or(0, |(n, _)| *n) + 1;
        let wait = Duration::from_secs(5 << n.min(6));
        self.0.insert(id.into(), (n, Instant::now() + wait));
    }
}

/// One look at the handles in `s`'s home: those with no driver are taken
/// up, those in the backlog that ended are said so, those whose session has
/// not heard are told, and the old ones are let go.
fn look(s: &Starter, p: &Post, backlog: &BacklogEnds, asked: &mut Option<Instant>, tries: &mut Tries) {
    let handles = all(&s.home);
    let open: Vec<&(PathBuf, Handle)> = handles.iter().filter(|(_, h)| h.ended.is_none()).collect();
    for (dir, h) in open.iter().filter(|(_, h)| h.kind != Kind::Backlog) {
        // One just made is its maker's to take up.
        if !held(dir) && now_ms().saturating_sub(h.started_ms) > 5_000 {
            take_up(s, dir);
        }
    }
    let queued: Vec<String> = open.iter().filter(|(_, h)| h.kind == Kind::Backlog).map(|(_, h)| h.id.clone()).collect();
    let ran_here = |id: &String| crate::detached::dir(&s.home, id).and_then(|d| crate::detached::read(&d)).is_some_and(|r| r.ended.is_some());
    if !queued.is_empty() && (queued.iter().any(ran_here) || asked.is_none_or(|at| at.elapsed() >= BACKLOG_EVERY)) {
        *asked = Some(Instant::now());
        for (id, e) in backlog(&queued) {
            if let Some(dir) = dir(&s.home, &id) {
                end(&dir, e);
            }
        }
    }
    let ended: Vec<(PathBuf, Handle)> = all(&s.home).into_iter().filter(|(_, h)| h.ended.is_some()).collect();
    for (dir, h) in ended.iter().filter(|(_, h)| h.heard_ms.is_none() && h.asked_by.is_some()) {
        // Its driver tells it first.
        if held(dir) || !tries.due(&h.id) {
            continue;
        }
        if tell(p, dir) {
            tries.0.remove(&h.id);
        } else {
            tries.failed(&h.id);
        }
    }
    let over = ended.len().saturating_sub(MOST_KEPT);
    for (n, (dir, h)) in ended.iter().enumerate() {
        if n < over || h.ended.as_ref().is_some_and(|e| now_ms().saturating_sub(e.at_ms) > KEPT_MS) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    prune(&s.home);
}

/// What `placed` kept of a task nobody's handle is of, whose process went
/// before it let it go, removed once it is as old as a handle gets.
fn prune(home: &Path) {
    let Ok(entries) = std::fs::read_dir(home.join(DIR)) else { return };
    for dir in entries.flatten().map(|e| e.path()).filter(|d| !d.join(HANDLE).exists()) {
        let old = std::fs::metadata(&dir).and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|e| e.as_millis() as i64 > KEPT_MS));
        if old {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Follows what sessions here delegated, for the server, on a thread of its
/// own until the process ends: a look (`look`) every `detached::EVERY`.
pub fn follow(s: Starter, p: Post, backlog: BacklogEnds) {
    let run = move || {
        let (mut asked, mut tries) = (None, Tries::default());
        loop {
            look(&s, &p, &backlog, &mut asked, &mut tries);
            std::thread::sleep(crate::detached::EVERY);
        }
    };
    if let Err(e) = std::thread::Builder::new().name("gruntas-delegated".into()).spawn(run) {
        eprintln!("gruntas: delegated tasks are not followed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000a1";

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-handles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("daemon")).unwrap();
        d
    }

    fn post(home: &Path) -> Post {
        Post { wait: Duration::from_millis(1500), ..Post::new(home.into(), home.join("daemon"), home.join("sessions"), "t".into()) }
    }

    fn registered(home: &Path) {
        use crate::protocol::{Activity, PluginHarness, Registration};
        let mut r = crate::daemon::registry::Registry::default();
        r.apply(&Activity::Register(Registration { session_id: SESSION.into(), harness: PluginHarness::Pi, harness_pid: None, config_home: None, cwd: Some("/r".into()), repository: None, transcript_path: None, attendance: None }));
        r.save(&home.join("daemon")).unwrap();
    }

    fn ended(home: &Path) -> PathBuf {
        let h = Handle::new(&gruntas_store::new_id(), Kind::Task, "tidy the docs", Some(SESSION.into()));
        let dir = create(home, &h, None).unwrap();
        end(&dir, End::new("done", "done on desk in 0m04s\n\ntidied", serde_json::json!({ "machine": "desk" })));
        dir
    }

    /// The messages in the session's inbox, and an ack written for each.
    fn reads(home: &Path, outcome: &str) -> Vec<(String, String)> {
        let text = std::fs::read_to_string(inbox::path(&home.join("daemon"), SESSION)).unwrap_or_default();
        let got: Vec<(String, String)> = text.lines().filter_map(|l| match serde_json::from_str(l).unwrap() { inbox::Steer::Message { id, text, .. } => Some((id, text)), _ => None }).collect();
        if got.is_empty() {
            return got;
        }
        let acks: String = got.iter().map(|(id, _)| format!("{{\"id\":\"{id}\",\"outcome\":\"{outcome}\"}}\n")).collect();
        std::fs::write(inbox::acks_path(&home.join("daemon"), SESSION), acks).unwrap();
        got
    }

    fn reader(home: PathBuf, outcome: &'static str) -> std::thread::JoinHandle<Vec<(String, String)>> {
        std::thread::spawn(move || {
            for _ in 0..200 {
                let got = reads(&home, outcome);
                if !got.is_empty() {
                    return got;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Vec::new()
        })
    }

    /// OC08: the session that delegated a task is woken with its outcome,
    /// once: not again by the next to look, and not at all once it read the
    /// end itself.
    #[test]
    fn oc08_a_delegating_session_hears_an_end_once() {
        let home = home("once");
        registered(&home);
        let dir = ended(&home);
        let took = reader(home.clone(), "delivered");
        assert!(tell(&post(&home), &dir));
        let got = took.join().unwrap();
        assert_eq!(got.len(), 1);
        let h = read(&dir).unwrap();
        assert!(got[0].1.starts_with("<steer from an agent on desk>\nThe task you delegated, ") && got[0].1.contains("(tidy the docs), is done.\n\ndone on desk in 0m04s") && got[0].1.contains(&format!("gruntas_collect with task_id {}", h.id)), "{}", got[0].1);
        assert!(h.heard_ms.is_some() && tell(&post(&home), &dir), "nothing more to say");
        assert_eq!(std::fs::read_to_string(inbox::path(&home.join("daemon"), SESSION)).unwrap().lines().count(), 1);
        let collected = ended(&home);
        heard(&collected);
        assert!(tell(&post(&home), &collected));
        assert_eq!(std::fs::read_to_string(inbox::path(&home.join("daemon"), SESSION)).unwrap().lines().count(), 1, "it read the end itself");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: a handle already heard is answered so while another holds its
    /// lock; one not heard yet waits for whoever has it.
    #[test]
    fn oc08_an_end_already_heard_waits_for_no_lock() {
        let home = home("heard");
        let dir = ended(&home);
        let other = std::fs::File::create(dir.join("tell.lock")).unwrap();
        other.try_lock().unwrap();
        assert!(!tell(&post(&home), &dir), "another tells it now");
        heard(&dir);
        assert!(tell(&post(&home), &dir), "nothing more to say");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: while a collect waits, whichever process it is in, its session
    /// is not told the end as well; once none does, it is.
    #[test]
    fn oc08_an_end_a_collect_waits_for_is_not_told_too() {
        let home = home("collecting");
        registered(&home);
        let dir = ended(&home);
        let (one, other) = (collecting(&dir).unwrap(), collecting(&dir).unwrap());
        assert!(!tell(&post(&home), &dir));
        drop(one);
        assert!(!tell(&post(&home), &dir), "another still waits");
        assert!(!inbox::path(&home.join("daemon"), SESSION).exists(), "nothing was sent");
        drop(other);
        let took = reader(home.clone(), "delivered");
        assert!(tell(&post(&home), &dir));
        assert_eq!(took.join().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: what was kept of a task with no handle goes once it is old, and
    /// not before; a handle's own directory is not taken for one.
    #[test]
    fn oc08_a_placed_job_nobody_let_go_is_pruned() {
        let home = home("prune");
        let at = JobAt { machine: "a".into(), chain_name: None, device: "d".into(), child: "c".into(), why: "w".into(), account: "claude".into(), owner: None, job_session: "s".into() };
        let job = Bundle { v: 1, session: "s".into(), base: "abc".into(), subdir: String::new(), diff: Vec::new(), untracked: Vec::new(), transcript: None, commits: Vec::new(), prompt: "p".into(), trust: None };
        let place = || {
            let id = gruntas_store::new_id();
            placed(&home, &id, &at, &job);
            home.join(DIR).join(id)
        };
        let (old, new) = (place(), place());
        let open = create(&home, &Handle::new(&gruntas_store::new_id(), Kind::Backlog, "d", None), None).unwrap();
        assert!(old.join(JOB).exists() && new.join(JOB).exists());
        let long_ago = std::time::SystemTime::now() - Duration::from_millis(KEPT_MS as u64 + 60_000);
        for d in [&old, &open] {
            std::fs::File::open(d).unwrap().set_modified(long_ago).unwrap();
        }
        let s = Starter { exe: "/nonexistent".into(), home: home.clone(), scope: false };
        let backlog: BacklogEnds = Box::new(|_| Vec::new());
        look(&s, &post(&home), &backlog, &mut None, &mut Tries::default());
        assert_eq!((old.exists(), new.exists(), open.exists()), (false, true, true));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: a session that is away hears when it is back, by the same
    /// message, so one it took and never said so is not taken twice; one
    /// its reader refused is sent as a new one.
    #[test]
    fn oc08_an_end_waits_for_a_session_that_is_away() {
        let home = home("away");
        let dir = ended(&home);
        let quick = Post { wait: Duration::ZERO, ..post(&home) };
        assert!(!tell(&quick, &dir), "no such session here now");
        registered(&home);
        assert!(!tell(&quick, &dir), "nobody reads its inbox yet");
        let first = read(&dir).unwrap().message;
        assert_eq!(reads(&home, "refused")[0].0, first);
        assert!(!tell(&quick, &dir));
        let second = read(&dir).unwrap().message;
        assert_ne!(first, second, "refused, so never read again under that id");
        // Before its reader looks, which would take the old messages for it.
        let _ = std::fs::remove_file(inbox::path(&home.join("daemon"), SESSION));
        let took = reader(home.clone(), "delivered");
        assert!(tell(&post(&home), &dir));
        assert_eq!(took.join().unwrap().last().unwrap().0, second);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC08: a handle whose gruntas-mcp went is given a process that drives
    /// it, by one of those that look; one that is driven is left alone, and
    /// a command that went with its gruntas-mcp is lost.
    #[test]
    fn oc08_a_handle_with_no_driver_is_taken_up_by_one() {
        let home = home("driver");
        let script = home.join("fake");
        // It holds `live` as a driver does, for as long as it runs.
        std::fs::write(&script, r#"#!/usr/bin/env perl
use Fcntl ":flock";
(my $home = $0) =~ s{/[^/]*$}{};
open(my $s, ">>", "$home/started"); print $s "$ARGV[2]\n"; close $s;
open(my $live, ">", "$home/handles/$ARGV[2]/live"); flock($live, LOCK_EX);
sleep 3;
"#).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let s = Starter { exe: script, home: home.clone(), scope: false };
        let spec = TaskSpec { description: "d".into(), prompt: "p".into(), cwd: home.clone(), host: None, model: Default::default(), budget: Default::default(), permission_mode: None, session_mode: None, store: None, sending_session: None, strict: false, needs: Vec::new(), job: None, exec: None, commands: false, state: None, asked_by: None };
        let h = Handle::new(&gruntas_store::new_id(), Kind::Task, "d", None);
        let dir = create(&home, &h, Some(&spec)).unwrap();
        let started = || std::fs::read_to_string(home.join("started")).unwrap_or_default().lines().count();
        let mine = drive(&dir).unwrap();
        assert!(take_up(&s, &dir) && started() == 0, "its gruntas-mcp drives it");
        drop(mine);
        let both: Vec<_> = (0..2).map(|_| { let (s, dir) = (s.clone(), dir.clone()); std::thread::spawn(move || take_up(&s, &dir)) }).collect();
        assert!(both.into_iter().all(|t| t.join().unwrap()));
        assert_eq!((started(), read(&dir).unwrap().drivers), (1, 2), "one process, whoever looks");

        let run = Handle::new(&gruntas_store::new_id(), Kind::Run, "run: cargo test", None);
        let dir = create(&home, &run, Some(&spec)).unwrap();
        assert!(!take_up(&s, &dir));
        let e = read(&dir).unwrap().ended.unwrap();
        assert!(e.status == "lost" && e.text.contains("run: cargo test") && e.text.contains("which ended before it did"), "{e:?}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
