//! A task that was killed, going on (OC08; `gruntas_harness::detached`): the
//! process started for it again waits for the memory the task needs, as any
//! task does before it begins (`sizes::admit`), so it never starts its agent
//! into the pressure that killed it. With none here for `ELSEWHERE_AFTER`,
//! another of the person's machines with room takes it, whichever has room
//! first: from the worktree as it was left, told what the session had come
//! to, and what it does there lands back in that worktree. Either way the
//! task ends as if it had run on here.

use super::delegate::{self, Kept};
use gruntas_harness::detached::{self, Local, Record};
use gruntas_harness::handles;
use gruntas_harness::log;
use gruntas_harness::protocol::PermissionMode;
use gruntas_harness::sizes;
use gruntas_harness::sync::commands::Stopped;
use gruntas_harness::sync::placement::{self, Here, Outcome, Progress, TaskSpec};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long this machine is waited for before another is asked.
const ELSEWHERE_AFTER: Duration = Duration::from_secs(2 * 60);
/// How often the memory here is looked at while it is waited for.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// How long the others are left alone once none could take it.
const ASK_AGAIN: Duration = Duration::from_secs(5 * 60);

/// `ELSEWHERE_AFTER`, or the seconds a debug build's test sets.
fn elsewhere_after() -> Duration {
    let tested = std::env::var("GRUNTAS_TEST_ELSEWHERE_SECS").ok().and_then(|s| s.parse().ok()).filter(|_| cfg!(debug_assertions));
    tested.map_or(ELSEWHERE_AFTER, Duration::from_secs)
}

/// What a task's agent is told as it goes on.
fn prompt(why: &str, here: bool) -> String {
    let left = if here { "You are started again in the same session and the same worktree" } else { "You take it over, on another machine, from what it had come to: its uncommitted work is in this working tree" };
    format!("The process this task ran in ended part way: {why}. {left}. What had been running (a build, a test, a server) is gone. Look at the state of the work first, then finish the task as it was asked. This happens once: if you are stopped again, nothing starts the task a third time.\n\n{}", placement::RULES)
}

/// Where a killed task goes on.
pub(super) enum Goes {
    /// Here: its memory is booked for as long as this is held.
    Here(Option<sizes::Running>),
    /// It went on on another machine, and ended there: its work has landed
    /// in its worktree.
    Away(Box<Outcome>),
}

/// The session of `rec`, a task's here, when it can go on in it: its log and
/// its worktree are there.
fn session(rec: &Record) -> Option<(String, PathBuf)> {
    let id = rec.session.clone()?;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let log = log::sessions_dir(&env).ok()?.join(&id).join(log::EVENTS_FILE);
    let tree = PathBuf::from(rec.worktree.as_ref()?);
    (log.is_file() && tree.is_dir()).then_some((id, tree))
}

/// `spec`'s task as another machine goes on with it: in `cwd`, the worktree
/// it left its work in, told what `session` had come to.
fn away(session: &str, cwd: &Path, why: &str, spec: TaskSpec) -> TaskSpec {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let events = log::sessions_dir(&env).ok().and_then(|d| log::read_events(&d.join(session).join(log::EVENTS_FILE)).ok()).unwrap_or_default();
    TaskSpec { prompt: gruntas_harness::host::retold(&events, &prompt(why, false)), cwd: cwd.into(), ..spec }
}

/// A task of no session of its own, for `away` to be placed with.
fn plain(description: &str, model: &gruntas_harness::protocol::ModelRef, commands: bool) -> TaskSpec {
    // By the model alone: the account it ran on is this machine's.
    let model = gruntas_client::host_command::ModelChoice { instance: None, model: Some(model.model.clone()) };
    TaskSpec { description: description.into(), prompt: String::new(), cwd: PathBuf::new(), host: None, model, budget: Default::default(), permission_mode: None, session_mode: None, store: None, sending_session: None, strict: false, needs: Vec::new(), job: None, exec: None, commands, state: None, asked_by: None }
}

