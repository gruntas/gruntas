//! `gruntas backlog` (FL19): the delegated tasks waiting for spare tokens or
//! running detached from the agent that queued them, on any of the
//! person's machines (`gruntas_harness::sync::backlog`). `list`, `show`
//! and `cancel` for the person and gruntas-mcp's `gruntas_backlog`; `queue`
//! for `gruntas_delegate`'s `priority: idle` and `detach: true`; and `run`,
//! the process of its own a detached `now` task runs in, which outlives the
//! supervisor that queued it.

use super::Ctx;
use super::sessions::emit_data;
use crate::output::problem::Problem;
use base64::Engine as _;
use gruntas_api::{Error, fail};
use gruntas_client::store::backlog::{BacklogTask, MAX_JOB, Priority, TaskState};
use gruntas_harness::sync::backlog::{Backlog, Changed, Entry};
use gruntas_harness::sync::handoff;
use gruntas_harness::sync::placement::{Here, Progress, TaskSpec};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a running task's record is read for a request to stop.
const LOOK_EVERY: Duration = Duration::from_secs(15);

/// `s` with no control characters, as a terminal shows it.
fn printable(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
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
    Backlog::open(&a.api, &a.keys, &a.chain, a.device, &p.signing)
        .map_err(|e| fail("backlog_unavailable", e))
}

fn changed(e: Changed) -> Error {
    match e {
        Changed::Conflict => fail(
            "backlog_conflict",
            "another of your machines changed the task first: run the command again",
        ),
        Changed::Failed(why) => fail("backlog_unavailable", why),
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
    if full {
        v["prompt"] = json!(t.prompt);
    }
    v
}

pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    let p = parts(ctx)?;
    let all = opened(&p)?
        .all()
        .map_err(|e| fail("backlog_unavailable", e))?;
    let summary = format!(
        "{} backlog task{}",
        all.len(),
        if all.len() == 1 { "" } else { "s" }
    );
    if ctx.format != super::output::Format::Human {
        return emit_data(
            ctx,
            json!({ "tasks": all.iter().map(|e| row(&e.task, false)).collect::<Vec<_>>() }),
            summary,
        );
    }
    let out = &mut *ctx.io.stdout;
    if all.is_empty() {
        let _ = writeln!(
            out,
            "The backlog is empty. gruntas_delegate with priority idle, or detach, adds to it."
        );
        return Ok(());
    }
    let now = now_ms();
    for e in &all {
        let t = &e.task;
        let priority = match t.priority {
            Priority::Now => "now",
            Priority::Idle => "idle",
        };
        let _ = writeln!(
            out,
            "{}  {:<4}  {:<8}  {:>4}  {}  ({})",
            &t.task[..t.task.len().min(8)],
            priority,
            t.state.word(),
            age(now - t.queued_at_ms),
            printable(&t.description),
            t.origin
        );
    }
    Ok(())
}

/// The lines that say how a task ended, or where it is.
pub(crate) fn told(t: &BacklogTask) -> String {
    match &t.state {
        TaskState::Waiting => "Waiting for a machine to run it.".into(),
        TaskState::Running { by, .. } => format!("Running, on device {}.", &by[..by.len().min(8)]),
        TaskState::Stopping { .. } => {
            "Asked to stop; the machine running it is stopping it.".into()
        }
        TaskState::Done {
            summary,
            branch,
            worktree,
            account,
            by,
            ..
        } => {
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
        TaskState::Failed { reason, .. } => format!("Failed: {reason}"),
        TaskState::Canceled { .. } => "Canceled while it ran.".into(),
    }
}

pub(super) fn show(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| {
        Error::from(
            Problem::new("missing_argument", "Name the task")
                .fix("Like this", "gruntas backlog show <task-id>"),
        )
    })?;
    let p = parts(ctx)?;
    let e = opened(&p)?.find(id).map_err(|e| fail("unknown_task", e))?;
    if ctx.format != super::output::Format::Human {
        return emit_data(ctx, row(&e.task, true), told(&e.task));
    }
    let t = &e.task;
    let _ = writeln!(
        ctx.io.stdout,
        "{}  {}\n{}\n\n{}",
        t.task,
        printable(&t.description),
        t.origin,
        told(t)
    );
    Ok(())
}

