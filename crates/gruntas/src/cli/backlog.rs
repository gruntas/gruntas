//! `gruntas backlog` (FL19): the delegated tasks waiting for spare tokens or
//! running detached from the agent that queued them, on any of the
//! person's machines (`gruntas_harness::sync::backlog`). `list`, `show`
//! and `cancel` for the person and gruntas-mcp's `gruntas_backlog`; `queue`
//! for `gruntas_delegate`'s `priority: idle` and `detach: true`; and `run`,
//! the process of its own a detached `now` task runs in, which outlives the
//! supervisor that queued it and the server (`gruntas_harness::detached`,
//! OC07).
//!
//! **What a task is said to be** is what it is. A task whose runner is gone
//! is lost: this machine's server writes so for its own (`settle`), and a
//! reader here sees it without it (`standing`). One on a machine that went
//! offline is unreachable for as long as it is (`unheard`): asleep, it may
//! go on. Silent for longer, with no word that it sleeps, its task is taken
//! over by another machine, once (OC09, `gruntas_harness::sync::takeover`);
//! the run here of a task that was finds so, stops, and keeps what it did on
//! a branch of its own (`copy_branch`), never writing over the other's end.
//! A task whose turn ended with the work not done is failed, what it
//! did do kept, never done.

use super::sessions::emit_data;
use super::Ctx;
use crate::output::problem::Problem;
use base64::Engine as _;
use gruntas_api::{fail, Error};
use gruntas_client::store::backlog::{BacklogTask, Priority, TaskState, MAX_JOB};
use gruntas_harness::detached;
use gruntas_harness::sync::backlog::{Backlog, Changed, Entry, Quiet, Read};
use gruntas_harness::sync::handoff;
use gruntas_harness::sync::placement::{self, Here, Placer, Progress, TaskSpec};
use gruntas_harness::sync::takeover::{self, Peer, Standing};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a running task's record is read for a request to stop.
const LOOK_EVERY: Duration = Duration::from_secs(15);

/// `s` with no control characters, as a terminal shows it.
fn printable(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// This machine's keys and registry client, what the backlog is read and
/// written with.
struct Parts {
    announcer: gruntas_harness::sync::announce::Announcer,
    signing: gruntas_client::e2e::SigningKey,
}

fn parts(ctx: &mut Ctx) -> Result<Parts, Error> {
    super::synced::ready(ctx)?;
    let signing = super::synced::keys(ctx)?.signing()?;
    let announcer = super::synced::announcer(ctx, false)?;
    Ok(Parts { announcer, signing })
}

fn opened(p: &Parts) -> Result<Backlog<'_>, Error> {
    let a = &p.announcer;
    Backlog::open(&a.api, &a.keys, &a.chain, a.device, &p.signing).map_err(|e| fail("backlog_unavailable", e))
}

fn changed(e: Changed) -> Error {
    match e {
        Changed::Conflict => fail("backlog_conflict", "another of your machines changed the task first: run the command again"),
        Changed::Failed(why) => fail("backlog_unavailable", why),
    }
}

/// Every task of `b` as it stands now (OC07): this machine's own whose
/// runner is gone is lost, its server up to say so (`settle`) or not, and
/// one on a machine that is offline is unreachable for as long as it is,
/// with what it waits for (OC09). The records are left alone: that machine,
/// back, says itself what became of it, or another takes it over.
fn standing(p: &Parts, b: &Backlog<'_>) -> Result<Vec<Entry>, Error> {
    // Looked at before the backlog is read: a runner says its end there
    // first, and is gone after.
    let runs = super::providers::gruntas_dir().map(|home| runners(&home, now_ms())).unwrap_or_default();
    let Read { mut tasks, silences } = b.read().map_err(|e| fail("backlog_unavailable", e))?;
    let me = b.me();
    for e in &mut tasks {
        if let Some(end) = orphaned(&e.task, &me, runs.get(&e.task.task).copied(), now_ms()) {
            e.task.state = end;
        }
    }
    if !tasks.iter().any(|e| e.task.held_by().is_some_and(|by| by != me)) {
        return Ok(tasks);
    }
    // Not read, nothing is said of another machine.
    let Ok(presences) = p.announcer.api.list_presences() else { return Ok(tasks) };
    let peers = takeover::peers(&p.announcer, &presences);
    // This machine too, as its server last announced it.
    let own = presences.iter().find(|x| x.online && x.device.eq_ignore_ascii_case(&me)).and_then(|x| gruntas_client::presence::open(&x.sealed, &p.announcer.device, &p.announcer.keys, &p.announcer.chain).ok());
    let there: Vec<placement::Candidate> = own.iter().chain(peers.iter().filter_map(|x| if let Standing::Here(a) = &x.standing { Some(&**a) } else { None })).map(takeover::candidate).collect();
    for e in &mut tasks {
        away(&mut e.task, &me, &peers, &silences, &there, now_ms());
    }
    Ok(tasks)
}

/// The tasks with a record of a runner in `home`, and whether it runs.
fn runners(home: &Path, now: i64) -> std::collections::HashMap<String, bool> {
    detached::all(home).into_iter().map(|(dir, r)| (r.id.clone(), r.ended.is_none() && !detached::gone(&dir, &r, now))).collect()
}

