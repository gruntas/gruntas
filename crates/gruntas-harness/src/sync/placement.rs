//! Placement (R-ALLOC-7 … R-ALLOC-11; engineering/harness.md → Automatic
//! allocation): which of the person's machines runs a task a supervisor
//! hands over, and the task's way there and back. gruntas's own `subagent`
//! tool and gruntas-mcp's `gruntas_delegate` and `gruntas_collect` are its two
//! callers, and share all of it.
//!
//! **It runs on the supervisor's machine** (D3), from the announcements
//! opened there (`gruntas_client::presence`): the registry sees only sealed
//! bytes, so it cannot place anything.
//!
//! **The candidates.** Each other machine as its announcement says, and
//! this one as it is now: its capacity read directly
//! (`announce::capacity`), never through its own announcement, and its
//! repository the task's own, so neither `accepting` nor a clone applies
//! to it.
//!
//! **The pick** (`choose`, pure). Every machine not `ruled_out` (D6, D7,
//! D14: offline, not accepting, no clone of the repository's origin, no
//! ready instance of the model's, no capacity announced (a host older than
//! allocation), no free agent slot counting this supervisor's own
//! placements on it of the last `RECENT` as slots in use, D9, added
//! saturating; this machine only for the model). Then this machine unless
//! it is `busy` (D5) or the best of the others has `ROOMIER_BY` more
//! `headroom` and is neither near its usage limit nor under memory
//! pressure (the server's D5, in place of D4's "unless it is busy"); else
//! the others ranked by free agent slots, then free build slots, then
//! lowest load per core, then most free memory; a machine under memory
//! pressure (`builds::MAX_PRESSURE`, FL02) comes after every one that is
//! not, then one whose instance of the model reports it is near its
//! usage limit after every one whose does not (how this reads D6's
//! "less preferred"). Both `busy` and the ranking weigh a machine's free
//! memory less `TASK_MEMORY` for each of this supervisor's placements on
//! it of the last `RECENT`, this machine's included (`weighed`, FL03): a
//! placement books its memory the moment it is decided. The best of the
//! others is the first so ranked: one further down is not weighed
//! against this machine. A `HostPin` narrows
//! it: a machine by name, `any` (the most room, this machine no more
//! preferred than another), or `any:<os>`. The
//! picks are the first, at most one more machine to send to (D11), and
//! last this machine, when it can take the task and is not already first:
//! a task whose remote picks all refused runs here. A pin to another
//! machine by name has no fallback.
//!
//! **Waiting for room** (FL09). With no pin, `any` or `any:<os>`, only
//! machines with room are picked: none `busy` (as `weighed`), this one
//! included. When none has, the task waits (`Progress::Waiting`, saying each
//! machine's reason) in the placer's line of waiting tasks: every `poll`
//! (sooner when one of its tasks ends) each looks again, in the order they
//! were handed over, the first with room booking it before the next looks,
//! and one that fits nowhere never holding up the ones behind it. A
//! refusal, or no answer in time, sends it back to waiting, the machine left
//! out for `RECENT`. After `MAX_WAIT` it is placed as before, here first,
//! saying it waited (`lines::waited`). A pin by name or to a cluster never
//! waits.
//!
//! **Waking a machine** (FL24). A waiting task that fits no awake machine,
//! but would fit one that last announced itself asleep, with room by that
//! announcement (a clone of the repository, the model's instance ready, its
//! needs, an agent slot and memory), has it woken (`Fleet::wake`, FL23) and
//! is held for it, saying `waking build-box (asleep since 03:12)`, up to
//! `WAKE_HOLD`. Tasks held for one machine count against its announced
//! capacity as placements do, so no more are held than fit and the rest keep
//! waiting; one wake serves them all. The machine announcing awake in time
//! is picked as any machine with room is. One that has not in `WAKE_HOLD`
//! releases its tasks to wait as before and is not woken again for
//! `WAKE_BACKOFF`. A pin by name or to a cluster never wakes anything.
//!
//! **The way there** (`Placer::start`, answering a `Handle` at once and
//! placing on a thread of its own). The model is resolved here (D12): what
//! the call named, else the default a local subagent would run on. The job
//! is packed (`handoff::pack_job`, the prompt in it) and stored under a
//! session whose lease this supervisor holds (`JobStore`): the parent's
//! when it is synced, else one the `Placer` registers for the job alone
//! and lets go once a child started or every pick refused. `run`
//! (`host_command::RunTask`) goes with `notAfterMs` `ANSWER_WAIT` ahead; a
//! refusal, or no answer by then and `ANSWER_GRACE` more, moves to the next
//! pick, once (D11): nothing ran yet. The target never spends the job, so
//! the next pick reads the same one; the `Placer` spends it once a child
//! started. The machines' clocks are taken to agree within `ANSWER_GRACE`
//! (5 s). A `started` that arrives once the `Placer` has moved on
//! (`in_time` false) has its child stopped, through the session's own
//! interrupt as any follower stops a turn, and its worktree left to the
//! target's clean-up: the target holds itself to `notAfterMs`, and this is
//! the backstop when the clocks disagree by more.
//!
//! **The way back** (`Placer::wait`). The child is followed as any synced
//! session is; its bridge, which holds its lease, stores the result and
//! logs `task.result` (`LogBody::TaskResult`) when the one turn completes.
//! Any of the person's devices can write to a log, so the `Placer` takes
//! the result only as `result_of` checks it: in the started child's own
//! session, after its turn's `turn.completed`, its transport a slug and its
//! key 64 hex digits (`host_command::slug_shaped`, `key_shaped`); anything
//! else fails the task. Then it fetches it and lands it in the working
//! tree (`handoff::apply_result`). A failure after the child started is the
//! caller's, never retried (D11): `Failure`. A machine with no announcement
//! for `OFFLINE_AFTER` and no stream from the child has gone (R-ALLOC-9);
//! one that announces it is about to sleep is lost at once (FL10).
//!
//! **A lost machine** (FL11) is not the code's failure. Gone or asleep
//! before the child's result, it has `LOST_GRACE` to come back, streaming or
//! announcing awake, and keeps the task if it does. Otherwise the child is
//! stopped (so a result it logs late never lands) and, with no machine pin
//! by name or cluster, the same job is placed again once, as a waiting task
//! is, the lost machine left out; the outcome says `reran on c after b was
//! lost (asleep)`. A second loss fails the task with both reasons. A machine
//! that loses two tasks in a row, with none ending its own way between, is
//! passed by for `COOLDOWN`, saying so. A fresh start from the job, never
//! the lost child's transcript: its work so far stays in its worktree on the
//! lost machine, which the transcript would describe as done.
//!
//! gruntas's own agent places its subagents with the `Placer`, and gruntas-mcp
//! its `gruntas_delegate` tasks (`Here::Worktree`).

use super::announce::Announcer;
use gruntas_client::host_command::{
    ExecTask, HostAnswer, JobRef, ModelChoice, RunTask, key_shaped, slug_shaped,
};
use gruntas_client::presence::{AnnouncedInstance, Announcement, Capacity, NotAccepting};
use gruntas_client::protocol::{
    BudgetLimits, Item, LimitState, LogBody, LogEvent, ModelRef, PermissionMode, TurnStatus, Usage,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a placement this supervisor made counts as an agent slot and
/// `TASK_MEMORY` in use on its machine (D9, FL03), so calls made together
/// spread out.
pub const RECENT: Duration = Duration::from_secs(30);
/// How far ahead a `run`'s `notAfterMs` is: the host-silence limit `gruntas
/// sync new --host` waits (D11).
pub const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// How much longer than `notAfterMs` the supervisor still takes a
/// `started`: one the host sent just in time, still on its way.
pub const ANSWER_GRACE: Duration = Duration::from_secs(5);
/// How long a machine may go unannounced, with no stream from its child,
/// before the task fails as gone (R-ALLOC-9): two announcement lifetimes.
pub const OFFLINE_AFTER: Duration = Duration::from_secs(60);
/// How long a task with no machine pin waits for a machine with room
/// before it runs here anyway, saying so (FL09): it never waits for ever.
pub const MAX_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long a lost machine (asleep, or gone) has to come back before its
/// task runs again elsewhere (FL11).
pub const LOST_GRACE: Duration = Duration::from_secs(2 * 60);
/// How long a machine that lost two tasks in a row is passed by (FL11).
pub const COOLDOWN: Duration = Duration::from_secs(10 * 60);
/// How long a task is held for a machine it woke (FL24) before it goes back
/// to waiting for room as it did.
pub const WAKE_HOLD: Duration = Duration::from_secs(3 * 60);
/// How long a machine that did not wake within `WAKE_HOLD` is left asleep
/// (FL24).
pub const WAKE_BACKOFF: Duration = Duration::from_secs(30 * 60);
/// How many finished tasks a `Placer` keeps to be collected.
const MAX_KEPT: usize = 64;
/// Under this much free memory a machine is busy (D5).
pub const MIN_FREE_MEMORY: u64 = 2 << 30;
/// The memory a task placed on a machine within `RECENT` is counted to
/// take there before its announcement shows it (FL03): a fixed estimate,
/// the busy floor.
pub const TASK_MEMORY: u64 = MIN_FREE_MEMORY;
/// How much more `headroom` a remote needs than this machine to go first
/// with no host pin (the server's D5): two equally idle machines do not
/// trade tasks on noise.
pub const ROOMIER_BY: f64 = 0.25;

/// Where a call asks its task to run (R-ALLOC-10). No pin is the default
/// rule: here, unless here is busy or another machine is clearly roomier
/// (the server's D5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPin {
    /// That machine, by its name on the device list.
    Machine(String),
    /// Whichever machine has the most room, this one included.
    Any,
    /// Whichever machine of this OS has the most room: `macos`, `linux` or
    /// `windows`, as the device list names it.
    Os(String),
    /// A machine of a cluster (the clusters spec, D19, R-CLU-16):
    /// `cluster:<name>`, or `cluster:<workspace>/<name>` for a workspace
    /// other than the one the name alone would find. The person's own
    /// machines in it, then teammates' shared ones; a full cluster falls
    /// back to this machine and says so, unless `--strict` (D23).
    Cluster {
        workspace: Option<String>,
        name: String,
    },
}

/// The operating systems `any:<os>` names.
pub const OSES: [&str; 3] = ["macos", "linux", "windows"];

impl HostPin {
    /// `desktop`, `any`, `any:macos`, `any:linux` or `any:windows`.
    pub fn parse(s: &str) -> Result<HostPin, String> {
        let s = s.trim();
        match s.split_once(':') {
            _ if s.is_empty() => Err(
                "host is empty: name a machine, or any, any:macos, any:linux or any:windows".into(),
            ),
            _ if s == "any" => Ok(HostPin::Any),
            Some(("any", os)) if OSES.contains(&os) => Ok(HostPin::Os(os.to_string())),
            Some(("any", os)) => Err(format!(
                "any:{os} names no OS gruntas knows: any:macos, any:linux or any:windows"
            )),
            Some(("cluster", place)) => {
                let (workspace, name) = match place.split_once('/') {
                    Some((ws, name)) => (Some(ws.trim()), name.trim()),
                    None => (None, place.trim()),
                };
                if name.is_empty() || workspace.is_some_and(str::is_empty) {
                    return Err(format!(
                        "cluster:{place} names no cluster: cluster:<name> or cluster:<workspace>/<name>, e.g. cluster:default. gruntas cluster lists yours"
                    ));
                }
                if name != gruntas_client::people_list::DEFAULT_CLUSTER {
                    gruntas_client::people_list::check_cluster(name)
                        .map_err(|why| format!("cluster:{place} is no cluster name: {why}"))?;
                }
                Ok(HostPin::Cluster {
                    workspace: workspace.map(str::to_string),
                    name: name.to_string(),
                })
            }
            _ => Ok(HostPin::Machine(s.to_string())),
        }
    }

    /// The pin as it is written: `desk`, `any`, `any:linux`,
    /// `cluster:default`, `cluster:acme/design`.
    pub fn written(&self) -> String {
        match self {
            HostPin::Machine(n) => n.clone(),
            HostPin::Any => "any".into(),
            HostPin::Os(os) => format!("any:{os}"),
            HostPin::Cluster {
                workspace: Some(ws),
                name,
            } => format!("cluster:{ws}/{name}"),
            HostPin::Cluster {
                workspace: None,
                name,
            } => format!("cluster:{name}"),
        }
    }
}

/// A session whose lease this supervisor holds, which a job's transport is
/// stored under (`gruntas_api` `put_transport` takes the holder's token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStore {
    pub session: String,
    pub lease_token: String,
}

/// A task to place: what both callers hand `Placer::start`.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSpec {
    /// A few words, shown to the person.
    pub description: String,
    /// The child's one turn.
    pub prompt: String,
    /// The supervisor's working directory: its repository is the task's,
    /// its state the job's, and the result lands in its working tree.
    pub cwd: PathBuf,
    pub host: Option<HostPin>,
    /// What the call named, if anything; resolved by the `Placer` (D12).
    pub model: ModelChoice,
    /// What is left of the supervisor's tree budget (D12).
    pub budget: BudgetLimits,
    /// The mode the task was asked to run in, or the parent's own: sent as
    /// the `run`'s `permissionMode`, which the target holds to `acceptEdits`
    /// at most (`host_command::child_mode`, A17). None: the target's own.
    pub permission_mode: Option<PermissionMode>,
    /// The mode of the session that delegates the task, asked of another
    /// machine when `permission_mode` is none (A17). A child here takes this
    /// machine's own settings, as it always did.
    pub session_mode: Option<PermissionMode>,
    /// Where to store the job: the parent's synced session and its lease;
    /// none for a parent that is not synced (gruntas-mcp's), when the
    /// `Placer` registers one of its own.
    pub store: Option<JobStore>,
    /// The session that delegates the task, when its caller knows one: sent
    /// as the `run`'s sending session, which the child records as the
    /// session that started it (its steering parent, D4).
    pub sending_session: Option<String>,
    /// `--strict`: a full cluster refuses rather than running here (D23).
    pub strict: bool,
    /// What the task needs of its machine (FL13), as `features::TAGS`: only
    /// a machine announcing every one takes it.
    pub needs: Vec<String>,
    /// The job, packed already (FL19: a backlog task's, packed when it was
    /// queued): sent as it is rather than packed from `cwd`, which then
    /// only says the repository and where the result lands.
    pub job: Option<super::handoff::Bundle>,
    /// A single command rather than an agent's turn (FL25, `gruntas_run`):
    /// `prompt` is its command line. No model, no agent slot and no
    /// teammate's machine; sent as an `exec`, and only its artifacts come
    /// back (`super::exec`).
    pub exec: Option<Exec>,
}

/// What a command placed as a task (FL25) brings back besides its answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exec {
    /// Globs of the files it writes that are copied into the caller's
    /// working tree, relative to its working directory.
    pub artifacts: Vec<String>,
}

/// The model a command is placed with (FL25): none. `ruled_out` asks no
/// account and no agent slot of a machine for it.
pub fn no_model() -> ModelRef {
    ModelRef {
        instance: String::new(),
        model: String::new(),
    }
}

/// Whether `ask` is a command's (FL25), placed with `no_model`.
fn is_exec(ask: &Ask<'_>) -> bool {
    ask.model.instance.is_empty()
}

/// One machine as placement sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Its announcement, opened; for this machine, one the `Placer` makes
    /// from its capacity read now.
    pub announcement: Announcement,
    /// The registry lists it online. This machine always is.
    pub online: bool,
    /// It is the supervisor's own machine.
    pub here: bool,
    /// The placements this supervisor made on it within `RECENT` (D9);
    /// each also takes `TASK_MEMORY` of its free memory (FL03).
    pub placed_recently: u32,
    /// A teammate's shared machine (the clusters spec): whose, and from
    /// which workspace's people list. None for the person's own.
    pub teammate: Option<Teammate>,
    /// The name it joined with (its chain name), when it shows by the
    /// handle the person chose instead (`by_handle`, A20): kept for JSON
    /// and for a pin that still names it so. None when the two are one.
    pub chain_name: Option<String>,
}

/// One of the person's own machines `c` shown by its handle, the name
/// they chose (the machine names spec, A20), rather than the name it
/// joined with, which may be a stranger's (`DESKTOP-RC87616.localdomain`):
/// every line placement says names it so. The chain name is kept beside it.
/// A teammate's machine, one not on `named`'s roster, and one with no
/// usable handle are left as they are.
pub fn by_handle(named: &super::machine_names::Named, c: &mut Candidate) {
    if c.teammate.is_some() {
        return;
    }
    let Some(handle) = named.view(&c.announcement.device).and_then(|v| v.handle) else {
        return;
    };
    if handle != c.announcement.name {
        c.chain_name
            .get_or_insert_with(|| c.announcement.name.clone());
        c.announcement.name = handle;
    }
}

/// A teammate's shared machine as placement sees it, from its teammates'
/// copy (`presence::open_from_teammate`) and the people list that makes
/// its owner a teammate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Teammate {
    /// The owner, as the people list names them: "Maya".
    pub owner: String,
    /// The owner's user id, whose device list holds the machine's key, and
    /// the root the pinned people list has for them: a list with another
    /// root is not theirs.
    pub user: String,
    pub root: [u8; 32],
    /// The floor of the owner's device list the pinned people list holds
    /// (`Person::device_seq`): a cut of it below this is not theirs as the
    /// list has it, so nothing is sealed to a device on it.
    pub device_seq: u64,
    /// The workspace whose people list and clusters it is reached by, and
    /// what the workspace is called.
    pub workspace: String,
    pub workspace_name: String,
    /// It already counts toward the delegator's machine limit: it ran a
    /// session of theirs in the last 30 days (D17, R-CLU-23).
    pub counted: bool,
}

/// What placing among teammates' machines is held to besides `Ask` (the
/// clusters spec, D17, D20–D23): `choose_with`. The default places among
/// the person's own machines alone, as `choose` does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Team {
    /// The repository's workspace: the one this checkout's registry key
    /// belongs to, else the person's current one (D21). Unpinned, only its
    /// teammates' machines are candidates; none, none are.
    pub workspace: Option<String>,
    /// The committed `cluster` in `.gruntas/config.json`, which narrows
    /// teammates' machines to that cluster's (D20). `--on` beats it.
    pub cluster: Option<String>,
    /// The cluster attached to the repository's project (the projects
    /// spec, D22): the next layer after the committed `cluster`, narrowing
    /// teammates' machines alike when none is committed, and only in its
    /// own workspace.
    pub project: Option<ProjectCluster>,
    /// The clusters the person can use, by workspace and name: what
    /// `cluster:` resolves against. Empty: whatever the candidates name.
    pub clusters: Vec<(String, String)>,
    /// `--strict`: a full cluster refuses rather than falling back here.
    pub strict: bool,
    /// The delegator's plan's machine limit and how many machines count
    /// toward it now (D17); none on a plan without one.
    pub limit: Option<(u32, u32)>,
    /// Now, in seconds since the Unix epoch: what a people list's age is
    /// judged against (R-CLU-18).
    pub now: u64,
}

/// A project's attached cluster, as placement reads it (the projects spec,
/// D22, R-PRJ-18): `<workspace>/<name>` from its Project record, and the
/// project's alias, which the placement line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCluster {
    pub alias: String,
    pub workspace: String,
    pub name: String,
}

impl ProjectCluster {
    /// The record's `<workspace>/<name>`, for the project `alias`; none
    /// when it is not that shape.
    pub fn of(alias: &str, cluster: &str) -> Option<ProjectCluster> {
        let (workspace, name) = cluster.split_once('/')?;
        (!workspace.is_empty() && !name.is_empty()).then(|| ProjectCluster {
            alias: alias.into(),
            workspace: workspace.into(),
            name: name.into(),
        })
    }
}

impl Team {
    /// The cluster unpinned placement narrows teammates' machines to, and
    /// whether it is the project's (D22): the committed `cluster` first
    /// (the clusters spec, D20), then the project's when it is in the
    /// repository's workspace; none, every cluster.
    pub fn narrowing(&self) -> Option<(&str, bool)> {
        if let Some(c) = self.cluster.as_deref() {
            return Some((c, false));
        }
        self.project
            .as_ref()
            .filter(|p| self.workspace.as_deref() == Some(p.workspace.as_str()))
            .map(|p| (p.name.as_str(), true))
    }

    /// The cluster the placement line names for a teammate's machine
    /// picked under `host`: the one `--on` named; unpinned, the
    /// narrowing's; else `default`.
    pub fn named_cluster<'a>(&'a self, host: Option<&'a HostPin>) -> &'a str {
        match host {
            Some(HostPin::Cluster { name, .. }) => name,
            None => self
                .narrowing()
                .map_or(gruntas_client::people_list::DEFAULT_CLUSTER, |(c, _)| c),
            Some(_) => gruntas_client::people_list::DEFAULT_CLUSTER,
        }
    }
}

/// What a pick is held to.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    /// The task's repository, normalised (`presence::normalise_origin`).
    pub origin: &'a str,
    /// Its origin as the supervisor's clone has it, which a fix names
    /// (`git clone <clone_url>`), with any user or password left out.
    pub clone_url: &'a str,
    /// The model, resolved here; the account it runs on there is
    /// `account`'s. The model id is not held to the announced list, which is
    /// trimmed first. `no_model` for a command (FL25), which needs no account.
    pub model: &'a ModelRef,
    /// The call named the account itself (`--model <instance>/<model>`), so
    /// it runs on that one or not at all (A18).
    pub exact: bool,
    pub host: Option<&'a HostPin>,
    /// What the task needs of its machine (FL13).
    pub needs: &'a [String],
    /// What a task of its repository is learned to need on this machine
    /// (FL17), for a machine that announces none of its own.
    pub task_memory: Option<u64>,
}

/// One machine picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// This machine.
    Here,
    /// The candidate at this index, sent a `run`.
    There(usize),
}

/// The picks, and why the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// In order: the first, at most one more machine to send to (D11),
    /// and `Here` last when this machine can take it and is not first.
    pub picks: Vec<Pick>,
    /// Why the first, as the parent's stream says it: "this machine is
    /// busy (3 of 3 build slots in use)", "this machine has room".
    pub why: String,
}

/// Why a machine with `c` is busy (D5), in words: "3 of 3 build slots in
/// use"; none when it has room.
pub fn busy(c: &Capacity) -> Option<String> {
    if c.build_slots.total > 0 && c.build_slots.in_use >= c.build_slots.total {
        return Some(format!(
            "{} of {} build slots in use",
            c.build_slots.in_use, c.build_slots.total
        ));
    }
    if c.agent_slots.total > 0 && c.agent_slots.in_use >= c.agent_slots.total {
        return Some(format!(
            "{} of {} agent slots in use",
            c.agent_slots.in_use, c.agent_slots.total
        ));
    }
    if c.cores > 0 && c.load_1m >= f64::from(c.cores) {
        return Some(format!("load {:.1} on {} cores", c.load_1m, c.cores));
    }
    if c.free_memory < MIN_FREE_MEMORY {
        return Some(format!(
            "{:.1} GiB of memory free",
            c.free_memory as f64 / (1u64 << 30) as f64
        ));
    }
    if let Some(p) = c
        .memory_pressure
        .filter(|p| *p >= crate::builds::MAX_PRESSURE)
    {
        return Some(format!("memory under pressure, {p:.0}% stalled"));
    }
    None
}

/// The memory a task of `ask` is counted to take on `c` (FL17): its
/// repository's learned task size from `c`'s own history where it announces
/// one, else this machine's own history for it (`Ask::task_memory`), else
/// `TASK_MEMORY`, as before anything was learned (FL03).
pub fn task_memory(c: &Candidate, ask: &Ask<'_>) -> u64 {
    c.announcement
        .task_sizes
        .get(ask.origin)
        .copied()
        .or(ask.task_memory)
        .unwrap_or(TASK_MEMORY)
}

/// What this supervisor's recent placements on `c` booked of its memory.
fn bookings(c: &Candidate, ask: &Ask<'_>) -> u64 {
    task_memory(c, ask).saturating_mul(u64::from(c.placed_recently))
}

/// `c`'s capacity as placement weighs it (FL03, FL17): its free memory less
/// what its recent placements booked, saturating.
pub fn weighed(c: &Candidate, ask: &Ask<'_>) -> Option<Capacity> {
    let mut cap = c.announcement.capacity?;
    cap.free_memory = cap.free_memory.saturating_sub(bookings(c, ask));
    Some(cap)
}

/// The memory a task could book on `c` now (FL17): what it announces as
/// bookable less its recent placements' bookings; none from a machine that
/// announces none.
pub fn bookable(c: &Candidate, ask: &Ask<'_>) -> Option<u64> {
    c.announcement
        .bookable_memory
        .map(|b| b.saturating_sub(bookings(c, ask)))
}

/// Why `c` is busy for a task of `ask` (D5, FL17), in words: `busy` of its
/// weighed capacity, or its bookable memory under the task's size.
pub fn busy_for(c: &Candidate, ask: &Ask<'_>) -> Option<String> {
    // A command takes no agent slot (FL25): only the rest keep it out.
    let weighed = weighed(c, ask).map(|mut cap| {
        if is_exec(ask) {
            cap.agent_slots = Default::default();
        }
        cap
    });
    if let Some(b) = weighed.as_ref().and_then(busy) {
        return Some(b);
    }
    let (left, need) = (bookable(c, ask)?, task_memory(c, ask));
    let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
    (left < need).then(|| format!("{:.1} GiB bookable, {:.1} GiB needed", gib(left), gib(need)))
}

/// How much room a machine has, 0 to 1 (the server's D5): 1 − the largest
/// of load per core, agent slots in use (this supervisor's recent
/// placements on it counted, D9) and build slots in use, each of its total.
/// A total of none counts as nothing in use.
pub fn headroom(c: &Candidate) -> f64 {
    let Some(cap) = &c.announcement.capacity else {
        return 0.0;
    };
    let share = |used: u32, total: u32| {
        if total == 0 {
            0.0
        } else {
            f64::from(used) / f64::from(total)
        }
    };
    let load = if cap.cores == 0 {
        0.0
    } else {
        cap.load_1m / f64::from(cap.cores)
    };
    let agents = share(
        cap.agent_slots.in_use.saturating_add(c.placed_recently),
        cap.agent_slots.total,
    );
    (1.0 - load
        .max(agents)
        .max(share(cap.build_slots.in_use, cap.build_slots.total)))
    .clamp(0.0, 1.0)
}

/// Why `c` has no room for a task now (FL09), naming it: busy as placement
/// weighs it (`weighed`, `busy`); none when it has room. Whether it can
/// take the task at all is `ruled_out`'s.
fn busy_now(c: &Candidate, ask: &Ask<'_>) -> Option<String> {
    let b = busy_for(c, ask)?;
    Some(if c.here {
        format!("this machine is busy ({b})")
    } else {
        format!("{} is busy ({b})", c.announcement.name)
    })
}

/// Why no machine of `candidates` within `ask`'s pin has room for it
/// (FL09), each machine's reason in one line: `mac-mini is busy (load 9.8
/// on 10 cores), build-box has no free agent slot (2 of 2 in use)`.
/// Teammates' machines say only that they are busy: their other reasons
/// are `choose_with`'s to give.
pub fn waiting_why(candidates: &[Candidate], ask: &Ask<'_>) -> String {
    let within = |c: &Candidate| match ask.host {
        Some(HostPin::Os(os)) => c.announcement.os.eq_ignore_ascii_case(os),
        _ => true,
    };
    let why: Vec<String> = candidates
        .iter()
        .filter(|c| within(c))
        .filter_map(|c| {
            if c.teammate.is_some() {
                busy_now(c, ask)
            } else {
                ruled_out(c, ask).or_else(|| busy_now(c, ask))
            }
        })
        .collect();
    if why.is_empty() {
        "no machine has room".into()
    } else {
        why.join(", ")
    }
}

/// `c` as it would be awake: online and not asleep, so `ruled_out` and
/// `busy_for` judge it by what it last announced (FL24).
fn awakened(c: &Candidate) -> Candidate {
    let mut awake = c.clone();
    awake.online = true;
    awake.announcement.asleep = false;
    awake
}

/// Whether `c` is one of the person's machines that last announced itself
/// asleep, with a way to be woken (FL23), and that would take `ask` by that
/// announcement, however busy: it has a clone, the model's instance ready,
/// the needs, and an agent slot (FL24).
fn wakeable_for(c: &Candidate, ask: &Ask<'_>) -> bool {
    !c.here
        && c.teammate.is_none()
        && c.announcement.asleep
        && !c.announcement.wake.is_empty()
        && ruled_out(&awakened(c), ask).is_none()
}

/// What one pass of placing a task chose among: the candidates, the
/// choice, if any, and why none has room.
type Pass = (Vec<Candidate>, Option<Choice>, Option<String>);

/// One pass's choice (FL09): waiting (`holding`), among the machines with
/// room alone, and none when none has, with why each has none; else
/// `choose_with`'s. The candidates the picks index; `Err` when no machine
/// could take it even busy.
fn choose_waiting(
    all: Vec<Candidate>,
    ask: &Ask<'_>,
    team: &Team,
    holding: bool,
) -> Result<Pass, String> {
    if !holding {
        let c = choose_with(&all, ask, team)?;
        return Ok((all, Some(c), None));
    }
    let why = waiting_why(&all, ask);
    let mut roomy = all.clone();
    roomy.retain(|c| c.here || busy_now(c, ask).is_none());
    match choose_with(&roomy, ask, team) {
        Ok(c) => Ok((roomy, Some(c), Some(why))),
        Err(_) => {
            // A machine asleep that would take it is waited for (FL24): no
            // machine awake could, but one can be woken.
            if let Err(e) = choose_with(&all, ask, team)
                && !all.iter().any(|c| wakeable_for(c, ask))
            {
                return Err(e);
            }
            Ok((all, None, Some(why)))
        }
    }
}

/// Whether `there` has clearly more room than `here`: `ROOMIER_BY` more
/// headroom, to within rounding.
fn roomier(there: f64, here: f64) -> bool {
    there - here >= ROOMIER_BY - 1e-9
}

