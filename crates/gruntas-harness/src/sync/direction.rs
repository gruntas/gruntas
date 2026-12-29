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
//! | the question hold, outcomes | U09 | `questions::Hold` (ticked by the daemon), `outcomes::Reporter` |
//! | chat route lines, the pin | U06 | `Reporter::routing_chats`, [`held`] |
//! | naming across machines | U11 | each machine's `Announcement::held` |
//! | the profiles, pi's gate | U04 | `Policy::started` and `Policy::pin` on every started session's turn (`start_engine::started_in`); pi's calls to the turn's gate (`pi::check`) |
//! | pi as a started session's harness | U07 | `pi::PiEngine`, made by the host for a session started on pi |
//! | the terminal, MCP | U05 | they call [`installed`] through the daemon |

use super::start::{Engine, Place, StartPath};
use gruntas_client::direction::action::{self, Direct};
use gruntas_client::direction::hooks::{End, HeldSession, HeldSessions, Outcomes, PrOpener, QuestionHold, SessionEnded, StartPolicy, Work};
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

static HELD: OnceLock<Arc<dyn HeldSessions>> = OnceLock::new();

/// The person's held sessions on every machine ([`Everywhere`]), as the
/// daemon's action reads them: what the chat's pinned count is counted from
/// (D17). None until the action is installed.
pub(crate) fn held() -> Option<&'static dyn HeldSessions> {
    HELD.get().map(|h| &**h)
}

static HERE: OnceLock<Arc<dyn HeldSessions>> = OnceLock::new();

/// This machine's held sessions, once installed: what the host finds a
/// started session's profile in (`start_engine::started_in`).
pub(crate) fn here() -> Option<Arc<dyn HeldSessions>> {
    HERE.get().cloned()
}

/// This machine's held sessions, as its announcement names them to the
/// person's other machines (D5): every one not ended, the ones going first,
/// newest first, at most `presence::MAX_HELD`. None before the action is installed.
pub fn announced_held() -> Vec<gruntas_client::presence::AnnouncedHeld> {
    HERE.get().map(|h| held_to_announce(&standing(&**h, HERE_DIR.get().map(|d| d.as_path())))).unwrap_or_default()
}

/// The sessions `here` holds, as the person's other machines are told each
/// stands: a running one whose turn asked the person something waits on them
/// (`questions::asking`, in the daemon's `dir`), though its own record runs
/// on. When the questions can't be read, every running one may be asking,
/// and is said to wait.
pub fn standing(here: &dyn HeldSessions, dir: Option<&std::path::Path>) -> Vec<HeldSession> {
    let asking = dir.map_or_else(|| Ok(Default::default()), super::questions::asking).ok();
    let asks = |h: &HeldSession| asking.as_ref().is_none_or(|a| a.contains(&h.session) || h.accepted_as.as_ref().is_some_and(|was| a.contains(was)));
    let stands = |h: HeldSession| if h.state == SessionState::Running && asks(&h) { HeldSession { state: SessionState::Waiting, ..h } } else { h };
    here.list().into_iter().map(|h| stands(going_on(here, h))).collect()
}

/// Whether a session on another of the person's machines waits on them; none
/// when that can't be told.
pub type AskedElsewhere = Box<dyn Fn() -> Option<bool> + Send + Sync>;

static ELSEWHERE: OnceLock<AskedElsewhere> = OnceLock::new();

/// Whether a session on another of the person's machines waits on them, as
/// each last announced: it asked in the person's chat too. None when they
/// can't be read, and before the action is installed.
pub(crate) fn asked_elsewhere() -> Option<bool> {
    ELSEWHERE.get()?()
}

/// `held` as an announcement names it: the queued, running and waiting
/// ones ahead of the idle and failed, each newest first, since the last are
/// the ones left out where there is no room (here, and in
/// `announce::fit`). A follow-up on another machine needs the work under way.
pub fn held_to_announce(held: &[HeldSession]) -> Vec<gruntas_client::presence::AnnouncedHeld> {
    let mut all: Vec<&HeldSession> = held.iter().filter(|h| h.state != SessionState::Ended).collect();
    all.sort_by_key(|h| (matches!(h.state, SessionState::Idle | SessionState::Failed), std::cmp::Reverse(h.started_ms)));
    all.into_iter().take(gruntas_client::presence::MAX_HELD).map(|h| gruntas_client::presence::AnnouncedHeld { session: h.session.clone(), title: h.title.clone(), project: h.project.clone(), state: h.state, started_ms: h.started_ms, entrance: Some(h.entrance), ended_ms: h.ended_ms, accepted_as: h.accepted_as.clone() }).collect()
}

