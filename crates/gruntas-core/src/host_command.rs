//! A command one of the person's devices sends a host, and the host's
//! answer (R-HOST-4): `start`, a session in a directory the host announced,
//! on a model it has ready; `take`, a session another host holds moved to
//! this one, into a clone of its repository in a directory it announced
//! (R-HAND-1), so a device that never hosts can move one; `run`, a task a
//! supervisor hands this machine to run in a fresh worktree of its clone of
//! a repository (R-ALLOC-3); `ping`, answered at once (R-STA-7); and the
//! god agent's four (its D1–D5): `read`, a page of a session's transcript;
//! `changes`, what the host's sessions did since a time; `message` and
//! `interrupt`, a steer of a session, held to the host's `steer` setting;
//! and lists and decisions' two (lists-and-decisions spec, D6, D12):
//! `lists`, a machine's lists and decisions, and `decide`, an answer to one
//! of its decisions, held to its `decide` setting; and the assistant's
//! five (the assistant's spec, D4, D6, D9, D11, D15): `repoRead`, a file,
//! the log or a diff of a list's repository; `ledger`, a page of the
//! assistant's ledger; `planStep`, one step of a plan the person approved;
//! `ruleAnswer`, an answer to a decision under a rule; and
//! `assistantRequest`, the person's words to the assistant, answered with
//! its reply. A plan step and a rule answer carry their basis
//! (`assistant::basis`), which the target checks in place of `steer` and
//! `decide`.
//! And `direct`, Direction's one action (its D1): start or continue work
//! from a sentence, answered `directed` with the action's decision
//! (`direction::Decision`). A host older than it answers `unknown_command`,
//! as does one whose daemon has no action installed yet.
//! And `lower`, a setting narrowed (Telegram spec, D10, D11): `remote`,
//! `steer`, `decide` or `permissions`, applied only when it narrows.
//! And `logins`, a machine's logins asked for by another of the person's
//! machines (the login copy spec, R-LOGIN-6): answered `logins`, whose only
//! content is a record sealed again to the asking machine alone
//! (`logins::seal`), since a browser device opens what this module seals.
//! No `remote` level takes it from a browser.
//! A browser device sends what the host's `remote` setting takes
//! (`remote::Remote`): a command above it is refused `remote_too_low`,
//! naming the level that takes it; one no level takes, `not_for_browser`.
//! A browser's steers and answers carry the person as their origin, which
//! the `steer` and `decide` settings (they govern agents) let through, as
//! a terminal's person does (`steer` module docs).
//! An answer too big for the registry's 4 KB (a transcript page, a long
//! list of changes) goes in the command's answer record, up to 64 KB, and
//! the answer itself is `recorded` (`seal_answer_or_record`). A host older
//! than a command refuses it `unknown_command`, which the asking side says
//! as "that machine needs updating" (`needs_updating`). The
//! registry carries them as bytes
//! (`gruntas_api` `send_host_command`, `answer_host_command`), so each is
//! sealed to the person's devices (`e2e::seal_to_person`) and bound to the
//! command's id and the two devices: one moved to another id, or to another
//! pair of devices, does not open.
//!
//! Pure code: the host that runs a command is gruntas-harness's presence
//! thread, and the clients that send one are `gruntas sessions new` and `gruntas sessions take`.
//! A `take` runs there as `gruntas sessions take` runs: the target still asks.

use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, Label};
use crate::protocol::{BudgetLimits, ModelRef, Origin, PermissionMode};
use crate::remote::{Lowered, Remote};
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The longest prompt a `start` carries.
pub const MAX_PROMPT: usize = 256 * 1024;
/// The most sealed bytes the registry takes for a command
/// (`HostCommand::SEALED_BYTES`): a prompt that seals to more is refused
/// before it is sent.
pub const MAX_SEALED: usize = 16 * 1024;
/// The most sealed bytes the registry takes for an answer
/// (`HostCommand::ANSWER_BYTES`).
pub const MAX_ANSWER: usize = 4 * 1024;
/// The longest refusal message an answer carries: one longer is cut, so
/// the answer always fits.
pub const MAX_MESSAGE: usize = 3 * 1024;
/// The longest refusal code an answer carries.
pub const MAX_CODE: usize = 64;

