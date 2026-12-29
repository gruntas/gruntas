//! The daemon's start path (the Direction spec, D2, D8, D9; U03): carries
//! a route out for a request, as U01's `Starter` says. A start goes on a
//! machine with room, in a fresh worktree on its own branch from the
//! project's default branch, rollover on, on the machine's own ready
//! account with the most usage left, on the harness the sentence or the
//! config names; or it is queued, or waits on a clone, and says so. A
//! message, a stop or a withdrawal goes to a session it holds.
//!
//! Two seams keep it testable with fakes, as the spec's testing decisions
//! ask ("host tests with fake engines and a fake Placer"):
//!
//! - [`Engine`]: this machine. Makes the worktree, picks the account and
//!   the harness, runs the session's turns, stops it. The daemon's own is
//!   `super::start_engine::DaemonEngine`.
//! - [`Place`]: which machine a project's start goes to (D8), and the way
//!   to another machine's start path (a `direct`). The daemon's own is
//!   `super::start_place::DaemonPlace`. Both are built by the daemon's
//!   action, which U11 installs (`super::direction::installed`).
//!
//! **What it keeps.** The held-session record (`HeldSessions`), which only
//! it writes, one session at a time (its `state` lock). The messages each
//! session has not read yet, by their ids: a message to an idle session is
//! read at once, as its next turn; one to a session running a turn, queued
//! or cloning waits here until that turn ends, and may be withdrawn until
//! then (`[Not that one]`). Behind a turn that failed they wait for the
//! next message, which runs them first, oldest first. The chat-held turns
//! each session has outstanding (`HeldSession::chat_turn`).
//!
//! **Held before it runs.** A start is held (its profile, entrance and
//! starter; `chat_turn` when a chat-held message waits for it) before its
//! first turn runs: under the id it was accepted with, its worktree named
//! once there is one (`Events::ready`), so no call the first turn makes
//! finds it unheld. Its harness's id names it once that turn has started.
//!
//! **A chat's limits** (D13, U08). A start or a turn the policy answers
//! `Allow(Profile::Chat)` runs inside the OS sandbox (`Engine::sandbox`:
//! the fence the Claude Code and Codex engines hold a fenced session to),
//! or is refused `no_sandbox` here, before anything is held or delivered.
//!
//! **Room** (D8). A start with no room here is queued, and begun as room
//! frees: when a held session's turn ends or it is stopped, when the
//! daemon says any session ended (`StartPath::room_freed`), and on a watch
//! that looks while anything is queued (`QUEUE_EVERY`), so a slot the
//! person's own session frees is found too.
//!
//! **A stop wins.** A stop while a message's turn is being handed to the
//! engine is answered `Ended`, and once the engine answers, the turn is
//! stopped (`stop_if_ended`): nothing runs after a stop is answered. A stop
//! the engine could not carry out is refused, never answered `Ended`.
//!
//! **Found while it begins.** Until its first turn has started, a start is
//! held under the id it was accepted with: a check its first calls make (U04)
//! finds it by its worktree (`HeldSession::worktree`), named before that turn
//! runs; by its harness's id once the engine answers. The routing is told
//! of both ids (`Routing::accepted`, `Routing::began`), so what is typed
//! while a start begins is that start's.
//!
//! **Questions** a started session asks are handed to the question hold
//! (U09) through [`Events::asked`]: nothing here waits on them, and nothing
//! refuses them after a minute.
//!
//! **Work survives.** What takes a session's work up again is kept beside
//! its record (`Work`), so a daemon that starts finds it ([`StartPath::take_up`],
//! then [`StartPath::go_on`]):
//!
//! - A turn cut short that nobody stopped (`Cut`: the daemon went, or
//!   crashed; or the turn went quiet, [`TurnOver::Hung`]) is taken up again
//!   with `GO_ON` in its worktree, on its branch, under the limits it had,
//!   and said where the work was asked (`End::Resumed`). That it is, is
//!   written before it runs, so one more crash never runs it twice.
//! - **Once.** Cut short by a crash or a hang after that, or failed however,
//!   it is given up on: said once, with why and a way to try again
//!   (`End::GaveUp`), its session taking the next message. A restart is no
//!   failure: it uses up nothing. A turn that finishes, or a word from the
//!   person, starts the count again. What it was to be told, when its turn
//!   never started (the person's answer), is kept (`Work::next`), and the
//!   turn the next message runs says it, before that message.
//! - One waiting on the person's answer waits on (`SessionState::Waiting`):
//!   nothing runs until they answer, and the answer is what its next turn
//!   says ([`StartPath::answered`]).
//! - A queued start keeps its plan, and begins when there is room.
//! - One the person stopped, or was stopping, is never taken up.

use gruntas_client::direction::failure::{self, Fix, Refusal};
pub use gruntas_client::direction::hooks::Plan;
use gruntas_client::direction::hooks::{Cut, End, HeldQuestion, HeldSession, HeldSessions, PolicyAnswer, PolicyAsk, Profile, QuestionHold, Route, StartPolicy, StartedBy, Starter, Turn, Work, GO_ON};
use gruntas_client::direction::routing::Routing;
use gruntas_client::direction::{Act, Decision, Entrance, Harness, Origin, Request, SessionRef, SessionState, StoppedAll};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// How often a start queued here looks for room, while one is.
pub const QUEUE_EVERY: Duration = Duration::from_secs(5);

/// Where a session started for `request` says its outcomes and questions
/// (D14): its origin; for a person at another machine's terminal, that
/// machine (`Origin::Terminal`, the device that signed the `direct`), so
/// its `gruntas status` shows them, not this machine's.
pub fn held_origin(request: &Request) -> Option<Origin> {
    match (&request.origin, &request.sent_from) {
        (None, Some(device)) if request.remote && request.entrance.or_narrowest() == Entrance::Terminal => Some(Origin::Terminal { device: device.clone() }),
        _ => request.origin.clone(),
    }
}

/// A session begun: its harness's session id, and its worktree and branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Begun {
    pub session: String,
    pub worktree: String,
    pub branch: String,
}

/// How a session's turn ended, as the engine tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOver {
    /// It completed.
    Done,
    /// It was interrupted because someone asked (at a terminal, or by a
    /// stop button).
    Stopped,
    /// It could not finish: why, in one line, as a chat may show it.
    Failed(String),
    /// Its harness's process died: the same.
    Crashed(String),
    /// The daemon ended it as it went: the next one takes it up again.
    DaemonWent,
    /// It went quiet, and was interrupted for it.
    Hung,
}

/// This machine, as the start path drives it.
pub trait Engine: Send + Sync {
    /// Its name on the person's device list.
    fn machine(&self) -> String;
    /// A free slot for one more session to run, past the `placed` starts
    /// being begun here that the slots do not count yet: the slots the
    /// machine announces, whoever's sessions take them
    /// (`placement::room_in`, the Placer's own reading). None on a machine
    /// announcing no slots.
    fn has_room(&self, placed: usize) -> bool;
    /// The sessions running here that the start path does not hold: the
    /// person's own, left running by `stop --all` (D11).
    fn others_running(&self) -> u32;
    /// The harness a start runs on: `asked`, else the one `gruntas config
    /// set harness` set, else Claude Code.
    fn harness(&self, asked: Option<Harness>) -> Harness;
    /// Whether a session of `harness` can run here at all: its engine is
    /// here, and an account is signed in with usage left. Asked before the
    /// start policy, so a start that could never run counts nothing.
    fn can_run(&self, harness: Harness) -> Result<(), Refusal>;
    /// Whether this machine has an OS sandbox to run a chat-held start or
    /// turn in (D13).
    fn sandbox(&self) -> bool;
    /// Begin `plan`: get the project's clone when this machine has none
    /// (A08), make the worktree, pick the account, tell `events` it is
    /// ready (`Events::ready`; a start stopped meanwhile runs nothing), run
    /// the first turn, inside the sandbox when `plan.confined()`. Answers
    /// once the turn has started, or refuses when none did; `events` hears of the session from then
    /// on (its questions, its turns' ends).
    fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal>;
    /// Run `text` as the next turn of the idle session `held`, under its
    /// own rollover and the mode it began in; inside the sandbox when
    /// `confined`. `events` hears of the turn.
    fn deliver(&self, held: &HeldSession, text: &str, confined: bool, events: Events) -> Result<(), Refusal>;
    /// Stop `held`, its worktree and branch kept: its running turn
    /// interrupted, none running is stopped already. `Err` when it could
    /// not be asked, or refused.
    fn stop(&self, held: &HeldSession) -> Result<(), Refusal>;
    /// Whether the `steer` setting lets `request`'s sender act on `held`
    /// (R-SEC-4), as a message from another device is held to it.
    fn may_steer(&self, request: &Request, held: &HeldSession) -> Result<(), Refusal>;
}

/// Where a start goes (D8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// This machine: a trusted clone, and room.
    Here,
    /// This machine, which has the clone but no room: queued here.
    Queued,
    /// This machine, which gets the clone first (A08).
    Cloning,
    /// Another machine, by its name: the start is sent there.
    There(String),
    /// No machine of the person's has or can get the clone.
    NoClone,
    /// The only clones there are are not trusted.
    Untrusted,
    /// The project's name is the last part of more than one origin the
    /// machines announce: these, for the person to tell apart (D5).
    Ambiguous(Vec<String>),
}

/// The Placer, as the start path asks it (D8), and the way to the other
/// machines' start paths.
pub trait Place: Send + Sync {
    /// Where a start in `project` goes. With `may_leave` false it is this
    /// machine or nothing: a request another machine sent, or one whose
    /// origin this machine may not vouch for (`Starter`'s placing rule).
    fn place(&self, project: &str, may_leave: bool) -> Placement;
    /// `route` carried out by `machine`'s start path (a `direct`), with the
    /// decision it answered.
    fn forward(&self, machine: &str, request: &Request, route: &Route) -> Decision;
    /// The machine that holds `session`, when another one does.
    fn holder(&self, session: &str) -> Option<String>;
    /// Every other machine's started sessions stopped (`stop --all`), and
    /// how many of the person's own are left running there.
    fn stop_all_elsewhere(&self, request: &Request) -> StoppedAll;
}

/// A message waiting for its session to read it.
#[derive(Debug, Clone)]
struct Message {
    id: String,
    text: String,
    /// The policy held its turn to a chat's limits.
    chat: bool,
}

#[derive(Default)]
struct State {
    /// Unread messages, by session, oldest first.
    inbox: HashMap<String, VecDeque<Message>>,
    /// Sessions whose running turn is a chat-held message's.
    chat_running: HashSet<String>,
    /// Starts waiting for room here, oldest first, with what they run.
    queue: VecDeque<Plan>,
    /// Whether a thread watches the queue for room.
    watching: bool,
    /// Starts being begun now, by the id they were accepted with: a stop
    /// meanwhile is carried out once the engine answers.
    beginning: HashSet<String>,
    /// A queued or cloning start's id, to its harness's session id once it
    /// began: a route naming the first still finds it.
    alias: HashMap<String, String>,
    /// Sessions whose first turn ended before they were held, and how: their
    /// end is taken up as they are.
    early: HashMap<String, TurnOver>,
    /// A start sent to another machine, by the id that machine answered it
    /// with, to that machine: queued or cloning there, it is announced by
    /// no harness id yet, and becomes one only there.
    elsewhere: HashMap<String, String>,
    /// Sessions the engine is being asked to stop, each with how its turn
    /// ended, if it did meanwhile: a stop that fails then puts the record back
    /// and takes that end up (`end`).
    stopping: HashMap<String, Option<TurnOver>>,
    /// Sessions being taken up again, each with how that turn ended, if it
    /// did already: its end is told after its being taken up is (`resume`).
    resuming: HashMap<String, Option<TurnOver>>,
    /// Sessions whose turn went with this daemon: the next one's to take
    /// up, so a message meanwhile is tried, and refused, never kept for a
    /// turn that does not come.
    left: HashSet<String>,
    /// This daemon said it is going (`host_stopping`): it begins nothing.
    went: bool,
}

struct Inner {
    policy: Arc<dyn StartPolicy>,
    hold: Arc<dyn QuestionHold>,
    held: Arc<dyn HeldSessions>,
    engine: Arc<dyn Engine>,
    place: Arc<dyn Place>,
    /// What keeps the focus, told as a start is held and as it begins.
    routing: Option<Arc<Routing>>,
    state: Mutex<State>,
}

/// What an engine tells the start path of a session it runs.
#[derive(Clone)]
pub struct Events {
    inner: Weak<Inner>,
    title: String,
}

impl Events {
    /// `session` asks the person `question`, in its approval `request`:
    /// handed to the hold (U09), which rings them and answers the session.
    pub fn asked(&self, session: &str, request: &str, question: gruntas_client::protocol::Question) {
        if let Some(inner) = self.inner.upgrade() {
            let title = inner.held.get(&inner.resolve(session)).map(|h| h.title).unwrap_or_else(|| self.title.clone());
            inner.hold.hold(HeldQuestion { session: session.to_string(), title, request: request.to_string(), question });
        }
    }

    /// `session`'s approval `request` was answered (at the terminal, or by
    /// the hold's own answer): the hold rings for it no more (U09).
    pub fn answered(&self, session: &str, request: &str) {
        if let Some(inner) = self.inner.upgrade() {
            inner.hold.answered(session, request);
        }
    }

    /// `session`'s turn ended, by `how`: its next unread message runs, or
    /// it is idle; failed, it is idle with its messages unread; or, its
    /// harness crashed, it is held as failed.
    pub fn turn_ended(&self, session: &str, how: TurnOver) {
        if let Some(inner) = self.inner.upgrade() {
            inner.turn_ended(session, how);
        }
    }

    /// The start accepted as `held_as` has its worktree and branch, and its
    /// first turn is about to run: held as running there, its profile on
    /// the record, before anything runs. False when it was stopped
    /// meanwhile, or is held no more: then nothing runs.
    pub fn ready(&self, held_as: &str, worktree: &str, branch: &str) -> bool {
        self.inner.upgrade().is_some_and(|inner| inner.ready(held_as, worktree, branch))
    }

    /// The record `session` is held under now, as a check reads it.
    pub fn held(&self, session: &str) -> Option<HeldSession> {
        self.inner.upgrade().and_then(|inner| inner.held.get(&inner.resolve(session)))
    }
}

/// The start path.
#[derive(Clone)]
pub struct StartPath {
    inner: Arc<Inner>,
}

impl StartPath {
    pub fn new(policy: Arc<dyn StartPolicy>, hold: Arc<dyn QuestionHold>, held: Arc<dyn HeldSessions>, engine: Arc<dyn Engine>, place: Arc<dyn Place>) -> StartPath {
        StartPath::focusing(policy, hold, held, engine, place, None)
    }

    /// The same, its starts the focus `routing` keeps from when they are
    /// held.
    pub fn focusing(policy: Arc<dyn StartPolicy>, hold: Arc<dyn QuestionHold>, held: Arc<dyn HeldSessions>, engine: Arc<dyn Engine>, place: Arc<dyn Place>, routing: Option<Arc<Routing>>) -> StartPath {
        StartPath { inner: Arc::new(Inner { policy, hold, held, engine, place, routing, state: Mutex::new(State::default()) }) }
    }

    /// What its engine is told sessions with.
    pub fn events(&self, title: &str) -> Events {
        self.inner.events(title)
    }

    /// `session`'s turn completed (`Events::turn_ended`).
    pub fn turn_ended(&self, session: &str) {
        self.turn_over(session, TurnOver::Done);
    }

    /// `session`'s turn ended by `how` (`Events::turn_ended`).
    pub fn turn_over(&self, session: &str, how: TurnOver) {
        self.inner.turn_ended(session, how);
    }

    /// The ids of the messages `session` has not read yet, oldest first.
    pub fn unread(&self, session: &str) -> Vec<String> {
        let st = self.inner.lock();
        let session = st.alias.get(session).map(String::as_str).unwrap_or(session);
        st.inbox.get(session).map(|q| q.iter().map(|m| m.id.clone()).collect()).unwrap_or_default()
    }

    /// Begins the starts queued here while there is room.
    pub fn drain(&self) {
        self.inner.drain();
    }

    /// What the daemon before this one left, read back (`HeldStore::open`),
    /// made this one's: its queued starts queued, oldest first; a session
    /// that waited on the person waiting on (and said so, once). Before
    /// anything looks at the held questions, or takes a request.
    pub fn take_up(&self) {
        self.inner.take_up();
    }

    /// The turns the daemon before this one was cut short in taken up again,
    /// one after the other, then the queued starts begun while there is
    /// room. Each waits for its turn to start.
    pub fn go_on(&self) {
        let i = &self.inner;
        for h in i.held.list() {
            i.resume(&h.session);
        }
        i.drain();
        i.watch_queue();
    }

    /// The person answered what `session`, whose turn went with a daemon,
    /// waited on: `text`, the answer in words, is what its next turn says.
    /// To one at work again meanwhile it is its next message. Whether it was
    /// taken; false, it is to be handed over again.
    pub fn answered(&self, session: &str, text: &str) -> bool {
        self.inner.answered(session, text)
    }

    /// gruntas's own word to `session`, that what it delegated ended (OC08,
    /// `crate::handles`), as its next turn, under the limits its own work
    /// has: whether that runs. Only for one idle with nothing left to do:
    /// one cut short is taken up again by [`StartPath::go_on`] alone, and
    /// one given up on, or waiting on the person, by the person.
    pub fn told(&self, session: &str, text: &str) -> bool {
        self.inner.told(session, text)
    }

    /// Any session here ended, the person's own included: the daemon's
    /// hook, so a start queued for its slot begins.
    pub fn room_freed(&self) {
        self.inner.drain();
    }
}

impl Starter for StartPath {
    fn start(&self, request: &Request, route: &Route) -> Decision {
        let i = &self.inner;
        match route {
            Route::Start { project, title, harness } => i.start(request, project, title, *harness),
            Route::Continue { session, act: Act::Message } => i.message(request, session),
            Route::Continue { session, act: Act::Stop } => i.stop(request, session),
            // `withdraw` is `Route::Withdraw`'s, and an act this side does not
            // know is never sent as a message.
            Route::Continue { act: Act::Withdraw | Act::Unknown, .. } => Decision::Refused(cannot_do()),
            Route::Withdraw { session, message } => i.withdraw(request, session, message),
            Route::StopAll => i.stop_all(request),
        }
    }
}

/// `request` as it leaves for another machine (`Inner::may_leave`): a
/// session origin, one held here, carries that session's attendance,
/// unattended as every held session runs (`start_engine::first_prompt`),
/// whatever an entrance said of it, as today's `gruntas_message` from it
/// carries its own (R-SEC-4).
fn outbound(request: &Request) -> Request {
    let mut out = request.clone();
    if matches!(out.origin, Some(Origin::Session { .. })) {
        out.attendance = Some(gruntas_client::protocol::Attendance::Unattended);
    }
    out
}

/// The refusal of an act this machine cannot carry out: a newer machine's.
pub fn cannot_do() -> Refusal {
    Refusal { code: "unknown_act".into(), line: "This machine cannot do that yet".into(), fix: Fix { label: "Update gruntas on it".into(), command: "gruntas upgrade".into() } }
}

