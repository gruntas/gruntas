//! The trial of a new version (R-AUP-12 to R-AUP-14): a version's first
//! start is watched by a process of its own, which the daemon's exit cannot
//! take down, until the daemon has run 5 minutes (it is then the last
//! confirmed version) or has failed (the last confirmed binaries come back,
//! and the daemon starts on them).
//!
//! Who records a trial (`begin`): the daemon itself as it starts, before it
//! binds its socket (`super::begin_trial`), so whoever started it — the
//! service manager, a detached re-spawn, `ensure` from a CLI command, a
//! plugin hook, renew — and the restart step for the version it has just
//! swapped in, before the daemon comes back, so a release whose binaries
//! cannot run at all is watched too. A trial already watched for the same
//! version is left to its watcher; two homes sharing one binary directory
//! therefore share one trial.
//!
//! The watcher (`watch`, run as `gruntas host trial <dir> <started-at>`)
//! runs from the last confirmed binary: under a systemd service as a
//! transient user unit (`systemd-run --user`), since the unit's processes
//! all go when its main one exits; elsewhere as a process of its own
//! session (`setsid`). By the seams' clock, the trial fails when the socket
//! is not open within 30 seconds of its start, or when the daemon is gone
//! within its first 5 minutes with no deliberate-exit mark
//! (`super::mark_deliberate_exit`) in the record, or when it has run 5
//! minutes and has not announced itself to the person's other machines
//! (D16, `unannounced`: on a machine that announced before, by the home's
//! `server.json`, unless what kept it from announcing is no release's
//! doing, such as sync turned off or the network down; the silent daemon
//! is then asked to exit before the last confirmed one starts). On failure
//! the watcher
//! checks the last confirmed copies (regular files, the user's own, of the
//! SHA-256 the record gives them), restores them by hard link and rename,
//! records the release as skipped and one more failure in a row (a second
//! pauses auto-upgrade), and starts the daemon again by its mode. A copy
//! that does not check out is refused: nothing is restored, and the machine
//! is left paused with the reason. The last confirmed plugin bundles, when
//! the record keeps them, are put back after the daemon has started again
//! (`plugins::place`, then each harness's own update, `plugins::refresh`).

use super::{Options, RunMode};
use crate::daemon::service;
use gruntas_api::autoupgrade::place;
use gruntas_api::autoupgrade::seams::Seams;
use gruntas_api::autoupgrade::state::{
    self, Binaries, BinaryState, Failure, Halt, HaltKind, Kept, Trial,
};
use jiff::{SignedDuration, Timestamp};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long, from its start, a version on trial has to open its socket.
pub const SOCKET_WAIT: SignedDuration = SignedDuration::from_secs(30);
/// How long a version on trial must run before it is confirmed.
pub const TRIAL: SignedDuration = SignedDuration::from_secs(5 * 60);
/// Failed trials in a row that pause auto-upgrade (D6).
pub const PAUSE_AFTER: u32 = 2;
/// The binaries a trial confirms and a rollback restores, by their live
/// names. A kept file the record names for anything else is refused.
pub const BINARIES: [&str; 2] = ["gruntas", "gruntas-mcp"];
/// How often the watcher looks.
const POLL: Duration = Duration::from_millis(200);
/// The longest a watcher watches by the monotonic clock, whatever the wall
/// clock says: a clock set back must not keep it waiting for ever. A
/// rollback of a daemon that runs may then wait `BUSY_WAIT` more for its
/// turns (`roll_back_running`).
const WATCH_MOST: Duration = Duration::from_secs(15 * 60);
/// How long a step a watcher runs (`systemd-run`, `systemctl`,
/// `launchctl`) may take.
const STEP_WAIT: Duration = Duration::from_secs(30);

/// A trial to begin: of `version`, for a daemon that runs in `mode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub version: String,
    pub mode: RunMode,
    /// The daemon's process id when it records its own trial; none when
    /// the restart step records it before the daemon comes back.
    pub daemon: Option<u32>,
    /// Whether the watcher starts the daemon itself (by `mode`) once it
    /// runs: for a restart step after which nobody else would start it
    /// soon, as after an on-demand daemon's idle exit.
    pub start: bool,
}

/// What `begin` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begun {
    /// A trial recorded and its watcher started; its start, RFC 3339.
    Watching(String),
    /// The version is watched already, by the watcher of the trial that
    /// started then.
    Watched(String),
    /// No trial is needed, and why.
    NotNeeded(String),
}

/// The mode's name in the record and in `server status` (`RunMode::of`
/// reads it back).
pub fn mode_name(mode: RunMode) -> &'static str {
    match mode {
        RunMode::Service => "service",
        RunMode::Detached => "detached",
        RunMode::Started => "started",
        RunMode::OnDemand => "on_demand",
    }
}

/// `mode` as the trial needs it: a daemon that says it is a service when
/// no service manager started it (no `INVOCATION_ID` from systemd, no
/// `XPC_SERVICE_NAME` of its own from launchd) is the detached one, which
/// the `@reboot` line and its re-spawn start with the service's variables.
pub fn mode_here(mode: RunMode, env: &dyn Fn(&str) -> String) -> RunMode {
    let managed =
        !env("INVOCATION_ID").trim().is_empty() || env("XPC_SERVICE_NAME") == service::LABEL;
    if mode == RunMode::Service && !managed {
        RunMode::Detached
    } else {
        mode
    }
}

/// The directory of the binaries `exe` is one of, where the record is.
fn binary_dir(exe: &Path) -> Result<PathBuf, String> {
    exe.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is in no directory", exe.display()))
}