/// What one device asks a host to do. Unknown fields are ignored: a
/// command carrying `permissionMode`, `toolset`, `effort` or `budget` opens,
/// and those are dropped unread. The remote side picks the place, the model
/// and the words, never the permissions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostCommand {
    /// A new session in `cwd`, one of the directories the host announced,
    /// its first turn `prompt` on `model`.
    ///
    /// `sending_session` is the session that sent it, when an agent did
    /// (D4): the started session records it as its parent. Absent, the
    /// started session has no parent.
    Start {
        cwd: String,
        model: ModelRef,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sending_session: Option<String>,
    },
    /// Session `session_id`, held by another host, moved here into `cwd`,
    /// one of the directories the host announced and a clone of the
    /// session's repository: what `gruntas sessions take` there does.
    /// `origin` is where the take came from (D7).
    ///
    /// With `from_log`, the canonical origin of the session's repository
    /// (`presence::normalise_origin`), the host continues the session from
    /// its synced log and pushed commits instead (central state D18): for
    /// a session whose host is asleep, so no handoff can bundle its
    /// uncommitted work, which stays there. `cwd` is then empty: the host
    /// picks its own clone of that repository.
    Take {
        session_id: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<Origin>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_log: Option<String>,
    },
    /// A task a supervisor hands this host (R-ALLOC-3, D8–D14): run once,
    /// in a fresh worktree of the host's own clone of `origin`, from the
    /// sealed job. Answered `started` with the child session's id, or
    /// `refused` with a `RunRefusal`'s code.
    Run(RunTask),
    /// A single command a supervisor hands this host (FL25): run once, with
    /// no agent and no model, in a fresh worktree of the host's own clone of
    /// `origin`, from the sealed job, whose prompt is the command line.
    /// Answered `started` with the session its result is logged in, or
    /// `refused` with a `RunRefusal`'s code. A host older than it refuses it
    /// `unknown_command`, so a command line is never run as a prompt.
    Exec(ExecTask),
    /// An empty request the host answers at once with `pong` (D5, MCP's
    /// `ping`): a liveness check. With `session`, a session registered with
    /// the host's daemon, the answer adds its health and last activity.
    Ping {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// One page of `session`'s transcript, newest first (D3): `page` is
    /// the `next` cursor of the page before, none for the newest. Answered
    /// `page`, through the answer record, or refused `cant_read`.
    Read {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    /// What the host's sessions did since `since` (D4): the host's own
    /// board publish time the asker last saw, RFC 3339, so it is the
    /// host's clock on both sides. Answered `changes`.
    Changes { since: String },
    /// `text` given to `session` (D5): a prompt when it is idle, a steer
    /// when a turn runs. `origin`, always an agent's, is checked against
    /// the host's `steer` setting. Answered `delivered`, or refused.
    Message {
        session: String,
        text: String,
        origin: Origin,
    },
    /// `session`'s running turn stopped (D5), held to the `steer` setting
    /// as a message is. Answered `delivered`, or refused `nothing_running`.
    Interrupt { session: String, origin: Origin },
    /// This machine's lists, and its open and answered decisions (D6,
    /// R-LIST-4, R-DEC-2). Answered `lists`, through the answer record
    /// when it is over 4 KB.
    Lists(ListsQuery),
    /// An answer to one of this machine's decisions (D8–D10), held to its
    /// `decide` setting. Answered `decided`, or refused with a
    /// `lists::Refusal`'s code. Who answered is the device that sent it, as
    /// this host opened it, never what the command says.
    Decide(DecideRequest),
    /// The card of this machine's open decision `decision` sent to the
    /// person's chat again (the chat-first Telegram spec, D8): so they
    /// answer with a tap. Answered `shown`, or refused `no_decision`.
    ShowDecision { decision: String },
    /// A file, the log or a diff of a list's repository (the assistant's
    /// D6), served by the list's owning daemon within D6's limits. Answered
    /// `repository`, or refused naming the limit.
    RepoRead(RepoReadRequest),
    /// A page of the assistant's ledger (D4), on the designated machine.
    /// Answered `ledger`, through the answer record when over 4 KB.
    Ledger(LedgerQuery),
    /// One step of a plan the person approved (D11), on the machine it
    /// names, held to the basis check (`assistant::basis::plan_step`); or
    /// a message or an interrupt on a chat message's word (the chat-first
    /// Telegram spec, D14), its basis citing that message
    /// (`assistant::basis::chat_act`).
    /// Answered `delivered` for a message or an interrupt, `started` for a
    /// delegation, or refused with a `BasisRefusal`'s code.
    PlanStep(PlanStepRequest),
    /// An answer to one of this machine's decisions under a rule (D9),
    /// held to the basis check (`assistant::basis::rule_answer`), or on a
    /// chat message's word (D14, `assistant::basis::chat_act`). Answered
    /// `decided`, or refused with a `BasisRefusal`'s code.
    RuleAnswer(RuleAnswerRequest),
    /// The person's words to the assistant (D15), on the designated
    /// machine: answered `reply` when the run they start ends.
    AssistantRequest(AssistantAsk),
    /// `setting` narrowed to `value` (Telegram spec, D10, D11), taken from
    /// any device at every `remote` level. Answered `lowered` with the
    /// value now set, or refused `widen_on_terminal` for a value wider
    /// than the current one, which only a person at a terminal sets.
    Lower { setting: Lowered, value: String },
    /// What a ring's nonce names (the Telegram spec, D7), on the machine
    /// that rang. Answered `ring`, or refused `unknown_ring` for a nonce it
    /// does not hold or held for over 7 days.
    Ring(crate::ring::RingQuery),
    /// A magic packet for `mac` sent on this machine's own network (FL23),
    /// from the one of its interfaces on `subnet`: for a machine of the
    /// person's that sleeps there, which this one is awake beside, since a
    /// Wake-on-LAN packet crosses no router. Answered `woke`, or refused
    /// `no_such_subnet` when none of this machine's interfaces is on it.
    /// The packet goes only to that subnet's broadcast address, never to
    /// one the command names.
    Wake { mac: String, subnet: String },
    /// Start or continue work from a sentence (Direction, D1): answered
    /// `directed` with the action's decision, or refused `unknown_command`
    /// by a host older than it or with no action installed yet.
    Direct(crate::direction::Request),
    /// A line about work the person asked for at this machine's terminal,
    /// which another of their machines runs (Direction, D14): its outcome,
    /// or that it needs them. Kept for this machine's `gruntas status`.
    /// Answered `recorded`, or refused `unknown_command` by a host older
    /// than it (the running machine keeps the line on its own `status`).
    Outcome { text: String },
    /// This machine's logins, for the machine that sent it (the login copy
    /// spec, R-LOGIN-6, R-LOGIN-7): `have` names the accounts the sender
    /// already has signed in by the vendor's own CLI, which the answer
    /// leaves out. Answered `logins`, through the answer record when over
    /// 4 KB, or refused `unknown_command` by a host older than it. Never
    /// taken from a browser device: `not_for_browser`.
    Logins {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        have: Vec<String>,
    },
}

/// What a `repoRead` asks (the assistant's D6): one read of the repository
/// of the list `list` in `project`, on the machine that owns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoReadRequest {
    pub project: String,
    pub list: String,
    pub read: RepoRead,
}

/// One read of a repository: a file, `git log` or `git diff`. Paths are
/// relative to the worktree; `revisions` is an object name or a range
/// (`a..b`), which the owning daemon validates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "what",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RepoRead {
    File {
        path: String,
    },
    Log {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revisions: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
    Diff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revisions: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
}

/// The most paths one `repoRead` names.
pub const MAX_REPO_PATHS: usize = 32;
/// The longest path or revision a `repoRead` names, in bytes.
pub const MAX_REPO_ARG: usize = 1024;
/// The most bytes one read of a repository answers (D6).
pub const MAX_REPO_READ: usize = 32 * 1024;

/// A `repoRead`'s answer: the text read, redacted and framed as untrusted
/// by the owning daemon, at most `MAX_REPO_READ` bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoText {
    pub text: String,
}

/// What a `ledger` asks: the page after `page`, none for the newest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LedgerQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// One page of the ledger, newest first; `next` reads on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LedgerPage {
    #[serde(default)]
    pub entries: Vec<crate::assistant::LedgerEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// What a `planStep` carries: the step as approved, the origin (an
/// agent's, role `assistant`) and the basis citing its plan and place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlanStepRequest {
    pub step: crate::assistant::Step,
    pub origin: Origin,
    pub basis: crate::assistant::basis::Basis,
}

/// What a `ruleAnswer` carries: the decision, the option, the origin (an
/// agent's, role `assistant`) and the basis citing the rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleAnswerRequest {
    pub decision: String,
    pub choice: crate::lists::Choice,
    pub origin: Origin,
    pub basis: crate::assistant::basis::Basis,
}

/// What an `assistantRequest` carries: the person's words and the session
/// they came from (an attended agent session's, D15).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAsk {
    pub text: String,
    pub origin: Origin,
}

/// The assistant's reply to a request: the run's final output, and the
/// plan or brief it made, when it made one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantReply {
    pub text: String,
    /// A proposed plan's id: `gruntas ok <plan>` approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// A brief's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
}

/// What a `lists` asks: every list, a project's, or one list with its
/// tasks, with the decisions of what it names; `page` reads on from where
/// the answer before stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListsQuery {
    /// Only this project's lists, by its normalised origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// One list, by its key, in `project`, or in every project when none
    /// is given. Its tasks come back too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The `next` of the answer before, to read on; none for the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// The project's other origins, when it has some (projects D7): the
    /// former ones and old spellings its older lists are filed under,
    /// which are its lists too. A machine of before them reads `project`
    /// alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

/// What a `decide` carries: the decision, the answer, and the `Origin` it
/// came from: an agent's (the tools only ever send one; a person's kind is
/// only what the command claims), the answering session and the channel.
/// The origin's `device` is never read: who answered is the device that
/// sent it, as the host opened it (D10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecideRequest {
    pub decision: String,
    pub choice: crate::lists::Choice,
    pub origin: Origin,
    /// A permission prompt's Allow (the Telegram spec, D12): the approval
    /// key's signature over its input hash (`approval::Act::Permission`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<crate::approval::Approval>,
}

/// The longest message text a `message` carries: far within the 16 KB a
/// command seals to.
pub const MAX_STEER_TEXT: usize = 8 * 1024;
/// The longest page cursor a `read` carries.
pub const MAX_CURSOR: usize = 128;
/// The most sealed bytes the registry keeps as a command's answer record
/// (GA02's `answer_record`).
pub const MAX_RECORD: usize = 64 * 1024;