/// `url` as a `git clone` is told it: a password or token never, and for
/// `http` and `https` no user either. An `ssh` or scp-style user stays, as
/// `git clone` needs it, since it is no secret.
fn without_credentials(url: &str) -> String {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let Some((user, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    let web = matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https");
    if web || user.contains(':') {
        format!("{scheme}://{host}/{path}")
    } else {
        url.to_string()
    }
}

/// What a `run` tells a machine with no clone (FL21, FL22): the origin's
/// URL without its credentials, and the history offered over a direct
/// path; neither to a teammate's machine (not `own`), to which trust does
/// not travel.
fn reach(
    own: bool,
    clone_url: &str,
    serving: Option<&super::history::Serving>,
) -> (
    Option<String>,
    Option<gruntas_client::host_command::HistoryOffer>,
) {
    if !own {
        return (None, None);
    }
    (
        (!clone_url.is_empty()).then(|| without_credentials(clone_url)),
        serving.map(|h| h.offer.clone()),
    )
}

/// The account a task runs on, on one machine (A18).
#[derive(Debug, Clone, PartialEq)]
pub enum Account<'a> {
    Ready(&'a AnnouncedInstance),
    /// Every account that could run it is at its limit: when the first of
    /// them lifts, in milliseconds since the Unix epoch, where it is known.
    Limited(Option<i64>),
    /// None that could run it is ready: why, with its fix.
    Missing(String),
}

/// The account `c` runs `ask` on (A18): the one asked for, when the call
/// named it or `c` is this machine, which resolved it. Elsewhere the account
/// asked for is only this machine's default, so it is that one when `c` has
/// it ready and not at its limit, else the ready account of the same harness
/// with the most usage left, one whose usage is not known last.
pub fn account<'a>(c: &'a Candidate, ask: &Ask<'_>) -> Account<'a> {
    let (name, wanted) = (&c.announcement.name, &ask.model.instance);
    let asked = c.announcement.instances.iter().find(|i| i.name == *wanted);
    let missing = || {
        Account::Missing(match asked {
            Some(i) => format!(
                "{name} cannot run {wanted}: {}",
                i.fix
                    .clone()
                    .unwrap_or_else(|| format!("{} is not ready ({})", i.name, i.state))
            ),
            None => format!(
                "{name} has no account {wanted} to run {}: sign one in there with gruntas connect",
                ask.model
            ),
        })
    };
    if c.here || ask.exact {
        return asked
            .filter(|i| i.ready)
            .map_or_else(missing, Account::Ready);
    }
    let now = now_ms();
    let ready: Vec<&AnnouncedInstance> = c
        .announcement
        .instances
        .iter()
        .filter(|i| {
            i.ready && (i.name == *wanted || crate::instances::runs(&i.kind, &ask.model.model))
        })
        .collect();
    if ready.is_empty() {
        return missing();
    }
    let order = |i: &AnnouncedInstance| {
        (
            i.name != *wanted,
            used(i, &ask.model.model, now).unwrap_or(f64::INFINITY),
        )
    };
    let open = ready
        .iter()
        .filter(|i| limited(i, &ask.model.model, now).is_none())
        .min_by(|a, b| {
            let (a, b) = (order(a), order(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
    match open {
        Some(i) => Account::Ready(i),
        None => Account::Limited(
            ready
                .iter()
                .filter_map(|i| limited(i, &ask.model.model, now).flatten())
                .min(),
        ),
    }
}

/// Whether a usage window counts `model`'s use: one named for a family of
/// Claude models (`seven_day_opus`) counts that family's alone.
fn counts(window: &str, model: &str) -> bool {
    ["opus", "sonnet", "haiku", "fable"]
        .iter()
        .find(|f| window.contains(**f))
        .is_none_or(|f| model.contains(*f))
}

/// What an account last reported of each usage window that counts `model`'s
/// use and has not reset by `now`: its status, how much is used, and when it
/// resets.
fn windows<'a>(
    i: &'a AnnouncedInstance,
    model: &'a str,
    now: i64,
) -> impl Iterator<Item = (LimitState, Option<f64>, Option<i64>)> + 'a {
    let last = i.limit.iter().map(|l| {
        (
            l.window.as_deref().unwrap_or_default(),
            l.status,
            l.used_percent,
            l.resets_at_ms,
        )
    });
    let all = i
        .windows
        .iter()
        .map(|w| (w.window.as_str(), w.status, w.used_percent, w.resets_at_ms))
        .chain(last);
    all.filter(move |(w, _, _, at)| counts(w, model) && at.is_none_or(|t| t > now))
        .map(|(_, s, used, at)| (s, used, at))
}

/// Whether an account is at its limit at `now`, and when that lifts: the
/// last of the windows it is limited in, none when one gave no time.
fn limited(i: &AnnouncedInstance, model: &str, now: i64) -> Option<Option<i64>> {
    windows(i, model, now)
        .filter(|(s, _, _)| *s == LimitState::Limited)
        .map(|(_, _, at)| at)
        .reduce(|a, b| a.zip(b).map(|(a, b)| a.max(b)))
}

/// How much of an account's most-used window is used, 0 to 100, where it
/// says: 0 once every one it reported has reset.
fn used(i: &AnnouncedInstance, model: &str, now: i64) -> Option<f64> {
    windows(i, model, now)
        .filter_map(|(_, used, _)| used)
        .reduce(f64::max)
        .or_else(|| {
            (windows(i, model, now).next().is_none()
                && i.windows.iter().any(|w| counts(&w.window, model)))
            .then_some(0.0)
        })
}

/// `account`'s, when one is ready.
fn instance<'a>(c: &'a Candidate, ask: &Ask<'_>) -> Option<&'a AnnouncedInstance> {
    match account(c, ask) {
        Account::Ready(i) => Some(i),
        Account::Limited(_) | Account::Missing(_) => None,
    }
}

/// The model `c` is sent for `ask`: on the account it runs it on there. A
/// teammate's machine picks among those it shares, and a command runs on none.
fn model_there(c: &Candidate, ask: &Ask<'_>) -> ModelRef {
    let own = c.teammate.is_none() && !is_exec(ask);
    instance(c, ask).filter(|_| own).map_or_else(
        || ask.model.clone(),
        |i| ModelRef {
            instance: i.name.clone(),
            model: ask.model.model.clone(),
        },
    )
}

/// Whether a call's choice of model names the account, rather than leaving
/// it to this machine's default: `<instance>/<model>`, or an instance alone.
fn names_account(asked: &ModelChoice, resolved: &ModelRef) -> bool {
    asked.instance.is_some()
        || asked
            .model
            .as_deref()
            .map(str::trim)
            .is_some_and(|m| m == resolved.instance || m.contains('/'))
}

/// The refusal of a task pinned to a machine of the person's that could take
/// it but for its accounts, all at their limit (A18): nothing is sent there.
/// A task's model, its pin as typed, and the spec with its pin resolved to
/// a device id: the first steps of `drive`.
fn prepared(
    f: &dyn Fleet,
    spec: TaskSpec,
) -> Result<(ModelRef, Option<String>, TaskSpec), Failure> {
    let model = model_of(f, &spec).map_err(|why| Failure::Failed {
        machine: "this machine".into(),
        reason: why,
    })?;
    let asked = spec.host.as_ref().map(HostPin::written);
    let spec = resolved(f, spec).map_err(Failure::NoMachine)?;
    Ok((model, asked, spec))
}

/// `why` with a resolved pin (a device id) put back as the person typed it.
fn as_typed(why: String, pin: Option<&str>, asked: Option<&str>) -> String {
    match (pin, asked) {
        (Some(pin), Some(asked)) if pin != asked => why.replace(pin, asked),
        _ => why,
    }
}

/// `called` is the machine as the person asked for it.
fn pinned_limited(
    all: &[Candidate],
    ask: &Ask<'_>,
    called: &dyn Fn(&Candidate) -> String,
) -> Option<Failure> {
    let Some(HostPin::Machine(n)) = ask.host else {
        return None;
    };
    let c = all.iter().find(|c| c.teammate.is_none() && answers(c, n))?;
    match account(c, ask) {
        Account::Limited(until) if !is_exec(ask) && unfit(c, ask).is_none() => {
            Some(Failure::Limited {
                machine: called(c),
                until,
            })
        }
        _ => None,
    }
}

/// Why `c` cannot take `ask` at all (see the module's docs), with the fix
/// where there is one ("run: git clone <clone_url>"); none when it can.
pub fn ruled_out(c: &Candidate, ask: &Ask<'_>) -> Option<String> {
    // A command runs on no account (FL25).
    unfit(c, ask).or_else(|| match account(c, ask) {
        _ if is_exec(ask) => None,
        Account::Ready(_) => None,
        Account::Limited(until) => Some(lines::limited(&c.announcement.name, until)),
        Account::Missing(why) => Some(why),
    })
}

/// `ruled_out`, its accounts left aside.
fn unfit(c: &Candidate, ask: &Ask<'_>) -> Option<String> {
    let a = &c.announcement;
    let name = &a.name;
    // Asleep first: a sleeping machine's presence lapses within seconds, and
    // "asleep" is what the person can act on (FL24).
    if !c.here && a.asleep {
        return Some(format!("{name} is asleep"));
    }
    if !c.online {
        return Some(format!("{name} is offline"));
    }
    if let Some(need) = lacks(c, ask) {
        return Some(format!("{name} has no {need}"));
    }
    if !c.here {
        let Some(cap) = &a.capacity else {
            return Some(format!(
                "{name} runs a gruntas older than automatic allocation: update gruntas there"
            ));
        };
        match a.not_accepting() {
            None => {}
            Some(NotAccepting::OnBattery) => {
                return Some(format!("{name} is {}", super::hosts::ON_BATTERY));
            }
            Some(NotAccepting::AcceptOff) => {
                return Some(format!(
                    "{name} does not take work from your other machines: on {name}, run: gruntas server accept on"
                ));
            }
            // A reason from a newer gruntas: no fix this one can name.
            Some(NotAccepting::Other) => {
                return Some(format!(
                    "{name} does not take work from your other machines now"
                ));
            }
        }
        // One that clones on demand takes a task all the same (FL21): it
        // ranks after the machines with a warm clone. A command (FL25) runs
        // only in a clone the person trusted there.
        let reaches = if is_exec(ask) {
            a.repositories.iter().any(|r| r.origin == ask.origin)
        } else {
            a.has_clone(ask.origin) || a.clones_on_demand
        };
        if !reaches {
            if ask.clone_url.is_empty() {
                return Some(format!(
                    "{name} has no copy of this repository, and its gruntas cannot receive one: update gruntas there"
                ));
            }
            return Some(format!(
                "{name} has no clone of {}: on {name}, run: git clone {}",
                ask.origin,
                without_credentials(ask.clone_url)
            ));
        }
        let taken = cap.agent_slots.in_use.saturating_add(c.placed_recently);
        if !is_exec(ask) && (cap.agent_slots.total == 0 || taken >= cap.agent_slots.total) {
            return Some(format!(
                "{name} has no free agent slot ({taken} of {} in use)",
                cap.agent_slots.total
            ));
        }
    }
    None
}

/// The first of the task's needs `c` does not announce (FL13); none when it
/// has them all.
fn lacks<'a>(c: &Candidate, ask: &Ask<'a>) -> Option<&'a str> {
    ask.needs
        .iter()
        .find(|n| !c.announcement.features.contains(n))
        .map(String::as_str)
}

/// Why a task that needs `needs` is refused at once (FL13): no machine
/// online and awake announces them all. Each that does but is offline or
/// asleep is named; none when one can take it, busy or not.
pub fn no_machine_has(candidates: &[Candidate], needs: &[String]) -> Option<String> {
    if needs.is_empty() {
        return None;
    }
    let has = |c: &&Candidate| needs.iter().all(|n| c.announcement.features.contains(n));
    // A machine asleep with a way to be woken may yet take it (FL24).
    if candidates.iter().filter(has).any(|c| {
        c.here
            || (c.online && !c.announcement.asleep)
            || (c.announcement.asleep && !c.announcement.wake.is_empty() && c.teammate.is_none())
    }) {
        return None;
    }
    let with: Vec<String> = candidates
        .iter()
        .filter(has)
        .map(|c| {
            format!(
                "{} is {}",
                c.announcement.name,
                if c.online || c.announcement.asleep {
                    "asleep"
                } else {
                    "offline"
                }
            )
        })
        .collect();
    let with = if with.is_empty() {
        "none".to_string()
    } else {
        format!("none ({})", with.join(", "))
    };
    Some(format!(
        "No machine of yours has {}; machines with it: {with}.",
        needs.join(" and ")
    ))
}

/// Whether the account `c` would run `ask` on reports it is near its usage
/// limit (D6), or at it.
fn near_limit(c: &Candidate, ask: &Ask<'_>) -> bool {
    // A teammate's machine runs it on one it shares.
    let on = if c.teammate.is_some() {
        shareable_for(c, ask)
    } else {
        instance(c, ask)
    };
    on.is_some_and(|i| {
        windows(i, &ask.model.model, now_ms()).any(|(s, _, _)| s != LimitState::Allowed)
    })
}

/// Whether a machine announces its memory under pressure (FL02): it ranks
/// after every machine that is not, and is never "clearly roomier".
fn pressured(c: &Candidate) -> bool {
    c.announcement
        .capacity
        .and_then(|c| c.memory_pressure)
        .is_some_and(|p| p >= crate::builds::MAX_PRESSURE)
}

/// Whether `c` would clone the repository for the task (FL21): another
/// machine with no clone of it, which clones on demand.
pub fn cold(c: &Candidate, ask: &Ask<'_>) -> bool {
    !c.here && !c.announcement.has_clone(ask.origin)
}

/// A machine's rank: one that would clone the repository after every one
/// with a warm clone (FL21), then under memory pressure and near its usage
/// limit, then free agent slots, a person at it (FL14), free build slots,
/// load per core and free memory.
type Rank = (
    (bool, bool, bool),
    std::cmp::Reverse<u32>,
    bool,
    std::cmp::Reverse<u32>,
    f64,
    std::cmp::Reverse<u64>,
);

/// How a machine ranks among the others (D5, D6): lower sorts first.
fn rank(c: &Candidate, ask: &Ask<'_>) -> Rank {
    let cap = weighed(c, ask).unwrap_or_default();
    let near = (cold(c, ask), pressured(c), near_limit(c, ask));
    let agents = cap
        .agent_slots
        .total
        .saturating_sub(cap.agent_slots.in_use)
        .saturating_sub(c.placed_recently);
    let builds = cap.build_slots.total.saturating_sub(cap.build_slots.in_use);
    // Bookable memory where it is announced (FL17), else free memory.
    let memory = bookable(c, ask).unwrap_or(cap.free_memory);
    (
        near,
        std::cmp::Reverse(agents),
        c.announcement.attended,
        std::cmp::Reverse(builds),
        cap.load_1m / f64::from(cap.cores.max(1)),
        std::cmp::Reverse(memory),
    )
}

/// `of` sorted best first; machines that rank alike stay in the order given.
fn ranked(of: &[usize], candidates: &[Candidate], ask: &Ask<'_>) -> Vec<usize> {
    let mut v = of.to_vec();
    v.sort_by(|&a, &b| {
        let (x, y) = (rank(&candidates[a], ask), rank(&candidates[b], ask));
        x.0.cmp(&y.0)
            .then(x.1.cmp(&y.1))
            .then(x.2.cmp(&y.2))
            .then(x.3.cmp(&y.3))
            .then(x.4.partial_cmp(&y.4).unwrap_or(std::cmp::Ordering::Equal))
            .then(x.5.cmp(&y.5))
    });
    v
}

/// The picks among `candidates` for `ask` (see the module's docs); `Err`
/// is why none can take it, each machine's reason and fix.
pub fn choose(candidates: &[Candidate], ask: &Ask<'_>) -> Result<Choice, String> {
    choose_with(candidates, ask, &Team::default())
}

/// `choose` among the candidates at `base`, the person's own machines.
fn choose_in(candidates: &[Candidate], base: &[usize], ask: &Ask<'_>) -> Result<Choice, String> {
    let named = |c: &Candidate| match ask.host {
        None | Some(HostPin::Any) | Some(HostPin::Cluster { .. }) => true,
        Some(HostPin::Machine(n)) => answers(c, n),
        Some(HostPin::Os(os)) => c.announcement.os.eq_ignore_ascii_case(os),
    };
    let within: Vec<usize> = base
        .iter()
        .copied()
        .filter(|&i| named(&candidates[i]))
        .collect();
    if within.is_empty() {
        return Err(match ask.host {
            Some(HostPin::Machine(n)) => {
                format!("None of your machines is named {n}. gruntas machines lists them.")
            }
            Some(HostPin::Os(os)) => {
                format!("None of your machines runs {os}. gruntas machines lists them.")
            }
            _ => "There is no machine to run it on.".to_string(),
        });
    }
    let mut why_not = Vec::new();
    let mut can = Vec::new();
    for &i in &within {
        match ruled_out(&candidates[i], ask) {
            Some(why) => why_not.push(format!("- {why}")),
            None => can.push(i),
        }
    }
    if can.is_empty() {
        return Err(format!(
            "No machine can take this task:\n{}",
            why_not.join("\n")
        ));
    }
    let here = can.iter().copied().find(|&i| candidates[i].here);
    let pick = |i: usize| {
        if candidates[i].here {
            Pick::Here
        } else {
            Pick::There(i)
        }
    };
    match ask.host {
        // A machine by name: that one alone, with no fallback.
        Some(HostPin::Machine(n)) => {
            let i = can[0];
            // The pin as written: the `Placer` puts back what the person
            // typed for one it resolved to a device id (A20).
            let why = if candidates[i].here {
                "you asked for this machine".to_string()
            } else {
                lines::asked_for(n)
            };
            Ok(Choice {
                picks: vec![pick(i)],
                why,
            })
        }
        Some(pin) => {
            let order = ranked(&can, candidates, ask);
            let first = order[0];
            let mut picks = vec![pick(first)];
            if !candidates[first].here {
                if let Some(&second) = order[1..].iter().find(|&&i| !candidates[i].here) {
                    picks.push(Pick::There(second));
                }
                if here.is_some() {
                    picks.push(Pick::Here);
                }
            }
            let what = match pin {
                HostPin::Os(os) => format!("the most room of your {os} machines"),
                _ => "the most room".to_string(),
            };
            let why = if candidates[first].here {
                format!("this machine has {what}")
            } else {
                format!("{} has {what}", candidates[first].announcement.name)
            };
            Ok(Choice { picks, why })
        }
        None => {
            let here_busy = here.and_then(|i| busy_for(&candidates[i], ask));
            let others: Vec<usize> = can
                .iter()
                .copied()
                .filter(|&i| !candidates[i].here)
                .collect();
            let order = ranked(&others, candidates, ask);
            let mut why = here_busy.map(|b| format!("this machine is busy ({b})"));
            // Here unless busy, or the best of the others is clearly roomier,
            // not near its usage limit and not under memory pressure, as
            // this machine is not.
            if let (Some(h), None) = (here, &why) {
                let mine = headroom(&candidates[h]);
                match order
                    .first()
                    .map(|&i| (&candidates[i], headroom(&candidates[i])))
                {
                    Some((best, theirs))
                        if !near_limit(best, ask)
                            && !pressured(best)
                            && !cold(best, ask)
                            && roomier(theirs, mine) =>
                    {
                        why = Some(format!(
                            "it has more room (headroom {theirs:.2}, here {mine:.2})"
                        ));
                    }
                    _ => {
                        return Ok(Choice {
                            picks: vec![Pick::Here],
                            why: "this machine has room".into(),
                        });
                    }
                }
            }
            let mut picks: Vec<Pick> = order.into_iter().take(2).map(Pick::There).collect();
            if here.is_some() {
                picks.push(Pick::Here);
            }
            let why = why.unwrap_or_else(|| match candidates.iter().find(|c| c.here) {
                Some(h) => format!(
                    "this machine cannot take it ({})",
                    ruled_out(h, ask).unwrap_or_default()
                ),
                None => "the most room".into(),
            });
            Ok(Choice { picks, why })
        }
    }
}

/// Whether the machine pin `n` names `c`: by its device id, as a pin
/// resolved by the person's machine names is (`resolved`), or by the name
/// it announces.
fn answers(c: &Candidate, n: &str) -> bool {
    c.announcement.device.eq_ignore_ascii_case(n)
        || c.announcement.name.eq_ignore_ascii_case(n)
        || c.chain_name
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case(n))
}

/// `pin` resolved by the person's machine names `named` (the machine
/// names spec, D8, R-NAME-5, R-NAME-12): a machine by its handle, an
/// alias, its chain name or its Tailscale default becomes a pin of its
/// device id, so a machine on an older client, which knows nothing of its
/// names, is still reached by its handle. A reference no machine of the
/// person's answers to is left as it is when one of `teammates` announces
/// that name; else, and when two machines answer to it, it is refused
/// with D8's words, never guessed. Any other pin is left as it is.
pub fn resolve_pin(
    named: &super::machine_names::Named,
    pin: HostPin,
    teammates: &[Candidate],
) -> Result<HostPin, String> {
    let HostPin::Machine(reference) = &pin else {
        return Ok(pin);
    };
    match named.resolve(reference) {
        Ok(m) => Ok(HostPin::Machine(m.device.clone())),
        Err(e @ gruntas_client::machine_names::ResolveError::Ambiguous { .. }) => {
            Err(e.to_string())
        }
        Err(_)
            if teammates
                .iter()
                .any(|c| c.announcement.name.eq_ignore_ascii_case(reference)) =>
        {
            Ok(pin)
        }
        Err(e) => Err(e.to_string()),
    }
}

/// `spec` with its machine pin resolved (`resolve_pin`) by the fleet's
/// machine names; as it is without them.
fn resolved(f: &dyn Fleet, mut spec: TaskSpec) -> Result<TaskSpec, String> {
    let (Some(pin @ HostPin::Machine(_)), Some(named)) = (spec.host.clone(), f.named()) else {
        return Ok(spec);
    };
    // Only the teammates' machines `choose_with` would pick by name: in
    // the repository's workspace.
    let teammates = match named.resolve(&pin.written()) {
        Ok(_) => Vec::new(),
        Err(_) => {
            let (team, theirs) = f.team(&spec.cwd);
            theirs
                .into_iter()
                .filter(|c| {
                    c.teammate
                        .as_ref()
                        .is_some_and(|t| team.workspace.as_deref() == Some(t.workspace.as_str()))
                })
                .collect()
        }
    };
    spec.host = Some(resolve_pin(&named, pin, &teammates)?);
    Ok(spec)
}

/// The workspace and name of each cluster `c` is in, as it announces them.
fn clusters_of(c: &Candidate) -> impl Iterator<Item = (&str, &str)> {
    c.announcement.teammates.iter().flat_map(|t| {
        t.clusters
            .iter()
            .map(|r| (r.workspace.as_str(), r.cluster.as_str()))
    })
}

/// The owner's name a line gives a teammate's machine: "Maya".
fn owner_of(c: &Candidate) -> &str {
    c.teammate.as_ref().map_or("you", |t| t.owner.as_str())
}

/// The shareable instance of a teammate's machine that can run `ask`'s
/// model (R-CLU-12): ready, shareable, and announcing that model id.
fn shareable_for<'a>(c: &'a Candidate, ask: &Ask<'_>) -> Option<&'a AnnouncedInstance> {
    let shared = c
        .announcement
        .teammates
        .as_ref()
        .map_or(&[][..], |t| &t.shareable[..]);
    c.announcement
        .instances
        .iter()
        .find(|i| i.ready && shared.contains(&i.name) && i.models.contains(&ask.model.model))
}

/// Why a teammate's machine `c` cannot take `ask` (R-CLU-18), each reason
/// naming the machine, the reason, the fix and who can fix it (R-CLU-20);
/// none when it can. `named` is a machine `--on` named, which only the
/// registry's lease refuses for the delegator's machine limit (D17).
pub fn teammate_ruled_out(
    c: &Candidate,
    ask: &Ask<'_>,
    team: &Team,
    named: bool,
) -> Option<String> {
    let a = &c.announcement;
    let (name, owner) = (&a.name, owner_of(c));
    let t = c.teammate.as_ref()?;
    if !c.online {
        return Some(format!(
            "{name} is offline. It takes tasks again once {owner} starts it"
        ));
    }
    if a.asleep {
        return Some(format!("{name} is asleep"));
    }
    if let Some(need) = lacks(c, ask) {
        return Some(format!("{name} has no {need}"));
    }
    let (Some(cap), Some(offer)) = (&a.capacity, &a.teammates) else {
        return Some(format!(
            "{name} runs a gruntas older than clusters. {owner} can update it with gruntas upgrade"
        ));
    };
    if offer.people_list_at == 0
        || team.now.saturating_sub(offer.people_list_at) > gruntas_client::people_list::STALE_AFTER
    {
        return Some(lines::stale(name, &t.workspace_name));
    }
    match a.not_accepting() {
        None => {}
        Some(NotAccepting::OnBattery) => {
            return Some(format!("{name} is {}", super::hosts::ON_BATTERY));
        }
        Some(NotAccepting::AcceptOff) => {
            return Some(format!(
                "{name} isn't taking work now. {owner} can turn it on with gruntas server accept on"
            ));
        }
        Some(NotAccepting::Other) => {
            return Some(format!("{name} isn't taking work now. Ask {owner}"));
        }
    }
    // No model asked (a listing): any ready shareable instance will do.
    let serves = if ask.model.model.is_empty() {
        a.instances
            .iter()
            .any(|i| i.ready && offer.shareable.contains(&i.name))
    } else {
        shareable_for(c, ask).is_some()
    };
    if !serves {
        let cluster = clusters_of(c)
            .find(|(ws, _)| *ws == t.workspace)
            .map_or(gruntas_client::people_list::DEFAULT_CLUSTER, |(_, n)| n);
        return Some(lines::no_account(
            name,
            owner,
            cluster,
            Some(ask.model.model.as_str()).filter(|m| !m.is_empty()),
        ));
    }
    let taken = offer.slots.in_use.saturating_add(c.placed_recently);
    if taken >= offer.slots.total
        || cap.agent_slots.in_use.saturating_add(c.placed_recently) >= cap.agent_slots.total
    {
        return Some(lines::no_room(
            name,
            taken.min(offer.slots.total),
            offer.slots.total,
        ));
    }
    if !ask.origin.is_empty() && !a.repositories.iter().any(|r| r.origin == ask.origin) {
        return Some(lines::no_clone(
            name,
            owner,
            ask.origin,
            &without_credentials(ask.clone_url),
        ));
    }
    if !named
        && let Some((limit, counted)) = team.limit
        && !t.counted
        && counted >= limit
    {
        return Some(lines::over_limit(name, limit));
    }
    None
}

/// How a teammate's machine ranks: one already counted toward the
/// delegator's limit first (R-CLU-23), then by teammate slots free, then as
/// the person's own rank.
fn teammate_order(of: &[usize], candidates: &[Candidate], ask: &Ask<'_>) -> Vec<usize> {
    let mut v = ranked(of, candidates, ask);
    v.sort_by_key(|&i| {
        let c = &candidates[i];
        let free = c.announcement.teammates.as_ref().map_or(0, |t| {
            t.slots
                .total
                .saturating_sub(t.slots.in_use)
                .saturating_sub(c.placed_recently)
        });
        (
            !c.teammate.as_ref().is_some_and(|t| t.counted),
            std::cmp::Reverse(free),
        )
    });
    v
}

/// The picks among `candidates`, the person's own machines and teammates'
/// shared ones, for `ask` under `team` (the clusters spec, D17, D19–D23,
/// R-CLU-17, R-CLU-18; see the module's docs for the person's own):
///
/// - No pin: the person's own machines exactly as `choose` picks them.
///   Only when that leaves this machine busy, or no own machine can take
///   it, do teammates' machines of `team.workspace` become candidates —
///   narrowed to `team.cluster`'s when one is configured, else to the
///   project's cluster (`Team::narrowing`, the projects spec, D22) — ranked
///   machines already counted toward the limit first; this machine stays
///   last.
/// - `any`, `any:<os>`: the person's own machines alone.
/// - A machine by name: the person's own of that name, else a teammate's
///   in the repository's workspace, with no fallback.
/// - `cluster:`: its machines, the person's own first, then teammates';
///   when none can take it, this machine, saying so — unless it is busy
///   too, or `team.strict`, which refuse.
pub fn choose_with(candidates: &[Candidate], ask: &Ask<'_>, team: &Team) -> Result<Choice, String> {
    let own: Vec<usize> = (0..candidates.len())
        .filter(|&i| candidates[i].teammate.is_none())
        .collect();
    let theirs = |i: &usize| candidates[*i].teammate.is_some();
    let here = candidates
        .iter()
        .position(|c| c.here && ruled_out(c, ask).is_none());
    let here_busy = here.and_then(|i| busy_for(&candidates[i], ask));
    match ask.host {
        Some(HostPin::Any | HostPin::Os(_)) => choose_in(candidates, &own, ask),
        Some(HostPin::Machine(n)) => {
            if own.iter().any(|&i| answers(&candidates[i], n)) {
                return choose_in(candidates, &own, ask);
            }
            let found = (0..candidates.len()).filter(theirs).find(|&i| {
                candidates[i].announcement.name.eq_ignore_ascii_case(n)
                    && team.workspace.as_deref().is_some_and(|ws| {
                        candidates[i]
                            .teammate
                            .as_ref()
                            .is_some_and(|t| t.workspace == ws)
                    })
            });
            let Some(i) = found else {
                return choose_in(candidates, &own, ask);
            };
            match teammate_ruled_out(&candidates[i], ask, team, true) {
                Some(why) => Err(format!("No machine can take this task:\n- {why}")),
                None => Ok(Choice {
                    picks: vec![Pick::There(i)],
                    why: format!("you asked for {n}"),
                }),
            }
        }
        Some(HostPin::Cluster { workspace, name }) => {
            let ws = resolve_cluster(candidates, team, workspace.as_deref(), name)?;
            let inside = |c: &Candidate| clusters_of(c).any(|(w, n)| w == ws && n == name);
            let mut why_not = Vec::new();
            let (mut mine, mut shared) = (Vec::new(), Vec::new());
            for i in
                (0..candidates.len()).filter(|&i| !candidates[i].here && inside(&candidates[i]))
            {
                let c = &candidates[i];
                let out = if c.teammate.is_some() {
                    teammate_ruled_out(c, ask, team, false)
                } else {
                    ruled_out(c, ask)
                };
                match out {
                    Some(why) => why_not.push(format!("- {why}")),
                    None if c.teammate.is_some() => shared.push(i),
                    None => mine.push(i),
                }
            }
            let mut order = ranked(&mine, candidates, ask);
            order.extend(teammate_order(&shared, candidates, ask));
            let written = HostPin::Cluster {
                workspace: workspace.clone(),
                name: name.clone(),
            }
            .written();
            let reasons = if why_not.is_empty() {
                String::new()
            } else {
                format!("\n{}", why_not.join("\n"))
            };
            if order.is_empty() {
                if team.strict {
                    return Err(format!("{}{reasons}", lines::full_strict(name)));
                }
                return match (here, here_busy) {
                    (Some(_), None) => Ok(Choice {
                        picks: vec![Pick::Here],
                        why: lines::full_here(name),
                    }),
                    _ => Err(format!("{}{reasons}", lines::full_and_busy(name))),
                };
            }
            let mut picks: Vec<Pick> = order.iter().take(2).map(|&i| Pick::There(i)).collect();
            if here.is_some() && !team.strict {
                picks.push(Pick::Here);
            }
            Ok(Choice {
                picks,
                why: format!("you asked for {written}"),
            })
        }
        None => {
            let mine = choose_in(candidates, &own, ask);
            let all_busy = match &mine {
                Ok(c) => c.picks.first() == Some(&Pick::Here) && here_busy.is_some(),
                Err(_) => true,
            };
            let Some(ws) = team.workspace.as_deref().filter(|_| all_busy) else {
                return mine;
            };
            let narrowing = team.narrowing();
            let narrowed = |c: &Candidate| {
                narrowing.is_none_or(|(name, _)| clusters_of(c).any(|(w, n)| w == ws && n == name))
            };
            let mut why_not = Vec::new();
            let mut can = Vec::new();
            for i in (0..candidates.len()).filter(theirs) {
                let c = &candidates[i];
                if c.teammate.as_ref().is_none_or(|t| t.workspace != ws) || !narrowed(c) {
                    continue;
                }
                match teammate_ruled_out(c, ask, team, false) {
                    Some(why) => why_not.push(format!("- {why}")),
                    None => can.push(i),
                }
            }
            if can.is_empty() {
                return mine.map_err(|e| {
                    if why_not.is_empty() {
                        e
                    } else {
                        format!("{e}\n{}", why_not.join("\n"))
                    }
                });
            }
            let mut picks: Vec<Pick> = teammate_order(&can, candidates, ask)
                .into_iter()
                .take(2)
                .map(Pick::There)
                .collect();
            if here.is_some() {
                picks.push(Pick::Here);
            }
            let why = match (narrowing, &team.project) {
                (Some((_, true)), Some(p)) => lines::projects_cluster(&p.alias),
                _ => lines::BUSY.into(),
            };
            Ok(Choice { picks, why })
        }
    }
}

/// The workspace `cluster:<name>` (or `cluster:<workspace>/<name>`) is in
/// (R-CLU-17): the one given, else the only one of the person's with a
/// cluster of that name. Refused for a cluster the person isn't in, and for
/// a name that is in more than one of their workspaces, listing the
/// qualified names.
fn resolve_cluster(
    candidates: &[Candidate],
    team: &Team,
    workspace: Option<&str>,
    name: &str,
) -> Result<String, String> {
    let mut known: Vec<(String, String)> = team.clusters.clone();
    if known.is_empty() {
        known = candidates
            .iter()
            .flat_map(|c| clusters_of(c).map(|(w, n)| (w.to_string(), n.to_string())))
            .collect();
    }
    let mut workspaces: Vec<&str> = known
        .iter()
        .filter(|(w, n)| n == name && workspace.is_none_or(|ws| ws == w))
        .map(|(w, _)| w.as_str())
        .collect();
    workspaces.sort_unstable();
    workspaces.dedup();
    match workspaces[..] {
        [] => Err(lines::not_yours(
            &workspace.map_or_else(|| name.to_string(), |ws| format!("{ws}/{name}")),
        )),
        [ws] => Ok(ws.to_string()),
        _ => Err(lines::ambiguous(name, &workspaces)),
    }
}

/// The lines placement says (R-CLU-19, R-CLU-20, R-CLU-23): golden-tested
/// as they are.
pub mod lines {
    /// Why a teammate's machine was picked with no pin.
    pub const BUSY: &str = "your machines are busy";

    /// A task held for a machine woken for it (FL24): `waking build-box
    /// (asleep since 03:12)`, the time of its last announcement.
    pub fn waking(machine: &str, since: Option<i64>) -> String {
        let at = since
            .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%H:%M")
                    .to_string()
            });
        match at {
            Some(at) => format!("waking {machine} (asleep since {at})"),
            None => format!("waking {machine} (asleep)"),
        }
    }

    /// A machine that did not wake in time (FL24).
    pub fn not_woken(
        machine: &str,
        hold: std::time::Duration,
        backoff: std::time::Duration,
    ) -> String {
        format!(
            "{machine} did not wake within {}, so it is not woken again for {}",
            super::duration(hold),
            super::duration(backoff)
        )
    }

    /// A machine asleep that no awake machine could wake (FL24).
    pub fn cannot_wake(machine: &str, why: &str) -> String {
        format!("{machine} is asleep and cannot be woken: {why}")
    }

    /// Why a machine is passed by after losing two tasks in a row (FL11):
    /// `mac-mini is cooling down for 9m after losing two tasks in a row`.
    pub fn cooling(machine: &str, left: std::time::Duration) -> String {
        format!(
            "{machine} is cooling down for {} after losing two tasks in a row",
            super::duration(left)
        )
    }

    /// Why a task that waited its most for room runs here anyway (FL09):
    /// `no machine had room in 10m00s (mac-mini is busy (load 9.8 on 10
    /// cores)), so it runs here anyway`.
    pub fn waited(most: std::time::Duration, why: &str) -> String {
        format!(
            "no machine had room in {} ({why}), so it runs here anyway",
            super::duration(most)
        )
    }

    /// `→ rig (Maya's, default) — your machines are busy`; a machine of the
    /// person's own is `→ desk — …`. With uncommitted changes in the work,
    /// it says so.
    pub fn placed(
        machine: &str,
        owner_cluster: Option<(&str, &str)>,
        why: &str,
        uncommitted: bool,
    ) -> String {
        let whose = owner_cluster.map_or_else(String::new, |(owner, cluster)| {
            format!(" ({owner}'s, {cluster})")
        });
        let changes = if uncommitted {
            " with your uncommitted changes"
        } else {
            ""
        };
        format!("→ {machine}{whose}{changes} · {why}")
    }

    /// Why a teammate's machine was picked with no pin when the project's
    /// cluster narrowed it (the projects spec, D22): `gruntas's cluster`.
    pub fn projects_cluster(alias: &str) -> String {
        format!("{alias}'s cluster")
    }

    /// Why a machine a pin named was picked.
    pub fn asked_for(machine: &str) -> String {
        format!("you asked for {machine}")
    }

    /// Why a machine whose accounts are all at their limit takes no task
    /// (A18): `studio's accounts are limited until 18:30`.
    pub fn limited(machine: &str, until: Option<i64>) -> String {
        let until = until
            .map(|ms| format!(" until {}", crate::host::clock(ms)))
            .unwrap_or_default();
        format!("{machine}'s accounts are limited{until}")
    }

    /// What a task asked to run in a mode that asks nobody is told of the
    /// machine it was placed on (A17).
    pub fn held_to_edits(machine: &str) -> String {
        format!("! {machine} runs it in acceptEdits at most: commands need an allow rule there")
    }

    /// The line after it.
    pub fn follow(session: &str) -> String {
        format!("follow: gruntas sessions attach {session} · gruntas status")
    }

    /// What Ctrl-C while following says.
    pub fn detached(machine: &str) -> String {
        format!("still running on {machine}")
    }

    /// The first placement on a shared machine not yet in the person's
    /// 30-day set, on a plan with a machine limit (R-CLU-23): none on a
    /// plan without one, or for a machine already counted.
    pub fn counts(machine: &str, limit: Option<u32>, counted: bool) -> Option<String> {
        let n = limit.filter(|_| !counted)?;
        let machines = if n == 1 {
            "your 1 machine".to_string()
        } else {
            format!("one of your {n} machines")
        };
        Some(format!("{machine} now counts as {machines} for 30 days."))
    }

    pub fn stale(machine: &str, workspace: &str) -> String {
        format!(
            "{machine} hasn't heard from {workspace}'s people list in 7 days. An admin of {workspace} can fix it by starting any of their machines"
        )
    }

    /// None of its shareable accounts serves the model, or it shares none.
    pub fn no_account(machine: &str, owner: &str, cluster: &str, model: Option<&str>) -> String {
        let model = model.map_or_else(String::new, |m| format!(" for {m}"));
        format!(
            "{machine} has no account teammates can use{model}. {owner} can add one with gruntas cluster join {cluster} --account <api-key account>"
        )
    }

    /// A machine of the person's own whose only login is a subscription,
    /// which is never shared (D12).
    pub fn subscription_only(machine: &str) -> String {
        format!(
            "{machine} has only a subscription login, which is never shared. Add an API key with gruntas connect"
        )
    }

    pub fn no_room(machine: &str, in_use: u32, total: u32) -> String {
        format!(
            "{machine} has no room for teammates ({in_use} of {total} in use). It frees up when a task ends"
        )
    }

    pub fn no_clone(machine: &str, owner: &str, origin: &str, url: &str) -> String {
        if url.is_empty() {
            // A repository with no origin (FL22) goes only to your own machines.
            return format!(
                "{machine} has no clone of this repository, which has no origin {owner} could clone it from"
            );
        }
        format!("{machine} has no clone of {origin}. {owner} can run git clone {url}")
    }

    pub fn over_limit(machine: &str, limit: u32) -> String {
        format!(
            "{machine} is over your {limit}-machine limit, so it was skipped. More machines: gruntas billing"
        )
    }

    pub fn not_yours(cluster: &str) -> String {
        format!("{cluster} isn't a cluster you're in. gruntas cluster lists yours")
    }

    pub fn ambiguous(name: &str, workspaces: &[&str]) -> String {
        let named: Vec<String> = workspaces
            .iter()
            .map(|ws| format!("cluster:{ws}/{name}"))
            .collect();
        format!(
            "cluster:{name} is a cluster in more than one of your workspaces. Say which: {}",
            named.join(", ")
        )
    }

    pub fn full_here(cluster: &str) -> String {
        format!("{cluster} is full, so it runs on this machine")
    }

    pub fn full_and_busy(cluster: &str) -> String {
        format!(
            "{cluster} is full and this machine is busy. Try again, or pin a machine from gruntas machines"
        )
    }

    pub fn full_strict(cluster: &str) -> String {
        format!(
            "{cluster} is full, and --strict runs nothing on this machine instead. Try again, or pin a machine from gruntas machines"
        )
    }
}

