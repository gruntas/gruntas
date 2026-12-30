//! `gruntas host`: the per-user daemon sessions run in, so a session outlives
//! the terminal that started it (R-HOST-1). The daemon itself, its socket
//! and its protocol are `gruntas_harness::daemon`; this is the command line
//! around them.
//!
//! - `serve` (not listed): the daemon. The first `gruntas` that needs it
//!   (`gruntas -p --daemon`) starts it detached; a service runs it too.
//! - `task <id>` (not listed): the process of one delegated task, which
//!   outlives the daemon and the session that asked for it (OC07).
//! - `status`: now `gruntas server status` (`server`), the server record.
//! - `attach <session>`: follows a session in it as stream-json — the log,
//!   the turn so far, then live — until the running turn ends.
//! - `enable` / `disable`: now `gruntas server install` and `uninstall`;
//!   the systemd user unit or launchd agent is written here (R-HOST-2).

use super::{prompt, Ctx};
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_harness::daemon::{self, server, service};
use gruntas_harness::engine::EngineError;
use gruntas_harness::host::HostConfig;
use gruntas_harness::instances::Registry;
use gruntas_harness::{log, trust};
use serde_json::json;
use std::sync::Arc;

/// Where the daemon's stdout and stderr go: `host.log` in gruntas's home.
pub(super) fn log_path(ctx: &Ctx) -> Result<std::path::PathBuf, Error> {
    Ok(gruntas_api::home::dir(ctx.io.env)?.join("host.log"))
}

/// Starts the daemon, detached, from this very binary.
pub(super) fn spawner(ctx: &Ctx) -> Result<impl Fn() -> Result<Option<std::process::Child>, String> + Send + Sync + use<>, Error> {
    let exe = daemon::own_exe().map_err(|e| fail("host_unavailable", format!("gruntas cannot find its own binary to start the host daemon: {e}")))?;
    let log = log_path(ctx)?;
    Ok(move || daemon::spawn_detached(&exe, &["host", "serve"], &log).map(Some))
}

fn engine(e: EngineError) -> Error {
    prompt::engine_error(&e.code, &e.message, e.status)
}

/// What a daemon runs sessions with, the server's and a task's own alike.
struct Serving {
    factory: server::Factory,
    trusted: trust::Store,
    permissions: gruntas_harness::permissions::Config,
    sessions: std::path::PathBuf,
}

/// Every working directory's host made the way `gruntas -p`
/// makes its own, save what only a person at a terminal could answer. A
/// repository is trusted for a backend only when it is on the trusted
/// list — a daemon asks nobody — and a turn asks approval of the clients
/// following its session only when the client that ran it answers them;
/// a `gruntas -p` client's turn refuses what would be asked, as
/// in-process `-p` does.
fn serving(ctx: &mut Ctx, config: &serde_json::Value) -> Result<Serving, Error> {
    let home = Some(ctx.env("HOME")).filter(|h| !h.trim().is_empty()).map(std::path::PathBuf::from);
    let store = trust::Store::new(Some(super::providers::gruntas_dir()?.join(trust::FILE)), home);
    let trusted_store = store.clone();
    let trusted = store.clone();
    // config.json's rules and hooks are read again for every turn: the
    // daemon outlives an edit of them, and a deny rule added since holds.
    let permissions = gruntas_harness::permissions::Config { reread: true, ..prompt::permissions_config(ctx, config, Arc::new(move |root: &std::path::Path| trusted_store.trusts(root)), true) };
    let gate: trust::Gate = Arc::new(move |root: &std::path::Path| {
        if store.trusts(root) {
            return Ok(());
        }
        if let Some(why) = store.refuses(root) {
            return Err(trust::untrusted(root, &format!("It cannot be trusted for good: {why}. Run gruntas -p --trust there, in this process rather than the daemon, for one run.")));
        }
        Err(store.untrusted(root, "The host daemon asks nobody: run gruntas trust in that repository, then send the prompt again."))
    });
    let publisher = prompt::publisher(ctx);
    let sessions = log::sessions_dir(ctx.io.env)?;
    let credentials = super::providers::credentials_path()?;
    let env = gruntas_api::home::process_env;
    let (sessions_dir, turn_permissions) = (sessions.clone(), permissions.clone());
    let factory: server::Factory = Box::new(move |cwd: &std::path::Path, answers: bool| {
        // Read again for each directory's host: a provider connected since
        // the daemon started is one its next directory has.
        let config = prompt::config_json().map_err(|e| EngineError::new("bad_config", e.fix()))?;
        let instances = prompt::instances_from(&config).map_err(|e| EngineError::new("bad_config", e.fix()))?;
        Ok(HostConfig {
            sessions_dir: sessions_dir.clone(),
            cwd: cwd.to_path_buf(),
            registry: Registry::resolve(&instances, &env),
            gruntas_version: super::running_version(),
            pricer: prompt::pricer(&env),
            catalog: prompt::catalog(&env),
            credentials: credentials.clone(),
            trust: gate.clone(),
            publisher: Some(publisher.clone()),
            permissions: gruntas_harness::permissions::Config { approvals: answers, ..turn_permissions.clone() },
            agents: prompt::agents_config(&env),
            session: Default::default(),
        })
    });
    Ok(Serving { factory, trusted, permissions, sessions })
}

