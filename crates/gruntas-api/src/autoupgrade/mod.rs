//! Auto-upgrade's contract (the auto-upgrade spec, R-AUP-1 to R-AUP-22):
//! the settings, the records, the pure rules and the seams every part of
//! it shares. Nothing here acts on its own. Every machine with gruntas's
//! install receipt keeps itself current: an eligible release is downloaded,
//! verified and staged beside the live binaries as soon as it qualifies,
//! swapped in only when the daemon restarts idle inside the nightly window,
//! and watched on its first start, rolled back if it fails.
//!
//! Here, shared by the CLI in both builds and by the daemon:
//!
//! - this file: the settings, `autoUpgrade` (`Mode`, default on) and
//!   `autoUpgradeWindow` (`Window`, default 03:00-06:00), both global-only,
//!   read from config.json by `Settings::read` (R-AUP-3).
//! - `state`: the record beside the binaries (`BinaryState`, the file
//!   `.gruntas-upgrade.json` under the lock `.gruntas-upgrade.lock`): the
//!   receipt, the staged and last confirmed binaries with their SHA-256,
//!   the trial and its deliberate-exit mark, the skipped releases, the
//!   failures in a row, and paused or blocked with the reason (R-AUP-20).
//! - `home`: the per-home record, folded into the daily notice's
//!   `cache/update-check.json`: the last check (`checked_at`, the notice's
//!   own) and since when a restart is pending (`pending_since`).
//! - `policy`: the pure rules: whether a release is eligible (R-AUP-5),
//!   whether a moment is inside the window, and how many windows have ended
//!   with a restart pending, by wall clock across daylight saving (R-AUP-9).
//! - `release`: a release as the releases API lists it, and the signed
//!   release metadata (`release.json`, covered by checksums.txt): the
//!   security marker and the plugin bundles' names (R-AUP-16, R-AUP-22).
//! - `seams`: the release source, the verifier, the clock and the running
//!   version, as traits (`Seams`), and their test stand-ins, which only a
//!   debug build lets the environment choose (R-AUP-21).
//! - `place` (AU02, Unix): the binaries beside the live ones: `stage` (a
//!   verified release's bytes, written fresh and synced, R-AUP-6), `swap`
//!   (the live ones kept as the last confirmed version by hard link, the
//!   staged ones renamed in together, undone on a failure, R-AUP-11,
//!   R-AUP-13), the receipt and `adopt` (R-AUP-2), and `resume` (R-AUP-14).
//!   The daemon's restart and rollback call it as `gruntas upgrade` does.
//!
//! Elsewhere:
//!
//! - `gruntas::cli::upgrade::auto` (crates/gruntas/src/cli/upgrade/auto.rs):
//!   `seams`, the production seams (`GitHub`, `Sigstore`, the system clock,
//!   the stamped version) with a debug build's test stand-ins in their
//!   place; `stage` (AU02), a release staged beside the live binaries,
//!   which `gruntas upgrade` and the checker share; `spawn_checker` (AU04),
//!   the check-and-stage supervisor thread `gruntas host serve` starts.
//! - `gruntas_harness::daemon::upgrade` (crates/gruntas-harness/src/daemon/
//!   upgrade.rs), the daemon's hook points: `Tracker::decide` (AU05), the
//!   restart decision the sweep asks every second with `Quiet`;
//!   `restart` (AU06), the swap and the restart step by `RunMode` once
//!   the daemon is down, given how it `Ending`ed; `begin_trial` (AU07),
//!   called by `gruntas host serve` before the socket is bound;
//!   `mark_deliberate_exit` (AU07), called on every way out of the serve
//!   loop; and `trial` (AU07), the watcher and the rollback.
//!   `server::Options::upgrade` carries the daemon's own path, captured once
//!   at start, its home and its version.
//! - The announcement's `autoUpgrade` (`gruntas_core::presence::AutoUpgrade`,
//!   R-AUP-17, in `sync::announce::fit`'s shrink order) and a change's
//!   `upgrade` (`gruntas_core::host_command::UpgradeChange`, R-AUP-18, the
//!   change's `session` then `MACHINE_SESSION`), both filled by AU09.
//! - The fixture releases (crates/gruntas/tests/auto_upgrade/fixture.rs: a
//!   healthy release stamped with another version, a broken one that exits
//!   at once) and the acceptance tests, one module a ticket, in the same
//!   test binary, with all of it together on one machine in `end_to_end`.

pub mod home;
#[cfg(unix)]
pub mod place;
pub mod policy;
pub mod release;
pub mod seams;
pub mod state;

use serde_json::Value;

/// The config.json key of the mode (R-AUP-3).
pub const MODE_KEY: &str = "autoUpgrade";
/// The config.json key of the restart window (R-AUP-3).
pub const WINDOW_KEY: &str = "autoUpgradeWindow";

/// Whether auto-upgrade runs, and whether it waits out the soak (D1, D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// A release is taken once it is 24 hours old, or at once when its
    /// signed marker says it fixes a security issue.
    #[default]
    On,
    /// Every release is taken as soon as it is out.
    Asap,
    /// Nothing is staged or swapped.
    Off,
}

impl Mode {
    pub const NAMES: [&str; 3] = ["on", "asap", "off"];

