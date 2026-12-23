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
//! (what the Telegram desk sends), from a fresh copy of the world; and
//! again through the entrances themselves: the `gruntas` binary over this
//! daemon's unix socket, and U06's desk over a fake Bot API
//! (`t3_t4_undo_through_*`).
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
use gruntas_client::direction::failure::Refusal;
use gruntas_client::direction::fake::FakeHeld;
use gruntas_client::direction::hooks::{
    HeldSession, HeldSessions, Profile, Route, Routed, Router, StartedBy,
};
use gruntas_client::direction::policy::{Counted, Policy};
use gruntas_client::direction::routing::{Project, Routing};
use gruntas_client::direction::{
    Act, Action, Answer, AskKind, Asked, Decision, Entrance, Harness, Intent, Not, Origin, ReplyTo,
    Request, SessionState, Undo, choice,
};
use gruntas_client::host_command::{HostAnswer, HostCommand};
use gruntas_client::presence::{AnnouncedRepository, Announcement, Capacity, Slots};
use gruntas_harness::sync::direction::{Parts, build_routed, held_announced, held_to_announce};
use gruntas_harness::sync::placement::Candidate;
use gruntas_harness::sync::start::fakes::FakeEngine;
use gruntas_harness::sync::start::{Begun, Engine, Events, Plan, StartPath};
use gruntas_harness::sync::start_place::DaemonPlace;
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
    /// Every request a steer of its sessions was judged by.
    steered: Mutex<Vec<Request>>,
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
        asked
            .filter(|h| *h != Harness::Unknown)
            .unwrap_or(self.configured)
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
    fn deliver(
        &self,
        held: &HeldSession,
        text: &str,
        confined: bool,
        events: Events,
    ) -> Result<(), Refusal> {
        self.e.deliver(held, text, confined, events)
    }
    fn stop(&self, held: &HeldSession) -> Result<(), Refusal> {
        self.e.stop(held)
    }
    fn may_steer(&self, request: &Request, held: &HeldSession) -> Result<(), Refusal> {
        self.steered.lock().unwrap().push(request.clone());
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
        let fresh = r.not.is_none()
            && r.answer(AskKind::Project).is_none()
            && r.answer(AskKind::Session).is_none();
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
            let engine = Arc::new(Named {
                name: name.into(),
                e,
                configured,
                steered: Mutex::default(),
            });
            let (s1, s2, s3, s4) = (slot.clone(), slot.clone(), slot.clone(), slot.clone());
            let machines_view = move || {
                let w = s1.get().expect("the world is built");
                w.machines
                    .iter()
                    .map(|m| w.candidate(m, m.name == name))
                    .collect()
            };
            let send = move |to: &Announcement, c: &HostCommand, _| {
                let w = s2.get().expect("the world is built");
                let HostCommand::Direct(r) = c else {
                    return Err(format!("not a direct: {c:?}"));
                };
                // As the other daemon's `direct` entry hands it on.
                let r = Request {
                    wait: false,
                    entrance: r.entrance.or_narrowest(),
                    remote: true,
                    sent_from: Some(format!("{name}-device")),
                    ..r.clone()
                };
                Ok(Some(HostAnswer::Directed(Box::new(
                    w.on(&to.name).action.direct(r),
                ))))
            };
            // Every other machine's held sessions, as its sealed
            // announcement names them (D5): the daemon's own path.
            let others = move || {
                let w = s3.get().expect("the world is built");
                w.machines
                    .iter()
                    .filter(|m| m.name != name)
                    .flat_map(|m| held_announced(&w.candidate(m, false).announcement))
                    .collect()
            };
            let h = held.clone();
            let policy = Arc::new(Policy {
                held: Box::new(move |s| h.get(s)),
                opted_in: Box::new(|_| true),
                sandboxed: true,
                starts: Box::new(Counted::default()),
            });
            let projects = || {
                ["shop", "shop-api", "gruntas", "cloud", "pairing"]
                    .iter()
                    .map(|p| Project::named(*p))
                    .collect()
            };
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
            machines.push(Machine {
                name,
                held,
                engine,
                action,
                path,
            });
        }
        let world = Arc::new(World { machines });
        // Its machines' parts hold it too: kept for the test's life.
        assert!(slot.set(world.clone()).is_ok());
        world
    }

    fn on(&self, name: &str) -> &Machine {
        self.machines
            .iter()
            .find(|m| m.name == name)
            .expect("a machine of the world")
    }

    fn candidate(&self, m: &Machine, here: bool) -> Candidate {
        let capacity = Capacity {
            cores: 8,
            load_1m: 0.0,
            free_memory: 16 << 30,
            memory_pressure: None,
            build_slots: Slots {
                in_use: 0,
                total: 4,
            },
            agent_slots: Slots {
                in_use: 4,
                total: 8,
            },
        };
        let repositories = clones(m.name)
            .iter()
            .map(|p| AnnouncedRepository {
                directory: format!("/home/ann/src/{p}"),
                origin: format!("github.com/acme/{p}"),
            })
            .collect();
        let sessions = m.held.list().into_iter().map(|h| h.session).collect();
        let announcement = Announcement {
            device: format!("{}-device", m.name),
            name: m.name.into(),
            os: "linux".into(),
            version: "dev".into(),
            capacity: Some(capacity),
            repositories,
            accepting: true,
            sessions,
            held: held_to_announce(&m.held.list()),
            ..Default::default()
        };
        Candidate {
            announcement,
            online: true,
            here,
            placed_recently: 0,
            teammate: None,
            chain_name: None,
        }
    }

    /// `request`, sent on `studio` by the person, its sentence held to
    /// "0 identifiers typed".
    fn send(&self, request: Request) -> Decision {
        let typed = &request.sentence;
        for h in self.all() {
            assert!(
                !typed.contains(&h.session)
                    && !typed.contains(&h.worktree)
                    && !typed.contains(&h.branch),
                "an identifier typed: {typed}"
            );
        }
        for m in MACHINES {
            assert!(
                !typed.split_whitespace().any(|w| w == m),
                "a machine typed: {typed}"
            );
        }
        assert!(
            !typed.contains("claude-") && !typed.contains('/'),
            "a model or a path typed: {typed}"
        );
        let at = std::time::Instant::now();
        let d = self.on("studio").action.direct(request);
        assert!(
            at.elapsed() < std::time::Duration::from_secs(2),
            "D19: the route line within 2 s"
        );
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
                assert!(
                    !shown.contains(&h.session)
                        && !shown.contains(&h.worktree)
                        && !shown.contains(&h.branch),
                    "D19, {at}: an identifier shown:\n{shown}"
                );
            }
            assert!(
                !shown.contains("claude-") && !shown.contains("/home/"),
                "D19, {at}: a model or a path shown:\n{shown}"
            );
        }
        // The person's own names (a project, a title) are theirs, as typed
        // words are: the lint holds gruntas's words around them.
        let mut ours = terminal.clone();
        for name in self
            .all()
            .iter()
            .flat_map(|h| [h.title.clone(), h.project.clone()])
        {
            ours = ours.replace(&name, "x");
        }
        let kind = if error {
            screen::Kind::Error
        } else {
            screen::Kind::OneThing
        };
        assert_eq!(
            screen::lint_kind(&ours, kind),
            [],
            "the terminal's screen:\n{terminal}"
        );
    }

    fn all(&self) -> Vec<HeldSession> {
        self.machines.iter().flat_map(|m| m.held.list()).collect()
    }

    fn titled(&self, project: &str, title: &str) -> HeldSession {
        self.all()
            .into_iter()
            .find(|h| h.project == project && h.title == title)
            .unwrap_or_else(|| panic!("{title} in {project}"))
    }

    fn acts(&self) -> Acts {
        let mut a = Acts::default();
        for m in &self.machines {
            let e = &m.engine.e;
            a.begun.extend(
                e.begun
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|p| (m.name.to_string(), p.project.clone())),
            );
            a.stopped.extend(e.stopped.lock().unwrap().iter().cloned());
            a.turns.extend(
                e.turns
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(s, t, _, _)| (s.clone(), t.clone())),
            );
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
            Request {
                origin: Some(Origin::Chat {
                    chat: "telegram".into(),
                    message: *m,
                }),
                ..Request::new(sentence, Entrance::Chat)
            }
        }
    }
}

