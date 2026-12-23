//! Lists and decisions (lists-and-decisions spec, D1–D6, D10, D11, D16):
//! the records the daemon of the machine where work runs keeps, and their
//! wire shapes.
//!
//! A **list** is a piece of work an agent declares: one per project (the
//! repository's normalised origin, `presence::normalise_origin`) and key.
//! It has **tasks**, each with an id the agent supplies, its dependencies,
//! state and evidence. A list's task is neither the status layer's A2A
//! Task (a session's status, `status::Task`) nor a delegated task. A
//! **decision** is a question on a list waiting for an answer, with two to
//! six options whose ids gruntas assigns (`a`…`f`).
//!
//! Every text in them is agent-written and untrusted (D11): it is capped,
//! a refusal naming the cap, and its control characters are removed as it
//! comes in (`capped`). Evidence is gruntas artifact ids, never capability
//! URLs. Who answered a decision is a person and a device (`Answerer`),
//! the device the owning daemon's own reading of who sent the answer,
//! never what the answer claims (D10).
//!
//! Every optional field is left out when empty and every field this build
//! does not know is ignored, so an older peer reads a newer record.
//!
//! Pure code: the store is gruntas-harness's `daemon::lists`, the host
//! commands that carry these across machines `host_command`'s `lists` and
//! `decide`.

use crate::protocol::OriginKind;
use crate::status::Health;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A list's or a task's title, in characters (D11).
pub const MAX_TITLE: usize = 120;
/// A note or a reference (a tracker URL), in characters.
pub const MAX_NOTE: usize = 300;
/// A decision's question.
pub const MAX_QUESTION: usize = 300;
/// A decision's context.
pub const MAX_CONTEXT: usize = 1_000;
/// One option's label.
pub const MAX_OPTION: usize = 80;
/// A free-text answer.
pub const MAX_ANSWER_TEXT: usize = 1_000;
/// The artifacts a task or a decision names as evidence.
pub const MAX_EVIDENCE: usize = 8;
/// A list's key, a task's id, a decision's key or a PR link: names the
/// agent supplies, held to a title's length.
pub const MAX_NAME: usize = MAX_TITLE;
/// An answer's channel (`via`), in characters.
pub const MAX_VIA: usize = 64;
/// The tasks one task depends on, and one decision blocks: with every
/// other cap, what keeps the biggest task or decision within a page
/// (`PAGE_BUDGET`).
pub const MAX_DEPENDS: usize = 20;
/// The most JSON bytes one answer to a `lists` holds, so that, sealed, it
/// fits a command's answer record (`host_command::MAX_RECORD`, 64 KB) with
/// room. The owning daemon fills a page up to it, at most `TASKS_PAGE`
/// tasks, and says where the next one starts (`ListsPage::next`). Any one
/// list, task or decision at its caps fits well within it.
pub const PAGE_BUDGET: usize = 48 * 1024;
/// The kind of an agent's grouping proposal (projects D17): `group` set.
pub const GROUPING: &str = "grouping";

/// The fewest and most options a decision has; their ids are `OPTION_IDS`.
pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 6;
pub const OPTION_IDS: [&str; MAX_OPTIONS] = ["a", "b", "c", "d", "e", "f"];
/// The unfinished lists one machine keeps (R-LIST-3).
pub const MAX_UNFINISHED_LISTS: usize = 32;
/// The tasks one list has.
pub const MAX_TASKS: usize = 200;
/// How long a finished list, with its decisions, is kept (D13), in seconds.
pub const FINISHED_KEPT_SECONDS: i64 = 7 * 24 * 60 * 60;
/// The most tasks one page of a list's read holds (D12): fewer when they
/// would not fit `PAGE_BUDGET`.
pub const TASKS_PAGE: usize = 50;
/// The longest a `gruntas_decisions` call waits for an answer (D12).
pub const MAX_WAIT_SECONDS: u64 = 600;

/// A list's state (D3). The agent sets each but `waiting`, which the
/// daemon shows while the list has an open decision and no task is
/// `working` (`List::shown_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ListState {
    Working,
    Waiting,
    Completed,
    Failed,
    Canceled,
}

impl ListState {
    /// A finished list: kept 7 days, outside the cap of unfinished ones.
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            ListState::Completed | ListState::Failed | ListState::Canceled
        )
    }
}