/// Whether a `started` received at `received_ms` (the supervisor's clock)
/// for a `run` whose `notAfterMs` was `not_after_ms` came in time: by
/// `notAfterMs` and `ANSWER_GRACE` more. One that did not has its child
/// stopped (see the module's docs).
pub fn in_time(not_after_ms: i64, received_ms: i64) -> bool {
    in_time_within(not_after_ms, received_ms, ANSWER_GRACE)
}

fn in_time_within(not_after_ms: i64, received_ms: i64, grace: Duration) -> bool {
    received_ms <= not_after_ms.saturating_add(grace.as_millis() as i64)
}

/// A child's result, as its log names it and `result_of` checked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRef {
    /// The transport and its key; both none for a child that changed
    /// nothing.
    pub transport: Option<String>,
    pub key: Option<String>,
    pub against: String,
    pub denied: Vec<String>,
}

/// The result of `child` in `events`, its log as followed (R-ALLOC-8):
/// none while its turn runs, and none when its `turn.completed` is there
/// and no `task.result` yet (the bridge logs it once the result is
/// stored). The first `task.result` in the child's session whose `turnId`
/// is the completed turn's is the one taken. `Err`, which fails the task,
/// for a `task.result` in another session, before the turn's
/// `turn.completed` or for another turn, with a transport or key out of
/// shape, or with one and not the other. Beyond these checks a result is
/// not authenticated: it is trusted as the person's own sealed log is,
/// which any of the person's devices can write.
pub fn result_of(events: &[LogEvent], child: &str) -> Result<Option<ResultRef>, String> {
    let mut completed: Option<&str> = None;
    for e in events {
        match &e.body {
            LogBody::TurnCompleted { turn_id, .. } if e.session_id == child => {
                completed = Some(turn_id)
            }
            LogBody::TaskResult {
                turn_id,
                transport,
                key,
                against,
                denied,
                error,
            } => {
                if e.session_id != child {
                    return Err(format!(
                        "a task result from session {}, which is not the child {child}",
                        e.session_id
                    ));
                }
                match completed {
                    None => {
                        return Err("the child logged its result before its turn completed".into());
                    }
                    Some(t) if t != turn_id => {
                        return Err(format!(
                            "the child's result is of turn {turn_id}, not of the turn {t} that completed"
                        ));
                    }
                    Some(_) => {}
                }
                // Said by the child's bridge, whole: why its result could
                // not be packed or stored, its work kept in its worktree.
                if let Some(why) = error {
                    return Err(why.clone());
                }
                match (transport, key) {
                    (Some(t), Some(k)) if slug_shaped(t) && key_shaped(k) => {}
                    (None, None) => {}
                    _ => return Err(
                        "the child's result names a transport or key this gruntas does not read"
                            .into(),
                    ),
                }
                return Ok(Some(ResultRef {
                    transport: transport.clone(),
                    key: key.clone(),
                    against: against.clone(),
                    denied: denied.clone(),
                }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Who runs a task placed on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Here {
    /// The caller, as it runs any subagent (gruntas's own agent):
    /// `Progress::Here` says so.
    Caller,
    /// The `Placer`, as a child in a local worktree of the repository,
    /// landed as a remote one is (gruntas-mcp, which has no engine of its
    /// own). Never through the registry.
    Worktree,
}

/// A task started: its id, `gruntas_collect`'s argument, minted at once, and
/// the working tree its result lands in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handle {
    pub id: String,
    pub cwd: PathBuf,
}

/// Where a task is.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Still being placed. `gruntas_collect` says it is still running, as it
    /// does for `Running`.
    Placing,
    /// No machine has room for it yet (FL09): why, each machine's reason:
    /// `mac-mini is busy (load 9.8 on 10 cores), build-box has no free
    /// agent slot (2 of 2 in use)`.
    Waiting { why: String },
    /// Placed on this machine, for the caller to run (`Here::Caller`).
    Here { why: String },
    /// Running on `machine` (by its handle; `chain_name` the name it
    /// joined with, when that differs, A20) as session `child`.
    Running {
        machine: String,
        chain_name: Option<String>,
        child: String,
        why: String,
    },
    /// Over, its result landed.
    Done(Outcome),
}

/// A finished task (R-ALLOC-8): what the caller's tool result says.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The child's final message.
    pub summary: String,
    /// The files applied to the working tree.
    pub applied: Vec<String>,
    /// When its changes were not applied: the line naming the files and the
    /// worktree they are kept in (`worktree::apply::Applied::note`).
    pub kept: Option<String>,
    /// The approvals denied because a remote child cannot ask (R-ALLOC-14).
    pub denied: Vec<String>,
    pub usage: Usage,
    /// The machine it ran on, by its handle.
    pub machine: String,
    /// The name that machine joined with, when it is not its handle (A20).
    pub chain_name: Option<String>,
    /// Why there: what `Progress` said as it started.
    pub why: String,
    /// The account (instance) it ran on: `claude:work`.
    pub account: String,
    /// The most memory the child's process held, where its machine says;
    /// none from a machine older than it, or a child run in gruntas's own
    /// process.
    pub peak_memory_bytes: Option<u64>,
    /// Run again after its first machine was lost (FL11): `reran on
    /// build-box after mac-mini was lost (asleep)`.
    pub rerun: Option<String>,
}

/// Why a task did not run, or did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// No machine can take it: why, each machine's reason and fix.
    NoMachine(String),
    /// Every candidate left refused it as over the person's machine limit (D15).
    MachineLimit,
    /// The machine it was pinned to has no account below its limit (A18):
    /// when the first lifts, in milliseconds since the Unix epoch.
    Limited { machine: String, until: Option<i64> },
    /// The job is past `handoff::MAX_JOB`.
    TooBig,
    /// The machine went offline mid-task (R-ALLOC-9).
    Offline { machine: String },
    /// The machine announced it was about to sleep mid-task (FL10): lost at
    /// once, not after `OFFLINE_AFTER`.
    Asleep { machine: String },
    /// After the child started: the machine and the reason (D11).
    Failed { machine: String, reason: String },
    /// No task by that id.
    Unknown(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NoMachine(why) => write!(f, "{why}"),
            Failure::MachineLimit => write!(
                f,
                "No machine could take it without going over your plan's machine limit. See gruntas billing."
            ),
            Failure::Limited { machine, until } => write!(
                f,
                "{}. Name another machine, or any.",
                lines::limited(machine, *until)
            ),
            Failure::TooBig => write!(f, "{}", super::handoff::JOB_TOO_BIG),
            Failure::Offline { machine } => write!(
                f,
                "{machine} went offline mid-task; its work is in a worktree there."
            ),
            Failure::Asleep { machine } => write!(
                f,
                "{machine} went to sleep mid-task; its work is in a worktree there."
            ),
            Failure::Failed { machine, reason } => {
                write!(f, "The task failed on {machine}: {reason}")
            }
            Failure::Unknown(id) => write!(f, "No task {id} was started here."),
        }
    }
}

/// How long placement waits and polls. The constants above are what it
/// runs with; a test makes them short.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub recent: Duration,
    pub answer_wait: Duration,
    pub answer_grace: Duration,
    pub offline_after: Duration,
    /// How often a running child's log and its machine's announcement are
    /// looked at, and how often a waiting task looks for room again (FL09):
    /// a responsive machine's announcement period.
    pub poll: Duration,
    /// How long a task waits for room before it runs here anyway (FL09).
    pub max_wait: Duration,
    /// How long a lost machine has to come back (FL11).
    pub grace: Duration,
    /// How long a machine that lost two tasks in a row is passed by (FL11).
    pub cooldown: Duration,
    /// How long a task is held for a machine woken for it (FL24).
    pub wake_hold: Duration,
    /// How long a machine that did not wake is not woken again (FL24).
    pub wake_backoff: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            recent: RECENT,
            answer_wait: ANSWER_WAIT,
            answer_grace: ANSWER_GRACE,
            offline_after: OFFLINE_AFTER,
            poll: Duration::from_secs(2),
            max_wait: MAX_WAIT,
            grace: LOST_GRACE,
            cooldown: COOLDOWN,
            wake_hold: WAKE_HOLD,
            wake_backoff: WAKE_BACKOFF,
        }
    }
}

impl Timing {
    /// The defaults, unless a debug build's test set `GRUNTAS_TEST_LOST_SECS`:
    /// a machine is offline that many seconds past its last announcement,
    /// and lost that many after, instead of `OFFLINE_AFTER` and
    /// `LOST_GRACE`. It shortens them, never lengthens them, and a release
    /// build reads nothing. Keep it above a few of a host's refreshes
    /// (`announce::EVERY`), or a machine that is there reads as gone.
    pub fn from_env() -> Timing {
        Timing::tested(std::env::var("GRUNTAS_TEST_LOST_SECS").ok().as_deref())
    }

    fn tested(secs: Option<&str>) -> Timing {
        let d = Timing::default();
        let Some(secs) = secs
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|s| cfg!(debug_assertions) && *s > 0)
            .map(Duration::from_secs)
        else {
            return d;
        };
        Timing {
            offline_after: secs.min(d.offline_after),
            grace: secs.min(d.grace),
            ..d
        }
    }
}

/// A child run in a local worktree (`Here::Worktree`): what it said and
/// spent, and the worktree its changes are in, which the `Placer` lands.
#[derive(Debug)]
pub struct LocalRun {
    pub summary: String,
    pub usage: Usage,
    /// Where its changes are; none when it changed nothing, which leaves
    /// no worktree to land.
    pub worktree: Option<crate::worktree::Worktree>,
    pub denied: Vec<String>,
    /// Its result's `peakMemoryBytes`.
    pub peak_memory_bytes: Option<u64>,
}

/// What the `Placer` needs of the world outside it: this machine, the
/// registry and the other machines. `fleet::Registry` is the real one;
/// the tests' is a fake. All of it blocks.
pub trait Fleet: Send + Sync {
    /// This device's id, in hex: the `run`'s `requestedBy`.
    fn device(&self) -> String;
    /// The model a call named, else the local subagent's default (D12).
    fn resolve_model(&self, asked: &ModelChoice) -> Result<ModelRef, String>;
    /// This machine as placement sees it, its capacity read now, with the
    /// instance of `model` ready: the caller resolved it here.
    fn here(&self, model: &ModelRef) -> Candidate;
    /// Every other machine as it last announced, `placed_recently` unset;
    /// `Err` is why the registry could not be read.
    fn others(&self) -> Result<Vec<Candidate>, String>;
    /// What placing among teammates' machines from `cwd` is held to
    /// (`Team`), and the teammates' shared machines it may place on
    /// (`teammates::read`): none where the person is in no workspace's
    /// people list.
    fn team(&self, _cwd: &std::path::Path) -> (Team, Vec<Candidate>) {
        (Team::default(), Vec::new())
    }
    /// The cluster attached to `cwd`'s project (the projects spec, D22):
    /// read for an unpinned task alone, which it may narrow. None here.
    fn project_cluster(&self, _cwd: &std::path::Path) -> Option<ProjectCluster> {
        None
    }
    /// The person's machine names and roster, which a machine pin is
    /// resolved by (the machine names spec, D8, R-NAME-5); none where
    /// they can't be read, when a pin names a machine by its chain name.
    fn named(&self) -> Option<super::machine_names::Named> {
        None
    }
    /// The person's machine names as this machine keeps them, read without
    /// waiting on the registry: every line names their machines by these
    /// handles (`by_handle`, A20). None where they can't be read, when a
    /// machine shows by the name it joined with.
    fn shown(&self) -> Option<super::machine_names::Named> {
        None
    }
    /// Whether a teammate's machine can run a task `send_teammate_run`
    /// hands it: until it can, unpinned placement never picks one, so a
    /// busy machine runs its task here at once as before. A pin
    /// (`--on cluster:`) still sends, and says what the machine answered.
    fn sends_to_teammates(&self) -> bool {
        false
    }
    /// Sends `task` to a teammate's shared machine `to` and waits up to
    /// `wait` for its answer, as `send_run` does for the person's own.
    fn send_teammate_run(
        &self,
        to: &Candidate,
        _task: &RunTask,
        _wait: Duration,
    ) -> Result<Option<HostAnswer>, String> {
        Err(format!(
            "{} is a teammate's machine, and this gruntas cannot hand it a task yet",
            to.announcement.name
        ))
    }
    /// The repository `cwd` is in: its origin normalised, and as the clone
    /// has it; none when it has no origin another machine could clone.
    fn repository(&self, cwd: &std::path::Path) -> Option<(String, String)>;
    /// A session this supervisor holds the lease of, to store a job under:
    /// `given` when there is one, else a short-lived one made for the job.
    fn open_store(&self, given: Option<&JobStore>) -> Result<JobStore, String>;
    /// Lets go of a session `open_store` made.
    fn close_store(&self, store: &JobStore);
    /// The job packed from `cwd` (`handoff::pack_job_for`), with the print
    /// of what this machine trusts there (FL21); `direct`: its history can
    /// go over a direct path (FL22).
    fn pack_job(
        &self,
        cwd: &std::path::Path,
        session: &str,
        prompt: &str,
        direct: bool,
    ) -> Result<super::handoff::Bundle, String>;
    /// Listens on this machine's direct addresses for a target that reads
    /// the history of `cwd`'s repository (FL22); none without a direct path.
    fn serve_history(&self, _cwd: &std::path::Path) -> Option<super::history::Serving> {
        None
    }
    /// Seals the job, stores it under `store`, and says where.
    fn put_job(&self, store: &JobStore, job: &super::handoff::Bundle) -> Result<JobRef, String>;
    fn spend_job(&self, job: &JobRef);
    /// Sends `task` to the machine and waits up to `wait` for its answer:
    /// none when it did not answer. `Err` is why it could not be sent.
    fn send_run(
        &self,
        to: &Announcement,
        task: &RunTask,
        wait: Duration,
    ) -> Result<Option<HostAnswer>, String>;
    /// Sends a command (FL25) to the machine as `send_run` sends a task.
    fn send_exec(
        &self,
        to: &Announcement,
        _task: &ExecTask,
        _wait: Duration,
    ) -> Result<Option<HostAnswer>, String> {
        Err(format!("{} cannot be sent a command from here", to.name))
    }
    /// The child's log so far, as events.
    fn watch(&self, child: &str) -> Result<Vec<Value>, String>;
    /// When the machine last announced, in ms by the registry's clock;
    /// none when it never has.
    fn seen(&self, device: &str) -> Option<i64>;
    /// What a task of the repository `origin` is learned to need on this
    /// machine (FL16, FL17); none where nothing was learned.
    fn task_memory(&self, _origin: &str) -> Option<u64> {
        None
    }
    /// Whether the machine's last announcement says it is about to sleep
    /// (FL10).
    fn asleep(&self, _device: &str) -> bool {
        false
    }
    /// Wakes the machine `target`, which last announced itself asleep, from
    /// an awake machine of the person's on its subnet (FL23), among `all`
    /// as placement reads them: that the packet was sent, and by whom; `Err`
    /// is why it could not be woken. It never waits for the machine.
    fn wake(&self, _target: &Announcement, _all: &[Candidate]) -> Result<String, String> {
        Err("this machine cannot wake another".into())
    }
    /// The result `task.result` named, opened.
    fn read_result(
        &self,
        child: &str,
        transport: &str,
        key: &str,
    ) -> Result<super::handoff::Bundle, String>;
    /// `handoff::apply_result`, into `to`.
    fn land(
        &self,
        job: &super::handoff::Bundle,
        result: &super::handoff::Bundle,
        to: &std::path::Path,
    ) -> Result<(crate::worktree::Worktree, crate::worktree::apply::Applied), String>;
    /// Stops the child `child` through its session's own interrupt, as any
    /// follower stops a turn. Used on a child that started too late.
    fn stop(&self, _child: &str) -> Result<(), String> {
        Err("this machine has no way to stop a child".into())
    }
    /// Runs the task as a child in a local worktree (`Here::Worktree`).
    fn run_local(&self, _spec: &TaskSpec, _model: &ModelRef) -> Result<LocalRun, String> {
        Err("this machine has no way to run a child of its own here".into())
    }
    /// Runs a command (FL25) here, in a worktree of the caller's state, its
    /// artifacts copied into the caller's working tree.
    fn run_exec_local(&self, _spec: &TaskSpec) -> Result<super::exec::Local, String> {
        Err("this machine has no way to run a command here".into())
    }
    /// A local child's worktree landed in `to`; none when it changed nothing.
    fn land_local(
        &self,
        wt: &crate::worktree::Worktree,
        to: &std::path::Path,
    ) -> Result<Option<crate::worktree::apply::Applied>, String> {
        crate::worktree::finish_into(wt, to).map_err(|e| e.to_string())
    }
}

/// Where a task stands, as the `Placer` keeps it.
#[derive(Debug, Clone, Default)]
enum State {
    #[default]
    Placing,
    Waiting(String),
    Here(String),
    Running {
        machine: String,
        chain_name: Option<String>,
        child: String,
        why: String,
    },
    Done(Result<Outcome, Failure>),
}

#[derive(Default)]
struct Task {
    state: Mutex<State>,
    changed: Condvar,
    /// The caller gave up (its turn was interrupted): the child is stopped
    /// and nothing lands.
    cancelled: std::sync::atomic::AtomicBool,
    /// Placed on a teammate's machine: its owner, as the people list names
    /// them (R-CLU-21), and the cluster it was placed in.
    owner: Mutex<Option<(String, String)>>,
    /// The account it runs on, on another machine of the person's (A18).
    account: Mutex<Option<String>>,
    /// Placed on a teammate's machine not yet in the person's 30-day set,
    /// on a plan with a machine limit: that it now counts (R-CLU-23).
    notice: Mutex<Option<String>>,
    /// From its start to its end, its result landed or its failure known.
    took: Mutex<Option<Duration>>,
}

impl Task {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn set(&self, s: State) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
        self.changed.notify_all();
    }
}

/// A job's session let go of when placement is over with it, if the
/// `Placer` made it.
struct Release<'a>(&'a dyn Fleet, Option<JobStore>);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        if let Some(s) = self.1.take() {
            self.0.close_store(&s);
        }
    }
}

/// The line the parent's stream carries for where a task runs: `Running on
/// desktop: this machine is busy (3 of 3 build slots in use).` or `Running
/// here: this machine has room.` None while it is being placed or once done.
pub fn stream_line(p: &Progress) -> Option<String> {
    match p {
        Progress::Here { why } => Some(format!("Running here: {why}.")),
        Progress::Running { machine, why, .. } => Some(format!("Running on {machine}: {why}.")),
        Progress::Waiting { why } => Some(format!("Waiting for room: {why}.")),
        Progress::Placing | Progress::Done(_) => None,
    }
}

/// The supervisor's side: places tasks and brings their results back. One
/// per supervisor, kept for its life, so its placements of the last
/// `RECENT` count (D9) and its tasks can be collected. Blocking: an async
/// caller waits on a blocking thread.
pub struct Placer {
    fleet: Box<dyn Fleet>,
    timing: Timing,
    tasks: Mutex<HashMap<String, Arc<Task>>>,
    /// Each placement made, by the device it went to (this one's too),
    /// while it counts as an agent slot and `TASK_MEMORY` in use there
    /// (D9, FL03), with the booking's number, which a refusal takes back.
    recent: Mutex<Vec<(String, Instant, u64)>>,
    /// The tasks waiting for room, in the order they were handed over
    /// (FL09).
    line: Mutex<Line>,
    turns: Condvar,
    /// The next task's place in the line, and the next booking's number.
    next: std::sync::atomic::AtomicU64,
    /// Each machine's tasks lost in a row, and when the last was (FL11).
    losses: Mutex<HashMap<String, (u32, Instant)>>,
    /// The machines woken for waiting tasks (FL24).
    wakes: Mutex<Wakes>,
}

/// The machines this placer woke, and the tasks held for them (FL24).
#[derive(Default)]
struct Wakes {
    /// Each task held for a machine, by its place in the line: the machine's
    /// device and when the hold began.
    held: std::collections::BTreeMap<u64, (String, Instant)>,
    /// When a wake was last sent each machine, so tasks held for one share it.
    sent: HashMap<String, Instant>,
    /// The machines not woken now, until when, and why, in words: one that
    /// did not wake in time, or that nothing could wake.
    failed: HashMap<String, (Instant, String)>,
}

/// The tasks waiting for room (FL09). Every `Timing::poll`, or sooner when
/// a task of this placer ends, a round starts; in a round each waiting task
/// looks for room once, in the order they were handed over, so what one
/// books the next sees. A task that finds none keeps its place, and never
/// holds up the ones behind it.
#[derive(Default)]
struct Line {
    /// Each waiting task's place, and the round it last looked in.
    looked: std::collections::BTreeMap<u64, u64>,
    round: u64,
    /// When the round started.
    at: Option<Instant>,
}

impl Placer {
    /// A placer over the registry `announcer` reaches, with the default
    /// pools and model resolution (`fleet::Registry::new`); `signing` is
    /// this device's key, which a job's session record is signed with.
    pub fn new(announcer: Announcer, signing: gruntas_client::e2e::SigningKey) -> Arc<Placer> {
        Placer::with(
            Box::new(super::fleet::Registry::new(announcer).with_signing(signing)),
            Timing::from_env(),
        )
    }

    pub fn with(fleet: Box<dyn Fleet>, timing: Timing) -> Arc<Placer> {
        Arc::new(Placer {
            fleet,
            timing,
            tasks: Mutex::default(),
            recent: Mutex::default(),
            line: Mutex::default(),
            turns: Condvar::new(),
            next: std::sync::atomic::AtomicU64::new(1),
            losses: Mutex::default(),
            wakes: Mutex::default(),
        })
    }

