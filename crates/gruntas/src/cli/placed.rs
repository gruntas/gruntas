//! `gruntas -p --on <place>` (the clusters spec, D19, D22, D23, R-CLU-16,
//! R-CLU-19): the prompt placed as `gruntas_delegate` places a task — on a
//! machine by name, `any`, `any:<os>`, or a cluster's machine,
//! `cluster:<name>` or `cluster:<workspace>/<name>`, a teammate's shared
//! one included — with this working tree's exact state, and its result
//! landed here. It prints where it runs and how to follow it, then waits:
//! `-d` returns at once, and Ctrl-C while it waits detaches, the task still
//! running there. A full cluster runs here and says so; `--strict` refuses.

use super::Ctx;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_harness::protocol::{BudgetLimits, PermissionMode};
use gruntas_harness::sync::placement::{
    Failure, Here, HostPin, Progress, TaskSpec, lines, stream_line, told,
};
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
            libc::signal(
                libc::SIGINT,
                on_interrupt as extern "C" fn(libc::c_int) as libc::sighandler_t,
            );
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

/// Whether the working tree around `cwd` has changes not yet committed.
fn uncommitted(cwd: &std::path::Path) -> bool {
    gruntas_api::git::query(cwd)
        .ok()
        .and_then(|mut c| c.args(["status", "--porcelain"]).output().ok())
        .is_some_and(|o| o.status.success() && !o.stdout.is_empty())
}

fn failed(f: Failure) -> Error {
    match f {
        Failure::NoMachine(why) => fail("no_machine", why),
        Failure::Limited { machine, until } => crate::output::errors::accounts_limited(
            &super::sync::printable(&machine),
            until.map(gruntas_harness::host::clock).as_deref(),
        ),
        Failure::MachineLimit => fail("sync_machine_limit", f.to_string()),
        f => fail("task_failed", f.to_string()),
    }
}

pub(super) fn run(
    ctx: &mut Ctx,
    prompt: &str,
    budget: Option<BudgetLimits>,
    mode: Option<PermissionMode>,
) -> Result<(), Error> {
    let pin = HostPin::parse(&ctx.f.host).map_err(|e| fail("bad_flag", format!("--on {e}")))?;
    let ignored = [
        "resume", "image", "worktree", "daemon", "effort", "rollover", "toolset", "trust",
    ];
    if let Some(name) = ignored.iter().find(|n| ctx.f.given.contains(**n)) {
        return Err(fail(
            "bad_flag",
            format!("--on starts a task elsewhere, as gruntas_delegate does: it takes no --{name}"),
        ));
    }
    if !matches!(ctx.f.output_format.as_str(), "" | "text") {
        return Err(fail(
            "bad_flag",
            "--on prints the task's answer as text: --output-format text",
        ));
    }
    let placer = super::delegate::placer().ok_or_else(|| {
        Error::from(
            Problem::new(
                "no_machines",
                "gruntas is not set up to sync on this machine, so --on has nowhere else to run it",
            )
            .why("Set it up here, then on each of your others")
            .fix("Set it up here", "gruntas"),
        )
    })?;
    let cwd = std::env::current_dir().map_err(|e| {
        fail(
            "no_directory",
            format!("the working directory cannot be read: {e}"),
        )
    })?;
    let changes = uncommitted(&cwd);
    let model = gruntas_client::host_command::ModelChoice {
        instance: None,
        model: Some(ctx.f.model.trim().to_string()).filter(|m| !m.is_empty()),
    };
    let description: String = prompt
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    let spec = TaskSpec {
        description,
        prompt: prompt.to_string(),
        cwd,
        host: Some(pin),
        model,
        budget: budget.unwrap_or_default(),
        permission_mode: mode,
        session_mode: None,
        store: None,
        sending_session: None,
        strict: ctx.f.strict,
        needs: Vec::new(),
        job: None,
        exec: None,
    };
    let h = placer.start(spec, Here::Worktree);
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
        Progress::Running {
            machine,
            child,
            why,
            ..
        } if !child.is_empty() => {
            let whose = placer.whose(&h);
            let whose = whose.as_ref().map(|(o, c)| (o.as_str(), c.as_str()));
            // On which account, on a machine of the person's (A18).
            let on = placer
                .account(&h)
                .map_or_else(|| machine.clone(), |a| format!("{machine} · {a}"));
            let _ = writeln!(
                ctx.io.stderr,
                "{}",
                lines::placed(
                    &super::sync::printable(&on),
                    whose,
                    &super::sync::printable(&why),
                    changes
                )
            );
            // Said for a flag alone: settings start every session in theirs.
            if whose.is_none()
                && ctx.f.given.contains("permission-mode")
                && mode.is_some_and(PermissionMode::asks_nothing)
            {
                let _ = writeln!(
                    ctx.io.stderr,
                    "{}",
                    lines::held_to_edits(&super::sync::printable(&machine))
                );
            }
            // A teammate's machine new to the person's 30-day set (R-CLU-23).
            if let Some(notice) = placer.notice(&h) {
                let _ = writeln!(ctx.io.stderr, "{}", super::sync::printable(&notice));
            }
            let _ = writeln!(ctx.io.stderr, "{}", lines::follow(&child));
            Some(machine)
        }
        Progress::Running { why, .. } | Progress::Here { why } => {
            let _ = writeln!(
                ctx.io.stderr,
                "{}",
                lines::placed("this machine", None, &why, false)
            );
            None
        }
        Progress::Done(o) => {
            if let Some(notice) = placer.notice(&h) {
                let _ = writeln!(ctx.io.stderr, "{}", super::sync::printable(&notice));
            }
            let _ = writeln!(ctx.io.stdout, "{}", told(&o));
            return Ok(());
        }
        Progress::Placing | Progress::Waiting { .. } => {
            return Err(
                Problem::new("no_answer", "No machine took the task in time")
                    .why("Try again, or pin a machine")
                    .fix("See your machines", "gruntas machines")
                    .into(),
            );
        }
    };
    if ctx.f.detach && machine.is_some() {
        return Ok(());
    }
    // Ctrl-C detaches from a task on another machine; one here stops with us.
    let _caught = machine.as_ref().map(|_| Interrupts::catch());
    loop {
        match placer
            .wait(&h, Duration::from_millis(500))
            .map_err(failed)?
        {
            Progress::Done(o) => {
                let _ = writeln!(ctx.io.stdout, "{}", told(&o));
                return Ok(());
            }
            _ if INTERRUPTED.load(Ordering::SeqCst) => {
                if let Some(m) = &machine {
                    let _ = writeln!(
                        ctx.io.stderr,
                        "{}",
                        lines::detached(&super::sync::printable(m))
                    );
                }
                return Ok(());
            }
            _ => {}
        }
    }
}
