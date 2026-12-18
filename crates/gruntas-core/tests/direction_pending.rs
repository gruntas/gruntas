//! Pending tests at each Direction seam, one or more for each unit from U02
//! to U10. Each is ignored, naming the unit that un-pends it, and calls
//! a `real_*` stand-in that is `todo!` until that unit lands: the unit
//! swaps in its implementation, removes the `#[ignore]`, and moves the
//! test beside its code if it likes. The assertions are the contract; a
//! unit that needs one changed says so in its PR.
//!
//! The acceptance script (T3, T4, undo) is U11's:
//! crates/gruntas/tests/direction_acceptance.rs.

use gruntas_core::direction::failure::{self, Failure};
use gruntas_core::direction::fake::{self, FakeCheck, FakeEnded, FakeHold, FakePolicy};
use gruntas_core::direction::hooks::*;
use gruntas_core::direction::pi_gate::{self, CallAsk, GateAnswer, GateMessage, PermissionCheck, Verdict};
use gruntas_core::direction::{words, Decision, Entrance, Harness, ReplyTo, Request};

const SESSION: &str = "0190f3c2-0000-7000-8000-00000000d101";

fn real_router() -> Box<dyn Router> {
    todo!("U02: the router")
}

fn real_namer() -> Box<dyn Namer> {
    todo!("U02: naming, over the held sessions")
}

/// U03's start path, with the policy, hold and ended listener it is given:
/// starts the routed session and answers the decision.
fn real_start_path(_policy: &dyn StartPolicy, _hold: &dyn QuestionHold, _ended: &dyn EndedListener) -> Box<dyn Fn(Route) -> Decision> {
    todo!("U03: the start path")
}

fn real_policy() -> Box<dyn StartPolicy> {
    todo!("U08: the start policy, over this machine's settings")
}

fn real_hold() -> Box<dyn QuestionHold> {
    todo!("U09: the daemon's question hold")
}

fn real_outcomes() -> Box<dyn EndedListener> {
    todo!("U09: outcomes")
}

fn real_pr_opener() -> Box<dyn EndedListener> {
    todo!("U10: PR opening")
}

