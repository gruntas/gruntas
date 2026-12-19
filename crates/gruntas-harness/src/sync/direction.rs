//! The daemon's entry for Direction's one action (the Direction spec, D1):
//! a `direct` command, start or continue work from a sentence, answered
//! `directed` with the action's decision (`gruntas_client::direction`).
//!
//! **The action installed** (U11) is `direction::action::Direct` over the
//! real parts, built once by [`daemon`] as the daemon's announcer first
//! runs ([`install_daemon`]), and found by every entrance on this machine
//! through [`installed`]: another machine's `direct` ([`answer`]), the
//! assistant's start tool, and the terminal and MCP entrances (U05) once
//! they send to it. Before it is installed (a daemon with sync off, or a
//! test), `direct` is answered as a host older than it answers it,
//! `unknown_command`.
//!
//! | Part | Unit | Here |
//! |---|---|---|
//! | routing and naming | U02 | `Routing`, over [`Everywhere`] and this machine's projects |
//! | starting and placing | U03 | `StartPath` with `DaemonEngine` and `DaemonPlace` |
//! | the start policy and the dial | U08 | `start_settings::policy`, `start_settings::dial` |
//! | the PR as a session ends | U10 | `pr::GhPrOpener`, through [`Ending`] |
//! | the question hold, outcomes | U09 | **still U01's fakes**: [`seams`] |
//! | the profiles, pi's gate | U04 | **in flight**: [`seams`] (pi is not started yet) |
//! | the terminal, MCP, Telegram | U05, U06 | **in flight**: they call [`installed`] |

use super::start::{Engine, Place, StartPath};
use gruntas_client::direction::action::{self, Direct};
use gruntas_client::direction::hooks::{End, HeldSession, HeldSessions, Outcomes, PrOpener, QuestionHold, SessionEnded, StartPolicy};
use gruntas_client::direction::routing::{Project, Routing};
use gruntas_client::direction::{Action, Request, SessionState};
use gruntas_client::host_command::{refusal, HostAnswer};
use std::sync::{Arc, OnceLock};

static ACTION: OnceLock<Box<dyn Action>> = OnceLock::new();

/// The action this daemon runs, once installed.
pub(crate) fn installed() -> Option<&'static dyn Action> {
    ACTION.get().map(|a| &**a as &dyn Action)
}

/// Installs `action` as this daemon's: the first one installed stays.
pub fn install(action: Box<dyn Action>) -> bool {
    ACTION.set(action).is_ok()
}

/// The parts still in flight, each behind one seam: the unit that builds
/// the real one swaps it in here.
pub mod seams {
    use gruntas_client::direction::fake::{FakeHold, FakeOutcomes};
    use gruntas_client::direction::hooks::{Outcomes, QuestionHold};
    use std::sync::Arc;

    /// U09: the question hold. U01's fake keeps each question and rings no
    /// one: a started session's question waits until it is answered at an
    /// attached client.
    pub fn question_hold() -> Arc<dyn QuestionHold> {
        Arc::new(FakeHold::default())
    }

    /// U09: outcomes. U01's fake keeps each outcome and says it nowhere:
    /// Done, its PR and failures are seen in `gruntas status` until U09.
    pub fn outcomes() -> Arc<dyn Outcomes> {
        Arc::new(FakeOutcomes::default())
    }

    /// U04 (pi's gate): whether a pi session may start here. Until the gate
    /// and the daemon's permission check land, the start path refuses pi
    /// (`start_engine::DaemonEngine::can_run`), so no pi runs ungated.
    pub const PI_STARTS: bool = false;
}

/// The person's sessions on every machine, as routing and naming read them
/// (U01's `HeldSessions` scope): this machine's own store, and every other
/// machine's from `others`. Read-only: `put` and `remove` are the store's,
/// which only the start path writes.
pub struct Everywhere {
    pub here: Arc<dyn HeldSessions>,
    pub others: Box<dyn Fn() -> Vec<HeldSession> + Send + Sync>,
}

impl HeldSessions for Everywhere {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.here.get(session).or_else(|| (self.others)().into_iter().find(|h| h.session == session))
    }
    fn list(&self) -> Vec<HeldSession> {
        let mut all = self.here.list();
        all.extend((self.others)());
        all
    }
    fn put(&self, _held: HeldSession) {}
    fn remove(&self, _session: &str) {}
}

/// How a held session's record moved: the end it says, if it ended (the
/// hooks' "As a session ends"). A turn done leaves it idle; a stop, ended;
/// a crash or failure, failed.
pub fn ended_by(before: Option<SessionState>, after: SessionState) -> Option<End> {
    use SessionState::*;
    let before = before?;
    if before == after {
        return None;
    }
    match (before, after) {
        (Running | Waiting, Idle) => Some(End::Done),
        (_, Ended) => Some(End::Stopped),
        (Running | Waiting | Idle | Queued | Cloning, Failed) => Some(End::Failed),
        _ => None,
    }
}

/// What runs as a session ends: its end, and its record as it ended.
pub type OnEnd = Arc<dyn Fn(SessionEnded, HeldSession) + Send + Sync>;

