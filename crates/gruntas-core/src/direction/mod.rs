//! Direction (the Direction spec): one daemon action, "start or continue
//! work from a sentence", behind every entrance (D1). The terminal, an MCP
//! tool for any agent, and Telegram are thin adapters over it: a new chat
//! is a new adapter, never a new action. This module is the contract they
//! and the daemon share. It holds no routing and starts nothing.
//!
//! - [`Request`]: the sentence, its [`Entrance`], and an optional reply-to,
//!   project, harness, folder, wait, the answers to earlier questions
//!   ([`Answer`]), an undo ([`Not`]), who asked ([`Origin`]), what the
//!   entrance's command settled ([`Intent`]) and what must be understood
//!   (`needs`).
//! - [`Decision`]: what the action did: `started`, `sent` (a message or a
//!   stop, [`Act`]), `stoppedAll`, `asked` (a question of a pinned
//!   [`AskKind`] with its choices), `refused` (a [`Refusal`]: one short
//!   line and one fix, D18), or `unplaced` (a chat's sentence the rules
//!   leave for the assistant). It rides the machine-to-machine command as
//!   `HostCommand::Direct` and `HostAnswer::Directed` (`host_command`).
//! - [`words`]: the title rule (D7), and the session words and stop words
//!   (D6). Screens say session; work, task, agent and session all mean it.
//! - [`failure`]: the D18 catalog, each failure a [`Refusal`] with exactly
//!   one fix.
//! - [`hooks`]: the shapes and seams the other units build against, each
//!   with a fake in [`fake`]: the held-session record and its store,
//!   routing, naming, starting, the start policy, the question hold, the
//!   PR and outcomes, and the action itself.
//! - [`routing`]: D5's rules and D7's naming (U02): [`routing::Routing`],
//!   the `Router` and `Namer` the action is handed.
//! - [`pi_gate`]: the pi gate's handshake (U04 the gate, U07 the engine).
//! - [`policy`]: the start policy (U08, D13), over this machine's settings.
//! - [`telegram`]: the Telegram entrance's screens (U06): the route line,
//!   its buttons, outcomes and the pinned count.
//! - The announcement field that says a machine routes chats is
//!   `presence::Announcement::routes_chats`, for the person's devices, and
//!   [`RoutesChatsFlag`], the same bit in the clear for the registry
//!   (gruntas/cloud's U12).
//!
//! - [`action`]: the action itself (U11), [`action::Direct`], over routing,
//!   the start path and the dial; and [`action::end_session`], the PR then
//!   outcomes as a session ends. The daemon installs it (gruntas-harness
//!   `sync::direction`).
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
//! - a request whose reply-to, harness, origin, intent, undo (its act) or
//!   an answer's kind this side cannot read, or whose `needs` names a
//!   field this side does not know, is refused as needing an update
//!   ([`Request::newer`]), never acted on as if the field were absent: a
//!   reply read as no reply could start new work, a wrong act. A sender
//!   adding a field an older host must not ignore names it in `needs`;
//! - the daemon's `direct` entry reads the entrance through
//!   `or_narrowest` once, so the action never sees `Entrance::Unknown`.
//!
//! # Screens (D19)
//!
//! No ids, paths, accounts or models on any screen. A decision carries the
//! session's id for the entrance's own use (a reply, an attach, an undo),
//! never to show. The machine is named only in the terminal's after-line,
//! or when the work is queued, cloning, or the machine is asleep.

pub mod action;
pub mod failure;
pub mod fake;
pub mod hooks;
pub mod pi_gate;
pub mod policy;
pub mod routing;
pub mod telegram;
pub mod words;

