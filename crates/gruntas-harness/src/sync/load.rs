//! The rolling six-hour history of this machine's processor load (IC01),
//! one sample every ten minutes, that rides in its sealed status board
//! (`status::Board::load_history`): the 1-minute load average over the
//! cores, the highest seen since the sample before, so a busy stretch
//! between two samples is not lost. Agent slots would not do: a session the
//! person runs takes none. The daemon keeps it in a file under gruntas's
//! home, so a restart picks up where it left off instead of starting a
//! chart over. Nothing in it names a session or a project: a load, and when.

use gruntas_client::status::{
    LOAD_INTERVAL_SECONDS, LOAD_WINDOW_SECONDS, LoadSample, MAX_LOAD_SAMPLES,
};
use std::path::{Path, PathBuf};

/// The file under gruntas's home the history is kept in.
pub const FILE: &str = "load-history.json";

/// The samples, oldest first, and where they are kept.
#[derive(Debug, Default)]
pub struct History {
    samples: Vec<LoadSample>,
    path: Option<PathBuf>,
    /// The highest load seen since the last sample, as `(in_use, total)`.
    peak: Option<(u32, u32)>,
}

impl History {
    /// The history kept under `home` as of `now`: what its file holds that
    /// still reads and is within the window. A file that is missing or does
    /// not read is an empty history, not an error. No home keeps none on disk.
    pub fn open(home: Option<&Path>, now: jiff::Timestamp) -> History {
        let path = home.map(|h| h.join(FILE));
        let samples = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Vec<LoadSample>>(&s).ok())
            .unwrap_or_default();
        let mut h = History {
            samples,
            path,
            peak: None,
        };
        h.prune(now);
        h
    }

    /// The samples, oldest first.
    pub fn samples(&self) -> &[LoadSample] {
        &self.samples
    }

    /// A load of `in_use` of `total` at `now`: kept as a sample, the highest
    /// seen since the last one, when that is at least
    /// `LOAD_INTERVAL_SECONDS` old, and written to disk. A total of 0 has no
    /// load to sample. Answers whether one was added.
    pub fn record(&mut self, now: jiff::Timestamp, in_use: u32, total: u32) -> bool {
        self.prune(now);
        let share = |(u, t): (u32, u32)| f64::from(u.min(t)) / f64::from(t);
        if total > 0 && self.peak.is_none_or(|p| share((in_use, total)) > share(p)) {
            self.peak = Some((in_use, total));
        }
        let due = self
            .samples
            .last()
            .and_then(|l| l.at.parse::<jiff::Timestamp>().ok())
            .is_none_or(|at| now.as_second() - at.as_second() >= LOAD_INTERVAL_SECONDS);
        let Some(sample) = self
            .peak
            .filter(|_| due)
            .and_then(|(u, t)| LoadSample::of(now, u, t))
        else {
            return false;
        };
        self.peak = None;
        self.samples.push(sample);
        self.prune(now);
        self.save();
        true
    }

    /// Drops what is older than the window, what is stamped after `now` (a
    /// clock that went back), and what is past the cap.
    fn prune(&mut self, now: jiff::Timestamp) {
        let (from, to) = (now.as_second() - LOAD_WINDOW_SECONDS, now.as_second());
        self.samples.retain(|s| {
            s.at.parse::<jiff::Timestamp>()
                .is_ok_and(|at| (from..=to).contains(&at.as_second()))
        });
        let over = self.samples.len().saturating_sub(MAX_LOAD_SAMPLES);
        self.samples.drain(..over);
    }

    /// Written beside the file and renamed over it, `0600`; a failure leaves
    /// the history in memory, which the next sample writes again.
    fn save(&self) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let Some(path) = &self.path else { return };
        let Ok(json) = serde_json::to_vec(&self.samples) else {
            return;
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let written = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .and_then(|mut f| f.write_all(&json).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&tmp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minutes: i64) -> jiff::Timestamp {
        jiff::Timestamp::from_second(1_780_000_000 + minutes * 60).unwrap()
    }

    #[test]
    fn one_sample_every_ten_minutes_for_six_hours() {
        let mut h = History::default();
        assert!(h.record(at(0), 1, 4));
        assert!(!h.record(at(9), 2, 4), "not before ten minutes");
        assert!(h.record(at(10), 2, 4));
        for m in (20..=1000).step_by(10) {
            h.record(at(m), 0, 4);
        }
        assert_eq!(h.samples().len(), MAX_LOAD_SAMPLES, "six hours, both ends");
        assert_eq!(
            h.samples().last().map(|s| s.at.as_str()),
            Some(at(1000).to_string().as_str())
        );
        assert!(
            h.samples()
                .iter()
                .all(|s| s.at.parse::<jiff::Timestamp>().unwrap().as_second()
                    >= at(1000 - 360).as_second())
        );
    }

    #[test]
    fn a_sample_is_the_highest_load_since_the_last() {
        let mut h = History::default();
        assert!(h.record(at(0), 50, 400));
        assert!(!h.record(at(3), 390, 400));
        assert!(!h.record(at(6), 20, 400));
        assert!(h.record(at(10), 10, 400));
        assert_eq!(
            h.samples()[1].percent,
            98,
            "the busy minute between samples"
        );
        assert!(h.record(at(20), 10, 400));
        assert_eq!(h.samples()[2].percent, 3, "and only until it is sampled");
    }

    #[test]
    fn a_total_of_none_has_no_load_and_percent_rounds() {
        let mut h = History::default();
        assert!(!h.record(at(0), 0, 0));
        assert!(h.record(at(0), 1, 3));
        assert_eq!(
            (
                h.samples()[0].in_use,
                h.samples()[0].total,
                h.samples()[0].percent
            ),
            (1, 3, 33)
        );
    }

    #[test]
    fn it_survives_a_restart_and_forgets_what_is_too_old() {
        let home =
            std::env::temp_dir().join(format!("gruntas-load-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut h = History::open(Some(&home), at(0));
        h.record(at(0), 1, 2);
        h.record(at(10), 2, 2);
        let again = History::open(Some(&home), at(20));
        assert_eq!(
            again.samples(),
            h.samples(),
            "the daemon came back to the same history"
        );
        let later = History::open(Some(&home), at(365));
        assert_eq!(
            later.samples().len(),
            1,
            "the first fell out of the window while it was down"
        );
        std::fs::write(home.join(FILE), "not json").unwrap();
        assert!(History::open(Some(&home), at(0)).samples().is_empty());
        let _ = std::fs::remove_dir_all(&home);
    }
}
