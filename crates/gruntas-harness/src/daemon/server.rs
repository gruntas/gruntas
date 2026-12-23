//! The daemon's side of the socket: a listener around `Host`, so a turn is
//! the host's whatever becomes of the client that asked for it.
//!
//! Every session the daemon has seen is a hub: the host it runs on, the
//! clients following it, and the frames of the turn it is running. A
//! frame goes to every follower in the order the host sent it, numbered
//! (`line.seq`) and encoded once, each through its own bounded queue
//! (`outbox`), so two clients on one session see the same frames — none
//! drops what a slower one has not read. A client that falls behind is not
//! given a growing buffer: its session is caught up from its cursor once it
//! reads again, as an `attach` from there would (R-LAG-4). A client that
//! attaches late is sent the log up to its last event sent live, then the
//! running turn's frames after it (`replay`), then everything live: the
//! turn so far, including the typing of the item under way, which the log
//! alone does not hold (R-LAG-1).
//!
//! The same machinery serves two transports: the unix socket here, one
//! JSON object a line, and the WebSocket listener (`ws`), the same frames
//! in batches.
//!
//! One `Host` serves each working directory clients connect from, and
//! whether the client answers approval requests (`hello.answersApprovals`):
//! a new session starts where its client is, a resumed one keeps its own
//! directory, as it does in-process, and a `gruntas -p` client's turns refuse
//! what would be asked exactly as in-process `-p` does. A request of an
//! answering client's turn that no answering client is left to see — the
//! last one went away — is denied, so no turn waits on nobody. Everything runs on one thread, as the
//! in-process host does: nothing here is shared across threads.
//!
//! It exits after the idle window with no client connected but background
//! ones (`hello.background`, an automatic sync bridge), no turn running and
//! no background job (R-HOST-1), so nothing stays resident when unused; run
//! as a service it has no window and stays.

use super::outbox::{self, Caps, Out, Outbox, Pushed};
use super::registry::Registry;
use super::replay::{self, Tail};
use super::tasks::{Tasks, activity_session};
use crate::engine::EngineError;
use crate::host::{Host, HostConfig};
use crate::log;
use crate::protocol::{
    Activity, ClientFrame, Command, ErrorInfo, HostSession, HostStatus, LogBody, PROTOCOL_VERSION,
    ServerFrame, StreamLine,
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc};

pub struct Options {
    pub socket: PathBuf,
    /// None: never exit by itself.
    pub idle: Option<Duration>,
    pub gruntas_version: String,
    /// Where the WebSocket listener binds: a loopback address, or none for
    /// no listener (`ws`).
    pub websocket: Option<SocketAddr>,
    /// How often a WebSocket connection is pinged.
    pub heartbeat: Duration,
    /// How much one client may have waiting.
    pub caps: Caps,
    /// How much of a running turn each session keeps for catching up.
    pub replay_cap: usize,
    /// For tests: the most, in microseconds, the daemon's thread has been
    /// late for a 5 ms tick since this was last set to 0 — how long
    /// something blocked every session and heartbeat at once (R-LAG-9).
    /// On Linux, less the time the thread was ready to run and waited for
    /// a CPU (`run_queue_wait`): what a loaded machine holds it up by, not
    /// anything on it.
    pub lateness: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    /// For tests: each time it is notified, every client is let go, as
    /// one is that falls past what a catch-up can read (`extent`), so a
    /// client's re-following from its cursor can be seen.
    pub kick: Option<std::sync::Arc<Notify>>,
    /// Told each time a session's own turn starts and ends — never a
    /// subagent's — for whatever else runs in the daemon's process (the
    /// automatic sync's supervisor). Unbounded, so telling it never waits
    /// on the daemon's thread (R-LAG-9).
    pub turns: Option<mpsc::UnboundedSender<TurnEvent>>,
    /// The sessions the process's automatic sync bridges now, as its owner
    /// keeps them: `status` reports them (`HostStatus.bridged`). The owner
    /// holds the lock only to insert or remove one id.
    pub bridged: Option<std::sync::Arc<std::sync::Mutex<BTreeSet<String>>>>,
    /// The pairings this host opens for new machines (R-EASE-5): clients
    /// ask it for the offer (`pairingOffer`) and send the person's answer
    /// (`pairingAnswer`). None has no offer to tell.
    pub introductions: Option<std::sync::Arc<crate::sync::introduce::Introductions>>,
    /// The usage record rollover reads (`usage.json` in gruntas's home),
    /// where a plugin's usage windows go (R-KIT-7); none drops them.
    pub usage: Option<crate::usage::Usage>,
    /// The person's accounts and ladder, read when an account's usage runs
    /// low: where an attended launched session goes next (`attended`).
    /// None tells no session.
    pub accounts: Option<Accounts>,
    /// Continues an unattended session on the other harness (`roll`);
    /// none holds it instead.
    pub cross: Option<super::roll::Cross>,
    /// How it was started, as `status` reports it (`HostStatus.mode`).
    pub mode: Option<String>,
    /// When its announcement of this machine was last put, in milliseconds
    /// since the Unix epoch, 0 for none: set by the announcement's thread
    /// (`announce::Options::announced`), read by `status`.
    pub announced: Option<std::sync::Arc<std::sync::atomic::AtomicI64>>,
    /// The command a handover runs to start the service (R-SRV-6); none for
    /// the service manager's own (`service::start`). A test's stand-in.
    pub service_start: Option<Vec<String>>,
    /// Auto-upgrade's hook points (`upgrade`); none calls none of them.
    pub upgrade: Option<super::upgrade::Options>,
    /// Called once the socket is this daemon's, before anyone is served: a
    /// daemon that finds another already listening never calls it.
    pub bound: Option<Box<dyn FnOnce() + Send>>,
}

/// Reads the person's accounts, with their ladder, as they are now.
pub type Accounts =
    std::sync::Arc<dyn Fn() -> Result<crate::instances::Registry, String> + Send + Sync>;

/// Each attended launched session in `sessions` whose account now runs
/// low (`attended::due`): its next account queued, and the session told
/// through its inbox. Blocking: file reads and writes.
#[allow(clippy::too_many_arguments)]
fn tell_next(
    daemon: &Path,
    accounts: &Accounts,
    before: &crate::usage::Data,
    after: &crate::usage::Data,
    login: &str,
    windows: &[crate::protocol::UsageWindow],
    sessions: &[crate::protocol::Registration],
    now: i64,
) {
    let registry = match accounts() {
        Ok(r) => r,
        Err(e) => return eprintln!("the accounts could not be read to pick the next one: {e}"),
    };
    for (pid, next, limited) in crate::attended::due(
        daemon, before, after, login, windows, sessions, &registry, now,
    ) {
        let told = crate::attended::offer(daemon, pid, &next).and_then(|new| {
            if new {
                crate::sync::god::inbox::notify(
                    daemon,
                    &next.session,
                    &crate::attended::notice(&next, limited, registry.ladder.key_cap_usd),
                )
            } else {
                Ok(())
            }
        });
        match told {
            Ok(()) => eprintln!(
                "session {} runs low: /exit continues it on {}",
                next.session, next.account
            ),
            Err(e) => eprintln!(
                "session {} runs low, but its next account could not be queued: {e}",
                next.session
            ),
        }
    }
}

/// A session's own turn started (`running`) or ended (`Options::turns`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEvent {
    pub session: String,
    pub running: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            socket: PathBuf::new(),
            idle: Some(super::DEFAULT_IDLE),
            gruntas_version: String::new(),
            websocket: None,
            heartbeat: super::ws::HEARTBEAT,
            caps: Caps::default(),
            replay_cap: replay::CAP,
            lateness: None,
            kick: None,
            turns: None,
            bridged: None,
            introductions: None,
            usage: None,
            accounts: None,
            cross: None,
            mode: None,
            announced: None,
            service_start: None,
            upgrade: None,
            bound: None,
        }
    }
}

/// The most one write takes from a client's queue: big enough that a busy
/// session goes out in few writes, small enough that the others' frames
/// are never far behind it.
const BATCH_BYTES: usize = 256 * 1024;

/// Makes the host configuration for clients in one working directory,
/// whose turns ask a person (`true`) or refuse what would be asked: the
/// caller's, which owns the config, the keys and the price cache. It sets
/// `permissions.approvals` from the flag. It reads the config and the
/// environment, so it runs on the blocking pool, not the daemon's thread
/// (R-LAG-9): hence `Send + Sync`.
pub type Factory = Box<MakeHost>;

type MakeHost = dyn Fn(&Path, bool) -> Result<HostConfig, EngineError> + Send + Sync;

/// Serves until idle or told to stop (SIGTERM, SIGINT), on a runtime of its
/// own.
pub fn run(opts: Options, factory: Factory) -> Result<(), String> {
    run_to_end(opts, factory).map(drop)
}

/// `run`, answering how it ended, for auto-upgrade's restart step
/// (`upgrade::restart`), which `gruntas host serve` runs once the rest of
/// the process has wound down.
pub fn run_to_end(opts: Options, factory: Factory) -> Result<super::upgrade::Ending, String> {
    if let Some(addr) = opts.websocket
        && !addr.ip().is_loopback()
    {
        return Err(format!(
            "the WebSocket listener binds only to loopback, and {addr} is not. Use 127.0.0.1:<port>, since the relay reaches other machines"
        ));
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("the async runtime could not start: {e}"))?;
    // Every session shares this thread: the logs' blocking work goes to the
    // blocking pool (R-LAG-9).
    log::off_thread();
    let local = tokio::task::LocalSet::new();
    let r = local.block_on(&rt, serve(opts, factory));
    // What `serve` must see done — the turns' syncs — it has waited for;
    // a blocking task still running (a directory's configuration on a
    // dead disk) is not waited for, or a second signal would not exit at
    // once.
    drop(local);
    rt.shutdown_background();
    let (handover, ended) = r?;
    if let Some(h) = handover {
        h.start();
    }
    Ok(ended)
}

/// How long a daemon that handed over waits for the service it started
/// to answer on the socket, holding `host.lock`.
const HANDOVER_WAIT: Duration = Duration::from_secs(15);

/// A daemon handing over to the service (R-SRV-6), its listener closed and
/// `host.lock` held: a `gruntas` started meanwhile (`ensure`) finds nothing
/// listening and waits on the lock, rather than starting a daemon of its
/// own that the service would then fail to bind beside.
pub struct Handover {
    start: Vec<String>,
    socket: PathBuf,
    ours: Option<u64>,
    _lock: Option<super::Lock>,
}

