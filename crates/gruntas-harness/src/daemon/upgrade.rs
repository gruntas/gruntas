//! The daemon's hook points for auto-upgrade (the contract is
//! `gruntas_api::autoupgrade`). Each is called where its work belongs, and
//! each does nothing yet. `gruntas host serve` hands them `Options` in every
//! build, a source build's and a test's included; a daemon a test runs in
//! process, with no `server::Options::upgrade`, calls none of them. So each
//! hook acts only where `Options::supported` is `Ok` (R-AUP-1), and reads
//! the time from `Options::seams`, which a debug build's test may have moved.
//!
//! - `Tracker::decide` (AU05): asked by the sweep every second with what
//!   upgrade-idle counts (`Quiet`); a `Restart` ends the daemon at once,
//!   taking no new turn (R-AUP-8, R-AUP-9).
//! - `restart` (AU06): run by `gruntas host serve` once the daemon is down
//!   and its bridges have let go, with how it ended (`Ending`): the swap,
//!   and the daemon back on the new binary by its mode (`RunMode`,
//!   R-AUP-10, R-AUP-11); a code it answers is the process's exit code.
//! - `begin_trial` (AU07): called as the daemon process starts, before it
//!   binds its socket: a version's first start is watched (R-AUP-12), by
//!   the watcher in `trial`, which also rolls a failed one back (R-AUP-13,
//!   R-AUP-14). The restart step records the trial of the version it swaps
//!   in itself (`trial::begin`), before the daemon comes back.
//! - `mark_deliberate_exit` (AU07): called on every way out of the serve
//!   loop, an idle exit, `server stop`, a handover, a signal and a restart,
//!   so the watcher takes none of them for a failure (R-AUP-12).

pub mod trial;

use gruntas_api::autoupgrade::seams::Seams;
use std::path::PathBuf;
use std::time::Instant;

/// What the daemon's auto-upgrade hooks, and the checker, are handed.
#[derive(Clone)]
pub struct Options {
    /// The daemon's own binary, captured once as it started and never
    /// resolved again after a swap (R-AUP-11). Its directory holds the
    /// binary-state record.
    pub exe: PathBuf,
    /// Its gruntas home: the per-home record (`autoupgrade::home`).
    pub home: PathBuf,
    /// The release source, the verifier, the clock and the running version
    /// (`seams.version`), a debug build's test stand-ins included.
    pub seams: Seams,
    /// Whether auto-upgrade may run here at all, or why not
    /// (`autoupgrade::policy::supported`, R-AUP-1), judged once at start.
    /// The settings, the receipt and a pause are read again each time.
    pub supported: Result<(), String>,
}

/// How a daemon runs, which decides how it comes back after a restart
/// (R-AUP-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// A systemd user unit or launchd agent: it exits with a code its
    /// manager restarts on.
    Service,
    /// setsid plus an `@reboot` crontab line: it is spawned again with
    /// `service::detached`'s arguments.
    Detached,
    /// Told to stay by `gruntas server start`: it comes back still told to.
    Started,
    /// Exits after its idle window: that exit is its restart (R-AUP-10).
    OnDemand,
}

impl RunMode {
    /// The mode `server status` names (`server::Options::mode`). A daemon
    /// the detached line started says `service` there too: AU06 tells the
    /// two apart.
    pub fn of(mode: Option<&str>) -> RunMode {
        match mode {
            Some("service") => RunMode::Service,
            Some("detached") => RunMode::Detached,
            Some("started") => RunMode::Started,
            _ => RunMode::OnDemand,
        }
    }
}

/// What upgrade-idle counts, as the daemon sees it at one sweep (R-AUP-8).
/// AU05 adds what it needs (a busy backend, a process the daemon spawned).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quiet {
    /// Turns running.
    pub turns: usize,
    /// Clients connected that are not background ones.
    pub clients: usize,
    /// Permission prompts held for a phone.
    pub held_prompts: usize,
    /// List changes made off the thread and not answered yet.
    pub list_changes: u32,
    /// A handover to the service is under way.
    pub handover: bool,
}

