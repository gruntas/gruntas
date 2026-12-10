//! The daily caps (the assistant's spec, D14, R-AST-12), counted in the
//! notebook (`Notebook::caps`) by the designated daemon: per day, from
//! midnight in this machine's local time, `RUNS` runs started by changes,
//! the schedule and follow-ups, and `RULE_ANSWERS` answers under a rule.
//! The person's own requests are not counted against these and still run
//! while paused; they have their own cap (below). (Plan messages are
//! counted by each target, AS12's.)
//!
//! A breach pauses (`Notebook::pause`): the runs the caps count, and
//! answers under a rule, are refused until the next local day or until
//! `gruntas assistant resume` (`resume`), which leaves the epoch alone.
//! The person's own requests have their own `REQUESTS` a day (`request`).
//! The functions change the notebook as given; the daemon writes it.
//!
//! The seams: whatever starts a run (the triggers) asks `start_run`
//! first, and the `assistant_answer` tool asks `rule_answer` before it
//! sends the answer; the daemon calls `resume` when the assistant record
//! says the person resumed after the pause began.

use gruntas_client::assistant::{CapCounters, Notebook, Pause, PauseReason};
use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Runs a day started by changes, the schedule and follow-ups (D14).
pub const RUNS: u32 = 100;
/// Answers under a rule a day (D14).
pub const RULE_ANSWERS: u32 = 50;
/// The person's `/gruntas` requests a day (D15): counted apart from the
/// runs, never paused by them.
pub const REQUESTS: u32 = 30;

/// What started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// Changes on the person's machines.
    Changes,
    /// The schedule: the brief and the evening wrap.
    Schedule,
    /// One of the assistant's follow-ups.
    FollowUp,
    /// The person's own request: never counted, never paused.
    Request,
}

/// Refused: the assistant is paused, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paused(pub PauseReason);

impl std::fmt::Display for Paused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let why = match self.0 {
            PauseReason::Runs => format!("today's {RUNS} runs are used"),
            PauseReason::RuleAnswers => {
                format!("today's {RULE_ANSWERS} answers under a rule are used")
            }
            PauseReason::Other => "it was paused".to_string(),
        };
        write!(
            f,
            "Gruntas is paused until tomorrow: {why}; `gruntas assistant resume` lifts it"
        )
    }
}

/// `now`'s date in `tz`, `YYYY-MM-DD`: the day the caps count.
pub fn day(now: Timestamp, tz: &TimeZone) -> String {
    now.to_zoned(tz.clone()).date().to_string()
}

/// A later day starts the counts again and lifts the pause. A clock or
/// time zone set back to an earlier day keeps both, now counted as that
/// day's, so the next day after it starts them again.
fn roll(n: &mut Notebook, now: Timestamp, tz: &TimeZone) {
    let today = day(now, tz);
    if today > n.caps.day {
        n.caps = CapCounters {
            day: today,
            ..CapCounters::default()
        };
        n.pause = None;
    } else if today < n.caps.day {
        n.caps.day = today;
    }
}

fn pause(n: &mut Notebook, reason: PauseReason, now: Timestamp) -> Paused {
    if n.pause.is_none() {
        n.pause = Some(Pause {
            reason,
            since: now.to_string(),
        });
    }
    Paused(reason)
}

/// Whether a run started by `by` may start at `now`: counted when it may,
/// refused while paused or once the day's `RUNS` are used, which pauses.
/// A request always may.
pub fn start_run(
    n: &mut Notebook,
    by: Started,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<(), Paused> {
    roll(n, now, tz);
    if by == Started::Request {
        return Ok(());
    }
    if let Some(p) = &n.pause {
        return Err(Paused(p.reason));
    }
    if n.caps.runs >= RUNS {
        return Err(pause(n, PauseReason::Runs, now));
    }
    n.caps.runs += 1;
    Ok(())
}

/// Whether an answer under a rule may be sent at `now`: counted when it
/// may, refused while paused or once the day's `RULE_ANSWERS` are used,
/// which pauses. One counted is one more answered by rules since the last
/// brief, on the status line (`Notebook::counts`, D15).
pub fn rule_answer(n: &mut Notebook, now: Timestamp, tz: &TimeZone) -> Result<(), Paused> {
    roll(n, now, tz);
    if let Some(p) = &n.pause {
        return Err(Paused(p.reason));
    }
    if n.caps.rule_answers >= RULE_ANSWERS {
        return Err(pause(n, PauseReason::RuleAnswers, now));
    }
    n.caps.rule_answers += 1;
    n.counts.rule_answers = n.counts.rule_answers.saturating_add(1);
    Ok(())
}

/// Refused: the day's `REQUESTS` are used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestsUsed;

impl std::fmt::Display for RequestsUsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "today's {REQUESTS} requests to Gruntas are used: ask again tomorrow, or read `gruntas brief` on a terminal"
        )
    }
}

/// Whether one of the person's requests may run at `now` (D15): counted
/// when it may, refused once the day's `REQUESTS` are used. A pause of the
/// runs leaves requests be, and a request's refusal pauses nothing.
pub fn request(n: &mut Notebook, now: Timestamp, tz: &TimeZone) -> Result<(), RequestsUsed> {
    roll(n, now, tz);
    if n.caps.requests >= REQUESTS {
        return Err(RequestsUsed);
    }
    n.caps.requests += 1;
    Ok(())
}

/// `gruntas assistant resume`, as the daemon applies it: the pause lifted
/// and the day's counts started again, so the caps hold afresh for the
/// rest of the day. The epoch is the record's and is not touched.
pub fn resume(n: &mut Notebook) {
    n.pause = None;
    n.caps.runs = 0;
    n.caps.rule_answers = 0;
}
