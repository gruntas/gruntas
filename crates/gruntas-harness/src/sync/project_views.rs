//! What `gruntas projects`, `gruntas project [p]` and gruntas_projects show
//! (the projects spec, D12, D19, D20, D27, R-PRJ-16, R-PRJ-20, R-PRJ-23):
//! pure functions from what a reader saw (`Seen`: every machine's status
//! lines, the lists and decisions, every machine's ledger, the shared
//! projects' views) to the overview's rows and one project's page, each as
//! JSON and as the lines a person reads.
//!
//! All machines, always (D20): every figure combines the person's machines
//! and, for a shared project, its readers' (D27); a machine's figure is as
//! it last reported it, and says so. A record withheld undercounts; nothing
//! here invents a figure.
//!
//! Slots later tickets fill: `suggestions` (PJ07's sibling repositories, a
//! line in the overview and a section of the page) and a session's
//! `package` label (PJ07, D16).

use super::ledger::{self, Strip};
use super::project_share::View;
use gruntas_client::lists::{Decision, DecisionState, ListState, ListTaskState, clean};
use gruntas_client::project::catalog::Known;
use gruntas_client::status::{Task, TaskState};
use gruntas_client::store::fold::ListRecord;
use gruntas_client::store::ledger::{LedgerProject, LedgerRecord};
use gruntas_client::store::project::ProjectRecord;
use serde::Serialize;
use std::collections::BTreeMap;

/// A session's status line as a reader holds it.
#[derive(Debug, Clone)]
pub struct Line {
    /// Whose session, for another reader's in a shared project; none for
    /// the person's own.
    pub who: Option<String>,
    /// The machine's name, and its device id (hex).
    pub machine: String,
    pub device: String,
    pub task: Task,
    /// When its machine last reported it.
    pub reported_at: jiff::Timestamp,
    /// Whether its machine reports live now; when not, the line reads "as
    /// last reported".
    pub fresh: bool,
}

/// A shared project this device reads (D27): its view, and this machine's
/// follow or mute (D25).
#[derive(Debug, Clone)]
pub struct Shared {
    /// Its id, hex.
    pub id: String,
    /// Its workspace's name.
    pub workspace: String,
    /// The named cluster it is restricted to, if it is.
    pub restricted: Option<String>,
    pub followed: bool,
    pub view: View,
}

/// What a reader saw, every machine's.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// The person's projects (`projects::catalog`).
    pub projects: Vec<Known>,
    /// Their Project records, for the page's header.
    pub records: Vec<ProjectRecord>,
    /// Every machine's status lines.
    pub lines: Vec<Line>,
    /// Every list, with its decisions: the store's and this machine's.
    pub lists: Vec<ListRecord>,
    /// Every machine's ledger records.
    pub ledger: Vec<LedgerRecord>,
    /// The key a day's ledger is filed under, by the origin it was
    /// worked under (`ledger::days`' project): each project's origins'.
    pub ledger_ids: BTreeMap<String, LedgerProject>,
    /// Machines' names by device id (lowercase hex).
    pub names: BTreeMap<String, String>,
    pub shared: Vec<Shared>,
    /// What was said of the read: a store not reached, a record refused.
    pub notes: Vec<String>,
    /// The sibling repositories suggested to join the projects (D15).
    pub suggested: Vec<super::suggestions::Suggestion>,
    pub now: Option<jiff::Timestamp>,
    /// The UTC day the strip ends on, `YYYY-MM-DD`.
    pub today: String,
}

/// One project as the views resolve it: what it is named by, its record,
/// and its shared view when it is shared.
struct One<'a> {
    known: Known,
    record: Option<&'a ProjectRecord>,
    shared: Option<&'a Shared>,
}

/// When a machine last reported a figure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reported {
    /// The machine's name, `who · machine` for another reader's.
    pub machine: String,
    pub device: String,
    /// RFC 3339.
    pub reported_at: String,
}

/// A project's lists summed: how many, and their tasks done, in all and
/// blocked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    pub lists: u32,
    pub done: u32,
    pub total: u32,
    pub blocked: u32,
}

/// One row of `gruntas projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    /// The stable id (hex), when the reader can tell it.
    pub id: Option<String>,
    pub alias: String,
    /// Its current origin, or `local:<id>`.
    pub origin: String,
    pub local: bool,
    pub name: String,
    pub cluster: Option<String>,
    /// The workspace it is shared in.
    pub workspace: Option<String>,
    /// For a shared project: `followed` or `muted` here.
    pub follow: Option<String>,
    /// Sessions working and waiting for an answer, on every machine.
    pub working: u32,
    pub waiting: u32,
    pub lists: Tally,
    pub decisions: u32,
    /// RFC 3339: when a machine last reported a turn in it (the ledger).
    pub last_active: Option<String>,
    /// Each machine whose ledger counts here, newest report first.
    pub reported: Vec<Reported>,
}

/// `gruntas projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub projects: Vec<Row>,
    /// PJ07's grouping suggestions, one line each.
    pub suggestions: Vec<String>,
    pub notes: Vec<String>,
}

/// One day of the strip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayFigure {
    pub day: String,
    pub turns: u32,
    pub active_minutes: u32,
}

/// A live session on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub who: Option<String>,
    pub machine: String,
    pub device: String,
    pub session: String,
    /// `working`, `waiting`, or `unknown` for one its machine last
    /// reported working and no longer reports live (central state R-CST-7).
    pub state: String,
    pub summary: String,
    /// The workspace member it runs in (PJ07, D16).
    pub package: Option<String>,
    /// RFC 3339: when its machine last reported it, while that machine is
    /// not live.
    pub as_last_reported: Option<String>,
}

