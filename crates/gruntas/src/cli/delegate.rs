//! What gruntas-mcp's delegation tools (R-ALLOC-11) need of the command line:
//! the `Placer` its tasks are placed by (`synced::source`), and
//! `gruntas machines --json` read back. A
//! task that stays on this machine runs as `gruntas -p --worktree` does, in a
//! worktree and a process of its own (OC07), and lands as a remote one does.

use super::{Ctx, Io, VERSION};
use gruntas_api::Error;
use gruntas_harness::detached::{self, How, Kind, Local, Record, Work};
use gruntas_harness::instances::{default_model_of, Asked, Registry};
use gruntas_harness::own::{Asker, Own};
use gruntas_harness::protocol::{ModelRef, PermissionMode, RunResult, TurnStatus};
use gruntas_harness::sync::fleet::{Resolver, RunLocal};
use gruntas_harness::sync::placement::{LocalRun, NotRun, Placer, PlacerSource};
use gruntas_harness::worktree::frozen::{self, Frozen};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// The server's `Placer`, made on the first call that asks and kept, so
/// its placements of the last 30 seconds count: none when sync is not set up
/// here (remembered until the server restarts).
pub fn placer() -> Option<Arc<Placer>> {
    static SOURCE: OnceLock<PlacerSource> = OnceLock::new();
    SOURCE.get_or_init(|| super::synced::source(&super::flags::Flags::default(), true))()
}

/// `gruntas machines --json`, run in this process, as a value; why not when
/// it fails.
pub fn machines() -> Result<Value, String> {
    let (code, out, err) = run(&["machines", "--json"]);
    if code != 0 {
        return Err(first_line(&err).unwrap_or_else(|| "gruntas machines failed".into()));
    }
    serde_json::from_str(out.trim()).map_err(|e| format!("gruntas machines did not print JSON: {e}"))
}

/// `gruntas cluster --json`, or `gruntas cluster show <c> --json`, run in
/// this process, as a value; why not when it fails.
pub fn clusters(cluster: Option<&str>) -> Result<Value, String> {
    let args: Vec<&str> = match cluster {
        Some(c) => vec!["cluster", "show", c, "--json"],
        None => vec!["cluster", "--json"],
    };
    let (code, out, err) = run(&args);
    if code != 0 {
        return Err(first_line(&err).unwrap_or_else(|| "gruntas cluster failed".into()));
    }
    serde_json::from_str(out.trim()).map_err(|e| format!("gruntas cluster did not print JSON: {e}"))
}

/// One invocation of the command line, with this process's environment:
/// its exit code, stdout and stderr.
fn run(args: &[&str]) -> (i32, String, String) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let code = {
        let mut io = Io { stdout: &mut out, stderr: &mut err, env: &env, tty: false, err_tty: false, stdin_tty: false };
        super::run(&args, &mut io)
    };
    (code, String::from_utf8_lossy(&out).into_owned(), String::from_utf8_lossy(&err).into_owned())
}

/// `gruntas workspace invite <who>` for `gruntas_invite` (R-CLU-21), run
/// in this process on a thread of its own, which goes on running the
/// pairing after the code is out: `code` is sent the code's line once it
/// is shown, or why there is none. The caller has checked that a person
/// attends the session; that check stands in for the terminal's.
#[cfg(unix)]
pub fn invite_for_agent(who: String, code: std::sync::mpsc::Sender<Result<String, String>>) {
    std::thread::spawn(move || {
        super::people::AGENT_ATTENDED.with(|a| a.set(true));
        let mut err = Lines { sent: false, tx: code.clone(), buf: Vec::new(), all: String::new() };
        let mut out = Vec::new();
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let status = {
            let mut io = Io { stdout: &mut out, stderr: &mut err, env: &env, tty: false, err_tty: false, stdin_tty: false };
            super::run(&["workspace".into(), "invite".into(), who], &mut io)
        };
        if status != 0 && !err.sent {
            let why = first_line(&err.all).unwrap_or_else(|| "gruntas workspace invite failed".into());
            let _ = code.send(Err(why));
        }
    });
}

