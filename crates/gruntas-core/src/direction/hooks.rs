//! The shapes and seams the Direction units build against in parallel.
//! Each trait has a fake in `direction::fake` that a unit's tests use
//! until the unit that implements it lands; `tests/direction_pending.rs`
//! holds each unit's pending test at its seam.
//!
//! | Hook | Implemented by | Called by |
//! |---|---|---|
//! | [`HeldSession`] | the daemon (U03 writes it) | status, attach, Telegram, the PR |
//! | [`Router`] | U02 | the action (U11) |
//! | [`Namer`] | U02 | the router, the entrances |
//! | [`StartPolicy`] | U08 | the start path (U03), each turn |
//! | [`QuestionHold`] | U09 | the start path (U03) |
//! | [`EndedListener`] | U09 outcomes, U10 the PR | the daemon, as a session ends |
//! | [`Action`] | U11 | the daemon's `direct` entry |
//!
//! The pi gate's handshake is `direction::pi_gate`; the announcement field
//! is `presence::Announcement::routes_chats`.
//!
//! Every trait is `Send + Sync`: the daemon calls them from the threads it
//! answers commands on.

use super::{Asked, Decision, Entrance, Harness, Refusal, Request};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The permission profile a session runs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    /// Safe: what runs with nobody asked.
    Safe,
    /// Safe, plus the project's own allow-list.
    SafeAllow,
    /// Started from a chat: narrower than safe, every other act held for
    /// the person.
    Chat,
    /// One a newer side added: read as the narrowest, `Chat`
    /// (`Profile::or_narrowest`).
    #[serde(other)]
    Unknown,
}

impl Profile {
    /// This profile, or `Chat` for one this side does not know: an unknown
    /// profile never runs wider than the narrowest.
    pub fn or_narrowest(self) -> Profile {
        match self {
            Profile::Unknown => Profile::Chat,
            p => p,
        }
    }
}

/// Who started a session: a person at a terminal, an agent, or a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StartedBy {
    Terminal,
    Agent,
    Chat,
    #[serde(other)]
    Unknown,
}

/// What the daemon holds for each session it started from a sentence,
/// kept by session id: everything an entrance, status and the PR say of
/// it, and what its turns are held to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeldSession {
    /// Its title (D7, `words::title`).
    pub title: String,
    /// The project's name.
    pub project: String,
    /// The entrance the sentence that started it came from.
    pub entrance: Entrance,
    /// The branch its worktree is on.
    pub branch: String,
    pub harness: Harness,
    pub profile: Profile,
    /// It rolls over onto another account when one runs out.
    #[serde(default)]
    pub rollover: bool,
    pub started_by: StartedBy,
}

/// Where routing sends a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "to", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Route {
    /// A new session in `project`, titled `title` (D7), on `harness` when
    /// one was asked for.
    Start {
        project: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness: Option<Harness>,
    },
    /// The sentence to session `session`, already running.
    Continue { session: String },
}

/// What routing answers: a route, or a question instead of a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    Route(Route),
    Ask(Asked),
}

/// Routing (U02): a sentence, with its entrance, reply-to and folder (all
/// in the `Request`), to a route or a question.
pub trait Router: Send + Sync {
    fn route(&self, request: &Request) -> Routed;
}

/// A session a pick-one offers: its id, never shown, and its title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub session: String,
    pub title: String,
}

/// What naming answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// The one session the words name.
    One(String),
    /// More than one fits: the person picks.
    PickOne(Vec<Candidate>),
    /// None fits well enough to offer: a question.
    Ask(Asked),
}

/// Naming (U02): words ("the login one", "the codex task") to one session,
/// a pick-one, or a question. Session words mean any session (D6).
pub trait Namer: Send + Sync {
    fn name(&self, words: &str) -> Named;
}

/// Whether the start policy is asked about a new session or a turn of one
/// already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Start,
    Turn,
}

/// What the start path asks the start policy, about this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyAsk {
    pub turn: Turn,
    pub project: String,
    pub entrance: Entrance,
    pub started_by: StartedBy,
    pub harness: Harness,
}

/// The start policy's answer: run, under `Profile`, or a refusal from the
/// catalog (`direction::failure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyAnswer {
    Allow(Profile),
    Refuse(Refusal),
}

/// The start policy (U08), asked by the start path (U03): may this start
/// or turn run on this machine, and under which profile.
pub trait StartPolicy: Send + Sync {
    fn may(&self, ask: &PolicyAsk) -> PolicyAnswer;
}

/// A started session's question, handed to the daemon to hold: the
/// session, its title, and the question as the harness asked it.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldQuestion {
    pub session: String,
    pub title: String,
    pub question: crate::protocol::Question,
}

/// The question hold (U09): the start path hands a started session's
/// question to the daemon instead of holding it itself. The daemon rings
/// the person, and answers the session itself when they answer.
pub trait QuestionHold: Send + Sync {
    fn hold(&self, question: HeldQuestion);
}

/// A session ended: its branch, and whether it changed anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionEnded {
    pub session: String,
    pub branch: String,
    /// It left commits or changes on `branch`.
    pub changed: bool,
}

/// Told each session that ends (U09's outcomes, U10's PR).
pub trait EndedListener: Send + Sync {
    fn ended(&self, ended: &SessionEnded);
}

/// The action (D1): start or continue work from a sentence. The daemon's
/// `direct` entry runs the one installed (U11); `fake::FakeAction` serves
/// fixed decisions until then.
pub trait Action: Send + Sync {
    fn direct(&self, request: Request) -> Decision;
}