pub use failure::{Failure, Fix, Refusal};
pub use hooks::{
    Action, Candidate, End, HeldQuestion, HeldSession, HeldSessions, Named, Namer, Outcome,
    Outcomes, PolicyAnswer, PolicyAsk, Pr, PrOpener, Profile, QuestionHold, Route, Routed, Router,
    SessionEnded, StartPolicy, StartedBy, Starter, Turn,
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

/// The fields this side knows, as a request's `needs` names them: a
/// `needs` entry outside these is refused as needing an update.
pub const KNOWN_FIELDS: [&str; 14] = [
    "sentence",
    "entrance",
    "replyTo",
    "project",
    "harness",
    "folder",
    "wait",
    "answers",
    "not",
    "origin",
    "intent",
    "needs",
    "sentAtMs",
    "attendance",
];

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

    /// Who a session started from here would be started by, judged by the
    /// entrance alone: a person at a terminal, an agent, or a chat (the
    /// assistant acts on a chat's word; an unknown entrance is a chat).
    /// Policy code never uses this: it uses `Request::started_by`, which
    /// also reads the origin (an MCP request not from inside a session is
    /// a chat's).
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
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReplyTo {
    Session {
        session: String,
    },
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
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Origin {
    /// Any request made from inside the session `session`: an agent's MCP
    /// call, or `gruntas sessions new` run in that session's own shell
    /// (the terminal entrance sets it when it runs inside a held session).
    ///
    /// **A session started from a chat starts no further work (D13)**, in
    /// the two layers the start policy's doc pins (`hooks::StartPolicy`):
    /// the daemon holding `session` refuses before any `direct` leaves, and
    /// never forwards an origin session it does not hold (it runs that
    /// request only here, held to a chat's limits); a machine a start was
    /// placed on does not refuse merely for not holding `session`.
    Session { session: String },
    /// A chat message: the chat adapter (`telegram`) and the message's id
    /// there, which outcomes reply to.
    Chat { chat: String, message: i64 },
    /// A person at another of their machines' terminal: the device that
    /// sent the `direct` (its signer), whose `gruntas status` keeps the
    /// session's outcomes and questions. Set only by the machine that runs
    /// the session, on its held record (`HeldSession::origin`), never
    /// carried by a request: one that says it is unfit.
    Terminal { device: String },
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
/// | `confirmStart` | Ask first's yes/no before a start (D3) | [`choice::YES`], [`choice::NO`], [`choice::ELSEWHERE`] (`[Somewhere else]`), and from the fifth start [`choice::ALWAYS`] | `--yes` |
/// | `project` | `Where?` (D5, rule 7) | a project's name each | `--project <name>` |
/// | `session` | a pick-one of sessions (D7), and R-DIR-14's one-tap confirm of a named one | a session's id each; an answer may also be words (`--session <words>`), which routing names again (D7) | `--session <words>` |
/// | `confirmStopAll` | `stop --all`'s yes/no, naming the count (D11) | [`choice::YES`], [`choice::NO`] | `--yes` |
/// | `newOrReply` | `New work, or a reply to "<title>"?` (D5, rule 6) | [`choice::NEW`], [`choice::REPLY`] | `--session <words>` replies; U05 names the flag for new |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AskKind {
    ConfirmStart,
    ConfirmStopAll,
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
    /// and Go ahead from now on. Never offered to an agent or a chat, and
    /// refused from any entrance but the terminal (`Request::unfit`).
    pub const ALWAYS: &str = "always";
    /// `newOrReply`: new work.
    pub const NEW: &str = "new";
    /// `newOrReply`: a reply to the session the question names.
    pub const REPLY: &str = "reply";
    /// `confirmStart`: `[Somewhere else]` (R-DIR-14): not in the project
    /// routing inferred. Routing then asks `project`, ignoring the inferred
    /// one, with the sentence kept.
    pub const ELSEWHERE: &str = "elsewhere";
}

/// The person's answer to one of a decision's questions (`Decision::Asked`):
/// its kind, and the `id` of the choice picked, or what they wrote when it
/// offered none. A `session` answer is a session's id (a button) or words
/// (`--session <words>`); routing takes both, and holds either to the held
/// sessions, never trusting it as offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub kind: AskKind,
    pub choice: String,
}

/// An undo (D12), naming what it undoes: `[Wrong place]` after a start
/// (`undo: start`) stops `session`, its worktree and branch kept;
/// `[Not that one]` after a message (`undo: message`) withdraws that one
/// message, by the id its `sent` decision carried (`SessionRef::message`),
/// when the session has not read it yet (a message already read stays
/// read). Then the sentence is routed again with `session` excluded.
///
/// **What an undo request carries.** The sentence, `not`, and only the
/// answers to questions asked after the undo: the entrance drops every
/// answer the undone request carried (the `project` or `session` answer
/// that made the wrong route among them). It keeps `not` on each resend,
/// so `session` stays excluded.
///
/// **Idempotent, no loop.** Stopping a session already stopped, or
/// withdrawing a message already withdrawn (or already read), does
/// nothing, so a resend carrying `not` undoes nothing twice. Routing asks
/// while no answer of the kind it would ask is present, and acts on the
/// answer once it is. An answer naming the excluded session is never
/// acted on: routing asks again without it. After `[Wrong place]`, the
/// question it asks (`Where?`, or a `session` pick-one) offers nothing
/// that starts in the project that held the excluded session; a
/// `project` answer naming it anyway (`--project`), or `Request::project`
/// naming it (which the entrance drops on an undo resend, as it drops
/// answers), is not acted on, and the question is asked again. To start
/// there after all, the person sends the sentence afresh, with no `not`.
/// The exception is by state: when that project is the person's only one,
/// `Where?` offers it, and a `project` answer naming it is acted on (the
/// stop was the undo). Routing cannot tell a fresh pick from a stale
/// answer, so this case relies on the entrance dropping answers on an
/// undo resend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Not {
    pub session: String,
    pub undo: Undo,
}