impl Handover {
    /// Its socket removed, the service started, and the lock let go once
    /// the service's daemon answers — or once `HANDOVER_WAIT` has passed
    /// without it, when whoever waits starts a daemon on demand as ever.
    // blocking: after the runtime is gone, with nobody left to serve.
    fn start(self) {
        remove_ours(&self.socket, self.ours);
        if self.start.is_empty() {
            return;
        }
        let said = self.start.join(" ");
        eprintln!("handing over to the service: {said}");
        match super::service::output(&self.start, &|k| std::env::var(k).unwrap_or_default()) {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                return eprintln!(
                    "{said} failed ({}): the service starts at the next boot or login, or with gruntas server install",
                    o.status
                );
            }
            Err(e) => {
                return eprintln!(
                    "{said} could not run ({e}): the service starts at the next boot or login, or with gruntas server install"
                );
            }
        }
        let deadline = Instant::now() + HANDOVER_WAIT;
        while std::os::unix::net::UnixStream::connect(&self.socket).is_err() {
            if Instant::now() >= deadline {
                return eprintln!(
                    "the service did not answer on {} within {HANDOVER_WAIT:?}: letting go",
                    self.socket.display()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Handing over (R-SRV-6): `host.lock` taken before the listener closes,
/// so a `gruntas` started from here finds nothing listening and waits on
/// the lock until the service's daemon answers, then connects to that one.
/// The socket stays until the service is started (`Handover::start`).
async fn handing_over(
    start: Vec<String>,
    socket: &Path,
    ours: Option<u64>,
    accepting: tokio::task::JoinHandle<()>,
) -> Handover {
    let dir = socket.parent().unwrap_or(Path::new("/")).to_path_buf();
    let lock = tokio::task::spawn_blocking(move || super::Lock::take(&dir))
        .await
        .map_err(|e| e.to_string())
        .and_then(|l| l);
    let lock = lock
        .inspect_err(|e| eprintln!("handing over without the lock: {e}"))
        .ok();
    accepting.abort();
    let _ = accepting.await;
    Handover {
        start,
        socket: socket.to_path_buf(),
        ours,
        _lock: lock,
    }
}

/// On a restart (R-AUP-11), `host.lock` taken before the socket goes and held
/// through the wind-down and the swap (`upgrade::hold_through_restart`), as
/// a handover holds it: a hook that fires meanwhile waits rather than
/// starting an on-demand daemon the one coming back would not bind beside.
async fn restarting(socket: &Path, ended: &super::upgrade::Ending) {
    if !matches!(ended, super::upgrade::Ending::Restart(_)) {
        return;
    }
    let dir = socket.parent().unwrap_or(Path::new("/")).to_path_buf();
    match tokio::task::spawn_blocking(move || super::Lock::take(&dir))
        .await
        .map_err(|e| e.to_string())
        .and_then(|l| l)
    {
        Ok(lock) => super::upgrade::hold_through_restart(lock),
        Err(e) => eprintln!("restarting without the lock: {e}"),
    }
}

/// The command that starts the service here, through its manager.
fn service_start() -> Result<Vec<String>, String> {
    let platform = super::service::Platform::here();
    let file = super::service::path(platform, &|k| std::env::var(k).unwrap_or_default())?;
    // SAFETY: getuid has no preconditions and cannot fail.
    Ok(super::service::handover_start(platform, &file, unsafe {
        libc::getuid()
    }))
}

pub(super) struct State {
    factory: std::sync::Arc<MakeHost>,
    /// The WebSocket listener's address and token, when it listens.
    pub(super) websocket: Option<(SocketAddr, String)>,
    hosts: HashMap<(PathBuf, bool), Rc<Host>>,
    sessions_dir: Option<PathBuf>,
    hubs: HashMap<String, Hub>,
    clients: HashMap<u64, Client>,
    next_client: u64,
    next_hub: u64,
    /// Turns running (`prompt` and `continue` commands under way).
    working: usize,
    started: Instant,
    pub(super) opts: Options,
    /// Rung whenever what idleness depends on changes.
    wake: Rc<Notify>,
    /// A client asked it to exit (`stop`), or a signal did.
    stopping: bool,
    /// Told to hand over to the service (`handover`): the command that
    /// starts it, run once no turn runs and the daemon has stopped
    /// listening (R-SRV-6).
    handover: Option<Vec<String>>,
    /// Moved by every `reload`: a new directory's configuration read
    /// across one is read again, so no host is made with the instances
    /// the reload replaced.
    generation: u64,
    /// The last `generation` whose reload has settled, applied or failed:
    /// a command sent after a reload waits for it, so it runs on what the
    /// reload read.
    reloaded: tokio::sync::watch::Sender<u64>,
    /// Reloads not read yet, in the order sent: the next read's.
    reloads: Vec<Reload>,
    /// A reload is being read: those sent meanwhile wait for the next read.
    reading: bool,
    /// Times a client fell behind, to be caught up from its cursor.
    caught_up: u64,
    /// The last `line.seq` given out in each session: kept when a session
    /// is let go, so a `seq` is never reused while the daemon runs.
    seqs: HashMap<String, u64>,
    /// When this daemon started, in ms since the Unix epoch: the run a
    /// `seq` is numbered within (`welcome.epoch`).
    pub(super) epoch: u64,
    /// WebSocket connections that have not said an authenticated hello yet.
    pub(super) unauthenticated: usize,
    /// Each `execute.clientRef` seen in the last `REF_KEPT`: what its
    /// prompt has named, for a client cut before it learned (`attach.clientRef`).
    refs: HashMap<String, Ref>,
    /// The sessions of Claude Code and Codex their plugin registered
    /// (`activity`), kept beside the socket (`registry`).
    pub(super) registry: Registry,
    /// Each change to it numbered, so a write that lands after a later
    /// one's never puts the older registry back.
    registry_seq: u64,
    registry_written: std::sync::Arc<std::sync::Mutex<u64>>,
    /// Those sessions' status (`tasks`), kept beside the registry: written
    /// by the sweep (`sweep`) when it changed, at most once a `SWEEP`.
    pub(super) tasks: Tasks,
    tasks_changed: bool,
    /// When the unwatched sessions were last looked at (`QUIET_EVERY`).
    quiet_checked: Option<Instant>,
    /// The sessions whose registration names no harness process, and
    /// their transcripts, to be looked at off the thread.
    unwatched: Vec<(String, Option<String>)>,
    /// A look at them is under way.
    quiet_running: bool,
    tasks_seq: u64,
    tasks_written: std::sync::Arc<std::sync::Mutex<u64>>,
    /// When each registered session's git context is to be read again.
    git: HashMap<String, GitClock>,
    /// The launched sessions rollover is moving, by the id `claude --bg`
    /// printed: their session id, and when the move started or, once it
    /// is done, was done. Kept until
    /// `MOVE_SETTLE` after, so the session is not forgotten meanwhile and
    /// the old one's late `SessionEnd` ends nothing; only a move under way
    /// keeps it from being moved again.
    moving: HashMap<String, (String, Instant, bool)>,
    /// By session: the replacements of rule answers its turn ends were
    /// handed and that still wait (`lists::Store::renewed`), dropped as it
    /// deregisters.
    handed: HashMap<String, std::collections::HashSet<(String, String)>>,
    /// The sessions with a permission prompt held for the phone (the
    /// Telegram spec, D12): withdrawn at their next activity, which says
    /// the prompt was answered in the session's own dialog.
    holding: std::collections::HashSet<String>,
    /// The directories and pull requests each session was seen touch,
    /// looked at once each for a sibling repository (projects D15).
    signed: HashMap<String, HashSet<String>>,
    /// Auto-upgrade's restart decision between sweeps (`upgrade`).
    upgrade: super::upgrade::Tracker,
    /// A restart onto a staged release it decided: the daemon takes no
    /// new turn from then, and exits.
    restart: Option<super::upgrade::Restart>,
}

/// How often the daemon looks for harnesses gone, git context due and
/// status to write.
const SWEEP: Duration = Duration::from_secs(1);

/// A session's git context is read at most this often (D3).
const GIT_EVERY: Duration = Duration::from_secs(5);

/// How often the sessions with no harness process to watch are looked at
/// for their silence (W1 D7): their transcripts are stat'ed then.
const QUIET_EVERY: Duration = Duration::from_secs(60);

/// How long a moved session's old ending is not taken for its end.
const MOVE_SETTLE: Duration = Duration::from_secs(30);
/// How long a move may take before it is given up on: one that never
/// came back (a continuation that hung) holds nothing past it.
const MOVE_STUCK: Duration = Duration::from_secs(600);

/// When a session's git context was last read, and whether activity since
/// asks for it again.
#[derive(Default)]
struct GitClock {
    last: Option<Instant>,
    due: bool,
    running: bool,
}

/// How long a prompt's `clientRef` is kept.
const REF_KEPT: Duration = Duration::from_secs(600);

/// What a prompt's `clientRef` stands for.
struct Ref {
    at: Instant,
    /// The session its prompt named with its first line.
    session: Option<String>,
    /// Why it ended without naming one.
    failed: Option<ErrorInfo>,
    /// Attaches asked before either: (client, attach id).
    waiting: Vec<(u64, u64)>,
}

struct Hub {
    /// The host its last command ran on: where an `interrupt`, `steer` or
    /// `approve` for it goes.
    host: Rc<Host>,
    followers: Vec<u64>,
    /// The running turn's frames after its last logged event, bounded;
    /// empty between turns.
    turn: Tail,
    running: bool,
    /// Commands under way in it that stream (`prompt`, `continue`).
    in_flight: usize,
    /// The id of the last of its own log events sent to its followers:
    /// where catching up from the log stops, since what the log has beyond
    /// it is on its way live.
    head: Option<String>,
    /// Its subagents' sessions seen on its stream: their approval requests
    /// are its followers' to answer too.
    children: HashSet<String>,
    /// How long, in bytes, its log was when the streaming command under way
    /// registered: every event in that much was written before it, so none
    /// comes live, and catching up replays them whatever else it cannot
    /// tell yet.
    base: u64,
    /// Where in its log its next own event starts, when known: from the
    /// log's length at `register`, each event sent live adds its line.
    end: Option<u64>,
    /// Where its recent events start in its log, newest last, at most
    /// `OFFSETS`: a page from a cursor among them reads from there, not the
    /// whole log. A guess, checked by the read (`page`).
    offsets: VecDeque<(Rc<str>, u64)>,
    /// When it was first seen, for the status listing's order.
    seen: u64,
    /// Its last turn's result and that line's `seq`, once the turn is over;
    /// none while one runs. Sent live and nowhere logged: a client caught
    /// up across the turn's end, which that line passed by, has it from
    /// here (`decide`).
    ended: Option<(u64, StreamLine)>,
}

/// How many of a hub's recent events it keeps the offsets of.
const OFFSETS: usize = 256;

impl Hub {
    /// Notes where event `id` starts in the log.
    fn mark(&mut self, id: Rc<str>, at: u64) {
        if self.offsets.len() == OFFSETS {
            self.offsets.pop_front();
        }
        self.offsets.push_back((id, at));
    }

    /// Where event `id` starts in the log, when it is a recent one.
    fn offset(&self, id: &str) -> Option<u64> {
        self.offsets
            .iter()
            .rev()
            .find(|(i, _)| &**i == id)
            .map(|(_, at)| *at)
    }
}

struct Client {
    outbox: Rc<Outbox>,
    cwd: PathBuf,
    answers: bool,
    /// Never holds the daemon up: the idle exit and `stop` do not count it
    /// (`hello.background`).
    background: bool,
    /// On the unix socket, which only this user can open: the WebSocket,
    /// whose token is a file's, is not (`pairingOffer`, `pairingAnswer`).
    local: bool,
    /// List changes made off the thread and not yet answered: a hook that
    /// closed its side after asking is answered before it is let go.
    pending: Rc<std::cell::Cell<u32>>,
    settled: Rc<Notify>,
    /// It asked for more than how the daemon is (`status`) or how it runs
    /// (`stay`, `stop`, a handover, a reload): a turn, a session, a list.
    /// One that only looked is no work done for the fresh restart
    /// (`upgrade::Quiet::lookers`).
    used: bool,
    /// Each session it is attaching to, with the session's `seq` as the
    /// attach began: a turn result published after it is this client's,
    /// however long the catching up takes. Its hub is kept meanwhile.
    joined: HashMap<String, u64>,
}

pub(super) type Shared = Rc<RefCell<State>>;

/// Binds the socket, refusing when a daemon already answers on it. A socket
/// nothing answers on was left by one that died, and is replaced.
// blocking: at start, before the runtime serves anyone.
fn bind(path: &Path) -> Result<UnixListener, String> {
    use std::os::unix::fs::PermissionsExt;
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(format!(
            "a host daemon already listens on {}",
            path.display()
        ));
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("{} cannot be replaced: {e}", path.display()));
        }
        _ => {}
    }
    let l = UnixListener::bind(path)
        .map_err(|e| format!("{} cannot be listened on: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{} cannot be made private: {e}", path.display()))?;
    Ok(l)
}

/// Serves until idle, stopped, handed over or restarting; a handover
/// answers what `run` needs to start the service once the daemon is down,
/// and the ending how it ended, for auto-upgrade's restart step.
pub async fn serve(
    mut opts: Options,
    factory: Factory,
) -> Result<(Option<Handover>, super::upgrade::Ending), String> {
    // SIGTERM and SIGINT are caught before the socket is bound: one sent
    // the moment the daemon answers (a service manager stopping it, say)
    // is a stop, with its deliberate-exit mark, never a death.
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| e.to_string())?;
    let mut int = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|e| e.to_string())?;
    let listener = bind(&opts.socket)?;
    // blocking: at start, before the runtime serves anyone.
    if let Some(bound) = opts.bound.take() {
        bound();
    }
    let ours = inode(&opts.socket);
    crate::sync::commands::release_restart_hold();
    let wake = Rc::new(Notify::new());
    let socket = opts.socket.clone();
    let websocket = match opts.websocket {
        Some(addr) => {
            Some(super::ws::bind(addr, opts.socket.parent().unwrap_or(Path::new("/"))).await?)
        }
        None => None,
    };
    // blocking: at start, before the runtime serves anyone.
    let mut registry = Registry::load(socket.parent().unwrap_or(Path::new("/")));
    // Sessions kept from before registrations were timed, timed from now
    // and kept so, or the status board would see a new time at every read.
    if registry.stamp()
        && let Err(e) = registry.save(socket.parent().unwrap_or(Path::new("/")))
    {
        eprintln!("the registrations cannot be written: {e}");
    }
    let mut tasks = Tasks::load(socket.parent().unwrap_or(Path::new("/")));
    // The sessions this machine started from a sentence, open from the
    // start: every turn in one's worktree is held to its profile, whether
    // or not the action is ever installed (Direction D4, D13).
    crate::sync::direction::open_here(socket.parent().unwrap_or(Path::new("/")));
    let now = super::tasks::now();
    // A session registered before this daemon kept status (or whose status
    // could not be read) has a Task from its registration; one whose
    // harness went while no daemon ran is canceled.
    let mut tasks_changed = false;
    let untracked: Vec<Activity> = registry
        .sessions()
        .filter(|r| tasks.get(&r.session_id).is_none())
        .map(|r| Activity::Register(r.clone()))
        .collect();
    for r in &untracked {
        tasks_changed |= tasks.apply(r, &now);
    }
    tasks_changed |= tasks.vanished(|id| registry.get(id).is_some(), &now);
    // Each one still registered has its git context read at the first sweep.
    let git = registry
        .sessions()
        .map(|r| {
            (
                r.session_id.clone(),
                GitClock {
                    due: true,
                    ..GitClock::default()
                },
            )
        })
        .collect();
    let state: Shared = Rc::new(RefCell::new(State {
        factory: std::sync::Arc::from(factory),
        websocket: websocket.as_ref().map(|(l, t)| {
            (
                l.local_addr().expect("a bound listener has an address"),
                t.clone(),
            )
        }),
        hosts: HashMap::new(),
        sessions_dir: None,
        hubs: HashMap::new(),
        clients: HashMap::new(),
        next_client: 0,
        next_hub: 0,
        stopping: false,
        handover: None,
        generation: 0,
        reloaded: tokio::sync::watch::Sender::new(0),
        reloads: Vec::new(),
        reading: false,
        caught_up: 0,
        seqs: HashMap::new(),
        epoch: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_millis() as u64),
        unauthenticated: 0,
        refs: HashMap::new(),
        registry,
        registry_seq: 0,
        registry_written: std::sync::Arc::default(),
        tasks,
        tasks_changed,
        quiet_checked: None,
        unwatched: Vec::new(),
        quiet_running: false,
        tasks_seq: 0,
        tasks_written: std::sync::Arc::default(),
        git,
        moving: HashMap::new(),
        handed: HashMap::new(),
        holding: std::collections::HashSet::new(),
        signed: HashMap::new(),
        upgrade: super::upgrade::Tracker::default(),
        restart: None,
        working: 0,
        started: Instant::now(),
        opts,
        wake: wake.clone(),
    }));
    eprintln!(
        "gruntas server {} listening on {} (pid {}, idle exit {})",
        state.borrow().opts.gruntas_version,
        socket.display(),
        std::process::id(),
        state
            .borrow()
            .opts
            .idle
            .map_or("never".into(), |d| format!("{d:?}"))
    );
    // The TLS configuration every engine shares, built off the thread
    // before any turn needs it, and never on it: an engine made here takes
    // what `warm` built, or fails with why there is none.
    crate::http::warm_only();
    tokio::task::spawn_blocking(crate::http::warm);
    if let Some(kick) = state.borrow().opts.kick.clone() {
        let state = state.clone();
        tokio::task::spawn_local(async move {
            loop {
                kick.notified().await;
                let mut s = state.borrow_mut();
                let all: Vec<u64> = s.clients.keys().copied().collect();
                for c in all {
                    s.drop_client(c);
                }
            }
        });
    }
    if let Some(probe) = state.borrow().opts.lateness.clone() {
        tokio::task::spawn_local(async move {
            const TICK: Duration = Duration::from_millis(5);
            loop {
                let (at, queued) = (Instant::now(), run_queue_wait());
                tokio::time::sleep(TICK).await;
                let queued = run_queue_wait().saturating_sub(queued);
                let late = at
                    .elapsed()
                    .saturating_sub(TICK)
                    .saturating_sub(queued)
                    .as_micros() as u64;
                probe.fetch_max(late, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
    tokio::task::spawn_local(sweep(state.clone()));
    if let Some((listener, _)) = websocket {
        eprintln!(
            "gruntas server WebSocket listening on ws://{}",
            listener.local_addr().map_err(|e| e.to_string())?
        );
        tokio::task::spawn_local(super::ws::accept(listener, state.clone()));
    }
    let accepting = {
        let state = state.clone();
        tokio::task::spawn_local(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tokio::task::spawn_local(connection(stream, state.clone()));
                    }
                    Err(e) => {
                        eprintln!("accept: {e}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        })
    };
    let mut signalled = false;
    let mut idled = false;
    loop {
        // The window is read afresh: `server start` drops it (`Stay`).
        let (quiet, ending, idle) = {
            let s = state.borrow();
            (
                s.clients.values().all(|c| c.background) && s.working == 0,
                s.ending(),
                s.opts.idle,
            )
        };
        if let Some(why) = ending {
            eprintln!("{why}");
            break;
        }
        // The window starts again at every change: it is time with nothing
        // to do, not time since the start.
        let window = async {
            match idle {
                Some(d) if quiet => tokio::time::sleep(d).await,
                _ => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = wake.notified() => {}
            _ = window => {
                eprintln!("idle for {:?} with no session running: exiting", idle.unwrap_or_default());
                idled = true;
                break;
            }
            _ = term.recv() => {
                eprintln!("terminated: interrupting the running turns, then exiting");
                signalled = true;
                break;
            }
            _ = int.recv() => {
                eprintln!("interrupted: interrupting the running turns, then exiting");
                signalled = true;
                break;
            }
        }
    }
    // Every way out takes no new turn from here, an idle exit's included:
    // a prompt that arrives while the engines are let go is refused.
    state.borrow_mut().stopping = true;
    // A signal is no handover: it ends the daemon, and the service,
    // enabled, starts at the next boot or login.
    let handing = (!signalled)
        .then(|| state.borrow_mut().handover.take())
        .flatten();
    let handover = match handing {
        Some(start) => Some(handing_over(start, &socket, ours, accepting).await),
        None => None,
    };
    let ended = ended(&state, signalled, handover.is_some(), idled);
    restarting(&socket, &ended).await;
    // The registry as it stands, when a write of it may still be queued:
    // the runtime is dropped without waiting for one, and a deregistration
    // lost here would come back with the next daemon.
    // blocking: on the way out, with nobody left to serve.
    // The lock is held across the write: one under way finishes first, and
    // one still queued finds it written and does nothing. `stopping` takes
    // no activity from here, so nothing changes it after.
    state
        .borrow()
        .save_on_exit(socket.parent().unwrap_or(Path::new("/")));
    // Only the socket this daemon bound: one a newer daemon put in its
    // place is that one's. A handover removes it just before it starts the
    // service.
    if handover.is_none() {
        remove_ours(&socket, ours);
    }
    // The way out waits on turns, engines and syncs — up to
    // `SHUTDOWN_GRACE` for each — and a second signal cuts it short: a
    // person who presses Ctrl-C again means now.
    let out = async {
        if signalled {
            wind_down(&state).await;
        }
        let hosts: Vec<Rc<Host>> = state.borrow().hosts.values().cloned().collect();
        for h in hosts {
            h.shutdown().await;
        }
        // The turns' syncs, still on the blocking pool: a runtime dropped
        // with them queued drops them unrun, and a `gruntas host stop`
        // straight after a turn would leave that turn in the page cache
        // alone. Bounded like the engines' shutdown: a sync stuck on a dead
        // mount must not keep the daemon from exiting.
        if tokio::time::timeout(crate::host::SHUTDOWN_GRACE, log::synced())
            .await
            .is_err()
        {
            eprintln!(
                "{} session log sync(s) had not finished after {:?}: exiting without them",
                log::pending_syncs(),
                crate::host::SHUTDOWN_GRACE
            );
        }
    };
    tokio::select! {
        () = out => {}
        _ = term.recv() => eprintln!("terminated again: exiting now"),
        _ = int.recv() => eprintln!("interrupted again: exiting now"),
    }
    Ok((handover, ended))
}

/// How the serve loop ended, for auto-upgrade, with the deliberate-exit
/// mark written for it (`upgrade::mark_deliberate_exit`): every way out of
/// the loop is one.
// blocking: on the way out, with nobody left to serve.
fn ended(
    state: &Shared,
    signalled: bool,
    handed_over: bool,
    idled: bool,
) -> super::upgrade::Ending {
    use super::upgrade::Ending;
    let restart = state.borrow_mut().restart.take();
    let ended = match restart {
        _ if signalled => Ending::Signalled,
        _ if handed_over => Ending::HandedOver,
        Some(r) => Ending::Restart(r),
        None if idled => Ending::Idle,
        None => Ending::Stopped,
    };
    if let Some(u) = &state.borrow().opts.upgrade {
        super::upgrade::mark_deliberate_exit(u, &ended);
    }
    ended
}

/// An account out of usage (`config_home`, a window at 100%): each
/// launched session on it, not already moving, moved by rollover or held
/// on the person (`roll::roll`), off the thread.
fn roll(state: &Shared, s: &mut State, config_home: &str) {
    let (Some(accounts), Some(usage)) = (s.opts.accounts.clone(), s.opts.usage.clone()) else {
        return;
    };
    let cross = s.opts.cross.clone();
    for w in s.tasks.launched() {
        // One on another account is not this one's to move; one on the
        // default account (no config home) is matched off the thread.
        let elsewhere = w
            .launch
            .config_home
            .as_deref()
            .is_some_and(|h| crate::usage::home_key(h) != crate::usage::home_key(config_home));
        // One moved already, out of usage on the account it moved to, moves
        // on: only a move under way holds it.
        if elsewhere || s.moving.get(&w.id).is_some_and(|(_, _, done)| !done) {
            continue;
        }
        let place = s
            .registry
            .get(&w.session_id)
            .map(|r| super::roll::Place {
                cwd: r.cwd.clone(),
                transcript: r.transcript_path.clone(),
            })
            .unwrap_or_default();
        // A move done before keeps its settling, should this one not move it.
        let settled = s
            .moving
            .insert(w.id.clone(), (w.session_id.clone(), Instant::now(), false))
            .filter(|(_, _, done)| *done);
        let (state, home, accounts, usage, cross) = (
            state.clone(),
            config_home.to_string(),
            accounts.clone(),
            usage.clone(),
            cross.clone(),
        );
        tokio::task::spawn_local(async move {
            let job = w.clone();
            let out = tokio::task::spawn_blocking(move || {
                let registry =
                    accounts().map_err(|e| format!("the accounts cannot be read: {e}"))?;
                Ok::<_, String>(super::roll::roll(
                    &job,
                    &place,
                    &home,
                    &registry,
                    &usage,
                    cross.as_ref(),
                    gruntas_store::now_ms(),
                ))
            })
            .await
            .unwrap_or_else(|e| Err(format!("rollover failed: {e}")));
            let mut s = state.borrow_mut();
            if s.stopping {
                return;
            }
            let now = super::tasks::now();
            let unmoved = |s: &mut State| match settled {
                Some(e) => drop(s.moving.insert(w.id.clone(), e)),
                None => drop(s.moving.remove(&w.id)),
            };
            let changed = match out {
                Ok(None) => {
                    unmoved(&mut s);
                    false
                }
                Ok(Some(super::roll::Outcome::Moved {
                    account,
                    launch,
                    notice,
                })) => {
                    eprintln!(
                        "moved background session {} to {account}, its account out of usage. {notice}",
                        w.id
                    );
                    s.moving
                        .insert(w.id.clone(), (w.session_id.clone(), Instant::now(), true));
                    s.tasks.moved(&w.id, launch)
                }
                Ok(Some(super::roll::Outcome::Continued { session, notice })) => {
                    eprintln!(
                        "background session {} continued as {session}, its account out of usage. {notice}",
                        w.id
                    );
                    s.moving.remove(&w.id);
                    s.tasks.unlaunch(&w.id)
                }
                Ok(Some(super::roll::Outcome::Held(why))) | Err(why) => {
                    eprintln!("background session {}: {why}", w.id);
                    unmoved(&mut s);
                    s.tasks.held(&w.session_id, &why, &now)
                }
            };
            s.tasks_changed |= changed;
        });
    }
}

/// Every `SWEEP`: the sessions whose harness is gone canceled
/// (`Tasks::vanished`), git context read where activity asked for it and
/// `GIT_EVERY` has passed (on the blocking pool, one read a session at a
/// time), and the status written when it changed.
async fn sweep(state: Shared) {
    let mut tick = tokio::time::interval(SWEEP);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        // Once the daemon is on its way out its files are written for the
        // last time, and a daemon started after may already be keeping them.
        if state.borrow().stopping {
            return;
        }
        let reads = state.borrow_mut().sweep();
        state.borrow_mut().decide_restart();
        let unwatched = std::mem::take(&mut state.borrow_mut().unwatched);
        // One look at a time: a stat stuck on a mount holds no more threads.
        if !unwatched.is_empty() && !std::mem::replace(&mut state.borrow_mut().quiet_running, true)
        {
            let state = state.clone();
            tokio::task::spawn_local(async move {
                // blocking: run on the blocking pool, just below.
                let stat = move || -> Vec<(String, Option<jiff::Timestamp>)> {
                    let written = |p: &str| {
                        std::fs::metadata(p)
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| jiff::Timestamp::try_from(t).ok())
                    };
                    unwatched
                        .into_iter()
                        .map(|(id, t)| {
                            let at = t.as_deref().and_then(written);
                            (id, at)
                        })
                        .collect()
                };
                let written = tokio::task::spawn_blocking(stat).await;
                let mut s = state.borrow_mut();
                s.quiet_running = false;
                let Ok(written) = written else { return };
                let at = |id: &str| {
                    written
                        .iter()
                        .find(|(x, _)| x == id)
                        .and_then(|(_, at)| *at)
                };
                let unwatched = |id: &str| written.iter().any(|(x, _)| x == id);
                if !s.stopping
                    && s.tasks
                        .quiet_unwatched(unwatched, at, jiff::Timestamp::now())
                {
                    s.tasks_changed = true;
                }
            });
        }
        for (id, cwd) in reads {
            let state = state.clone();
            let registration = state.borrow().registry.get(&id).cloned();
            // Its title until it has one (W1 D6): the first prompt, from the
            // head of its transcript.
            let transcript = registration
                .as_ref()
                .and_then(|r| r.transcript_path.clone())
                .filter(|_| state.borrow().tasks.untitled(&id));
            tokio::task::spawn_local(async move {
                // Its project resolved again beside its git context (projects
                // D13): the cache reads git only when a file it came from
                // changed, so a remote set mid-session is seen here.
                let read = tokio::task::spawn_blocking(move || {
                    let first_prompt = transcript
                        .and_then(|t| crate::transcript_head::read(Path::new(&t)))
                        .and_then(|h| h.first_prompt);
                    (
                        super::tasks::git(&cwd),
                        registration.map(|r| super::registry::project_of(&r).key()),
                        gruntas_client::project::package::label(&cwd),
                        first_prompt,
                    )
                })
                .await;
                let mut s = state.borrow_mut();
                if s.stopping {
                    return;
                }
                if let Some(c) = s.git.get_mut(&id) {
                    c.running = false;
                }
                let Ok((git, project, package, first_prompt)) = read else {
                    return;
                };
                if s.tasks.set_title(&id, first_prompt.as_deref()) {
                    s.tasks_changed = true;
                }
                if s.tasks.set_package(&id, package) {
                    s.tasks_changed = true;
                }
                if let Some(project) = project
                    && s.tasks.set_project(&id, project)
                {
                    s.tasks_changed = true;
                }
                // A read git could not finish leaves the last one standing.
                if let Some(git) = git
                    && s.tasks.set_git(&id, git)
                {
                    s.tasks_changed = true;
                }
            });
        }
    }
}

fn stopping_error() -> EngineError {
    EngineError::new(
        "host_stopping",
        "the gruntas server is exiting. Send it again, and the next server runs it",
    )
}

/// On SIGTERM or SIGINT: no new turn is taken, the running ones are
/// interrupted the way a person interrupts them, and each is given until
/// `SHUTDOWN_GRACE` to end — its `turn.completed` logged and its sync
/// queued for `synced` — rather than being dropped with the runtime.
///
/// The sessions under way are looked at again on every change and every
/// few milliseconds, not once: a turn still setting up when the signal came
/// — its engine being made, its first request not sent — has no turn to
/// interrupt yet, and is interrupted once it has, rather than running on
/// until the grace is up.
async fn wind_down(state: &Shared) {
    let wake = state.borrow().wake.clone();
    let mut interrupted: HashSet<String> = HashSet::new();
    let _ = tokio::time::timeout(crate::host::SHUTDOWN_GRACE, async {
        loop {
            let running: Vec<(String, Rc<Host>)> = {
                let s = state.borrow();
                if s.working == 0 {
                    return;
                }
                // Interrupted once a turn: a session whose turn has ended
                // is looked at again, should another start in it.
                interrupted.retain(|id| s.hubs.get(id).is_some_and(|h| h.running));
                s.hubs
                    .iter()
                    .filter(|(id, h)| h.running && !interrupted.contains(*id))
                    .map(|(id, h)| (id.clone(), h.host.clone()))
                    .collect()
            };
            for (session_id, host) in running {
                interrupted.insert(session_id.clone());
                tokio::task::spawn_local(async move {
                    let (tx, _rx) = mpsc::channel::<StreamLine>(16);
                    let _ = host
                        .execute(
                            Command::Interrupt {
                                session_id,
                                origin: None,
                            },
                            tx,
                        )
                        .await;
                });
            }
            tokio::select! {
                _ = wake.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    })
    .await;
}

/// How long this thread has waited, ready to run, for a CPU — the second
/// field of its schedstat — on Linux; nothing elsewhere, and where the
/// kernel keeps no such count.
// blocking: for tests (the lateness probe) only, and a read of the
// kernel's own counters, which never waits on a disk.
fn run_queue_wait() -> Duration {
    #[cfg(target_os = "linux")]
    if let Ok(s) = std::fs::read_to_string("/proc/thread-self/schedstat")
        && let Some(Ok(ns)) = s.split_whitespace().nth(1).map(str::parse::<u64>)
    {
        return Duration::from_nanos(ns);
    }
    Duration::ZERO
}

// blocking: at start and on the way out, like `bind`.
fn inode(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| m.ino())
}

/// Removes the socket at `path` when it is still the one this daemon bound
/// (inode `ours`): one a newer daemon put in its place is that one's.
// blocking: on the way out, with nobody left to serve.
fn remove_ours(path: &Path, ours: Option<u64>) {
    if inode(path).is_some() && inode(path) == ours {
        let _ = std::fs::remove_file(path);
    }
}

fn error_info(e: &EngineError) -> ErrorInfo {
    ErrorInfo {
        code: e.code.clone(),
        message: e.message.clone(),
        http_status: (e.status != 0).then_some(e.status),
        resets_at_ms: e.resets_at_ms,
    }
}

/// Answers a client's first frame: its id and outbox once it may be
/// served, else the frame that says why not, sent before the connection
/// closes. `token` is what a WebSocket client must prove it holds; the unix
/// socket's permissions already say whose it is.
pub(super) fn welcome(
    state: &Shared,
    hello: Option<ClientFrame>,
    token: Option<&str>,
) -> Result<(u64, Rc<Outbox>), Box<ServerFrame>> {
    let refuse = |code: &str, message: String, fix: String| {
        Box::new(ServerFrame::Refused {
            code: code.into(),
            message,
            fix,
        })
    };
    // The token before anything else: a client that cannot prove it is this
    // user learns nothing, not even the daemon's pid or version.
    if let Some(want) = token {
        let given = match &hello {
            Some(ClientFrame::Hello { token: Some(g), .. }) => g.as_str(),
            _ => "",
        };
        if !same(given.as_bytes(), want.as_bytes()) {
            return Err(refuse(
                "unauthorized",
                "the hello carries no token, or not this daemon's".into(),
                "send the token in host.token, beside the server's socket, as hello.token".into(),
            ));
        }
    }
    let (cwd, answers, background) = match hello {
        Some(ClientFrame::Hello {
            protocol_version,
            cwd,
            answers_approvals,
            background,
            ..
        }) if (1..=PROTOCOL_VERSION).contains(&protocol_version) => {
            (PathBuf::from(cwd), answers_approvals, background)
        }
        Some(ClientFrame::Hello {
            protocol_version, ..
        }) => {
            let pid = std::process::id();
            return Err(refuse(
                "protocol_mismatch",
                format!(
                    "this gruntas speaks protocol {protocol_version}, and the host daemon (pid {pid}, gruntas {}) speaks {PROTOCOL_VERSION}",
                    state.borrow().opts.gruntas_version
                ),
                format!(
                    "stop the server with kill {pid} once its sessions are done, and the next gruntas starts one of its own version"
                ),
            ));
        }
        _ => {
            return Err(refuse(
                "bad_hello",
                "the first frame was not a hello".into(),
                "send {\"type\":\"hello\",\"protocolVersion\":1,\"cwd\":\"…\"} first".into(),
            ));
        }
    };
    let mut s = state.borrow_mut();
    s.next_client += 1;
    let id = s.next_client;
    let outbox = Rc::new(Outbox::new(s.opts.caps));
    outbox.push(
        "",
        control(&ServerFrame::Welcome {
            protocol_version: PROTOCOL_VERSION,
            gruntas_version: s.opts.gruntas_version.clone(),
            pid: std::process::id(),
            epoch: s.epoch,
        }),
    );
    s.clients.insert(
        id,
        Client {
            outbox: outbox.clone(),
            cwd,
            answers,
            background,
            local: token.is_none(),
            pending: Rc::default(),
            settled: Rc::default(),
            used: false,
            joined: HashMap::new(),
        },
    );
    s.wake.notify_one();
    Ok((id, outbox))
}

/// Whether two secrets are equal, in time that does not depend on where
/// they first differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn connection(stream: UnixStream, state: Shared) {
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let hello = match lines.next_line().await {
        Ok(Some(l)) => serde_json::from_str::<ClientFrame>(&l).ok(),
        _ => return,
    };
    let (id, outbox) = match welcome(&state, hello, None) {
        Ok(c) => c,
        Err(refused) => {
            let _ = w.write_all(&encode(&refused)).await;
            return;
        }
    };
    // Whatever is queued goes out in one write: the socket's own buffer is
    // the window, and a client that stops reading fills it, then its
    // outbox, then falls behind to its cursor (R-LAG-4).
    let writer = tokio::task::spawn_local({
        let state = state.clone();
        async move {
            let mut buf = Vec::with_capacity(BATCH_BYTES);
            while outbox.ready().await {
                for (session, cursor) in outbox.due() {
                    resync(&state, id, session, cursor);
                }
                buf.clear();
                for (_, outs) in outbox.take(BATCH_BYTES) {
                    for o in outs {
                        buf.extend_from_slice(&o.bytes);
                    }
                }
                if !buf.is_empty() && w.write_all(&buf).await.is_err() {
                    break;
                }
            }
        }
    });
    while let Ok(Some(line)) = lines.next_line().await {
        match serde_json::from_str::<ClientFrame>(&line) {
            Ok(f) => dispatch(&state, id, f),
            Err(e) => eprintln!(
                "client {id}: a line that is no frame ({e}): {}",
                line.chars().take(200).collect::<String>()
            ),
        }
    }
    // A list change still being made is answered first: the hook closes
    // its side once it has asked.
    let waiting = state
        .borrow()
        .clients
        .get(&id)
        .map(|c| (c.pending.clone(), c.settled.clone()));
    if let Some((pending, settled)) = waiting {
        while pending.get() > 0 {
            settled.notified().await;
        }
    }
    gone(&state, id);
    let _ = writer.await;
}

/// Client `id` marked as using the daemon when `frame` asks for more than
/// how it is or how it runs (`Client::used`), and, one not a background one, remembered
/// as work for the fresh restart (`upgrade::Tracker::worked`) even should
/// it be gone before the next sweep.
fn note_use(state: &Shared, id: u64, frame: &ClientFrame) {
    // How it is (`gruntas machines` asks for a pairing offer too), and how
    // it runs: setting a machine up (`server start`, `install`, `stop`,
    // `gruntas connect`'s reload) is no work.
    if matches!(
        frame,
        ClientFrame::Status { .. }
            | ClientFrame::McpStatus { .. }
            | ClientFrame::PairingOffer { .. }
            | ClientFrame::Stay { .. }
            | ClientFrame::Stop { .. }
            | ClientFrame::Handover { .. }
            | ClientFrame::Reload { .. }
    ) {
        return;
    }
    let mut s = state.borrow_mut();
    if let Some(c) = s.clients.get_mut(&id) {
        c.used = true;
        // However briefly it stays: work done since the daemon started.
        if !c.background {
            s.upgrade.worked();
        }
    }
}

/// One frame from client `id`, after its hello.
pub(super) fn dispatch(state: &Shared, id: u64, frame: ClientFrame) {
    note_use(state, id, &frame);
    match frame {
        ClientFrame::Execute {
            id: cmd_id,
            command,
            client_ref,
        } => {
            // Stopping: a turn begun now would end after the syncs were
            // waited for, or not at all.
            if state.borrow().stopping {
                let e = stopping_error();
                return state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Done {
                        id: cmd_id,
                        result: None,
                        error: Some(error_info(&e)),
                    }),
                );
            }
            // A turn asked for by a background client, which does not hold
            // the daemon up: the idle window starts again now, not once the
            // turn is counted, so it cannot run out in between.
            if matches!(command, Command::Prompt { .. } | Command::Continue { .. }) {
                state.borrow().wake.notify_one();
            }
            let after = state.borrow().generation;
            if let Some(r) = &client_ref {
                let mut s = state.borrow_mut();
                s.refs.retain(|_, x| x.at.elapsed() < REF_KEPT);
                s.refs.insert(
                    r.clone(),
                    Ref {
                        at: Instant::now(),
                        session: named(&command).map(String::from),
                        failed: None,
                        waiting: Vec::new(),
                    },
                );
            }
            tokio::task::spawn_local(execute(
                state.clone(),
                id,
                cmd_id,
                command,
                after,
                client_ref,
            ));
        }
        ClientFrame::Attach {
            id: cmd_id,
            client_ref: Some(r),
            ..
        } => {
            // From the start: the client was cut before its first line.
            let mut s = state.borrow_mut();
            let error = match s.refs.get_mut(&r) {
                Some(Ref {
                    session: Some(session),
                    ..
                }) => {
                    let session = session.clone();
                    drop(s);
                    return attach(state, id, cmd_id, session, None, 0);
                }
                Some(Ref {
                    failed: Some(e), ..
                }) => e.clone(),
                Some(x) => return x.waiting.push((id, cmd_id)),
                None => error_info(&EngineError::new(
                    "bad_session",
                    format!(
                        "this host daemon ran no prompt {r:?} in the last {} minutes",
                        REF_KEPT.as_secs() / 60
                    ),
                )),
            };
            s.send(
                id,
                "",
                control(&ServerFrame::Attached {
                    id: cmd_id,
                    session_id: String::new(),
                    running: false,
                    error: Some(error),
                }),
            );
        }
        ClientFrame::Attach {
            id: cmd_id,
            session_id,
            after_event_id,
            after_seq,
            epoch,
            client_ref: None,
        } => {
            // A `seq` counts only within the daemon run that numbered it.
            let after_seq = if epoch == Some(state.borrow().epoch) {
                after_seq.unwrap_or(0)
            } else {
                0
            };
            attach(state, id, cmd_id, session_id, after_event_id, after_seq);
        }
        ClientFrame::Status { id: cmd_id } => {
            let mut s = state.borrow_mut();
            let f = ServerFrame::Status {
                id: cmd_id,
                status: status(&s),
            };
            s.send(id, "", control(&f));
        }
        // Adding a machine hands it every session: only a client of the
        // unix socket may see the code or give the yes, never one that came
        // by the WebSocket and its token.
        ClientFrame::PairingOffer { id: cmd_id } => {
            let mut s = state.borrow_mut();
            let local = s.clients.get(&id).is_some_and(|c| c.local);
            let offer = s
                .opts
                .introductions
                .as_ref()
                .filter(|_| local)
                .and_then(|i| i.offer());
            s.send(
                id,
                "",
                control(&ServerFrame::PairingOffer { id: cmd_id, offer }),
            );
        }
        ClientFrame::PairingAnswer {
            id: cmd_id,
            pairing,
            yes,
        } => {
            let mut s = state.borrow_mut();
            let local = s.clients.get(&id).is_some_and(|c| c.local);
            let taken = local
                && s.opts
                    .introductions
                    .as_ref()
                    .is_some_and(|i| i.answer(&pairing, yes));
            let error = (!taken).then(|| {
                error_info(&EngineError::new(
                    "no_pairing_offer",
                    "no new machine's pairing waits for an answer here",
                ))
            });
            s.send(
                id,
                "",
                control(&ServerFrame::Done {
                    id: cmd_id,
                    result: None,
                    error,
                }),
            );
        }
        ClientFrame::McpStatus {
            id: cmd_id,
            session_id,
        } => {
            let mut s = state.borrow_mut();
            let servers = s
                .mcp_hosts(&session_id)
                .iter()
                .map(|h| h.mcp_servers(&session_id))
                .find(|v| !v.is_empty())
                .unwrap_or_default();
            s.send(
                id,
                "",
                control(&ServerFrame::Mcp {
                    id: cmd_id,
                    servers,
                }),
            );
        }
        ClientFrame::McpReconnect {
            id: cmd_id,
            session_id,
            server,
        } => {
            let hosts = state.borrow().mcp_hosts(&session_id);
            let state = state.clone();
            tokio::task::spawn_local(async move {
                let mut found = false;
                for h in hosts {
                    if h.mcp_reconnect(&session_id, &server).await {
                        found = true;
                        break;
                    }
                }
                let error = (!found).then(|| {
                    error_info(&EngineError::new(
                        "no_such_server",
                        format!("session {session_id} has no MCP server {server:?}"),
                    ))
                });
                state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Done {
                        id: cmd_id,
                        result: None,
                        error,
                    }),
                );
            });
        }
        ClientFrame::McpSignInStart {
            id: cmd_id,
            session_id,
            server,
        } => {
            let host = state.borrow().mcp_host_of(&session_id, &server);
            let state = state.clone();
            tokio::task::spawn_local(async move {
                let answer = match host {
                    // The browser is the client's, on another machine as far as this host knows: the address is pasted.
                    Some(h) => h.mcp_sign_in_start(&session_id, &server, false).await,
                    None => Err(EngineError::new(
                        "no_such_server",
                        format!("session {session_id} has no MCP server {server:?}"),
                    )),
                };
                let f = match answer {
                    Ok((url, loopback)) => ServerFrame::McpSignIn {
                        id: cmd_id,
                        url,
                        loopback,
                    },
                    Err(e) => ServerFrame::Done {
                        id: cmd_id,
                        result: None,
                        error: Some(error_info(&e)),
                    },
                };
                state.borrow_mut().send(id, "", control(&f));
            });
        }
        ClientFrame::McpSignInFinish {
            id: cmd_id,
            session_id,
            server,
            landing,
        } => {
            let host = state.borrow().mcp_host_of(&session_id, &server);
            let state = state.clone();
            tokio::task::spawn_local(async move {
                let done = match host {
                    Some(h) => h.mcp_sign_in_finish(&session_id, &server, &landing).await,
                    None => Err(EngineError::new(
                        "no_such_server",
                        format!("session {session_id} has no MCP server {server:?}"),
                    )),
                };
                state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Done {
                        id: cmd_id,
                        result: None,
                        error: done.err().map(|e| error_info(&e)),
                    }),
                );
            });
        }
        ClientFrame::McpSignOut {
            id: cmd_id,
            session_id,
            server,
        } => {
            let hosts = state.borrow().mcp_hosts(&session_id);
            let state = state.clone();
            tokio::task::spawn_local(async move {
                let mut done = Ok(false);
                for h in hosts {
                    done = h.mcp_sign_out(&session_id, &server).await;
                    if !matches!(done, Ok(false)) {
                        break;
                    }
                }
                let error = match done {
                    Ok(true) => None,
                    Ok(false) => Some(error_info(&EngineError::new(
                        "no_such_server",
                        format!("session {session_id} has no MCP server {server:?}"),
                    ))),
                    Err(e) => Some(error_info(&e)),
                };
                state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Done {
                        id: cmd_id,
                        result: None,
                        error,
                    }),
                );
            });
        }
        ClientFrame::Reload {
            id: cmd_id,
            changed,
            renamed_from,
            renamed_to,
        } => {
            // Moved now, not once it is read: a command dispatched after
            // this frame waits for it, and a directory read under way is
            // read again.
            let mut s = state.borrow_mut();
            s.generation += 1;
            let generation = s.generation;
            s.reloads.push(Reload {
                client: id,
                id: cmd_id,
                generation,
                changed,
                renamed: renamed_from.zip(renamed_to),
            });
            if !std::mem::replace(&mut s.reading, true) {
                tokio::task::spawn_local(reload(state.clone()));
            }
        }
        ClientFrame::Activity {
            id: cmd_id,
            activity,
        } => {
            let mut s = state.borrow_mut();
            let (mut task, mut report_due, mut answered, mut renewed, mut hold) =
                (None, false, Vec::new(), false, None);
            let error = match s.clients.get(&id).is_some_and(|c| c.local) {
                // Its write would be dropped with the runtime: refused, and
                // the hook notes it.
                true if s.stopping => Some(error_info(&stopping_error())),
                // A list's change (lists-and-decisions D2, D3; central
                // state D4): this daemon judges who may make it, and makes
                // it off its thread, through the store when there is one.
                true if matches!(&activity, Activity::List { .. } | Activity::ListTask { .. }) => {
                    drop(s);
                    return list_activity(state, id, cmd_id, activity);
                }
                // A report is the session's own: one that is not registered
                // (or whose harness is gone) has no status to keep.
                true if matches!(&activity, Activity::Report { session_id, .. } if s.registry.get(session_id).is_none()) => {
                    Some(error_info(&EngineError::new(
                        "not_registered",
                        "this session is not registered with the gruntas daemon, so it has no status to report to: its SessionStart hook registers it",
                    )))
                }
                true => {
                    // Read before it is taken: the turn's end consumes it.
                    if let Activity::TurnEnd { session_id } = &activity {
                        // One stopped at the spend cap gets no reminder:
                        // a reminded turn would spend on past it.
                        report_due =
                            s.registry.report_due(session_id) && !s.tasks.is_capped(session_id);
                        // Every answer it hasn't applied, at each turn's
                        // end the hook may block (R-DEC-3).
                        if !s.tasks.is_capped(session_id) {
                            (answered, renewed) = s.answered_at_turn_end(session_id);
                        }
                    }
                    let blocked = report_due || !answered.is_empty();
                    s.activity(&activity, blocked);
                    if let Activity::Usage {
                        config_home,
                        windows,
                    } = &activity
                        && windows.iter().any(|w| w.used_percent >= 100.0)
                    {
                        roll(state, &mut s, config_home);
                    }
                    if let Activity::Report { session_id, .. } = &activity {
                        task = s.registry.task(session_id).cloned().map(Box::new);
                    }
                    hold = s.held(&activity);
                    None
                }
                false => Some(error_info(&EngineError::new(
                    "local_only",
                    "a session's activity is taken on the daemon's unix socket only",
                ))),
            };
            s.send(
                id,
                "",
                control(&ServerFrame::Activity {
                    id: cmd_id,
                    error,
                    task,
                    report_due,
                    list: None,
                    answered,
                    renewed,
                    hold,
                }),
            );
        }
        ClientFrame::Lists { id: cmd_id, call } => {
            let local = state.borrow().clients.get(&id).is_some_and(|c| c.local);
            if !local {
                let error = Some(error_info(&EngineError::new(
                    "local_only",
                    "a session's lists are taken on the daemon's unix socket only",
                )));
                state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Lists {
                        id: cmd_id,
                        error,
                        reply: None,
                    }),
                );
                return;
            }
            tokio::task::spawn_local(lists_call(state.clone(), id, cmd_id, call));
        }
        ClientFrame::Direction { id: cmd_id, call } => {
            let local = state.borrow().clients.get(&id).is_some_and(|c| c.local);
            if !local {
                let error = Some(error_info(&EngineError::new(
                    "local_only",
                    "a sentence is taken on the daemon's unix socket only",
                )));
                state.borrow_mut().send(
                    id,
                    "",
                    control(&ServerFrame::Direction {
                        id: cmd_id,
                        error,
                        reply: None,
                    }),
                );
                return;
            }
            let state = state.clone();
            tokio::task::spawn_local(async move {
                // The action blocks (a start's placing, a wait for its turn).
                let answer =
                    tokio::task::spawn_blocking(move || crate::sync::direction::local(call))
                        .await
                        .unwrap_or_else(|_| {
                            Err((
                                "host_failed".into(),
                                "the daemon's action stopped before it answered".into(),
                            ))
                        });
                let frame = match answer {
                    Ok(reply) => ServerFrame::Direction {
                        id: cmd_id,
                        error: None,
                        reply: Some(Box::new(reply)),
                    },
                    Err((code, message)) => ServerFrame::Direction {
                        id: cmd_id,
                        error: Some(error_info(&EngineError::new(&code, message))),
                        reply: None,
                    },
                };
                state.borrow_mut().send(id, "", control(&frame));
            });
        }
        ClientFrame::Leave { session_id } => {
            let mut s = state.borrow_mut();
            if let Some(h) = s.hubs.get_mut(&session_id) {
                h.followers.retain(|f| *f != id);
            }
            if let Some(c) = s.clients.get_mut(&id) {
                c.outbox.forget(&session_id);
                c.joined.remove(&session_id);
            }
            s.unanswerable();
            s.tidy();
        }
        ClientFrame::Stop { id: cmd_id, force } => {
            let mut s = state.borrow_mut();
            // A background client (a sync bridge) is not someone using it.
            let others = s
                .clients
                .iter()
                .filter(|(c, x)| **c != id && !x.background)
                .count();
            let error = if s.working > 0 {
                Some(ErrorInfo {
                    code: "host_busy".into(),
                    message: format!(
                        "the gruntas server is running {} turn(s). Let them finish (gruntas server status lists them), then try again",
                        s.working
                    ),
                    http_status: None,
                    resets_at_ms: None,
                })
            } else if others > 0 && !force {
                Some(ErrorInfo {
                    code: "host_in_use".into(),
                    message: format!(
                        "{others} other client(s) are connected to the gruntas server (an open gruntas, say). Close them, or run gruntas server stop --force, and each reconnects to the next server"
                    ),
                    http_status: None,
                    resets_at_ms: None,
                })
            } else {
                None
            };
            if error.is_none() {
                s.stopping = true;
                s.wake.notify_one();
            }
            s.send(
                id,
                "",
                control(&ServerFrame::Done {
                    id: cmd_id,
                    result: None,
                    error,
                }),
            );
        }
        ClientFrame::Handover { id: cmd_id, cancel } => hand_over(state, id, cmd_id, cancel),
        ClientFrame::Stay { id: cmd_id } => stay(state, id, cmd_id),
        ClientFrame::Hello { .. } => {}
    }
}

