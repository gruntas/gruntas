//! Rules on the designated daemon (the assistant's spec, D8, D9, D14,
//! R-AST-7, R-AST-8): the daemon's side of `assistant_propose_rule` and
//! `assistant_answer`.
//!
//! **Proposing** (`proposal`): a run names the project, kind, option labels
//! and answer it saw the person give twice, and a one-sentence statement.
//! The daemon takes the fields only from two answers of the person's it
//! recorded itself (`Notebook::answered`, kept by shadow mode) that agree
//! on all four, and refuses a proposal no two such answers carry. The
//! statement, the run's one contribution, is cleaned of control and
//! bidirectional characters and held to `MAX_STATEMENT`. A proposal is
//! never a rule: only the person accepts one, with `gruntas rules` on a
//! terminal, which writes the assistant record. A list key is the
//! person's to add when accepting, never the run's.
//!
//! **Answering** (`request`): a run names an open decision and the rule it
//! answers under; the daemon picks the option itself (the one labelled as
//! the rule answers), judges the basis as the owning machine will
//! (`basis::rule_answer`), so a refusal names its condition before a cap is
//! spent, counts the day's cap (`caps::rule_answer`, written to the
//! notebook) and sends a `ruleAnswer` to the machine that owns the
//! decision, with the origin role `assistant` and the rule as basis. The
//! owning machine judges it again with the assistant record it re-reads.

use super::shadow::Writer;
use super::{OpenDecision, Tools, caps};
use crate::engine::BoxFuture;
use gruntas_client::assistant::basis::{self, Basis, Cites, Sent, Setting, Target};
use gruntas_client::assistant::{
    self, AssistantRecord, MAX_STATEMENT, Notebook, PauseReason, RuleProposal,
};
use gruntas_client::e2e::{self, DeviceId};
use gruntas_client::host_command::{HostAnswer, HostCommand, RuleAnswerRequest};
use gruntas_client::lists::{self, Choice, DecisionState};
use gruntas_client::protocol::{Origin, OriginKind, OriginRole};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// The rule proposals a notebook holds: one past this is refused.
pub const MAX_PROPOSALS: usize = 50;

/// What a run gives `assistant_propose_rule`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Propose {
    project: String,
    kind: String,
    labels: Vec<String>,
    answer: String,
    statement: String,
}

/// Whether `p`'s project, kind and labels are a rule's in `record`: then it
/// was accepted, or the person already has a rule for those decisions.
pub fn covered(record: &AssistantRecord, p: &RuleProposal) -> bool {
    record
        .rules
        .iter()
        .any(|r| r.project == p.project && r.kind == p.kind && r.labels == p.labels)
}

/// The proposals in `n` no rule of `record` covers: what `gruntas rules`
/// offers to accept.
pub fn open_proposals<'n>(n: &'n Notebook, record: &AssistantRecord) -> Vec<&'n RuleProposal> {
    n.rule_proposals
        .iter()
        .filter(|p| !covered(record, p))
        .collect()
}