/// What an undo takes back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Undo {
    /// The start of `session`: stop it.
    Start,
    /// The message `message` to it: withdraw it if unread.
    Message { message: String },
    /// One a newer side added: refused as needing an update.
    #[serde(other)]
    Unknown,
}

/// What the entrance's command already settled, where it did (D5, D11):
/// absent, routing places the sentence by its rules alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Intent {
    /// New work, whatever the words say: `gruntas sessions new` (D5, rule
    /// 4), MCP's `gruntas_start`. Never a message or a stop.
    New,
    /// A stop: of the session the sentence names, or with an empty
    /// sentence the focus (`gruntas sessions stop`, D12).
    Stop,
    /// `stop --all` (D11): the sentence is empty or ignored.
    StopAll,
    /// The sentence as a message to the session `to` names, by its words
    /// or id (`gruntas sessions message <words> "<text>"`).
    Message { to: String },
    /// One a newer side added: refused as needing an update.
    #[serde(other)]
    Unknown,
}

/// A call from this machine's own entrances (the terminal's `gruntas
/// sessions`, the MCP tools) on the daemon's action, over its unix socket
/// (`protocol::ClientFrame::Direction`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "call",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalCall {
    /// `request`, run by the action as this machine's own: never `remote`,
    /// and signed by no other device.
    Direct { request: Box<Request> },
    /// The person's held sessions on every machine, for naming (U02) at
    /// the terminal.
    Held,
}