/// The page's Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    /// The 7 days, oldest first.
    pub days: Vec<DayFigure>,
    pub bars: String,
    pub last_active: Option<String>,
    pub reported: Vec<Reported>,
    pub sessions: Vec<Session>,
}

/// A blocked task, named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocked {
    pub id: String,
    pub title: String,
    /// Its note, the tasks it waits for, or its decision.
    pub why: Option<String>,
}

/// A list on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListView {
    pub key: String,
    pub title: String,
    pub origin: String,
    pub state: ListState,
    pub done: u32,
    pub total: u32,
    pub blocked: u32,
    pub failed: u32,
    pub blocked_tasks: Vec<Blocked>,
}

/// An open decision on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionView {
    pub id: String,
    pub list: String,
    pub question: String,
}

/// `gruntas project [p]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub id: Option<String>,
    pub alias: String,
    pub origin: String,
    pub local: bool,
    pub name: String,
    pub former_origins: Vec<String>,
    /// Each repository's current origin.
    pub repos: Vec<String>,
    pub cluster: Option<String>,
    pub workspace: Option<String>,
    pub follow: Option<String>,
    /// Who can read it: "only you", or the workspace's people.
    pub readers: String,
    pub activity: Activity,
    pub lists: Vec<ListView>,
    pub decisions: Vec<DecisionView>,
    /// PJ07's pending grouping suggestions, one line each.
    pub suggestions: Vec<String>,
    pub notes: Vec<String>,
}

/// How long another reader's status line counts as live after it last
/// changed. A line is written when its session's status changes, and no
/// presence of theirs is read here, so this is a session's quiet spell, and
/// the clock difference between their machine and this one.
pub const SHARED_LIVE: jiff::SignedDuration = jiff::SignedDuration::from_mins(10);

/// How a local project's origin reads (D12).
pub const LOCAL_LINE: &str = "local · this machine only";

impl Seen {
    fn now(&self) -> jiff::Timestamp {
        self.now.unwrap_or_else(jiff::Timestamp::now)
    }

