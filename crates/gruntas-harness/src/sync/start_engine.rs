//! This machine as the start path drives it (`super::start::Engine`; the
//! Direction spec, D2, D8, D9): a started session's worktree, account,
//! harness, turns and stop, through the daemon as any client asks it.
//!
//! - **The worktree**: fresh, on its own branch, from the project's default
//!   branch (`worktree::create_from_default`), held live while the session
//!   is held here. Never the clone itself.
//! - **Rollover**: on (`Rollover::Auto`) in the first prompt, which the
//!   session records (`TurnStarted.rollover`), and again in every prompt a
//!   message continues it with, so a repository's or the global config's
//!   `off` never turns it off mid-session.
//! - **The account**: this machine's own ready account for the harness with
//!   the most usage left, one at its limit skipped
//!   (`placement::own_account`). Never the sender's.
//! - **The harness**: the sentence's, else `gruntas config set harness`'s
//!   (`configured_harness`), else Claude Code. pi runs on its own engine
//!   (U07, `pi::PiEngine`), which the host makes for a session this
//!   machine started on pi ([`started_in`]), on a Claude Code account here,
//!   its every tool call put to the turn's gate (U04, `pi::check`).
//! - **The mode**: the machine's own default for the clone, made `default`
//!   when it asks nobody, as a start from another device is; kept from the
//!   first turn for every later one, so continuing keeps it and nothing the
//!   session writes in its worktree changes it. A session held from before
//!   a restart continues in `default`. The profile (D4) is the held
//!   record's, which the permission check reads (U04): the host finds the
//!   session by its worktree ([`started_in`]) and holds every turn to
//!   `Policy::started`, with the repository's settings as they were when
//!   the worktree was made (`Policy::pin`, taken by [`DaemonEngine`]'s
//!   `begin` before the first turn); no turn changes it.
//! - **The sandbox** (D13): a chat-held start or turn is fenced
//!   (`Command::Prompt::fenced`), as a `gruntas run --unattended` session
//!   is: the Claude Code and Codex engines run it in their OS sandbox, the
//!   gruntas home hidden, and with it everything of the person's but the
//!   session's project (`confine`, which the host lays out each turn). A machine whose sandbox cannot run (`sandbox`,
//!   `sandbox::enforcer`) runs none: the start path refuses `no_sandbox`.
//! - **Room**: the agent slots this machine announces, whoever's sessions
//!   take them, read as the Placer reads them (`placement::room_in`).
//! - **Questions**: each turn is followed by an approval-answering client
//!   for as long as it runs, which hands every approval and question to the
//!   question hold (`Events::asked`), rather than lingering 60 s and
//!   leaving later ones to be refused.
//! - **A turn's end** ([`over`]): done only when the turn completed. An
//!   interrupt the person asked for ([`interrupt_asked`]) is a stop; one
//!   they did not (an agent's, the harness's own) is a failure, as a turn's
//!   error is; a harness whose process died crashed. A turn the daemon
//!   ended as it went ([`daemon_going`]) is none of these, however its
//!   harness took it: the next daemon takes it up again.
//! - **A turn gone quiet** (`super::quiet`): one with nothing said for
//!   [`QUIET`], waiting on nobody, none of whose commands ran on, is
//!   interrupted, and so ends `TurnOver::Hung`.

use super::start::{Begun, Engine, Events, Plan, TurnOver};
use crate::daemon::client::{Client, ConnectError};
use crate::daemon::lasting;
use crate::protocol::{Attendance, Command, LiveEvent, LogBody, ModelRef, PermissionMode, Rollover, RunResult, StreamLine, TurnStatus};
use gruntas_client::direction::failure::{self, Fix, Refusal};
use gruntas_client::direction::hooks::{Cut, HeldSession, HeldSessions};
use gruntas_client::direction::{Entrance, Harness, Origin, Request, SessionState};
use gruntas_client::presence::{AnnouncedInstance, Capacity};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The global config's key for the harness a start runs on (D8).
pub const HARNESS_KEY: &str = "harness";
/// Its values, as written.
pub const HARNESS_WORDS: [&str; 3] = ["claude", "codex", "pi"];
/// The harness a start runs on when neither the sentence nor the config
/// names one.
pub const DEFAULT_HARNESS: Harness = Harness::Claude;

/// A harness as `config set harness` writes it, or why it is not one.
pub fn parse_harness(word: &str) -> Result<Harness, String> {
    match word.trim() {
        "claude" | "claude-code" => Ok(Harness::Claude),
        "codex" => Ok(Harness::Codex),
        "pi" => Ok(Harness::Pi),
        other => Err(format!("{other:?} is not a harness. Use one of {}", HARNESS_WORDS.join(", "))),
    }
}

/// `harness` as `config set harness` writes it.
pub fn harness_word(harness: Harness) -> &'static str {
    match harness {
        Harness::Codex => "codex",
        Harness::Pi => "pi",
        Harness::Claude | Harness::Unknown => "claude",
    }
}

/// The harness the global config beside `sessions` names; the default when
/// it names none or one that does not read.
pub fn configured_harness(sessions: &Path) -> Harness {
    let Some(file) = sessions.parent().map(|home| home.join(gruntas_api::home::CONFIG)) else { return DEFAULT_HARNESS };
    let raw: Option<serde_json::Value> = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok());
    raw.and_then(|v| v.get(HARNESS_KEY).and_then(|h| h.as_str()).and_then(|h| parse_harness(h).ok())).unwrap_or(DEFAULT_HARNESS)
}

/// The harness a start runs on: the one asked for, else the configured one.
pub fn harness_for(asked: Option<Harness>, configured: Harness) -> Harness {
    asked.filter(|h| *h != Harness::Unknown).unwrap_or(configured)
}

/// The account `harness`'s session runs on here: this machine's own, with
/// the most usage left (`placement::own_account`), on its newest model; or
/// the catalog's refusal (D18): not signed in, or every account out of
/// usage.
pub fn account_here(instances: &[AnnouncedInstance], harness: Harness, now_ms: i64) -> Result<ModelRef, Refusal> {
    let kind = match harness {
        Harness::Claude => crate::launch::Harness::Claude.kind(),
        Harness::Codex => crate::launch::Harness::Codex.kind(),
        // pi runs its model on gruntas's provider, on a Claude Code
        // account here (`launch::PI_ACCOUNT`).
        Harness::Pi => crate::launch::Harness::Claude.kind(),
        Harness::Unknown => return Err(failure::not_signed_in(harness)),
    };
    match super::placement::own_account(instances, kind, now_ms) {
        super::placement::Account::Ready(i) => Ok(ModelRef { instance: i.name.clone(), model: i.models[0].clone() }),
        super::placement::Account::Limited(until) => Err(failure::out_of_usage(until.map(crate::host::clock).as_deref())),
        super::placement::Account::Missing(_) => Err(failure::not_signed_in(harness)),
    }
}

/// The refusal of a model neither Claude Code nor Codex runs: no account
/// signed in anywhere would run it, so not the catalog's sign-in line.
pub fn unknown_model(model: &str) -> Refusal {
    Refusal { code: "unknown_model".into(), line: format!("{model} runs on neither Claude Code nor Codex"), fix: Fix { label: "Start it on a Claude or GPT model".into(), command: "gruntas sessions new".into() } }
}

/// The harness that runs `model` (D4: Claude Code a Claude model, Codex a
/// GPT); none for a model neither runs.
pub fn harness_of_model(model: &str) -> Option<Harness> {
    [Harness::Claude, Harness::Codex].into_iter().find(|h| crate::instances::runs(&launch_kind(*h), model))
}

fn launch_kind(h: Harness) -> String {
    match h {
        Harness::Codex => crate::launch::Harness::Codex.kind().to_string(),
        _ => crate::launch::Harness::Claude.kind().to_string(),
    }
}

/// The account a start from another device (`gruntas sessions new --on`)
/// runs on here (D8, the live finding), always on the model asked: the
/// account it named when that is ready here, runs the model and is not at
/// its limit; else this machine's own account that runs the model with
/// the most usage left. Never refused merely for want of the sender's
/// account, and never moved to another model: with no account here that
/// runs it, the catalog's line (not signed in, or out of usage).
pub fn account_for(instances: &[AnnouncedInstance], asked: &ModelRef, now_ms: i64) -> Result<ModelRef, Refusal> {
    let Some(harness) = harness_of_model(&asked.model) else { return Err(unknown_model(&asked.model)) };
    let kind = launch_kind(harness);
    let runs: Vec<AnnouncedInstance> = instances.iter().filter(|i| i.kind == kind).cloned().collect();
    if let Some(i) = runs.iter().find(|i| i.name == asked.instance)
        && super::placement::own_account(std::slice::from_ref(i), &kind, now_ms) == super::placement::Account::Ready(i)
    {
        return Ok(asked.clone());
    }
    match super::placement::own_account(&runs, &kind, now_ms) {
        super::placement::Account::Ready(i) => Ok(ModelRef { instance: i.name.clone(), model: asked.model.clone() }),
        super::placement::Account::Limited(until) => Err(failure::out_of_usage(until.map(crate::host::clock).as_deref())),
        super::placement::Account::Missing(_) => Err(failure::not_signed_in(harness)),
    }
}

/// This machine's accounts as it announces them, with their usage windows
/// read now from the usage store in gruntas's `home`.
pub fn instances_now(o: &super::announce::Options, home: Option<&Path>) -> Vec<AnnouncedInstance> {
    let (registry, reports) = (o.instances)();
    let mut all = super::announce::instances(&registry, &reports, None);
    if let Some(home) = home {
        let mut data = crate::usage::Usage::in_home(home).read();
        data.link_homes(&registry);
        super::announce::with_usage(&mut all, &data, now_ms());
    }
    all
}

/// The mode every turn of a started session runs in: the machine's own for
/// the clone, made `default` when it asks nobody.
pub fn started_mode(host_mode: PermissionMode) -> PermissionMode {
    if host_mode.asks_nothing() { PermissionMode::Default } else { host_mode }
}

/// The rollover a started session's turn carries: on, as it was started.
pub fn rollover_of(held_rollover: bool) -> Option<Rollover> {
    held_rollover.then_some(Rollover::Auto)
}

/// The prompt that starts a session (D2): rollover on, on `model`, in
/// `mode`, unattended; inside the OS sandbox when `fenced` (D13).
pub fn first_prompt(text: &str, model: ModelRef, mode: PermissionMode, fenced: bool, origin: Option<Box<crate::protocol::Origin>>) -> Command {
    Command::Prompt { session_id: None, text: text.to_string(), images: Vec::new(), model: Some(model), permission_mode: mode, toolset: None, effort: None, rollover: Some(Rollover::Auto), budget: None, attendance: Some(Attendance::Unattended), fenced, origin }
}

/// The prompt that begins `plan`'s session: its sentence, inside the OS
/// sandbox when it is held to a chat's limits (`Plan::confined`, D13),
/// carrying `parent` as its origin.
pub fn plan_prompt(plan: &Plan, model: ModelRef, mode: PermissionMode, parent: Option<Box<crate::protocol::Origin>>) -> Command {
    first_prompt(&plan.sentence, model, mode, plan.confined(), parent)
}

/// The prompt that continues the idle `held` session with `text` (D9): its
/// own rollover and mode, its account the session's own; that turn inside
/// the OS sandbox when `fenced` (a chat-held turn, D13).
pub fn next_prompt(held: &HeldSession, text: &str, mode: PermissionMode, fenced: bool, origin: Option<Box<crate::protocol::Origin>>) -> Command {
    Command::Prompt { session_id: Some(held.session.clone()), text: text.to_string(), images: Vec::new(), model: None, permission_mode: mode, toolset: None, effort: None, rollover: rollover_of(held.rollover), budget: None, attendance: None, fenced, origin }
}