/// The daemon.
pub(super) fn serve(ctx: &mut Ctx) -> Result<(), Error> {
    let config = prompt::config_json()?;
    let socket = daemon::socket(ctx.io.env).map_err(|e| fail("host_unavailable", e))?;
    // What outlives a reboot is kept in gruntas's home, an older gruntas's
    // moved there once: before anything here reads or writes it, and never
    // under another daemon, which this one gives way to once it binds.
    if let (Some(dir), Ok(home)) = (socket.parent(), gruntas_api::home::dir(ctx.io.env))
        && std::os::unix::net::UnixStream::connect(&socket).is_err()
        && let Err(e) = daemon::lasting::keep_in(dir, &home)
    {
        eprintln!("gruntas: some of what this machine's sessions and chat keep is lost at the next reboot, and stays where it was: {e}");
    }
    let idle = daemon::idle_window(ctx.io.env, Some(&config)).map_err(|e| fail("bad_config", e))?;
    let websocket = daemon::websocket_addr(ctx.io.env, Some(&config)).map_err(|e| fail("bad_config", e))?;
    // Auto-upgrade (gruntas_api::autoupgrade): this binary's path captured
    // once, now, and never resolved again after a swap (R-AUP-11), with
    // whether auto-upgrade may run here at all (R-AUP-1); its first start
    // put on trial before the socket is bound (R-AUP-12); and the
    // check-and-stage supervisor on a thread of its own (R-AUP-4). Every
    // later use of this binary's path, in this process, is this one
    // (`daemon::own_exe`).
    let upgrade = match (daemon::capture_own_exe(), gruntas_api::home::dir(ctx.io.env)) {
        (Ok(exe), Ok(home)) => {
            let seams = super::upgrade::auto::seams(ctx.io.env);
            let supported = gruntas_api::autoupgrade::policy::supported(&seams.version, &exe, ctx.io.env);
            Some(daemon::upgrade::Options { exe, home, seams, supported })
        }
        _ => None,
    };
    // A daemon that says it is a service when no service manager started
    // it is the detached one.
    let run_mode = daemon::upgrade::trial::mode_here(daemon::upgrade::RunMode::of(Some(mode(ctx.io.env, idle))), ctx.io.env);
    if let Some(u) = &upgrade {
        daemon::upgrade::begin_trial(u, run_mode);
    }
    let _checker = upgrade.as_ref().and_then(|u| super::upgrade::auto::spawn_checker(u.clone()));
    let restarting = upgrade.clone();
    let Serving { factory, trusted, permissions, sessions } = serving(ctx, &config)?;
    // Automatic sync (R-SYNC-3): every session a turn starts in, bridged
    // as `gruntas sync host` would, by a supervisor on a thread of its own —
    // never this one, nor the daemon's. Its checks run per turn, so a
    // machine that does not sync (or has turned it off) builds nothing and
    // asks the network nothing (R-SYNC-1).
    // Each synced session holds descriptors of its own — its daemon
    // connection's two ends, its relay link, a direct listener, the
    // registry's connections — beside its own host's, and launchd starts a
    // daemon with a soft limit of 256 open files: fifty sessions need more
    // (ticket 98).
    raise_open_files(OPEN_FILES);
    let (turns_tx, turns_rx) = gruntas_harness::sync::auto::turn_hook();
    let bridged = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    // New machines asking for a pairing (R-EASE-5): the publisher hands each
    // refresh's requests to this, and the daemon tells clients its offer.
    let introduce_flags = ctx.f.clone();
    let introductions = gruntas_harness::sync::introduce::Introductions::new(Box::new(move || own_ctx(&introduce_flags, |ctx| super::pairing::introducer(ctx)).map_err(|e| (e.code(), gruntas_harness::sync::announce::words(&e)))));
    // People asking to join this person's workspace (R-ONB-34): an admin's
    // host opens the invite pairing and notifies its code.
    let joins_flags = ctx.f.clone();
    let joins = gruntas_harness::sync::join_requests::Joins::new(Box::new(move || own_ctx(&joins_flags, |ctx| super::people::answering_admin(ctx)).map_err(|e| gruntas_harness::sync::announce::words(&e))));
    // A new machine's wait to be added by link (the onboarding-link spec,
    // D14), held here while setup returns.
    super::add_link::serve(ctx.f.clone());
    // When this machine was last announced, shared by the announcement's
    // thread and the daemon's status (R-SRV-1).
    let announced = Arc::new(std::sync::atomic::AtomicI64::new(0));
    // When this daemon started, as `server.json` says: before its
    // announcement's thread, whose first word may come before the socket
    // is bound and is kept (`ServerState::started`).
    let begun = jiff::Timestamp::now().as_millisecond();
    // Its auto-upgrade, announced and logged as changes (R-AUP-17, R-AUP-18).
    // In the trial's mode: a "service" no service manager started is the
    // detached one.
    let shown = upgrade.clone().map(|opts| gruntas_harness::sync::upgrades::Source { opts, mode: daemon::upgrade::trial::mode_here(run_mode, ctx.io.env) });
    // Tasks from the person's other machines, each in a process of its own
    // (OC07): this daemon's end is not theirs.
    let tasks = match (daemon::own_exe(), gruntas_api::home::dir(ctx.io.env)) {
        (Ok(exe), Ok(home)) => Some(gruntas_harness::detached::Starter::new(exe, home)),
        _ => None,
    };
    let beside = Beside { introductions: Some(introductions.clone()), joins: Some(joins), announced: Some(announced.clone()), upgrade: shown, tasks: tasks.clone() };
    let auto = gruntas_harness::sync::auto::Supervisor::spawn(auto_sync(ctx, &socket, sessions.clone(), bridged.clone(), trusted, &permissions, beside), turns_rx);
    // Those an earlier daemon left running, and this one's, followed: one
    // that was killed is started again once, then said lost where it was
    // asked.
    if let (Some(s), Some(dir)) = (tasks, socket.parent()) {
        let flags = ctx.f.clone();
        gruntas_harness::detached::follow(s.clone(), dir.to_path_buf(), Box::new(move || own_ctx(&flags, super::backlog::settle)));
        // What sessions here delegated, followed when the gruntas-mcp that did
        // is gone, and each end said to the session that asked (OC08).
        let post = gruntas_harness::handles::Post::new(s.home.clone(), dir.to_path_buf(), sessions.clone(), super::running_version());
        gruntas_harness::handles::follow(s, post, Box::new(super::backlog::ends));
    }
    // The store's lists (central state D4): this daemon's handle on them,
    // connected at the first list change that needs it, off its thread.
    super::synced::install_store_lists(ctx);
    // Its list changes kept while the registry was not reached, and its
    // lists.json's one-time upload, sent from a thread of their own
    // (central state D17, D22).
    if let Some(dir) = socket.parent() {
        gruntas_harness::sync::list_outbox::keep_flushing(dir.to_path_buf());
    }
    // Where a plugin's usage windows go: the record rollover reads (R-KIT-7).
    let usage = gruntas_harness::usage::Usage::in_home(sessions.parent().unwrap_or(&sessions));
    // The accounts and ladder an attended launched session moves on by (D5),
    // and an unattended one is moved by (D4), read again each time.
    let accounts: server::Accounts = Arc::new(|| super::prompt::load_instances().map(|c| gruntas_harness::instances::Registry::resolve(&c, &gruntas_api::home::process_env)).map_err(|e| e.to_string()));
    // Its continuation on the other harness, as the launcher starts one.
    let cross_flags = ctx.f.clone();
    let cross: gruntas_harness::daemon::roll::Cross = Arc::new(move |step: &gruntas_harness::ladder::Step, from: &str, cwd: Option<&std::path::Path>| own_ctx(&cross_flags, |ctx| super::launcher::continue_in(ctx, step, from, cwd)).map_err(|e| gruntas_harness::sync::announce::words(&e)));
    // `server.json` (`daemon::state`): answering once its socket is bound,
    // loaded when the service manager started it; answering no longer once
    // it ends by itself. A crash leaves it answering, which is how a crash
    // is told. Only a daemon that serves writes it: one that finds another
    // already listening leaves that one's record alone. The newest start
    // writes it: a daemon handing over to the service ends after its
    // successor started, and ends no record but its own.
    let state_home = gruntas_api::home::dir(ctx.io.env).ok();
    let service = mode(ctx.io.env, idle) == "service";
    let bound = state_home.clone().map(|home| {
        let version = super::running_version();
        Box::new(move || daemon::state::note(&home, |s| s.started(std::process::id(), &version, service, begun))) as Box<dyn FnOnce() + Send>
    });
    // One at a time: a check stuck on a mount holds no more threads.
    let (checking, checked) = (std::sync::Mutex::new(()), accounts.clone());
    let minute = Arc::new(move || {
        // A check that panicked leaves nothing half done: the next goes on.
        let _one = match checking.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if let Err(e) = gruntas_harness::t3::sync(&gruntas_api::home::process_env, &*checked, gruntas_harness::t3::Act::Check) {
            eprintln!("T3 Code could not be kept on this machine's accounts: {e}");
        }
    });
    let served = server::run_to_end(server::Options { socket, idle, gruntas_version: super::running_version(), websocket, turns: Some(turns_tx), bridged: Some(bridged), introductions: Some(introductions), usage: Some(usage), accounts: Some(accounts), cross: Some(cross), mode: Some(mode(ctx.io.env, idle).into()), announced: Some(announced), upgrade, minute: Some(minute), bound, ..Default::default() }, factory).map_err(|e| fail("host_failed", e));
    // However the daemon ended — idle, `gruntas host stop`, a signal — each
    // bridge ends its stream and gives its lease back before the process
    // exits, rather than leaving it to lapse. The daemon's runtime is gone,
    // and its signal handlers with nothing reading them: SIGTERM and SIGINT
    // go back to their defaults, so a signal during the grace ends the
    // process at once — as a second one does while the daemon winds down —
    // the leases then left to lapse.
    // SAFETY: setting a disposition to SIG_DFL has no preconditions.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        libc::signal(libc::SIGINT, libc::SIG_DFL);
    }
    // An auto-upgrade's restart leaves the announcement up for the daemon
    // coming back to replace: the person's other machines never see this
    // one gone while it upgrades (D16).
    if matches!(served, Ok(daemon::upgrade::Ending::Restart(_))) {
        auto.stop_for_restart(gruntas_harness::host::SHUTDOWN_GRACE);
    } else {
        auto.stop(gruntas_harness::host::SHUTDOWN_GRACE);
    }
    // The daemon a service manager ran ended on a signal: the manager
    // stopped it (`systemctl --user stop`, `launchctl bootout`), which
    // restart-on-use restarts unless the person's own stop or no says
    // otherwise (D3, R-ONB2-10). Ended any other way (idle, asked, handed
    // over, an upgrade's restart), or run by none (the detached one, which
    // an upgrade's rollback may signal), it is down on purpose.
    let managed = service && daemon::upgrade::trial::mode_here(daemon::upgrade::RunMode::Service, ctx.io.env) == daemon::upgrade::RunMode::Service;
    let manager_stopped = managed && matches!(served, Ok(daemon::upgrade::Ending::Signalled));
    if let Some(home) = &state_home {
        daemon::state::note(home, |s| {
            if s.pid == Some(std::process::id()) {
                if manager_stopped {
                    s.stopped_by_manager();
                } else {
                    s.ended();
                }
            }
        });
    }
    let ended = served?;
    // Auto-upgrade's restart step, once nothing is left of the daemon, its
    // bridges' leases given back: the swap, and the daemon back on the new
    // binary by its mode. A code it answers is the one the process exits
    // with, for a service manager.
    if let Some(u) = &restarting {
        match daemon::upgrade::restart(u, run_mode, &ended) {
            Ok(Some(code)) => std::process::exit(code),
            Ok(None) => {}
            Err(e) => eprintln!("the restart onto the new release failed: {e}"),
        }
    }
    Ok(())
}

