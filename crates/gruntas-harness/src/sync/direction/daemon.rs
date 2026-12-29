//! The action as this daemon builds it, over this machine and the person's
//! other machines (`install_daemon`), once its announcer has published
//! this machine's record (`announced`): the record names it, its clones,
//! its accounts and its room, as the Placer reads every machine.

use super::{build, end_hook, held_announced, install, install_held, open_here, worktree_changed, Everywhere, Parts};
use crate::sync::auto::Config;
use crate::sync::outcomes::{Ask, Forward, Holder, Reporter, Tell};
use crate::sync::questions::{Answerer, Hold};
use crate::ship_checks::ShipChecks;
use crate::sync::ship::flow::Shipper;
use crate::sync::placement::{Candidate, Fleet};
use crate::sync::start::StartPath;
use crate::sync::start_engine::{DaemonEngine, Machine, QUIET};
use crate::sync::start_place::DaemonPlace;
use gruntas_client::direction::failure;
use gruntas_client::direction::hooks::{HeldSession, HeldSessions};
use gruntas_client::direction::routing::Project;
use gruntas_client::presence::Announcement;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};

static LAST: Mutex<Option<Announcement>> = Mutex::new(None);

/// This machine's record as its announcer last published it.
pub fn announced(record: &Announcement) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(record.clone());
}

fn last() -> Announcement {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// A project's name as routing and the Placer say it: its origin's last
/// part.
fn name_of(origin: &str) -> &str {
    origin.trim_end_matches('/').rsplit('/').next().unwrap_or(origin).trim_end_matches(".git")
}

/// The trusted clone of `project` this machine announces.
fn clone_here(project: &str) -> Option<PathBuf> {
    last().repositories.into_iter().find(|r| r.origin == project || name_of(&r.origin).eq_ignore_ascii_case(project)).map(|r| PathBuf::from(r.directory))
}

/// The person's projects, as this machine announces its clones.
fn projects() -> Vec<Project> {
    let mut all: Vec<Project> = Vec::new();
    for r in last().repositories {
        let name = name_of(&r.origin).to_string();
        match all.iter_mut().find(|p| p.name == name) {
            Some(p) => p.clones.push(r.directory),
            None => all.push(Project { name, clones: vec![r.directory] }),
        }
    }
    all
}

/// The person's other machines, as the registry lists their sealed
/// announcements: none when this machine does not announce itself, or the
/// registry cannot be read.
/// Read again at most every `OTHERS_FOR`: routing, naming, the chat's
/// pin and placement each read them, often seconds apart.
fn others(c: &Config) -> Vec<Candidate> {
    static SEEN: Mutex<Option<(std::time::Instant, Vec<Candidate>)>> = Mutex::new(None);
    if let Some((at, seen)) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed() < OTHERS_FOR
    {
        return seen.clone();
    }
    let Some(Ok(a)) = c.announce.as_ref().map(|o| (o.keys)(false)) else { return Vec::new() };
    let Ok(read) = crate::sync::fleet::Registry::new(a).others() else { return Vec::new() };
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), read.clone()));
    read
}

/// How long the other machines' announcements, once read, are read from
/// memory: well under an announcement's own refresh.
const OTHERS_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Which of the person's other machines runs `session`: its device and
/// its name, from the sessions each announces.
fn holder(c: Arc<Config>) -> Holder {
    Box::new(move |session| holder_among(others(&c), session))
}

/// `holder`, among `others`: the person's own machines only, never a
/// teammate's, which an outcome's words (a title) must never reach (D14).
fn holder_among(others: Vec<Candidate>, session: &str) -> Option<(gruntas_client::e2e::DeviceId, String)> {
    let o = others.into_iter().find(|o| o.online && o.teammate.is_none() && o.announcement.sessions.iter().any(|s| s == session))?;
    Some((gruntas_client::e2e::DeviceId::parse(&o.announcement.device)?, o.announcement.name))
}

/// The bridge's keys, as `outcomes::Ask` seals with them.
fn keys(c: Arc<Config>) -> crate::sync::announce::Keys {
    Box::new(move |fresh| match c.announce.as_ref() {
        Some(o) => (o.keys)(fresh),
        None => Err(crate::sync::announce::Refusal::new("sync_off", "this machine does not announce itself")),
    })
}

/// Every other machine's held sessions, for routing and naming: as each
/// announces them, sealed to the person's devices (D5). A machine offline
/// is left out: its sessions are not named until it is back.
fn others_held(c: &Config) -> Vec<HeldSession> {
    others(c).into_iter().filter(|o| o.online && o.teammate.is_none()).flat_map(|o| held_announced(&o.announcement)).collect()
}

/// How the question hold's answer reaches a session: the daemon's
/// `approve` for its request, with the hold's decision, over the daemon's
/// socket, as an attached client answers it.
/// The answer to a question a daemon before this one was asked goes to the
/// start path, which takes the session up again with it.
struct Approve {
    socket: PathBuf,
    version: String,
    path: StartPath,
}