/// The origin the `steer` setting judges `request` by (R-SEC-4).
///
/// - **This machine's own** (`!request.remote`): a person for its terminal
///   or a chat it serves; an agent of the session it names, from inside one.
/// - **Another machine's**: judged as a `message` from that machine is
///   today (`god::steer`, the `take` path): for the device that signed its
///   `direct` (`Request::sent_from`), never for one an origin names. A
///   person's entrance there (a terminal, a chat, the assistant) is that
///   device's person, as a viewer's message or take is; a request from
///   inside a session there is an agent of that session with its
///   attendance (`Request::attendance`), as `gruntas_message`'s origin is,
///   so the session is judged unattended here as it is at home. With none
///   stated it is unattended: only a held session's request is forwarded,
///   and a held session runs unattended. An agent there with no session is
///   an agent of none, which only `steer any` lets through. A request
///   marked remote with no sender is an agent of none: nothing vouches
///   for it.
pub fn steering_origin(request: &Request, machine: &str) -> crate::protocol::Origin {
    use crate::protocol::{Origin as O, OriginKind};
    let device = if request.remote { request.sent_from.clone() } else { Some(machine.to_string()) };
    let person = |via: Option<String>| O { role: None, kind: OriginKind::Person, session_id: None, device: device.clone(), attendance: None, via };
    let agent = |session: Option<String>| O { role: None, kind: OriginKind::Agent, session_id: session, device: device.clone(), attendance: None, via: None };
    if request.remote && request.sent_from.is_none() {
        return agent(None);
    }
    match (&request.origin, request.entrance.or_narrowest()) {
        (Some(Origin::Session { session }), _) => {
            let attendance = request.attendance.or(request.remote.then_some(Attendance::Unattended));
            O { attendance, ..agent(Some(session.clone())) }
        }
        (Some(Origin::Chat { chat, .. }), _) => person(Some(chat.clone())),
        (None, Entrance::Terminal) => person(None),
        (None, Entrance::Chat | Entrance::Assistant) => person(Some("chat".into())),
        _ => agent(None),
    }
}

/// A held question as the hold takes it: each of an approval's questions,
/// or the call itself, its id the approval's request id (`approve` names
/// it), with a question's own id after a `/`.
pub fn questions_of(r: &crate::protocol::ApprovalRequest) -> Vec<gruntas_client::protocol::Question> {
    if r.questions.is_empty() {
        let question = if r.reason.is_empty() { r.summary.clone() } else { format!("{} ({})", r.summary, r.reason) };
        return vec![gruntas_client::protocol::Question { id: r.request_id.clone(), header: r.tool.clone(), question, options: Vec::new(), multi_select: false, secret: false }];
    }
    r.questions.iter().map(|q| gruntas_client::protocol::Question { id: format!("{}/{}", r.request_id, q.id), ..q.clone() }).collect()
}

/// The trusted clone of a project here, or the refusal.
pub type CloneOf = Box<dyn Fn(&str) -> Result<PathBuf, Refusal> + Send + Sync>;
/// Trusts a directory, or says why it could not.
pub type Trust = Box<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
/// A machine's own default mode for a directory, or its refusal.
pub type ModeFor = Box<dyn Fn(&Path) -> Result<PermissionMode, (String, String)> + Send + Sync>;

/// A session this machine started, as the host holds its turns to it
/// (Direction D4, D13; U04): its profile, who started it, its harness, the
/// branch it pushes, and its repository settings as they were when its
/// worktree was made.
#[derive(Debug, Clone)]
pub struct StartedHere {
    pub session: String,
    pub profile: gruntas_client::direction::hooks::Profile,
    pub started_by: gruntas_client::direction::hooks::StartedBy,
    pub harness: Harness,
    pub branch: String,
    /// As its worktree was made, kept beside its held record
    /// (`pin_started`), so a restart keeps it. None kept, or none that
    /// reads, is `unpinned`: no settings file matches it, so none of the
    /// repository's allow rules is believed, and its deny and ask rules are
    /// the ones its files hold now.
    pub pin: crate::permissions::profile::Pin,
    /// A chat holds its turn now (`HeldSession::chat_turn`).
    pub chat_turn: bool,
}

impl StartedHere {
    /// This session as one turn of it runs: a turn a chat holds (`chat_held`:
    /// the prompt is fenced, or the session began fenced; or its record
    /// says a chat holds the turn) runs under the chat's limits whatever
    /// the session's own profile (D13): the chat profile, never the
    /// repository's allow rules.
    pub fn for_turn(mut self, chat_held: bool) -> StartedHere {
        if chat_held || self.chat_turn {
            self.profile = gruntas_client::direction::hooks::Profile::Chat;
        }
        self
    }
}

/// How long a running turn may be quiet before it is taken for hung.
pub const QUIET: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// How long a hung turn has to end once it is interrupted: past each
/// engine's own grace, which ends its harness's process.
const HUNG_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// The file beside the held sessions (`held_store::FILE`) each started
/// session's pin is kept in, by its worktree's real path; past a reboot, as
/// they are (`daemon::lasting`).
pub const PINS: &str = "held-pins.json";
pub(crate) const PINS_LOCK: &str = "held-pins.lock";

type Pins = std::collections::BTreeMap<String, crate::permissions::profile::Pin>;

fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// The pin no settings match (`Policy::started` finds the settings
/// moved): what a session with none kept is held to.
pub fn unpinned() -> crate::permissions::profile::Pin {
    crate::permissions::profile::Pin(vec![("(not pinned)".into(), Some("unpinned".into()))], Vec::new())
}

fn pins_in(dir: &Path) -> Result<Pins, String> {
    let file = lasting::path(dir, PINS);
    let fix = "Fix or delete it (its sessions then hold none of their repositories' allow rules)";
    match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("the started sessions' settings, kept in {}, do not read ({e}). {fix}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Pins::new()),
        Err(e) => Err(format!("the started sessions' settings, kept in {}, cannot be read ({e}). {fix}", file.display())),
    }
}

/// Keeps `pin` as the repository settings of the session started in
/// `worktree`, in the daemon's directory `dir`, once: a later one never
/// replaces it. Kept on disk, so a restart keeps it (D4). One kept for a
/// worktree that is gone is dropped: no turn runs there again.
pub fn pin_started(dir: &Path, worktree: &Path, pin: crate::permissions::profile::Pin) -> Result<(), String> {
    let _lock = super::questions::locked(dir, PINS_LOCK).map_err(|e| e.to_string())?;
    let mut pins = pins_in(dir)?;
    pins.retain(|at, _| Path::new(at).is_dir());
    pins.entry(real(worktree).display().to_string()).or_insert(pin);
    let bytes = serde_json::to_vec(&pins).map_err(|e| e.to_string())?;
    crate::daemon::registry::write_private_synced(&lasting::at(dir, PINS), PINS, &bytes).map_err(|e| e.to_string())
}

/// Drops the pin kept for the session started in `worktree`, once no
/// session is held there: its start discarded, or its record let go
/// (`held_store::MAX_HELD`). A pins file that does not read is left as it
/// is, never written over.
pub fn unpin_started(dir: &Path, worktree: &Path) {
    let Ok(_lock) = super::questions::locked(dir, PINS_LOCK) else { return };
    let Ok(mut pins) = pins_in(dir) else { return };
    let before = pins.len();
    pins.remove(&real(worktree).display().to_string());
    pins.remove(&worktree.display().to_string());
    if pins.len() != before
        && let Err(e) = serde_json::to_vec(&pins).map_err(|e| e.to_string()).and_then(|b| crate::daemon::registry::write_private_synced(&lasting::at(dir, PINS), PINS, &b).map_err(|e| e.to_string()))
    {
        eprintln!("gruntas: a started session's settings could not be let go from {}: {e}", lasting::path(dir, PINS).display());
    }
}

/// The session this machine started whose worktree `cwd` is, from the
/// sessions held here (the store the daemon opens as it starts,
/// `direction::open_here`): any turn run there, by the start path or by a
/// person attached, is that session's. None for any other directory.
/// In a process with no store open (a host outside the daemon) the
/// daemon's record is read from disk, in `at`'s directory (the host's
/// config, `permissions::Config::held`); one that does not read is why
/// not, never taken for none (fail closed).
///
/// A record set aside unread (`held_store::unread_aside`: the daemon's
/// store started over without it) refuses every turn in a worktree under
/// the worktrees root while the file is there: any of them may be one of
/// its sessions, and would otherwise run with no profile.
pub fn started_in(cwd: &Path, at: Option<&HeldAt>) -> Result<Option<StartedHere>, String> {
    let dir = super::direction::here_dir().or_else(|| at.map(|a| a.dir.clone()));
    let worktrees = at.and_then(|a| a.worktrees.as_deref());
    // No root known: any directory may be one gruntas made.
    if worktrees.is_none_or(|w| real(cwd).starts_with(real(w)))
        && let Some(aside) = dir.as_deref().and_then(super::held_store::unread_aside)
    {
        return Err(format!("The sessions this machine started could not be read, and were kept aside at {}, so a turn here may be one of theirs. Once it reads, put it back as {} and restart gruntas in the background; or delete it", aside.display(), super::held_store::FILE));
    }
    let held = match super::direction::here() {
        Some(h) => h.list(),
        None => match at {
            Some(at) => super::held_store::read(&at.dir)?,
            None => Vec::new(),
        },
    };
    Ok(started_among(&held, cwd, dir.as_deref()))
}

/// Where a host finds this machine's started sessions: the daemon's
/// directory, which holds their records (`held_store::FILE`) and pins
/// (`PINS`). A host is given it (`permissions::Config::held`); nothing in
/// a host reads it from the process's environment, so a test's host reads
/// its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldAt {
    pub dir: PathBuf,
    /// Where gruntas makes worktrees (`home::worktrees_root`); None, not
    /// known, and any directory may be one.
    pub worktrees: Option<PathBuf>,
}

impl HeldAt {
    /// The daemon's, in this process's environment (`held_dir`).
    pub fn here() -> Option<HeldAt> {
        Some(HeldAt { dir: held_dir()?, worktrees: gruntas_api::home::worktrees_root(&gruntas_api::home::process_env) })
    }
}

/// The daemon's directory in this process's environment, where its held
/// sessions are kept, without making it (`daemon::dir` makes it): their
/// lasting place itself once a reboot emptied it (`lasting::find`).
fn held_dir() -> Option<PathBuf> {
    let env = gruntas_api::home::process_env;
    let home = gruntas_api::home::resolve(&env).ok()?;
    Some(lasting::find(crate::slots::runtime_dir(&env).join(crate::daemon::home_key(&home)), &home))
}

/// `started_in`, among `held`, its pin read from the daemon's directory
/// `dir` (`pin_started`); `unpinned` when none is kept there.
pub fn started_among(held: &[HeldSession], cwd: &Path, dir: Option<&Path>) -> Option<StartedHere> {
    let at = real(cwd);
    let h = held.iter().filter(|h| !h.worktree.is_empty() && real(Path::new(&h.worktree)) == at).max_by_key(|h| h.started_ms)?;
    let kept = dir.and_then(|d| pins_in(d).map_err(|e| eprintln!("gruntas: the started sessions' pins are not known ({e}): none of their repositories' allow rules is believed")).ok());
    let pin = kept.and_then(|mut p| p.remove(&at.display().to_string())).unwrap_or_else(unpinned);
    Some(StartedHere { session: h.session.clone(), profile: h.profile, started_by: h.started_by, harness: h.harness, branch: h.branch.clone(), pin, chat_turn: h.chat_turn })
}

/// A directory's repository settings as they are now (`Policy::pin`), or why not.
pub type PinFor = crate::sync::announce::PinFor;

