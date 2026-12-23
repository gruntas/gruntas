//! The server on, on every install path (Onboarding A's D2, D3; R-ONB2-1,
//! R-ONB2-2): what setup, way A's new machine and every other command do
//! so the person's machines keep serving.
//!
//! - Setup starts it unasked on the person's own machines, at a terminal
//!   or not (`setup_lines`). Its edge cases, root, a container or no
//!   service manager (`edge`), ask at a terminal and start nothing
//!   unattended, saying how in one line; either no is the person's
//!   "declined". CI and the GitHub Action start nothing and record nothing
//!   (`exempt`); the lean build has no server at all.
//! - "Installed" is loaded and answering: setup waits until the server
//!   answers, registering the service again while it does not, for up to
//!   `UP_WITHIN` (`bring_up`), and prints ✓ only then.
//! - Restart on use (`on_use`): any command finds a server that died
//!   unasked (`server.json` says it answers, and no such process is), or
//!   that its service manager stopped (`managerStopped`), and starts it
//!   again, unless the person turned it off or declined it, or an
//!   exemption applies; at most `BACKOFF_MAX` times in `BACKOFF_WINDOW_MS`.
//!   One that is refused is said (`down`): macOS's sandbox (Seatbelt) denies
//!   `launchctl bootstrap` its `job-creation`, which even a profile that
//!   allows everything by default does not grant, and a sandbox's command
//!   may not write `server.json`.

use super::Ctx;
use gruntas_api::{Error, fail};
use gruntas_harness::daemon::state::{self as server_state, ServerState};
use gruntas_harness::daemon::{self, service};
use std::time::{Duration, Instant};

/// How long setup waits for the server to answer: R-ONB2-2's 30 s (assumed).
const UP_WITHIN: Duration = Duration::from_secs(30);

/// D3's backoff: a server that keeps crashing is restarted at most this
/// many times in `BACKOFF_WINDOW_MS`.
const BACKOFF_MAX: usize = 3;
const BACKOFF_WINDOW_MS: i64 = 10 * 60_000;

/// A restart this recent is still coming up: the next command leaves it to.
const RESTARTING_MS: i64 = server_state::GRACE_MS;

/// D2's edge cases: setup asks before it starts the server here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Root,
    Container,
    NoServiceManager,
}

impl Edge {
    /// The line said when nothing was started, before the command on its own.
    fn not_started(self) -> &'static str {
        match self {
            Edge::Root => "! The server is not started for root. To start it here:",
            Edge::Container => "! The server is not started in a container. To start it here:",
            Edge::NoServiceManager => {
                "! The server is not started, no service manager here. To start it:"
            }
        }
    }

    /// The command that starts it: the service installed, or with no
    /// service manager to install it in, a server that runs until stopped.
    fn command(self) -> &'static str {
        match self {
            Edge::NoServiceManager => "gruntas server start",
            _ => "gruntas server install",
        }
    }
}

/// D2's exemptions: CI and the GitHub Action start nothing.
pub(super) fn exempt(ctx: &Ctx) -> bool {
    super::in_ci(ctx)
}

/// The edge case this machine is, if any. A debug build's
/// `GRUNTAS_TEST_ROOT` and `GRUNTAS_TEST_CONTAINER` (`1` or `0`) stand in
/// for what the machine says.
pub(super) fn edge(ctx: &Ctx) -> Option<Edge> {
    let seam = |k: &str| {
        Some(ctx.env(k))
            .filter(|v| cfg!(debug_assertions) && !v.is_empty())
            .map(|v| gruntas_api::truthy(&v))
    };
    // SAFETY: geteuid has no preconditions and cannot fail.
    if seam("GRUNTAS_TEST_ROOT").unwrap_or_else(|| unsafe { libc::geteuid() } == 0) {
        return Some(Edge::Root);
    }
    if seam("GRUNTAS_TEST_CONTAINER").unwrap_or_else(|| in_container(ctx)) {
        return Some(Edge::Container);
    }
    no_manager(ctx).then_some(Edge::NoServiceManager)
}