/// `gruntas host trial <dir> <started> [start]`: auto-upgrade's watcher of
/// a new version's first start, run from the last confirmed binary by
/// whoever recorded the trial (`daemon::upgrade::trial`). Not for people.
pub(super) fn trial(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (Some(dir), Some(started)) = (args.first(), args.get(1)) else {
        return Err(fail("bad_args", "a trial's watcher needs the binaries' directory and the trial's start: auto-upgrade runs it itself"));
    };
    let start = args.get(2).is_some_and(|a| a == "start");
    let seams = super::upgrade::auto::seams(ctx.io.env);
    let said = daemon::upgrade::trial::watch(std::path::Path::new(dir), started, start, &seams, ctx.io.env).map_err(|e| fail("host_failed", format!("auto-upgrade: {e}")))?;
    eprintln!("auto-upgrade: {said}");
    Ok(())
}

/// The open files the daemon asks for: room for well over fifty synced
/// sessions, and under macOS's own ceiling for a process (`OPEN_MAX`, 10240).
const OPEN_FILES: libc::rlim_t = 4096;

/// The soft limit on open files raised to `want`, or the hard limit when
/// that is lower; never lowered. One that cannot be raised is left: the
/// daemon runs as before.
fn raise_open_files(want: libc::rlim_t) {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `l` is a valid rlimit for getrlimit to fill and setrlimit to read.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) != 0 || l.rlim_cur >= want {
            return;
        }
        l.rlim_cur = want.min(l.rlim_max);
        libc::setrlimit(libc::RLIMIT_NOFILE, &l);
    }
}

/// How this daemon was started (R-SRV-1): by the service, whose file sets
/// `service::SERVICE_MARK`; to stay up, with no idle window; else on
/// demand, by the first gruntas that needed it.
pub(super) fn mode(env: &dyn Fn(&str) -> String, idle: Option<std::time::Duration>) -> &'static str {
    match (env(service::SERVICE_MARK).trim().is_empty(), idle) {
        (false, _) => "service",
        (true, None) => "started",
        (true, Some(_)) => "on_demand",
    }
}

