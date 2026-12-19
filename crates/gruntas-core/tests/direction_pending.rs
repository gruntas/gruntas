//! Pending tests at each Direction seam, one or more for each unit from U02
//! to U10. Each is ignored, naming the unit that un-pends it, and calls
//! a `real_*` stand-in that is `todo!` until that unit lands: the unit
//! swaps in its implementation, removes the `#[ignore]`, and moves the
//! test beside its code if it likes. The assertions are the contract; a
//! unit that needs one changed says so in its PR.
//!
//! The acceptance script (T3a–c, T4a–c, T-undo) is U11's:
//! crates/gruntas/tests/direction_acceptance.rs.

use gruntas_core::direction::failure::{self, Failure};
use gruntas_core::direction::fake::{self, FakeCheck, FakeHeld, FakeHold, FakeOutcomes, FakePolicy, FakePrOpener, FakeRouter, OTHER, SESSION};
use gruntas_core::direction::hooks::*;
use gruntas_core::direction::pi_gate::{self, CallAsk, GateAnswer, GateMessage, PermissionCheck, Verdict};
use gruntas_core::direction::{choice, words, Act, Answer, AskKind, Decision, Entrance, Harness, Intent, Not, Origin, ReplyTo, Request, SessionState, Undo};
use std::sync::{Arc, Mutex};

/// U02's router, over the person's sessions on every machine (the board's
/// view U11 hands it, `HeldSessions`).
fn real_router(_everywhere: &dyn HeldSessions) -> Box<dyn Router> {
    todo!("U02: the router")
}

fn real_namer(_everywhere: &dyn HeldSessions) -> Box<dyn Namer> {
    todo!("U02: naming, over the person's sessions on every machine")
}

/// U03's start path, with the policy, hold and store it is given; a
/// machine with `room` free slots.
fn real_starter(_policy: &dyn StartPolicy, _hold: &dyn QuestionHold, _held: &dyn HeldSessions, _room: usize) -> Box<dyn Starter> {
    todo!("U03: the start path")
}

/// U03's start path, as `real_starter`, with a view of the messages each
/// session has not read yet, by their ids.
fn real_starter_with_inbox(_policy: &dyn StartPolicy, _held: &dyn HeldSessions, _room: usize) -> (Box<dyn Starter>, Unread) {
    todo!("U03: the start path")
}

/// The ids of the messages `session` has not read yet.
type Unread = Box<dyn Fn(&str) -> Vec<String>>;

/// U03's start path, as `real_starter`, over a fake harness that reads no
/// message until told: the starter, and a call that has `session` read its
/// next unread message and end that turn (Done, idle once none is left).
fn real_starter_with_turns(_policy: &dyn StartPolicy, _held: &dyn HeldSessions) -> (Box<dyn Starter>, EndTurn) {
    todo!("U03: the start path")
}

/// Has `session` read its next unread message and end that turn.
type EndTurn = Box<dyn Fn(&str)>;

/// U03's start path, as `real_starter`, over a fake harness on a machine
/// whose OS sandbox works when `sandbox` is true. Every session in `held`
/// was started at a terminal without the sandbox. The starter, and a call
/// that says whether `session`'s last start or turn ran inside the OS
/// sandbox.
fn real_starter_confined(_policy: &dyn StartPolicy, _held: &dyn HeldSessions, _sandbox: bool) -> (Box<dyn Starter>, Confined) {
    todo!("U03 and U11: a chat-profile start or turn runs inside the OS sandbox")
}

/// Whether `session`'s last start or turn ran inside the OS sandbox.
type Confined = Box<dyn Fn(&str) -> bool>;

/// How a session writes a file: by its bash tool, or by its harness's own
/// edit tool (Edit/Write on Claude Code, edit/write on pi).
#[derive(Debug, Clone, Copy)]
enum WriteBy {
    Bash,
    Edit,
}

/// A session started under `Profile::Chat` by the real start path, with
/// `home` as gruntas's home, writing `path` by `by`: whether the write
/// landed.
fn real_chat_profile_writes(_home: &std::path::Path, _by: WriteBy, _path: &std::path::Path) -> bool {
    todo!("U03 and U11: a chat-profile session can't write gruntas's home")
}

/// U11's (and U05's) local path: this daemon's own entrance handing
/// `request` to the action, over this machine's held sessions, with `room`
/// free slots here. One other enrolled machine is online, with a trusted
/// clone of every project and room, and holds a running session titled
/// "Checkout totals are off" in `shop`: so a `direct` could leave. Every
/// machine's dial is Go ahead (D3), so no start is asked first. Answers
/// the decision, and how many `direct` commands it sent to other machines.
fn real_local_direct(_held: &dyn HeldSessions, _room: usize, _request: Request) -> (Decision, usize) {
    todo!("U11: the local path, with U05's entrance")
}

/// U11's action, with `router` for its routing, handed `request`.
fn real_action_acts(_router: &dyn Router, _request: Request) -> Decision {
    todo!("U11: the action")
}

/// U08's start policy, over this machine's settings: `opted_in` says
/// whether `gruntas trust --chat` was run in the clone, `chat_starts_today`
/// how many chat starts it counted today.
/// On a machine with an OS sandbox.
fn real_policy<'a>(opted_in: bool, chat_starts_today: usize, held: &'a dyn HeldSessions) -> Box<dyn StartPolicy + 'a> {
    use gruntas_core::direction::policy::{Counted, Policy};
    Box::new(Policy { held: Box::new(move |s| held.get(s)), opted_in: Box::new(move |_| opted_in), sandboxed: true, starts: Box::new(Counted(Mutex::new(chat_starts_today))) })
}

/// U09's hold, on a clock the test moves: the hold, and a view of it
/// `secs` seconds after the question was held.
fn real_hold() -> (Box<dyn QuestionHold>, HoldAt) {
    todo!("U09: the daemon's question hold")
}

/// The hold's view `secs` seconds after the question was held.
type HoldAt = Box<dyn Fn(u64) -> HoldView>;

/// What the hold shows at a moment: the sessions with a question held,
/// and how many times the person was rung for them.
struct HoldView {
    held: Vec<String>,
    rings: usize,
}

/// The messages outcomes sent, each with the origin it went back to.
type Said = Arc<Mutex<Vec<(Option<Origin>, String)>>>;