/// Records a trial of `start.version` in the record beside `opts.exe`, and
/// starts its watcher: unless auto-upgrade is not supported here, the
/// binaries carry no receipt, the version is the last confirmed one, or a
/// watcher already watches it. A last confirmed copy that does not check
/// out is refused, and the machine left paused with the reason: the
/// watcher would run from it. `env` is what the watcher is started with
/// beside this process's own environment.
pub fn begin(opts: &Options, start: &Start, env: &dyn Fn(&str) -> String) -> Result<Begun, String> {
    if let Err(why) = &opts.supported {
        return Ok(Begun::NotNeeded(why.clone()));
    }
    let dir = binary_dir(&opts.exe)?;
    // No record, no receipt: nothing to take, and nothing written where
    // gruntas never installed.
    if !BinaryState::path(&dir).exists() {
        return Ok(Begun::NotNeeded(
            "these binaries carry no install receipt".into(),
        ));
    }
    let now = opts.seams.clock.now();
    let home = opts.home.display().to_string();
    let (begun, exe) = state::modify(&dir, |s| {
        if s.receipt.is_none() {
            return (
                Ok((
                    Begun::NotNeeded("these binaries carry no install receipt".into()),
                    None,
                )),
                false,
            );
        }
        if s.confirmed
            .as_ref()
            .is_some_and(|c| c.version == start.version)
        {
            return (
                Ok((
                    Begun::NotNeeded(format!("{} is the last confirmed version", start.version)),
                    None,
                )),
                false,
            );
        }
        // Rolled back already: what runs it is a process the rollback left
        // behind, not the live binaries, which are no longer it. Never
        // tried, so never confirmed in their name, until `gruntas upgrade`
        // clears the skipped releases.
        if s.skipped.contains(&start.version) {
            return (
                Ok((
                    Begun::NotNeeded(format!("{} failed its trial and is skipped", start.version)),
                    None,
                )),
                false,
            );
        }
        if let Some(t) = s.trial.as_mut()
            && t.version == start.version
            && t.deliberate_exit.is_none()
            && watched(t, now)
        {
            // The daemon on trial says which it is, so the watcher watches
            // that one: never another home's, nor an older daemon still
            // leaving the socket.
            let claim = start.daemon.is_some() && t.home == home && t.daemon.is_none();
            if claim {
                t.daemon = start.daemon;
                t.mode = Some(mode_name(start.mode).into());
            }
            return (Ok((Begun::Watched(t.started_at.clone()), None)), claim);
        }
        let exe = match &s.confirmed {
            Some(c) => match check_all(&dir, c) {
                Ok(_) => dir.join(
                    &c.files
                        .iter()
                        .find(|k| k.name == "gruntas")
                        .expect("check_all found it")
                        .path,
                ),
                Err(e) => {
                    let why = format!(
                        "{} is on trial, but {e}: it would watch the trial and roll it back. Auto-upgrade is paused here until gruntas upgrade runs",
                        start.version
                    );
                    s.halt = Some(paused(&why, now));
                    return (Err(why), true);
                }
            },
            // Nothing confirmed yet (the first version gruntas installed
            // here): a version that runs watches itself, and is confirmed
            // as the first.
            None => opts.exe.clone(),
        };
        let started = now.to_string();
        s.trial = Some(Trial {
            version: start.version.clone(),
            home: home.clone(),
            started_at: started.clone(),
            watcher: None,
            deliberate_exit: None,
            mode: Some(mode_name(start.mode).into()),
            daemon: start.daemon,
            ..Trial::default()
        });
        (Ok((Begun::Watching(started), Some(exe))), true)
    })??;
    if let (Begun::Watching(started), Some(exe)) = (&begun, exe) {
        launch(&exe, &dir, started, start, &opts.home, env)?;
    }
    Ok(begun)
}

/// Whether trial `t` still has its watcher: one whose process runs, or
/// none yet within the time a watcher takes to start and say so.
fn watched(t: &Trial, now: Timestamp) -> bool {
    match t.watcher {
        Some(pid) => alive(pid),
        None => t
            .started_at
            .parse::<Timestamp>()
            .is_ok_and(|at| now.duration_since(at) < SOCKET_WAIT),
    }
}

/// A halt that pauses auto-upgrade, for `why`, at `now`.
fn paused(why: &str, now: Timestamp) -> Halt {
    Halt {
        kind: HaltKind::Paused,
        reason: why.into(),
        at: now.to_string(),
        ..Halt::default()
    }
}

/// How a watcher is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// A transient systemd user unit: a service's processes all go when
    /// its main one exits (`KillMode=control-group`).
    SystemdRun,
    /// A process in a session of its own.
    Setsid,
}

impl Launch {
    /// How the watcher of a daemon running in `mode` is started.
    pub fn of(mode: RunMode) -> Launch {
        if cfg!(target_os = "linux") && mode == RunMode::Service {
            Launch::SystemdRun
        } else {
            Launch::Setsid
        }
    }
}

/// The watcher's arguments after its binary.
fn watcher_args(dir: &Path, started: &str, start: bool) -> Vec<String> {
    let mut args = vec![
        "host".into(),
        "trial".into(),
        dir.display().to_string(),
        started.into(),
    ];
    if start {
        args.push("start".into());
    }
    args
}

/// The variables the watcher is started with: the home on trial, where its
/// socket is, and (in a debug build) a test's seams.
fn watcher_env(home: &Path, env: &dyn Fn(&str) -> String) -> Vec<(String, String)> {
    let mut vars = vec![("GRUNTAS_HOME".to_string(), home.display().to_string())];
    let mut names = vec!["HOME", "PATH", "XDG_RUNTIME_DIR", "TMPDIR"];
    if cfg!(debug_assertions) {
        names.extend(gruntas_api::autoupgrade::seams::VARS);
    }
    for k in names {
        let v = env(k);
        if !v.is_empty() && !v.chars().any(char::is_control) {
            vars.push((k.to_string(), v));
        }
    }
    vars
}

/// The command that starts the watcher of the trial that started at
/// `started` on the binaries in `dir`, from `exe`, `how` says, with `vars`.
/// The transient unit is named for the home and the start, so a watcher
/// still ending never holds the name of the next.
pub fn watcher_command(
    how: Launch,
    exe: &Path,
    dir: &Path,
    started: &str,
    start: bool,
    vars: &[(String, String)],
    unit: &str,
) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();
    match how {
        Launch::SystemdRun => {
            argv.extend(
                [
                    "systemd-run",
                    "--user",
                    "--collect",
                    "--quiet",
                    "--no-block",
                ]
                .map(String::from),
            );
            argv.push(format!("--unit={unit}"));
            argv.extend(vars.iter().map(|(k, v)| format!("--setenv={k}={v}")));
            argv.push(exe.display().to_string());
        }
        Launch::Setsid => {
            argv.push("/usr/bin/env".into());
            argv.extend(vars.iter().map(|(k, v)| format!("{k}={v}")));
            argv.push(exe.display().to_string());
        }
    }
    argv.extend(watcher_args(dir, started, start));
    argv
}

/// The transient unit's name for the trial of `home` that started at
/// `started`.
pub fn unit_name(home: &Path, started: &str) -> String {
    let at = started
        .parse::<Timestamp>()
        .map(|t| t.as_millisecond())
        .unwrap_or_default();
    format!("gruntas-trial-{}-{at}", super::super::home_key(home))
}