/// The refusal codes of the god agent's commands, beside the older ones
/// (`bad_command`, `host_failed`, `steer_refused`, …).
pub mod refusal {
    /// A host older than the command: "that machine needs updating".
    pub const UNKNOWN_COMMAND: &str = "unknown_command";
    /// No session by that id on the host.
    pub const NO_SESSION: &str = "no_session";
    /// A session the host can't read yet (Codex): "can't read this session yet".
    pub const CANT_READ: &str = "cant_read";
    /// A session the host can't steer yet (Codex, headless, no plugin):
    /// "can't steer this session yet", with the reason.
    pub const CANT_STEER: &str = "cant_steer";
    /// The `steer` setting refused the origin (R-SEC-4).
    pub const STEER_REFUSED: &str = "steer_refused";
    /// An interrupt with no turn running.
    pub const NOTHING_RUNNING: &str = "nothing_running";
    /// A host that knows the command but does not answer it yet: the
    /// god agent's build in progress, its message naming the ticket.
    pub const NOT_YET: &str = "not_yet";
    /// A command no `remote` level takes from a browser device.
    pub const NOT_FOR_BROWSER: &str = "not_for_browser";
    /// A command a browser device may send at a wider `remote` setting
    /// than this host's: the message names the level and how to raise it.
    pub const REMOTE_TOO_LOW: &str = "remote_too_low";
    /// A `lower` whose value widens the setting: only a terminal does that.
    pub const WIDEN_ON_TERMINAL: &str = "widen_on_terminal";
    // A `decide` or `lists` refused carries a `lists::Refusal`'s code
    // (`over_cap`, `unknown_task`, `already_answered`, `not_permitted`, …).
}

/// The words for a refusal from a host older than the command.
pub const NEEDS_UPDATING: &str = "that machine needs updating";

/// One page of a session's transcript (D3, R-GOD-4): redacted and framed
/// as foreign text by the host, newest first, about 12 KB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub session: String,
    pub text: String,
    /// The cursor a `read` names for the page before this one in time;
    /// none at the start of what the host reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// What a host's sessions did since a time (D4, R-GOD-3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangesSince {
    /// The `since` asked.
    pub since: String,
    /// The last change's time (the `since` asked, when there are none),
    /// RFC 3339, the host's clock: the next `since`, which skips nothing.
    pub at: String,
    /// Oldest first.
    pub changes: Vec<Change>,
}

/// One session's state transition or report, one of a list's events, or
/// one of the machine's own auto-upgrade events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub session: String,
    /// RFC 3339, the host's clock.
    pub at: String,
    /// The state it moved to, for a transition, or the one a report set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<crate::status::TaskState>,
    /// A report's summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// For one of a list's events (R-CHG-1), what happened to which list;
    /// `session` is then the session it concerns (the asking one for a
    /// decision opened, the holder otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<ListChange>,
    /// A session's change: the key its session's project is filed under
    /// (an origin, `local:<id>`), as its Task said when it was logged, so a
    /// project's feed is read after the session has left its board
    /// (projects R-PRJ-16). Absent from an older daemon's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// For one of the machine's auto-upgrade events (auto-upgrade
    /// R-AUP-18), what happened to its binaries; `session` is then
    /// `MACHINE_SESSION`, and `summary` says it in words, which is what a
    /// reader older than the event shows. Absent from an older daemon's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<UpgradeChange>,
}

/// What a change's `session` holds for an event of the machine's own, not
/// of a session: an auto-upgrade event (`Change::upgrade`).
pub const MACHINE_SESSION: &str = "machine";

/// One of the machine's auto-upgrade events in `changes` (R-AUP-18), from
/// what the binary-state record says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeChange {
    pub event: UpgradeEvent,
    /// The release the event is about: the one staged, restarted onto,
    /// rolled back from, or that blocked it.
    pub version: String,
    /// The version it ran before, for a restart or a rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Why, for a rollback (the failure), a pause or a block (the error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What happened to the machine's binaries. One this build does not know
/// reads as `other`, rather than refusing the whole answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UpgradeEvent {
    /// A release was verified and staged beside the live binaries.
    Staged,
    /// The daemon restarted onto a new version.
    Restarted,
    /// A new version failed its trial and the last confirmed came back.
    RolledBack,
    /// A second failure in a row paused auto-upgrade.
    Paused,
    /// A release this binary cannot verify blocked it.
    Blocked,
    #[serde(other)]
    Other,
}

/// One of a list's events in `changes` (D13, R-CHG-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListChange {
    pub event: ListEvent,
    pub project: String,
    pub key: String,
    pub title: String,
    /// The decision, for a decision's event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
}

/// What happened to a list. One this build does not know reads as
/// `other`, rather than refusing the whole answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ListEvent {
    DecisionOpened,
    DecisionAnswered,
    ListFinished,
    ListFailed,
    /// The holder's session was deregistered, and no session claimed the
    /// unfinished list within 2 minutes.
    HolderGone,
    #[serde(other)]
    Other,
}

/// The longest session id a `ping` names: one longer is refused as it
/// opens.
pub const MAX_SESSION_ID: usize = 128;

/// What a host knows of a session a `ping` named (D5): its health, and its
/// last activity and the time it answered, both by the host's clock, so a
/// reader computes how long it has been quiet without comparing clocks
/// (D6). A session not registered there is `UNKNOWN` with no activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionPing {
    pub health: crate::status::Health,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<String>,
    /// When the host answered, RFC 3339, its own clock.
    pub at: String,
}

impl SessionPing {
    /// How long the session has been quiet, by the host's clock alone; None
    /// when either time does not read. Never negative.
    pub fn quiet_for(&self) -> Option<jiff::SignedDuration> {
        let at: jiff::Timestamp = self.at.parse().ok()?;
        let last: jiff::Timestamp = self.last_activity.as_deref()?.parse().ok()?;
        Some(at.duration_since(last).max(jiff::SignedDuration::ZERO))
    }
}

/// What a `run` carries. The prompt rides in the job, not here, so a task
/// of any length fits the registry's 16 KB for a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunTask {
    /// The repository, as `presence::normalise_origin` writes it: the host
    /// runs it in the trusted directory it announced with this origin.
    pub origin: String,
    /// The model, resolved on the supervisor's machine (D12): what the call
    /// named, else the default a local subagent there would run on. The
    /// host needs that instance ready, else `no_model`.
    pub model: ModelRef,
    /// The sealed job (R-ALLOC-4): where it is stored and its key. The
    /// host reads it and never spends it, so a fallback machine can read
    /// the same job; the supervisor spends it once a child started.
    pub job: JobRef,
    /// The cap the child runs under: what is left of the supervisor's tree
    /// budget, under the budget rules of the harness it runs on (D12).
    #[serde(default)]
    pub budget: BudgetLimits,
    /// The supervisor's device, in hex. The host refuses a `run` whose
    /// `requestedBy` is not the device it came from.
    pub requested_by: String,
    /// The session that delegated the task, when an agent did (D4): the
    /// child records it as its parent. Absent, the child has no parent.
    /// Nothing sends it yet: a session with a parent is read as a subagent
    /// (not bridged for sync), so the sender waits for the ticket that
    /// settles that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending_session: Option<String>,
    /// The mode the task was asked to run in, when the supervisor says one:
    /// the host runs it in `child_mode` of its own for the directory and
    /// this, so at most `acceptEdits` (A17).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    /// When the supervisor stops waiting for the answer and moves on (D11),
    /// in milliseconds since the Unix epoch: `placement::ANSWER_WAIT` after
    /// it sent the command. Past it, by the host's clock, the host neither
    /// admits the task nor answers `started`, so a task never runs on two
    /// machines because one was slow to answer.
    pub not_after_ms: i64,
    /// The URL a machine with no clone clones the repository from (FL21):
    /// the supervisor's origin, with any user or password left out, so the
    /// target's own git credentials are the ones used. None for a
    /// repository with no origin, and from a supervisor older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_url: Option<String>,
    /// Where the target reads the history the job's base stands on when
    /// it cannot get it from the origin (FL22): the supervisor's direct
    /// addresses and the key the transfer is sealed with. None when no
    /// direct path is offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryOffer>,
}