/// `t` as it reads when the machine that runs it is offline: unreachable,
/// since it may be asleep and the task go on once it wakes, with what it
/// waits for (`BacklogTask::waits`). Left as it is for any other, this
/// machine's own (`orphaned` says those), one claimed within `CLAIMED`, and
/// one whose own process says it lives. `there`: the machines that could
/// take it over.
fn away(t: &mut BacklogTask, me: &str, peers: &[Peer], silences: &[Quiet], there: &[placement::Candidate], now: i64) {
    let Some(by) = t.held_by().filter(|by| *by != me) else { return };
    let standing = peers.iter().find(|p| p.device.eq_ignore_ascii_case(by)).map(|p| &p.standing);
    // It said it sleeps, and is not gone yet.
    if matches!(standing, Some(Standing::Here(_))) || silences.iter().any(|q| !q.silence.over && q.silence.silent.eq_ignore_ascii_case(by) && q.silence.lives.contains(&t.task)) {
        return;
    }
    let minutes = takeover::SILENT_FOR.as_secs() / 60;
    let waits = match standing {
        Some(Standing::Asleep) => Some("That machine said it was going to sleep, and goes on with the task when it wakes.".to_string()),
        Some(Standing::Silent { .. } | Standing::Gone) if t.moved.is_some() => Some(format!("It was taken over from another machine once already, so nothing starts it again: it is lost once its machine has been silent for {minutes} minutes.")),
        Some(Standing::Silent { .. } | Standing::Gone) => Some(match takeover::waits_for(there, t) {
            Ok(()) => format!("Another of your machines takes it over once its machine has been silent for {minutes} minutes."),
            Err(why) => format!("Nothing can take it over now: {why}."),
        }),
        _ => None,
    };
    if let TaskState::Running { at_ms, unreachable, .. } = &mut t.state {
        if now - *at_ms <= CLAIMED.as_millis() as i64 {
            return;
        }
        *unreachable = true;
    }
    t.waits = waits;
}

/// How long after a task is claimed its runner may not be there yet.
const CLAIMED: Duration = Duration::from_secs(45);

/// This machine's tasks in the backlog whose runner is gone (OC07), said
/// there: lost, or canceled when it was asked to stop. The server asks as it
/// starts, and whenever a runner is lost; whether it could, so that it asks
/// again when the registry was not reached.
pub(super) fn settle(ctx: &mut Ctx) -> bool {
    if super::synced::ready(ctx).is_err() {
        // No sync, no backlog.
        return true;
    }
    let Ok(home) = super::providers::gruntas_dir() else { return true };
    let Ok(p) = parts(ctx) else { return false };
    let Ok(b) = opened(&p) else { return false };
    let Ok(all) = b.all() else { return false };
    let (me, now) = (b.me(), now_ms());
    let runners = runners(&home, now);
    let mut done = true;
    for e in &all {
        let runs = runners.get(&e.task.task).copied();
        // Another's now, and nothing here goes on with it (OC09).
        if runs == Some(false) && e.task.moved.as_ref().is_some_and(|m| m.from == me) {
            keep_copy(&home, &e.task.task);
        }
        let Some(end) = orphaned(&e.task, &me, runs, now) else {
            // One just claimed whose runner is not there yet is looked at
            // again.
            done &= runs.is_some() || orphaned(&e.task, &me, runs, i64::MAX).is_none();
            continue;
        };
        match b.change(e, |t| t.state = end.clone()) {
            Ok(_) => eprintln!("gruntas: backlog task {} is {}: its runner on this machine is gone", e.task.task, end.word()),
            // Its runner, or another machine, wrote it since: it has a say.
            Err(Changed::Conflict) => done = false,
            Err(Changed::Failed(_)) => done = false,
        }
    }
    done
}

/// What the task `t` is once its runner on this machine (`me`) is gone:
/// none while it `runs`, as its record says, or when it is not this
/// machine's to say. With no record of a runner it has `CLAIMED` to have
/// one. One queued here to run now that no runner took up waits for nothing.
fn orphaned(t: &BacklogTask, me: &str, runs: Option<bool>, now: i64) -> Option<TaskState> {
    let gone = |since: i64| runs.map_or(now.saturating_sub(since) > CLAIMED.as_millis() as i64, |r| !r);
    match &t.state {
        TaskState::Waiting if t.priority == Priority::Now && t.queued_by == me && gone(t.queued_at_ms) => Some(TaskState::lost(me, now, "its process went before it was placed. Queue it again to run it")),
        TaskState::Running { by, at_ms, .. } if by == me && gone(*at_ms) => Some(TaskState::lost(me, now, "its process is gone: it was killed, ran out of memory, or the machine restarted. Queue it again to run it")),
        TaskState::Stopping { by, at_ms } if by == me && gone(*at_ms) => Some(TaskState::Canceled { by: me.into(), at_ms: now }),
        _ => None,
    }
}

