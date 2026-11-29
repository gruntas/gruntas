//! The assistant's triggers on the designated machine (the assistant's
//! spec, D2, R-AST-2): when its daemon starts a run, and with what.
//!
//! Nothing pushes changes between machines, so the designated daemon asks
//! each of the person's machines for its changes (the `changes` host
//! command, `super::god::changes`) since the last answer it handled, every
//! `COLLECT_EVERY` and at once after a presence change
//! (`Triggers::presence_changed`). Four of a list's events start a run: a
//! decision opened, a list finished, a list failed and a holder gone
//! (`starts_a_run`). The first one collected opens a batch; whatever any
//! machine reports before `BATCH` has passed joins it, collected once more
//! as the batch closes, so changes within 60 seconds of each other start
//! one run, and one made elsewhere starts a run within 3 minutes.
//!
//! The brief starts at the designation's time (08:30 by default), the
//! designated machine's local time, once a day; a follow-up in the
//! notebook starts a run when it comes due, once. A machine whose answer
//! is more than the change log's `KEPT` past the `since` it was asked
//! (the designated machine was offline that long, or the other was) may
//! have dropped changes: the span is kept as a `Gap` and handed to the
//! next brief.
//!
//! Kept in `FILE` beside the daemon's other state: each machine's `since`,
//! the open batch, the gaps, the last brief's day and the follow-ups
//! fired, so a restarted daemon resumes from the last change it handled
//! and starts nothing twice. The run itself is the `Starter`'s: one at a
//! time, queued, timed out and on the right model (AS04's runner), and so
//! is asking a machine (`Machines`), so this module is the schedule alone.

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
/// How long a batch stays open after its first change (D2).
pub const BATCH: SignedDuration = SignedDuration::from_secs(60);
/// How long a machine's change log keeps a change (`god::changes`).
pub const KEPT: SignedDuration = SignedDuration::from_hours(24);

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
    /// The brief, with the spans the change logs could no longer cover.
    Brief { gaps: Vec<Gap> },
    /// A follow-up came due.
    FollowUp(FollowUp),
}

/// One change, and the machine that reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collected {
    pub machine: String,
    pub change: Change,
}

/// A span of a machine's changes the assistant never saw: from the
/// `since` it last handled to where the machine's log now starts, both
/// RFC 3339 by that machine's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    pub machine: String,
    pub from: String,
    pub to: String,
}

/// Whether `change` starts a run (D2).
pub fn starts_a_run(change: &Change) -> bool {
    change.list.as_ref().is_some_and(|l| matches!(l.event, ListEvent::DecisionOpened | ListEvent::ListFinished | ListEvent::ListFailed | ListEvent::HolderGone))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    /// Each machine's `since`: the `at` of the last answer handled.
    #[serde(default)]
    since: BTreeMap<String, String>,
    /// The last collection, RFC 3339, by this machine's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collected_at: Option<String>,
    /// When the open batch opened, by this machine's clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    batch: Vec<Collected>,
    /// For the next brief.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gaps: Vec<Gap>,
    /// The local day of the last brief started, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    briefed: Option<String>,
    /// The follow-ups started, while the notebook still holds them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fired: Vec<FollowUp>,
}

/// The designated daemon's schedule of runs.
pub struct Triggers {
    dir: PathBuf,
    tz: TimeZone,
    state: State,
    /// A presence changed since the last collection.
    presence: bool,
}

impl Triggers {
    /// The schedule kept in `dir`, telling the time in `tz` (the system's).
    pub fn load(dir: &Path, tz: TimeZone) -> Triggers {
        let state = std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Triggers { dir: dir.to_path_buf(), tz, state, presence: false }
    }

    /// A machine came or went: every machine is asked at the next tick.
    pub fn presence_changed(&mut self) {
        self.presence = true;
    }

    /// The gaps the next brief will report.
    pub fn gaps(&self) -> &[Gap] {
        &self.state.gaps
    }

