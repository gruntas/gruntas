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
//!   (U07), not here.
//! - **The mode**: the machine's own default for the clone, made `default`
//!   when it asks nobody, as a start from another device is; kept from the
//!   first turn for every later one, so continuing keeps it and nothing the
//!   session writes in its worktree changes it. A session held from before
//!   a restart continues in `default`. The profile (D4) is the held
//!   record's, which the permission check reads (U04); no turn changes it.
//! - **The sandbox** (D13): a chat-held start or turn is fenced
//!   (`Command::Prompt::fenced`), as a `gruntas run --unattended` session
//!   is: the Claude Code and Codex engines run it in their OS sandbox, the
//!   gruntas home hidden. A machine whose sandbox cannot run (`sandbox`,
//!   `sandbox::enforcer`) runs none: the start path refuses `no_sandbox`.
//! - **Room**: the agent slots this machine announces, whoever's sessions
//!   take them, read as the Placer reads them (`placement::room_in`).
//! - **Questions**: each turn is followed by an approval-answering client
//!   for as long as it runs, which hands every approval and question to the
//!   question hold (`Events::asked`), rather than lingering 60 s and
//!   leaving later ones to be refused.

use super::start::{Begun, Engine, Events, Plan};
use crate::daemon::client::{Client, ConnectError};
use crate::protocol::{Attendance, Command, LiveEvent, LogBody, ModelRef, PermissionMode, Rollover, StreamLine};
use gruntas_client::direction::failure::{self, Fix, Refusal};
use gruntas_client::direction::hooks::{HeldSession, HeldSessions};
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
        Harness::Pi | Harness::Unknown => return Err(failure::not_signed_in(harness)),
    };
    match super::placement::own_account(instances, kind, now_ms) {
        super::placement::Account::Ready(i) => Ok(ModelRef { instance: i.name.clone(), model: i.models[0].clone() }),
        super::placement::Account::Limited(until) => Err(failure::out_of_usage(until.map(crate::host::clock).as_deref())),
        super::placement::Account::Missing(_) => Err(failure::not_signed_in(harness)),
    }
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
    let Some(harness) = harness_of_model(&asked.model) else { return Err(failure::not_signed_in(Harness::Unknown)) };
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

/// The prompt that continues the idle `held` session with `text` (D9): its
/// own rollover and mode, its account the session's own; that turn inside
/// the OS sandbox when `fenced` (a chat-held turn, D13).
pub fn next_prompt(held: &HeldSession, text: &str, mode: PermissionMode, fenced: bool, origin: Option<Box<crate::protocol::Origin>>) -> Command {
    Command::Prompt { session_id: Some(held.session.clone()), text: text.to_string(), images: Vec::new(), model: None, permission_mode: mode, toolset: None, effort: None, rollover: rollover_of(held.rollover), budget: None, attendance: None, fenced, origin }
}

