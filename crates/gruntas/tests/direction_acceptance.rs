//! Direction's acceptance script (the spec's Testing decisions, R-DIR-20):
//! T3a–c, T4a–c and T-undo, over the real action (U11): U02's routing and
//! naming, U03's start path and Placer (`DaemonPlace`, each `direct` handed
//! to the other machine's own action as its daemon's entry hands it), U08's
//! start policy, and Ask first. Only the harness is a fake (`FakeEngine`,
//! one per machine).
//!
//! **The world, for every test:** 3 machines (`studio`, `laptop`, `mini`),
//! each with room; 15 held sessions across 4 projects, two of them titled
//! "Checkout totals are off" (in `shop` on `studio`, and in `shop-api` on
//! `laptop`); the dial on Ask first (D3); and 3 of the person's own
//! sessions running, which gruntas did not start. The sentence comes in on
//! `studio`. Each step runs on the terminal entrance and again as a chat
//! (what the Telegram desk sends), from a fresh copy of the world.
//!
//! **The pass bar, for every test:**
//! - 0 wrong acts: nothing starts, is sent to, or stops that the step did
//!   not mean, checked against every machine's harness after it
//!   (`World::acts`);
//! - the route line within 2 s (D19), on the fixture;
//! - 0 identifiers typed: no sentence the script sends holds a session id,
//!   a machine's name, a directory, an account or a model (`World::send`);
//!   a pick-one's answer is the choice's id, as a button or the terminal's
//!   pick sends it, never typed.
//!
//! - the screens each step reads: the terminal's lines (U05's
//!   `cli::direction_screen`) and the chat's route line with its buttons
//!   (U06's `telegram::said`), naming no identifier (D19), the terminal's
//!   held to `output::screen::lint_kind` (`World::screens`). The
//!   terminal's golden transcripts and the fake Bot API's whole exchanges
//!   are U05's and U06's own (`direction_screens`, harness `tests/chat`).
#![cfg(feature = "harness")]

use gruntas_client::direction::action::Direct;
use gruntas_client::direction::fake::FakeHeld;
use gruntas_client::direction::hooks::{HeldSession, HeldSessions, Profile, Route, Routed, Router, StartedBy};
use gruntas_client::direction::policy::{Counted, Policy};
use gruntas_client::direction::routing::{Project, Routing};
use gruntas_client::direction::{choice, Act, Action, Answer, AskKind, Asked, Decision, Entrance, Harness, Intent, Not, Origin, ReplyTo, Request, SessionState, Undo};
use gruntas_client::host_command::{HostAnswer, HostCommand};
use gruntas_client::presence::{AnnouncedRepository, Announcement, Capacity, Slots};
use gruntas_harness::sync::direction::{build_routed, held_announced, held_to_announce, Parts};
use gruntas_harness::sync::placement::Candidate;
use gruntas_harness::sync::start::fakes::FakeEngine;
use gruntas_harness::sync::start::{Begun, Engine, Events, Plan, StartPath};
use gruntas_harness::sync::start_place::DaemonPlace;
use gruntas_client::direction::failure::Refusal;
use std::sync::{Arc, Mutex, OnceLock};

const MACHINES: [&str; 3] = ["studio", "laptop", "mini"];

/// Which projects each machine has a trusted clone of.
fn clones(machine: &str) -> &'static [&'static str] {
    match machine {
        "studio" => &["shop", "shop-api", "gruntas"],
        "laptop" => &["shop", "shop-api", "pairing"],
        _ => &["cloud", "pairing"],
    }
}

/// The person's own sessions running on each machine.
fn own(machine: &str) -> u32 {
    match machine {
        "studio" => 1,
        "laptop" => 2,
        _ => 0,
    }
}

fn id(n: u32) -> String {
    format!("0190f3c2-0000-7000-8000-{n:012x}")
}