/// The held sessions `a`'s machine announces, as routing and naming read
/// them: by title, project, state and machine, with the entrance it came
/// from and when its turn ended; nothing else known.
pub fn held_announced(a: &gruntas_client::presence::Announcement) -> Vec<HeldSession> {
    use gruntas_client::direction::{Entrance, Harness};
    use gruntas_client::direction::hooks::{Profile, StartedBy};
    a.held
        .iter()
        .map(|h| HeldSession {
            session: h.session.clone(),
            title: h.title.clone(),
            project: h.project.clone(),
            machine: a.name.clone(),
            worktree: String::new(),
            branch: String::new(),
            entrance: h.entrance.unwrap_or(Entrance::Unknown),
            origin: None,
            harness: Harness::Unknown,
            profile: Profile::Unknown,
            rollover: false,
            started_by: StartedBy::Unknown,
            started_ms: h.started_ms,
            ended_ms: h.ended_ms,
            accepted_as: h.accepted_as.clone(),
            state: h.state,
            chat_turn: false,
        })
        .collect()
}

static HERE_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

/// The daemon's directory the held sessions were opened in, once opened:
/// where each one's pin is kept beside them (`start_engine::pin_started`).
pub(crate) fn here_dir() -> Option<std::path::PathBuf> {
    HERE_DIR.get().cloned()
}

/// This machine's held sessions, the store in the daemon's directory `dir`
/// (`held_store`), opened once: as the daemon starts, whether or not its
/// action is ever installed (sync off, or before the announcer's first
/// tick), so the host finds every started session's profile from its
/// first turn (`start_engine::started_in`). The action's own parts take
/// the same store.
pub fn open_here(dir: &std::path::Path) -> Arc<dyn HeldSessions> {
    let _ = HERE_DIR.set(dir.to_path_buf());
    HERE.get_or_init(|| Arc::new(super::held_store::HeldStore::open(dir))).clone()
}

static SERVING: (std::sync::Mutex<bool>, std::sync::Condvar) = (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// This process's daemon has its socket: what the one before it left is its
/// to take up (`serves`).
pub fn serving() {
    *SERVING.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    SERVING.1.notify_all();
}

/// Waits until this process's daemon serves. One that found another already
/// listening never does, and takes up none of the other's sessions.
fn serves() {
    let mut on = SERVING.0.lock().unwrap_or_else(|e| e.into_inner());
    while !*on {
        on = SERVING.1.wait(on).unwrap_or_else(|e| e.into_inner());
    }
}

static PATH: OnceLock<StartPath> = OnceLock::new();

/// Installs `path` as what runs turns in this machine's held sessions, for
/// gruntas's own word to one (`told`): the first one installed stays.
pub fn install_path(path: StartPath) -> bool {
    PATH.set(path).is_ok()
}

/// How the session `session` started from a sentence stands, in the store of
/// the daemon in `dir`: the open one in that daemon, else its record as it
/// is written. None for any other session; why not when it does not read.
pub(crate) fn state_in(dir: &std::path::Path, session: &str) -> Result<Option<SessionState>, String> {
    let open = here().filter(|_| here_dir().as_deref() == Some(dir));
    let held = match open {
        Some(h) => h.get(session),
        None => super::held_store::read(dir)?.into_iter().find(|h| h.session == session),
    };
    Ok(held.map(|h| h.state))
}

/// `text`, gruntas's own word to the idle `session`, given a turn by this
/// daemon's start path (`StartPath::told`): whether it was. Never in another
/// process, nor before the action is installed: it is tried again.
pub(crate) fn told(session: &str, text: &str) -> bool {
    PATH.get().is_some_and(|p| p.told(session, text))
}

/// Installs `here` as this machine's held sessions, which its
/// announcement names: the first one installed stays.
pub fn install_here(here: Arc<dyn HeldSessions>) -> bool {
    HERE.set(here).is_ok()
}

/// Installs `held` as the daemon's view of every machine's held sessions:
/// the first one installed stays.
pub fn install_held(held: Arc<dyn HeldSessions>) -> bool {
    HELD.set(held).is_ok()
}

/// `held`, of `here`, as anyone but the start path reads it: one whose turn
/// was cut short is taken up again within seconds (OC04), so it runs. Read
/// idle, a chat's follow-up as the daemon starts would begin a second
/// session beside it (D5, rule 3); the start path keeps one for it.
fn going_on(here: &dyn HeldSessions, held: HeldSession) -> HeldSession {
    let cut = held.state == SessionState::Idle && here.work(&held.session).cut.is_some();
    HeldSession { state: if cut { SessionState::Running } else { held.state }, ..held }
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
        self.here.get(session).map(|h| going_on(&*self.here, h)).or_else(|| (self.others)().into_iter().find(|h| h.session == session))
    }
    fn list(&self) -> Vec<HeldSession> {
        let mut all: Vec<HeldSession> = self.here.list().into_iter().map(|h| going_on(&*self.here, h)).collect();
        all.extend((self.others)());
        all
    }
    fn put(&self, _held: HeldSession) {}
    fn remove(&self, _session: &str) {}
}

