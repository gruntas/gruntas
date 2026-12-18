//! Direction (the Direction spec): one daemon action, "start or continue
//! work from a sentence", behind every entrance (D1). The terminal, an MCP
//! tool for any agent, and Telegram are thin adapters over it: a new chat
//! is a new adapter, never a new action. This module is the contract they
//! and the daemon share. It holds no routing and starts nothing.
//!
//! - [`Request`]: the sentence, its [`Entrance`], and an optional reply-to,
//!   project, harness, folder, wait and answer to an earlier question.
//! - [`Decision`]: what the action did: `started`, `sent`, `asked` (a
//!   question with its choices) or `refused` (a [`Refusal`]: one short line
//!   and one fix, D18). It rides the machine-to-machine command as
//!   `HostCommand::Direct` and `HostAnswer::Directed` (`host_command`).
//! - [`words`]: the title rule (D7), and the session words and stop words
//!   (D6). Screens say session; work, task, agent and session all mean it.
//! - [`failure`]: the D18 catalog, each failure a [`Refusal`] with exactly
//!   one fix.
//! - [`hooks`]: the shapes and seams the other units build against, each
//!   with a fake in [`fake`]:
//!   - `HeldSession`, the record the daemon holds for each session it
//!     started from a sentence;
//!   - `Router` (routing, U02): a request to a `Route` or a question;
//!   - `Namer` (naming, U02): words to one session, a pick-one, or a
//!     question;
//!   - `StartPolicy` (U08, asked by the start path, U03): may this start
//!     or turn run on this machine, and under which `Profile`;
//!   - `QuestionHold` (U09): the start path hands a started session's
//!     question to the daemon instead of holding it itself;
//!   - `EndedListener` and `SessionEnded` (U09 outcomes, U10 the PR): a
//!     session's branch and whether it changed anything;
//!   - `Action`, the action itself (U11 wires the real one).
//! - [`pi_gate`]: the pi gate's handshake (U04 the gate, U07 the engine):
//!   the gate proves itself loaded, asks the daemon's permission check for
//!   each call, and a missing answer refuses.
//! - The announcement field that says a machine routes chats is
//!   `presence::Announcement::routes_chats` (U06, and gruntas/cloud's U12).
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
//! # Screens (D19)
//!
//! No ids, paths, accounts or models on any screen. A decision carries the
//! session's id for the entrance's own use (a reply, an attach), never to
//! show. The machine is named only in the terminal's after-line, or when
//! the work is queued, cloning, or the machine is asleep.

pub mod failure;
pub mod fake;
pub mod hooks;
pub mod pi_gate;
pub mod words;

pub use failure::{Failure, Fix, Refusal};
pub use hooks::{Action, EndedListener, HeldQuestion, HeldSession, Named, Namer, PolicyAnswer, PolicyAsk, Profile, QuestionHold, Route, Routed, Router, SessionEnded, StartPolicy, StartedBy, Turn};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The longest sentence a request carries, in bytes: a steer's.
pub const MAX_SENTENCE: usize = crate::host_command::MAX_STEER_TEXT;
/// The longest folder a request names, in bytes.
pub const MAX_FOLDER: usize = 4096;
/// The longest id or text an answer to a question carries, in bytes.
pub const MAX_ANSWER: usize = 1024;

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
    /// One a newer side added, which this side does not know.
    #[serde(other)]
    Unknown,
}

impl Entrance {
    /// Who a session started from here was started by: a person at a
    /// terminal, an agent, or a chat (the assistant acts on a chat's word).
    pub fn started_by(self) -> StartedBy {
        match self {
            Entrance::Terminal => StartedBy::Terminal,
            Entrance::Mcp => StartedBy::Agent,
            Entrance::Chat | Entrance::Assistant => StartedBy::Chat,
            Entrance::Unknown => StartedBy::Unknown,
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
/// a session's own terminal, to one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReplyTo {
    Session { session: String },
    /// One a newer side added: read as no reply-to.
    #[serde(other)]
    Unknown,
}

/// The person's answer to a decision's question (`Decision::Asked`): the
/// question's `id` and the `id` of the choice picked, or what they wrote
/// when it offered none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub question: String,
    pub choice: String,
}

/// The action's one input (D1): start or continue work from `sentence`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// The person's (or agent's) own words, as typed.
    pub sentence: String,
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
    /// Answer once the session's first turn has answered, not as it starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
    /// The answer to the question an earlier decision asked: the same
    /// sentence sent again with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
}

impl Request {
    pub fn new(sentence: impl Into<String>, entrance: Entrance) -> Request {
        Request { sentence: sentence.into(), entrance, reply_to: None, project: None, harness: None, folder: None, wait: false, answer: None }
    }

    /// Why a request does not run as it opens, held to what a host takes:
    /// a sentence empty or too long, a reply-to that is no session id, a
    /// project, folder or answer out of bounds or not printable as given.
    pub fn unfit(&self) -> Option<String> {
        use crate::host_command::session_id_shaped;
        let printable = |s: &str| !s.chars().any(char::is_control);
        if self.sentence.trim().is_empty() || self.sentence.len() > MAX_SENTENCE {
            return Some(format!("the sentence is empty or longer than {MAX_SENTENCE} bytes"));
        }
        if let Some(ReplyTo::Session { session }) = &self.reply_to
            && !session_id_shaped(session)
        {
            return Some(format!("{:?} is not a session id", session.escape_debug().to_string()));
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
        if let Some(a) = &self.answer
            && [&a.question, &a.choice].iter().any(|s| s.is_empty() || s.len() > MAX_ANSWER || !printable(s))
        {
            return Some(format!("the answer is empty, longer than {MAX_ANSWER} bytes or not printable"));
        }
        None
    }
}

/// A session a decision names: what an entrance shows of it, and its id
/// for the entrance's own use, never shown (D19).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionRef {
    /// The session's id: for a reply or an attach, never a screen.
    pub session: String,
    /// Its title (D7): the one string status, the route line, Telegram,
    /// attach and the PR title all use.
    pub title: String,
    /// The project's name.
    pub project: String,
    #[serde(default = "unknown_harness")]
    pub harness: Harness,
    /// The machine it runs on: named only in the terminal's after-line
    /// (D19), so another entrance leaves it unsaid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

fn unknown_harness() -> Harness {
    Harness::Unknown
}

/// A question the action asks instead of acting (0 wrong acts): which
/// project, which session. Answered by the same request sent again with
/// an `Answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    /// What the answer names.
    pub id: String,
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
}

/// What the action did (D1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum Decision {
    /// A new session started on the sentence.
    Started(SessionRef),
    /// The sentence went to a session already running.
    Sent(SessionRef),
    /// Nothing was done: a question with its choices.
    Asked(Asked),
    /// Nothing was done: one short line and one fix (D18).
    Refused(Refusal),
    /// One a newer side added: "this machine needs updating".
    #[serde(other)]
    Unknown,
}

impl Decision {
    /// Its kind as the wire says it: `started`, `sent`, `asked`,
    /// `refused`, or `unknown`.
    pub fn kind(&self) -> &'static str {
        match self {
            Decision::Started(_) => "started",
            Decision::Sent(_) => "sent",
            Decision::Asked(_) => "asked",
            Decision::Refused(_) => "refused",
            Decision::Unknown => "unknown",
        }
    }
}