/// stderr, line by line: the first line that shows a code is sent on.
#[cfg(unix)]
struct Lines {
    sent: bool,
    tx: std::sync::mpsc::Sender<Result<String, String>>,
    buf: Vec<u8>,
    all: String,
}

#[cfg(unix)]
impl std::io::Write for Lines {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        while let Some(i) = self.buf.iter().position(|c| *c == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line).trim().to_owned();
            self.all.push_str(&line);
            self.all.push('\n');
            if !self.sent && line.starts_with("Tell ") {
                self.sent = true;
                let _ = self.tx.send(Ok(line));
            }
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn first_line(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(500).collect())
}

/// The model a call names, made whole: an `<instance>/<model>`, an instance
/// alone (its default model), a bare model id (routed to an instance ready
/// here), or nothing, which `gruntas -p`'s default routing picks.
pub fn resolver(registry: Registry, f: super::flags::Flags) -> Resolver {
    Box::new(move |c| {
        let asked = match (&c.instance, &c.model) {
            (Some(instance), Some(model)) => return Ok(ModelRef { instance: instance.clone(), model: model.clone() }),
            (Some(name), None) => return named(&registry, name),
            (None, Some(m)) if registry.get(m.trim()).is_ok() => return named(&registry, m.trim()),
            (None, Some(m)) => Some(registry.read_model(m)?),
            (None, None) => None,
        };
        if let Some(Asked::Exact(m)) = &asked {
            return Ok(m.clone());
        }
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        super::host::own_ctx(&f, |ctx| super::prompt::route(ctx, &registry, asked.as_ref(), None, &cwd, false)).map_err(|e| e.fix())?.ok_or_else(|| "no model is ready here".to_string())
    })
}

/// The instance `name`, on its default model.
fn named(registry: &Registry, name: &str) -> Result<ModelRef, String> {
    let kind = registry.get(name)?.kind;
    default_model_of(kind).map(|m| ModelRef { instance: name.to_string(), model: m.to_string() }).ok_or_else(|| format!("name a model for {name}: {name}/<model>"))
}

/// How a task that stays on this machine runs: one `gruntas -p --worktree`
/// turn on the model, in the caller's directory, in a process of its own
/// (OC07, `gruntas_harness::detached`), which this one only waits for: the
/// session that asked may end, and the server with it, and the task runs on.
/// Its changes are in the worktree it keeps; a task that changed nothing
/// keeps none. It is trusted as a person's own run in the repository is,
/// never more, and held to the modes one from another machine is (`mode`).
///
/// A process that is a task's own already (a backlog task's runner) runs it
/// itself.
pub fn run_local() -> RunLocal {
    Box::new(|spec, model, w| {
        let local = || -> Result<Local, String> {
            let asked = spec.permission_mode.or(spec.session_mode);
            let mode = mode(CLONE.get().unwrap_or(&spec.cwd), &spec.cwd, asked, spec.commands)?;
            Ok(Local { prompt: spec.prompt.clone(), model: model.clone(), mode: Some(mode), asked, budget: spec.budget, cwd: spec.cwd.clone(), state: spec.state.clone(), commands: spec.commands, needs: spec.needs.clone() })
        };
        if OWN_PROCESS.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(landed(super::comeback::run(&local()?, w.waiting)?)?);
        }
        let home = gruntas_api::home::get().map_err(|e| e.fix())?;
        let rec = Record { asked_by: spec.asked_by.clone(), ..Record::new(w.id, Kind::Local, &spec.description) };
        // One that runs has its mode: only one to be started can be refused.
        let there = detached::dir(&home, w.id).filter(|d| detached::read(d).is_some());
        let (dir, fresh) = match there {
            Some(dir) => (dir, false),
            None => detached::create(&home, &rec, Some(&Work::Local(local()?)))?,
        };
        let starter = detached::Starter::new(gruntas_exe()?, home);
        // One that was there is waited for: the asker's process went, and
        // this one took its place (OC08).
        if fresh {
            starter.start(&dir, &["host", "task", w.id], &spec.cwd)?;
        }
        let mut said = None;
        loop {
            if (w.cancelled)() {
                detached::stop(&dir);
                return Err("the task was interrupted".to_string().into());
            }
            // Read before its result: one that ended kept that first.
            let now = detached::read(&dir);
            if let Some(r) = detached::result::<Kept>(&dir) {
                return Ok(landed(r)?);
            }
            let Some(now) = now else { return Err(NotRun::Lost) };
            match &now.ended {
                Some(e) if e.how == How::Over => return Err(format!("its process ended and kept no result: its output is in {}", dir.join("log").display()).into()),
                Some(_) => return Err(NotRun::Lost),
                // Killed, it comes back once, whether or not a server looks
                // after it here.
                None if matches!(detached::tend(&starter, &dir, jiff::Timestamp::now().as_millisecond()), Some(detached::Tended::Lost(_))) => return Err(NotRun::Lost),
                None => {}
            }
            if now.waiting != said {
                said = now.waiting.clone();
                (w.waiting)(now.waiting);
            }
            std::thread::sleep(LOOK_EVERY);
        }
    })
}