/// Whether nothing here can keep the server on: macOS always has launchd;
/// Linux has a systemd user unit, or cron. Asked apart from `edge`, which
/// names root or a container first, and a container seldom has either.
fn no_manager(ctx: &Ctx) -> bool {
    cfg!(target_os = "linux") && !on_path(ctx, "systemctl") && !on_path(ctx, "crontab")
}

/// What starts a server that does not run here (`Ready.start`): `start` one
/// the person stopped, or with nothing to keep it on; `status` says why an
/// installed one does not answer; else `install`.
pub(super) fn starts_with(ctx: &Ctx) -> &'static str {
    let stopped = gruntas_api::home::dir(ctx.io.env)
        .ok()
        .and_then(|h| server_state::read(&h))
        .is_some_and(|s| s.off == Some(server_state::Off::Stopped));
    let installed = service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file());
    match (stopped || no_manager(ctx), installed) {
        (true, _) => "start",
        (_, true) => "status",
        _ => "install",
    }
}

/// Docker's and Podman's marks, and the `container` variable they and
/// systemd-nspawn set.
fn in_container(ctx: &Ctx) -> bool {
    std::path::Path::new("/.dockerenv").exists()
        || std::path::Path::new("/run/.containerenv").exists()
        || !ctx.env("container").is_empty()
}

fn on_path(ctx: &Ctx, bin: &str) -> bool {
    ctx.env("PATH")
        .split(':')
        .filter(|d| !d.is_empty())
        .any(|d| std::path::Path::new(d).join(bin).is_file())
}

/// Whether a server answers on this machine's socket now.
pub(super) fn answering(ctx: &Ctx) -> bool {
    daemon::status(ctx.io.env, super::VERSION)
        .ok()
        .flatten()
        .is_some()
}

/// The answering server's mode (`service`, `started`, `on_demand`), if one
/// answers.
fn answering_mode(ctx: &Ctx) -> Option<Option<String>> {
    daemon::status(ctx.io.env, super::VERSION)
        .ok()
        .flatten()
        .map(|d| d.mode)
}

/// Whether one answers by `until`, asked every 200 ms.
fn answers_by(ctx: &Ctx, until: Instant) -> bool {
    let _waited = super::journey::waiting();
    loop {
        if answering(ctx) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Whether the service manager has the service loaded: systemd's
/// `is-enabled`, launchd's `print`.
pub(super) fn loaded(ctx: &Ctx) -> bool {
    super::host::ran(
        ctx.io.env,
        &service::enabled(service::Platform::here(), uid()),
    )
}

/// `server.json` changed by the CLI; unwritten is said in the daemon's way,
/// never a failure of the command.
fn note(ctx: &Ctx, f: impl FnOnce(&mut ServerState)) {
    if let Ok(home) = gruntas_api::home::dir(ctx.io.env) {
        server_state::note(&home, f);
    }
}

/// `loaded` in `server.json`, as the service manager answers it now.
pub(super) fn note_loaded(ctx: &Ctx) -> bool {
    let loaded = loaded(ctx);
    note(ctx, |s| s.loaded = Some(loaded));
    loaded
}

/// The service registered with its manager again and started
/// (`service::register`), each command run quietly; the first that fails
/// is the error. For a service the manager has not loaded: a second
/// bootstrap of a loaded launchd agent fails.
pub(super) fn register(ctx: &Ctx) -> Result<(), Error> {
    let platform = service::Platform::here();
    let file = service::path(platform, ctx.io.env).map_err(|e| fail("no_home", e))?;
    for c in service::register(platform, &file, uid()) {
        super::journey::record(super::journey::Event::Command(&c.join(" ")));
        match service::output(&c, ctx.io.env) {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                return Err(fail(
                    "service_failed",
                    format!(
                        "{} failed: {}",
                        c.join(" "),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ),
                ));
            }
            Err(e) => {
                return Err(fail(
                    "service_failed",
                    format!("{} could not run: {e}", c.join(" ")),
                ));
            }
        }
    }
    Ok(())
}

/// R-ONB2-2: the service installed and started (`host::apply_service`;
/// `login`, a unit that starts at login, as `server install --login` left it), then
/// waited for until its server answers. One that fails to start, or does
/// not answer, is registered again, until `UP_WITHIN`; a launchd agent
/// that is loaded is left to come up, since booting it out would cut a
/// slow first start short. `loaded` is noted either way.
pub(super) fn bring_up(ctx: &mut Ctx, login: bool) -> Result<(), Error> {
    let deadline = Instant::now() + UP_WITHIN;
    let mut tried = super::host::apply_service(ctx, true, login, false).map(|_| ());
    loop {
        let wait = (Instant::now() + Duration::from_secs(5)).min(deadline);
        if tried.is_ok() && answers_by(ctx, wait) {
            note_loaded(ctx);
            return Ok(());
        }
        if Instant::now() >= deadline {
            note_loaded(ctx);
            return Err(tried.err().unwrap_or_else(|| {
                fail(
                    "service_failed",
                    format!("the server did not answer within {} s", UP_WITHIN.as_secs()),
                )
            }));
        }
        std::thread::sleep(Duration::from_secs(1));
        if service::Platform::here() == service::Platform::Launchd && loaded(ctx) {
            tried = Ok(());
            continue;
        }
        tried = register(ctx);
    }
}

/// How setup's server step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Started now, and answering.
    Started,
    /// Installed, loaded and answering already.
    Running,
    /// Not started: declined, now or before, or exempt.
    NotStarted,
    /// It did not answer: the next setup tries again.
    Failed,
}