    /// `spec` handed over: its `Handle` at once, the placing done on a
    /// thread of its own, `here` running a pick of this machine.
    pub fn start(self: &Arc<Self>, spec: TaskSpec, here: Here) -> Handle {
        let id = gruntas_store::new_id();
        let task = Arc::new(Task::default());
        {
            let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            // Finished tasks are kept to be collected, up to a bound.
            // The oldest first: ids sort by the time they were made.
            if tasks.len() >= MAX_KEPT {
                let mut done: Vec<String> = tasks
                    .iter()
                    .filter(|(_, t)| {
                        matches!(
                            *t.state.lock().unwrap_or_else(|e| e.into_inner()),
                            State::Done(_)
                        )
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                done.sort();
                for id in done.into_iter().take(tasks.len() + 1 - MAX_KEPT) {
                    tasks.remove(&id);
                }
            }
            tasks.insert(id.clone(), task.clone());
        }
        let handle = Handle {
            id,
            cwd: spec.cwd.clone(),
        };
        let me = self.clone();
        let t = task.clone();
        let began = Instant::now();
        let spawned = std::thread::Builder::new()
            .name("gruntas-placing".into())
            .spawn(move || {
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    me.drive(&t, spec, here)
                }));
                *t.took.lock().unwrap_or_else(|e| e.into_inner()) = Some(began.elapsed());
                // What this task held here or there is free: the waiting look
                // again now (FL09).
                me.round();
                match ran {
                    Ok(Ok(Some(outcome))) => t.set(State::Done(Ok(outcome))),
                    // Placed here for the caller to run: already said.
                    Ok(Ok(None)) => {}
                    Ok(Err(f)) => t.set(State::Done(Err(f))),
                    Err(_) => t.set(State::Done(Err(Failure::Failed {
                        machine: "this machine".into(),
                        reason: "placement stopped unexpectedly".into(),
                    }))),
                }
            });
        if let Err(e) = spawned {
            task.set(State::Done(Err(Failure::Failed {
                machine: "this machine".into(),
                reason: format!("placement could not start: {e}"),
            })));
        }
        handle
    }

    /// Up to `most` for the task to move past placing and running: where
    /// it is then, its result landed in `h.cwd` once done, taken only as
    /// `result_of` checks it.
    pub fn wait(&self, h: &Handle, most: Duration) -> Result<Progress, Failure> {
        self.until(h, most, false)
    }

    /// The owner of the teammate's machine the task was placed on, as the
    /// people list names them; none on the person's own (R-CLU-21).
    pub fn owner(&self, h: &Handle) -> Option<String> {
        let t = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()?;
        t.owner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .map(|(o, _)| o)
    }

    /// The owner of the teammate's machine the task was placed on and the
    /// cluster it was placed in (`Team::named_cluster`), as the placement
    /// line names them: `("Maya", "design")`; none on the person's own.
    pub fn whose(&self, h: &Handle) -> Option<(String, String)> {
        let t = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()?;
        t.owner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The account the task runs on, once placed on another machine of the
    /// person's (A18); none here, or on a teammate's.
    pub fn account(&self, h: &Handle) -> Option<String> {
        let t = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()?;
        t.account.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// How long the task took, from its start to its end, once it has
    /// ended: its result landed, or its failure known.
    pub fn took(&self, h: &Handle) -> Option<Duration> {
        let t = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()?;
        *t.took.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What placing the task on a teammate's machine new to the person's
    /// 30-day set says: `rig now counts as one of your 2 machines for 30
    /// days.` (R-CLU-23); none otherwise. Taken: it is said once.
    pub fn notice(&self, h: &Handle) -> Option<String> {
        let t = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()?;
        t.notice.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The caller no longer wants the task (its turn was interrupted): a
    /// child that started is stopped, and its result is not landed.
    pub fn cancel(&self, h: &Handle) {
        if let Some(t) = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
        {
            t.cancelled
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Up to `most` for the task to be placed: where it is then, which is
    /// `Placing` still only if the time ran out.
    pub fn placed(&self, h: &Handle, most: Duration) -> Result<Progress, Failure> {
        self.until(h, most, true)
    }

    fn until(
        &self,
        h: &Handle,
        most: Duration,
        placed_is_enough: bool,
    ) -> Result<Progress, Failure> {
        let task = self
            .tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&h.id)
            .cloned()
            .ok_or_else(|| Failure::Unknown(h.id.clone()))?;
        let deadline = Instant::now() + most;
        let mut state = task.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &*state {
                State::Done(r) => return r.clone().map(Progress::Done),
                State::Here(why) => return Ok(Progress::Here { why: why.clone() }),
                State::Running {
                    machine,
                    chain_name,
                    child,
                    why,
                } if placed_is_enough => {
                    return Ok(Progress::Running {
                        machine: machine.clone(),
                        chain_name: chain_name.clone(),
                        child: child.clone(),
                        why: why.clone(),
                    });
                }
                _ => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(match &*state {
                    State::Running {
                        machine,
                        chain_name,
                        child,
                        why,
                    } => Progress::Running {
                        machine: machine.clone(),
                        chain_name: chain_name.clone(),
                        child: child.clone(),
                        why: why.clone(),
                    },
                    State::Waiting(why) => Progress::Waiting { why: why.clone() },
                    _ => Progress::Placing,
                });
            }
            state = task
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// The placements sent `device` within `recent`, and the older ones
    /// forgotten.
    fn recently(&self, device: &str) -> u32 {
        let mut r = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|(_, at, _)| at.elapsed() < self.timing.recent);
        r.iter().filter(|(d, _, _)| d == device).count() as u32
    }

    /// Books a placement on `device` the moment it is decided (D9, FL03):
    /// the booking's number, which `unbook` takes back.
    fn placed_on(&self, device: &str) -> u64 {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.recent.lock().unwrap_or_else(|e| e.into_inner()).push((
            device.to_string(),
            Instant::now(),
            n,
        ));
        n
    }

    /// Takes back a booking for a machine that refused the task: nothing
    /// runs there.
    fn unbook(&self, n: u64) {
        self.recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(_, _, m)| *m != n);
    }

    /// A task was lost on `device` (FL11): two in a row cool it down.
    fn lost_on(&self, device: &str) {
        let mut l = self.losses.lock().unwrap_or_else(|e| e.into_inner());
        let e = l.entry(device.to_string()).or_insert((0, Instant::now()));
        *e = (e.0 + 1, Instant::now());
    }

    /// A task's child on `device` ended in its own way, lost or not: its
    /// losses in a row start again.
    fn kept_on(&self, device: &str) {
        self.losses
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device);
    }

    /// How long `device` is still passed by, having lost two tasks in a row
    /// (FL11); none when it is not.
    fn cooling(&self, device: &str) -> Option<Duration> {
        let mut l = self.losses.lock().unwrap_or_else(|e| e.into_inner());
        let (n, at) = *l.get(device)?;
        if n < 2 {
            return None;
        }
        let left = self
            .timing
            .cooldown
            .checked_sub(at.elapsed())
            .filter(|d| !d.is_zero());
        if left.is_none() {
            l.remove(device);
        }
        left
    }

    /// Whether any task waits for room (FL09): a new one queues behind it.
    fn anyone_waits(&self) -> bool {
        !self
            .line
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .looked
            .is_empty()
    }

    /// Starts a round of the line now (FL09).
    fn round(&self) {
        let mut l = self.line.lock().unwrap_or_else(|e| e.into_inner());
        l.round += 1;
        l.at = Some(Instant::now());
        self.turns.notify_all();
    }

    /// `place` joins the line, or stays in it, having looked this round.
    fn looked(&self, place: u64) {
        let mut l = self.line.lock().unwrap_or_else(|e| e.into_inner());
        let round = l.round;
        l.looked.insert(place, round);
        self.turns.notify_all();
    }

    /// `place` leaves the line: placed, failed or gone to send.
    fn leave(&self, place: u64) {
        self.wakes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .held
            .remove(&place);
        self.line
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .looked
            .remove(&place);
        self.turns.notify_all();
    }

    /// Blocks until `place`'s turn in a round after the one it last looked
    /// in: every task ahead of it has looked in it. False once the task
    /// was cancelled.
    fn turn(&self, task: &Task, place: u64) -> bool {
        let tick = self.timing.poll.max(Duration::from_millis(1));
        let mut l = self.line.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if task.is_cancelled() {
                return false;
            }
            if l.at.is_none_or(|at| at.elapsed() >= tick) {
                l.round += 1;
                l.at = Some(Instant::now());
                self.turns.notify_all();
            }
            let round = l.round;
            let mine = l.looked.get(&place).copied().unwrap_or(0);
            if mine < round && l.looked.range(..place).all(|(_, &r)| r >= round) {
                return true;
            }
            let left = tick
                .saturating_sub(l.at.map_or(Duration::ZERO, |at| at.elapsed()))
                .max(Duration::from_millis(1));
            l = self
                .turns
                .wait_timeout(l, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Places the task and follows it: `None` when it is for the caller to
    /// run here, else its outcome with the result landed.
    /// A need no machine of the person's has, refused now (FL13).
    fn needs_met(
        &self,
        spec: &TaskSpec,
        model: &ModelRef,
        ask: &Ask<'_>,
        has_repo: bool,
    ) -> Result<(), Failure> {
        if spec.needs.is_empty() {
            return Ok(());
        }
        let (all, _, _) = self.candidates(spec, model, ask, has_repo);
        no_machine_has(&all, &spec.needs).map_or(Ok(()), |why| Err(Failure::NoMachine(why)))
    }

    fn drive(
        &self,
        task: &Task,
        spec: TaskSpec,
        here_mode: Here,
    ) -> Result<Option<Outcome>, Failure> {
        let f = &*self.fleet;
        let (model, asked, spec) = prepared(f, spec)?;
        // A refusal names the machine as it was asked for, never by the
        // device id its pin was resolved to.
        let resolved_pin = spec.host.as_ref().map(HostPin::written);
        let as_asked = |why: String| as_typed(why, resolved_pin.as_deref(), asked.as_deref());
        // A machine is called by its handle (A20: `by_handle` set it as the
        // announcement's name); only "you asked for" echoes what was typed.
        let called = |c: &Candidate| c.announcement.name.clone();
        let repository = f.repository(&spec.cwd);
        let (origin, clone_url) = repository.clone().unwrap_or_default();
        if let Some(why) = crate::features::unknown(&spec.needs) {
            return Err(Failure::NoMachine(why));
        }
        let task_memory = f.task_memory(&origin);
        let ask = Ask {
            origin: &origin,
            clone_url: &clone_url,
            model: &model,
            exact: names_account(&spec.model, &model),
            host: spec.host.as_ref(),
            needs: &spec.needs,
            task_memory,
        };
        let mut here = f.here(&model);
        if let Some(named) = f.shown() {
            by_handle(&named, &mut here);
        }
        here.placed_recently = self.recently(&here.announcement.device);
        let (here_name, here_chain) = (here.announcement.name.clone(), here.chain_name.clone());
        let here_device = here.announcement.device.clone();
        // FL09: a task with no machine pin waits for room rather than run on
        // a busy machine. A pin by name, or to a cluster, keeps its own
        // fallback.
        let waits = matches!(spec.host, None | Some(HostPin::Any | HostPin::Os(_)));
        let room = ruled_out(&here, &ask).is_none() && busy_for(&here, &ask).is_none();
        // The usual case reads nothing from the registry: here has room, and
        // more headroom than any other machine could beat (the server's D5),
        // and no task waits ahead of this one.
        let room = room && headroom(&here) > 1.0 - ROOMIER_BY;
        if spec.host.is_none() && room && !self.anyone_waits() {
            self.placed_on(&here_device);
            return self.at_home(
                task,
                &spec,
                here_mode,
                &model,
                (&here_name, here_chain.as_deref()),
                "this machine has room".into(),
            );
        }
        let elsewhere = match &spec.host {
            Some(HostPin::Machine(n)) => {
                !here_name.eq_ignore_ascii_case(n) && !here_device.eq_ignore_ascii_case(n)
            }
            Some(HostPin::Os(os)) => !here.announcement.os.eq_ignore_ascii_case(os),
            Some(HostPin::Cluster { .. }) => true,
            _ => false,
        };
        if repository.is_none() && elsewhere {
            return Err(Failure::NoMachine("This repository has no origin remote another machine could clone, so the task can only run here.".into()));
        }

        let t = &self.timing;
        let own = spec.store.is_none();
        let failed = |reason: String| Failure::Failed {
            machine: "this machine".into(),
            reason,
        };
        let interrupted = |job: &Option<JobRef>| {
            if let Some(job) = job {
                f.spend_job(job);
            }
            Err(failed("the task was interrupted".into()))
        };
        // Its place in the line of waiting tasks (FL09), which it joins
        // behind any task already waiting, and leaves however it ends.
        let place = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        struct Leave<'a>(&'a Placer, u64);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                self.0.leave(self.1);
            }
        }
        let _leave = Leave(self, place);
        // A need no machine of the person's has is refused now, never
        // waited for (FL13).
        self.needs_met(&spec, &model, &ask, repository.is_some())?;
        let mut began = Instant::now();
        let mut in_line = waits && self.anyone_waits();
        if in_line {
            self.looked(place);
        }
        let mut release: Option<Release<'_>> = None;
        // The job as packed, kept to be stored again for a rerun (FL11),
        // and where it is stored while no child has taken it.
        let mut packed: Option<super::handoff::Bundle> = spec.job.clone();
        let mut job: Option<JobRef> = None;
        // The history offered over a direct path while no child has taken
        // the job (FL22).
        let mut serving: Option<super::history::Serving> = None;
        // The machine a child of it was lost on, and how (FL11): left out
        // from then on, its task run again once.
        let mut lost: Option<(String, &'static str)> = None;
        let mut excluded: Vec<String> = Vec::new();
        // The machines that turned it down, and when: left out while it
        // waits, for `recent`.
        let mut turned_down: Vec<(String, String, Instant)> = Vec::new();
        let mut waited: Option<String> = None;
        'pass: loop {
            if in_line && !self.turn(task, place) {
                return interrupted(&job);
            }
            if task.is_cancelled() {
                return interrupted(&job);
            }
            let holding = waits && began.elapsed() < t.max_wait;
            let (mut all, team, unread) =
                self.candidates(&spec, &model, &ask, repository.is_some());
            let cooling = self.narrowed(
                &mut all,
                &excluded,
                waits,
                holding.then_some(&turned_down[..]),
            );
            if let Some(limited) = pinned_limited(&all, &ask, &called) {
                return Err(limited);
            }
            let unread_too = |mut why: String| {
                if let Some(e) = &unread {
                    why.push_str(&format!("\nYour other machines could not be read ({e})."));
                }
                Failure::NoMachine(why)
            };
            let (all, choice, why_none) = choose_waiting(all, &ask, &team, holding)
                .map_err(as_asked)
                .map_err(unread_too)?;
            let mut picks: Vec<Pick> = choice.as_ref().map_or_else(Vec::new, |c| c.picks.clone());
            // "you asked for" echoes what the person typed (A20).
            let mut why = choice
                .as_ref()
                .map_or_else(String::new, |c| as_asked(c.why.clone()));
            if holding && busy_now(&all[0], &ask).is_some() {
                picks.retain(|p| *p != Pick::Here);
            }
            // Waited its most: today's rule, here first, saying why.
            if !holding
                && waits
                && let Some(w) = &waited
                && picks.contains(&Pick::Here)
            {
                picks = vec![Pick::Here];
                why = lines::waited(t.max_wait, w);
            }
            if picks.is_empty() {
                let mut w = why_none.unwrap_or_else(|| "no machine has room".into());
                for said in cooling.iter().chain(
                    turned_down
                        .iter()
                        .filter(|(_, _, at)| at.elapsed() < t.recent)
                        .map(|(_, said, _)| said),
                ) {
                    w.push_str(&format!(", {said}"));
                }
                // A machine asleep that would take it is woken, and the
                // task held for it (FL24).
                if holding {
                    w = self.waking_says(place, &all, &ask, w);
                }
                task.set(State::Waiting(w.clone()));
                waited = Some(w);
                self.looked(place);
                in_line = true;
                continue;
            }
            // Booked before it leaves the line, so the next task in it
            // sees what this one took (D9, FL03).
            let mut booking = Some(self.placed_on(match picks[0] {
                Pick::Here => &here_device,
                Pick::There(i) => &all[i].announcement.device,
            }));
            self.leave(place);
            let mut refused: Vec<(String, String, String)> = Vec::new();
            for pick in &picks {
                if task.is_cancelled() {
                    return interrupted(&job);
                }
                let i = match pick {
                    Pick::Here => {
                        if booking.take().is_none() {
                            self.placed_on(&here_device);
                        }
                        drop(release.take());
                        let says = refused.last().map_or(why.clone(), |(n, _, m)| {
                            format!("{n} would not take it ({m})")
                        });
                        let rerun = lost
                            .as_ref()
                            .map(|(m, k)| format!("reran here after {m} was lost ({k})"));
                        let says = rerun.clone().unwrap_or(says);
                        return self
                            .at_home(
                                task,
                                &spec,
                                here_mode,
                                &model,
                                (&here_name, here_chain.as_deref()),
                                says,
                            )
                            .map(|o| o.map(|o| Outcome { rerun, ..o }));
                    }
                    Pick::There(i) => *i,
                };
                let to = &all[i].announcement;
                let booked = booking.take().unwrap_or_else(|| self.placed_on(&to.device));
                if job.is_none() {
                    // The history the target may need, offered over a
                    // direct path while the task is placed (FL22).
                    serving = serving.or_else(|| f.serve_history(&spec.cwd));
                    let store = f.open_store(spec.store.as_ref()).map_err(failed)?;
                    release = Some(Release(f, own.then(|| store.clone())));
                    if task.is_cancelled() {
                        return interrupted(&job);
                    }
                    // A rerun stores the job packed for the first child,
                    // under this store's session: the same state (FL11).
                    let bundle = match packed.take() {
                        Some(b) => super::handoff::Bundle {
                            session: store.session.clone(),
                            ..b
                        },
                        None => f
                            .pack_job(&spec.cwd, &store.session, &spec.prompt, serving.is_some())
                            .map_err(|e| {
                                if e == super::handoff::JOB_TOO_BIG {
                                    Failure::TooBig
                                } else {
                                    failed(e)
                                }
                            })?,
                    };
                    serving.iter().for_each(|h| h.set_base(&bundle.base));
                    let put = f.put_job(&store, &bundle).map_err(failed)?;
                    packed = Some(bundle);
                    job = Some(put);
                    if task.is_cancelled() {
                        return interrupted(&job);
                    }
                }
                let (Some(bundle), Some(jobref)) = (&packed, job.clone()) else {
                    unreachable!("packed above")
                };
                let name = called(&all[i]);
                if why == lines::asked_for(&to.name) {
                    why = lines::asked_for(&name);
                }
                let chosen = model_there(&all[i], &ask);
                let not_after_ms = now_ms() + t.answer_wait.as_millis() as i64;
                let (clone_url, history) =
                    reach(all[i].teammate.is_none(), &clone_url, serving.as_ref());
                let run = RunTask {
                    origin: origin.clone(),
                    model: chosen.clone(),
                    job: jobref.clone(),
                    budget: spec.budget,
                    requested_by: f.device(),
                    sending_session: spec.sending_session.clone(),
                    permission_mode: mode_sent(&all[i], &spec),
                    not_after_ms,
                    clone_url,
                    history,
                };
                let sent = send(f, &spec, &all[i], &run, t.answer_wait + t.answer_grace);
                let mut turned = |code: &str, message: String, booked_stays: bool| {
                    if !booked_stays {
                        self.unbook(booked);
                    }
                    turned_down.push((
                        to.device.clone(),
                        format!("{name} would not take it ({message})"),
                        Instant::now(),
                    ));
                    refused.push((name.clone(), code.to_string(), message));
                };
                match sent {
                    // Placement has moved on by now (D11): this child
                    // would run beside the next pick's. Its slot stays
                    // booked.
                    Ok(Some(HostAnswer::Started { session_id }))
                        if crate::log::valid_id(&session_id)
                            && !in_time_within(not_after_ms, now_ms(), t.answer_grace) =>
                    {
                        let stopped = match f.stop(&session_id) {
                            Ok(()) => "stopped".to_string(),
                            Err(e) => format!("it could not be stopped: {e}"),
                        };
                        turned(
                            "late",
                            format!(
                                "it started the task after {} s, once placement had moved on ({stopped})",
                                t.answer_wait.as_secs()
                            ),
                            true,
                        );
                    }
                    Ok(Some(HostAnswer::Started { session_id }))
                        if crate::log::valid_id(&session_id) =>
                    {
                        f.spend_job(&jobref);
                        job = None;
                        serving = None;
                        drop(release.take());
                        if let Some((prev, _, m)) = refused.last() {
                            why = format!("{prev} would not take it ({m})");
                        }
                        if all[i].teammate.is_none() && spec.exec.is_none() {
                            *task.account.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(chosen.instance.clone());
                        }
                        if let Some(tm) = &all[i].teammate {
                            *task.owner.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                                tm.owner.clone(),
                                team.named_cluster(spec.host.as_ref()).to_string(),
                            ));
                            *task.notice.lock().unwrap_or_else(|e| e.into_inner()) =
                                lines::counts(&name, team.limit.map(|(n, _)| n), tm.counted);
                        }
                        task.set(State::Running {
                            machine: name.clone(),
                            chain_name: all[i].chain_name.clone(),
                            child: session_id.clone(),
                            why: why.clone(),
                        });
                        if task.is_cancelled() {
                            let _ = f.stop(&session_id);
                            return Err(Failure::Failed {
                                machine: name,
                                reason: "the task was interrupted".into(),
                            });
                        }
                        let rerun = lost
                            .as_ref()
                            .map(|(m, k)| format!("reran on {name} after {m} was lost ({k})"));
                        let loss = match self.outcome(
                            task,
                            &spec,
                            bundle,
                            &name,
                            &to.device,
                            &session_id,
                        )? {
                            Ok(o) => {
                                return Ok(Some(Outcome {
                                    why,
                                    account: chosen.instance.clone(),
                                    rerun,
                                    chain_name: all[i].chain_name.clone(),
                                    ..o
                                }));
                            }
                            Err(loss) => loss,
                        };
                        if let Some((m, k)) = &lost {
                            return Err(Failure::Failed {
                                machine: name.clone(),
                                reason: format!(
                                    "{name} was lost ({loss}) after {m} was lost ({k}), so it is not run a third time"
                                ),
                            });
                        }
                        if !waits {
                            return Err(if loss == "asleep" {
                                Failure::Asleep { machine: name }
                            } else {
                                Failure::Offline { machine: name }
                            });
                        }
                        // Run again: the lost child is stopped, so a result
                        // it still logs never lands.
                        let _ = f.stop(&session_id);
                        excluded.push(to.device.clone());
                        task.set(State::Waiting(format!(
                            "{name} was lost ({loss}); running it again elsewhere"
                        )));
                        lost = Some((name, loss));
                        began = Instant::now();
                        waited = None;
                        continue 'pass;
                    }
                    Ok(Some(HostAnswer::Started { session_id })) => turned(
                        "bad_answer",
                        format!("it answered with {session_id:?}, which is no session id"),
                        false,
                    ),
                    Ok(Some(HostAnswer::Refused { code, message })) => {
                        turned(&code, message, false)
                    }
                    Ok(Some(HostAnswer::Taken { .. })) => {
                        turned("bad_answer", "it answered the task as a move".into(), false)
                    }
                    Ok(Some(
                        HostAnswer::Logins { .. }
                        | HostAnswer::Pong { .. }
                        | HostAnswer::Recorded
                        | HostAnswer::Page(_)
                        | HostAnswer::Changes(_)
                        | HostAnswer::Delivered { .. }
                        | HostAnswer::Lists(_)
                        | HostAnswer::Decided(_)
                        | HostAnswer::Repository(_)
                        | HostAnswer::Ledger(_)
                        | HostAnswer::Reply(_)
                        | HostAnswer::Lowered { .. }
                        | HostAnswer::Ring(_)
                        | HostAnswer::Shown { .. }
                        | HostAnswer::Woke { .. }
                        | HostAnswer::AddEnded { .. }
                        | HostAnswer::Directed(_),
                    )) => turned(
                        "bad_answer",
                        "it answered the task as another command".into(),
                        false,
                    ),
                    // It may still start it, so its slot stays booked.
                    Ok(None) => turned(
                        "no_answer",
                        format!("it did not answer within {} s", t.answer_wait.as_secs()),
                        true,
                    ),
                    Err(e) => turned("unreachable", e, false),
                }
            }
            // Every pick turned it down. Waiting, it waits again (FL09),
            // unless all of them are over the person's machine limit,
            // which waiting does not change.
            if holding && !refused.iter().all(|(_, code, _)| code == "machine_limit") {
                let mut w = refused
                    .iter()
                    .map(|(n, _, m)| format!("{n} would not take it ({m})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                if w.is_empty() {
                    w = "no machine has room".into();
                }
                task.set(State::Waiting(w.clone()));
                waited = Some(w);
                self.looked(place);
                in_line = true;
                continue;
            }
            drop(release.take());
            if refused.iter().all(|(_, code, _)| code == "machine_limit") {
                return Err(Failure::MachineLimit);
            }
            let lines: Vec<String> = refused
                .iter()
                .map(|(n, _, m)| format!("- {n}: {m}"))
                .collect();
            return Err(Failure::NoMachine(format!(
                "No machine took the task:\n{}",
                lines.join("\n")
            )));
        }
    }

    /// What a task that found no room says it waits for (FL24): `w`, with
    /// what could not be woken added, or `waking build-box (asleep since
    /// 03:12)` when it is held for a machine woken for it.
    fn waking_says(&self, place: u64, all: &[Candidate], ask: &Ask<'_>, mut w: String) -> String {
        let (held, notes) = self.waking(place, all, ask);
        if let Some(said) = held {
            return said;
        }
        for said in notes {
            w.push_str(&format!(", {said}"));
        }
        w
    }

    /// FL24: a waiting task that fits no awake machine is held for one
    /// asleep that would take it, which is woken. The line saying so when
    /// it is held (`waking build-box (asleep since 03:12)`), and the notes
    /// on machines that were not woken or did not wake.
    fn waking(
        &self,
        place: u64,
        all: &[Candidate],
        ask: &Ask<'_>,
    ) -> (Option<String>, Vec<String>) {
        let (f, t) = (&*self.fleet, &self.timing);
        let mut notes = Vec::new();
        let mut w = self.wakes.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        w.failed.retain(|_, (until, _)| *until > now);
        let still_asleep = |c: &Candidate| c.announcement.asleep || !c.online;
        notes.extend(
            all.iter()
                .filter(|c| !c.here && c.announcement.asleep)
                .filter_map(|c| w.failed.get(&c.announcement.device))
                .map(|(_, said)| said.clone()),
        );
        // Held already: for as long as it has, until the machine announces.
        if let Some((device, since)) = w.held.get(&place).cloned() {
            match all.iter().find(|c| c.announcement.device == device) {
                Some(c) if still_asleep(c) && since.elapsed() < t.wake_hold => {
                    return (
                        Some(lines::waking(&c.announcement.name, f.seen(&device))),
                        notes,
                    );
                }
                Some(c) if still_asleep(c) => {
                    let said = lines::not_woken(&c.announcement.name, t.wake_hold, t.wake_backoff);
                    w.held.remove(&place);
                    w.sent.remove(&device);
                    w.failed
                        .insert(device, (now + t.wake_backoff, said.clone()));
                    notes.push(said);
                }
                // Awake, or gone: released.
                _ => {
                    w.held.remove(&place);
                }
            }
        }
        // The machines it would be held for: asleep, able to be woken, not
        // left alone, and with room by what they announced after the tasks
        // already held for them (FL24), the roomiest first.
        let held_for =
            |w: &Wakes, device: &str| w.held.values().filter(|(d, _)| d == device).count() as u32;
        let booked: Vec<Candidate> = all
            .iter()
            .filter(|c| !w.failed.contains_key(&c.announcement.device))
            .map(|c| Candidate {
                placed_recently: c.placed_recently + held_for(&w, &c.announcement.device),
                ..c.clone()
            })
            .filter(|c| wakeable_for(c, ask) && busy_for(&awakened(c), ask).is_none())
            .collect();
        let awake: Vec<Candidate> = booked.iter().map(awakened).collect();
        let Some(&best) = ranked(&(0..awake.len()).collect::<Vec<_>>(), &awake, ask).first() else {
            return (None, notes);
        };
        let c = &booked[best];
        let device = c.announcement.device.clone();
        // Held before the wake is sent, so a task passing meanwhile sees it.
        w.held.insert(place, (device.clone(), Instant::now()));
        if w.sent
            .get(&device)
            .is_none_or(|at| at.elapsed() >= t.wake_hold)
        {
            w.sent.insert(device.clone(), Instant::now());
            drop(w);
            let sent = f.wake(&c.announcement, all);
            if let Err(why) = sent {
                let said = lines::cannot_wake(&c.announcement.name, &why);
                let mut w = self.wakes.lock().unwrap_or_else(|e| e.into_inner());
                w.held.retain(|_, (d, _)| *d != device);
                w.sent.remove(&device);
                w.failed
                    .insert(device, (Instant::now() + t.recent, said.clone()));
                notes.push(said);
                return (None, notes);
            }
        }
        (
            Some(lines::waking(&c.announcement.name, f.seen(&device))),
            notes,
        )
    }

    /// `all` less the machines a task is not placed on now: the ones its
    /// children were lost on, those cooling down after losing two tasks in
    /// a row when it waits (FL11), and while it waits those that turned it
    /// down within `recent` (`turned_down`, FL09). Why each cooling one is.
    fn narrowed(
        &self,
        all: &mut Vec<Candidate>,
        excluded: &[String],
        waits: bool,
        turned_down: Option<&[(String, String, Instant)]>,
    ) -> Vec<String> {
        all.retain(|c| c.here || !excluded.contains(&c.announcement.device));
        let mut cooling = Vec::new();
        if waits {
            all.retain(
                |c| match self.cooling(&c.announcement.device).filter(|_| !c.here) {
                    Some(left) => {
                        cooling.push(lines::cooling(&c.announcement.name, left));
                        false
                    }
                    None => true,
                },
            );
        }
        if let Some(turned_down) = turned_down {
            all.retain(|c| {
                c.here
                    || !turned_down.iter().any(|(d, _, at)| {
                        *d == c.announcement.device && at.elapsed() < self.timing.recent
                    })
            });
        }
        cooling
    }

    /// Follows the started child `child` on `machine` to its end (FL11):
    /// its outcome; or, its machine lost (asleep, or gone) with no result,
    /// how, the loss counted toward a cooldown; or its failure, the
    /// code's.
    fn outcome(
        &self,
        task: &Task,
        spec: &TaskSpec,
        job: &super::handoff::Bundle,
        machine: &str,
        device: &str,
        child: &str,
    ) -> Result<Result<Outcome, &'static str>, Failure> {
        let loss = match self.follow(task, spec, job, machine, device, child) {
            Ok(o) => {
                self.kept_on(device);
                return Ok(Ok(o));
            }
            Err(Failure::Offline { .. }) => "gone",
            Err(Failure::Asleep { .. }) => "asleep",
            Err(e) => {
                self.kept_on(device);
                return Err(e);
            }
        };
        self.lost_on(device);
        Ok(Err(loss))
    }

    /// Every machine placement weighs for `spec`: this one first, its
    /// capacity read now, then the person's others and, when they could be
    /// picked, teammates' shared ones (the clusters spec), each with this
    /// placer's recent bookings on it; what placing among teammates' is
    /// held to; and why the others could not be read.
    fn candidates(
        &self,
        spec: &TaskSpec,
        model: &ModelRef,
        ask: &Ask<'_>,
        has_origin: bool,
    ) -> (Vec<Candidate>, Team, Option<String>) {
        let f = &*self.fleet;
        let named = f.shown();
        let mut here = f.here(model);
        here.placed_recently = self.recently(&here.announcement.device);
        let room = ruled_out(&here, ask).is_none()
            && busy_for(&here, ask).is_none()
            && headroom(&here) > 1.0 - ROOMIER_BY;
        let mut all = vec![here];
        let mut unread = None;
        let mut team = Team::default();
        if has_origin {
            match f.others() {
                Ok(others) => {
                    for mut c in others {
                        c.placed_recently = self.recently(&c.announcement.device);
                        all.push(c);
                    }
                }
                Err(e) => unread = Some(e),
            }
            // Teammates' machines (the clusters spec): read only when they
            // could be picked — pinned by name or cluster, or with this
            // machine busy. Never for a command (FL25).
            if spec.exec.is_none() && (spec.host.is_some() || (!room && f.sends_to_teammates())) {
                let (t, theirs) = f.team(&spec.cwd);
                team = Team {
                    strict: spec.strict,
                    ..t
                };
                // The project's cluster narrows only an unpinned task
                // (the projects spec, D22): read only for one, unless the
                // fleet's team named it already.
                if spec.host.is_none() && team.project.is_none() {
                    team.project = f.project_cluster(&spec.cwd);
                }
                for mut c in theirs {
                    c.placed_recently = self.recently(&c.announcement.device);
                    all.push(c);
                }
            }
        }
        // The person's machines by their handles (A20).
        if let Some(named) = &named {
            all.iter_mut().for_each(|c| by_handle(named, c));
        }
        (all, team, unread)
    }

    /// The task placed on this machine: for the caller to run, or run here
    /// by the `Placer` in a worktree.
    /// `at` is this machine's handle and, when it differs, the name it
    /// joined with (A20).
    fn at_home(
        &self,
        task: &Task,
        spec: &TaskSpec,
        mode: Here,
        model: &ModelRef,
        at: (&str, Option<&str>),
        why: String,
    ) -> Result<Option<Outcome>, Failure> {
        let (name, chain_name) = (at.0, at.1.map(str::to_string));
        let f = &*self.fleet;
        // Booked here as on any machine by the caller (D9, FL03): its slot
        // and memory count before this machine's own reading shows them.
        if mode == Here::Caller {
            task.set(State::Here(why));
            return Ok(None);
        }
        task.set(State::Running {
            machine: name.to_string(),
            chain_name: chain_name.clone(),
            child: String::new(),
            why: why.clone(),
        });
        let failed = |reason: String| Failure::Failed {
            machine: name.to_string(),
            reason,
        };
        if spec.exec.is_some() {
            let ran = f.run_exec_local(spec).map_err(failed)?;
            return Ok(Some(Outcome {
                summary: ran.summary,
                applied: ran.applied,
                kept: None,
                denied: Vec::new(),
                usage: Usage::default(),
                machine: name.to_string(),
                chain_name,
                why,
                account: String::new(),
                peak_memory_bytes: ran.peak_memory_bytes,
                rerun: None,
            }));
        }
        let ran = f.run_local(spec, model).map_err(failed)?;
        let (applied, kept) = match &ran.worktree {
            Some(wt) => {
                let landed = f
                    .land_local(wt, &spec.cwd)
                    .map_err(|e| failed(format!("its changes could not be applied: {e}")))?;
                split(wt, landed)
            }
            None => (Vec::new(), None),
        };
        Ok(Some(Outcome {
            summary: ran.summary,
            applied,
            kept,
            denied: ran.denied,
            usage: ran.usage,
            machine: name.to_string(),
            chain_name,
            why,
            account: model.instance.clone(),
            peak_memory_bytes: ran.peak_memory_bytes,
            rerun: None,
        }))
    }

    /// Follows the child `child` on `machine` until its one turn is over,
    /// then lands its result (R-ALLOC-8).
    fn follow(
        &self,
        task: &Task,
        spec: &TaskSpec,
        job: &super::handoff::Bundle,
        machine: &str,
        device: &str,
        child: &str,
    ) -> Result<Outcome, Failure> {
        let f = &*self.fleet;
        let t = &self.timing;
        let failed = |reason: String| Failure::Failed {
            machine: machine.to_string(),
            reason,
        };
        let mut alive = Instant::now();
        let mut read = Instant::now();
        let mut ended: Option<Instant> = None;
        let mut seen_events = 0;
        let mut announced: Option<i64> = None;
        let mut lost: Option<(Instant, Failure)> = None;
        let done = loop {
            std::thread::sleep(t.poll);
            if task.is_cancelled() {
                let _ = f.stop(child);
                return Err(failed("the task was interrupted".into()));
            }
            match f.watch(child) {
                Ok(events) => {
                    read = Instant::now();
                    if events.len() != seen_events {
                        seen_events = events.len();
                        alive = Instant::now();
                    }
                    match finished(&events, child) {
                        Some(Ok(done)) => break done,
                        Some(Err(why)) => return Err(failed(why)),
                        // Its result is logged right after its turn: a
                        // bridge that went before it did is no result.
                        None if turn_ended(&events, child)
                            && ended.get_or_insert_with(Instant::now).elapsed()
                                >= t.offline_after =>
                        {
                            return Err(failed("its turn ended but it logged no result".into()));
                        }
                        None => {}
                    }
                }
                Err(e) if read.elapsed() >= t.offline_after * 3 => {
                    return Err(failed(format!("its log could not be read: {e}")));
                }
                Err(_) => {}
            }
            // Alive when its announcement is seen to move on: a machine gone
            // quiet is offline `offline_after` past its last announcement
            // (and a poll), not twice that. Only the registry's own times
            // are compared, so this machine's clock never counts.
            if let Some(at) = f.seen(device) {
                if announced.is_some_and(|before| at > before) {
                    alive = Instant::now();
                }
                announced = Some(announced.map_or(at, |before| before.max(at)));
            }
            // Lost: gone quiet for `offline_after`, or said it sleeps (FL10),
            // which is lost now, not a minute on. It has `grace` to come
            // back, streaming or announcing awake, before it is (FL11).
            let asleep = f.asleep(device);
            if asleep && alive.elapsed() < t.offline_after && lost.is_none() {
                lost = Some((
                    Instant::now(),
                    Failure::Asleep {
                        machine: machine.to_string(),
                    },
                ));
            } else if !asleep
                && lost
                    .as_ref()
                    .is_some_and(|(_, l)| matches!(l, Failure::Asleep { .. }))
            {
                lost = None;
            }
            if alive.elapsed() >= t.offline_after && lost.is_none() {
                lost = Some((
                    Instant::now(),
                    Failure::Offline {
                        machine: machine.to_string(),
                    },
                ));
            } else if alive.elapsed() < t.offline_after
                && lost
                    .as_ref()
                    .is_some_and(|(_, l)| matches!(l, Failure::Offline { .. }))
            {
                lost = None;
            }
            if let Some((at, loss)) = &lost
                && at.elapsed() >= t.grace
            {
                return Err(loss.clone());
            }
        };
        let (applied, kept) = match (&done.transport, &done.key) {
            (Some(transport), Some(key)) => {
                let result = f
                    .read_result(child, transport, key)
                    .map_err(|e| failed(format!("its result could not be read: {e}")))?;
                if task.is_cancelled() {
                    return Err(failed("the task was interrupted".into()));
                }
                // A command's artifacts, copied in (FL25): nothing else of
                // its worktree comes back.
                if spec.exec.is_some() {
                    let applied = super::exec::copy_back(&result, &spec.cwd).map_err(|e| {
                        failed(format!("its artifacts could not be copied back: {e}"))
                    })?;
                    f.spend_job(&JobRef {
                        session: child.to_string(),
                        transport: transport.clone(),
                        key: key.clone(),
                    });
                    return Ok(Outcome {
                        summary: done.summary,
                        applied,
                        kept: None,
                        denied: Vec::new(),
                        usage: done.usage,
                        machine: machine.to_string(),
                        chain_name: None,
                        why: String::new(),
                        account: String::new(),
                        peak_memory_bytes: done.peak_memory_bytes,
                        rerun: None,
                    });
                }
                let (wt, landed) = f
                    .land(job, &result, &spec.cwd)
                    .map_err(|e| failed(format!("its result could not be applied: {e}")))?;
                // Spent only once landed: a failed landing can read it again.
                f.spend_job(&JobRef {
                    session: child.to_string(),
                    transport: transport.clone(),
                    key: key.clone(),
                });
                split(&wt, Some(landed))
            }
            _ => (Vec::new(), None),
        };
        Ok(Outcome {
            summary: done.summary,
            applied,
            kept,
            denied: done.denied,
            usage: done.usage,
            machine: machine.to_string(),
            chain_name: None,
            why: String::new(),
            account: String::new(),
            peak_memory_bytes: done.peak_memory_bytes,
            rerun: None,
        })
    }
}