/// How often a task's own process is looked at by the one waiting for it.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// This process is one task's own (OC07): what it is asked to run, it runs
/// itself.
pub(super) static OWN_PROCESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The directory of this machine's clone a backlog task's worktree stands
/// for (OC07): its mode is the task's, as it is one another machine sent's,
/// since a worktree lacks what git ignores, `.claude/settings.local.json`.
pub(super) static CLONE: OnceLock<std::path::PathBuf> = OnceLock::new();

/// The mode a task in `cwd` runs in here (`host_command::local_mode`): of
/// the own mode of `clone`, the directory whose settings are the person's
/// (`cwd` itself, but for a worktree's), the one it was `asked` for in, and
/// whether the person let tasks run `commands`. `cwd`'s own `plan` holds it
/// too. One that will run them and would run in `plan`, which runs none, or
/// in another mode that would refuse them with nobody to ask
/// (`allows_commands`), is refused before it starts.
fn mode(clone: &std::path::Path, cwd: &std::path::Path, asked: Option<PermissionMode>, commands: bool) -> Result<PermissionMode, String> {
    let (own, allowed) = super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let own = match own_mode(ctx, cwd)? {
            own if own == PermissionMode::Plan || clone == cwd => own,
            _ => own_mode(ctx, clone)?,
        };
        Ok::<_, String>((own, commands && allows_commands(ctx, cwd)))
    })?;
    let mode = gruntas_client::host_command::local_mode(own, asked, commands, commands_let());
    if commands && mode == PermissionMode::Plan {
        let whose = if own == PermissionMode::Plan { "this directory's settings start it in" } else { "what asked for it is in" };
        return Err(format!("it was not started: {whose} plan mode, which runs no commands. Leave plan mode, or say the task runs none (gruntas_delegate's commands: false, or --permission-mode plan)"));
    }
    if commands && !mode.asks_nothing() && !allowed {
        return Err(format!("it was not started: {}", gruntas_harness::sync::placement::lines::no_commands("this machine")));
    }
    Ok(mode)
}

/// `cwd`'s own mode, as a prompt run there takes it. A repository's `plan`
/// counts trusted or not, since it only holds a task back: a backlog task's
/// worktree is on no trust list, though its repository is.
fn own_mode(ctx: &mut Ctx, cwd: &std::path::Path) -> Result<PermissionMode, String> {
    let read = |trusted: gruntas_harness::permissions::settings::Trusted| {
        let config = super::prompt::config_json()?;
        super::prompt::resolve_mode(None, &super::prompt::permissions_config(ctx, &config, trusted, false), cwd).map(|(mode, _)| mode)
    };
    let store = trust_store(ctx).map_err(|e| e.fix())?;
    if read(Arc::new(|_: &std::path::Path| true)).map_err(|e| e.fix())? == PermissionMode::Plan {
        return Ok(PermissionMode::Plan);
    }
    read(Arc::new(move |root: &std::path::Path| store.trusts(root))).map_err(|e| e.fix())
}

fn trust_store(ctx: &Ctx) -> Result<gruntas_harness::trust::Store, Error> {
    let home = Some(ctx.env("HOME")).filter(|h| !h.trim().is_empty()).map(std::path::PathBuf::from);
    Ok(gruntas_harness::trust::Store::new(Some(super::providers::gruntas_dir()?.join(gruntas_harness::trust::FILE)), home))
}