/// `3m`, `2h`, `4d`.
fn age(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    match s {
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// A task as `--json` and gruntas-mcp show it: everything but its job.
pub(crate) fn row(t: &BacklogTask, full: bool) -> Value {
    let mut v = json!({ "task_id": t.task, "description": t.description, "priority": t.priority, "state": t.state.word(), "detail": t.state, "origin": t.origin, "model": t.model, "needs": t.needs, "queued_at_ms": t.queued_at_ms, "queued_by": t.queued_by });
    if let Some(m) = &t.moved {
        v["taken_over_from"] = json!(m.from);
    }
    if let Some(why) = &t.waits {
        v["waits"] = json!(why);
    }
    if full {
        v["prompt"] = json!(t.prompt);
    }
    v
}

pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    let p = parts(ctx)?;
    let all = standing(&p, &opened(&p)?)?;
    let summary = format!("{} backlog task{}", all.len(), if all.len() == 1 { "" } else { "s" });
    if ctx.format != super::output::Format::Human {
        return emit_data(ctx, json!({ "tasks": all.iter().map(|e| row(&e.task, false)).collect::<Vec<_>>() }), summary);
    }
    let out = &mut *ctx.io.stdout;
    if all.is_empty() {
        let _ = writeln!(out, "The backlog is empty. gruntas_delegate with priority idle, or detach, adds to it.");
        return Ok(());
    }
    let now = now_ms();
    for e in &all {
        let t = &e.task;
        let priority = match t.priority {
            Priority::Now => "now",
            Priority::Idle => "idle",
        };
        // Its whole id: the first digits are the same for tasks queued
        // within about a minute, so they name none of them (OC07).
        let _ = writeln!(out, "{}  {:<4}  {:<11}  {:>4}  {}  ({})", t.task, priority, t.state.word(), age(now - t.queued_at_ms), printable(&t.description), t.origin);
    }
    Ok(())
}

/// The lines that say how a task ended, or where it is.
pub(crate) fn told(t: &BacklogTask) -> String {
    let moved = t.moved.as_ref().map(|m| format!("\n\nIt was taken over from device {}, which went silent, and started again from the beginning.", &m.from[..m.from.len().min(8)])).unwrap_or_default();
    format!("{}{moved}", stands(t))
}

/// `told`, but for where it was taken over from.
fn stands(t: &BacklogTask) -> String {
    match &t.state {
        TaskState::Waiting => format!("Waiting for a machine to run it.{}", t.waits.as_ref().map(|w| format!(" The machine that queued it is offline. {w}")).unwrap_or_default()),
        TaskState::Running { by, unreachable: true, .. } => format!("Unreachable: device {}, which runs it, is offline, asleep or gone. {}", &by[..by.len().min(8)], t.waits.as_deref().unwrap_or("When it is back, it says what became of the task.")),
        TaskState::Running { by, .. } => format!("Running, on device {}.", &by[..by.len().min(8)]),
        TaskState::Stopping { .. } => "Asked to stop; the machine running it is stopping it.".into(),
        TaskState::Done { summary, branch, worktree, account, by, .. } => {
            let mut s = format!("Done on device {}", &by[..by.len().min(8)]);
            if let Some(a) = account {
                s.push_str(&format!(", on {a}"));
            }
            if t.priority == Priority::Idle {
                s.push_str(", on spare tokens");
            }
            s.push('.');
            if let Some(b) = branch {
                s.push_str(&format!(" Its changes are on branch {b}"));
                if let Some(w) = worktree {
                    s.push_str(&format!(", in the worktree {w} on that machine"));
                }
                s.push('.');
            } else {
                s.push_str(" It changed no files.");
            }
            format!("{s}\n\n{summary}")
        }
        TaskState::Failed { reason, lost, branch, worktree, by, .. } => {
            let mut s = format!("{}: {reason}", if *lost { "Lost" } else { "Failed" });
            if let Some(b) = branch {
                s.push_str(&format!("\n\nWhat it had done is on branch {b}"));
                if let Some(w) = worktree {
                    s.push_str(&format!(", in the worktree {w} on device {}", &by[..by.len().min(8)]));
                }
                s.push('.');
            }
            s
        }
        TaskState::Canceled { .. } => "Canceled while it ran.".into(),
    }
}

pub(super) fn show(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| Error::from(Problem::new("missing_argument", "Name the task").fix("Like this", "gruntas backlog show <task-id>")))?;
    let p = parts(ctx)?;
    let b = opened(&p)?;
    let found = b.find(id).map_err(|e| fail("unknown_task", e))?;
    let e = standing(&p, &b)?.into_iter().find(|e| e.task.task == found.task.task).unwrap_or(found);
    if ctx.format != super::output::Format::Human {
        return emit_data(ctx, row(&e.task, true), told(&e.task));
    }
    let t = &e.task;
    let _ = writeln!(ctx.io.stdout, "{}  {}\n{}\n\n{}", t.task, printable(&t.description), t.origin, told(t));
    Ok(())
}

pub(super) fn cancel(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| Error::from(Problem::new("missing_argument", "Name the task").fix("Like this", "gruntas backlog cancel <task-id>")))?;
    let said = cancel_task(ctx, id)?;
    if ctx.format == super::Format::Human {
        let _ = writeln!(ctx.io.stdout, "{said}");
        return Ok(());
    }
    emit_data(ctx, json!({ "task": id }), said)
}

/// Cancels the backlog task `id`: what came of it.
pub(crate) fn cancel_task(ctx: &mut Ctx, id: &str) -> Result<String, Error> {
    let p = parts(ctx)?;
    let b = opened(&p)?;
    let e = b.find(id).map_err(|e| fail("unknown_task", e))?;
    let did = b.cancel(&e, now_ms()).map_err(changed)?;
    Ok(format!("Backlog task {}: {did}.", e.task.task))
}

/// The backlog task `id`, for gruntas_collect: none when there is no such
/// task, or the backlog cannot be read.
pub(crate) fn find(ctx: &mut Ctx, id: &str) -> Option<BacklogTask> {
    let p = parts(ctx).ok()?;
    let b = opened(&p).ok()?;
    standing(&p, &b).ok()?.into_iter().find(|e| e.task.task == id).map(|e| e.task)
}

/// How those of the backlog tasks `ids`, queued from here, ended, that have
/// (OC08, `gruntas_harness::handles`): as the backlog has them, since one
/// whose machine is only offline (`standing`) has not. None when the backlog
/// is not read.
pub(super) fn ends(ids: &[String]) -> Vec<(String, gruntas_harness::handles::End)> {
    let all = here(|ctx| {
        let p = parts(ctx).ok()?;
        opened(&p).ok()?.all().ok()
    });
    all.unwrap_or_default().iter().map(|e| &e.task).filter(|t| ids.contains(&t.task) && t.state.ended()).map(|t| (t.task.clone(), end_of(t))).collect()
}

/// How the ended backlog task `t` ended, as its session is told.
fn end_of(t: &BacklogTask) -> gruntas_harness::handles::End {
    let status = match &t.state {
        TaskState::Failed { reason, lost: false, .. } if reason.starts_with(NOT_DONE) => "unfinished",
        s => s.word(),
    };
    gruntas_harness::handles::End::new(status, told(t), row(t, false))
}

/// How a task that ended with its work not done begins to say so.
const NOT_DONE: &str = "it ended, and is not done: ";

/// Every backlog task, for gruntas_backlog.
pub(crate) fn all(ctx: &mut Ctx) -> Result<Vec<BacklogTask>, Error> {
    let p = parts(ctx)?;
    Ok(standing(&p, &opened(&p)?)?.into_iter().map(|e| e.task).collect())
}

/// `body` with this process's own context, the default flags: how
/// gruntas-mcp's tools reach the backlog.
pub(crate) fn here<R>(body: impl FnOnce(&mut Ctx) -> R) -> R {
    super::host::own_ctx(&super::flags::Flags::default(), body)
}

