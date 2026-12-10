//! A list record, and the fold that says each of its decisions' effective
//! answer (central state D4, D12, D13, D19; R-CST-11, R-CST-12, R-CST-13,
//! R-CST-15).
//!
//! A **list record** is one list per (project, key) with its tasks and
//! decisions inside, and the holder's **rulings** on the answer intents it
//! has seen (`ListRecord`). The **fold** (`fold`) is pure: given the list
//! record and the answer records opened for it, it says, for each
//! decision, which answer stands and why every other does not. Every
//! reader runs it alike, so every surface shows the same thing.
//!
//! The rules, in order:
//!
//! - A decision applied (a ruling `applied`, or the decision `answered`
//!   or `applied`: an answer its holder took before the store, as today)
//!   keeps the answer applied; every other intent for it reads
//!   `already_applied`. A withdrawn decision takes none (`closed`), even
//!   one a ruling says was applied.
//! - An intent is ignored, with its reason, when its question hash is not
//!   the decision's (`question_changed`), its `notAfter` has passed or is
//!   more than seven days after its creation (`expired`, `invalid`), its
//!   choice is not one the decision takes, or its creation is more than
//!   `CLOCK_SKEW_SECONDS` ahead of the reader's clock (`invalid`: a signed
//!   time in the future would outlive seven days and win every later
//!   person's answer), its approval does
//!   not verify (`approval_invalid`), or it is a remote surface's
//!   person's free-text answer, or answer to a decision not marked
//!   reversible, without the fresh passkey or Face ID
//!   (`step_up_required`, D15).
//! - It is a **person's** when its origin says so and either an approval
//!   key the reader takes signed it (a remote surface, D12) or the device
//!   that sent it hosts the holder (`gruntas decide` on the holder's own
//!   machine). A person's origin from any other device's daemon counts as
//!   an agent's (D12).
//! - A person's answer needs no ruling; one the device hosting the holder
//!   (`Context::holder_device`) refused (its approval or step-up did not
//!   verify there) reads that refusal.
//!   Otherwise it stands, waiting for the
//!   holder's machine, over any agent's; of two persons' answers the later
//!   by its signed time stands (ties: the greater answer id), the earlier
//!   `replaced`.
//! - An agent's answer counts only once the holder ruled it accepted; the
//!   first accepted stands. One refused reads its ruling's reason; one not
//!   yet ruled is `queued`.
//! - A retraction by the device that sent the intent removes it, unless
//!   the holder ruled on it or applied it first.
//!
//! The result does not hang on the order the answers come in: an answer
//! id given twice counts once, and `queued`, `replaced` and `ignored` are
//! in answer id order.

use super::RecordId;
use super::intent::{
    Answer, AnswerIntent, Answered, INTENT_SECONDS, PersonKey, approved, question_hash,
};
use crate::e2e::{self, DeviceId};
use crate::lists::{Choice, Decision, DecisionState, List};
use crate::protocol::OriginKind;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How far ahead of the reader's clock an intent's creation may be (a
/// device's clock a little fast), before it is `invalid`.
pub const CLOCK_SKEW_SECONDS: i64 = 5 * 60;

/// A list record's body (D4): the list, its decisions, and the holder's
/// rulings on the answer intents for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRecord {
    pub list: List,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rulings: Vec<Ruling>,
}

/// The holder daemon's verdict on one answer intent (D13), written into
/// the list record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Ruling {
    /// The intent's answer id, hex.
    pub answer: String,
    pub decision: String,
    pub verdict: Verdict,
    /// The ruling device, hex: the daemon hosting the holder.
    pub by: String,
    /// RFC 3339, the ruling device's clock.
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Verdict {
    /// An agent's answer the `decide` judgement let through.
    Accepted,
    /// An agent's answer refused, with today's reason.
    Refused { reason: String },
    /// The answer the holder applied: a person's, or an accepted agent's.
    Applied,
    /// An answer another stood over when the holder applied that one,
    /// written as it applied it: a person's later one, or the first
    /// accepted agent's.
    Replaced,
}