/// `gruntas host task <id>`: the process of one task (OC07,
/// `gruntas_harness::detached`), which whoever wants the task run starts:
/// the server for another machine's, `gruntas_delegate` for one that runs
/// here. Not for people.
pub(super) fn task(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    use gruntas_harness::detached::{self, Work};
    let id = args.first().ok_or_else(|| fail("bad_args", "a task's process needs the task's id: gruntas starts it itself"))?;
    let home = gruntas_api::home::dir(ctx.io.env)?;
    let dir = detached::dir(&home, id).ok_or_else(|| fail("bad_args", format!("{id:?} is no task id")))?;
    let live = detached::claim(&dir).map_err(|e| fail("host_failed", e))?;
    // It was killed, and this process goes on with it (OC08).
    let back = detached::read(&dir).is_some_and(|r| r.back.is_some());
    detached::mine(&dir);
    let ran = match detached::take_work(&dir).map_err(|e| fail("host_failed", e))? {
        Work::Local(l) => super::delegate::run_task(ctx, &dir, l),
        work => hosted(ctx, &dir, work, back),
    };
    detached::winding_up();
    if let (true, Err(e)) = (back, &ran) {
        // The machine that sent it asks here what became of it.
        detached::lose(&dir, &format!("it was killed, and could not go on: {}", e.fix()));
    }
    live.end();
    ran
}

/// How long a finished child's worktree is waited for to go, which is once
/// its result is stored; and how long its bridge has to store and log it.
const RESULT_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const BRIDGE_WAIT: std::time::Duration = std::time::Duration::from_secs(150);