fn answered(mut r: Request, kind: AskKind, choice: &str) -> Request {
    r.answers.retain(|a| a.kind != kind);
    r.answers.push(Answer {
        kind,
        choice: choice.into(),
    });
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
    assert!(
        q.question.contains("Bump serde") && q.question.contains("cloud"),
        "{q:?}"
    );
    assert_eq!(w.acts(), before, "nothing before the yes");
    // The terminal's `y`, Telegram's `[Start]`.
    let d = w.send(answered(first, AskKind::ConfirmStart, choice::YES));
    let Decision::Started(s) = &d else {
        panic!("{at:?}: {d:?}")
    };
    assert_eq!(
        (s.project.as_str(), s.title.as_str(), s.machine.as_deref()),
        ("cloud", "Bump serde", Some("mini")),
        "{at:?}: on the machine with the clone and room"
    );
    let after = w.acts();
    assert_eq!(after.begun.len(), before.begun.len() + 1, "one start");
    assert_eq!(
        after.begun.last().unwrap(),
        &("mini".to_string(), "cloud".to_string())
    );
    assert_eq!(
        (after.stopped.len(), after.turns.len()),
        (before.stopped.len(), before.turns.len()),
        "0 wrong acts"
    );
    let held = w.titled("cloud", "Bump serde");
    assert!(
        held.worktree.contains("/worktrees/cloud/")
            && held.branch.starts_with("gruntas/")
            && held.rollover,
        "a fresh worktree on its own branch: {held:?}"
    );
    if at == At::Telegram {
        assert_eq!(
            held.profile,
            Profile::Chat,
            "a chat's start is held to a chat's limits (D13)"
        );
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
        assert!(
            matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Message && s.message.is_some()),
            "{at:?}: {d:?}"
        );
        // On Telegram, a reply to T3a's message does the same (rule 1).
        if at == At::Telegram {
            let reply = Request {
                reply_to: Some(ReplyTo::Session {
                    session: started.session.clone(),
                }),
                ..said(at, "and pin the lockfile")
            };
            assert!(matches!(w.send(reply), Decision::Sent(s) if s.session == started.session));
        }
        let after = w.acts();
        assert_eq!(
            (after.begun.len(), after.stopped.len()),
            (before.begun.len(), before.stopped.len()),
            "{at:?}: no new session, nothing stopped"
        );
        assert!(
            after
                .turns
                .iter()
                .all(|(s, _)| *s == started.session || before.turns.iter().any(|(b, _)| b == s)),
            "{at:?}: only the T3a session took a turn"
        );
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
        assert_eq!(
            w.on("mini")
                .engine
                .e
                .begun
                .lock()
                .unwrap()
                .last()
                .map(|p| p.harness),
            Some(Harness::Pi),
            "{at:?}: begun on pi"
        );
        let before = w.acts();
        let d = w.send(said(at, "also bump tokio"));
        assert!(
            matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Message),
            "{at:?}: {d:?}"
        );
        let first = match at {
            At::Terminal => Request {
                intent: Some(Intent::Stop),
                ..said(at, "the serde one")
            },
            At::Telegram => said(at, "stop the serde one"),
        };
        let d = w.send(first);
        assert!(
            matches!(&d, Decision::Sent(s) if s.session == started.session && s.act == Act::Stop),
            "{at:?}: {d:?}"
        );
        let after = w.acts();
        assert_eq!(
            after.stopped,
            [before.stopped.clone(), vec![started.session.clone()]].concat(),
            "{at:?}: that one only"
        );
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
        let pick = q
            .choices
            .iter()
            .find(|c| c.id == "shop")
            .expect("shop offered");
        let next = answered(first, AskKind::Project, &pick.id);
        let q = asked(&w.send(next.clone()), AskKind::ConfirmStart);
        assert!(q.question.contains("shop"), "{q:?}");
        assert_eq!(w.acts(), before, "{at:?}: still nothing");
        assert!(
            matches!(w.send(answered(next, AskKind::ConfirmStart, choice::YES)), Decision::Started(s) if s.project == "shop")
        );
        assert_eq!(
            w.acts().begun.len(),
            before.begun.len() + 1,
            "asked nothing twice, started once"
        );
    }
}

