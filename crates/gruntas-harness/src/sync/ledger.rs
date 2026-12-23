//! The ledger (projects D21; R-PRJ-19, R-PRJ-20): what this machine did
//! for each project on each UTC day, counted from its session store and
//! written by the daemon as one sealed record per (device, project, day)
//! (`store::ledger`); and what every machine's records say, read back as
//! a project's 7-day strip and its "last active".
//!
//! **Counting** (`days`): a turn counts on the UTC day it started, under
//! the project its session started in — the session's worktree, resolved
//! from the common git directory the store recorded for it (R-PRJ-6),
//! files only, so a session whose worktree is gone still counts where it
//! ran. A session that resolves to no project (not a repo, unresolved, a
//! local project with no id yet) counts under `unattributed`. The
//! activity part counts the sessions with a turn that started that day,
//! those turns, and the minutes of the day any of them ran in; the cost
//! part sums each (account, model)'s tokens and prices them with the
//! price table `gruntas sessions` uses, at write time, unless the source
//! stated its own figure. The account is the provider the turn ran on: the
//! store keeps no finer one. A model with no price costs 0 here, its tokens
//! kept for re-pricing.
//!
//! **Writing** (`status_store::Publisher`): at most every `EVERY`, and as
//! soon as a session on the board ends; a record only when its figures
//! changed, so its `written_at` is when they last moved; and each machine
//! removes its own records past retention (`ledger::expired`).
//!
//! **Reading** (`strip`): every machine's records for a project, summed
//! per day, each machine's figure as it last reported it — a record the
//! registry withholds undercounts, and one it serves stale is refused
//! against its pin or shown with the older time it carries, never a
//! figure made up (D20).

use crate::host::Pricer;
use crate::protocol::Usage;
use gruntas_client::project::{self, Resolution};
use gruntas_client::store::ledger::{self, Activity, Cost, LedgerProject, LedgerRecord};
use gruntas_store::LedgerTurn;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

/// How often a machine rewrites its ledger records at most (D21), but for
/// a session's end.
pub const EVERY: Duration = Duration::from_secs(15 * 60);

/// What this machine did for one project on one UTC day: a ledger
/// record's figures, before it is sealed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    /// The origin the project's id derives from (`Project::id_origin`), or
    /// `local:<id>` for a local project; none: unattributed.
    pub project: Option<String>,
    /// `YYYY-MM-DD`, UTC.
    pub day: String,
    pub activity: Activity,
    pub cost: Vec<Cost>,
}

/// Where the daemon's publisher reads this machine's days from.
pub trait Source: Send {
    /// Every day within retention of `today` this machine did anything on.
    fn days(&self, today: &str) -> Result<Vec<Day>, String>;
    /// Today, UTC: the day retention is counted back from.
    fn today(&self) -> String {
        ledger::day_of(jiff::Timestamp::now())
    }
}

/// The daemon's source: gruntas.db as it stands (native sessions are
/// projected into it after each turn, other harnesses' transcripts as of
/// their last import), priced with `pricer`.
pub struct FromStore {
    pub pricer: Pricer,
}

impl Source for FromStore {
    fn days(&self, today: &str) -> Result<Vec<Day>, String> {
        let conn =
            gruntas_store::open(&gruntas_api::home::process_env).map_err(|e| e.to_string())?;
        let turns =
            gruntas_store::ledger_turns(&conn, since_ms(today)).map_err(|e| e.to_string())?;
        let mut resolved: HashMap<(String, String), Option<String>> = HashMap::new();
        let project = |t: &LedgerTurn| {
            resolved
                .entry((t.common_dir.clone(), t.worktree_path.clone()))
                .or_insert_with(|| project_of(&t.common_dir, &t.worktree_path))
                .clone()
        };
        Ok(days(
            &turns,
            project,
            |p, m, u| (self.pricer)(p, m, u),
            today,
        ))
    }
}

/// The first millisecond of the oldest day within retention of `today`.
fn since_ms(today: &str) -> i64 {
    today
        .parse::<jiff::civil::Date>()
        .ok()
        .and_then(|d| {
            d.checked_sub(jiff::Span::new().days(i64::from(ledger::RETENTION_DAYS)))
                .ok()
        })
        .and_then(|d| d.to_zoned(jiff::tz::TimeZone::UTC).ok())
        .map_or(0, |z| z.timestamp().as_millisecond())
}

