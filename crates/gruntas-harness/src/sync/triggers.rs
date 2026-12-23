//! The assistant's triggers on the designated machine (the assistant's
//! spec, D2, R-AST-2): when its daemon starts a run, and with what.
//!
//! Nothing pushes changes between machines, so the designated daemon asks
//! each of the person's machines for its changes (the `changes` host
//! command, `super::god::changes`) since the last answer it handled, every
//! `COLLECT_EVERY` and at once after a presence change
//! (`Triggers::presence_changed`). An answer's `at` is the last change it
//! holds, by that machine's clock (or the `since` asked, when it holds
//! none), so a `since` never skips a change whatever the clocks say. A
//! machine first seen is asked from the start of its log, and none of what
//! it already held starts a run: until a collection reads its log to the
//! end, only a change after it was first asked does.
//!
//! Four of a list's events start a run: a decision opened, a list finished,
//! a list failed and a holder gone (`starts_a_run`). The first collected
//! opens a batch. The batch starts its run once `BATCH` has passed with
//! nothing joining it, every machine asked once more as it would close, so
//! changes within 60 seconds of each other start one run; and whatever
//! keeps joining, by `BATCH_MOST` after the collection before it opened,
//! when its first change was made at the earliest, so a change made
//! elsewhere starts a run within 3 minutes of being made (2 minutes until
//! it is collected, 60 seconds of batch). Each machine is asked again while
//! its answer is a full page (`PAGES` at most), so a backlog after a
//! restart is read at once, not a page a collection.
//!
//! The brief starts at the designation's time (08:30 by default), the
//! designated machine's local time, once a day: a daemon that was down at
//! that time starts it when it is back. A follow-up in the notebook starts
//! a run when it comes due, once. A machine this daemon has had no answer
//! from for longer than its change log keeps a change (`KEPT`), because
//! either machine was offline, may have dropped some: the span, by this
//! machine's clock, is kept as a `Gap` and handed to the next brief.
//! The evening wrap (the Telegram spec, D13) starts at its own time by the
//! same rules (`Triggers::wrap`), and never while it is off.
//!
//! Kept in `FILE` beside the daemon's other state: each machine's `since`
//! and last answer, the open batch, the gaps, the last brief's and wrap's
//! days and the follow-ups started, so a restarted daemon resumes from the last change
//! it handled. A run is started before that is written: a daemon stopped
//! in between starts it again rather than never. The run itself is the
//! `Starter`'s, one at a time, queued, timed out and on the right model
//! (AS04's runner), and asking a machine is `Machines`', so this module is
//! the schedule alone; `super::designated` is the daemon that ticks it and
//! runs what it starts. Every list change collected, whether it starts a
//! run or not, is handed to it too (`take_seen`), for the status line and
//! shadow mode.

use crate::daemon::registry::write_private;
use gruntas_client::assistant::FollowUp;
use gruntas_client::host_command::{Change, ChangesSince, ListEvent};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "assistant-triggers.json";
/// How often every machine is asked for its changes (D2).
pub const COLLECT_EVERY: SignedDuration = SignedDuration::from_mins(2);
/// How long a batch waits with nothing joining it (D2).
pub const BATCH: SignedDuration = SignedDuration::from_secs(60);
/// How long after the collection before it a batch starts at the latest,
/// however much keeps joining: a collection's wait and a batch's.
pub const BATCH_MOST: SignedDuration = SignedDuration::from_mins(3);
/// The schedule's times: D2's, or shorter ones a debug build's test chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub collect_every: SignedDuration,
    pub batch: SignedDuration,
    pub batch_most: SignedDuration,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            collect_every: COLLECT_EVERY,
            batch: BATCH,
            batch_most: BATCH_MOST,
        }
    }
}

impl Pace {
    /// D2's times, unless a debug build's test set `GRUNTAS_TEST_COLLECT_SECS`:
    /// every machine asked that often, a batch quiet for half of it and
    /// started by one and a half of it at the latest, D2's proportions. It
    /// shortens the schedule, never lengthens it, and a release build reads
    /// nothing.
    pub fn from_env() -> Pace {
        Pace::tested(std::env::var("GRUNTAS_TEST_COLLECT_SECS").ok().as_deref())
    }

    fn tested(secs: Option<&str>) -> Pace {
        let secs = secs
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|s| cfg!(debug_assertions) && *s > 0 && *s < COLLECT_EVERY.as_secs());
        secs.map_or_else(Pace::default, |s| Pace {
            collect_every: SignedDuration::from_secs(s),
            batch: SignedDuration::from_millis(s * 500),
            batch_most: SignedDuration::from_millis(s * 1500),
        })
    }
}