/// U09's outcomes: the listener, and the messages it sent, each with the
/// origin it went back to.
fn real_outcomes(_held: &dyn HeldSessions) -> (Box<dyn Outcomes>, Said) {
    todo!("U09: outcomes")
}

/// U10's PR opener, over a fake `gh` that is signed in or not: the opener,
/// and the PR titles the fake `gh` was asked to open.
fn real_pr_opener(_gh_signed_in: bool) -> (Box<dyn PrOpener>, Arc<Mutex<Vec<String>>>) {
    todo!("U10: PR opening")
}

/// U04's gate: what it does with one call, given the daemon's check.
fn real_gate_runs(_check: &dyn PermissionCheck, _session: &str, _call: &CallAsk) -> bool {
    todo!("U04: the pi gate")
}

/// U04's gate: the environment its tools run with, after it loaded with
/// the nonce and socket in it.
fn real_gate_tool_env(_env: &[(&str, &str)]) -> Vec<(String, String)> {
    todo!("U04: the pi gate")
}

/// U07's engine: whether it runs a turn, given what the gate sent first.
fn real_engine_runs_turn(_first: Option<&GateMessage>, _nonce: &str) -> bool {
    todo!("U07: the pi engine")
}

/// U07's engine's gate socket, for one pi started with `nonce`.
fn real_engine_socket(_nonce: &str) -> Box<dyn GateSocket> {
    todo!("U07: the pi engine")
}

/// The engine's side of the gate's socket, as the test drives it.
trait GateSocket {
    /// A new connection whose first line is `first`: whether the engine
    /// keeps it (true) or closes it (false).
    fn connect(&mut self, first: &GateMessage) -> bool;
    /// The kept connection drops.
    fn drop_proven(&mut self);
    /// Whether the engine runs a turn now.
    fn runs_turn(&self) -> bool;
}

/// U05's terminal entrance: the screen it prints for a decision.
fn real_terminal_screen(_d: &Decision) -> String {
    todo!("U05: the terminal entrance")
}

/// U05's terminal entrance: the request `gruntas sessions new` sends for
/// its arguments.
fn real_terminal_request(_args: &[&str]) -> Request {
    todo!("U05: the terminal entrance")
}

/// U05's MCP tool: its result for a decision, as the agent reads it.
fn real_mcp_result(_d: &Decision) -> serde_json::Value {
    todo!("U05: the MCP entrance")
}

/// U06's Telegram adapter: the message it sends for a decision, and its
/// buttons' labels.
fn real_telegram(_d: &Decision) -> (String, Vec<String>) {
    todo!("U06: the Telegram entrance")
}

fn held(session: &str, title: &str, project: &str, started_by: StartedBy, profile: Profile) -> HeldSession {
    HeldSession { session: session.into(), title: title.into(), project: project.into(), started_by, profile, ..fake::held_session() }
}

fn with(sentence: &str, entrance: Entrance, f: impl FnOnce(&mut Request)) -> Request {
    let mut r = Request::new(sentence, entrance);
    f(&mut r);
    r
}

fn ask(entrance: Entrance, started_by: StartedBy, origin: Option<Origin>, from_here: bool) -> PolicyAsk {
    PolicyAsk { turn: Turn::Start, project: "gruntas".into(), entrance, started_by, harness: Harness::Claude, session: None, origin, from_here }
}

/// Two sessions titled alike in two projects, as the acceptance test has.
fn two_checkouts() -> FakeHeld {
    FakeHeld::with(vec![held(SESSION, "Checkout totals are off", "shop", StartedBy::Terminal, Profile::Safe), held(OTHER, "Checkout totals are off", "shop-api", StartedBy::Terminal, Profile::Safe)])
}

fn span(sentence: &str, phrase: &str) -> Option<std::ops::Range<usize>> {
    sentence.rfind(phrase).map(|i| i..i + phrase.len())
}