/// Who an intent counts as (D12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum By {
    Person,
    Agent,
}

/// Why an intent does not stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    QuestionChanged,
    Expired,
    Invalid(String),
    ApprovalInvalid,
    StepUpRequired,
    Retracted,
    AlreadyApplied,
    Closed,
    /// The holder's ruling refused it, with its reason.
    Refused(String),
}

impl Reason {
    pub fn code(&self) -> &'static str {
        match self {
            Reason::QuestionChanged => "question_changed",
            Reason::Expired => "expired",
            Reason::Invalid(_) => "invalid",
            Reason::ApprovalInvalid => "approval_invalid",
            Reason::StepUpRequired => "step_up_required",
            Reason::Retracted => "retracted",
            Reason::AlreadyApplied => "already_applied",
            Reason::Closed => "closed",
            Reason::Refused(_) => "refused",
        }
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::QuestionChanged => f.write_str("the question changed since this answer was given"),
            Reason::Expired => f.write_str("the answer expired before the holder's machine took it"),
            Reason::Invalid(why) => write!(f, "the answer is not valid: {why}"),
            Reason::ApprovalInvalid => f.write_str("the answer's approval does not verify under an approval key this machine takes"),
            Reason::StepUpRequired => f.write_str("a free-text answer, or one to a decision not marked reversible, needs the passkey or Face ID when it is given"),
            Reason::Retracted => f.write_str("the answer was retracted"),
            Reason::AlreadyApplied => f.write_str("the decision was already applied"),
            Reason::Closed => f.write_str("the decision was withdrawn"),
            Reason::Refused(why) => write!(f, "refused by the holder's machine: {why}"),
        }
    }
}

/// The answer that stands for a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// Its answer id, hex: none for an answer applied before the store
    /// (a decision applied with no ruling naming it).
    pub answer: Option<String>,
    pub choice: Choice,
    pub by: By,
    /// Applied by the holder; otherwise a person's waiting for the
    /// holder's machine, or an agent's the holder accepted.
    pub applied: bool,
}

/// One decision, folded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folded {
    pub decision: String,
    pub effective: Option<Effective>,
    /// Agents' answers waiting for the holder's ruling, by answer id.
    pub queued: Vec<String>,
    /// Answers another stands over, by answer id.
    pub replaced: Vec<String>,
    /// Answers that do not count, by answer id, with why.
    pub ignored: Vec<(String, Reason)>,
}

/// What the fold needs beside the records.
pub struct Context<'a> {
    /// The list record's id: intents naming another list are not its.
    pub list: &'a RecordId,
    /// The device hosting the holder session, if the reader knows it: its
    /// daemon's own person answer (`gruntas decide` there) is a person's.
    pub holder_device: Option<DeviceId>,
    /// The approval keys the reader takes (D12).
    pub approval_keys: &'a [PersonKey],
    /// The reader's clock, for `notAfter`.
    pub now: jiff::Timestamp,
}

struct Candidate<'a> {
    intent: &'a AnswerIntent,
    by: By,
    created: jiff::Timestamp,
    signer: DeviceId,
}

/// Each of `record`'s decisions, in order, with the answer that stands and
/// why every other intent for it does not (the module's rules). `answers`
/// are the answer records opened for the list (`intent::open_answer`);
/// those for another list are left out.
pub fn fold(record: &ListRecord, answers: &[Answered], cx: &Context<'_>) -> Vec<Folded> {
    let list = cx.list.to_string();
    let retracted: BTreeSet<(&str, [u8; 16])> = answers
        .iter()
        .filter_map(|a| match &a.what {
            Answer::Retraction { answer, .. } => Some((answer.as_str(), a.signer.0)),
            Answer::Intent { .. } => None,
        })
        .collect();
    // One intent per answer id, whatever order they came in (an answer id
    // names one write-once record, so a second is a copy).
    let mut intents: Vec<_> = answers
        .iter()
        .filter_map(|a| match &a.what {
            Answer::Intent {
                intent,
                json,
                approval,
            } if intent.list == list => Some((a.signer, &**intent, json, approval)),
            _ => None,
        })
        .collect();
    intents.sort_by(|a, b| {
        (a.1.answer.as_str(), a.2.as_str(), a.0.0).cmp(&(b.1.answer.as_str(), b.2.as_str(), b.0.0))
    });
    intents.dedup_by(|a, b| a.1.answer == b.1.answer);
    record
        .decisions
        .iter()
        .map(|d| {
            let mut f = fold_decision(
                record,
                d,
                intents.iter().copied().filter(|i| i.1.decision == d.id),
                &retracted,
                cx,
            );
            f.queued.sort();
            f.replaced.sort();
            f.ignored.sort_by(|a, b| a.0.cmp(&b.0));
            f
        })
        .collect()
}