/// The refusal of a route to a session no machine holds any more.
pub fn no_session() -> Refusal {
    Refusal { code: "no_session".into(), line: "That session is gone".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } }
}

/// The code of the refusal for a machine with no OS sandbox (D13): U08's
/// `direction::policy::NO_SANDBOX`, the same word.
pub const NO_SANDBOX: &str = "no_sandbox";

/// This machine has no OS sandbox, so it runs no start or turn held to a
/// chat's limits (D13): the one fix is a terminal, which no chat limit
/// holds. U08's `direction::policy::no_sandbox`, word for word.
pub fn no_sandbox() -> Refusal {
    Refusal { code: NO_SANDBOX.into(), line: "This machine has no sandbox for sessions from a chat".into(), fix: Fix { label: "Start it at a terminal".into(), command: "gruntas sessions new".into() } }
}

/// The refusal of a start whose project's name fits more than one origin:
/// never placed by a guess (D5).
pub fn ambiguous(project: &str, origins: &[String]) -> Refusal {
    Refusal { code: "ambiguous_project".into(), line: format!("\"{project}\" could be {}", origins.join(" or ")), fix: Fix { label: "Say which, by its full name".into(), command: "gruntas projects".into() } }
}

/// The refusal of a start stopped before its first turn ran.
fn stopped_before() -> Refusal {
    Refusal { code: "stopped".into(), line: "It was stopped before it started".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } }
}

/// Whether the turn that takes `held` up again runs under a chat's limits
/// (D13): it was started from a chat, or a chat-held turn was cut short, or
/// one waited behind it.
fn confined(held: &HeldSession) -> bool {
    held.profile.or_narrowest() == Profile::Chat || held.chat_turn
}

/// Why a session was taken up again after `cut`, as its chat is told.
fn taken_up(cut: Cut) -> &'static str {
    match cut {
        Cut::Restart => "gruntas restarted, so it goes on where it was",
        Cut::Crash | Cut::Unknown => "gruntas stopped unexpectedly, so it goes on where it was",
        Cut::Hang => "It went quiet for too long, so it was interrupted and goes on where it was",
    }
}

/// Why a session cut short once more, by `cut`, is not taken up again.
fn given_up(cut: Cut) -> &'static str {
    match cut {
        Cut::Hang => "It went quiet for too long again",
        _ => "gruntas stopped unexpectedly again while it worked",
    }
}

/// `held` as a decision names it.
pub fn session_ref(held: &HeldSession) -> SessionRef {
    SessionRef {
        session: held.session.clone(),
        title: held.title.clone(),
        project: held.project.clone(),
        harness: held.harness,
        machine: Some(held.machine.clone()),
        state: held.state,
        act: Act::Message,
        message: None,
        notice: None,
        answered: None,
    }
}

