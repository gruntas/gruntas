//! A machine's auto-upgrade as it shows it to the person's other machines
//! (auto-upgrade R-AUP-17, R-AUP-18, D8): its state, the release it has
//! staged and when its restart onto it is due, read from the binary-state
//! record beside its binaries, the settings in its gruntas home's
//! config.json and its home's record. The announcement carries it
//! (`Announcement::auto_upgrade`), `gruntas machines` and `gruntas server
//! status` show it (`line`), and the changes log derives the machine's
//! auto-upgrade events from the same record (`god::changes::UpgradeSeen`).
//!
//! Only read here: nothing is written, and the record is read without its
//! lock (`state::peek`), so showing it never makes a file beside the
//! binaries nor waits on the daemon or its watcher.

use super::god::changes::UpgradeSeen;
use crate::daemon::upgrade::{Options, RunMode};
use gruntas_api::autoupgrade::home::{self, HomeState};
use gruntas_api::autoupgrade::policy::{self, Held};
use gruntas_api::autoupgrade::state::{self, BinaryState};
use gruntas_api::autoupgrade::{Mode, Settings, Window};
use gruntas_client::presence::{AutoUpgrade, UpgradeState};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use std::path::Path;

/// Where a daemon's own auto-upgrade is read from: its hook options (its
/// binary's path, its home, its clock and version, whether auto-upgrade is
/// supported here) and how it runs, which decides when a restart is due.
#[derive(Clone)]
pub struct Source {
    pub opts: Options,
    pub mode: RunMode,
}

impl Source {
    /// The state as the announcement carries it, read now.
    pub fn read(&self) -> AutoUpgrade {
        let clock = &self.opts.seams.clock;
        let kept = home::read(&home::path(&self.opts.home));
        shown(
            &self.opts.supported,
            settings(&self.opts.home),
            state::peek(self.dir()),
            &kept,
            self.mode,
            clock.now(),
            &clock.zone(),
        )
    }

    /// What the changes log compares with what it last saw; none where
    /// there is no record, or it does not read.
    pub fn seen(&self) -> Option<UpgradeSeen> {
        let record = state::peek(self.dir()).ok()??;
        Some(UpgradeSeen::of(&self.opts.seams.version, &record))
    }

    fn dir(&self) -> &Path {
        self.opts.exe.parent().unwrap_or(Path::new("."))
    }
}

/// The settings in `home`'s config.json (the global one, where `gruntas
/// config set autoUpgrade` writes them); the defaults where there is none.
pub fn settings(home: &Path) -> Result<Settings, String> {
    let path = home.join(gruntas_api::home::CONFIG);
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    let config = serde_json::from_slice(&raw)
        .map_err(|e| format!("{} does not read: {e}", path.display()))?;
    Settings::read(&config)
}

/// What a machine shows of its auto-upgrade, from whether it is supported
/// here, the settings (one that does not read is off, as for whoever acts
/// on them), the binary-state record (none where there is none), the home's
/// record, how the daemon runs and the time. Unsupported says why; paused
/// and blocked say the record's reason; on and asap name the staged release
/// and when the restart onto it is due.
pub fn shown(
    supported: &Result<(), String>,
    settings: Result<Settings, String>,
    record: Result<Option<BinaryState>, String>,
    kept: &HomeState,
    mode: RunMode,
    now: Timestamp,
    tz: &TimeZone,
) -> AutoUpgrade {
    let with = |state: UpgradeState, reason: Option<String>| AutoUpgrade {
        state,
        reason,
        ..AutoUpgrade::default()
    };
    if let Err(why) = supported {
        return with(UpgradeState::Unsupported, Some(why.clone()));
    }
    let Ok(settings) = settings else {
        return with(UpgradeState::Off, None);
    };
    let record = match record {
        Ok(r) => r.unwrap_or_default(),
        Err(e) => {
            return with(
                UpgradeState::Blocked,
                Some(format!(
                    "the auto-upgrade record beside the binaries does not read: {e}"
                )),
            );
        }
    };
    match policy::may_stage(&record, settings.mode) {
        Err(Held::Off) => with(UpgradeState::Off, None),
        Err(Held::NoReceipt) => with(UpgradeState::Unsupported, Some("no install receipt beside the binaries, so gruntas did not install them and does not replace them".into())),
        Err(Held::Paused(why)) => with(UpgradeState::Paused, Some(why)),
        Err(Held::Blocked(why)) => with(UpgradeState::Blocked, Some(why)),
        Ok(()) => {
            let staged = record.staged.map(|b| b.version);
            let restart_due_ms = staged.as_deref().map(|v| due(settings.window, security(kept, v), kept.pending(), mode, now, tz).as_millisecond());
            AutoUpgrade { state: if settings.mode == Mode::Asap { UpgradeState::Asap } else { UpgradeState::On }, reason: None, staged, restart_due_ms }
        }
    }
}