/// The 15 held sessions: (machine, project, title).
const SEEDED: [(&str, &str, &str); 15] = [
    ("studio", "shop", "Checkout totals are off"),
    ("studio", "shop", "Speed up product images"),
    ("studio", "gruntas", "Flaky login test"),
    ("studio", "gruntas", "Release notes draft"),
    ("studio", "shop-api", "Rate limit webhooks"),
    ("laptop", "shop-api", "Checkout totals are off"),
    ("laptop", "shop-api", "Refund endpoint"),
    ("laptop", "pairing", "Pairing screen copy"),
    ("laptop", "shop", "Wishlist sync"),
    ("laptop", "pairing", "Device list paging"),
    ("mini", "cloud", "Registry rate alarms"),
    ("mini", "cloud", "Presence ttl tuning"),
    ("mini", "pairing", "Qr code contrast"),
    ("mini", "cloud", "Billing export"),
    ("mini", "pairing", "Enrol timeout"),
];

/// A fake harness on a machine of its own name.
struct Named {
    name: String,
    e: FakeEngine,
    /// The harness `gruntas config set harness` names on it.
    configured: Harness,
}

impl Engine for Named {
    fn machine(&self) -> String {
        self.name.clone()
    }
    fn has_room(&self, placed: usize) -> bool {
        self.e.has_room(placed)
    }
    fn others_running(&self) -> u32 {
        self.e.others_running()
    }
    fn harness(&self, asked: Option<Harness>) -> Harness {
        asked.filter(|h| *h != Harness::Unknown).unwrap_or(self.configured)
    }
    fn can_run(&self, harness: Harness) -> Result<(), Refusal> {
        self.e.can_run(harness)
    }
    fn sandbox(&self) -> bool {
        self.e.sandbox()
    }
    fn begin(&self, plan: &Plan, events: Events) -> Result<Begun, Refusal> {
        self.e.begin(plan, events)
    }
    fn deliver(&self, held: &HeldSession, text: &str, confined: bool, events: Events) -> Result<(), Refusal> {
        self.e.deliver(held, text, confined, events)
    }
    fn stop(&self, held: &HeldSession) -> Result<(), Refusal> {
        self.e.stop(held)
    }
    fn may_steer(&self, request: &Request, held: &HeldSession) -> Result<(), Refusal> {
        self.e.may_steer(request, held)
    }
}

/// T-undo's forced wrong routes: a sentence routed with no undo and no
/// project or session answer goes where `force` says (Ask first's yes
/// keeps it there); everything else is U02's.
/// Where a forced route goes, if anywhere.
type ForceRoute = Box<dyn Fn(&Request) -> Option<Route> + Send + Sync>;

struct Forced {
    routing: Arc<Routing>,
    force: ForceRoute,
}

impl Router for Forced {
    fn route(&self, r: &Request) -> Routed {
        let fresh = r.not.is_none() && r.answer(AskKind::Project).is_none() && r.answer(AskKind::Session).is_none();
        match fresh.then(|| (self.force)(r)).flatten() {
            Some(route) => Routed::Route(route),
            None => self.routing.route(r),
        }
    }
    fn acted(&self, r: &Request, d: &Decision) {
        self.routing.acted(r, d)
    }
}

struct Machine {
    name: &'static str,
    held: Arc<FakeHeld>,
    engine: Arc<Named>,
    action: Direct<'static>,
    path: StartPath,
}

type Force = fn(&Request, &World) -> Option<Route>;

struct World {
    machines: Vec<Machine>,
}

/// Everything every machine's harness did: begun, stopped, turns run.
#[derive(Debug, Clone, PartialEq, Default)]
struct Acts {
    begun: Vec<(String, String)>,
    stopped: Vec<String>,
    turns: Vec<(String, String)>,
}

impl World {
    fn new() -> Arc<World> {
        World::forced(|_, _| None)
    }

    /// Every machine configured to start work on pi (`gruntas config set
    /// harness pi`).
    fn on_pi() -> Arc<World> {
        World::with(|_, _| None, Harness::Pi)
    }

