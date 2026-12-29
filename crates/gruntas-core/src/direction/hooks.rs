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
//! returns its [`Pr`]; otherwise the `Pr` is [`SessionEnded::no_pr`]. An end
//! that opened and updated none then asks where the branch's PR stands
//! ([`PrOpener::stands`]), so one still open is said whatever this turn did.
//! It then calls [`Outcomes::report`] (U09) with the [`Outcome`], all
//! together, which says the PR is ready, done, needs you, or failed back
//! where the work was asked (D14, D15).
//!
//! The pi gate's handshake is `direction::pi_gate`; the announcement field
//! is `presence::Announcement::routes_chats`.
//!
//! Every trait is `Send + Sync`: the daemon calls them from the threads it
//! answers commands on.

use super::{Act, Asked, Decision, Entrance, Harness, Origin, Refusal, Request, SessionState};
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
    /// Started from a chat (D13): never the allow profile; runs inside the
    /// OS sandbox, any command there while the project's authorization
    /// stands and the harness can be held to it, else the safe profile's
    /// rules only; it starts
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
    /// When its last turn ended, in milliseconds since the Unix epoch: what
    /// a chat's focus lasts 15 minutes past (D5, rule 4). Written by the
    /// store the start path writes through, as its state moves. None while
    /// it is queued or runs, and from a record older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// The id it was accepted under while it waited to begin, when its
    /// harness then gave it another: a focus set on the queued start is
    /// this session's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_as: Option<String>,
    /// Queued, cloning, running, waiting on the person, idle, failed or
    /// ended.
    /// Unknown from a record older than it, and for a value this side does
    /// not know: never read as ended, so such a session stays nameable.
    #[serde(default = "unknown_state")]
    pub state: SessionState,
    /// It has a turn outstanding that the start policy held to a chat's
    /// limits (D13: a chat's message to a session not started from a chat
    /// runs that turn under the same limits). While set, the session is
    /// read as chat-started (both `StartPolicy` layers). False from a
    /// record older than it.
    ///
    /// - **Set** by the start path (U03) from the policy's
    ///   `Allow(Profile::Chat)` answer to a `Turn::Turn`, and written
    ///   (`HeldSessions::put`) *before* the message is delivered to the
    ///   harness, so no call the turn makes can find it unset.
    /// - **Held** until the session is idle with every chat-held message
    ///   read or withdrawn. Chat turns can overlap (a second message before the first
    ///   is read): the starter counts them itself, and the bool means "any
    ///   outstanding".
    /// - **Cleared** by the start path when that holds, as the turn's
    ///   `SessionEnded { end: Done }` is reported to U09. A daemon start
    ///   clears a mark only for a session that is idle with no chat-held
    ///   message unread; any other keeps it, and the starter rebuilds its
    ///   count from the unread chat-held messages.
    /// - A turn writes neither `profile` nor `started_by`: they stay what
    ///   the session started under.
    /// - Only the starter writes the record (`HeldSessions::put`).
    #[serde(default)]
    pub chat_turn: bool,
}

fn unknown_state() -> SessionState {
    SessionState::Unknown
}

/// What a start runs: everything the engine needs to begin the session,
/// fixed when the start was accepted (the policy's answer included), so a
/// queued start never asks again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// The id it is held under until its harness names its own: a queued or
    /// cloning start has no harness session yet.
    pub held_as: String,
    pub project: String,
    pub title: String,
    /// The person's own words: the first prompt.
    pub sentence: String,
    pub harness: Harness,
    /// `Profile::Chat` runs inside the OS sandbox (D13).
    pub profile: Profile,
    /// Always on for a started session (D2).
    pub rollover: bool,
    pub entrance: Entrance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    pub started_by: StartedBy,
    /// Asked by another machine (`Request::remote`): its origin names no
    /// session here, so no parent is recorded on it.
    #[serde(default)]
    pub remote: bool,
}