    /// Every project, the shared ones from their records: a personal
    /// project whose origin a shared one holds is that one (its work moved
    /// in, D28), and a shared alias a personal project holds reads
    /// `<workspace>/<alias>` (D11).
    fn all(&self) -> Vec<One<'_>> {
        let mut out: Vec<One<'_>> = Vec::new();
        let shared: Vec<(&Shared, &ProjectRecord)> = self
            .shared
            .iter()
            .filter_map(|s| Some((s, s.view.record.as_ref()?)))
            .collect();
        let holds = |k: &Known, r: &ProjectRecord| {
            r.repos.iter().flat_map(|x| &x.origins).any(|o| k.holds(o))
        };
        for k in &self.projects {
            if shared.iter().any(|(_, r)| holds(k, r)) {
                continue;
            }
            let record = self
                .records
                .iter()
                .find(|r| r.repos.iter().flat_map(|x| &x.origins).any(|o| k.holds(o)));
            out.push(One {
                known: k.clone(),
                record,
                shared: None,
            });
        }
        for (s, r) in shared {
            let first = r
                .repos
                .first()
                .map(|x| x.current().to_string())
                .unwrap_or_default();
            let mut known = Known::of_record(r, &first);
            known.id = Some(s.id.clone());
            if out
                .iter()
                .any(|o| o.known.alias.eq_ignore_ascii_case(&known.alias))
            {
                known.alias = format!("{}/{}", slug(&s.workspace), known.alias);
            }
            out.push(One {
                known,
                record: Some(r),
                shared: Some(s),
            });
        }
        out
    }

    /// The project `named` (as D10 named it) among them.
    fn one(&self, named: &Known) -> One<'_> {
        let all = self.all();
        let found = all.into_iter().find(|o| {
            o.known.id_origin == named.id_origin || named.origins.iter().any(|x| o.known.holds(x))
        });
        found.unwrap_or_else(|| One {
            known: named.clone(),
            record: None,
            shared: None,
        })
    }

    /// `p`'s status lines: its shared view's, and the person's own not
    /// mirrored there (a machine that publishes nothing to it, D30).
    fn lines_of(&self, p: &One<'_>) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        if let Some(s) = p.shared {
            let now = self.now();
            for l in &s.view.status {
                let Ok(at) = l.record.published_at.parse::<jiff::Timestamp>() else {
                    continue;
                };
                // Changed within `SHARED_LIVE` (either way: its writer's
                // clock), else as last reported: never working (central
                // state R-CST-7).
                let fresh = now.duration_since(at).abs() <= SHARED_LIVE;
                let mut task = l.record.task.clone();
                if !fresh && matches!(task.status.state, TaskState::Working | TaskState::Submitted)
                {
                    task.status.state = TaskState::Unspecified;
                }
                out.push(Line {
                    who: Some(l.who.clone()),
                    machine: l.machine.clone(),
                    device: l.record.device.clone(),
                    task,
                    reported_at: at.min(now),
                    fresh,
                });
            }
        }
        for l in self
            .lines
            .iter()
            .filter(|l| project_of(&l.task).is_some_and(|o| p.known.holds(o)))
        {
            // The person's own line, read live from their store, stands
            // for the copy mirrored to the project.
            out.retain(|x| x.task.id != l.task.id);
            out.push(l.clone());
        }
        out.retain(|l| !l.task.status.state.is_terminal());
        out.sort_by(|a, b| {
            a.who
                .cmp(&b.who)
                .then(a.machine.cmp(&b.machine))
                .then(a.task.id.cmp(&b.task.id))
        });
        out
    }

    /// `p`'s lists, the shared view's first, each key once per origin.
    fn lists_of(&self, p: &One<'_>) -> Vec<ListRecord> {
        let mut out: Vec<ListRecord> = p
            .shared
            .map(|s| s.view.lists.iter().map(|l| l.record.clone()).collect())
            .unwrap_or_default();
        for r in self.lists.iter().filter(|r| p.known.holds(&r.list.project)) {
            if !out
                .iter()
                .any(|o| o.list.project == r.list.project && o.list.key == r.list.key)
            {
                out.push(r.clone());
            }
        }
        out.sort_by(|a, b| {
            a.list
                .state
                .is_finished()
                .cmp(&b.list.state.is_finished())
                .then(a.list.key.cmp(&b.list.key))
                .then(a.list.project.cmp(&b.list.project))
        });
        out
    }

    /// `p`'s strip from every machine's ledger, and who reported it.
    /// Each repository's records are read apart and their strips summed:
    /// a rename's old and new origin hold the same turns (one record per
    /// device and day counts), two repositories' turns add up. A shared
    /// project's activity records count for other readers' machines.
    fn strip_of(&self, p: &One<'_>) -> (Strip, Vec<Reported>) {
        let mut repos: Vec<Vec<&String>> = match p.record {
            Some(r) if !r.repos.is_empty() => {
                r.repos.iter().map(|x| x.origins.iter().collect()).collect()
            }
            _ => vec![Vec::new()],
        };
        for o in p.known.origins.iter().chain([&p.known.id_origin]) {
            if !repos.iter().flatten().any(|x| *x == o) {
                repos[0].push(o);
            }
        }
        // One key each strip reads its records under.
        let under = LedgerProject::Unattributed;
        let mut groups: Vec<Vec<LedgerRecord>> = repos
            .iter()
            .map(|origins| {
                let keys: Vec<LedgerProject> = origins
                    .iter()
                    .filter_map(|o| self.ledger_ids.get(*o).copied())
                    .collect();
                self.ledger
                    .iter()
                    .filter(|r| keys.contains(&r.project))
                    .map(|r| LedgerRecord {
                        project: under,
                        ..r.clone()
                    })
                    .collect()
            })
            .collect();
        let mut names = self.names.clone();
        if let Some(s) = p.shared {
            // The project's own activity records, one per (device, day) for
            // the whole project: each (device, day) this person's own ledger
            // holds counts from there, per repository; the rest from here.
            let own: std::collections::BTreeSet<(String, String)> = groups
                .iter()
                .flatten()
                .map(|r| (r.device.to_ascii_lowercase(), r.day.clone()))
                .collect();
            let mut shared = Vec::new();
            for d in s.view.activity.iter().filter(|d| {
                !own.contains(&(d.part.device.to_ascii_lowercase(), d.part.day.clone()))
            }) {
                shared.push(LedgerRecord {
                    device: d.part.device.clone(),
                    project: under,
                    day: d.part.day.clone(),
                    written_at: d.part.written_at.clone(),
                    activity: d.part.activity,
                    cost: Vec::new(),
                });
                names
                    .entry(d.part.device.to_ascii_lowercase())
                    .or_insert_with(|| clean(&format!("{} · {}", d.who, d.machine)));
            }
            groups.push(shared);
        }
        let mut strip = Strip {
            minutes: [0; 7],
            turns: [0; 7],
            last_active: None,
            machines: Vec::new(),
        };
        for g in &groups {
            let one = ledger::strip(g, &under, &self.today);
            for i in 0..7 {
                strip.minutes[i] = strip.minutes[i].saturating_add(one.minutes[i]);
                strip.turns[i] = strip.turns[i].saturating_add(one.turns[i]);
            }
            strip.last_active = strip.last_active.max(one.last_active);
            for m in one.machines {
                match strip.machines.iter_mut().find(|x| x.device == m.device) {
                    Some(x) => x.reported_at = x.reported_at.max(m.reported_at),
                    None => strip.machines.push(m),
                }
            }
        }
        strip.machines.sort_by(|a, b| {
            b.reported_at
                .cmp(&a.reported_at)
                .then(a.device.cmp(&b.device))
        });
        let reported = strip
            .machines
            .iter()
            .map(|m| Reported {
                machine: names
                    .get(&m.device.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| short(&m.device)),
                device: m.device.clone(),
                reported_at: m.reported_at.to_string(),
            })
            .collect();
        (strip, reported)
    }

    fn row(&self, p: &One<'_>) -> Row {
        let lines = self.lines_of(p);
        let lists = self.lists_of(p);
        let (strip, reported) = self.strip_of(p);
        let mut tally = Tally::default();
        for r in lists.iter().filter(|r| !r.list.state.is_finished()) {
            let c = r.list.counts();
            tally.lists += 1;
            tally.done += c.done;
            tally.total += c.total;
            tally.blocked += c.blocked;
        }
        Row {
            id: p.known.id.clone().filter(|_| !p.known.is_local()),
            alias: clean(&p.known.alias),
            origin: clean(&p.known.origin),
            local: p.known.is_local(),
            name: clean(&p.known.name),
            cluster: p.record.and_then(|r| r.cluster.as_deref().map(clean)),
            workspace: p.shared.map(|s| clean(&s.workspace)),
            follow: p.shared.map(|s| {
                if s.followed {
                    "followed".into()
                } else {
                    "muted".into()
                }
            }),
            working: lines
                .iter()
                .filter(|l| state_word(l.task.status.state) == Some("working"))
                .count() as u32,
            waiting: lines
                .iter()
                .filter(|l| state_word(l.task.status.state) == Some("waiting"))
                .count() as u32,
            lists: tally,
            decisions: open_decisions(&lists).len() as u32,
            last_active: strip.last_active.map(|t| t.to_string()),
            reported,
        }
    }
}

