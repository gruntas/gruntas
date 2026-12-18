//! The shapes and seams the Direction units build against in parallel.
//! Each trait has a fake in `direction::fake` that a unit's tests use
//! until the unit that implements it lands; `tests/direction_pending.rs`
//! holds each unit's pending test at its seam.
//!
//! | Hook | Implemented by | Called by |
//! |---|---|---|
//! | [`HeldSession`], [`HeldSessions`] | the daemon's store (U03 writes it) | naming (U02), status (U05), Telegram (U06), U09, the PR (U10) |
//! | [`Router`] | U02 | the action (U11) |
//! | [`Namer`] | U02 | the router, the entrances |
//! | [`Starter`] | U03 | the action (U11), on each `Route` |
//! | [`StartPolicy`] | U08 | the start path (U03), each start and turn |
//! | [`QuestionHold`] | U09 | the start path (U03) |
//! | [`PrOpener`] | U10 | the daemon, first, as a session ends |
//! | [`Outcomes`] | U09 | the daemon, second, with the PR's result |
//! | [`Action`] | U11 | the daemon's `direct` entry |
//!
//! **As a session ends**, in this order: the daemon builds its
//! [`SessionEnded`]; when [`SessionEnded::wants_pr`], it calls
//! [`PrOpener::open`] (U10), which pushes the branch and opens the PR and
//! returns its [`Pr`]; otherwise the `Pr` is [`SessionEnded::no_pr`]. It
//! then calls [`Outcomes::report`] (U09) with the [`Outcome`], both
//! together, which says Done (with the PR, or why there is none), needs
//! you, or failed back where the work was asked (D14, D15).
//!
//! The pi gate's handshake is `direction::pi_gate`; the announcement field
//! is `presence::Announcement::routes_chats`.
//!
//! Every trait is `Send + Sync`: the daemon calls them from the threads it
//! answers commands on.

use super::{Act, Asked, Decision, Entrance, Harness, Origin, Refusal, Request};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The permission profile a session runs under (D4, D13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    /// The safe profile (D4): what a started session may do without asking.
    Safe,
    /// The safe profile plus the repo's allow profile (its per-repo
    /// permission rules).
    SafeAllow,
    /// Started from a chat (D13): the safe profile's rules only, never the
    /// allow profile; run only on a machine with an OS sandbox; it starts
    /// no further work; it ends as a PR and never merges; a risky Allow
    /// needs Face ID. No third, narrower rule set.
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
    /// One a newer side added: read as `Chat` for every policy purpose
    /// (`or_narrowest`).
    #[serde(other)]
    Unknown,
}

impl StartedBy {
    /// This, or `Chat` for one this side does not know.
    pub fn or_narrowest(self) -> StartedBy {
        match self {
            StartedBy::Unknown => StartedBy::Chat,
            s => s,
        }
    }
}

/// What the daemon holds for each session it started from a sentence,
/// kept by session id on the machine that runs it: everything an entrance,
/// status and the PR say of it, and what its turns are held to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeldSession {
    /// Its session id: never shown.
    pub session: String,
    /// Its title (D7, `words::title`).
    pub title: String,
    /// The project's name.
    pub project: String,
    /// The machine that runs it, by its name on the device list.
    pub machine: String,
    /// Its worktree's path on that machine: where the PR (U10) pushes
    /// from. Never shown.
    pub worktree: String,
    /// The branch its worktree is on.
    pub branch: String,
    /// The entrance the sentence that started it came from.
    pub entrance: Entrance,
    /// Who sent that sentence (`Request::origin`): where its outcomes and
    /// questions go back to (D14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    pub harness: Harness,
    /// Read through `Profile::or_narrowest`.
    pub profile: Profile,
    /// It rolls over onto another account when one runs out.
    #[serde(default)]
    pub rollover: bool,
    /// Read through `StartedBy::or_narrowest`.
    pub started_by: StartedBy,
    /// When it started, in milliseconds since the Unix epoch: a pick-one's
    /// age (`Candidate::age_secs`).
    #[serde(default)]
    pub started_ms: i64,
}

/// The held sessions, as the daemon keeps them (written by the start path,
/// U03; read by naming, status, Telegram, outcomes and the PR).
pub trait HeldSessions: Send + Sync {
    /// The one held as `session`.
    fn get(&self, session: &str) -> Option<HeldSession>;
    /// Every one held, oldest first.
    fn list(&self) -> Vec<HeldSession>;
    /// Hold `held`, in place of one held under its id.
    fn put(&self, held: HeldSession);
}

/// Where routing sends a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "to", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Route {
    /// A new session in `project`, titled `title` (D7), on `harness` when
    /// one was asked for. Its prompt is the request's sentence.
    Start {
        project: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness: Option<Harness>,
    },
    /// Session `session`, already running: the sentence as a message to
    /// it, or its stop (D5, rule 2: "stop the checkout one"). An `act` this
    /// side does not know is refused, never sent as a message.
    Continue {
        session: String,
        #[serde(default)]
        act: Act,
    },
    /// Stop every session gruntas started (D11, `stop --all`), leaving the
    /// person's own running.
    StopAll,
}

