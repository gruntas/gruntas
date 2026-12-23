//! Shadow mode (the assistant's spec, D7, R-AST-6): for every open decision
//! a run stores a recommendation in the notebook, an option and why, with
//! evidence (`recommend`, behind the `assistant_recommend` tool), and the
//! designated daemon, seeing a decision closed, records whether the
//! person's option answer matched it and keeps the answered decision for
//! rule learning (`observe`). Nothing here answers a decision.
//!
//! The match score (`score`) covers the last 30 days of option answers the
//! person gave: free-text answers, answers by an agent or under a rule, and
//! withdrawn decisions don't count. Matches, the decisions seen answered
//! and the answered decisions older than that are dropped when the notebook
//! is next written.
//!
//! `Shadow` is the daemon's side of the tool, writing through
//! `Keeper::update_notebook`, which re-reads and reapplies on a conflict:
//! every change here is a function of the notebook it is given, so applied
//! twice it lands once.

use super::{OpenDecision, Tools};
use crate::engine::BoxFuture;
use crate::sync::records::{Keeper, Problem, Reader};
use gruntas_client::assistant::{
    self, Answered, Closed, MAX_WHY, Match, Notebook, RecordStore, StoredRecommendation, label_set,
};
use gruntas_client::e2e::SigningKey;
use gruntas_client::lists::{self, Choice, Decision, DecisionState};
use gruntas_client::protocol::OriginKind;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Mutex;

/// How far back the match score looks (D7), and how long matches, the
/// decisions seen answered and the answered decisions are kept.
pub const SCORE_WINDOW: SignedDuration = SignedDuration::from_hours(30 * 24);

/// The recommendations a notebook holds, one per open decision: a new one
/// past this is refused, so the notebook stays sealable (D3's 256 KB).
pub const MAX_RECOMMENDATIONS: usize = 100;
/// The matches, the decisions seen answered and the answered decisions a
/// notebook keeps, newest kept.
pub const MAX_MATCHES: usize = 500;
pub const MAX_ANSWERED: usize = 200;

/// What a run gives `assistant_recommend`: the decision by its id, one of
/// its option ids, why in a sentence, and evidence artifact ids.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recommend {
    decision: String,
    option: String,
    why: String,
    #[serde(default)]
    evidence: Vec<String>,
}

/// The recommendation `arguments` asks for, on one of `open`, as the
/// notebook keeps it: refused naming why when the decision is not open,
/// the option not one of its ids, the why empty or over `MAX_WHY`, or the
/// evidence not artifact ids.
pub fn recommendation(
    open: &[OpenDecision],
    arguments: &Value,
) -> Result<StoredRecommendation, String> {
    let r: Recommend = serde_json::from_value(arguments.clone()).map_err(|e| {
        format!("assistant_recommend takes decision, option, why and evidence: {e}")
    })?;
    let d = open
        .iter()
        .find(|d| d.decision.id == r.decision && d.decision.state == DecisionState::Open)
        .ok_or_else(|| format!("no open decision {:?}", lists::clean(&r.decision)))?;
    if !d.decision.options.iter().any(|o| o.id == r.option) {
        return Err(format!(
            "the decision has no option {:?}",
            lists::clean(&r.option)
        ));
    }
    let why =
        lists::capped("a recommendation's why", &r.why, MAX_WHY).map_err(|e| e.to_string())?;
    if why.is_empty() {
        return Err("a recommendation says why".into());
    }
    let evidence = lists::evidence(&r.evidence).map_err(|e| e.to_string())?;
    Ok(StoredRecommendation {
        machine: d.machine.clone(),
        decision: d.decision.id.clone(),
        option: r.option,
        why,
        evidence,
    })
}