/// The proposal `arguments` asks for, as `n` and `record` allow it, minted
/// as `id` at `at`: every field but the statement taken from the two newest
/// answers of the person's `n` recorded with that project, kind, label set
/// and chosen label. Refused naming why when no two such answers are
/// recorded, when a rule or another proposal already covers those
/// decisions, when the statement is empty or over `MAX_STATEMENT`, and past
/// `MAX_PROPOSALS`.
pub fn proposal(
    n: &Notebook,
    record: &AssistantRecord,
    arguments: &Value,
    id: &str,
    at: &str,
) -> Result<RuleProposal, String> {
    let p: Propose = serde_json::from_value(arguments.clone()).map_err(|e| {
        format!("assistant_propose_rule takes project, kind, labels, answer and statement: {e}")
    })?;
    let labels: Vec<String> = p
        .labels
        .iter()
        .cloned()
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    let same =
        |a: &&assistant::Answered| a.project == p.project && a.kind == p.kind && a.labels == labels;
    let alike: Vec<&assistant::Answered> = n.answered.iter().filter(same).collect();
    let chose: Vec<&assistant::Answered> = alike
        .iter()
        .copied()
        .filter(|a| a.chosen == p.answer)
        .collect();
    let decisions: BTreeSet<&str> = chose.iter().map(|a| a.decision.as_str()).collect();
    if decisions.len() < 2 {
        let what = format!(
            "project {:?}, kind {:?} and options {:?}",
            lists::clean(&p.project),
            lists::clean(&p.kind),
            labels.iter().map(|l| lists::clean(l)).collect::<Vec<_>>()
        );
        return Err(match alike.len() {
            0 => format!(
                "the person has answered no decision with {what}, so no rule is learned from it"
            ),
            _ => format!(
                "the person has not answered two decisions with {what} with {:?}, so no rule is learned from it",
                lists::clean(&p.answer)
            ),
        });
    }
    let statement = lists::required("a rule's statement", &p.statement, MAX_STATEMENT)
        .map_err(|e| e.to_string())?;
    // The two newest, by when the person answered.
    let mut newest = chose.clone();
    newest.sort_by_key(|a| std::cmp::Reverse(a.at.parse::<Timestamp>().ok()));
    let mut from: Vec<String> = Vec::new();
    for a in newest {
        if !from.contains(&a.decision) {
            from.push(a.decision.clone());
        }
        if from.len() == 2 {
            break;
        }
    }
    let a = chose[0];
    let proposed = RuleProposal {
        id: id.into(),
        project: a.project.clone(),
        kind: a.kind.clone(),
        labels: a.labels.clone(),
        answer: a.chosen.clone(),
        statement,
        from,
        proposed_at: at.into(),
    };
    if covered(record, &proposed) {
        return Err("a rule of the person's already covers these decisions".into());
    }
    if n.rule_proposals.iter().any(|q| {
        q.project == proposed.project && q.kind == proposed.kind && q.labels == proposed.labels
    }) {
        return Err(
            "a rule for these decisions is proposed already, waiting for the person".into(),
        );
    }
    if open_proposals(n, record).len() >= MAX_PROPOSALS {
        return Err(format!(
            "the notebook holds {MAX_PROPOSALS} rule proposals, the most it takes"
        ));
    }
    Ok(proposed)
}

/// `p` kept in `n`, with every proposal a rule of `record` now covers
/// dropped (the person accepted it, or wrote one).
pub fn keep(n: &mut Notebook, record: &AssistantRecord, p: RuleProposal) {
    n.rule_proposals
        .retain(|q| !covered(record, q) && q.id != p.id);
    n.rule_proposals.push(p);
}

/// What a run gives `assistant_answer`: the decision, the rule, and
/// optionally the machine that owns the decision.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    decision: String,
    rule: String,
    #[serde(default)]
    machine: Option<String>,
}

/// The origin the assistant's answers carry (D12): an agent's, the role
/// assistant, nothing of its own beside.
pub fn origin() -> Origin {
    Origin {
        kind: OriginKind::Agent,
        session_id: None,
        device: None,
        attendance: None,
        via: None,
        role: Some(OriginRole::Assistant),
    }
}

