//! The assistant (the assistant's spec, D3, D5, D8, D9, D11–D13): the two
//! records sealed to the person's devices, the rule, plan and basis types,
//! the run's tool allow-list, and the basis check every target machine runs
//! (`basis`).
//!
//! The **assistant record** (`AssistantRecord`) is what the person decides:
//! the designation, the rules, the focus and the approved plans. Any of the
//! person's devices writes it, from a terminal. The **notebook**
//! (`Notebook`) is the assistant's working state, written only by the
//! designated device under the current epoch. Each is sealed to the
//! person's devices (`e2e::seal_to_person`, bound to the person) with the
//! writing device's Ed25519 signature inside (`SignedRecord`): sealing to
//! the person proves the person, not the device. The signature covers the
//! record's kind, the person, the revision, the signer and the body's
//! bytes, so no device lifts another's signature onto other content.
//!
//! Each record carries a revision that only goes up. A reader refuses one
//! lower than the highest it has seen (`OpenRecord::seen`). On the
//! registry (`gruntas/cloud`'s person-scoped records, the AS02 ticket) a
//! write names the revision it replaces and fails as a conflict when the
//! stored one differs; a read names the revision the device has and gets
//! nothing when it is unchanged (`wire`). Caps: 256 KB sealed each, 200
//! rules, 100 follow-ups.
//!
//! Every optional field is left out when empty and every field this build
//! does not know is ignored, so an older peer reads a newer record; the
//! signature is over the body's bytes as written, never over a re-encoding.
//!
//! Pure code: the daemon that keeps the records, runs the assistant and
//! judges its actions is gruntas-harness's. `fake` (the `fakes` feature)
//! holds the in-memory record store and the scripted run the slices test
//! with.

pub mod attributed;
pub mod basis;
pub mod designation;
#[cfg(feature = "fakes")]
pub mod fake;
pub mod plans;

use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, Label, SigningKey};
use crate::lists::{
    MAX_NAME, MAX_NOTE, MAX_OPTION, MAX_OPTIONS, MIN_OPTIONS, Refusal, clean, kind_shaped,
};
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The most sealed bytes either record takes (D3).
pub const MAX_SEALED: usize = 256 * 1024;
/// The rules an assistant record holds (D3).
pub const MAX_RULES: usize = 200;
/// The follow-ups a notebook holds (D3).
pub const MAX_FOLLOW_UPS: usize = 100;
/// A rule's statement, in characters (D8).
pub const MAX_STATEMENT: usize = 200;
/// The focus, in characters.
pub const MAX_FOCUS: usize = 1_000;
/// The steps a plan has (D11).
pub const MAX_STEPS: usize = 10;
/// A step's text, in characters (D11).
pub const MAX_STEP_TEXT: usize = 2_000;
/// The briefs a notebook keeps (D3).
pub const MAX_BRIEFS: usize = 7;
/// A brief's text, in characters.
pub const MAX_BRIEF_TEXT: usize = 16 * 1024;
/// A "why" note on a ledger entry or a recommendation, in characters (D4).
pub const MAX_WHY: usize = 300;
/// The machines a designation reaches.
pub const MAX_REACH: usize = 64;
/// How long a lease lasts from its start (D13), in seconds.
pub const LEASE_SECONDS: i64 = 30 * 24 * 60 * 60;
/// How long an approved plan runs after its approval (D11), in seconds.
pub const PLAN_SECONDS: i64 = 30 * 60;
/// How far machines' clocks may differ when a step's expiry is judged
/// (D11), in seconds.
pub const CLOCK_SKEW_SECONDS: i64 = 2 * 60;
/// The brief's time when the person sets none (D2): the designated
/// machine's local time.
pub const DEFAULT_BRIEF: &str = "08:30";

/// Which record (D3). Its wire name is the registry's kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum RecordKind {
    Assistant,
    Notebook,
    // The person's published approval keys (`approval`, Telegram spec
    // D10): any device but the kit writes it, each key in it signed by its
    // own browser device.
    ApprovalKeys,
    // The assistant record in the attributed format (`attributed`,
    // Telegram spec D14): a kind of its own, so a build older than it
    // finds none and refuses the assistant's actions.
    AssistantV2,
    /// The central store's id key (`store::id_key`, central state D6). Not
    /// one of the assistant's: it rides the same person records. Its wire
    /// name is the stand-in registry's (`id_key`).
    #[serde(rename = "id_key")]
    StoreIdKey,
    /// The heads of the people lists the person pinned (the clusters spec,
    /// R-CLU-2), for their other devices to pin without a code. Not the
    /// assistant's either; its wire name is `people_pins`.
    #[serde(rename = "people_pins")]
    PeoplePins,
    /// The names the person gave their machines (`machine_names`, the
    /// machine names spec D1). Not the assistant's either; its wire name is
    /// `machine_names`.
    #[serde(rename = "machine_names")]
    MachineNames,
    /// The machines' signed approver pins and lock-mode records
    /// (`add_machine::Record`, the onboarding-link spec D9). Its wire name
    /// is `approver_pins`.
    #[serde(rename = "approver_pins")]
    ApproverPins,
}

impl RecordKind {
    /// The kind as the registry's path names it.
    pub fn wire(self) -> &'static str {
        match self {
            RecordKind::Assistant => "assistant",
            RecordKind::Notebook => "notebook",
            RecordKind::ApprovalKeys => "approvalKeys",
            RecordKind::AssistantV2 => "assistantV2",
            RecordKind::StoreIdKey => "id_key",
            RecordKind::PeoplePins => "people_pins",
            RecordKind::MachineNames => "machine_names",
            RecordKind::ApproverPins => "approver_pins",
        }
    }

    fn label(self) -> Label {
        match self {
            RecordKind::Assistant => Label::AssistantRecord,
            RecordKind::Notebook => Label::Notebook,
            RecordKind::ApprovalKeys => Label::ApprovalKeys,
            RecordKind::AssistantV2 => Label::AssistantRecordV2,
            RecordKind::StoreIdKey => Label::StoreIdKey,
            RecordKind::PeoplePins => Label::PeoplePins,
            RecordKind::MachineNames => Label::MachineNames,
            RecordKind::ApproverPins => Label::ApproverPins,
        }
    }

    fn byte(self) -> u8 {
        match self {
            RecordKind::Assistant => 1,
            RecordKind::Notebook => 2,
            RecordKind::ApprovalKeys => 3,
            RecordKind::AssistantV2 => 4,
            RecordKind::StoreIdKey => 5,
            RecordKind::PeoplePins => 6,
            RecordKind::MachineNames => 7,
            RecordKind::ApproverPins => 8,
        }
    }
}