/// The project a session that started in the worktree at `path`, whose
/// common git directory the store recorded as `common_dir`, counts under:
/// its id origin, `local:<id>` for a local project, or none (unattributed).
pub fn project_of(common_dir: &str, path: &str) -> Option<String> {
    match crate::worktree::resolve_stored(common_dir, path) {
        Resolution::Project(p) => Some(p.id_origin),
        Resolution::Local(l) if !l.id.is_empty() => {
            Some(format!("{}{}", project::LOCAL_PREFIX, l.id))
        }
        _ => None,
    }
}

/// What `turns` add up to per (project, UTC day), for the days within
/// retention of `today`: each turn on the day it started, under
/// `project_of` its session; priced by `price` (US dollars) where the
/// source stated no figure.
pub fn days(
    turns: &[LedgerTurn],
    mut project_of: impl FnMut(&LedgerTurn) -> Option<String>,
    price: impl Fn(&str, &str, &Usage) -> Option<f64>,
    today: &str,
) -> Vec<Day> {
    #[derive(Default)]
    struct Acc {
        sessions: BTreeSet<String>,
        turns: u32,
        minutes: BTreeSet<i64>,
        cost: BTreeMap<(String, String), Cost>,
    }
    let mut by: BTreeMap<(Option<String>, String), Acc> = BTreeMap::new();
    for t in turns {
        let Ok(start) = jiff::Timestamp::from_millisecond(t.started_ms) else {
            continue;
        };
        let day = ledger::day_of(start);
        if ledger::expired(&day, today) {
            continue;
        }
        let acc = by.entry((project_of(t), day)).or_default();
        acc.sessions.insert(t.session_id.clone());
        acc.turns = acc.turns.saturating_add(1);
        // Every minute it ran in, its own day's and past midnight alike:
        // the turn, and so its minutes, count on its start day.
        let (first, last) = (
            t.started_ms.div_euclid(60_000),
            t.ended_ms.max(t.started_ms).div_euclid(60_000),
        );
        acc.minutes
            .extend(first..=last.min(first + i64::from(ledger::MINUTES_PER_DAY)));

        let (account, model) = (cost_name(&t.provider), cost_name(&t.model));
        let usage = Usage {
            input_tokens: t.input,
            output_tokens: t.output,
            cache_read_tokens: t.cache_read,
            cache_write_tokens: t.cache_write,
            reasoning_tokens: t.reasoning,
        };
        let usd_micros = match t.usd_micros {
            Some(m) => m.max(0) as u64,
            None if model == "unknown" => 0,
            None => price(&t.provider, &t.model, &usage)
                .map_or(0, |usd| (usd * 1e6).round().max(0.0) as u64),
        };
        let line = acc
            .cost
            .entry((account.clone(), model.clone()))
            .or_insert_with(|| Cost {
                account,
                model,
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                usd_micros: 0,
            });
        let add = |n: i64| n.max(0) as u64;
        line.input_tokens += add(t.input);
        line.output_tokens += add(t.output) + add(t.reasoning);
        line.cache_read_tokens += add(t.cache_read);
        line.cache_write_tokens += add(t.cache_write);
        line.usd_micros += usd_micros;
    }
    by.into_iter()
        .map(|((project, day), acc)| Day {
            project,
            day,
            activity: Activity {
                sessions: acc.sessions.len() as u32,
                turns: acc.turns,
                active_minutes: (acc.minutes.len() as u32).min(ledger::MINUTES_PER_DAY),
            },
            // The cost part holds at most `MAX_COSTS` lines: the costliest.
            cost: {
                let mut lines: Vec<Cost> = acc.cost.into_values().collect();
                if lines.len() > ledger::MAX_COSTS {
                    lines.sort_by(|a, b| {
                        b.usd_micros
                            .cmp(&a.usd_micros)
                            .then(b.output_tokens.cmp(&a.output_tokens))
                    });
                    lines.truncate(ledger::MAX_COSTS);
                    lines.sort_by(|a, b| (&a.account, &a.model).cmp(&(&b.account, &b.model)));
                }
                lines
            },
        })
        .collect()
}

/// A cost line's account or model as the record holds it: no control
/// character, at most `ledger::MAX_NAME` bytes, cut on a character;
/// `unknown` for none (Claude's `<synthetic>` names no model).
fn cost_name(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    if clean.trim().is_empty() || (clean.starts_with('<') && clean.ends_with('>')) {
        return "unknown".into();
    }
    let mut end = clean.len().min(ledger::MAX_NAME);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_string()
}