/// The `ruleAnswer` `arguments` asks for, sent by `me` under `record` at
/// `now`: to the machine that owns the decision, the option the rule
/// answers with. Refused naming why when the decision is not one of `open`
/// or the basis fails as the owning machine would judge it.
pub fn request(
    record: &AssistantRecord,
    me: &DeviceId,
    open: &[OpenDecision],
    arguments: &Value,
    now: Timestamp,
) -> Result<(DeviceId, RuleAnswerRequest), String> {
    let a: Answer = serde_json::from_value(arguments.clone())
        .map_err(|e| format!("assistant_answer takes decision, rule and machine: {e}"))?;
    let d = open
        .iter()
        .find(|d| {
            d.decision.id == a.decision
                && d.decision.state == DecisionState::Open
                && a.machine.as_ref().is_none_or(|m| *m == d.machine)
        })
        .ok_or_else(|| format!("no open decision {:?}", lists::clean(&a.decision)))?;
    let owner = DeviceId::parse(&d.machine).ok_or_else(|| {
        format!(
            "the decision's machine {:?} is not a device id",
            lists::clean(&d.machine)
        )
    })?;
    let r = record.rule(&a.rule).ok_or_else(|| {
        refused(&basis::BasisRefusal::NoRule {
            rule: lists::clean(&a.rule),
        })
    })?;
    let option = d
        .decision
        .options
        .iter()
        .find(|o| o.label == r.answer)
        .map(|o| o.id.clone());
    let choice = Choice::Option(option.unwrap_or_default());
    let req = RuleAnswerRequest {
        decision: d.decision.id.clone(),
        choice,
        origin: origin(),
        basis: Basis {
            epoch: record.epoch,
            cites: Cites::Rule { rule: r.id.clone() },
        },
    };
    let target = Target {
        record,
        machine: owner,
        setting: Setting::On,
        now,
    };
    basis::rule_answer(
        &target,
        &Sent {
            from: me,
            origin: &req.origin,
            basis: &req.basis,
        },
        &d.decision,
        &req.choice,
    )
    .map_err(|b| refused(&b))?;
    Ok((owner, req))
}

fn refused(b: &basis::BasisRefusal) -> String {
    format!("{}: {b}", b.code())
}

/// A machine's answer to a command, or why it gave none (`(code,
/// message)`).
pub type Answered = Result<HostAnswer, (String, String)>;

/// Both records read again through `w`, if they changed: what is judged
/// next is the person's latest. A failed read leaves the ones held; the
/// owning machine judges again either way.
fn refresh(w: &mut Writer<'_>) {
    let _ = w.keeper.refresh(w.store, &w.reader);
}

fn record(w: &Writer<'_>) -> AssistantRecord {
    w.keeper
        .assistant()
        .map(|o| o.record.clone())
        .unwrap_or_default()
}

/// How a `ruleAnswer` reaches the machine it names.
pub type Sender<'a> = Box<dyn FnMut(&DeviceId, HostCommand) -> Answered + Send + 'a>;

/// The daemon's side of the rule tools for one run on the designated
/// device `me`, writing the notebook as shadow mode does (`shadow::Writer`):
/// proposals stored in the notebook, answers sent to the
/// owning machines through `send`. Every other tool is refused here.
pub struct Rules<'a> {
    me: DeviceId,
    open: &'a [OpenDecision],
    writer: Mutex<Writer<'a>>,
    send: Mutex<Sender<'a>>,
    /// The decisions this run sent an answer for: one each, so a run that
    /// repeats itself spends no more of the day's cap.
    sent: Mutex<BTreeSet<(String, String)>>,
    clock: fn() -> Timestamp,
    tz: TimeZone,
}