/// Who the assistant is (D13): the designated machine and account, under
/// an epoch, reaching the machines listed, on a lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Designation {
    /// The designated device, in hex: the notebook's one writer, the one
    /// sender every target accepts the assistant's actions from.
    pub device: String,
    /// The launcher's account the runs use (`claude:work`, say).
    pub account: String,
    /// The harness the runs use when the person named one (`gruntas
    /// assistant on --harness pi`), as `gruntas run` names it: `pi` runs on
    /// a Claude Code account. None: the harness the account's kind runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The epoch it was made under. It is current while it equals the
    /// record's `epoch`; `off` raises the record's and leaves this one, so
    /// the next `on` can name it.
    pub epoch: u64,
    /// The designation before this one, if one was: whose notebook a new
    /// writer adopts (D3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<PreviousDesignation>,
    /// The machines, device ids in hex, the assistant may act on: every
    /// other refuses its actions (D13).
    #[serde(default)]
    pub reach: Vec<String>,
    /// When the lease started, RFC 3339: it lapses `LEASE_SECONDS` later.
    /// Renewing moves it and keeps the epoch.
    pub lease_start: String,
    /// The brief's time, `HH:MM` in the designated machine's local time.
    pub brief: String,
}

/// The designation one names as before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PreviousDesignation {
    pub device: String,
    pub epoch: u64,
}

/// A rule (D8): a standing answer the person accepted. It answers a
/// decision whose project and kind (and list key, if it names one) are its
/// own, whose option labels are exactly `labels`, marked reversible, with
/// the option labelled `answer` (D9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    /// Minted when the person accepts it: what an answer under it cites.
    pub id: String,
    /// The repository's normalised origin.
    pub project: String,
    /// The decisions' kind (`lists::kind_shaped`).
    pub kind: String,
    /// The list's key, when the person narrowed it to one list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// The option labels it was learned from, sorted, each once.
    pub labels: Vec<String>,
    /// The label it answers with: one of `labels`.
    pub answer: String,
    /// One sentence, the run's words (`MAX_STATEMENT`).
    pub statement: String,
    /// When the person accepted it, RFC 3339.
    pub accepted_at: String,
}

impl Rule {
    /// Whether the rule is one a record takes: its names within bounds, its
    /// labels 2 to 6 distinct ones, sorted, with `answer` among them, its
    /// statement cleaned and within `MAX_STATEMENT`.
    pub fn check(&self) -> Result<(), Refusal> {
        name("a rule's id", &self.id, MAX_NAME)?;
        name("a rule's project", &self.project, MAX_NOTE)?;
        if !kind_shaped(&self.kind) {
            return Err(Refusal::Invalid(format!(
                "a rule's kind {:?} is not a kind",
                clean(&self.kind)
            )));
        }
        if let Some(l) = &self.list {
            name("a rule's list key", l, MAX_NAME)?;
        }
        labels("a rule", &self.labels)?;
        if !self.labels.contains(&self.answer) {
            return Err(Refusal::Invalid(format!(
                "a rule answers {:?}, which is not one of its labels",
                clean(&self.answer)
            )));
        }
        text("a rule's statement", &self.statement, MAX_STATEMENT, false)
    }
}

/// The labels of a decision's options as a rule compares them (D9): their
/// set, each once, sorted. None when two options share a label, which no
/// rule answers, since the label would name two options.
pub fn label_set(options: &[crate::lists::DecisionOption]) -> Option<Vec<String>> {
    let set: BTreeSet<&str> = options.iter().map(|o| o.label.as_str()).collect();
    (set.len() == options.len()).then(|| set.into_iter().map(String::from).collect())
}

/// One step of a plan (D11): exactly what the daemon sends, to exactly
/// whom. `machine` is the target's device id in hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Step {
    /// `text` given to `session` on `machine`, as a message is.
    Message {
        machine: String,
        session: String,
        text: String,
    },
    /// `session`'s running turn on `machine` stopped.
    Interrupt { machine: String, session: String },
    /// New work started on `machine`: `text` as the first prompt, in
    /// `directory`, a clone of `repository` there, on `harness`'s
    /// `account` and `model`.
    Delegate {
        machine: String,
        repository: String,
        directory: String,
        harness: String,
        account: String,
        model: String,
        text: String,
    },
}

impl Step {
    /// The machine the step runs on.
    pub fn machine(&self) -> &str {
        match self {
            Step::Message { machine, .. }
            | Step::Interrupt { machine, .. }
            | Step::Delegate { machine, .. } => machine,
        }
    }

    /// Every parameter the daemon sends, in a fixed order, after a tag of
    /// the step's type: what its hash covers.
    fn parts(&self) -> (u8, Vec<&str>) {
        match self {
            Step::Message {
                machine,
                session,
                text,
            } => (1, vec![machine, session, text]),
            Step::Interrupt { machine, session } => (2, vec![machine, session]),
            Step::Delegate {
                machine,
                repository,
                directory,
                harness,
                account,
                model,
                text,
            } => (
                3,
                vec![
                    machine, repository, directory, harness, account, model, text,
                ],
            ),
        }
    }

    /// Whether the step is one a plan takes: its session a session id, its
    /// names within bounds, its text cleaned (no control or bidirectional
    /// characters) and within `MAX_STEP_TEXT`.
    pub fn check(&self) -> Result<(), Refusal> {
        let (_, parts) = self.parts();
        let text_at = match self {
            Step::Message { .. } => Some(2),
            Step::Delegate { .. } => Some(6),
            Step::Interrupt { .. } => None,
        };
        // A session names a file on its machine: only ever a session id.
        if let Step::Message { session, .. } | Step::Interrupt { session, .. } = self
            && !crate::host_command::session_id_shaped(session)
        {
            return Err(Refusal::Invalid(format!(
                "{:?} is not a session id",
                session.escape_debug().to_string()
            )));
        }
        for (i, p) in parts.iter().enumerate() {
            if Some(i) == text_at {
                text("a step's text", p, MAX_STEP_TEXT, false)?;
            } else {
                name("a step's target", p, MAX_NOTE)?;
            }
        }
        Ok(())
    }
}