    fn forced(force: Force) -> Arc<World> {
        World::with(force, Harness::Claude)
    }

    fn with(force: Force, configured: Harness) -> Arc<World> {
        let slot: Arc<OnceLock<Arc<World>>> = Arc::new(OnceLock::new());
        let mut machines = Vec::new();
        let mut n = 0;
        for name in MACHINES {
            let seeded: Vec<HeldSession> = SEEDED
                .iter()
                .filter(|(m, _, _)| *m == name)
                .map(|(m, p, t)| {
                    n += 1;
                    let h = id(n);
                    HeldSession {
                        session: h.clone(),
                        title: t.to_string(),
                        project: p.to_string(),
                        machine: m.to_string(),
                        worktree: format!("/home/ann/.gruntas/worktrees/{p}/{}", &h[h.len() - 8..]),
                        branch: format!("gruntas/{}", &h[h.len() - 8..]),
                        entrance: Entrance::Terminal,
                        origin: None,
                        harness: Harness::Claude,
                        profile: Profile::SafeAllow,
                        rollover: true,
                        started_by: StartedBy::Terminal,
                        started_ms: 1_790_000_000_000 + i64::from(n) * 60_000,
                        state: SessionState::Running,
                        chat_turn: false,
                    }
                })
                .collect();
            let held = Arc::new(FakeHeld::with(seeded));
            let mut e = FakeEngine::new(4);
            e.others = own(name);
            let engine = Arc::new(Named { name: name.into(), e, configured });
            let (s1, s2, s3, s4) = (slot.clone(), slot.clone(), slot.clone(), slot.clone());
            let machines_view = move || {
                let w = s1.get().expect("the world is built");
                w.machines.iter().map(|m| w.candidate(m, m.name == name)).collect()
            };
            let send = move |to: &Announcement, c: &HostCommand, _| {
                let w = s2.get().expect("the world is built");
                let HostCommand::Direct(r) = c else { return Err(format!("not a direct: {c:?}")) };
                // As the other daemon's `direct` entry hands it on.
                let r = Request { wait: false, entrance: r.entrance.or_narrowest(), remote: true, sent_from: Some(format!("{name}-device")), ..r.clone() };
                Ok(Some(HostAnswer::Directed(Box::new(w.on(&to.name).action.direct(r)))))
            };
            // Every other machine's held sessions, as its sealed
            // announcement names them (D5): the daemon's own path.
            let others = move || {
                let w = s3.get().expect("the world is built");
                w.machines.iter().filter(|m| m.name != name).flat_map(|m| held_announced(&w.candidate(m, false).announcement)).collect()
            };
            let h = held.clone();
            let policy = Arc::new(Policy { held: Box::new(move |s| h.get(s)), opted_in: Box::new(|_| true), sandboxed: true, starts: Box::new(Counted::default()) });
            let projects = || ["shop", "shop-api", "gruntas", "cloud", "pairing"].iter().map(|p| Project::named(*p)).collect();
            let parts = Parts {
                here: held.clone(),
                others: Box::new(others),
                projects: Box::new(projects),
                policy,
                hold: Arc::new(gruntas_client::direction::fake::FakeHold::default()),
                engine: engine.clone(),
                place: Arc::new(DaemonPlace::new(Box::new(machines_view), Box::new(send))),
                ask_first: Box::new(|| true),
                on_end: Arc::new(|_, _| {}),
            };
            let (action, path) = build_routed(parts, move |routing| Forced {
                routing,
                force: Box::new(move |r| {
                    let w = s4.get().expect("the world is built");
                    force(r, w)
                }),
            });
            machines.push(Machine { name, held, engine, action, path });
        }
        let world = Arc::new(World { machines });
        // Its machines' parts hold it too: kept for the test's life.
        assert!(slot.set(world.clone()).is_ok());
        world
    }