/// A supervisor's offer of a repository's history over a direct path
/// between the two machines (FL22), never through the registry: the
/// target dials one of `addresses` (`host:port`, a tailnet or LAN address)
/// and says which commits it has; the supervisor answers with a git bundle
/// of the rest. Both ways are sealed under `key` (`e2e::seal_history`),
/// fresh for the job, which reaches the target only inside this sealed and
/// signed command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HistoryOffer {
    pub addresses: Vec<String>,
    /// 64 hex digits.
    pub key: String,
}

/// What an `exec` carries (FL25). The command line rides in the job, as a
/// `run`'s prompt does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecTask {
    /// The repository, as `presence::normalise_origin` writes it: the host
    /// runs the command in a worktree of the trusted directory it announced
    /// with this origin.
    pub origin: String,
    /// The sealed job: the caller's state, and the command line as its
    /// prompt. Read and never spent, as a `run`'s.
    pub job: JobRef,
    /// Globs, relative to the command's working directory, of the files it
    /// writes that go back to the caller (`MAX_ARTIFACTS`, each at most
    /// `MAX_ARTIFACT_GLOB` bytes). Nothing else does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<String>,
    /// The supervisor's device, in hex, held to the device it came from.
    pub requested_by: String,
    /// As a `run`'s: past it, by the host's clock, the host neither runs the
    /// command nor answers `started`.
    pub not_after_ms: i64,
}

/// The most artifact globs an `exec` carries, and the longest one.
pub const MAX_ARTIFACTS: usize = 64;
pub const MAX_ARTIFACT_GLOB: usize = 256;

/// A model as a call may name it (D12): an instance (`claude:work`), a
/// model id, both (the wire's `ModelRef`), or neither.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl From<ModelRef> for ModelChoice {
    fn from(m: ModelRef) -> ModelChoice {
        ModelChoice {
            instance: Some(m.instance),
            model: Some(m.model),
        }
    }
}

/// Where a sealed job is: a transport artifact (`e2e::seal_transport`)
/// stored under `session`, and the key that opens it, which reaches the
/// host only inside this sealed command, never the registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobRef {
    /// The session the transport is stored under, and bound to.
    pub session: String,
    /// The transport's slug.
    pub transport: String,
    /// The transport's key, 64 hex digits.
    pub key: String,
}

/// Why a host would not run a handed-over task (R-ALLOC-3). Each is a
/// refusal before the child started, so the supervisor moves to its next
/// candidate (D11); `code` is what `HostAnswer::Refused` carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunRefusal {
    /// No trusted directory here has the repository's origin (D7).
    NoClone,
    /// No ready instance here for the model asked (D6).
    NoModel,
    /// Every agent slot here is taken (D9).
    NoSlot,
    /// This machine takes no handed-over tasks (`gruntas server accept off`, D14).
    NotAccepting,
    /// This machine draws from its battery (R-SRV-8): it takes work again on
    /// mains power.
    OnBattery,
    /// The child's lease was refused as over the person's machine limit (D15).
    MachineLimit,
    /// The job did not open, or did not apply here, or the `run` came past
    /// its `notAfterMs`.
    BadJob,
    /// A clone gruntas made for the task holds code-running files that are
    /// not those the supervisor trusted (FL21): the person is asked.
    Untrusted,
}

impl RunRefusal {
    pub const ALL: [RunRefusal; 8] = [
        RunRefusal::NoClone,
        RunRefusal::NoModel,
        RunRefusal::NoSlot,
        RunRefusal::NotAccepting,
        RunRefusal::OnBattery,
        RunRefusal::MachineLimit,
        RunRefusal::BadJob,
        RunRefusal::Untrusted,
    ];

    pub fn code(self) -> &'static str {
        match self {
            RunRefusal::NoClone => "no_clone",
            RunRefusal::NoModel => "no_model",
            RunRefusal::NoSlot => "no_slot",
            RunRefusal::NotAccepting => "not_accepting",
            RunRefusal::OnBattery => "on_battery",
            RunRefusal::MachineLimit => "machine_limit",
            RunRefusal::BadJob => "bad_job",
            RunRefusal::Untrusted => "untrusted",
        }
    }

    pub fn of(code: &str) -> Option<RunRefusal> {
        RunRefusal::ALL.into_iter().find(|r| r.code() == code)
    }

    /// The answer refusing, with `message` its fix line.
    pub fn answer(self, message: impl Into<String>) -> HostAnswer {
        HostAnswer::refused(self.code(), message)
    }
}

/// The command types a host runs.
const KNOWN: [&str; 23] = [
    "logins",
    "outcome",
    "direct",
    "start",
    "take",
    "run",
    "exec",
    "ping",
    "read",
    "changes",
    "message",
    "interrupt",
    "lists",
    "decide",
    "repoRead",
    "ledger",
    "planStep",
    "ruleAnswer",
    "assistantRequest",
    "lower",
    "ring",
    "showDecision",
    "wake",
];

/// The assistant's command types: a host before them refuses each
/// `unknown_command`, said as `NEEDS_UPDATING`.
pub const ASSISTANT_COMMANDS: [&str; 5] = [
    "repoRead",
    "ledger",
    "planStep",
    "ruleAnswer",
    "assistantRequest",
];

/// The host's answer to a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostAnswer {
    /// The session started: its first turn runs on the host.
    Started { session_id: String },
    /// The session moved here: this host holds it now.
    Taken { session_id: String },
    /// Nothing started, or nothing moved. `message` is the fix line.
    Refused { code: String, message: String },
    /// A decision's card is on its way to the person's chat (`showDecision`).
    Shown { decision: String },
    /// The answer to a `ping`: empty for a machine, a session's status for
    /// a session.
    Pong {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionPing>,
        /// The machine's `remote` level (`Remote::name`), which the Mini
        /// App's Settings shows and lowers from (the chat-first Telegram
        /// spec, D10). None from an older machine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote: Option<String>,
    },
    /// The answer is in the command's answer record (`open_record`): it
    /// did not fit the 4 KB an answer is.
    Recorded,
    /// The answer to a `read`.
    Page(TranscriptPage),
    /// The answer to a `changes`.
    Changes(ChangesSince),
    /// A `message` or `interrupt` reached the session.
    Delivered { session: String },
    /// The answer to a `lists`. Its text is another machine's: the asker
    /// cleans it again (`lists::clean`) and frames it as the sessions' own
    /// before an agent reads it (D11).
    Lists(Box<crate::lists::ListsPage>),
    /// The answer to a `decide`: the decision with the answer that won,
    /// which is the one sent (D8), read as a `lists` answer is.
    Decided(Box<crate::lists::Decision>),
    /// The answer to a `repoRead`.
    Repository(RepoText),
    /// The answer to a `ledger`. Its notes are the runs' own text: the
    /// asker frames them as untrusted (D4).
    Ledger(Box<LedgerPage>),
    /// The answer to an `assistantRequest`.
    Reply(Box<AssistantReply>),
    /// The answer to a `lower`: the setting and the value it has now.
    Lowered { setting: Lowered, value: String },
    /// The answer to a `ring`: what the nonce names.
    Ring(Box<crate::ring::Rang>),
    /// A `wake`'s magic packet was sent, on `subnet`. Nothing says the
    /// machine woke: its own announcement does.
    Woke { subnet: String },
    /// How an add's order (`addMachine`, `add_machine::Order`) ended on
    /// the machine it was sealed to, once it ended there for good: `added`,
    /// `elsewhere`, `failed`, or the refusal's code. Sent so the registry
    /// stops delivering it; nothing here is the browser's to act on.
    AddEnded { outcome: String },
    /// The answer to a `direct`: what the action did.
    Directed(Box<crate::direction::Decision>),
    /// The answer to a `logins`: one record, in hex, sealed again to the
    /// asking machine alone (`logins::seal`, opened with `logins::open`).
    /// Everything the holder says is inside it: nothing travels beside it.
    Logins { sealed: String },
}