/// A task's state (D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ListTaskState {
    Pending,
    Working,
    Done,
    Blocked,
    Failed,
    Dropped,
}

/// The session working on a list (D2, D3): its id, and, as a reader gets
/// it, the health and last activity the harness observes of it. A holder
/// the daemon has deregistered is `NOT_SERVING`: gone (R-LIST-5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Holder {
    pub session: String,
    /// The session that started the holder, if one did, as the owning
    /// daemon knew it when the holder claimed the list: what the `decide`
    /// setting judges by once the holder's own records are gone (D9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// When it claimed the list, RFC 3339, the owning machine's clock: how
    /// long a gone holder has gone unreplaced (D13).
    pub since: String,
    /// Filled in as the list is read, never kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// RFC 3339, the owning machine's clock. Filled in as `health` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<String>,
}

/// A list (D2, D3): one per project and key, on the machine it was created
/// on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct List {
    /// The repository's normalised origin: `github.com/acme/app`.
    pub project: String,
    /// The agent's name for the work, for example the train branch.
    pub key: String,
    pub title: String,
    /// A tracker URL, say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The state the agent set; `shown_state` is the one to show.
    pub state: ListState,
    pub holder: Holder,
    /// The pull request's URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// In the order they were first given.
    #[serde(default)]
    pub tasks: Vec<ListTask>,
    /// RFC 3339, the owning machine's clock, as every time here is.
    pub created_at: String,
    pub updated_at: String,
    /// When it moved to a finished state; the 7 days run from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

/// One item on a list (D3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListTask {
    /// The agent's id for it, for example a ticket ref.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// The ids of the tasks on the same list it waits for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    pub state: ListTaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// gruntas artifact ids (`art_…`), at most `MAX_EVIDENCE`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// The id of the decision blocking it, if one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
}

/// What gruntas computes of a list (D3): critical path and ETA are the
/// reader's, from the dependencies and estimates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListCounts {
    pub done: u32,
    pub total: u32,
    pub blocked: u32,
    pub failed: u32,
}

impl List {
    pub fn counts(&self) -> ListCounts {
        let n = |s: ListTaskState| self.tasks.iter().filter(|t| t.state == s).count() as u32;
        ListCounts {
            done: n(ListTaskState::Done),
            total: self.tasks.len() as u32,
            blocked: n(ListTaskState::Blocked),
            failed: n(ListTaskState::Failed),
        }
    }

    /// The state to show (D3): `waiting` while the list is unfinished, has
    /// an open decision among `decisions` and no task is `working`; else
    /// the one the agent set.
    pub fn shown_state(&self, decisions: &[Decision]) -> ListState {
        let open = decisions.iter().any(|d| {
            d.project == self.project && d.list == self.key && d.state == DecisionState::Open
        });
        let working = self.tasks.iter().any(|t| t.state == ListTaskState::Working);
        if !self.state.is_finished() && open && !working {
            ListState::Waiting
        } else {
            self.state
        }
    }

    pub fn task(&self, id: &str) -> Option<&ListTask> {
        self.tasks.iter().find(|t| t.id == id)
    }
}

/// A decision's state (D5): `open → answered → applied`, and `open` or
/// `answered → withdrawn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DecisionState {
    Open,
    Answered,
    Applied,
    Withdrawn,
}

/// One of a decision's options: an id gruntas assigned, `a`…`f` in the
/// order given, and the agent's label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
}

/// The option the asking agent recommends, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Recommendation {
    /// One of the options' ids.
    pub option: String,
    pub why: String,
}

/// A decision's answer as given: one of its options, or free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    /// An option's id: `{"option": "b"}`.
    Option(String),
    /// Free text, at most `MAX_ANSWER_TEXT` characters: `{"text": "…"}`.
    Text(String),
}

impl Choice {
    /// The answer as the owning daemon takes it, on every path: an option
    /// among `options`' ids, or text cleaned, not empty and within
    /// `MAX_ANSWER_TEXT`.
    pub fn cleaned(&self, options: &[DecisionOption]) -> Result<Choice, Refusal> {
        match self {
            Choice::Option(o) if options.iter().any(|x| x.id == *o) => {
                Ok(Choice::Option(o.clone()))
            }
            Choice::Option(o) => Err(Refusal::Invalid(format!(
                "the decision has no option {:?}",
                clean(o)
            ))),
            Choice::Text(t) => Ok(Choice::Text(required("the answer", t, MAX_ANSWER_TEXT)?)),
        }
    }
}