/// What the daemon engine needs of this machine, read at each use.
pub struct Machine {
    /// Its name on the person's device list.
    pub name: String,
    /// The daemon's socket.
    pub socket: PathBuf,
    /// The session logs' directory, beside the global config.
    pub sessions: PathBuf,
    pub version: String,
    /// Where gruntas makes worktrees (`home::worktrees_root`).
    pub worktrees: PathBuf,
    /// Its capacity read now, as it announces it: the agent slots and their
    /// use, whoever's sessions take them (`announce::capacity`).
    pub capacity: Box<dyn Fn() -> Capacity + Send + Sync>,
    /// Whether its OS sandbox runs (`sandbox::enforcer`), for a chat-held
    /// start or turn (D13).
    pub sandbox: Box<dyn Fn() -> bool + Send + Sync>,
    /// The trusted clone of `project` here, got first when there is none
    /// and this machine clones on demand (onboarding A08); or the refusal.
    pub clone_of: CloneOf,
    /// Its accounts, as it announces them, read now.
    pub instances: Box<dyn Fn() -> Vec<AnnouncedInstance> + Send + Sync>,
    /// Trusts a worktree just made of a trusted clone, as a task's is, so
    /// a backend runs in it; or why it could not.
    pub trust: Trust,
    /// Takes that trust back, from a worktree discarded unstarted.
    pub untrust: Box<dyn Fn(&Path) + Send + Sync>,
    /// Its own default mode for a directory.
    pub mode_for: ModeFor,
    /// The pi a pi session would start, found (`pi::PiBinary::resolved`),
    /// or why there is none.
    pub pi: Box<dyn Fn() -> Result<PathBuf, crate::engine::EngineError> + Send + Sync>,
    /// A started session's repository settings, taken as its worktree is
    /// made (`Policy::pin`).
    pub pin_for: PinFor,
    /// How long a running turn may be quiet ([`QUIET`]).
    pub quiet: std::time::Duration,
}

/// The daemon engine: this machine's `Engine`.
pub struct DaemonEngine {
    m: Arc<Machine>,
    /// The sessions held here, to count what runs.
    held: Arc<dyn HeldSessions>,
    /// Each session's worktree, held live, and the mode it began in.
    live: Mutex<HashMap<String, (crate::worktree::manage::Held, PermissionMode)>>,
}

impl DaemonEngine {
    pub fn new(m: Machine, held: Arc<dyn HeldSessions>) -> DaemonEngine {
        DaemonEngine { m: Arc::new(m), held, live: Mutex::new(HashMap::new()) }
    }

    /// The origin a start's first prompt carries: the session that asked
    /// for it, when this machine knows it (one it holds, or one with a log
    /// here: the person's own Claude Code or Codex session), so it is the
    /// started session's parent (`steer children` lets it steer what it
    /// started). None for a request from another machine, whose word names
    /// no session here, and for a session this machine does not know: it
    /// would record a parent on a word it cannot check.
    fn parent_of(&self, plan: &Plan) -> Option<Box<crate::protocol::Origin>> {
        if plan.remote {
            return None;
        }
        let Some(Origin::Session { session }) = &plan.origin else { return None };
        let known = self.held.get(session).is_some_and(|h| h.machine == self.m.name) || crate::steer::start_of(&self.m.sessions, session).is_some();
        known.then(|| Box::new(crate::protocol::Origin { role: None, kind: crate::protocol::OriginKind::Agent, session_id: Some(session.clone()), device: None, attendance: None, via: None }))
    }

    fn mode(&self, dir: &Path) -> Result<PermissionMode, Refusal> {
        (self.m.mode_for)(dir).map(started_mode).map_err(|(code, line)| host_refusal(&code, &line))
    }
}

fn host_refusal(code: &str, line: &str) -> Refusal {
    Refusal { code: code.to_string(), line: line.to_string(), fix: Fix { label: "See what runs there".into(), command: "gruntas status".into() } }
}

fn engine_refusal(e: crate::engine::EngineError) -> Refusal {
    // Its message names the session by its id, which no chat shows.
    let line = if e.code == "session_busy" { "It is at work already, here or in another gruntas" } else { &e.message };
    host_refusal(&e.code, line)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Who ended a turn before it finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// The person, with an interrupt.
    Person,
    /// The daemon, as it went.
    Daemon,
    /// The start path, a turn gone quiet: its own interrupt is noted after
    /// it, as a person's is.
    Quiet,
}

/// Each interrupt asked for and not taken yet ([`take_asked`]), by its
/// session, oldest first.
static ASKED: Mutex<Vec<(String, By)>> = Mutex::new(Vec::new());

fn asked() -> std::sync::MutexGuard<'static, Vec<(String, By)>> {
    ASKED.lock().unwrap_or_else(|e| e.into_inner())
}

fn note_asked(session: &str, by: By) {
    let mut a = asked();
    a.push((session.to_string(), by));
    // Most are sessions nothing here started, whose turns nobody takes.
    let over = a.len().saturating_sub(64);
    a.drain(..over);
}

/// A client asked, as `origin`, for `session`'s running turn to be
/// interrupted: told by the daemon as it takes the command, so before that
/// turn ends. An agent's is not the person's stop, and may yet be refused
/// (`steer::check`); one with no origin is a terminal's.
pub fn interrupt_asked(session: &str, origin: Option<&crate::protocol::Origin>) {
    if by_person(origin) {
        note_asked(session, By::Person);
    }
}

/// The interrupt `interrupt_asked` was told of was refused (no turn of
/// `session` runs yet, say), so it ended nothing: that one is forgotten,
/// and no other, which may have ended a turn nobody has taken yet.
pub fn interrupt_refused(session: &str, origin: Option<&crate::protocol::Origin>) {
    let mut a = asked();
    if by_person(origin)
        && let Some(i) = a.iter().rposition(|(s, by)| s == session && *by == By::Person)
    {
        a.remove(i);
    }
}

fn by_person(origin: Option<&crate::protocol::Origin>) -> bool {
    origin.is_none_or(|o| o.kind != crate::protocol::OriginKind::Agent)
}

/// The daemon is going, and ends `session`'s running turn: told before it
/// interrupts it, and written beside its record, so that the next daemon
/// takes that turn up again (`Cut::Restart`) even when this one exits
/// before the turn's end is taken; or never does, when the person's own
/// interrupt was ending it.
// blocking: on the way out, and only for a session held here.
pub fn daemon_going(session: &str) {
    let person = who(session) == Some(By::Person);
    note_asked(session, By::Daemon);
    if let Some(here) = super::direction::here() {
        here.change(session, &mut |_, w| {
            if person {
                w.stopped = true;
            } else {
                w.cut = w.cut.or(Some(Cut::Restart));
            }
        });
    }
}

/// `session`'s turn went quiet and is about to be interrupted for it,
/// unless something is ending it already: whether it is.
fn hung(session: &str) -> bool {
    let ending = who(session).is_some();
    if !ending {
        note_asked(session, By::Quiet);
    }
    !ending
}

/// Who ended `session`'s turn, of those asked since last taken: the person,
/// whoever else did too; the start path for a quiet one, whose own
/// interrupt is the first after it, unless the person asked as well.
fn who(session: &str) -> Option<By> {
    let its: Vec<By> = asked().iter().filter(|(s, _)| s == session).map(|(_, by)| *by).collect();
    let persons = its.iter().filter(|by| **by == By::Person).count();
    match its.first()? {
        By::Quiet if persons <= 1 => Some(By::Quiet),
        _ if persons > 0 => Some(By::Person),
        by => Some(*by),
    }
}

/// `who`, taken: forgotten.
fn take_asked(session: &str) -> Option<By> {
    let by = who(session);
    asked().retain(|(s, _)| s != session);
    by
}

/// Whether a turn's error `code` says its harness's process died: Claude
/// Code's or Codex's, pi's, or pi's gate, which runs inside pi and goes
/// with it (a pi that outlives it is stopped).
pub fn harness_died(code: &str) -> bool {
    matches!(code, "backend_exited" | "pi_exited" | "pi_gate_lost")
}

/// Whether a turn was refused because the daemon is going: it takes no new
/// one (`host_stopping`), or its socket is let go already.
pub fn daemon_went(r: &Refusal) -> bool {
    going(&r.code)
}

fn going(code: &str) -> bool {
    matches!(code, "host_stopping" | "host_unavailable" | "host_gone")
}

/// How a turn that started ended, by what the daemon answered for it;
/// `asked`, who ended it, when someone did; `spent`, the catalog's line
/// when no account here is left to run it.
fn over(harness: Harness, asked: Option<By>, spent: impl FnOnce() -> Option<String>, done: Result<Option<RunResult>, crate::engine::EngineError>) -> TurnOver {
    let (status, error, instance) = match done {
        Ok(Some(r)) => (Some(r.status), r.error, r.model.instance),
        Ok(None) => (None, None, String::new()),
        Err(e) => (None, Some(e.info()), String::new()),
    };
    match (status, error) {
        (Some(TurnStatus::Completed), _) => TurnOver::Done,
        _ if asked == Some(By::Person) => TurnOver::Stopped,
        _ if asked == Some(By::Daemon) => TurnOver::DaemonWent,
        // The daemon is this process: its socket closing is it going.
        (_, Some(e)) if going(&e.code) => TurnOver::DaemonWent,
        _ if asked == Some(By::Quiet) => TurnOver::Hung,
        (_, Some(e)) if harness_died(&e.code) => TurnOver::Crashed(format!("{} exited before it finished", harness.name())),
        (_, Some(e)) => TurnOver::Failed(why(harness, &instance, spent, &e)),
        (Some(TurnStatus::Interrupted), None) => TurnOver::Failed("It was interrupted before it finished".into()),
        (_, None) => TurnOver::Failed("It ended without saying why".into()),
    }
}

/// Why a turn on the account `instance` failed, as a chat may show it: the
/// catalog's line where it has one, else the error's first sentence, without
/// the account or a path (`direction::reason`). What follows it says how to
/// go on at a terminal, by the session's id.
fn why(harness: Harness, instance: &str, spent: impl FnOnce() -> Option<String>, e: &crate::protocol::ErrorInfo) -> String {
    match e.code.as_str() {
        // This account's limit; every account's only when none is left.
        "rate_limited" | "usage_limit" => spent().unwrap_or_else(|| {
            let resets = e.resets_at_ms.map(|ms| format!(", which resets at {}", crate::host::clock(ms))).unwrap_or_default();
            format!("The account reached its limit{resets}")
        }),
        "not_authenticated" => failure::not_signed_in(harness).line,
        "backend_resume_failed" => format!("{} could not open its session again", harness.name()),
        // These begin with the configured binary, or name a directory.
        "backend_not_found" => format!("{} was not found on its machine", harness.name()),
        "backend_unresponsive" => format!("{} did not answer", harness.name()),
        "pi_session_dir" => "pi's session could not be kept on its machine".into(),
        _ => {
            let first = super::direction::reason(&e.message);
            if instance.is_empty() { first } else { first.replace(&format!(" on {instance}"), "") }
        }
    }
}

/// The catalog's line when every account here that could run `harness` is
/// out of usage; none when one is left, or none is signed in.
fn spent(m: &Machine, harness: Harness) -> Option<String> {
    account_here(&(m.instances)(), harness, now_ms()).err().filter(|r| r.failure() == Some(failure::Failure::OutOfUsage)).map(|r| r.line)
}