/// Starts the watcher, under systemd as a transient unit where the mode
/// asks for one and `systemd-run` works, else in a session of its own; its
/// output goes to the home's `host.log`.
fn launch(
    exe: &Path,
    dir: &Path,
    started: &str,
    start: &Start,
    home: &Path,
    env: &dyn Fn(&str) -> String,
) -> Result<(), String> {
    let vars = watcher_env(home, env);
    let log = home.join("host.log");
    if Launch::of(start.mode) == Launch::SystemdRun {
        let argv = watcher_command(
            Launch::SystemdRun,
            exe,
            dir,
            started,
            start.start,
            &vars,
            &unit_name(home, started),
        );
        match run(&argv) {
            Ok(()) => return Ok(()),
            // A setsid watcher still watches a daemon that is not leaving;
            // one the unit's exit takes down leaves the trial to the next
            // start.
            Err(e) => eprintln!(
                "auto-upgrade: the trial's watcher could not start as a transient unit ({e}): starting it on its own"
            ),
        }
    }
    let argv = watcher_command(Launch::Setsid, exe, dir, started, start.start, &vars, "");
    let mut child = spawn(&argv, &log)?;
    // Reaped when it exits, so it never sits as a zombie under the daemon.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// `argv` started in a session of its own, its output appended to `log`,
/// without a service manager's `INVOCATION_ID` inherited from whoever ran
/// the daemon: a detached daemon it starts would take itself for a service
/// (`mode_here`).
fn spawn(argv: &[String], log: &Path) -> Result<std::process::Child, String> {
    let (program, args) = argv.split_first().ok_or("nothing to run")?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    crate::daemon::spawn_detached_without(Path::new(program), &args, log, &["INVOCATION_ID"])
}

/// `argv` run and waited for, for at most `STEP_WAIT`; an error unless it
/// exits 0.
fn run(argv: &[String]) -> Result<(), String> {
    let program = service::allowed(argv, &|k| std::env::var(k).unwrap_or_default())
        .map_err(|e| format!("{} was not run, {e}", argv.join(" ")))?;
    let mut child = std::process::Command::new(&program)
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{} could not run: {e}", argv[0]))?;
    let until = Instant::now() + STEP_WAIT;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) if s.success() => return Ok(()),
            Some(s) => return Err(format!("{} failed ({s})", argv.join(" "))),
            None if Instant::now() >= until => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} took longer than {} s",
                    argv.join(" "),
                    STEP_WAIT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// The steps that start the daemon again by its `mode` once a rollback has
/// put the last confirmed `exe` back: a systemd unit's failed state
/// cleared (a crash loop ends in it) before it is restarted; launchd's
/// agent kicked, since launchd waits about 10 seconds between respawns —
/// each restarted rather than started, so a process the manager respawned
/// from the swapped-out binary meanwhile is replaced; the
/// detached daemon as its `@reboot` line starts it; a started one told to
/// stay by having no idle window; an on-demand one as `ensure` starts it.
/// Each step but a service's is started in a session of its own.
pub fn restart_steps(
    platform: service::Platform,
    mode: RunMode,
    uid: u32,
    exe: &Path,
    env: &dyn Fn(&str) -> String,
) -> Vec<Vec<String>> {
    let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let exe_s = exe.display().to_string();
    match (mode, platform) {
        (RunMode::Service, service::Platform::Systemd) => vec![
            words(&["systemctl", "--user", "reset-failed", service::UNIT]),
            words(&["systemctl", "--user", "restart", service::UNIT]),
        ],
        (RunMode::Service, service::Platform::Launchd) => vec![words(&[
            "launchctl",
            "kickstart",
            "-k",
            &format!("gui/{uid}/{}", service::LABEL),
        ])],
        (RunMode::Detached, _) => vec![
            [
                vec!["/usr/bin/env".to_string()],
                service::detached(exe, env),
            ]
            .concat(),
        ],
        (RunMode::Started, _) => vec![words(&[
            "/usr/bin/env",
            "GRUNTAS_HOST_IDLE=0",
            &exe_s,
            "host",
            "serve",
        ])],
        (RunMode::OnDemand, _) => vec![words(&[&exe_s, "host", "serve"])],
    }
}

/// The daemon started again by `mode` from `exe`; the processes started
/// on their own, for the caller to reap.
fn start_daemon(
    mode: RunMode,
    exe: &Path,
    home: &Path,
    env: &dyn Fn(&str) -> String,
) -> Result<Vec<std::process::Child>, String> {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut children = Vec::new();
    for argv in restart_steps(service::Platform::here(), mode, uid, exe, env) {
        if mode == RunMode::Service {
            run(&argv)?;
        } else {
            children.push(spawn(&argv, &home.join("host.log"))?);
        }
    }
    Ok(children)
}

/// The watcher of the trial that started at `started` on the binaries in
/// `dir` (`gruntas host trial`): it starts the daemon first when `start`
/// says so, then watches until the trial is confirmed, rolled back, ended
/// by a deliberate exit, or replaced by another. Answers what happened.
pub fn watch(
    dir: &Path,
    started: &str,
    start: bool,
    seams: &Seams,
    env: &dyn Fn(&str) -> String,
) -> Result<String, String> {
    let me = std::process::id();
    let trial = state::modify(dir, |s| match s.trial.as_mut() {
        Some(t) if t.started_at == started => {
            t.watcher = Some(me);
            (Some(t.clone()), true)
        }
        _ => (None, false),
    })?
    .ok_or_else(|| {
        format!(
            "no trial started at {started} is recorded in {}",
            dir.display()
        )
    })?;
    let at: Timestamp = started
        .parse()
        .map_err(|e| format!("{started} is not a time: {e}"))?;
    let w = Watched {
        started,
        version: &trial.version,
    };
    let home = PathBuf::from(&trial.home);
    let home_s = trial.home.clone();
    let env_home = move |k: &str| {
        if k == "GRUNTAS_HOME" {
            home_s.clone()
        } else {
            env(k)
        }
    };
    let socket = crate::daemon::socket(&env_home)?;
    let mode = RunMode::of(trial.mode.as_deref());
    let live = dir.join("gruntas");
    let mut children = if start {
        start_daemon(mode, &live, &home, &env_home)?
    } else {
        Vec::new()
    };
    let began = Instant::now();
    // The daemon's process id, once it is seen listening.
    let mut seen: Option<u32> = None;
    loop {
        std::thread::sleep(POLL);
        children.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_)) | Err(_)));
        let s = state::read(dir)?;
        let Some(t) = s.trial.filter(|t| w.is(t)) else {
            return Ok(format!(
                "the trial of {} is no longer this watcher's",
                trial.version
            ));
        };
        // On its way out on purpose: never confirmed or rolled back from
        // here, as a restart may already have swapped another release in
        // (a machine's first version, replaced inside its trial).
        // The daemon that marked it, as it said which it is, else the one
        // seen listening; and never longer than `WATCH_MOST`.
        if t.deliberate_exit.is_some() {
            if t.daemon.or(seen).is_none_or(|pid| !alive(pid)) || began.elapsed() >= WATCH_MOST {
                return end_deliberately(dir, w);
            }
            continue;
        }
        // The daemon said which it is since: that one is the one watched.
        if let (Some(d), Some(pid)) = (t.daemon, seen)
            && d != pid
        {
            seen = None;
        }
        let elapsed = seams.clock.now().duration_since(at);
        match seen {
            None => match listening(&socket) {
                Some(pid) if t.daemon.is_none_or(|d| d == pid) => seen = Some(pid),
                _ if elapsed >= SOCKET_WAIT => {
                    // One that never listened, and still runs, is ended
                    // first: it must not take the socket from the daemon
                    // the rollback starts.
                    if let Some(d) = t.daemon.filter(|d| alive(*d))
                        && let Ok(p) = libc::pid_t::try_from(d)
                    {
                        // SAFETY: kill only sends a signal.
                        unsafe { libc::kill(p, libc::SIGKILL) };
                    }
                    return roll_back(
                        dir,
                        w,
                        "it did not open its socket within 30 seconds",
                        seams,
                        &home,
                        &env_home,
                    );
                }
                _ => {}
            },
            Some(pid) if !alive(pid) => {
                return roll_back(
                    dir,
                    w,
                    "it was gone within its first 5 minutes, with no deliberate-exit mark",
                    seams,
                    &home,
                    &env_home,
                );
            }
            Some(_) => {}
        }
        if let Some(pid) = seen
            && (elapsed >= TRIAL || began.elapsed() >= WATCH_MOST)
        {
            if let Some(why) = unannounced(
                crate::daemon::state::read(&home).as_ref(),
                pid,
                &trial.version,
            ) {
                return roll_back_running(dir, w, why, (pid, mode), seams, &home, &env_home);
            }
            return confirm(dir, w);
        }
        if began.elapsed() >= WATCH_MOST {
            return Err(format!(
                "gave up watching {} after {} minutes: the daemon never listened and the clock never reached 30 seconds",
                trial.version,
                WATCH_MOST.as_secs() / 60
            ));
        }
    }
}