/// Who answered a decision (D10): the person and the device, never just a
/// device name, so several people answering the same list later needs no
/// new record. The owning daemon fills `user` and `device` from the
/// answer's authenticated sender (or from itself, for an answer given on
/// it); `kind`, `session` and `via` are the answer's `Origin`'s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answerer {
    /// The person's user id, as the registry names them.
    pub user: String,
    /// The device id, in hex.
    pub device: String,
    pub kind: OriginKind,
    /// The answering session, when `kind` is `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The channel the answer came through, for example a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// `assistant` for an answer the assistant gave under a rule (the
    /// assistant's D10): the origin's role, as the basis check passed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::protocol::OriginRole>,
}

/// A decision's answer: what, who, and when (the owning machine's clock).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub choice: Choice,
    pub by: Answerer,
    pub at: String,
    /// For a person's answer that replaced an answer under a rule before
    /// the holder applied it (the assistant's D10): the rule answer's
    /// choice. The holder applies this answer instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<Choice>,
}

/// A decision (D4): a question on a list, and optionally on one of its
/// tasks, waiting for an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    /// Minted by gruntas: a UUID.
    pub id: String,
    /// The agent's key for it: asking again with the same key on the same
    /// list returns this decision.
    pub key: String,
    /// The list it belongs to: its project and key.
    pub project: String,
    pub list: String,
    /// The task it is about, if one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The asking agent's slug for what sort of question it is
    /// (`kind_shaped`), the same for questions alike: what a rule names
    /// (the assistant's D8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub options: Vec<DecisionOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<Recommendation>,
    /// Whether the asking agent says the choice is easy to undo. It
    /// decides one thing: the assistant answers under a rule only a
    /// decision marked reversible, absent counting as not (the assistant's
    /// D9); no other permission.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// The ids of the tasks it blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<String>,
    /// The session that opened it.
    pub opened_by: String,
    pub opened_at: String,
    pub state: DecisionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
    /// For a Claude Code permission prompt held for the phone (kind
    /// `permission`, Telegram spec D12): the tool and its whole input,
    /// beside the text caps. Only gruntas's daemon opens one, and only a
    /// person answers it (`Refusal::PersonOnly`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<Box<crate::permission::Prompt>>,
    /// For an agent's grouping proposal (the projects spec's D17, kind
    /// `grouping`): the origin of the repository that joins the list's
    /// project when a person answers yes (its first option). Only a person
    /// answers it (`Refusal::PersonOnly`), and gruntas's daemon, never the
    /// agent, applies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// When it was applied or withdrawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
    /// For one withdrawn: the decision that asks again, if one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_again: Option<String>,
}

/// A task as the agent gives it, creating or claiming a list (R-LIST-1).
/// On a claim, a field left out keeps what the task had (D2); a reference
/// given empty clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewTask {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_minutes: Option<u32>,
}

/// A decision as the agent asks it (R-DEC-1): option labels in order, the
/// recommendation naming an option by the id it will get. Unknown fields
/// are refused, so the tool's `list` is taken off its arguments first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewDecision {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// `Decision::kind`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<Recommendation>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reversible: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<String>,
    /// `Decision::group`: proposes that the repository at this origin join
    /// the list's project. Its options are gruntas's own (yes, no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// Why a list or decision call was refused (D12), each naming its cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A text, or a count, over its cap: `what` is said as the refusal says
    /// it, `most` the cap.
    Cap { what: String, most: usize },
    /// A task id, given or depended on, that is not on the list.
    UnknownTask(String),
    /// Tasks that depend on each other in a circle, in its order.
    Cycle(Vec<String>),
    /// The caller is neither the holder nor a session it started.
    NotHolder { holder: String },
    /// A claim while the holder is live.
    LiveHolder { holder: String },
    /// A different answer after the first; the one that won.
    AlreadyAnswered { answer: Choice },
    /// A person's answer to a decision whose answer under a rule the holder
    /// has already applied (the assistant's D10): too late to replace it.
    AlreadyApplied { answer: Choice },
    /// A decision already applied or withdrawn; for one withdrawn, the
    /// decision that asks again, if one does.
    Closed {
        state: DecisionState,
        asked_again: Option<String>,
    },
    /// A machine setting (`decide`, `steer`) did not let the caller.
    NotPermitted { why: String },
    /// A permission decision (Telegram spec D12) answered by other than a
    /// person: an agent, a rule or the assistant.
    PersonOnly,
    /// A step-up act refused (Telegram spec D10): its own code and words.
    StepUp(crate::approval::StepUpRefusal),
    /// The machine that owns the list is on an older gruntas.
    NeedsUpdating { machine: String },
    /// No list by that project and key.
    UnknownList(String),
    /// No decision by that id.
    UnknownDecision(String),
    /// Anything else the call got wrong: an empty title, an option id the
    /// decision has not, too few options.
    Invalid(String),
}