/// Whether the person let tasks run commands on this machine
/// (`sync.commands`, OC07): not when the setting does not read.
fn commands_let() -> bool {
    let config = super::prompt::config_json().ok();
    gruntas_harness::sync::auto::policy(&gruntas_api::home::process_env, config.as_ref()).is_ok_and(|p| p.commands)
}

/// Whether a task here can run its commands (OC07): in this directory's own
/// mode, by a rule that allows them (`allows_commands`), or because the
/// person let tasks run them. A child with none of these is refused the
/// commands it tries, so it is not started.
pub(super) fn runs_commands(ctx: &mut Ctx) -> bool {
    if commands_let() {
        return true;
    }
    let Ok(cwd) = std::env::current_dir() else { return true };
    // Settings that do not load are the child's to say.
    own_mode(ctx, CLONE.get().unwrap_or(&cwd)).map_or(true, PermissionMode::asks_nothing) || allows_commands(ctx, &cwd)
}

/// Whether a rule lets a task of `cwd`'s run every command (`Bash`): one
/// that allows some says nothing of those the task will need. Only a rule
/// the task's worktree has counts: the person's own, or one in a file of the
/// repository's as committed, never one in a `.claude/settings.local.json`
/// git ignores, nor a grant remembered for the checkout. Settings that do
/// not load are the child's to say.
fn allows_commands(ctx: &mut Ctx, cwd: &std::path::Path) -> bool {
    use gruntas_harness::permissions::{rules::Kind, settings};
    let (Ok(config), Ok(store)) = (super::prompt::config_json(), trust_store(ctx)) else { return true };
    let mut permissions = super::prompt::permissions_config(ctx, &config, Arc::new(move |root: &std::path::Path| store.trusts(root)), false);
    // The grants are kept there, each for a checkout's own path.
    permissions.gruntas_dir = None;
    let Ok(l) = settings::load(&permissions, cwd) else { return true };
    // Nothing to say of it: tracked, and as committed.
    let committed = |file: &str| gruntas_api::git::query(&l.root).and_then(|mut c| c.args(["--literal-pathspecs", "status", "--porcelain", "--ignored", "--", file]).output()).is_ok_and(|o| o.status.success() && o.stdout.is_empty());
    l.rules.iter().any(|(k, r)| *k == Kind::Allow && r.tool == "Bash" && r.spec.is_none() && (!l.repo_sources.contains(&r.source) || committed(&r.source)))
}

/// What a task's own process keeps of the turn it ran, for whoever asked
/// for the task (`detached::keep_result`).
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kept {
    /// Why it did not run to its end; the rest is then empty.
    pub failed: Option<String>,
    pub summary: String,
    pub usage: gruntas_harness::protocol::Usage,
    /// The worktree its changes are in.
    pub worktree: Option<String>,
    pub denied: Vec<String>,
    /// Any call of its tools went through.
    #[serde(default)]
    pub acted: bool,
    pub peak_memory_bytes: Option<u64>,
}

/// `gruntas host task`'s work for a task of this machine's own: it waits
/// for the memory the task needs, runs its turn, from where it stopped when
/// it was killed (`comeback`), and keeps what it came to.
pub(super) fn run_task(_: &mut Ctx, dir: &std::path::Path, l: Local) -> Result<(), Error> {
    OWN_PROCESS.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(state) = &l.state {
        let _ = super::own_worktree::STATE.set(state.clone());
    }
    let kept = std::env::set_current_dir(&l.cwd).map_err(|e| format!("{} could not be entered: {e}", l.cwd.display())).and_then(|()| {
        super::comeback::run(&l, &|why| {
            let _ = detached::update(dir, |r| r.waiting = why);
        })
    });
    let kept = kept.unwrap_or_else(|why| Kept { failed: Some(why), summary: String::new(), usage: Default::default(), worktree: None, denied: Vec::new(), acted: false, peak_memory_bytes: None });
    detached::keep_result(dir, &kept).map_err(|e| gruntas_api::fail("host_failed", e))
}