impl Plan {
    /// Whether its turns run inside the OS sandbox: a chat's limits.
    pub fn confined(&self) -> bool {
        self.profile.or_narrowest() == Profile::Chat
    }
}

/// What cut a turn short that nobody stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cut {
    /// The daemon ended it as it went: told to stop, or restarted onto an
    /// update. No failure of the session's.
    Restart,
    /// The daemon went without a word: it crashed, or the machine did.
    Crash,
    /// It went quiet, and was interrupted for it.
    Hang,
    /// One a newer side added: read as a crash.
    #[serde(other)]
    Unknown,
}

/// What is kept beside a held session's record to take its work up again
/// once its turn was cut short: written with the record, in one write, by
/// the start path and, as it goes, the daemon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Work {
    /// Its start, until its first turn has begun: what a queued one runs
    /// once there is room, after a restart too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Plan>,
    /// Its turn was cut short by this, and is to be taken up again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
    /// The person's interrupt was ending its turn as the daemon went: not
    /// to be taken up again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// Its running turn is one gruntas took up again, after this. None once
    /// a turn finished, or the person said something to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<Cut>,
    /// Given up on, after it was taken up again: only the person has it go
    /// on. Until its next turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gave_up: bool,
    /// What the turn that takes it up again says, when it is not
    /// [`GO_ON`]: the person's answer, or a message no turn had read. Kept
    /// when that turn never started and the work was given up on: the turn
    /// the next message runs says it first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// The sentence that started it, as it was typed: what its PR says was
    /// asked. Kept for as long as it is held; none from a record older than
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
}

impl Work {
    /// Whether it was taken up again after a failure already: the next one
    /// is the last. A restart is none.
    pub fn spent(&self) -> bool {
        self.resumed.is_some_and(|c| c != Cut::Restart)
    }

    /// Nothing left to take up. What was asked is kept.
    pub fn clear(&mut self) {
        *self = Work { asked: self.asked.take(), ..Work::default() };
    }
}

/// What a turn cut short is taken up again with, and what `[Try again]`
/// says.
pub const GO_ON: &str = "continue";

/// Held sessions (written by the start path, U03; read by naming, status,
/// Telegram, outcomes and the PR).
///
/// **Scope.** The daemon's own store is this machine's sessions only: the
/// ones it runs. Routing and naming need every machine's (D5 rule 2, T4a,
/// T4c), so the action (U11) hands the `Router` and the `Namer` a
/// `HeldSessions` over the person's board: the W1 status data
/// (`gruntas status`'s, each machine's published sessions) that this
/// daemon already reads, read-only there (`put` and `remove` are the
/// machine's own store's). U11 owns that all-machines view.
pub trait HeldSessions: Send + Sync {
    /// The one held as `session`.
    fn get(&self, session: &str) -> Option<HeldSession>;
    /// Every one held, oldest first, stopped ones included until removed:
    /// naming and routing skip `SessionState::Ended`; the focus and rule 6
    /// skip `Failed` too.
    fn list(&self) -> Vec<HeldSession>;
    /// Hold `held`, in place of one held under its id. Only the starter
    /// (U03) writes the record: it serialises its own read-modify-writes
    /// per session, so two writes for one session never interleave, and a
    /// put never drops a set `chat_turn` (only the start path's clear does,
    /// `HeldSession::chat_turn`).
    fn put(&self, held: HeldSession);
    /// `put` of the record as it was before a turn that never ran (its
    /// message was not delivered): no end of the session, so none is told.
    fn put_back(&self, held: HeldSession) {
        self.put(held)
    }
    /// `put` of the record as its turn ended by `end`, and `reason` when it
    /// failed or crashed: what the states alone do not say (a crash is held
    /// `Failed`; a turn that failed or was interrupted leaves its session
    /// `Idle`, so it takes the next message).
    fn put_ended(&self, held: HeldSession, end: End, reason: Option<String>) {
        let _ = (end, reason);
        self.put(held)
    }
    /// Hold `session` no longer. Never at Done (a reply to Done continues
    /// it, D14), nor while it failed or crashed (attach picks it up). Only
    /// once it is stopped (`Ended`) and its outcome reported (U09), or when
    /// its worktree is removed.
    fn remove(&self, session: &str);
    /// What is kept beside `session`'s record to take its work up again.
    fn work(&self, session: &str) -> Work {
        let _ = session;
        Work::default()
    }
    /// Hold `held` with `work` beside it, in place of the one held as
    /// `was`, in one write: a crash finds one or the other, never both and
    /// never neither. No end of the session.
    fn hold(&self, was: &str, held: HeldSession, work: Work) {
        let _ = work;
        if was != held.session {
            self.remove(was);
        }
        self.put_back(held)
    }
    /// `session`'s record and work changed by `change`, in one write. No
    /// end of the session.
    fn change(&self, session: &str, change: &mut dyn FnMut(&mut HeldSession, &mut Work)) {
        if let Some(mut held) = self.get(session) {
            change(&mut held, &mut self.work(session));
            self.put_back(held);
        }
    }
    /// Say `end` of `held`, which its record's states do not: it was taken
    /// up again, or given up on.
    fn tell(&self, held: &HeldSession, end: End, reason: Option<String>) {
        let _ = (held, end, reason);
    }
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
    /// side does not know is refused by the `Starter` (U03), never sent as
    /// a message.
    Continue {
        session: String,
        #[serde(default)]
        act: Act,
    },
    /// Stop every session gruntas started (D11, `stop --all`), leaving the
    /// person's own running.
    StopAll,
    /// Withdraw the message `message` from session `session` (`[Not that
    /// one]`, D12), when the session has not read it: that one message,
    /// no other, and the session itself untouched. Answered `sent` with
    /// act `withdraw` and `message` the id. Withdrawn already or read:
    /// nothing is done, answered `sent` with act `withdraw` and `message`
    /// `None`.
    Withdraw { session: String, message: String },
}