/// Runs `cmd` on a client of `m`'s daemon connected in `cwd` that answers
/// approvals, on a thread of its own, for the whole turn: its session id is
/// sent back once the turn has started (or why it did not), each approval
/// handed to `events` as a question, and how the turn ended ([`over`]) told
/// to `events`, `harness` named in it.
fn run_turn(m: Arc<Machine>, cwd: PathBuf, switch: Option<ModelRef>, (harness, cmd): (Harness, Command), events: Events) -> Result<String, Refusal> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, Refusal>>();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            let _ = tx.send(Err(host_refusal("host_failed", "This machine has no async runtime for the session")));
            return;
        };
        rt.block_on(async move {
            let d = match Client::connect_as(&m.socket, &cwd, &m.version, true, true).await {
                Ok(d) => d,
                Err(ConnectError::Failed(e)) => return drop(tx.send(Err(engine_refusal(e)))),
                Err(ConnectError::Absent) => return drop(tx.send(Err(host_refusal("host_unavailable", "gruntas is not running in the background here")))),
            };
            if let Some(model) = switch
                && let Err(e) = d.execute(Command::SwitchModel { session_id: None, model, origin: None }, tokio::sync::mpsc::channel(1).0).await
            {
                return drop(tx.send(Err(engine_refusal(e))));
            }
            // One asked before this turn is not this turn's.
            if let Command::Prompt { session_id: Some(s), .. } = &cmd {
                take_asked(s);
            }
            let (out, mut lines) = tokio::sync::mpsc::channel(256);
            let run = d.execute(cmd, out);
            tokio::pin!(run);
            let (mut session, mut closed) = (None::<String>, false);
            let mut quiet = super::quiet::Watch::new(&cwd, m.quiet);
            let mut look = tokio::time::interval(m.quiet / 15);
            look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Interrupted for being quiet: until when its end is waited for.
            let mut ending = None::<tokio::time::Instant>;
            loop {
                tokio::select! {
                    biased;
                    line = lines.recv(), if !closed => match line.inspect(|l| quiet.heard(l)) {
                        Some(StreamLine::Log(ev)) if session.is_none() && matches!(ev.body, LogBody::TurnStarted { .. }) => {
                            session = Some(ev.session_id.clone());
                            let _ = tx.send(Ok(ev.session_id));
                        }
                        Some(StreamLine::Live(ev)) => approval(&ev, &events),
                        Some(_) => {}
                        None => closed = true,
                    },
                    _ = look.tick(), if ending.is_none() => {
                        if let Some(s) = &session
                            && quiet.hung()
                            && hung(s)
                        {
                            eprintln!("gruntas: a started session said nothing for {:?} and none of its commands ran on: interrupting it", m.quiet);
                            ending = Some(tokio::time::Instant::now() + HUNG_GRACE);
                            let (m, s) = (m.clone(), s.clone());
                            std::thread::spawn(move || interrupt(&m, &s).map_err(|r| eprintln!("gruntas: a session gone quiet could not be interrupted: {}", r.line)));
                        }
                    }
                    // Its harness is deaf to that too: no longer waited for.
                    _ = async { tokio::time::sleep_until(ending.unwrap_or_else(tokio::time::Instant::now)).await }, if ending.is_some() => {
                        if let Some(s) = &session {
                            take_asked(s);
                            events.turn_ended(s, TurnOver::Hung);
                        }
                        return;
                    }
                    done = &mut run => {
                        match (&session, done) {
                            (Some(s), done) => {
                                // Before its end is told, which carries it.
                                super::direction::said_last(s, done.as_ref().ok().and_then(Option::as_ref).map_or("", |r| &r.result));
                                events.turn_ended(s, over(harness, take_asked(s), || spent(&m, harness), done));
                            }
                            (None, Err(e)) => drop(tx.send(Err(engine_refusal(e)))),
                            (None, Ok(_)) => drop(tx.send(Err(host_refusal("not_started", "The session ended before its turn started. Send it again")))),
                        }
                        return;
                    }
                }
            }
        });
    });
    rx.recv().unwrap_or_else(|_| Err(host_refusal("host_failed", "The session's turn did not start")))
}

/// What an approval on a turn's stream tells `events`: each question it
/// asks, held; or that it was answered, by an attached client at the
/// terminal or by the hold's own answer, so it rings no more.
fn approval(ev: &LiveEvent, events: &Events) {
    match ev {
        LiveEvent::ApprovalRequested(r) => {
            for q in questions_of(r) {
                events.asked(&r.session_id, &r.request_id, q);
            }
        }
        // The daemon, going, ends the turn and so the approval: its question
        // is still the person's to answer, to the next one.
        LiveEvent::ApprovalResolved { session_id, .. } if who(session_id) == Some(By::Daemon) => {}
        LiveEvent::ApprovalResolved { session_id, request_id, .. } => events.answered(session_id, request_id),
        _ => {}
    }
}

/// `session`'s running turn on `m`'s daemon interrupted; none running is
/// stopped already.
fn interrupt(m: &Machine, session: &str) -> Result<(), Refusal> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| host_refusal("host_failed", "This machine has no async runtime to stop the session"))?;
    rt.block_on(async {
        match Client::connect_as(&m.socket, Path::new("/"), &m.version, false, true).await {
            Ok(d) => match d.execute(Command::Interrupt { session_id: session.to_string(), origin: None }, tokio::sync::mpsc::channel(1).0).await {
                // No turn running is stopped already; one about to
                // start is stopped once it has (`start::stop_if_ended`).
                Err(e) if e.code != "no_running_turn" => Err(engine_refusal(e)),
                _ => Ok(()),
            },
            Err(ConnectError::Failed(e)) => Err(engine_refusal(e)),
            // No daemon here: nothing of the session runs.
            Err(ConnectError::Absent) => Ok(()),
        }
    })
}

impl Engine for DaemonEngine {
    fn machine(&self) -> String {
        self.m.name.clone()
    }

    fn has_room(&self, placed: usize) -> bool {
        super::placement::room_in(&(self.m.capacity)(), u32::try_from(placed).unwrap_or(u32::MAX))
    }

    fn others_running(&self) -> u32 {
        // One waiting on the person since before a restart runs no turn.
        let held = self.held.list().iter().filter(|h| h.state == SessionState::Running).count();
        (self.m.capacity)().agent_slots.in_use.saturating_sub(u32::try_from(held).unwrap_or(u32::MAX))
    }

    fn harness(&self, asked: Option<Harness>) -> Harness {
        harness_for(asked, configured_harness(&self.m.sessions))
    }

    fn can_run(&self, harness: Harness) -> Result<(), Refusal> {
        if harness == Harness::Pi {
            // pi's engine (U07) starts the pi on the PATH: none, no start.
            (self.m.pi)().map_err(|e| Refusal { code: e.code, line: e.message, fix: Fix { label: "Install pi, then send it again".into(), command: "gruntas pi extension".into() } })?;
        }
        account_here(&(self.m.instances)(), harness, now_ms()).map(drop)
    }

    fn sandbox(&self) -> bool {
        (self.m.sandbox)()
    }

    fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal> {
        self.can_run(plan.harness)?;
        if plan.confined() && !self.sandbox() {
            return Err(super::start::no_sandbox());
        }
        let clone = (self.m.clone_of)(&plan.project)?;
        let model = account_here(&(self.m.instances)(), plan.harness, now_ms())?;
        let mode = self.mode(&clone)?;
        let (wt, live) = crate::worktree::create_from_default(&clone, &self.m.worktrees, &plan.held_as).map_err(|e| host_refusal("worktree_failed", &format!("No worktree for {}: {e}", plan.project)))?;
        let discard = |live: crate::worktree::manage::Held, trusted: bool| {
            drop(live);
            if trusted {
                (self.m.untrust)(&wt.path);
                if let Some(dir) = self.m.socket.parent() {
                    unpin_started(dir, &wt.path);
                }
            }
            let _ = crate::worktree::discard(&wt);
        };
        if let Err(e) = (self.m.trust)(&wt.path) {
            discard(live, false);
            return Err(host_refusal("trust_failed", &format!("The worktree for {} could not be trusted: {e}", plan.project)));
        }
        // Its repository settings as they are before anything of it runs:
        // what its profile holds every turn to (D4).
        // Kept beside its held record, so a restart keeps it.
        let pinned = (self.m.pin_for)(&wt.path).map_err(|e| format!("The settings of {} do not read: {e}", plan.project)).and_then(|pin| {
            let dir = self.m.socket.parent().ok_or("this daemon has no directory to keep them in")?;
            pin_started(dir, &wt.path, pin).map_err(|e| format!("The settings of {} could not be kept: {e}", plan.project))
        });
        if let Err(e) = pinned {
            discard(live, true);
            return Err(host_refusal("bad_settings", &e));
        }
        // Held, profile and all, before its first turn runs; stopped
        // meanwhile, nothing runs.
        if !events.ready(&plan.held_as, &wt.path.display().to_string(), &wt.branch()) {
            discard(live, true);
            return Err(super::start::no_session());
        }
        let started = run_turn(self.m.clone(), wt.path.clone(), Some(model.clone()), (plan.harness, plan_prompt(plan, model, mode, self.parent_of(plan))), events);
        let session = match started {
            Ok(s) => s,
            Err(r) => {
                discard(live, true);
                return Err(r);
            }
        };
        self.live.lock().unwrap_or_else(|e| e.into_inner()).insert(session.clone(), (live, mode));
        Ok(Begun { session, worktree: wt.path.display().to_string(), branch: wt.branch() })
    }

    fn deliver(&self, held: &HeldSession, text: &str, confined: bool, events: Events) -> Result<(), Refusal> {
        if confined && !self.sandbox() {
            return Err(super::start::no_sandbox());
        }
        // The mode it began in; one held from before a restart, `default`.
        let mode = self.live.lock().unwrap_or_else(|e| e.into_inner()).get(&held.session).map_or(PermissionMode::Default, |(_, m)| *m);
        run_turn(self.m.clone(), PathBuf::from(&held.worktree), None, (held.harness, next_prompt(held, text, mode, confined, None)), events).map(drop)
    }