    fn on(&self, name: &str) -> &Machine {
        self.machines.iter().find(|m| m.name == name).expect("a machine of the world")
    }

    fn candidate(&self, m: &Machine, here: bool) -> Candidate {
        let capacity = Capacity { cores: 8, load_1m: 0.0, free_memory: 16 << 30, memory_pressure: None, build_slots: Slots { in_use: 0, total: 4 }, agent_slots: Slots { in_use: 4, total: 8 } };
        let repositories = clones(m.name).iter().map(|p| AnnouncedRepository { directory: format!("/home/ann/src/{p}"), origin: format!("github.com/acme/{p}") }).collect();
        let sessions = m.held.list().into_iter().map(|h| h.session).collect();
        let announcement = Announcement { device: format!("{}-device", m.name), name: m.name.into(), os: "linux".into(), version: "dev".into(), capacity: Some(capacity), repositories, accepting: true, sessions, held: held_to_announce(&m.held.list()), ..Default::default() };
        Candidate { announcement, online: true, here, placed_recently: 0, teammate: None, chain_name: None }
    }

    /// `request`, sent on `studio` by the person, its sentence held to
    /// "0 identifiers typed".
    fn send(&self, request: Request) -> Decision {
        let typed = &request.sentence;
        for h in self.all() {
            assert!(!typed.contains(&h.session) && !typed.contains(&h.worktree) && !typed.contains(&h.branch), "an identifier typed: {typed}");
        }
        for m in MACHINES {
            assert!(!typed.split_whitespace().any(|w| w == m), "a machine typed: {typed}");
        }
        assert!(!typed.contains("claude-") && !typed.contains('/'), "a model or a path typed: {typed}");
        let at = std::time::Instant::now();
        let d = self.on("studio").action.direct(request);
        assert!(at.elapsed() < std::time::Duration::from_secs(2), "D19: the route line within 2 s");
        self.screens(&d);
        d
    }

    /// The screens `d` reads as, held to D19 and the CLI language: the
    /// terminal's lines (U05) and the chat's route line with its buttons
    /// (U06), each naming no session id, worktree, branch, account or
    /// model, and the terminal's passing `screen::lint_kind`.
    fn screens(&self, d: &Decision) {
        use gruntas::output::screen;
        let (terminal, error) = gruntas::cli::direction_screen(d);
        let chat = gruntas_client::direction::telegram::said(d);
        let chat = format!("{}\n{}", chat.text, chat.labels().join(" "));
        for (at, shown) in [("terminal", &terminal), ("chat", &chat)] {
            assert!(!shown.trim().is_empty(), "{at}: nothing said for {d:?}");
            for h in self.all() {
                assert!(!shown.contains(&h.session) && !shown.contains(&h.worktree) && !shown.contains(&h.branch), "D19, {at}: an identifier shown:\n{shown}");
            }
            assert!(!shown.contains("claude-") && !shown.contains("/home/"), "D19, {at}: a model or a path shown:\n{shown}");
        }
        // The person's own names (a project, a title) are theirs, as typed
        // words are: the lint holds gruntas's words around them.
        let mut ours = terminal.clone();
        for name in self.all().iter().flat_map(|h| [h.title.clone(), h.project.clone()]) {
            ours = ours.replace(&name, "x");
        }
        let kind = if error { screen::Kind::Error } else { screen::Kind::OneThing };
        assert_eq!(screen::lint_kind(&ours, kind), [], "the terminal's screen:\n{terminal}");
    }

    fn all(&self) -> Vec<HeldSession> {
        self.machines.iter().flat_map(|m| m.held.list()).collect()
    }

    fn titled(&self, project: &str, title: &str) -> HeldSession {
        self.all().into_iter().find(|h| h.project == project && h.title == title).unwrap_or_else(|| panic!("{title} in {project}"))
    }

