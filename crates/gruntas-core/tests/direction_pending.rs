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
use gruntas_core::direction::fake::{self, FakeCheck, FakeHeld, FakeHold, FakeOutcomes, FakePolicy, FakePrOpener, OTHER, SESSION};
use gruntas_core::direction::hooks::*;
use gruntas_core::direction::pi_gate::{self, CallAsk, GateAnswer, GateMessage, PermissionCheck, Verdict};
use gruntas_core::direction::{choice, words, Act, Answer, AskKind, Decision, Entrance, Harness, Not, Origin, ReplyTo, Request, SessionState};
use std::sync::{Arc, Mutex};

/// U02's router, over the held sessions it is given.
fn real_router(_held: &dyn HeldSessions) -> Box<dyn Router> {
    todo!("U02: the router")
}

fn real_namer(_held: &dyn HeldSessions) -> Box<dyn Namer> {
    todo!("U02: naming, over the held sessions")
}

/// U03's start path, with the policy, hold and store it is given; a
/// machine with `room` free slots.
fn real_starter(_policy: &dyn StartPolicy, _hold: &dyn QuestionHold, _held: &dyn HeldSessions, _room: usize) -> Box<dyn Starter> {
    todo!("U03: the start path")
}

/// U08's start policy, over this machine's settings: `opted_in` says
/// whether `gruntas trust --chat` was run in the clone, `chat_starts_today`
/// how many chat starts it counted today.
fn real_policy(_opted_in: bool, _chat_starts_today: usize, _held: &dyn HeldSessions) -> Box<dyn StartPolicy> {
    todo!("U08: the start policy, over this machine's settings")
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
    assert_eq!(r.route(&Request::new("stop the login one", Entrance::Terminal)), Routed::Route(Route::Continue { session: SESSION.into(), act: Act::Stop }));
    assert_eq!(r.route(&Request::new("stop everything", Entrance::Chat)), Routed::Route(Route::StopAll));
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
    // D12: [Not that one] keeps the sentence, excludes the session, asks.
    let mut undo = Request::new("tell the checkout one to use cents", Entrance::Chat);
    undo.not = Some(Not { session: SESSION.into() });
    match r.route(&undo) {
        Routed::Ask(a) => assert!(a.choices.iter().all(|c| c.id != SESSION), "excluded"),
        other => panic!("an undo always asks: {other:?}"),
    }
}

#[test]
#[ignore = "U02 un-pends: naming"]
fn u02_session_words_name_any_session_and_two_fits_are_a_pick_one() {
    let n = real_namer(&two_checkouts());
    // D6: "the checkout task", "the checkout session", "my checkout agent's work".
    assert_eq!(n.name("the checkout task"), n.name("the checkout session"));
    assert_eq!(n.name("the checkout task"), n.name("my checkout agent's work"));
    assert!(matches!(n.name("the checkout one"), Named::PickOne(c) if c.len() == 2 && c[0].project != c[1].project));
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
    let r = real_terminal_request(&["fix it", "--project", "gruntas", "--yes"]);
    assert_eq!(r.answer(AskKind::Project), Some("gruntas"));
    assert_eq!(r.answer(AskKind::ConfirmStart), Some(choice::YES));
    assert_eq!(r.entrance, Entrance::Terminal);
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
#[ignore = "U08 un-pends: the start policy"]
fn u08_a_chat_start_runs_under_the_chat_profile_or_is_refused_from_the_catalog() {
    let none = FakeHeld::default();
    for entrance in [Entrance::Chat, Entrance::Assistant, Entrance::Unknown] {
        let ask = PolicyAsk { turn: Turn::Start, project: "gruntas".into(), entrance, started_by: entrance.started_by(), harness: Harness::Claude, session: None, origin: None };
        assert_eq!(real_policy(true, 0, &none).may(&ask), PolicyAnswer::Allow(Profile::Chat), "{entrance:?}: the narrowest");
        let PolicyAnswer::Refuse(r) = real_policy(false, 0, &none).may(&ask) else { panic!("{entrance:?}: not opted in") };
        // The opt-in is exactly this command, which U08 implements.
        assert_eq!((r.failure(), r.fix.command.as_str()), (Some(Failure::NotOptedIn), failure::OPT_IN_COMMAND));
        assert_eq!(failure::OPT_IN_COMMAND, "gruntas trust --chat");
        let PolicyAnswer::Refuse(r) = real_policy(true, failure::CHAT_STARTS_A_DAY, &none).may(&ask) else { panic!("{entrance:?}: the daily cap") };
        assert_eq!(r.failure(), Some(Failure::AtCap));
    }
}

#[test]
#[ignore = "U08 un-pends: the start policy"]
fn u08_a_chat_started_session_starts_no_further_work() {
    let store = FakeHeld::with(vec![held(SESSION, "Fix the login test", "gruntas", StartedBy::Chat, Profile::Chat)]);
    let ask = PolicyAsk { turn: Turn::Start, project: "gruntas".into(), entrance: Entrance::Mcp, started_by: StartedBy::Agent, harness: Harness::Claude, session: None, origin: Some(Origin::Session { session: SESSION.into() }) };
    assert!(matches!(real_policy(true, 0, &store).may(&ask), PolicyAnswer::Refuse(_)), "D13");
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