/// What routing answers: a route, a question instead of a guess, or, for
/// a chat only, nothing placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    Route(Route),
    Ask(Asked),
    /// The rules place nothing and the sentence is no request for work
    /// they would ask `Where?` about: on Telegram, the assistant's
    /// (`Decision::Unplaced`). For `Entrance::Chat` only: a terminal, an
    /// agent and the assistant itself (whose start tool would be handed its
    /// own sentence back) are asked; never for work with no project ("fix
    /// it" asks `Where?`, T3c).
    Unplaced,
}

/// Routing (U02): a sentence, with its entrance, reply-to, folder,
/// answers, undo, origin and intent (all in the `Request`), to a route or
/// a question, over the person's sessions on every machine (see
/// `HeldSessions`). An `intent` binds: `new` is always a start, `stop` a
/// stop (of the focus when the sentence is empty), `stopAll` a stop of
/// all, `message` a message to the session `to` names. A request with
/// `not` is never routed to that session, and asks until it carries an
/// answer of the kind it would ask (D12). A `confirmStart` answer of
/// `choice::ELSEWHERE` asks `project`, ignoring the project it inferred.
///
/// **The focus** (D5, rule 4: the work named or acted on in the last 15
/// minutes; from a chat, for as long as it runs and 15 minutes after) is
/// kept per entrance plus the origin's session or chat adapter, never per
/// chat message (each Telegram message has its own id; T3b's follow-up is
/// a new one). It learns of what was done through
/// [`Router::acted`]: the action calls it with every decision it returns
/// for a request from this machine (`!Request::remote`, where that
/// entrance's focus lives; another machine's placed start is that
/// machine's focus, never this one's), so a session just started,
/// messaged or stopped is the focus at once (T3b's follow-up, the
/// terminal's bare `stop`).
///
/// With a `project` answer, a `confirmStart` answer of `elsewhere` is a
/// yes to that project: it starts there, with `confirmStart` not asked
/// again.
///
/// **Requests at once.** A start takes as long as its first turn takes to
/// begin, and what comes in meanwhile is carried out beside it. The action
/// says each local request as it comes in ([`Router::arrived`]), and the
/// focus is always the latest one's that has any, whichever ends first.
pub trait Router: Send + Sync {
    /// A local `request` came in, before anything of it is read: its place
    /// among them (`Request::turn`), open until it is `acted`. A router over
    /// another hands this on. None from one that keeps no focus.
    fn arrived(&self, request: &Request) -> Option<u64>;
    fn route(&self, request: &Request) -> Routed;
    /// The action did `decision` on a local `request`: a start, message or
    /// stop makes its session the focus of the request's entrance and
    /// origin (its session or chat adapter, never its message id).
    fn acted(&self, request: &Request, decision: &Decision) {
        let _ = (request, decision);
    }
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
    pub state: SessionState,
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
/// a message, stop or withdrawal to a session, or the stop of all. Asks
/// the `StartPolicy` first, with `from_here = !request.remote`, and
/// answers a refusal from the catalog.
///
/// - A `sent` decision for a message always carries
///   `SessionRef::message`, the message's id, minted here: `[Not that
///   one]` hands it back (`Undo::Message`, `Route::Withdraw`).
/// - Stopping a session already stopped, and withdrawing a message
///   already withdrawn or read, do nothing: an undo is idempotent.
/// - A `Continue` act this side does not know, or `withdraw` (which is
///   `Route::Withdraw`'s), is refused, never sent as a message.
/// - **Placing.** A local request (`!request.remote`) whose
///   `Origin::Session` this machine does not hold gets no `direct` of any
///   kind: a start runs here under this machine's policy (held to a
///   chat's limits) or is refused; a message or stop to a session on
///   another machine is refused, and so is a stop of all (`StopAll`): it
///   stops nothing, here or elsewhere. A `direct` carries
///   `Origin::Session` only for a session held here and not chat-started
///   (`StartPolicy`, layer 1), and not in a chat turn: the starter marks
///   a turn the policy answered `Allow(Profile::Chat)` on the held record
///   (`HeldSession::chat_turn`) before delivering the message, never in
///   its `profile` or `started_by`, and clears it once the session is idle
///   with every chat-held message read or withdrawn.
/// - **Held as chat-started.** A start the policy answers
///   `Allow(Profile::Chat)` is held with `started_by: Chat`, whatever
///   `Request::started_by` said, so its own next start is refused (layer
///   1) rather than read as an agent's.
/// - It never calls `Router::acted`: the action (U11) passes a start,
///   message or stop this reports, for a local request, so the focus
///   learns of it.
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
    /// Who sent the sentence (`Request::origin`).
    pub origin: Option<Origin>,
    /// The request came from this machine's own daemon (its own terminal,
    /// MCP tool or chat routing), not from another machine's `direct`:
    /// `!Request::remote`, which no sender can set.
    pub from_here: bool,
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
///
/// It reads `entrance` and `started_by` through `or_narrowest`, and holds
/// a start to D13's chat limits (opt-in, the daily cap, the chat profile,
/// an OS sandbox) when `started_by` is a chat, which includes an MCP
/// request not from inside a session (`Request::started_by`).
///
/// **A chat-started session starts no further work (D13)**, in two
/// layers. A held session is chat-started when its
/// `started_by.or_narrowest()` is `Chat` or its `profile.or_narrowest()`
/// is `Chat`: a start held to a chat's limits is one, whoever asked for it.
/// While it is in a chat turn (`HeldSession::chat_turn`), any held session
/// is read as chat-started too: both layers read that mark from the
/// record.
///
/// 1. **The daemon holding the origin session** refuses first, before any
///    `direct` leaves it: a request whose `Origin::Session` it holds as
///    chat-started, or in a chat turn, is refused, whatever the entrance (an agent's
///    MCP call, or `gruntas sessions new` in that session's shell). Every
///    such request reaches that daemon first, through its own entrances.
///    **A daemon never forwards an origin it does not hold.** It sends a
///    `direct` carrying `Origin::Session` only for a session it holds that
///    is not chat-started (by `started_by` or `profile`), nor in a chat
///    turn (D13: a chat's message to a terminal-started session runs that
///    turn under the same limits). A local request whose
///    `Origin::Session` it does not hold (stopped and removed, stale or made up) is never placed on
///    another machine: it runs here, under this machine's own policy
///    (layer 2), or not at all. The origin is never stripped to let it
///    leave: `terminal` with no origin would read as the person's own.
/// 2. **Here**: an origin session this machine holds as chat-started (by
///    `started_by` or `profile`), or in a chat turn, is refused, whatever
///    `from_here`: a start from inside a chat-driven turn runs nowhere.
///    With `from_here` true, one it does not hold has been vouched for by no one, and the start is held to a
///    chat's limits.
///
/// With `from_here` false (another machine's `direct`, a start the Placer
/// put here, D8, R-DIR-13), this machine does not refuse merely because it
/// does not hold the origin session, which it never will: it trusts the
/// sending daemon (which held it, layer 1) and the `started_by`
/// re-derived here from the `entrance` and `origin` the sender let through
/// (`Request::started_by`). The residual, for canon beside D13's: an
/// enrolled, non-browser device is trusted to stamp `entrance` and
/// `origin` honestly.
pub trait StartPolicy: Send + Sync {
    fn may(&self, ask: &PolicyAsk) -> PolicyAnswer;
}

/// A started session's question, handed to the daemon to hold: the
/// session, its title, the approval it came in (`request`), and the
/// question as the harness asked it. Where it rings is the held session's
/// origin (`HeldSessions::get`).
#[derive(Debug, Clone, PartialEq)]
pub struct HeldQuestion {
    pub session: String,
    pub title: String,
    /// The `approval.requested`'s `requestId`: what the daemon's answer
    /// (`Command::Approve`) names when the person answers.
    pub request: String,
    pub question: crate::protocol::Question,
}

/// The question hold (U09): the start path hands a started session's
/// question to the daemon instead of holding it itself. The daemon rings
/// the person, and answers the session itself when they answer.
pub trait QuestionHold: Send + Sync {
    fn hold(&self, question: HeldQuestion);
    /// `session`'s approval `request` was answered where it was asked (an
    /// attached client answered it, or the hold's own answer came back):
    /// its questions no longer wait on the person, nor ring.
    fn answered(&self, session: &str, request: &str);
    /// The question `session` waits on the person with, in its words, when
    /// the answer can still reach it once its turn has gone.
    fn open(&self, session: &str) -> Option<String> {
        let _ = session;
        None
    }
}

/// How a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum End {
    /// A turn finished: reported each time one does, the session left
    /// `Idle` and still held (a reply to Done continues it, D14).
    Done,
    /// It was stopped: by the person, `stop --all`, or an undo (D11, D12);
    /// or its running turn was interrupted because someone asked, the
    /// session left `Idle` and still held.
    Stopped,
    /// Its harness said it failed.
    Failed,
    /// Its process died; its work is kept (`failure::crashed`).
    Crashed,
    /// No end: its turn was cut short (a restart, a crash, a hang) and
    /// gruntas took it up again, or waits for the person's answer to.
    Resumed,
    /// What gruntas took up again failed too, so it stopped trying: the
    /// person may try again, the session taking the next message.
    GaveUp,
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
    /// Why, in one line, when it failed or crashed: what its harness or
    /// the daemon said. Outcomes says it after "failed" (D14, D18).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// This end's own id, given as the session's record moved: the same end
    /// reported again carries it, the session's next end another. Never
    /// shown. None from a side older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The agent's own last answer, when its turn finished: what it says it
    /// did, less what is private to its machine (gruntas-harness's
    /// `private`). None when it said nothing, and from a side older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// The sentence that started the session (`Work::asked`), as typed: for
    /// its PR, which leaves out what is private.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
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
    /// Opened now, titled with the session's title.
    Opened { url: String },
    /// Open already, and the turn's new commits were pushed to it.
    Updated { url: String },
    /// Done with nothing new to deliver: none opened and none updated. One
    /// may still be open (`Outcome::stands`).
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

/// Where the PR of a session's branch stands as its end is told, whatever
/// that turn did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "is", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Stands {
    /// It has none open, and none merged with all of its work.
    None,
    /// Open: the work is ready, and not done.
    Open { url: String },
    /// Merged, with all of the branch's work.
    Merged { url: String },
    /// It could not be asked: the last known counts. So from a side older
    /// than it, and for one a newer side added.
    #[default]
    #[serde(other)]
    Unknown,
}

