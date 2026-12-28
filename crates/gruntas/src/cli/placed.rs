//! `gruntas -p --on <place>` (the clusters spec, D19, D22, D23, R-CLU-16,
//! R-CLU-19): the prompt placed as `gruntas_delegate` places a task — on a
//! machine by name, `any`, `any:<os>`, or a cluster's machine,
//! `cluster:<name>` or `cluster:<workspace>/<name>`, a teammate's shared
//! one included — with this working tree's exact state, and its result
//! landed here (run by an agent, the agent's own changes alone, OC07).
//! A task may run commands, so it goes only where the person let tasks run
//! them (`gruntas server commands on` there); `--permission-mode
//! acceptEdits` says it only edits. It prints where it runs and how to
//! follow it, then waits:
//! `-d` returns at once, and Ctrl-C while it waits detaches, the task still
//! running there. A full cluster runs here and says so; `--strict` refuses.

use crate::output::problem::Problem;
use super::Ctx;
use gruntas_api::{fail, Error};
use gruntas_harness::protocol::{BudgetLimits, PermissionMode};
use gruntas_harness::sync::placement::{lines, stream_line, told, Failure, Here, HostPin, Outcome, Progress, TaskSpec};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long placing may take before the wait is for the task itself: a
/// `run`'s answer, twice, and its grace.
const PLACING: Duration = Duration::from_secs(90);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// ^C noted rather than fatal while it lives.
struct Interrupts;

