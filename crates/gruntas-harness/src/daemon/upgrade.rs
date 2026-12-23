//! The daemon's hook points for auto-upgrade (the contract is
//! `gruntas_api::autoupgrade`), each called where its work belongs.
//! `gruntas host serve` hands them `Options` in every
//! build, a source build's and a test's included; a daemon a test runs in
//! process, with no `server::Options::upgrade`, calls none of them. So each
//! hook acts only where `Options::supported` is `Ok` (R-AUP-1), and reads
//! the time from `Options::seams`, which a debug build's test may have moved.
//!
//! - `Tracker::decide` (AU05): asked by the sweep every second, of a daemon
//!   that never idle-exits, with what upgrade-idle counts (`Quiet`). Ten
//!   unbroken quiet minutes by the seams' clock, then a staged release
//!   newer than the running one, then inside the window, or a security fix,
//!   or three windows missed: a `Restart` ends the daemon at once, taking
//!   no new turn (R-AUP-8, R-AUP-9). A machine's first version, inside its
//!   first-start trial, announced and never at work since it started,
//!   takes a staged release at once, at any hour (`Why::Fresh`), and keeps
//!   itself as the version to roll back to (D16).
//! - `restart` (AU06): run by `gruntas host serve` once the daemon is down
//!   and its bridges have let go, with how it ended (`Ending`): the staged
//!   binaries and plugins swapped in (`place::swap`), then the daemon back
//!   on them by its mode (`comeback`): a service exits with `RESTART_CODE`,
//!   which its unit or agent restarts on; a detached daemon is spawned
//!   again as its `@reboot` line starts it; a started one is spawned again
//!   with no idle window. An on-demand daemon's idle exit swaps and is
//!   gone: the next start runs the new binary (R-AUP-10, R-AUP-11).
//! - `begin_trial` (AU07): called as the daemon process starts, before it
//!   binds its socket: a version's first start is watched (R-AUP-12), by
//!   the watcher in `trial`, which also rolls a failed one back (R-AUP-13,
//!   R-AUP-14). The restart step records the trial of the version it swaps
//!   in itself (`trial::begin`), before the daemon comes back.
//! - `mark_deliberate_exit` (AU07): called on every way out of the serve
//!   loop, an idle exit, `server stop`, a handover, a signal and a restart,
//!   so the watcher takes none of them for a failure (R-AUP-12).

pub mod trial;

use gruntas_api::autoupgrade::place;
use gruntas_api::autoupgrade::policy::{self, MISSED_WINDOWS};
use gruntas_api::autoupgrade::release::version_less;
use gruntas_api::autoupgrade::seams::Seams;
use gruntas_api::autoupgrade::state::{self, Binaries, BinaryState, HaltKind};
use gruntas_api::autoupgrade::{Mode, Settings, home};
use jiff::{SignedDuration, Timestamp};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// How long nothing upgrade-idle counts may run before the daemon restarts
/// onto a staged release (R-AUP-8): an overnight agent loop leaves seconds
/// between its turns, never ten minutes.
pub const UPGRADE_IDLE: SignedDuration = SignedDuration::from_mins(10);
/// How often an upgrade-idle daemon looks at the records again, once it has
/// been quiet long enough: a release staged, the window opened.
const LOOK_EVERY: SignedDuration = SignedDuration::from_mins(1);
/// How often a daemon that may still take a release fresh (`fresh`) looks
/// at the records, by the sweep's own monotonic time: a release staged, its
/// announcement up.
const FRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(5);
/// How long nothing upgrade-idle counts may run before a daemon whose
/// binary a newer release has replaced (a person's `gruntas upgrade`, or
/// another daemon's swap) restarts onto it (A19): long enough that an agent
/// loop's next turn comes first, short enough that the person's other
/// machines see the new version within minutes. It needs no window: the
/// binary changed already, and the daemon runs the old one.
pub const REPLACED_IDLE: SignedDuration = SignedDuration::from_secs(30);
/// How often a quiet daemon looks whether its binary was replaced.
const REPLACED_LOOK_EVERY: SignedDuration = SignedDuration::from_secs(5);
/// The code a service's daemon exits with to restart onto a staged release:
/// not 0, so a unit or agent an earlier release wrote (`Restart=on-failure`,
/// `KeepAlive` with `SuccessfulExit` false) restarts on it too; one written
/// since restarts on any exit it was not told of (D16). EX_TEMPFAIL.
pub const RESTART_CODE: i32 = 75;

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

/// What upgrade-idle counts, as the daemon sees it at one sweep (R-AUP-8):
/// each of these would be cut short by the daemon's exit, or by the end of
/// whatever it spawned that goes with it (a service's whole unit).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quiet {
    /// Turns running.
    pub turns: usize,
    /// Clients connected that are not background ones.
    pub clients: usize,
    /// Of `clients`, those that have only asked how the daemon is or set
    /// how it runs (`gruntas server status`, `doctor`, `server start`):
    /// they hold the restart as any client does, but are no work done for
    /// the fresh restart (`Quiet::worked`).
    pub lookers: usize,
    /// Backends busy with work of their own between turns (`Host::background`).
    pub busy_backends: usize,
    /// Launched sessions whose process may still run, one waiting on the
    /// person included (`Tasks::at_work`).
    pub spawned: usize,
    /// Commands from the person's other devices being run, and the
    /// `gruntas sync take`s they started (`sync::commands::in_flight`).
    pub commands: usize,
    /// Launched sessions rollover is moving to another account.
    pub moving: usize,
    /// Permission prompts held for a phone.
    pub held_prompts: usize,
    /// List changes made off the thread and not answered yet.
    pub list_changes: u32,
    /// A handover to the service is under way.
    pub handover: bool,
}

impl Quiet {
    /// Nothing at all is running or waiting.
    pub fn quiet(&self) -> bool {
        *self == Quiet::default()
    }

    /// Something is at work: anything upgrade-idle counts but a client that
    /// only looked. What holds the fresh restart for good.
    pub fn worked(&self) -> bool {
        !Quiet {
            clients: self.clients.saturating_sub(self.lookers),
            lookers: 0,
            ..*self
        }
        .quiet()
    }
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
    /// A machine's first version, on its first-start trial, announced and
    /// never at work since it started: a machine just added takes the
    /// newest release at once, at any hour, and keeps the version it joined
    /// on to roll back to (D16, R-AUP-8, R-AUP-13).
    Fresh,
    /// Its binary is a newer release already (`replaced`, A19): nothing
    /// to swap in, only to start again.
    Replaced,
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

/// The restart decision's memory between sweeps: since when the daemon has
/// been upgrade-idle, when it last looked at the records, and what it knows
/// of the fresh restart (`Tracker::fresh`) for as long as it runs.
#[derive(Debug, Default)]
pub struct Tracker {
    quiet_since: Option<Timestamp>,
    looked: Option<Timestamp>,
    /// When it last looked for the fresh restart, by the sweep's time.
    fresh_looked: Option<Instant>,
    /// A sweep since the daemon started saw work (`Quiet::worked`):
    /// anything upgrade-idle counts but a client that only looked. Never
    /// cleared (`reset` keeps it).
    worked: bool,
    /// The records said it is not on its machine's first version inside
    /// that version's first-start trial: that never comes back for the
    /// same process.
    not_first: bool,
    /// When it last looked whether its binary was replaced.
    looked_replaced: Option<Timestamp>,
}

/// What the fresh restart's look found.
enum Fresh {
    /// Restart now.
    Take(String),
    /// Not now: the ordinary rule decides.
    NotNow,
    /// Never, for this process: not its machine's first version on trial.
    Never,
}

impl Tracker {
    /// Work done since the daemon started, seen between sweeps (a client
    /// that asked for more than how it is): the fresh restart is off.
    pub fn worked(&mut self) {
        self.worked = true;
    }

