//! The host daemon announces itself to the person's other devices (R-HOST-3;
//! engineering/harness.md → Sync → Hosts announce themselves): that it is
//! online, its gruntas version, its instances and their models, the
//! directories it starts sessions in and the sessions it holds — sealed to
//! the person's devices (`gruntas_client::presence`), so the registry holds
//! only bytes.
//!
//! **The publisher** runs on a thread of its own, `gruntas-presence`, beside
//! the supervisor's list reader and never on the supervisor's runtime, which
//! so gains no timer (R-PERF-2). It is started with the supervisor, again by
//! a bridge's checks passing, and by the supervisor's re-arm once sync is
//! set up (D3: a running server keeps trying until it is seen). It ends
//! whenever sync is not set up here, its announcement taken down: a machine
//! that does not sync has no such thread, and makes no call (R-SYNC-1). Only
//! this device's removal ends it for good. It reads the policy each tick:
//! automatic sync off, it takes the announcement down and sends nothing
//! until it is on again. It refreshes every `EVERY` with a TTL of
//! `TTL`, and takes the announcement down as the supervisor stops. Like a
//! bridge it is a background client of the daemon, so never keeps it up,
//! and a daemon that has gone is not announced.
//!
//! Beside it, its own thread holds the registry's feed (`feed`, central
//! state D20), taking each command sent this machine as it is sent; the
//! commands each refresh's answer carries are the fallback.
//!
//! The same thread publishes the machine's status board (`boards`, R-STA-5):
//! checked every `boards::POLL` between refreshes, put on change and with
//! every refresh, at most once every `boards::COALESCE`, and only while
//! the announcement is up.
//!
//! A refusal is said once per error code in host.log and tried again the
//! next tick: `sync_requires_paid_plan` pauses it as the supervisor pauses
//! (`Config::paid_pause`, no call meanwhile), and this device's removal
//! (`REVOKED`) ends it until the daemon starts again.

use super::auto::Config;
use super::boards;
use super::commands::{Commands, offered};
use crate::catalog;
use crate::daemon::client::Client as Daemon;
use crate::instances::{Registry, default_model_of};
use crate::readiness::Report;
use crate::trust;
use gruntas_client::device_chain::{Chain, refused_in_name};
use gruntas_client::e2e::DeviceId;
use gruntas_client::presence::{
    self, AnnouncedInstance, Announcement, MAX_DIRECTORIES, MAX_INSTANCES, MAX_JSON, MAX_MODELS,
    MAX_REPOSITORIES, MAX_SESSIONS,
};
use gruntas_client::user_key::UserKeys;
use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the announcement is refreshed.
pub const EVERY: Duration = Duration::from_secs(10);
/// How long the registry lists it online past a refresh: a daemon that
/// stops answering is offline within this.
pub const TTL: u64 = 30;
const _: () = assert!(
    TTL >= 2 * EVERY.as_secs(),
    "a refresh may be missed without going offline"
);

/// How often a host that was just delivered a command refreshes, and for
/// how long after (the god agent's D8): a conversation with the god agent
/// asks again within seconds, and is answered at the next refresh.
pub const RESPONSIVE_EVERY: Duration = Duration::from_secs(2);
/// How long a machine says it is asleep (FL10) with no word that it woke:
/// a sleep that never came, or a wake not heard.
pub const ASLEEP_FOR: Duration = Duration::from_secs(2 * 60);
pub const RESPONSIVE_FOR: Duration = Duration::from_secs(120);

/// Whether the refresh is quick now: until `RESPONSIVE_FOR` after the last
/// refresh that delivered a command.
#[derive(Debug, Default, Clone, Copy)]
pub struct Responsive {
    until: Option<Instant>,
}

impl Responsive {
    /// A refresh at `now` delivered a command.
    pub fn heard(&mut self, now: Instant) {
        self.until = Some(now + RESPONSIVE_FOR);
    }

    /// How long until the next refresh at `now`: `every`, or
    /// `RESPONSIVE_EVERY` while quick, whichever is sooner.
    pub fn every(&self, every: Duration, now: Instant) -> Duration {
        if self.until.is_some_and(|until| now < until) {
            every.min(RESPONSIVE_EVERY)
        } else {
            every
        }
    }
}

/// How often the device list is brought up to date from the registry and
/// the instances checked again: a vendor's login is not asked every tick.
pub const FRESH_EVERY: Duration = super::host::LIST_EVERY;

/// The variable a debug build's test names a version with that announces
/// nothing, as a release whose server is silent would (D16).
pub const SILENT_VERSION: &str = "GRUNTAS_TEST_SILENT_VERSION";

/// The variable a debug build's test sets to `idle` for a machine whose
/// load and memory read as room whatever the runner is doing (`capacity`).
pub const IDLE_ROOM: &str = "GRUNTAS_TEST_ROOM";

/// How soon a tick is tried again when the daemon did not answer: one
/// starting has not bound its socket yet.
const DAEMON_WAIT: Duration = Duration::from_secs(1);

/// What one announcement is sealed and sent with: the person's keys, the
/// verified device list, this device and its signed registry client.
pub struct Announcer {
    pub api: Arc<gruntas_api::Client>,
    pub keys: UserKeys,
    pub chain: Chain,
    pub device: DeviceId,
}

/// Builds an `Announcer`, the list brought up to date first when asked.
pub type Keys = Box<dyn Fn(bool) -> Result<Announcer, Refusal> + Send + Sync>;

/// Why an announcement, or what it needs, was refused: its code, its words,
/// and whether the registry was busy or down (`gruntas_api::Error::
/// retryable`: a 429 or 5xx, whatever code its body gives), which
/// `server.json` keeps (`LastError::retryable`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl Refusal {
    /// A refusal of gruntas's own, which no retry mends by itself.
    pub fn new(code: &str, message: impl Into<String>) -> Refusal {
        Refusal {
            code: code.to_string(),
            message: message.into(),
            retryable: false,
        }
    }
}

impl From<&gruntas_api::Error> for Refusal {
    fn from(e: &gruntas_api::Error) -> Refusal {
        Refusal {
            code: e.code(),
            message: words(e),
            retryable: e.retryable(),
        }
    }
}

/// What the publisher needs from its owner.
pub struct Options {
    /// How often it refreshes (`EVERY`; a test makes it short).
    pub every: Duration,
    /// The TTL each refresh asks for (`TTL`; the registry takes 10–120).
    pub ttl: u64,
    /// When the daemon started, in milliseconds since the Unix epoch.
    pub online_since_ms: i64,
    /// The keys, list, device and client, built as a bridge's are; with
    /// `true`, the device list brought up to date from the registry first.
    /// Blocking. Errors are `(code, message)`.
    pub keys: Keys,
    /// This host's instances and each one's readiness, as `gruntas providers list --check`
    /// checks them. Blocking: a vendor's login may be asked.
    pub instances: Box<dyn Fn() -> (Registry, Vec<Report>) + Send + Sync>,
    /// The models.dev cache the catalog reads, if there is one.
    pub catalog: Box<dyn Fn() -> Option<Vec<u8>> + Send + Sync>,
    /// The trusted repositories: the directories announced, less those the
    /// policy opts out.
    pub trusted: trust::Store,
    /// The permission mode a session another device starts here runs in
    /// (R-HOST-4): the host's own default for the directory, as `gruntas -p`
    /// with no `--permission-mode` resolves it. Never anything a command
    /// carries. Errors are `(code, message)`, and refuse the start.
    pub mode_for: ModeFor,
    /// What a directory's repository settings are now (`permissions::Policy::pin`),
    /// taken by the start path once a started session's worktree is made,
    /// before its first turn (Direction D4). Errors refuse the start.
    pub pin_for: PinFor,
    /// How this host takes up a session another holds, as a `take` command
    /// asks (R-HAND-1, R-HAND-4): `gruntas sync take <session>` run in the
    /// directory, detached, as the target's own take. None takes none.
    pub take: Option<TakeUp>,
    /// The pairings this host opens when a new machine asks the person's
    /// hosts for one (R-EASE-5): handed each refresh's requests. None
    /// opens none.
    pub introductions: Option<Arc<super::introduce::Introductions>>,
    /// The requests to join the person's workspace this host answers as an
    /// admin's (R-ONB-34): handed each refresh's. None answers none.
    pub joins: Option<Arc<super::join_requests::Joins>>,
    /// When the announcement was last put, in milliseconds since the Unix
    /// epoch, 0 once it is taken down: what `gruntas server status` says
    /// of whether other machines can see this one (R-SRV-1). None keeps no
    /// record.
    pub announced: Option<Arc<std::sync::atomic::AtomicI64>>,
    /// Whether this machine draws from its battery now (R-SRV-8), read at
    /// each refresh and each `run`: on battery it takes no one else's work.
    pub on_battery: Box<dyn Fn() -> bool + Send + Sync>,
    /// Prices this machine's ledger (projects D21), which the daemon
    /// writes from its session store beside its sessions' status, with the
    /// price table `gruntas sessions` uses. None writes no ledger.
    pub ledger: Option<crate::host::Pricer>,
    /// The daemon's own auto-upgrade (R-AUP-17, R-AUP-18): read into each
    /// announcement, and the machine's upgrade events into the changes
    /// log. None announces none, which every reader shows as nothing.
    pub upgrade: Option<super::upgrades::Source>,
    /// Whether this machine keeps itself awake while it runs another
    /// machine's task, and announces itself asleep before it sleeps
    /// (FL10, `awake`): the daemon's own; a test's leaves the OS alone.
    pub awake: bool,
    /// The machine's network, as the daemon probes it and sends a magic
    /// packet through it (FL23, `wake`): none uses the real one, and a
    /// test's is its own.
    pub wire: Option<Arc<dyn crate::wake::Wire>>,
    /// Where a session started from another device hands its questions
    /// (the Direction spec; U01's `QuestionHold`, U09's): its start follows
    /// the first turn to its end, each question waiting for the person,
    /// none refused after a minute. None hands them nowhere: they wait for
    /// the session's bridge or an attached client.
    pub questions: Option<Arc<dyn gruntas_client::direction::hooks::QuestionHold>>,
}

impl Options {
    /// The network this machine announces and sends a wake through (FL23).
    pub(crate) fn wire(&self) -> Arc<dyn crate::wake::Wire> {
        self.wire
            .clone()
            .unwrap_or_else(|| Arc::new(crate::wake::System))
    }
}

/// A directory's repository settings as they are now (`Policy::pin`).
pub type PinFor =
    Box<dyn Fn(&Path) -> Result<crate::permissions::profile::Pin, String> + Send + Sync>;

/// The host's default permission mode for a directory.
pub type ModeFor =
    Box<dyn Fn(&Path) -> Result<crate::protocol::PermissionMode, (String, String)> + Send + Sync>;

/// Starts `gruntas sync take <session>` in `cwd` (with `--from-log` when
/// the third argument says so: continued from the synced log, its host
/// asleep), detached from the daemon (it hosts the session once moved, so
/// outlives it), stdin closed, its stdout and stderr to a file of its own:
/// the child, and that file.
pub type TakeUp = Box<
    dyn Fn(&str, &Path, bool) -> Result<(std::process::Child, std::path::PathBuf), String>
        + Send
        + Sync,
>;

/// The models announced for an instance of `kind` under models.dev's
/// `provider`: its own default first (`default`, else its kind's), then the
/// catalog's agentic ones, newest released first, `MAX_MODELS` at most.
pub fn models(
    raw: Option<&[u8]>,
    provider: &str,
    kind: &str,
    default: Option<&str>,
) -> Vec<String> {
    let mut out: Vec<String> = default
        .or_else(|| default_model_of(kind))
        .map(String::from)
        .into_iter()
        .collect();
    let mut listed = raw
        .map(|r| catalog::models(r, provider))
        .unwrap_or_default();
    listed.retain(|m| m.agentic);
    listed.sort_by(|a, b| b.released.cmp(&a.released).then_with(|| a.id.cmp(&b.id)));
    for m in listed {
        if out.len() >= MAX_MODELS {
            break;
        }
        if !out.contains(&m.id) {
            out.push(m.id);
        }
    }
    out
}

/// Each reported instance as announced: its readiness, and for a ready
/// one its models (`models`). The registry's default model counts as the
/// instance's own when it names that instance (`instance/model`).
pub fn instances(
    registry: &Registry,
    reports: &[Report],
    raw: Option<&[u8]>,
) -> Vec<AnnouncedInstance> {
    reports
        .iter()
        .map(|r| {
            let ready = r.readiness.is_ready();
            let own = registry
                .default_model
                .as_deref()
                .and_then(|d| d.split_once('/'))
                .filter(|(i, _)| *i == r.instance)
                .map(|(_, m)| m);
            let models = match registry.instances.get(&r.instance) {
                Some(inst) if ready => models(raw, &inst.provider, r.kind, own),
                _ => Vec::new(),
            };
            AnnouncedInstance {
                name: r.instance.clone(),
                kind: r.kind.into(),
                ready,
                state: r.readiness.state().into(),
                fix: r.fix.clone(),
                models,
                limit: None,
                login: None,
                windows: Vec::new(),
            }
        })
        .collect()
}