/// What `gruntas_delegate` queues.
pub(crate) struct Queued {
    pub prompt: String,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub needs: Vec<String>,
    pub priority: Priority,
    /// It will run commands (OC07).
    pub commands: bool,
    /// The mode of the session that queues it.
    pub mode: Option<gruntas_harness::protocol::PermissionMode>,
    /// The checkout as it starts from it (`TaskSpec::state`).
    pub state: Option<gruntas_harness::worktree::frozen::Frozen>,
    /// The session here that queues it.
    pub asked_by: Option<String>,
}

/// `q` in the backlog, its job packed from its working tree now: its id. A
/// `now` task is then run by a process of its own (`spawn_runner`).
pub(crate) fn queue(ctx: &mut Ctx, q: Queued) -> Result<String, Error> {
    let (origin, clone_url) = gruntas_client::project::remote_url(&q.cwd).ok_or_else(|| fail("no_origin", "this repository has no origin remote another machine could clone, so its task cannot wait in the backlog"))?;
    let task = gruntas_store::new_id();
    let mut bundle = handoff::pack_own_job(&q.cwd, &task, &q.prompt, false, q.state.as_ref()).map_err(|e| fail("job_unpacked", e))?;
    // What this machine trusts there travels with it (FL21).
    bundle.trust = gruntas_api::home::get().ok().and_then(|h| gruntas_harness::sync::fleet::trust_store(&h).print_of(&gruntas_harness::trust::root(&q.cwd)));
    let job = bundle.encode();
    if job.len() > MAX_JOB {
        return Err(fail("job_too_big", format!("this task carries {} KiB of uncommitted or unpushed work, more than the backlog keeps ({} KiB): push it, or delegate without priority idle or detach", job.len() / 1024, MAX_JOB / 1024)));
    }
    let p = parts(ctx)?;
    let b = opened(&p)?;
    let description: String = q.prompt.trim().lines().next().unwrap_or_default().chars().take(80).collect();
    let t = BacklogTask { task: task.clone(), description, prompt: q.prompt, origin, clone_url, model: q.model, needs: q.needs, commands: q.commands, mode: q.mode, priority: q.priority, queued_at_ms: now_ms(), queued_by: b.me(), asked_by: q.asked_by, yields: false, moved: None, waits: None, job: base64::engine::general_purpose::STANDARD.encode(&job), state: TaskState::Waiting };
    let queued = b.queue(&t).map_err(changed)?;
    // The session that queued it hears how it ends (OC08).
    super::handles::queued(&t);
    if q.priority == Priority::Now
        && let Err(e) = start_runner(&t, &q.cwd)
    {
        super::handles::forget(&t.task);
        // Nothing would ever run it: it does not wait for a runner that
        // never comes.
        let _ = b.remove(&queued);
        return Err(fail("backlog_unstarted", format!("the task's runner did not start, so it was not queued: {e}")));
    }
    Ok(task)
}

/// `gruntas backlog run <task>` started in a process of the task's own
/// (OC07, `gruntas_harness::detached`): it outlives a supervisor that exits,
/// and the server.
fn start_runner(t: &BacklogTask, cwd: &Path) -> Result<(), String> {
    let home = super::providers::gruntas_dir().map_err(|e| e.fix())?;
    let s = detached::Starter::new(super::delegate::gruntas_exe()?, home);
    detached::start_runner(&s, &t.task, &t.description, t.asked_by.clone(), None, cwd)
}

/// This machine's trusted clone of `origin`.
fn clone_of(origin: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let store = gruntas_harness::trust::Store::new(Some(super::providers::gruntas_dir().ok()?.join(gruntas_harness::trust::FILE)), home);
    store.directories().into_iter().find(|d| matches!(gruntas_client::project::cached(d), gruntas_client::project::Resolution::Project(p) if p.origin == origin))
}

/// `gruntas backlog run <task> [<instance>]`: claims the task and runs it,
/// its result kept as a branch in a worktree of this machine's clone. A task
/// another machine claimed first is left to it. With an instance, the task
/// was claimed here already by the release pass (FL20), and runs on this
/// machine and that account. This process is the task's own (OC07): its
/// record is held for as long as it runs, and only let go with its end said
/// in the backlog, so that an end nobody was told of reads as lost. Killed,
/// it is started again once (OC08), and goes on with the task as it left it
/// (`execute`), unless another machine took it over meanwhile (OC09).
pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| fail("missing_argument", "name the task"))?;
    let instance = args.get(1).cloned();
    let live = super::providers::gruntas_dir().ok().and_then(|home| {
        // Run by hand, it has no record yet.
        let dir = detached::create(&home, &detached::Record::new(id, detached::Kind::Backlog, "a backlog task"), None).ok()?.0;
        Some(detached::claim(&dir))
    });
    let live = live.transpose().map_err(|e| fail("backlog_unstarted", e))?;
    super::delegate::OWN_PROCESS.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(l) = &live {
        detached::mine(l.dir());
        // Read by this process or not, it is what the task comes back with.
        let _ = detached::take_work(l.dir());
    }
    let ran = run_claimed(ctx, id, instance);
    detached::winding_up();
    if let (Ok(()), Some(live)) = (&ran, live) {
        live.end();
    }
    ran
}

/// How long a task's end is tried to be said, when the registry is not
/// reached: its work is done, and only this process knows.
const SAY_FOR: Duration = Duration::from_secs(30 * 60);

/// `f` until it answers, for `SAY_FOR` at most, where `f` says it only did
/// not reach the registry (`Changed::Failed`) and this run comes `back`: a
/// machine just started may have no network yet, and a run that gave up for
/// that would use up those it has to come back in (OC09).
fn reached<R>(back: bool, mut f: impl FnMut() -> Result<R, String>) -> Result<R, String> {
    let until = std::time::Instant::now() + SAY_FOR;
    loop {
        match f() {
            Err(why) if back && !gone_from(&why) && std::time::Instant::now() < until => std::thread::sleep(LOOK_EVERY),
            r => return r,
        }
    }
}

/// Whether `why` a task was not found is that it is in the backlog no more.
fn gone_from(why: &str) -> bool {
    why.starts_with("no backlog task")
}