/// How a held session's record moved: the end it says, if it ended (the
/// hooks' "As a session ends"). A turn done leaves it idle; a stop, ended;
/// a start or a message that could not run, failed. A turn that failed
/// leaves it idle too, and says so itself (`HeldSessions::put_ended`).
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

/// `HeldSession::ended_ms` of a record that moved from `before` to `after`,
/// where it said `at`: now, as its turn ends; none while it goes.
fn ended_at(before: Option<SessionState>, after: SessionState, at: Option<i64>) -> Option<i64> {
    match after {
        SessionState::Idle | SessionState::Failed | SessionState::Ended if ended_by(before, after).is_some() => Some(jiff::Timestamp::now().as_millisecond()),
        SessionState::Idle | SessionState::Failed | SessionState::Ended => at,
        _ => None,
    }
}

/// What `line` says happened, as a chat may show it: less what follows on
/// how to go on (at a terminal, by the session's id). One that names a path
/// of the machine's is not said at all.
pub(crate) fn reason(line: &str) -> String {
    let first = line.split(". ").next().unwrap_or_default().trim_end_matches('.');
    let path = |w: &str| w.starts_with("~/") || (w.starts_with('/') && !w.starts_with("//") && w[1..].contains('/'));
    if first.split(|c: char| !(c.is_alphanumeric() || "/~._-".contains(c))).any(path) { "It hit an error on its machine".into() } else { first.to_string() }
}