/// The model a task runs on, resolved (D12); a command's none (FL25).
fn model_of(f: &dyn Fleet, spec: &TaskSpec) -> Result<ModelRef, String> {
    if spec.exec.is_some() {
        return Ok(no_model());
    }
    // An empty instance is a command's mark (`is_exec`): a task never has one.
    f.resolve_model(&spec.model).and_then(|m| {
        if m.instance.is_empty() {
            Err("the model names no account to run on. Pass <account>/<model> or a model id".into())
        } else {
            Ok(m)
        }
    })
}

/// The permission mode `to` is sent with the task (D13): what it asks for,
/// else the mode it was sent from. A teammate's machine is sent none.
fn mode_sent(to: &Candidate, spec: &TaskSpec) -> Option<PermissionMode> {
    spec.permission_mode
        .or(spec.session_mode)
        .filter(|_| to.teammate.is_none())
}

/// `run` sent to the candidate `to`, and its answer waited for up to `wait`:
/// a teammate's machine through the teammate's way; a command (FL25) as an
/// `exec`, to the person's own machines alone.
fn send(
    f: &dyn Fleet,
    spec: &TaskSpec,
    to: &Candidate,
    run: &RunTask,
    wait: Duration,
) -> Result<Option<HostAnswer>, String> {
    match &spec.exec {
        Some(e) => f.send_exec(
            &to.announcement,
            &ExecTask {
                origin: run.origin.clone(),
                job: run.job.clone(),
                artifacts: e.artifacts.clone(),
                requested_by: run.requested_by.clone(),
                not_after_ms: run.not_after_ms,
            },
            wait,
        ),
        None if to.teammate.is_some() => f.send_teammate_run(to, run, wait),
        None => f.send_run(&to.announcement, run, wait),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The files applied and the note on what was kept, from what landing
/// `wt` came to.
fn split(
    wt: &crate::worktree::Worktree,
    landed: Option<crate::worktree::apply::Applied>,
) -> (Vec<String>, Option<String>) {
    use crate::worktree::apply::Applied as A;
    match landed {
        None => (Vec::new(), None),
        Some(A::Applied(files)) => (files, None),
        Some(A::AppliedLeft(files, why)) => {
            let note = A::AppliedLeft(files.clone(), why).note(wt);
            (files, note)
        }
        Some(a) => (Vec::new(), a.note(wt)),
    }
}

/// What a child's log says once its one turn is over: its summary, usage,
/// and the result `task.result` names; or why it did not complete. None
/// while it runs, and between its `turn.completed` and its `task.result`.
struct Finish {
    summary: String,
    usage: Usage,
    transport: Option<String>,
    key: Option<String>,
    denied: Vec<String>,
    peak_memory_bytes: Option<u64>,
}

/// Whether the child's turn has completed, in whatever way.
fn turn_ended(events: &[Value], child: &str) -> bool {
    events
        .iter()
        .filter_map(|e| serde_json::from_value::<LogEvent>(e.clone()).ok())
        .any(|e| e.session_id == child && matches!(e.body, LogBody::TurnCompleted { .. }))
}

fn finished(events: &[Value], child: &str) -> Option<Result<Finish, String>> {
    let events: Vec<LogEvent> = events
        .iter()
        .filter_map(|e| serde_json::from_value::<LogEvent>(e.clone()).ok())
        .collect();
    let mut summary = String::new();
    let mut turn = None;
    for e in events.iter().filter(|e| e.session_id == child) {
        match &e.body {
            LogBody::ItemCompleted {
                item: Item::AssistantText { text },
                ..
            } => summary = text.clone(),
            LogBody::TurnCompleted {
                status,
                usage,
                error,
                peak_memory_bytes,
                ..
            } => turn = Some((*status, *usage, error.clone(), *peak_memory_bytes)),
            _ => {}
        }
    }
    let (status, usage, error, peak_memory_bytes) = turn?;
    if status != TurnStatus::Completed {
        let why = error.map_or_else(|| "its turn was interrupted".to_string(), |e| e.message);
        return Some(Err(why));
    }
    match result_of(&events, child) {
        Err(e) => Some(Err(e)),
        Ok(None) => None,
        Ok(Some(r)) => Some(Ok(Finish {
            summary,
            usage,
            transport: r.transport,
            key: r.key,
            denied: r.denied,
            peak_memory_bytes,
        })),
    }
}

/// The `Placer` gruntas-mcp's delegation tools (R-ALLOC-11) place by, made
/// on first use: none when sync is not set up here.
pub type PlacerSource = Arc<dyn Fn() -> Option<Arc<Placer>> + Send + Sync>;

/// The one line a finished task's answer starts with: where it ran, how
/// long it took, what it spent and on which account, and its peak memory
/// where its machine said: `done on mac-mini in 6m41s · 182k tokens
/// (claude:work) · peak 3.1G memory`.
pub fn done_line(o: &Outcome, took: Duration) -> String {
    let mut line = format!(
        "done on {} in {} · {} tokens",
        clean(&o.machine),
        duration(took),
        count(o.usage.total().max(0) as u64)
    );
    if !o.account.is_empty() {
        line.push_str(&format!(" ({})", clean(&o.account)));
    }
    if let Some(peak) = o.peak_memory_bytes {
        line.push_str(&format!(" · peak {} memory", bytes(peak)));
    }
    line
}

/// A finished command's line (FL25), as `done_line` but with no tokens or
/// account, which a command spends none of: `done on build-box in 4m12s ·
/// peak 1.2G memory`.
pub fn ran_line(o: &Outcome, took: Duration) -> String {
    let mut line = format!("done on {} in {}", clean(&o.machine), duration(took));
    if let Some(peak) = o.peak_memory_bytes {
        line.push_str(&format!(" · peak {} memory", bytes(peak)));
    }
    line
}

/// A failed task's: `failed on mac-mini after 2m10s`, or `failed after 3s`
/// for one that never reached a machine.
pub fn failed_line(f: &Failure, took: Duration) -> String {
    match f {
        Failure::Failed { machine, .. }
        | Failure::Offline { machine }
        | Failure::Asleep { machine } => {
            format!("failed on {} after {}", clean(machine), duration(took))
        }
        _ => format!("failed after {}", duration(took)),
    }
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// `46s`, `6m41s`, `1h02m`.
fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
    }
}

/// `740`, `182k`, `1.2M`.
fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// `640M`, `3.1G`.
fn bytes(n: u64) -> String {
    const M: u64 = 1 << 20;
    const G: u64 = 1 << 30;
    match n {
        0..M => format!("{}K", n >> 10),
        M..G => format!("{}M", n / M),
        _ => format!("{:.1}G", n as f64 / G as f64),
    }
}

/// A delegated task's answer once it ran on another machine: its summary,
/// where it ran, what landed in the working tree or was kept, and the
/// approvals it was denied (R-ALLOC-8, R-ALLOC-14).
pub fn told(o: &Outcome) -> String {
    let mut text = o.summary.trim_end().to_string();
    text.push_str(&format!("\n\nRan on {}.", o.machine));
    if let Some(r) = &o.rerun {
        let mut r = r.clone();
        r[..1].make_ascii_uppercase();
        text.push_str(&format!("\n{r}."));
    }
    if !o.why.is_empty() {
        text.push_str(&format!("\nPlaced there because {}.", o.why));
    }
    if !o.applied.is_empty() {
        text.push_str(&format!(
            "\nChanges applied to your working tree: {}",
            crate::worktree::apply::named(&o.applied)
        ));
    }
    if let Some(kept) = &o.kept {
        text.push_str(&format!("\n{kept}"));
    }
    if !o.denied.is_empty() {
        text.push_str(&format!(
            "\nDenied, since a task on another machine cannot ask: {}",
            o.denied.join("; ")
        ));
    }
    text
}

// ---- Direction (D8): a start placed by project, with no bundle ----

/// Where a start from a sentence goes (the Direction spec, D8, U03): it
/// carries no bundle, since a chat start has no sender clone, so a machine
/// is picked by the project's `origin` alone, among the person's own
/// machines in `candidates` (this one `here`). In order:
///
/// 1. this machine, with a clone of it and room;
/// 2. the other machine with a clone and the most room (`headroom`);
/// 3. a machine with room that clones on demand (onboarding A08), this one
///    first: it says it is cloning;
/// 4. full everywhere: queued on a machine with a clone, this one first.
///
/// With `may_leave` false only this machine is weighed. No machine with or
/// able to get a clone: `NoClone`. A teammate's machine is never one.
pub fn by_project(
    candidates: &[Candidate],
    origin: &str,
    may_leave: bool,
) -> super::start::Placement {
    use super::start::Placement;
    let reachable = |c: &&Candidate| {
        c.teammate.is_none()
            && c.online
            && (c.here
                || (!c.announcement.asleep
                    && c.announcement.capacity.is_some()
                    && c.announcement.not_accepting().is_none()))
    };
    let ours: Vec<&Candidate> = candidates
        .iter()
        .filter(reachable)
        .filter(|c| c.here || may_leave)
        .collect();
    let room = |c: &Candidate| {
        c.announcement
            .capacity
            .as_ref()
            .is_some_and(|cap| room_in(cap, c.placed_recently))
    };
    let warm = |c: &Candidate| c.announcement.has_clone(origin);
    let to = |c: &Candidate, here: Placement| {
        if c.here {
            here
        } else {
            Placement::There(c.announcement.name.clone())
        }
    };
    // This machine first, then the most room.
    let best = |fits: &dyn Fn(&Candidate) -> bool| {
        ours.iter().copied().filter(|c| fits(c)).max_by(|a, b| {
            a.here
                .cmp(&b.here)
                .then_with(|| headroom(a).total_cmp(&headroom(b)))
        })
    };
    if let Some(c) = ours.iter().find(|c| c.here && warm(c) && room(c)) {
        return to(c, Placement::Here);
    }
    if let Some(c) = ours
        .iter()
        .copied()
        .filter(|c| warm(c) && room(c))
        .max_by(|a, b| headroom(a).total_cmp(&headroom(b)))
    {
        return to(c, Placement::Here);
    }
    if let Some(c) = best(&|c| c.announcement.clones_on_demand && room(c)) {
        return to(c, Placement::Cloning);
    }
    if let Some(c) = best(&|c| warm(c)) {
        return to(c, Placement::Queued);
    }
    Placement::NoClone
}

/// Whether a machine announcing `cap` has room for one more session, with
/// `placed` more placed on it since it announced: it is not busy, and a
/// free agent slot is left. A machine announcing no slots has none, as the
/// task Placer reads it. The one reading of room for a start (D8): the
/// Placer's (`by_project`) and the machine's own
/// (`start_engine::DaemonEngine::has_room`), whoever's sessions take the
/// slots.
pub fn room_in(cap: &Capacity, placed: u32) -> bool {
    let slots = &cap.agent_slots;
    busy(cap).is_none() && slots.total > 0 && slots.in_use.saturating_add(placed) < slots.total
}

/// The account a start from a sentence runs on, on this machine (D8): its
/// own ready account for the harness (`kind`, `launch::Harness::kind`) with
/// the most usage left, one at its limit skipped, one whose usage is not
/// known last. Never the sending machine's: the live finding of 2026-12-15
/// was a placed start refused for want of the sender's default account,
/// then run on one already at its 5-hour limit.
pub fn own_account<'a>(instances: &'a [AnnouncedInstance], kind: &str, now: i64) -> Account<'a> {
    let ready: Vec<&AnnouncedInstance> = instances
        .iter()
        .filter(|i| i.ready && i.kind == kind && !i.models.is_empty())
        .collect();
    if ready.is_empty() {
        return Account::Missing(format!("no {kind} account is signed in here"));
    }
    let model = |i: &AnnouncedInstance| i.models[0].clone();
    let open = ready
        .iter()
        .filter(|i| limited(i, &model(i), now).is_none() && !i.limited(now))
        .min_by(|a, b| {
            used(a, &model(a), now)
                .unwrap_or(f64::INFINITY)
                .total_cmp(&used(b, &model(b), now).unwrap_or(f64::INFINITY))
        });
    match open {
        Some(i) => Account::Ready(i),
        None => Account::Limited(
            ready
                .iter()
                .filter_map(|i| limited(i, &model(i), now).flatten())
                .min(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::presence::{AnnouncedInstance, AnnouncedRepository, Slots};
    use gruntas_client::protocol::ModelRef;
    use gruntas_client::protocol::{LimitState, LimitStatus};

    const ORIGIN: &str = "github.com/acme/app";

    /// A machine named `name` on linux, online, accepting, with a clone of
    /// `ORIGIN`, a ready `anthropic` instance and `capacity`: 8 cores, load
    /// 1, 16 GiB free, 0 of 4 build slots and 0 of 8 agent slots in use.
    fn machine(name: &str, here: bool) -> Candidate {
        let capacity = Capacity {
            cores: 8,
            load_1m: 1.0,
            free_memory: 16 << 30,
            memory_pressure: None,
            build_slots: Slots {
                in_use: 0,
                total: 4,
            },
            agent_slots: Slots {
                in_use: 0,
                total: 8,
            },
        };
        let instance = AnnouncedInstance {
            name: "anthropic".into(),
            kind: "anthropic".into(),
            ready: true,
            state: "ready".into(),
            fix: None,
            models: vec!["claude-opus-5-5".into()],
            limit: None,
            login: None,
            windows: Vec::new(),
        };
        let announcement = Announcement {
            device: format!("{name}-id"),
            name: name.into(),
            os: "linux".into(),
            version: "dev".into(),
            online_since_ms: 0,
            instances: vec![instance],
            directories: vec![format!("/home/ann/{name}/app")],
            sessions: Vec::new(),
            capacity: Some(capacity),
            repositories: vec![AnnouncedRepository {
                directory: format!("/home/ann/{name}/app"),
                origin: ORIGIN.into(),
            }],
            accepting: true,
            not_accepting_reason: None,
            steer: None,
            form: None,
            capabilities: Vec::new(),
            assistant_record: 0,
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        };
        Candidate {
            announcement,
            online: true,
            here,
            placed_recently: 0,
            teammate: None,
            chain_name: None,
        }
    }

    /// Direction D8: a start placed by project, with no bundle. Here when
    /// this machine has the clone and room; else the other machine with a
    /// clone and the most room; else one that clones on demand, saying so;
    /// full everywhere, queued; no clone anywhere, refused.
    #[test]
    fn direction_d8_a_start_is_placed_by_project_with_no_bundle() {
        use super::super::start::Placement;
        let full = |mut c: Candidate| {
            cap(&mut c).agent_slots.in_use = 8;
            c
        };
        let bare = |mut c: Candidate| {
            c.announcement.repositories.clear();
            c
        };
        let (here, attic, studio) = (
            machine("here", true),
            machine("attic", false),
            machine("studio", false),
        );
        assert_eq!(
            by_project(&[here.clone(), attic.clone()], ORIGIN, true),
            Placement::Here
        );
        // Full here: the other machine with a clone and the most room.
        let mut roomy = studio.clone();
        cap(&mut roomy).load_1m = 0.0;
        assert_eq!(
            by_project(
                &[full(here.clone()), attic.clone(), roomy.clone()],
                ORIGIN,
                true
            ),
            Placement::There("studio".into())
        );
        // A local request that may not leave stays here, queued.
        assert_eq!(
            by_project(&[full(here.clone()), attic.clone()], ORIGIN, false),
            Placement::Queued
        );
        // No clone anywhere but a machine that clones on demand: cloning.
        let mut cloner = bare(attic.clone());
        cloner.announcement.clones_on_demand = true;
        assert_eq!(
            by_project(&[bare(here.clone()), cloner.clone()], ORIGIN, true),
            Placement::There("attic".into())
        );
        let mut cloning_here = bare(here.clone());
        cloning_here.announcement.clones_on_demand = true;
        assert_eq!(
            by_project(&[cloning_here, cloner], ORIGIN, true),
            Placement::Cloning
        );
        // Every machine with a clone full: queued, here first.
        assert_eq!(
            by_project(&[full(here.clone()), full(attic.clone())], ORIGIN, true),
            Placement::Queued
        );
        assert_eq!(
            by_project(&[bare(here.clone()), full(attic.clone())], ORIGIN, true),
            Placement::There("attic".into())
        );
        // Nobody has or can get it; an asleep or offline machine is none.
        let mut asleep = attic.clone();
        asleep.announcement.asleep = true;
        let mut offline = studio.clone();
        offline.online = false;
        assert_eq!(
            by_project(&[bare(here.clone()), asleep, offline], ORIGIN, true),
            Placement::NoClone
        );
        assert_eq!(
            by_project(std::slice::from_ref(&here), "github.com/acme/other", true),
            Placement::NoClone
        );
        // A machine announcing no slots has no room: never placed on, nor
        // one announcing no capacity at all.
        let none = |mut c: Candidate| {
            cap(&mut c).agent_slots = Slots {
                in_use: 0,
                total: 0,
            };
            c
        };
        assert_eq!(
            by_project(&[none(here.clone()), attic.clone()], ORIGIN, true),
            Placement::There("attic".into())
        );
        assert_eq!(
            by_project(&[none(here.clone()), none(attic.clone())], ORIGIN, true),
            Placement::Queued
        );
        let mut unknown = attic.clone();
        unknown.announcement.capacity = None;
        assert_eq!(
            by_project(&[none(here.clone()), unknown], ORIGIN, true),
            Placement::Queued
        );
        assert!(!room_in(cap(&mut none(here.clone())), 0));
        assert!(room_in(cap(&mut here.clone()), 0));
    }

    fn cap(c: &mut Candidate) -> &mut Capacity {
        c.announcement.capacity.as_mut().unwrap()
    }

    fn anthropic() -> ModelRef {
        ModelRef {
            instance: "anthropic".into(),
            model: "claude-opus-5-5".into(),
        }
    }

    fn ask<'a>(model: &'a ModelRef, host: Option<&'a HostPin>) -> Ask<'a> {
        Ask {
            origin: ORIGIN,
            clone_url: "https://github.com/acme/app.git",
            model,
            exact: false,
            host,
            needs: &[],
            task_memory: None,
        }
    }

    /// R-ALLOC-10: a host is a machine's name, any, or an OS filter.
    #[test]
    fn r_alloc_10_a_host_pin_reads_as_a_name_any_or_an_os() {
        assert_eq!(
            HostPin::parse("desktop"),
            Ok(HostPin::Machine("desktop".into()))
        );
        assert_eq!(HostPin::parse("any"), Ok(HostPin::Any));
        for os in OSES {
            assert_eq!(
                HostPin::parse(&format!("any:{os}")),
                Ok(HostPin::Os(os.into()))
            );
        }
        assert!(
            HostPin::parse("any:beos")
                .unwrap_err()
                .contains("any:macos")
        );
        assert!(HostPin::parse(" ").is_err());
    }

    /// R-ALLOC-9, D15: the failures say what the spec's screens say.
    #[test]
    fn r_alloc_9_failures_read_as_the_screens_say() {
        assert_eq!(
            Failure::Offline {
                machine: "desktop".into()
            }
            .to_string(),
            "desktop went offline mid-task; its work is in a worktree there."
        );
        assert!(
            Failure::MachineLimit
                .to_string()
                .contains("gruntas billing")
        );
        assert!(Failure::TooBig.to_string().contains("64 MiB"));
        assert!(Failure::Unknown("t1".into()).to_string().contains("t1"));
    }

    /// Slice 07 (D5): each of the four ways a machine is busy, said in
    /// words, and none when it has room.
    #[test]
    fn alloc_07_a_machine_is_busy_in_each_of_the_four_ways() {
        let mut m = machine("m", true);
        assert_eq!(busy(cap(&mut m)), None, "room");
        cap(&mut m).build_slots.in_use = 4;
        assert!(
            busy(cap(&mut m))
                .unwrap()
                .contains("4 of 4 build slots in use")
        );
        let mut m = machine("m", true);
        cap(&mut m).agent_slots.in_use = 8;
        assert!(
            busy(cap(&mut m))
                .unwrap()
                .contains("8 of 8 agent slots in use")
        );
        let mut m = machine("m", true);
        cap(&mut m).load_1m = 8.0;
        assert!(busy(cap(&mut m)).is_some(), "load at the core count");
        let mut m = machine("m", true);
        cap(&mut m).free_memory = MIN_FREE_MEMORY - 1;
        assert!(busy(cap(&mut m)).is_some(), "under 2 GiB free");
    }

    /// FL02: a machine whose memory is under pressure is busy, the reason
    /// in the placement line; a remote under pressure ranks after one that
    /// is not, and is never clearly roomier than here.
    #[test]
    fn fl02_a_machine_under_memory_pressure_is_busy_for_placement() {
        let none = anthropic();
        let mut m = machine("m", true);
        cap(&mut m).memory_pressure = Some(9.9);
        assert_eq!(busy(cap(&mut m)), None, "under 10%: room");
        cap(&mut m).memory_pressure = Some(23.4);
        assert_eq!(
            busy(cap(&mut m)).as_deref(),
            Some("memory under pressure, 23% stalled")
        );
        let got = choose(&[m, machine("b", false)], &ask(&none, None)).unwrap();
        assert_eq!(got.picks, [Pick::There(1), Pick::Here]);
        assert_eq!(
            got.why,
            "this machine is busy (memory under pressure, 23% stalled)"
        );

        let mut here = machine("here", true);
        cap(&mut here).build_slots.in_use = 2;
        let mut pressed = machine("b", false);
        cap(&mut pressed).memory_pressure = Some(50.0);
        assert_eq!(
            choose(&[here.clone(), pressed.clone()], &ask(&none, None))
                .unwrap()
                .picks,
            [Pick::Here],
            "an idle remote under pressure is not roomier"
        );
        let mut fuller = machine("c", false);
        cap(&mut fuller).build_slots.in_use = 3;
        cap(&mut here).build_slots.in_use = 4;
        assert_eq!(
            choose(&[here, pressed, fuller], &ask(&none, None))
                .unwrap()
                .picks[0],
            Pick::There(2),
            "the one not under pressure first"
        );
    }

    /// Slice 07 (D6, D7, D9, D14): each reason a machine is ruled out, the
    /// missing clone with its fix.
    #[test]
    fn alloc_07_a_machine_is_ruled_out_for_each_reason() {
        let none = anthropic();
        assert_eq!(ruled_out(&machine("m", false), &ask(&none, None)), None);
        let mut m = machine("m", false);
        m.online = false;
        assert!(ruled_out(&m, &ask(&none, None)).is_some(), "offline");
        let mut m = machine("m", false);
        m.announcement.accepting = false;
        assert!(
            ruled_out(&m, &ask(&none, None))
                .unwrap()
                .contains("accept on"),
            "not accepting"
        );
        m.announcement.not_accepting_reason = Some(NotAccepting::OnBattery);
        let battery = ruled_out(&m, &ask(&none, None)).unwrap();
        assert!(
            battery == "m is on battery. It takes work again on mains power",
            "R-SRV-9: {battery}"
        );
        m.announcement.not_accepting_reason = Some(NotAccepting::Other);
        let other = ruled_out(&m, &ask(&none, None)).unwrap();
        assert!(
            other == "m does not take work from your other machines now",
            "a newer host's reason names no fix: {other}"
        );
        let mut m = machine("m", false);
        m.announcement.repositories.clear();
        assert!(
            ruled_out(&m, &ask(&none, None))
                .unwrap()
                .contains("git clone https://github.com/acme/app.git"),
            "no clone, and the fix"
        );
        let token = Ask {
            clone_url: "https://ann:ghp_secret@github.com/acme/app.git",
            ..ask(&none, None)
        };
        let fix = ruled_out(&m, &token).unwrap();
        assert!(
            fix.contains("git clone https://github.com/acme/app.git")
                && !fix.contains("ghp_secret")
                && !fix.contains("ann@"),
            "never a credential: {fix}"
        );
        let codex = ModelRef {
            instance: "codex".into(),
            model: "gpt-5.5".into(),
        };
        assert!(
            ruled_out(&machine("m", false), &ask(&codex, None)).is_some(),
            "no ready instance for the model"
        );
        let mut m = machine("m", false);
        cap(&mut m).agent_slots.in_use = 7;
        m.placed_recently = 1;
        assert!(
            ruled_out(&m, &ask(&none, None)).is_some(),
            "its last free agent slot is one this supervisor just placed on"
        );
        let mut m = machine("m", false);
        m.announcement.capacity = None;
        assert!(
            ruled_out(&m, &ask(&none, None)).is_some(),
            "a host older than allocation"
        );
        let mut here = machine("here", true);
        here.announcement.accepting = false;
        here.announcement.repositories.clear();
        assert_eq!(
            ruled_out(&here, &ask(&none, None)),
            None,
            "neither accepting nor a clone applies to this machine"
        );
        assert!(
            ruled_out(&here, &ask(&codex, None)).is_some(),
            "the model does"
        );
    }

    /// Slice 07 (D4, D5, D6): here unless here is busy; then free agent
    /// slots, free build slots, load per core, free memory, and a machine
    /// near its usage limit last; the pick and one fallback.
    #[test]
    fn alloc_07_work_stays_here_unless_busy_then_goes_to_the_most_room() {
        let none = anthropic();
        let (here, b, c) = (
            machine("here", true),
            machine("b", false),
            machine("c", false),
        );
        let roomy = choose(&[here.clone(), b.clone(), c.clone()], &ask(&none, None)).unwrap();
        assert_eq!(
            (roomy.picks[0], roomy.why.as_str()),
            (Pick::Here, "this machine has room")
        );

        let mut busy_here = here.clone();
        cap(&mut busy_here).build_slots.in_use = 4;
        let mut fewer_agents = b.clone();
        cap(&mut fewer_agents).agent_slots.in_use = 3;
        let got = choose(
            &[busy_here.clone(), fewer_agents.clone(), c.clone()],
            &ask(&none, None),
        )
        .unwrap();
        assert_eq!(
            got.picks,
            [Pick::There(2), Pick::There(1), Pick::Here],
            "most free agent slots first, one more machine, then here"
        );
        assert!(got.why.contains("4 of 4 build slots in use"), "{}", got.why);

        let mut fewer_builds = b.clone();
        cap(&mut fewer_builds).build_slots.in_use = 1;
        assert_eq!(
            choose(
                &[busy_here.clone(), fewer_builds, c.clone()],
                &ask(&none, None)
            )
            .unwrap()
            .picks[0],
            Pick::There(2),
            "then free build slots"
        );
        let mut loaded = b.clone();
        cap(&mut loaded).load_1m = 4.0;
        assert_eq!(
            choose(&[busy_here.clone(), loaded, c.clone()], &ask(&none, None))
                .unwrap()
                .picks[0],
            Pick::There(2),
            "then load per core"
        );
        let mut short = b.clone();
        cap(&mut short).free_memory = 4 << 30;
        assert_eq!(
            choose(&[busy_here.clone(), short, c.clone()], &ask(&none, None))
                .unwrap()
                .picks[0],
            Pick::There(2),
            "then free memory"
        );
        let mut limited = machine("b", false);
        limited.announcement.instances[0].limit = Some(LimitStatus {
            status: LimitState::Warning,
            window: None,
            used_percent: Some(90.0),
            resets_at_ms: None,
        });
        cap(&mut limited).agent_slots.in_use = 0;
        let mut fuller = c.clone();
        cap(&mut fuller).agent_slots.in_use = 4;
        assert_eq!(
            choose(&[busy_here.clone(), limited, fuller], &ask(&none, None))
                .unwrap()
                .picks[0],
            Pick::There(2),
            "an account near its limit makes a machine less preferred"
        );

        assert_eq!(
            choose(&[busy_here.clone(), b.clone()], &ask(&none, None))
                .unwrap()
                .picks,
            [Pick::There(1), Pick::Here],
            "the only other machine refusing: here"
        );
        assert_eq!(
            choose(&[busy_here], &ask(&none, None)).unwrap().picks,
            [Pick::Here],
            "busy, but no other machine can take it: here"
        );
    }

    /// The server's D5 (R-SRV-10): with no pin a remote goes first only
    /// with `ROOMIER_BY` more headroom than here, or when here is busy; the
    /// ranking among remotes, the near-limit penalty and pins are as before.
    #[test]
    fn r_srv_10_a_clearly_roomier_machine_takes_the_task() {
        let none = anthropic();
        let mut here = machine("here", true);
        cap(&mut here).build_slots.in_use = 2;
        assert_eq!(headroom(&here), 0.5, "half its build slots in use");
        let mut placed = machine("p", false);
        cap(&mut placed).agent_slots.in_use = 5;
        placed.placed_recently = 1;
        assert_eq!(
            headroom(&placed),
            0.25,
            "this supervisor's recent placements count"
        );

        let mut close = machine("b", false);
        cap(&mut close).load_1m = 2.08;
        assert!((headroom(&close) - 0.74).abs() < 1e-9);
        assert_eq!(
            choose(&[here.clone(), close], &ask(&none, None)).unwrap(),
            Choice {
                picks: vec![Pick::Here],
                why: "this machine has room".into()
            },
            "+0.24: here"
        );

        let mut roomier = machine("b", false);
        cap(&mut roomier).build_slots.in_use = 1;
        assert_eq!(headroom(&roomier), 0.75);
        let got = choose(&[here.clone(), roomier.clone()], &ask(&none, None)).unwrap();
        assert_eq!(
            got.picks,
            [Pick::There(1), Pick::Here],
            "+0.25: the other machine, here the fallback"
        );
        assert_eq!(got.why, "it has more room (headroom 0.75, here 0.50)");

        let mut short = machine("here", true);
        cap(&mut short).free_memory = MIN_FREE_MEMORY - 1;
        let got = choose(&[short, machine("b", false)], &ask(&none, None)).unwrap();
        assert_eq!(
            got.picks,
            [Pick::There(1), Pick::Here],
            "busy here: the other machine, though no roomier"
        );
        assert!(got.why.starts_with("this machine is busy ("), "{}", got.why);

        let mut limited = machine("c", false);
        limited.announcement.instances[0].limit = Some(LimitStatus {
            status: LimitState::Warning,
            window: None,
            used_percent: Some(90.0),
            resets_at_ms: None,
        });
        let got = choose(&[here.clone(), limited, roomier.clone()], &ask(&none, None)).unwrap();
        assert_eq!(
            got.picks,
            [Pick::There(2), Pick::There(1), Pick::Here],
            "a machine near its limit ranks after one that is not, though roomier"
        );
        assert_eq!(got.why, "it has more room (headroom 0.75, here 0.50)");

        let mut near = roomier.clone();
        near.announcement.instances[0].limit = Some(LimitStatus {
            status: LimitState::Warning,
            window: None,
            used_percent: Some(90.0),
            resets_at_ms: None,
        });
        assert_eq!(
            choose(&[here.clone(), near], &ask(&none, None)).unwrap(),
            Choice {
                picks: vec![Pick::Here],
                why: "this machine has room".into()
            },
            "roomier, but near its limit: here, which never is"
        );

        let mut first = machine("b", false);
        cap(&mut first).load_1m = 5.0;
        let mut second = machine("c", false);
        cap(&mut second).agent_slots.in_use = 1;
        assert!(
            headroom(&first) - headroom(&here) < ROOMIER_BY
                && headroom(&second) - headroom(&here) >= ROOMIER_BY
        );
        let got = choose(&[here.clone(), first, second], &ask(&none, None)).unwrap();
        assert_eq!(
            got.picks,
            [Pick::Here],
            "the first ranked by free agent slots is not clearly roomier, the second is: here"
        );

        let mut loaded = machine("here", true);
        cap(&mut loaded).load_1m = 6.0;
        let mut b = machine("b", false);
        cap(&mut b).agent_slots.in_use = 1;
        assert!(headroom(&b) - headroom(&loaded) >= ROOMIER_BY);
        assert_eq!(
            choose(&[loaded.clone(), b.clone()], &ask(&none, None))
                .unwrap()
                .picks[0],
            Pick::There(1),
            "no pin: the roomier one"
        );
        let named = HostPin::Machine("here".into());
        assert_eq!(
            choose(&[loaded.clone(), b.clone()], &ask(&none, Some(&named))).unwrap(),
            Choice {
                picks: vec![Pick::Here],
                why: "you asked for this machine".into()
            },
            "a pin by name as before"
        );
        for pin in [HostPin::Any, HostPin::Os("linux".into())] {
            assert_eq!(
                choose(&[loaded.clone(), b.clone()], &ask(&none, Some(&pin)))
                    .unwrap()
                    .picks,
                [Pick::Here],
                "{pin:?} ranks by free agent slots first, as before"
            );
        }
    }

    /// Slice 07 (D11): a `started` counts by `notAfterMs` and the grace;
    /// one later has its child stopped.
    #[test]
    fn alloc_07_a_started_after_the_grace_is_late() {
        let grace = ANSWER_GRACE.as_millis() as i64;
        assert!(in_time(30_000, 29_000));
        assert!(in_time(30_000, 30_000 + grace));
        assert!(!in_time(30_000, 30_001 + grace));
    }

    /// Slice 07 (R-ALLOC-8): a result is taken only from the started
    /// child's own log, after its turn completed, in shape.
    #[test]
    fn alloc_07_a_result_is_taken_only_from_the_child_after_its_turn() {
        use gruntas_client::protocol::{LogBody, TurnStatus};
        const CHILD: &str = "0190f3c2-0000-7000-8000-00000000000c";
        let ev = |session: &str, body: LogBody| LogEvent {
            id: "0190f3c2-0000-7000-8000-0000000000e0".into(),
            parent_id: None,
            session_id: session.into(),
            time_ms: 0,
            body,
        };
        let done = || {
            ev(
                CHILD,
                LogBody::TurnCompleted {
                    turn_id: "t".into(),
                    status: TurnStatus::Completed,
                    usage: Usage::default(),
                    duration_ms: 1,
                    reported_cost_usd: None,
                    reported_tokens: None,
                    error: None,
                    peak_memory_bytes: None,
                },
            )
        };
        let result = |session: &str, transport: Option<&str>, key: Option<String>| {
            ev(
                session,
                LogBody::TaskResult {
                    turn_id: "t".into(),
                    transport: transport.map(String::from),
                    key,
                    against: "abc".into(),
                    denied: vec!["bash: rm".into()],
                    error: None,
                },
            )
        };
        let key = || Some("ab".repeat(32));
        assert_eq!(result_of(&[], CHILD), Ok(None), "its turn still runs");
        assert_eq!(
            result_of(&[done()], CHILD),
            Ok(None),
            "its turn completed, its result not stored yet"
        );
        let got = result_of(&[done(), result(CHILD, Some("art_1"), key())], CHILD)
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                got.transport.as_deref(),
                got.against.as_str(),
                got.denied.len()
            ),
            (Some("art_1"), "abc", 1)
        );
        assert_eq!(
            result_of(&[done(), result(CHILD, None, None)], CHILD)
                .unwrap()
                .unwrap()
                .transport,
            None,
            "an unchanged child"
        );
        assert!(
            result_of(
                &[
                    done(),
                    result("0190f3c2-0000-7000-8000-0000000000ff", Some("art_1"), key())
                ],
                CHILD
            )
            .is_err(),
            "another session's"
        );
        assert!(
            result_of(&[result(CHILD, Some("art_1"), key()), done()], CHILD).is_err(),
            "before its turn completed"
        );
        assert!(
            result_of(&[done(), result(CHILD, Some("../x"), key())], CHILD).is_err(),
            "a transport out of shape"
        );
        assert!(
            result_of(
                &[done(), result(CHILD, Some("art_1"), Some("zz".repeat(32)))],
                CHILD
            )
            .is_err(),
            "a key out of shape"
        );
        let other_turn = ev(
            CHILD,
            LogBody::TaskResult {
                turn_id: "u".into(),
                transport: Some("art_1".into()),
                key: key(),
                against: "abc".into(),
                denied: Vec::new(),
                error: None,
            },
        );
        assert!(
            result_of(&[done(), other_turn], CHILD).is_err(),
            "for another turn"
        );
        let first = result_of(
            &[
                done(),
                result(CHILD, Some("art_1"), key()),
                result(CHILD, Some("art_2"), key()),
            ],
            CHILD,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            first.transport.as_deref(),
            Some("art_1"),
            "the first matching one"
        );
        assert!(
            result_of(&[done(), result(CHILD, Some("art_1"), None)], CHILD).is_err(),
            "a transport with no key"
        );
        let other_turn = ev(
            CHILD,
            LogBody::TaskResult {
                turn_id: "other".into(),
                transport: None,
                key: None,
                against: "abc".into(),
                denied: Vec::new(),
                error: None,
            },
        );
        assert!(
            result_of(&[done(), other_turn], CHILD).is_err(),
            "a result of another turn"
        );
        let failed = ev(
            CHILD,
            LogBody::TaskResult {
                turn_id: "t".into(),
                transport: None,
                key: None,
                against: "abc".into(),
                denied: Vec::new(),
                error: Some(
                    "the result could not be stored (too_large): the transport is over the limit"
                        .into(),
                ),
            },
        );
        assert_eq!(
            result_of(&[done(), failed], CHILD),
            Err(
                "the result could not be stored (too_large): the transport is over the limit"
                    .into()
            ),
            "a result the child could not store fails with why"
        );
    }

    /// Slice 07 (D9): this supervisor's recent placements fill a machine's
    /// agent slots, added without overflowing.
    #[test]
    fn alloc_07_recent_placements_add_without_overflow() {
        let none = anthropic();
        let mut m = machine("m", false);
        cap(&mut m).agent_slots.in_use = 1;
        m.placed_recently = u32::MAX;
        assert!(
            ruled_out(&m, &ask(&none, None)).is_some(),
            "full, not wrapped round to free"
        );
    }

    /// FL03: a recent placement takes `TASK_MEMORY` of its machine's free
    /// memory, saturating, in the busy check and the ranking, and the
    /// placement line gives what is left.
    #[test]
    fn fl03_a_recent_placement_books_its_memory() {
        let none = anthropic();
        let mut m = machine("m", true);
        cap(&mut m).free_memory = 3 << 30;
        let a = ask(&none, None);
        assert_eq!(busy_for(&m, &a), None, "3 GiB free: room");
        m.placed_recently = 1;
        assert_eq!(weighed(&m, &a).unwrap().free_memory, 1 << 30);
        assert_eq!(
            busy_for(&m, &a).as_deref(),
            Some("1.0 GiB of memory free"),
            "1 GiB left: busy"
        );
        m.placed_recently = u32::MAX;
        assert_eq!(weighed(&m, &a).unwrap().free_memory, 0, "saturating");

        // Two calls in a row on two equal machines: the second goes to the
        // other, its agent slots plentiful, because the first's memory was
        // booked.
        let mut here = machine("here", true);
        cap(&mut here).free_memory = 3 << 30;
        let mut b = machine("b", false);
        cap(&mut b).free_memory = 3 << 30;
        let first = choose(&[here.clone(), b.clone()], &ask(&none, None)).unwrap();
        assert_eq!(first.picks, [Pick::Here]);
        here.placed_recently = 1;
        let second = choose(&[here, b], &ask(&none, None)).unwrap();
        assert_eq!(second.picks, [Pick::There(1), Pick::Here]);
        assert_eq!(second.why, "this machine is busy (1.0 GiB of memory free)");

        // Ranking the others: with free agent slots alike, the booked
        // memory decides.
        let mut busy_here = machine("here", true);
        cap(&mut busy_here).build_slots.in_use = 4;
        let mut x = machine("x", false);
        cap(&mut x).agent_slots.total = 9;
        let y = machine("y", false);
        assert_eq!(
            choose(
                &[busy_here.clone(), x.clone(), y.clone()],
                &ask(&none, None)
            )
            .unwrap()
            .picks[0],
            Pick::There(1),
            "x: a slot more"
        );
        x.placed_recently = 1;
        assert_eq!(
            choose(&[busy_here, x, y], &ask(&none, None)).unwrap().picks[0],
            Pick::There(2),
            "x: as many slots, 2 GiB less"
        );
    }

    /// Slice 07 (R-ALLOC-10): a pin to a machine by name, `any`, and an OS
    /// filter.
    #[test]
    fn alloc_07_host_pins_and_os_filters_narrow_the_pick() {
        let none = anthropic();
        let mut mac = machine("mac", false);
        mac.announcement.os = "macos".into();
        let mut idle_b = machine("b", false);
        cap(&mut idle_b).load_1m = 0.0;
        let all = [machine("here", true), idle_b, mac];
        let pin = HostPin::Machine("mac".into());
        assert_eq!(
            choose(&all, &ask(&none, Some(&pin))).unwrap().picks,
            [Pick::There(2)],
            "a pin by name has no fallback"
        );
        assert_eq!(
            choose(&all, &ask(&none, Some(&HostPin::Any)))
                .unwrap()
                .picks[0],
            Pick::There(1),
            "any: the most room, here no more preferred"
        );
        let macos = HostPin::Os("macos".into());
        assert_eq!(
            choose(&all, &ask(&none, Some(&macos))).unwrap().picks,
            [Pick::There(2)]
        );
        let windows = HostPin::Os("windows".into());
        assert!(
            choose(&all, &ask(&none, Some(&windows))).is_err(),
            "no windows machine"
        );
        let gone = HostPin::Machine("nowhere".into());
        assert!(choose(&all, &ask(&none, Some(&gone))).is_err());
    }

    // The Placer, over a fake fleet: the registry and the machines are
    // scripted, so what is under test is the placing and the following.

    use gruntas_client::protocol::ErrorInfo;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CHILD: &str = "0190f3c2-0000-7000-8000-0000000000c1";

    #[derive(Default)]
    struct Fake {
        here: Option<Candidate>,
        others: Vec<Candidate>,
        /// Each machine's answers to its `run`s, in turn.
        answers: Mutex<HashMap<String, VecDeque<Option<HostAnswer>>>>,
        sent: Mutex<Vec<(String, RunTask)>>,
        events: Mutex<Vec<Value>>,
        seen: Mutex<Option<i64>>,
        others_read: AtomicUsize,
        landed: Mutex<Vec<String>>,
        spent: AtomicUsize,
        opened: AtomicUsize,
        closed: AtomicUsize,
        too_big: bool,
        stopped: Mutex<Vec<String>>,
        /// How long `send_run` takes to answer.
        slow: Duration,
        /// Announcing every `.1` since `.0`: `seen` moves on each time.
        announcing: Option<(Instant, Duration)>,
        /// What placing among teammates' machines reads, when it may.
        team: Option<(Team, Vec<Candidate>)>,
        /// A child run here (`Here::Worktree`) spends this, with this peak.
        local: Option<(Usage, Option<u64>)>,
        /// What the machines announce from now on, in place of `here` and
        /// `others` (FL09): a fleet that changes while a task waits.
        now: Mutex<Option<(Candidate, Vec<Candidate>)>>,
        /// The child's machine says it is about to sleep (FL10).
        asleep: std::sync::atomic::AtomicBool,
        /// Each child's log, by its session, in place of `events` (FL11).
        logs: Mutex<HashMap<String, Vec<Value>>>,
        /// The machines that say they are about to sleep, by device (FL11).
        sleeping: Mutex<Vec<String>>,
        /// The machines asked to be woken, in order (FL24), and why waking
        /// fails, when it does.
        woken: Mutex<Vec<String>>,
        wake_error: Mutex<Option<String>>,
        /// Each command sent (FL25), by machine.
        execs: Mutex<Vec<(String, ExecTask)>>,
        /// The files a result carries (FL25).
        artifacts: Vec<super::super::handoff::Untracked>,
        /// The person's machine names, which pins resolve by and lines
        /// show machines by (A20).
        names: Option<super::super::machine_names::Named>,
    }

    impl Fake {
        /// From now on `here` and `others` read as `change` leaves them.
        fn change(&self, change: impl FnOnce(&mut Candidate, &mut Vec<Candidate>)) {
            let mut now = self.now.lock().unwrap();
            let (mut here, mut others) = now
                .clone()
                .unwrap_or_else(|| (self.here.clone().unwrap(), self.others.clone()));
            change(&mut here, &mut others);
            *now = Some((here, others));
        }
    }

    struct Shared(Arc<Fake>);

    impl Fleet for Shared {
        fn device(&self) -> String {
            "here-id".into()
        }
        fn named(&self) -> Option<super::super::machine_names::Named> {
            self.0.names.clone()
        }
        fn shown(&self) -> Option<super::super::machine_names::Named> {
            self.0.names.clone()
        }
        fn resolve_model(&self, asked: &ModelChoice) -> Result<ModelRef, String> {
            Ok(ModelRef {
                instance: asked.instance.clone().unwrap_or("anthropic".into()),
                model: asked.model.clone().unwrap_or("claude-opus-5-5".into()),
            })
        }
        fn here(&self, _: &ModelRef) -> Candidate {
            self.0
                .now
                .lock()
                .unwrap()
                .as_ref()
                .map_or_else(|| self.0.here.clone().unwrap(), |(h, _)| h.clone())
        }
        fn others(&self) -> Result<Vec<Candidate>, String> {
            self.0.others_read.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .0
                .now
                .lock()
                .unwrap()
                .as_ref()
                .map_or_else(|| self.0.others.clone(), |(_, o)| o.clone()))
        }
        fn repository(&self, _: &std::path::Path) -> Option<(String, String)> {
            Some((ORIGIN.into(), "https://github.com/acme/app.git".into()))
        }
        fn open_store(&self, given: Option<&JobStore>) -> Result<JobStore, String> {
            self.0.opened.fetch_add(1, Ordering::SeqCst);
            Ok(given.cloned().unwrap_or(JobStore {
                session: "job-session".into(),
                lease_token: "t".into(),
            }))
        }
        fn close_store(&self, _: &JobStore) {
            self.0.closed.fetch_add(1, Ordering::SeqCst);
        }
        fn pack_job(
            &self,
            _: &std::path::Path,
            session: &str,
            prompt: &str,
            _: bool,
        ) -> Result<super::super::handoff::Bundle, String> {
            if self.0.too_big {
                return Err(super::super::handoff::JOB_TOO_BIG.into());
            }
            Ok(super::super::handoff::Bundle {
                v: 1,
                session: session.into(),
                base: "abc".into(),
                subdir: String::new(),
                diff: Vec::new(),
                untracked: Vec::new(),
                transcript: None,
                commits: Vec::new(),
                prompt: prompt.into(),
                trust: None,
            })
        }
        fn put_job(
            &self,
            store: &JobStore,
            _: &super::super::handoff::Bundle,
        ) -> Result<JobRef, String> {
            Ok(JobRef {
                session: store.session.clone(),
                transport: "slug".into(),
                key: "k".repeat(64),
            })
        }
        fn spend_job(&self, _: &JobRef) {
            self.0.spent.fetch_add(1, Ordering::SeqCst);
        }
        fn run_local(&self, _spec: &TaskSpec, _model: &ModelRef) -> Result<LocalRun, String> {
            let (usage, peak_memory_bytes) = self
                .0
                .local
                .ok_or("this machine has no way to run a child of its own here")?;
            Ok(LocalRun {
                summary: "ran here".into(),
                usage,
                worktree: None,
                denied: Vec::new(),
                peak_memory_bytes,
            })
        }
        fn stop(&self, child: &str) -> Result<(), String> {
            self.0.stopped.lock().unwrap().push(child.to_string());
            Ok(())
        }
        fn team(&self, _: &std::path::Path) -> (Team, Vec<Candidate>) {
            self.0.team.clone().unwrap_or_default()
        }
        fn sends_to_teammates(&self) -> bool {
            self.0.team.is_some()
        }
        fn send_teammate_run(
            &self,
            to: &Candidate,
            task: &RunTask,
            wait: Duration,
        ) -> Result<Option<HostAnswer>, String> {
            self.send_run(&to.announcement, task, wait)
        }
        fn send_run(
            &self,
            to: &Announcement,
            task: &RunTask,
            _: Duration,
        ) -> Result<Option<HostAnswer>, String> {
            std::thread::sleep(self.0.slow);
            self.0
                .sent
                .lock()
                .unwrap()
                .push((to.name.clone(), task.clone()));
            self.0
                .answers
                .lock()
                .unwrap()
                .get_mut(&to.name)
                .and_then(|a| a.pop_front())
                .ok_or_else(|| "no answer scripted".to_string())
        }
        fn send_exec(
            &self,
            to: &Announcement,
            task: &ExecTask,
            _: Duration,
        ) -> Result<Option<HostAnswer>, String> {
            self.0
                .execs
                .lock()
                .unwrap()
                .push((to.name.clone(), task.clone()));
            self.0
                .answers
                .lock()
                .unwrap()
                .get_mut(&to.name)
                .and_then(|a| a.pop_front())
                .ok_or_else(|| "no answer scripted".to_string())
        }
        fn watch(&self, child: &str) -> Result<Vec<Value>, String> {
            if let Some(log) = self.0.logs.lock().unwrap().get(child) {
                return Ok(log.clone());
            }
            Ok(self.0.events.lock().unwrap().clone())
        }
        fn seen(&self, _: &str) -> Option<i64> {
            if let Some((since, every)) = self.0.announcing {
                let times = since.elapsed().as_nanos() / every.as_nanos();
                return Some(times as i64 * every.as_millis() as i64);
            }
            *self.0.seen.lock().unwrap()
        }
        fn asleep(&self, device: &str) -> bool {
            self.0.asleep.load(Ordering::SeqCst)
                || self.0.sleeping.lock().unwrap().iter().any(|d| d == device)
        }
        fn wake(&self, target: &Announcement, _: &[Candidate]) -> Result<String, String> {
            self.0.woken.lock().unwrap().push(target.name.clone());
            self.0
                .wake_error
                .lock()
                .unwrap()
                .clone()
                .map_or_else(|| Ok("mac-mini".to_string()), Err)
        }
        fn read_result(
            &self,
            child: &str,
            _: &str,
            _: &str,
        ) -> Result<super::super::handoff::Bundle, String> {
            Ok(super::super::handoff::Bundle {
                v: 1,
                session: child.into(),
                base: "snap".into(),
                subdir: String::new(),
                diff: Vec::new(),
                untracked: self.0.artifacts.clone(),
                transcript: None,
                commits: Vec::new(),
                prompt: String::new(),
                trust: None,
            })
        }
        fn land(
            &self,
            _: &super::super::handoff::Bundle,
            result: &super::super::handoff::Bundle,
            to: &std::path::Path,
        ) -> Result<(crate::worktree::Worktree, crate::worktree::apply::Applied), String> {
            self.0
                .landed
                .lock()
                .unwrap()
                .push(format!("{} -> {}", result.session, to.display()));
            let wt = crate::worktree::Worktree {
                path: "/wt".into(),
                hex: "ab12cd34".into(),
                base: "snap".into(),
                common: "/c".into(),
                main: "/m".into(),
                repo_id: "r".into(),
            };
            Ok((
                wt,
                crate::worktree::apply::Applied::Applied(vec!["fixed.rs".into()]),
            ))
        }
    }

    fn event(body: LogBody) -> Value {
        serde_json::to_value(LogEvent {
            id: gruntas_store::new_id(),
            parent_id: None,
            session_id: CHILD.into(),
            time_ms: 0,
            body,
        })
        .unwrap()
    }

    /// What a child's log holds when its one turn completed and its result
    /// was stored.
    fn completed_child() -> Vec<Value> {
        vec![
            event(LogBody::ItemCompleted {
                turn_id: "t".into(),
                item_id: "i".into(),
                item: Item::AssistantText {
                    text: "added fixed.rs".into(),
                },
            }),
            event(LogBody::TurnCompleted {
                turn_id: "t".into(),
                status: TurnStatus::Completed,
                usage: Usage {
                    output_tokens: 7,
                    ..Usage::default()
                },
                duration_ms: 1,
                reported_cost_usd: None,
                reported_tokens: None,
                error: None,
                peak_memory_bytes: Some(3 << 30),
            }),
            event(LogBody::TaskResult {
                turn_id: "t".into(),
                transport: Some("art_rslug".into()),
                key: Some("ab".repeat(32)),
                against: "snap".into(),
                denied: vec!["bash: rm -rf".into()],
                error: None,
            }),
        ]
    }

    /// A ready Claude Code account `name`, its five-hour window `used`% used
    /// and, when `limited`, at its limit until `resets`.
    fn claude(name: &str, used: f64, limited: bool, resets: i64) -> AnnouncedInstance {
        let status = if limited {
            LimitState::Limited
        } else {
            LimitState::Allowed
        };
        let window = gruntas_client::presence::AnnouncedWindow {
            window: "five_hour".into(),
            status,
            used_percent: Some(used),
            resets_at_ms: Some(resets),
            seen_at_ms: 0,
        };
        AnnouncedInstance {
            name: name.into(),
            kind: "claude-code".into(),
            ready: true,
            state: "ready".into(),
            fix: None,
            models: Vec::new(),
            limit: None,
            login: None,
            windows: vec![window],
        }
    }

    fn on(accounts: Vec<AnnouncedInstance>) -> Candidate {
        let mut c = machine("mac", false);
        c.announcement.instances = accounts;
        c
    }

    /// A18: this machine's default account, missing there, gives way to the
    /// ready account of its harness with the most usage left; one at its
    /// limit is skipped, the default itself included; an account of another
    /// harness never stands in; and one the call named is that or nothing.
    #[test]
    fn a18_the_account_is_one_the_machine_has_and_can_use_now() {
        let later = now_ms() + 3_600_000;
        let model = ModelRef {
            instance: "claude:primevise".into(),
            model: "claude-opus-5-5".into(),
        };
        let pin = HostPin::Machine("mac".into());
        let a = ask(&model, Some(&pin));
        let picked = |c: &Candidate, a: &Ask<'_>| match account(c, a) {
            Account::Ready(i) => i.name.clone(),
            other => format!("{other:?}"),
        };
        assert_eq!(
            picked(&on(vec![claude("claude", 76.0, false, later)]), &a),
            "claude",
            "missing there: what it has"
        );
        assert_eq!(
            picked(
                &on(vec![
                    claude("claude", 76.0, false, later),
                    claude("claude:work", 20.0, false, later)
                ]),
                &a
            ),
            "claude:work",
            "the most left"
        );
        assert_eq!(
            picked(
                &on(vec![
                    claude("claude", 5.0, false, later),
                    claude("claude:primevise", 80.0, false, later)
                ]),
                &a
            ),
            "claude:primevise",
            "the one asked for, where it can run"
        );
        let skips = on(vec![
            claude("claude:primevise", 100.0, true, later),
            claude("claude", 99.0, false, later),
        ]);
        assert_eq!(
            picked(&skips, &a),
            "claude",
            "a limited one never, while another is ready"
        );
        assert_eq!(
            model_there(&skips, &a),
            ModelRef {
                instance: "claude".into(),
                model: "claude-opus-5-5".into()
            }
        );
        assert_eq!(
            picked(&on(vec![claude("claude", 100.0, true, now_ms() - 1)]), &a),
            "claude",
            "a limit that has reset holds nothing"
        );
        let mut codex = claude("codex", 0.0, false, later);
        codex.kind = "codex-app-server".into();
        assert!(
            ruled_out(&on(vec![codex]), &a)
                .unwrap()
                .contains("has no account claude:primevise")
        );
        // A window of one family of models holds no other.
        let mut opus = claude("claude", 100.0, true, later);
        opus.windows[0].window = "seven_day_opus".into();
        let sonnet = ModelRef {
            model: "claude-sonnet-5-5".into(),
            ..model.clone()
        };
        assert_eq!(
            account(&on(vec![opus.clone()]), &a),
            Account::Limited(Some(later))
        );
        assert_eq!(
            picked(&on(vec![opus.clone()]), &ask(&sonnet, Some(&pin))),
            "claude"
        );
        assert_eq!(
            picked(
                &on(vec![opus, claude("claude:work", 10.0, false, later)]),
                &ask(&sonnet, Some(&pin))
            ),
            "claude:work",
            "what it has left for this model is not known, so last"
        );
        // Both limited: until the first of them lifts.
        let shut = on(vec![
            claude("claude", 100.0, true, later + 60_000),
            claude("claude:work", 100.0, true, later),
        ]);
        assert_eq!(account(&shut, &a), Account::Limited(Some(later)));
        assert_eq!(
            ruled_out(&shut, &a),
            Some(format!(
                "mac's accounts are limited until {}",
                crate::host::clock(later)
            ))
        );
        // Named: that account, limited or not, and no other.
        let exact = Ask { exact: true, ..a };
        assert_eq!(picked(&skips, &exact), "claude:primevise");
        assert!(
            ruled_out(&on(vec![claude("claude", 0.0, false, later)]), &exact)
                .unwrap()
                .contains("has no account claude:primevise")
        );
    }

    /// A18: what names an account, and what leaves it to the default.
    #[test]
    fn a18_only_an_instance_in_the_model_names_the_account() {
        let resolved = ModelRef {
            instance: "claude:work".into(),
            model: "opus".into(),
        };
        let of = |m: &str| ModelChoice {
            instance: None,
            model: Some(m.into()),
        };
        assert!(
            names_account(&of("claude:work/opus"), &resolved)
                && names_account(&of("claude:work"), &resolved)
        );
        assert!(names_account(
            &ModelChoice {
                instance: Some("claude:work".into()),
                model: None
            },
            &resolved
        ));
        assert!(
            !names_account(&of("opus"), &resolved)
                && !names_account(&ModelChoice::default(), &resolved)
        );
    }

    /// A18: placed for real, the `run` carries the target's own account and
    /// the task says which; with every account there limited, nothing is
    /// stored or sent, and the refusal says until when; an account the call
    /// named is sent as named.
    #[test]
    fn a18_a_pinned_task_runs_on_the_machines_account_or_is_refused_before_sending() {
        let later = now_ms() + 3_600_000;
        let pinned = |model: ModelChoice| TaskSpec {
            host: Some(HostPin::Machine("mac".into())),
            model,
            ..spec()
        };
        let bare = || ModelChoice {
            instance: None,
            model: None,
        };
        let with = |accounts: Vec<AnnouncedInstance>| {
            let mut f = Arc::try_unwrap(announcing(fleet(
                false,
                &["mac"],
                &[("mac", vec![started()])],
            )))
            .ok()
            .unwrap();
            f.others[0].announcement.instances = accounts;
            f.events = Mutex::new(completed_child());
            Arc::new(f)
        };

        let f = with(vec![claude("claude", 10.0, false, later)]);
        let p = placer(&f);
        let h = p.start(pinned(bare()), Here::Worktree);
        let Ok(Progress::Done(o)) = p.wait(&h, Duration::from_secs(10)) else {
            panic!("it ran")
        };
        assert_eq!(
            (o.account.as_str(), p.account(&h).as_deref()),
            ("claude", Some("claude"))
        );
        assert_eq!(
            f.sent.lock().unwrap()[0].1.model,
            ModelRef {
                instance: "claude".into(),
                model: "claude-opus-5-5".into()
            }
        );

        let shut = || vec![claude("claude", 100.0, true, later)];
        let f = with(shut());
        let p = placer(&f);
        let h = p.start(pinned(bare()), Here::Worktree);
        assert_eq!(
            p.wait(&h, Duration::from_secs(10)),
            Err(Failure::Limited {
                machine: "mac".into(),
                until: Some(later)
            })
        );
        assert_eq!(
            (
                f.opened.load(Ordering::SeqCst),
                f.sent.lock().unwrap().len()
            ),
            (0, 0),
            "refused before anything left"
        );

        let f = with(shut());
        let p = placer(&f);
        let h = p.start(
            pinned(ModelChoice {
                instance: Some("claude".into()),
                model: None,
            }),
            Here::Worktree,
        );
        assert!(
            matches!(p.wait(&h, Duration::from_secs(10)), Ok(Progress::Done(_))),
            "named, it is sent"
        );
        assert_eq!(f.sent.lock().unwrap()[0].1.model.instance, "claude");
    }

    fn started() -> Option<HostAnswer> {
        Some(HostAnswer::Started {
            session_id: CHILD.into(),
        })
    }

    fn refused(code: &str) -> Option<HostAnswer> {
        Some(HostAnswer::refused(code, format!("{code} said so")))
    }

    fn quick() -> Timing {
        Timing {
            recent: Duration::from_secs(30),
            answer_wait: Duration::from_secs(1),
            answer_grace: Duration::from_secs(1),
            offline_after: Duration::from_millis(150),
            poll: Duration::from_millis(5),
            max_wait: Duration::from_secs(30),
            grace: Duration::from_millis(50),
            cooldown: Duration::from_secs(30),
            wake_hold: Duration::from_secs(30),
            wake_backoff: Duration::from_secs(300),
        }
    }

    fn spec() -> TaskSpec {
        TaskSpec {
            description: "fix it".into(),
            prompt: "fix the test".into(),
            cwd: "/work/app".into(),
            host: None,
            model: ModelChoice::default(),
            budget: BudgetLimits::default(),
            permission_mode: None,
            session_mode: None,
            store: None,
            sending_session: None,
            strict: false,
            needs: Vec::new(),
            job: None,
            exec: None,
        }
    }

    /// A fleet of `here` busy (all build slots in use) and the machines
    /// `others`, each answering as scripted.
    fn fleet(
        busy_here: bool,
        others: &[&str],
        answers: &[(&str, Vec<Option<HostAnswer>>)],
    ) -> Arc<Fake> {
        let mut here = machine("here", true);
        if busy_here {
            cap(&mut here).build_slots.in_use = 4;
        }
        let others = others.iter().map(|n| machine(n, false)).collect();
        let answers = answers
            .iter()
            .map(|(n, a)| (n.to_string(), a.iter().cloned().collect()))
            .collect();
        Arc::new(Fake {
            here: Some(here),
            others,
            answers: Mutex::new(answers),
            ..Fake::default()
        })
    }

    /// `f`'s machine announcing every 40 ms from now on.
    fn announcing(f: Arc<Fake>) -> Arc<Fake> {
        let mut f = Arc::try_unwrap(f).ok().unwrap();
        f.announcing = Some((Instant::now(), Duration::from_millis(40)));
        Arc::new(f)
    }

    fn placer(f: &Arc<Fake>) -> Arc<Placer> {
        Placer::with(Box::new(Shared(f.clone())), quick())
    }

    /// R-CLU-23: placed on a teammate's machine not yet in the person's
    /// 30-day set, on a plan with a machine limit, the placer has the
    /// notice that it now counts; one already in the set, or a plan without
    /// a limit, has none.
    #[test]
    fn a_teammates_machine_new_to_the_30_day_set_says_it_now_counts() {
        for (limit, counted, notice) in [
            (
                Some((2, 1)),
                false,
                Some("rig now counts as one of your 2 machines for 30 days."),
            ),
            (Some((2, 2)), true, None),
            (None, false, None),
        ] {
            let mut f = Arc::try_unwrap(fleet(true, &[], &[("rig", vec![started()])]))
                .ok()
                .unwrap();
            let mut rig = machine("rig", false);
            rig.announcement.teammates = Some(gruntas_client::presence::Teammates {
                owner: "aa".repeat(32),
                clusters: vec![gruntas_client::presence::ClusterRef {
                    workspace: "acme".into(),
                    cluster: "default".into(),
                }],
                shareable: vec!["anthropic".into()],
                slots: Slots {
                    in_use: 0,
                    total: 2,
                },
                spend: Vec::new(),
                people_list_at: 1_000,
            });
            rig.teammate = Some(Teammate {
                owner: "Maya".into(),
                user: "user-maya".into(),
                root: [0xaa; 32],
                device_seq: 0,
                workspace: "acme".into(),
                workspace_name: "Acme".into(),
                counted,
            });
            f.team = Some((
                Team {
                    workspace: Some("acme".into()),
                    limit,
                    now: 1_000,
                    ..Team::default()
                },
                vec![rig],
            ));
            let f = Arc::new(f);
            *f.events.lock().unwrap() = completed_child();
            let p = placer(&f);
            let h = p.start(spec(), Here::Caller);
            let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
                panic!("not placed")
            };
            assert_eq!(
                (machine.as_str(), p.owner(&h).as_deref()),
                ("rig", Some("Maya"))
            );
            assert_eq!(
                p.notice(&h).as_deref(),
                notice,
                "{limit:?} counted {counted}"
            );
            assert_eq!(p.notice(&h), None, "said once");
        }
    }

    /// D13: a teammate's machine is sent no mode, whatever the task asked
    /// for or was sent from; one of the person's own is sent it.
    #[test]
    fn a17_a_teammates_machine_is_sent_no_permission_mode() {
        for (asked, session) in [
            (Some(PermissionMode::AcceptEdits), None),
            (None, Some(PermissionMode::AcceptEdits)),
            (
                Some(PermissionMode::Unhinged),
                Some(PermissionMode::BypassPermissions),
            ),
        ] {
            for teammates in [true, false] {
                let mut rig = machine("rig", false);
                let mut f = Arc::try_unwrap(fleet(true, &[], &[("rig", vec![started()])]))
                    .ok()
                    .unwrap();
                if teammates {
                    rig.announcement.teammates = Some(gruntas_client::presence::Teammates {
                        owner: "aa".repeat(32),
                        clusters: vec![gruntas_client::presence::ClusterRef {
                            workspace: "acme".into(),
                            cluster: "default".into(),
                        }],
                        shareable: vec!["anthropic".into()],
                        slots: Slots {
                            in_use: 0,
                            total: 2,
                        },
                        spend: Vec::new(),
                        people_list_at: 1_000,
                    });
                    rig.teammate = Some(Teammate {
                        owner: "Maya".into(),
                        user: "user-maya".into(),
                        root: [0xaa; 32],
                        device_seq: 0,
                        workspace: "acme".into(),
                        workspace_name: "Acme".into(),
                        counted: true,
                    });
                    f.team = Some((
                        Team {
                            workspace: Some("acme".into()),
                            now: 1_000,
                            ..Team::default()
                        },
                        vec![rig],
                    ));
                } else {
                    f.others = vec![rig];
                }
                let f = Arc::new(f);
                *f.events.lock().unwrap() = completed_child();
                let p = placer(&f);
                let h = p.start(
                    TaskSpec {
                        permission_mode: asked,
                        session_mode: session,
                        ..spec()
                    },
                    Here::Caller,
                );
                let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5))
                else {
                    panic!("not placed")
                };
                assert_eq!(machine, "rig");
                let sent: Vec<_> = f
                    .sent
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(_, t)| t.permission_mode)
                    .collect();
                assert_eq!(
                    sent,
                    [if teammates { None } else { asked.or(session) }],
                    "asked {asked:?} from {session:?}, a teammate's: {teammates}"
                );
            }
        }
    }

    /// The projects spec, D22: placed on a teammate's machine because the
    /// project's cluster narrowed to it, the placer says so, and names
    /// the owner and that cluster for the placement line.
    #[test]
    fn a_teammates_machine_the_projects_cluster_picked_is_named_with_that_cluster() {
        let mut f = Arc::try_unwrap(fleet(true, &[], &[("rig", vec![started()])]))
            .ok()
            .unwrap();
        let mut rig = machine("rig", false);
        rig.announcement.teammates = Some(gruntas_client::presence::Teammates {
            owner: "aa".repeat(32),
            clusters: vec![gruntas_client::presence::ClusterRef {
                workspace: "acme".into(),
                cluster: "design".into(),
            }],
            shareable: vec!["anthropic".into()],
            slots: Slots {
                in_use: 0,
                total: 2,
            },
            spend: Vec::new(),
            people_list_at: 1_000,
        });
        rig.teammate = Some(Teammate {
            owner: "Maya".into(),
            user: "user-maya".into(),
            root: [0xaa; 32],
            device_seq: 0,
            workspace: "acme".into(),
            workspace_name: "Acme".into(),
            counted: true,
        });
        let project = ProjectCluster::of("gruntas", "acme/design");
        f.team = Some((
            Team {
                workspace: Some("acme".into()),
                project,
                now: 1_000,
                ..Team::default()
            },
            vec![rig],
        ));
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, why, .. }) = p.placed(&h, Duration::from_secs(5))
        else {
            panic!("not placed")
        };
        assert_eq!(
            (machine.as_str(), why.as_str()),
            ("rig", "gruntas's cluster")
        );
        assert_eq!(p.whose(&h), Some(("Maya".into(), "design".into())));
    }

    /// D4: with room here, the task stays and the registry is never read.
    #[test]
    fn a_task_with_room_here_stays_here_and_reads_nothing() {
        let f = fleet(false, &["b"], &[]);
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)),
            Ok(Progress::Here {
                why: "this machine has room".into()
            })
        );
        assert_eq!(f.others_read.load(Ordering::SeqCst), 0);
        assert_eq!(
            stream_line(&Progress::Here {
                why: "this machine has room".into()
            })
            .unwrap(),
            "Running here: this machine has room."
        );
    }

    /// R-SRV-10: with a clearly roomier machine the task goes there, and
    /// the parent's stream says why; here with less room than that reads
    /// the other machines.
    #[test]
    fn a_clearly_roomier_machine_takes_the_task_and_the_stream_says_so() {
        let mut f = Arc::try_unwrap(fleet(false, &["b"], &[("b", vec![started()])]))
            .ok()
            .unwrap();
        cap(f.here.as_mut().unwrap()).agent_slots.in_use = 4;
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let running = p.placed(&h, Duration::from_secs(5)).unwrap();
        assert_eq!(
            stream_line(&running).unwrap(),
            "Running on b: it has more room (headroom 0.88, here 0.50)."
        );
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert_eq!(
            (out.machine.as_str(), out.why.as_str()),
            ("b", "it has more room (headroom 0.88, here 0.50)")
        );
        assert_eq!(f.others_read.load(Ordering::SeqCst), 1);
    }

    /// R-ALLOC-7, 8, 14: with here busy the job goes to the other machine,
    /// the child is followed to its result, which lands in the working
    /// tree, and the outcome says what was applied, denied and spent.
    #[test]
    fn a_busy_machine_hands_the_task_to_another_and_its_result_lands_here() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let delegating = "01a0ec7b-0000-7000-8000-0000000000d1";
        let h = p.start(
            TaskSpec {
                sending_session: Some(delegating.into()),
                ..spec()
            },
            Here::Caller,
        );
        let running = p.placed(&h, Duration::from_secs(5)).unwrap();
        assert_eq!(
            stream_line(&running).unwrap(),
            "Running on b: this machine is busy (4 of 4 build slots in use)."
        );
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert_eq!(
            (
                out.machine.as_str(),
                out.summary.as_str(),
                out.applied.as_slice(),
                out.kept.as_deref()
            ),
            ("b", "added fixed.rs", &["fixed.rs".to_string()][..], None)
        );
        assert_eq!(
            (out.usage.output_tokens, out.denied),
            (7, vec!["bash: rm -rf".to_string()])
        );
        assert_eq!(
            out.why, "this machine is busy (4 of 4 build slots in use)",
            "the outcome says why b"
        );
        // FL05: the account it ran on, and the peak its machine reported.
        assert_eq!(
            (out.account.as_str(), out.peak_memory_bytes),
            ("anthropic", Some(3 << 30))
        );
        assert!(
            p.took(&h).is_some(),
            "how long it took is kept once it is done"
        );
        assert_eq!(
            f.landed.lock().unwrap().as_slice(),
            [format!("{CHILD} -> /work/app")]
        );
        let sent = f.sent.lock().unwrap();
        let run = &sent[0].1;
        assert_eq!(
            (
                run.origin.as_str(),
                run.requested_by.as_str(),
                run.job.session.as_str()
            ),
            (ORIGIN, "here-id", "job-session")
        );
        assert!(run.not_after_ms > 0);
        assert_eq!(
            run.sending_session.as_deref(),
            Some(delegating),
            "the child records who delegated it (D4)"
        );
        assert_eq!(
            (
                f.spent.load(Ordering::SeqCst),
                f.closed.load(Ordering::SeqCst)
            ),
            (2, 1),
            "the job spent once a child started and the result once read, its own session let go"
        );
    }

    /// FL25: a command needs no account and no agent slot of its machine,
    /// and never goes to a teammate's.
    #[test]
    fn fl25_a_command_asks_no_account_and_no_agent_slot() {
        let mut b = machine("b", false);
        cap(&mut b).agent_slots.in_use = 8;
        b.announcement.instances.clear();
        let none = no_model();
        assert_eq!(ruled_out(&b, &ask(&none, None)), None);
        assert!(
            ruled_out(&b, &ask(&anthropic(), None)).is_some(),
            "a task still needs both"
        );
        b.announcement.repositories.clear();
        assert!(
            ruled_out(&b, &ask(&none, None))
                .unwrap()
                .contains("no clone"),
            "a command needs a clone"
        );
    }

    /// FL25: with here busy, a command goes to the other machine as an
    /// `exec` carrying its artifacts' globs; its answer comes back as the
    /// child's text and peak, and the artifacts its result carries are
    /// written into the caller's working tree, nothing landed beside them.
    #[test]
    fn fl25_a_command_runs_elsewhere_and_its_artifacts_come_back() {
        let top =
            std::env::temp_dir().join(format!("gruntas-fl25-placed-{}", gruntas_store::new_id()));
        std::fs::create_dir_all(&top).unwrap();
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&top)
                .args(["init", "-q"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let mut f = Arc::try_unwrap(fleet(true, &["b"], &[("b", vec![started()])]))
            .ok()
            .unwrap();
        cap(&mut f.others[0]).agent_slots.in_use = 8;
        f.artifacts = vec![super::super::handoff::Untracked {
            path: "target/junit.xml".into(),
            executable: false,
            bytes: b"<testsuites/>".to_vec(),
        }];
        let f = Arc::new(f);
        let mut log = completed_child();
        log[0] = event(LogBody::ItemCompleted {
            turn_id: "t".into(),
            item_id: "i".into(),
            item: Item::AssistantText {
                text: "exit code 1\ntest a ... FAILED".into(),
            },
        });
        *f.events.lock().unwrap() = log;
        let p = placer(&f);
        let spec = TaskSpec {
            prompt: "cargo test".into(),
            cwd: top.clone(),
            exec: Some(Exec {
                artifacts: vec!["target/*.xml".into()],
            }),
            ..spec()
        };
        let h = p.start(spec, Here::Worktree);
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert_eq!(
            (
                out.machine.as_str(),
                out.summary.as_str(),
                out.account.as_str()
            ),
            ("b", "exit code 1\ntest a ... FAILED", "")
        );
        assert_eq!(
            (out.applied.as_slice(), out.peak_memory_bytes),
            (&["target/junit.xml".to_string()][..], Some(3 << 30))
        );
        assert_eq!(
            std::fs::read(top.join("target/junit.xml")).unwrap(),
            b"<testsuites/>"
        );
        assert!(
            f.landed.lock().unwrap().is_empty(),
            "nothing of its worktree lands"
        );
        assert!(f.sent.lock().unwrap().is_empty(), "no run is sent");
        let execs = f.execs.lock().unwrap();
        assert_eq!(
            (
                execs[0].0.as_str(),
                execs[0].1.origin.as_str(),
                execs[0].1.artifacts.as_slice()
            ),
            ("b", ORIGIN, &["target/*.xml".to_string()][..])
        );
        assert_eq!(
            ran_line(&out, Duration::from_secs(252)),
            "done on b in 4m12s · peak 3.0G memory"
        );
        let _ = std::fs::remove_dir_all(&top);
    }

    /// D11: a refusal moves on to the next candidate once; the one after
    /// is never asked.
    #[test]
    fn a_refusal_moves_on_to_the_next_candidate_once() {
        let f = fleet(
            true,
            &["b", "c", "d"],
            &[
                ("b", vec![refused("no_slot")]),
                ("c", vec![started()]),
                ("d", vec![started()]),
            ],
        );
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, why, .. }) = p.placed(&h, Duration::from_secs(5))
        else {
            panic!("not running")
        };
        assert_eq!(machine, "c");
        assert!(why.contains("b would not take it"), "{why}");
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert!(
            out.why.contains("b would not take it"),
            "the outcome says why c: {}",
            out.why
        );
        let asked: Vec<String> = f
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        assert_eq!(asked, ["b", "c"]);
    }

    /// D11, FL09: two refusals with this machine busy, and the task waits,
    /// saying why, then runs here once it has waited its most.
    #[test]
    fn two_refusals_and_the_task_waits_then_runs_here() {
        let f = fleet(
            true,
            &["b", "c"],
            &[("b", vec![refused("not_accepting")]), ("c", vec![None])],
        );
        let p = Placer::with(
            Box::new(Shared(f.clone())),
            Timing {
                max_wait: Duration::from_millis(300),
                ..quick()
            },
        );
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert!(
            why.contains("this machine is busy (4 of 4 build slots in use)")
                && why.contains("b would not take it (not_accepting said so)")
                && why.contains("c would not take it"),
            "{why}"
        );
        let Ok(Progress::Here { why }) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not here")
        };
        assert!(
            why.starts_with("no machine had room in 0s (")
                && why.ends_with("so it runs here anyway"),
            "{why}"
        );
        assert_eq!(
            f.sent.lock().unwrap().len(),
            2,
            "neither is asked again while it waits"
        );
        assert_eq!(f.closed.load(Ordering::SeqCst), 1);
        assert_eq!(
            f.spent.load(Ordering::SeqCst),
            0,
            "the job is not spent: no child ran"
        );
    }

    /// D15: every candidate left over the machine limit points to billing.
    #[test]
    fn every_candidate_over_the_machine_limit_fails_pointing_to_billing() {
        let mut mac_a = machine("a", false);
        mac_a.announcement.os = "macos".into();
        let mut mac_b = machine("b", false);
        mac_b.announcement.os = "macos".into();
        let f = Arc::new(Fake {
            here: Some(machine("here", true)),
            others: vec![mac_a, mac_b],
            answers: Mutex::new(HashMap::from([
                ("a".to_string(), VecDeque::from([refused("machine_limit")])),
                ("b".to_string(), VecDeque::from([refused("machine_limit")])),
            ])),
            ..Fake::default()
        });
        let p = placer(&f);
        let mut s = spec();
        s.host = Some(HostPin::Os("macos".into()));
        let h = p.start(s, Here::Caller);
        let got = p.wait(&h, Duration::from_secs(5)).unwrap_err();
        assert_eq!(got, Failure::MachineLimit);
        assert!(got.to_string().contains("gruntas billing"));
    }

    /// R-ALLOC-9: a machine that stops announcing and streaming fails the
    /// task naming it.
    #[test]
    fn a_machine_that_goes_quiet_fails_the_task_naming_it() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        let p = placer(&f);
        // Pinned by name: never run again elsewhere (FL11).
        let h = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("b".into())),
                ..spec()
            },
            Here::Caller,
        );
        let got = p.wait(&h, Duration::from_secs(5)).unwrap_err();
        assert_eq!(
            got,
            Failure::Offline {
                machine: "b".into()
            }
        );
        assert!(got.to_string().contains("work is in a worktree there"));
    }

    /// R-ALLOC-9: a machine that announced as the task started and never
    /// again is offline `offline_after` past that announcement, not past
    /// the first reading of it as too old (twice as long).
    #[test]
    fn a_machine_is_offline_counted_from_its_last_announcement() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        let t = Timing {
            offline_after: Duration::from_secs(1),
            ..quick()
        };
        let began = Instant::now();
        *f.seen.lock().unwrap() = Some(1_790_000_000_000);
        let p = Placer::with(Box::new(Shared(f.clone())), t);
        let h = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("b".into())),
                ..spec()
            },
            Here::Caller,
        );
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::Offline {
                machine: "b".into()
            }
        );
        assert!(
            began.elapsed() < Duration::from_millis(1500),
            "about 1 s, not 2: {:?}",
            began.elapsed()
        );
    }

    /// R-ALLOC-9: a machine that keeps announcing is never offline, though
    /// its child's log is quiet for longer than `offline_after`.
    #[test]
    fn a_machine_still_announcing_is_online_while_its_child_is_quiet() {
        let f = announcing(fleet(true, &["b"], &[("b", vec![started()])]));
        let t = Timing {
            offline_after: Duration::from_secs(1),
            ..quick()
        };
        let p = Placer::with(Box::new(Shared(f.clone())), t);
        let h = p.start(spec(), Here::Caller);
        let later = f.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2500));
            *later.events.lock().unwrap() = completed_child();
        });
        assert!(
            matches!(p.wait(&h, Duration::from_secs(10)), Ok(Progress::Done(_))),
            "still online"
        );
    }

    /// D11: after the child started, its failure comes back as the result.
    #[test]
    fn a_child_that_fails_after_it_started_is_the_tool_result() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        *f.events.lock().unwrap() = vec![event(LogBody::TurnCompleted {
            turn_id: "t".into(),
            status: TurnStatus::Failed,
            usage: Usage::default(),
            duration_ms: 1,
            reported_cost_usd: None,
            reported_tokens: None,
            error: Some(ErrorInfo {
                code: "x".into(),
                message: "the model quit".into(),
                http_status: None,
                resets_at_ms: None,
            }),
            peak_memory_bytes: None,
        })];
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::Failed {
                machine: "b".into(),
                reason: "the model quit".into()
            }
        );
        assert_eq!(f.sent.lock().unwrap().len(), 1, "never retried");
    }

    /// D11: a child whose result could not be packed or stored fails the
    /// task with why, and nothing is read or landed.
    #[test]
    fn a_result_the_child_could_not_store_fails_the_task_with_why() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        let mut events = completed_child();
        events[2] = event(LogBody::TaskResult {
            turn_id: "t".into(),
            transport: None,
            key: None,
            against: "snap".into(),
            denied: Vec::new(),
            error: Some(super::super::handoff::RESULT_TOO_BIG.into()),
        });
        *f.events.lock().unwrap() = events;
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::Failed {
                machine: "b".into(),
                reason: super::super::handoff::RESULT_TOO_BIG.into()
            }
        );
        assert!(f.landed.lock().unwrap().is_empty());
    }

    /// D9: a placement sent counts as an agent slot in use for 30 seconds,
    /// so a second task goes to another machine when the first has one slot.
    #[test]
    fn a_placement_just_made_counts_as_a_slot_in_use() {
        let mut b = machine("b", false);
        cap(&mut b).agent_slots = Slots {
            in_use: 0,
            total: 1,
        };
        let mut c = machine("c", false);
        cap(&mut c).agent_slots = Slots {
            in_use: 0,
            total: 1,
        };
        let f = Arc::new(Fake {
            here: Some({
                let mut h = machine("here", true);
                cap(&mut h).build_slots.in_use = 4;
                h
            }),
            others: vec![b, c],
            answers: Mutex::new(HashMap::from([
                ("b".to_string(), VecDeque::from([started()])),
                ("c".to_string(), VecDeque::from([started()])),
            ])),
            ..Fake::default()
        });
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h1 = p.start(spec(), Here::Caller);
        assert!(matches!(
            p.placed(&h1, Duration::from_secs(5)),
            Ok(Progress::Running { .. })
        ));
        let h2 = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, .. }) = p.placed(&h2, Duration::from_secs(5)) else {
            panic!("not running")
        };
        assert_eq!(
            f.sent
                .lock()
                .unwrap()
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            ["b", "c"]
        );
        assert_eq!(machine, "c");
    }

    /// FL03: a placement, here too, books its machine's memory for `recent`
    /// (30 s by default) and no longer: here with 3 GiB free takes one
    /// task, is busy for the next, and takes one again once it has passed.
    #[test]
    fn fl03_a_placement_books_its_memory_until_recent_has_passed() {
        assert_eq!(Timing::default().recent, Duration::from_secs(30));
        let mut f = Arc::try_unwrap(fleet(false, &["b"], &[("b", vec![started()])]))
            .ok()
            .unwrap();
        for c in f.here.iter_mut().chain(f.others.iter_mut()) {
            cap(c).free_memory = 3 << 30;
        }
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let recent = Duration::from_secs(1);
        let p = Placer::with(Box::new(Shared(f.clone())), Timing { recent, ..quick() });
        let place = || p.placed(&p.start(spec(), Here::Caller), Duration::from_secs(5));
        assert!(matches!(place(), Ok(Progress::Here { .. })), "room");
        let Ok(Progress::Running { machine, why, .. }) = place() else {
            panic!("not sent")
        };
        assert_eq!(
            (machine.as_str(), why.as_str()),
            ("b", "this machine is busy (1.0 GiB of memory free)")
        );
        std::thread::sleep(recent);
        assert!(
            matches!(place(), Ok(Progress::Here { .. })),
            "the booking is gone"
        );
    }

    /// D11: a `started` that comes after placement moved on has its child
    /// stopped, and the next pick is tried.
    #[test]
    fn a_child_started_too_late_is_stopped_and_the_next_pick_tried() {
        let mut f = fleet(
            true,
            &["b", "c"],
            &[("b", vec![started()]), ("c", vec![started()])],
        );
        let slow = Arc::get_mut(&mut f).unwrap();
        slow.slow = Duration::from_millis(60);
        let p = Placer::with(
            Box::new(Shared(f.clone())),
            Timing {
                answer_wait: Duration::from_millis(5),
                answer_grace: Duration::from_millis(5),
                max_wait: Duration::from_millis(300),
                ..quick()
            },
        );
        *f.events.lock().unwrap() = completed_child();
        let h = p.start(spec(), Here::Caller);
        let got = p.wait(&h, Duration::from_secs(5));
        // Both answers came late: both children stopped, then, having
        // waited its most (FL09), here.
        assert!(matches!(got, Ok(Progress::Here { .. })), "{got:?}");
        assert_eq!(f.stopped.lock().unwrap().len(), 2);
        assert_eq!(f.spent.load(Ordering::SeqCst), 0);
    }

    /// A job past the bound fails with the fix; a pin to a machine that
    /// refuses has no fallback; an id never started is unknown.
    #[test]
    fn too_big_a_pin_without_fallback_and_an_unknown_task() {
        let mut big = fleet(true, &["b"], &[]);
        Arc::get_mut(&mut big).unwrap().too_big = true;
        let p = placer(&big);
        let h = p.start(spec(), Here::Caller);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::TooBig
        );

        let f = fleet(false, &["b", "c"], &[("b", vec![refused("no_clone")])]);
        let p = placer(&f);
        let mut s = spec();
        s.host = Some(HostPin::Machine("b".into()));
        let h = p.start(s, Here::Caller);
        let Err(Failure::NoMachine(why)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("placed")
        };
        assert!(why.contains("b: no_clone said so"), "{why}");
        assert_eq!(f.sent.lock().unwrap().len(), 1);

        assert_eq!(
            p.wait(
                &Handle {
                    id: "nope".into(),
                    cwd: "/".into()
                },
                Duration::ZERO
            ),
            Err(Failure::Unknown("nope".into()))
        );
    }

    /// FL21: a machine with no clone that clones on demand can take a task,
    /// after every machine with a warm clone (a trusted repository, or one
    /// gruntas cloned before), and never in place of this machine with room.
    /// One that does not clone on demand still needs `git clone`.
    #[test]
    fn fl21_a_machine_that_clones_on_demand_ranks_after_a_warm_clone() {
        let model = anthropic();
        let a = ask(&model, None);
        let mut far = machine("far", false);
        far.announcement.repositories.clear();
        assert!(
            ruled_out(&far, &a)
                .unwrap()
                .contains("run: git clone https://github.com/acme/app.git"),
            "an older machine still needs a clone"
        );
        far.announcement.clones_on_demand = true;
        assert_eq!(ruled_out(&far, &a), None, "it clones the repository itself");
        assert!(cold(&far, &a) && !cold(&machine("warm", false), &a));
        let mut busy = machine("here", true);
        cap(&mut busy).build_slots.in_use = 4;
        let mut warm = machine("warm", false);
        cap(&mut warm).agent_slots.in_use = 6;
        let c = choose(&[busy.clone(), far.clone(), warm.clone()], &a).unwrap();
        assert_eq!(
            c.picks[..2],
            [Pick::There(2), Pick::There(1)],
            "the warm clone first, though the cold machine has more room"
        );
        let mut was = far.clone();
        was.announcement.cloned = vec![ORIGIN.into()];
        assert!(!cold(&was, &a), "a clone gruntas made is warm");
        let c = choose(&[busy, was, warm], &a).unwrap();
        assert_eq!(c.picks[0], Pick::There(1));
        let mut here = machine("here", true);
        cap(&mut here).agent_slots.in_use = 6;
        assert_eq!(
            choose(&[here, far.clone()], &a).unwrap().picks,
            [Pick::Here],
            "a roomier machine that must clone does not take it from here"
        );
        // A command (FL25) runs only in a clone the person trusted there.
        let none = no_model();
        let e = ask(&none, None);
        assert!(
            ruled_out(&far, &e).unwrap().contains("run: git clone"),
            "a command is not cloned for"
        );
        far.announcement.cloned = vec![ORIGIN.into()];
        assert!(
            ruled_out(&far, &e).is_some(),
            "nor run in a clone gruntas made"
        );
    }

    /// FL21: a machine that would not run the task as it cloned it (its
    /// files differ from what was trusted, or the clone failed) refuses,
    /// and the task goes to the next pick. The `run` names the origin's URL
    /// without its credentials, for a machine with no clone to clone it.
    #[test]
    fn fl21_a_cloning_machine_that_refuses_passes_the_task_on() {
        let mut f = Arc::try_unwrap(fleet(
            true,
            &["b", "c"],
            &[("b", vec![refused("untrusted")]), ("c", vec![started()])],
        ))
        .ok()
        .unwrap();
        for o in &mut f.others {
            o.announcement.repositories.clear();
            o.announcement.clones_on_demand = true;
        }
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, why, .. }) = p.placed(&h, Duration::from_secs(5))
        else {
            panic!("not placed")
        };
        assert_eq!(machine, "c");
        assert!(
            why.contains("b would not take it (untrusted said so)"),
            "{why}"
        );
        let sent = f.sent.lock().unwrap();
        assert_eq!(
            sent.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>(),
            ["b", "c"]
        );
        assert!(
            sent.iter().all(|(_, t)| t.clone_url.as_deref()
                == Some("https://github.com/acme/app.git")
                && t.history.is_none()),
            "no direct path in the fake: no offer"
        );
    }

    /// `Here::Worktree` with nowhere to run a child says so.
    #[test]
    fn a_local_worktree_task_with_no_runner_fails_plainly() {
        let f = fleet(false, &[], &[]);
        let p = placer(&f);
        let h = p.start(spec(), Here::Worktree);
        let Err(Failure::Failed { machine, reason }) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("ran")
        };
        assert_eq!(machine, "here");
        assert!(reason.contains("no way to run"), "{reason}");
    }

    /// FL05: a child run here ends with the line of where it ran and what
    /// it spent; a machine that reports no peak leaves that part out.
    #[test]
    fn fl05_a_local_task_says_where_it_ran_and_what_it_used() {
        let mut f = Arc::try_unwrap(fleet(false, &[], &[])).ok().unwrap();
        f.local = Some((
            Usage {
                input_tokens: 150_000,
                output_tokens: 32_400,
                ..Usage::default()
            },
            None,
        ));
        let f = Arc::new(f);
        let p = placer(&f);
        let h = p.start(spec(), Here::Worktree);
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        let line = done_line(&out, p.took(&h).unwrap());
        assert!(
            line.starts_with("done on here in 0s · 182k tokens (anthropic)"),
            "{line}"
        );
        assert!(!line.contains("peak"), "{line}");
    }

    /// FL05: the line's parts, as they read.
    #[test]
    fn fl05_the_done_and_failed_lines() {
        let out = Outcome {
            summary: String::new(),
            applied: Vec::new(),
            kept: None,
            denied: Vec::new(),
            usage: Usage {
                input_tokens: 182_400,
                ..Usage::default()
            },
            machine: "mac-mini".into(),
            chain_name: None,
            why: String::new(),
            account: "claude:work".into(),
            peak_memory_bytes: Some(3_328_599_654),
            rerun: None,
        };
        assert_eq!(
            done_line(&out, Duration::from_secs(401)),
            "done on mac-mini in 6m41s · 182k tokens (claude:work) · peak 3.1G memory"
        );
        // An older target: no peak, and no account named.
        let old = Outcome {
            peak_memory_bytes: None,
            account: String::new(),
            usage: Usage {
                output_tokens: 740,
                ..Usage::default()
            },
            ..out
        };
        assert_eq!(
            done_line(&old, Duration::from_secs(46)),
            "done on mac-mini in 46s · 740 tokens"
        );
        assert_eq!(
            failed_line(
                &Failure::Failed {
                    machine: "b".into(),
                    reason: "x".into()
                },
                Duration::from_secs(130)
            ),
            "failed on b after 2m10s"
        );
        assert_eq!(
            failed_line(
                &Failure::Offline {
                    machine: "b".into()
                },
                Duration::from_secs(3700)
            ),
            "failed on b after 1h01m"
        );
        assert_eq!(
            failed_line(&Failure::MachineLimit, Duration::from_secs(3)),
            "failed after 3s"
        );
        assert_eq!(
            (count(1_234_567), bytes(640 << 20), bytes(512 << 10)),
            ("1.2M".to_string(), "640M".to_string(), "512K".to_string())
        );
    }

    /// A child whose turn ended and whose bridge never logged a result
    /// fails the task rather than waiting for ever.
    #[test]
    fn a_turn_that_ends_with_no_result_fails_the_task() {
        let f = announcing(fleet(true, &["b"], &[("b", vec![started()])]));
        *f.events.lock().unwrap() = completed_child()[..2].to_vec();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Err(Failure::Failed { machine, reason }) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("finished")
        };
        assert_eq!(machine, "b");
        assert!(reason.contains("no result"), "{reason}");
    }

    /// An interrupted caller stops the child and lands nothing.
    #[test]
    fn a_cancelled_task_stops_its_child_and_lands_nothing() {
        let f = announcing(fleet(true, &["b"], &[("b", vec![started()])]));
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert!(matches!(
            p.placed(&h, Duration::from_secs(5)),
            Ok(Progress::Running { .. })
        ));
        p.cancel(&h);
        *f.events.lock().unwrap() = completed_child();
        let got = p.wait(&h, Duration::from_secs(5));
        assert!(matches!(got, Err(Failure::Failed { .. })), "{got:?}");
        assert_eq!(f.stopped.lock().unwrap().as_slice(), [CHILD]);
        assert!(f.landed.lock().unwrap().is_empty());
    }

    /// FL09: with every machine busy the task waits, saying why, and is
    /// placed on the first that announces room, within one look.
    #[test]
    fn fl09_with_every_machine_busy_a_task_waits_and_goes_where_room_shows() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        f.change(|_, others| cap(&mut others[0]).load_1m = 9.8);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert_eq!(
            why,
            "this machine is busy (4 of 4 build slots in use), b is busy (load 9.8 on 8 cores)"
        );
        assert_eq!(
            stream_line(&Progress::Waiting { why }).unwrap(),
            "Waiting for room: this machine is busy (4 of 4 build slots in use), b is busy (load 9.8 on 8 cores)."
        );
        assert!(
            f.sent.lock().unwrap().is_empty(),
            "nothing is sent to a busy machine"
        );
        f.change(|_, others| cap(&mut others[0]).load_1m = 1.0);
        let shown = Instant::now();
        let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
            panic!("not placed")
        };
        assert_eq!(machine, "b");
        assert!(
            shown.elapsed() < Duration::from_millis(500),
            "within a look or two: {:?}",
            shown.elapsed()
        );
        assert!(matches!(
            p.wait(&h, Duration::from_secs(5)),
            Ok(Progress::Done(_))
        ));
    }

    /// FL09: here freeing up places a waiting task here.
    #[test]
    fn fl09_a_waiting_task_runs_here_once_here_has_room() {
        let f = fleet(true, &[], &[]);
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert!(matches!(
            p.placed(&h, Duration::from_millis(100)),
            Ok(Progress::Waiting { .. })
        ));
        f.change(|here, _| cap(here).build_slots.in_use = 0);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)),
            Ok(Progress::Here {
                why: "this machine has room".into()
            })
        );
    }

    /// FL09: of two waiting tasks, one that fits nowhere (a macOS machine,
    /// all of them busy) never holds up one behind it that fits.
    #[test]
    fn fl09_a_task_that_fits_nowhere_never_blocks_one_that_fits() {
        let mut f = Arc::try_unwrap(fleet(true, &["b"], &[("b", vec![started()])]))
            .ok()
            .unwrap();
        let mut mac = machine("mac", false);
        mac.announcement.os = "macos".into();
        cap(&mut mac).build_slots.in_use = 4;
        f.others.push(mac);
        cap(&mut f.others[0]).agent_slots.in_use = 8;
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let large = p.start(
            TaskSpec {
                host: Some(HostPin::Os("macos".into())),
                ..spec()
            },
            Here::Caller,
        );
        let small = p.start(spec(), Here::Caller);
        assert!(matches!(
            p.placed(&large, Duration::from_millis(100)),
            Ok(Progress::Waiting { .. })
        ));
        assert!(matches!(
            p.placed(&small, Duration::from_millis(100)),
            Ok(Progress::Waiting { .. })
        ));
        f.change(|_, others| cap(&mut others[0]).agent_slots.in_use = 0);
        let Ok(Progress::Running { machine, .. }) = p.placed(&small, Duration::from_secs(5)) else {
            panic!("the small one is not placed")
        };
        assert_eq!(machine, "b");
        let Ok(Progress::Waiting { why }) = p.placed(&large, Duration::from_millis(100)) else {
            panic!("the large one is not waiting")
        };
        assert_eq!(why, "mac is busy (4 of 4 build slots in use)");
        p.cancel(&large);
    }

    /// FL09: waiting tasks look in the order they were handed over, so the
    /// first takes the one slot that frees and the second keeps waiting.
    #[test]
    fn fl09_waiting_tasks_take_room_in_the_order_they_came() {
        let mut f = Arc::try_unwrap(fleet(true, &["b"], &[("b", vec![started()])]))
            .ok()
            .unwrap();
        cap(&mut f.others[0]).agent_slots = Slots {
            in_use: 1,
            total: 1,
        };
        let f = Arc::new(f);
        let p = placer(&f);
        let first = p.start(
            TaskSpec {
                prompt: "first".into(),
                ..spec()
            },
            Here::Caller,
        );
        assert!(matches!(
            p.placed(&first, Duration::from_millis(50)),
            Ok(Progress::Waiting { .. })
        ));
        let second = p.start(
            TaskSpec {
                prompt: "second".into(),
                ..spec()
            },
            Here::Caller,
        );
        assert!(matches!(
            p.placed(&second, Duration::from_millis(50)),
            Ok(Progress::Waiting { .. })
        ));
        f.change(|_, others| cap(&mut others[0]).agent_slots.in_use = 0);
        assert!(matches!(
            p.placed(&first, Duration::from_secs(5)),
            Ok(Progress::Running { .. })
        ));
        let Ok(Progress::Waiting { why }) = p.placed(&second, Duration::from_millis(100)) else {
            panic!("the second is not waiting")
        };
        assert!(
            why.contains("b has no free agent slot (1 of 1 in use)"),
            "the first's booking counts: {why}"
        );
        assert_eq!(
            f.sent.lock().unwrap().len(),
            1,
            "the one slot went to the first"
        );
        p.cancel(&first);
        p.cancel(&second);
    }

    /// FL09: a pin by name never waits: a busy machine named is sent the
    /// task as before, and `any` waits like no pin.
    #[test]
    fn fl09_a_pin_by_name_behaves_as_before_and_any_waits() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        f.change(|_, others| cap(&mut others[0]).load_1m = 9.8);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("b".into())),
                ..spec()
            },
            Here::Caller,
        );
        let Ok(Progress::Running { machine, why, .. }) = p.placed(&h, Duration::from_secs(5))
        else {
            panic!("not sent")
        };
        assert_eq!((machine.as_str(), why.as_str()), ("b", "you asked for b"));
        let any = p.start(
            TaskSpec {
                host: Some(HostPin::Any),
                ..spec()
            },
            Here::Caller,
        );
        assert!(matches!(
            p.placed(&any, Duration::from_millis(100)),
            Ok(Progress::Waiting { .. })
        ));
        p.cancel(&any);
    }

    /// FL09: a task waits `MAX_WAIT`, ten minutes, at most.
    #[test]
    fn fl09_the_most_a_task_waits_is_ten_minutes() {
        assert_eq!(
            (MAX_WAIT, Timing::default().max_wait),
            (Duration::from_secs(600), Duration::from_secs(600))
        );
        assert_eq!(
            lines::waited(MAX_WAIT, "b is busy (load 9.8 on 8 cores)"),
            "no machine had room in 10m00s (b is busy (load 9.8 on 8 cores)), so it runs here anyway"
        );
    }

    /// FL10: a machine that says it is about to sleep is passed by, with
    /// the reason.
    #[test]
    fn fl10_an_asleep_machine_is_ruled_out_saying_so() {
        let model = anthropic();
        let mut b = machine("b", false);
        b.announcement.asleep = true;
        assert_eq!(
            ruled_out(&b, &ask(&model, None)).as_deref(),
            Some("b is asleep")
        );
        let Err(why) = choose(&[b], &ask(&model, Some(&HostPin::Machine("b".into())))) else {
            panic!("picked")
        };
        assert!(why.contains("- b is asleep"), "{why}");
    }

    /// FL10: a child whose machine says it sleeps is lost at once, not
    /// after the minute a machine gone quiet takes.
    #[test]
    fn fl10_a_child_on_a_machine_going_to_sleep_is_lost_at_once() {
        let f = announcing(fleet(true, &["b"], &[("b", vec![started()])]));
        let p = Placer::with(
            Box::new(Shared(f.clone())),
            Timing {
                offline_after: Duration::from_secs(60),
                ..quick()
            },
        );
        let h = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("b".into())),
                ..spec()
            },
            Here::Caller,
        );
        assert!(matches!(
            p.placed(&h, Duration::from_secs(5)),
            Ok(Progress::Running { .. })
        ));
        let said = Instant::now();
        f.asleep.store(true, Ordering::SeqCst);
        let got = p.wait(&h, Duration::from_secs(5)).unwrap_err();
        assert_eq!(
            got,
            Failure::Asleep {
                machine: "b".into()
            }
        );
        assert!(
            said.elapsed() < Duration::from_secs(1),
            "{:?}",
            said.elapsed()
        );
        assert_eq!(
            got.to_string(),
            "b went to sleep mid-task; its work is in a worktree there."
        );
    }

    const SECOND: &str = "0190f3c2-0000-7000-8000-0000000000c2";

    /// `completed_child` as `child`'s own log.
    fn completed(child: &str) -> Vec<Value> {
        completed_child()
            .into_iter()
            .map(|mut e| {
                e["sessionId"] = Value::String(child.into());
                e
            })
            .collect()
    }

    /// FL11: a child whose machine goes to sleep mid-turn, and stays so past
    /// the grace, is run again once on another machine, from the same job,
    /// and the result names both machines. The lost child is stopped, and
    /// its result, logged late, never lands.
    #[test]
    fn fl11_a_child_lost_to_sleep_runs_again_once_elsewhere() {
        let f = announcing(fleet(
            true,
            &["b", "c"],
            &[
                ("b", vec![started()]),
                (
                    "c",
                    vec![Some(HostAnswer::Started {
                        session_id: SECOND.into(),
                    })],
                ),
            ],
        ));
        f.change(|_, others| cap(&mut others[1]).agent_slots.in_use = 1);
        f.logs.lock().unwrap().insert(CHILD.into(), Vec::new());
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
            panic!("not placed")
        };
        assert_eq!(machine, "b");
        f.logs
            .lock()
            .unwrap()
            .insert(SECOND.into(), completed(SECOND));
        f.sleeping.lock().unwrap().push("b-id".into());
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert_eq!(
            (out.machine.as_str(), out.rerun.as_deref()),
            ("c", Some("reran on c after b was lost (asleep)"))
        );
        assert!(
            told(&out).contains("\nReran on c after b was lost (asleep)."),
            "{}",
            told(&out)
        );
        assert_eq!(
            f.stopped.lock().unwrap().as_slice(),
            [CHILD],
            "the lost child is stopped"
        );
        let sent = f.sent.lock().unwrap();
        assert_eq!(
            sent.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["b", "c"]
        );
        assert_eq!(
            f.landed.lock().unwrap().as_slice(),
            [format!("{SECOND} -> /work/app")],
            "only the rerun's result lands"
        );
        // The late first result: nothing reads b's log any more.
        f.logs
            .lock()
            .unwrap()
            .insert(CHILD.into(), completed(CHILD));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(f.landed.lock().unwrap().len(), 1);
    }

    /// FL11: a machine that wakes within the grace keeps its task: no
    /// rerun.
    #[test]
    fn fl11_a_machine_back_within_the_grace_keeps_the_task() {
        let f = announcing(fleet(
            true,
            &["b", "c"],
            &[("b", vec![started()]), ("c", vec![started()])],
        ));
        f.logs.lock().unwrap().insert(CHILD.into(), Vec::new());
        let p = Placer::with(
            Box::new(Shared(f.clone())),
            Timing {
                grace: Duration::from_secs(5),
                ..quick()
            },
        );
        let h = p.start(spec(), Here::Caller);
        assert!(matches!(
            p.placed(&h, Duration::from_secs(5)),
            Ok(Progress::Running { .. })
        ));
        f.sleeping.lock().unwrap().push("b-id".into());
        std::thread::sleep(Duration::from_millis(100));
        f.sleeping.lock().unwrap().clear();
        f.logs
            .lock()
            .unwrap()
            .insert(CHILD.into(), completed(CHILD));
        let Ok(Progress::Done(out)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not done")
        };
        assert_eq!((out.machine.as_str(), out.rerun.as_deref()), ("b", None));
        assert_eq!(f.sent.lock().unwrap().len(), 1, "never sent again");
    }

    /// FL11: a code failure, a turn ended in error, is never run again.
    #[test]
    fn fl11_a_code_failure_is_not_run_again() {
        let f = fleet(
            true,
            &["b", "c"],
            &[("b", vec![started()]), ("c", vec![started()])],
        );
        *f.events.lock().unwrap() = vec![event(LogBody::TurnCompleted {
            turn_id: "t".into(),
            status: TurnStatus::Failed,
            usage: Usage::default(),
            duration_ms: 1,
            reported_cost_usd: None,
            reported_tokens: None,
            error: Some(ErrorInfo {
                code: "x".into(),
                message: "the tests failed".into(),
                http_status: None,
                resets_at_ms: None,
            }),
            peak_memory_bytes: None,
        })];
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::Failed {
                machine: "b".into(),
                reason: "the tests failed".into()
            }
        );
        assert_eq!(f.sent.lock().unwrap().len(), 1);
    }

    /// FL11: a second loss fails the task with both reasons, and two losses
    /// in a row on one machine cool it down, saying so.
    #[test]
    fn fl11_a_second_loss_fails_with_both_and_two_in_a_row_cool_a_machine_down() {
        let f = fleet(
            true,
            &["b", "c"],
            &[
                ("b", vec![started(), started()]),
                (
                    "c",
                    vec![Some(HostAnswer::Started {
                        session_id: SECOND.into(),
                    })],
                ),
            ],
        );
        f.change(|_, others| cap(&mut others[1]).agent_slots.in_use = 1);
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let got = p.wait(&h, Duration::from_secs(5)).unwrap_err();
        assert_eq!(
            got,
            Failure::Failed {
                machine: "c".into(),
                reason: "c was lost (gone) after b was lost (gone), so it is not run a third time"
                    .into()
            }
        );
        assert_eq!(
            f.stopped.lock().unwrap().as_slice(),
            [CHILD],
            "the first, once the rerun started; the second is left as a pinned one is"
        );
        // b lost once more: two in a row, and it is passed by.
        let h = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("b".into())),
                ..spec()
            },
            Here::Caller,
        );
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)).unwrap_err(),
            Failure::Offline {
                machine: "b".into()
            }
        );
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert!(
            why.contains("b is cooling down for 29s after losing two tasks in a row")
                || why.contains("b is cooling down for 30s after losing two tasks in a row"),
            "{why}"
        );
        assert!(
            !why.contains("c is cooling"),
            "one loss is no cooldown: {why}"
        );
        p.cancel(&h);
        assert_eq!(
            (
                LOST_GRACE,
                COOLDOWN,
                Timing::default().grace,
                Timing::default().cooldown
            ),
            (
                Duration::from_secs(120),
                Duration::from_secs(600),
                Duration::from_secs(120),
                Duration::from_secs(600)
            )
        );
        let tested = Timing::tested(Some("20"));
        assert_eq!(
            (tested.offline_after, tested.grace, tested.poll),
            (
                Duration::from_secs(20),
                Duration::from_secs(20),
                Timing::default().poll
            ),
            "a test's seam shortens the loss, and only it"
        );
        assert_eq!(
            Timing::tested(Some("600")).grace,
            LOST_GRACE,
            "never lengthens it"
        );
        assert_eq!(
            (
                Timing::tested(Some("0")).offline_after,
                Timing::tested(Some("x")).offline_after,
                Timing::tested(None).offline_after
            ),
            (OFFLINE_AFTER, OFFLINE_AFTER, OFFLINE_AFTER)
        );
    }

    /// `name` announcing `features`.
    fn with_features(name: &str, here: bool, features: &[&str]) -> Candidate {
        let mut c = machine(name, here);
        c.announcement.features = features.iter().map(|f| f.to_string()).collect();
        c
    }

    /// FL13: a task that needs xcode goes only to a machine announcing it,
    /// with here and another machine passed by for want of it.
    #[test]
    fn fl13_a_need_places_only_on_a_machine_that_has_it() {
        let f = Arc::new(Fake {
            here: Some(with_features("here", true, &["linux"])),
            others: vec![
                with_features("b", false, &["linux", "docker"]),
                with_features("mac", false, &["macos", "xcode"]),
            ],
            answers: Mutex::new(HashMap::from([(
                "mac".to_string(),
                VecDeque::from([started()]),
            )])),
            ..Fake::default()
        });
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["xcode".into()],
                ..spec()
            },
            Here::Caller,
        );
        let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
            panic!("not placed")
        };
        assert_eq!(machine, "mac");
        let model = anthropic();
        let needs = ["xcode".to_string()];
        let a = Ask {
            needs: &needs,
            ..ask(&model, None)
        };
        assert_eq!(
            ruled_out(&with_features("b", false, &["linux"]), &a).as_deref(),
            Some("b has no xcode")
        );
        assert_eq!(
            ruled_out(&with_features("here", true, &["linux"]), &a).as_deref(),
            Some("here has no xcode")
        );
    }

    /// FL13: an unknown tag is refused, with the tags there are; a need no
    /// machine of the person's has is refused at once, naming one with it
    /// that is offline; one whose machines are busy waits.
    #[test]
    fn fl13_a_need_none_has_is_refused_at_once_and_a_busy_one_waits() {
        let f = fleet(true, &[], &[]);
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["tpu".into()],
                ..spec()
            },
            Here::Caller,
        );
        let Err(Failure::NoMachine(why)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("placed")
        };
        assert!(
            why.starts_with("gruntas knows no tpu: needs takes macos, linux"),
            "{why}"
        );

        let mut mac = with_features("mac-mini", false, &["macos", "xcode"]);
        mac.online = false;
        let f = Arc::new(Fake {
            here: Some(with_features("here", true, &["linux"])),
            others: vec![mac],
            ..Fake::default()
        });
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["xcode".into()],
                ..spec()
            },
            Here::Caller,
        );
        let began = Instant::now();
        assert_eq!(
            p.wait(&h, Duration::from_secs(5)),
            Err(Failure::NoMachine(
                "No machine of yours has xcode; machines with it: none (mac-mini is offline)."
                    .into()
            ))
        );
        assert!(began.elapsed() < Duration::from_secs(1), "at once");
        assert_eq!(
            no_machine_has(
                &[with_features("here", true, &["linux"])],
                &["cuda".to_string()]
            )
            .as_deref(),
            Some("No machine of yours has cuda; machines with it: none.")
        );

        let mut busy = with_features("mac-mini", false, &["macos", "xcode"]);
        cap(&mut busy).load_1m = 9.8;
        let f = Arc::new(Fake {
            here: Some(with_features("here", true, &["linux"])),
            others: vec![busy],
            ..Fake::default()
        });
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["xcode".into()],
                ..spec()
            },
            Here::Caller,
        );
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert!(
            why.contains("here has no xcode")
                && why.contains("mac-mini is busy (load 9.8 on 8 cores)"),
            "{why}"
        );
        p.cancel(&h);
    }

    /// FL13: needs combine with `any:<os>`: both must hold.
    #[test]
    fn fl13_needs_combine_with_an_os_pin() {
        let model = anthropic();
        let needs = ["docker".to_string()];
        let os = HostPin::Os("linux".into());
        let a = Ask {
            needs: &needs,
            ..ask(&model, Some(&os))
        };
        let mut mac = with_features("mac", false, &["macos", "docker"]);
        mac.announcement.os = "macos".into();
        let candidates = [
            with_features("here", true, &["linux"]),
            mac,
            with_features("b", false, &["linux"]),
            with_features("c", false, &["linux", "docker"]),
        ];
        assert_eq!(choose(&candidates, &a).unwrap().picks, [Pick::There(3)]);
    }

    /// FL14: of two machines otherwise alike, the one nobody is at is
    /// picked.
    #[test]
    fn fl14_the_unattended_of_two_equal_machines_is_picked() {
        let model = anthropic();
        let mut here = machine("here", true);
        cap(&mut here).build_slots.in_use = 4;
        let mut desk = machine("desk", false);
        desk.announcement.attended = true;
        let c = choose(&[here, desk, machine("rack", false)], &ask(&model, None)).unwrap();
        assert_eq!(c.picks[0], Pick::There(2));
    }

    /// FL17: placement books a repository's learned task size, the target's
    /// where it announces one, else this machine's own, and a machine whose
    /// bookable memory is under it is busy; ranking prefers the one it fits.
    #[test]
    fn fl17_placement_prefers_the_machine_whose_bookable_memory_fits() {
        let model = anthropic();
        let a = ask(&model, None);
        let mut here = machine("here", true);
        cap(&mut here).build_slots.in_use = 4;
        let mut small = machine("small", false);
        small.announcement.bookable_memory = Some(3 << 30);
        small.announcement.task_sizes.insert(ORIGIN.into(), 6 << 30);
        let mut big = machine("big", false);
        big.announcement.bookable_memory = Some(8 << 30);
        big.announcement.task_sizes.insert(ORIGIN.into(), 6 << 30);
        assert_eq!(
            busy_for(&small, &a).as_deref(),
            Some("3.0 GiB bookable, 6.0 GiB needed")
        );
        assert_eq!(busy_for(&big, &a), None);
        assert_eq!(
            choose(&[here.clone(), small.clone(), big.clone()], &a)
                .unwrap()
                .picks[0],
            Pick::There(2)
        );
        // Equal otherwise, the most bookable ranks first.
        small.announcement.bookable_memory = Some(7 << 30);
        assert_eq!(
            choose(&[here.clone(), small.clone(), big.clone()], &a)
                .unwrap()
                .picks[0],
            Pick::There(2)
        );
        // A recent placement books the learned size, not 2 GiB; a machine
        // with no history of its own takes this machine's.
        big.placed_recently = 1;
        assert_eq!(bookable(&big, &a), Some(2 << 30));
        let mut plain = machine("plain", false);
        plain.placed_recently = 1;
        assert_eq!(task_memory(&plain, &a), TASK_MEMORY, "no history: as FL03");
        let mine = Ask {
            task_memory: Some(5 << 30),
            ..a
        };
        assert_eq!(
            (
                task_memory(&plain, &mine),
                weighed(&plain, &mine).unwrap().free_memory
            ),
            (5 << 30, 11 << 30)
        );
    }

    /// A machine that last announced itself asleep, its presence lapsed, with
    /// a way to be woken and what `machine` has.
    fn sleeper(name: &str) -> Candidate {
        let mut c = machine(name, false);
        c.online = false;
        c.announcement.asleep = true;
        c.announcement.wake = vec![gruntas_client::presence::WakeInterface {
            mac: "aa:bb:cc:00:00:01".into(),
            subnets: vec!["192.168.1.0/24".into()],
            verified: true,
        }];
        c
    }

    /// `sleepy` wakes: it announces awake, as it does within seconds of the
    /// packet.
    fn wakes_up(f: &Fake, name: &str) {
        f.change(|_, others| {
            let c = others
                .iter_mut()
                .find(|c| c.announcement.name == name)
                .unwrap();
            c.online = true;
            c.announcement.asleep = false;
        });
    }

    /// A fleet whose every awake machine is busy, and the machines asleep
    /// `asleep`, each answering as scripted.
    fn busy_with(asleep: &[&str], answers: &[(&str, Vec<Option<HostAnswer>>)]) -> Arc<Fake> {
        let mut f = Arc::try_unwrap(fleet(true, &["b"], answers)).ok().unwrap();
        cap(&mut f.others[0]).load_1m = 9.8;
        f.others.extend(asleep.iter().map(|n| sleeper(n)));
        Arc::new(f)
    }

    /// FL24: with every awake machine busy and one asleep machine that fits,
    /// the task wakes it, waits, saying so, and runs there once it announces.
    #[test]
    fn fl24_a_task_with_every_awake_machine_busy_wakes_the_sleeper_waits_and_runs_there() {
        let f = busy_with(&["sleepy"], &[("sleepy", vec![started()])]);
        *f.seen.lock().unwrap() = Some(1_790_000_000_000);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(200)) else {
            panic!("not waiting")
        };
        assert!(
            why.starts_with("waking sleepy (asleep since ")
                && why.ends_with(')')
                && why.len() == "waking sleepy (asleep since 00:00)".len(),
            "{why}"
        );
        assert_eq!(
            stream_line(&Progress::Waiting { why: why.clone() }).unwrap(),
            format!("Waiting for room: {why}.")
        );
        assert_eq!(*f.woken.lock().unwrap(), ["sleepy"]);
        assert!(
            f.sent.lock().unwrap().is_empty(),
            "nothing is sent to a machine asleep"
        );
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            f.woken.lock().unwrap().len(),
            1,
            "woken once, not at every look"
        );
        wakes_up(&f, "sleepy");
        let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
            panic!("not placed")
        };
        assert_eq!(machine, "sleepy");
        assert!(matches!(
            p.wait(&h, Duration::from_secs(5)),
            Ok(Progress::Done(_))
        ));
        assert_eq!(
            lines::waking("build-box", None),
            "waking build-box (asleep)"
        );
    }

    /// FL24: three small tasks and one asleep machine with room for two: two
    /// are held for it, on one wake, and the third keeps waiting.
    #[test]
    fn fl24_no_more_tasks_are_held_for_a_machine_than_its_capacity_fits() {
        let mut f = Arc::try_unwrap(busy_with(
            &["sleepy"],
            &[("sleepy", vec![started(), started()])],
        ))
        .ok()
        .unwrap();
        cap(&mut f.others[1]).agent_slots = Slots {
            in_use: 0,
            total: 2,
        };
        let f = Arc::new(f);
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let handles: Vec<Handle> = (0..3)
            .map(|n| {
                p.start(
                    TaskSpec {
                        prompt: format!("task {n}"),
                        ..spec()
                    },
                    Here::Caller,
                )
            })
            .collect();
        let why: Vec<String> = handles
            .iter()
            .map(|h| {
                let Ok(Progress::Waiting { why }) = p.placed(h, Duration::from_millis(150)) else {
                    panic!("not waiting")
                };
                why
            })
            .collect();
        // Which two are held depends on which looks first; never three.
        let held: Vec<usize> = (0..3)
            .filter(|n| why[*n].starts_with("waking sleepy"))
            .collect();
        assert_eq!(held.len(), 2, "{why:?}");
        let left = (0..3).find(|n| !held.contains(n)).unwrap();
        assert!(
            why[left].contains("b is busy"),
            "the third keeps waiting: {}",
            why[left]
        );
        assert_eq!(*f.woken.lock().unwrap(), ["sleepy"], "one wake for both");
        wakes_up(&f, "sleepy");
        // Awake, the machine has room for two of the three, and which two
        // take it is whichever looks first: the held ones, or the one that was
        // not, so only the count is held to.
        let looks: Vec<Result<Progress, Failure>> = handles
            .iter()
            .map(|h| p.placed(h, Duration::from_secs(1)))
            .collect();
        // (A child that has already finished reads as Done, still placed.)
        let placed = looks
            .iter()
            .filter(|l| {
                matches!(l, Ok(Progress::Running { machine, .. }) if machine == "sleepy")
                    || matches!(l, Ok(Progress::Done(_)))
            })
            .count();
        assert_eq!(
            placed, 2,
            "two run on the machine, the third waits: {looks:?}"
        );
        assert!(
            looks
                .iter()
                .filter(|l| matches!(l, Ok(Progress::Waiting { .. })))
                .count()
                == 1,
            "the third keeps waiting"
        );
        for h in &handles {
            p.cancel(h);
        }
    }

    /// FL24: a machine that does not wake in time releases its tasks to wait
    /// as before, and is not woken again for the back-off, by any task.
    #[test]
    fn fl24_a_machine_that_does_not_wake_is_not_woken_again_for_30_minutes() {
        let f = busy_with(&["sleepy"], &[]);
        let timing = Timing {
            wake_hold: Duration::from_millis(150),
            wake_backoff: Duration::from_secs(1800),
            ..quick()
        };
        let p = Placer::with(Box::new(Shared(f.clone())), timing);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(50)) else {
            panic!("not waiting")
        };
        assert!(why.starts_with("waking sleepy"), "{why}");
        std::thread::sleep(Duration::from_millis(400));
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(50)) else {
            panic!("not waiting")
        };
        assert!(
            !why.starts_with("waking")
                && why
                    .contains("sleepy did not wake within 0s, so it is not woken again for 30m00s"),
            "{why}"
        );
        assert_eq!(
            lines::not_woken("sleepy", WAKE_HOLD, WAKE_BACKOFF),
            "sleepy did not wake within 3m00s, so it is not woken again for 30m00s"
        );
        assert_eq!(
            (Timing::default().wake_hold, Timing::default().wake_backoff),
            (Duration::from_secs(180), Duration::from_secs(1800))
        );
        let other = p.start(
            TaskSpec {
                prompt: "another".into(),
                ..spec()
            },
            Here::Caller,
        );
        std::thread::sleep(Duration::from_millis(100));
        let Ok(Progress::Waiting { why }) = p.placed(&other, Duration::from_millis(50)) else {
            panic!("not waiting")
        };
        assert!(!why.starts_with("waking"), "{why}");
        assert_eq!(*f.woken.lock().unwrap(), ["sleepy"], "woken once in all");
        p.cancel(&h);
        p.cancel(&other);
    }

    /// FL24: no wake while an awake machine has room, however much room a
    /// machine asleep has; and a pin by name never wakes one.
    #[test]
    fn fl24_nothing_is_woken_while_an_awake_machine_has_room_or_for_a_pin() {
        let f = fleet(true, &["b"], &[("b", vec![started()])]);
        f.change(|_, others| others.push(sleeper("sleepy")));
        *f.events.lock().unwrap() = completed_child();
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Running { machine, .. }) = p.placed(&h, Duration::from_secs(5)) else {
            panic!("not placed")
        };
        assert_eq!(machine, "b");
        assert!(f.woken.lock().unwrap().is_empty());
        let busy = busy_with(&["sleepy"], &[]);
        let p = placer(&busy);
        let pinned = p.start(
            TaskSpec {
                host: Some(HostPin::Machine("sleepy".into())),
                ..spec()
            },
            Here::Caller,
        );
        let Err(Failure::NoMachine(why)) = p.wait(&pinned, Duration::from_secs(5)) else {
            panic!("not refused")
        };
        assert!(why.contains("sleepy is asleep"), "{why}");
        assert!(busy.woken.lock().unwrap().is_empty(), "a pin wakes nothing");
    }

    /// FL24: a machine nothing can wake is not held for, and the wait says
    /// why; one that would not take the task (no clone, no ready account) is
    /// not woken for it.
    #[test]
    fn fl24_a_machine_that_cannot_be_woken_or_would_not_fit_is_not_held_for() {
        let f = busy_with(&["sleepy"], &[]);
        *f.wake_error.lock().unwrap() = Some("no machine of yours is awake on 192.168.1.0/24, the network of sleepy, to send the wake".into());
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert!(!why.starts_with("waking") && why.contains("sleepy is asleep and cannot be woken: no machine of yours is awake on 192.168.1.0/24"), "{why}");
        p.cancel(&h);

        let mut f = Arc::try_unwrap(busy_with(&["noclone", "nowake"], &[]))
            .ok()
            .unwrap();
        f.others[1].announcement.repositories.clear();
        f.others[2].announcement.wake.clear();
        let f = Arc::new(f);
        let p = placer(&f);
        let h = p.start(spec(), Here::Caller);
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(100)) else {
            panic!("not waiting")
        };
        assert!(!why.starts_with("waking"), "{why}");
        assert!(f.woken.lock().unwrap().is_empty());
        p.cancel(&h);
    }

    /// FL24: a task needing what only a machine asleep has wakes it, where
    /// FL13 refused it: no machine of yours has it awake, but one could.
    #[test]
    fn fl24_a_need_only_a_sleeper_has_wakes_it() {
        let mut f = Arc::try_unwrap(busy_with(&["gpu-box"], &[])).ok().unwrap();
        f.others[1].announcement.features = vec!["linux".into(), "cuda".into()];
        let f = Arc::new(f);
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["cuda".into()],
                ..spec()
            },
            Here::Caller,
        );
        let Ok(Progress::Waiting { why }) = p.placed(&h, Duration::from_millis(200)) else {
            panic!("not waiting")
        };
        assert!(why.starts_with("waking gpu-box"), "{why}");
        assert_eq!(*f.woken.lock().unwrap(), ["gpu-box"]);
        p.cancel(&h);
        // With nothing announced to wake it by, it is refused as before.
        let mut f = Arc::try_unwrap(busy_with(&["gpu-box"], &[])).ok().unwrap();
        f.others[1].announcement.features = vec!["linux".into(), "cuda".into()];
        f.others[1].announcement.wake.clear();
        let f = Arc::new(f);
        let p = placer(&f);
        let h = p.start(
            TaskSpec {
                needs: vec!["cuda".into()],
                ..spec()
            },
            Here::Caller,
        );
        let Err(Failure::NoMachine(why)) = p.wait(&h, Duration::from_secs(5)) else {
            panic!("not refused")
        };
        assert!(why.contains("gpu-box is asleep"), "{why}");
    }

    /// A20: a machine of the person's that joined as
    /// `DESKTOP-RC87616.localdomain` and was named `primevise-mbp-x86`
    /// (alias `mbp`), as `gruntas -p --on mbp` prints it: the route line,
    /// a refusal (`no_machine`) and a failure (`task_failed`), each held to
    /// its golden in tests/fixtures/placement (`GRUNTAS_BLESS=1` rewrites
    /// them), and none says the chain name. JSON keeps it beside.
    mod a20 {
        use super::*;
        use gruntas_client::machine_names::{Entry, Machine, Names};

        const CHAIN: &str = "DESKTOP-RC87616.localdomain";
        const HANDLE: &str = "primevise-mbp-x86";
        const DEVICE: &str = "3f2a9c1e";
        const TYPED: &str = "$ gruntas -p --on mbp \"fix the test\"\n";

        /// A fleet of a busy `here` and the Mac, answering `answers`.
        fn fleet(answers: Vec<Option<HostAnswer>>, ready: bool) -> Arc<Fake> {
            let mut mac = machine(CHAIN, false);
            mac.announcement.device = DEVICE.into();
            mac.announcement.instances[0].ready = ready;
            mac.announcement.instances[0].state = if ready { "ready" } else { "signed_out" }.into();
            mac.announcement.instances[0].fix =
                (!ready).then(|| "sign in there: gruntas connect anthropic".into());
            let mut here = machine("here", true);
            cap(&mut here).build_slots.in_use = 4;
            let entry = Entry {
                name: Some(HANDLE.into()),
                aliases: vec!["mbp".into()],
                ..Entry::default()
            };
            let names = Names {
                machines: [(DEVICE.to_string(), entry)].into_iter().collect(),
            };
            let roster = vec![
                Machine {
                    device: DEVICE.into(),
                    chain_name: CHAIN.into(),
                    tailscale: None,
                },
                Machine {
                    device: "here-id".into(),
                    chain_name: "here".into(),
                    tailscale: None,
                },
            ];
            let answers = [(HANDLE.to_string(), answers.into_iter().collect())]
                .into_iter()
                .collect();
            Arc::new(Fake {
                here: Some(here),
                others: vec![mac],
                answers: Mutex::new(answers),
                names: Some(super::super::super::machine_names::Named::new(
                    names, roster,
                )),
                ..Fake::default()
            })
        }

        fn pinned() -> TaskSpec {
            TaskSpec {
                host: Some(HostPin::Machine("mbp".into())),
                ..spec()
            }
        }

        /// Held to tests/fixtures/placement/`name`.txt; never the chain name.
        fn golden(name: &str, text: &str) {
            assert!(
                !text.contains(CHAIN) && !text.contains(DEVICE),
                "{name} names the machine by its chain name or id:\n{text}"
            );
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/placement")
                .join(format!("{name}.txt"));
            if std::env::var_os("GRUNTAS_BLESS").is_some() {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
            assert_eq!(
                text,
                std::fs::read_to_string(&file).unwrap_or_default(),
                "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
            );
        }

        #[test]
        fn a20_the_route_line_names_the_handle_and_echoes_what_was_typed() {
            let f = fleet(vec![started()], true);
            *f.events.lock().unwrap() = completed_child();
            let p = placer(&f);
            let h = p.start(pinned(), Here::Caller);
            let Ok(Progress::Running {
                machine,
                chain_name,
                child,
                why,
            }) = p.placed(&h, Duration::from_secs(5))
            else {
                panic!("not sent")
            };
            assert_eq!(
                chain_name.as_deref(),
                Some(CHAIN),
                "the running task keeps it beside, for JSON"
            );
            golden(
                "route",
                &format!(
                    "{TYPED}{}\n{}\n",
                    lines::placed(&machine, None, &why, false),
                    lines::follow(&child)
                ),
            );
            let Ok(Progress::Done(o)) = p.wait(&h, Duration::from_secs(5)) else {
                panic!("not done")
            };
            assert_eq!(
                (o.machine.as_str(), o.chain_name.as_deref()),
                (HANDLE, Some(CHAIN)),
                "the chain name is kept beside, for JSON"
            );
            assert_eq!(f.sent.lock().unwrap()[0].0, HANDLE);
        }

        #[test]
        fn a20_no_machine_names_the_handle() {
            let p = placer(&fleet(Vec::new(), false));
            let h = p.start(pinned(), Here::Caller);
            let Err(Failure::NoMachine(why)) = p.placed(&h, Duration::from_secs(5)) else {
                panic!("placed")
            };
            golden("no-machine", &format!("{TYPED}{why}\n"));
        }

        #[test]
        fn a20_task_failed_names_the_handle() {
            let f = fleet(vec![started()], true);
            *f.events.lock().unwrap() = vec![event(LogBody::TurnCompleted {
                turn_id: "t".into(),
                status: TurnStatus::Failed,
                usage: Usage::default(),
                duration_ms: 1,
                reported_cost_usd: None,
                reported_tokens: None,
                error: Some(ErrorInfo {
                    code: "x".into(),
                    message: "the model quit".into(),
                    http_status: None,
                    resets_at_ms: None,
                }),
                peak_memory_bytes: None,
            })];
            let p = placer(&f);
            let h = p.start(pinned(), Here::Caller);
            let failed = p.wait(&h, Duration::from_secs(5)).unwrap_err();
            golden("task-failed", &format!("{TYPED}{failed}\n"));
        }

        /// A pin by the name it joined with still reaches it, and is echoed
        /// as typed.
        #[test]
        fn a20_the_chain_name_still_pins_it() {
            let f = fleet(vec![started()], true);
            let p = placer(&f);
            let h = p.start(
                TaskSpec {
                    host: Some(HostPin::Machine(CHAIN.into())),
                    ..spec()
                },
                Here::Caller,
            );
            let Ok(Progress::Running { machine, why, .. }) = p.placed(&h, Duration::from_secs(5))
            else {
                panic!("not sent")
            };
            assert_eq!(
                (machine.as_str(), why),
                (HANDLE, format!("you asked for {CHAIN}"))
            );
            p.cancel(&h);
        }
    }
}