/// `rec` stored in `notebook`, replacing the decision's earlier one.
/// Refused for a decision the daemon has already seen the person answer
/// (the run's decisions are as they were when it started), and past
/// `MAX_RECOMMENDATIONS`.
pub fn store(notebook: &mut Notebook, rec: StoredRecommendation) -> Result<(), String> {
    if seen_answered(notebook, &rec.decision) {
        return Err(format!("decision {:?} is already answered", rec.decision));
    }
    notebook
        .recommendations
        .retain(|r| !(r.machine == rec.machine && r.decision == rec.decision));
    if notebook.recommendations.len() >= MAX_RECOMMENDATIONS {
        return Err(format!(
            "the notebook holds {MAX_RECOMMENDATIONS} recommendations, the most it takes"
        ));
    }
    notebook.recommendations.push(rec);
    Ok(())
}

/// Whether the daemon has seen the person answer `decision`: in `closed`,
/// or in the match history or the answered decisions a notebook may keep
/// without it (one a build before `closed` wrote, or past its cap).
fn seen_answered(notebook: &Notebook, decision: &str) -> bool {
    notebook.closed.iter().any(|c| c.decision == decision)
        || notebook.matches.iter().any(|m| m.decision == decision)
        || notebook.answered.iter().any(|a| a.decision == decision)
}

/// Whether an answer at `at` is older than every one `closed` keeps when
/// it is full: one that would only push out a newer one, so taking it
/// would change the notebook each time it is seen.
fn older_than_kept(notebook: &Notebook, at: &str) -> bool {
    notebook.closed.len() >= MAX_MATCHES
        && notebook
            .closed
            .first()
            .is_some_and(|c| at.parse::<Timestamp>().ok() < c.at.parse().ok())
}

/// The person's own option answer to `d`, if it has one: an option chosen
/// by the person, not by an agent and not by the assistant under a rule
/// (nor under any role a later build gives).
fn persons_option(d: &Decision) -> Option<(&str, &str)> {
    let a = d.answer.as_ref()?;
    let person = a.by.kind == OriginKind::Person && a.by.role.is_none();
    match &a.choice {
        Choice::Option(o) if person => Some((o.as_str(), a.at.as_str())),
        _ => None,
    }
}

/// `d`, owned by `machine`, as the daemon last saw it, taken into
/// `notebook`. Once it is closed its recommendation is dropped (D3); an
/// option answer of the person's records whether it matched the
/// recommendation, and, when the decision has a kind and distinct labels,
/// the answered decision rules are learned from (D8). A withdrawn decision
/// counts for nothing, and takes back any match it had. Seeing the same
/// decision again changes nothing. An answer's time is the owning
/// machine's clock: one after `now` is kept as `now`.
pub fn observe(notebook: &mut Notebook, machine: &str, d: &Decision, now: Timestamp) {
    match d.state {
        DecisionState::Open => return,
        DecisionState::Withdrawn => {
            notebook.matches.retain(|m| m.decision != d.id);
            notebook.answered.retain(|a| a.decision != d.id);
        }
        DecisionState::Answered | DecisionState::Applied => {
            if let Some((chosen, at)) = persons_option(d)
                && !seen_answered(notebook, &d.id)
                && !older_than_kept(notebook, at)
            {
                let at = match at.parse::<Timestamp>() {
                    Ok(t) if t > now => now.to_string(),
                    _ => at.to_string(),
                };
                let at = at.as_str();
                notebook.closed.push(Closed {
                    decision: d.id.clone(),
                    at: at.into(),
                });
                let rec = notebook
                    .recommendations
                    .iter()
                    .find(|r| r.machine == machine && r.decision == d.id);
                if let Some(rec) = rec {
                    let matched = rec.option == chosen;
                    notebook.matches.push(Match {
                        decision: d.id.clone(),
                        at: at.into(),
                        matched,
                    });
                }
                let label = d
                    .options
                    .iter()
                    .find(|o| o.id == chosen)
                    .map(|o| o.label.clone());
                if let (Some(kind), Some(labels), Some(chosen)) =
                    (&d.kind, label_set(&d.options), label)
                {
                    notebook.answered.push(Answered {
                        decision: d.id.clone(),
                        project: d.project.clone(),
                        kind: kind.clone(),
                        list: Some(d.list.clone()),
                        labels,
                        chosen,
                        at: at.into(),
                    });
                }
            }
        }
    }
    notebook
        .recommendations
        .retain(|r| !(r.machine == machine && r.decision == d.id));
}