/// The most answers one machine gives one collection: a guard against a
/// host whose answers never end.
const PAGES: usize = 64;
/// How long a machine's change log keeps a change (`god::changes`).
pub const KEPT: SignedDuration = SignedDuration::from_hours(24);
/// What a machine first seen is asked since: the start of its log.
const FIRST: &str = "1970-01-01T00:00:00Z";

/// The person's machines, as the designated daemon reaches them.
pub trait Machines {
    /// The machines to ask, by device id in hex: the designation's reach.
    fn machines(&self) -> Vec<String>;
    /// `machine`'s changes since `since`, an RFC 3339 time: its answer, or
    /// why it gave none (offline, refused).
    fn changes(&self, machine: &str, since: &str) -> Result<ChangesSince, String>;
}

/// What starts a run: AS04's runner, which queues it.
pub trait Starter {
    fn start(&mut self, trigger: Trigger);
}

/// Why a run starts, with what the daemon hands it.
#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// A batch of changes, oldest collected first: a triage run.
    Changes(Vec<Collected>),
    /// The brief, with the spans the change logs may no longer cover.
    Brief { gaps: Vec<Gap> },
    /// The brief the person asked for (`gruntas brief --refresh`, the
    /// record's `brief_asked`): a request of theirs, never counted against
    /// the day's runs (D14).
    Asked { gaps: Vec<Gap> },
    /// The evening wrap, at its time.
    Wrap,
    /// A follow-up came due.
    FollowUp(FollowUp),
}

/// One change, and the machine that reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collected {
    pub machine: String,
    pub change: Change,
}

/// A span of a machine's changes the assistant may never have seen: from
/// its last answer to where its log starts now, RFC 3339, by the
/// designated machine's clock. The brief keeps it (`Brief::gaps`).
pub use gruntas_client::assistant::Gap;

/// Whether `change` starts a run (D2).
pub fn starts_a_run(change: &Change) -> bool {
    change.list.as_ref().is_some_and(|l| {
        matches!(
            l.event,
            ListEvent::DecisionOpened
                | ListEvent::ListFinished
                | ListEvent::ListFailed
                | ListEvent::HolderGone
        )
    })
}

/// What this daemon holds of one machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    /// The `at` of the last answer handled: that machine's clock.
    since: String,
    /// When that answer came, by this machine's clock.
    answered: String,
    /// When it was first asked, by this machine's clock, until its log is
    /// read to the end: only a change after that starts a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    starting: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    machines: BTreeMap<String, Seen>,
    /// The last collection, RFC 3339, by this machine's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collected_at: Option<String>,
    /// The collection before the open batch's first (its first change was
    /// made after it), and when a change last joined it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    joined_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    batch: Vec<Collected>,
    /// For the next brief.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gaps: Vec<Gap>,
    /// The local day of the last brief started, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    briefed: Option<String>,
    /// The local day of the last wrap started, `YYYY-MM-DD`; none while
    /// the wrap is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wrapped: Option<String>,
    /// The person's last ask for a brief that was started
    /// (`AssistantRecord::brief_asked`), as the record wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<String>,
    /// The follow-ups started, while the notebook holds them or for
    /// `KEPT` after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fired: Vec<Fired>,
}

/// A follow-up started, and when, by this machine's clock.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fired {
    follow_up: FollowUp,
    started: String,
}

/// The designated daemon's schedule of runs.
pub struct Triggers {
    dir: PathBuf,
    tz: TimeZone,
    state: State,
    /// A presence changed since the last collection.
    presence: bool,
    /// Every list change collected since `take_seen`, whether or not it
    /// starts a run: what the daemon counts for the status line and
    /// watches decisions close by. Not kept across a restart.
    seen: Vec<Collected>,
    pace: Pace,
}

impl Triggers {
    /// The schedule kept in `dir`, telling the time in `tz` (the system's).
    pub fn load(dir: &Path, tz: TimeZone) -> Triggers {
        let state = std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Triggers {
            dir: dir.to_path_buf(),
            tz,
            state,
            presence: false,
            seen: Vec::new(),
            pace: Pace::from_env(),
        }
    }

    /// A machine came or went: every machine is asked at the next tick.
    pub fn presence_changed(&mut self) {
        self.presence = true;
    }

    /// The list changes collected since the last call, oldest first per
    /// machine: those a machine first seen already held are not among
    /// them, as they start no run.
    pub fn take_seen(&mut self) -> Vec<Collected> {
        std::mem::take(&mut self.seen)
    }

    /// The gaps the next brief will report.
    pub fn gaps(&self) -> &[Gap] {
        &self.state.gaps
    }