fn run_claimed(ctx: &mut Ctx, id: &str, instance: Option<String>) -> Result<(), Error> {
    let p = parts(ctx)?;
    // Killed, and started again: it is this machine's already (OC08).
    let back = detached::own().and_then(|d| detached::read(&d)).is_some_and(|r| r.back.is_some());
    let b = reached(back, || opened(&p).map_err(|e| e.fix())).map_err(|e| fail("backlog_unavailable", e))?;
    let e = reached(back, || b.find(id)).map_err(|e| fail("unknown_task", e))?;
    let me = b.me();
    if back && e.task.lost_to(&me) {
        // Not where the run before this one said its end, and was killed
        // with nothing left to do.
        if !matches!(&e.task.state, TaskState::Done { by, .. } | TaskState::Canceled { by, .. } if *by == me) {
            yielded(ctx, &e.task, true);
        }
        return Ok(());
    }
    if back && matches!(&e.task.state, TaskState::Stopping { by, .. } if *by == me) {
        return b.change(&e, |t| t.state = TaskState::Canceled { by: me.clone(), at_ms: now_ms() }).map(drop).map_err(changed);
    }
    // Claimed for this run by the server: on spare tokens (FL20), or taken
    // over from a machine gone silent (OC09); or by the run before this one.
    let mine = matches!(&e.task.state, TaskState::Running { by, .. } if *by == me);
    let e = match &instance {
        None if mine && (back || e.task.moved.is_some()) => e,
        Some(_) if mine => e,
        Some(_) => {
            let _ = writeln!(ctx.io.stdout, "Backlog task {id} is not claimed by this machine.");
            return Ok(());
        }
        None => match b.claim(&e, now_ms()) {
            Ok(e) => e,
            Err(Changed::Conflict) => {
                let _ = writeln!(ctx.io.stdout, "Backlog task {id} is another machine's.");
                return Ok(());
            }
            Err(c) => return Err(changed(c)),
        },
    };
    let end = match execute(&b, &e, instance.as_deref()) {
        Ok(Ran::Done { summary, branch, worktree, account }) => TaskState::Done { by: me.clone(), at_ms: now_ms(), summary, branch, worktree, account },
        Ok(Ran::Unfinished { why, summary, branch, worktree }) => TaskState::Failed { by: me.clone(), at_ms: now_ms(), reason: format!("{NOT_DONE}{why}\n\n{}", summary.trim()), lost: false, branch, worktree },
        Ok(Ran::Canceled) => TaskState::Canceled { by: me.clone(), at_ms: now_ms() },
        Ok(Ran::Yielded) => {
            yielded(ctx, &e.task, true);
            return Ok(());
        }
        Err(reason) => TaskState::failed(&me, now_ms(), reason),
    };
    match say_end(&b, &e.task.task, &end) {
        Ok(true) => {}
        // Another run's by now: its result stands, and this one's is kept.
        Ok(false) => {
            yielded(ctx, &e.task, !matches!(end, TaskState::Done { branch: Some(_), .. }));
            return Ok(());
        }
        Err(c) => return Err(changed(c)),
    }
    let_go(&e.task.task);
    let _ = writeln!(ctx.io.stdout, "Backlog task {}: {}", e.task.task, end.word());
    Ok(())
}

/// The task `id`'s end is said: nothing takes up what it had placed any
/// more.
fn let_go(id: &str) {
    if let Ok(home) = gruntas_api::home::get() {
        gruntas_harness::handles::unplaced(&home, id);
    }
}

/// `end` said of the task `id`, tried for `SAY_FOR`, over whatever this
/// machine's run is by then, a stop asked meanwhile included: whether it
/// stands. Not where the task is another machine's by now, or its end was
/// said for it (OC09): that is never written over.
fn say_end(b: &Backlog<'_>, id: &str, end: &TaskState) -> Result<bool, Changed> {
    let me = b.me();
    let until = std::time::Instant::now() + SAY_FOR;
    let mut conflicts = 0;
    loop {
        let now = match b.find(id) {
            // Written before, though its answer was not heard.
            Ok(now) if now.task.state == *end => return Ok(true),
            Ok(now) if now.task.lost_to(&me) => return Ok(false),
            now => now.map_err(Changed::Failed),
        };
        match now.and_then(|now| b.change(&now, |t| t.state = end.clone())) {
            Ok(_) => return Ok(true),
            Err(Changed::Conflict) if conflicts < 5 => conflicts += 1,
            Err(c @ Changed::Conflict) => return Err(c),
            // Taken out of the backlog while it ran: nobody asks any more.
            Err(Changed::Failed(why)) if gone_from(&why) => return Ok(true),
            Err(c) if std::time::Instant::now() >= until => return Err(c),
            Err(_) => std::thread::sleep(LOOK_EVERY),
        }
    }
}

/// The run here of `t` stops, as the task is not its own any more (OC09):
/// what it had done is kept, where there is a `copy` that is on no branch.
fn yielded(ctx: &mut Ctx, t: &BacklogTask, copy: bool) {
    let_go(&t.task);
    let kept = gruntas_api::home::get().ok().filter(|_| copy).and_then(|home| keep_copy(&home, &t.task));
    let kept = kept.map(|b| format!(" What it had done here is on branch {b}.")).unwrap_or_default();
    let _ = writeln!(ctx.io.stdout, "Backlog task {} is not this machine's any more: another took it over, or its end was said for it, while this one was silent. It stops here.{kept}", t.task);
}

/// The branch what a run here of `task` did is kept on, once another machine
/// took the task over: never the one a result is.
fn copy_branch(task: &str) -> String {
    format!("{}-copy", gruntas_client::store::backlog::branch(task))
}