/// A task another machine sent, run to its end in this process: a daemon of
/// its own for the child's one session, on a socket of its own, the bridge
/// that syncs it, and the host's side of the task (`commands::run_detached`).
/// The server is not in it: it may stop, and another take its place. One
/// that was killed (`back`) goes on in the child's session, once there is
/// room for it, or is ended as another machine ended it (`comeback::sent`).
fn hosted(ctx: &mut Ctx, dir: &std::path::Path, work: gruntas_harness::detached::Work, back: bool) -> Result<(), Error> {
    use super::comeback::Sent;
    use gruntas_harness::{detached, detached::Work, sync::{auto, commands}};
    let lost = |e: String| fail("host_failed", e);
    let goes_on = match &work {
        Work::Run { task, .. } if back => Some(super::comeback::sent(dir, task, &log::sessions_dir(ctx.io.env)?).map_err(lost)?),
        _ => {
            detached::yield_memory();
            None
        }
    };
    let config = prompt::config_json()?;
    let server_dir = daemon::dir(ctx.io.env).map_err(|e| fail("host_unavailable", e))?;
    let socket = detached::socket(&server_dir, dir).map_err(|e| fail("host_unavailable", e))?;
    let Serving { factory, trusted, permissions, sessions } = serving(ctx, &config)?;
    raise_open_files(OPEN_FILES);
    let (turns_tx, turns_rx) = auto::turn_hook();
    let bridged = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let sync = |ctx: &Ctx| auto_sync(ctx, &socket, sessions.clone(), bridged.clone(), trusted.clone(), &permissions, Beside::default());
    if let Some(Sent::Away(stopped, done)) = &goes_on {
        let c = sync(ctx);
        let ended = c.announce.as_ref().ok_or_else(|| "this machine takes no tasks".to_string()).and_then(|o| commands::finish_away(&c, o, stopped, done));
        detached::drop_socket(&socket);
        return ended.map_err(lost);
    }
    // The bridge's side announces nothing: the server does.
    let bridges = auto::Supervisor::spawn(auto::Config { announce: None, ..sync(ctx) }, turns_rx);
    let usage = gruntas_harness::usage::Usage::in_home(sessions.parent().unwrap_or(&sessions));
    let options = server::Options { socket: socket.clone(), idle: None, gruntas_version: super::running_version(), turns: Some(turns_tx), bridged: Some(bridged.clone()), usage: Some(usage), mode: Some("task".into()), ..Default::default() };
    let served = std::thread::Builder::new().name("gruntas-task-daemon".into()).spawn(move || server::run(options, factory)).map_err(|e| fail("host_failed", e.to_string()))?;
    let up = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        if served.is_finished() || std::time::Instant::now() >= up {
            return Err(fail("host_failed", "the task's own daemon did not start"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = detached::update(dir, |r| r.socket = Some(socket.clone()));
    let c = sync(ctx);
    let mut ran = Ok(());
    if let Some(o) = &c.announce {
        match (goes_on, work) {
            // Its memory stays booked until its turn is over.
            (Some(Sent::Here(stopped, _room, prompt)), Work::Run { task, .. }) => ran = commands::resume_run(&c, o, &stopped, task, prompt).map_err(lost),
            (_, work) => commands::run_detached(&c, o, &server_dir, work, &|a| detached::keep_answer(dir, &a)),
        }
    }
    // The child's bridge stores its result once its turn is over, and its
    // worktree goes when that is done.
    let session = detached::read(dir).and_then(|r| r.session);
    if let Some(t) = session.and_then(|s| commands::read_task(&sessions, &s)) {
        let until = std::time::Instant::now() + RESULT_WAIT;
        while std::path::Path::new(&t.worktree).exists() && std::time::Instant::now() < until && !served.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    bridges.stop(BRIDGE_WAIT);
    // Its daemon ends as the server's does on a signal, its backends with it.
    detached::winding_up();
    if !served.is_finished() {
        // SAFETY: a signal to this very process, which its daemon handles.
        unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
    }
    let _ = served.join();
    detached::drop_socket(&socket);
    ran
}

/// What the server's announcement has beside the sync itself, and a task's
/// own process does without.
#[derive(Default)]
struct Beside {
    introductions: Option<Arc<gruntas_harness::sync::introduce::Introductions>>,
    joins: Option<Arc<gruntas_harness::sync::join_requests::Joins>>,
    announced: Option<Arc<std::sync::atomic::AtomicI64>>,
    upgrade: Option<gruntas_harness::sync::upgrades::Source>,
    tasks: Option<gruntas_harness::detached::Starter>,
}

/// The supervisor's config: the policy and whether sync is set up, read
/// again for every session (an edit of config.json, a `gruntas sync init`
/// since the daemon started, holds at the next turn), and each bridge's
/// options built as `gruntas sync host` builds them. And this host's
/// announcement of itself (R-HOST-3): its instances checked as `gruntas
/// status` checks them, their models from the models.dev cache, and the
/// repositories `trusted` lists. The sessions another device starts here
/// (R-HOST-4) run in the mode `permissions` give their directory.
fn auto_sync(ctx: &Ctx, socket: &std::path::Path, sessions: std::path::PathBuf, bridged: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>, trusted: trust::Store, permissions: &gruntas_harness::permissions::Config, beside: Beside) -> gruntas_harness::sync::auto::Config {
    use gruntas_harness::sync::{announce, auto};
    // A session another device starts here runs in the mode `gruntas -p`
    // would with no `--permission-mode` (R-HOST-4): the most specific
    // `defaultMode`, a repository's once it is trusted. No sandbox's
    // upgrade: a remote start never runs looser than the default.
    let mode_permissions = permissions.clone();
    let mode_for: announce::ModeFor = Box::new(move |cwd: &std::path::Path| prompt::resolve_mode(None, &mode_permissions, cwd).map(|(m, _)| m).map_err(|e| (e.code(), e.fix())));
    // A started session's repository settings as its worktree is made,
    // before its first turn (Direction D4): what it is held to.
    let pin_permissions = permissions.clone();
    let pin_for: announce::PinFor = Box::new(move |cwd: &std::path::Path| gruntas_harness::permissions::Policy::load(&pin_permissions, cwd).map(|p| p.pin()));
    let Beside { introductions, joins, announced, upgrade, tasks } = beside;
    let (f, f2, f3, f4) = (ctx.f.clone(), ctx.f.clone(), ctx.f.clone(), ctx.f.clone());
    let env = gruntas_api::home::process_env;
    let pin = ctx.env("GRUNTAS_TEST_POWER");
    auto::Config {
        socket: socket.to_path_buf(),
        sessions,
        version: super::running_version(),
        gruntas_home: gruntas_api::home::dir(ctx.io.env).ok(),
        // A config that does not read is an Err: sync is off, and the
        // error is recorded as why this machine is not seen.
        policy: Box::new(move || auto::policy(&env, Some(&prompt::config_json().map_err(|e| e.fix())?))),
        ready: Box::new(move || own_ctx(&f, |ctx| super::synced::ready(ctx)).map_err(|e| format!("{} ({})", e.fix(), e.code()))),
        build: Box::new(move |session: &str, cwd: &std::path::Path| {
            own_ctx(&f2, |ctx| {
                // The workspace as `gruntas sync host` run in the session's own
                // directory would take it — its repository's config.json
                // included — not as the daemon's `/` would. `GRUNTAS_TOKEN`
                // names the key outright, and no config is read for it.
                if ctx.env("GRUNTAS_TOKEN").is_empty() {
                    let pinned = crate::config::load(&cwd.display().to_string(), ctx.io.env, &ctx.f.workspace).map_err(|e| fail("bad_config", format!("{e}: fix the file or remove it; gruntas config show names every layer")))?;
                    ctx.f.workspace = pinned.workspace;
                }
                super::synced::options(ctx, session, cwd, None)
            })
            .map_err(|e| (e.code(), e.fix()))
        }),
        bridged,
        paid_pause: auto::PAID_PAUSE,
        lease_held_wait: auto::LEASE_HELD_WAIT,
        parked_recheck: auto::PARKED_RECHECK,
        announce: Some(announce::Options {
            every: announce::EVERY,
            ttl: announce::TTL,
            online_since_ms: jiff::Timestamp::now().as_millisecond(),
            keys: Box::new(move |fresh| own_ctx(&f3, |ctx| super::synced::announcer(ctx, fresh)).map_err(|e| announce::Refusal::from(&e))),
            // An instance list that does not read announces none.
            instances: Box::new(move || own_ctx(&f4, |ctx| super::status::reports(ctx)).map(|(_, registry, reports)| (registry, reports)).unwrap_or_default()),
            catalog: Box::new(move || std::fs::read(crate::pricing::cache_path(&env)?).ok()),
            trusted,
            mode_for,
            pin_for,
            take: take_up(ctx),
            introductions,
            joins,
            announced,
            on_battery: Box::new(move || super::power::power_unless_pinned(&pin) == super::power::Power::Battery),
            ledger: Some(prompt::pricer(&env)),
            upgrade,
            awake: true,
            wire: None,
            tailnet: std::sync::Arc::new(|| {
                use gruntas_harness::sync::tailscale;
                tailscale::status(&tailscale::socket(&gruntas_api::home::process_env)).ok().and_then(|s| s.tailnet())
            }),
            questions: None,
            tasks,
            memory: Box::new(announce::memory),
        }),
    }
}

/// How the daemon runs a take another device asks for (R-HAND-4): this
/// very binary's `gruntas sync take <session>` in the clone, detached, as the
/// person would run it here, its output to `takes/<session>.log` under
/// gruntas's home, made afresh for each take. None when either can't be
/// found: this host then takes none.
fn take_up(ctx: &Ctx) -> Option<gruntas_harness::sync::announce::TakeUp> {
    let exe = daemon::own_exe().ok()?;
    let dir = gruntas_api::home::dir(ctx.io.env).ok()?.join("takes");
    Some(Box::new(move |session: &str, cwd: &std::path::Path, from_log: bool| {
        use std::os::unix::fs::DirBuilderExt;
        use std::os::unix::fs::PermissionsExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("{} can't be made: {e}", dir.display()))?;
        // Its own only, as made, even when it was made looser before.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{} can't be made private: {e}", dir.display()))?;
        let log = dir.join(format!("{session}.log"));
        // An earlier take's line that it moved is never read as this one's.
        match std::fs::remove_file(&log) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} can't be replaced: {e}", log.display())),
        }
        // Its error as JSON whatever the config says: the daemon reads the fix.
        let args: &[&str] = if from_log { &["sync", "take", session, "--from-log", "--format", "json"] } else { &["sync", "take", session, "--format", "json"] };
        let child = daemon::spawn_detached_in(&exe, args, cwd, &log)?;
        Ok((child, log))
    }))
}

/// `body` run with a context of its own, for a call off the command's own
/// (the supervisor's, on its thread): the process's environment, no
/// stdout, and stderr the daemon's — `host.log` — so a line a bridge's
/// setup says (`no direct path …`) is kept there.
pub(super) fn own_ctx<R>(f: &super::flags::Flags, body: impl FnOnce(&mut Ctx) -> R) -> R {
    use super::Io;
    let (mut out, mut err) = (std::io::sink(), std::io::stderr());
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let mut io = Io { stdout: &mut out, stderr: &mut err, env: &env, tty: false, err_tty: false, stdin_tty: false };
    let mut ctx = Ctx { io: &mut io, f: f.clone(), format: Format::Json, colour: false, filter: None };
    body(&mut ctx)
}

pub(super) fn uptime(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        3600..86400 => format!("{}h{:02}m", s / 3600, s / 60 % 60),
        _ => format!("{}d{:02}h", s / 86400, s / 3600 % 24),
    }
}