impl HostAnswer {
    pub fn refused(code: &str, message: impl Into<String>) -> HostAnswer {
        HostAnswer::Refused {
            code: code.into(),
            message: message.into(),
        }
    }

    /// Whether this is a host older than the command saying it knows no
    /// such command: said as `NEEDS_UPDATING`.
    pub fn needs_updating(&self) -> bool {
        matches!(self, HostAnswer::Refused { code, .. } if code == refusal::UNKNOWN_COMMAND)
    }

    /// A refusal as the god agent's tools say it, of the machine `name`:
    /// an older host's as "that machine needs updating", any other as its
    /// own fix line. None for an answer that is no refusal.
    pub fn refusal_line(&self, name: &str) -> Option<String> {
        match self {
            _ if self.needs_updating() => Some(format!(
                "{name}: {NEEDS_UPDATING}. Its gruntas does not know this question yet, so update gruntas there"
            )),
            HostAnswer::Refused { message, .. } => Some(format!("{name}: {message}")),
            _ => None,
        }
    }
}

/// What a command and its answer are bound to: the command's id, lower
/// case as the registry keeps it, then the device it is from and the
/// device it is to. Both ids are 16 bytes, so the id is the rest.
pub fn binding(id: &str, from: &DeviceId, to: &DeviceId) -> Vec<u8> {
    [id.to_ascii_lowercase().as_bytes(), &from.0, &to.0].concat()
}

/// `c` sealed by `me` to the person's devices, for `to` to open, under
/// `id`: a fresh random UUID of the sender's, which the registry keys it by.
pub fn seal_command(
    c: &HostCommand,
    id: &str,
    me: &DeviceId,
    to: &DeviceId,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<Vec<u8>, String> {
    if let HostCommand::Start { prompt, .. } = c
        && prompt.len() > MAX_PROMPT
    {
        return Err(format!(
            "the prompt is {} bytes, more than a host takes ({MAX_PROMPT})",
            prompt.len()
        ));
    }
    let json = serde_json::to_vec(c).map_err(|e| format!("the command does not encode: {e}"))?;
    let sealed = e2e::seal_to_person(
        keys,
        current_generation,
        Label::HostCommand,
        &binding(id, me, to),
        &json,
    )
    .map_err(|e| e.0)?;
    if sealed.len() > MAX_SEALED {
        return Err(format!(
            "the command seals to {} bytes, more than the server carries ({MAX_SEALED}). Shorten the prompt",
            sealed.len()
        ));
    }
    Ok(sealed)
}

/// A command delivered to `me` under `id`, said to be `from`, opened. `Err`
/// is one that does not open, which gets no answer: an answer would need a
/// key the sender proved it holds. `Ok(Err(answer))` opened but cannot run
/// — an unknown `type`, a prompt too long, a browser's command above
/// `remote`, this host's setting — and `answer` is what to send.
///
/// The sender must be on the verified list `chain`, and not the recovery
/// device, which runs nothing; the command must be sealed under the list's
/// current generation, since a device removed since still holds the older
/// ones. Whether it is a browser is its kind on that list.
#[allow(clippy::too_many_arguments)]
pub fn open_command(
    sealed: &[u8],
    id: &str,
    from: &DeviceId,
    me: &DeviceId,
    keys: &UserKeys,
    chain: &Chain,
    remote: Remote,
) -> Result<Result<HostCommand, HostAnswer>, String> {
    // Bounded by what a host takes, not by what today's registry carries:
    // a registry that carries more meets the host's own limit.
    let json = open(
        sealed,
        MAX_PROMPT + MAX_SEALED,
        Label::HostCommand,
        &binding(id, from, me),
        from,
        keys,
        chain,
        "command",
    )?;
    let typed: serde_json::Value = serde_json::from_slice(&json)
        .map_err(|_| format!("the command from {from} is not JSON"))?;
    let devices = chain.devices();
    let browser = devices
        .iter()
        .any(|d| d.id() == *from && d.kind == Kind::Browser);
    let machine = devices
        .iter()
        .find(|d| d.id() == *me)
        .map_or("this machine", |d| d.name.as_str());
    Ok(admit(
        typed,
        from,
        browser.then_some(Browser { remote, machine }),
    ))
}

/// What a host takes from a browser device: its `remote` setting, and its
/// own name on the list, which a refusal names.
#[derive(Debug, Clone, Copy)]
pub struct Browser<'a> {
    pub remote: Remote,
    pub machine: &'a str,
}

