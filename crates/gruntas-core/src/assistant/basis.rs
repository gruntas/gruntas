//! The basis check (the assistant's D9, D11–D13): the one function every
//! target machine runs before it carries out an answer or a plan step of
//! the assistant's. A valid basis takes the place of the `decide` and
//! `steer` checks for these actions only; anything else, and any action
//! whose basis fails, is judged as before or refused, naming the failing
//! condition.
//!
//! The target judges with the assistant record it holds, re-read before it
//! judges (D11), and its own clock: the sender is the designated device
//! under the current epoch and an unlapsed lease, and this machine is in
//! the designation's reach. A rule answer's rule is in that record and
//! fits the decision exactly (D9); a plan step's hash is in a plan
//! approved under the current epoch, unexpired, not yet run here, and the
//! step names this machine. The machine's `assistant` setting `off`
//! refuses everything.

use super::{
    AssistantRecord, CLOCK_SKEW_SECONDS, LEASE_SECONDS, PLAN_SECONDS, Rule, Step, step_hash,
};
use crate::e2e::DeviceId;
use crate::lists::{Choice, Decision};
use crate::protocol::{Origin, OriginKind, OriginRole};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What an action of the assistant's cites (D12), carried beside its
/// origin's role `assistant`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Basis {
    /// The epoch the designated daemon sent it under: anything but the
    /// target's current one is refused.
    pub epoch: u64,
    pub cites: Cites,
}

/// The rule, the approved plan step or the chat message a basis cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Cites {
    /// A rule of the assistant record, by its id.
    Rule { rule: String },
    /// Step `index`, from 0, of the approved plan `plan`.
    Step { plan: String, index: u32 },
    /// The chat message, by its Telegram id, whose words the act carries
    /// out (the chat-first Telegram spec, D14): a message, an interrupt or
    /// an answer to a reversible decision, as far as the message asks.
    /// Carried by a `planStep` (a message or an interrupt) or a
    /// `ruleAnswer`, judged by `chat_act` on designation, epoch, reach and
    /// the `assistant` setting with no lease, rule or plan, then on the
    /// target's `remote` as the person's act (`chat::ChatAct::admit`).
    /// `rule_answer` and `plan_step` refuse it as the wrong basis.
    Chat { message: i64 },
}

/// The machine's `assistant` setting (D12, R-AST-11), set on a terminal
/// only: `off` refuses all of the assistant's actions here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Setting {
    #[default]
    On,
    Off,
}

/// The target as it judges: what it holds and knows of itself.
pub struct Target<'a> {
    /// The current assistant record, opened and checked, re-read before
    /// judging.
    pub record: &'a AssistantRecord,
    /// This machine.
    pub machine: DeviceId,
    pub setting: Setting,
    /// This machine's clock.
    pub now: jiff::Timestamp,
}

/// The action as it reached the target.
pub struct Sent<'a> {
    /// The device that sent it, as the command opened: never what the
    /// command says.
    pub from: &'a DeviceId,
    pub origin: &'a Origin,
    pub basis: &'a Basis,
}

/// Why a basis was refused (D12), each naming its condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BasisRefusal {
    /// This machine's `assistant` setting is `off`.
    SettingOff,
    /// The origin is not an agent's with the role `assistant`.
    NotAssistant,
    /// The assistant is off: no designation under the current epoch.
    Off,
    /// Sent by another device than the designated one.
    NotDesignated { designated: String },
    /// Sent under an epoch that is not the current one.
    OldEpoch { sent: u64, current: u64 },
    /// The lease lapsed at `lapsed`.
    LeaseLapsed { lapsed: String },
    /// The lease starts at `start`, later than this clock allows: a lease
    /// is never longer than 30 days from now.
    LeaseNotStarted { start: String },
    /// This machine is not among the machines the assistant reaches.
    NotInReach,
    /// The basis cites a step where a rule was due, or a rule where a step was.
    WrongBasis,
    /// No rule by that id in the current assistant record.
    NoRule { rule: String },
    /// The rule names another project.
    Project,
    /// The decision has no kind, or another than the rule's.
    Kind { decision: Option<String> },
    /// The rule names another list.
    List,
    /// The decision's option labels are not exactly the rule's.
    Labels,
    /// The decision is not marked reversible.
    NotReversible,
    /// The answer is not the option labelled as the rule answers.
    Answer,
    /// No approved plan holds the step's hash at its place.
    NotApproved,
    /// The plan was approved under another epoch.
    ApprovedUnderOldEpoch { approved: u64, current: u64 },
    /// More than 30 minutes (and the 2 of clock difference) since approval,
    /// or approved later than this clock allows.
    Expired,
    /// The step ran here already.
    Used,
    /// The step names another machine.
    NotThisTarget,
}