/// What the run of `task` in `home` had done kept on `copy_branch`, its
/// commits and what it had not committed: the branch, or none where it had
/// done nothing.
fn keep_copy(home: &Path, task: &str) -> Option<String> {
    let rec = detached::read(&detached::dir(home, task)?)?;
    let tree = PathBuf::from(rec.worktree?);
    if !tree.is_dir() {
        return None;
    }
    let branch = copy_branch(task);
    let git = |args: &[&str]| gruntas_api::git::command(&tree).ok()?.args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    if git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_some() {
        return Some(branch);
    }
    match commit(&tree, &branch, &format!("{} (stopped: another machine took it over)", rec.description)) {
        Ok(true) => return Some(branch),
        Ok(false) => {}
        Err(why) => {
            eprintln!("gruntas: what backlog task {task} had done here is not on a branch: {why}. It is in the worktree {}", tree.display());
            return None;
        }
    }
    // It committed all of it itself; where it began is not always known, and
    // a branch too many loses nothing.
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let base = gruntas_api::home::worktrees_root(&env).and_then(|root| gruntas_harness::worktree::manage::find(&root, &tree.to_string_lossy()).ok()?.base);
    if git(&["rev-parse", "HEAD"]) == base && base.is_some() {
        return None;
    }
    git(&["branch", &branch, "HEAD"]).map(|_| branch)
}

enum Ran {
    Done { summary: String, branch: Option<String>, worktree: Option<String>, account: Option<String> },
    /// Its turn ended with the work not done (OC07): what it did is kept.
    Unfinished { why: String, summary: String, branch: Option<String>, worktree: Option<String> },
    Canceled,
    /// It is not this machine's any more (OC09): its agent was stopped.
    Yielded,
}

/// What a running task's record asks of its run, read as it runs.
enum Asked {
    Nothing,
    Stop,
    /// The task is another machine's, or ended.
    Yield,
}

/// What is asked of the run here of `task`. This machine taken for silent
/// by the others while the run lives (its server is stopped, OC07) is
/// answered (OC09, `takeover`).
fn asked(b: &Backlog<'_>, task: &str) -> Asked {
    let Ok(read) = b.read() else { return Asked::Nothing };
    let Some(now) = read.task(task) else { return Asked::Nothing };
    let me = b.me();
    if now.task.lost_to(&me) {
        return Asked::Yield;
    }
    if let Some(q) = read.silence(&me).filter(|q| !q.silence.lives.iter().any(|t| t == task)) {
        let mut lives = q.silence.clone();
        lives.lives.push(task.into());
        // Not written, it is again at the next look.
        let _ = b.say_silence(Some(q), &lives);
    }
    if matches!(now.task.state, TaskState::Stopping { .. }) { Asked::Stop } else { Asked::Nothing }
}

/// The run of `h` stopped now, its agent here or on another machine with it.
fn stop_now(placer: &Placer, h: &placement::Handle) {
    placer.cancel(h);
    // What is killed now is this run's own doing.
    detached::winding_up();
    for _ in 0..3 {
        gruntas_harness::group::kill_all();
        if placer.wait(h, Duration::from_secs(10)).map_or(true, |p| matches!(p, Progress::Done(_))) {
            return;
        }
    }
}

/// Runs `e`'s job through placement, in a worktree of this machine's clone
/// at the job's state, which its result lands in and is committed to as
/// `gruntas/backlog/<id>`. One that was killed (OC08) lands in the worktree
/// it had, and takes up what it had placed: the child on another machine, or
/// its own agent's session here (`comeback`).
fn execute(b: &Backlog<'_>, e: &Entry, instance: Option<&str>) -> Result<Ran, String> {
    let t = &e.task;
    let repo = clone_of(&t.origin).ok_or_else(|| format!("this machine has no trusted clone of {}", t.origin))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(&t.job).map_err(|e| format!("the task's job does not read: {e}"))?;
    let bundle = handoff::Bundle::decode(&bytes, &t.task)?;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let root = gruntas_api::home::worktrees_root(&env).ok_or("gruntas found no home directory for its worktrees")?;
    let own = detached::own();
    let had = own.as_deref().and_then(detached::read).and_then(|r| r.landing).filter(|l| l.cwd.is_dir());
    let (landing, _held) = match had {
        Some(l) => (l, None),
        None => {
            let handoff::Applied { worktree, held, cwd } = handoff::apply(&bundle, &repo, &root)?;
            let l = detached::Landing { worktree: worktree.path, cwd };
            if let Some(d) = &own {
                let _ = detached::update(d, |r| r.landing = Some(l.clone()));
            }
            (l, Some(held))
        }
    };
    // Held to the clone's own settings, in the same directory of it.
    let top = landing.worktree.canonicalize().unwrap_or_else(|_| landing.worktree.clone());
    let there = landing.cwd.strip_prefix(&top).map_or(repo.clone(), |sub| repo.join(sub));
    let _ = super::delegate::CLONE.set(there.ancestors().find(|d| d.is_dir()).unwrap_or(&repo).to_path_buf());
    // A child run here works in this process's directory: the landing.
    std::env::set_current_dir(&landing.cwd).map_err(|e| format!("{} could not be entered: {e}", landing.cwd.display()))?;
    let placer = super::delegate::placer().ok_or("gruntas is not set up to sync on this machine")?;
    // Released on spare tokens (FL20): here, on that account; the model the
    // task named, when it named one beside the account.
    let (model, host) = match instance {
        Some(i) => {
            let model = t.model.as_deref().and_then(|m| m.split_once('/').map(|(_, m)| m.to_string()).or_else(|| (m != i).then(|| m.to_string())));
            (gruntas_client::host_command::ModelChoice { instance: Some(i.to_string()), model }, Some(gruntas_harness::sync::placement::HostPin::Machine(b.me())))
        }
        None => (gruntas_client::host_command::ModelChoice { instance: None, model: t.model.clone() }, None),
    };
    let spec = TaskSpec { description: t.description.clone(), prompt: t.prompt.clone(), cwd: landing.cwd.clone(), host, model, budget: Default::default(), permission_mode: None, session_mode: t.mode, store: None, sending_session: None, strict: false, needs: t.needs.clone(), job: Some(bundle), exec: None, commands: t.commands, state: None, asked_by: None };
    let h = placer.start_as(t.task.clone(), spec, Here::Worktree);
    let mut stopping = false;
    let outcome = loop {
        match placer.wait(&h, LOOK_EVERY) {
            Ok(Progress::Done(o)) => break o,
            Ok(_) => {}
            Err(_) if stopping => return Ok(Ran::Canceled),
            Err(f) => return Err(f.to_string()),
        }
        match asked(b, &t.task) {
            Asked::Yield => {
                stop_now(&placer, &h);
                return Ok(Ran::Yielded);
            }
            Asked::Stop if !stopping => {
                placer.cancel(&h);
                stopping = true;
            }
            _ => {}
        }
    };
    let path = &landing.worktree;
    let branch = gruntas_client::store::backlog::branch(&t.task);
    let committed = commit(path, &branch, &t.description)?;
    if let Some(why) = outcome.unfinished {
        return Ok(Ran::Unfinished { why, summary: outcome.summary, branch: committed.then_some(branch), worktree: committed.then(|| path.display().to_string()) });
    }
    let mut summary = outcome.summary;
    if !outcome.denied.is_empty() {
        summary = format!("{}\n\nDenied, since a task cannot ask: {}", summary.trim_end(), outcome.denied.join("; "));
    }
    Ok(Ran::Done { summary, branch: committed.then_some(branch), worktree: Some(path.display().to_string()), account: Some(outcome.account).filter(|a| !a.is_empty()) })
}