impl Interrupts {
    fn catch() -> Interrupts {
        INTERRUPTED.store(false, Ordering::SeqCst);
        // SAFETY: the handler only stores to an atomic, which is
        // async-signal-safe.
        unsafe {
            libc::signal(libc::SIGINT, on_interrupt as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
        Interrupts
    }
}

impl Drop for Interrupts {
    fn drop(&mut self) {
        // SAFETY: restoring the default disposition.
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
        }
    }
}

/// What is kept of where the task of this id runs, the job it was sent
/// included, let go with this: once this command returns, landed, failed or
/// detached, nobody follows it.
struct Kept(String);

impl Drop for Kept {
    fn drop(&mut self) {
        if let Ok(home) = gruntas_api::home::get() {
            gruntas_harness::handles::unplaced(&home, &self.0);
        }
    }
}

/// Whether the working tree around `cwd` has changes not yet committed.
fn uncommitted(cwd: &std::path::Path) -> bool {
    gruntas_api::git::query(cwd).ok().and_then(|mut c| c.args(["status", "--porcelain"]).output().ok()).is_some_and(|o| o.status.success() && !o.stdout.is_empty())
}

fn failed(f: Failure) -> Error {
    match f {
        Failure::NoMachine(why) => fail("no_machine", why),
        Failure::Limited { machine, until } => crate::output::errors::accounts_limited(&super::sync::printable(&machine), until.map(gruntas_harness::host::clock).as_deref()),
        Failure::MachineLimit => fail("sync_machine_limit", f.to_string()),
        Failure::Lost { .. } => fail("task_lost", f.to_string()),
        f => fail("task_failed", f.to_string()),
    }
}

/// What the task came to, printed; an error when its turn ended with the
/// work not done (OC07), so a script never takes it for done.
fn ended(ctx: &mut Ctx, o: &Outcome) -> Result<(), Error> {
    let _ = writeln!(ctx.io.stdout, "{}", told(o));
    match &o.unfinished {
        Some(why) => Err(fail("task_unfinished", format!("the task ended on {} and is not done: {why}", super::sync::printable(&o.machine)))),
        None => Ok(()),
    }
}

pub(super) fn run(ctx: &mut Ctx, prompt: &str, budget: Option<BudgetLimits>, mode: Option<PermissionMode>) -> Result<(), Error> {
    let pin = HostPin::parse(&ctx.f.host).map_err(|e| fail("bad_flag", format!("--on {e}")))?;
    let ignored = ["resume", "image", "worktree", "daemon", "effort", "rollover", "toolset", "trust"];
    if let Some(name) = ignored.iter().find(|n| ctx.f.given.contains(**n)) {
        return Err(fail("bad_flag", format!("--on starts a task elsewhere, as gruntas_delegate does: it takes no --{name}")));
    }
    if !matches!(ctx.f.output_format.as_str(), "" | "text") {
        return Err(fail("bad_flag", "--on prints the task's answer as text: --output-format text"));
    }
    let placer = super::delegate::placer().ok_or_else(|| Error::from(Problem::new("no_machines", "gruntas is not set up to sync on this machine, so --on has nowhere else to run it").why("Set it up here, then on each of your others").fix("Set it up here", "gruntas")))?;
    let cwd = std::env::current_dir().map_err(|e| fail("no_directory", format!("the working directory cannot be read: {e}")))?;
    let changes = uncommitted(&cwd);
    let model = gruntas_client::host_command::ModelChoice { instance: None, model: Some(ctx.f.model.trim().to_string()).filter(|m| !m.is_empty()) };
    let description: String = prompt.trim().lines().next().unwrap_or_default().chars().take(80).collect();
    // A flag that holds it to edits says it runs no commands; anything else
    // may, and goes only where the person let tasks run them (OC07).
    let commands = !ctx.f.given.contains("permission-mode") || mode.is_some_and(PermissionMode::asks_nothing);
    // Run by an agent, it carries that session's changes alone (OC07).
    let person = !super::origin::of(ctx).is_agent();
    let (own, state, asked_by) = super::delegate::own_changes(&cwd, person).map_err(|e| fail("mixed_changes", e))?;
    if let Some(left) = own.note() {
        ctx.warn(&left);
    }
    let spec = TaskSpec { description, prompt: prompt.to_string(), cwd, host: Some(pin), model, budget: budget.unwrap_or_default(), permission_mode: mode, session_mode: None, store: None, sending_session: None, strict: ctx.f.strict, needs: Vec::new(), job: None, exec: None, commands, state, asked_by };
    let h = placer.start(spec, Here::Worktree);
    let _kept = Kept(h.id.clone());
    // Waiting for room (FL09): said once for each reason, until it is
    // placed or runs here anyway.
    let mut said = String::new();
    let placed = loop {
        match placer.placed(&h, PLACING).map_err(failed)? {
            Progress::Waiting { why } => {
                let line = stream_line(&Progress::Waiting { why }).unwrap_or_default();
                if line != said {
                    let _ = writeln!(ctx.io.stderr, "{}", super::sync::printable(&line));
                    said = line;
                }
            }
            p => break p,
        }
    };
    let machine = match placed {
        Progress::Running { machine, child, why, .. } if !child.is_empty() => {
            let whose = placer.whose(&h);
            let whose = whose.as_ref().map(|(o, c)| (o.as_str(), c.as_str()));
            // On which account, on a machine of the person's (A18).
            let on = placer.account(&h).map_or_else(|| machine.clone(), |a| format!("{machine} · {a}"));
            let _ = writeln!(ctx.io.stderr, "{}", lines::placed(&super::sync::printable(&on), whose, &super::sync::printable(&why), changes));
            // Said for a flag alone: settings start every session in theirs.
            if whose.is_none() && ctx.f.given.contains("permission-mode") && mode.is_some_and(PermissionMode::asks_nothing) {
                let _ = writeln!(ctx.io.stderr, "{}", lines::runs_commands(&super::sync::printable(&machine)));
            }
            // A teammate's machine new to the person's 30-day set (R-CLU-23).
            if let Some(notice) = placer.notice(&h) {
                let _ = writeln!(ctx.io.stderr, "{}", super::sync::printable(&notice));
            }
            let _ = writeln!(ctx.io.stderr, "{}", lines::follow(&child));
            Some(machine)
        }
        Progress::Running { why, .. } | Progress::Here { why } => {
            let _ = writeln!(ctx.io.stderr, "{}", lines::placed("this machine", None, &why, false));
            None
        }
        Progress::Done(o) => {
            if let Some(notice) = placer.notice(&h) {
                let _ = writeln!(ctx.io.stderr, "{}", super::sync::printable(&notice));
            }
            return ended(ctx, &o);
        }
        Progress::Placing | Progress::Waiting { .. } => return Err(Problem::new("no_answer", "No machine took the task in time").why("Try again, or pin a machine").fix("See your machines", "gruntas machines").into()),
    };
    if ctx.f.detach && machine.is_some() {
        return Ok(());
    }
    // Ctrl-C detaches from a task on another machine; one here stops with us.
    let _caught = machine.as_ref().map(|_| Interrupts::catch());
    loop {
        match placer.wait(&h, Duration::from_millis(500)).map_err(failed)? {
            Progress::Done(o) => return ended(ctx, &o),
            _ if INTERRUPTED.load(Ordering::SeqCst) => {
                if let Some(m) = &machine {
                    let _ = writeln!(ctx.io.stderr, "{}", lines::detached(&super::sync::printable(m)));
                }
                return Ok(());
            }
            _ => {}
        }
    }
}