impl BasisRefusal {
    /// The code a host answer refusing it carries.
    pub fn code(&self) -> &'static str {
        match self {
            BasisRefusal::SettingOff => "assistant_setting_off",
            BasisRefusal::NotAssistant => "not_assistant",
            BasisRefusal::Off => "assistant_off",
            BasisRefusal::NotDesignated { .. } => "not_designated",
            BasisRefusal::OldEpoch { .. } => "old_epoch",
            BasisRefusal::LeaseLapsed { .. } => "lease_lapsed",
            BasisRefusal::LeaseNotStarted { .. } => "lease_not_started",
            BasisRefusal::NotInReach => "not_in_reach",
            BasisRefusal::WrongBasis => "wrong_basis",
            BasisRefusal::NoRule { .. } => "no_rule",
            BasisRefusal::Project => "rule_project",
            BasisRefusal::Kind { .. } => "rule_kind",
            BasisRefusal::List => "rule_list",
            BasisRefusal::Labels => "rule_labels",
            BasisRefusal::NotReversible => "not_reversible",
            BasisRefusal::Answer => "rule_answer",
            BasisRefusal::NotApproved => "step_not_approved",
            BasisRefusal::ApprovedUnderOldEpoch { .. } => "plan_old_epoch",
            BasisRefusal::Expired => "plan_expired",
            BasisRefusal::Used => "step_used",
            BasisRefusal::NotThisTarget => "step_not_here",
        }
    }
}

impl std::fmt::Display for BasisRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BasisRefusal::SettingOff => f.write_str("this machine's assistant setting is off, so it takes none of the assistant's actions"),
            BasisRefusal::NotAssistant => f.write_str("the action does not come from the assistant (an agent's origin with the role assistant)"),
            BasisRefusal::Off => f.write_str("the assistant is off"),
            BasisRefusal::NotDesignated { designated } => write!(f, "the action comes from a device the assistant is not designated on (it is on {designated})"),
            BasisRefusal::OldEpoch { sent, current } if sent > current => write!(f, "the action was sent under epoch {sent}, newer than the epoch {current} this machine holds: it has not read the latest assistant record yet"),
            BasisRefusal::OldEpoch { sent, current } => write!(f, "the action was sent under epoch {sent}, not the current epoch {current}"),
            BasisRefusal::LeaseLapsed { lapsed } => write!(f, "the assistant's lease lapsed at {lapsed}; renew it with a yes on a terminal"),
            BasisRefusal::LeaseNotStarted { start } => write!(f, "the assistant's lease starts at {start}, later than this machine's clock allows"),
            BasisRefusal::NotInReach => f.write_str("this machine is not one the assistant reaches"),
            BasisRefusal::WrongBasis => f.write_str("the action cites the wrong kind of basis"),
            BasisRefusal::NoRule { rule } => write!(f, "rule {rule:?} is not in the current assistant record"),
            BasisRefusal::Project => f.write_str("the rule names another project than the decision's"),
            BasisRefusal::Kind { decision: None } => f.write_str("the decision has no kind, so no rule answers it"),
            BasisRefusal::Kind { decision: Some(k) } => write!(f, "the decision's kind {k:?} is not the rule's"),
            BasisRefusal::List => f.write_str("the rule names another list than the decision's"),
            BasisRefusal::Labels => f.write_str("the decision's option labels are not exactly the rule's"),
            BasisRefusal::NotReversible => f.write_str("the decision is not marked reversible"),
            BasisRefusal::Answer => f.write_str("the answer is not the option the rule answers with"),
            BasisRefusal::NotApproved => f.write_str("the step is not in a plan the person approved"),
            BasisRefusal::ApprovedUnderOldEpoch { approved, current } => write!(f, "the plan was approved under epoch {approved}, not the current epoch {current}"),
            BasisRefusal::Expired => write!(f, "the plan expired: it runs for {} minutes after its approval", PLAN_SECONDS / 60),
            BasisRefusal::Used => f.write_str("the step ran on this machine already"),
            BasisRefusal::NotThisTarget => f.write_str("the step names another machine"),
        }
    }
}

