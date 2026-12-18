//! Direction (the Direction spec): one daemon action, "start or continue
//! work from a sentence", behind every entrance (D1). The terminal, an MCP
//! tool for any agent, and Telegram are thin adapters over it: a new chat
//! is a new adapter, never a new action. This module is the contract they
//! and the daemon share. It holds no routing and starts nothing.
//!
//! - [`Request`]: the sentence, its [`Entrance`], and an optional reply-to,
//!   project, harness, folder, wait, the answers to earlier questions
//!   ([`Answer`]), an undo ([`Not`]) and who asked ([`Origin`]).
//! - [`Decision`]: what the action did: `started`, `sent` (a message or a
//!   stop, [`Act`]), `stoppedAll`, `asked` (a question of a pinned
//!   [`AskKind`] with its choices) or `refused` (a [`Refusal`]: one short
//!   line and one fix, D18). It rides the machine-to-machine command as
//!   `HostCommand::Direct` and `HostAnswer::Directed` (`host_command`).
//! - [`words`]: the title rule (D7), and the session words and stop words
//!   (D6). Screens say session; work, task, agent and session all mean it.
//! - [`failure`]: the D18 catalog, each failure a [`Refusal`] with exactly
//!   one fix.
//! - [`hooks`]: the shapes and seams the other units build against, each
//!   with a fake in [`fake`]: the held-session record and its store,
//!   routing, naming, starting, the start policy, the question hold, the
//!   PR and outcomes, and the action itself.
//! - [`pi_gate`]: the pi gate's handshake (U04 the gate, U07 the engine).
//! - The announcement field that says a machine routes chats is
//!   `presence::Announcement::routes_chats`, for the person's devices, and
//!   [`RoutesChatsFlag`], the same bit in the clear for the registry
//!   (gruntas/cloud's U12).
//!
//! The action is dark: the daemon's entry (gruntas-harness `sync::direction`)
//! answers `direct` as a host older than it does, `unknown_command`, until
//! U11 installs the real action. No entrance sends it yet.
//!
//! # Wire compatibility
//!
//! The two sides may run different versions, so the shapes grow as the
//! other machine-to-machine commands do: every field past the first is
//! optional and defaults, unknown fields are ignored, and each enum reads a
//! value it does not know as its `Unknown` rather than refusing the whole
//! message. A decision this side cannot read is `Decision::Unknown`, said
//! as "this machine needs updating"; a refusal's code it does not know
//! still carries its own line and fix. A host older than `direct` answers
//! `unknown_command` (`HostAnswer::needs_updating`).
//!
//! Where an unknown value bears on trust, it reads as the narrowest:
//!
//! - an unknown [`Entrance`] (and so an unknown `StartedBy`) is a chat for
//!   every policy purpose: `Entrance::or_narrowest`, `StartedBy::or_narrowest`;
//! - an unknown `Profile` is the chat profile (`Profile::or_narrowest`);
//! - a request whose reply-to, harness, origin, undo or an answer's kind
//!   this side cannot read is refused as needing an update
//!   ([`Request::newer`]), never acted on as if the field were absent: a
//!   reply read as no reply could start new work, a wrong act.
//!
//! # Screens (D19)
//!
//! No ids, paths, accounts or models on any screen. A decision carries the
//! session's id for the entrance's own use (a reply, an attach, an undo),
//! never to show. The machine is named only in the terminal's after-line,
//! or when the work is queued, cloning, or the machine is asleep.

pub mod failure;
pub mod fake;
pub mod hooks;
pub mod pi_gate;
pub mod words;