    /// One look at `now`: collect when due, start the batch when it
    /// closes, the brief at `brief` (`HH:MM`, local) and each of
    /// `follow_ups` come due. `follow_ups` is the notebook's, as read: a
    /// notebook that did not read is no tick. Written when something moved.
    pub fn tick(
        &mut self,
        now: Timestamp,
        brief: &str,
        follow_ups: &[FollowUp],
        machines: &dyn Machines,
        starter: &mut dyn Starter,
    ) {
        let closing = self.closing(now);
        let due = self.presence
            || closing
            || time(&self.state.collected_at)
                .is_none_or(|c| now >= c + self.pace.collect_every || now < c);
        let mut moved = due;
        if due {
            self.presence = false;
            let joined = self.collect(now, machines);
            let most = time(&self.state.batch_at)
                .is_none_or(|b| now >= b + self.pace.batch_most || now < b);
            if closing && (!joined || most) {
                self.state.batch_at = None;
                self.state.joined_at = None;
                starter.start(Trigger::Changes(std::mem::take(&mut self.state.batch)));
            }
        }
        moved |= self.brief(now, brief, starter);
        moved |= self.follow_ups(now, follow_ups, starter);
        if moved {
            self.save();
        }
    }

    /// The person's ask for a brief (`AssistantRecord::brief_asked`, as
    /// the record read at `now` holds it): a brief started for each ask
    /// other than the last one started, once, while it is at most `KEPT`
    /// old by this machine's clock, so a daemon back after a day away
    /// starts it. Asks are told apart by value, never ordered: they are
    /// stamped by the clocks of different devices. `move` and `off` clear
    /// the ask, so a new designated machine starts none it never saw.
    pub fn asked(&mut self, now: Timestamp, asked: Option<&str>, starter: &mut dyn Starter) {
        let Some(at) = asked.and_then(|a| a.parse::<Timestamp>().ok()) else {
            return;
        };
        if time(&self.state.asked) == Some(at) {
            return;
        }
        self.state.asked = Some(at.to_string());
        if now.duration_since(at) <= KEPT {
            starter.start(Trigger::Asked {
                gaps: std::mem::take(&mut self.state.gaps),
            });
        }
        self.save();
    }

    /// Whether the open batch would close at `now`: quiet for `BATCH`, past
    /// `BATCH_MOST`, or opened in what is now the future.
    fn closing(&self, now: Timestamp) -> bool {
        let (Some(opened), Some(joined)) =
            (time(&self.state.batch_at), time(&self.state.joined_at))
        else {
            return false;
        };
        now >= joined + self.pace.batch || now >= opened + self.pace.batch_most || now < opened
    }

    /// Every machine asked since its last answer handled: whether a change
    /// that starts a run joined the batch.
    fn collect(&mut self, now: Timestamp, machines: &dyn Machines) -> bool {
        let before = self
            .state
            .collected_at
            .replace(now.to_string())
            .unwrap_or_else(|| now.to_string());
        let mut joined = false;
        for m in machines.machines() {
            let seen = self.state.machines.get(&m).cloned();
            let Some((since, changes, ended)) = read(
                machines,
                &m,
                seen.as_ref().map_or(FIRST, |s| s.since.as_str()),
            ) else {
                continue;
            };
            let starting = seen.as_ref().map_or(Some(now), |s| time(&s.starting));
            if let Some(last) = seen
                .as_ref()
                .and_then(|s| s.answered.parse::<Timestamp>().ok())
                .filter(|last| now.duration_since(*last) > KEPT)
            {
                self.state.gaps.push(Gap {
                    machine: m.clone(),
                    from: last.to_string(),
                    to: (now - KEPT).to_string(),
                });
            }
            let after = |c: &Change| {
                starting.is_none_or(|first| c.at.parse::<Timestamp>().is_ok_and(|at| at > first))
            };
            let listed: Vec<Collected> = changes
                .into_iter()
                .filter(|c| c.list.is_some() && after(c))
                .map(|change| Collected {
                    machine: m.clone(),
                    change,
                })
                .collect();
            let new: Vec<Collected> = listed
                .iter()
                .filter(|c| starts_a_run(&c.change))
                .cloned()
                .collect();
            self.seen.extend(listed);
            if !new.is_empty() {
                joined = true;
                self.state.batch_at.get_or_insert_with(|| before.clone());
                self.state.joined_at = Some(now.to_string());
                self.state.batch.extend(new);
            }
            let starting = starting.filter(|_| !ended).map(|t| t.to_string());
            self.state.machines.insert(
                m,
                Seen {
                    since,
                    answered: now.to_string(),
                    starting,
                },
            );
        }
        joined
    }

    /// The brief started once a day at its local time (`daily`).
    fn brief(&mut self, now: Timestamp, brief: &str, starter: &mut dyn Starter) -> bool {
        let Ok(time) = brief.parse::<jiff::civil::Time>() else {
            return false;
        };
        let (moved, due) = daily(&self.tz, now, time, &mut self.state.briefed);
        if due {
            starter.start(Trigger::Brief {
                gaps: std::mem::take(&mut self.state.gaps),
            });
        }
        moved
    }