/// `handover` (R-SRV-6): the command that starts the service, made here
/// (`Options::service_start` in tests), kept to be run once no turn runs
/// and the daemon has stopped listening; `cancel` drops it. From the unix
/// socket only: it runs a command.
fn hand_over(state: &Shared, id: u64, cmd_id: u64, cancel: bool) {
    let mut s = state.borrow_mut();
    let local = s.clients.get(&id).is_some_and(|c| c.local);
    let start = if !local {
        Err(EngineError::new(
            "local_only",
            "a handover is taken on the daemon's unix socket only",
        ))
    } else if cancel {
        Ok(None)
    } else {
        s.opts
            .service_start
            .clone()
            .map_or_else(service_start, Ok)
            .map(Some)
            .map_err(|e| EngineError::new("no_home", e))
    };
    let error = match start {
        Ok(start) => {
            s.handover = start;
            s.wake.notify_one();
            None
        }
        Err(e) => Some(error_info(&e)),
    };
    s.send(
        id,
        "",
        control(&ServerFrame::Done {
            id: cmd_id,
            result: None,
            error,
        }),
    );
}

/// `gruntas server start` (R-SRV-7): no idle exit from now on, and the
/// mode `started` — one started with no idle window too (`GRUNTAS_HOST_IDLE`
/// 0). A service's daemon keeps its mode; asked again, nothing changes.
fn stay(state: &Shared, id: u64, cmd_id: u64) {
    let mut s = state.borrow_mut();
    if s.opts.idle.take().is_some() {
        eprintln!("asked to stay up: no idle exit from now on");
        s.wake.notify_one();
    }
    if s.opts.mode.as_deref() != Some("service") {
        s.opts.mode = Some("started".into());
    }
    s.send(
        id,
        "",
        control(&ServerFrame::Done {
            id: cmd_id,
            result: None,
            error: None,
        }),
    );
}