    pub fn name(self) -> &'static str {
        match self {
            Mode::On => "on",
            Mode::Asap => "asap",
            Mode::Off => "off",
        }
    }

    /// A mode as typed, or the refusal naming the valid ones.
    pub fn parse(s: &str) -> Result<Mode, String> {
        match s.trim() {
            "on" => Ok(Mode::On),
            "asap" => Ok(Mode::Asap),
            "off" => Ok(Mode::Off),
            other => Err(format!(
                "{:?} is not an autoUpgrade setting. Use {}",
                other.escape_debug().to_string(),
                Mode::NAMES.join(", ")
            )),
        }
    }
}

/// The local-time span a restart that is not a security fix's may happen
/// in, in minutes after midnight. `start` after `end` crosses midnight:
/// 23:00-02:00 runs from 23:00 to 02:00 the next day. The two never meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub start: u16,
    pub end: u16,
}

impl Default for Window {
    fn default() -> Window {
        Window {
            start: 3 * 60,
            end: 6 * 60,
        }
    }
}

impl Window {
    /// `HH:MM-HH:MM`, 24-hour, each part two digits; the two ends differ.
    pub fn parse(s: &str) -> Result<Window, String> {
        let s = s.trim();
        let bad = || {
            format!(
                "{:?} is not a window. Write it HH:MM-HH:MM in this machine's local time, e.g. 03:00-06:00 (it may cross midnight: 23:00-02:00)",
                s.escape_debug().to_string()
            )
        };
        let (a, b) = s.split_once('-').ok_or_else(bad)?;
        let (start, end) = (minutes(a).ok_or_else(bad)?, minutes(b).ok_or_else(bad)?);
        if start == end {
            return Err(format!(
                "{s:?} starts and ends at the same time. Give the window a length, e.g. 03:00-06:00"
            ));
        }
        Ok(Window { start, end })
    }

    /// Whether the window runs past midnight.
    pub fn crosses_midnight(self) -> bool {
        self.start > self.end
    }
}

impl std::fmt::Display for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:02}:{:02}-{:02}:{:02}",
            self.start / 60,
            self.start % 60,
            self.end / 60,
            self.end % 60
        )
    }
}

/// `HH:MM` as minutes after midnight.
fn minutes(s: &str) -> Option<u16> {
    let (h, m) = s.split_once(':')?;
    let two = |p: &str| {
        (p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse::<u16>().ok())
            .flatten()
    };
    let (h, m) = (two(h)?, two(m)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// The two settings as config.json says them, the defaults where it says
/// nothing. Global only: a repository's .gruntas/config.json is never read
/// for them. The daemon reads them again at each check (R-AUP-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    pub mode: Mode,
    pub window: Window,
}

impl Settings {
    /// Read from the global config.json's object. A value that does not
    /// read is an error naming the key; whoever acts on the settings takes
    /// an error as off.
    pub fn read(config: &Value) -> Result<Settings, String> {
        let get = |key: &str| config.get(key).filter(|v| !v.is_null());
        let text = |key: &str, v: &Value| {
            v.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("{key} is not a string"))
        };
        let mode = match get(MODE_KEY) {
            None => Mode::default(),
            Some(v) => Mode::parse(&text(MODE_KEY, v)?)?,
        };
        let window = match get(WINDOW_KEY) {
            None => Window::default(),
            Some(v) => Window::parse(&text(WINDOW_KEY, v)?)?,
        };
        Ok(Settings { mode, window })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn r_aup_3_the_mode_reads_on_asap_and_off_and_refuses_the_rest() {
        assert_eq!(Mode::parse(" asap "), Ok(Mode::Asap));
        assert_eq!(Mode::parse("off"), Ok(Mode::Off));
        let e = Mode::parse("sometimes").unwrap_err();
        assert!(e.contains("on, asap, off"), "{e}");
        assert_eq!(Mode::default(), Mode::On);
    }

    #[test]
    fn r_aup_3_a_window_is_hh_mm_twice_and_may_cross_midnight() {
        assert_eq!(Window::parse("03:00-06:00"), Ok(Window::default()));
        let w = Window::parse("23:30-02:15").unwrap();
        assert!(w.crosses_midnight() && w.to_string() == "23:30-02:15");
        for bad in [
            "3:00-06:00",
            "03:00",
            "24:00-01:00",
            "03:60-04:00",
            "03:00-03:00",
            "03:00-06:00x",
            "",
            "ab:cd-01:00",
        ] {
            assert!(Window::parse(bad).is_err(), "{bad:?} was taken");
        }
    }

    #[test]
    fn r_aup_3_the_settings_default_to_on_and_three_to_six() {
        assert_eq!(
            Settings::read(&json!({})),
            Ok(Settings {
                mode: Mode::On,
                window: Window {
                    start: 180,
                    end: 360
                }
            })
        );
        assert_eq!(
            Settings::read(&json!({"autoUpgrade": null})).unwrap().mode,
            Mode::On
        );
        let s = Settings::read(&json!({"autoUpgrade": "asap", "autoUpgradeWindow": "22:00-01:00"}))
            .unwrap();
        assert_eq!(
            (s.mode, s.window.to_string().as_str()),
            (Mode::Asap, "22:00-01:00")
        );
        assert!(
            Settings::read(&json!({"autoUpgrade": true}))
                .unwrap_err()
                .contains("autoUpgrade")
        );
        assert!(Settings::read(&json!({"autoUpgradeWindow": "night"})).is_err());
    }
}
