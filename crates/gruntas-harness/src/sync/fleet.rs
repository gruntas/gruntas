//! The registry's side of placement (`placement::Fleet`): this machine's
//! capacity, the other machines' announcements, the job's storage, the
//! `run` command and its answer, and the child's log and result, as a
//! supervisor on this device reaches them. The rules are `placement`'s;
//! this is what they are run on.

use super::announce::{self, Announcer};
use super::handoff::{self, Bundle};
use super::placement::{Fleet, JobAt, JobStore, LocalRun, NotRun, TaskSpec, Watched};
use gruntas_client::device_chain::Kind;
use gruntas_client::e2e::{self, DeviceId, SessionKey, SessionKeys, SigningKey};
use gruntas_client::host_command::{self, ExecTask, HostAnswer, HostCommand, JobRef, ModelChoice, RunTask};
use gruntas_client::presence::{self, AnnouncedInstance, Announcement};
use gruntas_client::protocol::ModelRef;
use gruntas_client::session_record::{self, Signer};
use gruntas_client::sync::store;
use gruntas_client::teammate::{self, Request, SessionGrant, TeammateRun};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How a model a call only half named is made whole: on this machine, from
/// its config.
pub type Resolver = Box<dyn Fn(&ModelChoice) -> Result<ModelRef, String> + Send + Sync>;