static REASONS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Why `session` failed, in one line, as the start path learned it (its
/// harness or the daemon refused): said with its outcome (D18) when its
/// record is written failed next.
pub fn failed_because(session: &str, line: &str) {
    let mut r = REASONS.lock().unwrap_or_else(|e| e.into_inner());
    r.retain(|(s, _)| s != session);
    r.push((session.to_string(), reason(line)));
    // A reason whose record never moved is not kept for long.
    let over = r.len().saturating_sub(64);
    r.drain(..over);
}

fn reason_of(session: &str) -> Option<String> {
    let mut r = REASONS.lock().unwrap_or_else(|e| e.into_inner());
    let i = r.iter().position(|(s, _)| s == session)?;
    Some(r.remove(i).1)
}

/// The most of an agent's answer kept for its end, in characters.
const MAX_ANSWER: usize = 8000;

static ANSWERS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// What `session`'s agent said last in the turn that just ran, `text` (its
/// end, when it is long): carried by its end, when that turn is what ends
/// next (`SessionEnded::said`). Nothing said forgets the turn before.
pub fn said_last(session: &str, text: &str) {
    let mut a = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    a.retain(|(s, _)| s != session);
    if text.trim().is_empty() {
        return;
    }
    let over = text.chars().count().saturating_sub(MAX_ANSWER);
    a.push((session.to_string(), text.chars().skip(over).collect()));
    let over = a.len().saturating_sub(64);
    a.drain(..over);
}

fn answer_of(session: &str) -> Option<String> {
    let mut a = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    let i = a.iter().position(|(s, _)| s == session)?;
    Some(a.remove(i).1)
}

/// What runs as a session ends: its end, and its record as it ended.
pub type OnEnd = Arc<dyn Fn(SessionEnded, HeldSession) + Send + Sync>;

/// The held-session store the start path writes through: each write that
/// ends a session (`ended_by`) is told to `on_end`, after it is written
/// with when (`HeldSession::ended_ms`).
pub struct Ending {
    pub store: Arc<dyn HeldSessions>,
    pub on_end: OnEnd,
}

impl Ending {
    /// `held` written, with when its last turn ended; and when that ends the
    /// session, its end told: `how` and why, when the start path said, else
    /// as the states say.
    fn write(&self, mut held: HeldSession, how: Option<(End, Option<String>)>) {
        let was = self.store.get(&held.session);
        let before = was.as_ref().map(|h| h.state);
        let end = ended_by(before, held.state);
        held.ended_ms = ended_at(before, held.state, was.and_then(|h| h.ended_ms));
        self.store.put(held.clone());
        let Some(end) = end else { return };
        let (end, reason) = how.unwrap_or_else(|| (end, (end == End::Failed).then(|| reason_of(&held.session)).flatten()));
        // Taken however it ended: no later end is told it.
        let said = answer_of(&held.session).filter(|_| end == End::Done);
        let asked = self.store.work(&held.session).asked;
        (self.on_end)(SessionEnded { session: held.session.clone(), branch: held.branch.clone(), changed: false, end, reason, id: Some(gruntas_store::new_id()), said, asked }, held);
    }
}

impl HeldSessions for Ending {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.store.get(session)
    }
    fn list(&self) -> Vec<HeldSession> {
        self.store.list()
    }
    fn put(&self, held: HeldSession) {
        self.write(held, None)
    }
    fn put_ended(&self, held: HeldSession, end: End, reason: Option<String>) {
        self.write(held, Some((end, reason)))
    }
    fn put_back(&self, held: HeldSession) {
        self.store.put(held)
    }
    fn remove(&self, session: &str) {
        self.store.remove(session)
    }
    fn work(&self, session: &str) -> Work {
        self.store.work(session)
    }
    fn hold(&self, was: &str, held: HeldSession, work: Work) {
        self.store.hold(was, held, work)
    }
    fn change(&self, session: &str, change: &mut dyn FnMut(&mut HeldSession, &mut Work)) {
        self.store.change(session, &mut |h, w| {
            let (before, at) = (h.state, h.ended_ms);
            change(h, w);
            h.ended_ms = ended_at(Some(before), h.state, at);
        })
    }
    fn tell(&self, held: &HeldSession, end: End, reason: Option<String>) {
        (self.on_end)(SessionEnded { session: held.session.clone(), branch: held.branch.clone(), changed: false, end, reason, id: Some(gruntas_store::new_id()), said: None, asked: None }, held.clone());
    }
}

/// The end hook the daemon runs: on a thread of its own (the start path
/// writes under its lock, and a push takes seconds), whether the worktree
/// changed anything is read, then the PR first, then outcomes
/// (`action::end_session`). What the agent said goes on without what is
/// private to the person's machines (`crate::private`, over `names`). That a
/// session was taken up again is no end, and is said before this returns:
/// before the end of the turn that did.
pub fn end_hook(pr: Arc<dyn PrOpener>, outcomes: Arc<dyn Outcomes>, changed: fn(&HeldSession) -> bool, names: crate::private::Names) -> OnEnd {
    Arc::new(move |ended, held| {
        let (pr, outcomes, names) = (pr.clone(), outcomes.clone(), names.clone());
        if ended.end == End::Resumed {
            action::end_session(&ended, &held, &*pr, &*outcomes);
            return;
        }
        std::thread::spawn(move || {
            let said = ended.said.as_deref().map(|s| crate::private::without(s, &held, &names()));
            let ended = SessionEnded { changed: ended.end == End::Done && changed(&held), said, ..ended };
            action::end_session(&ended, &held, &*pr, &*outcomes);
        });
    })
}

/// Whether `held`'s worktree has changes: uncommitted, or commits on its
/// branch no remote has. As `files_changed`, it looks into no nested
/// repository: a turn's clean-up knows one by its inode, so one a command
/// changed in place is still there.
pub fn worktree_changed(held: &HeldSession) -> bool {
    let dir = std::path::Path::new(&held.worktree);
    if held.worktree.is_empty() || !dir.is_dir() {
        return false;
    }
    let out = |args: &[&str]| gruntas_api::git::query(dir).ok().and_then(|mut c| c.args(args).output().ok()).filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let dirty = out(&["status", "--porcelain", "--ignore-submodules=dirty"]).is_some_and(|s| !s.is_empty());
    let ahead = out(&["rev-list", "--count", "HEAD", "--not", "--remotes"]).is_some_and(|n| n != "0");
    dirty || ahead
}