/// The daemon's answer to a `LocalCall`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "reply",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LocalReply {
    Decided { decision: Box<Decision> },
    Held { held: Vec<hooks::HeldSession> },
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
    /// What the entrance's command settled: new work, a stop, a message to
    /// a named session. Absent: route freely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Intent>,
    /// Must-understand: the fields (by their wire names) a host that does
    /// not know them must refuse rather than ignore. One outside
    /// [`KNOWN_FIELDS`] is refused as needing an update.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// When the entrance sent it, in ms since the epoch on the sender's
    /// clock. A stop carries it: one that reaches its machine over an hour
    /// later does nothing (D11), judged on that machine's clock as it
    /// arrives, however long the registry held it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<i64>,
    /// The attendance of the session an `Origin::Session` names, as its own
    /// machine records it: what today's `gruntas_message` from that session
    /// carries in its origin (`protocol::Origin::attendance`), so the
    /// `steer` setting judges a request from it as it judges that message.
    /// Read only beside a session origin. A remote session origin with none
    /// is judged unattended: the only one a daemon forwards is a session it
    /// holds, and every held session runs unattended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attendance: Option<crate::protocol::Attendance>,
    /// It came from another machine's `direct`: set true by the daemon's
    /// `direct` entry (gruntas-harness `sync::direction::answer`), false
    /// from this daemon's own entrances. Never on the wire, so no sender
    /// can claim it either way: a request read from JSON is local until
    /// that entry marks it. The start path passes `from_here = !remote` to
    /// the start policy (`PolicyAsk::from_here`). Anything that persists a
    /// `Request` (a queued start read back after a restart) stores `remote`
    /// beside it, or stores the policy's answer and does not ask again.
    #[serde(skip)]
    pub remote: bool,
    /// The device that sent it, for a `remote` request: the signer of its
    /// `direct` command, set by that same entry and never read from the
    /// wire. A remote request is held to the `steer` setting as that
    /// device's (gruntas-harness `start_engine::steering_origin`), never on
    /// the word of an origin it carries.
    #[serde(skip)]
    pub sent_from: Option<String>,
}

impl Request {
    pub fn new(sentence: impl Into<String>, entrance: Entrance) -> Request {
        Request {
            sentence: sentence.into(),
            entrance,
            reply_to: None,
            project: None,
            harness: None,
            folder: None,
            wait: false,
            answers: Vec::new(),
            not: None,
            origin: None,
            intent: None,
            needs: Vec::new(),
            sent_at_ms: None,
            attendance: None,
            remote: false,
            sent_from: None,
        }
    }

    /// The answer to a question of `kind`, when the request carries one.
    pub fn answer(&self, kind: AskKind) -> Option<&str> {
        self.answers
            .iter()
            .find(|a| a.kind == kind)
            .map(|a| a.choice.as_str())
    }

    /// Who a session started on this request is started by, read as the
    /// narrowest; the one reading policy code uses. An unknown entrance is
    /// a chat. An MCP request is an agent's only from inside a session
    /// (`Origin::Session`); with no origin, or a chat origin, it is held to
    /// a chat's limits (D13), since nothing vouches for what calls it. A
    /// terminal request from inside a session (`gruntas sessions new` in
    /// its shell) is that session's agent's, never the person's own.
    pub fn started_by(&self) -> StartedBy {
        match (self.entrance.or_narrowest(), &self.origin) {
            (Entrance::Mcp | Entrance::Terminal, Some(Origin::Session { .. })) => StartedBy::Agent,
            (Entrance::Mcp, _) => StartedBy::Chat,
            (e, _) => e.started_by(),
        }
    }