/// A step's hash (D11), lowercase hex: SHA-256 over
/// `e2e::LABEL_PLAN_STEP_V1`, the plan's id, the step's index and every
/// parameter the daemon sends, each length-prefixed, so no two steps, and
/// no step moved to another plan or place, hash alike.
pub fn step_hash(plan: &str, index: usize, step: &Step) -> String {
    let (tag, parts) = step.parts();
    let mut m = Vec::new();
    framed(&mut m, plan.as_bytes());
    m.extend_from_slice(&(index as u32).to_be_bytes());
    m.push(tag);
    for p in parts {
        framed(&mut m, p.as_bytes());
    }
    e2e::hex(&e2e::labelled_hash(e2e::LABEL_PLAN_STEP_V1, &m))
}

fn framed(m: &mut Vec<u8>, b: &[u8]) {
    m.extend_from_slice(&(b.len() as u32).to_be_bytes());
    m.extend_from_slice(b);
}

/// A plan the assistant proposes (D11), in the notebook until the person
/// approves it or 30 minutes pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Minted by the daemon: what `gruntas ok` names.
    pub id: String,
    pub steps: Vec<Step>,
    /// RFC 3339, the designated machine's clock.
    pub proposed_at: String,
}

impl Plan {
    /// Whether the plan is one a notebook takes: an id, 1 to `MAX_STEPS`
    /// steps, each `Step::check`'s.
    pub fn check(&self) -> Result<(), Refusal> {
        name("a plan's id", &self.id, MAX_NAME)?;
        if self.steps.is_empty() || self.steps.len() > MAX_STEPS {
            return Err(Refusal::Cap {
                what: format!("a plan's steps ({})", self.steps.len()),
                most: MAX_STEPS,
            });
        }
        self.steps.iter().try_for_each(Step::check)
    }

    /// Its steps' hashes, in order: what an approval writes.
    pub fn hashes(&self) -> Vec<String> {
        self.steps
            .iter()
            .enumerate()
            .map(|(i, s)| step_hash(&self.id, i, s))
            .collect()
    }
}

/// A plan the person approved on a terminal (D11): its steps' hashes, when,
/// under which epoch, and from which device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedPlan {
    pub plan: String,
    /// `Plan::hashes`, in the plan's order.
    pub steps: Vec<String>,
    /// RFC 3339, the approving device's clock.
    pub approved_at: String,
    /// The record's epoch it was approved under: void under any other.
    pub epoch: u64,
    /// The approving device, in hex.
    pub device: String,
}

/// What the person decides (D3), written only from a terminal by any of
/// their devices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantRecord {
    /// The current epoch: raised by `on`, `off` and `move`, kept by a
    /// renewal and by `resume`. 0 before the assistant was ever on.
    #[serde(default)]
    pub epoch: u64,
    /// The latest designation; current only while its epoch is `epoch`
    /// (`AssistantRecord::current`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designation: Option<Designation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<ApprovedPlan>,
    /// When the person last ran `gruntas assistant resume`, RFC 3339: the
    /// designated daemon lifts a cap pause that began before it (D14,
    /// `designation::pause_lifted`). The epoch is untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_at: Option<String>,
    /// When the person last asked for a brief with `gruntas brief
    /// --refresh`, RFC 3339: the designated daemon starts one brief run for
    /// each newer ask, as the person's own request (D14, D15); one that was
    /// offline starts it on its return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_asked: Option<String>,
    /// The brief's time, `HH:MM` in the designated machine's local time,
    /// outside the designation (the Telegram spec, D11, D13): none falls
    /// back to the designation's (`AssistantRecord::brief_time`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_at: Option<String>,
    /// The evening wrap's time, `HH:MM` in the designated machine's local
    /// time (the Telegram spec, D13): none while the wrap is off, as it is
    /// by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_at: Option<String>,
}

impl AssistantRecord {
    /// The designation in force: none when the assistant is off.
    pub fn current(&self) -> Option<&Designation> {
        self.designation.as_ref().filter(|d| d.epoch == self.epoch)
    }

    /// The brief's time: the record's own, else the current designation's.
    pub fn brief_time(&self) -> Option<&str> {
        self.brief_at
            .as_deref()
            .or(self.current().map(|d| d.brief.as_str()))
    }

    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// Whether the record is within D3's caps and its parts are each
    /// within bounds.
    pub fn check(&self) -> Result<(), Refusal> {
        if self.rules.len() > MAX_RULES {
            return Err(Refusal::Cap {
                what: format!("the rules ({})", self.rules.len()),
                most: MAX_RULES,
            });
        }
        self.rules.iter().try_for_each(Rule::check)?;
        let mut ids = BTreeSet::new();
        if let Some(r) = self.rules.iter().find(|r| !ids.insert(r.id.as_str())) {
            return Err(Refusal::Invalid(format!(
                "rule {:?} is given twice",
                clean(&r.id)
            )));
        }
        if let Some(f) = &self.focus {
            text("the focus", f, MAX_FOCUS, false)?;
        }
        if let Some(t) = self
            .brief_at
            .iter()
            .chain(&self.wrap_at)
            .find(|t| designation::brief_time(t).is_err())
        {
            return Err(Refusal::Invalid(format!(
                "{:?} is not a time of day: give it as HH:MM, 24-hour",
                clean(t)
            )));
        }
        if let Some(d) = &self.designation {
            if d.epoch > self.epoch {
                return Err(Refusal::Invalid(format!(
                    "the designation's epoch {} is past the record's {}",
                    d.epoch, self.epoch
                )));
            }
            if d.reach.len() > MAX_REACH {
                return Err(Refusal::Cap {
                    what: format!("the machines the assistant reaches ({})", d.reach.len()),
                    most: MAX_REACH,
                });
            }
            name("the designated account", &d.account, MAX_NAME)?;
            if let Some(h) = &d.harness {
                name("the designated harness", h, MAX_NAME)?;
            }
            let ids = std::iter::once(&d.device)
                .chain(&d.reach)
                .chain(d.previous.as_ref().map(|p| &p.device));
            if let Some(bad) = ids
                .into_iter()
                .find(|s| DeviceId::parse(s).is_none_or(|id| id.to_string() != **s))
            {
                return Err(Refusal::Invalid(format!(
                    "the designation names {:?}, which is not a device id",
                    clean(bad)
                )));
            }
        }
        for p in &self.plans {
            if p.steps.is_empty() || p.steps.len() > MAX_STEPS {
                return Err(Refusal::Cap {
                    what: format!("an approved plan's steps ({})", p.steps.len()),
                    most: MAX_STEPS,
                });
            }
        }
        // One approval per plan: a re-approval replaces the old one, so a
        // step is never judged against a stale epoch or time.
        let mut plans = BTreeSet::new();
        if let Some(p) = self.plans.iter().find(|p| !plans.insert(p.plan.as_str())) {
            return Err(Refusal::Invalid(format!(
                "plan {:?} is approved twice",
                clean(&p.plan)
            )));
        }
        Ok(())
    }
}