/// Client `id` is gone; what it started runs on — but a request only it
/// could have answered is answered now, so the turn does not wait on
/// nobody.
pub(super) fn gone(state: &Shared, id: u64) {
    state.borrow_mut().drop_client(id);
}

/// A frame as it goes out: one JSON object and its newline.
pub(super) fn encode(f: &ServerFrame) -> Rc<[u8]> {
    let mut v = serde_json::to_vec(f).expect("a frame serializes");
    v.push(b'\n');
    Rc::from(v)
}

/// A control frame, queued in the session it answers for.
fn control(f: &ServerFrame) -> Out {
    Out {
        bytes: encode(f),
        seq: 0,
        log: None,
        line: false,
        slot: None,
        mark: outbox::Cursor::default(),
    }
}

/// The `lists` frame answering command `id`.
fn lists_frame(
    id: u64,
    answer: Result<gruntas_client::lists::LocalReply, gruntas_client::lists::Refusal>,
) -> ServerFrame {
    match answer {
        Ok(reply) => ServerFrame::Lists {
            id,
            error: None,
            reply: Some(Box::new(reply)),
        },
        Err(r) => ServerFrame::Lists {
            id,
            error: Some(error_info(&EngineError::new(r.code(), r.to_string()))),
            reply: None,
        },
    }
}

/// How often a waiting `decisions` call looks at the store: an answer
/// lands from another process (`sync::lists::answer`), so it is read, not
/// told.
const ANSWER_POLL: Duration = Duration::from_millis(250);