/// `gruntas host stop`: the daemon asked to exit — refused while a turn runs.
/// The service's, its manager is told too, which would otherwise start it
/// again (D16: the service restarts after any exit it was not told of).
pub(super) fn stop(ctx: &mut Ctx) -> Result<(), Error> {
    let force = ctx.f.force;
    let stopped = stop_quiet(ctx, force)?;
    let summary = match stopped {
        Some(pid) => format!("the host daemon (pid {pid}) has stopped"),
        None => "no host daemon was running".to_string(),
    };
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, json!({ "stopped": stopped }), summary);
    }
    let _ = writeln!(ctx.io.stdout, "{summary}");
    Ok(())
}

/// `stop`, saying nothing: the pid that stopped, or none when none ran.
pub(super) fn stop_quiet(ctx: &mut Ctx, force: bool) -> Result<Option<u32>, Error> {
    let platform = service::Platform::here();
    // A service's daemon, with its service installed: a detached one (the
    // `@reboot` line's) says it is a service too, and has no manager.
    let managed = daemon::status(ctx.io.env, super::VERSION).ok().flatten().is_some_and(|d| d.mode.as_deref() == Some("service")) && service::path(platform, ctx.io.env).is_ok_and(|p| p.is_file());
    let stopped = daemon::stop(ctx.io.env, super::VERSION, force).map_err(engine)?;
    if managed && stopped.is_some() {
        // SAFETY: getuid has no preconditions and cannot fail.
        let c = service::stop(platform, unsafe { libc::getuid() });
        let failed = match service::output(&c, ctx.io.env) {
            Ok(o) if o.status.success() => None,
            Ok(o) => Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Some(e.to_string()),
        };
        if let Some(why) = failed {
            let _ = writeln!(ctx.io.stderr, "{} failed, so the service may start the server again: {why}", c.join(" "));
        }
    }
    Ok(stopped)
}

/// Every frame of the session as stream-json, until its running turn ends.
pub(super) fn attach(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [session] = args else {
        return Err(fail("bad_args", "gruntas sessions attach takes one session id: the sessionId a result names"));
    };
    daemon::attach(ctx.io.env, super::VERSION, session, ctx.io.stdout).map_err(engine)
}

/// What became of a daemon gruntas started on demand when the service was
/// installed (R-SRV-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Handed {
    /// Stopped, for the service to start at once: its pid.
    Stopped(u32),
    /// Running a turn: told to start the service once its turns finish.
    Pending(u32),
    /// Running a turn, and of a release that cannot hand over: the service
    /// starts at the next boot or login, or with `install` once it ends.
    Stale,
    /// Gone before it could be told: nothing holds the socket, so the
    /// service starts now.
    Gone,
}

/// What `install` made of a daemon gruntas started, from whether the
/// service was already active, what the forced stop answered and what the
/// handover answered — each none when it was not tried. None: no daemon
/// of gruntas's ran, or the one that runs is the service's.
pub(super) fn takeover(active: bool, stop: Option<Result<Option<u32>, EngineError>>, hand: Option<Result<Option<u32>, EngineError>>) -> Result<Option<Handed>, EngineError> {
    if active {
        return Ok(None);
    }
    match (stop, hand) {
        (_, Some(Ok(Some(pid)))) => Ok(Some(Handed::Pending(pid))),
        (_, Some(Ok(None))) => Ok(Some(Handed::Gone)),
        // D9: install never refuses because the person is working.
        (_, Some(Err(e))) if e.code == "host_stale" => Ok(Some(Handed::Stale)),
        (_, Some(Err(e))) | (Some(Err(e)), None) => Err(e),
        (Some(Ok(pid)), None) => Ok(pid.map(Handed::Stopped)),
        (None, None) => Ok(None),
    }
}

/// A forced stop refused because a turn runs: the daemon is told to hand
/// over instead.
fn busy(stop: &Option<Result<Option<u32>, EngineError>>) -> bool {
    matches!(stop, Some(Err(e)) if e.code == "host_busy")
}

/// What `gruntas server install` does, without saying so: the service
/// file, and what became of a daemon gruntas started. The join's and first
/// run's offers run it inside their own answer.
pub(super) fn set_service(ctx: &mut Ctx, on: bool) -> Result<(std::path::PathBuf, Option<Handed>), Error> {
    apply_service(ctx, on, false, false)
}