/// What a follow-up is about (D3): a list or a decision, by id, never
/// free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FollowUpOn {
    /// A list, by its project and key.
    List { project: String, key: String },
    /// A decision, by its id, on the machine that owns it.
    Decision { machine: String, id: String },
}

/// A run the assistant asked for later (D2, D3): when, about what, and of
/// which kind (a slug, `lists::kind_shaped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FollowUp {
    /// RFC 3339.
    pub at: String,
    pub on: FollowUpOn,
    pub kind: String,
}

/// The assistant's recommendation for one open decision (D7), dropped when
/// the decision closes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoredRecommendation {
    /// The machine that owns the decision, in hex.
    pub machine: String,
    pub decision: String,
    /// One of the decision's option ids.
    pub option: String,
    pub why: String,
    /// gruntas artifact ids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

/// Whether the person's option answer matched the recommendation (D7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    pub decision: String,
    /// When the person answered, RFC 3339.
    pub at: String,
    pub matched: bool,
}

/// A decision the daemon saw the person answer with an option (D7), with
/// or without a recommendation to compare: no recommendation is taken for
/// it after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Closed {
    pub decision: String,
    /// When the person answered, RFC 3339.
    pub at: String,
}

/// A decision the person answered with an option, as rules are learned
/// from it (D8): the daemon's own record, never the run's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answered {
    pub decision: String,
    pub project: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// `label_set` of its options.
    pub labels: Vec<String>,
    /// The label the person chose.
    pub chosen: String,
    pub at: String,
}

/// A rule the assistant proposes (D8): the daemon derived every field but
/// the statement from the two answers `from` names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleProposal {
    pub id: String,
    pub project: String,
    pub kind: String,
    pub labels: Vec<String>,
    pub answer: String,
    pub statement: String,
    /// The decisions of the two `Answered` it was derived from.
    pub from: Vec<String>,
    pub proposed_at: String,
}

/// One open decision as a brief numbers it (D2, D15): what `gruntas decide
/// --brief` answers, only while the decision is open and its
/// `fingerprint` unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BriefItem {
    /// From 1, in the brief's order.
    pub number: u32,
    pub machine: String,
    pub decision: String,
    /// `fingerprint` of the decision as the brief showed it.
    pub fingerprint: String,
    /// The question and the options as the brief showed them: what
    /// `gruntas brief` prints under the number, an agent's words, so
    /// cleaned when printed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub question: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<crate::lists::DecisionOption>,
}

/// A span of a machine's changes the assistant may never have seen (D2):
/// from its last answer to where its change log starts now, RFC 3339, by
/// the designated machine's clock. A brief reports each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Gap {
    pub machine: String,
    pub from: String,
    pub to: String,
}

/// A brief as the daemon kept it (D2): the run's final output, the
/// decisions it numbered itself, and the gaps it was handed. An evening
/// wrap (the Telegram spec, D13) is kept with the briefs, marked `wrap`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Brief {
    pub id: String,
    pub at: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<BriefItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrap: bool,
}

/// A decision's fingerprint, lowercase hex: what a brief keeps of it
/// (`BriefItem`), so `gruntas decide --brief` answers only a decision
/// unchanged since (D15). It covers the id, the question, the context, the
/// kind, the option ids and labels, the recommended option and the
/// `reversible` flag: whatever the person read to answer it.
pub fn fingerprint(d: &crate::lists::Decision) -> String {
    let mut m = Vec::new();
    let parts = [
        Some(d.id.as_str()),
        Some(d.question.as_str()),
        d.context.as_deref(),
        d.kind.as_deref(),
        d.recommendation.as_ref().map(|r| r.option.as_str()),
    ];
    for p in parts {
        match p {
            Some(s) => {
                m.push(1);
                m.extend_from_slice(&(s.len() as u32).to_be_bytes());
                m.extend_from_slice(s.as_bytes());
            }
            None => m.push(0),
        }
    }
    m.extend_from_slice(&(d.options.len() as u32).to_be_bytes());
    for o in &d.options {
        for s in [&o.id, &o.label] {
            m.extend_from_slice(&(s.len() as u32).to_be_bytes());
            m.extend_from_slice(s.as_bytes());
        }
    }
    m.push(u8::from(d.reversible));
    crate::e2e::hex(&crate::e2e::labelled_hash(
        crate::e2e::LABEL_BRIEF_DECISION_V1,
        &m,
    ))
}

/// The day's counts against D14's caps, from midnight in the designated
/// machine's local time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapCounters {
    /// `YYYY-MM-DD`, the designated machine's local date.
    #[serde(default)]
    pub day: String,
    /// Runs started by changes, the schedule and follow-ups.
    #[serde(default)]
    pub runs: u32,
    #[serde(default)]
    pub rule_answers: u32,
    /// The person's `/gruntas` requests (D15's 30 a day).
    #[serde(default)]
    pub requests: u32,
}

/// Why the assistant's runs are paused (D14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PauseReason {
    /// The day's runs reached their cap.
    Runs,
    /// The day's rule answers reached theirs.
    RuleAnswers,
    #[serde(other)]
    Other,
}

/// A pause (D14): until the next local day or `gruntas assistant resume`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Pause {
    pub reason: PauseReason,
    pub since: String,
}

/// What the status line shows (D15), kept so it draws with no network
/// call: open decisions across the person's machines, and rule answers and
/// failed lists since the last brief.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StatusCounts {
    #[serde(default)]
    pub open_decisions: u32,
    #[serde(default)]
    pub rule_answers: u32,
    #[serde(default)]
    pub failed_lists: u32,
    /// When they were counted, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// The assistant's working state (D3), written only by the designated
/// daemon under the current epoch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Notebook {
    /// The epoch it was written under: the designation's.
    #[serde(default)]
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<FollowUp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recommendations: Vec<StoredRecommendation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<Match>,
    /// The decisions seen answered with an option, for 30 days.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<Closed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<Answered>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_proposals: Vec<RuleProposal>,
    /// Proposed plans, dropped 30 minutes after they were proposed unless
    /// approved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<Plan>,
    /// The last `MAX_BRIEFS`, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub briefs: Vec<Brief>,
    #[serde(default)]
    pub caps: CapCounters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<Pause>,
    #[serde(default)]
    pub counts: StatusCounts,
    /// The ledger's latest entry's hash (`LedgerEntry::hash`): where the
    /// next machine's ledger starts after a move (D4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger_head: Option<String>,
}