/// The trial a watcher watches: the one that started at `started`, of
/// `version`. A trial recorded since in its place is another watcher's,
/// even within the same second of the clock: a machine's first version
/// replaced by the fresh restart inside its own trial (`Why::Fresh`) has
/// its watcher still running as the new version's trial begins.
#[derive(Debug, Clone, Copy)]
struct Watched<'a> {
    started: &'a str,
    version: &'a str,
}

impl Watched<'_> {
    fn is(&self, t: &Trial) -> bool {
        t.started_at == self.started && t.version == self.version
    }
}

/// D16: why the daemon `pid` of `version`, at the end of its trial, fails
/// it for want of an announcement, by the home's `server.json` (`state`):
/// none when it announced itself since it started; when this machine never
/// announced (it does not sync, or never has); and when its last refusal
/// is no release's doing (`state::LastError::not_the_releases`).
pub fn unannounced(
    state: Option<&crate::daemon::state::ServerState>,
    pid: u32,
    version: &str,
) -> Option<&'static str> {
    const SILENT: &str =
        "it did not announce itself to your other machines within its first 5 minutes";
    let s = state?;
    s.last_announce_ms?;
    // What follows is this daemon's own, or it never wrote its record.
    if s.pid != Some(pid) || s.version.as_deref() != Some(version) {
        return Some(SILENT);
    }
    if s.last_announce_ms
        .zip(s.started_ms)
        .is_some_and(|(at, since)| at >= since)
    {
        return None;
    }
    if s.last_error
        .as_ref()
        .is_some_and(crate::daemon::state::LastError::not_the_releases)
    {
        return None;
    }
    Some(SILENT)
}

/// The trial of the daemon `(pid, version, mode)`, which runs, failed for
/// `why`: rolled back as `roll_back` does; then, once no turn runs in it
/// (`BUSY_WAIT` at most), before the last confirmed version starts in its
/// place, the running daemon is asked to exit (SIGTERM, then SIGKILL after
/// `STOP_WAIT`). A service's is left to its manager's restart, which stops
/// it. The record no longer holds the trial by then, so its exit is no
/// deliberate one of a trial.
fn roll_back_running(
    dir: &Path,
    w: Watched,
    why: &str,
    (pid, mode): (u32, RunMode),
    seams: &Seams,
    home: &Path,
    env: &dyn Fn(&str) -> String,
) -> Result<String, String> {
    let version = w.version;
    roll_back_then(dir, w, why, seams, home, env, &|| {
        let until = Instant::now() + BUSY_WAIT;
        let mut seen = turns(env, version, pid);
        while seen == Turns::Running && Instant::now() < until {
            std::thread::sleep(Duration::from_secs(5));
            seen = turns(env, version, pid);
        }
        // Gone by itself, or another daemon answers: its pid is no longer
        // its own to signal.
        if mode != RunMode::Service && seen != Turns::Gone {
            end(pid);
        }
    })
}

/// What the daemon `pid` answers of its turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turns {
    Running,
    None,
    /// No daemon answers, or another one does.
    Gone,
    /// It did not answer within `STATUS_WAIT`: wedged, or busy.
    Unknown,
}

/// How long the daemon is given to answer `turns`' status.
const STATUS_WAIT: Duration = Duration::from_secs(10);

/// Whether turns run in the daemon `pid`, as it answers within `STATUS_WAIT`.
fn turns(env: &dyn Fn(&str) -> String, version: &str, pid: u32) -> Turns {
    let Ok(rt) = crate::daemon::runtime() else {
        return Turns::Unknown;
    };
    rt.block_on(async {
        let asked = async {
            match crate::daemon::running(env, version).await {
                Ok(Some(c)) => c.status().await.map(Some),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            }
        };
        match tokio::time::timeout(STATUS_WAIT, asked).await {
            Ok(Ok(Some(d))) if d.pid != pid => Turns::Gone,
            Ok(Ok(Some(d))) if d.sessions.iter().any(|s| s.running) => Turns::Running,
            Ok(Ok(Some(_))) => Turns::None,
            Ok(Ok(None)) => Turns::Gone,
            Ok(Err(_)) | Err(_) => Turns::Unknown,
        }
    })
}

/// How long a rollback waits for the turns running in a silent daemon
/// (D16) before it ends it all the same.
const BUSY_WAIT: Duration = Duration::from_secs(10 * 60);

/// How long a daemon asked to exit is given before it is killed: its
/// bridges give their leases back within `host::SHUTDOWN_GRACE`.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// The process `pid` asked to exit, and killed if it has not within
/// `STOP_WAIT`.
fn end(pid: u32) {
    let Ok(p) = libc::pid_t::try_from(pid) else {
        return;
    };
    // SAFETY: kill only sends a signal.
    unsafe { libc::kill(p, libc::SIGTERM) };
    let until = Instant::now() + STOP_WAIT;
    while alive(pid) && Instant::now() < until {
        std::thread::sleep(POLL);
    }
    if alive(pid) {
        // SAFETY: kill only sends a signal.
        unsafe { libc::kill(p, libc::SIGKILL) };
        while alive(pid) && Instant::now() < until + STOP_WAIT {
            std::thread::sleep(POLL);
        }
    }
}

/// The trial ended by a deliberate exit, so no failure: cleared, so the
/// version's next start is a trial again.
fn end_deliberately(dir: &Path, w: Watched) -> Result<String, String> {
    let version = w.version;
    state::modify(dir, |s| {
        let ours = s.trial.as_ref().is_some_and(|t| w.is(t));
        if ours {
            s.trial = None;
        }
        ((), ours)
    })?;
    Ok(format!(
        "{version} exited on purpose during its trial: no failure, and its next start is tried again"
    ))
}