/// The memory a task of `cwd`'s repository is learned to need, booked on
/// this machine once it has it (OC07, `sizes::admit`), held while the task
/// runs. Why it waits is told `waiting`, then none as it goes on.
pub(super) fn admitted(cwd: &std::path::Path, waiting: &dyn Fn(Option<String>)) -> Option<gruntas_harness::sizes::Running> {
    use gruntas_harness::sizes;
    let home = gruntas_api::home::get().ok()?;
    let kind = gruntas_client::project::remote_url(cwd).map(|(origin, _)| sizes::task_kind(&origin));
    let mut said = false;
    loop {
        let size = kind.as_deref().and_then(|k| sizes::size(&home, k)).unwrap_or(sizes::UNKNOWN);
        match sizes::admit(&home, size, &gruntas_harness::sync::announce::memory) {
            Ok(booked) => {
                if said {
                    waiting(None);
                }
                return Some(booked);
            }
            Err(why) => {
                said = true;
                waiting(Some(format!("this machine has no room for it now ({why})")));
                std::thread::sleep(ROOM_AGAIN);
            }
        }
    }
}

/// How often a task that found no memory looks again.
const ROOM_AGAIN: std::time::Duration = std::time::Duration::from_secs(5);

/// The task's one turn, in this process and its working directory, or, with
/// `resume`, that session's next one in the worktree it has (OC08): what
/// came of it, its peak memory kept for the next task's size (FL16).
pub(super) fn turn(l: &Local, resume: Option<&str>) -> Result<Kept, String> {
    let mut args: Vec<String> = vec!["-p".into()];
    match resume {
        Some(session) => args.extend(["--resume".to_string(), session.into()]),
        None => args.push("--worktree".into()),
    }
    args.extend(["--output-format", "json", "--model"].map(String::from));
    args.push(l.model.to_string());
    if let Some(mode) = l.mode {
        args.extend(["--permission-mode".to_string(), mode.name().to_string()]);
    }
    if let Some(usd) = l.budget.max_usd {
        args.extend(["--max-usd".to_string(), usd.to_string()]);
    }
    if let Some(tokens) = l.budget.max_tokens {
        args.extend(["--max-tokens".to_string(), tokens.to_string()]);
    }
    // After `--`, so a task that starts with a dash is still the prompt.
    args.push("--".into());
    args.push(l.prompt.clone());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out, err) = run(&args);
    let result: Option<RunResult> = out.lines().rev().find_map(|l| serde_json::from_str(l.trim()).ok());
    let Some(result) = result.filter(|r| code == 0 && r.status == TurnStatus::Completed) else {
        // Its stderr, which says what stopped it and, when it left edits
        // behind, the worktree they are kept in.
        let said: String = err.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").chars().take(600).collect();
        return Err(if said.is_empty() { first_line(&out).unwrap_or_else(|| format!("gruntas {VERSION} stopped with code {code}")) } else { said });
    };
    if let (Some(peak), Ok(home), Some((origin, _))) = (result.peak_memory_bytes, gruntas_api::home::get(), gruntas_client::project::remote_url(&l.cwd)) {
        let run = gruntas_harness::sizes::Run { peak, cores: 0.0, duration_ms: result.duration_ms, status: 0, capped: false, at_ms: jiff::Timestamp::now().as_millisecond() };
        let _ = gruntas_harness::sizes::record(&home, &gruntas_harness::sizes::task_kind(&origin), run);
    }
    let (denied, acted) = denied(&result.session_id);
    Ok(Kept { failed: None, summary: result.result, usage: result.usage, worktree: result.worktree.map(|w| w.path), denied, acted, peak_memory_bytes: result.peak_memory_bytes })
}