/// What routing answers: a route, or a question instead of a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    Route(Route),
    Ask(Asked),
}

/// Routing (U02): a sentence, with its entrance, reply-to, folder,
/// answers, undo and origin (all in the `Request`), to a route or a
/// question. A request with `not` is never routed to that session, and is
/// always answered with a question (D12).
pub trait Router: Send + Sync {
    fn route(&self, request: &Request) -> Routed;
}

/// A session a pick-one offers: its id, never shown, and what tells it
/// from another with the same title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub session: String,
    pub title: String,
    pub project: String,
    /// How long since it started, in seconds.
    pub age_secs: u64,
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
/// a pick-one, or a question. Session words mean any session (D6). A title
/// with no content words (`words::content_words`, "Do it") is named only
/// by a reply, the focus or a pick-one.
pub trait Namer: Send + Sync {
    fn name(&self, words: &str) -> Named;
}

/// Starting (U03): carries a route out for a request: a start on a machine
/// with room (or queued, or cloning: `Decision::Started` with its state),
/// a message or stop to a running session, or the stop of all. Asks the
/// `StartPolicy` first, and answers a refusal from the catalog.
pub trait Starter: Send + Sync {
    fn start(&self, request: &Request, route: &Route) -> Decision;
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
    /// Read through `Entrance::or_narrowest`.
    pub entrance: Entrance,
    /// Read through `StartedBy::or_narrowest`: for a turn, the session's.
    pub started_by: StartedBy,
    pub harness: Harness,
    /// The session a turn is of; none for a start.
    pub session: Option<String>,
    /// Who sent the sentence (`Request::origin`): a start from inside a
    /// chat-started session is refused (D13).
    pub origin: Option<Origin>,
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
/// session, its title, and the question as the harness asked it. Where it
/// rings is the held session's origin (`HeldSessions::get`).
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

/// How a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum End {
    /// It finished its work.
    Done,
    /// It was stopped: by the person, `stop --all`, or an undo (D11, D12).
    Stopped,
    /// Its harness said it failed.
    Failed,
    /// Its process died; its work is kept (`failure::crashed`).
    Crashed,
    /// One a newer side added: no PR, said as failed.
    #[serde(other)]
    Unknown,
}

/// A session ended: how, its branch, and whether it changed anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionEnded {
    pub session: String,
    pub branch: String,
    /// It left commits or changes on `branch`.
    pub changed: bool,
    pub end: End,
}

impl SessionEnded {
    /// Whether its end opens a PR (D15): done, with changes. A stopped,
    /// failed or crashed session keeps its worktree and branch, and opens
    /// none.
    pub fn wants_pr(&self) -> bool {
        self.end == End::Done && self.changed
    }

    /// The `Pr` of an end that opens none.
    pub fn no_pr(&self) -> Pr {
        if self.end == End::Done { Pr::NoChanges } else { Pr::NotDone }
    }
}

/// What came of the PR as a session ended (D15): returned by U10, reported
/// by U09.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "pr", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Pr {
    /// Opened, titled with the session's title: `[Open PR]`'s link.
    Opened { url: String },
    /// Done with nothing changed: no PR.
    NoChanges,
    /// It did not end done: none opened; its branch and worktree are kept.
    NotDone,
    /// The branch is pushed, but there is no `gh` sign-in on that machine:
    /// Done says so, with the one command that opens the PR.
    NoSignIn { branch: String, command: String },
    /// The push or the PR failed: one line, and its one fix.
    Failed(Refusal),
    /// One a newer side added: said as no PR.
    #[serde(other)]
    Unknown,
}

/// A session's end and its PR, as outcomes report it (D14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ended: SessionEnded,
    pub pr: Pr,
}

/// The PR (U10): called first as a session ends, when
/// `SessionEnded::wants_pr`. Pushes `held.branch` from `held.worktree` to
/// `origin` and opens a PR titled `held.title` with the person's own `gh`
/// sign-in on that machine.
pub trait PrOpener: Send + Sync {
    fn open(&self, ended: &SessionEnded, held: &HeldSession) -> Pr;
}

/// Outcomes (U09): called second, with the PR's result, and says the
/// outcome back where the work was asked (the held session's origin and
/// entrance).
pub trait Outcomes: Send + Sync {
    fn report(&self, outcome: &Outcome);
}

/// The action (D1): start or continue work from a sentence. The daemon's
/// `direct` entry runs the one installed (U11); `fake::FakeAction` serves
/// fixed decisions until then.
pub trait Action: Send + Sync {
    fn direct(&self, request: Request) -> Decision;
}
