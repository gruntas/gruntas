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
//!   `super::start_place`.
//!
//! **What it keeps.** The held-session record (`HeldSessions`), which only
//! it writes, one session at a time (its `state` lock). The messages each
//! session has not read yet, by their ids: a message to an idle session is
//! read at once, as its next turn; one to a session running a turn, queued
//! or cloning waits here until that turn ends, and may be withdrawn until
//! then (`[Not that one]`). The chat-held turns each session has
//! outstanding (`HeldSession::chat_turn`).
//!
//! **Questions** a started session asks are handed to the question hold
//! (U09) through [`Events::asked`]: nothing here waits on them, and nothing
//! refuses them after a minute, as the start from another device's client
//! did (`commands::HOLD`).

use gruntas_client::direction::failure::{self, Fix, Refusal};
use gruntas_client::direction::hooks::{HeldQuestion, HeldSession, HeldSessions, PolicyAnswer, PolicyAsk, Profile, QuestionHold, Route, StartPolicy, StartedBy, Starter, Turn};
use gruntas_client::direction::{Act, Decision, Entrance, Harness, Origin, Request, SessionRef, SessionState, StoppedAll};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};

/// What a start runs: everything the engine needs to begin the session,
/// fixed when the start was accepted (the policy's answer included), so a
/// queued start never asks again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The id it is held under until its harness names its own: a queued or
    /// cloning start has no harness session yet.
    pub held_as: String,
    pub project: String,
    pub title: String,
    /// The person's own words: the first prompt.
    pub sentence: String,
    pub harness: Harness,
    pub profile: Profile,
    /// Always on for a started session (D2).
    pub rollover: bool,
    pub entrance: Entrance,
    pub origin: Option<Origin>,
    pub started_by: StartedBy,
}

/// A session begun: its harness's session id, and its worktree and branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Begun {
    pub session: String,
    pub worktree: String,
    pub branch: String,
}

/// This machine, as the start path drives it.
pub trait Engine: Send + Sync {
    /// Its name on the person's device list.
    fn machine(&self) -> String;
    /// A free slot for one more session to run.
    fn has_room(&self) -> bool;
    /// The harness a start runs on: `asked`, else the one `gruntas config
    /// set harness` set, else Claude Code.
    fn harness(&self, asked: Option<Harness>) -> Harness;
    /// Begin `plan`: get the project's clone when this machine has none
    /// (A08), make the worktree, pick the account, run the first turn.
    /// Answers once the turn has started; `events` hears of the session
    /// from then on (its questions, its turns' ends).
    fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal>;
    /// Run `text` as the next turn of the idle session `held`, under its
    /// own rollover and profile.
    fn deliver(&self, held: &HeldSession, text: &str) -> Result<(), Refusal>;
    /// Stop `held`, its worktree and branch kept.
    fn stop(&self, held: &HeldSession);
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
    /// how many of the person's own are left running everywhere.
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
    /// A queued or cloning start's id, to its harness's session id once it
    /// began: a route naming the first still finds it.
    alias: HashMap<String, String>,
    /// Sessions whose first turn ended before they were held: their end is
    /// taken up as they are.
    early: HashSet<String>,
}

struct Inner {
    policy: Arc<dyn StartPolicy>,
    hold: Arc<dyn QuestionHold>,
    held: Arc<dyn HeldSessions>,
    engine: Arc<dyn Engine>,
    place: Arc<dyn Place>,
    state: Mutex<State>,
}

/// What an engine tells the start path of a session it runs.
#[derive(Clone)]
pub struct Events {
    inner: Weak<Inner>,
    title: String,
}

impl Events {
    /// `session` asks the person `question`: handed to the hold (U09),
    /// which rings them and answers the session.
    pub fn asked(&self, session: &str, question: gruntas_client::protocol::Question) {
        if let Some(inner) = self.inner.upgrade() {
            let title = inner.held.get(session).map(|h| h.title).unwrap_or_else(|| self.title.clone());
            inner.hold.hold(HeldQuestion { session: session.to_string(), title, question });
        }
    }

    /// `session`'s turn ended: its next unread message runs, or it is idle.
    pub fn turn_ended(&self, session: &str) {
        if let Some(inner) = self.inner.upgrade() {
            inner.turn_ended(session);
        }
    }
}

/// The start path.
#[derive(Clone)]
pub struct StartPath {
    inner: Arc<Inner>,
}