pub(super) fn cancel(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args.first().ok_or_else(|| {
        Error::from(
            Problem::new("missing_argument", "Name the task")
                .fix("Like this", "gruntas backlog cancel <task-id>"),
        )
    })?;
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
    b.all()
        .ok()?
        .into_iter()
        .find(|e| e.task.task == id)
        .map(|e| e.task)
}

/// Every backlog task, for gruntas_backlog.
pub(crate) fn all(ctx: &mut Ctx) -> Result<Vec<BacklogTask>, Error> {
    let p = parts(ctx)?;
    Ok(opened(&p)?
        .all()
        .map_err(|e| fail("backlog_unavailable", e))?
        .into_iter()
        .map(|e| e.task)
        .collect())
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
}

/// `q` in the backlog, its job packed from its working tree now: its id. A
/// `now` task is then run by a process of its own (`spawn_runner`).
pub(crate) fn queue(ctx: &mut Ctx, q: Queued) -> Result<String, Error> {
    let (origin, clone_url) = gruntas_client::project::remote_url(&q.cwd).ok_or_else(|| fail("no_origin", "this repository has no origin remote another machine could clone, so its task cannot wait in the backlog"))?;
    let task = gruntas_store::new_id();
    let mut bundle =
        handoff::pack_job(&q.cwd, &task, &q.prompt).map_err(|e| fail("job_unpacked", e))?;
    // What this machine trusts there travels with it (FL21).
    bundle.trust = gruntas_api::home::get().ok().and_then(|h| {
        gruntas_harness::sync::fleet::trust_store(&h)
            .print_of(&gruntas_harness::trust::root(&q.cwd))
    });
    let job = bundle.encode();
    if job.len() > MAX_JOB {
        return Err(fail(
            "job_too_big",
            format!(
                "this task carries {} KiB of uncommitted or unpushed work, more than the backlog keeps ({} KiB): push it, or delegate without priority idle or detach",
                job.len() / 1024,
                MAX_JOB / 1024
            ),
        ));
    }
    let p = parts(ctx)?;
    let b = opened(&p)?;
    let description: String = q
        .prompt
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    let t = BacklogTask {
        task: task.clone(),
        description,
        prompt: q.prompt,
        origin,
        clone_url,
        model: q.model,
        needs: q.needs,
        priority: q.priority,
        queued_at_ms: now_ms(),
        queued_by: b.me(),
        job: base64::engine::general_purpose::STANDARD.encode(&job),
        state: TaskState::Waiting,
    };
    b.queue(&t).map_err(changed)?;
    if q.priority == Priority::Now {
        spawn_runner(&task).map_err(|e| {
            fail(
                "backlog_unstarted",
                format!("task {task} is queued, but its runner did not start: {e}"),
            )
        })?;
    }
    Ok(task)
}

/// `gruntas backlog run <task>` started detached from this process (its own
/// session, stdin closed, its output to a file in gruntas's home): it
/// outlives a supervisor that exits.
pub(crate) fn spawn_runner(task: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt as _;
    let exe = gruntas_exe()?;
    let home = super::providers::gruntas_dir().map_err(|e| e.fix())?;
    let dir = home.join("backlog");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let log = std::fs::File::create(dir.join(format!("{task}.log"))).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["backlog", "run", task])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    // SAFETY: setsid is async-signal-safe and touches nothing of the parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// The `gruntas` binary: this one, or from gruntas-mcp, the `gruntas`