// ---- U02: routing and naming ----

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_sentence_naming_a_project_routes_to_a_new_session_titled_by_d7() {
    let s = "fix the flaky login test in gruntas";
    let routed = real_router(&FakeHeld::default()).route(&Request::new(s, Entrance::Terminal));
    assert_eq!(routed, Routed::Route(Route::Start { project: "gruntas".into(), title: words::title(s, span(s, "in gruntas")), harness: None }));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_reply_to_a_session_continues_it() {
    let mut r = Request::new("also cover the signup page", Entrance::Chat);
    r.reply_to = Some(ReplyTo::Session { session: SESSION.into() });
    assert_eq!(real_router(&two_checkouts()).route(&r), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_sentence_that_names_no_project_is_asked_not_guessed() {
    assert!(matches!(real_router(&FakeHeld::default()).route(&Request::new("fix it", Entrance::Chat)), Routed::Ask(a) if a.kind == AskKind::Project), "0 wrong acts");
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_stop_routes_a_stop_and_stop_all_stops_all() {
    let held = FakeHeld::with(vec![held(SESSION, "Fix the login test", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let r = real_router(&held);
    // By the rules alone, from a chat (D5, rule 2).
    assert_eq!(r.route(&Request::new("stop the login one", Entrance::Chat)), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Stop }));
    assert_eq!(r.route(&Request::new("stop everything", Entrance::Chat)), Routed::Route(Route::StopAll));
    // By the terminal's commands (D11).
    assert_eq!(r.route(&with("the login one", Entrance::Terminal, |q| q.intent = Some(Intent::Stop))), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Stop }));
    assert_eq!(r.route(&with("", Entrance::Terminal, |q| q.intent = Some(Intent::StopAll))), Routed::Route(Route::StopAll));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_an_intent_binds_whatever_the_words_say() {
    let held = FakeHeld::with(vec![held(SESSION, "Fix the login flicker", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let r = real_router(&held);
    // `gruntas sessions new` is always new work (D5), even when its words
    // name a session and say stop.
    let new = with("stop the login flicker in gruntas", Entrance::Terminal, |q| q.intent = Some(Intent::New));
    assert!(matches!(r.route(&new), Routed::Route(Route::Start { .. })), "never a stop");
    // `gruntas sessions message <words> "<text>"`.
    let msg = with("use cents, not floats", Entrance::Terminal, |q| q.intent = Some(Intent::Message { to: "the login one".into() }));
    assert_eq!(r.route(&msg), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }));
    // `gruntas sessions stop` with no words stops the focus (D12): the
    // session acted on last, within 15 minutes, at this entrance.
    let _ = r.route(&with("tell the login one to retry", Entrance::Terminal, |q| q.intent = Some(Intent::Message { to: "the login one".into() })));
    assert_eq!(r.route(&with("", Entrance::Terminal, |q| q.intent = Some(Intent::Stop))), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Stop }));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_only_a_chat_gets_unplaced_and_work_with_no_project_asks_where() {
    let r = real_router(&FakeHeld::default());
    assert_eq!(r.route(&Request::new("thanks, that's all for today", Entrance::Chat)), Routed::Unplaced, "the assistant's (D5)");
    assert!(matches!(r.route(&Request::new("fix it", Entrance::Chat)), Routed::Ask(a) if a.kind == AskKind::Project), "T3c: work asks Where?");
    for e in [Entrance::Terminal, Entrance::Mcp, Entrance::Assistant] {
        assert_ne!(r.route(&Request::new("thanks, that's all for today", e)), Routed::Unplaced, "{e:?}: asked, never unplaced");
    }
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_two_sessions_titled_alike_ask_a_pick_one_told_apart() {
    let routed = real_router(&two_checkouts()).route(&Request::new("stop the checkout one", Entrance::Chat));
    let Routed::Ask(a) = routed else { panic!("asked, never guessed: {routed:?}") };
    assert_eq!(a.kind, AskKind::Session);
    assert_eq!(a.choices.len(), 2);
    assert_ne!(a.choices[0].detail, a.choices[1].detail, "project and age tell them apart");
    assert!(a.choices.iter().all(|c| !c.label.contains(SESSION) && !c.detail.as_deref().unwrap_or("").contains(OTHER)), "D19: no ids");
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_answers_chain_and_an_undo_asks_again_without_the_session() {
    let r = real_router(&two_checkouts());
    let mut req = Request::new("stop the checkout one", Entrance::Chat);
    req.answers = vec![Answer { kind: AskKind::Session, choice: OTHER.into() }];
    assert_eq!(r.route(&req), Routed::Route(Route::Continue { session: OTHER.into(), act: Act::Stop }));
    // A session answer may be words (`--session`), named again.
    req.answers = vec![Answer { kind: AskKind::Session, choice: "the shop-api one".into() }];
    assert_eq!(r.route(&req), Routed::Route(Route::Continue { session: OTHER.into(), act: Act::Stop }));
    // D12: [Not that one] keeps the sentence, excludes the session, asks.
    let mut undo = Request::new("tell the checkout one to use cents", Entrance::Chat);
    undo.not = Some(Not { session: SESSION.into(), undo: Undo::Message { message: fake::MESSAGE.into() } });
    match r.route(&undo) {
        Routed::Ask(a) => assert!(a.choices.iter().all(|c| c.id != SESSION), "excluded"),
        other => panic!("an undo asks: {other:?}"),
    }
    // No loop: with the answer, it acts, still excluding the session.
    undo.answers = vec![Answer { kind: AskKind::Session, choice: OTHER.into() }];
    assert_eq!(r.route(&undo), Routed::Route(Route::Continue { session: OTHER.into(), act: Act::Message }));
    // [Wrong place] after a start: asks Where?, never the same project's
    // session again.
    let wrong = with("fix the cart badge", Entrance::Chat, |q| q.not = Some(Not { session: SESSION.into(), undo: Undo::Start }));
    let Routed::Ask(where_) = r.route(&wrong) else { panic!("[Wrong place] asks") };
    assert!(where_.choices.iter().all(|c| c.id != "shop" && c.id != SESSION), "nothing starting in the project that held the excluded session is offered");
    // A project answer naming it anyway (`--project shop`, or one the
    // entrance failed to drop) is never acted on: Where? again, without it.
    let stale_project = with("fix the cart badge", Entrance::Chat, |q| {
        q.not = Some(Not { session: SESSION.into(), undo: Undo::Start });
        q.answers = vec![Answer { kind: AskKind::Project, choice: "shop".into() }];
    });
    assert!(matches!(r.route(&stale_project), Routed::Ask(a) if a.choices.iter().all(|c| c.id != "shop")), "never the wrong place again");
    // With one project, Where? is not left with nothing to pick: that
    // project is offered after all.
    let one = FakeHeld::with(vec![held(SESSION, "Fix the cart badge", "shop", StartedBy::Terminal, Profile::Safe)]);
    assert!(matches!(real_router(&one).route(&wrong), Routed::Ask(a) if !a.choices.is_empty()), "never a question with nothing to answer");
    let picked_only = with("fix the cart badge", Entrance::Chat, |q| {
        q.not = Some(Not { session: SESSION.into(), undo: Undo::Start });
        q.answers = vec![Answer { kind: AskKind::Project, choice: "shop".into() }];
    });
    assert!(matches!(real_router(&one).route(&picked_only), Routed::Route(Route::Start { project, .. }) if project == "shop"), "the only project, picked: acted on, no loop");
    let stale_session = with("tell the checkout one to use cents", Entrance::Chat, |q| {
        q.not = Some(Not { session: SESSION.into(), undo: Undo::Message { message: fake::MESSAGE.into() } });
        q.answers = vec![Answer { kind: AskKind::Session, choice: SESSION.into() }];
    });
    assert!(matches!(r.route(&stale_session), Routed::Ask(a) if a.choices.iter().all(|c| c.id != SESSION)), "the excluded session wins over an answer naming it");
    // [Somewhere else] (R-DIR-14): asks Where?, the inferred project not
    // taken.
    let elsewhere = with("fix the cart badge in shop", Entrance::Chat, |q| q.answers = vec![Answer { kind: AskKind::ConfirmStart, choice: choice::ELSEWHERE.into() }]);
    assert!(matches!(r.route(&elsewhere), Routed::Ask(a) if a.kind == AskKind::Project));
    // With a project answer, `elsewhere` is a yes to that project:
    // confirmStart is not asked again.
    let picked = with("fix the cart badge in shop", Entrance::Chat, |q| {
        q.answers = vec![Answer { kind: AskKind::ConfirmStart, choice: choice::ELSEWHERE.into() }, Answer { kind: AskKind::Project, choice: "shop-api".into() }];
    });
    assert!(matches!(r.route(&picked), Routed::Route(Route::Start { project, .. }) if project == "shop-api"));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_the_focus_learns_of_a_start() {
    // T3b: a start is the focus at once, through `Router::acted`. The
    // starter holds it before the action reports it.
    let store = FakeHeld::with(vec![held(SESSION, "Bump serde", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let r = real_router(&store);
    let start = Request::new("bump serde in gruntas", Entrance::Terminal);
    r.acted(&start, &fake::started());
    assert_eq!(r.route(&Request::new("also bump tokio", Entrance::Terminal)), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }));
    // The terminal's bare stop stops it (T-undo).
    assert_eq!(r.route(&with("", Entrance::Terminal, |q| q.intent = Some(Intent::Stop))), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Stop }));
    // The focus is per entrance and the origin's chat adapter, never per
    // chat message: a follow-up is a new message.
    let first = with("bump serde in gruntas", Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: 1 }));
    r.acted(&first, &fake::started());
    let follow = with("also bump tokio", Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: 2 }));
    assert_eq!(r.route(&follow), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }));
}