pub use failure::{Failure, Fix, Refusal};
pub use hooks::{
    Action, Candidate, End, HeldQuestion, HeldSession, HeldSessions, Named, Namer, Outcome, Outcomes, PolicyAnswer, PolicyAsk, Pr, PrOpener, Profile, QuestionHold, Route, Routed, Router, SessionEnded, StartPolicy, StartedBy, Starter, Turn,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The longest sentence a request carries, in bytes: a steer's.
pub const MAX_SENTENCE: usize = crate::host_command::MAX_STEER_TEXT;
/// The longest folder a request names, in bytes.
pub const MAX_FOLDER: usize = 4096;
/// The longest choice an answer to a question carries, in bytes.
pub const MAX_ANSWER: usize = 1024;
/// The most answers one request carries: a chain of questions (`Where?`,
/// then the Ask-first yes/no) is a handful, never more.
pub const MAX_ANSWERS: usize = 8;
/// The longest chat adapter name an origin carries, in bytes.
pub const MAX_CHAT: usize = 32;

/// Where a sentence came in (D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Entrance {
    /// A person at a terminal (`gruntas`'s own prompt).
    Terminal,
    /// An agent, through the MCP tool.
    Mcp,
    /// A person in a chat (Telegram).
    Chat,
    /// The assistant, on the person's word in a chat.
    Assistant,
    /// One a newer side added, which this side does not know. Read as
    /// `Chat` for every policy purpose (`or_narrowest`): D1's likeliest new
    /// entrance is another unsigned chat, and nothing unsigned widens (D13).
    #[serde(other)]
    Unknown,
}

impl Entrance {
    /// This entrance, or `Chat` for one this side does not know: what every
    /// policy (the start policy, the dial, the profile) reads.
    pub fn or_narrowest(self) -> Entrance {
        match self {
            Entrance::Unknown => Entrance::Chat,
            e => e,
        }
    }

    /// Who a session started from here was started by: a person at a
    /// terminal, an agent, or a chat (the assistant acts on a chat's word;
    /// an unknown entrance is a chat).
    pub fn started_by(self) -> StartedBy {
        match self.or_narrowest() {
            Entrance::Terminal => StartedBy::Terminal,
            Entrance::Mcp => StartedBy::Agent,
            Entrance::Chat | Entrance::Assistant | Entrance::Unknown => StartedBy::Chat,
        }
    }
}

/// The harness a session runs on, named on screens as D6 says: Claude Code,
/// Codex or pi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Harness {
    Claude,
    Codex,
    Pi,
    /// One a newer side added. In a request, refused as needing an update
    /// (`Request::newer`); in a decision, said as "the harness".
    #[serde(other)]
    Unknown,
}

impl Harness {
    /// Its name on a screen (D6).
    pub fn name(self) -> &'static str {
        match self {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Pi => "pi",
            Harness::Unknown => "the harness",
        }
    }
}

/// What a sentence answers, when the entrance knows: a reply, in a chat or
/// a session's own terminal, to one session (D5, rule 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReplyTo {
    Session { session: String },
    /// One a newer side added: the request is refused as needing an update
    /// (`Request::newer`), never read as no reply-to.
    #[serde(other)]
    Unknown,
}

/// Who sent the sentence, for what goes back to them: outcomes to where
/// the work was asked (D14, R-DIR-13), the focus kept per caller (D5, rule
/// 4), and the start policy's "a chat-started session starts no further
/// work" (D13). Copied into the `HeldSession` a start makes and into each
/// `PolicyAsk`. Asserted by the sending device, as `entrance` is: never a
/// reason to widen anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Origin {
    /// An agent, from inside the session `session` (the MCP caller).
    Session { session: String },
    /// A chat message: the chat adapter (`telegram`) and the message's id
    /// there, which outcomes reply to.
    Chat { chat: String, message: i64 },
    /// One a newer side added: refused as needing an update.
    #[serde(other)]
    Unknown,
}

/// The kinds of question the action asks (D3, D5, D11): pinned, so every
/// entrance renders and answers them alike, and an agent answers each with
/// a flag and is never blocked.
///
/// | Kind | Asks | Choices (ids) | Terminal flag |
/// |---|---|---|---|
/// | `confirmStart` | Ask first's yes/no before a start (D3) | [`choice::YES`], [`choice::NO`], and from the fifth start [`choice::ALWAYS`] | `--yes` |
/// | `project` | `Where?` (D5, rule 7) | a project's name each | `--project <name>` |
/// | `session` | a pick-one of sessions (D7), and R-DIR-14's one-tap confirm of a named one | a session's id each | `--session <words>` |
/// | `newOrReply` | `New work, or a reply to "<title>"?` (D5, rule 6) | [`choice::NEW`], [`choice::REPLY`] | `--session <words>` replies; U05 names the flag for new |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AskKind {
    ConfirmStart,
    Project,
    Session,
    NewOrReply,
    /// One a newer side added. An entrance asked one says "this machine
    /// needs updating"; a request answering one is refused as needing an
    /// update.
    #[serde(other)]
    Unknown,
}