/// Whether release `version`'s signed marker, as the daily check last read
/// it into the home's record (`marked`), says it fixes a security issue.
fn security(kept: &HomeState, version: &str) -> bool {
    kept.rest
        .get("marked")
        .and_then(|m| m.get(version))
        .and_then(|s| s.as_bool())
        == Some(true)
}

/// When the restart onto a staged release is due at the earliest: now for
/// an on-demand daemon (its next idle exit), a security fix, after three
/// missed windows, or inside the window; else the window's next start
/// (R-AUP-9, R-AUP-10).
pub fn due(
    w: Window,
    security: bool,
    pending: Option<Timestamp>,
    mode: RunMode,
    now: Timestamp,
    tz: &TimeZone,
) -> Timestamp {
    let missed =
        pending.is_some_and(|p| policy::windows_missed(w, p, now, tz) >= policy::MISSED_WINDOWS);
    if mode == RunMode::OnDemand || security || missed || policy::inside_window(w, now, tz) {
        return now;
    }
    let Ok(start) = jiff::civil::Time::new((w.start / 60) as i8, (w.start % 60) as i8, 0, 0) else {
        return now;
    };
    let mut day = now.to_zoned(tz.clone()).date();
    // Today's start, or tomorrow's; a start the clock skips falls after
    // the gap, as jiff places it.
    for _ in 0..3 {
        if let Ok(at) = day.to_datetime(start).to_zoned(tz.clone())
            && at.timestamp() > now
        {
            return at.timestamp();
        }
        match day.tomorrow() {
            Ok(d) => day = d,
            Err(_) => break,
        }
    }
    now
}

/// A machine's auto-upgrade on one line, as `gruntas machines` and `gruntas
/// server status` say it: `2026.12.16 staged, restarts tonight`, `paused:
/// <why> — gruntas upgrade resumes`, `blocked: <why> — reinstall`. Times
/// are this machine's clock and zone.
pub fn line(u: &AutoUpgrade, now: Timestamp, tz: &TimeZone) -> String {
    let reason = |otherwise: &str| {
        u.reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(otherwise)
            .to_string()
    };
    match u.state {
        UpgradeState::On | UpgradeState::Asap => match &u.staged {
            Some(v) => format!("{v} staged, {}", restarts(u.restart_due_ms, now, tz)),
            None if u.state == UpgradeState::Asap => "asap".into(),
            None => "on".into(),
        },
        UpgradeState::Off => "off".into(),
        UpgradeState::Paused => {
            // A reason that says what resumes it is not told twice.
            let r = reason("two new versions in a row failed to start");
            if r.contains("gruntas upgrade") {
                format!("paused: {r}")
            } else {
                format!("paused: {r}. Resume with gruntas upgrade")
            }
        }
        UpgradeState::Blocked => format!(
            "blocked: {}. Reinstall gruntas",
            reason("a release could not be verified")
        ),
        UpgradeState::Unsupported => {
            format!("unsupported: {}", reason("not an install gruntas upgrades"))
        }
        UpgradeState::Other => "in a state this gruntas does not know".into(),
    }
}