/// The held-session store the start path writes through: each write that
/// ends a session (`ended_by`) is told to `on_end`, after it is written.
pub struct Ending {
    pub store: Arc<dyn HeldSessions>,
    pub on_end: OnEnd,
}

impl HeldSessions for Ending {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.store.get(session)
    }
    fn list(&self) -> Vec<HeldSession> {
        self.store.list()
    }
    fn put(&self, held: HeldSession) {
        let before = self.store.get(&held.session).map(|h| h.state);
        let end = ended_by(before, held.state);
        self.store.put(held.clone());
        if let Some(end) = end {
            (self.on_end)(SessionEnded { session: held.session.clone(), branch: held.branch.clone(), changed: false, end }, held);
        }
    }
    fn remove(&self, session: &str) {
        self.store.remove(session)
    }
}

/// The end hook the daemon runs: on a thread of its own (the start path
/// writes under its lock, and a push takes seconds), whether the worktree
/// changed anything is read, then the PR first, then outcomes
/// (`action::end_session`).
pub fn end_hook(pr: Arc<dyn PrOpener>, outcomes: Arc<dyn Outcomes>, changed: fn(&HeldSession) -> bool) -> OnEnd {
    Arc::new(move |ended, held| {
        let (pr, outcomes) = (pr.clone(), outcomes.clone());
        std::thread::spawn(move || {
            let ended = SessionEnded { changed: ended.end == End::Done && changed(&held), ..ended };
            action::end_session(&ended, &held, &*pr, &*outcomes);
        });
    })
}

/// Whether `held`'s worktree has changes: uncommitted, or commits on its
/// branch no remote has.
pub fn worktree_changed(held: &HeldSession) -> bool {
    let dir = std::path::Path::new(&held.worktree);
    if held.worktree.is_empty() || !dir.is_dir() {
        return false;
    }
    let out = |args: &[&str]| gruntas_api::git::query(dir).ok().and_then(|mut c| c.args(args).output().ok()).filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let dirty = out(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
    let ahead = out(&["rev-list", "--count", "HEAD", "--not", "--remotes"]).is_some_and(|n| n != "0");
    dirty || ahead
}

/// The real parts the action is built over.
pub struct Parts {
    /// This machine's held sessions: the start path's store.
    pub here: Arc<dyn HeldSessions>,
    /// Every other machine's, for routing and naming.
    pub others: Box<dyn Fn() -> Vec<HeldSession> + Send + Sync>,
    /// The person's projects, for routing.
    pub projects: Box<dyn Fn() -> Vec<Project> + Send + Sync>,
    pub policy: Arc<dyn StartPolicy>,
    pub hold: Arc<dyn QuestionHold>,
    pub engine: Arc<dyn Engine>,
    pub place: Arc<dyn Place>,
    /// Whether the dial is Ask first (D3), read at each start.
    pub ask_first: Box<dyn Fn() -> bool + Send + Sync>,
    pub on_end: OnEnd,
}

/// The action over `parts`, and its start path (whose queue the daemon
/// drains as room frees).
pub fn build(parts: Parts) -> (Direct<'static>, StartPath) {
    build_routed(parts, |routing| routing)
}

/// `build`, with routing as `router` makes it of U02's: a test's forced
/// route (T-undo) wraps it.
pub fn build_routed<R: gruntas_client::direction::Router + 'static>(parts: Parts, router: impl FnOnce(Arc<Routing>) -> R) -> (Direct<'static>, StartPath) {
    let everywhere = Arc::new(Everywhere { here: parts.here.clone(), others: parts.others });
    let projects = parts.projects;
    let routing = Arc::new(Routing::new(everywhere.clone(), move || projects()));
    let ending: Arc<dyn HeldSessions> = Arc::new(Ending { store: parts.here, on_end: parts.on_end });
    let path = StartPath::new(parts.policy, parts.hold, ending, parts.engine, parts.place);
    let ask_first = parts.ask_first;
    (Direct::new(router(routing), path.clone(), everywhere, move || ask_first()), path)
}

/// `request` run by `action`, as the answer to its `direct` command from
/// another machine. `wait` is cleared: a machine-to-machine answer is
/// awaited for seconds, not a turn, so the entrance's own daemon follows
/// the session and waits itself (`Request::wait`). The entrance is read as
/// the narrowest once, here, so the action never sees `Entrance::Unknown`
/// and no reader of it can match a wide default for one. It is marked
/// `remote`, which the wire cannot carry, so the start policy judges it
/// as another machine's (`PolicyAsk::from_here` false), and `sent_from` the
/// device that signed it (`from`), which the `steer` setting judges it as.
pub(crate) fn answer(action: Option<&dyn Action>, mut request: Request, from: &str) -> HostAnswer {
    request.wait = false;
    request.entrance = request.entrance.or_narrowest();
    request.remote = true;
    request.sent_from = Some(from.to_string());
    match action {
        Some(a) => HostAnswer::Directed(Box::new(a.direct(request))),
        None => HostAnswer::refused(refusal::UNKNOWN_COMMAND, "this machine does not start work from a sentence yet. Upgrade gruntas on it"),
    }
}

mod daemon;
pub use daemon::{announced, install_daemon};

#[cfg(test)]
mod tests;