// ---- Reading ----

/// A ledger record as a reader received it.
#[derive(Debug, Clone, PartialEq)]
pub struct Reported {
    pub record: LedgerRecord,
    /// When this device received it, by its own clock.
    pub received_at: jiff::Timestamp,
}

/// One machine's part in a project's strip: when it last reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// The device, hex.
    pub device: String,
    /// The newest `written_at` of its records for the project: its figures
    /// are as it reported them then.
    pub reported_at: jiff::Timestamp,
}

/// A project's last 7 days across every machine (R-PRJ-20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strip {
    /// Active minutes per day, every machine's summed, oldest first, today
    /// last.
    pub minutes: [u32; 7],
    /// Turns per day, likewise.
    pub turns: [u32; 7],
    /// When it was last active on any machine: the newest `written_at` of
    /// a record with a turn, within retention, each no later than the end
    /// of the day it counts.
    pub last_active: Option<jiff::Timestamp>,
    /// Each machine that reported any day of it, newest report first.
    pub machines: Vec<Machine>,
}

/// `project`'s strip from every machine's `records`, the 7 days ending
/// `today` (UTC, `YYYY-MM-DD`): one record per (device, day) counted, the
/// newest written where a reader holds two.
pub fn strip(records: &[LedgerRecord], project: &LedgerProject, today: &str) -> Strip {
    let mut newest: BTreeMap<(&str, &str), &LedgerRecord> = BTreeMap::new();
    for r in records.iter().filter(|r| r.project == *project) {
        let at = |r: &LedgerRecord| r.written_at.parse::<jiff::Timestamp>().ok();
        let slot = newest
            .entry((r.device.as_str(), r.day.as_str()))
            .or_insert(r);
        if at(r) > at(slot) {
            *slot = r;
        }
    }
    let days: Vec<String> = match today.parse::<jiff::civil::Date>() {
        Ok(t) => (0..7)
            .rev()
            .filter_map(|back| t.checked_sub(jiff::Span::new().days(back)).ok())
            .map(|d| d.to_string())
            .collect(),
        Err(_) => Vec::new(),
    };
    let (mut minutes, mut turns) = ([0u32; 7], [0u32; 7]);
    let mut last_active = None;
    let mut machines: BTreeMap<&str, jiff::Timestamp> = BTreeMap::new();
    for ((device, day), r) in &newest {
        let Ok(at) = r.written_at.parse::<jiff::Timestamp>() else {
            continue;
        };
        if ledger::expired(day, today) {
            continue;
        }
        let seen = machines.entry(device).or_insert(at);
        *seen = (*seen).max(at);
        // Never later than the day it counts: a day's figures written
        // late (an import catching up) say nothing of today.
        let day_end = day
            .parse::<jiff::civil::Date>()
            .ok()
            .and_then(|d| d.tomorrow().ok())
            .and_then(|d| d.to_zoned(jiff::tz::TimeZone::UTC).ok())
            .map(|z| z.timestamp());
        if r.activity.turns > 0 {
            last_active = last_active.max(Some(day_end.map_or(at, |end| at.min(end))));
        }
        if let Some(i) = days.iter().position(|d| d == day) {
            minutes[i] = minutes[i].saturating_add(r.activity.active_minutes);
            turns[i] = turns[i].saturating_add(r.activity.turns);
        }
    }
    let mut machines: Vec<Machine> = machines
        .into_iter()
        .map(|(device, reported_at)| Machine {
            device: device.to_string(),
            reported_at,
        })
        .collect();
    machines.sort_by(|a, b| {
        b.reported_at
            .cmp(&a.reported_at)
            .then(a.device.cmp(&b.device))
    });
    Strip {
        minutes,
        turns,
        last_active,
        machines,
    }
}

/// The bars, lowest first: an idle day is the lowest, any activity at
/// least the next.
const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

impl Strip {
    /// The 7 days as bars, scaled to the busiest: `▁▃▅█▂▁▆`.
    pub fn bars(&self) -> String {
        let max = self.minutes.iter().copied().max().unwrap_or(0).max(1);
        self.minutes
            .iter()
            .zip(self.turns)
            .map(|(&m, t)| match (m, t) {
                (0, 0) => BARS[0],
                _ => BARS[(u64::from(m) * 7).div_ceil(u64::from(max)).clamp(1, 7) as usize],
            })
            .collect()
    }