/// The checks every action shares (D12, D13): the setting, the origin, the
/// sender, the epoch, the lease and the reach.
fn sender(t: &Target<'_>, s: &Sent<'_>) -> Result<(), BasisRefusal> {
    let d = designated(t, s)?;
    // A lease that does not read has lapsed; one that starts later than
    // this clock allows (the clock difference aside) is refused, so no
    // lease runs past 30 days from now.
    let start =
        d.lease_start
            .parse::<jiff::Timestamp>()
            .map_err(|_| BasisRefusal::LeaseLapsed {
                lapsed: d.lease_start.clone(),
            })?;
    let skew = jiff::SignedDuration::from_secs(CLOCK_SKEW_SECONDS);
    if start
        .checked_sub(skew)
        .is_ok_and(|earliest| t.now < earliest)
    {
        return Err(BasisRefusal::LeaseNotStarted {
            start: d.lease_start.clone(),
        });
    }
    match start.checked_add(jiff::SignedDuration::from_secs(LEASE_SECONDS)) {
        Ok(at) if t.now < at => {}
        Ok(at) => {
            return Err(BasisRefusal::LeaseLapsed {
                lapsed: at.to_string(),
            });
        }
        Err(_) => {
            return Err(BasisRefusal::LeaseLapsed {
                lapsed: d.lease_start.clone(),
            });
        }
    }
    in_reach(t, d)
}

/// The setting, the origin, the sender and the epoch: the designation the
/// action came under.
fn designated<'r>(t: &Target<'r>, s: &Sent<'_>) -> Result<&'r super::Designation, BasisRefusal> {
    if t.setting == Setting::Off {
        return Err(BasisRefusal::SettingOff);
    }
    if s.origin.kind != OriginKind::Agent || s.origin.role != Some(OriginRole::Assistant) {
        return Err(BasisRefusal::NotAssistant);
    }
    let d = t.record.current().ok_or(BasisRefusal::Off)?;
    if d.device != s.from.to_string() {
        return Err(BasisRefusal::NotDesignated {
            designated: d.device.clone(),
        });
    }
    if s.basis.epoch != t.record.epoch {
        return Err(BasisRefusal::OldEpoch {
            sent: s.basis.epoch,
            current: t.record.epoch,
        });
    }
    Ok(d)
}

fn in_reach(t: &Target<'_>, d: &super::Designation) -> Result<(), BasisRefusal> {
    if !d.reach.iter().any(|m| *m == t.machine.to_string()) {
        return Err(BasisRefusal::NotInReach);
    }
    Ok(())
}

/// An act on a chat message's word (the chat-first Telegram spec, D14): a
/// message, an interrupt or an answer the person asked Gruntas for in the
/// chat, judged on the setting, the origin, the sender, the epoch and the
/// reach, with no lease, rule or plan: the person's word in the chat is
/// its basis. The chat message's id is returned, for the act to record.
/// What the act may do is then the target's `remote` level's, as the
/// person's act (`chat::ChatAct::admit`), never what the command says.
pub fn chat_act(t: &Target<'_>, s: &Sent<'_>) -> Result<i64, BasisRefusal> {
    let d = designated(t, s)?;
    in_reach(t, d)?;
    match s.basis.cites {
        Cites::Chat { message } => Ok(message),
        _ => Err(BasisRefusal::WrongBasis),
    }
}