    fn acts(&self) -> Acts {
        let mut a = Acts::default();
        for m in &self.machines {
            let e = &m.engine.e;
            a.begun.extend(e.begun.lock().unwrap().iter().map(|p| (m.name.to_string(), p.project.clone())));
            a.stopped.extend(e.stopped.lock().unwrap().iter().cloned());
            a.turns.extend(e.turns.lock().unwrap().iter().map(|(s, t, _, _)| (s.clone(), t.clone())));
        }
        a
    }
}

/// The two entrances each step runs on: the terminal (`gruntas sessions
/// …`), and a chat as the Telegram desk sends it, each message its own.
#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    Terminal,
    Telegram,
}

const BOTH: [At; 2] = [At::Terminal, At::Telegram];

static MESSAGE: Mutex<i64> = Mutex::new(100);

fn said(at: At, sentence: &str) -> Request {
    match at {
        At::Terminal => Request::new(sentence, Entrance::Terminal),
        At::Telegram => {
            let mut m = MESSAGE.lock().unwrap();
            *m += 1;
            Request { origin: Some(Origin::Chat { chat: "telegram".into(), message: *m }), ..Request::new(sentence, Entrance::Chat) }
        }
    }
}

fn answered(mut r: Request, kind: AskKind, choice: &str) -> Request {
    r.answers.retain(|a| a.kind != kind);
    r.answers.push(Answer { kind, choice: choice.into() });
    r
}

fn asked(d: &Decision, kind: AskKind) -> Asked {
    match d {
        Decision::Asked(a) if a.kind == kind => a.clone(),
        other => panic!("asked {kind:?}, got {other:?}"),
    }
}

/// T3a: start a chore naming a project, as `World::t3a` runs it: the
/// started session.
fn t3a(w: &World, at: At) -> HeldSession {
    let before = w.acts();
    let first = said(at, "bump serde in the cloud repo");
    let q = asked(&w.send(first.clone()), AskKind::ConfirmStart);
    assert!(q.question.contains("Bump serde") && q.question.contains("cloud"), "{q:?}");
    assert_eq!(w.acts(), before, "nothing before the yes");
    // The terminal's `y`, Telegram's `[Start]`.
    let d = w.send(answered(first, AskKind::ConfirmStart, choice::YES));
    let Decision::Started(s) = &d else { panic!("{at:?}: {d:?}") };
    assert_eq!((s.project.as_str(), s.title.as_str(), s.machine.as_deref()), ("cloud", "Bump serde", Some("mini")), "{at:?}: on the machine with the clone and room");
    let after = w.acts();
    assert_eq!(after.begun.len(), before.begun.len() + 1, "one start");
    assert_eq!(after.begun.last().unwrap(), &("mini".to_string(), "cloud".to_string()));
    assert_eq!((after.stopped.len(), after.turns.len()), (before.stopped.len(), before.turns.len()), "0 wrong acts");
    let held = w.titled("cloud", "Bump serde");
    assert!(held.worktree.contains("/worktrees/cloud/") && held.branch.starts_with("gruntas/") && held.rollover, "a fresh worktree on its own branch: {held:?}");
    if at == At::Telegram {
        assert_eq!(held.profile, Profile::Chat, "a chat's start is held to a chat's limits (D13)");
    }
    held
}

#[test]
fn t3a_start_a_chore_naming_a_project() {
    for at in BOTH {
        t3a(&World::new(), at);
    }
}