impl StartPath {
    pub fn new(policy: Arc<dyn StartPolicy>, hold: Arc<dyn QuestionHold>, held: Arc<dyn HeldSessions>, engine: Arc<dyn Engine>, place: Arc<dyn Place>) -> StartPath {
        StartPath { inner: Arc::new(Inner { policy, hold, held, engine, place, state: Mutex::new(State::default()) }) }
    }

    /// What its engine is told sessions with.
    pub fn events(&self, title: &str) -> Events {
        Events { inner: Arc::downgrade(&self.inner), title: title.to_string() }
    }

    /// `session`'s turn ended (`Events::turn_ended`).
    pub fn turn_ended(&self, session: &str) {
        self.inner.turn_ended(session);
    }

    /// The ids of the messages `session` has not read yet, oldest first.
    pub fn unread(&self, session: &str) -> Vec<String> {
        let st = self.inner.lock();
        let session = st.alias.get(session).map(String::as_str).unwrap_or(session);
        st.inbox.get(session).map(|q| q.iter().map(|m| m.id.clone()).collect()).unwrap_or_default()
    }

    /// Begins the starts queued here while there is room (a session here
    /// ended, or its turn did).
    pub fn drain(&self) {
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

/// The refusal of an act this machine cannot carry out: a newer machine's.
pub fn cannot_do() -> Refusal {
    Refusal { code: "unknown_act".into(), line: "This machine cannot do that yet".into(), fix: Fix { label: "Update gruntas on it".into(), command: "gruntas upgrade".into() } }
}

/// The refusal of a route to a session no machine holds any more.
pub fn no_session() -> Refusal {
    Refusal { code: "no_session".into(), line: "That session is gone".into(), fix: Fix { label: "See what runs".into(), command: "gruntas status".into() } }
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

    /// The session `session` names here: itself, or what its queued start
    /// became.
    fn resolve(&self, session: &str) -> String {
        self.lock().alias.get(session).cloned().unwrap_or_else(|| session.to_string())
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

    fn events(self: &Arc<Self>, title: &str) -> Events {
        Events { inner: Arc::downgrade(self), title: title.to_string() }
    }

    fn start(self: &Arc<Self>, request: &Request, project: &str, title: &str, harness: Option<Harness>) -> Decision {
        let route = Route::Start { project: project.into(), title: title.into(), harness };
        let how = match self.place.place(project, self.may_leave(request)) {
            Placement::There(machine) => return self.place.forward(&machine, request, &route),
            Placement::NoClone => return Decision::Refused(failure::no_clone(project)),
            Placement::Untrusted => return Decision::Refused(failure::untrusted(project)),
            how => how,
        };
        let ask = PolicyAsk { turn: Turn::Start, project: project.into(), entrance: request.entrance.or_narrowest(), started_by: request.started_by().or_narrowest(), harness: self.engine.harness(harness.or(request.harness)), session: None, origin: request.origin.clone(), from_here: !request.remote };
        let profile = match self.policy.may(&ask) {
            PolicyAnswer::Refuse(r) => return Decision::Refused(r),
            PolicyAnswer::Allow(p) => p.or_narrowest(),
        };
        // A start held to a chat's limits is chat-started, whoever asked.
        let started_by = if profile == Profile::Chat { StartedBy::Chat } else { ask.started_by };
        let plan = Plan { held_as: gruntas_store::new_id(), project: project.into(), title: title.into(), sentence: request.sentence.clone(), harness: ask.harness, profile, rollover: true, entrance: ask.entrance, origin: request.origin.clone(), started_by };
        let machine = self.engine.machine();
        let waiting = |state: SessionState| HeldSession {
            session: plan.held_as.clone(),
            title: plan.title.clone(),
            project: plan.project.clone(),
            machine: machine.clone(),
            worktree: String::new(),
            branch: String::new(),
            entrance: plan.entrance,
            origin: plan.origin.clone(),
            harness: plan.harness,
            profile: plan.profile,
            rollover: plan.rollover,
            started_by: plan.started_by,
            started_ms: now_ms(),
            state,
            chat_turn: false,
        };
        match how {
            Placement::Here if self.engine.has_room() => match self.begin(&plan) {
                Ok(held) => Decision::Started(session_ref(&held)),
                Err(r) => Decision::Refused(r),
            },
            // Room taken since the Placer looked: queued here all the same.
            Placement::Here | Placement::Queued => {
                let held = waiting(SessionState::Queued);
                self.held.put(held.clone());
                self.lock().queue.push_back(plan);
                Decision::Started(SessionRef { notice: Some(failure::queued(&machine)), ..session_ref(&held) })
            }
            _ => {
                let held = waiting(SessionState::Cloning);
                self.held.put(held.clone());
                let me = Arc::clone(self);
                std::thread::spawn(move || me.begin_waiting(plan));
                Decision::Started(session_ref(&held))
            }
        }
    }

    /// `plan` begun on this machine, and held as running.
    fn begin(self: &Arc<Self>, plan: &Plan) -> Result<HeldSession, Refusal> {
        let begun = self.engine.begin(plan, self.events(&plan.title))?;
        let held = HeldSession {
            session: begun.session.clone(),
            title: plan.title.clone(),
            project: plan.project.clone(),
            machine: self.engine.machine(),
            worktree: begun.worktree,
            branch: begun.branch,
            entrance: plan.entrance,
            origin: plan.origin.clone(),
            harness: plan.harness,
            profile: plan.profile,
            rollover: plan.rollover,
            started_by: plan.started_by,
            started_ms: now_ms(),
            state: SessionState::Running,
            chat_turn: false,
        };
        let mut st = self.lock();
        // Held under its harness's id from now on; anything said to it while
        // it waited stays unread until this first turn ends.
        if begun.session != plan.held_as {
            if let Some(waiting) = self.held.get(&plan.held_as) {
                self.held.remove(&waiting.session);
            }
            st.alias.insert(plan.held_as.clone(), begun.session.clone());
            if let Some(q) = st.inbox.remove(&plan.held_as) {
                st.inbox.insert(begun.session.clone(), q);
            }
            if st.chat_running.remove(&plan.held_as) {
                st.chat_running.insert(begun.session.clone());
            }
        }
        // A chat-held message sent while it waited keeps it marked.
        let chat_turn = st.inbox.get(&begun.session).is_some_and(|q| q.iter().any(|m| m.chat));
        let held = HeldSession { chat_turn, ..held };
        self.held.put(held.clone());
        let early = st.early.remove(&begun.session);
        drop(st);
        if early {
            self.turn_ended(&begun.session);
            return Ok(self.held.get(&begun.session).unwrap_or(held));
        }
        Ok(held)
    }

    /// A queued or cloning start begun, or failed with its work kept.
    fn begin_waiting(self: &Arc<Self>, plan: Plan) {
        if self.held.get(&plan.held_as).is_none_or(|h| h.state == SessionState::Ended) {
            return;
        }
        if let Err(r) = self.begin(&plan) {
            eprintln!("gruntas: the session {:?} did not start: {}", plan.title, r.line);
            if let Some(h) = self.held.get(&plan.held_as) {
                self.held.put(HeldSession { state: SessionState::Failed, ..h });
            }
        }
    }

    fn drain(self: &Arc<Self>) {
        while self.engine.has_room() {
            let Some(plan) = self.lock().queue.pop_front() else { return };
            self.begin_waiting(plan);
        }
    }

    /// The session a route names, held here; or the decision when another
    /// machine holds it, or none does.
    fn held_here(&self, request: &Request, session: &str, route: &Route) -> Result<HeldSession, Box<Decision>> {
        if let Some(h) = self.held.get(&self.resolve(session)) {
            return Ok(h);
        }
        // Another machine's: never on the word of an origin this machine
        // does not hold (`Starter`'s placing rule).
        if !self.may_leave(request) {
            return Err(Box::new(Decision::Refused(no_session())));
        }
        match self.place.holder(session) {
            Some(machine) => Err(Box::new(self.place.forward(&machine, request, route))),
            None => Err(Box::new(Decision::Refused(no_session()))),
        }
    }

    fn message(&self, request: &Request, session: &str) -> Decision {
        let route = Route::Continue { session: session.into(), act: Act::Message };
        let held = match self.held_here(request, session, &route) {
            Ok(h) => h,
            Err(d) => return *d,
        };
        if held.state == SessionState::Ended {
            return Decision::Refused(no_session());
        }
        if let Err(r) = self.engine.may_steer(request, &held) {
            return Decision::Refused(r);
        }
        let ask = PolicyAsk { turn: Turn::Turn, project: held.project.clone(), entrance: request.entrance.or_narrowest(), started_by: held.started_by.or_narrowest(), harness: held.harness, session: Some(held.session.clone()), origin: request.origin.clone(), from_here: !request.remote };
        let chat = match self.policy.may(&ask) {
            PolicyAnswer::Refuse(r) => return Decision::Refused(r),
            PolicyAnswer::Allow(p) => p.or_narrowest() == Profile::Chat,
        };
        let m = Message { id: gruntas_store::new_id(), text: request.sentence.clone(), chat };
        let mut st = self.lock();
        // Re-read under the lock: the record's one writer is here.
        let mut held = self.held.get(&held.session).unwrap_or(held);
        // Marked before the harness has it, so no call its turn makes finds
        // the mark unset (`HeldSession::chat_turn`).
        if chat && !held.chat_turn {
            held.chat_turn = true;
            self.held.put(held.clone());
        }
        let id = m.id.clone();
        if held.state == SessionState::Idle {
            if let Err(r) = self.engine.deliver(&held, &m.text) {
                if chat && st.inbox.get(&held.session).is_none_or(|q| !q.iter().any(|m| m.chat)) && !st.chat_running.contains(&held.session) {
                    held.chat_turn = false;
                    self.held.put(held);
                }
                return Decision::Refused(r);
            }
            if chat {
                st.chat_running.insert(held.session.clone());
            } else {
                st.chat_running.remove(&held.session);
            }
            held.state = SessionState::Running;
            self.held.put(held.clone());
        } else {
            st.inbox.entry(held.session.clone()).or_default().push_back(m);
        }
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
        let held = self.end(held);
        self.drain();
        Decision::Sent(SessionRef { act: Act::Stop, ..session_ref(&held) })
    }

    /// `held` stopped and held as ended, its worktree and branch kept.
    fn end(&self, held: HeldSession) -> HeldSession {
        let mut st = self.lock();
        let waiting = matches!(held.state, SessionState::Queued | SessionState::Cloning);
        st.queue.retain(|p| p.held_as != held.session);
        st.inbox.remove(&held.session);
        st.chat_running.remove(&held.session);
        if !waiting {
            self.engine.stop(&held);
        }
        let held = HeldSession { state: SessionState::Ended, chat_turn: false, ..held };
        self.held.put(held.clone());
        held
    }

    fn withdraw(&self, request: &Request, session: &str, message: &str) -> Decision {
        let route = Route::Withdraw { session: session.into(), message: message.into() };
        let held = match self.held_here(request, session, &route) {
            Ok(h) => h,
            Err(d) => return *d,
        };
        let mut st = self.lock();
        let q = st.inbox.entry(held.session.clone()).or_default();
        let taken = q.iter().position(|m| m.id == message).and_then(|i| q.remove(i));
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
        let mut stopped = Vec::new();
        for held in self.held.list() {
            if held.state == SessionState::Ended {
                continue;
            }
            if self.engine.may_steer(request, &held).is_err() {
                continue;
            }
            stopped.push(SessionRef { act: Act::Stop, ..session_ref(&self.end(held)) });
        }
        let mut all = StoppedAll { stopped, left_running: 0 };
        if self.may_leave(request) {
            let elsewhere = self.place.stop_all_elsewhere(request);
            all.stopped.extend(elsewhere.stopped);
            all.left_running = elsewhere.left_running;
        }
        Decision::StoppedAll(all)
    }

    /// `session`'s turn ended: its next unread message runs as the next
    /// turn, or, with none, it is idle and its chat-turn mark cleared.
    fn turn_ended(self: &Arc<Self>, session: &str) {
        let session = self.resolve(session);
        let mut st = self.lock();
        let Some(mut held) = self.held.get(&session) else {
            st.early.insert(session);
            return;
        };
        if held.state == SessionState::Ended {
            return;
        }
        st.chat_running.remove(&session);
        while let Some(next) = st.inbox.get_mut(&session).and_then(VecDeque::pop_front) {
            held.state = SessionState::Idle;
            match self.engine.deliver(&held, &next.text) {
                Ok(()) => {
                    if next.chat {
                        st.chat_running.insert(session.clone());
                    }
                    held.state = SessionState::Running;
                    held.chat_turn = next.chat || st.inbox.get(&session).is_some_and(|q| q.iter().any(|m| m.chat));
                    self.held.put(held);
                    return;
                }
                Err(r) => eprintln!("gruntas: a message to the session {:?} was not delivered: {}", held.title, r.line),
            }
        }
        held.state = SessionState::Idle;
        held.chat_turn = false;
        self.held.put(held);
        drop(st);
        self.drain();
    }
}

/// A fake engine and a fake Placer, for the start path's tests and the
/// units that build on it (U11's local path).
pub mod fakes {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
        pub steer: Option<Refusal>,
    }

    impl FakeEngine {
        pub fn new(room: usize) -> FakeEngine {
            FakeEngine { room: AtomicUsize::new(room), turns: Mutex::new(Vec::new()), begun: Mutex::new(Vec::new()), stopped: Mutex::new(Vec::new()), steer: None }
        }
    }

    impl Engine for FakeEngine {
        fn machine(&self) -> String {
            "studio".into()
        }
        fn has_room(&self) -> bool {
            self.room.load(Ordering::SeqCst) > 0
        }
        fn harness(&self, asked: Option<Harness>) -> Harness {
            asked.unwrap_or(Harness::Claude)
        }
        fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal> {
            self.room.fetch_sub(1, Ordering::SeqCst);
            self.begun.lock().unwrap().push(plan.clone());
            let session = gruntas_store::new_id();
            let hex = &session[session.len() - 8..];
            if plan.sentence.contains("ask") {
                let q = gruntas_client::protocol::Question { id: "q1".into(), header: String::new(), question: "Which way?".into(), options: vec![], multi_select: false, secret: false };
                events.asked(&session, q);
            }
            Ok(Begun { session: session.clone(), worktree: format!("/home/someone/.gruntas/worktrees/{}/{hex}", plan.project), branch: format!("gruntas/{hex}") })
        }
        fn deliver(&self, held: &HeldSession, text: &str) -> Result<(), Refusal> {
            self.turns.lock().unwrap().push((held.session.clone(), text.into(), held.rollover, held.profile));
            Ok(())
        }
        fn stop(&self, held: &HeldSession) {
            self.room.fetch_add(1, Ordering::SeqCst);
            self.stopped.lock().unwrap().push(held.session.clone());
        }
        fn may_steer(&self, _request: &Request, _held: &HeldSession) -> Result<(), Refusal> {
            self.steer.clone().map_or(Ok(()), Err)
        }
    }

    /// The Placer, answering `placement` to every start, and keeping what it
    /// was asked to send elsewhere.
    pub struct FakePlace {
        pub placement: Mutex<Placement>,
        /// What `place` was asked: the project, and whether it may leave.
        pub asked: Mutex<Vec<(String, bool)>>,
        pub forwarded: Mutex<Vec<(String, Route)>>,
        pub holder: Option<String>,
    }

    impl FakePlace {
        pub fn new(placement: Placement) -> FakePlace {
            FakePlace { placement: Mutex::new(placement), asked: Mutex::new(Vec::new()), forwarded: Mutex::new(Vec::new()), holder: None }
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
        fn forward(&self, machine: &str, _request: &Request, route: &Route) -> Decision {
            self.forwarded.lock().unwrap().push((machine.into(), route.clone()));
            Decision::Started(SessionRef { machine: Some(machine.into()), ..gruntas_client::direction::fake::session_ref() })
        }
        fn holder(&self, _session: &str) -> Option<String> {
            self.holder.clone()
        }
        fn stop_all_elsewhere(&self, _request: &Request) -> StoppedAll {
            StoppedAll { stopped: Vec::new(), left_running: 2 }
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
        let (engine, place, held, hold, policy) = (Arc::new(FakeEngine::new(room)), Arc::new(FakePlace::new(placement)), Arc::new(held), Arc::new(FakeHold::default()), Arc::new(policy));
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
        let mut engine = FakeEngine::new(1);
        engine.steer = Some(no_session());
        let held = Arc::new(FakeHeld::with(vec![held(SESSION, "Ship it", StartedBy::Terminal, Profile::Safe)]));
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), held.clone(), Arc::new(engine), Arc::new(FakePlace::new(Placement::Here)));
        for act in [Act::Message, Act::Stop] {
            assert!(matches!(path.start(&Request::new("x", Entrance::Mcp), &Route::Continue { session: SESSION.into(), act }), Decision::Refused(_)));
        }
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
}