/// A command opened from `from` as JSON, judged: `Err` is the refusal to
/// answer with. `browser` is set when `from` is a browser device, which
/// takes what its `remote` setting takes and whose steers carry the
/// person's origin.
pub fn admit(
    typed: serde_json::Value,
    from: &DeviceId,
    browser: Option<Browser<'_>>,
) -> Result<HostCommand, HostAnswer> {
    let kind = typed
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or_default()
        .to_string();
    // A take from the synced log (central state D18) is what a browser may
    // ask, as `continue`: a handoff's take it never sends.
    let asked = if kind == "take" && typed.get("fromLog").is_some_and(|p| !p.is_null()) {
        "continue".to_string()
    } else {
        kind.clone()
    };
    if let Some(b) = browser
        && !b.remote.takes(&asked)
    {
        return Err(match Remote::needed(&asked) {
            Some(needed) => HostAnswer::refused(
                refusal::REMOTE_TOO_LOW,
                format!(
                    "{0} doesn't take this from a phone. On {0}, run gruntas remote {1}.",
                    b.machine,
                    needed.name()
                ),
            ),
            None => HostAnswer::refused(
                refusal::NOT_FOR_BROWSER,
                format!(
                    "a browser may send only {}, not {:?}",
                    Remote::Full.commands().join(", "),
                    kind.escape_debug().to_string()
                ),
            ),
        });
    }
    let browser = browser.is_some();
    if !KNOWN.contains(&kind.as_str()) {
        return Err(HostAnswer::refused(
            "unknown_command",
            format!("this machine does not know the command {kind:?}. Upgrade gruntas on it"),
        ));
    }
    let c: HostCommand = match serde_json::from_value(typed) {
        Ok(c) => c,
        Err(e) => {
            return Err(HostAnswer::refused(
                "bad_command",
                format!(
                    "the {kind} command does not read: {}",
                    e.to_string().escape_debug()
                ),
            ));
        }
    };
    // A request this host cannot read all of (a newer reply-to, harness,
    // origin or answer) is not acted on as if the field were absent:
    // refused as an older host refuses a command it does not know.
    if let HostCommand::Direct(r) = &c
        && let Some(what) = r.newer()
    {
        return Err(HostAnswer::refused(
            refusal::UNKNOWN_COMMAND,
            format!("this machine does not know {what} yet. Upgrade gruntas on it"),
        ));
    }
    if let HostCommand::Start { prompt, .. } = &c
        && prompt.len() > MAX_PROMPT
    {
        return Err(HostAnswer::refused(
            "prompt_too_long",
            format!(
                "the prompt is {} bytes, more than this machine takes ({MAX_PROMPT}). Send a shorter one",
                prompt.len()
            ),
        ));
    }
    // Who the result is for is the device the command is bound to.
    if let HostCommand::Run(RunTask { requested_by, .. }) = &c
        && *requested_by != from.to_string()
    {
        return Err(HostAnswer::refused(
            "bad_command",
            format!(
                "the task says it is from {}, not from {from}, which sent it",
                requested_by.escape_debug()
            ),
        ));
    }
    if let HostCommand::Exec(ExecTask { requested_by, .. }) = &c
        && *requested_by != from.to_string()
    {
        return Err(HostAnswer::refused(
            "bad_command",
            format!(
                "the command says it is from {}, not from {from}, which sent it",
                requested_by.escape_debug()
            ),
        ));
    }
    // Passed on to the registry and to the transport's open.
    if let HostCommand::Run(RunTask { job, .. }) | HostCommand::Exec(ExecTask { job, .. }) = &c
        && !(session_id_shaped(&job.session) && slug_shaped(&job.transport) && key_shaped(&job.key))
    {
        return Err(RunRefusal::BadJob.answer("the task's job is not named as a stored job is. Send it again from an up-to-date gruntas"));
    }
    // Matched against the worktree's paths only, but bounded and printable.
    if let HostCommand::Exec(ExecTask { artifacts, .. }) = &c
        && (artifacts.len() > MAX_ARTIFACTS
            || artifacts.iter().any(|g| {
                g.trim().is_empty()
                    || g.len() > MAX_ARTIFACT_GLOB
                    || g.chars().any(char::is_control)
            }))
    {
        return Err(HostAnswer::refused(
            "bad_command",
            format!(
                "the command's artifacts are not globs this host takes: at most {MAX_ARTIFACTS}, each 1 to {MAX_ARTIFACT_GLOB} printable bytes"
            ),
        ));
    }
    // Only ever looked up, but bounded and printable.
    if let HostCommand::Ping { session: Some(s) } = &c
        && (s.is_empty() || s.len() > MAX_SESSION_ID || s.chars().any(char::is_control))
    {
        return Err(HostAnswer::refused(
            "bad_command",
            "the ping names no session id this host takes",
        ));
    }
    // Passed on as an argument: only ever a session id.
    if let HostCommand::Take { session_id, .. } = &c
        && !session_id_shaped(session_id)
    {
        return Err(HostAnswer::refused(
            "bad_command",
            format!(
                "{:?} is not a session id",
                session_id.escape_debug().to_string()
            ),
        ));
    }
    if let HostCommand::Take {
        from_log: Some(project),
        ..
    } = &c
        && (project.is_empty()
            || project.chars().count() > crate::lists::MAX_NOTE
            || crate::lists::clean(project) != *project)
    {
        return Err(HostAnswer::refused(
            "bad_command",
            "a continue names no repository this host takes",
        ));
    }
    if let Some(why) = god_unfit(&c, browser) {
        return Err(HostAnswer::refused("bad_command", why));
    }
    Ok(c)
}

/// Why a god agent's command does not run, as it opens: a session that is
/// no session id (it names a file there), a cursor or text out of bounds,
/// a time that does not read, a steer whose origin is not an agent's (the
/// tools only ever send an agent's, and a person's would pass the
/// `steer` setting unchecked).
fn god_unfit(c: &HostCommand, browser: bool) -> Option<String> {
    let session = |s: &str| {
        (!session_id_shaped(s))
            .then(|| format!("{:?} is not a session id", s.escape_debug().to_string()))
    };
    match c {
        HostCommand::Read { session: s, page } => session(s).or_else(|| page.as_ref().filter(|p| p.is_empty() || p.len() > MAX_CURSOR || p.chars().any(char::is_control)).map(|_| "the read names no page cursor this host takes".into())),
        HostCommand::Changes { since } => since.parse::<jiff::Timestamp>().is_err().then(|| format!("{:?} is not a time", since.escape_debug().to_string())),
        HostCommand::Message { session: s, text, origin } => session(s).or_else(|| (text.trim().is_empty() || text.len() > MAX_STEER_TEXT).then(|| format!("the message is empty or longer than {MAX_STEER_TEXT} bytes"))).or_else(|| agent_origin(origin, browser)),
        HostCommand::Interrupt { session: s, origin } => session(s).or_else(|| agent_origin(origin, browser)),
        HostCommand::Lists(q) => lists_unfit(q),
        HostCommand::ShowDecision { decision } => (!session_id_shaped(decision)).then(|| format!("{:?} is not a decision id", decision.escape_debug().to_string())),
        HostCommand::Decide(d) => decide_unfit(d, browser),
        HostCommand::RepoRead(r) => repo_unfit(r),
        HostCommand::Ledger(q) => q.page.as_ref().filter(|p| p.is_empty() || p.len() > MAX_CURSOR || p.chars().any(char::is_control)).map(|_| "the ledger command names no page cursor this host takes".into()),
        HostCommand::PlanStep(p) => assistant_origin(&p.origin).or_else(|| match &p.basis.cites {
            crate::assistant::basis::Cites::Step { plan, .. } => name_unfit("plan's id", plan, crate::lists::MAX_NAME),
            // On a chat message's word (D14): a message or an interrupt, never new work.
            crate::assistant::basis::Cites::Chat { message } => chat_message_unfit(*message).or_else(|| matches!(p.step, crate::assistant::Step::Delegate { .. }).then(|| "new work is delegated only by a plan the person approved".into())),
            crate::assistant::basis::Cites::Rule { .. } => Some("a plan step cites its plan and place, or the chat message it carries out".into()),
        }).or_else(|| p.step.check().err().map(|r| r.to_string())),
        HostCommand::RuleAnswer(r) => assistant_origin(&r.origin)
            .or_else(|| (!session_id_shaped(&r.decision)).then(|| format!("{:?} is not a decision id", r.decision.escape_debug().to_string())))
            .or_else(|| match &r.choice {
                crate::lists::Choice::Option(o) if crate::lists::OPTION_IDS.contains(&o.as_str()) => None,
                _ => Some("a rule answers with an option, a to f".into()),
            })
            .or_else(|| match &r.basis.cites {
                crate::assistant::basis::Cites::Rule { rule } => name_unfit("rule's id", rule, crate::lists::MAX_NAME),
                crate::assistant::basis::Cites::Chat { message } => chat_message_unfit(*message),
                crate::assistant::basis::Cites::Step { .. } => Some("a rule answer cites its rule, or the chat message it carries out".into()),
            }),
        HostCommand::Take { origin: Some(o), .. } => no_role(o),
        HostCommand::AssistantRequest(a) => agent_origin(&a.origin, browser).or_else(|| (a.text.trim().is_empty() || a.text.len() > MAX_STEER_TEXT).then(|| format!("the request is empty or longer than {MAX_STEER_TEXT} bytes"))),
        HostCommand::Wake { mac, subnet } => crate::presence::mac_bytes(mac).is_none().then(|| "the wake command names no hardware address this host takes".into()).or_else(|| crate::presence::subnet_of(subnet).is_none().then(|| "the wake command names no subnet this host takes".into())),
        HostCommand::Direct(r) => r.unfit(),
        HostCommand::Outcome { text } => (text.trim().is_empty() || text.len() > MAX_STEER_TEXT || text.chars().any(|c| c.is_control() && c != '\n')).then(|| format!("the outcome is empty, longer than {MAX_STEER_TEXT} bytes, or not printable")),
        HostCommand::Logins { have } => (have.len() > crate::logins::MAX_HAVE || have.iter().any(|a| !crate::logins::account_fits(a))).then(|| format!("the logins command names more than {} accounts, or one whose name is empty, too long or not printable", crate::logins::MAX_HAVE)),
        HostCommand::Lower { setting, value } => setting.rank(value).is_none().then(|| format!("{:?} is no {} setting. Use {}", value.escape_debug().to_string(), setting.name(), setting.values().join(", "))),
        _ => None,
    }
}