/// A session's call on this machine's lists and decisions (R-DEC-1,
/// R-DEC-3, R-DEC-4), answered on `client`: off the thread, as the store
/// is a file any process changes under its lock (`lists::Store::update`).
/// A `decisions` call that waits is answered once an answer not yet
/// applied is on a list the caller may write to, at once when one already
/// is or there is no such list, else when `wait` seconds (at most
/// `MAX_WAIT_SECONDS`) have passed.
async fn lists_call(
    state: Shared,
    client: u64,
    cmd_id: u64,
    call: gruntas_client::lists::LocalCall,
) {
    use super::lists::{Caller, Store};
    use gruntas_client::lists::{LocalCall, Refusal};
    let (dir, sessions, resolution) = {
        let s = state.borrow();
        let session = match &call {
            LocalCall::Ask { session, .. }
            | LocalCall::Decisions { session, .. }
            | LocalCall::Resolve { session, .. } => session,
        };
        let resolution = s
            .registry
            .get(session)
            .map(|r| (super::registry::project_of(r), r.clone()));
        let sessions = s
            .sessions_dir
            .clone()
            .or_else(|| crate::log::sessions_dir(&|k| std::env::var(k).unwrap_or_default()).ok());
        (
            s.opts
                .socket
                .parent()
                .unwrap_or(Path::new("/"))
                .to_path_buf(),
            sessions,
            resolution,
        )
    };
    let project = resolution.as_ref().and_then(|(r, _)| r.key());
    // A repository gaining an origin brings its local lists with it (projects
    // D6); one whose remote can't be chosen asks nothing until it is (D4).
    let adopts = resolution
        .as_ref()
        .and_then(|(r, reg)| super::registry::adopts(reg, r));
    let unresolved = match &resolution {
        Some((r @ gruntas_client::project::Resolution::Unresolved(_), _)) => r.refusal(),
        _ => None,
    };
    // The caller as the daemon knows it (D3): the session that started it
    // is its start record's, never the call's word.
    let caller = {
        let session = match &call {
            LocalCall::Ask { session, .. }
            | LocalCall::Decisions { session, .. }
            | LocalCall::Resolve { session, .. } => session.clone(),
        };
        let sessions = sessions.clone();
        tokio::task::spawn_blocking(move || Caller {
            started_by: sessions
                .as_deref()
                .and_then(|d| crate::steer::start_of(d, &session))
                .and_then(|s| s.parent),
            session,
            continues: None,
        })
        .await
        .unwrap_or_default()
    };
    if let LocalCall::Decisions {
        list,
        wait: wait @ 1..,
        ..
    } = &call
    {
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs((*wait).min(gruntas_client::lists::MAX_WAIT_SECONDS));
        loop {
            let (dir, caller, list) = (dir.clone(), caller.clone(), list.clone());
            // One that can't be read ends the wait, and the read below says why.
            let ready = tokio::task::spawn_blocking(move || {
                Store::read(&dir, jiff::Timestamp::now())
                    .ok()
                    .map(|s| super::lists::answered(&s, &caller, list.as_deref()))
            })
            .await
            .ok()
            .flatten()
            .flatten();
            if ready != Some(false)
                || tokio::time::Instant::now() >= deadline
                || !state.borrow().clients.contains_key(&client)
            {
                break;
            }
            tokio::time::sleep(
                ANSWER_POLL.min(deadline.saturating_duration_since(tokio::time::Instant::now())),
            )
            .await;
        }
    }
    let answer = tokio::task::spawn_blocking(move || {
        let now = jiff::Timestamp::now();
        let failed = |e: std::io::Error| {
            Refusal::Invalid(format!(
                "this machine's lists could not be read or written: {e}"
            ))
        };
        match &call {
            LocalCall::Decisions { .. } => {
                Store::read(&dir, now).map_err(failed).and_then(|mut s| {
                    super::lists::local(
                        &mut s,
                        &call,
                        &caller,
                        project.as_deref(),
                        now,
                        gruntas_store::new_id,
                    )
                })
            }
            // Asking and resolving change the list record: through the
            // store when there is one (central state D4).
            _ if unresolved.is_some() => Err(Refusal::Invalid(unresolved.unwrap_or_default())),
            _ => {
                super::lists::refuse_shared(&call, project.as_deref())?;
                let shared = crate::sync::shared_lists::installed();
                crate::sync::shared_lists::update(
                    &dir,
                    now,
                    shared.as_deref(),
                    project.as_deref(),
                    |s, _| {
                        if let (Some(from), Some(to)) = (&adopts, &project) {
                            s.adopt_local(from, to);
                        }
                        super::lists::local(
                            s,
                            &call,
                            &caller,
                            project.as_deref(),
                            now,
                            gruntas_store::new_id,
                        )
                    },
                )
                .unwrap_or_else(|e| Err(failed(e)))
            }
        }
    })
    .await
    .unwrap_or_else(|e| Err(Refusal::Invalid(format!("the lists call failed: {e}"))));
    let mut s = state.borrow_mut();
    if s.clients.contains_key(&client) {
        s.send(client, "", control(&lists_frame(cmd_id, answer)));
    }
}

/// A list's change (lists-and-decisions D2, D3; central state D4) from
/// client `id`: this daemon judges who may make it, and makes it off its
/// thread (`list_change`), through the store when there is one.
fn list_activity(state: &Shared, id: u64, cmd_id: u64, activity: Activity) {
    let mut s = state.borrow_mut();
    let dir = s
        .opts
        .socket
        .parent()
        .unwrap_or(Path::new("/"))
        .to_path_buf();
    let sessions = s
        .sessions_dir
        .clone()
        .or_else(|| crate::log::sessions_dir(&|k| std::env::var(k).unwrap_or_default()).ok());
    match super::lists::asker(&activity, &s.registry, &s.tasks, sessions.as_deref()) {
        Ok(who) => {
            let Some(c) = s.clients.get(&id) else { return };
            let held = (c.pending.clone(), c.settled.clone());
            held.0.set(held.0.get() + 1);
            // The session's project reconciled with its record first (a
            // rename, a fallback alias: projects D7, D8, D11), but in a
            // teammate's task's repository.
            let reconciles = super::tasks::activity_session(&activity)
                .and_then(|session| s.registry.get(session))
                .filter(|r| {
                    r.cwd
                        .as_deref()
                        .is_none_or(|c| !crate::worktree::in_apart(Path::new(c)))
                })
                .map(super::registry::project_of);
            drop(s);
            tokio::task::spawn_local(list_change(
                state.clone(),
                id,
                cmd_id,
                dir,
                (activity, reconciles),
                who,
                held,
            ));
        }
        Err(r) => {
            let error = Some(error_info(&EngineError::new(r.code(), r.to_string())));
            s.send(
                id,
                "",
                control(&ServerFrame::Activity {
                    id: cmd_id,
                    error,
                    task: None,
                    report_due: false,
                    list: None,
                    answered: Vec::new(),
                    renewed: false,
                    hold: None,
                }),
            );
        }
    }
}

/// A session's list change (`Activity::List` or `ListTask`) by `who`, made
/// off the daemon's thread (`lists::take`: it may read and write the
/// store), answered on `client`.
async fn list_change(
    state: Shared,
    client: u64,
    cmd_id: u64,
    dir: PathBuf,
    (activity, reconciles): (Activity, Option<gruntas_client::project::Resolution>),
    who: super::lists::Asker,
    (pending, settled): (Rc<std::cell::Cell<u32>>, Rc<Notify>),
) {
    let done = tokio::task::spawn_blocking(move || {
        let shared = crate::sync::shared_lists::installed();
        if let Some(r) = reconciles {
            crate::sync::projects::reconcile(&dir, shared.as_deref(), r);
        }
        super::lists::take(
            &dir,
            &activity,
            &who,
            shared.as_deref(),
            jiff::Timestamp::now(),
        )
    })
    .await
    .unwrap_or_else(|e| {
        Err(gruntas_client::lists::Refusal::Invalid(format!(
            "the list's change failed: {e}"
        )))
    });
    let (list, answered, error) = match done {
        Ok((l, a)) => (Some(Box::new(l)), a, None),
        Err(r) => (
            None,
            Vec::new(),
            Some(error_info(&EngineError::new(r.code(), r.to_string()))),
        ),
    };
    let mut s = state.borrow_mut();
    if s.clients.contains_key(&client) {
        s.send(
            client,
            "",
            control(&ServerFrame::Activity {
                id: cmd_id,
                error,
                task: None,
                report_due: false,
                list,
                answered,
                renewed: false,
                hold: None,
            }),
        );
    }
    // Whether or not the client is still here, so its connection is let go.
    pending.set(pending.get().saturating_sub(1));
    settled.notify_one();
}

/// A `line` frame around `json`, the line already encoded: built by hand so
/// a frame published to many followers is encoded once, with only the
/// runner's `cmd` told apart. Its field order is `ServerFrame::Line`'s.
fn line_out(
    json: &str,
    line: &StreamLine,
    session: &str,
    cmd: Option<u64>,
    seq: u64,
    own_log: Option<&Rc<str>>,
) -> Out {
    let mut v = Vec::with_capacity(json.len() + session.len() + 64);
    v.extend_from_slice(b"{\"type\":\"line\",\"line\":");
    v.extend_from_slice(json.as_bytes());
    if !session.is_empty() {
        v.extend_from_slice(b",\"session\":");
        v.extend_from_slice(&serde_json::to_vec(session).expect("a string serializes"));
    }
    if let Some(c) = cmd {
        v.extend_from_slice(format!(",\"cmd\":{c}").as_bytes());
    }
    if seq > 0 {
        v.extend_from_slice(format!(",\"seq\":{seq}").as_bytes());
    }
    v.extend_from_slice(b"}\n");
    Out {
        bytes: Rc::from(v),
        seq,
        log: own_log.cloned(),
        line: true,
        slot: outbox::slot_of(line),
        mark: outbox::Cursor::default(),
    }
}

fn status(s: &State) -> HostStatus {
    let mut hubs: Vec<(&String, &Hub)> = s.hubs.iter().collect();
    hubs.sort_by_key(|(_, h)| std::cmp::Reverse(h.seen));
    HostStatus {
        pid: std::process::id(),
        gruntas_version: s.opts.gruntas_version.clone(),
        protocol_version: PROTOCOL_VERSION,
        socket: s.opts.socket.display().to_string(),
        uptime_ms: s.started.elapsed().as_millis() as u64,
        clients: s.clients.values().filter(|c| !c.background).count() as u32,
        idle_exit_ms: s.opts.idle.map(|d| d.as_millis() as u64),
        websocket: s.websocket.as_ref().map(|(a, _)| a.to_string()),
        queued_bytes: s.clients.values().map(|c| c.outbox.bytes() as u64).sum(),
        caught_up: s.caught_up,
        background: Some(s.hosts.values().map(|h| h.background()).sum()),
        background_sessions: Some(
            s.hosts
                .values()
                .flat_map(|h| h.background_sessions())
                .collect(),
        ),
        bridged: s
            .opts
            .bridged
            .as_ref()
            .and_then(|b| b.lock().map(|s| s.iter().cloned().collect()).ok()),
        mode: s.opts.mode.clone(),
        takeover_pending: s.handover.is_some(),
        last_announced_ms: s
            .opts
            .announced
            .as_ref()
            .map(|a| a.load(std::sync::atomic::Ordering::Relaxed))
            .filter(|at| *at > 0)
            .map(|at| (jiff::Timestamp::now().as_millisecond() - at).max(0) as u64),
        // Running as a prompt to it is refused as busy: held by a turn on any
        // of the hosts, from its acceptance to its command's end, not just
        // between its `turn.started` and `turn.completed`.
        sessions: hubs
            .into_iter()
            .map(|(id, h)| HostSession {
                session_id: id.clone(),
                running: h.running || s.hosts.values().any(|x| x.holds(id)),
                clients: h.followers.len() as u32,
                answering: s.answering(h),
            })
            .collect(),
    }
}

/// The host for clients in `cwd` that do or do not answer approvals, made
/// on first need. Its between-turns frames (`Host::watch`) go to each
/// session's followers.
///
/// A new directory's configuration is read on the blocking pool: the
/// config file, the instances and the keys' paths are file reads, and on a
/// slow disk they would stall every other session's stream (R-LAG-9). Two
/// clients asking for the same new directory at once each read it; the
/// first back makes the host and the second takes that one.
async fn host_for(state: &Shared, cwd: &Path, answers: bool) -> Result<Rc<Host>, EngineError> {
    let key = (cwd.to_path_buf(), answers);
    if let Some(h) = state.borrow().hosts.get(&key) {
        return Ok(h.clone());
    }
    let cfg = loop {
        let (factory, generation) = {
            let s = state.borrow();
            (s.factory.clone(), s.generation)
        };
        let dir = cwd.to_path_buf();
        let cfg = tokio::task::spawn_blocking(move || factory(&dir, answers))
            .await
            .map_err(|e| {
                EngineError::new(
                    "host_failed",
                    format!("the host's configuration could not be read: {e}"),
                )
            })??;
        if let Some(h) = state.borrow().hosts.get(&key) {
            return Ok(h.clone());
        }
        // A reload ran while it was read: what was read may be what the
        // reload replaced.
        if state.borrow().generation == generation {
            break cfg;
        }
    };
    let dir = cfg.sessions_dir.clone();
    let host = Rc::new(Host::new(cfg));
    let mut s = state.borrow_mut();
    s.sessions_dir.get_or_insert(dir);
    s.hosts.insert(key, host.clone());
    let mut watch = host.watch();
    let weak = Rc::downgrade(state);
    tokio::task::spawn_local(async move {
        loop {
            let line = match watch.recv().await {
                Ok(l) => l,
                // What was missed may be a last job's end, which tidies:
                // tidied all the same, so nothing is held up for it.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let Some(state) = weak.upgrade() else { break };
                    let mut s = state.borrow_mut();
                    s.tidy();
                    s.wake.notify_one();
                    continue;
                }
                Err(_) => break,
            };
            let Some(state) = weak.upgrade() else { break };
            let mut s = state.borrow_mut();
            // A child's line between turns — a backend's agent run in the
            // background — is its parent's session's, as a turn's are
            // (`publish`): numbered with the parent's and sent in it, so
            // its followers, and a sync bridge's chunks, have it (R-SUB-6).
            let own = line.session_id();
            let root = s
                .hubs
                .get_key_value(own)
                .or_else(|| s.hubs.iter().find(|(_, h)| h.children.contains(own)))
                .map(|(id, h)| (id.clone(), h.followers.clone()));
            if let Some((session, followers)) = root {
                let seq = s.next_seq(&session);
                let json = serde_json::to_string(&line).expect("a stream line serializes");
                for f in followers {
                    s.send(
                        f,
                        &session,
                        line_out(&json, &line, &session, None, seq, None),
                    );
                }
            }
        }
    });
    Ok(host)
}

/// A `reload` sent and not yet answered.
struct Reload {
    client: u64,
    id: u64,
    generation: u64,
    changed: Option<String>,
    renamed: Option<(String, String)>,
}

/// `reload`: every host's instances read again, the way each was made,
/// each reload answered once what was read for it is applied.
///
/// The config file and the keys are read on the blocking pool, as a new
/// directory's are (`host_for`): on a slow disk the read would stall every
/// session's stream (R-LAG-9). One read at a time, so none applies over a
/// later one: those sent while one is read share the next, which has
/// everything each would, and each applies its own `changed` or rename on
/// it in the order sent. However many are sent, at most one is read and
/// one batch waits, so a command held for them waits two reads at most.
async fn reload(state: Shared) {
    loop {
        let (batch, first, factory) = {
            let mut s = state.borrow_mut();
            let batch = std::mem::take(&mut s.reloads);
            if batch.is_empty() {
                s.reading = false;
                return;
            }
            (batch, s.hosts.keys().next().cloned(), s.factory.clone())
        };
        // The instances are the config's and the environment's, not a
        // directory's: read once, and given to every host there is once
        // it is back, or to none when the read fails.
        let read = match first {
            None => Ok(None),
            Some((cwd, answers)) => {
                match tokio::task::spawn_blocking(move || factory(&cwd, answers)).await {
                    Err(e) => Err(EngineError::new(
                        "host_failed",
                        format!("the host's configuration could not be read: {e}"),
                    )),
                    Ok(cfg) => cfg.map(|c| Some(c.registry)),
                }
            }
        };
        let mut s = state.borrow_mut();
        if let Ok(Some(registry)) = &read {
            for r in &batch {
                for host in s.hosts.values() {
                    match &r.renamed {
                        Some((from, to)) => host.set_registry_renamed(registry.clone(), from, to),
                        None => host.set_registry(registry.clone(), r.changed.as_deref()),
                    }
                }
            }
        }
        if let Some(last) = batch.last() {
            s.reloaded.send_replace(last.generation);
        }
        let error = read.err().map(|e| error_info(&e));
        for r in batch {
            s.send(
                r.client,
                "",
                control(&ServerFrame::Done {
                    id: r.id,
                    result: None,
                    error: error.clone(),
                }),
            );
        }
    }
}

/// Waits for every reload sent before `after` was taken to settle: a
/// command runs on what the reloads before it read, in the order sent —
/// an interrupt too, which would otherwise find no turn from a prompt
/// still held, and let it run.
async fn reloaded(state: &Shared, after: u64) {
    let mut settled = state.borrow().reloaded.subscribe();
    let _ = settled.wait_for(|g| *g >= after).await;
}

/// The session a command names.
fn named(cmd: &Command) -> Option<&str> {
    match cmd {
        Command::Prompt { session_id, .. }
        | Command::SwitchModel { session_id, .. }
        | Command::PutImage { session_id, .. } => session_id.as_deref(),
        Command::Interrupt { session_id, .. }
        | Command::Steer { session_id, .. }
        | Command::Approve { session_id, .. }
        | Command::Fork { session_id, .. }
        | Command::Continue { session_id, .. } => Some(session_id),
    }
}