/// The version on trial confirmed: kept as the last confirmed version under
/// dot-prefixed names made by hard link, with their SHA-256, and the
/// failures in a row back to 0. What the earlier confirmed version kept
/// goes once the record no longer names it.
fn confirm(dir: &Path, w: Watched) -> Result<String, String> {
    let version = w.version;
    let (said, gone) = state::modify(dir, |s| {
        if !s.trial.as_ref().is_some_and(|t| w.is(t)) {
            return (
                Ok((
                    format!("the trial of {version} is no longer this watcher's"),
                    Vec::new(),
                )),
                false,
            );
        }
        let files = match keep(dir) {
            Ok(f) => f,
            Err(e) => {
                return (
                    Err(format!(
                        "{version} ran its trial through, but could not be kept as the last confirmed version: {e}"
                    )),
                    false,
                );
            }
        };
        let old = s.confirmed.take().unwrap_or_default();
        let mut gone: Vec<String> = old
            .files
            .iter()
            .filter(|k| !files.iter().any(|f| f.path == k.path))
            .map(|k| k.path.clone())
            .collect();
        // The plugin bundles kept for the last confirmed version were the
        // earlier version's: kept with this one they would come back with
        // the wrong binaries. This version's are the ones the swap put in
        // place: the live bundle it recorded (`place::LIVE_PLUGINS`), or
        // the staged one should the record still name it; none otherwise,
        // and a rollback then leaves the plugins as they are.
        let live = place::live_plugins(s)
            .filter(|(v, _)| v == version)
            .map(|(_, k)| k);
        let plugins = live.or_else(|| {
            s.staged
                .as_ref()
                .filter(|st| st.version == version)
                .and_then(|st| st.plugins.clone())
        });
        // The earlier version's bundle goes, unless the record names it
        // for something else.
        if let Some(k) = old.plugins.as_ref().filter(|k| place::is_bundle(&k.path)) {
            let named = |p: &str| {
                plugins
                    .iter()
                    .chain(s.staged.iter().flat_map(|st| st.plugins.iter()))
                    .any(|n| n.path == p)
                    || place::live_plugins(s).is_some_and(|(_, n)| n.path == p)
            };
            if !named(&k.path) {
                gone.push(k.path.clone());
            }
        }
        s.confirmed = Some(Binaries {
            version: version.into(),
            files,
            plugins,
            ..Binaries::default()
        });
        s.failures = 0;
        s.trial = None;
        (
            Ok((
                format!("{version} ran its first 5 minutes: it is the last confirmed version"),
                gone,
            )),
            true,
        )
    })??;
    remove(dir, &gone);
    Ok(said)
}

/// The files `gone`, beside the binaries, removed: once the record that
/// named them is written without them, so a record never names a file
/// already gone.
fn remove(dir: &Path, gone: &[String]) {
    for p in gone {
        let _ = std::fs::remove_file(dir.join(p));
    }
}

/// The live binaries kept beside themselves as `.<name>.confirmed`: each a
/// hard link made under a fresh name, checked (a regular file, the user's
/// own), hashed, and renamed into place.
fn keep(dir: &Path) -> Result<Vec<Kept>, String> {
    let me = std::process::id();
    let mut made: Vec<(PathBuf, Kept)> = Vec::new();
    let undo = |made: &[(PathBuf, Kept)]| {
        made.iter()
            .for_each(|(tmp, _)| drop(std::fs::remove_file(tmp)))
    };
    for name in BINARIES {
        let live = dir.join(name);
        if std::fs::symlink_metadata(&live).is_err() && name != "gruntas" {
            continue;
        }
        let tmp = dir.join(format!(".{name}.confirming-{me}"));
        let _ = std::fs::remove_file(&tmp);
        let checked = std::fs::hard_link(&live, &tmp)
            .map_err(|e| format!("{} could not be linked: {e}", live.display()))
            .and_then(|()| check(&tmp, None));
        match checked {
            Ok((_, sha256)) => made.push((
                tmp,
                Kept {
                    name: name.into(),
                    path: format!(".{name}.confirmed"),
                    sha256,
                    ..Kept::default()
                },
            )),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                undo(&made);
                return Err(e);
            }
        }
    }
    for (i, (tmp, k)) in made.iter().enumerate() {
        if let Err(e) = std::fs::rename(tmp, dir.join(&k.path)) {
            undo(&made[i..]);
            return Err(format!("{} could not be kept: {e}", k.path));
        }
    }
    Ok(made.into_iter().map(|(_, k)| k).collect())
}

/// What a rollback found.
enum Rolled {
    /// The trial is no longer this watcher's.
    Gone,
    /// The daemon exited on purpose after all.
    Deliberate(String),
    /// Restored, or refused with the reason; then whether the daemon is to
    /// start again, and how, and the last confirmed plugin bundles and
    /// their version, to put back with the binaries.
    Done {
        said: String,
        restart: Option<RunMode>,
        plugins: Option<(Kept, String)>,
    },
}

/// The trial failed for `why`: the last confirmed binaries restored once
/// checked, the release skipped, one more failure in a row (a second
/// pauses), and the daemon started again by its mode. A copy that does not
/// check out restores nothing and pauses.
fn roll_back(
    dir: &Path,
    w: Watched,
    why: &str,
    seams: &Seams,
    home: &Path,
    env: &dyn Fn(&str) -> String,
) -> Result<String, String> {
    roll_back_then(dir, w, why, seams, home, env, &|| {})
}