    /// What upgrade-idle counts, seen at a sweep that does not decide (an
    /// on-demand daemon's): the quiet starts again, and work is remembered.
    pub fn reset(&mut self, quiet: Quiet) {
        let worked = self.worked || quiet.worked();
        *self = Tracker {
            worked,
            not_first: self.not_first,
            ..Tracker::default()
        };
    }

    /// Whether to restart now (R-AUP-8, R-AUP-9): `quiet` unbroken for
    /// `UPGRADE_IDLE` by `opts.seams.clock` (a machine asleep counts as
    /// quiet, which it is), then a staged release newer than the running
    /// one (`pending`), and the moment inside the window, or the release a
    /// security fix, or `MISSED_WINDOWS` windows ended since the restart has
    /// been pending (`home::HomeState::pending_since`). Asked only of a
    /// daemon that never idle-exits: an on-demand one's idle exit is its
    /// restart (R-AUP-10). The records are read at most once a minute, and
    /// only once the daemon is upgrade-idle. `now` is the sweep's own
    /// monotonic time.
    ///
    /// Before all that, the fresh restart (`fresh`): a daemon that has
    /// done no work since it started, on its machine's first version inside
    /// its first-start trial, restarts onto a staged release at once, with
    /// no ten minutes and no window, once it serves announced. While it
    /// still may, the records are read every `FRESH_EVERY` of `now`.
    // blocking: two small files, at most once a minute (every five seconds
    // while the fresh restart may still come), and only when no work at all
    // runs.
    pub fn decide(&mut self, opts: &Options, quiet: Quiet, now: Instant) -> Option<Restart> {
        if opts.supported.is_err() {
            return None;
        }
        let at = opts.seams.clock.now();
        if !quiet.quiet() {
            self.reset(quiet);
            return None;
        }
        // A clock set back starts the quiet again rather than counting it.
        let since = *self.quiet_since.get_or_insert(at);
        if at < since {
            self.reset(quiet);
            self.quiet_since = Some(at);
            return None;
        }
        if !self.worked
            && !self.not_first
            && self
                .fresh_looked
                .is_none_or(|l| now.saturating_duration_since(l) >= FRESH_EVERY)
        {
            self.fresh_looked = Some(now);
            match fresh(opts) {
                Fresh::Take(version) => {
                    return Some(Restart {
                        version,
                        why: Why::Fresh,
                    });
                }
                Fresh::NotNow => {}
                Fresh::Never => self.not_first = true,
            }
        }
        let quiet_for = at.duration_since(since);
        if quiet_for >= REPLACED_IDLE
            && !self
                .looked_replaced
                .is_some_and(|l| at >= l && at.duration_since(l) < REPLACED_LOOK_EVERY)
        {
            self.looked_replaced = Some(at);
            if let Some(version) = replaced(opts) {
                return Some(Restart {
                    version,
                    why: Why::Replaced,
                });
            }
        }
        if quiet_for < UPGRADE_IDLE {
            return None;
        }
        if self
            .looked
            .is_some_and(|l| at >= l && at.duration_since(l) < LOOK_EVERY)
        {
            return None;
        }
        self.looked = Some(at);
        let (staged, settings) = match pending(opts) {
            Ok(Some(p)) => p,
            Ok(None) => return None,
            Err(e) => {
                eprintln!("auto-upgrade: {e}");
                return None;
            }
        };
        let zone = opts.seams.clock.zone();
        let why = if policy::inside_window(settings.window, at, &zone) {
            Why::Window
        } else if staged.security {
            Why::Security
        } else {
            let since = home::read(&home::path(&opts.home)).pending().unwrap_or(at);
            if policy::windows_missed(settings.window, since, at, &zone) >= MISSED_WINDOWS {
                Why::MissedWindows
            } else {
                return None;
            }
        };
        Some(Restart {
            version: staged.version,
            why,
        })
    }
}

/// The fresh restart's look (R-AUP-8, R-AUP-9, D16), asked only of a daemon
/// quiet now that has done no work since it started: `Take` when the
/// binaries' record has nothing confirmed and this home's first-start trial
/// of the running version still open, this daemon serves announced
/// (`serving_announced`), and a release is pending (`pending`: auto-upgrade
/// on, not paused, a receipt). The window is not asked: a machine that has
/// done no work has nothing to interrupt. `Never` once the record says this
/// is not its machine's first version on trial; `NotNow` otherwise.
fn fresh(opts: &Options) -> Fresh {
    let Some(dir) = opts.exe.parent() else {
        return Fresh::Never;
    };
    if !BinaryState::path(dir).exists() {
        return Fresh::Never;
    }
    let Ok(record) = state::read(dir) else {
        return Fresh::NotNow;
    };
    let home = opts.home.display().to_string();
    let me = std::process::id();
    let first = record.confirmed.is_none()
        && record.trial.as_ref().is_some_and(|t| {
            t.version == opts.seams.version
                && t.home == home
                && t.deliberate_exit.is_none()
                && t.daemon.is_none_or(|d| d == me)
        });
    if !first {
        return Fresh::Never;
    }
    if !serving_announced(
        crate::daemon::state::read(&opts.home).as_ref(),
        me,
        &opts.seams.version,
        jiff::Timestamp::now().as_millisecond(),
    ) {
        return Fresh::NotNow;
    }
    match pending(opts) {
        Ok(Some((staged, _))) => Fresh::Take(staged.version),
        _ => Fresh::NotNow,
    }
}

/// Whether the daemon `pid` of `version` reads `serving, announced` by the
/// home's `server.json` (`state`) at `now_ms`: it answers, and its own
/// announcement since it started is up and fresh, with no refusal since;
/// or automatic sync is off here by the person's choice, which it says
/// itself. A machine that never announced, or not set up to sync, is not:
/// unlike the trial's `trial::unannounced`, the fresh restart waits for the
/// person's other machines to see this one first.
pub fn serving_announced(
    state: Option<&crate::daemon::state::ServerState>,
    pid: u32,
    version: &str,
    now_ms: i64,
) -> bool {
    use crate::daemon::state::FRESH_MS;
    let Some(s) = state
        .filter(|s| s.answering && s.pid == Some(pid) && s.version.as_deref() == Some(version))
    else {
        return false;
    };
    if s.sync_off() {
        return true;
    }
    let since_start = s
        .last_announce_ms
        .zip(s.started_ms)
        .is_some_and(|(at, since)| at >= since);
    s.announced
        && since_start
        && s.last_error.is_none()
        && s.last_announce_ms.is_some_and(|at| now_ms - at < FRESH_MS)
}

/// The newer release this daemon's binary was replaced with, if it was
/// (A19): the binaries beside it are known to be a release newer than the
/// one running (`newest_here`: a person's `gruntas upgrade`, as its receipt
/// says, or another daemon's swap), and the file at its path is no longer
/// the one it started from, when that was captured. Whatever
/// auto-upgrade's setting: the person put it there, or allowed it to be.
pub fn replaced(opts: &Options) -> Option<String> {
    let dir = opts.exe.parent()?;
    let running = opts.seams.version.as_str();
    if !gruntas_api::autoupgrade::release::is_release(running) || !BinaryState::path(dir).exists() {
        return None;
    }
    let record = state::read(dir).ok()?;
    let newest = newest_here(running, &record);
    if !version_less(running, newest) {
        return None;
    }
    let file = std::fs::metadata(&opts.exe).ok().map(|m| {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    });
    if super::own_file().is_some_and(|own| file == Some(own)) {
        return None;
    }
    Some(newest.to_string())
}

/// The global config.json's auto-upgrade settings, read again each time
/// (R-AUP-3); one that does not read is an error, which is off.
pub fn settings(home: &Path) -> Result<Settings, String> {
    let path = home.join(gruntas_api::home::CONFIG);
    let config = match std::fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| {
            format!(
                "{} is not valid JSON: {e}, so this machine does not upgrade itself",
                path.display()
            )
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    Settings::read(&config).map_err(|e| {
        format!(
            "{}: {e}, so this machine does not upgrade itself",
            path.display()
        )
    })
}

/// The staged release this daemon would restart onto, with the settings it
/// was judged under: one newer than the running version, beside binaries
/// that carry a receipt, with auto-upgrade neither off nor paused. A
/// release blocked since was staged and verified before, and still goes.
pub fn pending(opts: &Options) -> Result<Option<(Binaries, Settings)>, String> {
    let settings = settings(&opts.home)?;
    let Some(dir) = opts.exe.parent() else {
        return Ok(None);
    };
    if settings.mode == Mode::Off || !BinaryState::path(dir).exists() {
        return Ok(None);
    }
    let record = state::read(dir)?;
    if record.receipt.is_none()
        || record
            .halt
            .as_ref()
            .is_some_and(|h| h.kind != HaltKind::Blocked)
    {
        return Ok(None);
    }
    let here = newest_here(&opts.seams.version, &record).to_string();
    Ok(record
        .staged
        .filter(|s| version_less(&here, &s.version))
        .map(|s| (s, settings)))
}

/// The newest version these binaries are known to be: the running one, the
/// one a person's `gruntas upgrade` put in (its receipt), the one another
/// daemon swapped in (on trial) and the last confirmed — less any a
/// rollback skipped. Only a release newer than this is staged or swapped
/// in, so a daemon still running an older version never swaps a newer one
/// back.
pub fn newest_here<'a>(running: &'a str, record: &'a BinaryState) -> &'a str {
    let known = [
        record.receipt.as_ref().map(|r| r.version.as_str()),
        record.trial.as_ref().map(|t| t.version.as_str()),
        record.confirmed.as_ref().map(|c| c.version.as_str()),
    ];
    known
        .into_iter()
        .flatten()
        .filter(|v| {
            gruntas_api::autoupgrade::release::is_release(v)
                && !record.skipped.iter().any(|s| s == v)
        })
        .fold(
            running,
            |newest, v| if version_less(newest, v) { v } else { newest },
        )
}

/// `host.lock` and the socket of a daemon that decided to restart, taken
/// before its socket went (`server::serve`): held through the wind-down
/// and the swap, let go once a daemon is spawned again, or as a service's
/// process exits.
static HELD: std::sync::Mutex<Option<super::Lock>> = std::sync::Mutex::new(None);

/// Holds `lock`, `host.lock`, through the restart (`restart`).
pub fn hold_through_restart(lock: super::Lock) {
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock);
}

/// `host.lock` let go. Not held until the spawned daemon answers: held so,
/// the daemon coming back failed its trial's first start under load.
fn let_go() {
    drop(HELD.lock().unwrap_or_else(|e| e.into_inner()).take());
}

/// The staging that would not swap in taken out of the record and its
/// files removed, so the daemon back on the old binaries does not decide
/// the same restart again ten minutes on: the next check stages it anew.
fn unstage(opts: &Options, version: &str) {
    let Some(dir) = opts.exe.parent() else { return };
    let taken = state::modify(dir, |s| {
        let mine = s.staged.as_ref().is_some_and(|b| b.version == version);
        (if mine { s.staged.take() } else { None }, mine)
    });
    match taken {
        Ok(Some(b)) => {
            for k in b.files.iter().chain(b.plugins.iter()) {
                let _ = std::fs::remove_file(dir.join(&k.path));
            }
            eprintln!(
                "auto-upgrade: {version} is no longer staged: the next check stages it again"
            );
        }
        Ok(None) => {}
        Err(e) => eprintln!("auto-upgrade: {version} could not be unstaged: {e}"),
    }
}

/// How a daemon comes back after its restart, by its mode (R-AUP-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comeback {
    /// The process exits with this code, and its service manager starts it
    /// again: `RESTART_CODE`, which a systemd unit and a launchd agent
    /// restart on, whichever release wrote them.
    Exit(i32),
    /// This command is spawned in a session of its own, then the process
    /// exits.
    Spawn(Vec<String>),
    /// Nothing starts it: the next gruntas that needs it does.
    Nothing,
}