/// Setup's server step (D2, D3), with a person at the terminal or not: how
/// it ended, and the lines it says. At a terminal an edge case's question
/// is asked here, a yes/no that is no by default (CLI language D3, D4);
/// Esc or Ctrl-C at it is the error, and nothing is recorded.
pub(super) fn setup_lines(ctx: &mut Ctx, person: bool) -> Result<(Outcome, Vec<String>), Error> {
    if exempt(ctx) || super::server::declined() {
        return Ok((Outcome::NotStarted, Vec::new()));
    }
    // Started before: by the service, loaded; by the `@reboot` line the
    // ladder's last rung left (`host::detached_on`); or, on an edge case,
    // by its yes: a server with no idle exit (`started`), which the case
    // would otherwise ask about again, or decline. Anywhere else a
    // `started` server (`gruntas server start` with no service) is handed
    // to the service by the climb, so it starts at login too.
    let installed = service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file());
    let mode = answering_mode(ctx);
    let running = match &mode {
        None => false,
        Some(_) if installed => note_loaded(ctx),
        Some(m) => {
            super::host::detached_on(ctx.io.env)
                || (m.as_deref() == Some("started") && edge(ctx).is_some())
        }
    };
    if running {
        return Ok((Outcome::Running, vec!["✓ Running in the background".into()]));
    }
    // The person's stop holds against setup off a terminal, an agent's or an
    // upgrade's (D3); their own setup at the terminal starts it again.
    let stopped = gruntas_api::home::dir(ctx.io.env)
        .ok()
        .and_then(|h| server_state::read(&h))
        .is_some_and(|s| s.off == Some(server_state::Off::Stopped));
    if stopped && !person {
        return Ok((
            Outcome::NotStarted,
            vec![
                "! The server is stopped, as you left it. To start it:".into(),
                "  gruntas server start".into(),
            ],
        ));
    }
    let edge = edge(ctx);
    // A question cancelled leaves the person's stop as it was.
    let yes = match edge {
        Some(_) => person && super::input::confirm(ctx, &question(), None)?,
        None => true,
    };
    if stopped {
        note(ctx, |s| {
            s.off = s.off.filter(|o| *o != server_state::Off::Stopped)
        });
    }
    if let Some(edge) = edge {
        if !yes {
            // Off a terminal, never a decline while a server answers.
            if (person || mode.is_none())
                && let Err(e) = super::server::decline(true)
            {
                ctx.warn(&format!(
                    "Could not keep the no, the next setup asks again: {}",
                    e.fix()
                ));
            }
            // The person who said no knows; off a terminal, say how.
            let lines = if person {
                Vec::new()
            } else {
                vec![edge.not_started().into(), format!("  {}", edge.command())]
            };
            return Ok((Outcome::NotStarted, lines));
        }
        // Nothing to keep it on (root or a container has seldom either): a
        // server that runs until stopped.
        if no_manager(ctx) {
            return Ok(stayed(ctx));
        }
    }
    let reached = super::host::keep_on(ctx, person);
    super::plugins::note_installed(ctx, "server", true);
    if answering(ctx) {
        return Ok((Outcome::Started, reached.lines(person)));
    }
    // A yes the service manager could not honour: one that runs until
    // stopped, with no unit the failed climb left beside it (the next setup
    // would read that unit as the server, not loaded).
    if edge.is_some() {
        let _ = super::host::apply_service(ctx, false, false, false);
        return Ok(stayed(ctx));
    }
    Ok((
        Outcome::Failed,
        vec![
            "✗ The server did not start. To see why:".into(),
            "  gruntas server status".into(),
        ],
    ))
}

