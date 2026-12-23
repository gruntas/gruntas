//! The pure rules of auto-upgrade: which release may be staged (R-AUP-5),
//! whether staging runs at all, whether a moment is inside the restart
//! window, and how many windows have ended with a restart still pending
//! (R-AUP-9). Each takes the time and the time zone it judges by, so a test
//! pins both.

use super::release::{Release, is_release, version_less};
use super::state::{BinaryState, HaltKind};
use super::{Mode, Window};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use std::path::Path;

/// How old a release must be before `on` takes it (D4).
pub const SOAK: SignedDuration = SignedDuration::from_hours(24);
/// How many windows may end with a restart pending before the next idle
/// moment takes it, at any hour (D7).
pub const MISSED_WINDOWS: u32 = 3;

/// Whether auto-upgrade may run for the binary at `exe` that says it is
/// `version`, as far as the binary and its surroundings decide (R-AUP-1),
/// or why not: a release build; a path with no `node_modules` in it (an
/// npm install's, which npm upgrades); Linux or macOS; and neither CI,
/// GITHUB_ACTIONS nor GRUNTAS_NO_UPDATE_CHECK saying not to, read as the
/// daily notice reads them. The receipt (R-AUP-2) and the mode are judged
/// apart (`may_stage`), each time, since both change while a daemon runs.
pub fn supported(version: &str, exe: &Path, env: &dyn Fn(&str) -> String) -> Result<(), String> {
    if !is_release(version) {
        return Err(format!("{version} is not a release build"));
    }
    if exe.components().any(|c| c.as_os_str() == "node_modules") {
        return Err(format!(
            "{} is an npm install, which npm upgrades",
            exe.display()
        ));
    }
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(format!(
            "auto-upgrade runs on Linux and macOS, not {}",
            std::env::consts::OS
        ));
    }
    if crate::truthy(&env("CI")) || !env("GITHUB_ACTIONS").is_empty() {
        return Err("this is a CI run".into());
    }
    if crate::truthy(&env("GRUNTAS_NO_UPDATE_CHECK")) {
        return Err("GRUNTAS_NO_UPDATE_CHECK is set".into());
    }
    Ok(())
}

/// Whether release `r` may be staged on a machine running `installed`
/// (R-AUP-5): it is newer; it is no draft or pre-release; it is not among
/// the `skipped`; and it has soaked for `SOAK` by its `published_at` under
/// `on`, or `asap` takes it at any age, or its signed marker (`security`,
/// read from the verified `release.json`) says it fixes a security issue.
/// `off` takes nothing. A release with no publication time has not soaked.
pub fn eligible(
    r: &Release,
    security: bool,
    installed: &str,
    mode: Mode,
    skipped: &[String],
    now: Timestamp,
) -> bool {
    if mode == Mode::Off
        || r.draft
        || r.prerelease
        || !version_less(installed, &r.version)
        || skipped.contains(&r.version)
    {
        return false;
    }
    security
        || mode == Mode::Asap
        || r.published_at
            .is_some_and(|p| now.duration_since(p) >= SOAK)
}

/// The newest of `releases` that is eligible, `security` answering for
/// each whether its signed marker says it fixes a security issue (none
/// known yet is false).
pub fn newest_eligible<'a>(
    releases: &'a [Release],
    security: &dyn Fn(&Release) -> bool,
    installed: &str,
    mode: Mode,
    skipped: &[String],
    now: Timestamp,
) -> Option<&'a Release> {
    releases
        .iter()
        .filter(|r| eligible(r, security(r), installed, mode, skipped, now))
        .fold(None, |best: Option<&Release>, r| match best {
            Some(b) if !version_less(&b.version, &r.version) => Some(b),
            _ => Some(r),
        })
}

/// Why nothing is staged on this machine, whatever the releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// `autoUpgrade` is off, or does not read.
    Off,
    /// No receipt beside the binaries: gruntas did not install them (D12).
    NoReceipt,
    /// Two failed trials in a row; `gruntas upgrade` resumes it (R-AUP-14).
    Paused(String),
    /// A release this binary cannot verify (R-AUP-7).
    Blocked(String),
}

/// Whether staging may run on binaries whose record is `state`, under
/// `mode`: never when it is off, with no receipt, or paused or blocked.
pub fn may_stage(state: &BinaryState, mode: Mode) -> Result<(), Held> {
    if mode == Mode::Off {
        return Err(Held::Off);
    }
    if state.receipt.is_none() {
        return Err(Held::NoReceipt);
    }
    match &state.halt {
        Some(h) if h.kind == HaltKind::Blocked => Err(Held::Blocked(h.reason.clone())),
        Some(h) => Err(Held::Paused(h.reason.clone())),
        None => Ok(()),
    }
}