    fn stop(&self, held: &HeldSession) -> Result<(), Refusal> {
        let stopped = interrupt(&self.m, &held.session);
        // Its worktree and branch are kept (D11); only the live hold goes.
        if stopped.is_ok() {
            self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&held.session);
        }
        stopped
    }

    fn may_steer(&self, request: &Request, held: &HeldSession) -> Result<(), Refusal> {
        let origin = steering_origin(request, &self.m.name);
        crate::steer::allow(crate::steer::read(&self.m.sessions), Some(&origin), &held.session, &self.m.sessions).map_err(|why| Refusal { code: "steer_refused".into(), line: why, fix: Fix { label: "At a terminal there, let it with".into(), command: "gruntas config set steer any".into() } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::failure::Failure;
    use gruntas_client::direction::fake;
    use gruntas_client::presence::AnnouncedWindow;
    use gruntas_client::protocol::LimitState;

    fn instance(name: &str, kind: &str, used: Option<f64>, limited: bool) -> AnnouncedInstance {
        let windows = used.map(|u| vec![AnnouncedWindow { window: "five_hour".into(), status: if limited { LimitState::Limited } else { LimitState::Allowed }, used_percent: Some(u), resets_at_ms: Some(now_ms() + 3_600_000), seen_at_ms: now_ms() }]).unwrap_or_default();
        AnnouncedInstance { name: name.into(), kind: kind.into(), ready: true, state: "ready".into(), fix: None, models: vec!["sonnet-5-5".into()], limit: None, login: None, windows }
    }

    /// D8 and the live finding: this machine's own ready account with the
    /// most usage left; one at its limit skipped, even with the most left;
    /// the sender's account is never asked for; all limited, out of usage.
    #[test]
    fn d8_the_account_is_this_machines_with_the_most_left_never_a_limited_one() {
        let claude = "claude-code";
        let here = vec![
            instance("claude", claude, Some(80.0), false),
            instance("claude:work", claude, Some(30.0), false),
            instance("claude:spare", claude, Some(5.0), true),
            instance("codex", "codex-app-server", Some(0.0), false),
        ];
        assert_eq!(account_here(&here, Harness::Claude, now_ms()).unwrap(), ModelRef { instance: "claude:work".into(), model: "sonnet-5-5".into() });
        assert_eq!(account_here(&here, Harness::Codex, now_ms()).unwrap().instance, "codex");
        // Usage unknown ranks after one known to have room.
        let unknown = vec![instance("claude:new", claude, None, false), instance("claude", claude, Some(60.0), false)];
        assert_eq!(account_here(&unknown, Harness::Claude, now_ms()).unwrap().instance, "claude");
        let spent = vec![instance("claude", claude, Some(100.0), true)];
        assert_eq!(account_here(&spent, Harness::Claude, now_ms()).unwrap_err().failure(), Some(Failure::OutOfUsage));
        assert_eq!(account_here(&[], Harness::Codex, now_ms()).unwrap_err().failure(), Some(Failure::NotSignedIn));
        // A start from another device naming the sender's default account,
        // which this machine lacks, runs on this machine's own; one naming
        // an account at its limit here does not run there.
        let sender = ModelRef { instance: "claude:laptop".into(), model: "sonnet-5-5".into() };
        assert_eq!(account_for(&here, &sender, now_ms()).unwrap().instance, "claude:work");
        let at_limit = ModelRef { instance: "claude:spare".into(), model: "sonnet-5-5".into() };
        assert_eq!(account_for(&here, &at_limit, now_ms()).unwrap().instance, "claude:work");
        let fine = ModelRef { instance: "claude".into(), model: "sonnet-5-5".into() };
        assert_eq!(account_for(&here, &fine, now_ms()).unwrap(), fine, "one ready here with room is kept");
    }

    /// Review round 1: the account a start moves to keeps the model asked,
    /// never the first of the new account's list; an account of the wrong
    /// kind is never picked for it, whatever its name; and with no account
    /// here that runs the model, the catalog's line, nothing substituted.
    #[test]
    fn d8_the_fallback_account_keeps_the_model_asked_or_says_why_not() {
        let mut work = instance("claude:work", "claude-code", Some(30.0), false);
        work.models = vec!["sonnet-5-5".into(), "opus-5-5".into()];
        let here = vec![work, instance("codex-main", "codex-app-server", Some(0.0), false)];
        let opus = ModelRef { instance: "claude:laptop".into(), model: "opus-5-5".into() };
        assert_eq!(account_for(&here, &opus, now_ms()).unwrap(), ModelRef { instance: "claude:work".into(), model: "opus-5-5".into() });
        // A Claude model on an account named like Codex's: still Claude's.
        let named_codex = ModelRef { instance: "codex-laptop".into(), model: "opus-5-5".into() };
        assert_eq!(account_for(&here, &named_codex, now_ms()).unwrap().instance, "claude:work");
        // A GPT goes to Codex, on the GPT asked.
        let gpt = ModelRef { instance: "codex:laptop".into(), model: "gpt-5.5".into() };
        assert_eq!(account_for(&here, &gpt, now_ms()).unwrap(), ModelRef { instance: "codex-main".into(), model: "gpt-5.5".into() });
        // No Codex account here: refused with the catalog's line.
        let claude_only = vec![instance("claude", "claude-code", Some(10.0), false)];
        assert_eq!(account_for(&claude_only, &gpt, now_ms()).unwrap_err().failure(), Some(Failure::NotSignedIn));
        // A Codex account at its limit is out of usage, never a Claude one.
        let spent = vec![instance("claude", "claude-code", Some(10.0), false), instance("codex", "codex-app-server", Some(100.0), true)];
        assert_eq!(account_for(&spent, &gpt, now_ms()).unwrap_err().failure(), Some(Failure::OutOfUsage));
        // A model neither harness runs.
        let grok = ModelRef { instance: "claude".into(), model: "grok-4".into() };
        assert!(account_for(&claude_only, &grok, now_ms()).is_err());
    }

    /// U08's second seam (its pending `u03_u11_…`): a chat-profile session
    /// runs fenced (`first_prompt`, `next_prompt`), and the fence the host
    /// holds a fenced session to (`launch::Fence::of(launch::hidden(..))`,
    /// `host.rs`) keeps it from writing gruntas's home — the chat opt-in, the
    /// day's count and the dial (`config.json`): not by Claude's own file
    /// tools (`claude::fence_guard`), and not by a command, which runs in
    /// each backend's sandbox with the home hidden whole (Claude Code's
    /// `denyRead`, failing closed; Codex's `none`).
    #[test]
    fn u03_u11_a_chat_profile_session_cannot_write_the_opt_in_the_count_or_the_dial() {
        let root = std::env::temp_dir().join(format!("gruntas-u03-fence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, worktree) = (root.join("user/.gruntas"), root.join("user/src/shop-wt"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let user = root.join("user").display().to_string();
        let env = |k: &str| if k == "HOME" { user.clone() } else { String::new() };
        let fence = crate::launch::Fence::of(crate::launch::hidden(&home, &env));
        let claude = crate::launch::claude_fence(&fence);
        let codex = crate::launch::codex_fence(&fence, &worktree, true).join(" ");
        for name in ["chat-opt-in.json", "chat-starts.json", "config.json"] {
            let path = home.join(name);
            std::fs::write(&path, "{}").unwrap();
            assert!(!fence.writes(&path), "{name}: within the fence");
            for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit"] {
                let answer = crate::claude::fence_guard(&fence, &worktree, &serde_json::json!({"tool_name": tool, "tool_input": {"file_path": path.display().to_string(), "notebook_path": path.display().to_string()}}));
                assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny", "{name} by {tool}: {answer}");
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}", "{name}: changed");
        }
        assert!(fence.writes(&worktree.join("src.rs")), "its own worktree is its to write");
        let hidden = home.display().to_string();
        assert!(claude["sandbox"]["filesystem"]["denyRead"].as_array().unwrap().iter().any(|p| p == hidden.as_str()), "{claude}");
        assert_eq!((claude["sandbox"]["failIfUnavailable"].as_bool(), claude["sandbox"]["allowUnsandboxedCommands"].as_bool()), (Some(true), Some(false)));
        assert!(codex.contains(&format!("{hidden}\"=\"none\"")), "{codex}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// OC04, D19: a session at work elsewhere is refused without its id.
    #[test]
    fn oc04_a_busy_session_is_refused_without_its_id() {
        let r = engine_refusal(crate::engine::EngineError::new("session_busy", format!("session {} is running in another gruntas. Wait for its turn to finish", fake::SESSION)));
        assert_eq!((r.code.as_str(), r.line.as_str()), ("session_busy", "It is at work already, here or in another gruntas"));
    }

    /// D13: a chat-held start or turn is fenced; any other is not.
    #[test]
    fn d13_a_chat_held_start_or_turn_is_fenced() {
        let model = ModelRef { instance: "claude".into(), model: "sonnet-5-5".into() };
        for fence in [true, false] {
            let Command::Prompt { fenced, .. } = first_prompt("fix it", model.clone(), PermissionMode::Default, fence, None) else { panic!() };
            assert_eq!(fenced, fence);
            let Command::Prompt { fenced, .. } = next_prompt(&fake::held_session(), "and this", PermissionMode::Default, fence, None) else { panic!() };
            assert_eq!(fenced, fence);
        }
    }

    /// D8: the harness named in the sentence, else the config's, else
    /// Claude Code.
    #[test]
    fn d8_the_harness_is_the_sentences_else_the_configs() {
        let home = std::env::temp_dir().join(format!("gruntas-harness-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        assert_eq!(configured_harness(&sessions), Harness::Claude);
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"harness":"codex"}"#).unwrap();
        assert_eq!(configured_harness(&sessions), Harness::Codex);
        assert_eq!(harness_for(None, configured_harness(&sessions)), Harness::Codex);
        assert_eq!(harness_for(Some(Harness::Pi), configured_harness(&sessions)), Harness::Pi);
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"harness":"emacs"}"#).unwrap();
        assert_eq!(configured_harness(&sessions), Harness::Claude);
        assert!(parse_harness("emacs").is_err());
        for w in HARNESS_WORDS {
            assert_eq!(harness_word(parse_harness(w).unwrap()), w);
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// D2, D9: the first prompt turns rollover on; a message continuing the
    /// idle session keeps it on, in the mode the session started in, never
    /// the `default` the old steer forced on every one.
    #[test]
    fn d9_every_turn_keeps_rollover_on_and_the_started_mode() {
        let model = ModelRef { instance: "claude:work".into(), model: "sonnet-5-5".into() };
        let Command::Prompt { rollover, permission_mode, attendance, model: Some(m), .. } = first_prompt("fix it", model.clone(), started_mode(PermissionMode::AcceptEdits), false, None) else { panic!() };
        assert_eq!((rollover, permission_mode, attendance, m), (Some(Rollover::Auto), PermissionMode::AcceptEdits, Some(Attendance::Unattended), model));
        let held = HeldSession { rollover: true, ..fake::held_session() };
        let Command::Prompt { rollover, permission_mode, session_id, model, .. } = next_prompt(&held, "now the docs", started_mode(PermissionMode::AcceptEdits), false, None) else { panic!() };
        assert_eq!((rollover, permission_mode, session_id.as_deref(), model), (Some(Rollover::Auto), PermissionMode::AcceptEdits, Some(fake::SESSION), None));
        assert_eq!(started_mode(PermissionMode::BypassPermissions), PermissionMode::Default, "a start never asks nobody");
    }

    /// A request of this machine's own: its terminal and chats are the
    /// person; from inside a session, that session's agent; MCP with no
    /// session, an agent of none.
    #[test]
    fn r_sec_4_a_local_request_is_judged_by_its_entrance() {
        use crate::protocol::OriginKind;
        let local = Request::new("stop", Entrance::Terminal);
        assert_eq!(steering_origin(&local, "studio").kind, OriginKind::Person);
        let inside = Request { origin: Some(Origin::Session { session: fake::OTHER.into() }), ..local };
        assert_eq!(steering_origin(&inside, "studio").session_id.as_deref(), Some(fake::OTHER));
        let mcp = Request::new("stop", Entrance::Mcp);
        assert_eq!(steering_origin(&mcp, "studio").kind, OriginKind::Agent);
    }

    /// Review round 2 (the decision on security M1 and correctness 1), and
    /// round 3 (security M1): a request from another machine is judged as
    /// a `message` from that device is today (`god::steer`): a person's
    /// entrance there as the device's person (a viewer's message, a take),
    /// a session there as an agent of that session with its attendance, as
    /// `gruntas_message`'s origin carries it (`mcp::god::steer::origin`),
    /// an agent with none as an agent of none. A session origin forwarded
    /// with no attendance is a held session's, which runs unattended. So a
    /// remote stop, message or stop-all is allowed exactly when today's
    /// message would be, under every setting: under the default an
    /// unattended session there, with no log here and not the parent, is
    /// refused, and an attended one passes.
    #[test]
    fn r_sec_4_a_remote_request_is_judged_as_todays_message_from_its_device() {
        use crate::protocol::{Attendance, Origin as O, OriginKind};
        const SENDER: &str = "laptop-device";
        let home = std::env::temp_dir().join(format!("gruntas-steer-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        // The target, started by PARENT; LONER, a session here that runs
        // unattended and started nothing. fake::OTHER has no log here: a
        // session on the sending machine.
        const PARENT: &str = "0190f3c2-0000-7000-8000-00000000aaaa";
        const LONER: &str = "0190f3c2-0000-7000-8000-00000000bbbb";
        const THERE: &str = fake::OTHER;
        let record = |id: &str, started_by: Option<&str>, attendance: Option<Attendance>| drop(crate::log::SessionLog::create_as(&sessions, id.to_string(), Path::new("/w"), "test", None, None, attendance, started_by, false).unwrap());
        record(fake::SESSION, Some(PARENT), None);
        record(LONER, None, Some(Attendance::Unattended));
        // Today's message from SENDER, as each sender builds it: a session's
        // with the attendance its registration records.
        let person = |via: Option<&str>| O { role: None, kind: OriginKind::Person, session_id: None, device: Some(SENDER.into()), attendance: None, via: via.map(String::from) };
        let agent = |session: Option<&str>, attendance: Option<Attendance>| O { role: None, kind: OriginKind::Agent, session_id: session.map(String::from), device: Some(SENDER.into()), attendance, via: None };
        let remote = |entrance: Entrance, origin: Option<Origin>| Request { remote: true, sent_from: Some(SENDER.into()), origin, ..Request::new("stop", entrance) };
        let stated = |entrance: Entrance, session: &str, attendance: Attendance| Request { attendance: Some(attendance), ..remote(entrance, Some(Origin::Session { session: session.into() })) };
        let chat = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
        let session = |s: &str| Some(Origin::Session { session: s.into() });
        let (attended, unattended) = (Some(Attendance::Attended), Some(Attendance::Unattended));
        let cases = [
            (remote(Entrance::Terminal, None), person(None)),
            (remote(Entrance::Chat, None), person(Some("chat"))),
            (remote(Entrance::Assistant, None), person(Some("chat"))),
            (remote(Entrance::Chat, chat.clone()), person(Some("telegram"))),
            (remote(Entrance::Terminal, chat), person(Some("telegram"))),
            (remote(Entrance::Mcp, None), agent(None, None)),
            // Forwarded with none stated: a held session's, unattended.
            (remote(Entrance::Mcp, session(PARENT)), agent(Some(PARENT), unattended)),
            (remote(Entrance::Mcp, session(LONER)), agent(Some(LONER), unattended)),
            (remote(Entrance::Mcp, session(THERE)), agent(Some(THERE), unattended)),
            (remote(Entrance::Terminal, session(THERE)), agent(Some(THERE), unattended)),
            (stated(Entrance::Mcp, THERE, Attendance::Unattended), agent(Some(THERE), unattended)),
            (stated(Entrance::Terminal, THERE, Attendance::Unattended), agent(Some(THERE), unattended)),
            (stated(Entrance::Mcp, THERE, Attendance::Attended), agent(Some(THERE), attended)),
        ];
        for setting in [crate::steer::Setting::Children, crate::steer::Setting::Attended, crate::steer::Setting::Any] {
            let allowed = |o: &O| crate::steer::allow(setting, Some(o), fake::SESSION, &sessions).is_ok();
            for (request, today) in &cases {
                let o = steering_origin(request, "studio");
                assert_eq!(o, *today, "{request:?}");
                assert_eq!(allowed(&o), allowed(today), "{setting:?} {request:?}");
                // An unattended session that is not the parent reaches no
                // further than the same device's request through the same
                // entrance without it, MCP included.
                let unattended_stranger = matches!(&request.origin, Some(Origin::Session { session }) if session != PARENT) && o.attendance == unattended;
                if unattended_stranger {
                    let bare = steering_origin(&Request { origin: None, attendance: None, ..request.clone() }, "studio");
                    assert!(!allowed(&o) || allowed(&bare), "{setting:?}: the claim widened {request:?}");
                }
            }
        }
        // The default setting: a stop from the laptop's terminal or from a
        // Telegram chat it serves passes (D2, D16); an agent's of no session,
        // or of an unattended session that did not start it, here or there,
        // does not; an attended session there passes, as its message does.
        let default = crate::steer::read(&sessions);
        assert_eq!(default, crate::steer::Setting::Attended);
        let judge_in = |setting, r: &Request| crate::steer::allow(setting, Some(&steering_origin(r, "studio")), fake::SESSION, &sessions).is_ok();
        let judge = |r: &Request| judge_in(default, r);
        assert!(judge(&remote(Entrance::Terminal, None)) && judge(&remote(Entrance::Chat, Some(Origin::Chat { chat: "telegram".into(), message: 7 }))));
        assert!(!judge(&remote(Entrance::Mcp, None)), "an agent of no session");
        assert!(!judge(&remote(Entrance::Mcp, session(LONER))), "an unattended session here that did not start it");
        for setting in [crate::steer::Setting::Attended, crate::steer::Setting::Children] {
            assert!(!judge_in(setting, &remote(Entrance::Mcp, session(THERE))), "{setting:?}: a held session there, no log here, not the parent");
            assert!(!judge_in(setting, &stated(Entrance::Mcp, THERE, Attendance::Unattended)), "{setting:?}: an unattended session there");
        }
        assert!(judge(&stated(Entrance::Mcp, THERE, Attendance::Attended)), "an attended session there");
        assert!(!judge_in(crate::steer::Setting::Children, &stated(Entrance::Mcp, THERE, Attendance::Attended)), "children: not its parent");
        assert!(judge(&remote(Entrance::Mcp, session(PARENT))), "its parent");
        // This machine's own request from a session states what its entrance
        // read, and is judged by the log here besides, as today.
        let local = |attendance| Request { origin: session(THERE), attendance, ..Request::new("stop", Entrance::Mcp) };
        assert_eq!(steering_origin(&local(None), "studio").attendance, None);
        assert_eq!(steering_origin(&local(unattended), "studio").attendance, unattended);
        // Marked remote with no signer: nothing vouches for it.
        let unsigned = Request { sent_from: None, ..remote(Entrance::Terminal, None) };
        assert_eq!((steering_origin(&unsigned, "studio").kind, steering_origin(&unsigned, "studio").session_id), (OriginKind::Agent, None));
        assert!(!judge(&unsigned));
        let _ = std::fs::remove_dir_all(&home);
    }

    fn ended(status: TurnStatus, error: Option<crate::engine::EngineError>) -> Result<Option<RunResult>, crate::engine::EngineError> {
        let model = ModelRef { instance: "claude:work".into(), model: "sonnet-5-5".into() };
        Ok(Some(RunResult { session_id: fake::SESSION.into(), turn_id: "t".into(), status, is_error: error.is_some(), result: String::new(), model, usage: Default::default(), cost_usd: None, duration_ms: 1, num_model_calls: 1, error: error.map(|e| e.info()), unread_steers: Vec::new(), switch_offer: None, worktree: None, peak_memory_bytes: None }))
    }

    /// OC02: a turn is done only when it completed. An interrupt someone
    /// asked for is a stop, whatever the harness made of it; one nobody
    /// asked for is a failure; a harness that died crashed, on each of the
    /// three; and no reason names an account or a session's id, or says
    /// that another message picks the session up.
    #[test]
    fn oc02_a_turn_is_done_only_when_it_completed() {
        use crate::engine::EngineError;
        let failed = |code: &str, said: &str| ended(TurnStatus::Failed, Some(EngineError::new(code, said)));
        // Asked by the person, or by nobody.
        let over = |harness, asked: bool, done| over(harness, asked.then_some(By::Person), || None, done);
        assert_eq!(over(Harness::Claude, false, ended(TurnStatus::Completed, None)), TurnOver::Done);
        assert_eq!(over(Harness::Claude, true, ended(TurnStatus::Completed, None)), TurnOver::Done, "it finished before the interrupt landed");
        let gone = [
            (Harness::Claude, "backend_exited", "claude exited (exit status: 3) before the turn finished. The session is kept. Continue it with --resume", "Claude Code exited before it finished"),
            (Harness::Codex, "backend_exited", "codex app-server exited before the turn finished. The session is kept. Continue it with --resume", "Codex exited before it finished"),
            (Harness::Pi, "pi_exited", "pi exited. Its session is kept: send the message again to resume it", "pi exited before it finished"),
            (Harness::Pi, "pi_gate_lost", "pi's gruntas gate let go of gruntas mid-turn, so pi was stopped. Its session is kept", "pi exited before it finished"),
        ];
        for (harness, code, said, why) in gone {
            assert_eq!(over(harness, false, failed(code, said)), TurnOver::Crashed(why.into()));
            assert_eq!(over(harness, true, failed(code, said)), TurnOver::Stopped, "asked to stop, and gone");
        }
        for harness in [Harness::Claude, Harness::Codex, Harness::Pi] {
            assert_eq!(over(harness, true, ended(TurnStatus::Interrupted, None)), TurnOver::Stopped);
            assert_eq!(over(harness, false, ended(TurnStatus::Interrupted, None)), TurnOver::Failed("It was interrupted before it finished".into()), "nobody asked");
        }
        assert_eq!(over(Harness::Codex, false, failed("not_authenticated", "Codex is not signed in for the codex:team account")), TurnOver::Failed("Codex is not signed in".into()));
        assert_eq!(over(Harness::Codex, false, failed("backend_resume_failed", "Codex on codex:team could not resume its thread 0190")), TurnOver::Failed("Codex could not open its session again".into()));
        assert_eq!(over(Harness::Claude, false, failed("backend_failed", "Claude Code on claude:work did not connect gruntas's tools. The session continues on claude/opus-5-5")), TurnOver::Failed("Claude Code did not connect gruntas's tools".into()));
        // The daemon went, or answered nothing: not done either.
        assert_eq!(over(Harness::Claude, false, Err(EngineError::new("host_stopping", "the gruntas server is exiting. Send it again, and the next server runs it"))), TurnOver::DaemonWent);
        assert!(matches!(over(Harness::Claude, false, Ok(None)), TurnOver::Failed(_)));
    }

    /// OC02: a turn the daemon ended as it went says so, however its harness
    /// took it: interrupted, killed with the daemon, or cut off. One that
    /// completed first is done, and one the person stopped is a stop.
    #[test]
    fn oc02_a_turn_the_daemon_ended_says_so() {
        use crate::engine::EngineError;
        let went = |done| over(Harness::Claude, Some(By::Daemon), || None, done);
        for done in [
            ended(TurnStatus::Interrupted, None),
            ended(TurnStatus::Failed, Some(EngineError::new("backend_exited", "claude exited before the turn finished"))),
            Err(EngineError::new("host_gone", "the gruntas server closed the connection")),
        ] {
            assert_eq!(went(done), TurnOver::DaemonWent);
        }
        assert_eq!(went(ended(TurnStatus::Completed, None)), TurnOver::Done);
        let cut = over(Harness::Claude, None, || None, Err(EngineError::new("host_gone", "the gruntas server closed the connection")));
        assert_eq!(cut, TurnOver::DaemonWent, "gone before it said so");
        daemon_going("oc02-went");
        assert_eq!(take_asked("oc02-went"), Some(By::Daemon));
        interrupt_asked("oc02-went", None);
        daemon_going("oc02-went");
        assert_eq!(take_asked("oc02-went"), Some(By::Person), "their stop, though the daemon goes too");
    }

    /// OC04: a turn interrupted for being quiet hung, though the interrupt
    /// is asked as a person's is; one that completed first is done, and one
    /// the person stops too, before or after, is their stop. None is
    /// interrupted twice.
    #[test]
    fn oc04_a_turn_interrupted_for_being_quiet_hung() {
        assert!(hung("oc04-q"));
        assert!(!hung("oc04-q"), "asked already");
        interrupt_asked("oc04-q", None);
        assert_eq!(who("oc04-q"), Some(By::Quiet));
        let done = |status| over(Harness::Claude, Some(By::Quiet), || None, ended(status, None));
        assert_eq!((done(TurnStatus::Interrupted), done(TurnStatus::Completed)), (TurnOver::Hung, TurnOver::Done));
        interrupt_asked("oc04-q", None);
        assert_eq!(take_asked("oc04-q"), Some(By::Person));
        interrupt_asked("oc04-q", None);
        assert!(!hung("oc04-q"), "they are stopping it");
        assert_eq!(take_asked("oc04-q"), Some(By::Person));
    }

    /// OC04: a question open as the daemon goes is not taken back when the
    /// interrupt ends its approval; one answered at a terminal is.
    #[test]
    fn oc04_a_question_open_as_the_daemon_goes_is_kept() {
        let hold = Arc::new(fake::FakeHold::default());
        let engine = Arc::new(super::super::start::fakes::FakeEngine::new(1));
        let place = Arc::new(super::super::start::fakes::FakePlace::new(super::super::start::Placement::Here));
        let path = super::super::start::StartPath::new(Arc::new(fake::FakePolicy::allow(gruntas_client::direction::hooks::Profile::Safe)), hold.clone(), Arc::new(fake::FakeHeld::default()), engine, place);
        let resolved = LiveEvent::ApprovalResolved { session_id: "oc04-asks".into(), turn_id: "t".into(), request_id: "r".into(), decision: crate::protocol::ApprovalDecision::Deny };
        daemon_going("oc04-asks");
        approval(&resolved, &path.events("Ship it"));
        assert!(hold.answered.lock().unwrap().is_empty());
        take_asked("oc04-asks");
        approval(&resolved, &path.events("Ship it"));
        assert_eq!(hold.answered.lock().unwrap().len(), 1);
    }

    /// OC02: an account at its limit is that account's, with when it
    /// resets; every account's only when none here is left.
    #[test]
    fn oc02_one_limited_account_is_not_every_account() {
        use crate::engine::EngineError;
        let m = |second: bool| Machine { instances: Box::new(move || vec![instance("claude", "claude-code", Some(100.0), true), instance("claude:work", "claude-code", Some(10.0), second)]), ..machine_without_sandbox() };
        let resets = now_ms() + 3_600_000;
        for code in ["rate_limited", "usage_limit"] {
            let said = |m: &Machine, resets| match over(Harness::Claude, None, || spent(m, Harness::Claude), ended(TurnStatus::Failed, Some(EngineError::new(code, "Claude Code on claude is limited").with_resets(resets)))) {
                TurnOver::Failed(why) => why,
                o => panic!("{o:?}"),
            };
            assert_eq!(said(&m(false), Some(resets)), format!("The account reached its limit, which resets at {}", crate::host::clock(resets)));
            assert_eq!(said(&m(false), None), "The account reached its limit");
            assert!(said(&m(true), Some(resets)).starts_with("Every account is out of usage"));
        }
    }

    /// OC02: no reason shows a path of the machine's: not the configured
    /// binary, not a directory, not one in words nobody here chose.
    #[test]
    fn oc02_a_reason_never_shows_a_path() {
        use crate::engine::EngineError;
        let said = |harness, code: &str, said: &str| match over(harness, None, || None, ended(TurnStatus::Failed, Some(EngineError::new(code, said)))) {
            TurnOver::Failed(why) => why,
            o => panic!("{o:?}"),
        };
        let bin = "/Users/jane doe/bin/claude";
        assert_eq!(said(Harness::Claude, "backend_not_found", &format!("{bin} was not found. Install Claude Code")), "Claude Code was not found on its machine");
        assert_eq!(said(Harness::Codex, "backend_unresponsive", &format!("{bin} did not answer initialize within 30 seconds. Is it Codex?")), "Codex did not answer");
        assert_eq!(said(Harness::Pi, "pi_session_dir", "/Users/jane/.gruntas/pi could not be made: denied"), "pi's session could not be kept on its machine");
        for other in [format!("{bin} could not be started: denied"), "no room (~/.gruntas/sessions)".into(), "read \"/tmp/a/b\": denied".into()] {
            assert_eq!(said(Harness::Claude, "backend_failed", &other), "It hit an error on its machine", "{other}");
        }
        for kept in ["the model is overloaded", "either/or, 1/2 of https://example.com/a/b"] {
            assert_eq!(said(Harness::Claude, "backend_failed", kept), kept);
        }
    }

    /// OC02: an interrupt asked for is one turn's, and one session's; an
    /// agent's is not the person's; and one that was refused is forgotten,
    /// never one before it that was not.
    #[test]
    fn oc02_an_interrupt_asked_for_is_taken_once() {
        let agent = crate::steer::attach_origin(false, None);
        interrupt_asked("oc02-a", None);
        interrupt_asked("oc02-a", Some(&crate::steer::attach_origin(true, None)));
        assert_eq!(take_asked("oc02-b"), None);
        assert_eq!(take_asked("oc02-a"), Some(By::Person));
        assert_eq!(take_asked("oc02-a"), None);
        interrupt_asked("oc02-a", Some(&agent));
        assert_eq!(take_asked("oc02-a"), None);
        interrupt_asked("oc02-a", None);
        interrupt_refused("oc02-a", None);
        assert_eq!(take_asked("oc02-a"), None, "refused: it ended nothing");
        // Pressed twice, the turn over by the second; and an agent's refused.
        interrupt_asked("oc02-a", None);
        interrupt_asked("oc02-a", None);
        interrupt_refused("oc02-a", None);
        interrupt_refused("oc02-a", Some(&agent));
        assert_eq!(take_asked("oc02-a"), Some(By::Person));
    }

    fn machine_without_sandbox() -> Machine {
        Machine {
            name: "studio".into(),
            socket: PathBuf::from("/nonexistent/daemon.sock"),
            sessions: PathBuf::from("/nonexistent/sessions"),
            version: "test".into(),
            worktrees: PathBuf::from("/nonexistent/worktrees"),
            capacity: Box::new(Capacity::default),
            sandbox: Box::new(|| false),
            clone_of: Box::new(|p: &str| panic!("the clone of {p} reached past the sandbox check")),
            instances: Box::new(|| vec![instance("claude", "claude-code", Some(10.0), false)]),
            trust: Box::new(|_| panic!("trusted past the sandbox check")),
            untrust: Box::new(|_| {}),
            mode_for: Box::new(|_| Ok(PermissionMode::Default)),
            pi: Box::new(|| Err(crate::engine::EngineError::new("pi_missing", "no pi in this test"))),
            pin_for: Box::new(|_| Ok(Default::default())),
            quiet: QUIET,
        }
    }

    /// Review round 2 (security m9): the daemon engine's own wiring. A start
    /// or a turn held to a chat's limits on a machine with no sandbox is
    /// refused `no_sandbox` before a clone, a worktree or a turn; a start's
    /// first prompt is fenced exactly when its plan is confined, and names
    /// the session that asked for it as its parent only when that session
    /// is held here.
    #[test]
    fn d13_the_daemon_engine_fences_a_chat_start_or_refuses_it() {
        let held = Arc::new(fake::FakeHeld::with(vec![HeldSession { session: fake::OTHER.into(), machine: "studio".into(), ..fake::held_session() }]));
        let engine = DaemonEngine::new(machine_without_sandbox(), held);
        let plan = |profile: gruntas_client::direction::hooks::Profile, origin: Option<&str>| Plan { held_as: "h".into(), project: "shop".into(), title: "Fix it".into(), sentence: "fix it".into(), harness: Harness::Claude, profile, rollover: true, entrance: Entrance::Chat, origin: origin.map(|s| Origin::Session { session: s.into() }), started_by: gruntas_client::direction::hooks::StartedBy::Chat, remote: false };
        let chat = plan(gruntas_client::direction::hooks::Profile::Chat, None);
        let events = super::super::start::fakes::events_for_test();
        assert_eq!(engine.begin(&chat, events.clone()).unwrap_err().code, super::super::start::NO_SANDBOX);
        assert_eq!(engine.deliver(&fake::held_session(), "and this", true, events).unwrap_err().code, super::super::start::NO_SANDBOX);
        let model = ModelRef { instance: "claude".into(), model: "sonnet-5-5".into() };
        for (profile, fenced_want) in [(gruntas_client::direction::hooks::Profile::Chat, true), (gruntas_client::direction::hooks::Profile::Safe, false)] {
            let Command::Prompt { fenced, .. } = plan_prompt(&plan(profile, None), model.clone(), PermissionMode::Default, None) else { panic!() };
            assert_eq!(fenced, fenced_want, "{profile:?}");
        }
        let parent = engine.parent_of(&plan(gruntas_client::direction::hooks::Profile::Safe, Some(fake::OTHER)));
        assert_eq!(parent.map(|o| (o.kind, o.session_id)), Some((crate::protocol::OriginKind::Agent, Some(fake::OTHER.to_string()))), "held here: its parent");
        assert!(engine.parent_of(&plan(gruntas_client::direction::hooks::Profile::Safe, Some(fake::SESSION))).is_none(), "held nowhere here: no parent on its word");
        // Review round 3 (security m4): another machine's request names no
        // parent here, even one held here.
        assert!(engine.parent_of(&Plan { remote: true, ..plan(gruntas_client::direction::hooks::Profile::Safe, Some(fake::OTHER)) }).is_none(), "a remote word names no parent here");
        // Review round 3 (correctness m3): the person's own session here,
        // held by nobody but with a log here, is the parent of what it
        // starts from this machine.
        let home = std::env::temp_dir().join(format!("gruntas-parent-of-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        drop(crate::log::SessionLog::create_as(&sessions, fake::SESSION.to_string(), Path::new("/w"), "test", None, None, Some(Attendance::Attended), None, false).unwrap());
        let engine = DaemonEngine::new(Machine { sessions, ..machine_without_sandbox() }, Arc::new(fake::FakeHeld::with(Vec::new())));
        let own = plan(gruntas_client::direction::hooks::Profile::Safe, Some(fake::SESSION));
        assert_eq!(engine.parent_of(&own).and_then(|o| o.session_id), Some(fake::SESSION.to_string()), "a session with a log here");
        assert!(engine.parent_of(&Plan { remote: true, ..own }).is_none());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// U04 wired: the host finds a started session by its worktree, with
    /// its profile, harness and branch, and the settings pinned as its
    /// worktree was made; none pinned is `unpinned`, which no settings
    /// match. Any other directory is no started session's.
    ///
    /// Review round 1 (security 3; D4): the pin is kept on disk beside the
    /// held record, so a restart (a fresh read, nothing in memory) keeps
    /// it, its deny and ask rules too. A session with none kept holds no
    /// allow rule of its repository's and every deny and ask rule its
    /// files hold now.
    #[test]
    fn u04_u11_a_started_session_is_found_by_its_worktree_with_its_pin() {
        use crate::permissions::profile::{HeldRule, Pin};
        let root = std::env::temp_dir().join(format!("gruntas-started-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (wt, other, dir) = (root.join("wt"), root.join("elsewhere"), root.join("daemon"));
        for d in [&wt, &other, &dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let h = HeldSession { worktree: wt.display().to_string(), branch: "gruntas/fix".into(), harness: Harness::Pi, profile: gruntas_client::direction::hooks::Profile::Chat, ..fake::held_session() };
        let held = vec![h];
        let s = started_among(&held, &wt, Some(&dir)).unwrap();
        assert_eq!((s.session.as_str(), s.harness, s.profile, s.branch.as_str()), (fake::SESSION, Harness::Pi, gruntas_client::direction::hooks::Profile::Chat, "gruntas/fix"));
        assert_eq!(s.pin, unpinned(), "none kept");
        assert_eq!(started_among(&held, &wt, None).unwrap().pin, unpinned());
        let rule = HeldRule { deny: true, text: "Bash(rm *)".into(), source: ".claude/settings.json".into(), root: wt.clone() };
        let pinned = Pin(vec![(".claude/settings.json".into(), Some("abc".into()))], vec![rule]);
        pin_started(&dir, &wt, pinned.clone()).unwrap();
        pin_started(&dir, &wt, Pin::default()).unwrap();
        assert_eq!(started_among(&held, &wt.join("."), Some(&dir)).unwrap().pin, pinned, "the first pin stays, read back from disk as after a restart");
        assert!(started_among(&held, &other, Some(&dir)).is_none());
        // A pins file that does not read: unpinned, never a pin it made up.
        std::fs::write(dir.join(PINS), b"not json").unwrap();
        assert_eq!(started_among(&held, &wt, Some(&dir)).unwrap().pin, unpinned());
        assert!(pin_started(&dir, &other, Pin::default()).is_err(), "nor written over");
        // Unpinned, under the allow profile: the repository's allow rules
        // dropped, its deny rules as its files hold them now.
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(repo.join(".claude/settings.json"), r#"{"permissions":{"allow":["Bash(touch *)"],"deny":["Bash(rm *)"]}}"#).unwrap();
        let cfg = crate::permissions::Config { trusted: Some(Arc::new(|_: &Path| true)), ..Default::default() };
        let p = crate::permissions::Policy::load(&cfg, &repo).unwrap();
        assert!(p.loaded.rules.iter().any(|(k, r)| *k == crate::permissions::rules::Kind::Allow && r.text == "Bash(touch *)"), "trusted, unstarted: allowed");
        let p = p.started(gruntas_client::direction::hooks::Profile::SafeAllow, None, &unpinned());
        assert!(p.started.as_ref().unwrap().moved);
        assert!(!p.loaded.rules.iter().any(|(k, _)| *k == crate::permissions::rules::Kind::Allow), "no allow rule of the repository's");
        assert!(p.loaded.rules.iter().any(|(k, r)| *k == crate::permissions::rules::Kind::Deny && r.text == "Bash(rm *)"), "its deny rule holds");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review round 2 (security 3, correctness 3; D4, D13): a record the
    /// daemon's store could not read, and set aside as it started over, is
    /// never taken for no sessions: every turn in a worktree under the
    /// worktrees root is refused while the file is there, naming it. A turn
    /// elsewhere runs; with no root known, none does.
    #[test]
    fn u11_a_held_record_set_aside_unread_refuses_the_turns_in_the_worktrees() {
        let root = std::env::temp_dir().join(format!("gruntas-held-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (worktrees, other, dir) = (root.join("worktrees"), root.join("elsewhere"), root.join("daemon"));
        let wt = worktrees.join("shop/abc");
        for d in [&wt, &other, &dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let at = HeldAt { dir: dir.clone(), worktrees: Some(worktrees.clone()) };
        assert!(started_in(&wt, Some(&at)).unwrap().is_none(), "no record: none started");
        std::fs::write(dir.join(super::super::held_store::FILE), b"{\"not\": \"a list\"}").unwrap();
        let store = super::super::held_store::HeldStore::open(&dir);
        assert!(store.list().is_empty(), "the store started over");
        let aside = super::super::held_store::unread_aside(&dir).expect("kept aside");
        let e = started_in(&wt, Some(&at)).unwrap_err();
        assert!(e.contains(&aside.display().to_string()), "{e}");
        assert!(started_in(&other, Some(&at)).unwrap().is_none(), "outside the worktrees: runs");
        assert!(started_in(&other, Some(&HeldAt { worktrees: None, ..at.clone() })).is_err(), "no root known: refused anywhere");
        std::fs::remove_file(&aside).unwrap();
        assert!(started_in(&wt, Some(&at)).unwrap().is_none(), "the file gone: the turn runs");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review round 2 (security 5, correctness 4): a pin goes once no
    /// session is held in its worktree: its start discarded
    /// (`unpin_started`), its worktree gone, or its record let go past
    /// `held_store::MAX_HELD`. A pins file that does not read names itself.
    #[test]
    fn u11_the_pins_of_sessions_no_longer_held_are_let_go() {
        use crate::permissions::profile::Pin;
        let root = std::env::temp_dir().join(format!("gruntas-pins-pruned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b, c, dir) = (root.join("a"), root.join("b"), root.join("c"), root.join("daemon"));
        for d in [&a, &b, &c, &dir] {
            std::fs::create_dir_all(d).unwrap();
        }
        let pin = Pin(vec![(".claude/settings.json".into(), Some("abc".into()))], Vec::new());
        let kept = |at: &Path| pins_in(&dir).unwrap().contains_key(&real(at).display().to_string());
        pin_started(&dir, &a, pin.clone()).unwrap();
        pin_started(&dir, &b, pin.clone()).unwrap();
        unpin_started(&dir, &a);
        assert!(!kept(&a) && kept(&b), "a discarded start's pin goes, no other");
        std::fs::remove_dir_all(&b).unwrap();
        pin_started(&dir, &c, pin.clone()).unwrap();
        assert!(!kept(&b) && kept(&c), "a worktree gone: its pin goes");
        // Let go past the most kept: its pin goes with it.
        let store = super::super::held_store::HeldStore::open(&dir);
        store.put(HeldSession { session: "old".into(), worktree: c.display().to_string(), state: SessionState::Ended, ..fake::held_session() });
        for i in 0..super::super::held_store::MAX_HELD - 1 {
            store.put(HeldSession { session: format!("s{i}"), worktree: String::new(), state: SessionState::Ended, ..fake::held_session() });
        }
        assert!(kept(&c), "still held");
        store.put(HeldSession { session: "new".into(), worktree: String::new(), state: SessionState::Ended, ..fake::held_session() });
        assert!(store.get("old").is_none());
        assert!(!kept(&c), "let go with its record");
        // One that does not read names itself, and is never written over.
        std::fs::write(dir.join(PINS), b"not json").unwrap();
        let e = pin_started(&dir, &a, pin).unwrap_err();
        assert!(e.contains(&dir.join(PINS).display().to_string()) && e.contains("delete"), "{e}");
        unpin_started(&dir, &a);
        assert_eq!(std::fs::read(dir.join(PINS)).unwrap(), b"not json");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review round 1 (security 2, correctness 2; D13): a turn a chat holds
    /// runs under the chat profile, whatever the session's own: by its
    /// fenced prompt, or by its record's mark. Its own turn keeps its own.
    #[test]
    fn d13_a_chat_held_turn_runs_under_the_chat_profile() {
        use gruntas_client::direction::hooks::Profile;
        let root = std::env::temp_dir().join(format!("gruntas-chat-turn-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let h = HeldSession { worktree: root.display().to_string(), profile: Profile::SafeAllow, ..fake::held_session() };
        let s = started_among(std::slice::from_ref(&h), &root, None).unwrap();
        assert_eq!(s.clone().for_turn(false).profile, Profile::SafeAllow, "its own turn");
        assert_eq!(s.for_turn(true).profile, Profile::Chat, "a fenced turn");
        let marked = HeldSession { chat_turn: true, ..h };
        assert_eq!(started_among(&[marked], &root, None).unwrap().for_turn(false).profile, Profile::Chat, "a turn its record says a chat holds");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// U07 wired: pi is a harness a start runs on here, on a Claude Code
    /// account, when the pi it would start is found; else one line says so.
    #[test]
    fn u07_u11_pi_starts_where_pi_and_an_account_are() {
        let held: Arc<dyn HeldSessions> = Arc::new(fake::FakeHeld::with(Vec::new()));
        let with_pi = DaemonEngine::new(Machine { pi: Box::new(|| Ok(PathBuf::from("/usr/local/bin/pi"))), ..machine_without_sandbox() }, held.clone());
        assert!(with_pi.can_run(Harness::Pi).is_ok());
        assert_eq!(account_here(&[instance("claude", "claude-code", Some(10.0), false)], Harness::Pi, now_ms()).unwrap().instance, "claude");
        let no_pi = DaemonEngine::new(machine_without_sandbox(), held.clone());
        assert_eq!(no_pi.can_run(Harness::Pi).unwrap_err().code, "pi_missing");
        let no_account = DaemonEngine::new(Machine { pi: Box::new(|| Ok(PathBuf::from("/usr/local/bin/pi"))), instances: Box::new(Vec::new), ..machine_without_sandbox() }, held);
        assert_eq!(no_account.can_run(Harness::Pi).unwrap_err().failure(), Some(Failure::NotSignedIn));
    }

    /// A tool call and an agent's questions reach the hold, named so
    /// `approve` can answer them.
    #[test]
    fn d14_an_approval_reaches_the_hold_as_questions() {
        let r = crate::protocol::ApprovalRequest { session_id: fake::SESSION.into(), turn_id: "t".into(), request_id: "r1".into(), tool: "Bash".into(), input: serde_json::Value::Null, summary: "Bash rm -rf build".into(), reason: "not in the safe profile".into(), remember: Vec::new(), questions: Vec::new() };
        let q = questions_of(&r);
        assert_eq!((q.len(), q[0].id.as_str(), q[0].question.as_str()), (1, "r1", "Bash rm -rf build (not in the safe profile)"));
        let ask = gruntas_client::protocol::Question { id: "db".into(), header: "Database".into(), question: "Which one?".into(), options: Vec::new(), multi_select: false, secret: false };
        let q = questions_of(&crate::protocol::ApprovalRequest { questions: vec![ask], ..r });
        assert_eq!(q[0].id, "r1/db");
    }

    /// D14, the U09 seam: a started session's question answered at the
    /// terminal stops ringing. The turn's stream holds the question in the
    /// daemon's hold, then says the approval resolved (an attached client
    /// answered it): the hold drops it, withdraws its decision, and rings
    /// no reminder at 30 minutes.
    #[test]
    fn d14_a_question_answered_at_the_terminal_stops_ringing() {
        use super::super::questions::{self, Answerer, Hold};
        use super::super::start::fakes::{FakeEngine, FakePlace};
        use super::super::start::{Placement, StartPath};
        struct Nobody;
        impl Answerer for Nobody {
            fn answer(&self, _: &str, _: &str, _: crate::protocol::ApprovalDecision, _: Vec<gruntas_client::protocol::QuestionAnswer>) -> bool {
                panic!("nobody answered it here")
            }
        }
        let dir = std::env::temp_dir().join(format!("gruntas-d14-terminal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0: jiff::Timestamp = "2026-12-19T09:00:00Z".parse().unwrap();
        let held: Arc<fake::FakeHeld> = Arc::new(fake::FakeHeld::with(vec![fake::held_session()]));
        let hold = Arc::new(Hold::with_clock(dir.clone(), held.clone(), Box::new(move || t0)));
        let path = StartPath::new(Arc::new(fake::FakePolicy::allow(gruntas_client::direction::hooks::Profile::Safe)), hold.clone(), held, Arc::new(FakeEngine::new(1)), Arc::new(FakePlace::new(Placement::Here)));
        let events = path.events("Fix the login test");
        let r = crate::protocol::ApprovalRequest { session_id: fake::SESSION.into(), turn_id: "t".into(), request_id: "r1".into(), tool: "Bash".into(), input: serde_json::Value::Null, summary: "Bash rm -rf build".into(), reason: String::new(), remember: Vec::new(), questions: Vec::new() };
        approval(&LiveEvent::ApprovalRequested(r), &events);
        assert_eq!(questions::waiting(&dir, t0).len(), 1, "held, by its request");
        let store = crate::daemon::lists::Store::read(&dir, t0).unwrap();
        let id = store.decisions()[0].id.clone();
        assert_eq!(super::super::rings::rung_for(&dir, &id).len(), 1, "rung as it is held");
        // Another approval's answer leaves it waiting.
        approval(&LiveEvent::ApprovalResolved { session_id: fake::SESSION.into(), turn_id: "t".into(), request_id: "r0".into(), decision: crate::protocol::ApprovalDecision::Allow }, &events);
        assert_eq!(questions::waiting(&dir, t0).len(), 1);
        approval(&LiveEvent::ApprovalResolved { session_id: fake::SESSION.into(), turn_id: "t".into(), request_id: "r1".into(), decision: crate::protocol::ApprovalDecision::Allow }, &events);
        assert!(questions::waiting(&dir, t0).is_empty(), "answered at the terminal, it waits no more");
        assert_eq!(crate::daemon::lists::Store::read(&dir, t0).unwrap().decision(&id).unwrap().state, gruntas_client::lists::DecisionState::Withdrawn);
        hold.tick(&Nobody, t0 + questions::REMIND_AFTER).unwrap();
        assert_eq!(super::super::rings::rung_for(&dir, &id).len(), 1, "no reminder at 30 minutes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D2: a fresh worktree on its own branch from the project's default
    /// branch, whatever the clone has checked out.
    #[test]
    fn d2_a_fresh_worktree_on_its_own_branch_from_the_default_branch() {
        let root = std::env::temp_dir().join(format!("gruntas-start-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let origin = root.join("origin.git");
        git(&root, &["init", "--bare", "-q", origin.to_str().unwrap()]);
        let clone = root.join("clone");
        git(&root, &["clone", "-q", origin.to_str().unwrap(), clone.to_str().unwrap()]);
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&clone, &["push", "-q", "origin", "HEAD:main"]);
        git(&clone, &["fetch", "-q", "origin"]);
        let main = git(&clone, &["rev-parse", "origin/main"]);
        // The clone is on a branch of its own, ahead of main.
        git(&clone, &["checkout", "-q", "-b", "feature"]);
        git(&clone, &["commit", "-q", "--allow-empty", "-m", "wip"]);
        let (wt, _live) = crate::worktree::create_from_default(&clone, &root.join("worktrees"), fake::SESSION).unwrap();
        assert_eq!(git(&wt.path, &["rev-parse", "HEAD"]), main, "from the default branch, not the clone's checkout");
        assert_eq!(git(&wt.path, &["rev-parse", "--abbrev-ref", "HEAD"]), wt.branch());
        assert!(wt.branch().starts_with("gruntas/") && wt.path != clone);
        let (other, _l) = crate::worktree::create_from_default(&clone, &root.join("worktrees"), fake::OTHER).unwrap();
        assert_ne!(other.branch(), wt.branch(), "each its own branch");
        // `main` moved on at origin since the clone last fetched: the next
        // start branches from it as it is now (review round 1).
        let pusher = root.join("pusher");
        git(&root, &["clone", "-q", origin.to_str().unwrap(), pusher.to_str().unwrap()]);
        git(&pusher, &["commit", "-q", "--allow-empty", "-m", "newer"]);
        git(&pusher, &["push", "-q", "origin", "HEAD:main"]);
        let newer = git(&pusher, &["rev-parse", "HEAD"]);
        assert_eq!(git(&clone, &["rev-parse", "origin/main"]), main, "the clone has not fetched");
        let (fresh, _f) = crate::worktree::create_from_default(&clone, &root.join("worktrees"), &gruntas_store::new_id()).unwrap();
        assert_eq!(git(&fresh.path, &["rev-parse", "HEAD"]), newer, "from origin's main as it is now");
        let _ = std::fs::remove_dir_all(&root);
    }
}