/// T4a: stop one of the two checkouts.
#[test]
fn t4a_stop_one_of_the_two_checkouts() {
    for at in BOTH {
        let w = World::new();
        let (shop, api) = (
            w.titled("shop", "Checkout totals are off"),
            w.titled("shop-api", "Checkout totals are off"),
        );
        let before = w.acts();
        let first = match at {
            At::Terminal => Request {
                intent: Some(Intent::Stop),
                ..said(at, "the checkout one")
            },
            At::Telegram => said(at, "stop the checkout one"),
        };
        let q = asked(&w.send(first.clone()), AskKind::Session);
        let ids: Vec<&str> = q.choices.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), 2, "{at:?}: exactly the two checkouts: {q:?}");
        assert!(ids.contains(&shop.session.as_str()) && ids.contains(&api.session.as_str()));
        assert!(
            q.choices.iter().all(|c| !c.label.contains(&c.id)
                && c.detail.as_deref().is_some_and(|d| !d.contains(&c.id))),
            "D19: told apart by project and age, no ids"
        );
        assert_eq!(w.acts(), before, "{at:?}: nothing stopped yet");
        let pick = q
            .choices
            .iter()
            .find(|c| c.detail.as_deref().is_some_and(|d| d.contains("shop-api")))
            .expect("the shop-api one");
        let d = w.send(answered(first, AskKind::Session, &pick.id));
        assert!(
            matches!(&d, Decision::Sent(s) if s.session == api.session && s.act == Act::Stop),
            "{at:?}: {d:?}"
        );
        let after = w.acts();
        assert_eq!(
            after.stopped,
            [before.stopped.clone(), vec![api.session.clone()]].concat(),
            "{at:?}: that one only"
        );
        let (shop_now, api_now) = (
            w.titled("shop", "Checkout totals are off"),
            w.titled("shop-api", "Checkout totals are off"),
        );
        assert_eq!(
            (shop_now.state, api_now.state),
            (SessionState::Running, SessionState::Ended)
        );
        assert_eq!(
            (api_now.worktree, api_now.branch),
            (api.worktree, api.branch),
            "its worktree and branch kept"
        );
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
        assert!(
            matches!(&d, Decision::Sent(s) if s.session == shop.session && s.act == Act::Message),
            "{at:?}: {d:?}"
        );
        // Its running turn ends: the message is its next turn, as typed.
        w.on("studio").path.turn_ended(&shop.session);
        let after = w.acts();
        assert_eq!(after.turns.len(), before.turns.len() + 1, "{at:?}");
        assert_eq!(
            after.turns.last().unwrap(),
            &(shop.session.clone(), sentence.to_string()),
            "{at:?}: the sentence as typed"
        );
        assert_eq!(
            (after.begun.len(), after.stopped.len()),
            (before.begun.len(), before.stopped.len()),
            "{at:?}: 0 wrong acts"
        );
    }
}