/// Whether `held` is chat-started, or in a chat turn: what it starts runs
/// nowhere, and no `direct` carries it as an origin (`StartPolicy`).
fn chat_held(held: &HeldSession) -> bool {
    held.started_by.or_narrowest() == StartedBy::Chat || held.profile.or_narrowest() == Profile::Chat || held.chat_turn
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn events(self: &Arc<Self>, title: &str) -> Events {
        Events { inner: Arc::downgrade(self), title: title.to_string() }
    }

    /// The session `session` names here: itself, or what its queued start
    /// became.
    fn resolve(&self, session: &str) -> String {
        self.lock().alias.get(session).cloned().unwrap_or_else(|| session.to_string())
    }

    /// The record `session` names here now, read under the lock its start is
    /// renamed under (`begin`): it may have begun since it was routed to.
    fn current(&self, st: &State, session: &str) -> Option<HeldSession> {
        self.held.get(st.alias.get(session).map_or(session, String::as_str))
    }

    /// `held`, just accepted for `request`: held with its `plan`, and the
    /// focus from now on, before anything of it runs.
    fn accept(&self, request: &Request, held: HeldSession, plan: &Plan) {
        let session = held.session.clone();
        self.held.hold("", held, Work { start: Some(plan.clone()), ..Work::default() });
        if let Some(r) = &self.routing {
            r.accepted(request, &session);
        }
    }

    /// Whether a start may be sent to another machine: only a local one,
    /// whose origin session, when it names one, this machine holds and may
    /// vouch for (`StartPolicy`, layer 1). The origin is never stripped.
    fn may_leave(&self, request: &Request) -> bool {
        if request.remote {
            return false;
        }
        match &request.origin {
            Some(Origin::Session { session }) => self.held.get(&self.resolve(session)).is_some_and(|h| !chat_held(&h)),
            _ => true,
        }
    }

    /// The start `request` already made here, waiting or running its first
    /// work: the same chat message, for the same work in the same project
    /// (a delivery made again, or `[Try again]` after an answer lost).
    fn already(&self, request: &Request, project: &str, title: &str) -> Option<Decision> {
        request.origin.as_ref().filter(|o| matches!(o, Origin::Chat { .. }))?;
        let same = |h: &HeldSession| h.origin == request.origin && h.project == project && h.title == title && matches!(h.state, SessionState::Queued | SessionState::Cloning | SessionState::Running);
        let held = self.held.list().into_iter().find(same)?;
        let notice = (held.state == SessionState::Queued).then(|| failure::queued(&held.machine));
        Some(Decision::Started(SessionRef { notice, ..session_ref(&held) }))
    }

    fn start(self: &Arc<Self>, request: &Request, project: &str, title: &str, harness: Option<Harness>) -> Decision {
        // Asked again, it is that start: no second one runs or is counted.
        if let Some(d) = self.already(request, project, title) {
            return d;
        }
        let route = Route::Start { project: project.into(), title: title.into(), harness };
        let how = match self.place.place(project, self.may_leave(request)) {
            Placement::There(machine) => {
                let d = self.place.forward(&machine, &outbound(request), &route);
                // Stoppable from here by the id it was answered with, even
                // while it queues or clones there.
                if let Decision::Started(s) = &d {
                    self.lock().elsewhere.insert(s.session.clone(), s.machine.clone().unwrap_or(machine));
                }
                return d;
            }
            Placement::NoClone => return Decision::Refused(failure::no_clone(project)),
            Placement::Untrusted => return Decision::Refused(failure::untrusted(project)),
            Placement::Ambiguous(origins) => return Decision::Refused(ambiguous(project, &origins)),
            how => how,
        };
        let harness = self.engine.harness(harness.or(request.harness));
        // What could never run here is refused before the policy counts it.
        if let Err(r) = self.engine.can_run(harness) {
            return Decision::Refused(r);
        }
        let ask = PolicyAsk { turn: Turn::Start, project: project.into(), entrance: request.entrance.or_narrowest(), started_by: request.started_by().or_narrowest(), harness, session: None, origin: request.origin.clone(), from_here: !request.remote };
        let profile = match self.policy.take(&ask) {
            PolicyAnswer::Refuse(r) => return Decision::Refused(r),
            PolicyAnswer::Allow(p) => p.or_narrowest(),
        };
        // A chat's limits hold only inside the OS sandbox (D13).
        if profile == Profile::Chat && !self.engine.sandbox() {
            self.policy.came_to_nothing(&ask);
            return Decision::Refused(no_sandbox());
        }
        // A start held to a chat's limits is chat-started, whoever asked.
        let started_by = if profile == Profile::Chat { StartedBy::Chat } else { ask.started_by };
        let plan = Plan { held_as: gruntas_store::new_id(), project: project.into(), title: title.into(), sentence: request.sentence.clone(), harness: ask.harness, profile, rollover: true, entrance: ask.entrance, origin: request.origin.clone(), started_by, remote: request.remote };
        let machine = self.engine.machine();
        let origin = held_origin(request);
        let held = |state: SessionState| HeldSession {
            session: plan.held_as.clone(),
            title: plan.title.clone(),
            project: plan.project.clone(),
            machine: machine.clone(),
            worktree: String::new(),
            branch: String::new(),
            entrance: plan.entrance,
            origin: origin.clone(),
            harness: plan.harness,
            profile: plan.profile,
            rollover: plan.rollover,
            started_by: plan.started_by,
            started_ms: now_ms(),
            ended_ms: None,
            accepted_as: None,
            state,
            chat_turn: false,
        };
        // Room for it past the starts being begun, its slot taken at once.
        let room = how == Placement::Here && {
            let mut st = self.lock();
            let room = self.engine.has_room(st.beginning.len());
            if room {
                st.beginning.insert(plan.held_as.clone());
            }
            room
        };
        match how {
            Placement::Here if room => {
                // Held, with its profile, before anything of it runs.
                self.accept(request, held(SessionState::Running), &plan);
                match self.begin(&plan) {
                    Ok(held) => Decision::Started(session_ref(&held)),
                    Err(r) => {
                        // No turn of it ran (`Engine::begin`).
                        self.policy.came_to_nothing(&ask);
                        let mut st = self.lock();
                        if self.held.get(&plan.held_as).is_some_and(|h| h.state != SessionState::Ended) {
                            self.held.remove(&plan.held_as);
                        }
                        // Said to it while it began, and never read.
                        let unread = st.inbox.remove(&plan.held_as).is_some_and(|q| !q.is_empty());
                        let line = if unread { format!("{}. What you sent it meanwhile was not read: send that again too", r.line.trim_end_matches('.')) } else { r.line };
                        Decision::Refused(Refusal { line, ..r })
                    }
                }
            }
            // Room taken since the Placer looked: queued here all the same.
            Placement::Here | Placement::Queued => {
                self.accept(request, held(SessionState::Queued), &plan);
                self.lock().queue.push_back(plan.clone());
                // Room may have freed since the Placer looked.
                self.drain();
                self.watch_queue();
                let now = self.held.get(&self.resolve(&plan.held_as)).unwrap_or_else(|| held(SessionState::Queued));
                let notice = (now.state == SessionState::Queued).then(|| failure::queued(&machine));
                Decision::Started(SessionRef { notice, ..session_ref(&now) })
            }
            _ => {
                let waiting = held(SessionState::Cloning);
                self.accept(request, waiting.clone(), &plan);
                let me = Arc::clone(self);
                std::thread::spawn(move || {
                    if !me.begin_waiting(plan) {
                        me.watch_queue();
                    }
                });
                Decision::Started(session_ref(&waiting))
            }
        }
    }

    /// The start accepted as `held_as` is ready to run its first turn in
    /// `worktree` (`Events::ready`).
    fn ready(&self, held_as: &str, worktree: &str, branch: &str) -> bool {
        let st = self.lock();
        let Some(h) = self.held.get(held_as).filter(|h| h.state != SessionState::Ended) else { return false };
        // A chat-held message sent while it waited keeps it marked.
        let chat_turn = st.inbox.get(held_as).is_some_and(|q| q.iter().any(|m| m.chat));
        self.held.put(HeldSession { worktree: worktree.into(), branch: branch.into(), state: SessionState::Running, chat_turn, ..h });
        true
    }

    /// `plan` begun on this machine, and held as running; or, stopped while
    /// it began, stopped and held as ended.
    fn begin(self: &Arc<Self>, plan: &Plan) -> Result<HeldSession, Refusal> {
        self.lock().beginning.insert(plan.held_as.clone());
        let begun = self.engine.begin(plan, self.events(&plan.title));
        let mut st = self.lock();
        st.beginning.remove(&plan.held_as);
        let begun = begun?;
        let waiting = self.held.get(&plan.held_as);
        // Stopped while the engine began it: answered `Ended` then, so it is
        // stopped now, never left to run.
        let stopped = waiting.as_ref().is_none_or(|h| h.state == SessionState::Ended);
        let held = HeldSession {
            session: begun.session.clone(),
            title: plan.title.clone(),
            project: plan.project.clone(),
            machine: self.engine.machine(),
            worktree: begun.worktree,
            branch: begun.branch,
            entrance: plan.entrance,
            // As it was held while it waited: a terminal's on another
            // machine names that machine (`held_origin`).
            origin: waiting.as_ref().map_or_else(|| plan.origin.clone(), |h| h.origin.clone()),
            harness: plan.harness,
            profile: plan.profile,
            rollover: plan.rollover,
            started_by: plan.started_by,
            started_ms: waiting.as_ref().map_or_else(now_ms, |h| h.started_ms),
            ended_ms: None,
            accepted_as: (begun.session != plan.held_as).then(|| plan.held_as.clone()),
            state: if stopped { SessionState::Ended } else { SessionState::Running },
            chat_turn: false,
        };
        let work = Work { resumed: self.held.work(&plan.held_as).resumed, ..Work::default() };
        // Held under its harness's id from now on; anything said to it while
        // it waited stays unread until this first turn ends.
        // Never without a record, nor the focus without one: the new takes
        // the old one's place in one write.
        if begun.session != plan.held_as {
            if let Some(r) = &self.routing {
                r.began(&plan.held_as, &begun.session);
            }
            st.alias.insert(plan.held_as.clone(), begun.session.clone());
            if let Some(q) = st.inbox.remove(&plan.held_as) {
                st.inbox.insert(begun.session.clone(), q);
            }
            if st.chat_running.remove(&plan.held_as) {
                st.chat_running.insert(begun.session.clone());
            }
        }
        if stopped {
            st.inbox.remove(&begun.session);
            st.early.remove(&begun.session);
            self.held.hold(&plan.held_as, held.clone(), Work { resumed: None, ..work });
            drop(st);
            if let Err(r) = self.engine.stop(&held) {
                eprintln!("gruntas: the session {:?}, stopped as it began, could not be stopped: {}", held.title, r.line);
            }
            return Ok(held);
        }
        let chat_turn = st.inbox.get(&begun.session).is_some_and(|q| q.iter().any(|m| m.chat));
        let held = HeldSession { chat_turn, ..held };
        self.held.hold(&plan.held_as, held.clone(), work);
        let early = st.early.remove(&begun.session);
        drop(st);
        if let Some(how) = early {
            self.turn_ended(&begun.session, how);
            return Ok(self.held.get(&begun.session).unwrap_or(held));
        }
        Ok(held)
    }

    /// A queued or cloning start begun, or failed with its work kept; or,
    /// refused by a daemon that is going, queued still, for the next one.
    /// False then: no other is worth trying now.
    fn begin_waiting(self: &Arc<Self>, plan: Plan) -> bool {
        if self.held.get(&plan.held_as).is_none_or(|h| h.state == SessionState::Ended) {
            self.lock().beginning.remove(&plan.held_as);
            return true;
        }
        if let Err(r) = self.begin(&plan) {
            eprintln!("gruntas: the session {:?} did not start: {}", plan.title, r.line);
            if super::start_engine::daemon_went(&r) {
                let mut st = self.lock();
                st.went |= r.code == "host_stopping";
                self.held.change(&plan.held_as, &mut |h, w| {
                    if h.state != SessionState::Ended {
                        (h.state, h.worktree, h.branch, w.cut) = (SessionState::Queued, String::new(), String::new(), None);
                    }
                });
                st.queue.push_front(plan);
                return false;
            }
            if let Some(h) = self.held.get(&plan.held_as).filter(|h| h.state != SessionState::Ended) {
                super::direction::failed_because(&h.session, &r.line);
                self.held.change(&h.session, &mut |_, w| w.clear());
                self.held.put(HeldSession { state: SessionState::Failed, ..h });
            }
        }
        true
    }

    /// Begins queued starts while there is room: room read past every
    /// start being begun (this drain's and any other's), and the slot taken
    /// under the same lock as the pop, so drains at once never begin more
    /// starts than there are free slots.
    fn drain(self: &Arc<Self>) {
        loop {
            let plan = {
                let mut st = self.lock();
                if st.went || st.queue.is_empty() || !self.engine.has_room(st.beginning.len()) {
                    return;
                }
                let Some(plan) = st.queue.pop_front() else { return };
                st.beginning.insert(plan.held_as.clone());
                plan
            };
            if !self.begin_waiting(plan) {
                return;
            }
        }
    }

    /// While anything is queued here, a thread looks for room every
    /// `QUEUE_EVERY`: a slot the person's own session frees is found too.
    fn watch_queue(self: &Arc<Self>) {
        {
            let mut st = self.lock();
            if st.watching || st.queue.is_empty() {
                return;
            }
            st.watching = true;
        }
        let me = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(QUEUE_EVERY);
                let Some(me) = me.upgrade() else { return };
                me.drain();
                let mut st = me.lock();
                if st.went || st.queue.is_empty() {
                    st.watching = false;
                    return;
                }
            }
        });
    }

    /// The session a route names, held here; or the decision when another
    /// machine holds it, or none does.
    fn held_here(&self, request: &Request, session: &str, route: &Route) -> Result<HeldSession, Box<Decision>> {
        if let Some(h) = self.current(&self.lock(), session) {
            return Ok(h);
        }
        // Another machine's: never on the word of an origin this machine
        // does not hold (`Starter`'s placing rule).
        if !self.may_leave(request) {
            return Err(Box::new(Decision::Refused(no_session())));
        }
        // A start this machine sent elsewhere: there, by the id it was
        // answered with, which that machine resolves.
        // Gone there (ended, or taken elsewhere since): forgotten, and
        // looked for where the machines announce it.
        let remembered = self.lock().elsewhere.get(session).cloned();
        if let Some(machine) = remembered {
            let d = self.place.forward(&machine, &outbound(request), route);
            if !matches!(&d, Decision::Refused(r) if r.code == no_session().code) {
                return Err(Box::new(d));
            }
            self.lock().elsewhere.remove(session);
        }
        match self.place.holder(session) {
            Some(machine) => Err(Box::new(self.place.forward(&machine, &outbound(request), route))),
            None => Err(Box::new(Decision::Refused(no_session()))),
        }
    }

    fn message(self: &Arc<Self>, request: &Request, session: &str) -> Decision {
        let route = Route::Continue { session: session.into(), act: Act::Message };
        let held = match self.held_here(request, session, &route) {
            Ok(h) => h,
            Err(d) => return *d,
        };
        match held.state {
            SessionState::Ended => return Decision::Refused(no_session()),
            // A start given up on before its first turn: begun afresh, the
            // person having said so (`[Try again]`).
            SessionState::Failed if self.held.work(&held.session).start.is_some() => {
                return match self.engine.may_steer(request, &held) {
                    Ok(()) => self.start_again(&held),
                    Err(r) => Decision::Refused(r),
                };
            }
            // Nothing reads a failed session's messages: its fix is attach.
            SessionState::Failed | SessionState::Unknown => return Decision::Refused(failure::crashed(&held.title)),
            _ => {}
        }
        if let Err(r) = self.engine.may_steer(request, &held) {
            return Decision::Refused(r);
        }
        let ask = PolicyAsk { turn: Turn::Turn, project: held.project.clone(), entrance: request.entrance.or_narrowest(), started_by: held.started_by.or_narrowest(), harness: held.harness, session: Some(held.session.clone()), origin: request.origin.clone(), from_here: !request.remote };
        let chat = match self.policy.may(&ask) {
            PolicyAnswer::Refuse(r) => return Decision::Refused(r),
            PolicyAnswer::Allow(p) => p.or_narrowest() == Profile::Chat,
        };
        // A chat's limits hold only inside the OS sandbox (D13).
        if chat && !self.engine.sandbox() {
            return Decision::Refused(no_sandbox());
        }
        self.say(&held.session, request.sentence.clone(), chat, false)
    }

    /// `StartPath::told`.
    fn told(self: &Arc<Self>, session: &str, text: &str) -> bool {
        let Some(held) = self.current(&self.lock(), session) else { return false };
        let chat = confined(&held);
        (!chat || self.engine.sandbox()) && matches!(self.say(&held.session, text.to_string(), chat, true), Decision::Sent(_))
    }

    /// `text` said to `session` as its next turn, or kept for it while it is
    /// at work; with `idle`, refused unless it is idle and nothing of it is
    /// left to take up, by gruntas or by the person.
    fn say(self: &Arc<Self>, session: &str, text: String, chat: bool, idle: bool) -> Decision {
        let m = Message { id: gruntas_store::new_id(), text, chat };
        let id = m.id.clone();
        let any_chat = |q: &VecDeque<Message>| q.iter().any(|m| m.chat);
        let mut st = self.lock();
        // Re-read under the lock: the record's one writer is here.
        // Gone since: a start that did not begin, which no turn reads.
        let Some(mut held) = self.current(&st, session) else { return Decision::Refused(no_session()) };
        if held.state == SessionState::Ended {
            return Decision::Refused(no_session());
        }
        // Not at work: idle, or waiting on the person since before a
        // restart. One about to be taken up again reads this after that.
        let (was, work) = (held.clone(), self.held.work(&held.session));
        if idle && (was.state != SessionState::Idle || work.cut.is_some() || work.gave_up || st.inbox.get(&held.session).is_some_and(|q| !q.is_empty())) {
            return Decision::Refused(no_session());
        }
        if !matches!(was.state, SessionState::Idle | SessionState::Waiting) || (work.cut.is_some() && !st.left.contains(&held.session)) {
            // Marked before the harness has it, so no call its turn makes
            // finds the mark unset (`HeldSession::chat_turn`).
            if chat && !held.chat_turn {
                held.chat_turn = true;
                self.held.put(held.clone());
            }
            st.inbox.entry(held.session.clone()).or_default().push_back(m);
            return Decision::Sent(SessionRef { message: Some(id), ..session_ref(&held) });
        }
        // Given up on before it was told this (`give_up`): told now, first,
        // under the limits it had.
        let kept = work.next.clone().filter(|_| work.cut.is_none());
        // Idle: its next turn is its oldest unread message, this one unless
        // a turn that failed left some waiting. Claimed as running under the
        // lock, then run with the lock let go, so nothing else here waits on
        // the daemon.
        let q = st.inbox.entry(held.session.clone()).or_default();
        let waited = q.len();
        let next = match q.pop_front() {
            Some(first) => {
                q.push_back(m);
                first
            }
            None => m,
        };
        let limits = next.chat || (kept.is_some() && confined(&was));
        let text = match &kept {
            Some(k) if next.text == GO_ON => k.clone(),
            Some(k) => format!("{k}\n\n{}", next.text),
            None => next.text.clone(),
        };
        held.chat_turn = limits || any_chat(q);
        (held.state, held.ended_ms) = (SessionState::Running, None);
        self.held.hold(&held.session, held.clone(), Work { next: kept.clone(), ..Work::default() });
        if limits {
            st.chat_running.insert(held.session.clone());
        } else {
            st.chat_running.remove(&held.session);
        }
        let left = st.left.remove(&held.session);
        drop(st);
        if let Err(r) = self.engine.deliver(&held, &text, limits, self.events(&held.title)) {
            let mut st = self.lock();
            if left {
                st.left.insert(held.session.clone());
            }
            st.chat_running.remove(&held.session);
            // What came meanwhile is kept: a message queued for this turn
            // (and its chat mark), which no turn reads now, holds it failed,
            // its fix attach; with none, it is idle as it was, what waited
            // then waiting still. This message is refused, so never run.
            if let Some(now) = self.held.get(&held.session).filter(|h| h.state == SessionState::Running) {
                let q = st.inbox.entry(held.session.clone()).or_default();
                q.retain(|m| m.id != id);
                if next.id != id {
                    q.push_front(next);
                }
                let chat_turn = any_chat(q);
                let state = if q.len() > waited && !super::start_engine::daemon_went(&r) { SessionState::Failed } else { was.state };
                // What was cut short keeps the limits it ran under.
                let cut = was.state == SessionState::Waiting || work.cut.is_some() || kept.is_some();
                // Its last turn ended when it did: this one never ran.
                let after = HeldSession { state, chat_turn: chat_turn || (cut && was.chat_turn), ended_ms: was.ended_ms, ..now };
                if state == SessionState::Failed {
                    super::direction::failed_because(&after.session, &r.line);
                    self.held.put(after);
                } else {
                    // No turn ran, so none is done: the refusal says it.
                    self.held.hold(&held.session, after, work);
                }
            }
            drop(st);
            return Decision::Refused(r);
        }
        if kept.is_some() {
            // Told: no later turn says it.
            let _st = self.lock();
            self.held.change(&held.session, &mut |_, w| w.next = w.next.take().filter(|n| Some(n) != kept.as_ref()));
        }
        self.stop_if_ended(&held.session);
        Decision::Sent(SessionRef { message: Some(id), ..session_ref(&held) })
    }

    fn stop(self: &Arc<Self>, request: &Request, session: &str) -> Decision {
        let route = Route::Continue { session: session.into(), act: Act::Stop };
        let held = match self.held_here(request, session, &route) {
            Ok(h) => h,
            Err(d) => return *d,
        };
        // Stopped already: nothing more is done (an undo is idempotent).
        if held.state == SessionState::Ended {
            return Decision::Sent(SessionRef { act: Act::Stop, ..session_ref(&held) });
        }
        if let Err(r) = self.engine.may_steer(request, &held) {
            return Decision::Refused(r);
        }
        let ended = self.end(held);
        self.drain();
        match ended {
            Ok(held) => Decision::Sent(SessionRef { act: Act::Stop, ..session_ref(&held) }),
            Err(r) => Decision::Refused(r),
        }
    }

    /// A turn just handed to the engine, in a session stopped while it was:
    /// that stop was answered `Ended`, so the turn is stopped now.
    fn stop_if_ended(&self, session: &str) {
        let ended = {
            let _st = self.lock();
            self.held.get(session).filter(|h| h.state == SessionState::Ended)
        };
        if let Some(h) = ended
            && let Err(r) = self.engine.stop(&h)
        {
            // Its turn runs on: held as running again, so `status` says so.
            let _st = self.lock();
            if self.held.get(session).is_some_and(|now| now.state == SessionState::Ended) {
                self.held.put(HeldSession { state: SessionState::Running, ..h.clone() });
            }
            eprintln!("gruntas: the session {:?}, stopped as a turn began, could not be stopped: {}", h.title, r.line);
        }
    }

    /// `held` stopped and held as ended, its worktree and branch kept. One
    /// still waiting, or being begun, has nothing running to stop yet: the
    /// begin stops it once the engine answers (`begin`). Held as ended
    /// before the engine is asked, so a turn handed to it meanwhile is
    /// stopped too (`stop_if_ended`); a stop the engine could not carry out
    /// puts the record back and is refused; a turn that ended meanwhile,
    /// passed over as the record read ended, is then taken up.
    fn end(self: &Arc<Self>, held: HeldSession) -> Result<HeldSession, Refusal> {
        let mut st = self.lock();
        let held = self.current(&st, &held.session).unwrap_or(held);
        let waiting = matches!(held.state, SessionState::Queued | SessionState::Cloning) || st.beginning.contains(&held.session);
        let queued = st.queue.iter().position(|p| p.held_as == held.session).and_then(|i| st.queue.remove(i));
        let unread = st.inbox.remove(&held.session);
        let chat_running = st.chat_running.remove(&held.session);
        let ended = HeldSession { state: SessionState::Ended, chat_turn: false, ..held.clone() };
        let work = self.held.work(&held.session);
        self.held.put(ended.clone());
        self.held.change(&held.session, &mut |_, w| w.clear());
        if waiting || held.state == SessionState::Failed {
            return Ok(ended);
        }
        st.stopping.insert(held.session.clone(), None);
        drop(st);
        let stopped = self.engine.stop(&held);
        let mut st = self.lock();
        let turn_over = st.stopping.remove(&held.session).flatten();
        let Err(r) = stopped else { return Ok(ended) };
        if self.held.get(&held.session).is_some_and(|h| h.state == SessionState::Ended) {
            self.held.hold(&held.session, held.clone(), work);
            st.queue.extend(queued);
            if let Some(q) = unread {
                st.inbox.insert(held.session.clone(), q);
            }
            if chat_running {
                st.chat_running.insert(held.session.clone());
            }
            drop(st);
            if let Some(how) = turn_over {
                self.turn_ended(&held.session, how);
            }
        }
        Err(r)
    }

    fn withdraw(&self, request: &Request, session: &str, message: &str) -> Decision {
        let route = Route::Withdraw { session: session.into(), message: message.into() };
        let held = match self.held_here(request, session, &route) {
            Ok(h) => h,
            Err(d) => return *d,
        };
        // A continue-type act: held to the steer setting as a message is.
        if let Err(r) = self.engine.may_steer(request, &held) {
            return Decision::Refused(r);
        }
        let mut st = self.lock();
        let held = self.current(&st, &held.session).unwrap_or(held);
        let q = st.inbox.entry(held.session.clone()).or_default();
        let taken = q.iter().position(|m| m.id == message).and_then(|i| q.remove(i));
        // Idle behind a turn that failed, with no chat-held message left to
        // read: no turn's end comes to clear its mark (`chat_turn`).
        if !q.iter().any(|m| m.chat)
            && self.held.work(&held.session).next.is_none()
            && let Some(h) = self.held.get(&held.session).filter(|h| h.state == SessionState::Idle && h.chat_turn)
        {
            self.held.put(HeldSession { chat_turn: false, ..h });
        }
        Decision::Sent(SessionRef { act: Act::Withdraw, message: taken.map(|m| m.id), ..session_ref(&held) })
    }

    fn stop_all(self: &Arc<Self>, request: &Request) -> Decision {
        // A local request naming an origin session this machine does not
        // hold stops nothing, here or elsewhere.
        if !request.remote
            && let Some(Origin::Session { session }) = &request.origin
            && self.held.get(&self.resolve(session)).is_none()
        {
            return Decision::Refused(no_session());
        }
        // The person's own sessions here are left running, and counted:
        // read before any is stopped, which their slots still count.
        let mut all = StoppedAll { left_running: self.engine.others_running(), ..StoppedAll::default() };
        for held in self.held.list() {
            if held.state == SessionState::Ended {
                continue;
            }
            // One the steer setting keeps, or whose stop failed, is counted.
            if self.engine.may_steer(request, &held).is_err() {
                all.not_stopped += 1;
                continue;
            }
            match self.end(held) {
                Ok(h) => all.stopped.push(SessionRef { act: Act::Stop, ..session_ref(&h) }),
                Err(_) => all.not_stopped += 1,
            }
        }
        if self.may_leave(request) {
            let elsewhere = self.place.stop_all_elsewhere(&outbound(request));
            all.stopped.extend(elsewhere.stopped);
            all.left_running += elsewhere.left_running;
            all.not_stopped += elsewhere.not_stopped;
            all.unreached.extend(elsewhere.unreached);
        }
        self.drain();
        Decision::StoppedAll(all)
    }

    /// `session`'s turn ended: its next unread message runs as the next
    /// turn, or, with none, it is idle and its chat-turn mark cleared. One
    /// that failed or crashed keeps what it has not read unread: the next
    /// message's Done would say its work was finished. Failed, it is idle
    /// all the same, and the next message continues it; crashed, it is held
    /// as failed. A message that could not be delivered is kept unread, and
    /// the session held as failed, its fix attach (`failure::crashed`).
    ///
    /// Cut short by a daemon that is going, or by going quiet, it is no end
    /// (the module docs, "Work survives"); one gruntas had taken up again
    /// that breaks is given up on.
    fn turn_ended(self: &Arc<Self>, session: &str, how: TurnOver) {
        let session = self.resolve(session);
        let mut st = self.lock();
        if let Some(over) = st.resuming.get_mut(&session) {
            *over = Some(how);
            return;
        }
        let Some(mut held) = self.held.get(&session) else {
            st.early.insert(session, how);
            return;
        };
        if matches!(held.state, SessionState::Ended | SessionState::Failed) {
            if let Some(over) = st.stopping.get_mut(&session) {
                *over = Some(how);
            }
            return;
        }
        st.chat_running.remove(&session);
        let work = self.held.work(&session);
        let broke = match &how {
            TurnOver::Failed(why) | TurnOver::Crashed(why) if work.resumed.is_some() => {
                self.give_up(&mut st, &session, why);
                drop(st);
                self.drain();
                return;
            }
            TurnOver::Failed(why) => Some((End::Failed, SessionState::Idle, why.clone())),
            TurnOver::Crashed(why) => Some((End::Crashed, SessionState::Failed, why.clone())),
            TurnOver::DaemonWent => {
                self.left(&mut st, &session, None);
                return;
            }
            TurnOver::Hung => {
                self.held.change(&session, &mut |h, w| (h.state, w.cut) = (SessionState::Idle, Some(Cut::Hang)));
                drop(st);
                self.resume(&session);
                self.drain();
                return;
            }
            TurnOver::Done | TurnOver::Stopped => None,
        };
        // Its turn ended: nothing of it is left to take up.
        self.held.change(&session, &mut |_, w| w.clear());
        if let Some((end, state, why)) = broke {
            held.state = state;
            held.chat_turn = st.inbox.get(&session).is_some_and(|q| q.iter().any(|m| m.chat));
            self.held.put_ended(held, end, Some(why));
            drop(st);
            self.drain();
            return;
        }
        let Some(next) = st.inbox.get_mut(&session).and_then(VecDeque::pop_front) else {
            held.state = SessionState::Idle;
            held.chat_turn = false;
            self.held.put_ended(held, if how == TurnOver::Stopped { End::Stopped } else { End::Done }, None);
            drop(st);
            self.drain();
            return;
        };
        // Claimed as running under the lock, then run with it let go.
        if next.chat {
            st.chat_running.insert(session.clone());
        }
        held.state = SessionState::Running;
        held.chat_turn = next.chat || st.inbox.get(&session).is_some_and(|q| q.iter().any(|m| m.chat));
        self.held.put(held.clone());
        drop(st);
        if let Err(r) = self.engine.deliver(&held, &next.text, next.chat, self.events(&held.title)) {
            eprintln!("gruntas: a message to the session {:?} was not delivered: {}", held.title, r.line);
            let mut st = self.lock();
            st.chat_running.remove(&session);
            let text = next.text.clone();
            st.inbox.entry(session.clone()).or_default().push_front(next);
            if let Some(h) = self.held.get(&session).filter(|h| h.state == SessionState::Running) {
                if super::start_engine::daemon_went(&r) {
                    self.left(&mut st, &session, Some(text));
                } else {
                    super::direction::failed_because(&h.session, &r.line);
                    self.held.put(HeldSession { state: SessionState::Failed, ..h });
                }
            }
            return;
        }
        self.stop_if_ended(&session);
    }

    /// `session`'s turn cut short by this daemon, which is going: written as
    /// the next one takes it up, waiting on the person when it asked them
    /// something, else idle; `next` a message no turn had read yet, which is
    /// what it then says.
    fn left(&self, st: &mut State, session: &str, next: Option<String>) {
        st.left.insert(session.to_string());
        let asks = self.hold.open(session).is_some();
        self.held.change(session, &mut |h, w| {
            h.state = if asks { SessionState::Waiting } else { SessionState::Idle };
            w.cut = Some(Cut::Restart);
            w.next = next.clone().or(w.next.take());
        });
    }

    /// What `session` was doing given up on, because of `why`: said once,
    /// with a way to try again, its session taking the next message. What
    /// it was never told (`Work::next`) is kept for that, with its limits.
    fn give_up(&self, st: &mut State, session: &str, why: &str) {
        let chat_turn = st.inbox.get(session).is_some_and(|q| q.iter().any(|m| m.chat));
        self.held.change(session, &mut |h, w| {
            let next = w.next.take();
            (h.state, h.chat_turn) = (SessionState::Idle, chat_turn || (next.is_some() && h.chat_turn));
            w.clear();
            (w.next, w.gave_up) = (next, true);
        });
        if let Some(h) = self.held.get(session) {
            self.held.tell(&h, End::GaveUp, Some(super::direction::reason(why)));
        }
    }

    /// `StartPath::take_up`.
    fn take_up(self: &Arc<Self>) {
        let mut all = self.held.list();
        all.sort_by_key(|h| h.started_ms);
        for h in all {
            let work = self.held.work(&h.session);
            if let Some(was) = h.accepted_as.clone() {
                self.lock().alias.insert(was, h.session.clone());
            }
            match h.state {
                SessionState::Queued => self.queue_again(&h, work),
                SessionState::Idle | SessionState::Waiting if work.cut.is_some() || h.state == SessionState::Waiting => {
                    let asks = work.next.is_none().then(|| self.hold.open(&h.session)).flatten();
                    match asks {
                        // Said once: one that waited already before the
                        // daemon went was told then.
                        Some(question) if work.cut.is_some() => {
                            self.held.change(&h.session, &mut |h, w| (h.state, w.cut) = (SessionState::Waiting, None));
                            self.held.tell(&HeldSession { state: SessionState::Waiting, ..h }, End::Resumed, Some(format!("gruntas restarted, and it goes on once you answer: {question}")));
                        }
                        Some(_) => {}
                        // Its question went meanwhile: nothing to wait for.
                        None if h.state == SessionState::Waiting => self.held.change(&h.session, &mut |h, w| (h.state, w.cut) = (SessionState::Idle, w.cut.or(Some(Cut::Restart)))),
                        None => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// `held`, a start the daemon before this one had not begun, queued
    /// here. One it was beginning is said to start again, once; cut short by
    /// a crash the second time, it is given up on.
    fn queue_again(&self, held: &HeldSession, work: Work) {
        let Some(plan) = work.start.clone() else { return };
        {
            // One accepted since this daemon started is in hand already.
            let st = self.lock();
            if st.beginning.contains(&plan.held_as) || st.queue.iter().any(|p| p.held_as == plan.held_as) {
                return;
            }
        }
        if let Some(cut) = work.cut {
            if cut != Cut::Restart && work.spent() {
                self.held.change(&held.session, &mut |h, w| (h.state, w.cut, w.resumed) = (SessionState::Failed, None, None));
                self.held.tell(held, End::GaveUp, Some("gruntas stopped unexpectedly again as it started".into()));
                return;
            }
            self.held.change(&held.session, &mut |_, w| (w.resumed, w.cut) = (if work.spent() { w.resumed } else { Some(cut) }, None));
            self.held.tell(held, End::Resumed, Some("gruntas restarted as it began, so it starts again".into()));
        }
        self.lock().queue.push_back(plan);
    }

    /// A start given up on queued again, on the person's word.
    fn start_again(self: &Arc<Self>, held: &HeldSession) -> Decision {
        let Some(plan) = self.held.work(&held.session).start else { return Decision::Refused(no_session()) };
        {
            let mut st = self.lock();
            let mut queued = false;
            self.held.change(&held.session, &mut |h, _| {
                queued = h.state == SessionState::Failed;
                h.state = SessionState::Queued;
            });
            if queued {
                st.queue.push_back(plan);
            }
        }
        self.drain();
        self.watch_queue();
        let now = self.held.get(&self.resolve(&held.session)).unwrap_or_else(|| held.clone());
        let notice = (now.state == SessionState::Queued).then(|| failure::queued(&now.machine));
        Decision::Started(SessionRef { notice, ..session_ref(&now) })
    }

    /// `session`'s turn that was cut short (`Work::cut`) taken up again, in
    /// its worktree, under the limits it had; or given up on, when it was
    /// already once. Nothing for any other session: one the person stopped
    /// has none.
    fn resume(self: &Arc<Self>, session: &str) {
        let (held, text, why) = {
            let mut st = self.lock();
            let work = self.held.work(session);
            let Some(cut) = work.cut else { return };
            if self.held.get(session).is_none_or(|h| h.state != SessionState::Idle) {
                return;
            }
            if cut != Cut::Restart && work.spent() {
                return self.give_up(&mut st, session, given_up(cut));
            }
            // Written before it runs: a crash from here on finds it taken
            // up already.
            self.held.change(session, &mut |h, w| {
                h.state = SessionState::Running;
                (w.resumed, w.cut) = (if work.spent() { work.resumed } else { Some(cut) }, None);
            });
            let Some(held) = self.held.get(session) else { return };
            if confined(&held) {
                st.chat_running.insert(session.to_string());
            }
            st.resuming.insert(session.to_string(), None);
            (held, work.next.unwrap_or_else(|| GO_ON.to_string()), taken_up(cut))
        };
        if self.run_again(&held, &text) {
            self.held.tell(&held, End::Resumed, Some(why.to_string()));
        }
        let over = self.lock().resuming.remove(session).flatten();
        if let Some(how) = over {
            self.turn_ended(session, how);
        }
    }

    /// `text` run as `held`'s next turn, its record written as running it
    /// already: whether it runs. One that cannot start is given up on; one a
    /// going daemon refuses is left to the next, as it was.
    fn run_again(self: &Arc<Self>, held: &HeldSession, text: &str) -> bool {
        let session = held.session.as_str();
        let ran = self.engine.deliver(held, text, confined(held), self.events(&held.title));
        let mut st = self.lock();
        let running = self.held.get(session).is_some_and(|h| h.state == SessionState::Running);
        match ran {
            Ok(()) => {
                self.held.change(session, &mut |_, w| w.next = None);
                drop(st);
                self.stop_if_ended(session);
                running
            }
            Err(r) => {
                st.chat_running.remove(session);
                eprintln!("gruntas: the session {:?} was not taken up again: {}", held.title, r.line);
                if running && super::start_engine::daemon_went(&r) {
                    self.left(&mut st, session, (text != GO_ON).then(|| text.to_string()));
                } else if running {
                    self.give_up(&mut st, session, &r.line);
                }
                false
            }
        }
    }

    /// `StartPath::answered`.
    fn answered(self: &Arc<Self>, session: &str, text: &str) -> bool {
        let mut st = self.lock();
        let session = st.alias.get(session).cloned().unwrap_or_else(|| session.to_string());
        let Some(held) = self.held.get(&session) else { return true };
        if st.went {
            return false;
        }
        match held.state {
            SessionState::Waiting => {
                // Written with the answer before it runs, and taken from the
                // hold by that: a crash from here on says it, once.
                self.held.change(&session, &mut |h, w| {
                    h.state = SessionState::Running;
                    (w.cut, w.resumed, w.next) = (None, Some(Cut::Restart), Some(text.to_string()));
                });
                if confined(&held) {
                    st.chat_running.insert(session.clone());
                }
                drop(st);
                self.run_again(&held, text);
                true
            }
            SessionState::Running => {
                let chat = confined(&held);
                st.inbox.entry(session).or_default().push_back(Message { id: gruntas_store::new_id(), text: text.to_string(), chat });
                true
            }
            _ => true,
        }
    }
}

/// A fake engine and a fake Placer, for the start path's tests and the
/// units that build on it (U11's local path).
pub mod fakes {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Events that tell nothing: for an engine asked outside a start path.
    pub fn events_for_test() -> Events {
        Events { inner: Weak::new(), title: String::new() }
    }

    /// Where a fake begin waits for the test to let it go on.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GateAt {
        /// Before it is ready: its worktree made, nothing run.
        BeforeReady,
        /// Its first turn started, before the engine answers.
        AfterTurn,
    }

    /// A gate a fake begin waits at, the test opening it.
    pub struct Gate {
        pub at: GateAt,
        /// Set once a begin waits at it.
        pub reached: AtomicBool,
        open: Mutex<bool>,
        cv: std::sync::Condvar,
    }

    impl Gate {
        pub fn new(at: GateAt) -> Arc<Gate> {
            Arc::new(Gate { at, reached: AtomicBool::new(false), open: Mutex::new(false), cv: std::sync::Condvar::new() })
        }
        pub fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.cv.notify_all();
        }
        fn wait(&self) {
            self.reached.store(true, Ordering::SeqCst);
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.cv.wait(open).unwrap();
            }
        }
    }

    /// One machine, `studio`, with `room` free slots: begins a session with
    /// a fresh worktree and branch, asks the person a question when the
    /// sentence says "ask", and keeps every turn it ran.
    pub struct FakeEngine {
        pub room: AtomicUsize,
        /// Each turn run: the session, its text, and its rollover and
        /// profile as the record held them.
        pub turns: Mutex<Vec<(String, String, bool, Profile)>>,
        pub begun: Mutex<Vec<Plan>>,
        pub stopped: Mutex<Vec<String>>,
        /// The steer setting's answer.
        pub steer: Mutex<Option<Refusal>>,
        /// Whether this machine has an OS sandbox.
        pub sandbox: bool,
        /// The sessions a start or a turn ran in inside the sandbox.
        pub confined: Mutex<Vec<String>>,
        /// The record each begin found as its first turn ran (`Events::held`).
        pub held_at_turn: Mutex<Vec<Option<HeldSession>>>,
        /// Where a begin waits for the test, if anywhere.
        pub gate: Option<Arc<Gate>>,
        /// What `can_run` answers.
        pub cannot: Option<Refusal>,
        /// The person's own sessions running here.
        pub others: u32,
        /// Every begin fails, once past `gate`.
        pub fail_begin: AtomicBool,
        /// Every turn it is handed fails to start.
        pub fail_deliver: AtomicBool,
        /// The daemon is going: every start and turn it is handed is refused
        /// for it.
        pub going: AtomicBool,
        /// Where a turn it is handed waits, before it starts, for the test.
        pub deliver_gate: Option<Arc<Gate>>,
        /// The sessions with a turn running now: a stop ends it.
        pub running: Mutex<HashSet<String>>,
        /// Every stop it is asked for fails.
        pub fail_stop: AtomicBool,
        /// A failing stop's turn ends meanwhile, so, told to these events.
        pub turn_ends_in_stop: Mutex<Option<(Events, TurnOver)>>,
    }

    impl FakeEngine {
        pub fn new(room: usize) -> FakeEngine {
            FakeEngine { room: AtomicUsize::new(room), turns: Mutex::new(Vec::new()), begun: Mutex::new(Vec::new()), stopped: Mutex::new(Vec::new()), steer: Mutex::new(None), sandbox: true, confined: Mutex::new(Vec::new()), held_at_turn: Mutex::new(Vec::new()), gate: None, cannot: None, others: 0, fail_begin: AtomicBool::new(false), fail_deliver: AtomicBool::new(false), going: AtomicBool::new(false), deliver_gate: None, running: Mutex::new(HashSet::new()), fail_stop: AtomicBool::new(false), turn_ends_in_stop: Mutex::new(None) }
        }
    }

    /// What a daemon that is going answers.
    fn stopping() -> Refusal {
        Refusal { code: "host_stopping".into(), line: "the gruntas server is exiting. Send it again, and the next server runs it".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } }
    }

    impl Engine for FakeEngine {
        fn machine(&self) -> String {
            "studio".into()
        }
        fn has_room(&self, placed: usize) -> bool {
            self.room.load(Ordering::SeqCst) > placed
        }
        fn others_running(&self) -> u32 {
            self.others
        }
        fn harness(&self, asked: Option<Harness>) -> Harness {
            asked.unwrap_or(Harness::Claude)
        }
        fn can_run(&self, _harness: Harness) -> Result<(), Refusal> {
            self.cannot.clone().map_or(Ok(()), Err)
        }
        fn sandbox(&self) -> bool {
            self.sandbox
        }
        fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal> {
            let session = gruntas_store::new_id();
            let hex = session[session.len() - 8..].to_string();
            let (worktree, branch) = (format!("/home/someone/.gruntas/worktrees/{}/{hex}", plan.project), format!("gruntas/{hex}"));
            if let Some(g) = self.gate.as_ref().filter(|g| g.at == GateAt::BeforeReady) {
                g.wait();
            }
            if self.fail_begin.load(Ordering::SeqCst) {
                return Err(Refusal { code: "not_started".into(), line: "The turn did not start".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } });
            }
            if !events.ready(&plan.held_as, &worktree, &branch) {
                return Err(stopped_before());
            }
            if self.going.load(Ordering::SeqCst) {
                return Err(stopping());
            }
            // The first turn runs: what a check its calls make would find.
            self.held_at_turn.lock().unwrap().push(events.held(&plan.held_as));
            self.begun.lock().unwrap().push(plan.clone());
            if plan.confined() && self.sandbox {
                self.confined.lock().unwrap().push(session.clone());
            }
            if plan.sentence.contains("ask") {
                let q = gruntas_client::protocol::Question { id: "q1".into(), header: String::new(), question: "Which way?".into(), options: vec![], multi_select: false, secret: false };
                events.asked(&session, "r1", q);
            }
            if let Some(g) = self.gate.as_ref().filter(|g| g.at == GateAt::AfterTurn) {
                g.wait();
            }
            // Its slot is counted as the daemon counts one: once its turn
            // runs, after the engine has begun it, never as it is asked.
            self.room.fetch_sub(1, Ordering::SeqCst);
            Ok(Begun { session, worktree, branch })
        }
        fn deliver(&self, held: &HeldSession, text: &str, confined: bool, _events: Events) -> Result<(), Refusal> {
            if confined && !self.sandbox {
                return Err(no_sandbox());
            }
            if let Some(g) = &self.deliver_gate {
                g.wait();
            }
            if self.going.load(Ordering::SeqCst) {
                return Err(stopping());
            }
            if self.fail_deliver.load(Ordering::SeqCst) {
                return Err(Refusal { code: "not_started".into(), line: "The turn did not start".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } });
            }
            if confined {
                self.confined.lock().unwrap().push(held.session.clone());
            }
            self.running.lock().unwrap().insert(held.session.clone());
            self.turns.lock().unwrap().push((held.session.clone(), text.into(), held.rollover, held.profile));
            Ok(())
        }
        fn stop(&self, held: &HeldSession) -> Result<(), Refusal> {
            if self.fail_stop.load(Ordering::SeqCst) {
                if let Some((events, how)) = self.turn_ends_in_stop.lock().unwrap().take() {
                    self.running.lock().unwrap().remove(&held.session);
                    events.turn_ended(&held.session, how);
                }
                return Err(Refusal { code: "host_unavailable".into(), line: "gruntas is not running in the background here".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } });
            }
            self.room.fetch_add(1, Ordering::SeqCst);
            self.running.lock().unwrap().remove(&held.session);
            self.stopped.lock().unwrap().push(held.session.clone());
            Ok(())
        }
        fn may_steer(&self, _request: &Request, _held: &HeldSession) -> Result<(), Refusal> {
            self.steer.lock().unwrap().clone().map_or(Ok(()), Err)
        }
    }

    /// The Placer, answering `placement` to every start, and keeping what it
    /// was asked to send elsewhere.
    pub struct FakePlace {
        pub placement: Mutex<Placement>,
        /// What `place` was asked: the project, and whether it may leave.
        pub asked: Mutex<Vec<(String, bool)>>,
        pub forwarded: Mutex<Vec<(String, Route)>>,
        /// The attendance each request forwarded carried.
        pub attendance: Mutex<Vec<Option<gruntas_client::protocol::Attendance>>>,
        pub holder: Option<String>,
        /// A machine that answers every route `no_session`.
        pub gone: Option<String>,
    }

    impl FakePlace {
        pub fn new(placement: Placement) -> FakePlace {
            FakePlace { placement: Mutex::new(placement), asked: Mutex::new(Vec::new()), forwarded: Mutex::new(Vec::new()), attendance: Mutex::new(Vec::new()), holder: None, gone: None }
        }
    }

    impl Place for FakePlace {
        fn place(&self, project: &str, may_leave: bool) -> Placement {
            self.asked.lock().unwrap().push((project.into(), may_leave));
            match self.placement.lock().unwrap().clone() {
                Placement::There(_) if !may_leave => Placement::Here,
                p => p,
            }
        }
        fn forward(&self, machine: &str, request: &Request, route: &Route) -> Decision {
            self.forwarded.lock().unwrap().push((machine.into(), route.clone()));
            self.attendance.lock().unwrap().push(request.attendance);
            if self.gone.as_deref() == Some(machine) && !matches!(route, Route::Start { .. }) {
                return Decision::Refused(no_session());
            }
            Decision::Started(SessionRef { machine: Some(machine.into()), ..gruntas_client::direction::fake::session_ref() })
        }
        fn holder(&self, _session: &str) -> Option<String> {
            self.holder.clone()
        }
        fn stop_all_elsewhere(&self, _request: &Request) -> StoppedAll {
            StoppedAll { left_running: 2, ..StoppedAll::default() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::{FakeEngine, FakePlace};
    use super::*;
    use gruntas_client::direction::failure::Failure;
    use gruntas_client::direction::fake::{self, FakeHeld, FakeHold, FakePolicy, OTHER, SESSION};

    struct World {
        path: StartPath,
        engine: Arc<FakeEngine>,
        place: Arc<FakePlace>,
        held: Arc<FakeHeld>,
        hold: Arc<FakeHold>,
        policy: Arc<FakePolicy>,
    }

    fn world(policy: FakePolicy, held: FakeHeld, room: usize, placement: Placement) -> World {
        world_with(policy, held, room, placement, |_| {})
    }

    /// `world`, its engine set up by `f` first.
    fn world_with(policy: FakePolicy, held: FakeHeld, room: usize, placement: Placement, f: impl FnOnce(&mut FakeEngine)) -> World {
        let mut engine = FakeEngine::new(room);
        f(&mut engine);
        let (engine, place, held, hold, policy) = (Arc::new(engine), Arc::new(FakePlace::new(placement)), Arc::new(held), Arc::new(FakeHold::default()), Arc::new(policy));
        let path = StartPath::new(policy.clone(), hold.clone(), held.clone(), engine.clone(), place.clone());
        World { path, engine, place, held, hold, policy }
    }

    /// One machine, here: room or queued.
    fn here(policy: FakePolicy, held: FakeHeld, room: usize) -> World {
        world(policy, held, room, if room > 0 { Placement::Here } else { Placement::Queued })
    }

    fn start_in(project: &str, title: &str) -> Route {
        Route::Start { project: project.into(), title: title.into(), harness: None }
    }

    fn with(sentence: &str, entrance: Entrance, f: impl FnOnce(&mut Request)) -> Request {
        let mut r = Request::new(sentence, entrance);
        f(&mut r);
        r
    }

    fn held(session: &str, title: &str, started_by: StartedBy, profile: Profile) -> HeldSession {
        HeldSession { session: session.into(), title: title.into(), started_by, profile, ..fake::held_session() }
    }

    // ---- U01's pending U03 tests, un-pended (assertions as U01 wrote them) ----

    #[test]
    fn u03_the_start_path_asks_the_policy_and_refuses_on_its_word() {
        let w = here(FakePolicy::refuse(Failure::NotOptedIn), FakeHeld::default(), 1);
        let mut req = Request::new("fix the login test", Entrance::Chat);
        req.origin = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
        let d = w.path.start(&req, &start_in("gruntas", "Fix the login test"));
        assert_eq!(d, Decision::Refused(failure::example(Failure::NotOptedIn)));
        let asked = w.policy.asked.lock().unwrap();
        assert_eq!((asked[0].turn, asked[0].entrance, asked[0].origin.clone()), (Turn::Start, Entrance::Chat, req.origin.clone()));
        assert!(asked[0].from_here, "a local request: from_here = !remote");
        assert!(w.engine.begun.lock().unwrap().is_empty(), "nothing begun");
    }

    /// A start path under the real policy, its project authorized here,
    /// with one start left today; and its day's count, its limit in force.
    fn counting(placement: Placement, f: impl FnOnce(&mut FakeEngine)) -> (StartPath, Arc<FakeEngine>, Arc<FakeHeld>, std::path::PathBuf) {
        use crate::start_settings::Count;
        use gruntas_client::direction::policy::{OptIn, Policy};
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let home = std::env::temp_dir().join(format!("gruntas-start-counts-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"chatStarts": 1}"#).unwrap();
        let mut engine = FakeEngine::new(1);
        f(&mut engine);
        let (engine, held) = (Arc::new(engine), Arc::new(FakeHeld::default()));
        let h = held.clone();
        let policy = Policy { held: Box::new(move |s| h.get(s)), opted_in: Box::new(|_| OptIn::Yes), sandboxed: true, starts: Box::new(Count::on(&home, || "2026-12-29".into())) };
        let path = StartPath::new(Arc::new(policy), Arc::new(FakeHold::default()), held.clone(), engine.clone(), Arc::new(FakePlace::new(placement)));
        (path, engine, held, home)
    }

    fn from_chat(sentence: &str, message: i64) -> Request {
        with(sentence, Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message }))
    }

    fn at_limit(d: &Decision) -> bool {
        matches!(d, Decision::Refused(r) if *r == failure::at_cap(1, ""))
    }

    /// OC14: a start that ran nothing (its turn did not start, or the
    /// sandbox was gone) and is tried again is one start of the day's; once
    /// it runs, the same message starts no second one, counted or not.
    #[test]
    fn oc14_a_start_tried_again_is_counted_once() {
        let (path, engine, held, home) = counting(Placement::Here, |e| e.fail_begin = true.into());
        let (seven, fix) = (from_chat("fix it in gruntas", 7), start_in("gruntas", "Fix it"));
        for _ in 0..2 {
            assert!(matches!(path.start(&seven, &fix), Decision::Refused(r) if r.code == "not_started"));
        }
        assert!(at_limit(&path.start(&from_chat("fix it in gruntas", 8), &fix)), "another message's is another start");
        engine.fail_begin.store(false, std::sync::atomic::Ordering::SeqCst);
        let Decision::Started(s) = path.start(&seven, &fix) else { panic!("tried again, it runs") };
        assert!(matches!(path.start(&seven, &fix), Decision::Started(again) if again.session == s.session), "asked again while it runs: itself");
        path.turn_ended(&s.session);
        assert!(at_limit(&path.start(&seven, &fix)), "a second session of the same message is one more start");
        assert_eq!((engine.begun.lock().unwrap().len(), held.list().len()), (1, 1));
        let _ = std::fs::remove_dir_all(&home);

        // The sandbox gone since the policy looked.
        let (path, _, _, home) = counting(Placement::Here, |e| e.sandbox = false);
        for _ in 0..2 {
            assert_eq!(path.start(&seven, &fix), Decision::Refused(no_sandbox()));
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC14: a queued start is counted as it is accepted, never again as it
    /// begins; asked again while it waits, it is that start.
    #[test]
    fn oc14_a_queued_start_asked_again_is_the_one_queued() {
        let (path, engine, held, home) = counting(Placement::Queued, |e| e.room = 0.into());
        let (seven, fix) = (from_chat("fix it in gruntas", 7), start_in("gruntas", "Fix it"));
        let Decision::Started(first) = path.start(&seven, &fix) else { panic!("queued") };
        let Decision::Started(again) = path.start(&seven, &fix) else { panic!("asked again") };
        assert_eq!((again.session, again.state, again.notice.and_then(|n| n.failure())), (first.session, SessionState::Queued, Some(Failure::Queued)));
        assert_eq!(held.list().len(), 1);
        engine.room.store(1, std::sync::atomic::Ordering::SeqCst);
        path.drain();
        assert_eq!(engine.begun.lock().unwrap().len(), 1, "begun, at the limit it was counted in");
        assert!(at_limit(&path.start(&from_chat("fix it in gruntas", 8), &fix)));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// OC14: a chat start that can't be counted is refused, and nothing of
    /// it is held; a terminal's needs no count.
    #[test]
    fn oc14_a_start_that_can_t_be_counted_is_refused() {
        let (path, engine, held, home) = counting(Placement::Here, |_| {});
        std::fs::write(home.join(crate::start_settings::COUNT_FILE), "nope").unwrap();
        let fix = start_in("gruntas", "Fix it");
        assert_eq!(path.start(&from_chat("fix it in gruntas", 7), &fix), Decision::Refused(gruntas_client::direction::policy::uncounted()));
        assert!(engine.begun.lock().unwrap().is_empty() && held.list().is_empty());
        assert!(matches!(path.start(&Request::new("fix it in gruntas", Entrance::Terminal), &fix), Decision::Started(_)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn u03_a_remote_request_reaches_the_policy_as_not_from_here() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1);
        let req = with("fix the login test", Entrance::Mcp, |q| {
            q.origin = Some(Origin::Session { session: OTHER.into() });
            q.remote = true;
        });
        w.path.start(&req, &start_in("gruntas", "Fix the login test"));
        let asked = w.policy.asked.lock().unwrap();
        assert!(!asked[0].from_here, "another machine's direct, origin unheld here");
        assert_eq!(asked[0].started_by, StartedBy::Agent, "re-derived here from the entrance and origin the sender let through");
    }

    #[test]
    fn u03_a_message_has_an_id_and_its_withdrawal_takes_back_only_it() {
        // A queued session (no room) reads nothing yet.
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 0);
        let (start, store) = (&w.path, &w.held);
        let Decision::Started(s) = start.start(&Request::new("fix it in gruntas", Entrance::Terminal), &start_in("gruntas", "Fix it")) else { panic!("started") };
        let send = |text: &str| match start.start(&Request::new(text, Entrance::Chat), &Route::Continue { session: s.session.clone(), act: Act::Message }) {
            Decision::Sent(r) => r.message.expect("a sent message always carries its id"),
            d => panic!("{d:?}"),
        };
        let (first, second) = (send("use cents"), send("and round down"));
        assert_ne!(first, second);
        let withdraw = Route::Withdraw { session: s.session.clone(), message: first.clone() };
        assert!(matches!(start.start(&Request::new("use cents", Entrance::Chat), &withdraw), Decision::Sent(r) if r.act == Act::Withdraw && r.message.as_deref() == Some(first.as_str())));
        assert_eq!(start.unread(&s.session), std::slice::from_ref(&second), "only that one message, the session untouched");
        // Idempotent: again, nothing more is done.
        assert!(matches!(start.start(&Request::new("use cents", Entrance::Chat), &withdraw), Decision::Sent(r) if r.act == Act::Withdraw && r.message.is_none()), "nothing withdrawn: no id");
        assert_eq!(start.unread(&s.session), [second]);
        assert_ne!(store.get(&s.session).map(|h| h.state), Some(SessionState::Ended));
    }

    #[test]
    fn u03_a_start_is_held_with_its_origin_and_its_question_goes_to_the_hold() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1);
        let mut req = Request::new("ask me something in gruntas", Entrance::Mcp);
        req.origin = Some(Origin::Session { session: OTHER.into() });
        let Decision::Started(s) = w.path.start(&req, &start_in("gruntas", "Ask me something")) else { panic!("started") };
        assert_eq!(s.state, SessionState::Running);
        let h = w.held.get(&s.session).expect("held");
        assert_eq!((h.title.as_str(), h.origin.clone(), h.started_by), ("Ask me something", req.origin.clone(), StartedBy::Agent));
        assert!(!h.worktree.is_empty() && !h.branch.is_empty() && !h.machine.is_empty());
        assert_eq!(w.hold.held.lock().unwrap().len(), 1, "the start path holds no question itself");
        assert_eq!(w.hold.held.lock().unwrap()[0].title, "Ask me something");
        // A start the policy holds to a chat's limits is held as chat-started,
        // whoever asked for it.
        let c = here(FakePolicy::allow(Profile::Chat), FakeHeld::default(), 1);
        let Decision::Started(s) = c.path.start(&req, &start_in("gruntas", "Ask me something")) else { panic!("started") };
        let h = c.held.get(&s.session).expect("held");
        assert_eq!((h.started_by, h.profile), (StartedBy::Chat, Profile::Chat));
    }

    #[test]
    fn u03_a_chat_turn_is_marked_on_the_record_never_in_its_profile() {
        // A chat's message to a terminal-started session: the policy holds the
        // turn to a chat's limits, and the starter marks it.
        let w = here(FakePolicy::allow(Profile::Chat), FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]), 1);
        let (start, store) = (&w.path, &w.held);
        // U01's fake harness: "has `session` read its next unread message
        // and end that turn". The running turn ends, so the start path hands
        // it the next message; then that message's turn ends.
        let end_turn = |s: &str| {
            start.turn_ended(s);
            if w.held.get(s).is_some_and(|h| h.state == SessionState::Running) {
                start.turn_ended(s);
            }
        };
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        let chat = |text: &str, id: i64| with(text, Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: id }));
        assert!(matches!(start.start(&chat("also bump tokio", 9), &to_it), Decision::Sent(_)));
        let h = store.get(SESSION).expect("held");
        assert!(h.chat_turn, "in a chat turn");
        assert_eq!((h.profile, h.started_by), (Profile::Safe, StartedBy::Terminal), "the session's own profile and starter untouched");
        // A second chat message before the first is read: two outstanding.
        assert!(matches!(start.start(&chat("and serde", 10), &to_it), Decision::Sent(_)));
        end_turn(SESSION);
        assert!(store.get(SESSION).expect("held").chat_turn, "still set while a second chat message is outstanding");
        end_turn(SESSION);
        let h = store.get(SESSION).expect("held");
        assert!(!h.chat_turn, "cleared once idle with every chat-held message read");
        assert_eq!((h.profile, h.started_by), (Profile::Safe, StartedBy::Terminal));
        assert_eq!(h.state, SessionState::Idle);
    }

    #[test]
    fn u03_a_full_machine_queues_and_says_so() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 0);
        let d = w.path.start(&Request::new("fix it in gruntas", Entrance::Terminal), &start_in("gruntas", "Fix it"));
        let Decision::Started(s) = d else { panic!("queued work is accepted (D8): {d:?}") };
        assert_eq!(s.state, SessionState::Queued);
        assert!(s.machine.is_some(), "D19: the machine is named when queued");
        assert_eq!(s.notice.clone().and_then(|n| n.failure()), Some(Failure::Queued));
        assert_eq!(s.notice.unwrap().line, "Queued on studio until a session there ends");
    }

    // ---- D2, D8, D9 ----

    /// D2: a start is held with rollover on, its worktree and branch the
    /// engine made, and the profile the policy answered.
    #[test]
    fn d2_a_start_runs_with_rollover_on_under_the_policys_profile() {
        let w = here(FakePolicy::allow(Profile::SafeAllow), FakeHeld::default(), 1);
        let Decision::Started(s) = w.path.start(&Request::new("fix it in gruntas", Entrance::Terminal), &start_in("gruntas", "Fix it")) else { panic!("started") };
        let plan = w.engine.begun.lock().unwrap()[0].clone();
        assert!(plan.rollover);
        assert_eq!((plan.profile, plan.sentence.as_str(), plan.title.as_str()), (Profile::SafeAllow, "fix it in gruntas", "Fix it"));
        let h = w.held.get(&s.session).unwrap();
        assert!(h.rollover && h.branch.starts_with("gruntas/") && h.worktree.contains("gruntas"));
        assert_eq!((h.profile, h.entrance, h.started_by), (Profile::SafeAllow, Entrance::Terminal, StartedBy::Terminal));
    }

    /// D8: the harness named in the route or the request wins; else the
    /// engine's (the config's).
    #[test]
    fn d8_the_harness_is_the_sentences_or_the_configs() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 3);
        w.path.start(&Request::new("fix it", Entrance::Terminal), &Route::Start { project: "gruntas".into(), title: "Fix it".into(), harness: Some(Harness::Codex) });
        w.path.start(&with("fix it", Entrance::Terminal, |q| q.harness = Some(Harness::Pi)), &start_in("gruntas", "Fix it"));
        w.path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", "Fix it"));
        let harnesses: Vec<Harness> = w.engine.begun.lock().unwrap().iter().map(|p| p.harness).collect();
        assert_eq!(harnesses, [Harness::Codex, Harness::Pi, Harness::Claude]);
    }

    /// D8: placed by project. Another machine's start is sent there and not
    /// judged here; no clone anywhere is the catalog's line; a clone on its
    /// way is accepted, naming the machine.
    #[test]
    fn d8_placed_by_project_sent_there_refused_or_cloning() {
        let w = world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::There("attic".into()));
        let d = w.path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it"));
        assert!(matches!(d, Decision::Started(ref s) if s.machine.as_deref() == Some("attic")), "{d:?}");
        assert_eq!(w.place.forwarded.lock().unwrap()[0].0, "attic");
        assert!(w.policy.asked.lock().unwrap().is_empty(), "the machine that runs it asks its own policy");
        assert_eq!(w.place.asked.lock().unwrap()[0], ("shop".into(), true));

        for (p, f) in [(Placement::NoClone, Failure::NoClone), (Placement::Untrusted, Failure::Untrusted)] {
            let w = world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, p);
            assert!(matches!(w.path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it")), Decision::Refused(r) if r.failure() == Some(f)));
        }

        let w = world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Cloning);
        let Decision::Started(s) = w.path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it")) else { panic!() };
        assert_eq!((s.state, s.machine.as_deref()), (SessionState::Cloning, Some("studio")), "D19: named while cloning");
        // Begun once the clone is there, under the id its harness gave it.
        for _ in 0..200 {
            if w.held.list().iter().any(|h| h.state == SessionState::Running) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(w.held.get(&s.session).is_none() && w.held.list().iter().any(|h| h.state == SessionState::Running && h.project == "shop"));
    }

    /// A local request whose origin session this machine does not hold, or
    /// holds as chat-started, never leaves; a remote one never leaves again.
    #[test]
    fn d13_an_unvouched_origin_never_leaves() {
        let chat_started = FakeHeld::with(vec![held(SESSION, "Chatty", StartedBy::Chat, Profile::Chat)]);
        let w = world(FakePolicy::allow(Profile::Chat), chat_started, 1, Placement::There("attic".into()));
        for origin in [OTHER, SESSION] {
            w.path.start(&with("fix it", Entrance::Mcp, |q| q.origin = Some(Origin::Session { session: origin.into() })), &start_in("shop", "Fix it"));
        }
        w.path.start(&with("fix it", Entrance::Terminal, |q| q.remote = true), &start_in("shop", "Fix it"));
        assert!(w.place.forwarded.lock().unwrap().is_empty());
        assert!(w.place.asked.lock().unwrap().iter().all(|(_, may)| !may));
        // Nor does a message to a session held elsewhere.
        let w = World { ..world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Here) };
        let d = w.path.start(&with("carry on", Entrance::Mcp, |q| q.origin = Some(Origin::Session { session: OTHER.into() })), &Route::Continue { session: SESSION.into(), act: Act::Message });
        assert!(matches!(d, Decision::Refused(_)));
    }

    /// A route to a session another machine holds goes there.
    #[test]
    fn a_route_to_another_machines_session_goes_there() {
        let mut place = FakePlace::new(Placement::Here);
        place.holder = Some("attic".into());
        let place = Arc::new(place);
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), Arc::new(FakeHeld::default()), Arc::new(FakeEngine::new(1)), place.clone());
        path.start(&Request::new("use cents", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Stop });
        assert_eq!(place.forwarded.lock().unwrap()[0], ("attic".into(), Route::Continue { session: SESSION.into(), act: Act::Stop }));
        // Review round 3 (security M1): a request from inside a session held
        // here carries its attendance as it leaves, unattended as every held
        // session runs, whatever its entrance said; one from no session
        // carries none.
        let mut place = FakePlace::new(Placement::Here);
        place.holder = Some("attic".into());
        let place = Arc::new(place);
        let ours = FakeHeld::with(vec![held(OTHER, "Ours", StartedBy::Terminal, Profile::Safe)]);
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), Arc::new(ours), Arc::new(FakeEngine::new(1)), place.clone());
        let to_theirs = Route::Continue { session: SESSION.into(), act: Act::Stop };
        let says_attended = with("stop it", Entrance::Mcp, |q| (q.origin, q.attendance) = (Some(Origin::Session { session: OTHER.into() }), Some(gruntas_client::protocol::Attendance::Attended)));
        path.start(&says_attended, &to_theirs);
        path.start(&Request::new("stop it", Entrance::Terminal), &to_theirs);
        assert_eq!(*place.attendance.lock().unwrap(), [Some(gruntas_client::protocol::Attendance::Unattended), None]);
    }

    /// The starter refuses an act it does not know, and `withdraw` as a
    /// continue: never sent as a message.
    #[test]
    fn an_unknown_act_is_refused_never_sent() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]), 1);
        for act in [Act::Unknown, Act::Withdraw] {
            assert!(matches!(w.path.start(&Request::new("ship", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act }), Decision::Refused(r) if r.code == "unknown_act"));
        }
        assert!(w.engine.turns.lock().unwrap().is_empty());
    }

    /// D9: continuing an idle started session runs its turn under its own
    /// rollover and profile, whatever the message's sender.
    #[test]
    fn d9_continuing_an_idle_session_keeps_its_rollover_and_profile() {
        let idle = HeldSession { state: SessionState::Idle, rollover: true, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::SafeAllow) };
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![idle]), 1);
        assert!(matches!(w.path.start(&Request::new("now the docs", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message }), Decision::Sent(_)));
        assert_eq!(w.engine.turns.lock().unwrap()[0], (SESSION.to_string(), "now the docs".to_string(), true, Profile::SafeAllow));
        let h = w.held.get(SESSION).unwrap();
        assert_eq!((h.state, h.profile, h.rollover), (SessionState::Running, Profile::SafeAllow, true));
        assert_eq!(w.policy.asked.lock().unwrap()[0].turn, Turn::Turn);
    }

    /// The steer setting holds a message and a stop (R-SEC-4).
    #[test]
    fn the_steer_setting_holds_a_message_and_a_stop() {
        let engine = Arc::new(FakeEngine::new(1));
        let held = Arc::new(FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]));
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), held.clone(), engine.clone(), Arc::new(FakePlace::new(Placement::Here)));
        // A message the setting let through, waiting for the running turn.
        let Decision::Sent(sent) = path.start(&Request::new("use cents", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message }) else { panic!() };
        let id = sent.message.unwrap();
        *engine.steer.lock().unwrap() = Some(no_session());
        for act in [Act::Message, Act::Stop] {
            assert!(matches!(path.start(&Request::new("x", Entrance::Mcp), &Route::Continue { session: SESSION.into(), act }), Decision::Refused(_)));
        }
        // A withdrawal is a continue-type act: held to it too (U01).
        let withdraw = Route::Withdraw { session: SESSION.into(), message: id.clone() };
        assert!(matches!(path.start(&Request::new("x", Entrance::Mcp), &withdraw), Decision::Refused(_)));
        assert_eq!(path.unread(SESSION), [id]);
        assert_eq!(held.get(SESSION).unwrap().state, SessionState::Running);
    }

    /// A stop keeps the record, is idempotent, and lets a queued start begin.
    #[test]
    fn d11_a_stop_frees_room_for_the_queued_start() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1);
        let Decision::Started(a) = w.path.start(&Request::new("one", Entrance::Terminal), &start_in("gruntas", "One")) else { panic!() };
        w.place.placement.lock().unwrap().clone_from(&Placement::Queued);
        let Decision::Started(b) = w.path.start(&Request::new("two", Entrance::Terminal), &start_in("gruntas", "Two")) else { panic!() };
        assert_eq!(b.state, SessionState::Queued);
        let stop = Route::Continue { session: a.session.clone(), act: Act::Stop };
        assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(r) if r.act == Act::Stop && r.state == SessionState::Ended));
        assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(r) if r.act == Act::Stop));
        assert_eq!(w.engine.stopped.lock().unwrap().len(), 1, "stopped once");
        assert_eq!(w.engine.begun.lock().unwrap().len(), 2, "the queued one began");
        assert!(w.held.list().iter().any(|h| h.title == "Two" && h.state == SessionState::Running));
        // Its first id still names it.
        assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &Route::Continue { session: b.session.clone(), act: Act::Stop }), Decision::Sent(r) if r.title == "Two" && r.state == SessionState::Ended));
    }

    /// `stop --all` stops every session it holds, and the others' elsewhere.
    #[test]
    fn d11_stop_all_stops_what_gruntas_started() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![held(SESSION, "A", StartedBy::Terminal, Profile::Safe), held(OTHER, "B", StartedBy::Chat, Profile::Chat)]), 1);
        let Decision::StoppedAll(all) = w.path.start(&Request::new("", Entrance::Terminal), &Route::StopAll) else { panic!() };
        assert_eq!((all.stopped.len(), all.left_running), (2, 2));
        assert!(w.held.list().iter().all(|h| h.state == SessionState::Ended));
    }

    // ---- Round 1: what review found ----

    fn chat(text: &str, id: i64) -> Request {
        with(text, Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: id }))
    }

    /// Waits for `done`, up to a second.
    fn until(done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never happened");
    }

    /// U08's seam (its pending `u03_u11_…`): what `Allow(Profile::Chat)`
    /// obliges. Where the sandbox works, a chat start and a chat turn to a
    /// session started at a terminal run confined; where it doesn't, each
    /// is refused `no_sandbox` and nothing runs, is held or is delivered.
    #[test]
    fn u03_u11_a_chat_profile_start_or_turn_runs_inside_the_sandbox_or_is_refused_no_sandbox() {
        let start = start_in("gruntas", "Fix the login test");
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        for sandbox in [true, false] {
            // A session started at a terminal, idle, sent a chat turn.
            let idle = HeldSession { state: SessionState::Idle, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::SafeAllow) };
            let w = world_with(FakePolicy::allow(Profile::Chat), FakeHeld::with(vec![idle]), 1, Placement::Here, |e| e.sandbox = sandbox);
            let path = &w.path;
            match path.start(&chat("fix the login test in gruntas", 7), &start) {
                Decision::Started(s) if sandbox => assert!(w.engine.confined.lock().unwrap().contains(&s.session), "a chat start ran unconfined"),
                Decision::Refused(r) if !sandbox => {
                    assert_eq!(r.code, NO_SANDBOX);
                    assert!(w.engine.begun.lock().unwrap().is_empty(), "nothing begun");
                    assert_eq!(w.held.list().len(), 1, "nothing held");
                }
                d => panic!("sandbox {sandbox}: {d:?}"),
            }
            match path.start(&chat("also bump tokio", 8), &to_it) {
                Decision::Sent(_) if sandbox => assert!(w.engine.confined.lock().unwrap().iter().any(|s| s == SESSION), "a chat turn ran in the unsandboxed session as it is"),
                Decision::Refused(r) if !sandbox => {
                    assert_eq!(r.code, NO_SANDBOX);
                    assert!(w.engine.turns.lock().unwrap().is_empty(), "nothing delivered");
                    assert!(path.unread(SESSION).is_empty(), "nothing queued for it");
                    assert!(!w.held.get(SESSION).unwrap().chat_turn, "nor marked");
                }
                d => panic!("sandbox {sandbox}: {d:?}"),
            }
        }
        // A terminal's start on a machine with no sandbox runs as before.
        let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Here, |e| e.sandbox = false);
        let path = &w.path;
        assert!(matches!(path.start(&Request::new("fix it", Entrance::Terminal), &start), Decision::Started(_)));
        assert!(w.engine.confined.lock().unwrap().is_empty());
    }

    /// The held record, profile and all, is there before the first turn
    /// runs, so the permission check (U04) never finds it unheld: for a
    /// start with room, and for a queued one, which also carries
    /// `chat_turn` for a chat-held message that waited for it.
    #[test]
    fn u03_a_start_is_held_with_its_profile_before_its_first_turn_runs() {
        let w = here(FakePolicy::allow(Profile::SafeAllow), FakeHeld::default(), 1);
        let Decision::Started(s) = w.path.start(&Request::new("fix it in gruntas", Entrance::Terminal), &start_in("gruntas", "Fix it")) else { panic!() };
        let at_turn = w.engine.held_at_turn.lock().unwrap()[0].clone().expect("held as its first turn ran");
        assert_eq!((at_turn.profile, at_turn.entrance, at_turn.state, at_turn.rollover), (Profile::SafeAllow, Entrance::Terminal, SessionState::Running, true));
        let now = w.held.get(&s.session).unwrap();
        assert_eq!((at_turn.worktree.as_str(), at_turn.branch.as_str()), (now.worktree.as_str(), now.branch.as_str()), "its worktree named");

        let w = here(FakePolicy::allow(Profile::Chat), FakeHeld::default(), 0);
        let Decision::Started(q) = w.path.start(&chat("fix it in gruntas", 1), &start_in("gruntas", "Fix it")) else { panic!() };
        assert!(matches!(w.path.start(&chat("and the docs", 2), &Route::Continue { session: q.session.clone(), act: Act::Message }), Decision::Sent(_)));
        w.engine.room.store(1, std::sync::atomic::Ordering::SeqCst);
        w.path.drain();
        let at_turn = w.engine.held_at_turn.lock().unwrap()[0].clone().expect("held as its first turn ran");
        assert_eq!((at_turn.profile, at_turn.started_by, at_turn.chat_turn), (Profile::Chat, StartedBy::Chat, true));
    }

    /// A stop while a cloning start is being begun is answered `Ended`, and
    /// the session is then stopped, never left to run: before it was ready
    /// nothing runs; once its first turn started, that is stopped.
    #[test]
    fn d11_a_stop_while_it_begins_really_stops_it() {
        for at in [fakes::GateAt::BeforeReady, fakes::GateAt::AfterTurn] {
            let gate = fakes::Gate::new(at);
            let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Cloning, |e| e.gate = Some(gate.clone()));
            let path = &w.path;
            let Decision::Started(s) = path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it")) else { panic!() };
            until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
            let stop = Route::Continue { session: s.session.clone(), act: Act::Stop };
            assert!(matches!(path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(r) if r.state == SessionState::Ended), "{at:?}");
            gate.open();
            match at {
                fakes::GateAt::BeforeReady => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    assert!(w.engine.begun.lock().unwrap().is_empty(), "nothing ran");
                    assert_eq!(w.held.get(&s.session).map(|h| h.state), Some(SessionState::Ended));
                }
                fakes::GateAt::AfterTurn => {
                    until(|| !w.engine.stopped.lock().unwrap().is_empty());
                    let stopped = w.engine.stopped.lock().unwrap()[0].clone();
                    assert_ne!(stopped, s.session, "the begun session is stopped, by its harness's id");
                    assert_eq!(w.held.get(&stopped).map(|h| h.state), Some(SessionState::Ended));
                    assert!(w.held.list().iter().all(|h| h.state == SessionState::Ended), "nothing held as running");
                }
            }
        }
    }

    /// A queued start begins once room frees, whoever's session freed it:
    /// at once when the Placer's look was stale, on the daemon's hook, and
    /// on its own watch.
    #[test]
    fn d8_a_queued_start_begins_when_room_frees() {
        // Room by the time it was queued: begun at once.
        let w = world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Queued);
        let Decision::Started(s) = w.path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", "Fix it")) else { panic!() };
        assert_eq!((s.state, s.notice), (SessionState::Running, None));
        // Full with the person's own sessions: queued; one of theirs ends.
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 0);
        let Decision::Started(s) = w.path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", "Fix it")) else { panic!() };
        assert_eq!(s.state, SessionState::Queued);
        w.engine.room.store(1, std::sync::atomic::Ordering::SeqCst);
        w.path.room_freed();
        // The watch may have begun it first, and still be inside the begin.
        until(|| w.engine.begun.lock().unwrap().len() == 1);
        // Held under its harness's id, it still says the one it was answered
        // with: a chat's focus on it follows (D5).
        until(|| w.held.list().iter().any(|h| h.session != s.session && h.accepted_as.as_deref() == Some(&*s.session)));
        // With no hook called, the watch finds it.
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 0);
        w.path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", "Fix it"));
        w.engine.room.store(1, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..(QUEUE_EVERY.as_millis() / 50 + 40) {
            if !w.engine.begun.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(w.engine.begun.lock().unwrap().len(), 1, "the watch began it");
    }

    /// A message to a failed session is refused with the crash's fix, never
    /// answered `Sent` and lost; one whose turn could not start is kept
    /// unread, the session held as failed.
    #[test]
    fn d9_a_failed_session_keeps_its_message_and_says_so() {
        let failed = HeldSession { state: SessionState::Failed, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe) };
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![failed]), 1);
        let d = w.path.start(&Request::new("carry on", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message });
        assert!(matches!(d, Decision::Refused(ref r) if r.failure() == Some(Failure::Crashed)), "{d:?}");
        assert!(w.path.unread(SESSION).is_empty());

        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]), 1);
        let Decision::Sent(m) = w.path.start(&Request::new("carry on", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message }) else { panic!() };
        w.engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        w.path.turn_ended(SESSION);
        assert_eq!(w.path.unread(SESSION), [m.message.unwrap()], "kept unread");
        assert_eq!(w.held.get(SESSION).unwrap().state, SessionState::Failed);
    }

    /// `stop --all` counts the person's own sessions here as left running.
    #[test]
    fn d11_stop_all_counts_the_persons_own_here() {
        let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Here, |e| e.others = 3);
        let path = &w.path;
        let Decision::StoppedAll(all) = path.start(&Request::new("", Entrance::Terminal), &Route::StopAll) else { panic!() };
        assert_eq!(all.left_running, 3 + 2, "here and elsewhere");
    }

    /// A start that could never run here is refused before the policy is
    /// asked: it counts nothing against the day's chat starts.
    #[test]
    fn d13_a_start_that_cannot_run_counts_nothing() {
        let w = world_with(FakePolicy::allow(Profile::Chat), FakeHeld::default(), 1, Placement::Here, |e| e.cannot = Some(failure::not_signed_in(Harness::Codex)));
        let path = &w.path;
        assert!(matches!(path.start(&chat("fix it", 1), &start_in("gruntas", "Fix it")), Decision::Refused(r) if r.failure() == Some(Failure::NotSignedIn)));
        assert!(w.policy.asked.lock().unwrap().is_empty());
    }

    // ---- Round 2: what review found ----

    /// A stop that comes while a message's turn is being handed to the
    /// engine is answered `Ended`, and wins: the turn that then starts is
    /// stopped, never left running in a session the person was told is
    /// stopped. Both ways a turn is handed over: a message to an idle
    /// session, and the next unread message as a turn ends.
    #[test]
    fn d11_a_stop_while_a_turn_is_handed_over_wins() {
        for via_turn_end in [false, true] {
            let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
            let state = if via_turn_end { SessionState::Running } else { SessionState::Idle };
            let start = HeldSession { state, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe) };
            let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![start]), 1, Placement::Here, |e| e.deliver_gate = Some(gate.clone()));
            let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
            let path = w.path.clone();
            let handing = if via_turn_end {
                assert!(matches!(w.path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Sent(_)), "queued for the running turn");
                std::thread::spawn(move || path.turn_ended(SESSION))
            } else {
                std::thread::spawn(move || drop(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it)))
            };
            until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
            let stop = Route::Continue { session: SESSION.into(), act: Act::Stop };
            assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(r) if r.state == SessionState::Ended));
            gate.open();
            handing.join().unwrap();
            assert_eq!(w.engine.turns.lock().unwrap().len(), 1, "the turn was handed over");
            assert!(w.engine.running.lock().unwrap().is_empty(), "via turn end {via_turn_end}: a turn runs after the stop was answered");
            assert_eq!(w.held.get(SESSION).unwrap().state, SessionState::Ended);
        }
    }

    /// A stop the engine could not carry out is refused, never answered
    /// `Ended` while the session runs on; `stop --all` counts it.
    #[test]
    fn d11_a_stop_that_fails_says_so() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]), 1);
        w.engine.fail_stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let stop = Route::Continue { session: SESSION.into(), act: Act::Stop };
        assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Refused(r) if r.code == "host_unavailable"));
        assert_eq!(w.held.get(SESSION).unwrap().state, SessionState::Running, "held as it was");
        // Review round 3 (security m1): its turn ends while the stop fails:
        // that end is taken up, so it is idle, never running with no turn.
        *w.engine.turn_ends_in_stop.lock().unwrap() = Some((w.path.events("Ship it"), TurnOver::Done));
        assert!(matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Refused(r) if r.code == "host_unavailable"));
        assert_eq!(w.held.get(SESSION).unwrap().state, SessionState::Idle, "its turn's end taken up");
        let mut running = w.held.get(SESSION).unwrap();
        running.state = SessionState::Running;
        w.held.put(running);
        let Decision::StoppedAll(all) = w.path.start(&Request::new("", Entrance::Terminal), &Route::StopAll) else { panic!() };
        assert_eq!((all.stopped.len(), all.not_stopped), (0, 1));
    }

    /// `stop --all` says how many of the sessions gruntas started the steer
    /// setting kept running, never skipping them silently.
    #[test]
    fn d11_stop_all_counts_what_the_steer_setting_kept() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::with(vec![held(SESSION, "A", StartedBy::Terminal, Profile::Safe), held(OTHER, "B", StartedBy::Chat, Profile::Chat)]), 1);
        *w.engine.steer.lock().unwrap() = Some(no_session());
        let Decision::StoppedAll(all) = w.path.start(&Request::new("", Entrance::Mcp), &Route::StopAll) else { panic!() };
        assert_eq!((all.stopped.len(), all.not_stopped), (0, 2));
        assert!(w.held.list().iter().all(|h| h.state == SessionState::Running));
    }

    /// A start sent to another machine, queued or cloning there, is stopped
    /// (or messaged) from here by the id it was answered with: sent to that
    /// machine, which resolves it, though no machine announces that id.
    #[test]
    fn d11_a_start_sent_elsewhere_is_stopped_from_where_it_was_asked() {
        let w = world(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::There("attic".into()));
        let Decision::Started(s) = w.path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it")) else { panic!() };
        assert_eq!(w.place.holder, None, "announced nowhere");
        for act in [Act::Stop, Act::Message] {
            let route = Route::Continue { session: s.session.clone(), act };
            assert!(!matches!(w.path.start(&Request::new("stop", Entrance::Terminal), &route), Decision::Refused(_)));
            assert_eq!(w.place.forwarded.lock().unwrap().last().unwrap(), &("attic".to_string(), route));
        }
        // Review round 3 (security m3): gone from there (taken since), it is
        // forgotten and looked for where the machines announce it.
        let mut place = FakePlace::new(Placement::There("attic".into()));
        (place.gone, place.holder) = (Some("attic".into()), Some("cellar".into()));
        let place = Arc::new(place);
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), Arc::new(FakeHeld::default()), Arc::new(FakeEngine::new(1)), place.clone());
        let Decision::Started(s) = path.start(&Request::new("fix it in shop", Entrance::Terminal), &start_in("shop", "Fix it")) else { panic!() };
        let route = Route::Continue { session: s.session.clone(), act: Act::Stop };
        assert!(!matches!(path.start(&Request::new("stop", Entrance::Terminal), &route), Decision::Refused(_)));
        let sent: Vec<String> = place.forwarded.lock().unwrap().iter().map(|(m, _)| m.clone()).collect();
        assert_eq!(sent, ["attic", "attic", "cellar"], "asked where it was, then where it is");
        path.start(&Request::new("stop", Entrance::Terminal), &route);
        assert_eq!(place.forwarded.lock().unwrap().last().unwrap().0, "cellar", "forgotten there");
    }

    /// Drains at once never begin more queued starts than there are free
    /// slots: the room a start being begun will take is counted before the
    /// machine's slots count it, which is only once its turn runs.
    #[test]
    fn d8_a_drain_never_begins_more_starts_than_free_slots() {
        let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
        let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 0, Placement::Queued, |e| e.gate = Some(gate.clone()));
        for n in 0..3 {
            let Decision::Started(s) = w.path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", &format!("Fix {n}"))) else { panic!() };
            assert_eq!(s.state, SessionState::Queued);
        }
        // One slot frees; the first drain begins one start and is held
        // inside the begin, the slot not yet counted taken.
        w.engine.room.store(1, std::sync::atomic::Ordering::SeqCst);
        let path = w.path.clone();
        let first = std::thread::spawn(move || path.room_freed());
        until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
        // Every other way a drain comes, meanwhile: none begins another
        // (one that did would wait at the gate too, so it is watched for).
        let path = w.path.clone();
        let others = std::thread::spawn(move || {
            path.room_freed();
            path.drain();
            path.start(&Request::new("fix it", Entrance::Terminal), &start_in("gruntas", "Fix 3"))
        });
        until(|| others.is_finished() || w.engine.begun.lock().unwrap().len() > 1);
        assert_eq!(w.engine.begun.lock().unwrap().len(), 1, "more begun than the one free slot");
        assert!(matches!(others.join().unwrap(), Decision::Started(s) if s.state == SessionState::Queued));
        gate.open();
        first.join().unwrap();
        w.path.drain();
        assert_eq!(w.engine.begun.lock().unwrap().len(), 1, "the slot is taken now");
        assert_eq!(w.held.list().iter().filter(|h| h.state == SessionState::Queued).count(), 3);
    }

    /// A start with room here takes its slot as it is accepted: two at once
    /// with one slot free begin one, and queue the other.
    #[test]
    fn d8_two_starts_at_once_take_one_free_slot_once() {
        let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
        let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Here, |e| e.gate = Some(gate.clone()));
        let path = w.path.clone();
        let first = std::thread::spawn(move || path.start(&Request::new("one", Entrance::Terminal), &start_in("gruntas", "One")));
        until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
        let Decision::Started(second) = w.path.start(&Request::new("two", Entrance::Terminal), &start_in("gruntas", "Two")) else { panic!() };
        assert_eq!(second.state, SessionState::Queued);
        gate.open();
        assert!(matches!(first.join().unwrap(), Decision::Started(s) if s.state == SessionState::Running));
        assert_eq!(w.engine.begun.lock().unwrap().len(), 1);
    }

    /// A message whose turn could not start keeps what came meanwhile: a
    /// message queued for that turn stays unread, its chat mark with it, and
    /// the session is held failed (its fix attach), never put back idle.
    #[test]
    fn d9_a_failed_delivery_keeps_what_came_meanwhile() {
        let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
        let idle = HeldSession { state: SessionState::Idle, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe) };
        let w = world_with(FakePolicy::allow(Profile::Chat), FakeHeld::with(vec![idle]), 1, Placement::Here, |e| e.deliver_gate = Some(gate.clone()));
        w.engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        let path = w.path.clone();
        let first = std::thread::spawn(move || path.start(&Request::new("now the docs", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message }));
        until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
        let Decision::Sent(queued) = w.path.start(&chat("and the tests", 3), &to_it) else { panic!() };
        gate.open();
        assert!(matches!(first.join().unwrap(), Decision::Refused(_)));
        let h = w.held.get(SESSION).unwrap();
        assert_eq!((h.state, h.chat_turn), (SessionState::Failed, true));
        assert_eq!(w.path.unread(SESSION), [queued.message.unwrap()]);
    }

    /// OC03: a stop or a message that read a start's record just before it
    /// was renamed (it began meanwhile) still reaches the session it became.
    #[test]
    fn oc03_a_stop_that_crosses_a_start_beginning_stops_what_it_became() {
        let w = here(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1);
        let Decision::Started(s) = w.path.start(&Request::new("fix it in gruntas", Entrance::Chat), &start_in("gruntas", "Fix it")) else { panic!("started") };
        let held_as = w.engine.begun.lock().unwrap()[0].held_as.clone();
        assert_ne!(held_as, s.session);
        let stale = HeldSession { session: held_as.clone(), ..w.held.get(&s.session).unwrap() };
        assert_eq!(w.path.inner.end(stale).unwrap().session, s.session);
        assert_eq!(*w.engine.stopped.lock().unwrap(), std::slice::from_ref(&s.session));
        assert!(w.held.get(&held_as).is_none() && w.held.get(&s.session).unwrap().state == SessionState::Ended);
    }

    /// OC03: a start that fails with a message sent to it meanwhile says
    /// that message was not read; one sent once it is gone is refused.
    #[test]
    fn oc03_a_failed_start_says_what_was_sent_to_it_was_not_read() {
        let gate = fakes::Gate::new(fakes::GateAt::BeforeReady);
        let g = gate.clone();
        let w = world_with(FakePolicy::allow(Profile::Safe), FakeHeld::default(), 1, Placement::Here, |e| {
            e.gate = Some(g);
            e.fail_begin.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let to = |s: &str| w.path.start(&Request::new("also add a footer", Entrance::Chat), &Route::Continue { session: s.into(), act: Act::Message });
        std::thread::scope(|s| {
            let start = s.spawn(|| w.path.start(&Request::new("fix it in gruntas", Entrance::Chat), &start_in("gruntas", "Fix it")));
            while !gate.reached.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let held_as = w.held.list()[0].session.clone();
            let sent = to(&held_as);
            gate.open();
            assert!(matches!(sent, Decision::Sent(_)), "{sent:?}");
            let Decision::Refused(r) = start.join().unwrap() else { panic!("it did not start") };
            assert!(r.line.starts_with("The turn did not start") && r.line.contains("send that again"), "{r:?}");
            assert!(matches!(to(&held_as), Decision::Refused(r) if r.code == "no_session"));
            assert!(w.path.unread(&held_as).is_empty());
        });
    }

    /// OC02: a message whose turn never started leaves the session idle as
    /// it was, and is no end of it: told as one, the chat would ring "Done"
    /// for work that never ran.
    #[test]
    fn oc02_a_refused_delivery_tells_no_end() {
        let idle = HeldSession { state: SessionState::Idle, ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe) };
        let ends = Arc::new(Mutex::new(Vec::new()));
        let told = ends.clone();
        let store = Arc::new(super::super::direction::Ending { store: Arc::new(FakeHeld::with(vec![idle])), on_end: Arc::new(move |e, _| told.lock().unwrap().push(e.end)) });
        let engine = Arc::new(FakeEngine::new(1));
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), store.clone(), engine.clone(), Arc::new(FakePlace::new(Placement::Here)));
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Refused(_)));
        assert_eq!(store.get(SESSION).unwrap().state, SessionState::Idle);
        assert!(ends.lock().unwrap().is_empty(), "nothing ran, nothing ended");
        engine.fail_deliver.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Sent(_)));
        path.turn_ended(SESSION);
        assert_eq!(*ends.lock().unwrap(), [gruntas_client::direction::End::Done]);
    }

    /// Such a message leaves when the session's last turn ended as it was,
    /// so a chat's focus still lasts 15 minutes past that; a turn that
    /// breaks writes its own end.
    #[test]
    fn a_refused_delivery_keeps_when_the_last_turn_ended() {
        let idle = HeldSession { state: SessionState::Idle, ended_ms: Some(7), ..held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe) };
        let (path, engine, store, _) = telling(idle, |_| {});
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Refused(_)));
        let h = store.get(SESSION).unwrap();
        assert_eq!((h.state, h.ended_ms), (SessionState::Idle, Some(7)));
        engine.fail_deliver.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Sent(_)));
        assert_eq!(store.get(SESSION).unwrap().ended_ms, None, "going");
        path.turn_over(SESSION, TurnOver::Failed("no".into()));
        let h = store.get(SESSION).unwrap();
        assert!(h.state == SessionState::Idle && h.ended_ms.is_some_and(|at| at > 7), "{h:?}");
    }

    /// Every end the store's `Ending` told, with why.
    type Told = Arc<Mutex<Vec<(End, Option<String>)>>>;

    /// A start path over `h`, its ends told as the daemon's are.
    fn telling(h: HeldSession, f: impl FnOnce(&mut FakeEngine)) -> (StartPath, Arc<FakeEngine>, Arc<dyn HeldSessions>, Told) {
        let told = Told::default();
        let t = told.clone();
        let store: Arc<dyn HeldSessions> = Arc::new(super::super::direction::Ending { store: Arc::new(FakeHeld::with(vec![h])), on_end: Arc::new(move |e, _| t.lock().unwrap().push((e.end, e.reason))) });
        let mut engine = FakeEngine::new(1);
        f(&mut engine);
        let engine = Arc::new(engine);
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), store.clone(), engine.clone(), Arc::new(FakePlace::new(Placement::Here)));
        (path, engine, store, told)
    }

    /// OC02: a turn that failed or crashed is told as that, with why; one
    /// interrupted by a person is told as a stop. Each but a crash leaves
    /// its session taking the next message, which runs.
    #[test]
    fn oc02_a_turns_true_end_is_told_and_held() {
        let running = || held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe);
        for (how, told_as, state) in [
            (TurnOver::Done, (End::Done, None), SessionState::Idle),
            (TurnOver::Stopped, (End::Stopped, None), SessionState::Idle),
            (TurnOver::Failed("no".into()), (End::Failed, Some("no".to_string())), SessionState::Idle),
            (TurnOver::Crashed("gone".into()), (End::Crashed, Some("gone".to_string())), SessionState::Failed),
        ] {
            let (path, engine, store, told) = telling(running(), |_| {});
            path.turn_over(SESSION, how.clone());
            assert_eq!((told.lock().unwrap().clone(), store.get(SESSION).unwrap().state), (vec![told_as], state), "{how:?}");
            let d = path.start(&Request::new("go on", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message });
            assert_eq!(matches!(d, Decision::Sent(_)), state == SessionState::Idle, "{how:?}: {d:?}");
            assert_eq!(engine.turns.lock().unwrap().len(), usize::from(state == SessionState::Idle));
        }
    }

    /// OC02: a message waiting behind a turn that broke is not run, or its
    /// Done would say the broken work was finished: it is kept unread. One
    /// waiting behind an interrupted turn is the next turn, and no end.
    #[test]
    fn oc02_a_waiting_message_does_not_hide_a_broken_turn() {
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        for (how, runs, state) in [(TurnOver::Crashed("gone".into()), false, SessionState::Failed), (TurnOver::Failed("no".into()), false, SessionState::Idle), (TurnOver::Stopped, true, SessionState::Running)] {
            let (path, engine, store, told) = telling(held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe), |_| {});
            assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &to_it), Decision::Sent(_)));
            path.turn_over(SESSION, how.clone());
            assert_eq!((engine.turns.lock().unwrap().len(), path.unread(SESSION).len(), told.lock().unwrap().len()), if runs { (1, 0, 0) } else { (0, 1, 1) }, "{how:?}");
            assert_eq!(store.get(SESSION).unwrap().state, state);
        }
    }

    /// OC02: what waited behind a turn that failed is run by the next
    /// message, first, that message after it, each a turn of its own. When
    /// that turn cannot start, the message is refused and never run, and
    /// what waited waits on, the session still taking messages.
    #[test]
    fn oc02_the_next_message_runs_what_a_failed_turn_left_waiting() {
        let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
        let (path, engine, store, told) = telling(held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe), |_| {});
        let send = |text: &str| path.start(&Request::new(text, Entrance::Terminal), &to_it);
        let Decision::Sent(first) = send("now the docs") else { panic!() };
        path.turn_over(SESSION, TurnOver::Failed("overloaded".into()));
        engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(send("are you there"), Decision::Refused(_)));
        assert_eq!((path.unread(SESSION), store.get(SESSION).unwrap().state), (vec![first.message.unwrap()], SessionState::Idle));
        engine.fail_deliver.store(false, std::sync::atomic::Ordering::SeqCst);
        let Decision::Sent(second) = send("try again") else { panic!() };
        assert_eq!(path.unread(SESSION), [second.message.unwrap()]);
        path.turn_ended(SESSION);
        path.turn_ended(SESSION);
        let ran: Vec<String> = engine.turns.lock().unwrap().iter().map(|t| t.1.clone()).collect();
        assert_eq!(ran, ["now the docs", "try again"]);
        assert_eq!(*told.lock().unwrap(), [(End::Failed, Some("overloaded".to_string())), (End::Done, None)]);
        assert_eq!(store.get(SESSION).unwrap().state, SessionState::Idle);
    }

    /// OC02, D13: a chat-held message waiting behind a turn that failed
    /// keeps the session marked until it is read or withdrawn.
    #[test]
    fn oc02_a_chat_message_left_waiting_keeps_its_mark_until_withdrawn() {
        let w = here(FakePolicy::allow(Profile::Chat), FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]), 1);
        let Decision::Sent(m) = w.path.start(&chat("and the tests", 3), &Route::Continue { session: SESSION.into(), act: Act::Message }) else { panic!() };
        w.path.turn_over(SESSION, TurnOver::Failed("no".into()));
        let now = || w.held.get(SESSION).map(|h| (h.state, h.chat_turn)).unwrap();
        assert_eq!(now(), (SessionState::Idle, true));
        w.path.start(&chat("", 3), &Route::Withdraw { session: SESSION.into(), message: m.message.unwrap() });
        assert_eq!(now(), (SessionState::Idle, false));
    }

    /// OC02: a waiting message the daemon refuses because it is going does
    /// not lock its session: held idle. OC04: the next daemon's to say, so
    /// nothing is told.
    #[test]
    fn oc02_a_message_the_going_daemon_refuses_leaves_the_session_idle() {
        let (path, engine, store, told) = telling(held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe), |_| {});
        assert!(matches!(path.start(&Request::new("now the docs", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message }), Decision::Sent(_)));
        engine.going.store(true, std::sync::atomic::Ordering::SeqCst);
        path.turn_ended(SESSION);
        assert_eq!((store.get(SESSION).unwrap().state, path.unread(SESSION).len()), (SessionState::Idle, 1));
        assert_eq!(*told.lock().unwrap(), []);
        assert_eq!((store.work(SESSION).cut, store.work(SESSION).next.as_deref()), (Some(Cut::Restart), Some("now the docs")));
    }

    /// OC02: a turn that broke while a stop was being asked for, which then
    /// failed, is taken up as broken once the record is back; and one whose
    /// stop landed is only stopped, however its turn ended.
    #[test]
    fn oc02_a_turn_that_breaks_during_a_stop_keeps_its_end() {
        let stop = Route::Continue { session: SESSION.into(), act: Act::Stop };
        let (path, engine, store, told) = telling(held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe), |e| e.fail_stop = true.into());
        *engine.turn_ends_in_stop.lock().unwrap() = Some((path.events("Ship it"), TurnOver::Crashed("gone".into())));
        assert!(matches!(path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Refused(_)));
        assert_eq!(store.get(SESSION).unwrap().state, SessionState::Failed);
        assert_eq!(told.lock().unwrap().last(), Some(&(End::Crashed, Some("gone".into()))));
        let (path, _, store, told) = telling(held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe), |_| {});
        assert!(matches!(path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(_)));
        path.turn_over(SESSION, TurnOver::Failed("interrupted".into()));
        assert_eq!((store.get(SESSION).unwrap().state, told.lock().unwrap().clone()), (SessionState::Ended, vec![(End::Stopped, None)]));
    }

    /// One daemon after another over the same files, its engine a fake: each
    /// `daemon` reads what the last one left, as one that starts does.
    struct Daemon {
        path: StartPath,
        engine: Arc<FakeEngine>,
        store: Arc<dyn HeldSessions>,
        hold: Arc<FakeHold>,
        told: Told,
    }

    impl Daemon {
        /// Takes up what the daemon before left.
        fn up(self) -> Daemon {
            self.path.take_up();
            self.path.go_on();
            self
        }
        fn ran(&self) -> Vec<String> {
            self.engine.turns.lock().unwrap().iter().map(|t| t.1.clone()).collect()
        }
        fn told(&self) -> Vec<(End, String)> {
            self.told.lock().unwrap().iter().map(|(e, why)| (*e, why.clone().unwrap_or_default())).collect()
        }
        fn state(&self) -> SessionState {
            self.store.get(SESSION).unwrap().state
        }
        fn say(&self, text: &str) -> Decision {
            self.path.start(&Request::new(text, Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Message })
        }
        fn stop(&self) -> Decision {
            self.path.start(&Request::new("stop", Entrance::Terminal), &Route::Continue { session: SESSION.into(), act: Act::Stop })
        }
    }

    fn daemon(dir: &std::path::Path, room: usize, f: impl FnOnce(&mut FakeEngine, &FakeHold)) -> Daemon {
        let told = Told::default();
        let t = told.clone();
        let store: Arc<dyn HeldSessions> = Arc::new(super::super::direction::Ending { store: Arc::new(super::super::held_store::HeldStore::open(dir)), on_end: Arc::new(move |e, _| t.lock().unwrap().push((e.end, e.reason))) });
        let (mut engine, hold) = (FakeEngine::new(room), Arc::new(FakeHold::default()));
        f(&mut engine, &hold);
        let engine = Arc::new(engine);
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), hold.clone(), store.clone(), engine.clone(), Arc::new(FakePlace::new(if room > 0 { Placement::Here } else { Placement::Queued })));
        Daemon { path, engine, store, hold, told }
    }

    /// A daemon's directory in which `h` runs a turn, the daemon gone
    /// without a word.
    fn crashed_in(name: &str, h: HeldSession) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-oc04-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        super::super::held_store::HeldStore::open(&dir).put(h);
        dir
    }

    fn running() -> HeldSession {
        held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)
    }

    const NOTHING: fn(&mut FakeEngine, &FakeHold) = |_, _| {};

    /// OC04: a session running when the daemon crashed, or as it was told
    /// to go, is taken up again by the next one: told to go on in its own
    /// worktree, on its branch, once, and said so once. Looked at again, it
    /// is left running.
    #[test]
    fn oc04_a_running_session_goes_on_after_a_restart_once_and_is_said() {
        for restart in [false, true] {
            let dir = crashed_in("goes-on", running());
            if restart {
                // As it runs: held running again by this one, which goes.
                let going = daemon(&dir, 1, NOTHING).up();
                going.told.lock().unwrap().clear();
                going.path.turn_ended(SESSION);
                going.say("and the docs");
                going.told.lock().unwrap().clear();
                going.path.turn_over(SESSION, TurnOver::DaemonWent);
                assert_eq!((going.told(), going.state()), (vec![], SessionState::Idle), "the next one says it, not this one");
            }
            let d = daemon(&dir, 1, NOTHING).up();
            assert_eq!(d.ran(), ["continue"], "restart: {restart}");
            let now = d.store.get(SESSION).unwrap();
            assert_eq!((now.state, now.branch, now.worktree), (SessionState::Running, running().branch, running().worktree));
            let why = if restart { "gruntas restarted, so it goes on where it was" } else { "gruntas stopped unexpectedly, so it goes on where it was" };
            assert_eq!(d.told(), [(End::Resumed, why.to_string())]);
            d.path.go_on();
            assert_eq!((d.ran().len(), d.told().len()), (1, 1), "once");
            d.path.turn_ended(SESSION);
            assert_eq!((d.told()[1].0, d.state()), (End::Done, SessionState::Idle));
            // Done: another restart takes nothing up.
            let after = daemon(&dir, 1, NOTHING).up();
            assert_eq!((after.ran(), after.told()), (vec![], vec![]));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// OC04: work taken up again that is cut short or breaks once more,
    /// however, is not taken up a second time: that is said once, with why
    /// and a way to try again, which the session then takes.
    #[test]
    fn oc04_a_second_failure_stops_and_says_why_once() {
        let tried = |d: &Daemon, why: &str, turns: usize| {
            assert_eq!(d.told().iter().filter(|(e, _)| *e != End::Resumed).cloned().collect::<Vec<_>>(), [(End::GaveUp, why.to_string())]);
            assert_eq!((d.ran().len(), d.state()), (turns, SessionState::Idle), "{why}");
            assert!(matches!(d.say(GO_ON), Decision::Sent(_)), "trying again is a message it takes: {why}");
            assert_eq!((d.ran().len(), d.state()), (turns + 1, SessionState::Running));
        };
        // The daemon crashes again.
        let dir = crashed_in("again", running());
        drop(daemon(&dir, 1, NOTHING).up());
        tried(&daemon(&dir, 1, NOTHING).up(), "gruntas stopped unexpectedly again while it worked", 0);
        // The turn it was taken up with breaks, by itself or by going quiet.
        for (how, why) in [
            (TurnOver::Failed("The account reached its limit".into()), "The account reached its limit"),
            (TurnOver::Crashed("Claude Code exited before it finished".into()), "Claude Code exited before it finished"),
            (TurnOver::Hung, "It went quiet for too long again"),
        ] {
            let dir = crashed_in("again", running());
            let d = daemon(&dir, 1, NOTHING).up();
            d.path.turn_over(SESSION, how);
            tried(&d, why, 1);
        }
        // It could not start at all: one message, not two.
        let dir = crashed_in("again", running());
        let d = daemon(&dir, 1, |e, _| e.fail_deliver = true.into()).up();
        assert_eq!((d.told(), d.state()), (vec![(End::GaveUp, "The turn did not start".to_string())], SessionState::Idle));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04, D5: when a turn ended is written however it was cut short or
    /// given up on, and gone once the session goes again: a chat's focus
    /// lasts 15 minutes past it.
    #[test]
    fn oc04_a_turn_cut_short_or_given_up_on_says_when_it_ended() {
        let dir = crashed_in("ended", running());
        let d = daemon(&dir, 1, NOTHING);
        let ended = |d: &Daemon| d.store.get(SESSION).unwrap().ended_ms;
        assert!(ended(&d).is_some(), "with the daemon");
        let d = d.up();
        assert_eq!((d.state(), ended(&d)), (SessionState::Running, None), "going on");
        d.path.turn_over(SESSION, TurnOver::Failed("no".into()));
        let at = ended(&d);
        assert!(d.told().last().unwrap().0 == End::GaveUp && at.is_some(), "{:?}", d.told());
        d.engine.fail_deliver.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(d.say(GO_ON), Decision::Refused(_)));
        assert_eq!(ended(&d), at, "that one never ran");
        d.engine.fail_deliver.store(false, std::sync::atomic::Ordering::SeqCst);
        d.say(GO_ON);
        assert_eq!((d.state(), ended(&d)), (SessionState::Running, None));
        d.path.turn_over(SESSION, TurnOver::DaemonWent);
        assert!(d.state() == SessionState::Idle && ended(&d).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: after a restart a session still answers to the id its start was
    /// accepted under, which what the chat said of it then names; one begun
    /// by a gruntas that kept no work beside its record too.
    #[test]
    fn oc04_a_session_answers_to_the_id_it_was_accepted_under_after_a_restart() {
        let accepted = "0190f3c2-0000-7000-8000-00000000acce";
        let dir = crashed_in("accepted", HeldSession { state: SessionState::Idle, accepted_as: Some(accepted.into()), ..running() });
        let d = daemon(&dir, 1, NOTHING).up();
        let to_it = Route::Continue { session: accepted.into(), act: Act::Message };
        let said = d.path.start(&Request::new("and the docs", Entrance::Terminal), &to_it);
        assert!(matches!(&said, Decision::Sent(s) if s.session == SESSION), "{said:?}");
        assert_eq!(d.ran(), ["and the docs"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a restart, an update's say, is no failure: work goes on after
    /// any number of them, and still has its one try after a crash. A turn
    /// that finishes gives the next one its own.
    #[test]
    fn oc04_a_restart_for_an_update_is_no_failure() {
        let dir = crashed_in("update", running());
        super::super::held_store::HeldStore::open(&dir).change(SESSION, &mut |h, w| (h.state, w.cut) = (SessionState::Running, Some(Cut::Restart)));
        for _ in 0..3 {
            let d = daemon(&dir, 1, NOTHING).up();
            assert_eq!(d.told(), [(End::Resumed, "gruntas restarted, so it goes on where it was".to_string())]);
            d.path.turn_over(SESSION, TurnOver::DaemonWent);
        }
        drop(daemon(&dir, 1, NOTHING).up());
        let d = daemon(&dir, 1, NOTHING).up();
        assert_eq!(d.told()[0].0, End::Resumed, "its one try after a crash");
        // A restart meanwhile gives back no try.
        d.path.turn_over(SESSION, TurnOver::DaemonWent);
        drop(daemon(&dir, 1, NOTHING).up());
        assert_eq!(daemon(&dir, 1, NOTHING).up().told()[0].0, End::GaveUp);
        let d = daemon(&dir, 1, NOTHING);
        d.say("go on");
        d.path.turn_ended(SESSION);
        d.say("and the docs");
        drop(d);
        assert_eq!(daemon(&dir, 1, NOTHING).up().told()[0].0, End::Resumed, "another turn, its own try");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a turn that went quiet and was interrupted for it is taken up
    /// again at once, once, and said so.
    #[test]
    fn oc04_a_hung_session_is_taken_up_again_once() {
        let (path, engine, store, told) = telling(running(), |_| {});
        path.turn_over(SESSION, TurnOver::Hung);
        assert_eq!((engine.turns.lock().unwrap()[0].1.clone(), store.get(SESSION).unwrap().state), (GO_ON.to_string(), SessionState::Running));
        assert_eq!(*told.lock().unwrap(), [(End::Resumed, Some("It went quiet for too long, so it was interrupted and goes on where it was".to_string()))]);
        path.turn_over(SESSION, TurnOver::Hung);
        assert_eq!(engine.turns.lock().unwrap().len(), 1);
        assert_eq!(told.lock().unwrap()[1..], [(End::GaveUp, Some("It went quiet for too long again".to_string()))]);
    }

    /// OC04: a start queued when the daemon went, crashed or refused by one
    /// that was going, is queued still, with its sentence, and begins when
    /// there is room, answering to the id it was accepted with; and after a
    /// restart of its own, to that id still.
    #[test]
    fn oc04_a_queued_start_keeps_its_sentence_and_begins_when_there_is_room() {
        let dir = crashed_in("queued", HeldSession { state: SessionState::Ended, ..running() });
        let first = daemon(&dir, 0, NOTHING);
        let Decision::Started(s) = first.path.start(&Request::new("fix the login test", Entrance::Terminal), &start_in("shop", "Fix it")) else { panic!() };
        assert_eq!(s.state, SessionState::Queued);
        // The next has no room either; the one after is going as it begins.
        // One it accepts itself before it looks is queued once, not twice.
        let full = daemon(&dir, 0, NOTHING);
        full.path.start(&Request::new("tidy the readme", Entrance::Terminal), &start_in("shop", "Tidy"));
        let full = full.up();
        assert_eq!(full.path.inner.lock().queue.len(), 2);
        let tidy = full.store.list().into_iter().find(|h| h.title == "Tidy").unwrap();
        full.path.start(&Request::new("stop", Entrance::Terminal), &Route::Continue { session: tidy.session, act: Act::Stop });
        assert_eq!((full.engine.begun.lock().unwrap().len(), full.store.get(&s.session).unwrap().state), (0, SessionState::Queued));
        let going = daemon(&dir, 1, |e, _| e.going = true.into()).up();
        let left = going.store.get(&s.session).unwrap();
        assert_eq!((left.state, left.worktree.as_str(), going.told()), (SessionState::Queued, "", vec![]));
        let d = daemon(&dir, 1, NOTHING).up();
        assert_eq!(d.engine.begun.lock().unwrap().iter().map(|p| p.sentence.clone()).collect::<Vec<_>>(), ["fix the login test"]);
        assert_eq!(d.told(), [], "it only waited: nothing was cut short");
        let begun = d.store.list().into_iter().find(|h| h.state == SessionState::Running).unwrap();
        assert_ne!(begun.session, s.session);
        drop(d);
        let after = daemon(&dir, 1, NOTHING).up();
        let stop = Route::Continue { session: s.session, act: Act::Stop };
        assert!(matches!(after.path.start(&Request::new("stop", Entrance::Terminal), &stop), Decision::Sent(_)), "the line said as it was queued still stops it");
        assert_eq!(after.store.get(&begun.session).unwrap().state, SessionState::Ended);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a start the daemon crashed on as it began starts again, once,
    /// and is said; crashed on again, it is given up on, and trying again
    /// begins it afresh.
    #[test]
    fn oc04_a_start_cut_short_as_it_began_starts_again_once() {
        let dir = crashed_in("beginning", HeldSession { state: SessionState::Ended, ..running() });
        let plan = Plan { held_as: "accepted".into(), project: "shop".into(), title: "Fix it".into(), sentence: "fix the login test".into(), harness: Harness::Claude, profile: Profile::Safe, rollover: true, entrance: Entrance::Chat, origin: None, started_by: StartedBy::Terminal, remote: false };
        let store = super::super::held_store::HeldStore::open(&dir);
        store.hold("", HeldSession { session: "accepted".into(), ..running() }, Work { start: Some(plan), ..Work::default() });
        // No room: it is queued as this one crashes on it again.
        let d = daemon(&dir, 0, NOTHING).up();
        assert_eq!(d.told(), [(End::Resumed, "gruntas restarted as it began, so it starts again".to_string())]);
        d.store.change("accepted", &mut |h, _| h.state = SessionState::Running);
        drop(d);
        let d = daemon(&dir, 1, NOTHING).up();
        assert_eq!((d.told(), d.engine.begun.lock().unwrap().len()), (vec![(End::GaveUp, "gruntas stopped unexpectedly again as it started".to_string())], 0));
        let again = Route::Continue { session: "accepted".into(), act: Act::Message };
        assert!(matches!(d.path.start(&Request::new(GO_ON, Entrance::Terminal), &again), Decision::Started(_)));
        assert_eq!(d.engine.begun.lock().unwrap()[0].sentence, "fix the login test");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a session that waited on the person waits on after a restart,
    /// said once, and nothing of it runs until they answer: the answer is
    /// what its next turn says, once, a crash right after included.
    #[test]
    fn oc04_an_answer_after_a_restart_reaches_the_session_taken_up() {
        let dir = crashed_in("asks", running());
        let asks: fn(&mut FakeEngine, &FakeHold) = |_, h| h.open.lock().unwrap().push((SESSION.into(), "Which way?".into()));
        let d = daemon(&dir, 1, asks).up();
        assert_eq!((d.ran(), d.state()), (vec![], SessionState::Waiting));
        assert_eq!(d.told(), [(End::Resumed, "gruntas restarted, and it goes on once you answer: Which way?".to_string())]);
        // Another restart changes nothing, and says nothing more.
        let d = daemon(&dir, 1, asks).up();
        assert_eq!((d.ran(), d.told(), d.state()), (vec![], vec![], SessionState::Waiting));
        assert!(d.path.answered(SESSION, "Left"));
        assert_eq!((d.ran(), d.state()), (vec!["Left".to_string()], SessionState::Running));
        d.path.turn_ended(SESSION);
        assert_eq!(d.told(), [(End::Done, String::new())]);

        // Given to a daemon that goes as it hands it over: the next one
        // says it, whatever its question's record still says.
        let dir = crashed_in("asks", running());
        drop(daemon(&dir, 1, asks).up());
        let going = daemon(&dir, 1, |e, h| (e.going = true.into(), asks(e, h)).1).up();
        assert!(going.path.answered(SESSION, "Left"));
        let d = daemon(&dir, 1, asks).up();
        assert_eq!((d.ran(), d.state()), (vec!["Left".to_string()], SessionState::Running));

        // A graceful stop as it waits: waiting, never idle, so the hold
        // keeps its question.
        let dir = crashed_in("asks", HeldSession { state: SessionState::Idle, ..running() });
        let d = daemon(&dir, 1, NOTHING);
        d.say("ask me");
        d.hold.open.lock().unwrap().push((SESSION.into(), "Which way?".into()));
        d.path.turn_over(SESSION, TurnOver::DaemonWent);
        assert_eq!((d.state(), d.told()), (SessionState::Waiting, vec![]));
        assert_eq!(daemon(&dir, 1, asks).up().told().len(), 1);
        // And one whose question went meanwhile goes on.
        let d = daemon(&dir, 1, NOTHING).up();
        assert_eq!((d.ran(), d.state()), (vec![GO_ON.to_string()], SessionState::Running));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: an answer whose turn was refused before it started (signed
    /// out, say) is kept, a restart included, and is what trying again
    /// says, once, however often that is refused too. Another message is
    /// said after it, in the same turn; a stop drops it.
    #[test]
    fn oc04_an_answer_whose_turn_was_refused_is_said_on_the_next_try() {
        use std::sync::atomic::Ordering::SeqCst;
        let asks: fn(&mut FakeEngine, &FakeHold) = |_, h| h.open.lock().unwrap().push((SESSION.into(), "Which way?".into()));
        let refused = |h: HeldSession| {
            let dir = crashed_in("refused", h);
            let d = daemon(&dir, 1, asks).up();
            d.told.lock().unwrap().clear();
            d.engine.fail_deliver.store(true, SeqCst);
            assert!(d.path.answered(SESSION, "Left"));
            assert_eq!((d.told(), d.state()), (vec![(End::GaveUp, "The turn did not start".to_string())], SessionState::Idle));
            (dir, d)
        };
        for restart in [false, true] {
            let (dir, mut d) = refused(running());
            if restart {
                d = daemon(&dir, 1, NOTHING).up();
                assert_eq!((d.ran(), d.told()), (vec![], vec![]), "it waits for the person");
                d.engine.fail_deliver.store(true, SeqCst);
            }
            assert!(matches!(d.say(GO_ON), Decision::Refused(_)));
            d.engine.fail_deliver.store(false, SeqCst);
            assert!(matches!(d.say(GO_ON), Decision::Sent(_)));
            d.path.turn_ended(SESSION);
            d.say(GO_ON);
            assert_eq!(d.ran(), ["Left", GO_ON], "once; restart: {restart}");
        }
        let (_, d) = refused(running());
        d.engine.fail_deliver.store(false, SeqCst);
        d.say("and the docs");
        assert_eq!(d.ran(), ["Left\n\nand the docs"]);

        // The daemon crashes as it hands it over again: the next one says it.
        let (dir, _) = refused(running());
        let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
        let d = daemon(&dir, 1, |e, _| e.deliver_gate = Some(gate.clone())).up();
        std::thread::scope(|s| {
            s.spawn(|| d.say(GO_ON));
            until(|| gate.reached.load(SeqCst));
            let next = daemon(&dir, 1, NOTHING).up();
            gate.open();
            assert_eq!(next.ran(), ["Left"]);
        });

        // D13: a chat-held one keeps the chat's limits, whoever tries again.
        let (dir, _) = refused(HeldSession { chat_turn: true, ..running() });
        let d = daemon(&dir, 1, NOTHING).up();
        d.say(GO_ON);
        assert_eq!((d.ran(), d.engine.confined.lock().unwrap().len()), (vec!["Left".to_string()], 1));

        let (dir, d) = refused(running());
        assert!(matches!(d.stop(), Decision::Sent(_)));
        assert_eq!(d.store.work(SESSION).next, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a session the person stopped, interrupted, or was stopping as
    /// the daemon went, is never taken up again; nor is one they stop before
    /// it was.
    #[test]
    fn oc04_a_session_the_person_stopped_is_never_taken_up() {
        let nothing = |dir: &std::path::Path, state: SessionState| {
            let d = daemon(dir, 1, NOTHING).up();
            assert_eq!((d.ran(), d.told(), d.state()), (vec![], vec![], state));
        };
        let dir = crashed_in("stopped", running());
        let d = daemon(&dir, 1, NOTHING);
        d.say("and the docs");
        assert!(matches!(d.stop(), Decision::Sent(_)), "before it was taken up");
        d.path.go_on();
        assert_eq!(d.ran(), Vec::<String>::new());
        nothing(&dir, SessionState::Ended);

        let dir = crashed_in("stopped", running());
        let d = daemon(&dir, 1, NOTHING).up();
        d.path.turn_over(SESSION, TurnOver::Stopped);
        nothing(&dir, SessionState::Idle);

        let dir = crashed_in("stopped", running());
        super::super::held_store::HeldStore::open(&dir).hold(SESSION, running(), Work { stopped: true, ..Work::default() });
        nothing(&dir, SessionState::Idle);

        // Stopped while it is being taken up: that turn is stopped too.
        let dir = crashed_in("stopped", running());
        let gate = fakes::Gate::new(fakes::GateAt::AfterTurn);
        let d = daemon(&dir, 1, |e, _| e.deliver_gate = Some(gate.clone()));
        std::thread::scope(|s| {
            s.spawn(|| d.path.go_on());
            until(|| gate.reached.load(std::sync::atomic::Ordering::SeqCst));
            assert!(matches!(d.stop(), Decision::Sent(_)));
            gate.open();
        });
        assert_eq!((d.state(), d.engine.running.lock().unwrap().len()), (SessionState::Ended, 0));
        assert_eq!(d.told(), [(End::Stopped, String::new())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04, OC08: gruntas's own word to a session, that what it delegated
    /// ended, begins a turn only in one idle with nothing left to do: never
    /// in one cut short, taken up again once, by `go_on`; nor in one given up
    /// on, waiting on the person or stopped, a restart included.
    #[test]
    fn oc04_a_delegated_tasks_end_takes_up_no_session_cut_short_or_given_up_on() {
        let end = "The task you delegated is done";
        let dir = crashed_in("told", running());
        let d = daemon(&dir, 1, NOTHING);
        assert!(!d.path.told(SESSION, end), "before it is taken up");
        d.path.take_up();
        d.path.go_on();
        assert!(!d.path.told(SESSION, end), "at work: it takes it in that turn");
        assert_eq!((d.ran(), d.told()[0].0, d.told().len()), (vec![GO_ON.to_string()], End::Resumed, 1));
        d.path.turn_ended(SESSION);
        assert!(d.path.told(SESSION, end));
        assert_eq!((d.ran()[1].as_str(), d.state()), (end, SessionState::Running));
        drop(d);
        // Cut short in that turn: taken up again as any other is, once.
        drop(daemon(&dir, 1, NOTHING).up());
        let d = daemon(&dir, 1, NOTHING).up();
        assert_eq!((d.told()[0].0, d.path.told(SESSION, end)), (End::GaveUp, false));
        let d = daemon(&dir, 1, NOTHING).up();
        assert!(!d.path.told(SESSION, end), "after a restart too: the person tries again");
        d.say(GO_ON);
        d.path.turn_ended(SESSION);
        assert!(d.path.told(SESSION, end));
        assert_eq!(d.ran(), [GO_ON, end]);
        d.stop();
        assert!(!d.path.told(SESSION, end));

        let dir = crashed_in("told", running());
        let d = daemon(&dir, 1, |_, h| h.open.lock().unwrap().push((SESSION.into(), "Which way?".into()))).up();
        assert!(!d.path.told(SESSION, end) && d.state() == SessionState::Waiting && d.ran().is_empty());
        // D13: under the limits its own work has, or not at all.
        let dir = crashed_in("told", HeldSession { profile: Profile::Chat, state: SessionState::Idle, ..running() });
        assert!(!daemon(&dir, 1, |e, _| e.sandbox = false).path.told(SESSION, end));
        let d = daemon(&dir, 1, NOTHING);
        assert!(d.path.told(SESSION, end) && d.engine.confined.lock().unwrap().len() == 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a message sent before the session was taken up again waits for
    /// that turn, and then runs.
    #[test]
    fn oc04_a_message_before_it_is_taken_up_runs_after() {
        let dir = crashed_in("message", running());
        let d = daemon(&dir, 1, NOTHING);
        assert!(matches!(d.say("and the docs"), Decision::Sent(_)));
        assert_eq!(d.ran(), Vec::<String>::new());
        d.path.go_on();
        d.path.turn_ended(SESSION);
        assert_eq!(d.ran(), [GO_ON, "and the docs"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC01, OC04: a turn cut short is taken up again as the session it was.
    /// While it runs the host finds, by its worktree, a chat's own session,
    /// whose commands it confines and whose authorization it reads again; or
    /// a person's, a chat's turn of it held to the chat's limits and never
    /// taken for a chat's own, which runs the most commands. A chat's start
    /// that only waited begins as a chat's.
    #[test]
    fn oc01_a_turn_taken_up_again_is_found_as_the_session_it_was() {
        let found = |dir: &std::path::Path, wt: &std::path::Path| {
            let on_disk = super::super::held_store::read(dir).unwrap();
            super::super::start_engine::started_among(&on_disk, wt, Some(dir)).unwrap().for_turn(false)
        };
        for (by, profile, chat_turn) in [(StartedBy::Chat, Profile::Chat, false), (StartedBy::Terminal, Profile::SafeAllow, true)] {
            let wt = std::env::temp_dir().join(format!("gruntas-oc01-found-wt-{}", std::process::id()));
            let dir = crashed_in("found", HeldSession { worktree: wt.display().to_string(), chat_turn, ..held(SESSION, "Ship it", by, profile) });
            let d = daemon(&dir, 1, NOTHING).up();
            assert_eq!((d.state(), d.engine.confined.lock().unwrap().len()), (SessionState::Running, 1), "{by:?}");
            let s = found(&dir, &wt);
            assert_eq!((s.profile, s.started_by), (Profile::Chat, by), "the turn that takes it up");
            let _ = std::fs::remove_dir_all(&dir);
        }
        let dir = crashed_in("found", HeldSession { state: SessionState::Ended, ..running() });
        let plan = Plan { held_as: "accepted".into(), project: "shop".into(), title: "Fix it".into(), sentence: "fix the login test".into(), harness: Harness::Claude, profile: Profile::Chat, rollover: true, entrance: Entrance::Chat, origin: None, started_by: StartedBy::Chat, remote: false };
        let queued = HeldSession { session: "accepted".into(), state: SessionState::Queued, ..held(SESSION, "Fix it", StartedBy::Chat, Profile::Chat) };
        super::super::held_store::HeldStore::open(&dir).hold("", queued, Work { start: Some(plan), ..Work::default() });
        let d = daemon(&dir, 1, NOTHING).up();
        let begun = d.engine.begun.lock().unwrap()[0].clone();
        assert_eq!((begun.confined(), begun.started_by), (true, StartedBy::Chat));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04, D13: a chat-held turn is taken up again under the chat's
    /// limits, in a session of any profile, and on a machine with no sandbox
    /// not at all.
    #[test]
    fn oc04_a_chat_held_turn_goes_on_under_its_limits() {
        for h in [HeldSession { chat_turn: true, ..running() }, HeldSession { profile: Profile::Chat, ..running() }] {
            let dir = crashed_in("limits", h.clone());
            let d = daemon(&dir, 1, NOTHING).up();
            assert_eq!((d.engine.confined.lock().unwrap().len(), d.store.get(SESSION).unwrap().chat_turn), (1, h.chat_turn));
            let dir = crashed_in("limits", h);
            let d = daemon(&dir, 1, |e, _| e.sandbox = false).up();
            assert_eq!((d.ran(), d.told()[0].0), (vec![], End::GaveUp));
            let _ = std::fs::remove_dir_all(&dir);
        }
        let dir = crashed_in("limits", running());
        assert_eq!(daemon(&dir, 1, NOTHING).up().engine.confined.lock().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