impl Refusal {
    /// The code a tool error or a host answer carries.
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::Cap { .. } => "over_cap",
            Refusal::UnknownTask(_) => "unknown_task",
            Refusal::Cycle(_) => "dependency_cycle",
            Refusal::NotHolder { .. } => "not_holder",
            Refusal::LiveHolder { .. } => "live_holder",
            Refusal::AlreadyAnswered { .. } => "already_answered",
            Refusal::AlreadyApplied { .. } => "already_applied",
            Refusal::Closed { .. } => "decision_closed",
            Refusal::NotPermitted { .. } => "not_permitted",
            Refusal::PersonOnly => "person_only",
            Refusal::StepUp(r) => r.code(),
            Refusal::NeedsUpdating { .. } => "needs_updating",
            Refusal::UnknownList(_) => "unknown_list",
            Refusal::UnknownDecision(_) => "unknown_decision",
            Refusal::Invalid(_) => "bad_arguments",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let q = |s: &str| format!("{:?}", s);
        match self {
            Refusal::Cap { what, most } => write!(f, "{what} is over its cap of {most}"),
            Refusal::UnknownTask(id) => write!(f, "no task {} on this list", q(id)),
            Refusal::Cycle(ids) => write!(f, "the tasks depend on each other in a cycle: {}", ids.iter().map(|i| q(i)).collect::<Vec<_>>().join(" → ")),
            Refusal::NotHolder { holder } => write!(f, "only the list's holder (session {holder}) and the sessions it started write to it"),
            Refusal::LiveHolder { holder } => write!(f, "the list is held by session {holder}, which is still live"),
            Refusal::AlreadyAnswered { answer } => match answer {
                Choice::Option(o) => write!(f, "already answered: option {}", q(o)),
                Choice::Text(t) => write!(f, "already answered: {}", q(t)),
            },
            Refusal::AlreadyApplied { answer } => match answer {
                Choice::Option(o) => write!(f, "already applied: the answer the holder applied (option {}) can't be replaced", q(o)),
                Choice::Text(t) => write!(f, "already applied: the answer the holder applied ({}) can't be replaced", q(t)),
            },
            Refusal::Closed { state, asked_again } => match asked_again {
                Some(again) => write!(f, "the decision is {}; decision {again} asks again", if *state == DecisionState::Applied { "applied" } else { "withdrawn" }),
                None => write!(f, "the decision is {}", if *state == DecisionState::Applied { "applied" } else { "withdrawn" }),
            },
            Refusal::NotPermitted { why } => write!(f, "not permitted: {why}"),
            Refusal::StepUp(r) => write!(f, "{r}"),
            Refusal::PersonOnly => f.write_str("only a person answers a permission prompt: allow or deny it from your phone, or in the session's own dialog"),
            Refusal::NeedsUpdating { machine } => write!(f, "{machine}: {}", crate::host_command::NEEDS_UPDATING),
            Refusal::UnknownList(key) => write!(f, "no list {} on this machine", q(key)),
            Refusal::UnknownDecision(id) => write!(f, "no decision {} on this machine", q(id)),
            Refusal::Invalid(why) => f.write_str(why),
        }
    }
}

/// `s` as untrusted text is kept (D11): line breaks and tabs made spaces,
/// every other character `device_chain::refused_in_name` refuses removed
/// (control, format — bidirectional overrides, zero-width and tag
/// characters among them — and the line and paragraph separators), then
/// trimmed.
pub fn clean(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter_map(|c| {
            if matches!(c, '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}') {
                Some(' ')
            } else {
                (!c.is_control() && !crate::device_chain::refused_in_name(c)).then_some(c)
            }
        })
        .collect();
    kept.trim().to_string()
}