/// T4c: stop everything.
#[test]
fn t4c_stop_everything() {
    for at in BOTH {
        let w = World::new();
        let before = w.acts();
        let first = match at {
            At::Terminal => Request {
                intent: Some(Intent::StopAll),
                ..said(at, "")
            },
            At::Telegram => said(at, "stop everything"),
        };
        let q = asked(&w.send(first.clone()), AskKind::ConfirmStopAll);
        assert!(q.question.contains("15 sessions"), "{q:?}");
        assert_eq!(w.acts(), before, "{at:?}: nothing stopped before the yes");
        let d = w.send(answered(first, AskKind::ConfirmStopAll, choice::YES));
        let Decision::StoppedAll(all) = &d else {
            panic!("{at:?}: {d:?}")
        };
        assert_eq!(
            (all.stopped.len(), all.left_running, all.not_stopped),
            (15, 3, 0),
            "{at:?}: + 3 of yours left running"
        );
        assert!(all.unreached.is_empty());
        assert!(
            w.all().iter().all(|h| h.state == SessionState::Ended),
            "on all 3 machines"
        );
        let seeded: Vec<HeldSession> = World::new().all();
        for h in w.all() {
            let was = seeded.iter().find(|s| s.session == h.session).unwrap();
            assert_eq!(
                (&h.worktree, &h.branch),
                (&was.worktree, &was.branch),
                "every worktree and branch kept"
            );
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
        "fix the cart badge" => Some(Route::Start {
            project: "shop-api".into(),
            title: "Fix the cart badge".into(),
            harness: None,
        }),
        "tell the checkout one to use cents" => Some(Route::Continue {
            session: w.titled("shop", "Checkout totals are off").session,
            act: Act::Message,
        }),
        _ => None,
    };
    for at in BOTH {
        let w = World::forced(force);
        let before = w.acts();
        let first = said(at, "fix the cart badge");
        asked(&w.send(first.clone()), AskKind::ConfirmStart);
        let wrong = answered(first.clone(), AskKind::ConfirmStart, choice::YES);
        let Decision::Started(s) = w.send(wrong) else {
            panic!("the forced start")
        };
        assert_eq!(s.project, "shop-api");
        let picked = match at {
            // `[Wrong place]`: the sentence again, `not` the session, no
            // answer the undone request carried.
            At::Telegram => {
                let undo = Request {
                    not: Some(Not {
                        session: s.session.clone(),
                        undo: Undo::Start,
                    }),
                    ..said(at, "fix the cart badge")
                };
                let q = asked(&w.send(undo.clone()), AskKind::Project);
                assert!(
                    q.choices.iter().all(|c| c.id != "shop-api"),
                    "{at:?}: never the wrong place again: {q:?}"
                );
                // Pressed twice: nothing more stops.
                let stopped = w.acts().stopped.len();
                asked(&w.send(undo.clone()), AskKind::Project);
                assert_eq!(w.acts().stopped.len(), stopped, "the undo is idempotent");
                answered(
                    answered(undo, AskKind::Project, "shop"),
                    AskKind::ConfirmStart,
                    choice::YES,
                )
            }
            // `gruntas sessions stop` (the focus), then the sentence again
            // as the terminal sends it (review round 1, correctness m4):
            // no `not`, the right place named (`--project shop`), as
            // `cli::direct::request` puts it.
            At::Terminal => {
                let d = w.send(Request {
                    intent: Some(Intent::Stop),
                    ..said(at, "")
                });
                assert!(
                    matches!(&d, Decision::Sent(x) if x.session == s.session && x.act == Act::Stop),
                    "the bare stop stops the focus: {d:?}"
                );
                let again = Request {
                    intent: Some(Intent::New),
                    project: Some("shop".into()),
                    ..answered(said(at, "fix the cart badge"), AskKind::Project, "shop")
                };
                answered(again, AskKind::ConfirmStart, choice::YES)
            }
        };
        assert_eq!(
            w.titled("shop-api", "Fix the cart badge").state,
            SessionState::Ended,
            "the wrong one stopped"
        );
        // Picking shop starts it there, once.
        let d = w.send(picked);
        assert!(
            matches!(&d, Decision::Started(x) if x.project == "shop"),
            "{at:?}: {d:?}"
        );
        let after = w.acts();
        assert_eq!(
            after.begun.len(),
            before.begun.len() + 2,
            "{at:?}: the wrong start and the right one, no loop"
        );
        assert_eq!(
            after.stopped.len(),
            before.stopped.len() + 1,
            "{at:?}: only the wrong one stopped"
        );

        // A forced wrong message, and `[Not that one]`.
        let shop = w.titled("shop", "Checkout totals are off");
        let d = w.send(said(at, "tell the checkout one to use cents"));
        let Decision::Sent(m) = &d else {
            panic!("{d:?}")
        };
        assert_eq!(m.session, shop.session);
        let message = m.message.clone().expect("a message id");
        let not = Request {
            not: Some(Not {
                session: shop.session.clone(),
                undo: Undo::Message {
                    message: message.clone(),
                },
            }),
            ..said(at, "tell the checkout one to use cents")
        };
        let q = asked(&w.send(not.clone()), AskKind::Session);
        assert!(
            q.choices.iter().all(|c| c.id != shop.session),
            "{at:?}: that session excluded"
        );
        assert!(
            w.on("studio").path.unread(&shop.session).is_empty(),
            "the one message withdrawn"
        );
        asked(&w.send(not), AskKind::Session);
        w.on("studio").path.turn_ended(&shop.session);
        assert!(
            w.acts()
                .turns
                .iter()
                .all(|(_, t)| t != "tell the checkout one to use cents"),
            "{at:?}: never delivered"
        );
        assert_eq!(
            w.titled("shop", "Checkout totals are off").state,
            SessionState::Idle,
            "a session only messaged is never stopped"
        );
        assert_eq!(
            w.acts().stopped.len(),
            after.stopped.len(),
            "{at:?}: nothing more stopped"
        );
    }
}

// Review round 1 (security 4, correctness 3): T3, T4 and T-undo through the
// entrances themselves, over the real action. The terminal is the
// `gruntas` binary (U05's `cli::direct`), its every request sent over this
// daemon's unix socket (`call_local`, `ClientFrame::Direction`) to the
// daemon's own entry (`sync::direction::local`), which hands it to the
// action installed as the daemon installs its own. Telegram is U06's desk
// (`chat::Desk`) over a fake Bot API, its route lines and their buttons
// pressed as a person presses them.

/// The world each entrance's step runs in now: a fresh one per step.
static CURRENT: Mutex<Option<Arc<World>>> = Mutex::new(None);

fn current() -> Arc<World> {
    CURRENT
        .lock()
        .unwrap()
        .clone()
        .expect("a world for the step")
}

/// The action the daemon has installed: `studio`'s, in the current world.
struct Studio;

impl Action for Studio {
    fn direct(&self, r: Request) -> Decision {
        current().on("studio").action.direct(r)
    }
}

/// Every machine's held sessions, as the daemon's naming reads them.
struct AllHeld;

impl HeldSessions for AllHeld {
    fn get(&self, session: &str) -> Option<HeldSession> {
        current().all().into_iter().find(|h| h.session == session)
    }
    fn list(&self) -> Vec<HeldSession> {
        current().all()
    }
    fn put(&self, _: HeldSession) {}
    fn remove(&self, _: &str) {}
}

/// This test process as a machine's daemon, once: the action installed,
/// serving on the socket the binary's environment names.
struct Daemon {
    root: std::path::PathBuf,
}

impl Daemon {
    fn up() -> &'static Daemon {
        static UP: OnceLock<Daemon> = OnceLock::new();
        UP.get_or_init(|| {
            // Short: a unix socket's path must fit `sun_path`.
            let root = std::path::PathBuf::from(format!("/tmp/gda-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for d in ["home/.gruntas", "run", "cwd"] {
                std::fs::create_dir_all(root.join(d)).unwrap();
            }
            let d = Daemon { root };
            assert!(gruntas_harness::sync::direction::install(Box::new(Studio)));
            assert!(gruntas_harness::sync::direction::install_held(Arc::new(
                AllHeld
            )));
            let socket = gruntas_harness::daemon::socket(&d.env()).unwrap();
            let s = socket.clone();
            std::thread::spawn(move || {
                let factory: gruntas_harness::daemon::server::Factory =
                    Box::new(|_: &std::path::Path, _| {
                        Err(gruntas_harness::engine::EngineError::new(
                            "no_turns",
                            "this daemon runs no turns",
                        ))
                    });
                gruntas_harness::daemon::server::run_to_end(
                    gruntas_harness::daemon::server::Options {
                        socket: s,
                        idle: None,
                        gruntas_version: "test".into(),
                        ..Default::default()
                    },
                    factory,
                )
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::os::unix::net::UnixStream::connect(&socket).is_err() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the daemon never listened"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            d
        })
    }

    fn env(&self) -> impl Fn(&str) -> String + use<> {
        let root = self.root.clone();
        move |k| match k {
            "HOME" => root.join("home").display().to_string(),
            "GRUNTAS_HOME" => root.join("home/.gruntas").display().to_string(),
            "XDG_RUNTIME_DIR" => root.join("run").display().to_string(),
            _ => String::new(),
        }
    }

    /// `gruntas <args>` at the terminal, answering its questions with
    /// `answers` (`|`-separated, a pick by its number): its screen, and
    /// whether it succeeded, said within 2 s (D19).
    fn run(&self, args: &[&str], answers: &str) -> (String, bool) {
        let env = self.env();
        // The binary's first run on a machine is checked by the OS before it
        // starts: timed once that is done, as a person runs it.
        static WARM: std::sync::Once = std::sync::Once::new();
        WARM.call_once(|| {
            drop(
                std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"))
                    .arg("--version")
                    .output(),
            )
        });
        let at = std::time::Instant::now();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(["--format", "human"])
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", env("HOME"))
            .env("GRUNTAS_HOME", env("GRUNTAS_HOME"))
            .env("XDG_RUNTIME_DIR", env("XDG_RUNTIME_DIR"))
            .env("NO_COLOR", "1")
            .env("GRUNTAS_REGISTRY_URL", "http://127.0.0.1:9")
            .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
            .env("GRUNTAS_TEST_ANSWERS", answers)
            .current_dir(self.root.join("cwd"))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let took = at.elapsed();
        let screen = format!(
            "$ gruntas {}\n{}{}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            took < std::time::Duration::from_secs(2) || !out.status.success(),
            "D19: the route line within 2 s, over the socket: {took:?}\n{screen}"
        );
        current().screens_text(&screen);
        (screen, out.status.success())
    }
}

impl World {
    /// This world, the one the daemon's action runs in.
    fn current(self: &Arc<World>) -> Arc<World> {
        *CURRENT.lock().unwrap() = Some(self.clone());
        self.clone()
    }

    /// A screen the terminal printed, naming no identifier (D19).
    fn screens_text(&self, shown: &str) {
        for h in self.all() {
            assert!(
                !shown.contains(&h.session)
                    && !shown.contains(&h.worktree)
                    && !shown.contains(&h.branch),
                "D19: an identifier shown:\n{shown}"
            );
        }
        assert!(
            !shown.contains("claude-") && !shown.contains("/home/"),
            "D19: a model or a path shown:\n{shown}"
        );
    }
}

#[test]
fn t3_t4_undo_through_the_terminal_over_the_daemons_socket() {
    let d = Daemon::up();
    terminal_t3a_t3b(d);
    terminal_t3c(d);
    terminal_t4b(d);
    terminal_t4a_t4c(d);
    terminal_undo(d);
}

fn terminal_t3a_t3b(d: &Daemon) {
    // T3a: `gruntas sessions new <sentence>`, Ask first's question answered.
    let w = World::new().current();
    let before = w.acts();
    let (screen, ok) = d.run(
        &["sessions", "new", "bump serde in the cloud repo", "--yes"],
        "",
    );
    assert!(ok, "{screen}");
    let after = w.acts();
    assert_eq!(
        after.begun,
        [
            before.begun.clone(),
            vec![("mini".to_string(), "cloud".to_string())]
        ]
        .concat(),
        "one start, on the machine with the clone and room:\n{screen}"
    );
    assert_eq!(
        (after.stopped.len(), after.turns.len()),
        (before.stopped.len(), before.turns.len()),
        "0 wrong acts"
    );
    let started = w.titled("cloud", "Bump serde");
    assert_eq!(started.entrance, Entrance::Terminal);

    // T3b: `gruntas sessions message <words> <text>`: a follow-up reaches
    // the T3a session, and waits for its turn; nothing else.
    let before = w.acts();
    let (screen, ok) = d.run(&["sessions", "message", "serde", "also bump tokio"], "");
    assert!(ok, "{screen}");
    let unread = w.on("mini").path.unread(&started.session);
    assert_eq!(
        unread.len(),
        1,
        "the follow-up waits for the T3a session's turn:\n{screen}"
    );
    let after = w.acts();
    assert_eq!(
        (after.begun.len(), after.stopped.len()),
        (before.begun.len(), before.stopped.len()),
        "no new session, nothing stopped:\n{screen}"
    );
    w.on("mini").path.turn_ended(&started.session);
    assert_eq!(
        w.acts().turns.last(),
        Some(&(started.session.clone(), "also bump tokio".to_string())),
        "its next turn, as typed:\n{screen}"
    );
}

fn terminal_t3c(d: &Daemon) {
    // T3c: a bare `gruntas sessions new "fix it"` asks which project,
    // never guesses; answered by its pick (shop, by its number), it starts
    // there once.
    let w = World::new().current();
    let q = asked(
        &w.on("studio").action.direct(Request {
            intent: Some(Intent::New),
            ..Request::new("fix it", Entrance::Terminal)
        }),
        AskKind::Project,
    );
    let n = q
        .choices
        .iter()
        .position(|c| c.id == "shop")
        .expect("shop offered")
        + 1;
    let (screen, ok) = d.run(&["sessions", "new", "fix it", "--yes"], &n.to_string());
    assert!(ok, "{screen}");
    assert_eq!(
        w.acts()
            .begun
            .iter()
            .map(|(_, p)| p.as_str())
            .collect::<Vec<_>>(),
        ["shop"],
        "asked, then started once where it was picked:\n{screen}"
    );
    assert!(
        w.acts().stopped.is_empty() && w.acts().turns.is_empty(),
        "0 wrong acts:\n{screen}"
    );
    // Not answered: nothing starts.
    let w = World::new().current();
    let (screen, ok) = d.run(&["sessions", "new", "fix it", "--yes"], "");
    assert!(!ok, "no pick, no start:\n{screen}");
    assert_eq!(
        w.acts(),
        Acts::default(),
        "nothing started or sent:\n{screen}"
    );
}

fn terminal_t4b(d: &Daemon) {
    // T4b: redirect one, `gruntas sessions message <words> <text>`, the
    // shop one picked by its number: the text is its next turn.
    let w = World::new().current();
    let (shop, api) = (
        w.titled("shop", "Checkout totals are off"),
        w.titled("shop-api", "Checkout totals are off"),
    );
    let probe = Request {
        intent: Some(Intent::Message {
            to: "the checkout one".into(),
        }),
        ..Request::new("use cents, not floats", Entrance::Terminal)
    };
    let answers = match w.on("studio").action.direct(probe) {
        Decision::Asked(q) if q.kind == AskKind::Session => (q
            .choices
            .iter()
            .position(|c| c.id == shop.session)
            .expect("offered")
            + 1)
        .to_string(),
        other => panic!("two checkouts: asked which, got {other:?}"),
    };
    let w = World::new().current();
    let before = w.acts();
    let (screen, ok) = d.run(
        &[
            "sessions",
            "message",
            "the checkout one",
            "use cents, not floats",
        ],
        &answers,
    );
    assert!(ok, "{screen}");
    w.on("studio").path.turn_ended(&shop.session);
    let after = w.acts();
    assert_eq!(
        after.turns,
        [
            before.turns.clone(),
            vec![(shop.session.clone(), "use cents, not floats".to_string())]
        ]
        .concat(),
        "that one, its next turn as typed:\n{screen}"
    );
    assert!(
        w.on("studio").path.unread(&api.session).is_empty(),
        "never the other"
    );
    assert_eq!(
        (after.begun.len(), after.stopped.len()),
        (before.begun.len(), before.stopped.len()),
        "0 wrong acts:\n{screen}"
    );
}

fn terminal_t4a_t4c(d: &Daemon) {
    // T4a: `gruntas sessions stop <words>`, the shop-api one picked by its
    // number, as the terminal's pick sends it.
    let w = World::new().current();
    let (shop, api) = (
        w.titled("shop", "Checkout totals are off"),
        w.titled("shop-api", "Checkout totals are off"),
    );
    let q = asked(
        &w.on("studio").action.direct(Request {
            intent: Some(Intent::Stop),
            ..Request::new("the checkout one", Entrance::Terminal)
        }),
        AskKind::Session,
    );
    let n = q
        .choices
        .iter()
        .position(|c| c.id == api.session)
        .expect("offered")
        + 1;
    let before = w.acts();
    let (screen, ok) = d.run(&["sessions", "stop", "the checkout one"], &n.to_string());
    assert!(ok, "{screen}");
    assert_eq!(
        w.acts().stopped,
        [before.stopped, vec![api.session.clone()]].concat(),
        "that one only:\n{screen}"
    );
    assert_eq!(
        (
            w.titled("shop", "Checkout totals are off").state,
            w.titled("shop-api", "Checkout totals are off").state
        ),
        (shop.state, SessionState::Ended)
    );

    // T4c: `gruntas sessions stop --all --yes`.
    let w = World::new().current();
    let (screen, ok) = d.run(&["sessions", "stop", "--all", "--yes"], "");
    assert!(ok, "{screen}");
    assert!(
        w.all().iter().all(|h| h.state == SessionState::Ended) && w.acts().stopped.len() == 15,
        "every held session, on all 3 machines:\n{screen}"
    );
    assert!(w.acts().begun.is_empty());
}

fn terminal_undo(d: &Daemon) {
    // T-undo: forced to shop-api, stopped bare (the focus), and said again
    // in the right place.
    let w = World::forced(|r, _| {
        (r.sentence == "fix the cart badge").then(|| Route::Start {
            project: "shop-api".into(),
            title: "Fix the cart badge".into(),
            harness: None,
        })
    })
    .current();
    let (screen, ok) = d.run(&["sessions", "new", "fix the cart badge", "--yes"], "");
    assert!(ok, "the forced start:\n{screen}");
    assert_eq!(
        w.acts()
            .begun
            .iter()
            .map(|(_, p)| p.as_str())
            .collect::<Vec<_>>(),
        ["shop-api"],
        "the forced start:\n{screen}"
    );
    let wrong = w.titled("shop-api", "Fix the cart badge");
    let (screen, ok) = d.run(&["sessions", "stop"], "");
    assert!(ok, "{screen}");
    assert_eq!(
        w.acts().stopped,
        std::slice::from_ref(&wrong.session),
        "the bare stop stops the focus, the wrong one:\n{screen}"
    );
    let (screen, ok) = d.run(
        &[
            "sessions",
            "new",
            "fix the cart badge",
            "--project",
            "shop",
            "--yes",
        ],
        "",
    );
    assert!(ok, "{screen}");
    let acts = w.acts();
    assert_eq!(
        acts.begun.len(),
        2,
        "the wrong start and the right one:\n{screen}"
    );
    assert_eq!(acts.begun[1].1, "shop", "{screen}");
    assert_eq!(acts.stopped.len(), 1, "only the wrong one stopped");
}

/// The daemon's own entry refuses nothing it should take and widens
/// nothing: a terminal's request claiming to be another machine's is run
/// as this machine's own (`sync::direction::local`).
#[test]
fn a_local_request_claiming_remote_is_run_as_this_machines_own() {
    let d = Daemon::up();
    let w = World::new().current();
    let socket = gruntas_harness::daemon::socket(&d.env()).unwrap();
    let claimed = Request {
        remote: true,
        sent_from: Some("laptop-device".into()),
        intent: Some(Intent::Stop),
        ..Request::new("the checkout one in shop", Entrance::Terminal)
    };
    let reply = gruntas_harness::sync::direction::call_local(
        &socket,
        "/",
        "test",
        gruntas_client::direction::LocalCall::Direct {
            request: Box::new(claimed),
        },
        None,
    )
    .unwrap();
    let gruntas_client::direction::LocalReply::Decided { decision } = reply else {
        panic!("{reply:?}")
    };
    assert!(
        matches!(&*decision, Decision::Sent(s) if s.act == Act::Stop),
        "{decision:?}"
    );
    assert_eq!(
        w.acts().stopped,
        [w.titled("shop", "Checkout totals are off").session]
    );
    // The steer judged the person at this terminal, not a device's word.
    let r = w
        .on("studio")
        .engine
        .steered
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("judged");
    assert!(!r.remote && r.sent_from.is_none(), "{r:?}");
}

/// The fake Bot API: what the person did, and everything sent.
#[derive(Default)]
struct Bot {
    held: Mutex<Vec<gruntas_client::chat::ChatUpdate>>,
    acked: Mutex<Vec<String>>,
    sent: Mutex<Vec<gruntas_client::chat::ChatSend>>,
    n: Mutex<u32>,
}

impl gruntas_harness::sync::chat::Link for Bot {
    fn updates(&self) -> Result<Vec<gruntas_client::chat::ChatUpdate>, String> {
        let acked = self.acked.lock().unwrap().clone();
        Ok(self
            .held
            .lock()
            .unwrap()
            .iter()
            .filter(|u| !acked.contains(&u.id))
            .cloned()
            .collect())
    }
    fn ack(&self, id: &str) -> Result<(), String> {
        self.acked.lock().unwrap().push(id.into());
        Ok(())
    }
    fn send(
        &self,
        s: &gruntas_client::chat::ChatSend,
    ) -> Result<(), gruntas_harness::sync::rings::Unsent> {
        assert_eq!(
            s.check(),
            Ok(()),
            "every send is shaped as the chat's contract says: {s:?}"
        );
        self.sent.lock().unwrap().push(s.clone());
        Ok(())
    }
    fn flag(&self, _: &gruntas_client::chat::AssistantFlag) -> Result<(), String> {
        Ok(())
    }
}

/// The desk's machine: `studio`, whose action is the current world's.
struct DeskHost;

impl gruntas_harness::sync::chat::Host for DeskHost {
    fn designated(&self) -> bool {
        true
    }
    fn name(&self) -> String {
        "studio".into()
    }
    fn account(&self) -> Option<String> {
        Some("acct_1".into())
    }
    fn remote(&self) -> gruntas_client::remote::Remote {
        gruntas_client::remote::Remote::Steer
    }
    fn ask(&self, text: &str, _: i64, _: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
        panic!("placed text reached the assistant: {text}")
    }
    fn routes_chats(&self) -> bool {
        true
    }
    fn direct(&self, request: Request) -> Decision {
        Studio.direct(request)
    }
    fn sessions(&self) -> Option<Vec<HeldSession>> {
        Some(current().all())
    }
}

/// A route line as the chat shows it: its message id, text and buttons
/// (text, reference).
#[derive(Debug, Clone)]
struct Line {
    id: String,
    text: String,
    buttons: Vec<(String, String)>,
}

struct Chat {
    bot: Bot,
    dir: std::path::PathBuf,
}

impl Chat {
    fn new(name: &str) -> Chat {
        let dir =
            std::env::temp_dir().join(format!("gruntas-accept-chat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Chat {
            bot: Bot::default(),
            dir,
        }
    }

    fn hold(&self, input: gruntas_client::chat::ChatInput) {
        let mut n = self.bot.n.lock().unwrap();
        *n += 1;
        let id = format!("00000000-0000-4000-8000-{:012x}", *n);
        self.bot
            .held
            .lock()
            .unwrap()
            .push(gruntas_client::chat::ChatUpdate {
                id,
                at: "2026-12-19T12:00:00Z".into(),
                input,
            });
    }

    /// One pass of the desk, and the one route line it said or edited,
    /// within 2 s (D19).
    fn pass(&self) -> Line {
        use gruntas_client::chat::{Button, ChatSend};
        let at = std::time::Instant::now();
        gruntas_harness::sync::chat::Desk::new(self.dir.clone())
            .paced(
                jiff::tz::TimeZone::UTC,
                std::time::Duration::from_millis(20),
                std::time::Duration::from_secs(10),
            )
            .pass(
                &self.bot,
                &DeskHost,
                "2026-12-19T12:00:00Z".parse().unwrap(),
            );
        assert!(
            at.elapsed() < std::time::Duration::from_secs(2),
            "D19: the route line within 2 s"
        );
        let sent: Vec<ChatSend> = self
            .bot
            .sent
            .lock()
            .unwrap()
            .drain(..)
            .filter(|s| match s {
                // The pinned count (D17) is its own message, kept apart.
                ChatSend::Message { item: Some(_), .. } => true,
                ChatSend::Edit { text, .. } => !text.contains(" need you · "),
                _ => false,
            })
            .collect();
        assert_eq!(sent.len(), 1, "one route line: {sent:?}");
        let b = |bs: &[Button]| {
            bs.iter()
                .map(|b| match b {
                    Button::Press { text, reference } => (text.clone(), reference.clone()),
                    Button::FaceId { text, .. } => (text.clone(), "faceid".into()),
                })
                .collect()
        };
        let line = match &sent[0] {
            ChatSend::Message {
                id, text, buttons, ..
            } => Line {
                id: id.clone(),
                text: text.clone(),
                buttons: b(buttons),
            },
            ChatSend::Edit {
                of, text, buttons, ..
            } => Line {
                id: of.clone(),
                text: text.clone(),
                buttons: b(buttons),
            },
            _ => unreachable!(),
        };
        current().screens_text(&format!("{}\n{:?}", line.text, line.buttons));
        line
    }

    fn text(&self, message: i64, text: &str) -> Line {
        self.hold(gruntas_client::chat::ChatInput::Text {
            message,
            text: text.into(),
        });
        self.pass()
    }

    /// The button `label` of `line` pressed.
    fn press(&self, line: &Line, label: &str) -> Line {
        let reference = line
            .buttons
            .iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("no {label} on {line:?}"))
            .1
            .clone();
        self.hold(gruntas_client::chat::ChatInput::Button {
            to: 900,
            reference,
            item: gruntas_client::chat::ChatItem::Decision {
                decision: line.id.clone(),
            },
        });
        let next = self.pass();
        assert_eq!(next.id, line.id, "the same message, edited: {next:?}");
        next
    }

    /// The pick of `line` whose button says `label`, the `n`th of them.
    fn pick(&self, line: &Line, n: usize) -> Line {
        let (label, reference) = line
            .buttons
            .iter()
            .filter(|(_, r)| r.starts_with("dir:pick:"))
            .nth(n)
            .unwrap_or_else(|| panic!("no pick {n} on {line:?}"))
            .clone();
        let _ = label;
        self.hold(gruntas_client::chat::ChatInput::Button {
            to: 900,
            reference,
            item: gruntas_client::chat::ChatItem::Decision {
                decision: line.id.clone(),
            },
        });
        let next = self.pass();
        assert_eq!(next.id, line.id, "the same message, edited: {next:?}");
        next
    }
}

#[test]
fn t3_t4_undo_through_the_telegram_desk_and_the_fake_bot_api() {
    desk_t3a_t3b();
    desk_t3c();
    desk_t4b();
    desk_t4a_t4c();
    desk_undo();
}

fn desk_t3a_t3b() {
    // T3a: the sentence, then [Start].
    let w = World::new().current();
    let chat = Chat::new("t3");
    let line = chat.text(10, "bump serde in the cloud repo");
    assert!(
        line.text.contains("Bump serde") && line.text.contains("cloud"),
        "{line:?}"
    );
    assert!(w.acts().begun.is_empty(), "nothing before the yes");
    let line = chat.press(&line, "Start");
    assert!(line.text.starts_with("Started in cloud"), "{line:?}");
    assert_eq!(w.acts().begun, [("mini".to_string(), "cloud".to_string())]);
    let started = w.titled("cloud", "Bump serde");
    assert_eq!(
        (started.profile, started.entrance),
        (Profile::Chat, Entrance::Chat),
        "a chat's start is held to a chat's limits (D13)"
    );
    // T3b: a follow-up reaches it, by the focus.
    let line = chat.text(11, "also bump tokio");
    assert_eq!(line.text, "Sent to \"Bump serde\"", "{line:?}");
    assert!(
        w.acts().begun.len() == 1 && w.acts().stopped.is_empty(),
        "no new session, nothing stopped"
    );
    assert_eq!(
        w.on("mini").path.unread(&started.session).len(),
        1,
        "the follow-up waits for the T3a session's turn"
    );
}

fn desk_t3c() {
    // T3c: "fix it" asks which project, never guesses; its pick (shop)
    // starts it there once.
    let w = World::new().current();
    let chat = Chat::new("t3c");
    let q = asked(
        &w.on("studio").action.direct(said(At::Telegram, "fix it")),
        AskKind::Project,
    );
    let n = q
        .choices
        .iter()
        .position(|c| c.id == "shop")
        .expect("shop offered");
    let line = chat.text(15, "fix it");
    assert!(
        line.buttons
            .iter()
            .filter(|(_, r)| r.starts_with("dir:pick:"))
            .count()
            >= 2,
        "recent work offered: {line:?}"
    );
    assert_eq!(w.acts(), Acts::default(), "nothing started or sent");
    let mut line = chat.pick(&line, n);
    if line.buttons.iter().any(|(t, _)| t == "Start") {
        assert!(w.acts().begun.is_empty(), "nothing before the yes");
        line = chat.press(&line, "Start");
    }
    assert!(line.text.starts_with("Started in shop"), "{line:?}");
    assert_eq!(
        w.acts()
            .begun
            .iter()
            .map(|(_, p)| p.as_str())
            .collect::<Vec<_>>(),
        ["shop"],
        "asked nothing twice, started once"
    );
    assert!(
        w.acts().stopped.is_empty() && w.acts().turns.is_empty(),
        "0 wrong acts"
    );
}

fn desk_t4b() {
    // T4b: redirect one: which checkout is asked, the shop one picked, and
    // the sentence is its next turn, as typed.
    let w = World::new().current();
    let chat = Chat::new("t4b");
    let (shop, api) = (
        w.titled("shop", "Checkout totals are off"),
        w.titled("shop-api", "Checkout totals are off"),
    );
    let sentence = "tell the checkout one to use cents, not floats";
    let line = match w.on("studio").action.direct(said(At::Telegram, sentence)) {
        Decision::Asked(q) if q.kind == AskKind::Session => {
            let n = q
                .choices
                .iter()
                .position(|c| c.id == shop.session)
                .expect("offered");
            let line = chat.text(25, sentence);
            assert_eq!(
                line.buttons
                    .iter()
                    .filter(|(_, r)| r.starts_with("dir:pick:"))
                    .count(),
                2,
                "exactly the two checkouts: {line:?}"
            );
            assert_eq!(w.acts(), Acts::default(), "nothing sent yet");
            chat.pick(&line, n)
        }
        other => panic!("two checkouts: asked which, got {other:?}"),
    };
    assert_eq!(line.text, "Sent to \"Checkout totals are off\"", "{line:?}");
    w.on("studio").path.turn_ended(&shop.session);
    assert_eq!(
        w.acts().turns,
        [(shop.session.clone(), sentence.to_string())],
        "that one, as typed"
    );
    assert!(
        w.on("studio").path.unread(&api.session).is_empty(),
        "never the other"
    );
    assert!(
        w.acts().begun.is_empty() && w.acts().stopped.is_empty(),
        "0 wrong acts"
    );
}

fn desk_t4a_t4c() {
    // T4a: two checkouts; the shop-api one picked.
    let w = World::new().current();
    let chat = Chat::new("t4a");
    let (shop, api) = (
        w.titled("shop", "Checkout totals are off"),
        w.titled("shop-api", "Checkout totals are off"),
    );
    let q = asked(
        &w.on("studio")
            .action
            .direct(said(At::Telegram, "stop the checkout one")),
        AskKind::Session,
    );
    let n = q
        .choices
        .iter()
        .position(|c| c.id == api.session)
        .expect("offered");
    let line = chat.text(20, "stop the checkout one");
    assert_eq!(
        line.buttons
            .iter()
            .filter(|(_, r)| r.starts_with("dir:pick:"))
            .count(),
        2,
        "exactly the two checkouts: {line:?}"
    );
    assert!(w.acts().stopped.is_empty(), "nothing stopped yet");
    chat.pick(&line, n);
    assert_eq!(
        w.acts().stopped,
        std::slice::from_ref(&api.session),
        "that one only"
    );
    assert_eq!(
        w.titled("shop", "Checkout totals are off").state,
        shop.state
    );

    // T4c: stop everything, then its yes.
    let w = World::new().current();
    let chat = Chat::new("t4c");
    let line = chat.text(30, "stop everything");
    assert!(
        line.text.contains("15 sessions") && w.acts().stopped.is_empty(),
        "{line:?}"
    );
    let q = asked(
        &w.on("studio")
            .action
            .direct(said(At::Telegram, "stop everything")),
        AskKind::ConfirmStopAll,
    );
    chat.pick(
        &line,
        q.choices
            .iter()
            .position(|c| c.id == choice::YES)
            .expect("its yes"),
    );
    assert!(
        w.all().iter().all(|h| h.state == SessionState::Ended) && w.acts().stopped.len() == 15,
        "on all 3 machines"
    );
}

fn desk_undo() {
    // T-undo: forced to shop-api; [Wrong place] asks again, never there.
    let w = World::forced(|r, _| {
        (r.sentence == "fix the cart badge" && r.not.is_none()).then(|| Route::Start {
            project: "shop-api".into(),
            title: "Fix the cart badge".into(),
            harness: None,
        })
    })
    .current();
    let chat = Chat::new("undo");
    let line = chat.text(40, "fix the cart badge");
    let line = chat.press(&line, "Start");
    assert!(line.text.contains("shop-api"), "{line:?}");
    let wrong = w.titled("shop-api", "Fix the cart badge");
    let line = chat.press(&line, "Wrong place");
    assert_eq!(
        w.acts().stopped,
        std::slice::from_ref(&wrong.session),
        "the wrong one stopped"
    );
    assert!(
        line.buttons.iter().all(|(t, _)| t != "shop-api"),
        "never the wrong place again: {line:?}"
    );
    let shop = line
        .buttons
        .iter()
        .position(|(t, _)| t == "shop")
        .expect("shop offered");
    let mut line = chat.pick(&line, shop);
    if line.buttons.iter().any(|(t, _)| t == "Start") {
        line = chat.press(&line, "Start");
    }
    assert!(line.text.starts_with("Started in shop"), "{line:?}");
    let acts = w.acts();
    assert_eq!(
        acts.begun
            .iter()
            .map(|(_, p)| p.as_str())
            .collect::<Vec<_>>(),
        ["shop-api", "shop"],
        "the wrong start and the right one, no loop"
    );
    assert_eq!(acts.stopped.len(), 1, "only the wrong one stopped");
}