    /// The evening wrap at `wrap` (`HH:MM`, local; none while it is off,
    /// the record's `wrap_at` as read at `now`), by the brief's rules
    /// (`daily`). Off, once a look sees it, forgets the last wrap's day, so
    /// turning it on later starts none for a time already passed that day;
    /// as with the brief, one off and on again between looks (or while the
    /// assistant was off) keeps the day, and may start the day's wrap late.
    pub fn wrap(&mut self, now: Timestamp, wrap: Option<&str>, starter: &mut dyn Starter) {
        let moved = match wrap.and_then(|w| w.parse::<jiff::civil::Time>().ok()) {
            None => self.state.wrapped.take().is_some(),
            Some(time) => {
                let (moved, due) = daily(&self.tz, now, time, &mut self.state.wrapped);
                if due {
                    starter.start(Trigger::Wrap);
                }
                moved
            }
        };
        if moved {
            self.save();
        }
    }

    /// Each follow-up due started once. One started is remembered while
    /// the notebook holds it, or for `KEPT` after it started, so a notebook
    /// read short once starts none again.
    fn follow_ups(
        &mut self,
        now: Timestamp,
        follow_ups: &[FollowUp],
        starter: &mut dyn Starter,
    ) -> bool {
        let before = self.state.fired.len();
        self.state.fired.retain(|f| {
            follow_ups.contains(&f.follow_up)
                || f.started
                    .parse::<Timestamp>()
                    .is_ok_and(|s| now.duration_since(s) <= KEPT)
        });
        let mut moved = self.state.fired.len() != before;
        for f in follow_ups {
            let due = f.at.parse::<Timestamp>().is_ok_and(|at| at <= now);
            if due && !self.state.fired.iter().any(|d| d.follow_up == *f) {
                self.state.fired.push(Fired {
                    follow_up: f.clone(),
                    started: now.to_string(),
                });
                starter.start(Trigger::FollowUp(f.clone()));
                moved = true;
            }
        }
        moved
    }

    fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.state) {
            let _ = write_private(&self.dir, FILE, &bytes);
        }
    }
}

/// A run once a day at `time`, local in `tz`, `day` the local day of the
/// last one started: whether `day` moved, and whether the run is due now.
/// With no day yet, today's counts as done when its time has passed, so
/// turning the assistant (or the wrap) on in the afternoon starts it
/// tomorrow; a daemon that was down at the time starts it when it is back.
fn daily(
    tz: &TimeZone,
    now: Timestamp,
    time: jiff::civil::Time,
    day: &mut Option<String>,
) -> (bool, bool) {
    let local = now.to_zoned(tz.clone());
    let today = local.date().to_string();
    let passed = local.time() >= time;
    match day {
        None => {
            *day = Some(if passed {
                today
            } else {
                local.date().yesterday().map_or(today, |d| d.to_string())
            });
            (true, false)
        }
        Some(d) if passed && *d < today => {
            *day = Some(today);
            (true, true)
        }
        Some(_) => (false, false),
    }
}

fn time(t: &Option<String>) -> Option<Timestamp> {
    t.as_deref().and_then(|t| t.parse().ok())
}

/// `machine`'s changes after `since`, every page of them: the next `since`,
/// the changes and whether the log was read to its end; None when it gave
/// no answer that reads. An answer whose time does not read stops the
/// reading, as its `at` would be no `since`.
fn read(
    machines: &dyn Machines,
    machine: &str,
    since: &str,
) -> Option<(String, Vec<Change>, bool)> {
    let (mut since, mut changes, mut answered, mut ended) =
        (since.to_string(), Vec::new(), false, false);
    for _ in 0..PAGES {
        let Ok(answer) = machines.changes(machine, &since) else {
            break;
        };
        if answer.at.parse::<Timestamp>().is_err() {
            break;
        }
        answered = true;
        ended = answer.changes.is_empty() || answer.at == since;
        changes.extend(answer.changes);
        since = answer.at;
        if ended {
            break;
        }
    }
    answered.then_some((since, changes, ended))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tests_pace_shortens_d2s_and_keeps_its_proportions() {
        assert_eq!(
            Pace::tested(None),
            Pace {
                collect_every: COLLECT_EVERY,
                batch: BATCH,
                batch_most: BATCH_MOST
            }
        );
        assert_eq!(
            Pace::tested(Some("8")),
            Pace {
                collect_every: SignedDuration::from_secs(8),
                batch: SignedDuration::from_secs(4),
                batch_most: SignedDuration::from_secs(12)
            }
        );
        for longer in ["120", "600", "0", "-3", "soon"] {
            assert_eq!(Pace::tested(Some(longer)), Pace::default(), "{longer}");
        }
    }
}
