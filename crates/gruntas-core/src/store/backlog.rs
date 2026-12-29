//! A backlog task (FL19): a delegated task queued to run whenever there are
//! spare tokens (`Priority::Idle`), or to run now detached from the agent
//! that queued it (`Priority::Now`). One record per task, at
//! `IdKey::backlog`, rewritten as it is claimed, runs and ends, so any of the
//! person's machines sees it and only one starts it: a claim is a write that
//! replaces the version the claimer read, and a second claimer's conflicts.
//!
//! The record carries the job, the repository's state at queue time
//! (`handoff::Bundle`'s bytes, base64), so the task can run long after the
//! queuing agent is gone, on any machine with a clone. Sealed and signed as
//! every store record: the registry sees only sealed bytes.
//!
//! **Reading** trusts nothing in the envelope: the record opens only as
//! `super::open` allows, must sit at its task's id, and must be signed by one
//! of the person's machines, never a browser device: a backlog task makes a
//! machine run a prompt.
//!
//! **A machine gone silent** (OC09) leaves its tasks to the person's others.
//! What they agree on is a record beside the tasks, one per machine
//! (`Silence`), written as a claim is: the tasks of a machine that comes to
//! are taken over one by one, each once (`BacklogTask::moved`), and the
//! person is told once (`Silence::told`). A gruntas older than it finds no
//! task in the record and passes it by.

use super::{IdKey, Kind, Opened, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use crate::device_chain::Kind as DeviceKind;
use crate::protocol::PermissionMode;
use serde::{Deserialize, Serialize};

/// The most bytes a task's prompt takes.
pub const MAX_PROMPT: usize = 32 * 1024;
/// The most bytes a task's job takes, before base64: the record seals to
/// 256 KiB at most. A task with more unpushed work is refused, saying so.
pub const MAX_JOB: usize = 128 * 1024;

/// When a task runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Priority {
    /// As soon as a machine has room, its supervisor gone or not.
    Now,
    /// When an account has spare tokens and a machine is idle (FL20).
    Idle,
}

/// Where a task is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum TaskState {
    /// Queued, and no machine has claimed it.
    Waiting,
    /// Claimed by the device `by`, which is running it.
    #[serde(rename_all = "camelCase")]
    Running {
        by: String,
        at_ms: i64,
        /// That machine is offline, asleep perhaps, so what became of the
        /// task is not known (OC07): a reader's to say, never written.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unreachable: bool,
    },
    /// The person asked to stop it while it ran: the machine running it
    /// stops its child and says `Canceled`.
    #[serde(rename_all = "camelCase")]
    Stopping { by: String, at_ms: i64 },
    /// It finished: its result is the branch and worktree named, on the
    /// machine `by`.
    #[serde(rename_all = "camelCase")]
    Done {
        by: String,
        at_ms: i64,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// It did not do its work: it failed, its process went (`lost`), or it
    /// ended its turn with the work not done, what it had done then kept as
    /// `Done` keeps a result.
    #[serde(rename_all = "camelCase")]
    Failed {
        by: String,
        at_ms: i64,
        reason: String,
        /// The process that ran it is gone, having said nothing (OC07). A
        /// gruntas older than it reads the task as failed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lost: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<String>,
    },
    /// Stopped while it ran.
    #[serde(rename_all = "camelCase")]
    Canceled { by: String, at_ms: i64 },
}

/// A task taken over from a machine that went silent (OC09).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Moved {
    /// The machine that ran it, or was to, hex.
    pub from: String,
    /// The silence it was taken over in (`Silence::id`).
    pub silence: String,
    /// The silence the machine that took it over was lost in too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_in: Option<String>,
}

/// One of the person's machines gone silent with work under way (OC09), as
/// the others see it and agree what is done about it: one record per
/// machine, at `IdKey::backlog` of `silence_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Silence {
    /// The machine, hex.
    pub silent: String,
    /// This silence of its, a new id each time.
    pub id: String,
    /// The tasks whose own process on that machine said it lives: its server
    /// stopped, and the task did not (OC07). They stay with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lives: Vec<String>,
    /// The machine that told the person, hex: the first to write so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<String>,
    /// It is back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
}

/// What stands for a task's id in the record id of `device`'s silence.
fn silence_key(device: &str) -> String {
    format!("silent:{}", device.to_ascii_lowercase())
}

/// The record a machine's silence is kept at.
pub fn silence_id(ids: &IdKey, device: &str) -> RecordId {
    ids.backlog(&silence_key(device))
}

/// The branch the backlog task `task`'s result is kept on: named by its
/// whole id, since the first digits of an id are the time it was made, the
/// same for every task queued within about a minute (OC07).
pub fn branch(task: &str) -> String {
    format!("gruntas/backlog/{task}")
}

impl TaskState {
    /// The state as one word: `waiting`, `running`, `unreachable`,
    /// `stopping`, `done`, `failed`, `lost`, `canceled`.
    pub fn word(&self) -> &'static str {
        match self {
            TaskState::Waiting => "waiting",
            TaskState::Running { unreachable: true, .. } => "unreachable",
            TaskState::Running { .. } => "running",
            TaskState::Stopping { .. } => "stopping",
            TaskState::Done { .. } => "done",
            TaskState::Failed { lost: true, .. } => "lost",
            TaskState::Failed { .. } => "failed",
            TaskState::Canceled { .. } => "canceled",
        }
    }

    /// Failed on `by` for `reason`, with nothing kept.
    pub fn failed(by: &str, at_ms: i64, reason: impl Into<String>) -> TaskState {
        TaskState::Failed { by: by.into(), at_ms, reason: reason.into(), lost: false, branch: None, worktree: None }
    }

    /// Lost: the process that ran it on `by` is gone (OC07).
    pub fn lost(by: &str, at_ms: i64, reason: impl Into<String>) -> TaskState {
        TaskState::Failed { by: by.into(), at_ms, reason: reason.into(), lost: true, branch: None, worktree: None }
    }

    /// It has ended: done, failed, lost or canceled.
    pub fn ended(&self) -> bool {
        matches!(self, TaskState::Done { .. } | TaskState::Failed { .. } | TaskState::Canceled { .. })
    }
}