impl Notebook {
    /// Whether the notebook is within D3's caps and its model-written text
    /// within bounds.
    pub fn check(&self) -> Result<(), Refusal> {
        if self.follow_ups.len() > MAX_FOLLOW_UPS {
            return Err(Refusal::Cap {
                what: format!("the follow-ups ({})", self.follow_ups.len()),
                most: MAX_FOLLOW_UPS,
            });
        }
        if let Some(f) = self.follow_ups.iter().find(|f| !kind_shaped(&f.kind)) {
            return Err(Refusal::Invalid(format!(
                "a follow-up's kind {:?} is not a kind",
                clean(&f.kind)
            )));
        }
        if self.briefs.len() > MAX_BRIEFS {
            return Err(Refusal::Cap {
                what: format!("the briefs ({})", self.briefs.len()),
                most: MAX_BRIEFS,
            });
        }
        for b in &self.briefs {
            text("a brief", &b.text, MAX_BRIEF_TEXT, true)?;
        }
        for r in &self.recommendations {
            text("a recommendation's why", &r.why, MAX_WHY, false)?;
            crate::lists::evidence(&r.evidence)?;
        }
        for p in &self.rule_proposals {
            labels("a rule proposal", &p.labels)?;
            text(
                "a rule proposal's statement",
                &p.statement,
                MAX_STATEMENT,
                false,
            )?;
        }
        self.plans.iter().try_for_each(Plan::check)
    }
}

/// One entry of the ledger (D4): a call a run made, as the daemon saw it,
/// chained to the entry before by hash. `why` is the run's note, untrusted
/// text, framed whenever read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntry {
    /// From 0 on this machine.
    pub seq: u64,
    pub at: String,
    /// The run that made the call.
    pub run: String,
    /// The tool, one of `TOOLS`.
    pub tool: String,
    /// What the call asked, as the daemon summarised it.
    pub summary: String,
    /// How it ended: `ok`, or the refusal's code.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The entry before's `hash`; for the first, the last hash of the
    /// ledger before a move, or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<String>,
}

impl LedgerEntry {
    /// The entry's hash, lowercase hex: SHA-256 over
    /// `e2e::LABEL_LEDGER_ENTRY_V1` and every field, each length-prefixed.
    pub fn hash(&self) -> String {
        let mut m = Vec::new();
        m.extend_from_slice(&self.seq.to_be_bytes());
        for p in [
            &self.at,
            &self.run,
            &self.tool,
            &self.summary,
            &self.outcome,
        ] {
            framed(&mut m, p.as_bytes());
        }
        for p in [&self.why, &self.prev] {
            match p {
                Some(s) => {
                    m.push(1);
                    framed(&mut m, s.as_bytes());
                }
                None => m.push(0),
            }
        }
        e2e::hex(&e2e::labelled_hash(e2e::LABEL_LEDGER_ENTRY_V1, &m))
    }
}

/// The run's tools (D5), by name: exactly these and nothing else, served by
/// the MCP server only the assistant uses. A harness whose run would see
/// any other tool is refused for the assistant.
pub mod tool {
    /// The person's machines and sessions, as `gruntas_status` sees them.
    pub const STATUS: &str = "assistant_status";
    /// What changed on the person's machines since a time.
    pub const CHANGES: &str = "assistant_changes";
    /// A page of a session's transcript, redacted and framed.
    pub const TRANSCRIPT: &str = "assistant_transcript";
    pub const LISTS: &str = "assistant_lists";
    pub const DECISIONS: &str = "assistant_decisions";
    /// A page of the ledger.
    pub const LEDGER: &str = "assistant_ledger";
    /// The assistant record and the notebook, as this run may see them.
    pub const RECORDS: &str = "assistant_records";
    /// A file, the log or a diff of a list's repository (D6).
    pub const REPOSITORY: &str = "assistant_repository";
    /// Store a recommendation for an open decision (D7).
    pub const RECOMMEND: &str = "assistant_recommend";
    /// Propose a rule: the statement only (D8).
    pub const PROPOSE_RULE: &str = "assistant_propose_rule";
    /// Propose a plan (D11).
    pub const PROPOSE_PLAN: &str = "assistant_propose_plan";
    /// Answer a decision under a rule (D9).
    pub const ANSWER: &str = "assistant_answer";
    /// Schedule a follow-up.
    pub const FOLLOW_UP: &str = "assistant_follow_up";
    /// Message a session on the chat message's word (the chat-first
    /// Telegram spec, D14): a chat request run's only.
    pub const MESSAGE: &str = "assistant_message";
    /// Interrupt a session on the chat message's word (D14).
    pub const INTERRUPT: &str = "assistant_interrupt";
    /// Answer a reversible decision on the chat message's word (D14).
    pub const DECIDE: &str = "assistant_decide";
    /// Show decisions' cards in the chat, with their buttons (chat-first D8).
    pub const SHOW: &str = "assistant_show_decisions";
    /// Start new work on the chat message's word (Direction R-DIR-15), on
    /// the one action every entrance uses: its starts are a chat's, held to
    /// D13's limits by the machine that runs them.
    pub const START: &str = "assistant_start";
}

/// The allow-list (D5): a run's tools equal this set exactly.
pub const TOOLS: [&str; 18] = [
    tool::STATUS,
    tool::CHANGES,
    tool::TRANSCRIPT,
    tool::LISTS,
    tool::DECISIONS,
    tool::LEDGER,
    tool::RECORDS,
    tool::REPOSITORY,
    tool::RECOMMEND,
    tool::PROPOSE_RULE,
    tool::PROPOSE_PLAN,
    tool::ANSWER,
    tool::FOLLOW_UP,
    tool::MESSAGE,
    tool::INTERRUPT,
    tool::DECIDE,
    tool::SHOW,
    tool::START,
];

/// Whether `tools`, the names a run reports, are the allow-list exactly:
/// none missing, none more, none twice. `Err` names the difference.
pub fn exactly_allowed<'a>(tools: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut extra = Vec::new();
    for t in tools {
        if !seen.insert(t) || !TOOLS.contains(&t) {
            extra.push(t.escape_debug().to_string());
        }
    }
    let missing: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|t| !seen.contains(t))
        .collect();
    match (extra.is_empty(), missing.is_empty()) {
        (true, true) => Ok(()),
        _ => Err(format!(
            "the run's tools are not the assistant's: {} more ({}), {} missing ({})",
            extra.len(),
            extra.join(", "),
            missing.len(),
            missing.join(", ")
        )),
    }
}