/// Matches and answered decisions from before `SCORE_WINDOW` dropped, and
/// any whose time does not read; past `MAX_MATCHES` and `MAX_ANSWERED`,
/// the oldest.
pub fn prune(notebook: &mut Notebook, now: Timestamp) {
    let recent = |at: &str| within(at, now);
    notebook.matches.retain(|m| recent(&m.at));
    notebook.closed.retain(|c| recent(&c.at));
    notebook.answered.retain(|a| recent(&a.at));
    let over = notebook.matches.len().saturating_sub(MAX_MATCHES);
    notebook.matches.drain(..over);
    let over = notebook.closed.len().saturating_sub(MAX_MATCHES);
    notebook.closed.drain(..over);
    let over = notebook.answered.len().saturating_sub(MAX_ANSWERED);
    notebook.answered.drain(..over);
}

/// Whether `at` is within `SCORE_WINDOW` before `now`, or after it (a
/// clock ahead; `observe` keeps no time past its own `now`).
fn within(at: &str, now: Timestamp) -> bool {
    at.parse::<Timestamp>()
        .is_ok_and(|t| now.duration_since(t) <= SCORE_WINDOW)
}

/// The match score (D7): of the person's option answers in the last 30
/// days to a decision the assistant had recommended on, how many it
/// matched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Score {
    pub matched: u32,
    pub answered: u32,
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.answered {
            0 => write!(
                f,
                "Gruntas has no answers of yours to compare with in the last 30 days."
            ),
            n => write!(
                f,
                "Gruntas recommended what you chose {} of {n} times in the last 30 days.",
                self.matched
            ),
        }
    }
}

/// `notebook`'s match score at `now`.
pub fn score(notebook: &Notebook, now: Timestamp) -> Score {
    notebook
        .matches
        .iter()
        .filter(|m| within(&m.at, now))
        .fold(Score::default(), |s, m| Score {
            matched: s.matched + u32::from(m.matched),
            answered: s.answered + 1,
        })
}

/// Who the designated daemon writes the notebook as: its keeper, the
/// registry, the person and its signing key.
pub struct Writer<'a> {
    pub keeper: &'a mut Keeper,
    pub store: &'a (dyn RecordStore + Sync),
    pub reader: Reader<'a>,
    pub signing: &'a SigningKey,
}

impl Writer<'_> {
    /// The notebook changed by `change` and written, with old matches and
    /// answered decisions pruned at `now`.
    pub fn update(
        &mut self,
        now: Timestamp,
        mut change: impl FnMut(&mut Notebook),
    ) -> Result<u64, Problem> {
        self.keeper
            .update_notebook(self.store, &self.reader, self.signing, |n| {
                change(n);
                prune(n, now);
            })
    }

    /// The decisions the daemon saw, each with the machine that owns it,
    /// taken into the notebook (`observe`); written only when that changes
    /// it. `Ok(None)` when nothing changed.
    pub fn observe(
        &mut self,
        now: Timestamp,
        seen: &[OpenDecision],
    ) -> Result<Option<u64>, Problem> {
        let apply = |n: &mut Notebook| {
            for d in seen {
                observe(n, &d.machine, &d.decision, now);
            }
        };
        let held = self
            .keeper
            .notebook()
            .map(|o| o.record.clone())
            .unwrap_or_default();
        let mut next = held.clone();
        apply(&mut next);
        prune(&mut next, now);
        if next == held {
            return Ok(None);
        }
        self.update(now, apply).map(Some)
    }
}

/// The daemon's side of the shadow-mode tool for one run: a recommendation
/// on one of the run's open decisions, stored in the notebook. Every other
/// tool is refused here.
pub struct Shadow<'a> {
    open: &'a [OpenDecision],
    writer: Mutex<Writer<'a>>,
    clock: fn() -> Timestamp,
}