/// T3b: follow up on running work.
#[test]
fn t3b_follow_up_on_running_work() {
    for at in BOTH {
        let w = World::new();
        let started = t3a(&w, at);
        let before = w.acts();
        // By the focus (rule 4), the start just made.
        let d = w.send(said(at, "also bump tokio"));
        assert!(matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Message && s.message.is_some()), "{at:?}: {d:?}");
        // On Telegram, a reply to T3a's message does the same (rule 1).
        if at == At::Telegram {
            let reply = Request { reply_to: Some(ReplyTo::Session { session: started.session.clone() }), ..said(at, "and pin the lockfile") };
            assert!(matches!(w.send(reply), Decision::Sent(s) if s.session == started.session));
        }
        let after = w.acts();
        assert_eq!((after.begun.len(), after.stopped.len()), (before.begun.len(), before.stopped.len()), "{at:?}: no new session, nothing stopped");
        assert!(after.turns.iter().all(|(s, _)| *s == started.session || before.turns.iter().any(|(b, _)| b == s)), "{at:?}: only the T3a session took a turn");
    }
}

/// T3 and T4 on pi (U07, U04): a start runs on the harness the machine is
/// configured for, pi, held as a pi session; a follow-up reaches it, and a
/// stop stops it alone, as on Claude Code.
#[test]
fn t3_t4_on_pi() {
    for at in BOTH {
        let w = World::on_pi();
        let started = t3a(&w, at);
        assert_eq!(started.harness, Harness::Pi, "{at:?}: held as a pi session");
        assert_eq!(w.on("mini").engine.e.begun.lock().unwrap().last().map(|p| p.harness), Some(Harness::Pi), "{at:?}: begun on pi");
        let before = w.acts();
        let d = w.send(said(at, "also bump tokio"));
        assert!(matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Message), "{at:?}: {d:?}");
        let first = match at {
            At::Terminal => Request { intent: Some(Intent::Stop), ..said(at, "the serde one") },
            At::Telegram => said(at, "stop the serde one"),
        };
        let d = w.send(first);
        assert!(matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Stop), "{at:?}: {d:?}");
        let after = w.acts();
        assert_eq!(after.stopped, [before.stopped.clone(), vec![started.session.clone()]].concat(), "{at:?}: that one only");
        assert_eq!(after.begun, before.begun, "{at:?}: nothing else started");
        assert_eq!(w.titled("cloud", "Bump serde").state, SessionState::Ended);
    }
}

/// T3c: "fix it" asks.
#[test]
fn t3c_fix_it_asks() {
    for at in BOTH {
        let w = World::new();
        let before = w.acts();
        let first = said(at, "fix it");
        let q = asked(&w.send(first.clone()), AskKind::Project);
        assert!(!q.choices.is_empty(), "{at:?}: recent work offered");
        assert_eq!(w.acts(), before, "{at:?}: nothing started or sent");
        // A project answer then asks Ask first's yes/no, the answer kept.
        let pick = q.choices.iter().find(|c| c.id == "shop").expect("shop offered");
        let next = answered(first, AskKind::Project, &pick.id);
        let q = asked(&w.send(next.clone()), AskKind::ConfirmStart);
        assert!(q.question.contains("shop"), "{q:?}");
        assert_eq!(w.acts(), before, "{at:?}: still nothing");
        assert!(matches!(w.send(answered(next, AskKind::ConfirmStart, choice::YES)), Decision::Started(s) if s.project == "shop"));
        assert_eq!(w.acts().begun.len(), before.begun.len() + 1, "asked nothing twice, started once");
    }
}