/// What `session` asked for and was refused with nobody there to ask, one
/// line each, from its log: the calls whose result says so. And whether any
/// call it made went through.
fn denied(session: &str) -> (Vec<String>, bool) {
    use gruntas_harness::protocol::{Item, LogBody};
    const MOST: usize = 100;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let Ok(dir) = gruntas_harness::log::sessions_dir(&env) else { return (Vec::new(), false) };
    let events = gruntas_harness::log::read_events(&dir.join(session).join(gruntas_harness::log::EVENTS_FILE)).unwrap_or_default();
    let mut out = Vec::new();
    for e in &events {
        if let LogBody::ItemCompleted { item: Item::ToolResult { output, is_error: true, .. }, .. } = &e.body
            && let Some((asked, _)) = output.split_once(gruntas_harness::permissions::NOBODY_ASKED)
        {
            out.push(asked.lines().next_back().unwrap_or_default().chars().take(200).collect());
        }
    }
    out.truncate(MOST);
    let acted = events.iter().any(|e| matches!(&e.body, LogBody::ItemCompleted { item: Item::ToolResult { is_error: false, .. }, .. }));
    (out, acted)
}

/// A kept turn as the `Placer` lands it: its worktree found again.
fn landed(k: Kept) -> Result<LocalRun, String> {
    if let Some(why) = k.failed {
        return Err(why);
    }
    let worktree = match &k.worktree {
        None => None,
        Some(path) => {
            let env = |k: &str| std::env::var(k).unwrap_or_default();
            let root = gruntas_api::home::worktrees_root(&env).ok_or("gruntas found no home directory to find its worktrees under")?;
            let found = gruntas_harness::worktree::manage::find(&root, path).map_err(|e| format!("the child's worktree {path} could not be found: {e:?}"))?;
            Some(found.worktree().ok_or_else(|| format!("the child's worktree {path} has no known base"))?)
        }
    };
    Ok(LocalRun { summary: k.summary, usage: k.usage, worktree, denied: k.denied, acted: k.acted, peak_memory_bytes: k.peak_memory_bytes })
}

/// The `gruntas` binary: this one, or from gruntas-mcp, the `gruntas`
/// beside it (else on the PATH), since gruntas-mcp runs no commands.
pub(super) fn gruntas_exe() -> Result<std::path::PathBuf, String> {
    let exe = gruntas_harness::daemon::own_exe().map_err(|e| e.to_string())?;
    let mcp = exe.file_stem().is_some_and(|n| n.to_string_lossy().starts_with("gruntas-mcp"));
    if !mcp {
        return Ok(exe);
    }
    let beside = exe.with_file_name(format!("gruntas{}", std::env::consts::EXE_SUFFIX));
    Ok(if beside.is_file() { beside } else { std::path::PathBuf::from("gruntas") })
}

/// What a task that ran here came to, for a caller that did not wait for it
/// (the session that asked for it, or its gruntas-mcp, started again): its
/// state in one word, and what is said of it. None when this machine kept
/// no such task.
pub(crate) fn kept_task(id: &str) -> Option<(&'static str, String)> {
    let home = gruntas_api::home::get().ok()?;
    let dir = detached::dir(&home, id)?;
    let rec = detached::read(&dir).filter(|r| r.kind == Kind::Local)?;
    if let Some(k) = detached::result::<Kept>(&dir) {
        if let Some(why) = k.failed {
            return Some(("failed", format!("Task {id} failed on this machine: {why}")));
        }
        let kept = k.worktree.as_deref().map(|w| format!("\n\nNobody waited for it, so its changes were not applied to a working tree: they are in the worktree {w}. gruntas worktrees apply {} applies them.", std::path::Path::new(w).file_name().unwrap_or_default().to_string_lossy())).unwrap_or_default();
        return Some(match gruntas_harness::sync::placement::unfinished(&k.summary, &k.denied, k.acted, k.worktree.is_some()) {
            Some(why) => ("unfinished", format!("Task {id} ended on this machine and is not done: {why}\n\n{}{kept}", k.summary)),
            None if !k.denied.is_empty() => ("done", format!("Task {id} is done, with refusals, on this machine.\n\n{}{kept}\n\nDenied, since a task cannot ask: {}", k.summary, k.denied.join("; "))),
            None =>("done", format!("Task {id} is done, on this machine.\n\n{}{kept}", k.summary)),
        });
    }
    let gone = detached::gone(&dir, &rec, jiff::Timestamp::now().as_millisecond());
    Some(match rec.ended.as_ref().map(|e| e.how) {
        Some(How::Canceled) => ("canceled", format!("Task {id} was stopped.")),
        Some(How::Over) => ("failed", format!("Task {id} ended on this machine and kept no result: its output is in {}", dir.join("log").display())),
        Some(How::Lost) => ("lost", detached::lost_line(&rec)),
        None if gone => ("lost", detached::lost_line(&rec)),
        None => ("running", format!("Task {id} is still running on this machine{}.", rec.waiting.map(|w| format!(", waiting: {w}")).unwrap_or_default())),
    })
}