/// A name a `lists` or `decide` carries, compared and shown: within `most`
/// characters, not empty, and nothing `lists::clean` would take out, so
/// one name never passes for another (`ab ` or `a\u{200b}b` for `ab`).
fn name_unfit(what: &str, s: &str, most: usize) -> Option<String> {
    (s.is_empty() || s.chars().count() > most || crate::lists::clean(s) != s).then(|| {
        format!("the {what} is empty, longer than {most} characters or not printable as given")
    })
}

fn lists_unfit(q: &ListsQuery) -> Option<String> {
    use crate::lists::{MAX_NAME, MAX_NOTE};
    q.project
        .as_deref()
        .and_then(|p| name_unfit("project", p, MAX_NOTE))
        .or_else(|| {
            (q.also.len() > crate::store::project::MAX_ORIGINS
                || (q.project.is_none() && !q.also.is_empty()))
            .then(|| "the lists command names too many origins, or origins with no project".into())
        })
        .or_else(|| {
            q.also
                .iter()
                .find_map(|p| name_unfit("project", p, MAX_NOTE))
        })
        .or_else(|| {
            q.key
                .as_deref()
                .and_then(|k| name_unfit("list's key", k, MAX_NAME))
        })
        .or_else(|| {
            q.page
                .as_ref()
                .filter(|p| p.is_empty() || p.len() > MAX_CURSOR || p.chars().any(char::is_control))
                .map(|_| "the lists command names no page cursor this host takes".into())
        })
}

/// The `decide` an agent on another device sends. A person's origin is
/// refused, as a steer's is: it would pass the `decide` setting on the
/// command's word alone (D9, D10).
fn decide_unfit(d: &DecideRequest, browser: bool) -> Option<String> {
    use crate::lists::{Choice, MAX_ANSWER_TEXT, MAX_VIA, OPTION_IDS, clean};
    let choice = match &d.choice {
        Choice::Option(o) => (!OPTION_IDS.contains(&o.as_str())).then(|| {
            format!(
                "an option is named a to f, not {:?}",
                o.escape_debug().to_string()
            )
        }),
        Choice::Text(t) => {
            let n = clean(t).chars().count();
            (n == 0 || n > MAX_ANSWER_TEXT)
                .then(|| format!("the answer is empty or longer than {MAX_ANSWER_TEXT} characters"))
        }
    };
    (!session_id_shaped(&d.decision))
        .then(|| {
            format!(
                "{:?} is not a decision id",
                d.decision.escape_debug().to_string()
            )
        })
        .or(choice)
        .or_else(|| {
            d.origin
                .via
                .as_deref()
                .and_then(|v| name_unfit("answer's channel", v, MAX_VIA))
        })
        .or_else(|| {
            (!browser && d.origin.kind != crate::protocol::OriginKind::Agent)
                .then(|| "an answer from another device comes from an agent, and says which".into())
        })
        .or_else(|| {
            (!browser
                && !d
                    .origin
                    .session_id
                    .as_deref()
                    .is_some_and(session_id_shaped))
            .then(|| "an agent's answer names its session".into())
        })
        .or_else(|| {
            (browser
                && (d.origin.kind != crate::protocol::OriginKind::Person
                    || d.origin.session_id.is_some()))
            .then(|| "a browser's answer is the person's own, naming no session".into())
        })
        .or_else(|| no_role(&d.origin))
}

/// A browser is the person at it, confirmed there (D5, D9): its steer's
/// origin is the person's. Any other device sends an agent's. Neither
/// carries a role: `assistant` goes only on `planStep` and `ruleAnswer`,
/// which carry a basis, so an agent's own steer or answer never passes for
/// the assistant's.
fn agent_origin(o: &Origin, browser: bool) -> Option<String> {
    use crate::protocol::OriginKind::{Agent, Person};
    match (browser, &o.kind) {
        (false, Agent) | (true, Person) => None,
        (false, _) => {
            Some("a steer from another device comes from an agent, and says which".into())
        }
        (true, _) => Some("a steer from a browser is the person's own".into()),
    }
    .or_else(|| no_role(o))
}

/// The `repoRead` an assistant's run sends: the list named as `lists`
/// names one, at most `MAX_REPO_PATHS` paths and each path or revision
/// within `MAX_REPO_ARG` bytes and printable. What D6 holds the read to
/// beyond its shape is the owning daemon's.
fn repo_unfit(r: &RepoReadRequest) -> Option<String> {
    use crate::lists::{MAX_NAME, MAX_NOTE};
    let arg = |what: &str, s: &str| {
        (s.is_empty() || s.len() > MAX_REPO_ARG || s.chars().any(|c| c.is_control())).then(|| {
            format!("the {what} is empty, longer than {MAX_REPO_ARG} bytes or not printable")
        })
    };
    let (revisions, paths): (Option<&String>, &[String]) = match &r.read {
        RepoRead::File { path } => (None, std::slice::from_ref(path)),
        RepoRead::Log { revisions, paths } | RepoRead::Diff { revisions, paths } => {
            (revisions.as_ref(), paths)
        }
    };
    name_unfit("project", &r.project, MAX_NOTE)
        .or_else(|| name_unfit("list's key", &r.list, MAX_NAME))
        .or_else(|| {
            (paths.len() > MAX_REPO_PATHS)
                .then(|| format!("the read names more than {MAX_REPO_PATHS} paths"))
        })
        .or_else(|| paths.iter().find_map(|p| arg("path", p)))
        .or_else(|| revisions.and_then(|v| arg("revision", v)))
}

/// The assistant's actions come from an agent with the role assistant and
/// carry nothing the approved step's hash or the rule doesn't cover: no
/// session, attendance or relay of their own.
fn assistant_origin(o: &Origin) -> Option<String> {
    if o.kind != crate::protocol::OriginKind::Agent
        || o.role != Some(crate::protocol::OriginRole::Assistant)
    {
        return Some("the assistant's actions come from an agent with the role assistant".into());
    }
    (o.session_id.is_some() || o.attendance.is_some() || o.via.is_some())
        .then(|| "the assistant's actions name no session, attendance or relay of their own".into())
}

/// A chat message's id as Telegram numbers them: above 0.
fn chat_message_unfit(message: i64) -> Option<String> {
    (message <= 0).then(|| "the chat message's id is not one Telegram gives".into())
}

fn no_role(o: &Origin) -> Option<String> {
    o.role
        .is_some()
        .then(|| "only the assistant's plan steps and rule answers carry a role".into())
}