fn fold_decision<'a>(
    record: &ListRecord,
    d: &Decision,
    intents: impl Iterator<
        Item = (
            DeviceId,
            &'a AnswerIntent,
            &'a String,
            &'a Option<super::intent::Approval>,
        ),
    >,
    retracted: &BTreeSet<(&str, [u8; 16])>,
    cx: &Context<'_>,
) -> Folded {
    let mut out = Folded {
        decision: d.id.clone(),
        effective: None,
        queued: Vec::new(),
        replaced: Vec::new(),
        ignored: Vec::new(),
    };
    // Each answer's latest ruling (a later insert replaces an earlier one).
    let rulings: BTreeMap<&str, &Ruling> = record
        .rulings
        .iter()
        .filter(|r| r.decision == d.id)
        .map(|r| (r.answer.as_str(), r))
        .collect();
    let holder = cx.holder_device.map(|d| d.to_string());
    let withdrawn = d.state == DecisionState::Withdrawn;
    let applied = record
        .rulings
        .iter()
        .find(|r| r.decision == d.id && r.verdict == Verdict::Applied && !withdrawn)
        .map(|r| r.answer.as_str());
    let closed = matches!(
        d.state,
        DecisionState::Answered | DecisionState::Applied | DecisionState::Withdrawn
    ) || applied.is_some();
    let question = e2e::hex(&question_hash(d));
    let after = if withdrawn {
        Reason::Closed
    } else {
        Reason::AlreadyApplied
    };
    let mut candidates: Vec<Candidate<'a>> = Vec::new();
    for (signer, intent, json, approval) in intents {
        let is_applied = Some(intent.answer.as_str()) == applied;
        if closed && !is_applied {
            // Retracted by its sender before the holder ruled: so it reads
            // once the decision is applied too.
            let gone = !withdrawn
                && retracted.contains(&(intent.answer.as_str(), signer.0))
                && !rulings.contains_key(intent.answer.as_str());
            out.ignored.push((
                intent.answer.clone(),
                if gone {
                    Reason::Retracted
                } else {
                    after.clone()
                },
            ));
            continue;
        }
        let created = intent
            .created_at
            .parse()
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let by = match standing(d, signer, intent, json, approval.as_ref(), cx) {
            Ok(by) => by,
            // The holder applied it: it stands whatever the reader's clock
            // or keys say now; who gave it is what the holder could tell.
            Err(_) if is_applied => {
                if intent.origin.kind == OriginKind::Person && Some(signer) == cx.holder_device {
                    By::Person
                } else {
                    By::Agent
                }
            }
            Err(reason) => {
                out.ignored.push((intent.answer.clone(), reason));
                continue;
            }
        };
        if intent.question != question && !is_applied {
            out.ignored
                .push((intent.answer.clone(), Reason::QuestionChanged));
            continue;
        }
        candidates.push(Candidate {
            intent,
            by,
            created,
            signer,
        });
    }

    if closed {
        out.effective = match candidates.first() {
            Some(c) => Some(Effective {
                answer: Some(c.intent.answer.clone()),
                choice: c.intent.choice.clone(),
                by: c.by,
                applied: true,
            }),
            None if !withdrawn => d.answer.as_ref().map(|a| Effective {
                answer: applied.map(String::from),
                choice: a.choice.clone(),
                by: if a.by.kind == OriginKind::Person {
                    By::Person
                } else {
                    By::Agent
                },
                applied: true,
            }),
            None => None,
        };
        return out;
    }

    let mut persons: Vec<&Candidate<'a>> = Vec::new();
    let mut accepted: Vec<&Candidate<'a>> = Vec::new();
    for c in &candidates {
        let ruled = rulings.get(c.intent.answer.as_str()).copied();
        let ruling = ruled.map(|r| &r.verdict);
        let by_sender = retracted.contains(&(c.intent.answer.as_str(), c.signer.0));
        if by_sender && ruling.is_none() {
            out.ignored
                .push((c.intent.answer.clone(), Reason::Retracted));
            continue;
        }
        match (c.by, ruling) {
            // The holder's machine found it no person's (its approval or
            // step-up did not verify there): its word stands, and only its.
            // Any refusal of it by the holder's device, whatever came after.
            (By::Person, _)
                if let Some(reason) =
                    held_refusal(record, &d.id, &c.intent.answer, holder.as_deref()) =>
            {
                out.ignored
                    .push((c.intent.answer.clone(), Reason::Refused(reason.clone())))
            }
            (By::Person, _) => persons.push(c),
            (By::Agent, Some(Verdict::Accepted)) => accepted.push(c),
            (By::Agent, Some(Verdict::Refused { reason })) => out
                .ignored
                .push((c.intent.answer.clone(), Reason::Refused(reason.clone()))),
            (By::Agent, Some(Verdict::Applied)) => accepted.push(c),
            (By::Agent, Some(Verdict::Replaced)) => out.replaced.push(c.intent.answer.clone()),
            (By::Agent, None) => out.queued.push(c.intent.answer.clone()),
        }
    }
    // The order the holder accepted them in: the first stands.
    let order = |c: &&Candidate<'_>| {
        record
            .rulings
            .iter()
            .position(|r| r.answer == c.intent.answer)
            .unwrap_or(usize::MAX)
    };
    accepted.sort_by_key(order);
    persons.sort_by(|a, b| (a.created, &a.intent.answer).cmp(&(b.created, &b.intent.answer)));
    let winner = persons.last().copied().or(accepted.first().copied());
    if let Some(w) = winner {
        out.effective = Some(Effective {
            answer: Some(w.intent.answer.clone()),
            choice: w.intent.choice.clone(),
            by: w.by,
            applied: false,
        });
        out.replaced = persons
            .iter()
            .chain(accepted.iter())
            .filter(|c| c.intent.answer != w.intent.answer)
            .map(|c| c.intent.answer.clone())
            .collect();
    }
    out
}