/// How a daemon of binary `exe` running in `mode` comes back, `env` its
/// environment: a service exits for its manager to restart; a detached
/// daemon is spawned as `service::detached` starts it, the service's
/// variables and all; a started one as `host serve` with no idle window,
/// so it is still told to stay; an on-demand one is not started.
pub fn comeback(mode: RunMode, exe: &Path, env: &dyn Fn(&str) -> String) -> Comeback {
    let env_cmd = "/usr/bin/env".to_string();
    match mode {
        RunMode::Service => Comeback::Exit(RESTART_CODE),
        RunMode::Detached => {
            Comeback::Spawn([vec![env_cmd], super::service::detached(exe, env)].concat())
        }
        RunMode::Started => Comeback::Spawn(vec![
            env_cmd,
            "GRUNTAS_HOST_IDLE=0".into(),
            exe.display().to_string(),
            "host".into(),
            "serve".into(),
        ]),
        RunMode::OnDemand => Comeback::Nothing,
    }
}

/// Once the daemon is down, its runtime gone and its bridges' leases given
/// back, how it `ended`: on a restart, the staged binaries and plugins
/// swapped in, then the daemon back by `mode` (`comeback`), on the new
/// binaries, or on the old ones should the swap fail, so it is never left
/// without one; on an on-demand daemon's idle exit, the staged release
/// swapped in when one is pending, and nothing started (R-AUP-10). Any
/// other ending does neither. A code answered is the one the process exits
/// with; none exits as before.
pub fn restart(opts: &Options, mode: RunMode, ended: &Ending) -> Result<Option<i32>, String> {
    let env = &gruntas_api::home::process_env;
    if opts.supported.is_err() {
        return Ok(None);
    }
    match ended {
        Ending::Restart(r) => {
            // An on-demand daemon only decides once `server start` has told
            // it to stay: it comes back so.
            let mode = if mode == RunMode::OnDemand {
                RunMode::Started
            } else {
                mode
            };
            // Still pending as the daemon goes: a person's `gruntas upgrade`
            // since the decision is not swapped back. A replaced binary is
            // in place already, and its trial, if any, its installer's.
            let still = pending(opts)
                .ok()
                .flatten()
                .is_some_and(|(s, _)| s.version == r.version);
            let swapped = match r.why {
                Why::Replaced => Err(String::new()),
                _ if still => swap(opts, r.why == Why::Fresh),
                _ => Err("it is no longer newer than these binaries".into()),
            };
            match swapped {
                Err(_) if r.why == Why::Replaced => eprintln!(
                    "auto-upgrade: this binary was replaced by {}, restarting onto it as a {} daemon",
                    r.version,
                    mode_words(mode)
                ),
                Ok(v) => {
                    eprintln!(
                        "auto-upgrade: swapped in {v} ({}), restarting as a {} daemon",
                        why_words(r.why),
                        mode_words(mode)
                    );
                    // A service's plugins before its trial, whose clock
                    // starts at once though the manager starts it only
                    // once this process is gone; a spawned daemon's once it
                    // is back and the lock let go (below).
                    if mode == RunMode::Service {
                        refresh_plugins(opts, env);
                    }
                    on_trial(opts, &v, mode, false, env);
                }
                Err(e) => {
                    eprintln!(
                        "auto-upgrade: {} was not swapped in: {e}. Restarting on {}",
                        r.version, opts.seams.version
                    );
                    unstage(opts, &r.version);
                }
            }
            match comeback(mode, &opts.exe, env) {
                Comeback::Exit(code) => Ok(Some(code)),
                Comeback::Spawn(argv) => {
                    let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
                    // A service's marker inherited from whoever ran the
                    // detached daemon would make the new one take itself
                    // for a service (`trial::mode_here`).
                    let spawned = super::spawn_detached_without(
                        Path::new(&argv[0]),
                        &args,
                        &opts.home.join("host.log"),
                        &["INVOCATION_ID"],
                    );
                    if let Err(e) = spawned {
                        let_go();
                        return Err(format!("the daemon could not be started again: {e}"));
                    }
                    let_go();
                    refresh_plugins(opts, env);
                    Ok(None)
                }
                Comeback::Nothing => {
                    let_go();
                    Ok(None)
                }
            }
        }
        Ending::Idle if mode == RunMode::OnDemand => {
            let Some((staged, _)) = pending(opts)? else {
                return Ok(None);
            };
            let v = swap(opts, false)
                .map_err(|e| format!("{} was not swapped in: {e}", staged.version))?;
            eprintln!(
                "auto-upgrade: swapped in {v} as the daemon exits idle: it runs from the next start"
            );
            refresh_plugins(opts, env);
            // Its watcher starts it, so its first start is now, and watched,
            // even when its binaries cannot run at all.
            on_trial(opts, &v, mode, true, env);
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// The staged binaries and plugins swapped in beside `opts.exe`, the live
/// ones kept as the last confirmed version when they are still the running
/// binary's file (`place::swap`), on trial or not when `keep_on_trial` (the
/// fresh restart's, `Why::Fresh`). Answers the version swapped in.
fn swap(opts: &Options, keep_on_trial: bool) -> Result<String, String> {
    let dir = opts
        .exe
        .parent()
        .ok_or_else(|| format!("{} is in no directory", opts.exe.display()))?;
    let how = place::Swap {
        live: Some(opts.seams.version.clone()),
        by: None,
        now: opts.seams.clock.now(),
        running: super::own_file(),
        keep_on_trial,
    };
    let step = crate::plugins::swap_step(&opts.home);
    place::swap(dir, &how, Some(&step)).map(|s| s.version)
}

/// The trial of `version`, just swapped in, recorded before the daemon
/// comes back on it (`trial::begin`), so a release whose binaries cannot
/// run at all is watched too and rolled back (R-AUP-12, R-AUP-13). The
/// watcher starts the daemon itself when `start` (after an on-demand
/// daemon's idle exit, when nobody else would soon).
fn on_trial(
    opts: &Options,
    version: &str,
    mode: RunMode,
    start: bool,
    env: &dyn Fn(&str) -> String,
) {
    let s = trial::Start {
        version: version.into(),
        mode,
        daemon: None,
        start,
    };
    match trial::begin(opts, &s, env) {
        Ok(trial::Begun::Watching(at)) => {
            eprintln!("auto-upgrade: {version} is on trial from {at}")
        }
        Ok(_) => {}
        Err(e) => eprintln!("auto-upgrade: {e}"),
    }
}

/// Each harness's plugin updated from the bundles just swapped in, within
/// the plugin step's own budget (R-AUP-16), said in the log.
fn refresh_plugins(opts: &Options, env: &dyn Fn(&str) -> String) {
    let note = |_: &str| {};
    for line in crate::plugins::refresh(
        &crate::plugins::Here {
            env,
            note: &note,
            on: None,
        },
        &opts.home,
    ) {
        eprintln!("auto-upgrade: {line}");
    }
}

fn why_words(why: Why) -> &'static str {
    match why {
        Why::Window => "idle inside the window",
        Why::Security => "a security fix, idle",
        Why::MissedWindows => "idle, three windows missed",
        Why::Fresh => "a machine just added, announced and never at work",
        Why::Replaced => "idle, its binary replaced",
    }
}

fn mode_words(mode: RunMode) -> &'static str {
    match mode {
        RunMode::Service => "service",
        RunMode::Detached => "detached",
        RunMode::Started => "started",
        RunMode::OnDemand => "on-demand",
    }
}

/// As the daemon process starts, running in `mode` (`trial::mode_here`):
/// its version's first start put on trial and the watcher started, unless
/// it is the last confirmed version or a watcher watches it already
/// (R-AUP-12, R-AUP-13). Whatever the trial cannot do is said in the log;
/// the daemon starts all the same.
pub fn begin_trial(opts: &Options, mode: RunMode) {
    let start = trial::Start {
        version: opts.seams.version.clone(),
        mode,
        daemon: Some(std::process::id()),
        start: false,
    };
    match trial::begin(opts, &start, &gruntas_api::home::process_env) {
        Ok(trial::Begun::Watching(at)) => eprintln!(
            "auto-upgrade: {} is on trial from {at}: it is confirmed after 5 minutes, or rolled back",
            start.version
        ),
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
    if opts.supported.is_err() || !gruntas_api::autoupgrade::state::BinaryState::path(dir).exists()
    {
        return;
    }
    let (home, me, now) = (
        opts.home.display().to_string(),
        std::process::id(),
        opts.seams.clock.now(),
    );
    let marked = gruntas_api::autoupgrade::state::modify(dir, |s| match s.trial.as_mut() {
        Some(t)
            if t.version == opts.seams.version
                && t.home == home
                && t.daemon.is_none_or(|d| d == me)
                && t.deliberate_exit.is_none() =>
        {
            t.deliberate_exit = Some(now.to_string());
            ((), true)
        }
        _ => ((), false),
    });
    if let Err(e) = marked {
        eprintln!("auto-upgrade: the deliberate-exit mark could not be written: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_api::autoupgrade::seams::{ManualClock, Verdict};
    use gruntas_api::autoupgrade::state::{Installer, Kept, Receipt};
    use jiff::tz::TimeZone;
    use std::sync::Arc;

    /// Binaries of version 2099.1.2 with a receipt in a scratch directory,
    /// a release staged beside them, and a home whose config.json says
    /// `config`; the clock at `at`, in UTC.
    struct Setup {
        root: PathBuf,
        opts: Options,
        clock: Arc<ManualClock>,
        /// The sweeps' monotonic time: `t0`, and a second more for each
        /// second swept.
        t0: Instant,
        swept: std::cell::Cell<u64>,
    }

    impl Drop for Setup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn setup(name: &str, at: &str, staged: Option<(&str, bool)>, config: &str) -> Setup {
        let root = std::env::temp_dir().join(format!(
            "gruntas-upgrade-decide-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let (bin, home) = (root.join("bin"), root.join("home"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(gruntas_api::home::CONFIG), config).unwrap();
        state::modify(&bin, |s| {
            s.receipt = Some(Receipt {
                by: Installer::Installer,
                version: "2099.1.2".into(),
                at: at.into(),
                ..Receipt::default()
            });
            s.staged = staged.map(|(v, security)| Binaries {
                version: v.into(),
                files: vec![Kept {
                    name: "gruntas".into(),
                    path: ".gruntas.staged-x".into(),
                    sha256: "ab".repeat(32),
                    ..Kept::default()
                }],
                security,
                ..Binaries::default()
            });
            ((), true)
        })
        .unwrap();
        let clock = Arc::new(ManualClock::new(at.parse().unwrap(), TimeZone::UTC));
        let seams = Seams {
            source: Arc::new(gruntas_api::autoupgrade::seams::DirSource(
                root.join("none"),
            )),
            verifier: Arc::new(Verdict::Accept),
            clock: clock.clone(),
            version: "2099.1.2".into(),
        };
        let opts = Options {
            exe: bin.join("gruntas"),
            home,
            seams,
            supported: Ok(()),
        };
        Setup {
            root,
            opts,
            clock,
            t0: Instant::now(),
            swept: std::cell::Cell::new(0),
        }
    }

    impl Setup {
        /// Sweeps once a second of the clock for `secs` seconds with
        /// `quiet`, as the daemon's sweep asks; answers the restart decided
        /// and how many seconds in.
        fn sweep(&self, t: &mut Tracker, quiet: Quiet, secs: i64) -> Option<(Restart, i64)> {
            for s in 0..secs {
                let now = self.t0 + std::time::Duration::from_secs(self.swept.get());
                if let Some(r) = t.decide(&self.opts, quiet, now) {
                    return Some((r, s));
                }
                self.clock.advance(SignedDuration::from_secs(1));
                self.swept.set(self.swept.get() + 1);
            }
            None
        }

        fn pending_since(&self, at: &str) {
            home::update(&home::path(&self.opts.home), |h| {
                h.pending_since = Some(at.into())
            })
            .unwrap();
        }

        fn record(&self, edit: impl FnOnce(&mut BinaryState)) {
            state::modify(self.opts.exe.parent().unwrap(), |r| {
                edit(r);
                ((), true)
            })
            .unwrap();
        }

        /// A brand-new machine's daemon: nothing confirmed, and this home's
        /// first-start trial of the running version open.
        fn first_trial(&self) {
            let home = self.opts.home.display().to_string();
            self.record(|r| {
                r.trial = Some(state::Trial {
                    version: "2099.1.2".into(),
                    home,
                    started_at: gruntas_api::autoupgrade::seams::Clock::now(&*self.clock)
                        .to_string(),
                    ..state::Trial::default()
                })
            });
        }

        /// `server.json` as this process, the daemon, writes it once it
        /// has announced itself since it started.
        fn announced(&self) {
            let now = Timestamp::now().as_millisecond();
            let mut st = crate::daemon::state::ServerState::default();
            st.started(std::process::id(), "2099.1.2", true, now - 1_000);
            st.announced_at(now);
            std::fs::write(
                crate::daemon::state::path(&self.opts.home),
                serde_json::to_vec(&st).unwrap(),
            )
            .unwrap();
        }
    }

    /// A machine just added, at 14:00, outside the window.
    fn fresh_setup(name: &str, at: &str, announced: bool) -> Setup {
        let s = setup(name, at, Some(("2099.1.3", false)), "{}");
        s.first_trial();
        if announced {
            s.announced();
        }
        s
    }

    /// R-AUP-8, R-AUP-9, D16: a daemon on its machine's first version,
    /// inside its first-start trial, announced and never at work, restarts
    /// onto a staged release at once, at 14:00, with no ten quiet minutes;
    /// not before it has announced, and then within five seconds.
    #[test]
    fn r_aup_8_a_fresh_announced_daemon_takes_a_staged_release_at_once() {
        let s = fresh_setup("fresh", "2099-02-01T14:00:00Z", true);
        let (r, at) = s
            .sweep(&mut Tracker::default(), Quiet::default(), 2)
            .expect("taken at once");
        assert_eq!(
            (r, at),
            (
                Restart {
                    version: "2099.1.3".into(),
                    why: Why::Fresh
                },
                0
            )
        );

        let s = fresh_setup("fresh-waits", "2099-02-01T14:00:00Z", false);
        let mut t = Tracker::default();
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 30),
            None,
            "not before it has announced"
        );
        s.announced();
        let (r, at) = s
            .sweep(&mut t, Quiet::default(), 10)
            .expect("taken once announced");
        assert!(r.why == Why::Fresh && at <= 5, "{r:?} {at} s after");

        // A client that only asked how it is (`server status`) holds it
        // while connected, and is no work: the take comes once it is gone.
        // One that asked for more is work.
        let s = fresh_setup("fresh-looked", "2099-02-01T14:00:00Z", true);
        let mut t = Tracker::default();
        assert_eq!(
            s.sweep(
                &mut t,
                Quiet {
                    clients: 1,
                    lookers: 1,
                    ..Quiet::default()
                },
                10
            ),
            None,
            "a client connected"
        );
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 10).map(|(r, _)| r.why),
            Some(Why::Fresh),
            "it only looked"
        );
        let s = fresh_setup("fresh-used", "2099-02-01T14:00:00Z", true);
        let mut t = Tracker::default();
        assert_eq!(
            s.sweep(
                &mut t,
                Quiet {
                    clients: 1,
                    ..Quiet::default()
                },
                1
            ),
            None
        );
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 30 * 60),
            None,
            "a client that used it is work"
        );

        // No chaining: the release it came back on has a confirmed version
        // behind it, and waits for the window like any other.
        s.record(|r| {
            r.confirmed = Some(Binaries {
                version: "2099.1.1".into(),
                ..Binaries::default()
            })
        });
        assert_eq!(
            s.sweep(&mut Tracker::default(), Quiet::default(), 30 * 60),
            None
        );
    }

    /// R-AUP-8, R-AUP-9: each of these alone holds the fresh restart, and
    /// the ordinary rule decides: nothing at 14:00, and inside the window
    /// ten unbroken quiet minutes first (or nothing at all, off or paused).
    /// Work once since it started (a non-quiet sweep), not announced,
    /// a confirmed version, the trial over, auto-upgrade off or paused.
    #[test]
    fn r_aup_8_each_condition_alone_holds_the_fresh_restart() {
        type Prep = fn(&Setup, &mut Tracker);
        let cases: [(&str, Prep, bool); 6] = [
            (
                "worked",
                |s, t| {
                    s.announced();
                    assert_eq!(
                        t.decide(
                            &s.opts,
                            Quiet {
                                turns: 1,
                                ..Quiet::default()
                            },
                            s.t0
                        ),
                        None
                    );
                    // An on-demand daemon's reset keeps what it did.
                    t.reset(Quiet::default());
                },
                true,
            ),
            ("unannounced", |_, _| {}, true),
            (
                "confirmed",
                |s, _| {
                    s.announced();
                    s.record(|r| {
                        r.confirmed = Some(Binaries {
                            version: "2099.1.1".into(),
                            ..Binaries::default()
                        })
                    });
                },
                true,
            ),
            (
                "trial-over",
                |s, _| {
                    s.announced();
                    s.record(|r| r.trial = None);
                },
                true,
            ),
            (
                "off",
                |s, _| {
                    s.announced();
                    std::fs::write(
                        s.opts.home.join(gruntas_api::home::CONFIG),
                        r#"{"autoUpgrade": "off"}"#,
                    )
                    .unwrap();
                },
                false,
            ),
            (
                "paused",
                |s, _| {
                    s.announced();
                    s.record(|r| {
                        r.halt = Some(state::Halt {
                            kind: HaltKind::Paused,
                            reason: "two failed trials".into(),
                            ..state::Halt::default()
                        })
                    });
                },
                false,
            ),
        ];
        for (name, prep, ordinary) in cases {
            let s = fresh_setup(&format!("hold-{name}-day"), "2099-02-01T14:00:00Z", false);
            let mut t = Tracker::default();
            prep(&s, &mut t);
            assert_eq!(
                s.sweep(&mut t, Quiet::default(), 30 * 60),
                None,
                "{name}: taken at 14:00"
            );

            let s = fresh_setup(&format!("hold-{name}-night"), "2099-02-01T03:00:00Z", false);
            let mut t = Tracker::default();
            prep(&s, &mut t);
            assert_eq!(
                s.sweep(&mut t, Quiet::default(), 9 * 60),
                None,
                "{name}: taken before ten quiet minutes"
            );
            let taken = s
                .sweep(&mut t, Quiet::default(), 2 * 60)
                .map(|(r, _)| r.why);
            assert_eq!(taken, ordinary.then_some(Why::Window), "{name}");
        }
    }

    /// D16: `serving, announced` is this daemon's own announcement since it
    /// started, fresh and not refused since; or sync off by the person's
    /// choice. Never announced, not set up, another daemon's or version's,
    /// lapsed or refused is not.
    #[test]
    fn r_onb2_8_serving_announced_is_this_daemons_own_fresh_announcement() {
        use crate::daemon::state::{FRESH_MS, NOT_SET_UP, SYNC_OFF, ServerState};
        let (v, now) = ("2099.1.2", 1_000_000);
        let mut s = ServerState::default();
        s.started(7, v, true, now - 10_000);
        assert!(!serving_announced(Some(&s), 7, v, now), "never announced");
        assert!(!serving_announced(None, 7, v, now));
        s.refused(NOT_SET_UP, "not set up", now - 5_000);
        assert!(
            !serving_announced(Some(&s), 7, v, now),
            "not set up to sync"
        );
        s.refused(SYNC_OFF, "automatic sync is off here", now - 5_000);
        assert!(
            serving_announced(Some(&s), 7, v, now),
            "sync off by the person's choice"
        );
        assert!(
            !serving_announced(Some(&s), 8, v, now),
            "another daemon's record"
        );
        s.announced_at(now - 1_000);
        assert!(serving_announced(Some(&s), 7, v, now));
        assert!(
            !serving_announced(Some(&s), 7, "2099.1.3", now),
            "another version's"
        );
        assert!(
            !serving_announced(Some(&s), 7, v, now - 1_000 + FRESH_MS),
            "lapsed"
        );
        s.refused("invalid_presence", "refused", now - 500);
        assert!(!serving_announced(Some(&s), 7, v, now), "refused since");
        let mut before = ServerState::default();
        before.announced_at(now - 20_000);
        before.started(7, v, true, now - 10_000);
        assert!(
            !serving_announced(Some(&before), 7, v, now),
            "announced before it started"
        );
        let mut ended = s.clone();
        ended.announced_at(now - 100);
        ended.ended();
        assert!(!serving_announced(Some(&ended), 7, v, now), "not answering");
    }

    /// R-AUP-5: a release staged before a person's `gruntas upgrade` put a
    /// newer one in, as its receipt says, is no longer pending: the daemon
    /// still running the old version does not swap it back.
    #[test]
    fn r_aup_5_a_staging_older_than_an_upgrade_by_hand_is_not_pending() {
        let s = setup(
            "by-hand",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        assert!(pending(&s.opts).unwrap().is_some());
        let dir = s.opts.exe.parent().unwrap();
        state::modify(dir, |r| {
            r.receipt.as_mut().unwrap().version = "2099.1.4".into();
            ((), true)
        })
        .unwrap();
        assert_eq!(
            newest_here("2099.1.2", &state::read(dir).unwrap()),
            "2099.1.4"
        );
        assert!(pending(&s.opts).unwrap().is_none());
        let mut t = Tracker::default();
        // It restarts onto the binary in place (A19), never the older staging.
        let (r, _) = s
            .sweep(&mut t, Quiet::default(), 11 * 60)
            .expect("onto the upgrade by hand");
        assert_eq!(
            r,
            Restart {
                version: "2099.1.4".into(),
                why: Why::Replaced
            }
        );

        // Another home's daemon swapped 2099.1.5 in: on trial, then
        // confirmed. A rollback's skipped version counts for nothing.
        let mut r = state::read(dir).unwrap();
        r.receipt.as_mut().unwrap().version = "2099.1.2".into();
        r.trial = Some(state::Trial {
            version: "2099.1.5".into(),
            ..state::Trial::default()
        });
        assert_eq!(newest_here("2099.1.2", &r), "2099.1.5");
        r.trial = None;
        r.confirmed = Some(Binaries {
            version: "2099.1.5".into(),
            ..Binaries::default()
        });
        assert_eq!(newest_here("2099.1.2", &r), "2099.1.5");
        r.skipped = vec!["2099.1.5".into()];
        assert_eq!(newest_here("2099.1.2", &r), "2099.1.2", "rolled back from");
    }

    /// R-AUP-11: a staging that would not swap in is taken out, files and
    /// all, so the daemon back on the old binaries does not decide the
    /// same restart again; and `host.lock`, held through a restart, is let
    /// go.
    #[test]
    fn r_aup_11_a_staging_that_does_not_swap_in_is_taken_out() {
        let s = setup(
            "unstage",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        let dir = s.opts.exe.parent().unwrap().to_path_buf();
        std::fs::write(dir.join(".gruntas.staged-x"), "x").unwrap();
        assert!(swap(&s.opts, false).is_err(), "its SHA-256 does not match");
        unstage(&s.opts, "2099.1.3");
        assert_eq!(state::read(&dir).unwrap().staged, None);
        assert!(!dir.join(".gruntas.staged-x").exists());
        let mut t = Tracker::default();
        assert_eq!(s.sweep(&mut t, Quiet::default(), 11 * 60), None);

        let run = s.root.join("run");
        std::fs::create_dir_all(&run).unwrap();
        hold_through_restart(super::super::Lock::take(&run).unwrap());
        let_go();
        let (tx, rx) = std::sync::mpsc::channel();
        let r = run.clone();
        std::thread::spawn(move || tx.send(super::super::Lock::take(&r).is_ok()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(true),
            "the lock was let go"
        );
    }

    /// R-AUP-8: ten unbroken quiet minutes inside the window restart onto
    /// the staged release, once; nine do not; and anything running starts
    /// the ten minutes again.
    #[test]
    fn r_aup_8_upgrade_idle_needs_ten_unbroken_quiet_minutes() {
        let s = setup(
            "ten",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        let mut t = Tracker::default();
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 9 * 60),
            None,
            "nine quiet minutes are not enough"
        );
        let busy = Quiet {
            turns: 1,
            ..Quiet::default()
        };
        assert_eq!(s.sweep(&mut t, busy, 1), None);
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 9 * 60 + 59),
            None,
            "a turn starts the ten minutes again"
        );
        let (r, _) = s
            .sweep(&mut t, Quiet::default(), 2)
            .expect("ten unbroken minutes restart it");
        assert_eq!(
            r,
            Restart {
                version: "2099.1.3".into(),
                why: Why::Window
            }
        );
    }

    /// R-AUP-8: each thing upgrade-idle counts holds the restart, however
    /// long it runs: a turn, a client, a busy backend, a launched session, a
    /// command from another device or the take it started, a move, a held
    /// prompt, a list change, a handover.
    #[test]
    fn r_aup_8_each_thing_upgrade_idle_counts_holds_the_restart() {
        let s = setup(
            "each",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        let each = [
            Quiet {
                turns: 1,
                ..Quiet::default()
            },
            Quiet {
                clients: 1,
                ..Quiet::default()
            },
            Quiet {
                busy_backends: 1,
                ..Quiet::default()
            },
            Quiet {
                spawned: 1,
                ..Quiet::default()
            },
            Quiet {
                commands: 1,
                ..Quiet::default()
            },
            Quiet {
                moving: 1,
                ..Quiet::default()
            },
            Quiet {
                held_prompts: 1,
                ..Quiet::default()
            },
            Quiet {
                list_changes: 1,
                ..Quiet::default()
            },
            Quiet {
                handover: true,
                ..Quiet::default()
            },
        ];
        for q in each {
            assert!(!q.quiet());
            s.clock.set("2099-02-01T03:00:00Z".parse().unwrap());
            let mut t = Tracker::default();
            assert_eq!(s.sweep(&mut t, q, 30 * 60), None, "{q:?} held it");
        }
    }

    /// R-AUP-9: outside the window an upgrade-idle daemon stays, unless
    /// the staged release fixes a security issue; a window that crosses
    /// midnight counts.
    #[test]
    fn r_aup_9_a_daemon_restarts_upgrade_idle_inside_the_window_only() {
        let s = setup(
            "window",
            "2099-02-01T12:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        s.pending_since("2099-02-01T11:00:00Z");
        let mut t = Tracker::default();
        assert_eq!(
            s.sweep(&mut t, Quiet::default(), 60 * 60),
            None,
            "noon is outside 03:00-06:00"
        );
        std::fs::write(
            s.opts.home.join(gruntas_api::home::CONFIG),
            r#"{"autoUpgradeWindow": "23:00-14:00"}"#,
        )
        .unwrap();
        let (r, _) = s
            .sweep(&mut t, Quiet::default(), 2 * 60)
            .expect("the window is read again");
        assert_eq!(r.why, Why::Window);

        let off = setup(
            "window-off",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            r#"{"autoUpgrade": "off"}"#,
        );
        assert_eq!(
            off.sweep(&mut Tracker::default(), Quiet::default(), 20 * 60),
            None,
            "off swaps nothing"
        );
        let older = setup(
            "window-older",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.2", false)),
            "{}",
        );
        assert_eq!(
            older.sweep(&mut Tracker::default(), Quiet::default(), 20 * 60),
            None,
            "nothing newer than the running version is staged"
        );
        let none = setup("window-none", "2099-02-01T03:00:00Z", None, "{}");
        assert_eq!(
            none.sweep(&mut Tracker::default(), Quiet::default(), 20 * 60),
            None
        );
        let mut unsupported = setup(
            "window-unsupported",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        unsupported.opts.supported = Err("this is a CI run".into());
        assert_eq!(
            unsupported.sweep(&mut Tracker::default(), Quiet::default(), 20 * 60),
            None
        );
    }

    /// R-AUP-9, D3: a staged security fix restarts at the first upgrade-idle
    /// moment, any time of day, still after ten quiet minutes.
    #[test]
    fn r_aup_9_a_security_fix_restarts_at_the_first_idle_moment() {
        let s = setup(
            "security",
            "2099-02-01T12:00:00Z",
            Some(("2099.1.3", true)),
            "{}",
        );
        s.pending_since("2099-02-01T11:59:00Z");
        let (r, at) = s
            .sweep(&mut Tracker::default(), Quiet::default(), 20 * 60)
            .expect("a security fix goes at noon");
        assert_eq!((r.why, at), (Why::Security, 10 * 60));
    }

    /// R-AUP-9, D7: three windows ended with the restart pending, by the
    /// wall clock, the machine asleep through all three, restart it at the
    /// first upgrade-idle moment; two do not.
    #[test]
    fn r_aup_9_three_missed_windows_restart_at_the_first_idle_moment() {
        let s = setup(
            "missed",
            "2099-02-04T12:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        s.pending_since("2099-02-02T07:00:00Z");
        assert_eq!(
            s.sweep(&mut Tracker::default(), Quiet::default(), 20 * 60),
            None,
            "two windows ended since"
        );
        s.clock.set("2099-02-04T12:00:00Z".parse().unwrap());
        s.pending_since("2099-02-01T07:00:00Z");
        let (r, _) = s
            .sweep(&mut Tracker::default(), Quiet::default(), 20 * 60)
            .expect("three windows ended since");
        assert_eq!(r.why, Why::MissedWindows);
    }

    /// A19: a binary a person's `gruntas upgrade` replaced with a newer
    /// release (its receipt says so) restarts the daemon onto it once it
    /// has been quiet `REPLACED_IDLE`, at any hour and whatever
    /// auto-upgrade's setting; a running turn holds it until it ends, and
    /// a receipt no newer than the running version restarts nothing.
    #[test]
    fn a19_a_replaced_binary_restarts_the_daemon_once_nothing_runs() {
        for config in ["{}", r#"{"autoUpgrade": "off"}"#] {
            let s = setup("replaced", "2099-02-01T12:00:00Z", None, config);
            assert_eq!(
                s.sweep(&mut Tracker::default(), Quiet::default(), 2 * 60),
                None,
                "its own release: nothing replaced it"
            );
            state::modify(s.opts.exe.parent().unwrap(), |r| {
                r.receipt.as_mut().unwrap().version = "2099.1.3".into();
                ((), true)
            })
            .unwrap();
            let mut t = Tracker::default();
            let busy = Quiet {
                turns: 1,
                ..Quiet::default()
            };
            assert_eq!(
                s.sweep(&mut t, busy, 60 * 60),
                None,
                "a running turn is never cut short"
            );
            assert_eq!(
                s.sweep(&mut t, Quiet::default(), 29),
                None,
                "the turn just ended"
            );
            let (r, at) = s
                .sweep(&mut t, Quiet::default(), 60)
                .expect("quiet for REPLACED_IDLE, it restarts");
            assert_eq!(
                r,
                Restart {
                    version: "2099.1.3".into(),
                    why: Why::Replaced
                },
                "{config}"
            );
            assert!(at <= 5, "at the next look: {at}");
        }
        let mut dev = setup("replaced-dev", "2099-02-01T12:00:00Z", None, "{}");
        dev.opts.seams.version = "dev".into();
        assert_eq!(
            replaced(&dev.opts),
            None,
            "a source build is not a release to move off"
        );
    }

    /// R-AUP-8: a clock set back starts the quiet again.
    #[test]
    fn r_aup_8_a_clock_set_back_starts_the_quiet_again() {
        let s = setup(
            "back",
            "2099-02-01T03:00:00Z",
            Some(("2099.1.3", false)),
            "{}",
        );
        let mut t = Tracker::default();
        assert_eq!(s.sweep(&mut t, Quiet::default(), 9 * 60), None);
        s.clock.set("2099-02-01T03:01:00Z".parse().unwrap());
        assert_eq!(s.sweep(&mut t, Quiet::default(), 9 * 60), None);
        assert!(s.sweep(&mut t, Quiet::default(), 2 * 60).is_some());
    }

    /// R-AUP-11: how each mode comes back, as text, as `service::install`
    /// is tested: a service exits with a code its systemd unit and its
    /// launchd agent both restart on; a detached daemon is spawned as its
    /// `@reboot` line starts it; a started one with no idle window.
    #[test]
    fn r_aup_11_each_mode_comes_back_by_its_planned_step() {
        let exe = Path::new("/home/me/.local/bin/gruntas");
        let env = |k: &str| match k {
            "HOME" => "/home/me".to_string(),
            "PATH" => "/home/me/.local/bin:/usr/bin".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            comeback(RunMode::Service, exe, &env),
            Comeback::Exit(RESTART_CODE)
        );
        assert_ne!(RESTART_CODE, 0);
        let unit = super::super::service::render(
            super::super::service::Platform::Systemd,
            exe,
            Path::new("/home/me/.gruntas/host.log"),
            &env,
            false,
        );
        assert!(
            unit.contains("Restart=always\n") && unit.contains("RestartSec=2\n"),
            "{unit}"
        );
        let agent = super::super::service::render(
            super::super::service::Platform::Launchd,
            exe,
            Path::new("/home/me/.gruntas/host.log"),
            &env,
            false,
        );
        assert!(agent.contains("<key>KeepAlive</key>\n\t<true/>"), "{agent}");
        let detached = [
            "/usr/bin/env",
            "GRUNTAS_HOST_IDLE=0",
            "GRUNTAS_HOST_SERVICE=1",
            "PATH=/home/me/.local/bin:/usr/bin",
            "/home/me/.local/bin/gruntas",
            "server",
            "run",
        ];
        assert_eq!(
            comeback(RunMode::Detached, exe, &env),
            Comeback::Spawn(detached.iter().map(|s| s.to_string()).collect())
        );
        let line = super::super::service::cron_line(exe, &env).unwrap();
        assert!(
            line.contains("GRUNTAS_HOST_IDLE='0' GRUNTAS_HOST_SERVICE='1'")
                && line.contains("'/home/me/.local/bin/gruntas' server run"),
            "the @reboot line starts it the same way: {line}"
        );
        let started = [
            "/usr/bin/env",
            "GRUNTAS_HOST_IDLE=0",
            "/home/me/.local/bin/gruntas",
            "host",
            "serve",
        ];
        assert_eq!(
            comeback(RunMode::Started, exe, &env),
            Comeback::Spawn(started.iter().map(|s| s.to_string()).collect())
        );
        assert_eq!(comeback(RunMode::OnDemand, exe, &env), Comeback::Nothing);
    }
}