/// Waits for room for the task in `dir`, of the repository `origin`: here,
/// or, once this machine has had none for `ELSEWHERE_AFTER`, on the first
/// machine that has some, which goes on with `spec` (none: it goes on here
/// alone). `Err`: it went on elsewhere, and failed there.
pub(super) fn room(dir: &Path, origin: Option<&str>, spec: Option<TaskSpec>, waiting: &dyn Fn(Option<String>)) -> Result<Goes, String> {
    let home = gruntas_api::home::get().map_err(|e| e.fix())?;
    let kind = origin.map(sizes::task_kind);
    let admit = || sizes::admit(&home, kind.as_deref().and_then(|k| sizes::size(&home, k)).unwrap_or(sizes::UNKNOWN), &gruntas_harness::sync::announce::memory);
    let again = detached::read(dir).and_then(|r| r.back).and_then(|b| b.away);
    let since = Instant::now();
    let mut ask = elsewhere_after();
    let mut there = None;
    // Under way there when this process's own last was killed.
    if let (Some(id), Some(spec)) = (again.filter(|id| handles::placed_at(&home, id).is_some()), &spec) {
        there = super::synced::away().map(|p| (p.clone(), p.start_as(id, spec.clone(), Here::Worktree)));
    }
    loop {
        if let Some((placer, h)) = &there {
            match placer.placed(h, Duration::ZERO) {
                Ok(Progress::Running { machine, .. }) => {
                    waiting(Some(format!("it goes on on {machine}, as this machine has no room for it")));
                    detached::begin(dir);
                    let came = loop {
                        match placer.wait(h, LOOK_EVERY) {
                            Ok(Progress::Done(o)) => break Ok(Goes::Away(o.into())),
                            Ok(_) => {}
                            Err(f) => break Err(format!("it went on on {machine}, for want of room here: {f}")),
                        }
                    };
                    handles::unplaced(&home, &h.id);
                    return came;
                }
                Ok(Progress::Done(o)) => {
                    detached::begin(dir);
                    handles::unplaced(&home, &h.id);
                    return Ok(Goes::Away(o.into()));
                }
                Ok(_) => {}
                // None could take it: this machine is waited for.
                Err(_) => {
                    there = None;
                    ask = since.elapsed() + ASK_AGAIN;
                }
            }
        }
        match admit() {
            Ok(booked) => {
                // One just being sent is not started twice: it is stopped
                // there if it began.
                if let Some((placer, h)) = &there {
                    placer.cancel(h);
                    if placer.wait(h, Duration::from_secs(60)).is_ok() {
                        continue;
                    }
                    handles::unplaced(&home, &h.id);
                }
                waiting(None);
                detached::begin(dir);
                return Ok(Goes::Here(Some(booked)));
            }
            Err(why) => waiting(Some(format!("it was killed, and goes on once a machine has room for it: this one has none now ({why})"))),
        }
        if there.is_none() && since.elapsed() >= ask && let Some(spec) = &spec {
            there = super::synced::away().map(|p| {
                let id = gruntas_store::new_id();
                let _ = detached::update(dir, |r| {
                    if let Some(b) = &mut r.back {
                        b.away = Some(id.clone());
                    }
                });
                (p.clone(), p.start_as(id, spec.clone(), Here::Worktree))
            });
            ask = since.elapsed() + ASK_AGAIN;
        }
        std::thread::sleep(if there.is_some() { Duration::from_millis(500) } else { LOOK_EVERY.min(elsewhere_after().max(Duration::from_millis(500))) });
    }
}

/// The task `l` run in this process, a task's own: from the start, or, when
/// it was killed, from where it stopped. Why it waits is told `waiting`.
pub(super) fn run(l: &Local, waiting: &dyn Fn(Option<String>)) -> Result<Kept, String> {
    let dir = detached::own();
    let killed = dir.as_deref().and_then(|d| detached::read(d)).and_then(|r| r.back.clone().map(|b| (r, b)));
    let (Some(dir), Some((rec, back))) = (dir.as_deref(), killed) else {
        let _room = delegate::admitted(&l.cwd, waiting);
        dir.iter().for_each(|d| detached::begin(d));
        return delegate::turn(l, None);
    };
    let origin = gruntas_client::project::remote_url(&l.cwd).map(|(o, _)| o);
    let left = session(&rec);
    let spec = left.as_ref().map(|(session, tree)| {
        // Where in the repository it was asked for.
        let top = gruntas_harness::trust::root(&l.cwd);
        let cwd = l.cwd.strip_prefix(&top).map_or_else(|_| tree.clone(), |sub| tree.join(sub));
        // Held to what it was asked in, and to `plan` where it was in that.
        let mode = l.mode.filter(|m| *m == PermissionMode::Plan).or(l.asked);
        away(session, &cwd, &back.why, TaskSpec { budget: l.budget, permission_mode: mode, needs: l.needs.clone(), ..plain(&rec.description, &l.model, l.commands) })
    });
    match room(dir, origin.as_deref(), spec, waiting)? {
        // It had not begun: nothing of it is lost.
        Goes::Here(_room) => match &left {
            Some((session, _)) => delegate::turn(&Local { prompt: prompt(&back.why, true), ..l.clone() }, Some(session)),
            None => delegate::turn(l, None),
        },
        Goes::Away(o) => Ok(Kept { failed: None, acted: o.unfinished.is_none(), summary: o.summary, usage: o.usage, worktree: rec.worktree, denied: o.denied, peak_memory_bytes: o.peak_memory_bytes }),
    }
}

/// Where another machine's task, killed here, goes on.
pub(super) enum Sent {
    /// Here, in the child's session, told this, its memory booked
    /// (`commands::resume_run`).
    Here(Stopped, Option<sizes::Running>, String),
    /// It ended on another machine (`commands::finish_away`).
    Away(Stopped, Box<Outcome>),
}

/// The task `task` another machine sent, killed in the process `dir`'s
/// record names, once a machine has room for it.
pub(super) fn sent(dir: &Path, task: &gruntas_client::host_command::RunTask, sessions: &Path) -> Result<Sent, String> {
    let rec = detached::read(dir).ok_or("its record is gone")?;
    let why = rec.back.as_ref().map(|b| b.why.clone()).unwrap_or_default();
    let stopped = Stopped::read(sessions, rec.session.as_deref().unwrap_or_default())?;
    let spec = away(&stopped.session, &stopped.cwd, &why, TaskSpec { budget: task.budget, permission_mode: task.permission_mode, ..plain(&rec.description, &task.model, task.commands) });
    let waiting = |w| {
        let _ = detached::update(dir, |r| r.waiting = w);
    };
    Ok(match room(dir, Some(&task.origin), Some(spec), &waiting)? {
        Goes::Here(room) => Sent::Here(stopped, room, prompt(&why, true)),
        Goes::Away(o) => Sent::Away(stopped, o),
    })
}