/// The overview: one row per project, muted ones last, then the most
/// recently active first.
pub fn overview(seen: &Seen) -> Overview {
    let mut rows: Vec<Row> = seen.all().iter().map(|p| seen.row(p)).collect();
    rows.sort_by(|a, b| {
        let muted = |r: &Row| r.follow.as_deref() == Some("muted");
        let at = |r: &Row| {
            r.last_active
                .as_deref()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        };
        muted(a)
            .cmp(&muted(b))
            .then(at(b).cmp(&at(a)))
            .then(a.alias.cmp(&b.alias))
    });
    Overview {
        projects: rows,
        suggestions: suggestions(seen, None),
        notes: seen.notes.iter().map(|n| clean(n)).collect(),
    }
}

/// The project the views show under `alias` (compared case-insensitively):
/// a local project by its repository's alias (or `local:<alias>`), a
/// shared one as `<workspace>/<alias>`.
pub fn by_alias(seen: &Seen, alias: &str) -> Option<Known> {
    let alias = alias.trim();
    let local = alias.strip_prefix(gruntas_client::project::LOCAL_PREFIX);
    seen.all()
        .into_iter()
        .map(|o| o.known)
        .find(|k| match local {
            Some(a) => k.is_local() && k.alias.eq_ignore_ascii_case(a),
            None => k.alias.eq_ignore_ascii_case(alias),
        })
}

/// The page of the project D10 named `named`.
pub fn page(seen: &Seen, named: &Known) -> Page {
    let p = seen.one(named);
    let row = seen.row(&p);
    let (strip, reported) = seen.strip_of(&p);
    let now = seen.now();
    let days: Vec<String> = match seen.today.parse::<jiff::civil::Date>() {
        Ok(t) => (0..7)
            .rev()
            .filter_map(|back| t.checked_sub(jiff::Span::new().days(back)).ok())
            .map(|d| d.to_string())
            .collect(),
        Err(_) => Vec::new(),
    };
    let days = days
        .into_iter()
        .enumerate()
        .map(|(i, day)| DayFigure {
            day,
            turns: strip.turns[i],
            active_minutes: strip.minutes[i],
        })
        .collect();
    let sessions = seen
        .lines_of(&p)
        .iter()
        .map(|l| Session {
            who: l.who.as_deref().map(clean),
            machine: clean(&l.machine),
            device: l.device.clone(),
            session: l.task.id.clone(),
            state: state_word(l.task.status.state).unwrap_or("unknown").into(),
            summary: clean(
                &l.task
                    .status
                    .message
                    .as_ref()
                    .map(|m| m.summary())
                    .unwrap_or_default(),
            ),
            package: l
                .task
                .metadata
                .gruntas
                .package
                .as_ref()
                .map(|p| clean(&p.value)),
            as_last_reported: (!l.fresh).then(|| l.reported_at.min(now).to_string()),
        })
        .collect();
    let lists = seen.lists_of(&p);
    let decisions = open_decisions(&lists)
        .into_iter()
        .map(|d| DecisionView {
            id: clean(&d.id),
            list: clean(&d.list),
            question: clean(&d.question),
        })
        .collect();
    let lists = lists
        .iter()
        .map(|r| {
            let l = &r.list;
            let c = l.counts();
            let blocked_tasks = l
                .tasks
                .iter()
                .filter(|t| t.state == ListTaskState::Blocked)
                .map(|t| {
                    let waits: Vec<&str> = t
                        .depends_on
                        .iter()
                        .filter(|d| l.task(d).is_some_and(|x| x.state != ListTaskState::Done))
                        .map(String::as_str)
                        .collect();
                    let why = match (&t.note, waits.is_empty(), &t.decision) {
                        (Some(n), _, _) if !n.trim().is_empty() => Some(clean(n)),
                        (_, false, _) => Some(format!("waiting on {}", clean(&waits.join(", ")))),
                        (_, _, Some(_)) => Some("waiting on a decision".into()),
                        _ => None,
                    };
                    Blocked {
                        id: clean(&t.id),
                        title: clean(&t.title),
                        why,
                    }
                })
                .collect();
            ListView {
                key: clean(&l.key),
                title: clean(&l.title),
                origin: l.project.clone(),
                state: l.shown_state(&r.decisions),
                done: c.done,
                total: c.total,
                blocked: c.blocked,
                failed: c.failed,
                blocked_tasks,
            }
        })
        .collect();
    let (former, repos) = match p.record {
        Some(r) => (
            r.repos
                .iter()
                .flat_map(|x| x.origins.iter().skip(1).map(|o| clean(o)))
                .collect(),
            r.repos.iter().map(|x| clean(x.current())).collect(),
        ),
        None => (
            p.known.also().iter().map(|o| clean(o)).collect(),
            vec![clean(&p.known.origin)],
        ),
    };
    let readers = match p.shared {
        None => "only you".to_string(),
        Some(s) => match &s.restricted {
            Some(c) => format!(
                "the people of cluster {} in {}",
                clean(c),
                clean(&s.workspace)
            ),
            None => format!("everyone in {}", clean(&s.workspace)),
        },
    };
    let mut notes: Vec<String> = seen.notes.iter().map(|n| clean(n)).collect();
    if let Some(s) = p.shared {
        notes.extend(
            s.view
                .refused
                .iter()
                .map(|r| format!("refused, not shown: {}", clean(r))),
        );
    }
    Page {
        id: row.id,
        alias: row.alias,
        origin: row.origin,
        local: row.local,
        name: row.name,
        former_origins: former,
        repos,
        cluster: row.cluster,
        workspace: row.workspace,
        follow: row.follow,
        readers,
        activity: Activity {
            days,
            bars: strip.bars(),
            last_active: strip.last_active.map(|t| t.to_string()),
            reported,
            sessions,
        },
        lists,
        decisions,
        suggestions: suggestions(seen, Some(named)),
        notes,
    }
}