/// The plaintext either record is sealed as (D3): the body's JSON as
/// written, and who signed it at which revision. Unknown fields are
/// ignored, so a later build may add some beside these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignedRecord {
    pub kind: RecordKind,
    /// The person's user id, as the registry names them.
    pub person: String,
    pub revision: u64,
    /// The writing device, in hex.
    pub signer: String,
    /// The `AssistantRecord`'s or `Notebook`'s JSON, as signed.
    pub body: String,
    /// Ed25519 over `signed_message`, in hex.
    pub signature: String,
}

/// What a record's writer signs: `e2e::LABEL_RECORD_SIGNATURE_V1 ‖ kind (1)
/// ‖ revision (8) ‖ signer (16) ‖ SHA-256 of the body (32) ‖ person`, the
/// person last so its length needs no prefix.
pub fn signed_message(
    kind: RecordKind,
    person: &str,
    revision: u64,
    signer: &DeviceId,
    body: &[u8],
) -> Vec<u8> {
    let mut m = e2e::LABEL_RECORD_SIGNATURE_V1.to_vec();
    m.push(kind.byte());
    m.extend_from_slice(&revision.to_be_bytes());
    m.extend_from_slice(&signer.0);
    m.extend_from_slice(&e2e::labelled_hash(e2e::LABEL_RECORD_SIGNATURE_V1, body));
    m.extend_from_slice(person.as_bytes());
    m
}

/// Why a record was refused (D3), each naming its cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordRefusal {
    /// It did not open, decode, or verify: from another person, changed,
    /// or not a record of this kind.
    Unreadable(String),
    /// Its signer may not write it: the assistant record's must be one of
    /// the person's devices, the notebook's the designated one under the
    /// current epoch.
    WrongSigner { signer: String, why: String },
    /// A revision lower than one this device has seen.
    LowerRevision { seen: u64, got: u64 },
    /// An assistant record whose epoch is below one this device accepted:
    /// an `off` undone.
    LowerEpoch { seen: u64, got: u64 },
    /// Over a cap, or a part out of bounds.
    Content(Refusal),
}

impl RecordRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            RecordRefusal::Unreadable(_) => "record_unreadable",
            RecordRefusal::WrongSigner { .. } => "wrong_signer",
            RecordRefusal::LowerRevision { .. } => "lower_revision",
            RecordRefusal::LowerEpoch { .. } => "lower_epoch",
            RecordRefusal::Content(r) => r.code(),
        }
    }
}

impl std::fmt::Display for RecordRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecordRefusal::Unreadable(why) => write!(f, "the record does not read: {why}"),
            RecordRefusal::WrongSigner { signer, why } => write!(
                f,
                "the record is signed by device {signer}, which may not write it: {why}"
            ),
            RecordRefusal::LowerRevision { seen, got } => write!(
                f,
                "the record is at revision {got}, lower than revision {seen} this device has seen"
            ),
            RecordRefusal::LowerEpoch { seen, got } => write!(
                f,
                "the assistant record is at epoch {got}, lower than epoch {seen} this device accepted: it would undo an off"
            ),
            RecordRefusal::Content(r) => write!(f, "the record is refused: {r}"),
        }
    }
}

/// A record opened: its body, revision and signer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened<T> {
    pub record: T,
    pub revision: u64,
    pub signer: DeviceId,
}

/// A body of one of the two records.
pub trait Body: Serialize + for<'de> Deserialize<'de> {
    const KIND: RecordKind;
    fn check(&self) -> Result<(), Refusal>;
}

impl Body for AssistantRecord {
    const KIND: RecordKind = RecordKind::Assistant;
    fn check(&self) -> Result<(), Refusal> {
        AssistantRecord::check(self)
    }
}

impl Body for Notebook {
    const KIND: RecordKind = RecordKind::Notebook;
    fn check(&self) -> Result<(), Refusal> {
        Notebook::check(self)
    }
}

/// `body` at `revision`, signed by `me` with `signing`, sealed to the
/// person `person`'s devices under the current generation. Refused when it
/// is over a cap, a part is out of bounds, or it seals to more than
/// `MAX_SEALED`. Who may write which record is the reader's check
/// (`open_record`): the writer is held to it there.
pub fn seal_record<T: Body>(
    body: &T,
    person: &str,
    revision: u64,
    me: &DeviceId,
    signing: &SigningKey,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<Vec<u8>, RecordRefusal> {
    body.check().map_err(RecordRefusal::Content)?;
    let json = serde_json::to_string(body)
        .map_err(|e| RecordRefusal::Unreadable(format!("it does not encode: {e}")))?;
    let signature = signing
        .sign_record(&signed_message(
            T::KIND,
            person,
            revision,
            me,
            json.as_bytes(),
        ))
        .map_err(|e| RecordRefusal::Unreadable(e.0))?;
    let signed = SignedRecord {
        kind: T::KIND,
        person: person.to_string(),
        revision,
        signer: me.to_string(),
        body: json,
        signature: e2e::hex(&signature),
    };
    let plain = serde_json::to_vec(&signed)
        .map_err(|e| RecordRefusal::Unreadable(format!("it does not encode: {e}")))?;
    let sealed = e2e::seal_to_person(
        keys,
        current_generation,
        T::KIND.label(),
        person.as_bytes(),
        &plain,
    )
    .map_err(|e| RecordRefusal::Unreadable(e.0))?;
    if sealed.len() > MAX_SEALED {
        return Err(RecordRefusal::Content(Refusal::Cap {
            what: format!(
                "the sealed {} record ({} bytes)",
                T::KIND.wire(),
                sealed.len()
            ),
            most: MAX_SEALED,
        }));
    }
    Ok(sealed)
}

/// What a reader holds a record to as it opens it.
pub struct OpenRecord<'a> {
    pub person: &'a str,
    pub keys: &'a UserKeys,
    /// The verified device list: the signer must be on it, not the
    /// recovery kit, and the seal under its current generation.
    pub chain: &'a Chain,
    /// The highest revision of this kind this device has seen, if any: a
    /// lower one is refused.
    pub seen: Option<u64>,
    /// The approval keys this machine pinned (`approval::PINS_KEY`): a
    /// widening entry of the attributed assistant record a browser added
    /// counts only under one of them (`attributed`, Telegram spec D14).
    pub pins: &'a [crate::approval::Pin],
    /// The highest assistant record epoch this device accepted: an
    /// assistant record below it is refused, so no writer turns the
    /// assistant back on by lowering the epoch an `off` raised.
    pub epoch: u64,
    /// Whether this device accepted an attributed assistant record: from
    /// then on the old kind is never read, and `seen` is the attributed
    /// record's floor (Telegram spec D14).
    pub attributed: bool,
    /// What this device keeps against an entry a machine signed before
    /// being put back by any writer (`attributed::Floors`, D14).
    pub floors: &'a attributed::Floors,
}