impl<'a> Rules<'a> {
    /// For a run on `me` handed `open`, writing through `writer`.
    pub fn new(
        me: DeviceId,
        open: &'a [OpenDecision],
        writer: Writer<'a>,
        send: Sender<'a>,
    ) -> Rules<'a> {
        Rules {
            me,
            open,
            writer: Mutex::new(writer),
            send: Mutex::new(send),
            sent: Mutex::new(BTreeSet::new()),
            clock: Timestamp::now,
            tz: TimeZone::system(),
        }
    }

    /// With another clock and time zone than the system's: for tests.
    pub fn clocked(mut self, clock: fn() -> Timestamp, tz: TimeZone) -> Rules<'a> {
        (self.clock, self.tz) = (clock, tz);
        self
    }

    /// The `assistant_propose_rule` call, answered.
    pub fn propose(&self, arguments: &Value) -> Result<Value, String> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let id = format!("p{}", e2e::hex(&e2e::random::<4>()));
        let at = (self.clock)().to_string();
        refresh(&mut w);
        let held = w
            .keeper
            .notebook()
            .map(|o| o.record.clone())
            .unwrap_or_default();
        let record = record(&w);
        // Refused before anything is written; judged again on the notebook
        // the write re-reads, so only answers recorded there count.
        proposal(&held, &record, arguments, &id, &at)?;
        let mut judged = Err(String::new());
        w.update((self.clock)(), |n| {
            judged = proposal(n, &record, arguments, &id, &at);
            if let Ok(p) = &judged {
                keep(n, &record, p.clone());
            }
        })
        .map_err(|p| format!("the proposal was not stored: {p}"))?;
        let p = judged?;
        Ok(
            json!({"proposed": {"id": p.id, "project": p.project, "kind": p.kind, "labels": p.labels, "answer": p.answer, "from": p.from}}),
        )
    }

    /// The `assistant_answer` call, answered: judged, counted, sent. An
    /// answer the owning machine refused is taken back off the day's count;
    /// one whose reply never came stays counted, since it may have landed.
    pub fn answer(&self, arguments: &Value) -> Result<Value, String> {
        let now = (self.clock)();
        let (to, req) = {
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            // Judged under the record as it is now, before a cap is spent.
            refresh(&mut w);
            let (to, req) = request(&record(&w), &self.me, self.open, arguments, now)?;
            let key = (to.to_string(), req.decision.clone());
            if self
                .sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
            {
                return Err(format!(
                    "decision {} was already answered under a rule in this run",
                    req.decision
                ));
            }
            let mut counted = Ok(());
            let tz = self.tz.clone();
            w.update(now, |n| counted = caps::rule_answer(n, now, &tz))
                .map_err(|p| format!("the answer was not counted, so it was not sent: {p}"))?;
            counted.map_err(|paused| format!("paused: {paused}"))?;
            self.sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key);
            (to, req)
        };
        let key = (to.to_string(), req.decision.clone());
        let sent = (self.send.lock().unwrap_or_else(|e| e.into_inner()))(
            &to,
            HostCommand::RuleAnswer(req),
        );
        let (code, message) = match sent {
            Ok(HostAnswer::Decided(d)) => {
                return Ok(
                    json!({"answered": {"decision": d.id, "answer": d.answer.map(|a| a.choice)}}),
                );
            }
            Ok(HostAnswer::Refused { code, message }) => (code, message),
            // It may have landed with its reply lost: it stays counted, and
            // is not sent again in this run.
            Ok(other) => {
                return Err(format!(
                    "the machine that owns decision {} answered something else: {other:?}",
                    key.1
                ));
            }
            Err((code, message)) => {
                return Err(format!(
                    "{code}: {message}; it may have been answered, so it stays counted today"
                ));
            }
        };
        // Refused by the owning machine, so not an answer: off the count
        // again (the same day only), and free to be sent again.
        let day = caps::day(now, &self.tz);
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(p) = w.update(now, |n| {
            if n.caps.day == day {
                n.caps.rule_answers = n.caps.rule_answers.saturating_sub(1);
                // A call refused at the cap while this one was out paused
                // a day whose answers were not all used after all.
                if n.caps.rule_answers < caps::RULE_ANSWERS
                    && n.pause
                        .as_ref()
                        .is_some_and(|p| p.reason == PauseReason::RuleAnswers)
                {
                    n.pause = None;
                }
            }
        }) {
            eprintln!("gruntas: a refused rule answer stays counted against today's cap: {p}");
        }
        self.sent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        Err(format!("{code}: {message}"))
    }
}

impl Tools for Rules<'_> {
    fn call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                assistant::tool::PROPOSE_RULE => self.propose(arguments),
                assistant::tool::ANSWER => self.answer(arguments),
                other => Err(format!("{other} is not served here")),
            }
        })
    }
}