/// Everything in `dir`'s working tree committed on a new branch `branch`:
/// whether there was anything to commit.
fn commit(dir: &Path, branch: &str, message: &str) -> Result<bool, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let out = gruntas_api::git::command(dir).map_err(|e| e.to_string())?.args(args).output().map_err(|e| format!("git {}: {e}", args[0]))?;
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(format!("git {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim())) }
    };
    git(&["add", "--all", "--", ":/"])?;
    if git(&["status", "--porcelain"])?.trim().is_empty() {
        return Ok(false);
    }
    git(&["checkout", "--quiet", "-b", branch])?;
    git(&["-c", "user.name=gruntas", "-c", "user.email=gruntas@localhost", "commit", "--quiet", "--no-verify", "--no-gpg-sign", "-m", &format!("gruntas backlog: {message}")])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OC07: two tasks queued in the same second, whose ids start alike, keep
    /// their results on branches of their own in one repository.
    #[test]
    fn oc07_two_tasks_of_the_same_second_have_their_own_branches() {
        let (one, two) = (gruntas_store::new_id(), gruntas_store::new_id());
        assert_eq!(one[..8], two[..8], "their first digits are the time");
        let dir = std::env::temp_dir().join(format!("gruntas-backlog-branches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&dir).args(args).output().unwrap().status.success(), "git {args:?}");
        git(&["init", "--quiet", "-b", "main"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "--allow-empty", "-m", "base"]);
        for (n, task) in [&one, &two].into_iter().enumerate() {
            git(&["checkout", "--quiet", "main"]);
            std::fs::write(dir.join(format!("{n}.md")), "done\n").unwrap();
            assert!(commit(&dir, &gruntas_client::store::backlog::branch(task), "same second").unwrap(), "the second had no branch of its own");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC07: a task whose runner on this machine is gone is lost, and one
    /// asked to stop is stopped; one that runs, one just claimed and one of
    /// another machine's are not this machine's to end. Another machine's
    /// reads as unreachable while that machine is offline.
    #[test]
    fn oc07_a_task_with_no_runner_reads_as_lost() {
        let running = |by: &str, at_ms: i64| TaskState::Running { by: by.into(), at_ms, unreachable: false };
        let now = 1_000_000;
        let old = now - 60_000;
        let t = |state| BacklogTask { task: "t".into(), description: "d".into(), prompt: "p".into(), origin: "o".into(), clone_url: "u".into(), model: None, needs: Vec::new(), commands: false, mode: None, priority: Priority::Now, queued_at_ms: 0, queued_by: "me".into(), asked_by: None, yields: false, moved: None, waits: None, job: String::new(), state };
        // Its record says the runner is gone: at once, however new.
        let lost = orphaned(&t(running("me", now - 1_000)), "me", Some(false), now).unwrap();
        assert_eq!((lost.word(), lost.ended()), ("lost", true));
        assert_eq!(orphaned(&t(running("me", old)), "me", Some(true), now), None, "it runs");
        assert_eq!(orphaned(&t(running("me", now - 1_000)), "me", None, now), None, "just claimed, its runner to come");
        assert_eq!(orphaned(&t(running("me", old)), "me", None, now).map(|s| s.word()), Some("lost"), "none came");
        assert_eq!(orphaned(&t(running("desk", old)), "me", None, now), None, "another machine's");
        assert_eq!(orphaned(&t(TaskState::Stopping { by: "me".into(), at_ms: old }), "me", Some(false), now).map(|s| s.word()), Some("canceled"));
        // One to run now whose runner went before it claimed it waits for
        // nobody; an idle one waits for its release.
        assert_eq!(orphaned(&t(TaskState::Waiting), "me", Some(false), now).map(|s| s.word()), Some("lost"));
        assert_eq!(orphaned(&BacklogTask { priority: Priority::Idle, ..t(TaskState::Waiting) }, "me", None, now), None);
        let seen = |state: TaskState, standing: Standing| {
            let mut t = t(state);
            away(&mut t, "me", &[Peer { device: "desk".into(), heard: String::new(), standing }], &[], &[], now);
            t
        };
        let gone = seen(running("desk", old), Standing::Gone);
        assert_eq!((gone.state.word(), gone.state.ended()), ("unreachable", false), "it may be asleep, and the task go on");
        assert!(told(&gone).starts_with("Unreachable: device desk"));
        assert_eq!(seen(running("desk", old), Standing::Here(Box::default())).state.word(), "running", "it is there");
        assert_eq!(seen(running("me", old), Standing::Gone).state.word(), "running");
        assert_eq!(seen(running("desk", now - 1_000), Standing::Gone).state.word(), "running", "just claimed");
        const { assert!(CLAIMED.as_secs() + detached::EVERY.as_secs() < 60) };
        // Told so, with what it had done where it had done any.
        assert!(told(&t(lost)).starts_with("Lost: its process is gone"));
        let short = told(&t(TaskState::Failed { by: "me".into(), at_ms: 1, reason: "it ended, and is not done: no Xcode".into(), lost: false, branch: Some("gruntas/backlog/t".into()), worktree: Some("/w".into()) }));
        assert_eq!(short, "Failed: it ended, and is not done: no Xcode\n\nWhat it had done is on branch gruntas/backlog/t, in the worktree /w on device me.");
    }

    /// OC09: a task on a machine that is offline reads as unreachable with
    /// what it waits for: that machine to wake, another to take it over, or
    /// none, and why; one whose own process says it lives runs on.
    #[test]
    fn oc09_an_unreachable_task_says_what_it_waits_for() {
        const DESK: &str = "desk0123456";
        let running = TaskState::Running { by: DESK.into(), at_ms: 1, unreachable: false };
        let t = BacklogTask { task: "t".into(), description: "d".into(), prompt: "p".into(), origin: "github.com/acme/app".into(), clone_url: "u".into(), model: None, needs: Vec::new(), commands: false, mode: None, priority: Priority::Now, queued_at_ms: 0, queued_by: DESK.into(), asked_by: None, yields: true, moved: None, waits: None, job: String::new(), state: running };
        let quiet = |lives: &[&str]| Quiet { silence: gruntas_client::store::backlog::Silence { silent: DESK.into(), id: "s".into(), lives: lives.iter().map(|s| s.to_string()).collect(), told: None, over: false }, version: 1, sealed: Vec::new() };
        let reads = |t: &BacklogTask, standing: Standing, q: &[Quiet]| {
            let mut t = t.clone();
            away(&mut t, "me", &[Peer { device: DESK.into(), heard: String::new(), standing }], q, &[], 1_000_000);
            t
        };
        let waits = |standing: Standing, q: &[Quiet]| told(&reads(&t, standing, q)).strip_prefix("Unreachable: device desk0123, which runs it, is offline, asleep or gone. ").map(String::from);
        assert_eq!(waits(Standing::Asleep, &[]).as_deref(), Some("That machine said it was going to sleep, and goes on with the task when it wakes."));
        assert_eq!(waits(Standing::Silent { working: true }, &[quiet(&[])]).as_deref(), Some("Nothing can take it over now: no other machine of yours is online."));
        assert_eq!(waits(Standing::Unread, &[]).as_deref(), Some("When it is back, it says what became of the task."));
        assert_eq!(row(&reads(&t, Standing::Asleep, &[]), false)["waits"], "That machine said it was going to sleep, and goes on with the task when it wakes.");
        assert_eq!(reads(&t, Standing::Gone, &[quiet(&["t"])]).state.word(), "running", "its process says it lives");
        let moved = BacklogTask { moved: Some(gruntas_client::store::backlog::Moved { from: "mini0123456".into(), silence: "s".into(), lost_in: None }), ..t.clone() };
        let said = told(&reads(&moved, Standing::Gone, &[]));
        assert!(said.ends_with("it is lost once its machine has been silent for 5 minutes.\n\nIt was taken over from device mini0123, which went silent, and started again from the beginning."), "{said}");
        let queued = told(&reads(&BacklogTask { state: TaskState::Waiting, ..t.clone() }, Standing::Gone, &[]));
        assert!(queued.starts_with("Waiting for a machine to run it. The machine that queued it is offline. Nothing can take it over now"), "{queued}");
    }

    /// OC09: what a run here did of a task another machine took over is kept
    /// on a branch of its own, beside the one a result would be on: what it
    /// had not committed, or the commits it had made; once, however often it
    /// is asked for.
    #[test]
    fn oc09_a_stopped_copys_work_is_kept_on_a_branch() {
        let home = std::env::temp_dir().join(format!("gruntas-backlog-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for committed in [false, true] {
            let id = gruntas_store::new_id();
            let tree = home.join(&id);
            std::fs::create_dir_all(&tree).unwrap();
            let git = |args: &[&str]| {
                let out = std::process::Command::new("git").current_dir(&tree).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
                assert!(out.status.success(), "git {args:?}");
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            };
            git(&["init", "--quiet", "-b", "main"]);
            git(&["commit", "--quiet", "--allow-empty", "-m", "base"]);
            std::fs::write(tree.join("half.md"), "half\n").unwrap();
            if committed {
                git(&["add", "."]);
                git(&["commit", "--quiet", "-m", "half of it"]);
            }
            let rec = detached::Record { worktree: Some(tree.display().to_string()), ..detached::Record::new(&id, detached::Kind::Backlog, "tidy the docs") };
            detached::create(&home, &rec, None).unwrap();
            let branch = format!("gruntas/backlog/{id}-copy");
            assert_eq!(keep_copy(&home, &id), Some(branch.clone()));
            assert_eq!(git(&["show", "--name-only", "--format=", &branch]), "half.md");
            let at = git(&["rev-parse", &branch]);
            std::fs::write(tree.join("later.md"), "later\n").unwrap();
            assert_eq!((keep_copy(&home, &id), git(&["rev-parse", &branch])), (Some(branch), at));
        }
        assert_eq!(keep_copy(&home, "0190f3c2-0000-7000-8000-000000000001"), None, "no run of it here");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// FL19: a backlog result is everything in its worktree, committed on a
    /// branch of its own; nothing changed, no branch.
    #[test]
    fn fl19_a_result_is_committed_on_its_own_branch() {
        let dir = std::env::temp_dir().join(format!("gruntas-backlog-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&dir).args(args).output().unwrap().status.success(), "git {args:?}");
        git(&["init", "--quiet", "-b", "main"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "--allow-empty", "-m", "base"]);
        assert!(!commit(&dir, "gruntas/backlog/aaaa", "nothing").unwrap(), "nothing to commit, no branch");
        std::fs::write(dir.join("notes.md"), "done\n").unwrap();
        assert!(commit(&dir, "gruntas/backlog/bbbb", "tidy the docs").unwrap());
        let head = std::process::Command::new("git").current_dir(&dir).args(["log", "-1", "--format=%D %s"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "HEAD -> gruntas/backlog/bbbb gruntas backlog: tidy the docs");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