/// The record `sealed`, opened and checked (D3): within `MAX_SEALED`, of
/// the kind `T` and the person, signed by a device on the list that is not
/// the recovery kit,
/// at no lower a revision than `seen`, within its caps. It does not hold a
/// notebook's signer to the designation: read a notebook with
/// `open_notebook`, which does. A record sealed under an older user key
/// generation still opens: these records are written seldom (the assistant
/// record only from a terminal), so a removed device must not leave them
/// unreadable until rewritten. What vouches for a record is the signature
/// of a device on the current list, which a removed device cannot make;
/// writers always seal under the newest generation.
pub fn open_record<T: Body>(
    sealed: &[u8],
    at: &OpenRecord<'_>,
) -> Result<Opened<T>, RecordRefusal> {
    let (signed, signer) = authenticate(sealed, T::KIND, at)?;
    if let Some(seen) = at.seen.filter(|&s| signed.revision < s) {
        return Err(RecordRefusal::LowerRevision {
            seen,
            got: signed.revision,
        });
    }
    let record: T = serde_json::from_str(&signed.body).map_err(|e| {
        RecordRefusal::Unreadable(format!(
            "its body does not decode: {}",
            e.to_string().escape_debug()
        ))
    })?;
    record.check().map_err(RecordRefusal::Content)?;
    Ok(Opened {
        record,
        revision: signed.revision,
        signer,
    })
}

/// `sealed` opened as a record of `kind` and its signature checked, its
/// body unread: within `MAX_SEALED`, of the kind and the person, signed by
/// a device on the list that is not the recovery kit, under any user key
/// generation this device holds (see `open_record`). What a device of the person's vouches for,
/// whether or not this build can take its body.
pub(crate) fn authenticate(
    sealed: &[u8],
    kind: RecordKind,
    at: &OpenRecord<'_>,
) -> Result<(SignedRecord, DeviceId), RecordRefusal> {
    let unreadable = |why: String| RecordRefusal::Unreadable(why);
    if sealed.len() > MAX_SEALED {
        return Err(RecordRefusal::Content(Refusal::Cap {
            what: format!("the sealed {} record ({} bytes)", kind.wire(), sealed.len()),
            most: MAX_SEALED,
        }));
    }
    let plain = e2e::open_from_person(sealed, kind.label(), at.person.as_bytes(), at.keys)
        .map_err(|e| unreadable(e.0))?;
    let signed: SignedRecord = serde_json::from_slice(&plain).map_err(|e| {
        unreadable(format!(
            "it does not decode: {}",
            e.to_string().escape_debug()
        ))
    })?;
    if signed.kind != kind || signed.person != at.person {
        return Err(unreadable(format!(
            "it is another record than the {} of this person",
            kind.wire()
        )));
    }
    let signer = DeviceId::parse(&signed.signer)
        .filter(|d| d.to_string() == signed.signer)
        .ok_or_else(|| unreadable("its signer is not a device id".into()))?;
    let wrong = |why: &str| RecordRefusal::WrongSigner {
        signer: signer.to_string(),
        why: why.into(),
    };
    let listed = at
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == signer)
        .ok_or_else(|| wrong("it is not on your device list"))?;
    if listed.kind == Kind::Recovery {
        return Err(wrong("it is your recovery kit, which writes nothing"));
    }
    let signature = e2e::unhex(&signed.signature)
        .ok_or_else(|| unreadable("its signature is not hex".into()))?;
    let message = signed_message(
        kind,
        at.person,
        signed.revision,
        &signer,
        signed.body.as_bytes(),
    );
    listed
        .signing
        .verify_record(&signature, &message)
        .map_err(|_| wrong("its signature does not verify"))?;
    Ok((signed, signer))
}

/// The assistant record `row`, as the registry answered it, opened by
/// `open_record` and held to the revision the registry gave it.
pub fn open_stored(
    row: &Stored,
    at: &OpenRecord<'_>,
) -> Result<Opened<AssistantRecord>, RecordRefusal> {
    stored::<AssistantRecord>(row, at)
}

/// The notebook `row`, as the registry answered it (D3): opened as
/// `open_stored` opens the assistant record, and written by its one writer,
/// the device `record` (the current assistant record) designates, under
/// the current epoch. With `adopting`, for the new writer after a move or
/// an `off` then `on` taking over the notebook once, the previous
/// designation's device under its epoch is accepted too, and only while
/// the assistant is on.
pub fn open_notebook(
    row: &Stored,
    at: &OpenRecord<'_>,
    record: &AssistantRecord,
    adopting: bool,
) -> Result<Opened<Notebook>, RecordRefusal> {
    let notebook = stored::<Notebook>(row, at)?;
    notebook_writer(&notebook, record, adopting)?;
    Ok(notebook)
}

/// `row` opened and held to the revision the registry gave it: a registry
/// that relabels an old record with a higher revision would otherwise have
/// the device take later real revisions for unchanged.
pub(crate) fn stored<T: Body>(
    row: &Stored,
    at: &OpenRecord<'_>,
) -> Result<Opened<T>, RecordRefusal> {
    let opened = open_record::<T>(&row.sealed, at)?;
    if opened.revision != row.revision {
        return Err(RecordRefusal::Unreadable(format!(
            "it is signed at revision {} but the registry holds it as revision {}",
            opened.revision, row.revision
        )));
    }
    Ok(opened)
}

fn notebook_writer(
    notebook: &Opened<Notebook>,
    record: &AssistantRecord,
    adopting: bool,
) -> Result<(), RecordRefusal> {
    let signer = notebook.signer.to_string();
    let wrong = |why: String| RecordRefusal::WrongSigner {
        signer: signer.clone(),
        why,
    };
    let Some(d) = record.designation.as_ref() else {
        return Err(wrong("the assistant was never on".into()));
    };
    if record.current().is_some() && d.device == signer && notebook.record.epoch == d.epoch {
        return Ok(());
    }
    if adopting
        && record.current().is_some()
        && let Some(p) = &d.previous
        && p.device == signer
        && notebook.record.epoch == p.epoch
    {
        return Ok(());
    }
    Err(wrong(match record.current() {
        None => "the assistant is off".into(),
        Some(d) if d.device != signer => format!(
            "the notebook's writer is the designated device {}",
            d.device
        ),
        Some(d) => format!(
            "it was written under epoch {}, not the current {}",
            notebook.record.epoch, d.epoch
        ),
    }))
}