/// U04's gate: what it does with one call, given the daemon's check.
fn real_gate_runs(_check: &dyn PermissionCheck, _session: &str, _call: &CallAsk) -> bool {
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

/// U05's MCP tool: its result for a decision, as the agent reads it.
fn real_mcp_result(_d: &Decision) -> serde_json::Value {
    todo!("U05: the MCP entrance")
}

/// U06's Telegram adapter: the message it sends for a decision.
fn real_telegram_text(_d: &Decision) -> String {
    todo!("U06: the Telegram entrance")
}

// ---- U02: routing and naming ----

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_sentence_naming_a_project_routes_to_a_new_session_titled_by_d7() {
    let routed = real_router().route(&Request::new("fix the flaky login test in gruntas", Entrance::Terminal));
    assert_eq!(routed, Routed::Route(Route::Start { project: "gruntas".into(), title: words::title("fix the flaky login test in gruntas", Some("in gruntas")), harness: None }));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_reply_to_a_session_continues_it() {
    let mut r = Request::new("also cover the signup page", Entrance::Chat);
    r.reply_to = Some(ReplyTo::Session { session: SESSION.into() });
    assert_eq!(real_router().route(&r), Routed::Route(Route::Continue { session: SESSION.into() }));
}

#[test]
#[ignore = "U02 un-pends: routing"]
fn u02_a_sentence_that_names_no_project_is_asked_not_guessed() {
    assert!(matches!(real_router().route(&Request::new("fix the login test", Entrance::Chat)), Routed::Ask(_)), "0 wrong acts");
}

#[test]
#[ignore = "U02 un-pends: naming"]
fn u02_session_words_name_any_session_and_two_fits_are_a_pick_one() {
    // D6: "the login task" and "the login session" name the same one.
    let n = real_namer();
    assert_eq!(n.name("the login task"), n.name("the login session"));
    assert!(matches!(n.name("the test one"), Named::PickOne(c) if c.len() >= 2));
}

// ---- U03: the start path ----

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_the_start_path_asks_the_policy_and_refuses_on_its_word() {
    let policy = FakePolicy::refuse(Failure::NotOptedIn);
    let start = real_start_path(&policy, &FakeHold::default(), &FakeEnded::default());
    let d = start(Route::Start { project: "gruntas".into(), title: "Fix the login test".into(), harness: None });
    assert_eq!(d, Decision::Refused(failure::example(Failure::NotOptedIn)));
    assert_eq!(policy.asked.lock().unwrap()[0].turn, Turn::Start);
}

#[test]
#[ignore = "U03 un-pends: the start path"]
fn u03_a_started_sessions_question_goes_to_the_hold() {
    let hold = FakeHold::default();
    let start = real_start_path(&FakePolicy::allow(Profile::Safe), &hold, &FakeEnded::default());
    assert!(matches!(start(Route::Start { project: "gruntas".into(), title: "Ask me something".into(), harness: None }), Decision::Started(_)));
    assert_eq!(hold.held.lock().unwrap().len(), 1, "the start path holds no question itself");
}

// ---- U04 and U07: the pi gate and engine ----

#[test]
#[ignore = "U04 un-pends: the pi gate"]
fn u04_the_gate_runs_a_call_only_on_the_daemons_allow() {
    let call = CallAsk { call: "c1".into(), tool: "bash".into(), input: serde_json::json!({"command": "rm -rf /"}) };
    assert!(real_gate_runs(&FakeCheck::new(Some(Verdict::Allow)), SESSION, &call));
    assert!(!real_gate_runs(&FakeCheck::new(Some(Verdict::Deny { reason: "no".into() })), SESSION, &call));
    assert!(!real_gate_runs(&FakeCheck::new(None), SESSION, &call), "a missing answer refuses");
    // The contract the gate is held to.
    assert!(!pi_gate::allows(None::<&GateAnswer>, "c1"));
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
    for d in [fake::started(), fake::sent(), fake::asked(), fake::refused(Failure::AtCap)] {
        let screen = real_terminal_screen(&d);
        assert!(!screen.contains(SESSION), "D19: no ids: {screen}");
    }
    assert!(real_terminal_screen(&fake::started()).lines().last().unwrap().contains("studio"), "D19: the after-line names the machine");
    let r = real_mcp_result(&fake::asked());
    assert!(r.to_string().contains("Which project is this for?"));
}

#[test]
#[ignore = "U06 un-pends: the Telegram entrance"]
fn u06_telegram_says_each_decision_with_no_id_and_no_machine() {
    for d in [fake::started(), fake::sent(), fake::asked(), fake::refused(Failure::NoClone)] {
        let text = real_telegram_text(&d);
        assert!(!text.contains(SESSION) && !text.contains("studio"), "D19: {text}");
    }
    assert!(real_telegram_text(&fake::started()).contains("Fix the login test"), "D7: the one title");
    assert!(fake::routing_announcement().routes_chats);
}

// ---- U08: the start policy ----

#[test]
#[ignore = "U08 un-pends: the start policy"]
fn u08_a_chat_start_runs_under_the_chat_profile_or_is_refused_from_the_catalog() {
    let ask = PolicyAsk { turn: Turn::Start, project: "gruntas".into(), entrance: Entrance::Chat, started_by: StartedBy::Chat, harness: Harness::Claude };
    match real_policy().may(&ask) {
        PolicyAnswer::Allow(p) => assert_eq!(p, Profile::Chat),
        PolicyAnswer::Refuse(r) => assert!(r.failure().is_some(), "a refusal from the D18 catalog"),
    }
}

// ---- U09: held questions and outcomes ----

#[test]
#[ignore = "U09 un-pends: the question hold"]
fn u09_a_held_question_outlives_the_client() {
    let hold = real_hold();
    hold.hold(HeldQuestion { session: SESSION.into(), title: "Fix the login test".into(), question: gruntas_core::protocol::Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: vec![], multi_select: false, secret: false } });
    todo!("U09: the question is still held, and rung, past the 60 seconds an attached client held it");
}

#[test]
#[ignore = "U09 un-pends: outcomes"]
fn u09_an_ended_session_has_an_outcome() {
    real_outcomes().ended(&SessionEnded { session: SESSION.into(), branch: "gruntas/fix-the-login-test".into(), changed: false });
    todo!("U09: the outcome says it ended with nothing changed");
}

// ---- U10: the PR ----

#[test]
#[ignore = "U10 un-pends: PR opening"]
fn u10_a_session_that_changed_something_opens_a_pr_titled_by_d7() {
    let held = fake::held_session();
    real_pr_opener().ended(&SessionEnded { session: SESSION.into(), branch: held.branch.clone(), changed: true });
    todo!("U10: a PR is opened from the branch, its title the held session's title, {}", held.title);
}