/// The edge case's question (D2): no by default, and safe to default, so
/// with no one to ask it is a no (CLI language D4).
pub(super) fn question() -> crate::output::problem::Question {
    crate::output::problem::Question::yes_no("start_server", "Start the gruntas server here?")
        .safe_default("n")
}

/// An edge case's yes with nothing to keep the server on: `stay`, said.
fn stayed(ctx: &Ctx) -> (Outcome, Vec<String>) {
    match stay(ctx) {
        Ok(()) => (
            Outcome::Started,
            vec!["✓ Running in the background, until it stops".into()],
        ),
        Err(e) => (
            Outcome::Failed,
            vec![format!("✗ The server did not start: {}", e.fix())],
        ),
    }
}

/// D3's restart on use: before a command runs, a server that died unasked,
/// or that its service manager stopped, is started again through its service manager, which is not waited for.
/// Not for `server`, `host` and `enrol`, which see to the server
/// themselves, nor `setup`, which starts it.
///
/// A restart refused, as a sandbox refuses it, is said in one line, except
/// by `doctor`, which reports on the server itself, and where the server
/// may well be up (`surely_down`). One its service manager refused started
/// nothing, so it counts towards neither the backoff nor the wait for one
/// coming up: the next command outside the sandbox starts the server at once.
pub(super) fn on_use(ctx: &mut Ctx, words: &[String]) {
    if ctx.f.help
        || matches!(
            words.first().map(String::as_str),
            Some("server" | "host" | "enrol" | "setup")
        )
        || exempt(ctx)
    {
        return;
    }
    let Ok(home) = gruntas_api::home::dir(ctx.io.env) else {
        return;
    };
    let now = jiff::Timestamp::now().as_millisecond();
    // The common case reads one small file, and runs nothing.
    let state = server_state::read(&home);
    let is_down = state.as_ref().is_some_and(|s| due(s, now).is_some());
    if !is_down
        && !state
            .as_ref()
            .is_some_and(|s| unloaded_due(s, now).is_some())
    {
        return;
    }
    let installed = service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file());
    // A22: no server answers, and its service file is in place, but the
    // manager no longer has it (an agent booted out): loaded again, which
    // starts it. Asked only once nothing answers, so a running service
    // costs nothing.
    if !is_down && (!installed || loaded(ctx)) {
        return;
    }
    if !installed && !super::host::detached_on(ctx.io.env) {
        return;
    }
    let ns = server_state::pid_namespace();
    let (mut go, mut sure) = (false, false);
    // Decided again under the file's lock: two commands at once restart it once.
    let decided = server_state::update(&home, now, |s| {
        if let Some(kept) = if is_down {
            due(s, now)
        } else {
            unloaded_due(s, now)
        } {
            sure = surely_down(s, ns.as_deref());
            s.restarts = kept;
            s.restarts.push(now);
            go = true;
        }
    });
    match decided {
        // One that may not write the file restarts nothing: the backoff
        // would not hold.
        Err(_) => {
            sure = server_state::read(&home).is_some_and(|s| {
                (if is_down {
                    due(&s, now)
                } else {
                    unloaded_due(&s, now)
                })
                .is_some()
                    && surely_down(&s, ns.as_deref())
            })
        }
        Ok(()) if !go => return,
        Ok(()) if installed => {
            if restart(ctx) {
                return;
            }
            if sure {
                note(ctx, |s| s.restarts.retain(|t| *t != now));
            }
        }
        // It may have run and died, so this one counts.
        Ok(()) => {
            if stay(ctx).is_ok() {
                return;
            }
        }
    }
    if sure && words.first().is_none_or(|w| w != "doctor") && !answering(ctx) {
        ctx.warn(down(super::origin::has_agent_marker(ctx.io.env)));
    }
}