/// `a`, `me`'s answer to the command `id` from `to`, sealed for `to`. A
/// refusal's code and message are cut to `MAX_CODE` and `MAX_MESSAGE` bytes
/// of JSON, so it always fits what the registry takes.
pub fn seal_answer(
    a: &HostAnswer,
    id: &str,
    me: &DeviceId,
    to: &DeviceId,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<Vec<u8>, String> {
    let sealed = seal_any_size(a, id, me, to, keys, current_generation)?;
    if sealed.len() > MAX_ANSWER {
        return Err(format!(
            "the answer seals to {} bytes, more than the registry carries ({MAX_ANSWER})",
            sealed.len()
        ));
    }
    Ok(sealed)
}

/// `seal_answer` with no limit on the size.
fn seal_any_size(
    a: &HostAnswer,
    id: &str,
    me: &DeviceId,
    to: &DeviceId,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<Vec<u8>, String> {
    let a = match a {
        HostAnswer::Refused { code, message } => HostAnswer::Refused {
            code: cut(code, MAX_CODE),
            message: cut(message, MAX_MESSAGE),
        },
        done => done.clone(),
    };
    let json = serde_json::to_vec(&a).map_err(|e| format!("the answer does not encode: {e}"))?;
    e2e::seal_to_person(
        keys,
        current_generation,
        Label::HostAnswer,
        &binding(id, me, to),
        &json,
    )
    .map_err(|e| e.0)
}

/// `a`, too big for an answer, sealed as the command `id`'s answer record:
/// bound as the answer is, under a label of its own, at most `MAX_RECORD`
/// bytes. A record holds a whole answer, never another `recorded`.
pub fn seal_record(
    a: &HostAnswer,
    id: &str,
    me: &DeviceId,
    to: &DeviceId,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<Vec<u8>, String> {
    if matches!(a, HostAnswer::Recorded) {
        return Err("an answer record holds an answer, not a pointer to one".into());
    }
    let json = serde_json::to_vec(a).map_err(|e| format!("the answer does not encode: {e}"))?;
    let sealed = e2e::seal_to_person(
        keys,
        current_generation,
        Label::AnswerRecord,
        &binding(id, me, to),
        &json,
    )
    .map_err(|e| e.0)?;
    if sealed.len() > MAX_RECORD {
        return Err(format!(
            "the answer seals to {} bytes, more than an answer record carries ({MAX_RECORD})",
            sealed.len()
        ));
    }
    Ok(sealed)
}

/// The command `id`'s answer record from `from`, the host, opened by `me`:
/// held to the device list as `open_answer` is.
pub fn open_record(
    sealed: &[u8],
    id: &str,
    from: &DeviceId,
    me: &DeviceId,
    keys: &UserKeys,
    chain: &Chain,
) -> Result<HostAnswer, String> {
    let json = open(
        sealed,
        MAX_RECORD,
        Label::AnswerRecord,
        &binding(id, from, me),
        from,
        keys,
        chain,
        "answer record",
    )?;
    match serde_json::from_slice(&json) {
        Ok(HostAnswer::Recorded) => Err(format!("the answer record from {from} points at another")),
        Ok(a) => Ok(a),
        Err(e) => Err(format!(
            "the answer record from {from} does not read: {}",
            e.to_string().escape_debug()
        )),
    }
}

/// `a` sealed as `seal_answer` seals it when that fits the registry's 4 KB;
/// else the answer is `recorded` and the second bytes are its answer
/// record, which the host writes before it answers.
pub fn seal_answer_or_record(
    a: &HostAnswer,
    id: &str,
    me: &DeviceId,
    to: &DeviceId,
    keys: &UserKeys,
    current_generation: u32,
) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let sealed = seal_any_size(a, id, me, to, keys, current_generation)?;
    if sealed.len() <= MAX_ANSWER {
        return Ok((sealed, None));
    }
    let record = seal_record(a, id, me, to, keys, current_generation)?;
    Ok((
        seal_answer(&HostAnswer::Recorded, id, me, to, keys, current_generation)?,
        Some(record),
    ))
}

/// The answer `from`, the host, gave `me` to the command `id`, opened: the
/// host must be on the verified list `chain`, as `open_command` holds the
/// sender to it.
pub fn open_answer(
    sealed: &[u8],
    id: &str,
    from: &DeviceId,
    me: &DeviceId,
    keys: &UserKeys,
    chain: &Chain,
) -> Result<HostAnswer, String> {
    let json = open(
        sealed,
        MAX_ANSWER,
        Label::HostAnswer,
        &binding(id, from, me),
        from,
        keys,
        chain,
        "answer",
    )?;
    serde_json::from_slice(&json).map_err(|e| {
        format!(
            "the answer from {from} does not read: {}",
            e.to_string().escape_debug()
        )
    })
}

/// The checks both opens share: the device on the list and not the
/// recovery kit, the bytes within `most`, the generation the list's
/// current one, then the seal.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open(
    sealed: &[u8],
    most: usize,
    label: Label,
    binding: &[u8],
    from: &DeviceId,
    keys: &UserKeys,
    chain: &Chain,
    what: &str,
) -> Result<Vec<u8>, String> {
    let listed = chain
        .devices()
        .iter()
        .find(|d| d.id() == *from)
        .ok_or_else(|| {
            format!("the {what} is from device {from}, which is not on your device list")
        })?;
    if listed.kind == Kind::Recovery {
        return Err(format!(
            "the {what} is from your recovery kit, which sends nothing"
        ));
    }
    if sealed.len() > most {
        return Err(format!(
            "the {what} from {from} is {} bytes, more than {most}",
            sealed.len()
        ));
    }
    let generation = e2e::person_generation(sealed).map_err(|e| e.0)?;
    if generation < chain.generation() {
        return Err(format!(
            "the {what} from {from} is sealed under user key generation {generation}, older than the generation {} your device list names current",
            chain.generation()
        ));
    }
    e2e::open_from_person(sealed, label, binding, keys).map_err(|e| e.0)
}

/// Whether `s` is a session id as text: 8-4-4-4-12 hex digits.
pub fn session_id_shaped(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Whether `s` is a registry slug as text: 1–64 ASCII letters, digits,
/// `_` and `-`. A transport named anywhere (a `run`'s job, a child's
/// `task.result`) is held to it before it is passed on.
pub fn slug_shaped(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `s` is a transport key as text: 64 hex digits.
pub fn key_shaped(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The stricter of two permission modes (D13). From strictest: `plan`,
/// `default`, `acceptEdits`, `bypassPermissions`, `unhinged`.
pub fn stricter(a: PermissionMode, b: PermissionMode) -> PermissionMode {
    let rank = |m: PermissionMode| match m {
        PermissionMode::Plan => 0,
        PermissionMode::Default => 1,
        PermissionMode::AcceptEdits => 2,
        PermissionMode::BypassPermissions => 3,
        PermissionMode::Unhinged => 4,
    };
    if rank(b) < rank(a) { b } else { a }
}

/// The mode a `run`'s child runs in: of `host`, the host's own for the
/// directory, and `asked`, the `run`'s `permissionMode`. The person's own
/// machine asked for it, and the child works in a fresh worktree made for
/// it, so a host in `default` lets it edit there when asked (A17): a mode
/// that asks before every edit, with nobody to ask, could write nothing.
/// It never runs looser than `acceptEdits` (D13): it edits and publishes
/// files of its own worktree; commands still need an allow rule there. Else
/// the stricter. A host's owner holds edits back with `plan`, which a host
/// stays in, or an `Edit` ask rule. A teammate's task asks for none: always
/// the host's own.
pub fn child_mode(host: PermissionMode, asked: Option<PermissionMode>) -> PermissionMode {
    let host = if host.asks_nothing() {
        PermissionMode::Default
    } else {
        host
    };
    match asked {
        Some(
            PermissionMode::AcceptEdits
            | PermissionMode::BypassPermissions
            | PermissionMode::Unhinged,
        ) if host == PermissionMode::Default => PermissionMode::AcceptEdits,
        Some(asked) => stricter(host, asked),
        None => host,
    }
}

/// `s` cut so that it takes at most `most` bytes as JSON, escapes
/// included, on a character boundary, with `…` after what is left.
fn cut(s: &str, most: usize) -> String {
    let encoded = |c: char| serde_json::to_string(&c).map_or(6, |j| j.len() - 2);
    if s.chars().map(encoded).sum::<usize>() <= most {
        return s.to_string();
    }
    let room = most.saturating_sub('…'.len_utf8());
    let mut used = 0;
    let kept: String = s
        .chars()
        .take_while(|&c| {
            used += encoded(c);
            used <= room
        })
        .collect();
    kept + "…"
}