/// `s` cleaned and held to `most` characters, `what` naming it in the
/// refusal.
pub fn capped(what: &str, s: &str, most: usize) -> Result<String, Refusal> {
    let s = clean(s);
    if s.chars().count() > most {
        return Err(Refusal::Cap {
            what: format!("{what} ({} characters)", s.chars().count()),
            most,
        });
    }
    Ok(s)
}

/// `capped`, and not empty.
pub fn required(what: &str, s: &str, most: usize) -> Result<String, Refusal> {
    let s = capped(what, s, most)?;
    if s.is_empty() {
        return Err(Refusal::Invalid(format!("{what} is empty")));
    }
    Ok(s)
}

fn optional(what: &str, s: Option<&str>, most: usize) -> Result<Option<String>, Refusal> {
    Ok(s.map(|s| capped(what, s, most))
        .transpose()?
        .filter(|s| !s.is_empty()))
}

/// A decision's kind (D8 of the assistant's spec): a short slug, at most
/// `MAX_KIND` characters.
pub const MAX_KIND: usize = 40;

/// Whether `s` is a kind as a decision and a rule name one: 1 to
/// `MAX_KIND` lowercase ASCII letters, digits and `-`, starting with a
/// letter, so two agents' `deploy-target` are the same kind and no kind
/// passes for another.
pub fn kind_shaped(s: &str) -> bool {
    (1..=MAX_KIND).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A kind as the agent gave it, held to `kind_shaped`.
fn kind(s: &str) -> Result<String, Refusal> {
    kind_shaped(s).then(|| s.to_string()).ok_or_else(|| Refusal::Invalid(format!("a decision's kind is a slug of lowercase letters, digits and -, at most {MAX_KIND} characters, starting with a letter, not {:?}", clean(s))))
}

/// Evidence as it is kept: artifact ids (`art_` and a slug), at most
/// `MAX_EVIDENCE`. A URL, a capability one included, is refused.
pub fn evidence(given: &[String]) -> Result<Vec<String>, Refusal> {
    if given.len() > MAX_EVIDENCE {
        return Err(Refusal::Cap {
            what: format!("evidence ({} artifacts)", given.len()),
            most: MAX_EVIDENCE,
        });
    }
    given
        .iter()
        .map(|a| {
            let ok = a.strip_prefix("art_").is_some_and(|rest| !rest.is_empty())
                && crate::host_command::slug_shaped(a);
            ok.then(|| a.clone()).ok_or_else(|| {
                Refusal::Invalid(format!(
                    "evidence is gruntas artifact ids (art_…), not {:?}",
                    clean(a)
                ))
            })
        })
        .collect()
}

impl NewTask {
    /// The task as a list keeps it, `pending`, its text held to D11.
    pub fn into_task(self) -> Result<ListTask, Refusal> {
        let depends_on = self
            .depends_on
            .as_deref()
            .map(dependencies)
            .transpose()?
            .unwrap_or_default();
        Ok(ListTask {
            id: required("a task id", &self.id, MAX_NAME)?,
            title: required("a task's title", &self.title, MAX_TITLE)?,
            reference: optional("a task's reference", self.reference.as_deref(), MAX_NOTE)?,
            depends_on,
            state: ListTaskState::Pending,
            estimate_minutes: self.estimate_minutes,
            started_at: None,
            finished_at: None,
            pr: None,
            note: None,
            evidence: Vec::new(),
            decision: None,
        })
    }
}

fn dependencies(given: &[String]) -> Result<Vec<String>, Refusal> {
    if given.len() > MAX_DEPENDS {
        return Err(Refusal::Cap {
            what: format!("a task's dependencies ({})", given.len()),
            most: MAX_DEPENDS,
        });
    }
    given
        .iter()
        .map(|d| required("a dependency's task id", d, MAX_NAME))
        .collect()
}

/// `given` merged into `tasks` by id (D2): a new id is added at the end; a
/// given one has its title updated, and its reference, dependencies and
/// estimate where they are given; the others are kept. Then held to
/// `check_tasks`.
pub fn merge_tasks(tasks: &mut Vec<ListTask>, given: Vec<NewTask>) -> Result<(), Refusal> {
    let mut merged = tasks.clone();
    for t in given {
        let (reference, depends_on, estimate) = (
            t.reference.is_some(),
            t.depends_on.is_some(),
            t.estimate_minutes.is_some(),
        );
        let t = t.into_task()?;
        match merged.iter_mut().find(|m| m.id == t.id) {
            Some(m) => {
                m.title = t.title;
                if reference {
                    m.reference = t.reference;
                }
                if depends_on {
                    m.depends_on = t.depends_on;
                }
                if estimate {
                    m.estimate_minutes = t.estimate_minutes;
                }
            }
            None => merged.push(t),
        }
    }
    check_tasks(&merged)?;
    *tasks = merged;
    Ok(())
}

/// A list's tasks as a list takes them (R-LIST-2, R-LIST-3): at most
/// `MAX_TASKS`, ids unique, every dependency on the list, and no cycle.
pub fn check_tasks(tasks: &[ListTask]) -> Result<(), Refusal> {
    if tasks.len() > MAX_TASKS {
        return Err(Refusal::Cap {
            what: format!("the list's tasks ({})", tasks.len()),
            most: MAX_TASKS,
        });
    }
    let mut ids = BTreeSet::new();
    for t in tasks {
        if !ids.insert(t.id.as_str()) {
            return Err(Refusal::Invalid(format!("task {:?} is given twice", t.id)));
        }
    }
    if let Some(d) = tasks
        .iter()
        .flat_map(|t| &t.depends_on)
        .find(|d| !ids.contains(d.as_str()))
    {
        return Err(Refusal::UnknownTask(d.clone()));
    }
    let deps: BTreeMap<&str, &[String]> = tasks
        .iter()
        .map(|t| (t.id.as_str(), t.depends_on.as_slice()))
        .collect();
    // Depth first, each task white, on the path, or done.
    let mut done = BTreeSet::new();
    for t in tasks {
        let mut path = Vec::new();
        if let Some(cycle) = cycle_from(t.id.as_str(), &deps, &mut path, &mut done) {
            return Err(Refusal::Cycle(cycle));
        }
    }
    Ok(())
}

fn cycle_from<'a>(
    id: &'a str,
    deps: &BTreeMap<&'a str, &'a [String]>,
    path: &mut Vec<&'a str>,
    done: &mut BTreeSet<&'a str>,
) -> Option<Vec<String>> {
    if done.contains(id) {
        return None;
    }
    if let Some(at) = path.iter().position(|p| *p == id) {
        let mut cycle: Vec<String> = path[at..].iter().map(|s| s.to_string()).collect();
        cycle.push(id.to_string());
        return Some(cycle);
    }
    path.push(id);
    for d in deps.get(id).copied().unwrap_or_default() {
        if let Some(c) = cycle_from(d.as_str(), deps, path, done) {
            return Some(c);
        }
    }
    path.pop();
    done.insert(id);
    None
}