/// The choice ids the pinned questions use.
pub mod choice {
    /// `confirmStart`: start it.
    pub const YES: &str = "yes";
    /// `confirmStart`: do not.
    pub const NO: &str = "no";
    /// `confirmStart`, at a terminal from the fifth start (D3): start it,
    /// and Go ahead from now on. Never offered to an agent or a chat.
    pub const ALWAYS: &str = "always";
    /// `newOrReply`: new work.
    pub const NEW: &str = "new";
    /// `newOrReply`: a reply to the session the question names.
    pub const REPLY: &str = "reply";
}

/// The person's answer to one of a decision's questions (`Decision::Asked`):
/// its kind, and the `id` of the choice picked, or what they wrote when it
/// offered none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub kind: AskKind,
    pub choice: String,
}

/// An undo (D12): `[Wrong place]` after a start, `[Not that one]` after a
/// message. The action stops `session` when this sentence started it, or
/// withdraws the message when the session has not read it yet (a message
/// already read stays read), then routes the sentence again with `session`
/// excluded, and asks: it never acts again on an undo without a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Not {
    pub session: String,
}

/// The action's one input (D1): start or continue work from `sentence`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// The person's (or agent's) own words, as typed: the new session's
    /// prompt, or the message to the one it continues.
    pub sentence: String,
    /// Read through `Entrance::or_narrowest` by every policy.
    pub entrance: Entrance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyTo>,
    /// A project the entrance already knows, by its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The harness asked for, when one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<Harness>,
    /// The folder the terminal or the agent is in, on the machine the
    /// request is sent to: routing reads the project from it. Never shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Answer once the session's first turn has answered, not as it starts
    /// (`SessionRef::answered`). Local to the entrance's own daemon: a
    /// machine-to-machine answer is awaited for seconds, not a turn, so the
    /// daemon's `direct` entry clears it on a request from another machine,
    /// and the entrance's daemon follows the session itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    /// The answers to the questions earlier decisions asked, in the order
    /// asked: the same sentence sent again with each answer added, so a
    /// chain (`Where?`, then the yes/no) asks nothing twice. One per kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    /// An undo (D12): ask again, excluding this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not: Option<Not>,
    /// Who sent it, for outcomes, the focus and the start policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

impl Request {
    pub fn new(sentence: impl Into<String>, entrance: Entrance) -> Request {
        Request { sentence: sentence.into(), entrance, reply_to: None, project: None, harness: None, folder: None, wait: false, answers: Vec::new(), not: None, origin: None }
    }

    /// The answer to a question of `kind`, when the request carries one.
    pub fn answer(&self, kind: AskKind) -> Option<&str> {
        self.answers.iter().find(|a| a.kind == kind).map(|a| a.choice.as_str())
    }