/// Each instance's login and the windows it last reported (FL18), from the
/// usage store as it reads at `now_ms`: stale ones left out. An instance
/// that never reported a login and has no reading is left without either,
/// so two machines' instances of one name are not taken for one account.
pub fn with_usage(instances: &mut [AnnouncedInstance], data: &crate::usage::Data, now_ms: i64) {
    for i in instances {
        let login = data.login_of(&i.name);
        i.windows = data.announced(login, now_ms);
        i.login = (data.instance(&i.name).is_some() || !i.windows.is_empty())
            .then(|| crate::usage::login_key(login));
    }
}

/// A ready instance of `name` with no models, for tests elsewhere.
#[cfg(test)]
pub(crate) fn tests_instance(name: &str) -> AnnouncedInstance {
    AnnouncedInstance {
        name: name.into(),
        kind: "claude".into(),
        ready: true,
        state: "ready".into(),
        fix: None,
        models: Vec::new(),
        limit: None,
        login: None,
        windows: Vec::new(),
    }
}

/// This machine's capacity now (R-ALLOC-1): its cores, 1-minute load,
/// free memory and memory pressure (Linux) from the OS, and the slots of `builds` and `agents` in use
/// (`Pool::in_use`) and in all. The build slots in use count the heavy
/// commands Claude Code and Codex sessions report too (`builds::RUNNING`),
/// never past the total. Blocking but quick. A pool that cannot be read
/// counts as full, and memory the OS does not give as none: no room, not
/// plenty. Load it does not give reads as 0.
///
/// The agent slots in use (W1 D8) are the tasks gruntas started, by their
/// slots, and the live sessions of every harness that are working or wait
/// on the person, as the daemon whose directory is `daemon` keeps them,
/// each counted once: a session under a slot's holder is the slot's.
/// Ready and quiet sessions hold none.
///
/// A debug build's tests pin the OS's readings with `GRUNTAS_TEST_ROOM=idle`
/// (`IDLE_ROOM`), as `GRUNTAS_TEST_POWER` pins the power: no load, plenty
/// of memory and none of it under pressure. Two test machines share one
/// runner, whose load a full test run can push past its cores, and a
/// test that hands a task to the one with room must not wait on that
/// (R-ALLOC-1, slice 10). The slots are still read: they are the test's.
/// A release build reads the machine alone.
pub fn capacity(
    builds: &crate::slots::Pool,
    agents: &crate::slots::Pool,
    daemon: Option<&Path>,
) -> presence::Capacity {
    let running = crate::builds::RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .count(Instant::now());
    let idle = cfg!(debug_assertions) && std::env::var(IDLE_ROOM).is_ok_and(|v| v == "idle");
    presence::Capacity {
        cores: u32::try_from(crate::builds::cores())
            .unwrap_or(u32::MAX)
            .max(1),
        load_1m: if idle { 0.0 } else { load_1m() },
        free_memory: if idle {
            16 << 30
        } else {
            crate::builds::available_memory().unwrap_or(0)
        },
        memory_pressure: if idle {
            None
        } else {
            crate::builds::memory_pressure()
        },
        build_slots: slots(builds.size(), builds.in_use().ok(), running),
        agent_slots: slots(
            agents.size(),
            agents.in_use().ok(),
            sessions_in_use(agents, daemon),
        ),
    }
}

/// The live working sessions of the daemon in `daemon` that hold no slot
/// of `agents` (W1 D8).
fn sessions_in_use(agents: &crate::slots::Pool, daemon: Option<&Path>) -> usize {
    let Some(dir) = daemon else { return 0 };
    let working = crate::board::working_sessions(dir, jiff::Timestamp::now());
    if working.is_empty() {
        return 0;
    }
    crate::board::unslotted(&working, &agents.holders(), &crate::board::parent_pid)
}

/// A pool of `size` slots with `held` taken (none: it cannot be read) and
/// `more` in use beside them, as announced: never more in use than in all.
fn slots(size: usize, held: Option<usize>, more: usize) -> presence::Slots {
    let total = u32::try_from(size).unwrap_or(u32::MAX);
    let in_use = held.map_or(total, |n| {
        u32::try_from(n.saturating_add(more))
            .unwrap_or(u32::MAX)
            .min(total)
    });
    presence::Slots { in_use, total }
}

/// The machine's processor load for its load history: the 1-minute load
/// average in hundredths, of its cores in hundredths, so a machine whose
/// every core is busy is at 100 %. A load past the cores is 100 %.
fn processor_load(c: &presence::Capacity) -> (u32, u32) {
    let total = c.cores.saturating_mul(100);
    // `as` saturates: a load too great for a u32 is the whole of it.
    let in_use = ((c.load_1m * 100.0).round() as u32).min(total);
    (in_use, total)
}

/// The 1-minute load average, 0 when the OS gives none.
fn load_1m() -> f64 {
    let mut load = [0f64; 1];
    // SAFETY: getloadavg writes at most the one sample asked for.
    let got = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) };
    if got == 1 && load[0].is_finite() && load[0] >= 0.0 {
        load[0]
    } else {
        0.0
    }
}

/// What kind of machine this is, where the OS says so (IC01): the DMI
/// chassis type on Linux, the model on macOS. None anywhere else, and where
/// the OS gives no answer that names one. Read once.
pub fn form() -> Option<presence::Form> {
    static FORM: std::sync::OnceLock<Option<presence::Form>> = std::sync::OnceLock::new();
    *FORM.get_or_init(read_form)
}

#[cfg(target_os = "linux")]
fn read_form() -> Option<presence::Form> {
    form_of_chassis(
        std::fs::read_to_string("/sys/class/dmi/id/chassis_type")
            .ok()?
            .trim()
            .parse()
            .ok()?,
    )
}