/// `install` (`on`): the service file written when it differs, then each
/// command still missing (`service::install`), each said first when `say`.
/// `uninstall`: stopped, then its file removed; linger is left alone.
pub(super) fn apply_service(ctx: &mut Ctx, on: bool, login: bool, say: bool) -> Result<(std::path::PathBuf, Option<Handed>), Error> {
    let platform = service::Platform::here();
    let file = service::path(platform, ctx.io.env).map_err(|e| fail("no_home", e))?;
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let said = |ctx: &mut Ctx, c: &[String]| {
        super::journey::record(super::journey::Event::Command(&c.join(" ")));
        if say {
            let out: &mut dyn std::io::Write = if ctx.format == Format::Human { &mut *ctx.io.stdout } else { &mut *ctx.io.stderr };
            let _ = writeln!(out, "$ {}", c.join(" "));
        }
    };
    if !on {
        // A daemon told to hand over would start a service that is gone.
        let _ = daemon::cancel_handover(ctx.io.env, super::VERSION);
        for c in service::uninstall(platform, &file, uid) {
            said(ctx, &c);
            // Stopping one that is not loaded is no failure: it is stopped.
            let _ = service::output(&c, ctx.io.env);
        }
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(fail("write_failed", format!("{} could not be removed: {e}", file.display()))),
            _ => {}
        }
        return Ok((file, None));
    }
    let exe = daemon::own_exe().map_err(|e| fail("host_unavailable", format!("gruntas cannot find its own binary: {e}")))?;
    let path = server_path(ctx);
    let outer = ctx.io.env;
    let env = move |k: &str| if k == "PATH" { path.clone() } else { outer(k) };
    let text = service::render(platform, &exe, &log_path(ctx)?, &env, login);
    let user = user_name(ctx);
    let active = ran(ctx.io.env, &service::active(platform, uid));
    // A daemon started on demand holds the socket the service would bind,
    // and a service that cannot bind fails its restarts. One running a turn
    // is never interrupted: the service is only enabled, and the daemon
    // starts it once its turns finish (R-SRV-6). One the service runs is
    // the service's own.
    let mut held = !active && daemon::status(ctx.io.env, super::VERSION).ok().flatten().is_some_and(|s| s.sessions.iter().any(|x| x.running));
    let mut found = service::Found {
        text: std::fs::read_to_string(&file).ok(),
        enabled: ran(ctx.io.env, &service::enabled(platform, uid)),
        active,
        linger: (platform == service::Platform::Systemd && !login).then(|| lingers(&user)).flatten(),
        held,
    };
    let mut plan = service::install(platform, &file, uid, &user, login, &text, &found);
    if plan.write {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail("write_failed", format!("{} could not be made: {e}", dir.display())))?;
        }
        std::fs::write(&file, text.as_str()).map_err(|e| fail("write_failed", format!("{} could not be written: {e}", file.display())))?;
    }
    // An idle one is let go once the file is written. Forced: an open
    // client reconnects to the service's daemon. A turn that started since
    // the check refuses it, and the daemon hands over instead.
    let stop = (!active && !held).then(|| daemon::stop(ctx.io.env, super::VERSION, true));
    if busy(&stop) {
        held = true;
        found.held = true;
        plan = service::install(platform, &file, uid, &user, login, &text, &found);
    }
    // A loaded agent whose file changed only in what it does not reload
    // for (its PATH): said, since the change waits for its next load.
    if say && platform == service::Platform::Launchd && active && plan.write && plan.steps.is_empty() {
        let out: &mut dyn std::io::Write = if ctx.format == Format::Human { &mut *ctx.io.stdout } else { &mut *ctx.io.stderr };
        let _ = writeln!(out, "the server's PATH is updated: it applies when the agent next loads (gruntas server uninstall, then gruntas server install, applies it now)");
    }
    for step in plan.steps {
        let c = &step.argv;
        said(ctx, c);
        match service::output(c, ctx.io.env) {
            Ok(o) if o.status.success() => {}
            Ok(_) | Err(_) if !step.needed => {}
            Ok(o) => return Err(fail("service_failed", format!("{} failed: {}. {} is written. Fix that, then run gruntas server install", c.join(" "), String::from_utf8_lossy(&o.stderr).trim(), file.display()))),
            Err(e) => return Err(fail("service_failed", format!("{} could not run: {e}, {} is written; start it with your service manager", c.join(" "), file.display()))),
        }
    }
    let hand = held.then(|| daemon::hand_over(ctx.io.env, super::VERSION));
    let handed = takeover(active, stop, hand).map_err(engine)?;
    if handed == Some(Handed::Gone) {
        let start = service::handover_start(platform, &file, uid);
        said(ctx, &start);
        let _ = service::output(&start, ctx.io.env);
    }
    if plan.starts || handed == Some(Handed::Gone) {
        up(ctx.io.env, platform, uid, &file)?;
    }
    Ok((file, handed))
}

/// The server's `PATH` (D2): the login shell's, read within 5 seconds, merged
/// with the harness directories; this process's own when the shell says none.
fn server_path(ctx: &Ctx) -> String {
    let shell = ctx.env("SHELL");
    let said = (!shell.is_empty() && std::path::Path::new(&shell).is_absolute()).then(|| login_shell_path(&shell)).flatten();
    service::merged_path(said.as_deref(), &ctx.env("PATH"), &ctx.env("HOME"))
}

/// `$SHELL -lc 'printf %s "$PATH"'`, its last line; None when it fails or takes
/// more than 5 seconds (it is then killed).
fn login_shell_path(shell: &str) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(shell).args(["-lc", "printf %s \"$PATH\""]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    // Read on a thread, waited for within the same 5 seconds: a profile that
    // leaves a background process holding stdout never ends the read.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let text = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).ok()?;
    status.success().then(|| text.lines().last().unwrap_or("").trim().to_string()).filter(|p| p.starts_with('/'))
}

/// Setup's server step (D2, R-ONB-9): climbs `service::climb`'s ladder,
/// asking nothing, and says which rung held. The service's rung holds once
/// its server answers (`server_on::bring_up`, R-ONB2-2). `sudo` is tried
/// only with a `person` at the terminal: no unattended install runs it.
pub(super) fn keep_on(ctx: &mut Ctx, person: bool) -> service::Reached {
    let user = user_name(ctx);
    let systemd = service::Platform::here() == service::Platform::Systemd;
    let mut up = false;
    service::climb(&user, |rung| match rung {
        service::Rung::Linger => {
            up = match super::server_on::bring_up(ctx, false) {
                Ok(()) => true,
                Err(e) => {
                    ctx.warn(&format!("the server's service did not start: {}", e.fix()));
                    false
                }
            };
            // A launchd agent has no linger: it starts at login.
            up && (!systemd || lingers(&user) == Some(true))
        }
        service::Rung::SudoLinger => {
            let c = service::sudo_linger(&user);
            person && up && systemd && ran(ctx.io.env, &c) && lingers(&user) == Some(true)
        }
        service::Rung::Detached => detach(ctx, up),
    })
}

/// Whether the person's crontab has the `@reboot` line setup adds (the
/// ladder's last rung).
pub(super) fn detached_on(env: &dyn Fn(&str) -> String) -> bool {
    let Ok(crontab) = service::allowed(&["crontab".to_string()], env) else { return false };
    std::process::Command::new(crontab).arg("-l").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success() && service::cron_without(&String::from_utf8_lossy(&o.stdout)).is_some())
}