impl State {
    /// The registry and the status written on the way out, when a write of
    /// either may still be queued, under their locks (`serve`).
    fn save_on_exit(&self, dir: &Path) {
        let mut last = self
            .registry_written
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.registry_seq > *last {
            match self.registry.save(dir) {
                Ok(()) => *last = self.registry_seq,
                Err(e) => eprintln!("the registrations cannot be written: {e}"),
            }
        }
        // And the status, likewise.
        let mut last = self.tasks_written.lock().unwrap_or_else(|e| e.into_inner());
        if self.tasks_changed || self.tasks_seq > *last {
            if let Err(e) = self.tasks.save(dir) {
                eprintln!("the status cannot be written: {e}");
            }
            *last = self.tasks_seq;
        }
    }

    /// Auto-upgrade's restart decision (`upgrade::Tracker::decide`), asked
    /// at every sweep with what upgrade-idle counts now. A restart decided
    /// wakes the serve loop, which takes no new turn from then and exits.
    fn decide_restart(&mut self) {
        let Some(opts) = self.opts.upgrade.as_ref() else {
            return;
        };
        if self.restart.is_some() || self.stopping {
            return;
        }
        let quiet = super::upgrade::Quiet {
            turns: self.working,
            clients: self.clients.values().filter(|c| !c.background).count(),
            lookers: self
                .clients
                .values()
                .filter(|c| !c.background && !c.used)
                .count(),
            busy_backends: self.hosts.values().map(|h| h.background() as usize).sum(),
            spawned: self.tasks.at_work(),
            commands: crate::sync::commands::in_flight(),
            moving: self.moving.values().filter(|(_, _, done)| !done).count(),
            held_prompts: self.holding.len(),
            list_changes: self.clients.values().map(|c| c.pending.get()).sum(),
            handover: self.handover.is_some(),
        };
        // One that exits idle restarts as it does (R-AUP-10); `server
        // start` drops its window, and the quiet is counted from then. What
        // it did meanwhile is remembered: work since it started holds the
        // fresh restart.
        if self.opts.idle.is_some() {
            self.upgrade.reset(quiet);
            return;
        }
        if let Some(r) = self.upgrade.decide(opts, quiet, Instant::now()) {
            // A command from another device that started since is run
            // first; from here none starts.
            if !crate::sync::commands::hold_for_restart() {
                return;
            }
            eprintln!("upgrade-idle: restarting onto {}", r.version);
            self.restart = Some(r);
            // No turn starts from here: a prompt that arrives before the
            // serve loop wakes is refused as on any way out (R-AUP-8).
            self.stopping = true;
            self.wake.notify_one();
        }
    }

    /// Why it exits now, when it does: restarting onto a staged release,
    /// asked to stop, or told to hand over and no turn runs — an open
    /// client then reconnects to the service's daemon, as after a forced
    /// `stop`.
    fn ending(&self) -> Option<&'static str> {
        if self.restart.is_some() {
            Some("upgrade-idle: restarting onto the staged release")
        } else if self.stopping {
            Some("asked to stop: exiting")
        } else if self.handover.is_some() && self.working == 0 {
            Some("no turn running: handing over to the service")
        } else {
            None
        }
    }

    /// A prompt's first line named its session: whoever lost it on the way
    /// follows it by its `clientRef` now. Answers the attaches waiting.
    fn name_ref(&mut self, client_ref: Option<&str>, session: &str) -> Vec<(u64, u64)> {
        match client_ref.and_then(|c| self.refs.get_mut(c)) {
            Some(x) if x.session.is_none() => {
                x.session = Some(session.to_string());
                std::mem::take(&mut x.waiting)
            }
            _ => Vec::new(),
        }
    }

    /// A prompt ended, or never ran: one that named no session tells the
    /// attaches waiting on its `clientRef` why — `error`, else that no turn
    /// began — and every later one.
    fn settle_ref(&mut self, client_ref: Option<&str>, error: Option<ErrorInfo>) {
        let Some(x) = client_ref
            .and_then(|c| self.refs.get_mut(c))
            .filter(|x| x.session.is_none())
        else {
            return;
        };
        let e = error.unwrap_or_else(|| {
            error_info(&EngineError::new(
                "not_started",
                "the prompt ended before a turn started. Send it again",
            ))
        });
        x.failed = Some(e.clone());
        let waiting = std::mem::take(&mut x.waiting);
        for (c, a) in waiting {
            self.send(
                c,
                "",
                control(&ServerFrame::Attached {
                    id: a,
                    session_id: String::new(),
                    running: false,
                    error: Some(e.clone()),
                }),
            );
        }
    }

    /// The session's hub, made on first need, with `client` following it.
    fn follow(&mut self, session: &str, host: &Rc<Host>, client: u64) -> &mut Hub {
        let seen = self.next_hub;
        let cap = self.opts.replay_cap;
        let hub = self.hubs.entry(session.to_string()).or_insert_with(|| Hub {
            host: host.clone(),
            followers: Vec::new(),
            turn: Tail::new(cap),
            running: false,
            in_flight: 0,
            head: None,
            children: HashSet::new(),
            base: 0,
            end: None,
            offsets: VecDeque::new(),
            seen,
            ended: None,
        });
        if hub.seen == seen {
            self.next_hub += 1;
        }
        if self.clients.contains_key(&client) && !hub.followers.contains(&client) {
            hub.followers.push(client);
        }
        hub
    }

    /// Queues `out` for `client` in `session`'s queue. A client past its cap
    /// is caught up from its cursor once it reads again; one that does not
    /// read even its answers is let go.
    fn send(&mut self, client: u64, session: &str, mut out: Out) {
        // A control frame is marked with where its session stands, to be
        // put back at that place should the client be caught up past it.
        if !out.line {
            out.mark = outbox::Cursor {
                seq: self.seqs.get(session).copied().unwrap_or(0),
                log: self
                    .hubs
                    .get(session)
                    .and_then(|h| h.head.as_deref())
                    .map(Rc::from),
            };
        }
        let Some(c) = self.clients.get(&client) else {
            return;
        };
        match c.outbox.push(session, out) {
            Pushed::Queued | Pushed::Dropped => {}
            Pushed::FellBehind(cursor) => {
                // Caught up once the transport has handed on what it could
                // (`Outbox::due`, then `resync`).
                eprintln!(
                    "client {client} fell behind on session {session} at seq {}: its queue is dropped to its cursor",
                    cursor.seq
                );
                self.caught_up += 1;
            }
            Pushed::Overflow => {
                eprintln!("client {client} reads nothing, not even its answers: letting it go");
                self.drop_client(client);
            }
        }
    }

    /// The session's next `line.seq`.
    fn next_seq(&mut self, session: &str) -> u64 {
        let n = self.seqs.entry(session.to_string()).or_insert(0);
        *n += 1;
        *n
    }

    /// What `session`'s turn's end hands it: its answered decisions not
    /// yet applied, and whether a person's answer replacing a rule answer
    /// among them was not handed before, which blocks even right after
    /// another block, once (the assistant's D10). A store not read hands
    /// nothing and leaves what was handed.
    fn answered_at_turn_end(
        &mut self,
        session: &str,
    ) -> (Vec<gruntas_client::lists::Decision>, bool) {
        // blocking: a small file, read as the registry is.
        let Ok(answered) = super::lists::Store::read(
            self.opts.socket.parent().unwrap_or(Path::new("/")),
            jiff::Timestamp::now(),
        )
        .map(|l| l.answered_for(session)) else {
            return (Vec::new(), false);
        };
        let mut handed = self.handed.remove(session).unwrap_or_default();
        let renewed = super::lists::Store::renewed(&mut handed, &answered);
        if !handed.is_empty() {
            self.handed.insert(session.to_string(), handed);
        }
        (answered, renewed)
    }

    /// A permission prompt held for the phone (the Telegram spec, D12):
    /// opened when `a` is a registered session's, with its tool, and this
    /// machine's `permissions` is on, its decision's id for the hook to wait
    /// on. A session's held prompt is withdrawn once its own dialog answered
    /// it: the end of the call it was for (`permission::call_key`), or of the
    /// turn or the session. Both done here, before the next frame.
    fn held(&mut self, a: &Activity) -> Option<String> {
        let dir = self
            .opts
            .socket
            .parent()
            .unwrap_or(Path::new("/"))
            .to_path_buf();
        let now = jiff::Timestamp::now();
        if let Activity::PermissionRequest {
            session_id,
            tool_name: Some(tool),
            tool_input,
        } = a
        {
            let (attendance, project) = self
                .registry
                .get(session_id)
                .map(|r| (r.attendance, super::registry::project_of(r).key()))?;
            let sessions = self.sessions_dir.clone().or_else(|| {
                crate::log::sessions_dir(&|k| std::env::var(k).unwrap_or_default()).ok()
            })?;
            let input = tool_input.clone().unwrap_or(serde_json::Value::Null);
            // blocking: a small file, as a list's change is.
            return match super::held::open(
                &dir,
                &sessions,
                session_id,
                tool,
                &input,
                attendance,
                project.as_deref(),
                now,
            ) {
                Ok(Some(id)) => {
                    self.holding.insert(session_id.clone());
                    Some(id)
                }
                Ok(None) => None,
                Err(e) => {
                    eprintln!(
                        "gruntas: session {session_id}'s permission prompt was not held for the phone: {e}"
                    );
                    None
                }
            };
        }
        let (session, prompt) = match a {
            Activity::ToolEnd {
                session_id,
                prompt: Some(p),
                ..
            }
            | Activity::HeavyEnd {
                session_id,
                prompt: Some(p),
                ..
            } => (session_id, Some(p.as_str())),
            Activity::TurnEnd { session_id } | Activity::Deregister { session_id } => {
                (session_id, None)
            }
            _ => return None,
        };
        if self.holding.contains(session) {
            if prompt.is_none() {
                self.holding.remove(session);
            }
            super::held::withdraw(&dir, session, prompt, now);
        }
        None
    }

    /// Takes one session's activity: its heavy commands counted
    /// (`builds::RUNNING`), its account's usage windows written to the usage
    /// record (R-KIT-7), the registry, with the entries whose harness has
    /// gone pruned, written off the thread when it changed (R-LAG-9), and
    /// the session's status (`tasks`), its turn's end as it was answered
    /// (`report_due`), its git context due again, and the launched sessions
    /// now done stopped.
    fn activity(&mut self, a: &Activity, report_due: bool) {
        // The session rollover stopped on its old account ends there, and
        // goes on, the same session, on its new one.
        if let Activity::Deregister { session_id } = a
            && self.moving.values().any(|(s, _, _)| s == session_id)
        {
            return;
        }
        // Ended, not moved: the replacements it was handed are forgotten.
        if let Activity::Deregister { session_id } = a {
            self.handed.remove(session_id);
        }
        {
            let mut running = crate::builds::RUNNING
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match a {
                Activity::HeavyStart {
                    session_id,
                    tool_call_id,
                } => running.start(session_id, tool_call_id, std::time::Instant::now()),
                Activity::HeavyEnd {
                    session_id,
                    tool_call_id,
                    ..
                } => running.end(session_id, tool_call_id),
                Activity::TurnEnd { session_id } | Activity::Deregister { session_id } => {
                    running.end_session(session_id)
                }
                Activity::Register(_)
                | Activity::Usage { .. }
                | Activity::ToolEnd { .. }
                | Activity::Report { .. }
                | Activity::PermissionRequest { .. }
                | Activity::Active { .. }
                | Activity::Launched { .. }
                | Activity::Continued { .. }
                | Activity::List { .. }
                | Activity::ListTask { .. } => {}
            }
        }
        if let (
            Activity::Usage {
                config_home,
                windows,
            },
            Some(usage),
        ) = (a, &self.opts.usage)
        {
            // Seen now, as it arrived: writes on the blocking pool may run
            // out of order, and the later report must still win.
            let (usage, config_home, windows, now) = (
                usage.clone(),
                config_home.clone(),
                windows.clone(),
                gruntas_store::now_ms(),
            );
            // The attended sessions the Launcher started on this account,
            // to tell where `/exit` continues should it run low (D5).
            let home = crate::usage::home_key(&config_home);
            let on_it: Vec<_> = self
                .registry
                .sessions()
                .filter(|r| {
                    r.config_home
                        .as_deref()
                        .is_some_and(|h| crate::usage::home_key(h) == home)
                })
                .cloned()
                .collect();
            let tell = self
                .opts
                .accounts
                .clone()
                .zip(self.opts.socket.parent().map(Path::to_path_buf))
                .filter(|_| !on_it.is_empty());
            let accounts = self.opts.accounts.clone();
            if !windows.is_empty() {
                tokio::task::spawn_blocking(move || {
                    // Under the account's login, which rollover reads, not
                    // its home alone.
                    if let Some(Err(e)) = accounts.map(|a| a().and_then(|r| usage.link_homes(&r))) {
                        eprintln!("the accounts' homes could not be tied to their logins: {e}");
                    }
                    let before = tell.as_ref().map(|_| usage.read());
                    match usage.record_windows(&config_home, &windows, now) {
                        Ok(login) => {
                            if let (Some((accounts, daemon)), Some(before)) = (tell, before) {
                                tell_next(
                                    &daemon,
                                    &accounts,
                                    &before,
                                    &usage.read(),
                                    &login,
                                    &windows,
                                    &on_it,
                                    now,
                                );
                            }
                        }
                        Err(e) => eprintln!("usage windows for {config_home} not recorded: {e}"),
                    }
                });
            }
        }
        // A launched harness on a new session id: its queued account
        // continues that one (`attended::follow`).
        if let Activity::Register(r) = a
            && let Some(pid) = r.harness_pid
            && let Some(daemon) = self.opts.socket.parent().map(Path::to_path_buf)
            && self.opts.accounts.is_some()
        {
            let (session, transcript) = (r.session_id.clone(), r.transcript_path.clone());
            tokio::task::spawn_blocking(move || {
                if let Err(e) =
                    crate::attended::follow(&daemon, pid, &session, transcript.as_deref())
                {
                    eprintln!("session {session}'s queued account was not moved onto it: {e}");
                }
            });
        }
        self.sign(a);
        let applied = self.registry.apply(a);
        let now = super::tasks::now();
        if self.tasks.apply(a, &now) {
            self.tasks_changed = true;
        }
        if let Activity::TurnEnd { session_id } = a {
            self.tasks_changed |= self.tasks.turn_end(session_id, report_due, &now);
        }
        // The registry forgets a report with its session; the Task keeps
        // it, taken before the prune below can drop a session whose harness
        // exited as it sent its last report.
        if let Activity::Report { session_id, .. } = a
            && let Some(reported) = self.registry.task(session_id)
            && self.tasks.take_reported(reported)
        {
            self.tasks_changed = true;
        }
        let changed = applied | self.registry.prune(super::registry::alive);
        if let Some(id) = activity_session(a) {
            match self.registry.get(id) {
                Some(_) => self.git.entry(id.to_string()).or_default().due = true,
                None => drop(self.git.remove(id)),
            }
        }
        if changed {
            self.registry_changed();
        }
        self.stop_finished();
    }

    /// A session's sign that a second repository is its project's sibling
    /// (projects D15): a tool call's directory outside its own, or a pull
    /// request it reported. Each looked at once a session, off the thread.
    fn sign(&mut self, a: &Activity) {
        /// The most a session's signs are looked at: past it, no more.
        const MOST_SIGNS: usize = 64;
        /// The most sessions whose signs are kept, and looks under way at
        /// once: past them a sign waits for the session's next call.
        const MOST_SESSIONS: usize = 256;
        const AT_ONCE: usize = 2;
        static UNDER_WAY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let (session, touched, pr) = match a {
            Activity::ToolEnd {
                session_id,
                dir: Some(d),
                ..
            } => (session_id, Some(d.clone()), None),
            Activity::Report {
                session_id, report, ..
            } if report.pr.is_some() => (session_id, None, report.pr.clone()),
            Activity::Deregister { session_id } => {
                self.signed.remove(session_id);
                return;
            }
            _ => return,
        };
        let Some(home) = self
            .registry
            .get(session)
            .and_then(|r| r.cwd.clone())
            .filter(|h| Path::new(h).is_absolute())
        else {
            return;
        };
        // Under its own directory: its own repository.
        if touched
            .as_deref()
            .is_some_and(|d| !Path::new(d).is_absolute() || Path::new(d).starts_with(&home))
        {
            return;
        }
        let key = touched.clone().or_else(|| pr.clone()).unwrap_or_default();
        if self
            .signed
            .get(session)
            .is_some_and(|seen| seen.len() >= MOST_SIGNS || seen.contains(&key))
            || (!self.signed.contains_key(session) && self.signed.len() >= MOST_SESSIONS)
        {
            return;
        }
        let Some(dir) = self.opts.socket.parent().map(Path::to_path_buf) else {
            return;
        };
        if UNDER_WAY.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= AT_ONCE {
            UNDER_WAY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        self.signed.entry(session.clone()).or_default().insert(key);
        tokio::task::spawn_blocking(move || {
            crate::sync::suggestions::sign(
                &dir,
                &home,
                touched.as_deref(),
                pr.as_deref(),
                jiff::Timestamp::now(),
            );
            UNDER_WAY.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        });
    }

    /// The launched background sessions that are done stopped, off the
    /// thread (R-RUN-3).
    fn stop_finished(&mut self) {
        let moving = &self.moving;
        let (due, changed) = self
            .tasks
            .to_stop(|id| moving.get(id).map(|(_, _, done)| !done));
        self.tasks_changed |= changed;
        for (id, launch) in due {
            tokio::task::spawn_blocking(move || match super::tasks::stop(&id, &launch) {
                Ok(()) => eprintln!("stopped background session {id}: its task is done"),
                Err(e) => eprintln!(
                    "background session {id} is done but was not stopped: {e}. Stop it with claude stop {id} on its account ({})",
                    launch.config_home.as_deref().unwrap_or("Claude Code's own")
                ),
            });
        }
    }

    /// The sweep's work on the daemon's thread: harnesses gone, the git
    /// reads due (session and directory) and marked under way, and the
    /// status written off the thread when it changed.
    fn sweep(&mut self) -> Vec<(String, PathBuf)> {
        let now = super::tasks::now();
        self.moving
            .retain(|_, (_, at, done)| at.elapsed() < if *done { MOVE_SETTLE } else { MOVE_STUCK });
        if self.registry.prune(super::registry::alive) {
            self.registry_changed();
        }
        let registry = &self.registry;
        if self.tasks.vanished(|id| registry.get(id).is_some(), &now) {
            self.tasks_changed = true;
        }
        // A registration with no harness process to watch reads Quiet once
        // its hooks and its transcript are silent (W1 D7): its transcript
        // stat'ed off the thread (`quiet`), once a `QUIET_EVERY`.
        if self
            .quiet_checked
            .is_none_or(|at| at.elapsed() >= QUIET_EVERY)
        {
            self.quiet_checked = Some(Instant::now());
            self.unwatched = registry
                .sessions()
                .filter(|r| r.harness_pid.is_none())
                .map(|r| (r.session_id.clone(), r.transcript_path.clone()))
                .collect();
        }
        self.stop_finished();
        let registry = &self.registry;
        self.git.retain(|id, _| registry.get(id).is_some());
        self.signed.retain(|id, _| registry.get(id).is_some());
        let mut reads = Vec::new();
        for (id, c) in &mut self.git {
            if !c.due || c.running || c.last.is_some_and(|at| at.elapsed() < GIT_EVERY) {
                continue;
            }
            c.due = false;
            if let Some(cwd) = registry
                .get(id)
                .and_then(|r| r.cwd.as_deref())
                .filter(|d| Path::new(d).is_absolute())
            {
                c.running = true;
                c.last = Some(Instant::now());
                reads.push((id.clone(), PathBuf::from(cwd)));
            }
        }
        if std::mem::take(&mut self.tasks_changed) {
            self.tasks_seq += 1;
            let (seq, tasks, written) = (
                self.tasks_seq,
                self.tasks.clone(),
                self.tasks_written.clone(),
            );
            let dir = self
                .opts
                .socket
                .parent()
                .unwrap_or(Path::new("/"))
                .to_path_buf();
            tokio::task::spawn_blocking(move || {
                let mut last = written.lock().unwrap_or_else(|e| e.into_inner());
                if seq <= *last {
                    return;
                }
                match tasks.save(&dir) {
                    Ok(()) => *last = seq,
                    Err(e) => eprintln!(
                        "{} cannot be written: {e}",
                        dir.join(super::tasks::FILE).display()
                    ),
                }
            });
        }
        reads
    }

    /// The registry changed: written off the thread, in order.
    fn registry_changed(&mut self) {
        self.registry_seq += 1;
        let (seq, bytes, written) = (
            self.registry_seq,
            self.registry.to_json(),
            self.registry_written.clone(),
        );
        let dir = self
            .opts
            .socket
            .parent()
            .unwrap_or(Path::new("/"))
            .to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut last = written.lock().unwrap_or_else(|e| e.into_inner());
            if seq <= *last {
                return;
            }
            match super::registry::save_json(&dir, &bytes) {
                Ok(()) => *last = seq,
                Err(e) => eprintln!(
                    "{} cannot be written: {e}",
                    dir.join(super::registry::FILE).display()
                ),
            }
        });
    }

    /// Lets `client` go: its outbox closes once what it has is handed on,
    /// and it follows nothing.
    fn drop_client(&mut self, client: u64) {
        let Some(c) = self.clients.remove(&client) else {
            return;
        };
        c.outbox.close();
        for h in self.hubs.values_mut() {
            h.followers.retain(|f| *f != client);
        }
        self.unanswerable();
        self.tidy();
        self.wake.notify_one();
    }

    /// Whether any client following `hub` answers approval requests.
    fn answered(&self, hub: &Hub) -> bool {
        hub.followers
            .iter()
            .any(|f| self.clients.get(f).is_some_and(|c| c.answers))
    }

    /// How many clients following `hub` answer approval requests.
    fn answering(&self, hub: &Hub) -> u32 {
        hub.followers
            .iter()
            .filter(|f| self.clients.get(f).is_some_and(|c| c.answers))
            .count() as u32
    }

    /// Denies the waiting requests of every session no answering client
    /// follows any more.
    fn unanswerable(&self) {
        for (id, hub) in &self.hubs {
            if hub.running && !self.answered(hub) {
                let mut all: Vec<String> = hub.children.iter().cloned().collect();
                all.push(id.clone());
                hub.host.deny_waiting(&all);
            }
        }
    }

    /// Lets go of the sessions nothing follows or runs, and the hosts no
    /// session of this daemon is on — each with its backend processes. A
    /// session with background work running on any host is kept, and a
    /// host with jobs running is never let go: that would stop them, and
    /// they outlive the client that started them, and the turns of the
    /// session that run on another host since. A count dropping to none
    /// tidies again.
    /// The hosts that may hold `session`'s MCP pool: the one its hub runs
    /// on, then the rest (a hub a following client made is on that client's
    /// host, and the turns ran on another).
    fn mcp_hosts(&self, session: &str) -> Vec<Rc<Host>> {
        let first = self.hubs.get(session).map(|h| h.host.clone());
        first
            .into_iter()
            .chain(self.hosts.values().cloned())
            .collect()
    }

    /// The host whose MCP pool for `session` holds `server`.
    fn mcp_host_of(&self, session: &str, server: &str) -> Option<Rc<Host>> {
        self.mcp_hosts(session)
            .into_iter()
            .find(|h| h.mcp_status(session).iter().any(|s| s.name == server))
    }

    fn tidy(&mut self) {
        let clients = &self.clients;
        self.hubs.retain(|id, h| {
            h.running
                || h.in_flight > 0
                || !h.followers.is_empty()
                || clients.values().any(|c| c.joined.contains_key(id))
        });
        let idle: Vec<(PathBuf, bool)> = self
            .hosts
            .iter()
            .filter(|(_, h)| Rc::strong_count(h) == 1)
            .map(|(k, _)| k.clone())
            .collect();
        for k in idle {
            if let Some(h) = self.hosts.remove(&k) {
                tokio::task::spawn_local(async move { h.shutdown().await });
            }
        }
    }

    /// A streaming command in `session` is over. With none left its
    /// followers are told it settled; and a turn that started and never
    /// logged its end — its log write failed — is over all the same, since
    /// every turn is a streaming command: the hub, its replay and the turn
    /// hook are told so, rather than left running.
    fn unregister(&mut self, session: &str) {
        let Some(h) = self.hubs.get_mut(session) else {
            return;
        };
        h.in_flight = h.in_flight.saturating_sub(1);
        if h.in_flight > 0 {
            return;
        }
        let stuck = h.running;
        if stuck {
            h.running = false;
            h.turn.logged(true);
        }
        let followers = h.followers.clone();
        for f in followers {
            self.send(
                f,
                session,
                control(&ServerFrame::Settled {
                    session: session.to_string(),
                }),
            );
        }
        if stuck && let Some(tx) = &self.opts.turns {
            let _ = tx.send(TurnEvent {
                session: session.to_string(),
                running: false,
            });
        }
    }

    /// One frame of a command run for `client` in `root`'s session — a
    /// subagent's frames included, which are the parent's turn's. Numbered,
    /// encoded once, and queued for every follower: nothing between the
    /// host's stream and the socket writes anywhere (R-LAG-1).
    fn publish(&mut self, root: &str, host: &Rc<Host>, client: u64, cmd: u64, line: StreamLine) {
        let seq = self.next_seq(root);
        let hub = self.follow(root, host, client);
        let own = line.session_id() == root;
        if !own {
            hub.children.insert(line.session_id().to_string());
        }
        let json = serde_json::to_string(&line).expect("a stream line serializes");
        let mut own_log: Option<Rc<str>> = None;
        // The session's own turn started (`true`) or ended.
        let mut turned: Option<bool> = None;
        if let StreamLine::Log(ev) = &line
            && own
        {
            hub.head = Some(ev.id.clone());
            own_log = Some(Rc::from(ev.id.as_str()));
            // The log has the event as it is sent, a line of its own: a
            // `StreamLine::Log` is its event's JSON.
            if let (Some(at), Some(id)) = (hub.end, &own_log) {
                hub.mark(id.clone(), at);
                hub.end = Some(at + json.len() as u64 + 1);
            }
            let over = matches!(ev.body, LogBody::TurnCompleted { .. });
            match ev.body {
                // The host that runs it is the one whose turn started —
                // never one whose command was refused (a second `--resume`
                // from another directory), where an interrupt would find
                // nothing.
                LogBody::TurnStarted { .. } => {
                    hub.running = true;
                    hub.host = host.clone();
                    hub.ended = None;
                }
                LogBody::TurnCompleted { .. } => hub.running = false,
                _ => {}
            }
            if matches!(
                ev.body,
                LogBody::TurnStarted { .. } | LogBody::TurnCompleted { .. }
            ) {
                turned = Some(!over);
            }
            // The log holds everything up to here: what catching up
            // replays of the turn starts after it, but for the running
            // children's state, which no log holds.
            hub.turn.logged(over);
        } else if hub.running {
            hub.turn.push(root, seq, line.clone(), json.len() + 64);
        } else if matches!(&line, StreamLine::Live(crate::protocol::LiveEvent::Result(r)) if r.session_id == root)
        {
            hub.ended = Some((seq, line.clone()));
        }
        let asks = matches!(
            &line,
            StreamLine::Live(crate::protocol::LiveEvent::ApprovalRequested(_))
        );
        let followers = hub.followers.clone();
        for f in followers {
            let out = line_out(
                &json,
                &line,
                root,
                (f == client).then_some(cmd),
                seq,
                own_log.as_ref(),
            );
            self.send(f, root, out);
        }
        // Told without waiting: an unbounded send never blocks the daemon's
        // thread (R-LAG-9), and one whose receiver is gone is nothing to
        // anyone.
        if let (Some(running), Some(tx)) = (turned, &self.opts.turns) {
            let _ = tx.send(TurnEvent {
                session: root.to_string(),
                running,
            });
        }
        // Asked with nobody left who could answer: denied at once.
        if asks && !self.hubs.get(root).is_some_and(|h| self.answered(h)) {
            host.deny_waiting(&[line.session_id().to_string()]);
        }
    }
}