/// `roll_back`, with `before` run once the record is rolled back and before
/// the daemon is started again.
fn roll_back_then(
    dir: &Path,
    w: Watched,
    why: &str,
    seams: &Seams,
    home: &Path,
    env: &dyn Fn(&str) -> String,
    before: &dyn Fn(),
) -> Result<String, String> {
    let now = seams.clock.now();
    let mut gone = Vec::new();
    let rolled = state::modify(dir, |s| {
        let Some(t) = s.trial.clone().filter(|t| w.is(t)) else {
            return (Rolled::Gone, false);
        };
        s.trial = None;
        if t.deliberate_exit.is_some() {
            return (Rolled::Deliberate(t.version), true);
        }
        if !s.skipped.contains(&t.version) {
            s.skipped.push(t.version.clone());
        }
        s.failures += 1;
        // What its rollback event tells (R-AUP-18).
        s.failure = Some(Failure {
            version: t.version.clone(),
            reason: why.to_string(),
            ..Failure::default()
        });
        let plugins = s
            .confirmed
            .as_ref()
            .and_then(|c| c.plugins.clone().map(|p| (p, c.version.clone())));
        let restored = match &s.confirmed {
            None => Err("there is no last confirmed version to go back to".to_string()),
            Some(c) => restore(dir, c).map(|()| c.version.clone()),
        };
        if restored.is_ok() {
            gone = live_again(s, plugins.as_ref());
        }
        let done = match restored {
            Ok(to) if s.failures >= PAUSE_AFTER => {
                let reason = format!(
                    "{} failed its first start ({why}), the second new version in a row to fail: rolled back to {to}, and auto-upgrade is paused here until gruntas upgrade runs",
                    t.version
                );
                s.halt = Some(paused(&reason, now));
                Rolled::Done {
                    said: reason,
                    restart: Some(RunMode::of(t.mode.as_deref())),
                    plugins,
                }
            }
            Ok(to) => Rolled::Done {
                said: format!(
                    "{} failed its first start ({why}): rolled back to {to}, and {} is skipped",
                    t.version, t.version
                ),
                restart: Some(RunMode::of(t.mode.as_deref())),
                plugins,
            },
            Err(e) => {
                let reason = format!(
                    "{} failed its first start ({why}) and was not rolled back: {e}. Auto-upgrade is paused here until gruntas upgrade runs",
                    t.version
                );
                s.halt = Some(paused(&reason, now));
                Rolled::Done {
                    said: reason,
                    restart: None,
                    plugins: None,
                }
            }
        };
        (done, true)
    })?;
    remove(dir, &gone);
    match rolled {
        Rolled::Gone => Ok("the trial is no longer this watcher's".into()),
        Rolled::Deliberate(v) => Ok(format!(
            "{v} exited on purpose during its trial: no failure, and its next start is tried again"
        )),
        Rolled::Done {
            said,
            restart: None,
            ..
        } => Err(said),
        Rolled::Done {
            said,
            restart: Some(mode),
            plugins,
        } => {
            eprintln!("auto-upgrade: {said}");
            before();
            // The daemon this starts is the watcher's child no longer once
            // the watcher exits: nothing to reap.
            let started = start_daemon(mode, &dir.join("gruntas"), home, env)
                .map_err(|e| format!("{said}; the daemon could not be started again: {e}"));
            // The plugins after the daemon, which they can wait for: the
            // harnesses' own updates take up to their budget (R-AUP-16).
            if let Some((kept, version)) = plugins {
                match crate::plugins::place(home, dir, &kept, &version) {
                    Ok(placed) => {
                        placed.keep();
                        for line in crate::plugins::refresh(
                            &crate::plugins::Here {
                                env,
                                note: &|_| {},
                                on: None,
                            },
                            home,
                        ) {
                            eprintln!("auto-upgrade: {line}");
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "auto-upgrade: the last confirmed plugins were not put back: {e}"
                        );
                        not_live(dir, &kept);
                    }
                }
            }
            started?;
            Ok(format!("started the daemon again ({})", mode_name(mode)))
        }
    }
}

/// After a rollback, the last confirmed version's plugin bundle `plugins`
/// recorded as the live one again, which the next swap keeps with its
/// binaries (`place::LIVE_PLUGINS`); answers the failed version's bundle
/// to let go once the record is written, unless the record names it for
/// something else. Left as it was, the next swap would keep the confirmed
/// binaries without their plugins.
fn live_again(s: &mut BinaryState, plugins: Option<&(Kept, String)>) -> Vec<String> {
    let was = place::live_plugins(s);
    place::set_live_plugins(s, plugins.map(|(k, v)| (v.as_str(), k)));
    let Some((_, k)) = was.filter(|(_, k)| place::is_bundle(&k.path)) else {
        return Vec::new();
    };
    let named = [&s.confirmed, &s.staged]
        .into_iter()
        .flatten()
        .filter_map(|b| b.plugins.as_ref())
        .any(|n| n.path == k.path);
    if named { Vec::new() } else { vec![k.path] }
}

/// The last confirmed plugin bundle `kept` could not be put back after a
/// rollback: no longer recorded as the live one, as it is not, so the next
/// swap keeps the confirmed binaries without plugins rather than with a
/// bundle the harnesses never took.
fn not_live(dir: &Path, kept: &Kept) {
    let _ = state::modify(dir, |s| {
        let ours = place::live_plugins(s).is_some_and(|(_, k)| k.path == kept.path);
        if ours {
            place::set_live_plugins(s, None);
        }
        ((), ours)
    });
}

/// Every kept file of `c` checked (`check`), its binaries named for the
/// live ones a rollback may restore, `gruntas` among them; answers each
/// binary's file identity.
fn check_all(dir: &Path, c: &Binaries) -> Result<Vec<(Kept, FileId)>, String> {
    if let Some(k) = c
        .files
        .iter()
        .find(|k| !BINARIES.contains(&k.name.as_str()))
    {
        return Err(format!(
            "the last confirmed version ({}) keeps {:?}, which is none of gruntas's binaries",
            c.version, k.name
        ));
    }
    if !c.files.iter().any(|k| k.name == "gruntas") {
        return Err(format!(
            "the last confirmed version ({}) keeps no gruntas",
            c.version
        ));
    }
    let mut out = Vec::new();
    for k in &c.files {
        let (id, _) = check(&dir.join(&k.path), Some(&k.sha256))
            .map_err(|e| format!("the last confirmed {} {e}", k.name))?;
        out.push((k.clone(), id));
    }
    // The plugin bundles are checked as they are put back
    // (`plugins::place`): one missing or changed costs the plugins'
    // rollback, never the binaries'.
    Ok(out)
}

/// A file's identity: its device and inode.
type FileId = (u64, u64);

/// The last confirmed binaries `c` put back in place of the live ones,
/// each checked first, then hard-linked under a fresh name (the same file
/// that was checked, or none is restored) and renamed over the live name.
fn restore(dir: &Path, c: &Binaries) -> Result<(), String> {
    let me = std::process::id();
    let checked = check_all(dir, c)?;
    let mut linked: Vec<(PathBuf, String)> = Vec::new();
    let undo = |linked: &[(PathBuf, String)]| {
        linked
            .iter()
            .for_each(|(tmp, _)| drop(std::fs::remove_file(tmp)))
    };
    for (k, id) in &checked {
        let tmp = dir.join(format!(".{}.restore-{me}", k.name));
        let _ = std::fs::remove_file(&tmp);
        let same = std::fs::hard_link(dir.join(&k.path), &tmp)
            .map_err(|e| format!("{} could not be linked: {e}", k.path))
            .and_then(|()| {
                let m = std::fs::symlink_metadata(&tmp).map_err(|e| e.to_string())?;
                if (m.dev(), m.ino()) == *id {
                    Ok(())
                } else {
                    Err(format!("{} changed while it was checked", k.path))
                }
            });
        if let Err(e) = same {
            let _ = std::fs::remove_file(&tmp);
            undo(&linked);
            return Err(e);
        }
        linked.push((tmp, k.name.clone()));
    }
    for (i, (tmp, name)) in linked.iter().enumerate() {
        if let Err(e) = std::fs::rename(tmp, dir.join(name)) {
            undo(&linked[i..]);
            return Err(format!("{name} could not be put back: {e}"));
        }
    }
    Ok(())
}