    /// What in this request a newer side added that this side cannot read,
    /// and must not act without: a reply-to, harness, origin, intent, undo
    /// or answer of a kind it does not know, or a `needs` entry naming a
    /// field it does not know. A host refuses such a request as needing an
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
        if matches!(self.intent, Some(Intent::Unknown)) {
            return Some("this kind of command");
        }
        if matches!(
            self.not,
            Some(Not {
                undo: Undo::Unknown,
                ..
            })
        ) {
            return Some("this kind of undo");
        }
        if self
            .needs
            .iter()
            .any(|n| !KNOWN_FIELDS.contains(&n.as_str()))
        {
            return Some("everything this request needs");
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
        let not_id = |s: &str| {
            Some(format!(
                "{:?} is not a session id",
                s.escape_debug().to_string()
            ))
        };
        // A stop names the focus with no words, and stop --all needs none.
        let wordless = matches!(self.intent, Some(Intent::Stop | Intent::StopAll));
        if self.sentence.len() > MAX_SENTENCE
            || (!wordless && crate::lists::clean(&self.sentence).is_empty())
        {
            return Some(format!(
                "the sentence is empty or longer than {MAX_SENTENCE} bytes"
            ));
        }
        if let Some(ReplyTo::Session { session }) = &self.reply_to
            && !session_id_shaped(session)
        {
            return not_id(session);
        }
        if let Some(Not { session, undo }) = &self.not {
            if !session_id_shaped(session) {
                return not_id(session);
            }
            if let Undo::Message { message } = undo
                && (message.is_empty() || message.len() > MAX_ANSWER || !printable(message))
            {
                return Some(format!(
                    "the undone message is empty, longer than {MAX_ANSWER} bytes or not printable"
                ));
            }
        }
        if let Some(Intent::Message { to }) = &self.intent
            && (crate::lists::clean(to).is_empty() || to.len() > MAX_ANSWER || !printable(to))
        {
            return Some(format!(
                "the session a message is for is empty, longer than {MAX_ANSWER} bytes or not printable"
            ));
        }
        if self.needs.len() > KNOWN_FIELDS.len() * 2
            || self
                .needs
                .iter()
                .any(|n| n.is_empty() || n.len() > 64 || !printable(n))
        {
            return Some("the request's needs are not field names".into());
        }
        match &self.origin {
            Some(Origin::Session { session }) if !session_id_shaped(session) => {
                return not_id(session);
            }
            Some(Origin::Terminal { .. }) => {
                return Some(
                    "a terminal's origin is set by the machine that runs the session, never sent"
                        .into(),
                );
            }
            Some(Origin::Chat { chat, .. })
                if chat.is_empty()
                    || chat.len() > MAX_CHAT
                    || !chat
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') =>
            {
                return Some(format!(
                    "the chat is not named as a chat adapter is: 1 to {MAX_CHAT} of a-z, 0-9 and -"
                ));
            }
            _ => {}
        }
        if let Some(p) = &self.project
            && (p.is_empty()
                || p.chars().count() > crate::lists::MAX_NOTE
                || crate::lists::clean(p) != *p)
        {
            return Some("the project is empty, too long or not printable as given".into());
        }
        if let Some(f) = &self.folder
            && (f.is_empty() || f.len() > MAX_FOLDER || !printable(f))
        {
            return Some(format!(
                "the folder is empty, longer than {MAX_FOLDER} bytes or not printable"
            ));
        }
        if self.answers.len() > MAX_ANSWERS {
            return Some(format!(
                "the request carries more than {MAX_ANSWERS} answers"
            ));
        }
        if self
            .answers
            .iter()
            .any(|a| a.choice.is_empty() || a.choice.len() > MAX_ANSWER || !printable(&a.choice))
        {
            return Some(format!(
                "an answer is empty, longer than {MAX_ANSWER} bytes or not printable"
            ));
        }
        if self
            .answers
            .iter()
            .enumerate()
            .any(|(i, a)| self.answers[..i].iter().any(|b| b.kind == a.kind))
        {
            return Some("the request answers one question twice".into());
        }
        // Go ahead is set only by a person at a terminal (D3): never from
        // another entrance, nor from inside a session (an agent running
        // `gruntas sessions new` in its shell).
        let at_terminal = self.entrance.or_narrowest() == Entrance::Terminal
            && !matches!(self.origin, Some(Origin::Session { .. }));
        if !at_terminal && self.answer(AskKind::ConfirmStart) == Some(choice::ALWAYS) {
            return Some("only a terminal turns on Go ahead".into());
        }
        None
    }
}