/// Registers a command that logs to the session it names with that
/// session's hub, measuring the log first so nothing it writes is in the
/// length (see `execute`).
async fn register(state: &Shared, root: Option<&str>, host: &Rc<Host>, client: u64) {
    let dir = state.borrow().sessions_dir.clone();
    let base = match (root, dir) {
        (Some(r), Some(dir)) if log::valid_id(r) => {
            let p = dir.join(r).join(log::EVENTS_FILE);
            tokio::task::spawn_blocking(move || std::fs::metadata(&p).map(|m| m.len()).ok())
                .await
                .ok()
                .flatten()
        }
        _ => None,
    };
    let mut s = state.borrow_mut();
    s.wake.notify_one();
    if let Some(r) = root {
        let hub = s.follow(r, host, client);
        if hub.in_flight == 0 {
            hub.base = base.unwrap_or(0);
            hub.end = base;
        }
        hub.in_flight += 1;
    }
}

async fn execute(
    state: Shared,
    client: u64,
    id: u64,
    cmd: Command,
    after: u64,
    client_ref: Option<String>,
) {
    let Some((cwd, answers)) = state
        .borrow()
        .clients
        .get(&client)
        .map(|c| (c.cwd.clone(), c.answers))
    else {
        // Gone before it ran: never run, so nothing for its ref to find.
        return state.borrow_mut().settle_ref(client_ref.as_deref(), None);
    };
    let mut root = named(&cmd).map(String::from);
    let turn = matches!(cmd, Command::Prompt { .. } | Command::Continue { .. });
    // Commands that log to the session they name before they publish it —
    // a turn, and a model switch's `model.switched` — register with its hub
    // (`in_flight`, `base`): a catch-up read that lands between the write
    // and the publish then stops at what was sent live, and the event
    // comes once, live, rather than in the page and again after it.
    let switch = matches!(cmd, Command::SwitchModel { .. });
    let registers = turn || switch;
    // Working from here: a `stop` while a reload or a new directory's
    // configuration is read, or the log is counted below, must not end the
    // daemon under a prompt it accepted.
    // And the idle window looks again: a background client's turn holds
    // the daemon up from here, however long the setup below takes.
    if turn {
        let mut s = state.borrow_mut();
        s.working += 1;
        s.wake.notify_one();
    }
    // Before the session's host is looked up: an interrupt held behind a
    // reload finds the turn a prompt sent before it began.
    reloaded(&state, after).await;
    // A turn runs on the host of the client that asks for it — its
    // directory, and whether it answers approvals; the rest go to the host
    // running the session, and a subagent's (an interrupt of one child) to
    // its parent's, whose turn runs it — whichever directory the client
    // asking is in: a sync bridge's is not the terminal's that ran it. A
    // child's own hub, made by a client following its id, is on that
    // client's host and runs nothing: its parent's comes first.
    let known = if turn {
        None
    } else {
        root.as_ref().and_then(|r| {
            let s = state.borrow();
            s.hubs
                .get(r)
                .filter(|h| h.running)
                .or_else(|| s.hubs.values().find(|h| h.children.contains(r)))
                .or_else(|| s.hubs.get(r))
                .map(|h| h.host.clone())
        })
    };
    let host = match known {
        Some(h) => Ok(h),
        None => host_for(&state, &cwd, answers).await,
    };
    // A new directory's read can outlast a signal: a turn whose host came
    // back once the daemon was stopping is refused, not begun.
    let host = match host {
        Ok(_) if turn && state.borrow().stopping => Err(stopping_error()),
        other => other,
    };
    let host = match host {
        Ok(h) => h,
        Err(e) => {
            let mut s = state.borrow_mut();
            if turn {
                s.working -= 1;
                s.wake.notify_one();
            }
            s.settle_ref(client_ref.as_deref(), Some(error_info(&e)));
            return s.send(
                client,
                "",
                control(&ServerFrame::Done {
                    id,
                    result: None,
                    error: Some(error_info(&e)),
                }),
            );
        }
    };
    if registers {
        register(&state, root.as_deref(), &host, client).await;
    }
    // The engine a turn makes needs the TLS configuration, whose build
    // reads the platform's roots: tens of milliseconds, a hundred on a
    // slow macOS runner. A turn sent as the daemon starts, before `warm`
    // is done, waits for it off the thread instead (R-LAG-9). A build that
    // fails is remembered for a few seconds (`http::tls`), so the engine's
    // own call right after is refused at once rather than built again on
    // the thread; a turn that needs no TLS (a backend's) runs as it did.
    // A model switch too, which makes an engine to check the model: the
    // daemon's `client` never builds the configuration itself
    // (`http::warm_only`). Nothing else waits for it — an interrupt least
    // of all.
    if registers && !crate::http::warmed() {
        let _ = tokio::task::spawn_blocking(crate::http::warm).await;
    }
    let (tx, mut rx) = mpsc::channel::<StreamLine>(1024);
    let exec = host.execute(cmd, tx);
    tokio::pin!(exec);
    let mut counted = root.is_some();
    let mut publish = |line: StreamLine| {
        let r = root
            .get_or_insert_with(|| line.session_id().to_string())
            .clone();
        let mut s = state.borrow_mut();
        if turn && !counted {
            // A new session's hub, made by its first line.
            let hub = s.follow(&r, &host, client);
            if hub.in_flight == 0 && hub.head.is_none() {
                // Its log begins with this line.
                hub.end = Some(0);
            }
            hub.in_flight += 1;
            counted = true;
        }
        s.publish(&r, &host, client, id, line);
        let waiting = s.name_ref(client_ref.as_deref(), &r);
        drop(s);
        for (c, a) in waiting {
            attach(&state, c, a, r.clone(), None, 0);
        }
    };
    let r = loop {
        tokio::select! {
            biased;
            Some(line) = rx.recv() => publish(line),
            r = &mut exec => break r,
        }
    };
    while let Ok(line) = rx.try_recv() {
        publish(line);
    }
    let mut s = state.borrow_mut();
    if turn {
        s.working -= 1;
    }
    if registers {
        if let Some(r) = &root {
            s.unregister(r);
        }
        s.wake.notify_one();
    }
    let (result, error) = match r {
        Ok(r) => (r, None),
        Err(e) => (None, Some(error_info(&e))),
    };
    s.settle_ref(client_ref.as_deref(), error.clone());
    // In the session's queue, behind its lines: a turn's `done` comes after
    // them, however far behind its client is.
    s.send(
        client,
        root.as_deref().unwrap_or(""),
        control(&ServerFrame::Done { id, result, error }),
    );
    s.tidy();
}