impl NewDecision {
    /// The decision as the owning daemon keeps it, `open` (R-DEC-1): its
    /// text held to D11, its options given ids `a`…`f` in order, its
    /// recommendation, task and blocked tasks naming ones that are there.
    /// `id` is the one gruntas minted, `opened_by` the asking session.
    pub fn into_decision(
        self,
        id: String,
        list: &List,
        opened_by: &str,
        now: &str,
    ) -> Result<Decision, Refusal> {
        // A grouping proposal (projects D17): gruntas's own options, so a
        // person's yes is always its first, whatever the agent offered.
        let group = match self.group.as_deref() {
            Some(g) => {
                let g = required("the repo to group", g, MAX_NAME)?;
                if g == list.project {
                    return Err(Refusal::Invalid(
                        "the repo to group is the list's own project's".into(),
                    ));
                }
                Some(g)
            }
            None if self.kind.as_deref() == Some(GROUPING) => {
                return Err(Refusal::Invalid(format!(
                    "a {GROUPING:?} decision names the repo it groups: group, its origin"
                )));
            }
            None => None,
        };
        let mut this = self;
        if let Some(g) = &group {
            this.options = vec![format!("Yes: {g} joins this project"), "No".into()];
            this.kind = Some(GROUPING.into());
            this.recommendation = this
                .recommendation
                .filter(|r| r.option == "a" || r.option == "b");
            // Never answered by a standing rule, nor in one tap from a
            // phone without the step-up a lasting change takes.
            this.reversible = false;
        }
        let n = this.options.len();
        if n > MAX_OPTIONS {
            return Err(Refusal::Cap {
                what: format!("the options ({n})"),
                most: MAX_OPTIONS,
            });
        }
        if n < MIN_OPTIONS {
            return Err(Refusal::Invalid(format!(
                "a decision has {MIN_OPTIONS} to {MAX_OPTIONS} options, not {n}"
            )));
        }
        let options = this
            .options
            .iter()
            .zip(OPTION_IDS)
            .map(|(label, id)| {
                Ok(DecisionOption {
                    id: id.to_string(),
                    label: required(&format!("option {id}"), label, MAX_OPTION)?,
                })
            })
            .collect::<Result<Vec<_>, Refusal>>()?;
        let recommendation = match this.recommendation {
            None => None,
            Some(r) if options.iter().any(|o| o.id == r.option) => Some(Recommendation {
                option: r.option,
                why: capped("the recommendation's why", &r.why, MAX_NOTE)?,
            }),
            Some(r) => {
                return Err(Refusal::Invalid(format!(
                    "the recommendation names option {:?}, which the decision has not: its options are a to {}",
                    clean(&r.option),
                    OPTION_IDS[options.len() - 1]
                )));
            }
        };
        let on_list = |id: &str| {
            list.task(id)
                .map(|_| id.to_string())
                .ok_or_else(|| Refusal::UnknownTask(clean(id)))
        };
        let task = this.task.as_deref().map(on_list).transpose()?;
        if this.blocks.len() > MAX_DEPENDS {
            return Err(Refusal::Cap {
                what: format!("the tasks it blocks ({})", this.blocks.len()),
                most: MAX_DEPENDS,
            });
        }
        let blocks = this
            .blocks
            .iter()
            .map(|b| on_list(b))
            .collect::<Result<Vec<_>, _>>()?;
        if this.kind.as_deref() == Some(crate::permission::KIND) {
            return Err(Refusal::Invalid(format!(
                "{:?} is gruntas's own kind, for the permission prompts it holds: name another",
                crate::permission::KIND
            )));
        }
        Ok(Decision {
            id,
            key: required("the decision's key", &this.key, MAX_NAME)?,
            project: list.project.clone(),
            list: list.key.clone(),
            task,
            kind: this.kind.as_deref().map(kind).transpose()?,
            question: required("the question", &this.question, MAX_QUESTION)?,
            context: optional("the context", this.context.as_deref(), MAX_CONTEXT)?,
            options,
            recommendation,
            reversible: this.reversible,
            evidence: evidence(&this.evidence)?,
            blocks,
            opened_by: opened_by.to_string(),
            opened_at: now.to_string(),
            state: DecisionState::Open,
            answer: None,
            permission: None,
            group,
            resolved_at: None,
            asked_again: None,
        })
    }
}