/// Where a session stands: in a decision (`SessionRef`), a held session
/// and a pick-one's candidate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionState {
    /// Running a turn.
    #[default]
    Running,
    /// Waiting on the person: a question held for them (D5, rule 6).
    Waiting,
    /// Its turn done, taking a message (D9): where a finished turn leaves
    /// it, its `SessionEnded { end: Done }` reported. Still held, and
    /// reached by a reply, by its words and by `attach`; a reply to Done
    /// continues it (D14).
    Idle,
    /// Failed or crashed, its work kept: still held, and reached by
    /// `attach` (the crash's own fix, `failure::crashed`) and by a reply,
    /// but never picked by the focus or rule 6.
    Failed,
    /// Stopped (D11, an undo, `stop --all`): the only state never named or
    /// routed to. Its worktree and branch are kept.
    Ended,
    /// Accepted, waiting on its machine for a free slot (D8): it may be
    /// stopped or undone as a running one is. The machine is named (D19).
    Queued,
    /// Accepted, its machine getting the project's clone first (D8,
    /// onboarding A08). The machine is named (D19).
    Cloning,
    /// One a newer side added: shown as running, and never read as ended.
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
    /// `[Not that one]` (D12): with `SessionRef::message` set, that message
    /// was withdrawn before the session read it; with it `None`, it had
    /// been read, or withdrawn already, and nothing was done (the entrance
    /// claims nothing about delivery: it cannot tell the two apart).
    Withdraw,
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
    /// On `sent`: a message, a stop or a withdrawal. Always a message on
    /// `started`.
    #[serde(default, skip_serializing_if = "Act::is_message")]
    pub act: Act,
    /// On `sent` as a message: the message's id, for the entrance's own use
    /// (`[Not that one]`'s `Undo::Message`), never shown. On `sent` as a
    /// withdrawal: the id withdrawn, or `None` when nothing was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StoppedAll {
    #[serde(default)]
    pub stopped: Vec<SessionRef>,
    /// "+ N of yours left running".
    #[serde(default)]
    pub left_running: u32,
    /// Sessions gruntas started that were not stopped: the `steer` setting
    /// kept them, or their stop failed. Said, never dropped silently.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_stopped: u32,
    /// The machines that could not be asked, or did not answer: what runs
    /// there is not known to be stopped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreached: Vec<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// What the action did (D1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum Decision {
    /// A new session took the sentence: running, or accepted and queued or
    /// cloning (`SessionRef::state`).
    Started(SessionRef),
    /// The sentence went to a session already running: as a message, as
    /// its stop, or as the withdrawal of a message (`SessionRef::act`).
    Sent(SessionRef),
    /// Every session gruntas started was stopped (D11).
    StoppedAll(StoppedAll),
    /// Nothing was done: a question with its choices.
    Asked(Asked),
    /// Nothing was done: one short line and one fix (D18).
    Refused(Refusal),
    /// Nothing was done: the rules placed nothing, and the sentence is not
    /// a request for work they would ask `Where?` about ("thanks", "what's
    /// on today?"). Only for a chat: Telegram hands it to the assistant
    /// (D5) and says so. A terminal or an agent is asked instead.
    Unplaced,
    /// One a newer side added: "this machine needs updating".
    #[serde(other)]
    Unknown,
}

impl Decision {
    /// Its kind as the wire says it: `started`, `sent`, `stoppedAll`,
    /// `asked`, `refused`, `unplaced`, or `unknown`.
    pub fn kind(&self) -> &'static str {
        match self {
            Decision::Started(_) => "started",
            Decision::Sent(_) => "sent",
            Decision::StoppedAll(_) => "stoppedAll",
            Decision::Asked(_) => "asked",
            Decision::Refused(_) => "refused",
            Decision::Unplaced => "unplaced",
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
/// **What the registry owes back (U12).** A routing machine that is not the
/// assistant's never acknowledges free text the action left unplaced: it
/// tells the chat once that the text waits for the assistant and leaves the
/// update unacknowledged. The registry keeps such an update for the
/// assistant's machine and hands it there when it returns, within the time
/// it holds updates; an acknowledged one is placed, or refused, for good.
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
        crate::chat::AssistantFlag {
            account: self.account.clone(),
            runs: self.routes,
        }
        .check()
    }
}