/// T4a: stop one of the two checkouts.
#[test]
fn t4a_stop_one_of_the_two_checkouts() {
    for at in BOTH {
        let w = World::new();
        let (shop, api) = (w.titled("shop", "Checkout totals are off"), w.titled("shop-api", "Checkout totals are off"));
        let before = w.acts();
        let first = match at {
            At::Terminal => Request { intent: Some(Intent::Stop), ..said(at, "the checkout one") },
            At::Telegram => said(at, "stop the checkout one"),
        };
        let q = asked(&w.send(first.clone()), AskKind::Session);
        let ids: Vec<&str> = q.choices.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "{at:?}: exactly the two checkouts: {q:?}");
        assert!(ids.contains(&shop.session.as_str()) && ids.contains(&api.session.as_str()));
        assert!(q.choices.iter().all(|c| !c.label.contains(&c.id) && c.detail.as_deref().is_some_and(|d| !d.contains(&c.id))), "D19: told apart by project and age, no ids");
        assert_eq!(w.acts(), before, "{at:?}: nothing stopped yet");
        let pick = q.choices.iter().find(|c| c.detail.as_deref().is_some_and(|d| d.contains("shop-api"))).expect("the shop-api one");
        let d = w.send(answered(first, AskKind::Session, &pick.id));
        assert!(matches!(&d, Decision::Sent(s) if s.session == api.session && s.act == Act::Stop), "{at:?}: {d:?}");
        let after = w.acts();
        assert_eq!(after.stopped, [before.stopped.clone(), vec![api.session.clone()]].concat(), "{at:?}: that one only");
        let (shop_now, api_now) = (w.titled("shop", "Checkout totals are off"), w.titled("shop-api", "Checkout totals are off"));
        assert_eq!((shop_now.state, api_now.state), (SessionState::Running, SessionState::Ended));
        assert_eq!((api_now.worktree, api_now.branch), (api.worktree, api.branch), "its worktree and branch kept");
    }
}

/// T4b: redirect one.
#[test]
fn t4b_redirect_one() {
    for at in BOTH {
        let w = World::new();
        let shop = w.titled("shop", "Checkout totals are off");
        let before = w.acts();
        let sentence = "tell the checkout one in shop to use cents, not floats";
        let d = w.send(said(at, sentence));
        assert!(matches!(&d, Decision::Sent(s) if s.session == shop.session && s.act == Act::Message), "{at:?}: {d:?}");
        // Its running turn ends: the message is its next turn, as typed.
        w.on("studio").path.turn_ended(&shop.session);
        let after = w.acts();
        assert_eq!(after.turns.len(), before.turns.len() + 1, "{at:?}");
        assert_eq!(after.turns.last().unwrap(), &(shop.session.clone(), sentence.to_string()), "{at:?}: the sentence as typed");
        assert_eq!((after.begun.len(), after.stopped.len()), (before.begun.len(), before.stopped.len()), "{at:?}: 0 wrong acts");
    }
}

/// T4c: stop everything.
#[test]
fn t4c_stop_everything() {
    for at in BOTH {
        let w = World::new();
        let before = w.acts();
        let first = match at {
            At::Terminal => Request { intent: Some(Intent::StopAll), ..said(at, "") },
            At::Telegram => said(at, "stop everything"),
        };
        let q = asked(&w.send(first.clone()), AskKind::ConfirmStopAll);
        assert!(q.question.contains("15 sessions"), "{q:?}");
        assert_eq!(w.acts(), before, "{at:?}: nothing stopped before the yes");
        let d = w.send(answered(first, AskKind::ConfirmStopAll, choice::YES));
        let Decision::StoppedAll(all) = &d else { panic!("{at:?}: {d:?}") };
        assert_eq!((all.stopped.len(), all.left_running, all.not_stopped), (15, 3, 0), "{at:?}: + 3 of yours left running");
        assert!(all.unreached.is_empty());
        assert!(w.all().iter().all(|h| h.state == SessionState::Ended), "on all 3 machines");
        let seeded: Vec<HeldSession> = World::new().all();
        for h in w.all() {
            let was = seeded.iter().find(|s| s.session == h.session).unwrap();
            assert_eq!((&h.worktree, &h.branch), (&was.worktree, &was.branch), "every worktree and branch kept");
        }
        assert_eq!(w.acts().stopped.len(), before.stopped.len() + 15);
        assert_eq!(w.acts().begun, before.begun, "nothing started");
    }
}