/// The registry's wire shape for the two records, as `gruntas/cloud` landed
/// it (the AS02 ticket, gruntas/cloud#98; the client calls are AS03's). One
/// row per person and kind, latest only, opaque bytes the registry never
/// opens, at most `MAX_SEALED`. Both calls are signed device requests (the
/// read signs its query string too); a revoked or removed device is refused
/// with `403 device_revoked`, another person's id with a 404.
///
/// - **Write**: `PUT /v1/users/{user_id}/records/{kind}` with
///   `{"record": {"sealed": "<hex>", "revision": N, "replaces": M}}`, `M`
///   the revision the writer read (0 when there was none) and `N` above
///   `M`. Stored when the row's revision is `M` (or there is no row and `M`
///   is 0), answered `200 {"record": Written}`; else `409 record_conflict`,
///   the error's `details.revision` the stored one (0: no row). Over
///   `MAX_SEALED`: `413 record_too_large`. `N` not above `M`, or either not
///   a whole number: `422 invalid`.
/// - **Read**: `GET /v1/users/{user_id}/records/{kind}?known=N`, `N` the
///   revision the device has (absent for none): `200 {"record": Record}`
///   when the stored revision is above `N`, `204` with no body when it is
///   not, `404 no_record` when there is no row.
///
/// `{kind}` is `RecordKind::wire`; any other is `404 unknown_record_kind`.
/// The revision and signer checks on content are the clients'.
pub mod wire {
    use serde::{Deserialize, Serialize};

    /// The path of `kind`'s record after the person's own
    /// (`/v1/users/{user_id}`).
    pub fn path(kind: super::RecordKind) -> String {
        format!("/records/{}", kind.wire())
    }

    /// A write's body: `{"record": RecordWrite}`.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RecordWrite {
        /// The sealed bytes, lowercase hex.
        pub sealed: String,
        pub revision: u64,
        pub replaces: u64,
    }

    /// A write's answer's `record`: what was stored, without the bytes.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Written {
        pub kind: String,
        pub revision: u64,
        /// The device that wrote it, in hex: the registry's own reading of
        /// the signed request.
        pub device: String,
        pub updated_at: String,
    }

    /// A read's answer's `record`.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Record {
        pub kind: String,
        pub revision: u64,
        /// The device that wrote it, in hex; null once that device's row is
        /// gone. Who signed the content is the plaintext's to say.
        pub device: Option<String>,
        pub sealed: String,
        pub updated_at: String,
    }

    /// A write against a revision that moved on (409); `details.revision`
    /// is the stored one.
    pub const CONFLICT: &str = "record_conflict";
    /// Over `MAX_SEALED` sealed (413).
    pub const TOO_LARGE: &str = "record_too_large";
    /// A revision not above the one it replaces, or not a whole number (422).
    pub const INVALID: &str = "invalid";
    /// No record of the kind has been written (404).
    pub const NONE: &str = "no_record";
    /// The signing device is revoked or removed (403).
    pub const REVOKED: &str = "device_revoked";
}

/// A record as the registry holds it: its revision, the device that wrote
/// it (none once that device's row is gone), and the sealed bytes,
/// unopened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub revision: u64,
    pub device: Option<String>,
    pub sealed: Vec<u8>,
}

/// A call the registry refused, or that failed: `code` is one of `wire`'s
/// (`device_revoked`, say) when the registry answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRefusal {
    pub code: String,
    pub message: String,
}

/// A read's answer (`wire`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// The stored revision is not above the one the device has: nothing
    /// was sent.
    Unchanged,
    /// No such record.
    Absent,
    Record(Stored),
}

/// Why a write was not stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutError {
    /// The record moved on: `stored` is its revision now. Re-read, reapply
    /// and write again, or report it.
    Conflict { stored: u64 },
    /// Refused for another reason, or the call failed.
    Refused(StoreRefusal),
}

/// Where the two records are kept, as a device reaches it: the registry
/// through signed requests (AS03), or `fake::MemoryRegistry` in tests.
pub trait RecordStore {
    /// `sealed` stored as `kind`'s record at `revision`, only if the stored
    /// one is `replaces` (0: none).
    fn put(
        &self,
        kind: RecordKind,
        sealed: &[u8],
        revision: u64,
        replaces: u64,
    ) -> Result<Stored, PutError>;
    /// `kind`'s record, unless its revision is not above `known` (0: none
    /// held).
    fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal>;
}

/// A name a record carries, compared and shown: within `most` characters,
/// not empty, and nothing `lists::clean` takes out.
fn name(what: &str, s: &str, most: usize) -> Result<(), Refusal> {
    if s.is_empty() || clean(s) != s {
        return Err(Refusal::Invalid(format!(
            "{what} is empty or not printable as given"
        )));
    }
    if s.chars().count() > most {
        return Err(Refusal::Cap {
            what: format!("{what} ({} characters)", s.chars().count()),
            most,
        });
    }
    Ok(())
}

/// Model-written text as a record keeps it (D11): with no control or
/// bidirectional character (`lists::clean`'s; a brief, `lines`, keeps its
/// line breaks), not blank, within `most` characters.
fn text(what: &str, s: &str, most: usize, lines: bool) -> Result<(), Refusal> {
    if s.chars().any(|c| {
        !(lines && c == '\n') && (c.is_control() || crate::device_chain::refused_in_name(c))
    }) {
        return Err(Refusal::Invalid(format!(
            "{what} holds control or bidirectional characters"
        )));
    }
    if s.trim().is_empty() {
        return Err(Refusal::Invalid(format!("{what} is empty")));
    }
    if s.chars().count() > most {
        return Err(Refusal::Cap {
            what: format!("{what} ({} characters)", s.chars().count()),
            most,
        });
    }
    Ok(())
}

fn labels(what: &str, labels: &[String]) -> Result<(), Refusal> {
    if labels.len() < MIN_OPTIONS || labels.len() > MAX_OPTIONS {
        return Err(Refusal::Invalid(format!(
            "{what} names {MIN_OPTIONS} to {MAX_OPTIONS} option labels, not {}",
            labels.len()
        )));
    }
    if !labels.windows(2).all(|w| w[0] < w[1]) {
        return Err(Refusal::Invalid(format!(
            "{what}'s labels are not sorted, each once"
        )));
    }
    labels
        .iter()
        .try_for_each(|l| name("an option label", l, MAX_OPTION))
}