impl Answerer for Approve {
    fn answer(&self, session: &str, request: &str, decision: crate::protocol::ApprovalDecision, answers: Vec<gruntas_client::protocol::QuestionAnswer>) -> bool {
        use crate::daemon::client::Client;
        use crate::protocol::{ApprovalDecision, Command};
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return false };
        // The hold's own decision (`questions::decision_for`): a held call's
        // No refuses it, and a refusal carries no answers.
        let answers = if decision == ApprovalDecision::Deny { Vec::new() } else { answers };
        let command = Command::Approve { session_id: session.to_string(), request_id: request.to_string(), decision, answers, origin: None };
        rt.block_on(async {
            match Client::connect_as(&self.socket, std::path::Path::new("/"), &self.version, false, true).await {
                Ok(d) => d.execute(command, tokio::sync::mpsc::channel(1).0).await.is_ok(),
                Err(_) => false,
            }
        })
    }

    fn resume(&self, session: &str, text: &str) -> bool {
        self.path.answered(session, text)
    }
}

/// How often the question hold looks at its questions (`Hold::tick`).
pub const QUESTIONS_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Builds and installs this daemon's action, once: on a daemon whose sync
/// announces this machine, with a gruntas home.
pub fn install_daemon(c: &Arc<Config>) {
    static ONCE: Once = Once::new();
    if c.announce.is_none() || c.gruntas_home.is_none() || c.socket.parent().is_none() {
        return;
    }
    ONCE.call_once(|| {
        let action = daemon(c.clone());
        install(Box::new(action));
    });
}

fn daemon(c: Arc<Config>) -> gruntas_client::direction::action::Direct<'static> {
    let home = c.gruntas_home.clone().expect("checked by install_daemon");
    let dir = c.socket.parent().expect("checked by install_daemon").to_path_buf();
    // The store the daemon opened as it started (`server::serve`).
    let here: Arc<dyn HeldSessions> = open_here(&dir);
    let (c1, c2, c3, c4, c5, c6) = (c.clone(), c.clone(), c.clone(), c.clone(), c.clone(), c.clone());
    let machine = Machine {
        name: last().name,
        socket: c.socket.clone(),
        sessions: c.sessions.clone(),
        version: c.version.clone(),
        worktrees: gruntas_api::home::worktrees_root(&gruntas_api::home::process_env).unwrap_or_else(|| home.join("worktrees")),
        capacity: Box::new(|| last().capacity.unwrap_or_default()),
        sandbox: Box::new(crate::start_settings::sandboxed),
        // Onboarding A08's clone on demand is not here yet: a machine
        // without a trusted clone says so.
        clone_of: Box::new(|project| clone_here(project).ok_or_else(|| failure::no_clone(project))),
        instances: Box::new(|| last().instances),
        trust: Box::new(move |path| c1.announce.as_ref().map_or(Ok(()), |o| o.trusted.trust(path))),
        untrust: Box::new(move |path| {
            if let Some(o) = c2.announce.as_ref() {
                let _ = o.trusted.revoke(path);
            }
        }),
        mode_for: Box::new(move |path| match c3.announce.as_ref() {
            Some(o) => (o.mode_for)(path),
            None => Ok(crate::protocol::PermissionMode::Default),
        }),
        pi: Box::new(|| crate::pi::PiBinary { pi: "pi".into() }.resolved()),
        quiet: QUIET,
        pin_for: Box::new(move |path| c6.announce.as_ref().map_or(Ok(Default::default()), |o| (o.pin_for)(path))),
    };
    let engine = Arc::new(DaemonEngine::new(machine, here.clone()));
    let machines = move || {
        let mut all = vec![Candidate { announcement: last(), online: true, here: true, placed_recently: 0, teammate: None, chain_name: None }];
        all.extend(others(&c4));
        all
    };
    let send = move |to: &Announcement, command: &gruntas_client::host_command::HostCommand, wait| {
        let o = c5.announce.as_ref().ok_or("this machine does not announce itself")?;
        let a = (o.keys)(false).map_err(|r| r.message)?;
        crate::sync::fleet::Registry::new(a).send(to, command, wait)
    };
    let place = Arc::new(DaemonPlace::new(Box::new(machines), Box::new(send)));
    // U09: the question hold and outcomes, said where the work was asked;
    // a caller on another machine reached through `Ask`.
    let forward: Arc<dyn Forward> = Arc::new(Ask { keys: keys(c.clone()), holder: holder(c.clone()) });
    let hold = Arc::new(Hold::new(dir.clone(), here.clone()).forwarding(forward.clone()));
    let tell = Arc::new(Tell { dir: dir.clone(), forward: Some(forward) });
    let outcomes = Arc::new(Reporter::new(here.clone(), tell).withdrawing(dir.clone()).routing_chats(dir.clone()));
    let ticking = hold.clone();
    let c6 = c.clone();
    let everywhere: Arc<dyn HeldSessions> = Arc::new(Everywhere { here: here.clone(), others: Box::new(move || others_held(&c6)) });
    install_held(everywhere);
    let shipping = here.clone();
    let policy = Arc::new(crate::start_settings::policy(&home, here.clone(), clone_here));
    let dial_home = home.clone();
    let c7 = c.clone();
    let (action, path) = build(Parts {
        here,
        others: Box::new(move || others_held(&c7)),
        projects: Box::new(projects),
        policy,
        hold,
        engine,
        place,
        ask_first: Box::new(move || crate::start_settings::dial(&dial_home) == crate::start_settings::Dial::Ask),
        on_end: end_hook(Arc::new(crate::pr::GhPrOpener::default()), outcomes, worktree_changed),
    });
    super::install_path(path.clone());
    let shipper = shipper(&c, &dir, &home, shipping);
    let approve = Approve { socket: c.socket.clone(), version: c.version.clone(), path: path.clone() };
    std::thread::spawn(move || {
        super::serves();
        // What the daemon before this one left: its questions first, which
        // say what waits on the person; then its sessions, before a look at
        // the questions could take one for a session's that is idle.
        if let Err(e) = ticking.take_up(jiff::Timestamp::now()) {
            eprintln!("gruntas: the questions held before this start were not read: {e}");
        }
        path.take_up();
        std::thread::spawn(move || path.go_on());
        std::thread::spawn(move || ships(&shipper));
        loop {
            std::thread::sleep(QUESTIONS_EVERY);
            if let Err(e) = ticking.tick(&approve, jiff::Timestamp::now()) {
                eprintln!("gruntas: the held questions were not looked at: {e}");
            }
        }
    });
    action
}