impl Stands {
    pub fn unknown(&self) -> bool {
        *self == Stands::Unknown
    }
}

/// A session's end and its PR, as outcomes report it (D14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ended: SessionEnded,
    /// What came of the PR this time.
    pub pr: Pr,
    #[serde(default, skip_serializing_if = "Stands::unknown")]
    pub stands: Stands,
}

/// The PR (U10): called first as a session ends, when
/// `SessionEnded::wants_pr`. Pushes `held.branch` from `held.worktree` to
/// `origin` and opens a PR titled `held.title` with the person's own `gh`
/// sign-in on that machine. A branch that already has an open PR (a reply
/// to Done continued the session, D14) gets the new commits pushed, and
/// `open` returns that PR, never a second one.
pub trait PrOpener: Send + Sync {
    fn open(&self, ended: &SessionEnded, held: &HeldSession) -> Pr;
    /// Where the PR of `held`'s branch stands, looked at only when `open`
    /// opened and updated none, and never for a stop. Changes nothing.
    fn stands(&self, held: &HeldSession) -> Stands {
        let _ = held;
        Stands::Unknown
    }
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
///
/// It never sees `Entrance::Unknown`: the `direct` entry reads a request
/// from another machine through `or_narrowest`, and this daemon's own
/// entrances (the local path) send only entrances this build knows, which
/// U11 normalises the same way before calling `direct`.
pub trait Action: Send + Sync {
    fn direct(&self, request: Request) -> Decision;
}

// Shared parts: the action holds its router, starter and view by `Arc`, so
// an entrance and the daemon's end hook can hold the same ones.
impl<T: Router + ?Sized> Router for std::sync::Arc<T> {
    fn arrived(&self, request: &Request) -> Option<u64> {
        (**self).arrived(request)
    }
    fn route(&self, request: &Request) -> Routed {
        (**self).route(request)
    }
    fn acted(&self, request: &Request, decision: &Decision) {
        (**self).acted(request, decision)
    }
}

impl<T: Starter + ?Sized> Starter for std::sync::Arc<T> {
    fn start(&self, request: &Request, route: &Route) -> Decision {
        (**self).start(request, route)
    }
}

impl<T: HeldSessions + ?Sized> HeldSessions for std::sync::Arc<T> {
    fn get(&self, session: &str) -> Option<HeldSession> {
        (**self).get(session)
    }
    fn list(&self) -> Vec<HeldSession> {
        (**self).list()
    }
    fn put(&self, held: HeldSession) {
        (**self).put(held)
    }
    fn put_back(&self, held: HeldSession) {
        (**self).put_back(held)
    }
    fn put_ended(&self, held: HeldSession, end: End, reason: Option<String>) {
        (**self).put_ended(held, end, reason)
    }
    fn remove(&self, session: &str) {
        (**self).remove(session)
    }
    fn work(&self, session: &str) -> Work {
        (**self).work(session)
    }
    fn hold(&self, was: &str, held: HeldSession, work: Work) {
        (**self).hold(was, held, work)
    }
    fn change(&self, session: &str, change: &mut dyn FnMut(&mut HeldSession, &mut Work)) {
        (**self).change(session, change)
    }
    fn tell(&self, held: &HeldSession, end: End, reason: Option<String>) {
        (**self).tell(held, end, reason)
    }
}