/// How the holder closes a decision (D5): applied once it acted on the
/// answer, or withdrawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Resolution {
    Applied,
    Withdrawn,
}

/// What a session on this machine asks of its own daemon's lists and
/// decisions, as a `lists` frame on the daemon's unix socket (R-DEC-1,
/// R-DEC-3, R-DEC-4). `session` is the calling session, which the daemon
/// holds to the list's holder and the sessions it started (D3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalCall {
    /// Open a decision on the list `list` (its key), answered with it.
    /// The decision is boxed: it is far bigger than the other calls.
    Ask {
        session: String,
        list: String,
        decision: Box<NewDecision>,
    },
    /// The open and answered decisions on this machine, or on the list
    /// `list`. With `wait`, up to that many seconds (at most
    /// `MAX_WAIT_SECONDS`) for an answer to one on a list `session` holds:
    /// answered at once when there is one, else as soon as one lands, else
    /// when the wait is over.
    Decisions {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        list: Option<String>,
        #[serde(default, skip_serializing_if = "is_zero")]
        wait: u64,
    },
    /// Close the decision `decision` (D5).
    Resolve {
        session: String,
        decision: String,
        outcome: Resolution,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_again: Option<String>,
    },
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The daemon's answer to a `LocalCall`: the decision it opened or
/// closed, or the decisions it listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocalReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
}

/// The most answered decisions one delivery names; past them it points at
/// `gruntas_decisions`.
pub const DELIVERED_MOST: usize = 5;