    /// One look at `now`: collect when due, start the batch when it
    /// closes, the brief at `brief` (`HH:MM`, local) and each of
    /// `follow_ups` (the notebook's) come due. Written only when something
    /// moved.
    pub fn tick(&mut self, now: Timestamp, brief: &str, follow_ups: &[FollowUp], machines: &dyn Machines, starter: &mut dyn Starter) {
        let mut moved = false;
        let closing = time(&self.state.batch_at).is_some_and(|b| now >= b + BATCH);
        let due = self.presence || closing || time(&self.state.collected_at).is_none_or(|c| now >= c + COLLECT_EVERY || now < c);
        if due {
            self.presence = false;
            self.collect(now, machines);
            moved = true;
        }
        if time(&self.state.batch_at).is_some_and(|b| now >= b + BATCH) {
            self.state.batch_at = None;
            starter.start(Trigger::Changes(std::mem::take(&mut self.state.batch)));
            moved = true;
        }
        moved |= self.brief(now, brief, starter);
        moved |= self.follow_ups(now, follow_ups, starter);
        if moved {
            self.save();
        }
    }

    /// Every machine asked since its last answer handled. An answer whose
    /// time does not read is dropped: its `at` would be no `since`.
    fn collect(&mut self, now: Timestamp, machines: &dyn Machines) {
        self.state.collected_at = Some(now.to_string());
        for m in machines.machines() {
            let since = self.state.since.get(&m).cloned().unwrap_or_else(|| now.to_string());
            let Ok(answer) = machines.changes(&m, &since) else { continue };
            let Ok(at) = answer.at.parse::<Timestamp>() else { continue };
            if since.parse::<Timestamp>().is_ok_and(|s| at.duration_since(s) > KEPT) {
                self.state.gaps.push(Gap { machine: m.clone(), from: since.clone(), to: (at - KEPT).to_string() });
            }
            let new: Vec<Collected> = answer.changes.into_iter().filter(starts_a_run).map(|change| Collected { machine: m.clone(), change }).collect();
            if !new.is_empty() && self.state.batch_at.is_none() {
                self.state.batch_at = Some(now.to_string());
            }
            self.state.batch.extend(new);
            self.state.since.insert(m, answer.at);
        }
    }

    /// The brief started once a day at its local time. A schedule with no
    /// brief yet counts today's as done when its time has passed, so
    /// turning the assistant on in the afternoon briefs tomorrow.
    fn brief(&mut self, now: Timestamp, brief: &str, starter: &mut dyn Starter) -> bool {
        let Ok(time) = brief.parse::<jiff::civil::Time>() else { return false };
        let local = now.to_zoned(self.tz.clone());
        let today = local.date().to_string();
        let passed = local.time() >= time;
        match &self.state.briefed {
            None => {
                self.state.briefed = Some(if passed { today } else { local.date().yesterday().map_or(today, |d| d.to_string()) });
                true
            }
            Some(day) if passed && *day < today => {
                self.state.briefed = Some(today);
                starter.start(Trigger::Brief { gaps: std::mem::take(&mut self.state.gaps) });
                true
            }
            Some(_) => false,
        }
    }

    /// Each follow-up due started once; those the notebook dropped
    /// forgotten.
    fn follow_ups(&mut self, now: Timestamp, follow_ups: &[FollowUp], starter: &mut dyn Starter) -> bool {
        let before = self.state.fired.len();
        self.state.fired.retain(|f| follow_ups.contains(f));
        let mut moved = self.state.fired.len() != before;
        for f in follow_ups {
            let due = f.at.parse::<Timestamp>().is_ok_and(|at| at <= now);
            if due && !self.state.fired.contains(f) {
                self.state.fired.push(f.clone());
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

fn time(t: &Option<String>) -> Option<Timestamp> {
    t.as_deref().and_then(|t| t.parse().ok())
}