/// The sibling repositories suggested to join a project (D15), one line
/// each: every project's for the overview, naming each, or one's for its
/// page.
fn suggestions(seen: &Seen, of: Option<&Known>) -> Vec<String> {
    match of {
        None => seen
            .suggested
            .iter()
            .map(|s| clean(&s.line(false)))
            .collect(),
        Some(k) => super::suggestions::of(&seen.suggested, k)
            .iter()
            .map(|s| clean(&s.line(true)))
            .collect(),
    }
}

/// The open decisions on `lists`.
fn open_decisions(lists: &[ListRecord]) -> Vec<&Decision> {
    lists
        .iter()
        .flat_map(|r| {
            r.decisions.iter().filter(|d| {
                d.state == DecisionState::Open
                    && d.project == r.list.project
                    && d.list == r.list.key
            })
        })
        .collect()
}

fn project_of(t: &Task) -> Option<&str> {
    t.metadata
        .gruntas
        .project
        .as_ref()
        .map(|f| f.value.as_str())
}

/// A live session's state as the views count it: working (●) or waiting
/// for an answer (○); none for one that is over.
fn state_word(s: TaskState) -> Option<&'static str> {
    match s {
        TaskState::Working | TaskState::Submitted => Some("working"),
        TaskState::InputRequired | TaskState::AuthRequired => Some("waiting"),
        _ => None,
    }
}

/// A workspace's name as an alias's qualifier: `Acme Co` reads `acme-co`.
fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() { "workspace".into() } else { s }
}