/// `path`, opened without following a symlink, checked to be a regular
/// file of this user's and, when `sha256` is given, to be of that SHA-256.
/// Answers its identity (device, inode) and its SHA-256.
fn check(path: &Path, sha256: Option<&str>) -> Result<(FileId, String), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("({name}) could not be opened: {e}"))?;
    let m = f
        .metadata()
        .map_err(|e| format!("({name}) could not be read: {e}"))?;
    if !m.file_type().is_file() {
        return Err(format!("({name}) is not a regular file"));
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    if m.uid() != unsafe { libc::getuid() } {
        return Err(format!("({name}) is not this user's own"));
    }
    let mut h = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)
            .map_err(|e| format!("({name}) could not be read: {e}"))?;
        if n == 0 {
            break;
        }
        sha2::Digest::update(&mut h, &buf[..n]);
    }
    let got: String = sha2::Digest::finalize(h)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if let Some(want) = sha256
        && got != want
    {
        return Err(format!(
            "({name}) does not match the SHA-256 the record gives it"
        ));
    }
    Ok(((m.dev(), m.ino()), got))
}

/// The process id of the daemon listening on `socket`, when one is.
fn listening(socket: &Path) -> Option<u32> {
    let s = std::os::unix::net::UnixStream::connect(socket).ok()?;
    peer_pid(&s)
}