/// Runs a child in a local worktree (`Here::Worktree`).
pub type RunLocal = Box<dyn Fn(&TaskSpec, &ModelRef, &Watched<'_>) -> Result<LocalRun, NotRun> + Send + Sync>;

/// Whether a task that will run commands can run any here (OC07): in the
/// mode this machine's own settings give a child, or because the person let
/// tasks run them.
pub type RunsCommands = Box<dyn Fn() -> bool + Send + Sync>;

/// Stops a child through its session's interrupt, as a follower does
/// (needs the relay, which the caller knows).
pub type Stop = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// How long a short-lived job session's lease lasts: past a job's storage,
/// which is all it is held for.
const JOB_LEASE: u64 = 120;
/// A fresh command id: a random UUID, version 4, which is all the registry
/// takes for one (`gruntas sync new` makes its the same way).
pub(crate) fn command_id() -> String {
    let mut b = e2e::random::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = e2e::hex(&b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// This machine's trust list, in gruntas's home `home` (`crate::trust`).
pub fn trust_store(home: &Path) -> crate::trust::Store {
    crate::trust::Store::new(Some(home.join(crate::trust::FILE)), std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from))
}

/// How often a `run`'s answer is asked for, and how often a send is tried
/// again when the registry does not answer.
const ANSWER_EVERY: Duration = Duration::from_millis(500);
const SEND_RETRIES: u32 = 3;

pub struct Registry {
    announcer: Announcer,
    builds: crate::slots::Pool,
    /// The build slots, cores and memory cap a command placed here runs
    /// under (FL25).
    commands: crate::builds::Builds,
    agents: crate::slots::Pool,
    worktrees: Option<PathBuf>,
    resolve: Resolver,
    local: Option<RunLocal>,
    runs_commands: Option<RunsCommands>,
    stop: Option<Stop>,
    /// This device's signing key: a job's session record is signed with it,
    /// as every session's is, or the registry refuses to make it.
    signing: Option<SigningKey>,
    /// gruntas's home, whose people lists and keys reach teammates'
    /// machines; none when there is no home directory.
    home: Option<PathBuf>,
    /// The keys of each child session read, opened once.
    keys: Mutex<HashMap<String, SessionKeys>>,
    /// Each child's log as far as it was read, so the next look reads only
    /// the chunks after it.
    logs: Mutex<HashMap<String, Followed>>,
    /// This machine takes none of what is placed: it is what the task has no
    /// room on (OC08).
    away: bool,
}

/// A followed child's log as far as `watch` read it.
struct Followed {
    events: Vec<Value>,
    reader: e2e::ChunkReader,
    head: Option<store::Head>,
    /// When it was last looked at: a child no longer followed is dropped
    /// `FOLLOWED_FOR` on (`watch`).
    at: Instant,
}

/// How long a child's log is kept with no look at it.
const FOLLOWED_FOR: Duration = Duration::from_secs(10 * 60);

impl Registry {
    /// The default pools of this machine and the models a call names whole
    /// (or by a model id alone, as a subagent's `--model` is read): what a
    /// caller with no config of its own gets.
    pub fn new(announcer: Announcer) -> Registry {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let registry = crate::instances::Registry::resolve(&crate::instances::InstancesConfig::default(), &env);
        let builds = registry.builds.pool.clone().unwrap_or_else(|| crate::slots::Pool::new(crate::slots::runtime_dir(&env), crate::builds::POOL, 1));
        let commands = registry.builds.clone();
        let agents = registry.agents.clone().unwrap_or_else(|| crate::slots::Pool::new(crate::slots::runtime_dir(&env), crate::children::AGENT_SLOTS, 1));
        let resolve: Resolver = Box::new(move |c| match (&c.instance, &c.model) {
            (Some(i), Some(m)) => Ok(ModelRef { instance: i.clone(), model: m.clone() }),
            (None, Some(m)) => registry.parse_model(m),
            (Some(i), None) => {
                let kind = registry.get(i)?.kind;
                crate::instances::default_model_of(kind).map(|m| ModelRef { instance: i.clone(), model: m.to_string() }).ok_or_else(|| format!("name a model for {i}: <instance>/<model>"))
            }
            (None, None) => Err("no model was named, and none is chosen for a task from here".to_string()),
        });
        Registry { announcer, builds, commands, agents, worktrees: gruntas_api::home::worktrees_root(&env), resolve, local: None, runs_commands: None, stop: None, signing: None, home: gruntas_api::home::dir(&gruntas_api::home::process_env).ok(), keys: Mutex::default(), logs: Mutex::default(), away: false }
    }

    /// The pools this machine's capacity is read from, when the caller's
    /// config sizes them.
    pub fn with_pools(mut self, builds: crate::slots::Pool, agents: crate::slots::Pool) -> Registry {
        self.builds = builds;
        self.agents = agents;
        self
    }

    /// The build slots a command placed here runs under (FL25), when the
    /// caller's config sizes them.
    pub fn with_builds(mut self, builds: crate::builds::Builds) -> Registry {
        self.commands = builds;
        self
    }

    pub fn with_resolver(mut self, resolve: Resolver) -> Registry {
        self.resolve = resolve;
        self
    }

    pub fn with_local(mut self, run: RunLocal) -> Registry {
        self.local = Some(run);
        self
    }

    /// How it is told whether a task here can run commands (OC07); without
    /// it, none is refused for them.
    pub fn with_runs_commands(mut self, runs: RunsCommands) -> Registry {
        self.runs_commands = Some(runs);
        self
    }

    /// Every machine of the person's but this one: for a task that cannot go
    /// on here (OC08).
    pub fn away(mut self) -> Registry {
        self.away = true;
        self
    }

    /// gruntas's home other than the environment's.
    pub fn with_home(mut self, home: PathBuf) -> Registry {
        self.home = Some(home);
        self
    }

    pub fn with_stop(mut self, stop: Stop) -> Registry {
        self.stop = Some(stop);
        self
    }

    /// A session for a teammate's machine to host (R-CLU-14): the person's,
    /// its key wrapped under their user key and signed by this device as a
    /// bridge signs a session it makes.
    fn grant(&self, signing: &SigningKey) -> Result<SessionGrant, String> {
        let a = &self.announcer;
        let id = gruntas_store::new_id();
        let raw = crate::daemon::ws::uuid(&id);
        let keys = SessionKeys::from(SessionKey::generate());
        let wrapped = e2e::seal_session_keys(&keys, &raw, &a.keys, a.chain.generation()).map_err(|e| e.to_string())?;
        let signature = session_record::sign(&raw, &wrapped, session_record::SEAL_USER, a.keys.newest(), signing).map_err(|e| e.to_string())?;
        Ok(SessionGrant { session: id, key: e2e::hex(keys.current().as_bytes()), wrapped: e2e::hex(&wrapped), signature: e2e::hex(&signature) })
    }

    pub fn with_signing(mut self, signing: SigningKey) -> Registry {
        self.signing = Some(signing);
        self
    }

    pub fn with_worktrees(mut self, root: PathBuf) -> Registry {
        self.worktrees = Some(root);
        self
    }

    fn me(&self) -> String {
        self.announcer.device.to_string()
    }

    fn named(&self) -> (String, String) {
        let id = self.announcer.device;
        self.announcer.chain.devices().iter().find(|d| d.kind == Kind::Device && d.id() == id).map_or_else(|| ("this machine".to_string(), std::env::consts::OS.to_string()), |d| (d.name.clone(), d.os.clone()))
    }

    fn session_keys(&self, child: &str) -> Result<SessionKeys, String> {
        if let Some(k) = self.keys.lock().unwrap_or_else(|e| e.into_inner()).get(child) {
            return Ok(k.clone());
        }
        let s = self.announcer.api.show_sync_session(child).map_err(|e| e.to_string())?;
        let keys = store::open_session_key(&s, child, &self.announcer.keys, &self.announcer.chain, Signer::EverHeld)?;
        self.keys.lock().unwrap_or_else(|e| e.into_inner()).insert(child.to_string(), keys.clone());
        Ok(keys)
    }

    /// `command` sent to the machine, and its answer waited for up to
    /// `wait`: none when it did not answer.
    pub(crate) fn send(&self, to: &Announcement, command: &HostCommand, wait: Duration) -> Result<Option<HostAnswer>, String> {
        let a = &self.announcer;
        let target = DeviceId::parse(&to.device).ok_or_else(|| format!("{} announces no device id this gruntas reads", to.name))?;
        let id = command_id();
        let sealed = host_command::seal_command(command, &id, &a.device, &target, &a.keys, a.chain.generation())?;
        let mut tries = 0;
        loop {
            match a.api.send_host_command(&target.to_string(), &id, &sealed) {
                Ok(_) => break,
                Err(e) if e.status == 0 && tries < SEND_RETRIES => {
                    tries += 1;
                    std::thread::sleep(ANSWER_EVERY * tries);
                }
                Err(e) => return Err(format!("it could not be reached ({}): {}", e.code(), e.fix())),
            }
        }
        let deadline = Instant::now() + wait;
        loop {
            match a.api.host_command(&target.to_string(), &id) {
                Ok(s) if s.answered => {
                    let sealed = s.answer.ok_or_else(|| format!("{} answered with nothing this gruntas reads", to.name))?;
                    return host_command::open_answer(&sealed, &id, &target, &a.device, &a.keys, &a.chain).map(Some);
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(ANSWER_EVERY);
        }
    }
}

impl Fleet for Registry {
    fn started(&self, id: &str, at: &JobAt, job: &Bundle) {
        if let Some(home) = &self.home {
            crate::handles::placed(home, id, at, job);
        }
    }

    fn started_before(&self, id: &str) -> Option<(JobAt, Bundle)> {
        crate::handles::placed_at(self.home.as_deref()?, id)
    }

    fn let_go(&self, id: &str) {
        if let Some(home) = &self.home {
            crate::handles::unplaced(home, id);
        }
    }

    fn runs_here(&self, id: &str) -> bool {
        use crate::detached::{self, Kind};
        let kept = || detached::read(&detached::dir(self.home.as_deref()?, id)?);
        // A backlog task's runner is that once its agent began in it and was
        // killed: it goes on there, or finds another machine itself (OC08).
        kept().is_some_and(|r| r.kind == Kind::Local || r.kind == Kind::Backlog && r.back.is_some() && r.session.is_some())
    }

    fn device(&self) -> String {
        self.me()
    }

    fn resolve_model(&self, asked: &ModelChoice) -> Result<ModelRef, String> {
        (self.resolve)(asked)
    }

    fn here(&self, model: &ModelRef) -> super::placement::Candidate {
        let (name, os) = self.named();
        let attended = crate::keyboard::attended_now();
        // Less the person's reserve while they are at it (FL14).
        let daemon = crate::daemon::socket(&|k| std::env::var(k).unwrap_or_default()).ok();
        let capacity = Some(announce::capacity(&self.builds, &self.agents, daemon.as_deref().and_then(Path::parent))).map(|c| if attended { crate::keyboard::reserved(c) } else { c });
        // What a task can book here now (FL17), as the daemon announces it.
        let bookable_memory = self.home.as_deref().map(|h| crate::sizes::booked(h, &crate::daemon::registry::alive)).zip(capacity).map(|(booked, c)| c.free_memory.saturating_sub(booked));
        let instance = AnnouncedInstance { name: model.instance.clone(), kind: String::new(), ready: !self.away, state: if self.away { "no_room".into() } else { "ready".into() }, fix: self.away.then(|| "it has no room for the task".into()), models: vec![model.model.clone()], limit: None, login: None, windows: Vec::new() };
        let announcement = Announcement {
            device: self.me(),
            name,
            os,
            version: "dev".into(),
            online_since_ms: 0,
            instances: vec![instance],
            directories: Vec::new(),
            sessions: Vec::new(),
            capacity,
            repositories: Vec::new(),
            accepting: true,
            not_accepting_reason: None,
            steer: None,
            form: None, capabilities: Vec::new(),
            assistant_record: 0,
            teammates: None,
            auto_upgrade: None,
            // What this machine can run (FL12), found as the daemon finds
            // it, for a task's needs (FL13).
            features: crate::features::here(),
            attended,
            bookable_memory,
            commands: self.runs_commands.as_ref().map(|r| r()),
            ..Default::default()
        };
        super::placement::Candidate { announcement, online: true, here: true, placed_recently: 0, teammate: None, chain_name: None }
    }

    fn others(&self) -> Result<Vec<super::placement::Candidate>, String> {
        let a = &self.announcer;
        let me = self.me();
        let presences = match a.api.list_presences() {
            Ok(p) => p,
            Err(e) if e.status == 404 => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(presences
            .into_iter()
            .filter(|p| !p.device.eq_ignore_ascii_case(&me))
            .filter_map(|p| {
                let from = DeviceId::parse(&p.device)?;
                let announcement = presence::open(&p.sealed, &from, &a.keys, &a.chain).ok()?;
                Some(super::placement::Candidate { announcement, online: p.online, here: false, placed_recently: 0, teammate: None, chain_name: None })
            })
            .collect())
    }

    fn team(&self, cwd: &Path) -> (super::placement::Team, Vec<super::placement::Candidate>) {
        let a = &self.announcer;
        let Some(home) = self.home.as_deref() else { return Default::default() };
        super::team::team(&a.api, &a.chain, &a.keys, a.device, home, cwd, false)
    }

    fn project_cluster(&self, cwd: &Path) -> Option<super::placement::ProjectCluster> {
        let dir = crate::daemon::dir(&gruntas_api::home::process_env).ok()?;
        super::team::project_cluster(&dir, super::shared_lists::installed().as_deref(), cwd)
    }

    fn named(&self) -> Option<super::machine_names::Named> {
        let a = &self.announcer;
        let home = self.home.as_deref()?;
        let user = a.api.user_id().ok()?;
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let status = super::tailscale::status(&super::tailscale::socket(&env)).ok().filter(super::tailscale::Status::running);
        let store = super::records::Registry(&a.api);
        Some(super::machine_names::Named::read(&store, &user, &a.keys, &a.chain, &self.me(), home, status.as_ref()))
    }

    fn shown(&self) -> Option<super::machine_names::Named> {
        let home = self.home.as_deref()?;
        let user = self.announcer.api.user_id().ok()?;
        Some(super::machine_names::Named::kept(home, &user, &self.announcer.chain, &self.me(), None))
    }

    fn repository(&self, cwd: &Path) -> Option<(String, String)> {
        // A repository with no origin is still one: its history goes to the
        // target from here (FL22), named by its local project id.
        gruntas_client::project::remote_url(cwd).or_else(|| match gruntas_client::project::cached(cwd) {
            gruntas_client::project::Resolution::Local(l) => Some((format!("{}{}", gruntas_client::project::LOCAL_PREFIX, l.id), String::new())),
            _ => None,
        })
    }

    fn open_store(&self, given: Option<&JobStore>) -> Result<JobStore, String> {
        if let Some(s) = given {
            return Ok(s.clone());
        }
        let a = &self.announcer;
        let signing = self.signing.as_ref().ok_or("this machine has no signing key to register the job's session with")?;
        let made = register(a, signing, "task").map_err(|e| format!("the job could not be registered: {e}"))?;
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let lease = a.api.acquire_lease(&made.id, &self.me(), JOB_LEASE, gruntas_api::relay_env(&a.api.base_url, &env)).map_err(|e| format!("the job could not be stored ({}): {}", e.code(), e.fix()))?;
        Ok(JobStore { session: made.id, lease_token: lease.token })
    }

    fn close_store(&self, store: &JobStore) {
        let _ = self.announcer.api.release_lease(&store.session, &store.lease_token);
    }

    fn pack_job(&self, cwd: &Path, session: &str, prompt: &str, direct: bool, state: Option<&crate::worktree::frozen::Frozen>) -> Result<Bundle, String> {
        let mut b = handoff::pack_own_job(cwd, session, prompt, direct, state)?;
        // What this machine trusts there travels with the task (FL21).
        b.trust = self.home.as_ref().and_then(|h| trust_store(h).print_of(&crate::trust::root(cwd)));
        Ok(b)
    }

    fn serve_history(&self, cwd: &Path) -> Option<super::history::Serving> {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let ips = super::history::addresses(&env);
        if ips.is_empty() {
            return None;
        }
        super::history::serve(&super::history::top(cwd)?, &ips)
    }

    fn put_job(&self, store: &JobStore, job: &Bundle) -> Result<JobRef, String> {
        let key: [u8; 32] = e2e::random();
        let sealed = e2e::seal_transport(&key, &crate::daemon::ws::uuid(&store.session), &job.encode());
        let t = self.announcer.api.put_transport(&store.session, &sealed, &store.lease_token).map_err(|e| format!("the job could not be stored ({}): {}", e.code(), e.fix()))?;
        Ok(JobRef { session: store.session.clone(), transport: t.slug, key: handoff::key_hex(&key) })
    }

    fn spend_job(&self, job: &JobRef) {
        let _ = self.announcer.api.spend_transport(&job.transport);
    }

    fn send_run(&self, to: &Announcement, task: &RunTask, wait: Duration) -> Result<Option<HostAnswer>, String> {
        self.send(to, &HostCommand::Run(task.clone()), wait)
    }

    fn send_exec(&self, to: &Announcement, task: &ExecTask, wait: Duration) -> Result<Option<HostAnswer>, String> {
        self.send(to, &HostCommand::Exec(task.clone()), wait)
    }

    /// A teammate's machine hosts the task it admits, as the teammate's
    /// session (CL04b): unpinned placement sends to one too.
    fn sends_to_teammates(&self) -> bool {
        // Never what a task had come to, which it carries as it moves on
        // (OC08): that stays on the person's own.
        !self.away
    }

    fn send_teammate_run(&self, to: &super::placement::Candidate, task: &RunTask, wait: Duration) -> Result<Option<HostAnswer>, String> {
        let a = &self.announcer;
        let name = &to.announcement.name;
        let tm = to.teammate.as_ref().ok_or_else(|| format!("{name} is not a teammate's machine"))?;
        let home = self.home.as_deref().ok_or("gruntas found no home directory: set HOME")?;
        let store = gruntas_client::keystore::Keystore::new(home);
        let (device_key, signing) = match (store.device_key(), store.signing_key()) {
            (Ok(d), Ok(s)) => (d, s),
            (Err(e), _) | (_, Err(e)) => return Err(format!("this machine's keys could not be read: {e}")),
        };
        // The machine's key from its owner's device list, held to the root
        // the pinned people list has for them (`team::read` did the same).
        // Never a cut below the list's floor for them, nor older than one
        // this device verified: either could bring back a removed device.
        let owner = super::people::member_chain(&a.api, &tm.workspace, &tm.user).filter(|c| c.root() == tm.root && c.head().seq >= tm.device_seq && super::teammates::seen_head(home, c).is_ok()).ok_or_else(|| format!("{}'s device list could not be read as the people list has it", tm.owner))?;
        let target = owner.devices().iter().find(|d| d.kind == Kind::Device && d.id().to_string().eq_ignore_ascii_case(&to.announcement.device)).cloned().ok_or_else(|| format!("{name} is not on {}'s device list", tm.owner))?;
        // The harness of an instance it shares serving the model: the
        // machine picks the instance, never the teammate (R-CLU-12).
        let shared = to.announcement.teammates.as_ref().map_or(&[][..], |t| &t.shareable[..]);
        let harness = to.announcement.instances.iter().find(|i| i.ready && shared.contains(&i.name) && i.models.contains(&task.model.model)).map(|i| i.kind.clone()).ok_or_else(|| format!("{name} shares no account serving {}", task.model.model))?;
        let run = TeammateRun { workspace: tm.workspace.clone(), origin: task.origin.clone(), harness, model: task.model.model.clone(), job: task.job.clone(), budget: task.budget, not_after_ms: task.not_after_ms, grant: self.grant(&signing)? };
        let id = command_id();
        let sealed = teammate::seal_request(&Request::Run(Box::new(run)), &tm.workspace, &id, &a.device, &signing, &target.device)?;
        let device = target.id().to_string();
        let mut tries = 0;
        loop {
            match a.api.send_teammate_command(&tm.workspace, &device, &id, &sealed) {
                Ok(_) => break,
                Err(e) if e.status == 0 && tries < SEND_RETRIES => {
                    tries += 1;
                    std::thread::sleep(ANSWER_EVERY * tries);
                }
                Err(e) => return Err(format!("it could not be reached ({}): {}", e.code(), e.fix())),
            }
        }
        let deadline = Instant::now() + wait;
        loop {
            if let Ok(s) = a.api.host_command(&device, &id)
                && s.answered
            {
                let sealed = s.answer.ok_or_else(|| format!("{name} answered with nothing this gruntas reads"))?;
                return teammate::open_answer(&sealed, &tm.workspace, &id, &target.id(), &device_key, &owner).map(Some);
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(ANSWER_EVERY);
        }
    }

    fn watch(&self, child: &str) -> Result<Vec<Value>, String> {
        // Taken out while read, so no other child's look waits on this one.
        let held = {
            let mut logs = self.logs.lock().unwrap_or_else(|e| e.into_inner());
            logs.retain(|_, log| log.at.elapsed() < FOLLOWED_FOR);
            logs.remove(child)
        };
        let log = match held {
            Some(mut log) => {
                let events = &mut log.events;
                let read = store::read_from(&self.announcer.api, child, &mut log.reader, log.head, &mut |c, _| {
                    match c {
                        store::Chunk::Events { events: e } => events.extend(e),
                        store::Chunk::Checkpoint(cp) => *events = cp.events,
                    }
                    Ok(())
                });
                match read {
                    Ok(head) => {
                        log.head = head.or(log.head);
                        Some(log)
                    }
                    // Read from the start again, as a first look does.
                    Err(_) => None,
                }
            }
            None => None,
        };
        let log = match log {
            Some(log) => log,
            None => {
                let keys = self.session_keys(child)?;
                let (events, reader, head) = store::read_all(&self.announcer.api, &keys, child, None)?;
                Followed { events, reader, head, at: Instant::now() }
            }
        };
        let mut log = log;
        log.at = Instant::now();
        let events = log.events.clone();
        self.logs.lock().unwrap_or_else(|e| e.into_inner()).insert(child.to_string(), log);
        Ok(events)
    }

    fn seen(&self, device: &str) -> Option<i64> {
        let presences = self.announcer.api.list_presences().ok()?;
        let p = presences.into_iter().find(|p| p.device.eq_ignore_ascii_case(device))?;
        crate::http::rfc3339_ms(&p.updated_at)
    }

    fn task_memory(&self, origin: &str) -> Option<u64> {
        crate::sizes::size(self.home.as_deref()?, &crate::sizes::task_kind(origin))
    }

    fn reached(&self) -> bool {
        // A refusal (a removed device, a plan) is an answer: only no answer,
        // or a registry that is down, is being cut off.
        !matches!(self.announcer.api.list_presences(), Err(e) if e.status == 0 || e.status >= 500)
    }

    fn asleep(&self, device: &str) -> bool {
        let a = &self.announcer;
        let Ok(presences) = a.api.list_presences() else { return false };
        let Some(p) = presences.into_iter().find(|p| p.device.eq_ignore_ascii_case(device)) else { return false };
        DeviceId::parse(&p.device).and_then(|from| presence::open(&p.sealed, &from, &a.keys, &a.chain).ok()).is_some_and(|a| a.asleep)
    }

    fn child_gone(&self, device: &str, child: &str) -> bool {
        let a = &self.announcer;
        let Some(to) = DeviceId::parse(device) else { return false };
        let ping = HostCommand::Ping { session: Some(child.to_string()) };
        let said = super::god::ask_with(&a.api, &a.keys, &a.chain, &a.device, &to, "it", &ping, super::placement::ASK_WAIT);
        matches!(said, Ok(HostAnswer::Pong { session: Some(s), .. }) if s.health == gruntas_client::status::Health::NotServing)
    }

    fn wake(&self, target: &Announcement, all: &[super::placement::Candidate]) -> Result<String, String> {
        let a = &self.announcer;
        // The person's own machines online now, other than this one, whose
        // subnets this machine's own come first of (FL23).
        let peers: Vec<&Announcement> = all.iter().filter(|c| !c.here && c.online && c.teammate.is_none() && c.announcement.device != target.device).map(|c| &c.announcement).collect();
        let here = crate::wake::subnets(&crate::wake::System);
        let route = super::wake::route(target, &here, &peers).map_err(|e| e.says(&target.name))?;
        let reach = super::wake::Reach { api: &a.api, keys: &a.keys, chain: &a.chain, device: &a.device };
        super::wake::send(&reach, &crate::wake::System, &route).map_err(|(_, message)| message)
    }

    fn child_lease(&self, device: &str, child: &str) -> Option<i64> {
        let lease = self.announcer.api.show_sync_session(child).ok()?.lease?;
        lease.device.eq_ignore_ascii_case(device).then(|| crate::http::rfc3339_ms(&lease.expires_at))?
    }

    fn read_result(&self, child: &str, transport: &str, key: &str) -> Result<Bundle, String> {
        let key = handoff::key_from_hex(key).ok_or("the result's key is not one gruntas reads")?;
        let sealed = self.announcer.api.read_transport(transport).map_err(|e| format!("{} ({})", e.fix(), e.code()))?;
        let plain = e2e::open_transport(&sealed, &crate::daemon::ws::uuid(child), &key).map_err(|e| e.to_string())?;
        Bundle::decode(&plain, child)
    }

    fn land(&self, job: &Bundle, result: &Bundle, to: &Path) -> Result<(crate::worktree::Worktree, crate::worktree::apply::Applied), String> {
        let root = self.worktrees.as_deref().ok_or("gruntas found no home directory to make worktrees under: set HOME or XDG_DATA_HOME")?;
        handoff::apply_result(job, result, to, root)
    }

    fn stop(&self, child: &str) -> Result<(), String> {
        match &self.stop {
            Some(stop) => stop(child),
            None => Err("this machine has no way to stop a child".into()),
        }
    }

    fn run_local(&self, spec: &TaskSpec, model: &ModelRef, w: &Watched<'_>) -> Result<LocalRun, NotRun> {
        match &self.local {
            Some(run) => run(spec, model, w),
            None => Err("this machine has no way to run a child of its own here".to_string().into()),
        }
    }

    fn run_exec_local(&self, spec: &TaskSpec) -> Result<super::exec::Local, String> {
        let root = self.worktrees.as_deref().ok_or("gruntas found no home directory to make worktrees under: set HOME or XDG_DATA_HOME")?;
        let artifacts = spec.exec.as_ref().map(|e| e.artifacts.clone()).unwrap_or_default();
        super::exec::local(&spec.cwd, &spec.prompt, &artifacts, root, Some(&self.commands), self.home.as_deref(), spec.state.as_ref())
    }
}

/// A synced session this device registered, its key wrapped under the
/// person's user key: a job's (`open_store`) or a command's (FL25).
pub(crate) struct Registered {
    pub id: String,
    pub keys: SessionKeys,
    /// The wrapped key, in hex, as `put_sync_session` takes it.
    pub wrapped: String,
    pub index: store::Index,
}

/// A new synced session titled `title`, registered with its record signed
/// by this device as a bridge signs a session it makes: the registry makes
/// none without its record, and a reader opens none without it.
pub(crate) fn register(a: &Announcer, signing: &SigningKey, title: &str) -> Result<Registered, String> {
    let id = gruntas_store::new_id();
    let raw = crate::daemon::ws::uuid(&id);
    let keys = SessionKeys::from(SessionKey::generate());
    let sealed_key = e2e::seal_session_keys(&keys, &raw, &a.keys, a.chain.generation()).map_err(|e| e.to_string())?;
    let signature = session_record::sign(&raw, &sealed_key, session_record::SEAL_USER, a.keys.newest(), signing).map_err(|e| e.to_string())?;
    let index = store::Index { title: title.into(), ..store::Index::default() };
    let sealed_index = e2e::hex(&e2e::seal_session_index(keys.current(), &raw, &serde_json::to_vec(&index).map_err(|e| e.to_string())?));
    let wrapped = e2e::hex(&sealed_key);
    a.api.put_sync_session(&id, &wrapped, Some((&e2e::hex(&signature), &a.device.to_string())), Some(&sealed_index), None).map_err(|e| format!("{}: {}", e.code(), e.fix()))?;
    Ok(Registered { id, keys, wrapped, index })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// A registry that answers every request with `status`: its URL.
    fn answers(status: u16) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let _ = c.read(&mut [0; 4096]);
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{{\"error\":\"no\"}}\n");
            }
        });
        url
    }

    /// OC09: a registry that refuses this machine is reached: only one that
    /// does not answer, or is down, holds back what is taken for lost.
    #[test]
    fn oc09_a_refusal_is_not_being_cut_off() {
        let p = gruntas_client::assistant::fake::Person::new("u_1", &["desk"]);
        let reached = |url: &str| {
            let api = std::sync::Arc::new(gruntas_api::Client::new(url, "t"));
            Registry::new(Announcer { api, keys: gruntas_client::user_key::UserKeys::new(p.keys.newest().clone(), []).unwrap(), chain: p.chain.clone(), device: p.device("desk").id() }).reached()
        };
        assert!(reached(&answers(401)) && reached(&answers(402)), "refused");
        assert!(!reached(&answers(503)), "down");
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(!reached(&format!("http://{gone}/v1")), "no answer");
    }
}