/// The reason the holder's device refused `answer` to `decision`, if it did.
fn held_refusal<'r>(
    record: &'r ListRecord,
    decision: &str,
    answer: &str,
    holder: Option<&str>,
) -> Option<&'r String> {
    record.rulings.iter().rev().find_map(|r| match &r.verdict {
        Verdict::Refused { reason }
            if r.decision == decision && r.answer == answer && Some(r.by.as_str()) == holder =>
        {
            Some(reason)
        }
        _ => None,
    })
}

/// Whether `intent` may answer `d` at all, and as whom (the module's
/// rules, but for the question hash, which the caller checks).
fn standing(
    d: &Decision,
    signer: DeviceId,
    intent: &AnswerIntent,
    json: &str,
    approval: Option<&super::intent::Approval>,
    cx: &Context<'_>,
) -> Result<By, Reason> {
    let (Ok(created), Ok(not_after)) = (
        intent.created_at.parse::<jiff::Timestamp>(),
        intent.not_after.parse::<jiff::Timestamp>(),
    ) else {
        return Err(Reason::Invalid("its times are not RFC 3339".into()));
    };
    let lifetime = not_after.as_second() - created.as_second();
    if !(0..=INTENT_SECONDS).contains(&lifetime) {
        return Err(Reason::Invalid(format!(
            "its notAfter is not within {} days of its creation",
            INTENT_SECONDS / 86_400
        )));
    }
    if created.as_second() > cx.now.as_second().saturating_add(CLOCK_SKEW_SECONDS) {
        return Err(Reason::Invalid(format!(
            "it was created more than {} minutes ahead of this machine's clock",
            CLOCK_SKEW_SECONDS / 60
        )));
    }
    if cx.now > not_after {
        return Err(Reason::Expired);
    }
    if intent.choice.cleaned(&d.options).ok().as_ref() != Some(&intent.choice) {
        return Err(Reason::Invalid(
            "its choice is not one the decision takes".into(),
        ));
    }
    if intent.origin.kind != OriginKind::Person {
        return Ok(By::Agent);
    }
    match approval {
        Some(a) if !approved(a, json, &signer, cx.approval_keys) => Err(Reason::ApprovalInvalid),
        Some(_)
            if !intent.verified && (matches!(intent.choice, Choice::Text(_)) || !d.reversible) =>
        {
            Err(Reason::StepUpRequired)
        }
        Some(_) => Ok(By::Person),
        None if Some(signer) == cx.holder_device => Ok(By::Person),
        None => Ok(By::Agent),
    }
}

