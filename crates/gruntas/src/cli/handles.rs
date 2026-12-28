//! What a session delegated, from this side of the command line (OC08;
//! `gruntas_harness::handles` is the record and who hears of it): a task
//! started with its handle kept, driven to its end by the process that holds
//! it, and that end put in words once, for whoever asks. gruntas-mcp drives
//! what it delegates; `gruntas host handle <id>` is the process that drives
//! one whose gruntas-mcp is gone.

use super::Ctx;
use gruntas_api::{fail, Error};
use gruntas_client::store::backlog::BacklogTask;
use gruntas_harness::detached::{self, Starter};
use gruntas_harness::handles::{self, End, Kind, Post};
use gruntas_harness::sync::placement::{self, Failure, Here, Outcome, Placer, Progress, TaskSpec};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often a driver looks for a request to stop.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Longer than an end takes to be sent, or to be given up on.
const SENT_WITHIN: Duration = Duration::from_secs(30);

/// A `gruntas_collect` of the task `id` waits for as long as this lives: its
/// session hears the end from that, and no process wakes it with it too. An
/// end being sent as it is asked for is waited out first, unless the asker is
/// `gone`: the session takes that message, or never will.
pub(crate) fn collecting(id: &str, gone: &dyn Fn() -> bool) -> Option<detached::Lock> {
    let (dir, _) = kept(id)?;
    let begun = Instant::now();
    loop {
        let here = handles::collecting(&dir);
        if here.is_some() || gone() || begun.elapsed() >= SENT_WITHIN {
            return here;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// `spec` placed by `placer`, its handle kept, and driven from here to its
/// end. A handle that cannot be kept is said, and the task goes on without:
/// it is then only this process's.
pub(crate) fn start(placer: &Arc<Placer>, kind: Kind, spec: TaskSpec, asked_by: Option<String>) -> placement::Handle {
    let id = gruntas_store::new_id();
    let kept = || -> Result<(PathBuf, detached::Lock), String> {
        let home = gruntas_api::home::get().map_err(|e| e.fix())?;
        let dir = handles::create(&home, &handles::Handle::new(&id, kind, &spec.description, asked_by), Some(&spec))?;
        let mine = handles::drive(&dir)?;
        Ok((dir, mine))
    };
    let kept = kept().inspect_err(|e| eprintln!("gruntas: task {id} is not kept past this process: {e}")).ok();
    let h = placer.start_as(id, spec, Here::Worktree);
    if let Some((dir, mine)) = kept {
        let (placer, h) = (placer.clone(), h.clone());
        let _ = std::thread::Builder::new().name("gruntas-delegated".into()).spawn(move || drive(&placer, &h, &dir, mine));
    }
    h
}

/// The task `h` followed to its end, kept in `dir`, whose lock `_mine` is,
/// and said to the session that asked for it.
fn drive(placer: &Placer, h: &placement::Handle, dir: &Path, _mine: detached::Lock) {
    let mut at = String::new();
    let came = loop {
        match placer.wait(h, LOOK_EVERY) {
            Ok(Progress::Done(o)) => break Ok(o),
            Err(f) => break Err(f),
            Ok(p) => {
                let now = place(&p);
                if now != at {
                    let _ = handles::update(dir, |h| h.at.clone_from(&now));
                    at = now;
                }
                match handles::read(dir) {
                    // Its home is gone, and nobody is left to answer to.
                    None => return,
                    Some(kept) if kept.cancel => placer.cancel(h),
                    Some(_) => {}
                }
            }
        }
    };
    let Some(kept) = handles::read(dir) else { return };
    handles::end(dir, ended(placer, h, &kept, came));
    if let Some(p) = post() {
        // Tried for a little, as its session may be collecting it now: the
        // server goes on trying.
        for _ in 0..3 {
            if handles::tell(&p, dir) {
                break;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

/// How sessions on this machine are reached.
fn post() -> Option<Post> {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    Some(Post::new(gruntas_api::home::get().ok()?, gruntas_harness::daemon::dir(&env).ok()?, gruntas_harness::log::sessions_dir(&env).ok()?, super::running_version()))
}

/// Whether `session` can be sent a message when a task it delegates ends
/// (`handles::tell`): never one of Codex, nor one with nobody to read it.
pub(crate) fn hears(session: &str) -> bool {
    post().is_some_and(|p| gruntas_harness::sync::god::run::target_in(&p.daemon, &p.sessions, session).is_ok())
}

/// Where a task that goes on is, in words.
pub(crate) fn place(p: &Progress) -> String {
    match p {
        Progress::Running { machine, .. } => format!("running on {}", clean(machine)),
        Progress::Waiting { why } => format!("waiting for room: {}", clean(why)),
        _ => "being placed".into(),
    }
}

/// The end `came` of the task `h`, whose handle is `kept`, in the words and
/// fields `gruntas_collect` answers.
fn ended(placer: &Placer, h: &placement::Handle, kept: &handles::Handle, came: Result<Outcome, Failure>) -> End {
    let took = placer.took(h).unwrap_or_default();
    match came {
        Ok(o) => {
            let (text, data) = match kept.kind {
                Kind::Run => ran_answer(&h.id, &o, took, &whose(placer, h), ""),
                _ => done_answer(placer, h, &o, took, ""),
            };
            let status = data["status"].as_str().unwrap_or("done").to_string();
            End::new(&status, text, data)
        }
        Err(_) if kept.cancel => End::new("canceled", format!("Task {} was stopped.", h.id), json!({ "status": "canceled", "task_id": h.id })),
        Err(f) => {
            let status = if matches!(f, Failure::Lost { .. }) { "lost" } else { "failed" };
            End::new(status, failed(&h.id, &f, took), json!({ "status": status, "task_id": h.id }))
        }
    }
}

/// A task's failure in words, with why its process here was lost.
pub(crate) fn failed(id: &str, f: &Failure, took: Duration) -> String {
    let lost = || local(id).filter(|r| r.ended.as_ref().is_some_and(|e| e.how == detached::How::Lost)).map(|r| format!("\n{}", detached::lost_line(&r)));
    let why = if matches!(f, Failure::Lost { .. }) { lost().unwrap_or_default() } else { String::new() };
    format!("{}\nTask {id}: {f}{why}", placement::failed_line(f, took))
}

/// The record of the task `id`'s own process here.
fn local(id: &str) -> Option<detached::Record> {
    detached::read(&detached::dir(&gruntas_api::home::get().ok()?, id)?)
}

/// That the task `id`, run here, was killed once and went on; nothing of
/// one that was not.
fn came_back(id: &str) -> String {
    local(id).and_then(|r| r.back).filter(|b| b.begun_ms.is_some()).map(|b| format!("\nIt was stopped once ({}), and went on where it was.", b.why)).unwrap_or_default()
}

/// Whose machine a task ran on (R-CLU-21): "you", or the teammate's name.
pub(crate) fn whose(placer: &Placer, h: &placement::Handle) -> String {
    placer.owner(h).unwrap_or_else(|| "you".into())
}

/// A finished task's answer (FL05): the result line, `lead`, then what it
/// said and what landed; and the same as fields.
pub(crate) fn done_answer(placer: &Placer, h: &placement::Handle, o: &Outcome, took: Duration, lead: &str) -> (String, Value) {
    let mut text = format!("{}\n{lead}\n{}{}", placement::done_line(o, took), placement::told(o), came_back(&h.id));
    if let Some((teammate, cluster)) = placer.whose(h) {
        text.push_str(&format!("\n{} is {}'s machine, in {}, shared with you.", clean(&o.machine), clean(&teammate), clean(&cluster)));
    }
    let u = o.usage;
    let usage = json!({ "input_tokens": u.input_tokens, "output_tokens": u.output_tokens, "cache_read_tokens": u.cache_read_tokens, "cache_write_tokens": u.cache_write_tokens, "reasoning_tokens": u.reasoning_tokens });
    // A turn that ended with the work not done is never `done` (OC07).
    let status = if o.unfinished.is_some() { "unfinished" } else { "done" };
    let mut data = json!({ "status": status, "unfinished": o.unfinished, "task_id": h.id, "machine": o.machine, "owner": whose(placer, h), "summary": o.summary, "applied": o.applied, "kept": o.kept, "denied": o.denied, "usage": usage, "wall_seconds": took.as_secs(), "tokens": u.total(), "account": o.account });
    beside(&mut data, o);
    (text, data)
}

/// A finished command's answer (FL25): the result line, how it ended
/// and its output's last lines, and the artifacts copied back.
pub(crate) fn ran_answer(id: &str, o: &Outcome, took: Duration, whose: &str, lead: &str) -> (String, Value) {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect::<String>();
    let summary = clean(&o.summary);
    let mut text = format!("{}\n{lead}{summary}", placement::ran_line(o, took));
    if !o.applied.is_empty() {
        text.push_str(&format!("\n\nCopied back into this working tree: {}", clean(&o.applied.join(", "))));
    }
    if let Some(r) = &o.rerun {
        text.push_str(&format!("\n{}.", clean(r)));
    }
    let output = summary.split_once('\n').map_or("", |(_, rest)| rest);
    let mut data = json!({ "status": "done", "task_id": id, "machine": o.machine, "owner": whose, "exit_code": gruntas_harness::sync::exec::exit_code(&summary), "ended": summary.lines().next().unwrap_or_default(), "output": output, "artifacts": o.applied, "wall_seconds": took.as_secs() });
    beside(&mut data, o);
    (text, data)
}

/// The fields of an outcome said only when it has them.
fn beside(data: &mut Value, o: &Outcome) {
    if let Some(peak) = o.peak_memory_bytes {
        data["peak_memory_bytes"] = json!(peak);
    }
    // The name the machine joined with, beside its handle (A20).
    if let Some(chain) = &o.chain_name {
        data["chain_name"] = json!(chain);
    }
    if let Some(rerun) = &o.rerun {
        data["rerun"] = json!(rerun);
    }
}

// ---- One this process did not start ----

/// The handle `id` kept on this machine, and where.
pub(crate) fn kept(id: &str) -> Option<(PathBuf, handles::Handle)> {
    handles::find(&gruntas_api::home::get().ok()?, id)
}

/// The tasks `session` delegated from here that have not ended, oldest
/// first.
pub(crate) fn unfinished(session: &str) -> Vec<String> {
    let Ok(home) = gruntas_api::home::get() else { return Vec::new() };
    handles::all(&home).into_iter().filter(|(_, h)| h.ended.is_none() && h.asked_by.as_deref() == Some(session)).map(|(_, h)| h.id).collect()
}

/// The handle in `dir` driven by some process, one started now when its own
/// is gone.
pub(crate) fn taken_up(dir: &Path) {
    let (Ok(home), Ok(exe)) = (gruntas_api::home::get(), super::delegate::gruntas_exe()) else { return };
    handles::take_up(&Starter::new(exe, home), dir);
}

/// The backlog task `t`, queued by a session here, which hears how it ends.
pub(super) fn queued(t: &BacklogTask) {
    let kept = || -> Result<(), String> {
        let home = gruntas_api::home::get().map_err(|e| e.fix())?;
        handles::create(&home, &handles::Handle::new(&t.task, Kind::Backlog, &t.description, t.asked_by.clone()), None).map(drop)
    };
    if t.asked_by.is_some()
        && let Err(e) = kept()
    {
        eprintln!("gruntas: the session that queued task {} is not told how it ends: {e}", t.task);
    }
}

/// The backlog task `id` was not queued after all.
pub(super) fn forget(id: &str) {
    if let Some((dir, _)) = kept(id) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// `gruntas host handle <id>`: the process that drives a delegated task
/// whose gruntas-mcp is gone. Not for people.
pub(super) fn run(_: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| fail("bad_args", "a delegated task's process needs the task's id: gruntas starts it itself"))?;
    let (dir, _) = kept(id).ok_or_else(|| fail("bad_args", format!("no delegated task {id:?} is kept here")))?;
    let mine = handles::drive(&dir).map_err(|e| fail("host_failed", e))?;
    let Some(h) = handles::read(&dir).filter(|h| h.ended.is_none()) else { return Ok(()) };
    let spec = handles::spec(&dir).ok_or_else(|| fail("host_failed", "what the task was asked is not kept"))?;
    let _ = std::env::set_current_dir(&spec.cwd);
    let placer = super::delegate::placer().ok_or_else(|| fail("no_machines", "gruntas is not set up to sync on this machine"))?;
    let task = placer.start_as(h.id, spec, Here::Worktree);
    drive(&placer, &task, &dir, mine);
    Ok(())
}