/// Whether `held`'s session changed files, as the chat says it: something
/// uncommitted, or files committed since the commit its worktree was made
/// at, pushed or not. None when that can't be told: no worktree here, one
/// gruntas kept no such commit for, or git failed.
///
/// Asked while a turn runs, before what its commands left is removed
/// (`sandbox::Unfenced`): git would run a filter named by the config of a
/// repository a command made in the worktree, outside the sandbox, so it
/// looks into none, and whether a submodule's own files changed is not told.
pub fn files_changed(held: &HeldSession) -> Option<bool> {
    let dir = std::path::Path::new(&held.worktree);
    if held.worktree.is_empty() || !dir.is_dir() {
        return None;
    }
    let git = |args: &[&str]| gruntas_api::git::query(dir).ok()?.env("GIT_NO_LAZY_FETCH", "1").args(args).output().ok();
    let status = git(&["status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=dirty"]).filter(|o| o.status.success())?;
    if !status.stdout.is_empty() {
        return Some(true);
    }
    let made = crate::worktree::manage::read_record(dir.parent()?, dir.file_name()?.to_str()?)?;
    // 1 when the two differ, and anything past it an error.
    match git(&["diff-tree", "--quiet", &made.base, "HEAD"])?.status.code() {
        Some(0) => (!dir.join(".gitmodules").exists()).then_some(false),
        Some(1) => Some(true),
        _ => None,
    }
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
    let routing = Arc::new(Routing::new(everywhere.clone(), projects));
    let ending: Arc<dyn HeldSessions> = Arc::new(Ending { store: parts.here, on_end: parts.on_end });
    let path = StartPath::focusing(parts.policy, parts.hold, ending, parts.engine, parts.place, Some(routing.clone()));
    let ask_first = parts.ask_first;
    (Direct::new(router(routing), path.clone(), everywhere, ask_first), path)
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
#[cfg(test)]
pub(crate) fn answer(action: Option<&dyn Action>, request: Request, from: &str) -> HostAnswer {
    answer_at(action, request, from, jiff::Timestamp::now().as_millisecond())
}

/// How long a stop waits for an asleep machine (the Direction spec, D11):
/// one sent longer ago than this when it arrives does nothing. The registry
/// holds a command for 10 minutes (`commands::HELD`), so until it holds a
/// stop longer, that is a stop's effective expiry.
pub const STOP_EXPIRES: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Whether `request` is a stop (a stop, stop --all, or an undo's stop) sent
/// (`Request::sent_at_ms`, the sender's clock) longer than
/// [`STOP_EXPIRES`] before `now_ms` (this machine's): it expired, and does
/// nothing (D11). One that says no send time is judged by the registry's
/// hold alone.
pub fn expired(request: &Request, now_ms: i64) -> bool {
    use gruntas_client::direction::{Intent, Not, Undo};
    let stop = matches!(request.intent, Some(Intent::Stop | Intent::StopAll)) || matches!(request.not, Some(Not { undo: Undo::Start, .. }));
    stop && request.sent_at_ms.is_some_and(|sent| now_ms.saturating_sub(sent) > STOP_EXPIRES.as_millis() as i64)
}

/// `request`, arriving at `now_ms`, as `answer` answers it; an expired
/// stop is refused, nothing done (D11).
pub(crate) fn answer_at(action: Option<&dyn Action>, mut request: Request, from: &str, now_ms: i64) -> HostAnswer {
    if expired(&request, now_ms) {
        return HostAnswer::refused("stop_expired", "the stop waited over an hour for this machine, so nothing was stopped");
    }
    request.wait = false;
    request.entrance = request.entrance.or_narrowest();
    request.remote = true;
    request.sent_from = Some(from.to_string());
    match action {
        Some(a) => HostAnswer::Directed(Box::new(a.direct(request))),
        None => HostAnswer::refused(refusal::UNKNOWN_COMMAND, "this machine does not start work from a sentence yet. Upgrade gruntas on it"),
    }
}

/// A call from this machine's own entrances on the installed action
/// (`ClientFrame::Direction`), on the daemon: a request run as this
/// machine's own (never `remote`, no signer: the socket is the person's
/// own), or the held sessions on every machine for naming. Before the
/// action is installed, why not.
pub fn local(call: gruntas_client::direction::LocalCall) -> Result<gruntas_client::direction::LocalReply, (String, String)> {
    use gruntas_client::direction::{LocalCall, LocalReply};
    let not_yet = || ("needs_sync".to_string(), "This machine's daemon starts work from a sentence once sync is on and it has announced itself".to_string());
    match call {
        LocalCall::Direct { mut request } => {
            let action = installed().ok_or_else(not_yet)?;
            request.remote = false;
            request.sent_from = None;
            request.entrance = request.entrance.or_narrowest();
            Ok(LocalReply::Decided { decision: Box::new(action.direct(*request)) })
        }
        LocalCall::Held => Ok(LocalReply::Held { held: held().ok_or_else(not_yet)?.list() }),
    }
}

/// How long an entrance waits for the daemon's answer past a turn's own
/// wait: a start places, and may ask another machine.
pub const LOCAL_WAIT: std::time::Duration = std::time::Duration::from_secs(90);

/// `call` on the daemon on `socket`, from an entrance in `cwd`: its reply,
/// or a refusal's code and words. A daemon older than the frame says
/// nothing, and is found within `LOCAL_WAIT`, even for a request that
/// waits on its turn (`wait`): that one is preceded by a quick call the
/// daemon answers at once (`LocalCall::Held`), and only once it is
/// answered does the entrance wait `wait` longer.
pub fn call_local(socket: &std::path::Path, cwd: &str, version: &str, call: gruntas_client::direction::LocalCall, wait: Option<std::time::Duration>) -> Result<gruntas_client::direction::LocalReply, (String, String)> {
    call_local_within(socket, cwd, version, call, wait, LOCAL_WAIT)
}

/// `call_local`, an older daemon found within `within`.
fn call_local_within(socket: &std::path::Path, cwd: &str, version: &str, call: gruntas_client::direction::LocalCall, wait: Option<std::time::Duration>, within: std::time::Duration) -> Result<gruntas_client::direction::LocalReply, (String, String)> {
    use crate::protocol::{ClientFrame, ServerFrame, PROTOCOL_VERSION};
    use std::io::{BufRead, BufReader, Write};
    let gone = |why: String| ("no_daemon".to_string(), why);
    let mut stream = std::os::unix::net::UnixStream::connect(socket).map_err(|e| gone(format!("no gruntas daemon on {}: {e}", socket.display())))?;
    let _ = stream.set_read_timeout(Some(within));
    let _ = stream.set_write_timeout(Some(within));
    let reading = stream.try_clone().map_err(|e| gone(format!("the daemon's socket could not be read: {e}")))?;
    let hello = ClientFrame::Hello { protocol_version: PROTOCOL_VERSION, cwd: cwd.to_string(), gruntas_version: version.to_string(), answers_approvals: false, token: None, background: true };
    let mut out = serde_json::to_vec(&hello).expect("a frame serializes");
    out.push(b'\n');
    if wait.is_some() {
        out.extend(serde_json::to_vec(&ClientFrame::Direction { id: 0, call: gruntas_client::direction::LocalCall::Held }).expect("a frame serializes"));
        out.push(b'\n');
    }
    out.extend(serde_json::to_vec(&ClientFrame::Direction { id: 1, call }).expect("a frame serializes"));
    out.push(b'\n');
    stream.write_all(&out).map_err(|e| gone(format!("the daemon did not take the sentence: {e}")))?;
    for line in BufReader::new(reading).lines() {
        let line = line.map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => ("needs_updating".to_string(), "This machine's gruntas daemon did not answer: it may be older than starting work from a sentence".to_string()),
            _ => gone(format!("the daemon's answer could not be read: {e}")),
        })?;
        match serde_json::from_str::<ServerFrame>(&line) {
            // The daemon knows the frame: now the turn's own wait.
            Ok(ServerFrame::Direction { id: 0, .. }) => {
                let _ = stream.set_read_timeout(wait.map(|w| w + within));
            }
            Ok(ServerFrame::Direction { id: 1, error: None, reply: Some(r) }) => return Ok(*r),
            Ok(ServerFrame::Direction { id: 1, error, .. }) => return Err(error.map_or_else(|| ("host_failed".into(), "the daemon answered nothing".into()), |e| (e.code, e.message))),
            Ok(ServerFrame::Refused { message, .. }) => return Err(gone(format!("the daemon refused the hello: {message}"))),
            _ => {}
        }
    }
    Err(("needs_updating".into(), "This machine's gruntas daemon closed without answering: it is older than starting work from a sentence. Restart it with gruntas doctor --fix".into()))
}

mod daemon;
pub use daemon::{announced, install_daemon};

#[cfg(test)]
mod tests;
