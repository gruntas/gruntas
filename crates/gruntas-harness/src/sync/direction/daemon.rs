//! The action as this daemon builds it, over this machine and the person's
//! other machines (`install_daemon`), once its announcer has published
//! this machine's record (`announced`): the record names it, its clones,
//! its accounts and its room, as the Placer reads every machine.

use super::{build, end_hook, install, seams, worktree_changed, Parts};
use crate::sync::auto::Config;
use crate::sync::held_store::HeldStore;
use crate::sync::placement::{Candidate, Fleet};
use crate::sync::start_engine::{DaemonEngine, Machine};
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

/// Every other machine's held sessions, for routing and naming. No
/// machine publishes its held sessions yet (an announcement names only
/// session ids, never a title), so routing names only this machine's;
/// `stop --all` still reaches every machine (`DaemonPlace`).
fn others_held() -> Vec<HeldSession> {
    Vec::new()
}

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
    let here: Arc<dyn HeldSessions> = Arc::new(HeldStore::open(&dir));
    let (c1, c2, c3, c4, c5) = (c.clone(), c.clone(), c.clone(), c.clone(), c.clone());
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
    };
    let engine = Arc::new(DaemonEngine::new(machine, here.clone()));
    let machines = move || {
        let mut all = vec![Candidate { announcement: last(), online: true, here: true, placed_recently: 0, teammate: None, chain_name: None }];
        if let Some(Ok(a)) = c4.announce.as_ref().map(|o| (o.keys)(false))
            && let Ok(others) = crate::sync::fleet::Registry::new(a).others()
        {
            all.extend(others);
        }
        all
    };
    let send = move |to: &Announcement, command: &gruntas_client::host_command::HostCommand, wait| {
        let o = c5.announce.as_ref().ok_or("this machine does not announce itself")?;
        let a = (o.keys)(false).map_err(|r| r.message)?;
        crate::sync::fleet::Registry::new(a).send(to, command, wait)
    };
    let place = Arc::new(DaemonPlace::new(Box::new(machines), Box::new(send)));
    let policy = Arc::new(crate::start_settings::policy(&home, here.clone(), clone_here));
    let dial_home = home.clone();
    let (action, _path) = build(Parts {
        here,
        others: Box::new(others_held),
        projects: Box::new(projects),
        policy,
        hold: seams::question_hold(),
        engine,
        place,
        ask_first: Box::new(move || crate::start_settings::dial(&dial_home) == crate::start_settings::Dial::Ask),
        on_end: end_hook(Arc::new(crate::pr::GhPrOpener::default()), seams::outcomes(), worktree_changed),
    });
    action
}