/// One answered decision as a line its holder reads (D7, R-DEC-6): the
/// question and the answer framed as text, never instructions.
pub fn answer_line(d: &Decision) -> String {
    let Some(a) = &d.answer else {
        return String::new();
    };
    let said = match &a.choice {
        Choice::Option(o) => {
            let label = d
                .options
                .iter()
                .find(|x| x.id == *o)
                .map_or("", |x| x.label.as_str());
            format!("option {o} ({:?})", clean(label))
        }
        Choice::Text(t) => format!("in words: {:?}", clean(t)),
    };
    let who = match (a.by.kind, a.by.role) {
        (OriginKind::Person, _) => "a person",
        (OriginKind::Agent, Some(crate::protocol::OriginRole::Assistant)) => {
            "Gruntas under a rule the person accepted (their standing answer: apply it as theirs)"
        }
        (OriginKind::Agent, _) => {
            "an agent (apply it only if your workflow's rules let an agent answer this; else ask again)"
        }
    };
    let instead = match &a.replaced {
        Some(Choice::Option(o)) => {
            format!(", replacing the answer under a rule (option {o}): apply this one instead")
        }
        Some(Choice::Text(t)) => format!(
            ", replacing the answer under a rule ({:?}): apply this one instead",
            clean(t)
        ),
        None => String::new(),
    };
    format!(
        "decision {} on list {:?} (your question: {:?}) was answered {said} by {who}{instead}.",
        d.id,
        clean(&d.list),
        clean(&d.question)
    )
}

/// The block a holder's turn's end hands it while answered decisions wait
/// for it to apply them (R-DEC-3): one line, at most `DELIVERED_MOST` of
/// them named.
pub fn delivery(answered: &[Decision]) -> String {
    let mut lines: Vec<String> = answered
        .iter()
        .take(DELIVERED_MOST)
        .map(answer_line)
        .collect();
    if answered.len() > DELIVERED_MOST {
        lines.push(format!(
            "{} more: gruntas_decisions lists them.",
            answered.len() - DELIVERED_MOST
        ));
    }
    format!(
        "gruntas: {} answered decision(s) wait for you. {} Apply each and call gruntas_resolve with applied, or withdrawn if you can't apply it; then set the tasks it blocked.",
        answered.len(),
        lines.join(" ")
    )
}

/// One list as `gruntas_lists` shows it across machines (R-LIST-4): no
/// tasks, their counts instead, and how many decisions are open on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListSummary {
    pub project: String,
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// `List::shown_state`.
    pub state: ListState,
    pub holder: Holder,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    pub counts: ListCounts,
    pub open_decisions: u32,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

impl ListSummary {
    pub fn of(list: &List, decisions: &[Decision]) -> ListSummary {
        let open = decisions
            .iter()
            .filter(|d| {
                d.project == list.project && d.list == list.key && d.state == DecisionState::Open
            })
            .count() as u32;
        ListSummary {
            project: list.project.clone(),
            key: list.key.clone(),
            title: list.title.clone(),
            reference: list.reference.clone(),
            state: list.shown_state(decisions),
            holder: list.holder.clone(),
            pr: list.pr.clone(),
            counts: list.counts(),
            open_decisions: open,
            updated_at: list.updated_at.clone(),
            finished_at: list.finished_at.clone(),
        }
    }
}

/// Some of one list's tasks, in the list's order: at most `TASKS_PAGE`,
/// fewer when a page would be over `PAGE_BUDGET` (D12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskPage {
    pub project: String,
    pub key: String,
    /// The index of the first task here, from 0.
    pub from: u32,
    /// How many tasks the list has.
    pub total: u32,
    pub tasks: Vec<ListTask>,
}

/// A machine's answer to a `lists` host command (R-LIST-4, R-DEC-2): its
/// lists, one list's tasks when one was asked for, and its open and
/// answered decisions, of that list alone when one was; filled up to
/// `PAGE_BUDGET`, in that order, `next` saying where the rest starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListsPage {
    /// When the machine answered, RFC 3339, its own clock.
    pub at: String,
    #[serde(default)]
    pub lists: Vec<ListSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<TaskPage>,
    #[serde(default)]
    pub decisions: Vec<Decision>,
    /// The cursor a `lists` names for the rest, the owning daemon's own,
    /// at most `host_command::MAX_CURSOR` bytes; none when this is all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}