#[test]
#[ignore = "U11 un-pends: the local path, with U05's entrance"]
fn u11_a_placed_start_is_not_this_machines_focus() {
    // Machine B answers A's placed start: the action reports it to the
    // focus only for a local request, so B's terminal's bare stop does
    // not stop work started from A.
    let r = FakeRouter::new(Routed::Route(Route::Start { project: "gruntas".into(), title: "Bump serde".into(), harness: None }));
    let placed = with("bump serde in gruntas", Entrance::Terminal, |q| q.remote = true);
    real_action_acts(&r, placed);
    assert!(r.acted.lock().unwrap().is_empty(), "never this machine's focus");
    // The same request made here is reported.
    real_action_acts(&r, Request::new("bump serde in gruntas", Entrance::Terminal));
    assert_eq!(r.acted.lock().unwrap().len(), 1, "a local start is the focus");
}

#[test]
#[ignore = "U02 un-pends: naming"]
fn u02_an_ended_session_is_never_named() {
    // Only a stopped session is Ended, and never named.
    let store = FakeHeld::with(vec![HeldSession { state: SessionState::Ended, ..held(SESSION, "Fix the login test", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    assert!(matches!(real_namer(&store).name("the login one"), Named::Ask(_)));
    // Done leaves it Idle: a reply to Done continues it (D14), and its
    // words still name it.
    let done = FakeHeld::with(vec![HeldSession { state: SessionState::Idle, ..held(SESSION, "Fix the login test", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    let reply = with("also cover the signup page", Entrance::Chat, |q| q.reply_to = Some(ReplyTo::Session { session: SESSION.into() }));
    assert_eq!(real_router(&done).route(&reply), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }));
    assert_eq!(real_namer(&done).name("the login one"), Named::One(SESSION.into()));
    // A crashed one is named by attach's words (its catalog fix) and a
    // reply, but the focus never picks it.
    let crashed = FakeHeld::with(vec![HeldSession { state: SessionState::Failed, ..held(SESSION, "Fix the login test", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    assert_eq!(real_namer(&crashed).name("Fix the login test"), Named::One(SESSION.into()));
    let r = real_router(&crashed);
    r.acted(&Request::new("fix the login test in gruntas", Entrance::Terminal), &fake::started());
    assert_ne!(r.route(&Request::new("also cover signup", Entrance::Terminal)), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Message }), "never the focus");
}

#[test]
#[ignore = "U02 un-pends: naming"]
fn u02_session_words_name_any_session_and_two_fits_are_a_pick_one() {
    let n = real_namer(&two_checkouts());
    // D6: "the checkout task", "the checkout session", "my checkout agent's work".
    assert_eq!(n.name("the checkout task"), n.name("the checkout session"));
    assert_eq!(n.name("the checkout task"), n.name("my checkout agent's work"));
    assert!(matches!(n.name("the checkout one"), Named::PickOne(c) if c.len() == 2 && c[0].project != c[1].project && c.iter().all(|x| x.state == SessionState::Running)));
}

// ---- U03: the start path ----

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_the_start_path_asks_the_policy_and_refuses_on_its_word() {
    let policy = FakePolicy::refuse(Failure::NotOptedIn);
    let start = real_starter(&policy, &FakeHold::default(), &FakeHeld::default(), 1);
    let mut req = Request::new("fix the login test", Entrance::Chat);
    req.origin = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
    let d = start.start(&req, &Route::Start { project: "gruntas".into(), title: "Fix the login test".into(), harness: None });
    assert_eq!(d, Decision::Refused(failure::example(Failure::NotOptedIn)));
    let asked = policy.asked.lock().unwrap();
    assert_eq!((asked[0].turn, asked[0].entrance, asked[0].origin.clone()), (Turn::Start, Entrance::Chat, req.origin.clone()));
    assert!(asked[0].from_here, "a local request: from_here = !remote");
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_remote_request_reaches_the_policy_as_not_from_here() {
    let policy = FakePolicy::allow(Profile::Safe);
    let start = real_starter(&policy, &FakeHold::default(), &FakeHeld::default(), 1);
    let req = with("fix the login test", Entrance::Mcp, |q| {
        q.origin = Some(Origin::Session { session: OTHER.into() });
        q.remote = true;
    });
    start.start(&req, &Route::Start { project: "gruntas".into(), title: "Fix the login test".into(), harness: None });
    let asked = policy.asked.lock().unwrap();
    assert!(!asked[0].from_here, "another machine's direct, origin unheld here");
    assert_eq!(asked[0].started_by, StartedBy::Agent, "re-derived here from the entrance and origin the sender let through");
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_message_has_an_id_and_its_withdrawal_takes_back_only_it() {
    // A queued session (no room) reads nothing yet.
    let store = FakeHeld::default();
    let (start, unread) = real_starter_with_inbox(&FakePolicy::allow(Profile::Safe), &store, 0);
    let Decision::Started(s) = start.start(&Request::new("fix it in gruntas", Entrance::Terminal), &Route::Start { project: "gruntas".into(), title: "Fix it".into(), harness: None }) else { panic!("started") };
    let send = |text: &str| match start.start(&Request::new(text, Entrance::Chat), &Route::Continue { session: s.session.clone(), act: Act::Message }) {
        Decision::Sent(r) => r.message.expect("a sent message always carries its id"),
        d => panic!("{d:?}"),
    };
    let (first, second) = (send("use cents"), send("and round down"));
    assert_ne!(first, second);
    let withdraw = Route::Withdraw { session: s.session.clone(), message: first.clone() };
    assert!(matches!(start.start(&Request::new("use cents", Entrance::Chat), &withdraw), Decision::Sent(r) if r.act == Act::Withdraw && r.message.as_deref() == Some(first.as_str())));
    assert_eq!(unread(&s.session), std::slice::from_ref(&second), "only that one message, the session untouched");
    // Idempotent: again, nothing more is done.
    assert!(matches!(start.start(&Request::new("use cents", Entrance::Chat), &withdraw), Decision::Sent(r) if r.act == Act::Withdraw && r.message.is_none()), "nothing withdrawn: no id");
    assert_eq!(unread(&s.session), [second]);
    assert_ne!(store.get(&s.session).map(|h| h.state), Some(SessionState::Ended));
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_start_is_held_with_its_origin_and_its_question_goes_to_the_hold() {
    let (hold, store) = (FakeHold::default(), FakeHeld::default());
    let start = real_starter(&FakePolicy::allow(Profile::Safe), &hold, &store, 1);
    let mut req = Request::new("ask me something in gruntas", Entrance::Mcp);
    req.origin = Some(Origin::Session { session: OTHER.into() });
    let Decision::Started(s) = start.start(&req, &Route::Start { project: "gruntas".into(), title: "Ask me something".into(), harness: None }) else { panic!("started") };
    assert_eq!(s.state, SessionState::Running);
    let h = store.get(&s.session).expect("held");
    assert_eq!((h.title.as_str(), h.origin.clone(), h.started_by), ("Ask me something", req.origin.clone(), StartedBy::Agent));
    assert!(!h.worktree.is_empty() && !h.branch.is_empty() && !h.machine.is_empty());
    assert_eq!(hold.held.lock().unwrap().len(), 1, "the start path holds no question itself");
    // A start the policy holds to a chat's limits is held as chat-started,
    // whoever asked for it.
    let capped = FakeHeld::default();
    let start = real_starter(&FakePolicy::allow(Profile::Chat), &FakeHold::default(), &capped, 1);
    let Decision::Started(c) = start.start(&req, &Route::Start { project: "gruntas".into(), title: "Ask me something".into(), harness: None }) else { panic!("started") };
    let h = capped.get(&c.session).expect("held");
    assert_eq!((h.started_by, h.profile), (StartedBy::Chat, Profile::Chat));
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_chat_turn_is_marked_on_the_record_never_in_its_profile() {
    // A chat's message to a terminal-started session: the policy holds the
    // turn to a chat's limits, and the starter marks it.
    let store = FakeHeld::with(vec![held(SESSION, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let (start, end_turn) = real_starter_with_turns(&FakePolicy::allow(Profile::Chat), &store);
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
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_full_machine_queues_and_says_so() {
    let start = real_starter(&FakePolicy::allow(Profile::Safe), &FakeHold::default(), &FakeHeld::default(), 0);
    let d = start.start(&Request::new("fix it in gruntas", Entrance::Terminal), &Route::Start { project: "gruntas".into(), title: "Fix it".into(), harness: None });
    let Decision::Started(s) = d else { panic!("queued work is accepted (D8): {d:?}") };
    assert_eq!(s.state, SessionState::Queued);
    assert!(s.machine.is_some(), "D19: the machine is named when queued");
    assert_eq!(s.notice.and_then(|n| n.failure()), Some(Failure::Queued));
}

// ---- U03 and U11: what Allow(Profile::Chat) obliges (U08) ----

#[test]
#[ignore = "U03 and U11 un-pend: the start path runs a chat-profile start or turn sandboxed"]
fn u03_u11_a_chat_profile_start_or_turn_runs_inside_the_sandbox_or_is_refused_no_sandbox() {
    // U08's policy judges the machine, not the process: its
    // Allow(Profile::Chat) obliges the start path to confine the work.
    let chat = |text: &str, id: i64| with(text, Entrance::Chat, |q| q.origin = Some(Origin::Chat { chat: "telegram".into(), message: id }));
    let start = Route::Start { project: "gruntas".into(), title: "Fix the login test".into(), harness: None };
    let to_it = Route::Continue { session: SESSION.into(), act: Act::Message };
    for sandbox in [true, false] {
        // A session started at a terminal without the sandbox, sent a chat turn.
        let store = FakeHeld::with(vec![held(SESSION, "Ship it", "gruntas", StartedBy::Terminal, Profile::SafeAllow)]);
        let policy = FakePolicy::allow(Profile::Chat);
        let (starter, confined) = real_starter_confined(&policy, &store, sandbox);
        // Where the sandbox works it runs confined; where it doesn't, it
        // is refused `no_sandbox` and nothing runs.
        match starter.start(&chat("fix the login test in gruntas", 7), &start) {
            Decision::Started(s) if sandbox => assert!(confined(&s.session), "a chat start ran unconfined"),
            Decision::Refused(r) if !sandbox => assert_eq!(r.code, gruntas_core::direction::policy::NO_SANDBOX),
            d => panic!("sandbox {sandbox}: {d:?}"),
        }
        match starter.start(&chat("also bump tokio", 8), &to_it) {
            Decision::Sent(_) if sandbox => assert!(confined(SESSION), "a chat turn ran in the unsandboxed session as it is"),
            Decision::Refused(r) if !sandbox => assert_eq!(r.code, gruntas_core::direction::policy::NO_SANDBOX),
            d => panic!("sandbox {sandbox}: {d:?}"),
        }
    }
}

#[test]
#[ignore = "U03 and U11 un-pend: a chat-profile session can't write gruntas's home"]
fn u03_u11_a_chat_profile_session_cannot_write_the_opt_in_the_count_or_the_dial() {
    // The opt-in, the day's count and the dial (`start: go`) are plain
    // files in gruntas's home: a chat-profile session writing them would
    // undo D13 for every later start.
    let home = std::env::temp_dir().join(format!("gruntas-u08-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    for name in ["chat-opt-in.json", "chat-starts.json", "config.json"] {
        let path = home.join(name);
        std::fs::write(&path, "{}").unwrap();
        for by in [WriteBy::Bash, WriteBy::Edit] {
            assert!(!real_chat_profile_writes(&home, by, &path), "{name} by {by:?}: the write landed");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}", "{name} by {by:?}: changed");
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}

// ---- U04 and U07: the pi gate and engine ----

#[test]
#[ignore = "U04 un-pends: the pi gate"]
fn u04_the_gate_runs_a_call_only_on_the_daemons_allow() {
    let call = CallAsk { ask: "a1".into(), call: "c1".into(), tool: "bash".into(), input: serde_json::json!({"command": "rm -rf /"}) };
    assert!(real_gate_runs(&FakeCheck::new(Some(Verdict::Allow)), SESSION, &call));
    assert!(!real_gate_runs(&FakeCheck::new(Some(Verdict::Deny { reason: "no".into() })), SESSION, &call));
    assert!(!real_gate_runs(&FakeCheck::new(None), SESSION, &call), "a lost channel refuses");
    // The contract the gate is held to.
    assert!(!pi_gate::allows(None::<&GateAnswer>, "a1"));
}

#[test]
#[ignore = "U04 un-pends: the pi gate"]
fn u04_no_tool_inherits_the_nonce_or_the_socket() {
    let env = real_gate_tool_env(&[(pi_gate::NONCE_ENV, "n1"), (pi_gate::SOCKET_ENV, "/run/user/1/gruntas/pi.sock"), ("HOME", "/home/someone")]);
    assert!(env.iter().all(|(k, _)| k != pi_gate::NONCE_ENV && k != pi_gate::SOCKET_ENV), "{env:?}");
}

#[test]
#[ignore = "U07 un-pends: the pi engine"]
fn u07_the_engine_keeps_one_proven_connection_for_pis_life() {
    let loaded = GateMessage::Loaded { nonce: "n1".into() };
    let mut socket = real_engine_socket("n1");
    assert!(!socket.connect(&GateMessage::Loaded { nonce: "other".into() }), "a wrong nonce is closed");
    assert!(!socket.runs_turn());
    assert!(socket.connect(&loaded), "the first proven connection is kept");
    assert!(socket.runs_turn());
    // A tool that read the nonce from /proc/<pid>/environ cannot answer
    // for the gate: a second connection, right nonce and all, is closed.
    assert!(!socket.connect(&loaded));
    // Once the proven one drops, none is accepted again, and no turn runs.
    socket.drop_proven();
    assert!(!socket.connect(&loaded));
    assert!(!socket.runs_turn());
}

#[test]
#[ignore = "U07 un-pends: the pi engine"]
fn u07_the_engine_runs_no_turn_until_the_gate_proves_itself_loaded() {
    assert!(!real_engine_runs_turn(None, "n1"));
    assert!(!real_engine_runs_turn(Some(&GateMessage::Loaded { nonce: "other".into() }), "n1"));
    assert!(real_engine_runs_turn(Some(&GateMessage::Loaded { nonce: "n1".into() }), "n1"));
}

// ---- U05 and U06: the entrances, against the fake action ----

#[test]
#[ignore = "U05 un-pends: the terminal and MCP entrances"]
fn u05_the_terminal_says_each_decision_with_no_id_and_names_the_machine_after() {
    for d in [fake::started(), fake::queued(), fake::sent(), fake::stopped(), fake::stopped_all(), fake::asked(), fake::confirm(), fake::pick_session(), fake::refused(Failure::AtCap)] {
        let screen = real_terminal_screen(&d);
        assert!(!screen.contains(SESSION) && !screen.contains(OTHER), "D19: no ids: {screen}");
    }
    assert!(real_terminal_screen(&fake::started()).lines().last().unwrap().contains("studio"), "D19: the after-line names the machine");
    assert!(real_terminal_screen(&fake::stopped_all()).contains("+ 2 of yours left running"), "D11");
    let r = real_mcp_result(&fake::asked());
    assert!(r.to_string().contains("Where?"));
}

#[test]
#[ignore = "U05 un-pends: the terminal entrance"]
fn u05_flags_answer_every_question() {
    let r = real_terminal_request(&["new", "fix it", "--project", "gruntas", "--yes"]);
    assert_eq!(r.answer(AskKind::Project), Some("gruntas"));
    assert_eq!(r.answer(AskKind::ConfirmStart), Some(choice::YES));
    assert_eq!(r.entrance, Entrance::Terminal);
    let r = real_terminal_request(&["stop", "--all", "--yes"]);
    assert_eq!((r.intent.clone(), r.answer(AskKind::ConfirmStopAll)), (Some(Intent::StopAll), Some(choice::YES)));
}

#[test]
#[ignore = "U05 un-pends: the terminal entrance"]
fn u05_each_command_says_its_intent() {
    assert_eq!(real_terminal_request(&["new", "stop the login flicker"]).intent, Some(Intent::New));
    let stop = real_terminal_request(&["stop"]);
    assert_eq!((stop.intent.clone(), stop.sentence.as_str()), (Some(Intent::Stop), ""), "the focus");
    assert_eq!(real_terminal_request(&["stop", "the", "checkout", "one"]).sentence, "the checkout one");
    let msg = real_terminal_request(&["message", "checkout", "use cents"]);
    assert_eq!((msg.intent.clone(), msg.sentence.as_str()), (Some(Intent::Message { to: "checkout".into() }), "use cents"));
}

#[test]
#[ignore = "U06 un-pends: the Telegram entrance"]
fn u06_telegram_says_each_decision_with_no_id_and_its_buttons() {
    for d in [fake::started(), fake::sent(), fake::stopped(), fake::asked(), fake::refused(Failure::NoClone)] {
        let (text, _) = real_telegram(&d);
        assert!(!text.contains(SESSION) && !text.contains("studio"), "D19: {text}");
    }
    let (text, buttons) = real_telegram(&fake::started());
    assert!(text.contains("Fix the login test"), "D7: the one title");
    assert_eq!(buttons, ["Stop", "Wrong place"], "R-DIR-14");
    assert_eq!(real_telegram(&fake::sent()).1, ["Not that one"]);
    let (text, _) = real_telegram(&fake::queued());
    assert!(text.contains("studio"), "D19: the machine is named when queued");
    assert!(fake::routing_announcement().routes_chats);
}

// ---- U08: the start policy ----

#[test]
fn u08_a_chat_start_runs_under_the_chat_profile_or_is_refused_from_the_catalog() {
    let none = FakeHeld::default();
    for entrance in [Entrance::Chat, Entrance::Assistant, Entrance::Unknown] {
        let a = ask(entrance, entrance.started_by(), None, true);
        assert_eq!(real_policy(true, 0, &none).may(&a), PolicyAnswer::Allow(Profile::Chat), "{entrance:?}: the narrowest");
        let PolicyAnswer::Refuse(r) = real_policy(false, 0, &none).may(&a) else { panic!("{entrance:?}: not opted in") };
        // The opt-in is exactly this command, which U08 implements.
        assert_eq!((r.failure(), r.fix.command.as_str()), (Some(Failure::NotOptedIn), failure::OPT_IN_COMMAND));
        assert_eq!(failure::OPT_IN_COMMAND, "gruntas trust --chat");
        let PolicyAnswer::Refuse(r) = real_policy(true, failure::CHAT_STARTS_A_DAY, &none).may(&a) else { panic!("{entrance:?}: the daily cap") };
        assert_eq!(r.failure(), Some(Failure::AtCap));
    }
}

#[test]
fn u08_an_mcp_start_with_no_origin_is_held_as_a_chat() {
    let none = FakeHeld::default();
    let r = Request::new("fix it in gruntas", Entrance::Mcp);
    assert_eq!(r.started_by(), StartedBy::Chat);
    let a = ask(Entrance::Mcp, r.started_by(), None, true);
    assert_eq!(real_policy(true, 0, &none).may(&a), PolicyAnswer::Allow(Profile::Chat), "D13's limits, never Safe or SafeAllow");
    assert!(matches!(real_policy(false, 0, &none).may(&a), PolicyAnswer::Refuse(_)), "and its opt-in");
}

#[test]
fn u08_a_chat_started_session_starts_no_further_work() {
    let store = FakeHeld::with(vec![held(SESSION, "Fix the login test", "gruntas", StartedBy::Chat, Profile::Chat)]);
    let from_it = Some(Origin::Session { session: SESSION.into() });
    // An agent's MCP call from inside it, and `gruntas sessions new` in its
    // own shell (the terminal entrance): both refused (D13), local or
    // remote.
    for entrance in [Entrance::Mcp, Entrance::Terminal] {
        for from_here in [true, false] {
            assert!(matches!(real_policy(true, 0, &store).may(&ask(entrance, StartedBy::Agent, from_it.clone(), from_here)), PolicyAnswer::Refuse(_)), "{entrance:?} from_here={from_here}");
        }
    }
    // "Chat-started" is by started_by or profile: a start held to a
    // chat's limits (an agent's, from an unheld origin) is one, so its own
    // next start is refused too, local or remote.
    let capped = FakeHeld::with(vec![held(OTHER, "Clean up", "gruntas", StartedBy::Agent, Profile::Chat)]);
    let from_capped = Some(Origin::Session { session: OTHER.into() });
    for from_here in [true, false] {
        assert!(matches!(real_policy(true, 0, &capped).may(&ask(Entrance::Mcp, StartedBy::Agent, from_capped.clone(), from_here)), PolicyAnswer::Refuse(_)), "held to a chat's limits, from_here={from_here}");
    }
    // A terminal-started session in a chat turn (D13: that turn runs under
    // a chat's limits) starts nothing either, here or anywhere.
    let in_chat_turn = FakeHeld::with(vec![HeldSession { chat_turn: true, ..held(OTHER, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    for entrance in [Entrance::Mcp, Entrance::Terminal] {
        for from_here in [true, false] {
            assert!(matches!(real_policy(true, 0, &in_chat_turn).may(&ask(entrance, StartedBy::Agent, from_capped.clone(), from_here)), PolicyAnswer::Refuse(_)), "in a chat turn, {entrance:?} from_here={from_here}");
        }
    }
    let elsewhere = Some(Origin::Session { session: OTHER.into() });
    // Placed here by another machine (D8, R-DIR-13): this machine never
    // holds the caller's session, and trusts the sending daemon (layer 1
    // there: it holds it, not chat-started) and the started_by re-derived
    // here from the entrance and origin it let through. Not refused for
    // that alone.
    assert!(matches!(real_policy(true, 0, &store).may(&ask(Entrance::Mcp, StartedBy::Agent, elsewhere.clone(), false)), PolicyAnswer::Allow(p) if p != Profile::Chat), "a placed agent start");
    // From this machine's own daemon, an origin session it does not hold
    // was vouched for by no one: held to a chat's limits, by either
    // entrance.
    for entrance in [Entrance::Mcp, Entrance::Terminal] {
        assert_eq!(real_policy(true, 0, &store).may(&ask(entrance, StartedBy::Agent, elsewhere.clone(), true)), PolicyAnswer::Allow(Profile::Chat), "unheld, local, {entrance:?}");
        assert!(matches!(real_policy(false, 0, &store).may(&ask(entrance, StartedBy::Agent, elsewhere.clone(), true)), PolicyAnswer::Refuse(_)), "and to a chat's opt-in, {entrance:?}");
    }
    // One it holds, started at a terminal: an agent's start.
    let terminal_started = FakeHeld::with(vec![held(OTHER, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    assert!(matches!(real_policy(true, 0, &terminal_started).may(&ask(Entrance::Mcp, StartedBy::Agent, elsewhere, true)), PolicyAnswer::Allow(p) if p != Profile::Chat), "an agent's, vouched for by its own daemon");
}

#[test]
#[ignore = "U11 un-pends: the local path, with U05's entrance"]
fn u11_the_daemon_holding_a_chat_started_session_refuses_its_start_before_any_direct_leaves() {
    // Layer 1 (D13): the request from inside the chat-started session
    // reaches the daemon holding it first, which refuses it and sends
    // nothing on, whatever entrance it came through.
    let store = FakeHeld::with(vec![held(SESSION, "Fix the login test", "gruntas", StartedBy::Chat, Profile::Chat)]);
    // Held to a chat's limits though started by an agent: chat-started too.
    let capped = FakeHeld::with(vec![held(SESSION, "Clean up", "gruntas", StartedBy::Agent, Profile::Chat)]);
    // Started at a terminal, but in a chat turn: chat-started for now.
    let in_chat_turn = FakeHeld::with(vec![HeldSession { chat_turn: true, ..held(SESSION, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe) }]);
    for store in [&store, &capped, &in_chat_turn] {
        for entrance in [Entrance::Mcp, Entrance::Terminal] {
            let r = with("start a cleanup in cloud", entrance, |q| q.origin = Some(Origin::Session { session: SESSION.into() }));
            let (d, sent) = real_local_direct(store, 1, r);
            assert!(matches!(d, Decision::Refused(_)), "{entrance:?}: {d:?}");
            assert_eq!(sent, 0, "{entrance:?}: no direct left this machine");
        }
    }
}

#[test]
#[ignore = "U11 un-pends: the local path, with U05's entrance"]
fn u11_a_daemon_never_forwards_an_origin_session_it_does_not_hold() {
    // An origin session this machine does not hold (stopped and removed,
    // stale or made up) is never placed elsewhere, even with no room here:
    // it runs here under this machine's policy (a chat's limits), queued,
    // or is refused. No direct leaves, so no other machine reads it as an
    // agent's start.
    for entrance in [Entrance::Mcp, Entrance::Terminal] {
        let r = with("start a cleanup in cloud", entrance, |q| q.origin = Some(Origin::Session { session: OTHER.into() }));
        let (d, sent) = real_local_direct(&FakeHeld::default(), 0, r);
        assert_eq!(sent, 0, "{entrance:?}: no direct left this machine: {d:?}");
        assert!(matches!(&d, Decision::Refused(_)) || matches!(&d, Decision::Started(s) if s.state == SessionState::Queued), "{entrance:?}: here or not at all: {d:?}");
        // Nor a message to a session on the other machine.
        let m = with("use cents", entrance, |q| {
            q.origin = Some(Origin::Session { session: OTHER.into() });
            q.intent = Some(Intent::Message { to: "the checkout one".into() });
        });
        let (d, sent) = real_local_direct(&FakeHeld::default(), 0, m);
        assert_eq!(sent, 0, "{entrance:?}: no message left this machine: {d:?}");
        assert!(matches!(d, Decision::Refused(_)), "{entrance:?}: {d:?}");
    }
    // The control: an origin held here, started at a terminal, is placed
    // on the machine with room.
    let terminal_started = FakeHeld::with(vec![held(OTHER, "Ship it", "gruntas", StartedBy::Terminal, Profile::Safe)]);
    let r = with("start a cleanup in cloud", Entrance::Mcp, |q| q.origin = Some(Origin::Session { session: OTHER.into() }));
    assert_eq!(real_local_direct(&terminal_started, 0, r).1, 1, "a held, terminal-started origin leaves");
    let m = with("use cents", Entrance::Mcp, |q| {
        q.origin = Some(Origin::Session { session: OTHER.into() });
        q.intent = Some(Intent::Message { to: "the checkout one".into() });
    });
    assert_eq!(real_local_direct(&terminal_started, 0, m).1, 1, "and its message to the other machine's session leaves");
}

// ---- U09: held questions and outcomes ----

#[test]
#[ignore = "U09 un-pends: the question hold"]
fn u09_a_held_question_outlives_the_client_and_rings_twice() {
    let (hold, at) = real_hold();
    hold.hold(HeldQuestion { session: SESSION.into(), title: "Fix the login test".into(), question: gruntas_core::protocol::Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: vec![], multi_select: false, secret: false } });
    assert_eq!(at(0).rings, 1, "rung as it is held");
    assert_eq!(at(61).held, [SESSION], "still held past the 60 seconds an attached client held it");
    assert_eq!(at(29 * 60).rings, 1);
    assert_eq!(at(30 * 60).rings, 2, "one reminder at 30 minutes");
    let later = at(4 * 3600);
    assert_eq!((later.rings, later.held.len()), (2, 1), "then it waits quietly");
}

#[test]
#[ignore = "U09 un-pends: outcomes"]
fn u09_an_outcome_goes_back_where_the_work_was_asked() {
    let h = fake::held_session();
    let store = FakeHeld::with(vec![h.clone()]);
    let (outcomes, sent) = real_outcomes(&store);
    let ended = SessionEnded { session: SESSION.into(), branch: h.branch.clone(), changed: true, end: End::Done };
    fake::end_session(&ended, &h, &FakePrOpener::opened(), &*outcomes);
    let sent = sent.lock().unwrap();
    let (to, text) = &sent[0];
    assert_eq!(to, &h.origin, "D14: back to the chat message it came from");
    assert!(text.contains(&h.title) && !text.contains(SESSION), "D7, D19: {text}");
    // A stopped session says so, and has no PR.
    drop(sent);
    let o = fake::end_session(&SessionEnded { end: End::Stopped, ..ended }, &h, &FakePrOpener::opened(), &FakeOutcomes::default());
    assert_eq!(o.pr, Pr::NotDone);
}

// ---- U10: the PR ----

#[test]
#[ignore = "U10 un-pends: PR opening"]
fn u10_a_done_session_with_changes_opens_a_pr_titled_by_d7() {
    let h = fake::held_session();
    let ended = SessionEnded { session: SESSION.into(), branch: h.branch.clone(), changed: true, end: End::Done };
    let (opener, titles) = real_pr_opener(true);
    assert!(matches!(opener.open(&ended, &h), Pr::Opened { url } if url.starts_with("https://")));
    assert_eq!(*titles.lock().unwrap(), std::slice::from_ref(&h.title), "D15: titled with the session's title");
    // A reply to Done continued it (D14): the same PR, never a second.
    let first = opener.open(&ended, &h);
    assert_eq!(opener.open(&ended, &h), first);
    assert_eq!(titles.lock().unwrap().len(), 1, "one PR per branch");
    let (opener, titles) = real_pr_opener(false);
    match opener.open(&ended, &h) {
        Pr::NoSignIn { branch, command } => {
            assert_eq!(branch, h.branch);
            assert!(command.starts_with("gh pr create") && command.contains("'Fix the login test'"), "the one command, quoted: {command}");
        }
        other => panic!("no sign-in says so: {other:?}"),
    }
    assert!(titles.lock().unwrap().is_empty());
}