/// Whether a server `due` says is down is: its manager's stop it wrote
/// itself, but a crash is read from its pid, which names no process in
/// another pid namespace than its own, `ns` being this one's: a command in
/// Claude Code's or Codex's sandbox on Linux finds it dead, running or not.
fn surely_down(s: &ServerState, ns: Option<&str>) -> bool {
    (!s.answering && s.manager_stopped) || s.pid_ns.as_deref() == ns
}

/// What a refused restart says: the repair that works from where it is
/// read. An agent's is the MCP tool, which runs outside its sandbox.
fn down(agent: bool) -> &'static str {
    if agent {
        "The server is down. Call the MCP tool gruntas_doctor with fix: true"
    } else {
        "The server is down. Run in a terminal: gruntas doctor --fix"
    }
}

/// A server started outside a service, with no idle exit, as `gruntas
/// server start` starts one where none is installed.
pub(super) fn stay(ctx: &Ctx) -> Result<(), Error> {
    let spawn = super::host::spawner(ctx)?;
    daemon::stay(ctx.io.env, super::VERSION, &spawn)
        .map(|_| ())
        .map_err(|e| fail(&e.code, e.message))
}

/// Whether restart-on-use starts the server in `s` at `now_ms`: the
/// restarts within the window, kept, when it is due. Not when the person
/// turned it off or declined it, when it neither crashed nor was stopped by
/// its service manager (`ServerState::down`: an idle exit, a handover, an
/// upgrade's restart), when it was just restarted, or when it was restarted
/// `BACKOFF_MAX` times in `BACKOFF_WINDOW_MS`.
fn due(s: &ServerState, now_ms: i64) -> Option<Vec<i64>> {
    if s.off.is_some() || !s.down(alive) {
        return None;
    }
    let kept: Vec<i64> = s
        .restarts
        .iter()
        .copied()
        .filter(|t| now_ms - t < BACKOFF_WINDOW_MS)
        .collect();
    if kept.len() >= BACKOFF_MAX || kept.last().is_some_and(|t| now_ms - t < RESTARTING_MS) {
        return None;
    }
    Some(kept)
}

/// Whether restart-on-use asks the service manager about the server in
/// `s` at `now_ms` (A22): no server answers, though nothing the person did
/// ended it (an idle exit, an upgrade's restart, or an agent its manager
/// booted out), with `due`'s backoff. The caller then loads it again only
/// when its service file is in place and the manager has it not.
fn unloaded_due(s: &ServerState, now_ms: i64) -> Option<Vec<i64>> {
    if s.answering && s.pid.is_some_and(alive) {
        return None;
    }
    due(
        &ServerState {
            answering: false,
            manager_stopped: true,
            ..s.clone()
        },
        now_ms,
    )
}