    /// What in this request a newer side added that this side cannot read,
    /// and must not act without: a reply-to, harness, origin or answer of
    /// a kind it does not know. A host refuses such a request as needing an
    /// update (`unknown_command`), rather than drop the field and act.
    pub fn newer(&self) -> Option<&'static str> {
        if matches!(self.reply_to, Some(ReplyTo::Unknown)) {
            return Some("this kind of reply");
        }
        if matches!(self.harness, Some(Harness::Unknown)) {
            return Some("this harness");
        }
        if matches!(self.origin, Some(Origin::Unknown)) {
            return Some("where this was sent from");
        }
        if self.answers.iter().any(|a| a.kind == AskKind::Unknown) {
            return Some("this kind of answer");
        }
        None
    }

    /// Why a request does not run as it opens, held to what a host takes:
    /// a sentence empty (nothing printable) or too long, a reply-to, undo
    /// or origin session that is no session id, a project, folder, answer
    /// or origin out of bounds or not printable as given.
    pub fn unfit(&self) -> Option<String> {
        use crate::host_command::session_id_shaped;
        let printable = |s: &str| !s.chars().any(char::is_control);
        let not_id = |s: &str| Some(format!("{:?} is not a session id", s.escape_debug().to_string()));
        if self.sentence.len() > MAX_SENTENCE || crate::lists::clean(&self.sentence).is_empty() {
            return Some(format!("the sentence is empty or longer than {MAX_SENTENCE} bytes"));
        }
        if let Some(ReplyTo::Session { session }) = &self.reply_to
            && !session_id_shaped(session)
        {
            return not_id(session);
        }
        if let Some(Not { session }) = &self.not
            && !session_id_shaped(session)
        {
            return not_id(session);
        }
        match &self.origin {
            Some(Origin::Session { session }) if !session_id_shaped(session) => return not_id(session),
            Some(Origin::Chat { chat, .. }) if chat.is_empty() || chat.len() > MAX_CHAT || !chat.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') => {
                return Some(format!("the chat is not named as a chat adapter is: 1 to {MAX_CHAT} of a-z, 0-9 and -"));
            }
            _ => {}
        }
        if let Some(p) = &self.project
            && (p.is_empty() || p.chars().count() > crate::lists::MAX_NOTE || crate::lists::clean(p) != *p)
        {
            return Some("the project is empty, too long or not printable as given".into());
        }
        if let Some(f) = &self.folder
            && (f.is_empty() || f.len() > MAX_FOLDER || !printable(f))
        {
            return Some(format!("the folder is empty, longer than {MAX_FOLDER} bytes or not printable"));
        }
        if self.answers.len() > MAX_ANSWERS {
            return Some(format!("the request carries more than {MAX_ANSWERS} answers"));
        }
        if self.answers.iter().any(|a| a.choice.is_empty() || a.choice.len() > MAX_ANSWER || !printable(&a.choice)) {
            return Some(format!("an answer is empty, longer than {MAX_ANSWER} bytes or not printable"));
        }
        if self.answers.iter().enumerate().any(|(i, a)| self.answers[..i].iter().any(|b| b.kind == a.kind)) {
            return Some("the request answers one question twice".into());
        }
        None
    }
}

/// Where a session a decision names stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionState {
    /// Running, or waiting on the person.
    #[default]
    Running,
    /// Accepted, waiting on its machine for a free slot (D8): it may be
    /// stopped or undone as a running one is. The machine is named (D19).
    Queued,
    /// Accepted, its machine getting the project's clone first (D8,
    /// onboarding A08). The machine is named (D19).
    Cloning,
    /// One a newer side added: shown as running.
    #[serde(other)]
    Unknown,
}

impl SessionState {
    fn is_running(&self) -> bool {
        *self == SessionState::Running
    }
}

/// What a `sent` decision did to its session (D11, R-DIR-14): the entrance
/// offers `[Not that one]` after a message, `[Stop]`'s undo nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Act {
    /// The sentence went to it as a message.
    #[default]
    Message,
    /// It was stopped. Its worktree and branch are kept (D11).
    Stop,
    /// One a newer side added: the entrance says it was sent, and offers no
    /// undo.
    #[serde(other)]
    Unknown,
}

impl Act {
    fn is_message(&self) -> bool {
        *self == Act::Message
    }
}

/// A session a decision names: what an entrance shows of it, and its id
/// for the entrance's own use, never shown (D19).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionRef {
    /// The session's id: for a reply, an attach or an undo, never a screen.
    pub session: String,
    /// Its title (D7): the one string status, the route line, Telegram,
    /// attach and the PR title all use.
    pub title: String,
    /// The project's name.
    pub project: String,
    #[serde(default = "unknown_harness")]
    pub harness: Harness,
    /// The machine it runs on: named only in the terminal's after-line, or
    /// when `state` is queued or cloning (D19); another entrance leaves it
    /// unsaid otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Running, queued or cloning. Running from a side older than it.
    #[serde(default, skip_serializing_if = "SessionState::is_running")]
    pub state: SessionState,
    /// On `sent`: a message or a stop. Always a message on `started`.
    #[serde(default, skip_serializing_if = "Act::is_message")]
    pub act: Act,
    /// A catalog line said beside the decision (D18), not instead of it:
    /// `failure::queued` when `state` is queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Refusal>,
    /// What the session said as its first turn ended, when the request
    /// waited (`Request::wait`). Filled only by the entrance's own daemon,
    /// never carried from another machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<String>,
}