/// A backlog task's body, as signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BacklogTask {
    /// Its id, as `gruntas backlog` and `gruntas_collect` take it.
    pub task: String,
    /// A few words, shown to the person.
    pub description: String,
    /// The child's one turn.
    pub prompt: String,
    /// The repository's origin, normalised, and as its clone has it.
    pub origin: String,
    pub clone_url: String,
    /// The model or account the task asked for; none: any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What it needs of its machine (FL13).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// It will run commands (`host_command::RunTask::commands`, OC07).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub commands: bool,
    /// The mode of the session that queued it, which it is held to as a
    /// task delegated at once is (`host_command::task_mode`, OC07): one
    /// queued in `plan` runs no commands wherever it runs. None: not known,
    /// or `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    pub priority: Priority,
    pub queued_at_ms: i64,
    /// The device that queued it, hex.
    pub queued_by: String,
    /// The session on that device that queued it, told when it is lost
    /// (OC07); none when none is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The run that claimed it asks whether the task is still its own before
    /// it writes how it ended (OC09), so another machine may take it over. A
    /// gruntas older than that writes over whatever is there, and its claim
    /// leaves this out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub yields: bool,
    /// It was taken over from a machine that went silent (OC09): that
    /// happens once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<Moved>,
    /// Why nothing takes over the task of a machine that is offline, or what
    /// it waits for: a reader's to say, never written.
    #[serde(skip)]
    pub waits: Option<String>,
    /// The job's bytes, base64; emptied once the task has ended.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job: String,
    pub state: TaskState,
}

impl BacklogTask {
    /// The machine that runs it, or that alone would: with it gone, nothing
    /// does (OC09). None for one that waits for any machine, was asked to
    /// stop, or has ended.
    pub fn held_by(&self) -> Option<&str> {
        match &self.state {
            TaskState::Running { by, .. } => Some(by),
            TaskState::Waiting if self.priority == Priority::Now => Some(&self.queued_by),
            _ => None,
        }
    }

    /// Whether the run on the device `me` has lost it: another machine took
    /// it over, or its end was said for it (OC09).
    pub fn lost_to(&self, me: &str) -> bool {
        match &self.state {
            TaskState::Waiting => false,
            TaskState::Running { by, .. } | TaskState::Stopping { by, .. } => by != me,
            _ => true,
        }
    }
}

/// `task` sealed at `version`, replacing the sealed bytes `previous` (none
/// at the first version), by the writer.
pub fn seal_backlog(task: &BacklogTask, version: u64, previous: Option<&[u8]>, ids: &IdKey, by: &Writer<'_>) -> Result<(RecordId, Sealed), Refusal> {
    if task.prompt.len() > MAX_PROMPT {
        return Err(Refusal::Unreadable(format!("the task's prompt is over {MAX_PROMPT} bytes")));
    }
    let body = serde_json::to_vec(task).expect("a backlog task encodes");
    let id = ids.backlog(&task.task);
    super::seal(&Write { kind: Kind::Backlog, id, version, previous, body: &body }, by).map(|s| (id, s))
}

/// A machine's silence sealed at `version` as a task is.
pub fn seal_silence(silence: &Silence, version: u64, previous: Option<&[u8]>, ids: &IdKey, by: &Writer<'_>) -> Result<(RecordId, Sealed), Refusal> {
    let body = serde_json::to_vec(silence).expect("a silence encodes");
    let id = silence_id(ids, &silence.silent);
    super::seal(&Write { kind: Kind::Backlog, id, version, previous, body: &body }, by).map(|s| (id, s))
}

/// What a backlog record holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Task(Box<BacklogTask>),
    Silence(Silence),
}

/// A backlog record, opened and held to its id and to a machine's
/// signature.
pub fn open_held(stored: &Stored, ids: &IdKey, r: &Reader<'_>) -> Result<(Opened, Held), Refusal> {
    let opened = super::open(stored, None, r)?;
    let (id, held) = match opened.body::<BacklogTask>() {
        Ok(task) => (ids.backlog(&task.task), Held::Task(Box::new(task))),
        Err(unread) => {
            let silence: Silence = opened.body().map_err(|_| unread)?;
            (silence_id(ids, &silence.silent), Held::Silence(silence))
        }
    };
    if opened.kind != Kind::Backlog || opened.id != id {
        return Err(Refusal::Unreadable("it is not the backlog record it names".into()));
    }
    machines(&opened, r)?;
    Ok((opened, held))
}

/// A backlog task, opened and held to its id and to a machine's signature.
pub fn open_backlog(stored: &Stored, ids: &IdKey, r: &Reader<'_>) -> Result<(Opened, BacklogTask), Refusal> {
    match open_held(stored, ids, r)? {
        (opened, Held::Task(task)) => Ok((opened, *task)),
        _ => Err(Refusal::Unreadable("it is no backlog task".into())),
    }
}

/// Refused unless one of the person's machines signed it.
fn machines(opened: &Opened, r: &Reader<'_>) -> Result<(), Refusal> {
    if !r.chain.devices().iter().any(|d| d.id() == opened.signer && d.kind == DeviceKind::Device) {
        return Err(Refusal::Unreadable("it is not signed by one of your machines".into()));
    }
    Ok(())
}