/// One page of catching `client` up on `session` from `cursor`: a client
/// that fell behind, or one attaching. Asked for by the transport once the
/// client has read the last page (`Outbox::due`), so however far behind it
/// is the daemon holds at most a page for it.
pub(super) fn resync(state: &Shared, client: u64, session: String, cursor: outbox::Cursor) {
    let state = state.clone();
    tokio::task::spawn_local(async move {
        let Err(e) = page(&state, client, &session, cursor).await else {
            return;
        };
        let mut s = state.borrow_mut();
        let Some(c) = s.clients.get_mut(&client) else {
            return;
        };
        c.joined.remove(&session);
        let held = c.outbox.held(&session);
        match c.outbox.resynced(&session, Vec::new(), held, true) {
            Some(id) => s.send(
                client,
                &session,
                control(&ServerFrame::Attached {
                    id,
                    session_id: session.clone(),
                    running: false,
                    error: Some(error_info(&e)),
                }),
            ),
            // Nothing to catch it up from: it cannot be given a stream
            // without a gap, so it is let go, and reconnects from its
            // cursor itself.
            None => s.drop_client(client),
        }
    });
}

/// Catches `client` up on `session` from its cursor, in pages, then follows
/// it from there; answered by `attached` after the last page.
fn attach(
    state: &Shared,
    client: u64,
    id: u64,
    session: String,
    after: Option<String>,
    after_seq: u64,
) {
    let mut s = state.borrow_mut();
    if !log::valid_id(&session) {
        let e = EngineError::new(
            "bad_session",
            format!("{session:?} is not a session id. A result names it as sessionId"),
        );
        return s.send(
            client,
            &session,
            control(&ServerFrame::Attached {
                id,
                session_id: session.clone(),
                running: false,
                error: Some(error_info(&e)),
            }),
        );
    }
    let at = s.seqs.get(&session).copied().unwrap_or(0);
    if let Some(c) = s.clients.get_mut(&client) {
        // A second attach of one session is served by the first's pages.
        c.joined.entry(session.clone()).or_insert(at);
        c.outbox.begin(
            &session,
            outbox::Cursor {
                seq: after_seq,
                log: after.as_deref().map(Rc::from),
            },
            id,
        );
    }
}

/// One page of `session`'s catching up from `cursor` — the log after its
/// event (all of it when none), then the running turn's frames after its
/// `seq` — handed to the client's outbox with the state borrowed: nothing
/// is published between the last page and what follows it live.
async fn page(
    state: &Shared,
    client: u64,
    session: &str,
    cursor: outbox::Cursor,
) -> Result<(), EngineError> {
    let Some((cwd, answers)) = state
        .borrow()
        .clients
        .get(&client)
        .map(|c| (c.cwd.clone(), c.answers))
    else {
        return Ok(());
    };
    let known = state.borrow().hubs.get(session).map(|h| h.host.clone());
    let host = match known {
        Some(h) => h,
        None => host_for(state, &cwd, answers).await?,
    };
    let Some(dir) = state.borrow().sessions_dir.clone() else {
        return Err(EngineError::new(
            "no_session",
            "the daemon has no sessions directory",
        ));
    };
    let path = dir.join(session).join(log::EVENTS_FILE);
    // Read off the daemon's thread, which every other stream shares; then
    // matched against the hub as it is once the read is back. While a turn
    // is under way the log is replayed only up to the last event already
    // sent live (the hub's head): what lies beyond it is on its way, and
    // comes in order with the frames around it. A head the read does not
    // reach yet — the log grew while it read — is read again.
    //
    // A cursor among the hub's recent events is read from where its event
    // starts, not from the top: a page near the end of a long log reads
    // the end. The offset is a guess the read checks — its first event is
    // the cursor's — and a read from it that misses or does not settle is
    // done again from the top, as every read was, and counts as no try.
    let mut start = cursor
        .log
        .as_deref()
        .and_then(|c| state.borrow().hubs.get(session).and_then(|h| h.offset(c)))
        .unwrap_or(0);
    let mut tries = 0;
    loop {
        tries += 1;
        let (p, at) = (path.clone(), start);
        let events = match tokio::task::spawn_blocking(move || log::read_events_from(&p, at)).await
        {
            Ok(Ok(e))
                if at > 0 && e.first().map(|(e, _)| e.id.as_str()) != cursor.log.as_deref() =>
            {
                start = 0;
                tries -= 1;
                continue;
            }
            Ok(Ok(e)) => e,
            // A log there that does not read whole: its last line caught
            // half written, as a turn appends a large event. Not yet
            // written, rather than no session: read again.
            Ok(Err(_)) if path.is_file() && tries < MAX_READS => {
                tokio::time::sleep(READ_GAP).await;
                continue;
            }
            _ => {
                return Err(EngineError::new(
                    "no_session",
                    format!("there is no session {session}. gruntas sessions lists them"),
                ));
            }
        };
        if decide(state, client, session, &host, start, events, tries, &cursor) {
            return Ok(());
        }
        if start > 0 {
            // A head not in the read may be before where it starts.
            start = 0;
            tries -= 1;
            continue;
        }
        tokio::time::sleep(READ_GAP).await;
    }
}

/// How much of a read of `session`'s log a page may replay, matched
/// against its hub as it is now: `under_way` whether a turn runs or a
/// streaming command is registered, `head` the last of its own events sent
/// live, `base` the log's length when the command registered, and each
/// event read with the offset its line ends at. `Ok(None)`: the read is
/// behind what was sent live, and is to be read again.
///
/// The read ran on the blocking pool while the daemon's thread went on, so
/// the session may have moved past it — a turn may even have ended — and
/// every event it published meanwhile was dropped for this client, which
/// was behind. A read that does not reach the head misses them, under way
/// or not: taken as the whole log once the turn had ended, it lost the
/// turn's last logged events for good (R-LAG-4). With the head in the read
/// it has all that was sent live: up to the head while a turn runs, since
/// what lies beyond it comes live in order; all of it once none runs,
/// since nothing more comes.
///
/// `Ok(Some((upto, live)))`: replay the read up to `upto`, then — when
/// `live` — the running turn's frames after the head. `Err`: a read that
/// has not reached the head in `MAX_READS` — a page from it could have a
/// gap, so the client is let go instead, to re-follow from its cursor
/// (fail closed; `daemon::remote`).
fn extent(
    under_way: bool,
    head: Option<&str>,
    base: u64,
    events: &[(crate::protocol::LogEvent, u64)],
    tries: u32,
) -> Result<Option<(usize, bool)>, ()> {
    let n = events.len();
    let at = head.and_then(|h| events.iter().position(|(e, _)| e.id == h));
    Ok(match (head, at) {
        // Nothing sent live: the log as it was before the command, all of
        // which is history, or all of it when none is under way.
        (None, _) if under_way => Some((events.partition_point(|(_, end)| *end <= base), false)),
        (None, _) => Some((n, false)),
        (Some(_), Some(at)) if under_way => Some((at + 1, true)),
        (Some(_), Some(_)) => Some((n, false)),
        // The read is behind what was sent: read again, and past that,
        // give up on this client rather than hand it a gap.
        (Some(_), None) if tries < MAX_READS => None,
        (Some(_), None) => return Err(()),
    })
}

/// Reads of the log, `READ_GAP` apart, a page waits for to reach the head.
const MAX_READS: u32 = 100;
const READ_GAP: Duration = Duration::from_millis(10);

/// Matches a read of the log against the hub as it is now, and hands the
/// client's outbox the next page, with the control frames it held put back
/// at their places — false when the read is behind what was sent live, and
/// is to be read again.
#[allow(clippy::too_many_arguments)]
fn decide(
    state: &Shared,
    client: u64,
    session: &str,
    host: &Rc<Host>,
    start: u64,
    events: Vec<(crate::protocol::LogEvent, u64)>,
    tries: u32,
    cursor: &outbox::Cursor,
) -> bool {
    let mut s = state.borrow_mut();
    let hub = s.hubs.get(session);
    // Under way: `running` from its `turn.started`, or a command registered
    // whose first frame is on its way.
    let under_way = hub.is_some_and(|h| h.running || h.in_flight > 0);
    let Some((upto, live)) = (match extent(
        under_way,
        hub.and_then(|h| h.head.as_deref()),
        hub.map_or(0, |h| h.base),
        &events,
        tries,
    ) {
        Ok(page) => page,
        Err(()) => {
            eprintln!(
                "client {client}: the log of session {session} never reached what was sent live: letting it go, to reconnect from its cursor"
            );
            s.drop_client(client);
            return true;
        }
    }) else {
        return false;
    };
    let mut running = under_way;
    let mut tail = match hub {
        Some(h) if live => h.turn.after(cursor.seq),
        _ => Vec::new(),
    };
    // A turn that ended while the client was caught up: its result, which
    // went by live, is the client's still when it came after the client's
    // cursor and after its attach began — a resumed turn ends with it, not
    // with a stream that stops short of its end (R-LAG-4). So too while
    // its command is still winding up, or the next one registers before
    // its turn starts: the hub is under way, and the tail has no result.
    let since = s
        .clients
        .get(&client)
        .and_then(|c| c.joined.get(session))
        .copied()
        .unwrap_or(0)
        .max(cursor.seq);
    if let Some((seq, line)) = hub
        .and_then(|h| h.ended.as_ref())
        .filter(|(seq, _)| *seq > since)
    {
        tail.push((*seq, line.clone()));
        running = true;
    }
    // Gone, or it left the session while the log was read.
    let Some(outbox) = s.clients.get(&client).map(|c| c.outbox.clone()) else {
        return true;
    };
    if !outbox.expects(session) {
        return true;
    }
    let from = cursor
        .log
        .as_deref()
        .and_then(|a| events.iter().position(|(e, _)| e.id == a))
        .map_or(0, |i| i + 1);
    let cap = s.opts.caps.session_bytes;
    // The page: the log from the cursor up to the cap, and once the log is
    // all in, the running turn's frames. `at` is each frame's place — its
    // index in the log, or its `seq` — for putting the held frames back.
    let (mut frames, mut at): (Vec<Out>, Vec<Result<usize, u64>>) = (Vec::new(), Vec::new());
    let mut bytes = 0;
    let mut next = from;
    while next < upto && (bytes < cap || frames.is_empty()) {
        let ev = events[next].0.clone();
        let id: Rc<str> = Rc::from(ev.id.as_str());
        let line = StreamLine::Log(ev);
        let json = serde_json::to_string(&line).expect("a stream line serializes");
        let out = line_out(&json, &line, session, None, 0, Some(&id));
        bytes += out.bytes.len();
        frames.push(out);
        at.push(Ok(next));
        next += 1;
    }
    let last = next >= upto;
    if last {
        for (seq, line) in tail {
            let json = serde_json::to_string(&line).expect("a stream line serializes");
            frames.push(line_out(&json, &line, session, None, seq, None));
            at.push(Err(seq));
        }
    }
    // Each held frame goes after the frames that came before it: the log's
    // events up to its mark's, then the turn's frames up to its mark's
    // `seq`. One whose place is past this page waits for the next.
    let mut rest = Vec::new();
    let mut placed: Vec<(usize, Out)> = Vec::new();
    for h in outbox.held(session) {
        // A read from the cursor's event (`start`) has every mark from
        // there on: one not in it is at or before the cursor.
        let li = h
            .mark
            .log
            .as_deref()
            .and_then(|m| events.iter().position(|(e, _)| e.id == m))
            .or(h.mark.log.as_ref().filter(|_| start > 0).map(|_| 0));
        let before = |a: &Result<usize, u64>| match a {
            Ok(i) => li.is_some_and(|li| *i <= li),
            Err(q) => li.is_none_or(|li| li + 1 >= upto) && *q <= h.mark.seq,
        };
        let k = at.iter().take_while(|a| before(a)).count();
        if !last && li.is_some_and(|li| li >= next) {
            rest.push(h);
        } else {
            placed.push((k, h));
        }
    }
    let mut page = Vec::with_capacity(frames.len() + placed.len());
    let mut placed = placed.into_iter().peekable();
    for (i, f) in frames.into_iter().enumerate() {
        while let Some((_, h)) = placed.next_if(|(k, _)| *k == i) {
            page.push(h);
        }
        page.push(f);
    }
    page.extend(placed.map(|(_, h)| h));
    // The next page's cursor is this one's last event: noted, so that page
    // reads on from it.
    if !last && next > from {
        let at = if next >= 2 { events[next - 2].1 } else { start };
        if let Some(h) = s.hubs.get_mut(session)
            && h.offset(&events[next - 1].0.id).is_none()
        {
            h.mark(Rc::from(events[next - 1].0.id.as_str()), at);
        }
    }
    if last {
        s.follow(session, host, client);
        if let Some(c) = s.clients.get_mut(&client) {
            c.joined.remove(session);
        }
    }
    if let Some(id) = outbox.resynced(session, page, rest, last) {
        s.send(
            client,
            session,
            control(&ServerFrame::Attached {
                id,
                session_id: session.to_string(),
                running,
                error: None,
            }),
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Item, LogEvent};

    fn said(id: &str) -> LogEvent {
        LogEvent {
            id: id.into(),
            parent_id: None,
            session_id: "s".into(),
            time_ms: 0,
            body: LogBody::ItemCompleted {
                turn_id: "t".into(),
                item_id: id.into(),
                item: Item::AssistantText { text: id.into() },
            },
        }
    }

    /// Each event a byte of the log, so a length in bytes is a count.
    fn read(events: &[LogEvent]) -> Vec<(LogEvent, u64)> {
        events.iter().cloned().zip(1..).collect()
    }

    fn ex(
        under_way: bool,
        head: Option<&str>,
        base: u64,
        events: &[LogEvent],
        tries: u32,
    ) -> Option<(usize, bool)> {
        extent(under_way, head, base, &read(events), tries).expect("under the cap")
    }

    /// R-LAG-4: the interleaving that lost a turn's last logged events. A
    /// client behind is paged from a read of the log taken while its turn
    /// ran; before the read is back the turn logs `item.completed` and
    /// `turn.completed` (dropped for the client, which is behind), and
    /// ends. The read, matched against the hub as it is now — nothing under
    /// way, its head the `turn.completed` the read does not have — is read
    /// again, where it was taken as the whole log: the last page, after
    /// which nothing brought those events back.
    ///
    /// And one that never reaches the head, however often it is read,
    /// lets the client go to reconnect from its cursor, rather than
    /// paging it with a gap.
    #[test]
    fn r_lag_4_a_read_taken_before_the_turn_ended_is_read_again_after_it() {
        let stale = [said("root"), said("user"), said("started")];
        let whole = [
            said("root"),
            said("user"),
            said("started"),
            said("item"),
            said("completed"),
        ];
        // The turn has ended since the read began.
        assert_eq!(
            ex(false, Some("completed"), 1, &stale, 1),
            None,
            "a read behind the head is read again, the turn over or not"
        );
        assert_eq!(
            ex(false, Some("completed"), 1, &whole, 2),
            Some((5, false)),
            "all of it once it reaches the head"
        );
        // Still under way: up to the head, the turn's frames after it.
        assert_eq!(ex(true, Some("started"), 1, &whole, 1), Some((3, true)));
        assert_eq!(ex(true, Some("item"), 1, &stale, 1), None);
        // Nothing sent live: the log before the command while one is under
        // way, all of it when none is.
        assert_eq!(ex(true, None, 2, &whole, 1), Some((2, false)));
        assert_eq!(ex(false, None, 2, &whole, 1), Some((5, false)));
        // A model switch registered (under way) whose `model.switched` is
        // written but not yet published: the read has it, the head is
        // before it, and the page stops at the head — it comes live, once.
        let switched = [said("root"), said("user"), said("done"), said("switched")];
        assert_eq!(ex(true, Some("done"), 3, &switched, 1), Some((3, true)));
        assert_eq!(
            ex(true, None, 3, &switched, 1),
            Some((3, false)),
            "nothing sent live yet: the log before the switch"
        );
        // A head never reached: the client is let go after the last read,
        // under way or not, rather than paged with a gap.
        assert_eq!(ex(true, Some("gone"), 2, &whole, MAX_READS - 1), None);
        assert_eq!(
            extent(true, Some("gone"), 2, &read(&whole), MAX_READS),
            Err(())
        );
        assert_eq!(
            extent(false, Some("gone"), 2, &read(&whole), MAX_READS),
            Err(())
        );
    }
}