fn unknown_harness() -> Harness {
    Harness::Unknown
}

/// A question the action asks instead of acting (0 wrong acts): which
/// project, which session, start it or not. Answered by the same request
/// sent again with an `Answer` of its kind added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// What it asks: how an entrance renders it (`[y/N]` or a pick-one) and
    /// which flag answers it.
    pub kind: AskKind,
    /// As the person reads it: "Which project is this for?"
    pub question: String,
    /// The choices, most likely first. None: the person writes the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}

/// One choice a question offers: a session's title or a project's name,
/// never an id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    /// What the answer sends back: never shown.
    pub id: String,
    pub label: String,
    /// What tells two alike labels apart, shown after the label: a
    /// session's project and age ("gruntas · 2 h"). Never an id or a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What `stop --all` did (D11): the sessions gruntas started that it
/// stopped, and how many of the person's own it left running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoppedAll {
    #[serde(default)]
    pub stopped: Vec<SessionRef>,
    /// "+ N of yours left running".
    #[serde(default)]
    pub left_running: u32,
}

/// What the action did (D1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum Decision {
    /// A new session took the sentence: running, or accepted and queued or
    /// cloning (`SessionRef::state`).
    Started(SessionRef),
    /// The sentence went to a session already running: as a message, or
    /// as its stop (`SessionRef::act`).
    Sent(SessionRef),
    /// Every session gruntas started was stopped (D11).
    StoppedAll(StoppedAll),
    /// Nothing was done: a question with its choices.
    Asked(Asked),
    /// Nothing was done: one short line and one fix (D18).
    Refused(Refusal),
    /// One a newer side added: "this machine needs updating".
    #[serde(other)]
    Unknown,
}

impl Decision {
    /// Its kind as the wire says it: `started`, `sent`, `stoppedAll`,
    /// `asked`, `refused`, or `unknown`.
    pub fn kind(&self) -> &'static str {
        match self {
            Decision::Started(_) => "started",
            Decision::Sent(_) => "sent",
            Decision::StoppedAll(_) => "stoppedAll",
            Decision::Asked(_) => "asked",
            Decision::Refused(_) => "refused",
            Decision::Unknown => "unknown",
        }
    }
}

/// The registry's path for [`RoutesChatsFlag`], under `/v1/`, on the key's
/// device: beside the assistant's flag (`/key/device/assistant`, the
/// chat-first Telegram spec's D17), which the registry already reads in
/// the clear to deliver free text to the designated machine.
pub const ROUTES_CHATS_FLAG: &str = "/key/device/routes";

/// A machine saying, in the clear and signed by its device, whether it
/// routes the person's chats (D16; U06 sends it, gruntas/cloud's U12 reads
/// it to hand free text to another online machine when the assistant's is
/// away). Shaped as `chat::AssistantFlag` is, on its own path, so a
/// registry that knows only the assistant's flag is not handed a field it
/// refuses.
///
/// **What it discloses:** one boolean per device, readable by the registry
/// (and so by whoever runs it): that this machine routes chats. Nothing of
/// what it routes. The sealed `presence::Announcement::routes_chats` says
/// the same to the person's devices; this is the only plaintext copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoutesChatsFlag {
    /// The person's opaque account id, as the registry names them.
    pub account: String,
    pub routes: bool,
}

impl RoutesChatsFlag {
    /// Shaped as the assistant's flag is (`chat::AssistantFlag::check`).
    pub fn check(&self) -> Result<(), String> {
        crate::chat::AssistantFlag { account: self.account.clone(), runs: self.routes }.check()
    }
}