/// Where one answer stands (D19), as every surface shows it: `Sent`, then
/// `Queued` for the holder's machine, then `Accepted` or `Refused` by it.
/// Only those two are the holder's word (its ruling, signed in the list
/// record); nothing reads as taken before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Progress {
    /// Written, and not among the answers the fold was given yet.
    Sent,
    /// Waiting for the holder's machine: a person's answer standing until
    /// it applies it, or an agent's not yet ruled on.
    Queued,
    /// Taken by the holder's machine `by` (a device id, hex): an agent's
    /// it accepted, or the answer it applied.
    Accepted { by: String, applied: bool },
    /// Refused: by the holder's machine `by` when its ruling says so, else
    /// by the reader's own fold (an expired, changed or unproved answer).
    Refused {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        code: String,
        reason: String,
    },
    /// Another answer stands over it: a person's, or an earlier accepted
    /// agent's.
    Replaced,
    /// Retracted by the device that sent it, before the holder ruled.
    Retracted,
}

/// Where the answer `answer` (its answer id, hex) stands on `folded`, one
/// decision of `record` as `fold` left it.
pub fn progress(record: &ListRecord, folded: &Folded, answer: &str) -> Progress {
    let ruling = record
        .rulings
        .iter()
        .rev()
        .find(|r| r.decision == folded.decision && r.answer == answer);
    if let Some(e) = folded
        .effective
        .as_ref()
        .filter(|e| e.answer.as_deref() == Some(answer))
    {
        let by = if e.applied {
            record
                .rulings
                .iter()
                .find(|r| r.answer == answer && r.verdict == Verdict::Applied)
        } else {
            ruling.filter(|r| r.verdict == Verdict::Accepted)
        };
        return match by {
            Some(r) => Progress::Accepted {
                by: r.by.clone(),
                applied: e.applied,
            },
            None => Progress::Queued,
        };
    }
    if folded.replaced.iter().any(|a| a == answer)
        || ruling.is_some_and(|r| r.verdict == Verdict::Replaced)
    {
        return Progress::Replaced;
    }
    if folded.queued.iter().any(|a| a == answer) {
        return Progress::Queued;
    }
    let ignored = folded
        .ignored
        .iter()
        .find(|(a, _)| a == answer)
        .map(|(_, r)| r);
    match (ruling, ignored) {
        // The holder's own word first, whatever the decision did since.
        (
            Some(Ruling {
                verdict: Verdict::Refused { reason: why },
                by,
                ..
            }),
            Some(r),
        ) => {
            let r = match r {
                Reason::AlreadyApplied | Reason::Closed => Reason::Refused(why.clone()),
                r => r.clone(),
            };
            Progress::Refused {
                by: Some(by.clone()),
                code: r.code().into(),
                reason: r.to_string(),
            }
        }
        (_, Some(Reason::Retracted)) => Progress::Retracted,
        (_, Some(reason)) => Progress::Refused {
            by: None,
            code: reason.code().into(),
            reason: reason.to_string(),
        },
        (_, None) => Progress::Sent,
    }
}