/// beside it (else on the PATH), since gruntas-mcp runs no commands.
fn gruntas_exe() -> Result<PathBuf, String> {
    let exe = gruntas_harness::daemon::own_exe().map_err(|e| e.to_string())?;
    let mcp = exe
        .file_stem()
        .is_some_and(|n| n.to_string_lossy().starts_with("gruntas-mcp"));
    if !mcp {
        return Ok(exe);
    }
    let beside = exe.with_file_name(format!("gruntas{}", std::env::consts::EXE_SUFFIX));
    Ok(if beside.is_file() {
        beside
    } else {
        PathBuf::from("gruntas")
    })
}

/// This machine's trusted clone of `origin`.
fn clone_of(origin: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let store = gruntas_harness::trust::Store::new(
        Some(
            super::providers::gruntas_dir()
                .ok()?
                .join(gruntas_harness::trust::FILE),
        ),
        home,
    );
    store.directories().into_iter().find(|d| matches!(gruntas_client::project::cached(d), gruntas_client::project::Resolution::Project(p) if p.origin == origin))
}

/// `gruntas backlog run <task> [<instance>]`: claims the task and runs it,
/// its result kept as a branch in a worktree of this machine's clone. A task
/// another machine claimed first is left to it. With an instance, the task
/// was claimed here already by the release pass (FL20), and runs on this
/// machine and that account.
pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let id = args
        .first()
        .ok_or_else(|| fail("missing_argument", "name the task"))?;
    let instance = args.get(1).cloned();
    let p = parts(ctx)?;
    let b = opened(&p)?;
    let e = b.find(id).map_err(|e| fail("unknown_task", e))?;
    let me = b.me();
    let e = match &instance {
        Some(_) if matches!(&e.task.state, TaskState::Running { by, .. } if *by == me) => e,
        Some(_) => {
            let _ = writeln!(
                ctx.io.stdout,
                "Backlog task {id} is not claimed by this machine."
            );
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
        Ok(Ran::Done {
            summary,
            branch,
            worktree,
            account,
        }) => TaskState::Done {
            by: me.clone(),
            at_ms: now_ms(),
            summary,
            branch,
            worktree,
            account,
        },
        Ok(Ran::Canceled) => TaskState::Canceled {
            by: me.clone(),
            at_ms: now_ms(),
        },
        Err(reason) => TaskState::Failed {
            by: me.clone(),
            at_ms: now_ms(),
            reason,
        },
    };
    // Written over whatever it is now: a stop asked meanwhile is answered.
    for _ in 0..5 {
        let now = b
            .find(&e.task.task)
            .map_err(|e| fail("backlog_unavailable", e))?;
        match b.change(&now, |t| t.state = end.clone()) {
            Ok(_) => break,
            Err(Changed::Conflict) => continue,
            Err(c) => return Err(changed(c)),
        }
    }
    let _ = writeln!(
        ctx.io.stdout,
        "Backlog task {}: {}",
        e.task.task,
        end.word()
    );
    Ok(())
}

enum Ran {
    Done {
        summary: String,
        branch: Option<String>,
        worktree: Option<String>,
        account: Option<String>,
    },
    Canceled,
}