    /// The strip's line in `gruntas project`: `▁▃▅█▂▁▆  last 7 days · last
    /// active 4m ago`.
    pub fn line(&self, now: jiff::Timestamp) -> String {
        format!(
            "{}  last 7 days · {}",
            self.bars(),
            self.last_active_text(now)
        )
    }

    /// "last active 4m ago", or "no activity recorded" when no machine
    /// reported a turn.
    pub fn last_active_text(&self, now: jiff::Timestamp) -> String {
        self.last_active.map_or_else(
            || "no activity recorded".to_string(),
            |at| format!("last active {}", ago(at, now)),
        )
    }

    /// Each machine's figure as it last reported it, named by `name`:
    /// `as last reported: desk 4m ago · laptop 2h ago`. Empty with none.
    pub fn reported_text(&self, name: impl Fn(&str) -> String, now: jiff::Timestamp) -> String {
        if self.machines.is_empty() {
            return String::new();
        }
        let each: Vec<String> = self
            .machines
            .iter()
            .map(|m| format!("{} {}", name(&m.device), ago(m.reported_at, now)))
            .collect();
        format!("as last reported: {}", each.join(" · "))
    }
}

/// How long before `now` `at` was, as views say it: `just now`, `4m ago`,
/// `3h ago`, `2d ago`.
pub fn ago(at: jiff::Timestamp, now: jiff::Timestamp) -> String {
    let secs = now.as_second().saturating_sub(at.as_second());
    match secs {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(session: &str, dir: &str, start: &str, end: &str) -> LedgerTurn {
        let ms = |s: &str| s.parse::<jiff::Timestamp>().unwrap().as_millisecond();
        LedgerTurn {
            session_id: session.into(),
            common_dir: dir.into(),
            started_ms: ms(start),
            ended_ms: ms(end),
            provider: "anthropic".into(),
            model: "claude-x".into(),
            input: 1000,
            output: 100,
            ..LedgerTurn::default()
        }
    }

    fn record(device: &str, day: &str, at: &str, minutes: u32, turns: u32) -> LedgerRecord {
        LedgerRecord {
            device: device.into(),
            project: LedgerProject::Unattributed,
            day: day.into(),
            written_at: at.into(),
            activity: Activity {
                sessions: 1,
                turns,
                active_minutes: minutes,
            },
            cost: Vec::new(),
        }
    }

    #[test]
    fn turns_add_up_per_project_and_start_day_with_their_minutes_and_cost() {
        let turns = [
            turn(
                "s1",
                "/a/.git",
                "2026-12-11T23:50:00Z",
                "2026-12-11T23:52:30Z",
            ),
            turn(
                "s1",
                "/a/.git",
                "2026-12-11T23:59:00Z",
                "2026-12-12T00:03:00Z",
            ),
            turn(
                "s1",
                "/a/.git",
                "2026-12-12T00:10:00Z",
                "2026-12-12T00:10:20Z",
            ),
            turn(
                "s2",
                "/b/.git",
                "2026-12-12T08:00:00Z",
                "2026-12-12T08:00:00Z",
            ),
            turn("s3", "", "2026-12-12T09:00:00Z", "2026-12-12T09:00:00Z"),
            turn(
                "old",
                "/a/.git",
                "2026-09-01T09:00:00Z",
                "2026-09-01T09:00:00Z",
            ),
        ];
        let project = |t: &LedgerTurn| match t.common_dir.as_str() {
            "" => None,
            d => Some(format!("github.com/x{d}")),
        };
        let price = |_: &str, _: &str, u: &Usage| {
            Some(u.input_tokens as f64 * 1e-6 + u.output_tokens as f64 * 1e-5)
        };
        let got = days(&turns, project, price, "2026-12-12");
        let find = |p: Option<&str>, d: &str| {
            got.iter()
                .find(|x| x.project.as_deref() == p && x.day == d)
                .unwrap_or_else(|| panic!("{p:?} {d} in {got:?}"))
        };
        let eve = find(Some("github.com/x/a/.git"), "2026-12-11");
        // 23:50–23:52 (3 minutes), 23:59–00:03 (5, past midnight, on its start day).
        assert_eq!(
            eve.activity,
            Activity {
                sessions: 1,
                turns: 2,
                active_minutes: 8
            }
        );
        assert_eq!(
            find(Some("github.com/x/a/.git"), "2026-12-12").activity,
            Activity {
                sessions: 1,
                turns: 1,
                active_minutes: 1
            }
        );
        assert_eq!(
            find(None, "2026-12-12").activity.turns,
            1,
            "no project: unattributed"
        );
        assert_eq!(got.len(), 4, "a day past retention is not counted: {got:?}");
        assert_eq!(
            eve.cost,
            vec![Cost {
                account: "anthropic".into(),
                model: "claude-x".into(),
                input_tokens: 2000,
                output_tokens: 200,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                usd_micros: 4000
            }]
        );

        // A stated figure wins; a model with no price costs 0, its tokens kept.
        let mut stated = turn("s4", "", "2026-12-12T10:00:00Z", "2026-12-12T10:00:00Z");
        stated.usd_micros = Some(777);
        let mut unpriced = turn("s4", "", "2026-12-12T10:01:00Z", "2026-12-12T10:01:00Z");
        unpriced.model = "mystery".into();
        let got = days(
            &[stated, unpriced],
            |_| None,
            |_, m, _| (m != "mystery").then_some(1.0),
            "2026-12-12",
        );
        let lines: Vec<(&str, u64, u64)> = got[0]
            .cost
            .iter()
            .map(|c| (c.model.as_str(), c.input_tokens, c.usd_micros))
            .collect();
        assert_eq!(lines, [("claude-x", 1000, 777), ("mystery", 1000, 0)]);
    }

    #[test]
    fn the_strip_sums_machines_per_day_and_says_when_each_last_reported() {
        let records = [
            record("aa", "2026-12-12", "2026-12-12T09:00:00Z", 30, 3),
            record("bb", "2026-12-12", "2026-12-12T09:56:00Z", 10, 1),
            record("aa", "2026-12-10", "2026-12-10T18:00:00Z", 60, 5),
            record("bb", "2026-12-06", "2026-12-06T12:00:00Z", 5, 1),
            record("bb", "2026-12-05", "2026-12-05T12:00:00Z", 500, 9),
        ];
        let s = strip(&records, &LedgerProject::Unattributed, "2026-12-12");
        assert_eq!(s.minutes, [5, 0, 0, 0, 60, 0, 40]);
        assert_eq!(s.turns, [1, 0, 0, 0, 5, 0, 4]);
        assert_eq!(s.bars(), "▂▁▁▁█▁▆");
        let now: jiff::Timestamp = "2026-12-12T10:00:00Z".parse().unwrap();
        assert_eq!(s.line(now), "▂▁▁▁█▁▆  last 7 days · last active 4m ago");
        assert_eq!(
            s.reported_text(
                |d| if d == "aa" {
                    "desk".into()
                } else {
                    "laptop".into()
                },
                now
            ),
            "as last reported: laptop 4m ago · desk 1h ago"
        );
        let none = strip(
            &records,
            &LedgerProject::Project(gruntas_client::store::id_key::ProjectId([7; 32])),
            "2026-12-12",
        );
        assert_eq!(
            (
                none.bars().as_str(),
                none.last_active_text(now).as_str(),
                none.reported_text(|d| d.into(), now).as_str()
            ),
            ("▁▁▁▁▁▁▁", "no activity recorded", "")
        );
        // A day's figures written late say nothing of today.
        let late = strip(
            &[record("aa", "2026-12-01", "2026-12-12T09:59:00Z", 5, 1)],
            &LedgerProject::Unattributed,
            "2026-12-12",
        );
        assert_eq!(
            late.last_active,
            Some("2026-12-02T00:00:00Z".parse().unwrap())
        );
        assert_eq!(
            late.machines[0].reported_at,
            "2026-12-12T09:59:00Z".parse::<jiff::Timestamp>().unwrap()
        );
    }

    #[test]
    fn a_cost_line_is_named_within_the_records_bounds() {
        assert_eq!(cost_name("claude\u{7}-x\n"), "claude-x");
        assert_eq!(
            (cost_name(""), cost_name("<synthetic>")),
            ("unknown".to_string(), "unknown".to_string())
        );
        let long = "ü".repeat(100);
        let cut = cost_name(&long);
        assert!(
            cut.len() <= ledger::MAX_NAME && cut.chars().all(|c| c == 'ü') && cut.len() == 128,
            "{}",
            cut.len()
        );
    }
}