/// An answer under a rule (D9), judged on the machine that owns
/// `decision`: `choice` must be the option labelled as the rule answers.
/// The rule it passed under is returned, for the answer to cite.
pub fn rule_answer<'r>(
    t: &Target<'r>,
    s: &Sent<'_>,
    decision: &Decision,
    choice: &Choice,
) -> Result<&'r Rule, BasisRefusal> {
    sender(t, s)?;
    let Cites::Rule { rule } = &s.basis.cites else {
        return Err(BasisRefusal::WrongBasis);
    };
    let r = t
        .record
        .rule(rule)
        .ok_or_else(|| BasisRefusal::NoRule { rule: rule.clone() })?;
    if r.project != decision.project {
        return Err(BasisRefusal::Project);
    }
    if decision.kind.as_deref() != Some(r.kind.as_str()) {
        return Err(BasisRefusal::Kind {
            decision: decision.kind.clone(),
        });
    }
    if r.list.as_ref().is_some_and(|l| *l != decision.list) {
        return Err(BasisRefusal::List);
    }
    if super::label_set(&decision.options).as_ref() != Some(&r.labels) {
        return Err(BasisRefusal::Labels);
    }
    if !decision.reversible {
        return Err(BasisRefusal::NotReversible);
    }
    let answered = match choice {
        Choice::Option(o) => decision
            .options
            .iter()
            .find(|x| x.id == *o)
            .map(|x| x.label.as_str()),
        Choice::Text(_) => None,
    };
    if answered != Some(r.answer.as_str()) {
        return Err(BasisRefusal::Answer);
    }
    Ok(r)
}

/// A plan step (D11), judged on its target. `claim` is called last, once
/// every other condition holds: it records the step's hash as used here,
/// durably (across restarts), and says whether it was new; a hash claimed
/// before is refused as used. Claim, then run: two deliveries of one step
/// never both pass, and a step cut off mid-run is not run again. The
/// step's hash is returned.
pub fn plan_step(
    t: &Target<'_>,
    s: &Sent<'_>,
    step: &Step,
    claim: &mut dyn FnMut(&str) -> bool,
) -> Result<String, BasisRefusal> {
    sender(t, s)?;
    let Cites::Step { plan, index } = &s.basis.cites else {
        return Err(BasisRefusal::WrongBasis);
    };
    let hash = step_hash(plan, *index as usize, step);
    let approved = t
        .record
        .plans
        .iter()
        .find(|p| p.plan == *plan && p.steps.get(*index as usize) == Some(&hash))
        .ok_or(BasisRefusal::NotApproved)?;
    if approved.epoch != t.record.epoch {
        return Err(BasisRefusal::ApprovedUnderOldEpoch {
            approved: approved.epoch,
            current: t.record.epoch,
        });
    }
    let at: jiff::Timestamp = approved
        .approved_at
        .parse()
        .map_err(|_| BasisRefusal::Expired)?;
    let skew = jiff::SignedDuration::from_secs(CLOCK_SKEW_SECONDS);
    let from = at.checked_sub(skew).map_err(|_| BasisRefusal::Expired)?;
    let until = at
        .checked_add(jiff::SignedDuration::from_secs(PLAN_SECONDS) + skew)
        .map_err(|_| BasisRefusal::Expired)?;
    if t.now < from || t.now > until {
        return Err(BasisRefusal::Expired);
    }
    if step.machine() != t.machine.to_string() {
        return Err(BasisRefusal::NotThisTarget);
    }
    if !claim(&hash) {
        return Err(BasisRefusal::Used);
    }
    Ok(hash)
}