/// Why the daemon restarts now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Upgrade-idle inside the window.
    Window,
    /// The staged release fixes a security issue (D3).
    Security,
    /// Three windows in a row ended with the restart pending (D7).
    MissedWindows,
}

/// A restart onto the staged release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restart {
    /// The staged version it restarts onto.
    pub version: String,
    pub why: Why,
}

/// How the serve loop ended: every one of them a deliberate exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// The idle window passed with nothing running.
    Idle,
    /// A client asked it to stop (`server stop`).
    Stopped,
    /// SIGTERM or SIGINT.
    Signalled,
    /// Handed over to the service (R-SRV-6).
    HandedOver,
    /// Upgrade-idle, onto a staged release (`Tracker::decide`).
    Restart(Restart),
}

/// The restart decision's memory between sweeps: how long the daemon has
/// been upgrade-idle, and what it last read of the records.
#[derive(Debug, Default)]
pub struct Tracker {}

impl Tracker {
    /// AU05 fills this: whether to restart now, from `quiet` at `now`
    /// (10 unbroken minutes of it, by `opts.seams.clock` where a test moves
    /// time), the staged release, the window and the windows missed since
    /// the restart has been pending. None until then.
    pub fn decide(&mut self, opts: &Options, quiet: Quiet, now: Instant) -> Option<Restart> {
        let _ = (opts, quiet, now);
        None
    }
}

/// AU06 fills this: once the daemon is down, its runtime gone and its
/// bridges' leases given back, how it `ended`: the staged binaries swapped
/// in (on a restart, and on an on-demand daemon's idle exit), then the
/// daemon back on them by `mode`. A code answered is the one the process
/// exits with (a service's dedicated restart code); none exits as before.
pub fn restart(opts: &Options, mode: RunMode, ended: &Ending) -> Result<Option<i32>, String> {
    let _ = (opts, mode, ended);
    Ok(None)
}

/// As the daemon process starts, running in `mode` (`trial::mode_here`):
/// its version's first start put on trial and the watcher started, unless
/// it is the last confirmed version or a watcher watches it already
/// (R-AUP-12, R-AUP-13). Whatever the trial cannot do is said in the log;
/// the daemon starts all the same.
pub fn begin_trial(opts: &Options, mode: RunMode) {
    let start = trial::Start { version: opts.seams.version.clone(), mode, daemon: Some(std::process::id()), start: false };
    match trial::begin(opts, &start, &gruntas_api::home::process_env) {
        Ok(trial::Begun::Watching(at)) => eprintln!("auto-upgrade: {} is on trial from {at}: it is confirmed after 5 minutes, or rolled back", start.version),
        Ok(_) => {}
        Err(e) => eprintln!("auto-upgrade: {e}"),
    }
}

/// The deliberate-exit mark, written to the binary-state record before the
/// daemon exits, however it `ended` (each way is deliberate), when its
/// version is on trial for its home (R-AUP-12). Another home's trial of the
/// same binaries is that home's daemon's to end. Blocking: on the way out,
/// with nobody left to serve.
pub fn mark_deliberate_exit(opts: &Options, ended: &Ending) {
    let _ = ended;
    let Some(dir) = opts.exe.parent() else { return };
    if opts.supported.is_err() || !gruntas_api::autoupgrade::state::BinaryState::path(dir).exists() {
        return;
    }
    let (home, me, now) = (opts.home.display().to_string(), std::process::id(), opts.seams.clock.now());
    let marked = gruntas_api::autoupgrade::state::modify(dir, |s| match s.trial.as_mut() {
        Some(t) if t.version == opts.seams.version && t.home == home && t.daemon.is_none_or(|d| d == me) && t.deliberate_exit.is_none() => {
            t.deliberate_exit = Some(now.to_string());
            ((), true)
        }
        _ => ((), false),
    });
    if let Err(e) = marked {
        eprintln!("auto-upgrade: the deliberate-exit mark could not be written: {e}");
    }
}