/// Whether process `pid` is alive (another user's counts).
fn alive(pid: u32) -> bool {
    // One that does not fit a pid_t names no process (and a cast would
    // name a process group).
    if pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: kill with signal 0 only checks the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The service started: by name when it is loaded, else registered again.
/// Whether its manager took it: launchd refuses to register one another
/// command registered meanwhile, which is loaded all the same.
fn restart(ctx: &Ctx) -> bool {
    if loaded(ctx) {
        let started = super::host::ran(
            ctx.io.env,
            &service::start(service::Platform::here(), uid()),
        );
        note_loaded(ctx);
        return started;
    }
    let registered = register(ctx).is_ok();
    let loaded = note_loaded(ctx);
    registered || (loaded && service::Platform::here() == service::Platform::Launchd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crashed(restarts: Vec<i64>) -> ServerState {
        // A pid no process has: the kernel's limit is below it.
        ServerState {
            answering: true,
            pid: Some(i32::MAX as u32),
            restarts,
            ..Default::default()
        }
    }

    /// D3: a crash is restarted, the person's off never, and a crash loop
    /// backs off after 3 restarts in 10 minutes.
    #[test]
    fn r_onb2_2_restart_on_use_restarts_a_crash_and_backs_off() {
        let now = 100 * 60_000;
        assert_eq!(due(&crashed(vec![]), now), Some(vec![]));
        // An old restart falls out of the window.
        assert_eq!(
            due(&crashed(vec![now - 11 * 60_000, now - 60_000]), now),
            Some(vec![now - 60_000])
        );
        assert_eq!(
            due(
                &crashed(vec![now - 9 * 60_000, now - 5 * 60_000, now - 60_000]),
                now
            ),
            None,
            "a fourth within 10 minutes"
        );
        assert_eq!(
            due(&crashed(vec![now - 5_000]), now),
            None,
            "one just restarted is still coming up"
        );
        for off in [server_state::Off::Stopped, server_state::Off::Declined] {
            assert_eq!(
                due(
                    &ServerState {
                        off: Some(off),
                        ..crashed(vec![])
                    },
                    now
                ),
                None,
                "{off:?}"
            );
        }
        let ended = ServerState {
            answering: false,
            ..crashed(vec![])
        };
        assert_eq!(due(&ended, now), None, "it ended by itself");
        // R-ONB2-10: the service manager's stop is restarted, with the same
        // backoff, and never over the person's off.
        let stopped = ServerState {
            answering: false,
            manager_stopped: true,
            ..crashed(vec![])
        };
        assert_eq!(due(&stopped, now), Some(vec![]));
        assert_eq!(
            due(
                &ServerState {
                    restarts: vec![now - 5_000],
                    ..stopped.clone()
                },
                now
            ),
            None,
            "one just restarted"
        );
        assert_eq!(
            due(
                &ServerState {
                    restarts: vec![now - 3 * 60_000, now - 2 * 60_000, now - 60_000],
                    ..stopped.clone()
                },
                now
            ),
            None,
            "backs off"
        );
        for off in [server_state::Off::Stopped, server_state::Off::Declined] {
            assert_eq!(
                due(
                    &ServerState {
                        off: Some(off),
                        ..stopped.clone()
                    },
                    now
                ),
                None,
                "{off:?}"
            );
        }
        let running = ServerState {
            pid: Some(std::process::id()),
            ..crashed(vec![])
        };
        assert_eq!(due(&running, now), None, "it runs");
    }

    /// D2: each edge case's line and the one command after it, within D18.
    #[test]
    fn r_onb2_1_the_edge_lines_pass_d18() {
        for edge in [Edge::Root, Edge::Container, Edge::NoServiceManager] {
            // As setup's server step prints it: the glyph in column 0.
            let screen = format!("{}\n    {}\n", edge.not_started(), edge.command());
            assert_eq!(
                crate::output::screen::lint_kind(&screen, crate::output::screen::Kind::OneThing),
                [],
                "{screen}"
            );
        }
    }

    /// A live server's pid looks dead in a sandbox with pids of its own: only
    /// its manager's stop, which it wrote itself, is said there.
    #[test]
    fn r_onb2_10_a_crash_is_not_said_where_pids_are_others() {
        let stopped = ServerState {
            answering: false,
            manager_stopped: true,
            ..crashed(vec![])
        };
        let of = |ns: &str, s: ServerState| ServerState {
            pid_ns: Some(ns.into()),
            ..s
        };
        assert!(
            surely_down(&of("pid:[1]", crashed(vec![])), Some("pid:[1]"))
                && !surely_down(&of("pid:[1]", crashed(vec![])), Some("pid:[2]"))
        );
        // Written by an earlier release, which did not say: not known.
        assert!(
            !surely_down(&crashed(vec![]), Some("pid:[1]")) && surely_down(&crashed(vec![]), None),
            "no namespaces on macOS"
        );
        assert!(surely_down(&of("pid:[1]", stopped), Some("pid:[2]")));
    }

    /// A refused restart's line, to a person and to an agent, within D18.
    #[test]
    fn r_onb2_10_the_refused_restarts_line_passes_d18() {
        for agent in [false, true] {
            let line = crate::output::warning(false, down(agent));
            assert_eq!(
                crate::output::screen::lint_kind(&line, crate::output::screen::Kind::OneThing),
                [],
                "{line}"
            );
        }
    }
}