/// What ships this machine's PRs (OC12), with the person's own `gh` and, for
/// a check that is missing, the command they set, in the machine's build
/// slots; and what runs their steps after the merge, of the clones the person
/// trusts (OC13).
fn shipper(c: &Arc<Config>, dir: &std::path::Path, home: &std::path::Path, held: Arc<dyn HeldSessions>) -> Shipper {
    let (c, c2, at) = (c.clone(), c.clone(), home.to_path_buf());
    let run = move |job: &crate::sync::ship::check::Job| {
        let o = c.announce.as_ref().ok_or_else(|| crate::sync::ship::check::Unpassed::NotRun("this machine does not announce itself".into()))?;
        // Kept awake while it runs, as a task's command is (FL10).
        let _awake = o.awake.then(|| crate::awake::Awake::system().hold());
        let (registry, _) = (o.instances)();
        job.run(&at, &registry.builds)
    };
    let mut shipper = Shipper::new(dir.to_path_buf(), held, crate::pr::merge::Gh::default(), ShipChecks::new(home), Box::new(clone_here), Arc::new(run));
    shipper.trusted = Box::new(|root| last().repositories.iter().any(|r| std::path::Path::new(&r.directory).canonicalize().is_ok_and(|d| d == root)));
    shipper.awake = Box::new(move || c2.announce.as_ref().filter(|o| o.awake).map(|_| crate::awake::Awake::system().hold()));
    shipper
}

/// How often what was asked and what is under way is looked at: what waits
/// on GitHub is looked at less (`flow::Pace`).
const SHIPS_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

fn ships(shipper: &Shipper) {
    let mut said = None;
    loop {
        let failed = shipper.tick(jiff::Timestamp::now()).err().map(|e| e.to_string());
        if let Some(e) = failed.as_ref().filter(|_| said != failed) {
            eprintln!("gruntas: what is to be shipped was not looked at: {e}");
        }
        said = failed;
        std::thread::sleep(SHIPS_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review round 1 (correctness m5; D14): a question or an outcome is
    /// forwarded to the person's own machine that holds the session, never
    /// a teammate's announcing the same id.
    #[test]
    fn u11_a_forward_goes_to_the_persons_own_machine_never_a_teammates() {
        let device = |n: u8| gruntas_client::e2e::DeviceId([n; 16]).to_string();
        let machine = |n: u8, name: &str, teammate: bool| Candidate {
            announcement: Announcement { device: device(n), name: name.into(), sessions: vec!["s1".into()], ..Default::default() },
            online: true,
            here: false,
            placed_recently: 0,
            teammate: teammate.then(|| crate::sync::placement::Teammate { owner: "Maya".into(), user: "u".into(), root: [0; 32], device_seq: 0, workspace: "w".into(), workspace_name: "W".into(), counted: false }),
            chain_name: None,
        };
        assert_eq!(holder_among(vec![machine(1, "theirs", true)], "s1"), None, "a teammate's machine is never the holder");
        assert_eq!(holder_among(vec![machine(1, "theirs", true), machine(2, "laptop", false)], "s1").map(|h| h.1), Some("laptop".into()));
    }
}