/// The task `id` that runs here (`kept_task`) stopped, with all it started.
pub(crate) fn stop_kept_task(id: &str) {
    if let Some(dir) = gruntas_api::home::get().ok().and_then(|home| detached::dir(&home, id)) {
        detached::stop(&dir);
    }
}

/// Who asks for a task from this process (OC07, `gruntas_harness::own`):
/// the session it runs in, and every id that goes by. `person`: with no
/// session around it, it is a person's own command.
pub(crate) fn asker(env: &dyn Fn(&str) -> String, person: bool) -> (Asker, Vec<String>) {
    use gruntas_harness::own::{self, Session};
    let sessions = gruntas_harness::log::sessions_dir(env).ok();
    let mut ids: Vec<String> = ["GRUNTAS_SESSION", "CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"].iter().map(|k| env(k).trim().to_string()).filter(|s| !s.is_empty()).collect();
    // gruntas's own log of it, and its backend's id there.
    let own_log = ids.first().filter(|s| gruntas_harness::log::valid_id(s)).zip(sessions.as_ref()).map(|(s, d)| d.join(s).join(gruntas_harness::log::EVENTS_FILE)).filter(|p| p.is_file());
    ids.extend(own_log.iter().flat_map(|l| own::vendors(l)));
    let around = crate::mcp::enclosing_sessions(env);
    let registered = around.first().cloned();
    ids.extend(around.into_iter().map(|r| r.session_id));
    ids.dedup();
    let cwd = std::env::current_dir().ok();
    let asker = match (&registered, own_log, ids.first()) {
        // Its harness's transcript names each file as it was edited.
        (Some(r), _, _) if r.transcript_path.is_some() => Asker::Session(Session { id: r.session_id.clone(), log: r.transcript_path.clone().map(Into::into), cwd: r.cwd.clone().map(Into::into).or(cwd), before: false }),
        (_, Some(log), Some(id)) => Asker::Session(Session { id: id.clone(), log: Some(log), cwd, before: false }),
        (_, _, Some(id)) => Asker::Session(Session { id: id.clone(), log: None, cwd, before: false }),
        _ if person => Asker::Person,
        _ => Asker::Unknown,
    };
    (asker, ids)
}

/// What a task asked for by this process starts from (OC07), however long
/// it then waits: `cwd`'s checkout as it is now, with the asker's own
/// changes alone, and what that leaves out. And the session it is asked by,
/// as registered here.
pub(crate) fn own_changes(cwd: &std::path::Path, person: bool) -> Result<(Own, Option<Frozen>, Option<String>), String> {
    use gruntas_harness::own;
    // Before its changes are told apart: one made since is in no task.
    let mut state = frozen::freeze(cwd).map_err(|e| format!("the checkout's state could not be read: {e}"))?;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let (asker, me) = asker(&env, person);
    let id = match &asker {
        Asker::Session(s) => Some(s.id.clone()),
        _ => None,
    };
    if asker == Asker::Person {
        return Ok((Own::default(), state, None));
    }
    let since = match &asker {
        Asker::Session(s) => own::edits(s).and_then(|e| e.started_ms),
        _ => None,
    };
    let daemon = gruntas_harness::daemon::dir(&env).ok();
    let others = own::others(daemon.as_deref(), gruntas_harness::log::sessions_dir(&env).ok().as_deref(), cwd, &me, since);
    let own = own::state(cwd, &asker, &others)?;
    if let Some(state) = &mut state {
        // What was committed in between was not told apart.
        if !state.at_head(cwd) {
            return Err("something was committed in this checkout while the task's snapshot was made: send the task again".into());
        }
        if let Some(only) = &own.only {
            state.keep(cwd, only).map_err(|e| format!("the task's snapshot was not made: {e}"))?;
        }
    }
    Ok((own, state, id))
}