/// When the restart is due, in words: when idle (due now), tonight (this
/// evening, or the night before tomorrow's 07:00), or in how long.
pub fn restarts(due_ms: Option<i64>, now: Timestamp, tz: &TimeZone) -> String {
    let Some(due) = due_ms.and_then(|ms| Timestamp::from_millisecond(ms).ok()) else {
        return "restarts when idle".into();
    };
    let ahead = due.duration_since(now);
    if ahead <= SignedDuration::from_mins(1) {
        return "restarts when idle".into();
    }
    let (at, today) = (due.to_zoned(tz.clone()), now.to_zoned(tz.clone()).date());
    let tonight = (at.date() == today && at.hour() >= 18)
        || (today.tomorrow().ok() == Some(at.date()) && at.hour() < 7);
    if tonight {
        return "restarts tonight".into();
    }
    let s = ahead.as_secs();
    let span = match s {
        0..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    };
    format!("restarts in {span}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_api::autoupgrade::state::{Binaries, Halt, HaltKind, Installer, Receipt};

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn record(staged: Option<&str>, halt: Option<(HaltKind, &str)>) -> BinaryState {
        BinaryState {
            receipt: Some(Receipt {
                by: Installer::Installer,
                version: "2026.12.15".into(),
                at: "2026-12-15T00:00:00Z".into(),
                ..Receipt::default()
            }),
            staged: staged.map(|v| Binaries {
                version: v.into(),
                ..Binaries::default()
            }),
            halt: halt.map(|(kind, reason)| Halt {
                kind,
                reason: reason.into(),
                at: "2026-12-16T00:00:00Z".into(),
                ..Halt::default()
            }),
            ..BinaryState::default()
        }
    }

    fn of(
        record_: Result<Option<BinaryState>, String>,
        settings: Settings,
        mode: RunMode,
        now: &str,
    ) -> AutoUpgrade {
        shown(
            &Ok(()),
            Ok(settings),
            record_,
            &HomeState::default(),
            mode,
            ts(now),
            &TimeZone::UTC,
        )
    }

    #[test]
    fn r_aup_17_each_state_reads_from_the_record_the_settings_and_the_install() {
        let on = Settings::default();
        let now = "2026-12-16T14:00:00Z";
        let staged = of(
            Ok(Some(record(Some("2026.12.16"), None))),
            on,
            RunMode::Service,
            now,
        );
        assert_eq!(
            staged,
            AutoUpgrade {
                state: UpgradeState::On,
                reason: None,
                staged: Some("2026.12.16".into()),
                restart_due_ms: Some(ts("2026-12-17T03:00:00Z").as_millisecond())
            },
            "due at the window's next start"
        );
        assert_eq!(
            line(&staged, ts(now), &TimeZone::UTC),
            "2026.12.16 staged, restarts tonight"
        );
        let asap = Settings {
            mode: Mode::Asap,
            ..on
        };
        assert_eq!(
            line(
                &of(Ok(Some(record(None, None))), asap, RunMode::Service, now),
                ts(now),
                &TimeZone::UTC
            ),
            "asap"
        );
        let demand = of(
            Ok(Some(record(Some("2026.12.16"), None))),
            on,
            RunMode::OnDemand,
            now,
        );
        assert_eq!(
            line(&demand, ts(now), &TimeZone::UTC),
            "2026.12.16 staged, restarts when idle",
            "an on-demand daemon's idle exit is its restart"
        );

        let paused = of(
            Ok(Some(record(
                Some("2026.12.16"),
                Some((HaltKind::Paused, "2026.12.17 failed to start twice")),
            ))),
            on,
            RunMode::Service,
            now,
        );
        assert_eq!(
            (paused.state, paused.staged.is_none()),
            (UpgradeState::Paused, true)
        );
        assert_eq!(
            line(&paused, ts(now), &TimeZone::UTC),
            "paused: 2026.12.17 failed to start twice. Resume with gruntas upgrade"
        );
        let blocked = of(
            Ok(Some(record(
                None,
                Some((HaltKind::Blocked, "can't verify 2026.12.18")),
            ))),
            on,
            RunMode::Service,
            now,
        );
        assert_eq!(
            line(&blocked, ts(now), &TimeZone::UTC),
            "blocked: can't verify 2026.12.18. Reinstall gruntas"
        );
        let off = Settings {
            mode: Mode::Off,
            ..on
        };
        assert_eq!(
            of(
                Ok(Some(record(Some("2026.12.16"), None))),
                off,
                RunMode::Service,
                now
            ),
            AutoUpgrade {
                state: UpgradeState::Off,
                ..AutoUpgrade::default()
            }
        );
        let none = of(Ok(None), on, RunMode::Service, now);
        assert!(
            none.state == UpgradeState::Unsupported
                && none
                    .reason
                    .as_deref()
                    .is_some_and(|r| r.contains("no install receipt")),
            "{none:?}"
        );
        let unread = of(Err("bad json".into()), on, RunMode::Service, now);
        assert!(
            unread.state == UpgradeState::Blocked
                && unread
                    .reason
                    .as_deref()
                    .is_some_and(|r| r.contains("bad json")),
            "{unread:?}"
        );
        let npm = shown(
            &Err("installed by npm".into()),
            Ok(on),
            Ok(None),
            &HomeState::default(),
            RunMode::Service,
            ts(now),
            &TimeZone::UTC,
        );
        assert_eq!(
            line(&npm, ts(now), &TimeZone::UTC),
            "unsupported: installed by npm"
        );
        let unreadable = shown(
            &Ok(()),
            Err("autoUpgrade is not a string".into()),
            Ok(None),
            &HomeState::default(),
            RunMode::Service,
            ts(now),
            &TimeZone::UTC,
        );
        assert_eq!(
            unreadable.state,
            UpgradeState::Off,
            "a setting that does not read is off"
        );
    }

    #[test]
    fn r_aup_17_a_restart_is_due_in_the_window_or_at_once() {
        let w = Window::default();
        let utc = TimeZone::UTC;
        assert_eq!(
            due(
                w,
                false,
                None,
                RunMode::Service,
                ts("2026-12-16T04:00:00Z"),
                &utc
            ),
            ts("2026-12-16T04:00:00Z"),
            "inside the window"
        );
        assert_eq!(
            due(
                w,
                false,
                None,
                RunMode::Started,
                ts("2026-12-16T02:00:00Z"),
                &utc
            ),
            ts("2026-12-16T03:00:00Z"),
            "later the same night"
        );
        assert_eq!(
            due(
                w,
                true,
                None,
                RunMode::Service,
                ts("2026-12-16T14:00:00Z"),
                &utc
            ),
            ts("2026-12-16T14:00:00Z"),
            "a security fix"
        );
        let missed = Some(ts("2026-12-12T12:00:00Z"));
        assert_eq!(
            due(
                w,
                false,
                missed,
                RunMode::Detached,
                ts("2026-12-16T14:00:00Z"),
                &utc
            ),
            ts("2026-12-16T14:00:00Z"),
            "three windows missed"
        );
        let mut kept = HomeState::default();
        kept.rest
            .insert("marked".into(), serde_json::json!({ "2026.12.16": true }));
        let fix = shown(
            &Ok(()),
            Ok(Settings::default()),
            Ok(Some(record(Some("2026.12.16"), None))),
            &kept,
            RunMode::Service,
            ts("2026-12-16T14:00:00Z"),
            &utc,
        );
        assert_eq!(
            line(&fix, ts("2026-12-16T14:00:00Z"), &utc),
            "2026.12.16 staged, restarts when idle",
            "the signed marker the check read"
        );
        let noon = Window::parse("12:00-13:00").unwrap();
        assert_eq!(
            restarts(
                Some(
                    due(
                        noon,
                        false,
                        None,
                        RunMode::Service,
                        ts("2026-12-16T14:00:00Z"),
                        &utc
                    )
                    .as_millisecond()
                ),
                ts("2026-12-16T14:00:00Z"),
                &utc
            ),
            "restarts in 22h"
        );
        assert_eq!(
            restarts(None, ts("2026-12-16T14:00:00Z"), &utc),
            "restarts when idle"
        );
        let evening = Window::parse("20:00-22:00").unwrap();
        let after = ts("2026-12-16T22:30:00Z");
        assert_eq!(
            restarts(
                Some(due(evening, false, None, RunMode::Service, after, &utc).as_millisecond()),
                after,
                &utc
            ),
            "restarts in 21h",
            "tomorrow evening is not tonight"
        );
        assert_eq!(
            restarts(
                Some(
                    due(
                        evening,
                        false,
                        None,
                        RunMode::Service,
                        ts("2026-12-16T14:00:00Z"),
                        &utc
                    )
                    .as_millisecond()
                ),
                ts("2026-12-16T14:00:00Z"),
                &utc
            ),
            "restarts tonight"
        );
        assert_eq!(
            restarts(
                Some(ts("2026-12-17T03:00:00Z").as_millisecond()),
                ts("2026-12-16T23:00:00Z"),
                &utc
            ),
            "restarts tonight",
            "the night before 07:00"
        );
        let mut paused = record(
            None,
            Some((
                HaltKind::Paused,
                "2026.12.17 failed: paused here until `gruntas upgrade` runs",
            )),
        );
        paused.failures = 2;
        let u = shown(
            &Ok(()),
            Ok(Settings::default()),
            Ok(Some(paused)),
            &HomeState::default(),
            RunMode::Service,
            after,
            &utc,
        );
        assert_eq!(
            line(&u, after, &utc),
            "paused: 2026.12.17 failed: paused here until `gruntas upgrade` runs",
            "what resumes it, said once"
        );
    }
}
