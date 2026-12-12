//! The daemon's hook points for auto-upgrade (the contract is
//! `gruntas_api::autoupgrade`). Each is called where its work belongs, and
//! each does nothing yet: a daemon without `server::Options::upgrade` (a
//! test's, a source build's) never calls them, and with it they decide
//! nothing and change nothing until their tickets fill them.
//!
//! - `Tracker::decide` (AU05): asked by the sweep every second with what
//!   upgrade-idle counts (`Quiet`); a `Restart` ends the daemon at once,
//!   taking no new turn (R-AUP-8, R-AUP-9).
//! - `restart` (AU06): run once the daemon is down, with how it ended
//!   (`Ending`): the swap, and the daemon back on the new binary by its
//!   mode (`RunMode`, R-AUP-10, R-AUP-11).
//! - `begin_trial` (AU07): called as the daemon process starts, before it
//!   binds its socket: a version's first start is watched (R-AUP-12).
//! - `mark_deliberate_exit` (AU07): called on every way out of the serve
//!   loop, an idle exit, `server stop`, a handover, a signal and a restart,
//!   so the watcher takes none of them for a failure (R-AUP-12).

use std::path::PathBuf;
use std::time::Instant;

/// What the daemon's auto-upgrade hooks are handed.
#[derive(Debug, Clone)]
pub struct Options {
    /// The daemon's own binary, captured once as it started and never
    /// resolved again after a swap (R-AUP-11).
    pub exe: PathBuf,
    /// Its gruntas home: the per-home record (`autoupgrade::home`).
    pub home: PathBuf,
    /// The running version (`autoupgrade::seams::own_version`).
    pub version: String,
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
    /// (10 unbroken minutes of it), the staged release, the window and
    /// the windows missed since the restart has been pending. None until
    /// then.
    pub fn decide(&mut self, opts: &Options, quiet: Quiet, now: Instant) -> Option<Restart> {
        let _ = (opts, quiet, now);
        None
    }
}

/// AU06 fills this: once the daemon is down, its runtime gone, how it
/// `ended`: the staged binaries swapped in (on a restart, and on an
/// on-demand daemon's idle exit), then the daemon back on them by `mode`.
pub fn restart(opts: &Options, mode: RunMode, ended: &Ending) -> Result<(), String> {
    let _ = (opts, mode, ended);
    Ok(())
}

/// AU07 fills this: as the daemon process starts, a version's first start
/// is put on trial and its watcher started (R-AUP-12, R-AUP-13).
pub fn begin_trial(opts: &Options) {
    let _ = opts;
}

/// AU07 fills this: the deliberate-exit mark, written to the binary-state
/// record before the daemon exits however it `ended` (R-AUP-12). Blocking:
/// on the way out, with nobody left to serve.
pub fn mark_deliberate_exit(opts: &Options, ended: &Ending) {
    let _ = (opts, ended);
}