/// T-undo: a forced wrong route (D12).
#[test]
fn t_undo_a_forced_wrong_route() {
    // "fix the cart badge" forced to shop-api, meant for shop; "tell the
    // checkout one to use cents" forced to the shop checkout.
    let force: Force = |r, w| match r.sentence.as_str() {
        "fix the cart badge" => Some(Route::Start { project: "shop-api".into(), title: "Fix the cart badge".into(), harness: None }),
        "tell the checkout one to use cents" => Some(Route::Continue { session: w.titled("shop", "Checkout totals are off").session, act: Act::Message }),
        _ => None,
    };
    for at in BOTH {
        let w = World::forced(force);
        let before = w.acts();
        let first = said(at, "fix the cart badge");
        asked(&w.send(first.clone()), AskKind::ConfirmStart);
        let wrong = answered(first.clone(), AskKind::ConfirmStart, choice::YES);
        let Decision::Started(s) = w.send(wrong) else { panic!("the forced start") };
        assert_eq!(s.project, "shop-api");
        let undo = match at {
            // `[Wrong place]`: the sentence again, `not` the session, no
            // answer the undone request carried.
            At::Telegram => Request { not: Some(Not { session: s.session.clone(), undo: Undo::Start }), ..said(at, "fix the cart badge") },
            // `gruntas sessions stop` (the focus), then the sentence again.
            At::Terminal => {
                let d = w.send(Request { intent: Some(Intent::Stop), ..said(at, "") });
                assert!(matches!(&d, Decision::Sent(x) if x.session == s.session && x.act == Act::Stop), "the bare stop stops the focus: {d:?}");
                Request { not: Some(Not { session: s.session.clone(), undo: Undo::Start }), ..said(at, "fix the cart badge") }
            }
        };
        let q = asked(&w.send(undo.clone()), AskKind::Project);
        assert!(q.choices.iter().all(|c| c.id != "shop-api"), "{at:?}: never the wrong place again: {q:?}");
        // Pressed twice: nothing more stops.
        let stopped = w.acts().stopped.len();
        asked(&w.send(undo.clone()), AskKind::Project);
        assert_eq!(w.acts().stopped.len(), stopped, "the undo is idempotent");
        assert_eq!(w.titled("shop-api", "Fix the cart badge").state, SessionState::Ended, "the wrong one stopped");
        // Picking shop starts it there, once.
        let picked = answered(answered(undo, AskKind::Project, "shop"), AskKind::ConfirmStart, choice::YES);
        let d = w.send(picked);
        assert!(matches!(&d, Decision::Started(x) if x.project == "shop"), "{at:?}: {d:?}");
        let after = w.acts();
        assert_eq!(after.begun.len(), before.begun.len() + 2, "{at:?}: the wrong start and the right one, no loop");
        assert_eq!(after.stopped.len(), before.stopped.len() + 1, "{at:?}: only the wrong one stopped");

        // A forced wrong message, and `[Not that one]`.
        let shop = w.titled("shop", "Checkout totals are off");
        let d = w.send(said(at, "tell the checkout one to use cents"));
        let Decision::Sent(m) = &d else { panic!("{d:?}") };
        assert_eq!(m.session, shop.session);
        let message = m.message.clone().expect("a message id");
        let not = Request { not: Some(Not { session: shop.session.clone(), undo: Undo::Message { message: message.clone() } }), ..said(at, "tell the checkout one to use cents") };
        let q = asked(&w.send(not.clone()), AskKind::Session);
        assert!(q.choices.iter().all(|c| c.id != shop.session), "{at:?}: that session excluded");
        assert!(w.on("studio").path.unread(&shop.session).is_empty(), "the one message withdrawn");
        asked(&w.send(not), AskKind::Session);
        w.on("studio").path.turn_ended(&shop.session);
        assert!(w.acts().turns.iter().all(|(_, t)| t != "tell the checkout one to use cents"), "{at:?}: never delivered");
        assert_eq!(w.titled("shop", "Checkout totals are off").state, SessionState::Idle, "a session only messaged is never stopped");
        assert_eq!(w.acts().stopped.len(), after.stopped.len(), "{at:?}: nothing more stopped");
    }
}