impl<'a> Shadow<'a> {
    /// For a run handed `open`, writing through `writer`.
    pub fn new(open: &'a [OpenDecision], writer: Writer<'a>) -> Shadow<'a> {
        Shadow {
            open,
            writer: Mutex::new(writer),
            clock: Timestamp::now,
        }
    }

    /// With another clock than the system's: for tests.
    pub fn clocked(
        open: &'a [OpenDecision],
        writer: Writer<'a>,
        clock: fn() -> Timestamp,
    ) -> Shadow<'a> {
        Shadow {
            open,
            writer: Mutex::new(writer),
            clock,
        }
    }

    /// The `assistant_recommend` call, answered.
    pub fn recommend(&self, arguments: &Value) -> Result<Value, String> {
        let rec = recommendation(self.open, arguments)?;
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        // Refused before anything is written; judged again on what the
        // write re-reads.
        store(
            &mut w
                .keeper
                .notebook()
                .map(|o| o.record.clone())
                .unwrap_or_default(),
            rec.clone(),
        )?;
        let mut refused = Ok(());
        w.update((self.clock)(), |n| refused = store(n, rec.clone()))
            .map_err(|p| format!("the recommendation was not stored: {}", p.code()))?;
        refused?;
        Ok(json!({"stored": {"decision": rec.decision, "option": rec.option}}))
    }
}

impl Tools for Shadow<'_> {
    fn call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                assistant::tool::RECOMMEND => self.recommend(arguments),
                other => Err(format!("{other} is not served here")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::lists::{Answer, Answerer, DecisionOption};

    fn answered(id: &str, at: &str) -> Decision {
        Decision {
            id: id.into(),
            key: id.into(),
            project: "github.com/acme/app".into(),
            list: "billing".into(),
            task: None,
            kind: None,
            question: "Which one?".into(),
            context: None,
            options: vec![
                DecisionOption {
                    id: "a".into(),
                    label: "Now".into(),
                },
                DecisionOption {
                    id: "b".into(),
                    label: "Later".into(),
                },
            ],
            recommendation: None,
            reversible: true,
            evidence: Vec::new(),
            blocks: Vec::new(),
            opened_by: "s".into(),
            opened_at: at.into(),
            state: DecisionState::Answered,
            answer: Some(Answer {
                choice: Choice::Option("a".into()),
                by: Answerer {
                    user: "p".into(),
                    device: "00".into(),
                    kind: OriginKind::Person,
                    session: None,
                    via: None,
                    role: None,
                },
                at: at.into(),
                replaced: None,
            }),
            permission: None,
            group: None,
            resolved_at: None,
            asked_again: None,
        }
    }

    #[test]
    fn a_decision_seen_answered_is_taken_once_past_the_cap_and_from_an_older_notebook() {
        let now: Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        // Full: an answer older than every one kept changes nothing.
        let mut n = Notebook {
            closed: (0..MAX_MATCHES)
                .map(|i| Closed {
                    decision: format!("c-{i}"),
                    at: "2026-11-28T12:00:00Z".into(),
                })
                .collect(),
            ..Notebook::default()
        };
        let before = n.clone();
        observe(&mut n, "m", &answered("old", "2026-11-27T12:00:00Z"), now);
        prune(&mut n, now);
        assert_eq!(n, before);
        // A notebook with a match but no `closed` (an older build's) neither
        // scores it again nor takes a recommendation for it.
        let mut n = Notebook {
            matches: vec![Match {
                decision: "d".into(),
                at: "2026-11-28T12:00:00Z".into(),
                matched: true,
            }],
            ..Notebook::default()
        };
        let rec = StoredRecommendation {
            machine: "m".into(),
            decision: "d".into(),
            option: "a".into(),
            why: "x".into(),
            evidence: Vec::new(),
        };
        assert!(store(&mut n, rec).is_err());
        n.recommendations.push(StoredRecommendation {
            machine: "m".into(),
            decision: "d".into(),
            option: "a".into(),
            why: "x".into(),
            evidence: Vec::new(),
        });
        observe(&mut n, "m", &answered("d", "2026-11-28T12:00:00Z"), now);
        assert_eq!((n.matches.len(), n.recommendations.len()), (1, 0));
    }
}