/// The origin the `steer` setting judges `request` by (R-SEC-4): a person
/// only for a request of this machine's own (`!request.remote`) from its
/// terminal or a chat it serves; an agent's session for one from inside a
/// session. A request from another machine is never the person's own
/// here, whatever entrance or origin it claims — one field would make it
/// so: it is an agent, of the session it names when it names one, else of
/// none, which only `steer any` lets through. Steering this machine's
/// sessions from another one's chat is the person's to allow with that
/// setting.
pub fn steering_origin(request: &Request, machine: &str) -> crate::protocol::Origin {
    use crate::protocol::{Origin as O, OriginKind};
    let person = |via: Option<String>| O { role: None, kind: OriginKind::Person, session_id: None, device: Some(machine.to_string()), attendance: None, via };
    let agent = |session: Option<String>| O { role: None, kind: OriginKind::Agent, session_id: session, device: None, attendance: None, via: None };
    match (&request.origin, request.entrance.or_narrowest()) {
        (Some(Origin::Session { session }), _) => agent(Some(session.clone())),
        _ if request.remote => agent(None),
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
}

/// The daemon engine: this machine's `Engine`.
pub struct DaemonEngine {
    m: Machine,
    /// The sessions held here, to count what runs.
    held: Arc<dyn HeldSessions>,
    /// Each session's worktree, held live, and the mode it began in.
    live: Mutex<HashMap<String, (crate::worktree::manage::Held, PermissionMode)>>,
}

impl DaemonEngine {
    pub fn new(m: Machine, held: Arc<dyn HeldSessions>) -> DaemonEngine {
        DaemonEngine { m, held, live: Mutex::new(HashMap::new()) }
    }

    fn mode(&self, dir: &Path) -> Result<PermissionMode, Refusal> {
        (self.m.mode_for)(dir).map(started_mode).map_err(|(code, line)| host_refusal(&code, &line))
    }
}

fn host_refusal(code: &str, line: &str) -> Refusal {
    Refusal { code: code.to_string(), line: line.to_string(), fix: Fix { label: "See what runs there".into(), command: "gruntas status".into() } }
}

fn engine_refusal(e: crate::engine::EngineError) -> Refusal {
    host_refusal(&e.code, &e.message)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Runs `cmd` on a client of the daemon connected in `cwd` that answers
/// approvals, on a thread of its own, for the whole turn: its session id is
/// sent back once the turn has started (or why it did not), each approval
/// handed to `events` as a question, and the turn's end told to `events`.
fn run_turn(socket: PathBuf, cwd: PathBuf, version: String, switch: Option<ModelRef>, cmd: Command, events: Events) -> Result<String, Refusal> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, Refusal>>();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            let _ = tx.send(Err(host_refusal("host_failed", "This machine has no async runtime for the session")));
            return;
        };
        rt.block_on(async move {
            let d = match Client::connect_as(&socket, &cwd, &version, true, true).await {
                Ok(d) => d,
                Err(ConnectError::Failed(e)) => return drop(tx.send(Err(engine_refusal(e)))),
                Err(ConnectError::Absent) => return drop(tx.send(Err(host_refusal("host_unavailable", "gruntas is not running in the background here")))),
            };
            if let Some(model) = switch
                && let Err(e) = d.execute(Command::SwitchModel { session_id: None, model, origin: None }, tokio::sync::mpsc::channel(1).0).await
            {
                return drop(tx.send(Err(engine_refusal(e))));
            }
            let (out, mut lines) = tokio::sync::mpsc::channel(256);
            let run = d.execute(cmd, out);
            tokio::pin!(run);
            let (mut session, mut closed) = (None::<String>, false);
            loop {
                tokio::select! {
                    biased;
                    line = lines.recv(), if !closed => match line {
                        Some(StreamLine::Log(ev)) if session.is_none() && matches!(ev.body, LogBody::TurnStarted { .. }) => {
                            session = Some(ev.session_id.clone());
                            let _ = tx.send(Ok(ev.session_id));
                        }
                        Some(StreamLine::Live(LiveEvent::ApprovalRequested(r))) => {
                            for q in questions_of(&r) {
                                events.asked(&r.session_id, q);
                            }
                        }
                        Some(_) => {}
                        None => closed = true,
                    },
                    done = &mut run => {
                        match (&session, done) {
                            (Some(s), _) => events.turn_ended(s),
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

impl Engine for DaemonEngine {
    fn machine(&self) -> String {
        self.m.name.clone()
    }

    fn has_room(&self) -> bool {
        super::placement::room_in(&(self.m.capacity)(), 0)
    }

    fn others_running(&self) -> u32 {
        let held = self.held.list().iter().filter(|h| matches!(h.state, SessionState::Running | SessionState::Waiting)).count();
        (self.m.capacity)().agent_slots.in_use.saturating_sub(u32::try_from(held).unwrap_or(u32::MAX))
    }

    fn harness(&self, asked: Option<Harness>) -> Harness {
        harness_for(asked, configured_harness(&self.m.sessions))
    }

    fn can_run(&self, harness: Harness) -> Result<(), Refusal> {
        if harness == Harness::Pi {
            // pi's engine is its own (U07).
            return Err(super::start::cannot_do());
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
            }
            let _ = crate::worktree::discard(&wt);
        };
        if let Err(e) = (self.m.trust)(&wt.path) {
            discard(live, false);
            return Err(host_refusal("trust_failed", &format!("The worktree for {} could not be trusted: {e}", plan.project)));
        }
        // Held, profile and all, before its first turn runs; stopped
        // meanwhile, nothing runs.
        if !events.ready(&plan.held_as, &wt.path.display().to_string(), &wt.branch()) {
            discard(live, true);
            return Err(super::start::no_session());
        }
        let started = run_turn(self.m.socket.clone(), wt.path.clone(), self.m.version.clone(), Some(model.clone()), first_prompt(&plan.sentence, model, mode, plan.confined(), None), events);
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
        run_turn(self.m.socket.clone(), PathBuf::from(&held.worktree), self.m.version.clone(), None, next_prompt(held, text, mode, confined, None), events).map(drop)
    }

    fn stop(&self, held: &HeldSession) {
        let (socket, version, session) = (self.m.socket.clone(), self.m.version.clone(), held.session.clone());
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            rt.block_on(async {
                if let Ok(d) = Client::connect_as(&socket, Path::new("/"), &version, false, true).await {
                    let _ = d.execute(Command::Interrupt { session_id: session, origin: None }, tokio::sync::mpsc::channel(1).0).await;
                }
            });
        }
        // Its worktree and branch are kept (D11); only the live hold goes.
        self.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&held.session);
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

    /// A remote request claiming the terminal with no origin is not judged
    /// as the person's own (U01's review note).
    #[test]
    fn r_sec_4_a_remote_terminal_claim_is_not_the_persons_own() {
        use crate::protocol::OriginKind;
        let local = Request::new("stop", Entrance::Terminal);
        assert_eq!(steering_origin(&local, "studio").kind, OriginKind::Person);
        let remote = Request { remote: true, ..local.clone() };
        let o = steering_origin(&remote, "studio");
        assert_eq!((o.kind, o.session_id), (OriginKind::Agent, None));
        let inside = Request { origin: Some(Origin::Session { session: fake::OTHER.into() }), ..local };
        assert_eq!(steering_origin(&inside, "studio").session_id.as_deref(), Some(fake::OTHER));
        let mcp = Request::new("stop", Entrance::Mcp);
        assert_eq!(steering_origin(&mcp, "studio").kind, OriginKind::Agent);
    }

    /// U01's obligation, whole: a request from another machine is never
    /// judged as the person's own, whatever entrance or origin it claims —
    /// a chat, the assistant, a chat origin. So under `steer children` a
    /// remote chat's message, stop and stop-all of a session the person
    /// started are each refused, where this machine's own chat passes.
    #[test]
    fn r_sec_4_a_remote_chat_claim_is_not_the_persons_own() {
        use crate::protocol::OriginKind;
        let chat_origin = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
        let claims = [
            Request { origin: chat_origin.clone(), ..Request::new("stop", Entrance::Chat) },
            Request::new("stop", Entrance::Chat),
            Request::new("stop", Entrance::Assistant),
            Request { origin: chat_origin, ..Request::new("stop", Entrance::Terminal) },
        ];
        for local in claims {
            assert_eq!(steering_origin(&local, "studio").kind, OriginKind::Person, "{local:?}");
            let remote = Request { remote: true, ..local };
            let o = steering_origin(&remote, "studio");
            assert_eq!((o.kind, o.session_id, o.device), (OriginKind::Agent, None, None), "{remote:?}");
        }
        // Held to the steer setting: `children` lets no such agent act on a
        // session it did not start, as each of message, stop and stop-all
        // asks (`Engine::may_steer`).
        let home = std::env::temp_dir().join(format!("gruntas-steer-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"steer":"children"}"#).unwrap();
        let steer = crate::steer::read(&sessions);
        let remote = Request { remote: true, ..Request::new("stop", Entrance::Chat) };
        assert!(crate::steer::allow(steer, Some(&steering_origin(&remote, "studio")), fake::SESSION, &sessions).is_err(), "a remote chat steers under children");
        let local = Request::new("stop", Entrance::Chat);
        assert!(crate::steer::allow(steer, Some(&steering_origin(&local, "studio")), fake::SESSION, &sessions).is_ok(), "this machine's own chat");
        let _ = std::fs::remove_dir_all(&home);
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