/// Runs `e`'s job through placement, in a worktree of this machine's clone
/// at the job's state, which its result lands in and is committed to as
/// `gruntas/backlog/<id>`.
fn execute(b: &Backlog<'_>, e: &Entry, instance: Option<&str>) -> Result<Ran, String> {
    let t = &e.task;
    let repo = clone_of(&t.origin)
        .ok_or_else(|| format!("this machine has no trusted clone of {}", t.origin))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&t.job)
        .map_err(|e| format!("the task's job does not read: {e}"))?;
    let bundle = handoff::Bundle::decode(&bytes, &t.task)?;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let root = gruntas_api::home::worktrees_root(&env)
        .ok_or("gruntas found no home directory for its worktrees")?;
    let landing = handoff::apply(&bundle, &repo, &root)?;
    // A child run here works in this process's directory: the landing.
    std::env::set_current_dir(&landing.cwd)
        .map_err(|e| format!("{} could not be entered: {e}", landing.cwd.display()))?;
    let placer =
        super::delegate::placer().ok_or("gruntas is not set up to sync on this machine")?;
    // Released on spare tokens (FL20): here, on that account; the model the
    // task named, when it named one beside the account.
    let (model, host) = match instance {
        Some(i) => {
            let model = t.model.as_deref().and_then(|m| {
                m.split_once('/')
                    .map(|(_, m)| m.to_string())
                    .or_else(|| (m != i).then(|| m.to_string()))
            });
            (
                gruntas_client::host_command::ModelChoice {
                    instance: Some(i.to_string()),
                    model,
                },
                Some(gruntas_harness::sync::placement::HostPin::Machine(b.me())),
            )
        }
        None => (
            gruntas_client::host_command::ModelChoice {
                instance: None,
                model: t.model.clone(),
            },
            None,
        ),
    };
    let spec = TaskSpec {
        description: t.description.clone(),
        prompt: t.prompt.clone(),
        cwd: landing.cwd.clone(),
        host,
        model,
        budget: Default::default(),
        permission_mode: None,
        session_mode: None,
        store: None,
        sending_session: None,
        strict: false,
        needs: t.needs.clone(),
        job: Some(bundle),
        exec: None,
    };
    let h = placer.start(spec, Here::Worktree);
    let mut stopping = false;
    let outcome = loop {
        match placer.wait(&h, LOOK_EVERY) {
            Ok(Progress::Done(o)) => break o,
            Ok(_) => {}
            Err(_) if stopping => return Ok(Ran::Canceled),
            Err(f) => return Err(f.to_string()),
        }
        if !stopping
            && b.find(&t.task)
                .is_ok_and(|now| matches!(now.task.state, TaskState::Stopping { .. }))
        {
            placer.cancel(&h);
            stopping = true;
        }
    };
    let path = &landing.worktree.path;
    let branch = format!("gruntas/backlog/{}", &t.task[..t.task.len().min(8)]);
    let committed = commit(path, &branch, &t.description)?;
    Ok(Ran::Done {
        summary: outcome.summary,
        branch: committed.then_some(branch),
        worktree: Some(path.display().to_string()),
        account: Some(outcome.account).filter(|a| !a.is_empty()),
    })
}

/// Everything in `dir`'s working tree committed on a new branch `branch`:
/// whether there was anything to commit.
fn commit(dir: &Path, branch: &str, message: &str) -> Result<bool, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let out = gruntas_api::git::command(dir)
            .map_err(|e| e.to_string())?
            .args(args)
            .output()
            .map_err(|e| format!("git {}: {e}", args[0]))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "git {}: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    };
    git(&["add", "--all", "--", ":/"])?;
    if git(&["status", "--porcelain"])?.trim().is_empty() {
        return Ok(false);
    }
    git(&["checkout", "--quiet", "-b", branch])?;
    git(&[
        "-c",
        "user.name=gruntas",
        "-c",
        "user.email=gruntas@localhost",
        "commit",
        "--quiet",
        "--no-verify",
        "--no-gpg-sign",
        "-m",
        &format!("gruntas backlog: {message}"),
    ])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FL19: a backlog result is everything in its worktree, committed on a
    /// branch of its own; nothing changed, no branch.
    #[test]
    fn fl19_a_result_is_committed_on_its_own_branch() {
        let dir =
            std::env::temp_dir().join(format!("gruntas-backlog-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&dir)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success(),
                "git {args:?}"
            )
        };
        git(&["init", "--quiet", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "base",
        ]);
        assert!(
            !commit(&dir, "gruntas/backlog/aaaa", "nothing").unwrap(),
            "nothing to commit, no branch"
        );
        std::fs::write(dir.join("notes.md"), "done\n").unwrap();
        assert!(commit(&dir, "gruntas/backlog/bbbb", "tidy the docs").unwrap());
        let head = std::process::Command::new("git")
            .current_dir(&dir)
            .args(["log", "-1", "--format=%D %s"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&head.stdout).trim(),
            "HEAD -> gruntas/backlog/bbbb gruntas backlog: tidy the docs"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