/// `setup remove`: the `@reboot` line setup added, and the detached server it
/// started. Nothing to do where there is neither.
pub(super) fn remove_detached(ctx: &Ctx) {
    use std::io::Write;
    let Ok(crontab) = service::allowed(&["crontab".to_string()], ctx.io.env) else { return };
    let list = std::process::Command::new(&crontab).arg("-l").stdin(std::process::Stdio::null()).output();
    if let Ok(o) = list
        && o.status.success()
        && let Some(text) = service::cron_without(&String::from_utf8_lossy(&o.stdout))
        && let Ok(mut child) = std::process::Command::new(&crontab).arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    {
        if let Some(mut i) = child.stdin.take() {
            let _ = i.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
    // Only a server that was left running outside a service is stopped here.
    if !ran(ctx.io.env, &service::active(service::Platform::here(), unsafe { libc::getuid() })) {
        let _ = daemon::stop(ctx.io.env, super::VERSION, false);
    }
}

/// The last rung: the service (when one is up) taken away, one `@reboot`
/// line in the person's crontab, and a server started `setsid`.
fn detach(ctx: &mut Ctx, service_up: bool) -> bool {
    let Ok(exe) = daemon::own_exe() else { return false };
    let Ok(log) = log_path(ctx) else { return false };
    let path = server_path(ctx);
    let outer = ctx.io.env;
    let env = move |k: &str| if k == "PATH" { path.clone() } else { outer(k) };
    let Some(line) = service::cron_line(&exe, &env) else { return false };
    // Another home's gruntas has no business in the account's crontab, nor
    // in starting a server outside it (`service::allowed`).
    let Ok(crontab) = service::allowed(&["crontab".to_string()], ctx.io.env) else { return false };
    let list = std::process::Command::new(&crontab).arg("-l").stdin(std::process::Stdio::null()).output();
    let existing = match list {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(o) if String::from_utf8_lossy(&o.stderr).contains("no crontab") => String::new(),
        _ => return false,
    };
    // A service file left by a start that failed is taken away too: the unit
    // and the detached server would fight over the socket at the next login.
    let had_unit = service_up || service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file());
    if had_unit {
        let _ = apply_service(ctx, false, false, false);
    }
    let write = |text: &str| {
        use std::io::Write;
        let Ok(mut child) = std::process::Command::new(&crontab).arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else { return false };
        let wrote = child.stdin.take().is_some_and(|mut i| i.write_all(text.as_bytes()).is_ok());
        child.wait().is_ok_and(|s| s.success()) && wrote
    };
    let fail = |ctx: &mut Ctx, crontab_changed: bool| {
        if crontab_changed {
            write(&existing);
        }
        if service_up {
            let _ = set_service(ctx, true);
        }
        false
    };
    let added = service::cron_with(&existing, &line);
    if let Some(text) = &added
        && !write(text)
    {
        return fail(ctx, false);
    }
    let argv = service::detached(&exe, &env);
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    if daemon::spawn_detached(std::path::Path::new("/usr/bin/env"), &args, &log).is_err() {
        return fail(ctx, added.is_some());
    }
    // Started is not up: it exits at once when it cannot take the socket.
    let _waited = super::journey::waiting();
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if daemon::status(ctx.io.env, super::VERSION).ok().flatten().is_some() {
            return true;
        }
    }
    fail(ctx, added.is_some())
}

/// This user's login name, as `loginctl` takes it: the password database's,
/// else `$USER`.
pub(super) fn user_name(ctx: &Ctx) -> String {
    // SAFETY: getpwuid returns null or a record valid until the next call,
    // read at once and copied.
    let name = unsafe {
        let pw = libc::getpwuid(libc::getuid());
        (!pw.is_null()).then(|| std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned())
    };
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| ctx.env("USER"))
}

/// Whether `user` lingers, as `loginctl` says; None when it does not say.
pub(super) fn lingers(user: &str) -> Option<bool> {
    let c = service::linger_query(user);
    let o = std::process::Command::new(&c[0]).args(&c[1..]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    service::linger(&String::from_utf8_lossy(&o.stdout))
}

/// Whether a service manager's command succeeds.
pub(super) fn ran(env: &dyn Fn(&str) -> String, c: &[String]) -> bool {
    service::output(c, env).is_ok_and(|o| o.status.success())
}

/// Whether the service is up: asked a second after it was started, and
/// again up to three seconds in, since a unit that cannot run is started,
/// then fails.
fn up(env: &dyn Fn(&str) -> String, platform: service::Platform, uid: u32, file: &std::path::Path) -> Result<(), Error> {
    let _waited = super::journey::waiting();
    let c = service::active(platform, uid);
    let mut last = String::new();
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        match service::output(&c, env) {
            Ok(o) if o.status.success() => return Ok(()),
            Ok(o) => last = String::from_utf8_lossy(&o.stdout).trim().to_string() + String::from_utf8_lossy(&o.stderr).trim(),
            Err(e) => last = e.to_string(),
        }
    }
    Err(fail("service_failed", format!("the service did not stay up ({}: {last}), {} is written; its log is ~/.gruntas/host.log, or journalctl --user -u {}", c.join(" "), file.display(), service::UNIT)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: &str) -> EngineError {
        EngineError::new(code, "the daemon said no")
    }

    /// R-SRV-6, D9: what install makes of a daemon gruntas started — an
    /// idle one stopped at once (SV02), one running a turn told to hand
    /// over, and one too old to be told left to the next boot, never a
    /// refusal.
    #[test]
    fn r_srv_6_install_hands_over_a_busy_daemon_and_never_refuses_for_a_turn() {
        // The service's own daemon, or none: nothing to do.
        assert_eq!(takeover(true, None, None).unwrap(), None);
        assert_eq!(takeover(false, Some(Ok(None)), None).unwrap(), None);
        // Idle: stopped, for the service to start at once.
        assert_eq!(takeover(false, Some(Ok(Some(41))), None).unwrap(), Some(Handed::Stopped(41)));
        // Running a turn, found by the check or by the stop it refused.
        assert_eq!(takeover(false, None, Some(Ok(Some(41)))).unwrap(), Some(Handed::Pending(41)));
        assert!(busy(&Some(Err(refused("host_busy")))) && !busy(&Some(Ok(Some(41)))) && !busy(&None));
        assert_eq!(takeover(false, Some(Err(refused("host_busy"))), Some(Ok(Some(41)))).unwrap(), Some(Handed::Pending(41)));
        // Gone before it was told: the service starts now.
        assert_eq!(takeover(false, None, Some(Ok(None))).unwrap(), Some(Handed::Gone));
        // Of an earlier release: enabled, and it exits 0.
        assert_eq!(takeover(false, None, Some(Err(refused("host_stale")))).unwrap(), Some(Handed::Stale));
        // Anything else fails as it says.
        assert_eq!(takeover(false, None, Some(Err(refused("host_unavailable")))).unwrap_err().code, "host_unavailable");
        assert_eq!(takeover(false, Some(Err(refused("host_unavailable"))), None).unwrap_err().code, "host_unavailable");
    }
}