/// The process id at the other end of a connected unix socket.
#[cfg(target_os = "linux")]
fn peer_pid(s: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for getsockopt to fill, and the
    // descriptor is the stream's, open for the call.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    (r == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

/// The process id at the other end of a connected unix socket.
#[cfg(target_os = "macos")]
fn peer_pid(s: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    // <sys/un.h>: SOL_LOCAL and LOCAL_PEERPID.
    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERPID: libc::c_int = 2;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `pid` and `len` are valid for getsockopt to fill, and the
    // descriptor is the stream's, open for the call.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            SOL_LOCAL,
            LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (r == 0 && pid > 0).then_some(pid as u32)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_pid(_s: &std::os::unix::net::UnixStream) -> Option<u32> {
    None
}

/// Whether process `pid` runs: there, and not a zombie waiting to be
/// reaped.
fn alive(pid: u32) -> bool {
    let Ok(p) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process could be signalled.
    let there = unsafe { libc::kill(p, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if !there {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some((_, after)) = stat.rsplit_once(") ")
    {
        return !after.starts_with('Z');
    }
    // macOS has no /proc: the kernel's own record of the process says
    // whether it is a zombie (a non-zero argument asks for a zombie's
    // too). One the kernel finds no record of while a signal still
    // reaches it is a zombie; one whose record cannot be read otherwise
    // counts as running.
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is `size` bytes for proc_pidinfo to fill, and is
        // read only when it filled all of them.
        let filled = unsafe {
            libc::proc_pidinfo(p, libc::PROC_PIDTBSDINFO, 1, info.as_mut_ptr().cast(), size)
        };
        if filled == size {
            // SAFETY: filled whole above; zeroed before, so every field is
            // a valid integer either way.
            return unsafe { info.assume_init() }.pbi_status != libc::SZOMB;
        }
        if filled <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(steps: &[Vec<String>]) -> Vec<String> {
        steps.iter().map(|s| s.join(" ")).collect()
    }

    /// R-AUP-13: a failed systemd unit is cleared before it is started
    /// again, launchd's agent is kicked, and the other modes start the
    /// daemon as they first did.
    #[test]
    fn r_aup_13_a_rollback_starts_the_daemon_again_by_its_mode() {
        let exe = Path::new("/home/ada/.local/bin/gruntas");
        let env = |k: &str| match k {
            "PATH" => "/usr/bin:/bin".to_string(),
            _ => String::new(),
        };
        let plan = |platform, mode| joined(&restart_steps(platform, mode, 501, exe, &env));
        assert_eq!(
            plan(service::Platform::Systemd, RunMode::Service),
            [
                "systemctl --user reset-failed gruntas-host.service",
                "systemctl --user restart gruntas-host.service"
            ]
        );
        assert_eq!(
            plan(service::Platform::Launchd, RunMode::Service),
            ["launchctl kickstart -k gui/501/com.gruntas.host"]
        );
        assert_eq!(
            plan(service::Platform::Systemd, RunMode::Detached),
            [
                "/usr/bin/env GRUNTAS_HOST_IDLE=0 GRUNTAS_HOST_SERVICE=1 PATH=/usr/bin:/bin /home/ada/.local/bin/gruntas server run"
            ]
        );
        assert_eq!(
            plan(service::Platform::Launchd, RunMode::Started),
            ["/usr/bin/env GRUNTAS_HOST_IDLE=0 /home/ada/.local/bin/gruntas host serve"]
        );
        assert_eq!(
            plan(service::Platform::Systemd, RunMode::OnDemand),
            ["/home/ada/.local/bin/gruntas host serve"]
        );
    }

    /// R-AUP-13: under a systemd service the watcher is a transient user
    /// unit, carrying what it needs as its variables; elsewhere a process of
    /// its own session, run from the last confirmed binary either way.
    #[test]
    fn r_aup_13_the_watcher_is_a_transient_unit_under_systemd_and_its_own_session_elsewhere() {
        assert_eq!(
            Launch::of(RunMode::Service),
            if cfg!(target_os = "linux") {
                Launch::SystemdRun
            } else {
                Launch::Setsid
            }
        );
        for mode in [RunMode::Detached, RunMode::Started, RunMode::OnDemand] {
            assert_eq!(Launch::of(mode), Launch::Setsid);
        }
        let (exe, dir) = (
            Path::new("/home/ada/.local/bin/.gruntas.confirmed"),
            Path::new("/home/ada/.local/bin"),
        );
        let vars = vec![
            ("GRUNTAS_HOME".to_string(), "/home/ada/.gruntas".to_string()),
            ("XDG_RUNTIME_DIR".to_string(), "/run/user/501".to_string()),
        ];
        let unit = unit_name(Path::new("/home/ada/.gruntas"), "2026-12-12T03:10:00Z");
        assert!(
            unit.starts_with("gruntas-trial-") && unit.ends_with("-7f7b0bebd6b9-1797045000000"),
            "{unit}"
        );
        assert_eq!(
            watcher_command(
                Launch::SystemdRun,
                exe,
                dir,
                "2026-12-12T03:10:00Z",
                false,
                &vars,
                &unit
            )
            .join(" "),
            format!(
                "systemd-run --user --collect --quiet --no-block --unit={unit} --setenv=GRUNTAS_HOME=/home/ada/.gruntas --setenv=XDG_RUNTIME_DIR=/run/user/501 /home/ada/.local/bin/.gruntas.confirmed host trial /home/ada/.local/bin 2026-12-12T03:10:00Z"
            )
        );
        assert_eq!(
            watcher_command(
                Launch::Setsid,
                exe,
                dir,
                "2026-12-12T03:10:00Z",
                true,
                &vars,
                ""
            )
            .join(" "),
            "/usr/bin/env GRUNTAS_HOME=/home/ada/.gruntas XDG_RUNTIME_DIR=/run/user/501 /home/ada/.local/bin/.gruntas.confirmed host trial /home/ada/.local/bin 2026-12-12T03:10:00Z start"
        );
    }

    /// R-ONB2-8, D16: a trial needs the new version announced since it
    /// started, on a machine that announced before; a silence no release
    /// causes, or a machine that never announced, asks nothing of it.
    #[test]
    fn r_onb2_8_a_trial_needs_an_announcement_on_the_new_version() {
        use crate::daemon::state::{SYNC_OFF, ServerState};
        let v = "2099.1.2";
        assert_eq!(
            unannounced(None, 7, v),
            None,
            "no record: it never ran here"
        );
        let mut s = ServerState::default();
        s.started(7, v, false, 1_000);
        assert_eq!(
            unannounced(Some(&s), 7, v),
            None,
            "this machine never announced"
        );
        s.announced_at(500);
        assert!(
            unannounced(Some(&s), 7, v).is_some_and(|w| w.contains("announce")),
            "announced before, not since"
        );
        s.announced_at(2_000);
        assert_eq!(unannounced(Some(&s), 7, v), None);
        assert!(
            unannounced(Some(&s), 8, v).is_some(),
            "another daemon's announcement"
        );
        let mut old = s.clone();
        old.version = Some("2099.1.1".into());
        assert!(
            unannounced(Some(&old), 7, v).is_some(),
            "the old version's announcement"
        );
        let mut refused = ServerState::default();
        refused.announced_at(500);
        refused.started(7, v, false, 1_000);
        refused.refused(
            "invalid_presence",
            "the registry could not read the announcement",
            1_500,
        );
        assert!(
            unannounced(Some(&refused), 7, v).is_some(),
            "a refusal of what the new version sent"
        );
        for code in [SYNC_OFF, "network_unreachable", "unauthorized"] {
            refused.refused(code, "…", 1_600);
            assert_eq!(
                unannounced(Some(&refused), 7, v),
                None,
                "{code} is no release's doing"
            );
        }
        // The registry busy or down, by its HTTP status whatever its code:
        // the hosted one says 500 as `internal_server_error`, 429 as
        // `rate_limited`.
        for code in ["internal_server_error", "rate_limited", "http_503"] {
            refused.refused(code, "…", 1_700);
            assert!(
                unannounced(Some(&refused), 7, v).is_some(),
                "{code}, not marked retryable, is the release's"
            );
            refused.last_error.as_mut().unwrap().retryable = true;
            assert_eq!(
                unannounced(Some(&refused), 7, v),
                None,
                "{code}, retryable, is no release's doing"
            );
        }
    }

    /// A daemon that says it is a service with no service manager behind
    /// it is the detached one.
    #[test]
    fn r_aup_13_a_service_daemon_with_no_manager_is_the_detached_one() {
        let none = |_: &str| String::new();
        let systemd = |k: &str| {
            if k == "INVOCATION_ID" {
                "5f2a".to_string()
            } else {
                String::new()
            }
        };
        let launchd = |k: &str| {
            if k == "XPC_SERVICE_NAME" {
                service::LABEL.to_string()
            } else {
                String::new()
            }
        };
        assert_eq!(mode_here(RunMode::Service, &none), RunMode::Detached);
        assert_eq!(mode_here(RunMode::Service, &systemd), RunMode::Service);
        assert_eq!(mode_here(RunMode::Service, &launchd), RunMode::Service);
        assert_eq!(mode_here(RunMode::OnDemand, &none), RunMode::OnDemand);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-trial-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// R-AUP-13: a kept copy is run only as a regular file of the SHA-256
    /// the record gives it, never through a symlink, and only for the
    /// binaries' own names.
    #[test]
    fn r_aup_13_a_kept_copy_is_checked_before_it_is_restored() {
        let dir = scratch("check");
        std::fs::write(dir.join(".gruntas.confirmed"), b"old").unwrap();
        std::fs::write(dir.join("gruntas"), b"new").unwrap();
        let (_, sha) = check(&dir.join(".gruntas.confirmed"), None).unwrap();
        let kept = |name: &str, path: &str, sha256: &str| Binaries {
            version: "2099.1.1".into(),
            files: vec![Kept {
                name: name.into(),
                path: path.into(),
                sha256: sha256.into(),
                ..Kept::default()
            }],
            ..Binaries::default()
        };
        assert!(
            check_all(
                &dir,
                &kept("gruntas", ".gruntas.confirmed", &"0".repeat(64))
            )
            .unwrap_err()
            .contains("does not match the SHA-256")
        );
        assert!(
            check_all(&dir, &kept("bashrc", ".gruntas.confirmed", &sha))
                .unwrap_err()
                .contains("none of gruntas's binaries")
        );
        std::os::unix::fs::symlink(dir.join(".gruntas.confirmed"), dir.join(".gruntas.link"))
            .unwrap();
        assert!(
            check_all(&dir, &kept("gruntas", ".gruntas.link", &sha))
                .unwrap_err()
                .contains("could not be opened")
        );
        restore(&dir, &kept("gruntas", ".gruntas.confirmed", &sha)).unwrap();
        assert_eq!(std::fs::read(dir.join("gruntas")).unwrap(), b"old");
        assert!(
            dir.join(".gruntas.confirmed").exists(),
            "the kept copy stays for the next rollback"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-AUP-16: confirmed plugins a rollback could not put back are no
    /// longer recorded as the live ones; a bundle a later swap recorded is
    /// left alone.
    #[test]
    fn r_aup_16_plugins_not_put_back_are_not_live() {
        let dir = scratch("not-live");
        let bundle = |path: &str| Kept {
            name: place::PLUGINS.into(),
            path: path.into(),
            sha256: "a".repeat(64),
            ..Kept::default()
        };
        let (ours, later) = (
            bundle(".gruntas-plugins.staged-1"),
            bundle(".gruntas-plugins.staged-2"),
        );
        let live = |k: &Kept| {
            state::modify(&dir, |s| {
                (place::set_live_plugins(s, Some(("2099.1.1", k))), true)
            })
            .unwrap()
        };
        live(&ours);
        not_live(&dir, &ours);
        assert!(place::live_plugins(&state::read(&dir).unwrap()).is_none());
        live(&later);
        not_live(&dir, &ours);
        assert_eq!(
            place::live_plugins(&state::read(&dir).unwrap()).map(|(_, k)| k.path),
            Some(later.path)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