#[cfg(target_os = "macos")]
fn read_form() -> Option<presence::Form> {
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let model = run("/usr/sbin/sysctl", &["-n", "hw.model"])?;
    // Apple silicon's generic identifiers ("Mac14,3") name no shape: its
    // hardware report does.
    form_of_mac_model(model.trim()).or_else(|| {
        let report = run("/usr/sbin/system_profiler", &["SPHardwareDataType"])?;
        report
            .lines()
            .find_map(|l| l.trim().strip_prefix("Model Name:"))
            .and_then(|n| form_of_mac_name(n.trim()))
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_form() -> Option<presence::Form> {
    None
}

/// The form an SMBIOS chassis type (DMTF DSP0134 §7.4.1) names: a desktop,
/// all-in-one or tower is a desktop; a notebook, portable, tablet or
/// convertible a laptop; a mini PC or a stick a mini. A server, a rack or
/// anything else is none.
pub fn form_of_chassis(kind: u32) -> Option<presence::Form> {
    use presence::Form::{Desktop, Laptop, Mini};
    match kind {
        3 | 4 | 5 | 6 | 7 | 13 | 15 | 16 | 24 => Some(Desktop),
        8 | 9 | 10 | 14 | 30 | 31 | 32 => Some(Laptop),
        35 | 36 => Some(Mini),
        _ => None,
    }
}

/// The form a Mac's `hw.model` names: `Macmini9,1`, `MacBookPro18,1`,
/// `iMac21,1`. None for a generic identifier (`Mac14,3`).
pub fn form_of_mac_model(model: &str) -> Option<presence::Form> {
    use presence::Form::{Desktop, Laptop, Mini};
    let family = model
        .split(|c: char| c.is_ascii_digit())
        .next()
        .unwrap_or("");
    match family {
        "Macmini" => Some(Mini),
        "MacBook" | "MacBookAir" | "MacBookPro" => Some(Laptop),
        "iMac" | "MacPro" | "iMacPro" => Some(Desktop),
        _ => None,
    }
}

/// The form a Mac's marketing name (its hardware report's "Model Name")
/// names: "Mac mini", "MacBook Air", "Mac Studio", "iMac".
pub fn form_of_mac_name(name: &str) -> Option<presence::Form> {
    use presence::Form::{Desktop, Laptop, Mini};
    let name = name.to_ascii_lowercase();
    if name.starts_with("mac mini") {
        Some(Mini)
    } else if name.starts_with("macbook") {
        Some(Laptop)
    } else if name.starts_with("imac")
        || name.starts_with("mac studio")
        || name.starts_with("mac pro")
    {
        Some(Desktop)
    } else {
        None
    }
}

/// The allocation fields of `record` filled in before it is fitted
/// (R-ALLOC-1, R-ALLOC-12): `capacity`; `accepting` and why not from
/// `policy` (`sync.accept`) and `on_battery` (`acceptance`); and
/// `repositories`, each of `record.directories` whose `origin` remote
/// normalises (`presence::normalise_origin`), a directory with none left
/// out. The publisher calls it.
pub fn fill(
    record: &mut Announcement,
    policy: &super::auto::Policy,
    capacity: presence::Capacity,
    on_battery: bool,
) {
    record.capacity = Some(capacity);
    record.not_accepting_reason = acceptance(policy.accepting, on_battery);
    record.accepting = record.not_accepting_reason.is_none();
    record.repositories = repositories(&record.directories);
    // A machine that takes work clones what it has no clone of (FL21).
    record.clones_on_demand = record.accepting;
    // A machine that takes work routes the person's chats, unless they
    // turned it off (Direction D16).
    record.routes_chats = routes_chats(policy, on_battery);
}

/// Whether this machine routes the person's chats (Direction D16): sync is
/// on (`sync.auto`), it accepts work (`sync.accept`, and not on battery),
/// and the person did not turn routing off. The announcement and the chat's
/// desk both say this, so the registry is never told it routes what the
/// desk would refuse.
pub fn routes_chats(policy: &super::auto::Policy, on_battery: bool) -> bool {
    policy.on && acceptance(policy.accepting, on_battery).is_none() && policy.routes_chats
}

/// What this machine offers teammates (R-CLU-10), from what its owner set
/// here (`sharing`): none while it is private, or when the file cannot be
/// read. Only instances it has that may be shared now (`shareable`, as
/// `sharing::shareable` judges them) are offered. Teammates' slots in use
/// are their turns running here now (`teammates::running`).
pub fn teammates_offer(
    home: &Path,
    owner: &[u8; 32],
    record: &Announcement,
    shareable: &[String],
) -> Option<presence::Teammates> {
    let sharing = super::sharing::Sharing::load(home).ok()?;
    let present: Vec<String> = record
        .instances
        .iter()
        .map(|i| i.name.clone())
        .filter(|n| shareable.contains(n))
        .collect();
    let agent_slots = record.capacity.as_ref().map_or(0, |c| c.agent_slots.total);
    let mut offer = sharing.teammates(
        owner,
        &present,
        agent_slots,
        super::teammates::running().in_use(),
    )?;
    limit_offer(&mut offer, record.capacity.as_ref());
    Some(offer)
}

/// The teammates' slots offered never freer than the machine (W1 D8): the
/// owner's own working sessions take room from them too.
fn limit_offer(offer: &mut presence::Teammates, capacity: Option<&presence::Capacity>) {
    let Some(c) = capacity else { return };
    let free = c.agent_slots.total.saturating_sub(c.agent_slots.in_use);
    let s = &mut offer.slots;
    if s.total.saturating_sub(s.in_use) > free {
        s.in_use = s.total.saturating_sub(free);
    }
}

/// Why this machine takes no task another hands it, None when it takes
/// them (R-SRV-8): `sync.accept` off first, then on battery.
pub fn acceptance(accept: bool, on_battery: bool) -> Option<presence::NotAccepting> {
    if !accept {
        Some(presence::NotAccepting::AcceptOff)
    } else if on_battery {
        Some(presence::NotAccepting::OnBattery)
    } else {
        None
    }
}

/// The repositories among `directories`, in order, at most `MAX_REPOSITORIES`:
/// each with its project's canonical origin (the resolver's, projects D2),
/// so never with a credential. A directory with no project that syncs (a
/// local project, an unresolved one, none) is left out.
pub fn repositories(directories: &[String]) -> Vec<presence::AnnouncedRepository> {
    let mut out = Vec::new();
    for d in directories {
        if out.len() >= MAX_REPOSITORIES {
            break;
        }
        let gruntas_client::project::Resolution::Project(p) =
            gruntas_client::project::cached(Path::new(d))
        else {
            continue;
        };
        out.push(presence::AnnouncedRepository {
            directory: d.clone(),
            origin: p.origin,
        });
    }
    out
}

/// `a` brought within the record's bounds before it is sealed: whatever
/// names a thing with a character the record refuses is left out (a fix
/// line, and an auto-upgrade reason, has it replaced), the lists cut to
/// their counts, and then, while the record is still too long, teammate
/// spend (the smallest bill first), then the auto-upgrade reason, then where
/// its repositories are fetched from, then models, then directories, then sessions, then the clones gruntas made
/// (FL21), then repositories go: the oldest-released model, the directory
/// last on the list, the oldest session, the clone least recently used,
/// the repository last on the list; then the auto-upgrade state
/// (R-AUP-17), and the capacity only after all of them (R-ALLOC-1). Pure.
pub fn fit(a: &mut Announcement) {
    let clean = |s: &str| !s.chars().any(refused_in_name);
    a.version = a
        .version
        .chars()
        .map(|c| if refused_in_name(c) { ' ' } else { c })
        .collect();
    a.instances
        .retain(|i| clean(&i.name) && clean(&i.kind) && clean(&i.state));
    a.instances.truncate(MAX_INSTANCES);
    for i in &mut a.instances {
        i.fix = i.fix.as_ref().map(|f| {
            f.chars()
                .map(|c| if refused_in_name(c) { ' ' } else { c })
                .collect()
        });
        i.models.retain(|m| clean(m));
        i.models.truncate(MAX_MODELS);
        i.windows.retain(|w| clean(&w.window));
        i.windows.truncate(presence::MAX_WINDOWS);
        i.login = i
            .login
            .take()
            .filter(|l| clean(l) && l.len() <= presence::MAX_LOGIN);
    }
    a.directories.retain(|d| clean(d));
    a.directories.truncate(MAX_DIRECTORIES);
    a.sessions.retain(|s| clean(s));
    // Kept newest: the daemon lists them as it took them up.
    let over = a.sessions.len().saturating_sub(MAX_SESSIONS);
    a.sessions.drain(..over);
    // A title or project is cut to its bound, never dropped for its length.
    let cut = |s: &str| -> String {
        let s: String = s
            .chars()
            .map(|c| if refused_in_name(c) { ' ' } else { c })
            .collect();
        let mut end = s.len().min(presence::MAX_HELD_TEXT);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    };
    a.held.retain(|h| clean(&h.session));
    for h in &mut a.held {
        (h.title, h.project) = (cut(&h.title), cut(&h.project));
    }
    a.held.truncate(presence::MAX_HELD);
    a.repositories
        .retain(|r| clean(&r.directory) && clean(&r.origin));
    a.repositories.truncate(MAX_REPOSITORIES);
    a.cloned.retain(|o| clean(o));
    a.cloned.truncate(MAX_REPOSITORIES);
    a.cant_fetch.retain(|o| clean(o));
    a.cant_fetch.truncate(presence::MAX_FETCH_FROM);
    if let Some(f) = &mut a.fetch_from {
        f.urls.retain(|u| clean(u));
        f.urls.truncate(presence::MAX_FETCH_FROM);
        f.direct.truncate(presence::MAX_FETCH_FROM);
    }
    if let Some(u) = &mut a.auto_upgrade {
        u.reason = u.reason.as_ref().map(|r| {
            let r: String = r
                .chars()
                .map(|c| if refused_in_name(c) { ' ' } else { c })
                .collect();
            let mut end = r.len().min(presence::MAX_UPGRADE_REASON);
            while !r.is_char_boundary(end) {
                end -= 1;
            }
            r[..end].to_string()
        });
        u.staged = u.staged.take().filter(|v| clean(v));
    }
    if let Some(t) = &mut a.teammates {
        t.spend.retain(|s| {
            clean(&s.teammate) && clean(&s.name) && clean(&s.instance) && s.usd.is_finite()
        });
        // The largest bills are kept: the owner most needs them.
        t.spend.sort_by(|x, y| y.usd.total_cmp(&x.usd));
        t.spend.truncate(presence::MAX_SPEND);
    }
    let size = |a: &Announcement| serde_json::to_vec(a).map_or(usize::MAX, |j| j.len());
    while size(a) > MAX_JSON {
        // Teammate spend first, the smallest bill first (sorted above): it
        // is for show, where models, directories and sessions route work.
        let dropped = if let Some(t) = a.teammates.as_mut().filter(|t| !t.spend.is_empty()) {
            t.spend.pop().is_some()
        } else if let Some(u) = a.auto_upgrade.as_mut().filter(|u| u.reason.is_some()) {
            u.reason.take().is_some()
        } else if a.fetch_from.take().is_some() {
            // Read only as a machine joins (A15).
            true
        } else if a.held.pop().is_some() {
            // Naming across machines (Direction D5), the oldest first:
            // where the machines route work goes on without it.
            true
        } else if let Some(i) = a
            .instances
            .iter_mut()
            .filter(|i| !i.windows.is_empty())
            .max_by_key(|i| i.windows.len())
        {
            // Usage next, the oldest reading first: a hint for spending
            // spare tokens (FL18), where models route work.
            i.windows.pop().is_some()
        } else if let Some(i) = a
            .instances
            .iter_mut()
            .filter(|i| !i.models.is_empty())
            .max_by_key(|i| i.models.len())
        {
            i.models.pop().is_some()
        } else if a.directories.pop().is_some() {
            true
        } else if !a.sessions.is_empty() {
            a.sessions.remove(0);
            true
        } else {
            a.cloned.pop().is_some()
                || a.repositories.pop().is_some()
                || a.auto_upgrade.take().is_some()
                || a.capacity.take().is_some()
        };
        if !dropped {
            break;
        }
    }
}

/// How the publisher is told to end.
enum End {
    /// The supervisor stops: the announcement is taken down first.
    Clean,
    /// A test's crash: it ends with the announcement left to lapse.
    Crash,
    /// Not an end: the machine is about to sleep (`true`) or woke (FL10).
    /// Announced now, and told whether it was.
    Sleep(bool, Sender<bool>),
}

/// The publisher's place in the supervisor: whether its thread runs, and
/// how to stop it.
#[derive(Default)]
pub(crate) struct Publisher(Mutex<Run>);

#[derive(Default)]
struct Run {
    /// Its thread's: told how to end.
    stop: Option<Sender<End>>,
    /// Set as it is told to end, read by a tick under way.
    stopping: Arc<std::sync::atomic::AtomicBool>,
    /// Said (or dropped) as its thread ends.
    done: Option<Receiver<()>>,
    /// The registry refused this device as removed: never started again
    /// by this daemon.
    revoked: bool,
    /// The supervisor is stopping: nothing starts again.
    closed: bool,
    /// Its thread panicked: not started again by this daemon, which a
    /// re-arm every `auto::REARM_EVERY` would make a loop of.
    panicked: bool,
    /// The commands taken, kept across the publisher's runs.
    commands: Arc<Commands>,
}

impl Publisher {
    fn lock(&self) -> std::sync::MutexGuard<'_, Run> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Its thread started, when the owner gave it options and none runs.
    /// Its first tick decides whether it stays.
    pub(crate) fn ensure(me: &Arc<Publisher>, c: &Arc<Config>) {
        if c.announce.is_none() {
            return;
        }
        let mut run = me.lock();
        if run.stop.is_some() || run.revoked || run.closed || run.panicked {
            return;
        }
        let (stop, stop_rx) = std::sync::mpsc::channel();
        let (done_tx, done) = std::sync::mpsc::channel();
        let (me2, c, c2, commands) = (me.clone(), c.clone(), c.clone(), run.commands.clone());
        run.stopping = Arc::default();
        let stopping = run.stopping.clone();
        let ended = run.stopping.clone();
        let spawned = std::thread::Builder::new().name("gruntas-presence".into()).spawn(move || {
            let _done = done_tx;
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| publish(&c, &stop_rx, stopping, &commands)));
            if ran.is_err() {
                eprintln!("gruntas: this machine stopped announcing itself to your other devices until the server restarts: its publisher panicked");
            }
            // Ended by itself (revoked, sync off, a panic): what runs beside
            // it ends too.
            ended.store(true, std::sync::atomic::Ordering::SeqCst);
            let mut run = me2.lock();
            run.stop = None;
            run.revoked |= ran.as_ref().is_ok_and(|r| *r);
            run.panicked |= ran.is_err();
        });
        if spawned.is_ok() {
            run.stop = Some(stop);
            run.done = Some(done);
            // The assistant, on the machine it designates (the assistant's
            // D2): its own thread, ending with this publisher.
            super::chat::spawn(c2.clone(), run.stopping.clone());
            // Asleep said before the machine sleeps (FL10), on the daemon's.
            if c2.announce.as_ref().is_some_and(|o| o.awake) {
                let said = me.clone();
                let sleep = crate::awake::Sleep {
                    say: Box::new(move |asleep| {
                        said.sleeping(asleep, crate::awake::SAY_ASLEEP);
                    }),
                    delay: Box::new(|| {
                        crate::awake::spawn(&crate::awake::delay(std::process::id()))
                            .map(|p| Box::new(p) as Box<dyn Send>)
                    }),
                };
                crate::awake::watch(sleep, run.stopping.clone());
            }
            super::designated::spawn(c2, run.stopping.clone());
        }
    }

    /// Told to end: `Clean` takes the announcement down, `Crash` leaves it.
    /// Nothing starts again.
    fn end(&self, how: End) {
        let mut run = self.lock();
        run.closed = true;
        run.stopping
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(tx) = run.stop.take() {
            let _ = tx.send(how);
        }
    }

    /// Whether it may be started again now: `Some(true)` when no thread
    /// runs, `Some(false)` while one does, `None` once nothing ever starts
    /// it again (revoked, or the supervisor stopping).
    pub(crate) fn idle(&self) -> Option<bool> {
        let run = self.lock();
        (!run.revoked && !run.closed && !run.panicked).then_some(run.stop.is_none())
    }

    /// Waits up to `most` for its thread to end.
    pub(crate) fn wait(&self, most: Duration) {
        let done = self.lock().done.take();
        if let Some(done) = done {
            let _ = done.recv_timeout(most);
        }
    }

    /// Ends it as a crash would: the announcement is left to lapse.
    pub(crate) fn crash(&self) {
        self.end(End::Crash);
        self.wait(Duration::from_secs(5));
    }

    /// Ends it as a crash would, without waiting: the announcement left up,
    /// for the daemon coming back on a new release to replace (D16).
    pub(crate) fn leave_up(&self) {
        self.end(End::Crash);
    }

    /// Ends it, taking the announcement down, without waiting.
    pub(crate) fn drop_clean(&self) {
        self.end(End::Clean);
    }

    /// The machine is about to sleep (`asleep`), or woke (FL10): announced
    /// now, saying so, waiting up to `most` for it to be sent. Whether it
    /// was.
    pub fn sleeping(&self, asleep: bool, most: Duration) -> bool {
        let (said, heard) = std::sync::mpsc::channel();
        {
            let run = self.lock();
            let Some(tx) = run.stop.as_ref() else {
                return false;
            };
            if tx.send(End::Sleep(asleep, said)).is_err() {
                return false;
            }
        }
        heard.recv_timeout(most).unwrap_or(false)
    }
}

/// What a tick asks next.
enum Next {
    /// Another tick after this long.
    After(Duration),
    /// The thread ends; `true` when the device was refused as removed.
    Over(bool),
}

/// The publisher's state across ticks.
struct Ticks {
    /// Announced since the last take-down: one is owed on stop or off.
    published: bool,
    /// How many refreshes went out: the board is owed one with each.
    refreshes: u64,
    /// The error codes said since the last success.
    said: HashSet<String>,
    /// When the list was last read fresh.
    fresh_at: Option<Instant>,
    /// When the last read of the instances began, and the person's last
    /// change to them it knew of (`accountsChangedMs`).
    accounts_at: Option<(i64, Option<i64>)>,
    instances: Vec<AnnouncedInstance>,
    /// The instances that may be shared now (`sharing::shareable`), read
    /// with them: a mark on one that has since become a subscription
    /// shares nothing.
    shareable: Vec<String>,
    /// The build and agent slot pools, read with the instances.
    pools: Option<(crate::slots::Pool, crate::slots::Pool)>,
    /// What teammates spent here (R-CLU-24), read from the ledger with
    /// the instances, and published while the machine is shared.
    spend: Vec<presence::TeammateSpend>,
    /// The teammates' copies of the announcement (CL05).
    copies: TeamCopies,
    /// The backlog's release pass (FL20).
    release: super::release::Releaser,
    /// No call until then: the workspace has no paid plan.
    paused: Option<Instant>,
    daemon: Option<Daemon>,
    /// Set as the publisher is told to end, so a tick under way puts nothing.
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Quick refreshes after a delivered command (D8).
    responsive: Responsive,
    /// The processor load over the last six hours, kept across restarts (IC01).
    load: super::load::History,
    /// `Options::announced`.
    announced: Option<Arc<std::sync::atomic::AtomicI64>>,
    /// Where `server.json` is kept (`daemon::state`), for a publisher that
    /// keeps `announced`: each put, take-down and refusal recorded there
    /// (`note_state`).
    state: Option<std::path::PathBuf>,
    /// What was last recorded there, and when.
    recorded: Option<(String, Instant)>,
    /// The announcement is up: the feed's thread polls while it is.
    live: Arc<std::sync::atomic::AtomicBool>,
    /// Since when the machine says it is about to sleep (FL10), by the wall
    /// clock, which runs on through a sleep: none awake.
    asleep: Option<std::time::SystemTime>,
    /// What this machine can run (FL12), found on a thread of its own at
    /// start and every `features::EVERY`, so a slow probe never holds up an
    /// announcement.
    features: Arc<Mutex<Vec<String>>>,
    /// What this machine can be woken by and its subnets (FL23), found as
    /// its features are, every `wake::EVERY`.
    lan: Arc<Mutex<crate::wake::Lan>>,
    /// Where its trusted repositories are fetched from (A15), read with the
    /// instances: the outer none is never read.
    fetch_from: Option<Option<presence::FetchFrom>>,
}

impl Ticks {
    fn stopping(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The thread: a tick, then a wait for the next or for the end. Answers
/// whether the registry refused the device as removed.
fn publish(
    c: &Arc<Config>,
    stop: &Receiver<End>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    commands: &Arc<Commands>,
) -> bool {
    let Some(o) = c.announce.as_ref() else {
        return false;
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!(
            "gruntas: this machine cannot announce itself to your other devices: no async runtime for it"
        );
        return false;
    };
    let live: Arc<std::sync::atomic::AtomicBool> = Arc::default();
    // The commands sent this machine, taken over the registry's feed as
    // they are sent (D20); its own thread, ending with this one.
    super::feed::spawn(c.clone(), stopping.clone(), live.clone(), commands.clone());
    let found = features(&stopping);
    let lan = lan(&stopping, o.wire());
    // What a machine that added this one asked it to fetch (A15).
    if let Some(home) = c.gruntas_home.clone() {
        super::fetchable::spawn(home, stopping.clone());
    }
    let mut t = Ticks {
        published: false,
        refreshes: 0,
        said: HashSet::new(),
        fresh_at: None,
        accounts_at: None,
        instances: Vec::new(),
        shareable: Vec::new(),
        pools: None,
        spend: Vec::new(),
        copies: TeamCopies::default(),
        release: super::release::Releaser::default(),
        paused: None,
        daemon: None,
        stop: stopping,
        responsive: Responsive::default(),
        load: super::load::History::open(c.gruntas_home.as_deref(), jiff::Timestamp::now()),
        announced: o.announced.clone(),
        state: o.announced.as_ref().and(c.gruntas_home.clone()),
        recorded: None,
        live,
        asleep: None,
        features: found,
        lan,
        fetch_from: None,
    };
    let mut last: Option<Announcer> = None;
    // The status board (R-STA-5) is checked every `boards::POLL` between
    // refreshes, and owed with each.
    let mut board = Boards {
        due: boards::Coalescer::default(),
        said: HashSet::new(),
        upgrade: o.upgrade.clone(),
        statistics_id: boards::statistics_id(c.gruntas_home.as_deref())
            .unwrap_or_else(gruntas_client::status::statistics_id),
        store: {
            let publisher = super::status_store::Publisher::new(c.gruntas_home.clone());
            match &o.ledger {
                Some(pricer) => publisher.with_ledger(Box::new(super::ledger::FromStore {
                    pricer: pricer.clone(),
                })),
                None => publisher,
            }
        },
    };
    // The assistant's records (D3) are asked for with each refresh, and
    // downloaded only when they changed.
    let mut records = Records::default();
    // Rings (the Telegram spec, D7) are looked for and sent every
    // `Rings::EVERY`, whether this refresh was published or not: a registry
    // that is down delays them, and loses none.
    let mut rings = Rings::default();
    // The workspace's people list (the clusters spec, R-CLU-3, R-CLU-4):
    // started and re-signed, every `PeopleList::EVERY`.
    let mut people = PeopleList::default();
    // Machines joining the list are announced (R-ONB-32), looked for with
    // each refresh on the list it holds, which is read again every
    // `FRESH_EVERY`.
    let mut joins =
        super::joins::Watcher::new(c.gruntas_home.clone(), Box::new(super::introduce::desktop));
    let mut refresh_at = Instant::now();
    // Owed whether the announcement a coming sleep asked for went out (FL10).
    let mut owed: Option<Sender<bool>> = None;
    loop {
        if Instant::now() >= refresh_at {
            let refreshes = t.refreshes;
            match tick(c, o, &rt, &mut t, &mut last, commands) {
                Next::After(d) => refresh_at = Instant::now() + d,
                Next::Over(revoked) => return revoked,
            }
            if let Some(said) = owed.take() {
                let _ = said.send(t.refreshes != refreshes);
            }
            if t.refreshes != refreshes {
                board.due.refreshed();
                board.store.refreshed();
                if let Some(a) = &last {
                    records.refresh(c, a);
                    joins.look(&a.api, &a.keys, &a.chain, a.device);
                }
            }
        }
        if t.published
            && t.paused.is_none()
            && !t.stopping()
            && let Some(a) = &last
        {
            board.tick(&c.socket, a, t.load.samples());
        }
        if !t.stopping()
            && let Some(a) = &last
        {
            rings.tick(
                &c.socket,
                &c.sessions,
                c.gruntas_home.as_deref(),
                a,
                records
                    .keeper
                    .as_ref()
                    .and_then(|k| k.assistant())
                    .map(|o| &o.record),
            );
            people.tick(c.gruntas_home.as_deref(), a);
        }
        let wait = refresh_at
            .saturating_duration_since(Instant::now())
            .min(boards::POLL);
        // Told to stop during the tick: the word is on its way.
        let told = if t.stopping() {
            stop.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            stop.recv_timeout(wait)
        };
        match told {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(End::Sleep(asleep, said)) => {
                t.asleep = asleep.then(std::time::SystemTime::now);
                refresh_at = Instant::now();
                owed = Some(said);
            }
            Ok(End::Crash) => return false,
            Ok(End::Clean) | Err(RecvTimeoutError::Disconnected) => {
                take_down(&mut t, &last);
                return false;
            }
        }
    }
}

/// What this machine can run (FL12): found now on a thread of its own, and
/// again every `features::EVERY` until `stopping`.
fn features(stopping: &Arc<std::sync::atomic::AtomicBool>) -> Arc<Mutex<Vec<String>>> {
    let found: Arc<Mutex<Vec<String>>> = Arc::default();
    let (into, stop) = (found.clone(), stopping.clone());
    let _ = std::thread::Builder::new()
        .name("gruntas-features".into())
        .spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                let tags = crate::features::detect(&crate::features::System);
                *into.lock().unwrap_or_else(|e| e.into_inner()) = tags;
                let until = Instant::now() + crate::features::EVERY;
                while Instant::now() < until && !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    found
}

/// What this machine can be woken by (FL23): found now on a thread of its
/// own, and again every `wake::EVERY` until `stopping`.
fn lan(
    stopping: &Arc<std::sync::atomic::AtomicBool>,
    wire: Arc<dyn crate::wake::Wire>,
) -> Arc<Mutex<crate::wake::Lan>> {
    let found: Arc<Mutex<crate::wake::Lan>> = Arc::default();
    let (into, stop) = (found.clone(), stopping.clone());
    let _ = std::thread::Builder::new()
        .name("gruntas-lan".into())
        .spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                *into.lock().unwrap_or_else(|e| e.into_inner()) = crate::wake::detect(&*wire);
                let until = Instant::now() + crate::wake::EVERY;
                while Instant::now() < until && !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    found
}

/// One refresh: the policy and the setup read, the record gathered, sealed
/// and sent, and the commands its answer carries taken (`commands`).
fn tick(
    c: &Arc<Config>,
    o: &Options,
    rt: &tokio::runtime::Runtime,
    t: &mut Ticks,
    last: &mut Option<Announcer>,
    commands: &Arc<Commands>,
) -> Next {
    // A debug build's stand-in for a release whose server never announces
    // (D16's trial): silent, with nothing recorded, when it is this version.
    if cfg!(debug_assertions) && std::env::var(SILENT_VERSION).is_ok_and(|v| v == c.version) {
        return Next::After(o.every);
    }
    if t.paused.is_some_and(|until| Instant::now() < until) {
        read_accounts(c, o, t);
        return Next::After(o.every);
    }
    t.paused = None;
    // Off by the person's choice (`None`), or a policy that does not read
    // (`Some`): config.json, a `sync` setting or `GRUNTAS_AUTO` refused.
    let policy = match (c.policy)() {
        Ok(p) if p.on => (c.ready)().map(|()| p).map_err(|_| None),
        Ok(_) => Err(None),
        Err(e) => Err(Some(e)),
    };
    let policy = match policy {
        Ok(p) => p,
        // Not set up here: taken down, recorded, and the thread ends — a
        // machine that does not sync has none. The supervisor's re-arm
        // (`auto::REARM_EVERY`) starts it again once sync is set up, as a
        // bridge's checks passing does (D3).
        Err(_) if (c.ready)().is_err() => {
            take_down(t, last);
            note_state(t, crate::daemon::state::NOT_SET_UP, |s| {
                s.refused(
                    crate::daemon::state::NOT_SET_UP,
                    "this machine is not set up to sync yet",
                    jiff::Timestamp::now().as_millisecond(),
                )
            });
            return Next::Over(false);
        }
        // Set up, and off: taken down, and nothing sent until on again.
        Err(None) => {
            take_down(t, last);
            read_accounts(c, o, t);
            note_state(t, crate::daemon::state::SYNC_OFF, |s| {
                s.refused(
                    crate::daemon::state::SYNC_OFF,
                    "automatic sync is off here",
                    jiff::Timestamp::now().as_millisecond(),
                )
            });
            return Next::After(o.every);
        }
        // Set up, and its policy unreadable: taken down as off is, but a
        // fault, not the person's choice — recorded as why it is unseen.
        Err(Some(e)) => {
            take_down(t, last);
            read_accounts(c, o, t);
            return refused(c, o, t, &Refusal::new(CONFIG_INVALID, e));
        }
    };
    let fresh = t.fresh_at.is_none_or(|at| at.elapsed() >= FRESH_EVERY);
    if fresh {
        // Once a minute, whether it answers or not: a list that cannot be
        // read is not asked for again every tick.
        t.fresh_at = Some(Instant::now());
    }
    read_accounts(c, o, t);
    let a = match (o.keys)(fresh) {
        Ok(a) => a,
        Err(r) => return refused(c, o, t, &r),
    };
    let Some(me) = a.chain.devices().iter().find(|d| d.id() == a.device) else {
        return refused(
            c,
            o,
            t,
            &Refusal::new(
                "device_revoked",
                "this machine was removed from your machines",
            ),
        );
    };
    let Some(sessions) = daemon_sessions(c, rt, &mut t.daemon) else {
        // A daemon that has gone is not announced; one starting is soon.
        *last = Some(a);
        return Next::After(o.every.min(DAEMON_WAIT));
    };
    let directories = offered(c, o, &policy);
    let mut record = Announcement {
        device: a.device.to_string(),
        name: me.name.clone(),
        os: me.os.clone(),
        version: c.version.clone(),
        online_since_ms: o.online_since_ms,
        instances: t.instances.clone(),
        directories,
        sessions,
        capacity: None,
        repositories: Vec::new(),
        accepting: false,
        steer: Some(steer_of(&c.sessions)),
        form: form(),
        not_accepting_reason: None,
        assistant_record: gruntas_client::assistant::attributed::FORMAT,
        capabilities: vec![presence::STATE.into(), presence::WAKE.into()],
        teammates: None,
        auto_upgrade: None,
        ..Default::default()
    };
    let (builds, agents) = t
        .pools
        .get_or_insert_with(|| pools_of(&Registry::default()));
    let capacity = capacity(builds, agents, c.socket.parent());
    let (in_use, total) = processor_load(&capacity);
    t.load.record(jiff::Timestamp::now(), in_use, total);
    // A person at the keyboard keeps their reserve (FL14): offered less.
    let attended = crate::keyboard::attended(c.socket.parent());
    let capacity = if attended {
        crate::keyboard::reserved(capacity)
    } else {
        capacity
    };
    fill(&mut record, &policy, capacity, (o.on_battery)());
    record.attended = attended;
    // The clones gruntas made for tasks (FL21): warm for the next.
    record.cloned = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env)
        .map(|r| super::clones::origins(&r, MAX_REPOSITORIES))
        .unwrap_or_default();
    // What a task can book here, and what one of each repository needs
    // (FL16, FL17).
    if let Some(home) = c.gruntas_home.as_deref() {
        let booked = crate::sizes::booked(home, &crate::daemon::registry::alive);
        record.bookable_memory = record
            .capacity
            .map(|c| c.free_memory.saturating_sub(booked));
        let sizes = crate::sizes::sizes(home);
        record.task_sizes = record
            .repositories
            .iter()
            .filter_map(|r| {
                sizes
                    .get(&crate::sizes::task_kind(&r.origin))
                    .map(|s| (r.origin.clone(), *s))
            })
            .collect();
    }
    // About to sleep (FL10): said until it says it woke, or for `ASLEEP_FOR`
    // at most, should that word be missed.
    t.asleep = t
        .asleep
        .filter(|since| since.elapsed().is_ok_and(|d| d < ASLEEP_FOR));
    record.asleep = t.asleep.is_some();
    record.features = t.features.lock().unwrap_or_else(|e| e.into_inner()).clone();
    {
        let lan = t.lan.lock().unwrap_or_else(|e| e.into_inner());
        (record.wake, record.subnets) = (lan.wake.clone(), lan.subnets.clone());
    }
    record.auto_upgrade = o.upgrade.as_ref().map(super::upgrades::Source::read);
    if fresh || t.fetch_from.is_none() {
        let from = super::fetchable::offer(&record.directories, &gruntas_api::home::process_env);
        t.fetch_from = Some((!from.urls.is_empty()).then_some(from));
    }
    record.fetch_from = t.fetch_from.clone().flatten();
    record.cant_fetch = c
        .gruntas_home
        .as_deref()
        .and_then(super::fetchable::read)
        .map(|r| r.cant_fetch)
        .unwrap_or_default();
    record.teammates = c
        .gruntas_home
        .as_deref()
        .and_then(|home| teammates_offer(home, &a.chain.root(), &record, &t.shareable));
    if let Some(shared) = record.teammates.as_mut() {
        shared.spend = t.spend.clone();
    }
    // The sessions Direction started here, by title, for the person's
    // other machines to name (D5).
    record.held = super::direction::announced_held();
    fit(&mut record);
    // Direction's action reads this machine as it announces itself, and
    // is installed once it can (`direction::install_daemon`).
    super::direction::announced(&record);
    super::direction::install_daemon(c);
    // Told to stop while it gathered: nothing more is put, so the stop's
    // take-down is the last word.
    if t.stopping() {
        *last = Some(a);
        return Next::After(Duration::ZERO);
    }
    let sent = presence::seal(&record, &a.keys, a.chain.generation(), &a.device)
        .map_err(|e| Refusal::new("announcement_unsealed", e))
        .and_then(|sealed| {
            a.api
                .put_presence(&sealed, o.ttl)
                .map_err(|e| Refusal::from(&e))
        });
    if let Ok(put) = &sent
        && !put.commands.is_empty()
    {
        t.responsive.heard(Instant::now());
        // An add's order (the onboarding-link spec, D7) is its own seal,
        // judged and run by `add_link`; the rest are host commands.
        let at = c.gruntas_home.as_ref().map(|home| super::add_link::Adding {
            sessions: c.sessions.clone(),
            home: home.clone(),
        });
        let rest = super::add_link::route(
            put.commands.clone(),
            &a.device,
            &a.keys,
            &a.chain,
            o.introductions.as_ref(),
            at,
        );
        if !rest.is_empty() {
            Commands::take(commands, c, &a, &record.name, rest);
        }
    }
    // Lock mode and the approval floors learned with no order to judge, at
    // the first refresh and once a minute after (`add_link`).
    if let (Ok(_), Some(i), Some(home)) = (&sent, &o.introductions, &c.gruntas_home) {
        i.refresh_adds(super::add_link::Adding {
            sessions: c.sessions.clone(),
            home: home.clone(),
        });
    }
    if let (Ok(put), Some(i)) = (&sent, &o.introductions)
        && !put.pairing_requests.is_empty()
    {
        i.deliver(&put.pairing_requests);
    }
    if let (Ok(put), Some(i)) = (&sent, &o.introductions)
        && !put.pairing_codes.is_empty()
    {
        i.deliver_codes(&put.pairing_codes);
    }
    if let (Ok(put), Some(j)) = (&sent, &o.joins)
        && !put.join_requests.is_empty()
    {
        j.deliver(&put.join_requests);
    }
    // A shared machine's copy for its teammates (CL05), beside its own.
    if sent.is_ok()
        && let Some(home) = c.gruntas_home.as_deref()
    {
        t.copies.tick(home, &a, &record, o.ttl);
        // Spare tokens into backlog work (FL20), as this record says the
        // machine is.
        t.release.tick(home, &a, &record);
    }
    // The other machines as a new session is told of them (FL07), read
    // with the device list: once every `FRESH_EVERY`.
    if sent.is_ok()
        && fresh
        && let Some(dir) = c.socket.parent()
    {
        super::fleet_view::refresh(dir, &a);
    }
    *last = Some(a);
    match sent {
        Ok(_) => {
            if let Some(at) = &t.announced {
                at.store(
                    jiff::Timestamp::now().as_millisecond(),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            note_state(t, "up", |s| {
                s.announced_at(jiff::Timestamp::now().as_millisecond())
            });
            t.published = true;
            t.live.store(true, std::sync::atomic::Ordering::SeqCst);
            t.refreshes += 1;
            t.said.clear();
            Next::After(t.responsive.every(o.every, Instant::now()))
        }
        Err(r) => refused(c, o, t, &r),
    }
}

/// The build and agent slot pools of `registry`; where it names none (a
/// config that did not read), the defaults in this process's runtime directory.
fn pools_of(registry: &Registry) -> (crate::slots::Pool, crate::slots::Pool) {
    let env = gruntas_api::home::process_env;
    let runtime = crate::slots::runtime_dir(&env);
    let builds = registry.builds.pool.clone().unwrap_or_else(|| {
        crate::slots::Pool::new(
            runtime.clone(),
            crate::builds::POOL,
            (crate::builds::cores() / 4).max(1),
        )
    });
    let agents = registry.agents.clone().unwrap_or_else(|| {
        crate::slots::Pool::new(
            runtime,
            crate::children::AGENT_SLOTS,
            crate::children::max_host(),
        )
    });
    (builds, agents)
}

/// The sessions the daemon holds, asked over a background connection kept
/// across ticks; none when it does not answer.
/// This machine's `steer` setting as it announces it, for `gruntas
/// assistant on` to weigh (the assistant's D13).
fn steer_of(sessions: &Path) -> presence::Steer {
    match crate::steer::read(sessions) {
        crate::steer::Setting::Children => presence::Steer::Children,
        crate::steer::Setting::Attended => presence::Steer::Attended,
        crate::steer::Setting::Any => presence::Steer::Any,
    }
}

fn daemon_sessions(
    c: &Config,
    rt: &tokio::runtime::Runtime,
    daemon: &mut Option<Daemon>,
) -> Option<Vec<String>> {
    rt.block_on(async {
        if daemon.as_ref().is_none_or(Daemon::closed) {
            *daemon = Daemon::connect_as(&c.socket, Path::new("/"), &c.version, false, true)
                .await
                .ok();
        }
        // Its own process: an answer within seconds, or none this tick.
        let status = tokio::time::timeout(DAEMON_WAIT * 3, daemon.as_ref()?.status())
            .await
            .ok()
            .and_then(Result::ok);
        if status.is_none() {
            *daemon = None;
        }
        Some(status?.sessions.into_iter().map(|s| s.session_id).collect())
    })
}

/// The status board's publishing, beside the announcement's.
struct Boards {
    due: boards::Coalescer,
    /// The error codes said since the last publish.
    said: HashSet<String>,
    statistics_id: String,
    /// The sessions' records and the head in the central store (central
    /// state D3, D8), published beside the board for one release (D22).
    store: super::status_store::Publisher,
    /// Where the machine's auto-upgrade events are read from (R-AUP-18).
    upgrade: Option<super::upgrades::Source>,
}

impl Boards {
    /// One check of the board, beside the socket's registrations; a
    /// refusal said once per code in host.log.
    fn tick(&mut self, socket: &Path, a: &Announcer, load: &[gruntas_client::status::LoadSample]) {
        let upgrade = self
            .upgrade
            .as_ref()
            .and_then(super::upgrades::Source::seen);
        match boards::tick(
            &mut self.due,
            Some(&mut self.store),
            socket.parent().unwrap_or(Path::new("/")),
            a,
            &self.statistics_id,
            load,
            upgrade.as_ref(),
        ) {
            Ok(()) => {}
            Err((code, message)) => {
                if self.said.insert(code.clone()) {
                    eprintln!(
                        "gruntas: this machine could not publish its status board to your other devices: {message} ({code}); it tries again shortly"
                    );
                }
                return;
            }
        }
        self.said.clear();
    }
}

/// A shared machine's copies of its announcement for its teammates
/// (`teammates`, CL05): one per workspace it is shared in, sealed to the
/// devices of the people its pinned people list puts in a cluster with it,
/// who are read again every `EVERY`. A failure is said once in host.log.
#[derive(Default)]
struct TeamCopies {
    /// By workspace: when its people were read, their devices, and the
    /// list's time.
    to: std::collections::HashMap<String, (Instant, Vec<gruntas_client::e2e::DevicePublic>, u64)>,
    signing: Option<gruntas_client::e2e::SigningKey>,
    said: Option<String>,
}

impl TeamCopies {
    const EVERY: Duration = Duration::from_secs(10 * 60);

    fn tick(&mut self, home: &Path, a: &Announcer, record: &Announcement, ttl: u64) {
        let Some(offer) = &record.teammates else {
            self.to.clear();
            return;
        };
        if let Err(e) = self.publish(home, a, record, offer, ttl) {
            if self.said.as_deref() != Some(e.as_str()) {
                eprintln!("gruntas: this machine could not tell its teammates it is shared: {e}");
                self.said = Some(e);
            }
        } else {
            self.said = None;
        }
    }

    fn publish(
        &mut self,
        home: &Path,
        a: &Announcer,
        record: &Announcement,
        offer: &presence::Teammates,
        ttl: u64,
    ) -> Result<(), String> {
        if self.signing.is_none() {
            self.signing = Some(gruntas_client::keystore::Keystore::new(home).signing_key()?);
        }
        let signing = self.signing.as_ref().expect("just read");
        let mut workspaces: Vec<&str> = offer
            .clusters
            .iter()
            .map(|c| c.workspace.as_str())
            .collect();
        workspaces.sort_unstable();
        workspaces.dedup();
        self.to.retain(|ws, _| workspaces.contains(&ws.as_str()));
        let mut failed = None;
        for ws in workspaces {
            if self
                .to
                .get(ws)
                .is_none_or(|(at, _, _)| at.elapsed() >= Self::EVERY)
            {
                let key = a.api.verify_key().map_err(|e| words(&e))?;
                let me = super::people::Me {
                    api: &a.api,
                    chain: &a.chain,
                    epoch: 0,
                    device: a.device,
                    signing,
                    keys: &a.keys,
                    user: key.user_id,
                    name: String::new(),
                    home,
                };
                let read = match super::people::read(&me, ws) {
                    Ok(super::people::State::Pinned(l)) => (
                        super::team::recipients(&a.api, home, &l, &a.chain.root(), &offer.clusters),
                        l.time(),
                    ),
                    Ok(_) => (Vec::new(), 0),
                    Err(e) => {
                        failed.get_or_insert(e.message);
                        continue;
                    }
                };
                self.to
                    .insert(ws.to_string(), (Instant::now(), read.0, read.1));
            }
            let (_, to, at) = &self.to[ws];
            let Some(mut copy) = record.for_teammates(*at).filter(|_| !to.is_empty()) else {
                continue;
            };
            // This workspace's clusters alone: teammates here learn nothing
            // of the machine's other workspaces.
            if let Some(t) = copy.teammates.as_mut() {
                t.clusters.retain(|c| c.workspace == ws);
            }
            // One workspace failing doesn't keep the others' copies back.
            if let Err(e) = super::team::publish(&a.api, ws, &copy, &a.device, signing, to, ttl) {
                failed.get_or_insert(e);
            }
        }
        failed.map_or(Ok(()), Err)
    }
}

/// The workspace's people list as this machine keeps it (`people::keep`):
/// at most once every `EVERY`, a failure said once in host.log.
#[derive(Default)]
struct PeopleList {
    at: Option<Instant>,
    said: Option<String>,
}

impl PeopleList {
    /// Well inside the 3 days an admin's device re-signs within.
    const EVERY: Duration = Duration::from_secs(60 * 60);

    fn tick(&mut self, home: Option<&Path>, a: &Announcer) {
        let Some(home) = home else { return };
        if self.at.is_some_and(|at| at.elapsed() < Self::EVERY) {
            return;
        }
        self.at = Some(Instant::now());
        let now = jiff::Timestamp::now().as_second().max(0) as u64;
        match super::people::keep(home, &a.api, &a.chain, &a.keys, a.device, now) {
            Ok(_) => self.said = None,
            Err(e) => {
                if self.said.replace(e.to_string()).is_none() {
                    eprintln!(
                        "gruntas: this machine could not keep your workspace's people list: {e}"
                    );
                }
            }
        }
    }
}

/// This machine's rings (`rings`): looked for and sent on this thread.
#[derive(Default)]
struct Rings {
    at: Option<Instant>,
    /// The failure said since the last send that went.
    said: Option<String>,
    /// The failure to keep rings said since the last look that kept them.
    unkept: Option<String>,
    /// The failure to tell the chat what a messaged session did, said
    /// since the last time it went.
    follow_said: Option<String>,
    /// When the person's machine names were last refreshed.
    names_at: Option<Instant>,
    /// The person, once the registry said who (a client is built afresh
    /// each refresh, so its own cache does not last), and this machine's
    /// names as they last read.
    person: Option<String>,
    named: Option<(String, String)>,
}

impl Rings {
    const EVERY: Duration = Duration::from_secs(5);
    /// How often the machine names are refreshed from the registry, kept
    /// in gruntas's home for every surface on this machine (R-NAME-4).
    const NAMES_EVERY: Duration = Duration::from_secs(60);

    /// This machine's name as its rings and chat messages say it (the
    /// machine names spec, R-NAME-4): its handle when the person chose a
    /// name, else its Tailscale default or chain name; and that name with
    /// the handle beside it. Read again, the names refreshed from the
    /// registry and this machine's Tailscale asked, once every
    /// `NAMES_EVERY` at most; nothing is read in between.
    /// A change a browser made to this machine's names, found by the
    /// refresh, is rung from `dir` (`renames::ring_browser`).
    fn names(
        &mut self,
        dir: &Path,
        home: Option<&Path>,
        a: &Announcer,
        chain_name: &str,
    ) -> (String, String) {
        let Some(home) = home else {
            return (chain_name.to_string(), chain_name.to_string());
        };
        if self
            .names_at
            .is_none_or(|at| at.elapsed() >= Self::NAMES_EVERY)
        {
            self.names_at = Some(Instant::now());
            if self.person.is_none() {
                self.person = a.api.user_id().ok();
            }
            if let Some(user) = &self.person {
                let current = super::machine_names::current(
                    &super::records::Registry(&a.api),
                    user,
                    &a.keys,
                    &a.chain,
                    home,
                );
                let env = |k: &str| std::env::var(k).unwrap_or_default();
                let status = super::tailscale::status(&super::tailscale::socket(&env))
                    .ok()
                    .filter(super::tailscale::Status::running);
                let me = a.device.to_string();
                let named =
                    super::machine_names::Named::kept(home, user, &a.chain, &me, status.as_ref());
                if let (Some(held), Some(m)) = (
                    &current.held,
                    named.machines.iter().find(|m| m.device == me),
                ) {
                    super::renames::ring_browser(dir, m, &held.names, jiff::Timestamp::now());
                }
                self.named = named.view(&me).map(|v| {
                    (
                        if v.chosen {
                            v.typed().to_string()
                        } else {
                            v.name.clone()
                        },
                        super::machine_names::label(&v),
                    )
                });
            }
        }
        self.named
            .clone()
            .unwrap_or_else(|| (chain_name.to_string(), chain_name.to_string()))
    }

    /// This machine's events looked at and its waiting rings sent, at most
    /// once every `EVERY`; a failure said once in host.log.
    fn tick(
        &mut self,
        socket: &Path,
        sessions: &Path,
        home: Option<&Path>,
        a: &Announcer,
        record: Option<&gruntas_client::assistant::AssistantRecord>,
    ) {
        if self.at.is_some_and(|at| at.elapsed() < Self::EVERY) {
            return;
        }
        self.at = Some(Instant::now());
        let dir = socket.parent().unwrap_or(Path::new("/"));
        let now = jiff::Timestamp::now();
        let tasks = boards::board(dir, &a.device).tasks;
        match super::rings::observe(
            dir,
            &tasks,
            record,
            &a.device,
            super::remote::permission_prompts(sessions) == "allow",
            now,
        ) {
            Ok(()) => self.unkept = None,
            Err(e) => {
                if self.unkept.replace(e.to_string()).is_none() {
                    eprintln!("gruntas: this machine's rings could not be kept: {e}");
                }
            }
        }
        let chain_name = a
            .chain
            .devices()
            .iter()
            .find(|d| d.id() == a.device)
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let (name, shown) = self.names(dir, home, a, &chain_name);
        // What the sessions the person messaged from the chat did since
        // (D12), said in the chat; a failure said once, as a ring's is.
        let lists = crate::daemon::lists::Store::read(dir, now).ok();
        let said = super::follow::observe(dir, &shown, &tasks, lists.as_ref(), now)
            .map_err(|e| e.to_string())
            .and_then(|()| super::follow::flush(dir, a.api.as_ref(), now));
        match said {
            Ok(()) => self.follow_said = None,
            Err(e) => {
                if self.follow_said.replace(e.clone()).is_none() {
                    eprintln!(
                        "gruntas: this machine could not tell your chat yet: {e}; it tries again shortly, for up to a day"
                    );
                }
            }
        }
        match super::rings::flush(dir, a.api.as_ref(), &name, &a.device, now) {
            Ok(()) => self.said = None,
            Err(e) => {
                if self.said.replace(e.clone()).is_none() {
                    eprintln!(
                        "gruntas: this machine could not ring your phone yet: {e}; it tries again shortly, for up to a day"
                    );
                }
            }
        }
    }
}

/// The assistant's records as this machine keeps them (`records`).
#[derive(Default)]
struct Records {
    keeper: Option<super::records::Keeper>,
    /// The person, as the registry names them: asked once (a client is
    /// built afresh each refresh, and would ask each time).
    person: Option<String>,
    /// The registry's error codes said since the last read that went.
    said: HashSet<String>,
    /// When they were last asked for: at most once every `EVERY`, the
    /// quick refreshes after a command (`Responsive`) included.
    at: Option<Instant>,
}

impl Records {
    /// Both records read past the revisions held; a refused record said in
    /// host.log (once per revision, as it is fetched once), a failed call
    /// once per code.
    fn refresh(&mut self, c: &Config, a: &Announcer) {
        if self.at.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        self.at = Some(Instant::now());
        let keeper = match &mut self.keeper {
            Some(k) if k.device() == a.device => k,
            k => {
                self.person = None;
                k.insert(super::records::Keeper::new(
                    a.device,
                    c.gruntas_home.clone(),
                ))
            }
        };
        if self.person.is_none() {
            self.person = a.api.user_id().ok();
        }
        let Some(person) = &self.person else {
            // Whose records are unknown: the status line shows none.
            if let Some(dir) = c.socket.parent() {
                crate::assistant::status::keep(dir, None, jiff::Timestamp::now());
            }
            return;
        };
        let problems = keeper.refresh(
            &super::records::Registry(&a.api),
            &super::records::Reader {
                person,
                keys: &a.keys,
                chain: &a.chain,
            },
        );
        // The status line's segment, kept for the plugin to read (D15).
        if let Some(dir) = c.socket.parent() {
            let segment = crate::assistant::status::segment(
                keeper.assistant().map(|o| &o.record),
                keeper.notebook().map(|o| &o.record),
            );
            crate::assistant::status::keep(dir, segment.as_ref(), jiff::Timestamp::now());
        }
        if problems
            .iter()
            .all(|p| matches!(p, super::records::Problem::Refused { .. }))
        {
            self.said.clear();
        }
        for p in problems {
            if matches!(p, super::records::Problem::Refused { .. }) || self.said.insert(p.code()) {
                eprintln!("gruntas: this machine did not take the assistant's records: {p}");
            }
        }
    }
}

/// The announcement taken down, if one is up.
fn take_down(t: &mut Ticks, last: &Option<Announcer>) {
    t.live.store(false, std::sync::atomic::Ordering::SeqCst);
    if let Some(at) = &t.announced {
        at.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    // Recorded when something was up: a tick that finds sync off records
    // that, and not this again each time.
    if t.published {
        note_state(t, "down", |s| s.taken_down());
    }
    if let (true, Some(a)) = (std::mem::take(&mut t.published), last) {
        let _ = a.api.delete_presence();
    }
}

/// `server.json` changed as `what` says (`up`, `down` or a refusal's code),
/// written only when that changes, or, while up, once every `EVERY` at most:
/// its readers count a put fresh for `TTL`, and a quick refresh every 2 s
/// (`RESPONSIVE_EVERY`) is no reason to write each.
fn note_state(t: &mut Ticks, what: &str, f: impl FnOnce(&mut crate::daemon::state::ServerState)) {
    let Some(home) = &t.state else { return };
    let due = match &t.recorded {
        Some((said, at)) if said == what => what == "up" && at.elapsed() >= EVERY,
        _ => true,
    };
    if due {
        crate::daemon::state::note(home, f);
        t.recorded = Some((what.to_string(), Instant::now()));
    }
}

/// This machine's instances read again, once every `FRESH_EVERY` and at
/// once when the person changed an account, and recorded in `server.json`
/// for the commands here (A14). Announced or not: paused, with sync off or
/// with the registry down, the commands still ask the server.
fn read_accounts(c: &Config, o: &Options, t: &mut Ticks) {
    let changed = t
        .state
        .as_deref()
        .and_then(crate::daemon::state::read)
        .and_then(|s| s.accounts_changed_ms);
    let began = jiff::Timestamp::now().as_millisecond();
    let again = t.accounts_at.is_some_and(|(_, knew)| knew != changed);
    // By the wall clock, as `accounts_seen` is: a read before a sleep is old.
    let fresh = t
        .accounts_at
        .is_some_and(|(at, _)| (0..FRESH_EVERY.as_millis() as i64).contains(&(began - at)));
    if !again && fresh && !t.instances.is_empty() {
        return;
    }
    if again {
        // A "signed in" believed for a minute may be of the login that changed.
        t.instances
            .iter()
            .for_each(|i| crate::readiness::forget(&i.name));
    }
    t.accounts_at = Some((began, changed));
    let (registry, reports) = (o.instances)();
    t.instances = instances(&registry, &reports, (o.catalog)().as_deref());
    // Before they are recorded, which says whether each is at its limit (A15).
    if let Some(home) = c.gruntas_home.as_deref() {
        with_usage(
            &mut t.instances,
            &crate::usage::Usage::in_home(home).read(),
            jiff::Timestamp::now().as_millisecond(),
        );
    }
    if let Some(home) = &t.state {
        let of = |name: &str| {
            registry
                .instances
                .get(name)?
                .backend
                .as_ref()?
                .home
                .as_ref()
                .map(|h| h.display().to_string())
        };
        let accounts = t
            .instances
            .iter()
            .map(|i| crate::daemon::state::Account {
                name: i.name.clone(),
                ready: i.ready,
                state: i.state.clone(),
                kind: i.kind.clone(),
                limited: i.limited(began),
                home: of(&i.name),
            })
            .collect();
        crate::daemon::state::note(home, |s| s.accounts_read(accounts, began, changed));
    }
    t.shareable = registry
        .instances
        .values()
        .filter(|i| super::sharing::shareable(i).is_ok())
        .map(|i| i.name.clone())
        .collect();
    t.pools = Some(pools_of(&registry));
    t.spend = c
        .gruntas_home
        .as_deref()
        .and_then(|home| crate::spend::read(home).ok())
        .map(|turns| crate::spend::totals(&turns))
        .unwrap_or_default();
}

/// The codes that say this device may no longer act for the person: the
/// registry's refusal of a removed device, and the device list's own words
/// for a removal or a list started over.
const REVOKED: [&str; 3] = ["device_revoked", "device_removed", "device_list_reset"];

/// How long a key the registry refuses (`unauthorized`) is left before it
/// is tried again: a key revoked with its device, or one rotated, which a
/// `gruntas login` mends with no restart.
pub const UNAUTHORIZED_PAUSE: Duration = Duration::from_secs(5 * 60);

/// A registry error in a person's words: its message, and its fix.
pub fn words(e: &gruntas_api::Error) -> String {
    let message = e
        .body
        .get("message")
        .and_then(|m| m.as_str())
        .unwrap_or_default();
    match (message, e.fix()) {
        ("", f) if f.is_empty() => format!("the registry answered {}", e.status),
        (m, f) if f.is_empty() => m.to_string(),
        ("", f) => f,
        // A fix that is the registry's message whole, said once.
        (m, f) if m == f => f,
        (m, f) => format!("{}. {f}", m.trim_end_matches('.')),
    }
}

/// The automatic-sync policy could not be read: config.json, a `sync`
/// setting, or `GRUNTAS_AUTO`.
const CONFIG_INVALID: &str = "config_invalid";

/// A refusal: said once per code, and what comes next for it.
fn refused(c: &Config, o: &Options, t: &mut Ticks, r: &Refusal) -> Next {
    let (code, message) = (r.code.as_str(), r.message.as_str());
    let next = match code {
        "sync_requires_paid_plan" => {
            t.paused = Some(Instant::now() + c.paid_pause);
            Next::After(o.every)
        }
        "unauthorized" => {
            t.paused = Some(Instant::now() + UNAUTHORIZED_PAUSE);
            Next::After(o.every)
        }
        // This device is off the list, or its key with it: it has nothing
        // to announce as until the daemon starts again.
        c if REVOKED.contains(&c) => Next::Over(true),
        _ => Next::After(o.every),
    };
    note_state(t, code, |s| {
        s.refused(code, message, jiff::Timestamp::now().as_millisecond());
        if let Some(e) = s.last_error.as_mut() {
            e.retryable = r.retryable;
        }
    });
    if t.said.insert(code.to_string()) {
        let then = match next {
            Next::Over(_) => "it stops announcing until the host daemon starts again".to_string(),
            _ if code == "sync_requires_paid_plan" => "it tries again in an hour".to_string(),
            _ if code == "unauthorized" => "it tries again in five minutes".to_string(),
            _ => "it tries again shortly".to_string(),
        };
        eprintln!(
            "gruntas: this machine could not announce itself to your other devices: {message} ({code}); {then}"
        );
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-ONB2-8, D16: a refusal says the registry was busy or down by its
    /// HTTP status (or its own `retryable`), whatever code its body names,
    /// and `server.json` keeps it, so a trial is not failed for it; one of
    /// gruntas's own, or a 4xx, is not.
    #[test]
    fn r_onb2_8_a_refusal_says_whether_the_registry_was_busy_or_down() {
        let error = |status: u16, code: &str| gruntas_api::Error {
            status,
            body: [("error".to_string(), serde_json::json!(code))]
                .into_iter()
                .collect(),
        };
        for (status, code, retryable) in [
            (500, "internal_server_error", true),
            (429, "rate_limited", true),
            (503, "http_503", true),
            (400, "invalid_presence", false),
            (401, "unauthorized", false),
        ] {
            let r = Refusal::from(&error(status, code));
            assert_eq!((r.code.as_str(), r.retryable), (code, retryable));
        }
        assert!(!Refusal::new(NOT_SET_UP_FOR_TEST, "x").retryable);
        let mut s = crate::daemon::state::ServerState::default();
        s.refused("internal_server_error", "the registry failed", 1);
        s.last_error.as_mut().unwrap().retryable = true;
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["lastError"]["retryable"], true);
        s.refused("invalid_presence", "no", 2);
        assert!(
            serde_json::to_value(&s).unwrap()["lastError"]
                .get("retryable")
                .is_none(),
            "written only when true"
        );
    }

    const NOT_SET_UP_FOR_TEST: &str = crate::daemon::state::NOT_SET_UP;

    #[test]
    fn the_os_names_a_form_or_none() {
        use presence::Form::{Desktop, Laptop, Mini};
        assert_eq!(
            [3, 9, 10, 31, 35, 17, 1, 0].map(form_of_chassis),
            [
                Some(Desktop),
                Some(Laptop),
                Some(Laptop),
                Some(Laptop),
                Some(Mini),
                None,
                None,
                None
            ]
        );
        assert_eq!(
            [
                "Macmini9,1",
                "MacBookPro18,1",
                "MacBookAir10,1",
                "iMac21,1",
                "MacPro7,1",
                "Mac14,3",
                ""
            ]
            .map(form_of_mac_model),
            [
                Some(Mini),
                Some(Laptop),
                Some(Laptop),
                Some(Desktop),
                Some(Desktop),
                None,
                None
            ]
        );
        assert_eq!(
            ["Mac mini", "MacBook Pro", "Mac Studio", "iMac", "Something"].map(form_of_mac_name),
            [Some(Mini), Some(Laptop), Some(Desktop), Some(Desktop), None]
        );
    }

    /// W1 D8: a machine's sessions in its daemon's directory, registered
    /// and saved as the daemon keeps them.
    fn daemon_with(dir: &Path, sessions: &[(&str, Option<u32>, bool)]) {
        use crate::protocol::{Activity, PluginHarness, Registration};
        let (mut tasks, mut registry) = (
            crate::daemon::tasks::Tasks::default(),
            crate::daemon::registry::Registry::default(),
        );
        let now = crate::daemon::tasks::now();
        for (id, pid, ready) in sessions {
            let r = Activity::Register(Registration {
                session_id: (*id).into(),
                harness: PluginHarness::Claude,
                harness_pid: *pid,
                config_home: None,
                cwd: None,
                repository: None,
                transcript_path: None,
                attendance: None,
            });
            tasks.apply(&r, &now);
            registry.apply(&r);
            // Its first prompt: no longer waiting at its start.
            tasks.apply(
                &Activity::Active {
                    session_id: (*id).into(),
                },
                &now,
            );
            if *ready {
                tasks.apply(
                    &Activity::TurnEnd {
                        session_id: (*id).into(),
                    },
                    &now,
                );
                tasks.turn_end(id, false, &now);
            }
        }
        std::fs::create_dir_all(dir).unwrap();
        tasks.save(dir).unwrap();
        registry.save(dir).unwrap();
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("gruntas-w1-slots-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// W1-03: three live working sessions, one ready, and one task gruntas
    /// started that registers too count 4 in use; a session gone drops it.
    #[test]
    fn w1_03_slots_count_working_sessions_once_each() {
        let d = scratch("count");
        let (builds, agents) = (
            crate::slots::Pool::new(d.join("run"), "builds", 2),
            crate::slots::Pool::new(d.join("run"), "agents", 8),
        );
        // The delegated task's slot, held by this process as the daemon
        // holds it, and named for its session; the daemon is the ancestor
        // of every session it starts, the other two among them.
        let slot = agents.try_take_for_session().unwrap().unwrap();
        // Named as `Following` names it: the harness's own session id, the
        // one its hooks register under.
        slot.name(Some("delegated"));
        let me = std::process::id();
        let gone = 0x7fff_fff0;
        daemon_with(
            &d.join("daemon"),
            &[
                ("w1", Some(gone), false),
                ("w2", None, false),
                ("w3", Some(me), false),
                ("ready", Some(gone + 2), true),
                ("delegated", Some(me), false),
            ],
        );
        assert_eq!(
            capacity(&builds, &agents, Some(&d.join("daemon")))
                .agent_slots
                .in_use,
            4
        );
        // A harness exits: the daemon marks it so, and the next read drops it.
        let dir = d.join("daemon");
        let mut tasks = crate::daemon::tasks::Tasks::read(&dir);
        tasks.vanished(|id| id != "w1", &crate::daemon::tasks::now());
        tasks.save(&dir).unwrap();
        assert_eq!(capacity(&builds, &agents, Some(&dir)).agent_slots.in_use, 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn w1_03_a_session_under_a_slots_holder_is_the_slots() {
        let parent = |p: u32| match p {
            30 => Some(20),
            20 => Some(10),
            _ => None,
        };
        use crate::slots::Holder;
        let working = vec![
            ("a".to_string(), Some(30)),
            ("b".to_string(), Some(40)),
            ("b".to_string(), Some(40)),
            ("c".to_string(), None),
            ("d".to_string(), Some(30)),
        ];
        let run = Holder {
            pid: 10,
            session: None,
            named: false,
        };
        let host = Holder {
            pid: 20,
            session: Some("d".into()),
            named: true,
        };
        assert_eq!(
            crate::board::unslotted(&working, &[run], &parent),
            2,
            "a and d are under `gruntas run`'s holder; b counts once"
        );
        assert_eq!(
            crate::board::unslotted(&working, std::slice::from_ref(&host), &parent),
            3,
            "the daemon's slot is d's alone, not its descendants'"
        );
        let pending = Holder {
            pid: 20,
            session: None,
            named: true,
        };
        assert_eq!(
            crate::board::unslotted(&working, &[pending], &|_| panic!(
                "no walk without a holder to find"
            )),
            4
        );
    }

    /// W1-03: a machine full of working interactive sessions is not picked
    /// for delegated work, one full of ready sessions is; and teammates
    /// are offered no more room than the machine has.
    #[test]
    fn w1_03_working_sessions_fill_a_machine_ready_ones_do_not() {
        let d = scratch("full");
        let (builds, agents) = (
            crate::slots::Pool::new(d.join("run"), "builds", 2),
            crate::slots::Pool::new(d.join("run"), "agents", 3),
        );
        let gone = 0x7fff_ff00;
        daemon_with(
            &d.join("working"),
            &[
                ("a", Some(gone), false),
                ("b", Some(gone + 1), false),
                ("c", Some(gone + 2), false),
            ],
        );
        daemon_with(
            &d.join("ready"),
            &[
                ("a", Some(gone), true),
                ("b", Some(gone + 1), true),
                ("c", Some(gone + 2), true),
            ],
        );
        let full = capacity(&builds, &agents, Some(&d.join("working")));
        let parked = capacity(&builds, &agents, Some(&d.join("ready")));
        let busy = |c: &presence::Capacity| {
            super::super::placement::busy(&presence::Capacity {
                load_1m: 0.0,
                free_memory: u64::MAX,
                ..*c
            })
        };
        assert_eq!(busy(&full).as_deref(), Some("3 of 3 agent slots in use"));
        assert_eq!(busy(&parked), None);
        let mut offer = presence::Teammates {
            owner: String::new(),
            clusters: Vec::new(),
            shareable: Vec::new(),
            slots: presence::Slots {
                in_use: 0,
                total: 2,
            },
            spend: Vec::new(),
            people_list_at: 0,
        };
        limit_offer(&mut offer, Some(&full));
        assert_eq!(
            offer.slots,
            presence::Slots {
                in_use: 2,
                total: 2
            },
            "no room offered on a full machine"
        );
        let mut offer = presence::Teammates {
            slots: presence::Slots {
                in_use: 0,
                total: 2,
            },
            ..offer
        };
        limit_offer(&mut offer, Some(&parked));
        assert_eq!(
            offer.slots,
            presence::Slots {
                in_use: 0,
                total: 2
            }
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn record() -> Announcement {
        Announcement {
            device: "d".into(),
            name: "n".into(),
            os: "linux".into(),
            version: "1\n".into(),
            online_since_ms: 0,
            instances: Vec::new(),
            directories: Vec::new(),
            sessions: Vec::new(),
            capacity: None,
            repositories: Vec::new(),
            accepting: false,
            steer: None,
            form: None,
            not_accepting_reason: None,
            assistant_record: 0,
            capabilities: Vec::new(),
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        }
    }

    fn instance(name: &str, models: usize) -> AnnouncedInstance {
        AnnouncedInstance {
            name: name.into(),
            kind: "anthropic-api".into(),
            ready: true,
            state: "ready".into(),
            fix: Some("a\u{202e}b".into()),
            models: (0..models).map(|i| format!("model-{i:03}")).collect(),
            limit: None,
            login: None,
            windows: Vec::new(),
        }
    }

    /// GA01 (D8): a host that was delivered a command refreshes every 2 s
    /// for the next 2 minutes.
    #[test]
    fn ga01_a_host_sent_a_command_refreshes_every_2_s_for_2_minutes() {
        let (t0, every) = (Instant::now(), EVERY);
        let mut r = Responsive::default();
        assert_eq!(r.every(every, t0), every, "no command yet: the usual 10 s");
        r.heard(t0);
        assert_eq!(r.every(every, t0), Duration::from_secs(2));
        assert_eq!(
            r.every(every, t0 + Duration::from_secs(119)),
            Duration::from_secs(2)
        );
        assert_eq!(
            r.every(every, t0 + Duration::from_secs(120)),
            every,
            "two minutes on: back to 10 s"
        );
        r.heard(t0 + Duration::from_secs(100));
        assert_eq!(
            r.every(every, t0 + Duration::from_secs(200)),
            Duration::from_secs(2),
            "another command keeps it quick"
        );
        assert_eq!(
            r.every(Duration::from_millis(50), t0 + Duration::from_secs(200)),
            Duration::from_millis(50),
            "never slower than asked"
        );
    }

    /// R-HOST-3: the record is brought within its bounds before it is
    /// sealed — a name the record would refuse left out, models first,
    /// then directories, then the oldest sessions — and so always seals.
    #[test]
    fn r_host_3_an_announcement_is_trimmed_to_its_bounds_models_first() {
        let mut a = record();
        a.instances = vec![instance("anthropic", 40), instance("bad\nname", 1)];
        a.directories = (0..100)
            .map(|i| format!("/work/{}/{i}", "d".repeat(150)))
            .chain(["/evil\u{202e}".into()])
            .collect();
        a.sessions = (0..300).map(|i| format!("{i:036}")).collect();
        fit(&mut a);
        a.check().unwrap();
        assert_eq!(a.version, "1 ");
        assert_eq!(
            a.instances.len(),
            1,
            "the instance whose name is refused is left out"
        );
        assert_eq!(a.instances[0].fix.as_deref(), Some("a b"));
        assert!(
            a.instances[0].models.is_empty(),
            "models go first: {:?}",
            a.instances[0].models
        );
        assert!(
            a.directories.len() < MAX_DIRECTORIES
                && a.directories.iter().all(|d| d.starts_with("/work/")),
            "then directories"
        );
        assert_eq!(a.sessions.len(), MAX_SESSIONS, "sessions are not reached");
        assert_eq!(
            a.sessions[0],
            format!("{:036}", 300 - MAX_SESSIONS),
            "the oldest went to the count"
        );

        let mut small = record();
        small.instances = vec![instance("anthropic", 3)];
        small.directories = vec!["/work/a".into()];
        fit(&mut small);
        assert_eq!(
            (small.instances[0].models.len(), small.directories.len()),
            (3, 1),
            "a record within its bounds keeps everything"
        );
    }

    /// FL18: windows past their bound are cut to it, and a record over its
    /// size loses usage windows, the oldest first, before any model.
    #[test]
    fn fl18_usage_windows_go_before_models() {
        use gruntas_client::presence::AnnouncedWindow;
        let w = |i: i64| AnnouncedWindow {
            window: format!("window_{i}_{}", "w".repeat(40)),
            status: crate::protocol::LimitState::Allowed,
            used_percent: Some(1.0),
            resets_at_ms: Some(i),
            seen_at_ms: i,
        };
        let mut a = record();
        a.instances = (0..MAX_INSTANCES)
            .map(|i| AnnouncedInstance {
                windows: (0..6).map(w).collect(),
                ..instance(&format!("i{i}"), 2)
            })
            .collect();
        fit(&mut a);
        a.check().unwrap();
        assert!(
            a.instances.iter().all(|i| i.models.len() == 2),
            "no model went"
        );
        assert!(
            a.instances.iter().all(
                |i| i.windows.len() < presence::MAX_WINDOWS && i.windows.first() == Some(&w(0))
            ),
            "the newest windows stay"
        );
    }

    /// R-CLU-24: teammate spend is cut to its count keeping the largest
    /// bills, and is the first to go when the record is too long — before
    /// the models that route work.
    #[test]
    fn r_clu_24_teammate_spend_keeps_the_largest_bills_and_goes_before_models() {
        let row = |i: usize| presence::TeammateSpend {
            teammate: format!("{i:064x}"),
            name: format!("person {i}"),
            instance: "work-api".into(),
            sessions: 1,
            tokens: 1,
            generated: 1,
            usd: i as f64,
            unpriced: false,
        };
        let mut a = record();
        a.instances = vec![instance("anthropic", 20)];
        a.teammates = Some(presence::Teammates {
            spend: (0..100)
                .map(row)
                .chain([presence::TeammateSpend {
                    name: "bad\u{1b}".into(),
                    usd: 1e9,
                    ..row(0)
                }])
                .collect(),
            ..presence::Teammates::default()
        });
        a.directories = (0..64)
            .map(|i| format!("/work/{}/{i}", "d".repeat(100)))
            .collect();
        fit(&mut a);
        a.check().unwrap();
        let spend = &a.teammates.as_ref().unwrap().spend;
        assert!(
            spend.len() < presence::MAX_SPEND,
            "spend went first: {}",
            spend.len()
        );
        assert!(
            spend
                .iter()
                .all(|s| s.usd >= 99.0 - presence::MAX_SPEND as f64 && !s.name.contains('\u{1b}')),
            "the largest kept, the refused name left out"
        );
        assert_eq!(
            a.instances[0].models.len(),
            20,
            "models are kept while spend can go"
        );
    }

    /// Auto-upgrade R-AUP-17: the auto-upgrade reason is cleaned and cut to
    /// its bound, goes right after teammate spend when the record is too
    /// long, and the state itself goes only after the repositories, before
    /// the capacity.
    #[test]
    fn r_aup_17_the_auto_upgrade_state_has_its_place_in_the_shrink_order() {
        let upgrade = presence::AutoUpgrade {
            state: presence::UpgradeState::Blocked,
            reason: Some(format!(
                "bad\u{1b}sig{}",
                "é".repeat(presence::MAX_UPGRADE_REASON)
            )),
            staged: Some("2026.12.12".into()),
            restart_due_ms: Some(1),
        };
        let mut a = record();
        a.auto_upgrade = Some(upgrade.clone());
        fit(&mut a);
        a.check().unwrap();
        let reason = a
            .auto_upgrade
            .as_ref()
            .and_then(|u| u.reason.clone())
            .unwrap();
        assert!(
            reason.starts_with("bad sig") && reason.len() <= presence::MAX_UPGRADE_REASON,
            "{reason:?}"
        );

        let mut full = record();
        full.instances = vec![instance("anthropic", 20)];
        full.auto_upgrade = Some(upgrade.clone());
        full.directories = (0..64)
            .map(|i| format!("/work/{}/{i}", "d".repeat(200)))
            .collect();
        fit(&mut full);
        full.check().unwrap();
        let kept = full.auto_upgrade.clone().unwrap();
        assert_eq!(
            (kept.reason, kept.state, kept.staged.as_deref()),
            (None, presence::UpgradeState::Blocked, Some("2026.12.12")),
            "the reason went, the state stayed"
        );
        assert!(full.instances[0].models.len() < 20, "then models");

        let mut overflow = record();
        overflow.auto_upgrade = Some(upgrade);
        overflow.capacity = Some(presence::Capacity {
            cores: 1,
            ..presence::Capacity::default()
        });
        overflow.version = "v".repeat(MAX_JSON);
        fit(&mut overflow);
        assert_eq!(
            (overflow.auto_upgrade, overflow.capacity),
            (None, None),
            "the state goes before the capacity"
        );
    }

    /// R-ALLOC-1: 64 repositories, the most models and a capacity fit in
    /// one record; past that the repositories go after models, directories
    /// and sessions, and the capacity only once nothing else is left.
    #[test]
    fn r_alloc_1_the_capacity_is_the_last_thing_an_announcement_loses() {
        let capacity = presence::Capacity {
            cores: 16,
            load_1m: 15.5,
            free_memory: 1 << 34,
            memory_pressure: None,
            build_slots: presence::Slots {
                in_use: 3,
                total: 3,
            },
            agent_slots: presence::Slots {
                in_use: 2,
                total: 32,
            },
        };
        let repo = |i: usize| presence::AnnouncedRepository {
            directory: format!("/home/someone/Repositories/project-{i:02}"),
            origin: format!("github.com/someone/project-{i:02}"),
        };
        let mut a = record();
        a.instances = (0..4)
            .map(|n| instance(&format!("instance-{n}"), MAX_MODELS))
            .collect();
        a.directories = (0..MAX_REPOSITORIES).map(|i| repo(i).directory).collect();
        a.repositories = (0..MAX_REPOSITORIES).map(repo).collect();
        a.capacity = Some(capacity);
        a.accepting = true;
        fit(&mut a);
        a.check().unwrap();
        assert_eq!(
            (a.repositories.len(), a.capacity),
            (MAX_REPOSITORIES, Some(capacity)),
            "64 repositories and the capacity survive"
        );
        assert!(serde_json::to_vec(&a).unwrap().len() <= MAX_JSON);

        let mut huge = a.clone();
        huge.directories = (0..MAX_DIRECTORIES)
            .map(|i| format!("/{}/{i}", "d".repeat(180)))
            .collect();
        huge.sessions = (0..MAX_SESSIONS).map(|i| format!("{i:036}")).collect();
        huge.repositories = (0..MAX_REPOSITORIES)
            .map(|i| presence::AnnouncedRepository {
                directory: format!("/{}/{i}", "r".repeat(180)),
                origin: format!("github.com/{}/{i}", "o".repeat(100)),
            })
            .collect();
        fit(&mut huge);
        huge.check().unwrap();
        assert!(
            huge.instances.iter().all(|i| i.models.is_empty())
                && huge.directories.is_empty()
                && huge.sessions.is_empty(),
            "models, directories and sessions went first"
        );
        assert!(
            huge.repositories.len() < MAX_REPOSITORIES && !huge.repositories.is_empty(),
            "then repositories, from the end"
        );
        assert_eq!(huge.capacity, Some(capacity), "the capacity stays");

        let mut overflow = record();
        overflow.capacity = Some(capacity);
        overflow.version = "v".repeat(MAX_JSON);
        fit(&mut overflow);
        assert_eq!(
            overflow.capacity, None,
            "and goes only when nothing else is left"
        );
    }

    /// Slice 02 (R-ALLOC-1, R-ALLOC-12): the record carries the capacity,
    /// `sync.accept` as `accepting`, and each directory with an origin as a
    /// repository, normalised, with no credential.
    #[test]
    fn alloc_02_the_record_carries_capacity_acceptance_and_repositories() {
        let root = std::env::temp_dir().join(format!("gruntas-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (app, plain) = (root.join("app"), root.join("plain"));
        for d in [&app, &plain] {
            std::fs::create_dir_all(d).unwrap();
            assert!(
                std::process::Command::new("git")
                    .args(["init", "-q"])
                    .current_dir(d)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        assert!(
            std::process::Command::new("git")
                .args([
                    "remote",
                    "add",
                    "origin",
                    "https://ann:ghp_secret@GitHub.com/acme/app.git"
                ])
                .current_dir(&app)
                .status()
                .unwrap()
                .success()
        );
        let mut a = record();
        a.directories = vec![app.display().to_string(), plain.display().to_string()];
        let capacity = presence::Capacity {
            cores: 4,
            load_1m: 0.5,
            free_memory: 1 << 33,
            ..Default::default()
        };
        let off = super::super::auto::policy(
            &|_| String::new(),
            Some(&serde_json::json!({"sync": {"accept": false}})),
        )
        .unwrap();
        fill(&mut a, &off, capacity, false);
        assert_eq!(a.capacity, Some(capacity));
        assert!(!a.accepting, "sync.accept false");
        assert_eq!(
            a.repositories,
            [presence::AnnouncedRepository {
                directory: app.display().to_string(),
                origin: "github.com/acme/app".into()
            }],
            "the directory with an origin, normalised; none without"
        );
        let on = super::super::auto::policy(&|_| String::new(), None).unwrap();
        fill(&mut a, &on, capacity, false);
        assert!(a.accepting, "on by default");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Direction D16: every machine that accepts work announces that it
    /// routes chats, unless the person turned it off; one that takes no
    /// work routes none.
    #[test]
    fn d16_routing_chats_is_announced_by_default_and_not_once_turned_off() {
        let policy = |v: serde_json::Value| {
            super::super::auto::policy(&|_| String::new(), Some(&v)).unwrap()
        };
        for (config, on_battery, routes) in [
            (serde_json::json!({}), false, true),
            (
                serde_json::json!({"sync": {"routesChats": false}}),
                false,
                false,
            ),
            (serde_json::json!({"sync": {"accept": false}}), false, false),
            (serde_json::json!({}), true, false),
            (serde_json::json!({"sync": {"auto": false}}), false, false),
        ] {
            let mut a = record();
            fill(
                &mut a,
                &policy(config.clone()),
                presence::Capacity::default(),
                on_battery,
            );
            assert_eq!(a.routes_chats, routes, "{config}, on battery {on_battery}");
        }
    }

    /// R-SRV-8: each combination of `sync.accept` and the battery, as the
    /// record says it: `accept_off` wins over `on_battery`.
    #[test]
    fn r_srv_8_the_record_says_why_it_is_not_accepting() {
        use presence::NotAccepting::{AcceptOff, OnBattery};
        let on = super::super::auto::policy(&|_| String::new(), None).unwrap();
        let off = super::super::auto::policy(
            &|_| String::new(),
            Some(&serde_json::json!({"sync": {"accept": false}})),
        )
        .unwrap();
        for (policy, on_battery, accepting, reason, wire) in [
            (&on, false, true, None, None),
            (&on, true, false, Some(OnBattery), Some("on_battery")),
            (&off, false, false, Some(AcceptOff), Some("accept_off")),
            (&off, true, false, Some(AcceptOff), Some("accept_off")),
        ] {
            let mut a = record();
            fill(&mut a, policy, presence::Capacity::default(), on_battery);
            assert_eq!(
                (a.accepting, a.not_accepting_reason, a.not_accepting()),
                (accepting, reason, reason),
                "accept {}, on battery {on_battery}",
                policy.accepting
            );
            assert_eq!(
                serde_json::to_value(&a)
                    .unwrap()
                    .get("notAcceptingReason")
                    .and_then(|v| v.as_str()),
                wire
            );
        }
    }

    /// KT03 (R-KIT-5): the heavy commands Claude Code and Codex report are
    /// added to the lock files' build slots, never past the total, and a
    /// pool that cannot be read still reads as full.
    #[test]
    fn kt03_reported_heavy_commands_add_to_the_busy_build_slots_up_to_the_total() {
        assert_eq!(
            slots(4, Some(1), 0),
            presence::Slots {
                in_use: 1,
                total: 4
            }
        );
        assert_eq!(
            slots(4, Some(1), 2),
            presence::Slots {
                in_use: 3,
                total: 4
            }
        );
        assert_eq!(
            slots(4, Some(3), 5),
            presence::Slots {
                in_use: 4,
                total: 4
            },
            "clamped to the total"
        );
        assert_eq!(
            slots(4, Some(usize::MAX), usize::MAX),
            presence::Slots {
                in_use: 4,
                total: 4
            }
        );
        assert_eq!(
            slots(4, None, 0),
            presence::Slots {
                in_use: 4,
                total: 4
            }
        );
    }

    #[test]
    fn the_load_history_samples_the_processor_not_the_slots() {
        let c = |cores, load_1m| presence::Capacity {
            cores,
            load_1m,
            free_memory: 0,
            memory_pressure: None,
            build_slots: presence::Slots {
                in_use: 0,
                total: 0,
            },
            agent_slots: presence::Slots {
                in_use: 0,
                total: 4,
            },
        };
        assert_eq!(processor_load(&c(8, 2.0)), (200, 800));
        assert_eq!(processor_load(&c(8, 0.004)), (0, 800));
        assert_eq!(
            processor_load(&c(4, 9.5)),
            (400, 400),
            "past the cores is full"
        );
        assert_eq!(processor_load(&c(1, f64::INFINITY)), (100, 100));
    }

    /// Slice 02 (R-ALLOC-1): this machine reads its own capacity, its slot
    /// totals the pools'.
    #[test]
    fn alloc_02_this_machine_reads_its_capacity() {
        let runtime = std::env::temp_dir().join(format!("gruntas-capacity-{}", std::process::id()));
        let builds = crate::slots::Pool::new(runtime.clone(), "build-slots", 3);
        let agents = crate::slots::Pool::new(runtime.clone(), crate::children::AGENT_SLOTS, 5);
        let held = agents.try_take().unwrap().expect("a slot");
        let c = capacity(&builds, &agents, None);
        assert!(
            c.cores >= 1 && c.load_1m >= 0.0 && c.free_memory > 0,
            "{c:?}"
        );
        assert_eq!(
            (c.build_slots, c.agent_slots),
            (
                presence::Slots {
                    in_use: 0,
                    total: 3
                },
                presence::Slots {
                    in_use: 1,
                    total: 5
                }
            )
        );
        drop(held);
        let _ = std::fs::remove_dir_all(&runtime);
    }

    /// R-HOST-3: a ready instance announces its own default model first,
    /// then the catalog's agentic models newest first, at most twenty.
    #[test]
    fn r_host_3_an_instance_announces_its_default_then_the_newest_agentic_models() {
        let mut doc = serde_json::json!({"anthropic": {"models": {}}});
        for i in 0..30 {
            doc["anthropic"]["models"][format!("claude-{i:02}")] = serde_json::json!({"family": "claude", "tool_call": true, "release_date": format!("2026-01-{:02}", i % 28 + 1)});
        }
        doc["anthropic"]["models"]["embed"] =
            serde_json::json!({"tool_call": false, "release_date": "2027-01-01"});
        let raw = serde_json::to_vec(&doc).unwrap();
        let got = models(Some(&raw), "anthropic", "anthropic-api", Some("claude-03"));
        assert_eq!(got.len(), MAX_MODELS);
        assert_eq!(got[0], "claude-03", "its own default first");
        assert_eq!(got[1], "claude-27", "then the newest");
        assert!(
            !got.contains(&"embed".to_string()),
            "never one that is not agentic"
        );
        assert_eq!(got.iter().filter(|m| *m == "claude-03").count(), 1);
        assert_eq!(
            models(None, "anthropic", "anthropic-api", None),
            [default_model_of("anthropic-api").unwrap()],
            "no catalog: its kind's default"
        );
    }
}