/// Whether `now` falls inside `w` by the wall clock in `tz`: from its start
/// up to, not including, its end. A window that crosses midnight runs into
/// the next day. On a day daylight saving moves the clock, the window is
/// what the clock says: an hour the clock skips is not in it, and an hour
/// it repeats is in it twice.
pub fn inside_window(w: Window, now: Timestamp, tz: &TimeZone) -> bool {
    let t = now.to_zoned(tz.clone());
    let m = (t.hour() as u16) * 60 + t.minute() as u16;
    if w.crosses_midnight() {
        m >= w.start || m < w.end
    } else {
        m >= w.start && m < w.end
    }
}

/// How many windows have ended after `since` and by `now`, by the wall
/// clock in `tz`, whatever the machine did meanwhile (busy, asleep, off):
/// each local day has one window end. An end the clock skips (spring
/// forward) falls as far past the gap as it was into it, so 02:30 on a day
/// 02:00 jumps to 03:00 ends at 03:30, and still counts; an end the clock
/// repeats (fall back) counts once, at its first. A clock that went back
/// counts none. Days are counted for at most ten years.
pub fn windows_missed(w: Window, since: Timestamp, now: Timestamp, tz: &TimeZone) -> u32 {
    if now <= since {
        return 0;
    }
    let Ok(end) = jiff::civil::Time::new((w.end / 60) as i8, (w.end % 60) as i8, 0, 0) else {
        return 0;
    };
    let (first, last) = (
        since.to_zoned(tz.clone()).date(),
        now.to_zoned(tz.clone()).date(),
    );
    let mut missed = 0u32;
    let mut day = first;
    // A clock moved years ahead would walk every day since; ten years is
    // more than any decision needs, which stops at `MISSED_WINDOWS`.
    for _ in 0..3660 {
        if day > last {
            break;
        }
        if let Ok(at) = day.to_datetime(end).to_zoned(tz.clone()) {
            let at = at.timestamp();
            if at > since && at <= now {
                missed += 1;
            }
        }
        match day.tomorrow() {
            Ok(d) => day = d,
            Err(_) => break,
        }
    }
    missed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_aup_1_only_a_release_build_outside_npm_and_ci_upgrades_itself() {
        let quiet = |_: &str| String::new();
        let exe = Path::new("/home/u/.local/bin/gruntas");
        assert_eq!(supported("1.4.0", exe, &quiet), Ok(()));
        assert!(
            supported("1.4.0-dev", exe, &quiet)
                .unwrap_err()
                .contains("not a release")
        );
        assert!(
            supported(
                "1.4.0",
                Path::new("/home/u/app/node_modules/gruntas/bin/gruntas"),
                &quiet
            )
            .unwrap_err()
            .contains("npm")
        );
        for (var, value) in [
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GRUNTAS_NO_UPDATE_CHECK", "1"),
        ] {
            let env = |k: &str| {
                if k == var {
                    value.to_string()
                } else {
                    String::new()
                }
            };
            assert!(
                supported("1.4.0", exe, &env).is_err(),
                "{var}={value} was taken"
            );
        }
        let off = |k: &str| {
            if k == "CI" {
                "false".to_string()
            } else {
                String::new()
            }
        };
        assert_eq!(supported("1.4.0", exe, &off), Ok(()));
    }
    use crate::autoupgrade::state::{Halt, Installer, Receipt};

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn release(v: &str, published: &str) -> Release {
        Release {
            version: v.into(),
            published_at: Some(ts(published)),
            draft: false,
            prerelease: false,
        }
    }

    /// New York: daylight saving starts on 2026-03-08 at 02:00 (to 03:00)
    /// and ends on 2026-11-01 at 02:00 (back to 01:00).
    fn new_york() -> TimeZone {
        TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap()
    }

    #[test]
    fn r_aup_5_a_release_soaks_a_day_under_on_and_none_under_asap() {
        let now = ts("2026-12-12T12:00:00Z");
        let fresh = release("2026.12.12", "2026-12-12T00:00:00Z");
        let soaked = release("2026.12.11", "2026-12-11T11:59:59Z");
        assert!(
            !eligible(&fresh, false, "2026.12.10", Mode::On, &[], now),
            "12 hours old"
        );
        assert!(
            eligible(&soaked, false, "2026.12.10", Mode::On, &[], now),
            "24 hours old"
        );
        assert!(eligible(&fresh, false, "2026.12.10", Mode::Asap, &[], now));
        assert!(!eligible(&soaked, false, "2026.12.10", Mode::Off, &[], now));
        let undated = Release {
            published_at: None,
            ..soaked.clone()
        };
        assert!(
            !eligible(&undated, false, "2026.12.10", Mode::On, &[], now),
            "no time, no soak"
        );
        let ahead = release("2026.12.13", "2026-12-13T12:00:00Z");
        assert!(
            !eligible(&ahead, false, "2026.12.10", Mode::On, &[], now),
            "published in this clock's future"
        );
    }

    #[test]
    fn r_aup_5_the_signed_security_marker_skips_the_soak_in_either_mode() {
        let now = ts("2026-12-12T12:00:00Z");
        let fresh = release("2026.12.12", "2026-12-12T11:00:00Z");
        assert!(eligible(&fresh, true, "2026.12.10", Mode::On, &[], now));
        assert!(eligible(&fresh, true, "2026.12.10", Mode::Asap, &[], now));
        assert!(!eligible(&fresh, true, "2026.12.10", Mode::Off, &[], now));
    }

    #[test]
    fn r_aup_5_older_drafts_pre_releases_skipped_and_source_builds_are_never_eligible() {
        let now = ts("2026-12-12T12:00:00Z");
        let r = release("2026.12.11", "2026-12-01T00:00:00Z");
        assert!(
            !eligible(&r, true, "2026.12.11", Mode::Asap, &[], now),
            "the same version"
        );
        assert!(
            !eligible(&r, true, "2026.12.12", Mode::Asap, &[], now),
            "an older one"
        );
        assert!(!eligible(
            &Release {
                draft: true,
                ..r.clone()
            },
            true,
            "2026.12.1",
            Mode::Asap,
            &[],
            now
        ));
        assert!(!eligible(
            &Release {
                prerelease: true,
                ..r.clone()
            },
            true,
            "2026.12.1",
            Mode::Asap,
            &[],
            now
        ));
        assert!(
            !eligible(
                &r,
                true,
                "2026.12.1",
                Mode::Asap,
                &["2026.12.11".into()],
                now
            ),
            "skipped after a rollback"
        );
        assert!(
            !eligible(&r, true, "dev", Mode::Asap, &[], now),
            "a source build"
        );
        let list = [
            release("2026.12.9", "2026-12-01T00:00:00Z"),
            release("2026.12.11", "2026-12-12T11:00:00Z"),
            release("2026.12.10", "2026-12-02T00:00:00Z"),
        ];
        assert_eq!(
            newest_eligible(&list, &|_| false, "2026.12.1", Mode::On, &[], now)
                .map(|r| r.version.as_str()),
            Some("2026.12.10"),
            "the newest one soaked"
        );
        assert_eq!(
            newest_eligible(
                &list,
                &|r| r.version == "2026.12.11",
                "2026.12.1",
                Mode::On,
                &[],
                now
            )
            .map(|r| r.version.as_str()),
            Some("2026.12.11")
        );
        assert_eq!(
            newest_eligible(&list, &|_| false, "2026.12.10", Mode::On, &[], now),
            None
        );
    }

    #[test]
    fn r_aup_1_staging_needs_a_receipt_and_no_pause_or_block() {
        let mut s = BinaryState::default();
        assert_eq!(may_stage(&s, Mode::On), Err(Held::NoReceipt));
        s.receipt = Some(Receipt {
            by: Installer::Adopted,
            version: "2026.12.1".into(),
            at: "t".into(),
            ..Receipt::default()
        });
        assert_eq!(may_stage(&s, Mode::On), Ok(()));
        assert_eq!(may_stage(&s, Mode::Off), Err(Held::Off));
        s.halt = Some(Halt {
            kind: HaltKind::Paused,
            reason: "two failed trials".into(),
            at: "t".into(),
            ..Halt::default()
        });
        assert_eq!(
            may_stage(&s, Mode::Asap),
            Err(Held::Paused("two failed trials".into()))
        );
        s.halt = Some(Halt {
            kind: HaltKind::Blocked,
            reason: "unverified".into(),
            at: "t".into(),
            ..Halt::default()
        });
        assert_eq!(
            may_stage(&s, Mode::On),
            Err(Held::Blocked("unverified".into()))
        );
    }

    #[test]
    fn r_aup_9_the_window_is_inside_from_its_start_to_its_end_and_crosses_midnight() {
        let utc = TimeZone::UTC;
        let w = Window::default();
        assert!(!inside_window(w, ts("2026-12-12T02:59:59Z"), &utc));
        assert!(inside_window(w, ts("2026-12-12T03:00:00Z"), &utc));
        assert!(inside_window(w, ts("2026-12-12T05:59:59Z"), &utc));
        assert!(!inside_window(w, ts("2026-12-12T06:00:00Z"), &utc));
        let night = Window::parse("23:00-02:00").unwrap();
        assert!(inside_window(night, ts("2026-12-12T23:30:00Z"), &utc));
        assert!(inside_window(night, ts("2026-12-13T01:59:00Z"), &utc));
        assert!(!inside_window(night, ts("2026-12-13T02:00:00Z"), &utc));
        assert!(!inside_window(night, ts("2026-12-12T22:59:00Z"), &utc));
        assert!(!inside_window(night, ts("2026-12-12T12:00:00Z"), &utc));
        // By the local clock: 03:30 in New York is 08:30 UTC in winter.
        assert!(inside_window(w, ts("2026-12-12T08:30:00Z"), &new_york()));
        assert!(!inside_window(w, ts("2026-12-12T03:30:00Z"), &new_york()));
    }

    #[test]
    fn r_aup_9_on_a_daylight_saving_day_the_window_is_what_the_clock_says() {
        let ny = new_york();
        let w = Window::parse("01:30-02:30").unwrap();
        // Spring forward: 01:45 EST is in it; the clock skips 02:00-03:00,
        // so a minute after 01:59:59 EST is 03:00 EDT, past its end.
        assert!(inside_window(w, ts("2026-03-08T06:45:00Z"), &ny));
        assert!(!inside_window(w, ts("2026-03-08T07:00:00Z"), &ny));
        // Fall back: 01:45 comes twice, and both are in it.
        let w = Window::parse("01:00-01:59").unwrap();
        assert!(
            inside_window(w, ts("2026-11-01T05:45:00Z"), &ny),
            "01:45 EDT"
        );
        assert!(
            inside_window(w, ts("2026-11-01T06:45:00Z"), &ny),
            "01:45 EST"
        );
    }

    #[test]
    fn r_aup_9_a_sleep_across_three_windows_misses_three() {
        let utc = TimeZone::UTC;
        let w = Window::default();
        let since = ts("2026-12-10T10:00:00Z");
        assert_eq!(
            windows_missed(w, since, ts("2026-12-11T05:59:00Z"), &utc),
            0,
            "the first not over yet"
        );
        assert_eq!(
            windows_missed(w, since, ts("2026-12-11T06:00:00Z"), &utc),
            1
        );
        assert_eq!(
            windows_missed(w, since, ts("2026-12-13T05:00:00Z"), &utc),
            2
        );
        assert_eq!(
            windows_missed(w, since, ts("2026-12-13T07:00:00Z"), &utc),
            3,
            "woken after three nights asleep"
        );
        let night = Window::parse("23:00-02:00").unwrap();
        assert_eq!(
            windows_missed(
                night,
                ts("2026-12-10T23:30:00Z"),
                ts("2026-12-13T02:00:00Z"),
                &utc
            ),
            3,
            "pending from inside the first, which counts"
        );
    }

    #[test]
    fn r_aup_9_a_clock_jump_counts_by_the_wall_clock() {
        let utc = TimeZone::UTC;
        let w = Window::default();
        let since = ts("2026-12-10T10:00:00Z");
        assert_eq!(
            windows_missed(w, since, ts("2026-12-09T10:00:00Z"), &utc),
            0,
            "a clock set back counts none"
        );
        assert_eq!(
            windows_missed(w, since, ts("2027-12-10T10:00:00Z"), &utc),
            365,
            "a clock a year ahead counts a year"
        );
        assert!(windows_missed(w, since, ts("2100-01-01T00:00:00Z"), &utc) >= MISSED_WINDOWS);
    }

    #[test]
    fn r_aup_9_daylight_saving_shortens_a_window_as_it_falls_and_a_lengthened_one_counts_once() {
        let ny = new_york();
        // Its end, 02:30, does not exist on 2026-03-08: it ends at 03:30 EDT.
        let w = Window::parse("01:30-02:30").unwrap();
        let since = ts("2026-03-07T17:00:00Z");
        assert_eq!(windows_missed(w, since, ts("2026-03-08T07:29:00Z"), &ny), 0);
        assert_eq!(windows_missed(w, since, ts("2026-03-08T07:30:00Z"), &ny), 1);
        // 01:30 comes twice on 2026-11-01: the window ends once.
        let w = Window::parse("00:30-01:30").unwrap();
        let since = ts("2026-10-31T16:00:00Z");
        assert_eq!(
            windows_missed(w, since, ts("2026-11-01T05:30:00Z"), &ny),
            1,
            "01:30 EDT"
        );
        assert_eq!(
            windows_missed(w, since, ts("2026-11-01T07:00:00Z"), &ny),
            1,
            "01:30 EST does not count again"
        );
        assert_eq!(windows_missed(w, since, ts("2026-11-04T07:00:00Z"), &ny), 4);
    }
}