/// Whether `id` reads as a UUID: 36 characters, hex digits and dashes.
fn uuid_shaped(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn short(device: &str) -> String {
    device.chars().take(8).collect()
}

// ------------------------------------------------------------ the lines

fn ago(at: &str, now: jiff::Timestamp) -> String {
    at.parse::<jiff::Timestamp>()
        .map(|t| ledger::ago(t, now))
        .unwrap_or_default()
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `s` dimmed, on a terminal that shows colour.
fn dim(s: &str, colour: bool) -> String {
    if colour && !s.is_empty() {
        format!("\x1b[2m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

/// The overview as a person reads it, as of `now`: one row per project,
/// its columns aligned, the origin dimmed when `colour`.
pub fn overview_lines(o: &Overview, now: jiff::Timestamp, colour: bool) -> Vec<String> {
    if o.projects.is_empty() {
        let mut lines = vec![
            "No projects yet: work in a git repository with gruntas, and it shows here."
                .to_string(),
        ];
        lines.extend(o.notes.iter().cloned());
        return lines;
    }
    let cells: Vec<[String; 7]> = o
        .projects
        .iter()
        .map(|r| {
            let origin = if r.local {
                LOCAL_LINE.to_string()
            } else {
                r.origin.clone()
            };
            let mark = match (&r.workspace, r.follow.as_deref()) {
                (Some(ws), Some("muted")) => format!("{ws} · muted"),
                (Some(ws), _) => ws.clone(),
                (None, _) => String::new(),
            };
            let mark = [r.cluster.clone().unwrap_or_default(), mark]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let agents = match (r.working, r.waiting) {
                (0, 0) => String::new(),
                (w, 0) => format!("● {w}"),
                (0, q) => format!("○ {q}"),
                (w, q) => format!("● {w}  ○ {q}"),
            };
            let lists = match r.lists {
                Tally { lists: 0, .. } => String::new(),
                t if t.blocked > 0 => {
                    format!("lists {}/{} · {} blocked", t.done, t.total, t.blocked)
                }
                t => format!("lists {}/{}", t.done, t.total),
            };
            let decisions = if r.decisions == 0 {
                String::new()
            } else {
                plural(r.decisions, "decision", "decisions")
            };
            let active = r
                .last_active
                .as_deref()
                .map(|a| ago(a, now))
                .unwrap_or_default();
            [
                r.alias.clone(),
                origin,
                mark,
                agents,
                lists,
                decisions,
                active,
            ]
        })
        .collect();
    let widths: Vec<usize> = (0..7)
        .map(|i| {
            cells
                .iter()
                .map(|c| c[i].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut lines: Vec<String> = cells
        .iter()
        .map(|c| {
            let mut line = String::new();
            for (i, cell) in c.iter().enumerate().filter(|(i, _)| widths[*i] > 0) {
                if !line.is_empty() {
                    line.push_str("   ");
                }
                let pad = " ".repeat(widths[i] - cell.chars().count());
                line.push_str(&if i == 1 {
                    dim(cell, colour)
                } else {
                    cell.clone()
                });
                line.push_str(&pad);
            }
            line.trim_end().to_string()
        })
        .collect();
    lines.extend(o.suggestions.iter().cloned());
    lines.extend(o.notes.iter().cloned());
    lines
}

/// A section's first line: its heading, padded, then `rest`.
fn head(heading: &str, rest: &str) -> String {
    format!("{heading:<11}{rest}").trim_end().to_string()
}

const INDENT: &str = "           ";

/// One list's line on the page: `name` (its key, or its origin in a
/// merged row) padded to `width`, its counts, its state once finished, its
/// failed and its blocked tasks named.
fn list_text(l: &ListView, name: &str, width: usize) -> String {
    let mut text = format!(
        "{name}{}   {}/{}",
        " ".repeat(width.saturating_sub(name.chars().count())),
        l.done,
        l.total
    );
    if l.state.is_finished() {
        text.push_str(&format!(
            " · {}",
            serde_json::to_value(l.state)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default()
        ));
    }
    if l.failed > 0 {
        text.push_str(&format!(" · {} failed", l.failed));
    }
    if l.blocked > 0 {
        let named: Vec<String> = l
            .blocked_tasks
            .iter()
            .map(|b| {
                b.why
                    .as_ref()
                    .map_or_else(|| b.id.clone(), |w| format!("{} ({w})", b.id))
            })
            .collect();
        text.push_str(&format!(" · {} blocked: {}", l.blocked, named.join("; ")));
    }
    text
}

/// The page as a person reads it, as of `now`.
pub fn page_lines(p: &Page, now: jiff::Timestamp, colour: bool) -> Vec<String> {
    let origin = if p.local {
        LOCAL_LINE.to_string()
    } else {
        p.origin.clone()
    };
    let mut lines = vec![format!(
        "{}  {}  {}",
        p.alias,
        dim(&origin, colour),
        p.readers
    )];
    if !p.name.is_empty() && p.name != p.alias {
        lines.push(head("Name", &p.name));
    }
    if !p.former_origins.is_empty() {
        lines.push(head("Was", &p.former_origins.join(" · ")));
    }
    if p.repos.len() > 1 {
        lines.push(head("Repos", &p.repos.join(" · ")));
    }
    if let Some(c) = &p.cluster {
        lines.push(head("Cluster", c));
    }
    if let Some(f) = p.follow.as_deref().filter(|f| *f == "muted") {
        lines.push(head(
            "Here",
            &format!("{f}: gruntas project follow {}", p.alias),
        ));
    }
    let a = &p.activity;
    let last = a.last_active.as_deref().map_or_else(
        || "no activity recorded".to_string(),
        |at| format!("last active {}", ago(at, now)),
    );
    lines.push(head(
        "Activity",
        &format!("{}  last 7 days · {last}", a.bars),
    ));
    if !a.reported.is_empty() {
        let each: Vec<String> = a
            .reported
            .iter()
            .map(|r| format!("{} {}", r.machine, ago(&r.reported_at, now)))
            .collect();
        lines.push(format!("{INDENT}as last reported: {}", each.join(" · ")));
    }
    let who = |s: &Session| {
        s.who
            .as_ref()
            .map_or_else(|| s.machine.clone(), |w| format!("{w} · {}", s.machine))
    };
    let width = a
        .sessions
        .iter()
        .map(|s| who(s).chars().count())
        .max()
        .unwrap_or(0);
    for s in &a.sessions {
        let dot = match s.state.as_str() {
            "working" => "● working",
            "waiting" => "○ waiting",
            _ => "◌ unknown",
        };
        let package = s
            .package
            .as_deref()
            .map(|p| format!("[{p}] "))
            .unwrap_or_default();
        let stale = s
            .as_last_reported
            .as_deref()
            .map(|at| format!(" · as last reported {}", ago(at, now)))
            .unwrap_or_default();
        let name = who(s);
        let pad = " ".repeat(width - name.chars().count());
        lines.push(
            format!("  {name}{pad}   {dot}   {package}{}{stale}", s.summary)
                .trim_end()
                .to_string(),
        );
    }
    if a.sessions.is_empty() {
        lines.push("  no agents working on it now".into());
    }
    let key_width = p
        .lists
        .iter()
        .map(|l| l.key.chars().count())
        .max()
        .unwrap_or(0);
    // The same key in two or more of its repositories is one row, with a
    // line per repository (D14, R-PRJ-12).
    let mut rows: Vec<Vec<&ListView>> = Vec::new();
    for l in &p.lists {
        match rows
            .iter_mut()
            .find(|r| r[0].key == l.key && r[0].state.is_finished() == l.state.is_finished())
        {
            Some(r) => r.push(l),
            None => rows.push(vec![l]),
        }
    }
    let mut i = 0;
    for row in rows {
        let l = row[0];
        if row.len() > 1 {
            let (done, total) = row
                .iter()
                .fold((0, 0), |(d, t), x| (d + x.done, t + x.total));
            let text = format!(
                "{}{}   {done}/{total} · in {} repos",
                l.key,
                " ".repeat(key_width - l.key.chars().count()),
                row.len()
            );
            lines.push(if i == 0 {
                head("Lists", &text)
            } else {
                format!("{INDENT}{text}")
            });
            i += 1;
            for x in row {
                lines.push(format!("{INDENT}  {}", list_text(x, &clean(&x.origin), 0)));
            }
            continue;
        }
        let text = list_text(l, &l.key, key_width);
        lines.push(if i == 0 {
            head("Lists", &text)
        } else {
            format!("{INDENT}{text}")
        });
        i += 1;
    }
    if p.lists.is_empty() {
        lines.push(head("Lists", "none"));
    }
    match p.decisions.len() {
        0 => lines.push(head("Decisions", "none open")),
        n => {
            for (i, d) in p.decisions.iter().enumerate() {
                // The command only for an id gruntas minted (a UUID): one
                // another reader wrote is never handed to a shell.
                let answer = if uuid_shaped(&d.id) {
                    format!(". Answer it with gruntas decide {} <option>", d.id)
                } else {
                    String::new()
                };
                let text = format!("\"{}\" on {}{answer}", d.question, d.list);
                lines.push(if i == 0 {
                    head("Decisions", &format!("{n} open: {text}"))
                } else {
                    format!("{INDENT}{text}")
                });
            }
        }
    }
    for (i, s) in p.suggestions.iter().enumerate() {
        lines.push(if i == 0 {
            head("Suggested", s)
        } else {
            format!("{INDENT}{s}")
        });
    }
    lines.extend(p.notes.iter().cloned());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::lists::{Holder, List, ListTask};
    use gruntas_client::status::{Field, Message, TaskMetadata, TaskStatus};

    const NOW: &str = "2026-12-12T12:00:00Z";
    const ORIGIN: &str = "github.com/trip1/gruntas";

    fn task(id: &str, state: TaskState, project: &str, summary: &str) -> Task {
        let mut t = Task {
            id: id.into(),
            status: TaskStatus {
                state,
                message: Some(Message::text("m", summary)),
                timestamp: NOW.into(),
            },
            history: Vec::new(),
            metadata: TaskMetadata::default(),
        };
        t.metadata.gruntas.project = Some(Field::harness(project.into()));
        t
    }

    fn list(project: &str, key: &str, states: &[(&str, ListTaskState, &[&str])]) -> List {
        let tasks = states
            .iter()
            .map(|(id, s, deps)| ListTask {
                id: (*id).into(),
                title: format!("task {id}"),
                reference: None,
                depends_on: deps.iter().map(|d| (*d).to_string()).collect(),
                state: *s,
                estimate_minutes: None,
                started_at: None,
                finished_at: None,
                pr: None,
                note: None,
                evidence: Vec::new(),
                decision: None,
            })
            .collect();
        List {
            project: project.into(),
            key: key.into(),
            title: key.into(),
            reference: None,
            state: ListState::Working,
            holder: Holder {
                session: "s".into(),
                started_by: None,
                since: NOW.into(),
                health: None,
                last_activity: None,
            },
            pr: None,
            tasks,
            created_at: NOW.into(),
            updated_at: NOW.into(),
            finished_at: None,
        }
    }

    fn seen() -> Seen {
        let gruntas = Known::implicit(ORIGIN, "gruntas".into());
        let scratch = Known::implicit("local:abc", "scratch".into());
        let now: jiff::Timestamp = NOW.parse().unwrap();
        let line = |machine: &str, t: Task, fresh: bool| Line {
            who: None,
            machine: machine.into(),
            device: format!("{machine}-dev"),
            task: t,
            reported_at: now - jiff::SignedDuration::from_mins(5),
            fresh,
        };
        let decision: Decision = serde_json::from_value(serde_json::json!({"id": "d-1", "key": "order", "project": ORIGIN, "list": "release-train", "question": "Merge order?", "options": [{"id": "a", "label": "A"}, {"id": "b", "label": "B"}], "state": "open", "openedBy": "s", "openedAt": NOW})).unwrap_or_else(|e| panic!("{e}"));
        let train = list(
            ORIGIN,
            "release-train",
            &[
                ("PJ01", ListTaskState::Done, &[]),
                ("PJ02", ListTaskState::Working, &[]),
                ("PJ04", ListTaskState::Blocked, &["PJ02"]),
            ],
        );
        Seen {
            projects: vec![gruntas, scratch],
            lines: vec![
                line(
                    "desk",
                    task("a", TaskState::Working, ORIGIN, "shaping"),
                    true,
                ),
                line(
                    "laptop",
                    task("b", TaskState::InputRequired, ORIGIN, "fix the test"),
                    false,
                ),
                line(
                    "laptop",
                    task("c", TaskState::Completed, ORIGIN, "done"),
                    false,
                ),
            ],
            lists: vec![ListRecord {
                list: train,
                decisions: vec![decision],
                rulings: Vec::new(),
            }],
            now: Some(now),
            today: "2026-12-12".into(),
            ..Seen::default()
        }
    }

    #[test]
    fn the_overview_counts_every_machines_sessions_and_the_lists() {
        let s = seen();
        let o = overview(&s);
        let g = &o.projects[0];
        assert_eq!(
            (g.alias.as_str(), g.working, g.waiting, g.lists, g.decisions),
            (
                "gruntas",
                1,
                1,
                Tally {
                    lists: 1,
                    done: 1,
                    total: 3,
                    blocked: 1
                },
                1
            )
        );
        let lines = overview_lines(&o, s.now.unwrap(), false);
        assert_eq!(
            lines,
            [
                "gruntas   github.com/trip1/gruntas    ● 1  ○ 1   lists 1/3 · 1 blocked   1 decision",
                "scratch   local · this machine only"
            ]
        );
    }

    #[test]
    fn the_page_names_blocked_tasks_open_decisions_and_a_machine_as_last_reported() {
        let s = seen();
        let p = page(&s, &s.projects[0]);
        let lines = page_lines(&p, s.now.unwrap(), false);
        assert_eq!(lines[0], "gruntas  github.com/trip1/gruntas  only you");
        assert!(
            lines.contains(
                &"  laptop   ○ waiting   fix the test · as last reported 5m ago".to_string()
            ),
            "{lines:#?}"
        );
        assert!(
            lines.contains(&"  desk     ● working   shaping".to_string()),
            "{lines:#?}"
        );
        assert!(
            lines.contains(
                &"Lists      release-train   1/3 · 1 blocked: PJ04 (waiting on PJ02)".to_string()
            ),
            "{lines:#?}"
        );
        // `d-1` is no id gruntas minted: no command is offered with it.
        assert!(
            lines.contains(&"Decisions  1 open: \"Merge order?\" on release-train".to_string()),
            "{lines:#?}"
        );
    }

    /// Two repositories' days add up; a rename's two origins are one
    /// repository's, so its day counts once.
    #[test]
    fn a_projects_repositories_add_up_and_a_renames_origins_count_once() {
        use gruntas_client::store::ledger::Activity;
        use gruntas_client::store::project::{Repo, Scope};
        let mut s = seen();
        let (a, old, b) = (
            ORIGIN,
            "github.com/trip1/old-name",
            "github.com/trip1/gruntas-cloud",
        );
        let rec: ProjectRecord = ProjectRecord {
            id: "x".into(),
            name: "gruntas".into(),
            alias: "gruntas".into(),
            cluster: None,
            scope: Scope::personal(),
            repos: vec![
                Repo {
                    origins: vec![a.into(), old.into()],
                    path: None,
                    extra: Default::default(),
                },
                Repo {
                    origins: vec![b.into()],
                    path: None,
                    extra: Default::default(),
                },
            ],
            extra: Default::default(),
        };
        s.projects[0] = Known::of_record(&rec, a);
        s.records = vec![rec];
        let key = |n: u8| LedgerProject::Project(gruntas_client::store::id_key::ProjectId([n; 32]));
        s.ledger_ids = [
            (a.to_string(), key(1)),
            (old.to_string(), key(2)),
            (b.to_string(), key(3)),
        ]
        .into_iter()
        .collect();
        let day = |k: u8, at: &str, turns: u32| LedgerRecord {
            device: "desk".into(),
            project: key(k),
            day: "2026-12-12".into(),
            written_at: at.into(),
            activity: Activity {
                sessions: 1,
                turns,
                active_minutes: turns,
            },
            cost: Vec::new(),
        };
        s.ledger = vec![
            day(1, "2026-12-12T10:00:00Z", 5),
            day(2, "2026-12-12T09:00:00Z", 5),
            day(3, "2026-12-12T11:00:00Z", 3),
        ];
        let p = page(&s, &s.projects[0]);
        assert_eq!(
            p.activity.days[6].turns, 8,
            "5 in gruntas (its old name's record the same turns), 3 in gruntas-cloud"
        );
        assert_eq!(p.activity.reported.len(), 1, "one machine");
        assert_eq!(p.repos, [a, b]);
        assert_eq!(p.former_origins, [old]);
    }

    /// A teammate's line in a shared project that is past the lapse reads
    /// as last reported, never working.
    #[test]
    fn a_shared_projects_stale_line_is_never_working() {
        use crate::sync::project_share::StatusLine;
        use gruntas_client::store::project::{Repo, Scope};
        use gruntas_client::store::session::SessionRecord;
        let mut s = seen();
        let rec = ProjectRecord {
            id: "x".into(),
            name: "web".into(),
            alias: "web".into(),
            cluster: None,
            scope: Scope::workspace("ws"),
            repos: vec![Repo {
                origins: vec!["github.com/acme/web".into()],
                path: None,
                extra: Default::default(),
            }],
            extra: Default::default(),
        };
        let line = |id: &str, at: &str| StatusLine {
            who: "Dana".into(),
            machine: "rig".into(),
            record: SessionRecord {
                device: "rig-dev".into(),
                published_at: at.into(),
                task: task(id, TaskState::Working, "github.com/acme/web", "building"),
            },
        };
        // Its activity: desk's from desk's own ledger, never again from the
        // project's copy; Dana's rig's from the project's.
        use crate::sync::project_share::Day;
        use gruntas_client::store::ledger::{Activity, ActivityPart};
        let web = LedgerProject::Project(gruntas_client::store::id_key::ProjectId([9; 32]));
        let shared_id = LedgerProject::Project(gruntas_client::store::id_key::ProjectId([8; 32]));
        s.ledger_ids.insert("github.com/acme/web".into(), web);
        s.ledger = vec![LedgerRecord {
            device: "desk".into(),
            project: web,
            day: "2026-12-12".into(),
            written_at: "2026-12-12T11:00:00Z".into(),
            activity: Activity {
                sessions: 1,
                turns: 4,
                active_minutes: 4,
            },
            cost: Vec::new(),
        }];
        let part = |device: &str, turns: u32| Day {
            who: "x".into(),
            machine: device.into(),
            part: ActivityPart {
                device: device.into(),
                project: shared_id,
                day: "2026-12-12".into(),
                written_at: "2026-12-12T11:30:00Z".into(),
                activity: Activity {
                    sessions: 1,
                    turns,
                    active_minutes: turns,
                },
            },
        };
        let view = View {
            record: Some(rec),
            status: vec![
                line("old", "2026-12-12T11:00:00Z"),
                line("new", "2026-12-12T11:59:50Z"),
            ],
            activity: vec![part("desk", 4), part("rig-dev", 2)],
            ..View::default()
        };
        s.shared = vec![Shared {
            id: "ab".into(),
            workspace: "Acme\u{1b}]52;c;x\u{7}".into(),
            restricted: None,
            followed: false,
            view,
        }];
        let o = overview(&s);
        let web = o.projects.last().unwrap();
        assert_eq!(
            (web.alias.as_str(), web.working, web.follow.as_deref()),
            ("web", 1, Some("muted")),
            "the fresh one only; muted sorts last"
        );
        assert!(
            !web.workspace.as_deref().unwrap().contains('\u{1b}'),
            "a registry's name is cleaned"
        );
        let p = page(&s, &Known::implicit("github.com/acme/web", "web".into()));
        let states: Vec<(&str, &str)> = p
            .activity
            .sessions
            .iter()
            .map(|x| (x.session.as_str(), x.state.as_str()))
            .collect();
        assert_eq!(states, [("new", "working"), ("old", "unknown")]);
        assert_eq!(p.activity.days[6].turns, 6, "desk's 4 once, rig's 2");
        // A day desk's own ledger lacks counts from the project's copy.
        let mut yesterday = part("desk", 7);
        yesterday.part.day = "2026-12-11".into();
        s.shared[0].view.activity.push(yesterday);
        let p = page(&s, &Known::implicit("github.com/acme/web", "web".into()));
        assert_eq!((p.activity.days[5].turns, p.activity.days[6].turns), (7, 6));
    }
}
