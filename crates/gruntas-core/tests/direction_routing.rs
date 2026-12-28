//! U02: D5's routing rules and D7's naming, as pure functions over a
//! fixture board: a test for each rule and their order, the focus's 15
//! minutes per entrance, naming, and a table of 30+ sentences with 0 wrong
//! acts.

use gruntas_core::direction::fake::{self, FakeHeld};
use gruntas_core::direction::hooks::*;
use gruntas_core::direction::routing::{FOCUS_MS, Project, Routing};
use gruntas_core::direction::{
    Act, Answer, AskKind, Entrance, Harness, Intent, Not, Origin, ReplyTo, Request, SessionState,
    Undo, choice,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// Now, on the fixture's clock.
const NOW: i64 = 1_790_000_000_000;
const MIN: i64 = 60_000;

fn id(n: u32) -> String {
    format!("0190f3c2-0000-7000-8000-{n:012}")
}

/// The board: 15 sessions on three machines, two titled "Checkout totals
/// are off", as the acceptance test has.
fn board() -> Vec<HeldSession> {
    let s = |n: u32,
             title: &str,
             project: &str,
             state: SessionState,
             mins_ago: i64,
             machine: &str,
             harness: Harness| HeldSession {
        session: id(n),
        title: title.into(),
        project: project.into(),
        machine: machine.into(),
        state,
        started_ms: NOW - mins_ago * MIN,
        harness,
        started_by: StartedBy::Terminal,
        profile: Profile::Safe,
        entrance: Entrance::Terminal,
        origin: None,
        ..fake::held_session()
    };
    use SessionState::*;
    vec![
        s(
            1,
            "Fix the flaky login test",
            "gruntas",
            Running,
            60,
            "studio",
            Harness::Claude,
        ),
        s(
            2,
            "Bump serde to 1.0.140",
            "gruntas",
            Idle,
            120,
            "studio",
            Harness::Claude,
        ),
        s(
            3,
            "Add a health check",
            "cloud",
            Running,
            30,
            "arch",
            Harness::Codex,
        ),
        s(
            4,
            "Checkout totals are off",
            "shop",
            Running,
            120,
            "arch",
            Harness::Claude,
        ),
        s(
            5,
            "Checkout totals are off",
            "shop-api",
            Running,
            10,
            "mbp",
            Harness::Claude,
        ),
        s(
            6,
            "Fix pairing on a second machine",
            "gruntas",
            Running,
            45,
            "mbp",
            Harness::Pi,
        ),
        s(
            7,
            "Rewrite the onboarding guide",
            "docs",
            Waiting,
            20,
            "studio",
            Harness::Claude,
        ),
        s(
            8,
            "Rotate the registry keys",
            "cloud",
            Ended,
            300,
            "arch",
            Harness::Claude,
        ),
        s(
            9,
            "Speed up the status board",
            "gruntas",
            Queued,
            5,
            "studio",
            Harness::Codex,
        ),
        s(
            10,
            "Fix the dark mode toggle",
            "web",
            Failed,
            90,
            "mbp",
            Harness::Claude,
        ),
        s(
            11,
            "Add a pricing page",
            "web",
            Cloning,
            3,
            "arch",
            Harness::Claude,
        ),
        s(
            12,
            "Use cents in the cart",
            "shop",
            Idle,
            200,
            "arch",
            Harness::Codex,
        ),
        s(
            13,
            "Trim the release notes",
            "cloud",
            Running,
            15,
            "studio",
            Harness::Claude,
        ),
        s(
            14,
            "Do it",
            "gruntas",
            Running,
            50,
            "studio",
            Harness::Claude,
        ),
        s(
            15,
            "Retry failed webhooks",
            "shop-api",
            Waiting,
            25,
            "mbp",
            Harness::Claude,
        ),
    ]
}

fn projects() -> Vec<Project> {
    [
        "gruntas", "cloud", "shop", "shop-api", "docs", "web", "keys",
    ]
    .iter()
    .map(|p| Project {
        name: p.to_string(),
        clones: vec![format!("/home/p/src/{p}")],
    })
    .collect()
}

/// A router over the board on a clock the test moves.
fn router() -> (Routing, Arc<AtomicI64>) {
    router_over(board())
}

fn router_over(board: Vec<HeldSession>) -> (Routing, Arc<AtomicI64>) {
    let (r, _, clock) = router_and_held(board);
    (r, clock)
}

/// The same, with the held sessions the test moves.
fn router_and_held(board: Vec<HeldSession>) -> (Routing, Arc<FakeHeld>, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(NOW));
    let c = clock.clone();
    let held = Arc::new(FakeHeld::with(board));
    let r = Routing::new(held.clone(), projects).with_clock(move || c.load(Ordering::SeqCst));
    (r, held, clock)
}

/// The board with work chats started: one running in cloud (3), one waiting
/// in shop (20), two in web (17, 18), one done in keys (19), and one in
/// shop-api whose machine does not say what started it (21).
fn chat_board() -> Vec<HeldSession> {
    use SessionState::*;
    let mut all = board();
    let cloud = all.iter_mut().find(|h| h.session == id(3)).unwrap();
    cloud.entrance = Entrance::Chat;
    all.extend(
        [
            (17, "Redo the hero", "web", Running, Entrance::Chat),
            (18, "Polish the footer", "web", Waiting, Entrance::Assistant),
            (19, "Rotate the deploy key", "keys", Idle, Entrance::Chat),
            (20, "Round the totals", "shop", Waiting, Entrance::Chat),
            (21, "Sign the hooks", "shop-api", Running, Entrance::Unknown),
        ]
        .map(|(n, title, project, state, entrance)| HeldSession {
            session: id(n),
            title: title.into(),
            project: project.into(),
            state,
            entrance,
            started_ms: NOW - 40 * MIN,
            ..fake::held_session()
        }),
    );
    all
}

fn req(sentence: &str, entrance: Entrance) -> Request {
    Request::new(sentence, entrance)
}

fn with(sentence: &str, entrance: Entrance, f: impl FnOnce(&mut Request)) -> Request {
    let mut r = Request::new(sentence, entrance);
    f(&mut r);
    r
}

fn cont(n: u32, act: Act) -> Routed {
    Routed::Route(Route::Continue {
        session: id(n),
        act,
    })
}

fn start(project: &str, title: &str) -> Routed {
    Routed::Route(Route::Start {
        project: project.into(),
        title: title.into(),
        harness: None,
    })
}

fn asks(routed: &Routed) -> Option<AskKind> {
    match routed {
        Routed::Ask(a) => Some(a.kind),
        _ => None,
    }
}

/// Make session `n` the focus of `entrance` (with `origin`), as the action
/// does after a message to it.
fn focus(r: &Routing, n: u32, entrance: Entrance, origin: Option<Origin>) {
    let mut sent = fake::sent();
    if let gruntas_core::direction::Decision::Sent(s) = &mut sent {
        s.session = id(n);
    }
    r.acted(&with("anything", entrance, |q| q.origin = origin), &sent);
}

// ---- Each rule ----

#[test]
fn rule_1_a_reply_goes_to_that_work() {
    let (r, _) = router();
    assert_eq!(
        r.route(&with("also cover refunds", Entrance::Chat, |q| q
            .reply_to =
            Some(ReplyTo::Session { session: id(4) }))),
        cont(4, Act::Message)
    );
    // A title with no words ("Do it") is reached by a reply.
    assert_eq!(
        r.route(&with("go on", Entrance::Chat, |q| q.reply_to =
            Some(ReplyTo::Session { session: id(14) }))),
        cont(14, Act::Message)
    );
}

#[test]
fn rule_2_a_verb_with_title_words_goes_to_that_session() {
    let (r, _) = router();
    assert_eq!(
        r.route(&req(
            "tell the pairing task to use the new socket",
            Entrance::Chat
        )),
        cont(6, Act::Message)
    );
    assert_eq!(
        r.route(&req("stop the onboarding one", Entrance::Chat)),
        cont(7, Act::Stop)
    );
    assert_eq!(
        r.route(&req(
            "ask the webhooks one whether it retried",
            Entrance::Terminal
        )),
        cont(15, Act::Message)
    );
    assert_eq!(
        r.route(&req("continue the onboarding guide", Entrance::Mcp)),
        cont(7, Act::Message)
    );
    assert_eq!(
        r.route(&req("message the dark mode one: try again", Entrance::Chat)),
        cont(10, Act::Message)
    );
}

#[test]
fn rule_3_a_named_project_picks_it() {
    let (r, _) = router();
    assert_eq!(
        r.route(&req("bump tokio in gruntas", Entrance::Chat)),
        start("gruntas", "Bump tokio")
    );
    assert_eq!(
        r.route(&with("bump tokio", Entrance::Mcp, |q| q.project =
            Some("gruntas".into()))),
        start("gruntas", "Bump tokio")
    );
    // A project the person does not have is never started in.
    assert_eq!(
        asks(&r.route(&with("bump tokio", Entrance::Mcp, |q| q.project =
            Some("nope".into())))),
        Some(AskKind::Project)
    );
    assert_eq!(
        asks(&r.route(&with("bump tokio", Entrance::Mcp, |q| q.answers =
            vec![Answer {
                kind: AskKind::Project,
                choice: "nope".into()
            }]))),
        Some(AskKind::Project)
    );
}

#[test]
fn rule_4_the_focus_takes_it() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Terminal, None);
    assert_eq!(
        r.route(&req("also add a readiness probe", Entrance::Terminal)),
        cont(3, Act::Message)
    );
}

#[test]
fn rule_4_sessions_new_always_starts_new_work() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Terminal, None);
    let new = with(
        "also add a readiness probe in cloud",
        Entrance::Terminal,
        |q| q.intent = Some(Intent::New),
    );
    assert_eq!(r.route(&new), start("cloud", "Also add a readiness probe"));
    // With no project named, it asks Where?, never the focus.
    let new = with("also add a readiness probe", Entrance::Terminal, |q| {
        q.intent = Some(Intent::New)
    });
    assert_eq!(asks(&r.route(&new)), Some(AskKind::Project));
}

#[test]
fn rule_5_at_the_terminal_the_folder_picks_the_project() {
    let (r, _) = router();
    assert_eq!(
        r.route(&with("fix the footer links", Entrance::Terminal, |q| q
            .folder =
            Some("/home/p/src/keys/site".into()))),
        start("keys", "Fix the footer links")
    );
    // Only a trusted clone, only at the terminal.
    assert_eq!(
        asks(
            &r.route(&with("fix the footer links", Entrance::Terminal, |q| q
                .folder =
                Some("/home/p/src/keys/../../../etc".into())))
        ),
        Some(AskKind::Project)
    );
    assert_eq!(
        asks(
            &r.route(&with("fix the footer links", Entrance::Terminal, |q| q
                .folder =
                Some("/tmp/keys".into())))
        ),
        Some(AskKind::Project)
    );
    assert_eq!(
        asks(
            &r.route(&with("fix the footer links", Entrance::Mcp, |q| q.folder =
                Some("/home/p/src/keys".into())))
        ),
        Some(AskKind::Project)
    );
}

#[test]
fn rule_6_work_waiting_on_the_person_asks_new_or_reply() {
    let (r, _) = router();
    let s = "add a status badge on the docs repo";
    let Routed::Ask(a) = r.route(&req(s, Entrance::Chat)) else {
        panic!("asks")
    };
    assert_eq!(a.kind, AskKind::NewOrReply);
    assert_eq!(
        a.question,
        "New work, or a reply to \"Rewrite the onboarding guide\"?"
    );
    assert_eq!(
        a.choices.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        [choice::NEW, choice::REPLY]
    );
    let answered = |c: &str| {
        with(s, Entrance::Chat, |q| {
            q.answers = vec![Answer {
                kind: AskKind::NewOrReply,
                choice: c.into(),
            }]
        })
    };
    assert_eq!(
        r.route(&answered(choice::NEW)),
        start("docs", "Add a status badge")
    );
    assert_eq!(r.route(&answered(choice::REPLY)), cont(7, Act::Message));
    // Through the folder too.
    let folder = with("add a status badge", Entrance::Terminal, |q| {
        q.folder = Some("/home/p/src/docs".into())
    });
    assert_eq!(asks(&r.route(&folder)), Some(AskKind::NewOrReply));
}

#[test]
fn rule_7_nothing_names_a_project_asks_where_recent_work_first() {
    let (r, _) = router();
    let Routed::Ask(a) = r.route(&req("fix it", Entrance::Chat)) else {
        panic!("T3c: asks")
    };
    assert_eq!(a.kind, AskKind::Project);
    assert_eq!(a.question, "Where?");
    let order: Vec<&str> = a.choices.iter().map(|c| c.id.as_str()).collect();
    // web's pricing page 3 min ago, gruntas 5, shop-api 10, cloud 15, docs
    // 20, shop 120, then keys with no work.
    assert_eq!(
        order,
        [
            "web", "gruntas", "shop-api", "cloud", "docs", "shop", "keys"
        ]
    );
}

#[test]
fn a_chat_sentence_the_rules_leave_unplaced_says_so() {
    let (r, _) = router();
    assert_eq!(
        r.route(&req("thanks, that's all for today", Entrance::Chat)),
        Routed::Unplaced
    );
    assert_eq!(
        r.route(&req("what's on today?", Entrance::Chat)),
        Routed::Unplaced
    );
    // Even with a focus: the assistant's, never a message to it.
    focus(
        &r,
        3,
        Entrance::Chat,
        Some(Origin::Chat {
            chat: "telegram".into(),
            message: 1,
        }),
    );
    assert_eq!(
        r.route(&with("how's it going?", Entrance::Chat, |q| q.origin =
            Some(Origin::Chat {
                chat: "telegram".into(),
                message: 2
            }))),
        Routed::Unplaced
    );
    // A named project is rule 3's, unless the sentence is a question.
    for s in ["no, use cents in shop", "ok, fix the login test in gruntas"] {
        assert!(
            matches!(
                r.route(&req(s, Entrance::Chat)),
                Routed::Route(Route::Start { .. })
            ),
            "{s}"
        );
    }
    assert_eq!(
        r.route(&req("what's failing in shop?", Entrance::Chat)),
        Routed::Unplaced
    );
    for e in [Entrance::Terminal, Entrance::Mcp, Entrance::Assistant] {
        assert_eq!(
            asks(&r.route(&req("what's on today?", e))),
            Some(AskKind::Project),
            "{e:?}"
        );
    }
}

// ---- The order ----

#[test]
fn a_reply_beats_everything() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, None);
    // A verb with another session's words, a named project and a focus.
    let s = with(
        "tell the onboarding one to wait, in gruntas",
        Entrance::Chat,
        |q| q.reply_to = Some(ReplyTo::Session { session: id(5) }),
    );
    assert_eq!(r.route(&s), cont(5, Act::Message));
}

#[test]
fn a_named_project_beats_the_focus() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Terminal, None);
    assert_eq!(
        r.route(&req(
            "also add a readiness probe in gruntas",
            Entrance::Terminal
        )),
        start("gruntas", "Also add a readiness probe")
    );
    // The focus beats the folder.
    assert_eq!(
        r.route(&with(
            "also add a readiness probe",
            Entrance::Terminal,
            |q| q.folder = Some("/home/p/src/keys".into())
        )),
        cont(3, Act::Message)
    );
}

#[test]
fn a_verb_with_title_words_beats_a_named_project_and_the_focus() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, None);
    assert_eq!(
        r.route(&req(
            "tell the pairing task to rebase on main in gruntas",
            Entrance::Chat
        )),
        cont(6, Act::Message)
    );
}

#[test]
fn an_undone_start_asks_even_when_its_session_is_gone() {
    let (r, _) = router();
    let gone = with("fix the cart badge in shop", Entrance::Chat, |q| {
        q.not = Some(Not {
            session: id(99),
            undo: Undo::Start,
        })
    });
    assert_eq!(asks(&r.route(&gone)), Some(AskKind::Project));
}

// ---- The focus ----

#[test]
fn the_focus_expires_after_15_minutes() {
    let (r, clock) = router();
    focus(&r, 3, Entrance::Terminal, None);
    clock.store(NOW + FOCUS_MS, Ordering::SeqCst);
    assert_eq!(
        r.route(&req("also add a readiness probe", Entrance::Terminal)),
        cont(3, Act::Message),
        "at 15 minutes, still the focus"
    );
    // Acting on it keeps it: 15 minutes from now.
    clock.store(NOW + 2 * FOCUS_MS, Ordering::SeqCst);
    assert_eq!(
        r.route(&req("and a liveness probe", Entrance::Terminal)),
        cont(3, Act::Message)
    );
    clock.store(NOW + 3 * FOCUS_MS + 1, Ordering::SeqCst);
    assert_eq!(
        asks(&r.route(&req("and a startup probe", Entrance::Terminal))),
        Some(AskKind::Project),
        "past 15 minutes, Where?"
    );
}

#[test]
fn the_focus_is_kept_per_entrance() {
    let (r, _) = router();
    let tg = |m| {
        Some(Origin::Chat {
            chat: "telegram".into(),
            message: m,
        })
    };
    focus(&r, 3, Entrance::Terminal, None);
    focus(&r, 13, Entrance::Chat, tg(1));
    assert_eq!(
        r.route(&req("also add a readiness probe", Entrance::Terminal)),
        cont(3, Act::Message)
    );
    assert_eq!(
        r.route(&with("also add a readiness probe", Entrance::Chat, |q| q
            .origin =
            tg(2))),
        cont(13, Act::Message),
        "per adapter, not per message"
    );
    assert_eq!(
        asks(&r.route(&req("also add a readiness probe", Entrance::Mcp))),
        Some(AskKind::Project),
        "the agent has none"
    );
    // An agent inside a session has its own.
    let inside = Some(Origin::Session { session: id(1) });
    focus(&r, 6, Entrance::Mcp, inside.clone());
    assert_eq!(
        r.route(&with("rebase it", Entrance::Mcp, |q| q.origin = inside.clone())),
        cont(6, Act::Message)
    );
    assert_eq!(
        asks(&r.route(&with("rebase it", Entrance::Mcp, |q| q.origin =
            Some(Origin::Session { session: id(2) })))),
        Some(AskKind::Project)
    );
}

#[test]
fn another_machines_request_is_never_this_ones_focus() {
    let (r, _) = router();
    let remote = with("anything", Entrance::Terminal, |q| q.remote = true);
    r.acted(&remote, &fake::sent());
    let _ = r.route(&with(
        "tell the pairing task to rebase",
        Entrance::Terminal,
        |q| q.remote = true,
    ));
    assert_eq!(
        asks(&r.route(&req("also add a readiness probe", Entrance::Terminal))),
        Some(AskKind::Project)
    );
    // Nor is it read: this machine's own focus never takes another
    // machine's request, at the terminal or a forwarded chat.
    focus(&r, 3, Entrance::Terminal, None);
    let tg = Some(Origin::Chat {
        chat: "telegram".into(),
        message: 1,
    });
    focus(&r, 13, Entrance::Chat, tg.clone());
    assert_eq!(
        asks(&r.route(&with(
            "also add a readiness probe",
            Entrance::Terminal,
            |q| q.remote = true
        ))),
        Some(AskKind::Project)
    );
    assert_eq!(
        asks(&r.route(&with("stop it", Entrance::Terminal, |q| q.remote = true))),
        Some(AskKind::Session)
    );
    assert_eq!(
        asks(
            &r.route(&with("also add a readiness probe", Entrance::Chat, |q| {
                q.remote = true;
                q.origin = tg.clone();
            }))
        ),
        Some(AskKind::Project)
    );
    // This machine's own still is.
    assert_eq!(
        r.route(&req("also add a readiness probe", Entrance::Terminal)),
        cont(3, Act::Message)
    );
}

#[test]
fn a_reply_to_work_no_longer_held_never_takes_the_focus() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, None);
    let stopped = |s: &str| {
        with(s, Entrance::Chat, |q| {
            q.reply_to = Some(ReplyTo::Session { session: id(8) })
        })
    };
    assert_eq!(
        asks(&r.route(&stopped("also rotate the signing key"))),
        Some(AskKind::Project)
    );
    // A project it names still counts (rule 3); only the focus and the
    // folder are guesses it never takes.
    assert_eq!(
        r.route(&stopped("also rotate the signing key in cloud")),
        start("cloud", "Also rotate the signing key"),
        "rule 3's new work"
    );
    // Answered: new work in that project.
    let mut answered = stopped("also rotate the signing key");
    answered.answers = vec![Answer {
        kind: AskKind::Project,
        choice: "keys".into(),
    }];
    assert_eq!(
        r.route(&answered),
        start("keys", "Also rotate the signing key")
    );
}

#[test]
fn tell_it_to_goes_to_the_focus_and_without_one_asks() {
    let (r, _) = router();
    assert_eq!(
        asks(&r.route(&req("tell it to rebase", Entrance::Terminal))),
        Some(AskKind::Session)
    );
    focus(&r, 3, Entrance::Terminal, None);
    assert_eq!(
        r.route(&req("tell it to rebase", Entrance::Terminal)),
        cont(3, Act::Message)
    );
    assert_eq!(
        r.route(&req("ask it whether the probe passed", Entrance::Terminal)),
        cont(3, Act::Message)
    );
}

#[test]
fn a_reply_to_stopped_work_still_reads_rule_2_and_the_chat_check() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, None);
    let stopped = |s: &str| {
        with(s, Entrance::Chat, |q| {
            q.reply_to = Some(ReplyTo::Session { session: id(8) })
        })
    };
    let Routed::Ask(a) = r.route(&stopped("stop the checkout one")) else {
        panic!("asks")
    };
    assert_eq!(a.kind, AskKind::Session);
    assert_eq!(
        a.choices.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        [id(5), id(4)],
        "rule 2's checkout pick-one, not Where?"
    );
    assert_eq!(
        r.route(&stopped("tell the pairing task to wait")),
        cont(6, Act::Message)
    );
    assert_eq!(r.route(&stopped("thanks")), Routed::Unplaced);
    // A pronoun is not the focus: the reply meant the stopped one.
    assert_eq!(asks(&r.route(&stopped("stop it"))), Some(AskKind::Session));
}

#[test]
fn the_one_about_its_words_reads_on_past_about() {
    // Each on a fresh board whose terminal focus is "Add a health check".
    let route = |s: &str| {
        let (r, _) = router();
        focus(&r, 3, Entrance::Terminal, None);
        r.route(&req(s, Entrance::Terminal))
    };
    assert_eq!(
        route("stop the one about the login test"),
        cont(1, Act::Stop),
        "the login test's, never the focus"
    );
    assert_eq!(
        route("stop the one with the flaky test"),
        cont(1, Act::Stop)
    );
    assert_eq!(
        asks(&route("stop the one that keeps failing")),
        Some(AskKind::Session)
    );
    assert_eq!(
        asks(&route("tell the one with the login bug to rebase")),
        Some(AskKind::Session),
        "no title has a bug: asks, never the focus"
    );
    // A bare pronoun still ends at `to`: the focus.
    assert_eq!(route("tell it to rebase"), cont(3, Act::Message));
    // "them" is no one session: it asks.
    assert_eq!(asks(&route("tell them to wait")), Some(AskKind::Session));
}

#[test]
fn a_session_answer_beats_a_focus_set_since() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Terminal, None);
    assert_eq!(
        r.route(&with("", Entrance::Terminal, |q| {
            q.intent = Some(Intent::Stop);
            q.answers = vec![Answer {
                kind: AskKind::Session,
                choice: id(13),
            }];
        })),
        cont(13, Act::Stop)
    );
}

/// A router over one session: a new user's board.
fn one_session_router() -> Routing {
    let only = board().into_iter().find(|h| h.session == id(3)).unwrap();
    let stopped = board().into_iter().find(|h| h.session == id(8)).unwrap();
    Routing::new(Arc::new(FakeHeld::with(vec![only, stopped])), projects).with_clock(|| NOW)
}

#[test]
fn with_one_session_held_words_that_name_nothing_still_ask() {
    let r = one_session_router();
    for (sentence, entrance) in [
        ("stop the agent", Entrance::Terminal),
        ("stop the deploy one", Entrance::Chat),
        ("tell the deploy one to wait", Entrance::Chat),
        ("tell it to rebase", Entrance::Terminal),
        ("stop it", Entrance::Terminal),
    ] {
        let Routed::Ask(a) = r.route(&req(sentence, entrance)) else {
            panic!("{sentence}: asks")
        };
        assert_eq!(a.kind, AskKind::Session, "{sentence}");
        assert_eq!(a.choices.len(), 1, "{sentence}: the one there is");
    }
    // `sessions stop` with no focus, and a message to a stopped session.
    assert_eq!(
        asks(&r.route(&with("", Entrance::Terminal, |q| q.intent = Some(Intent::Stop)))),
        Some(AskKind::Session)
    );
    assert_eq!(
        asks(&r.route(&with("wait", Entrance::Terminal, |q| q.intent =
            Some(Intent::Message { to: id(8) })))),
        Some(AskKind::Session)
    );
    // Its words, its id, or the answer to the question act.
    assert_eq!(
        r.route(&req("stop the health check one", Entrance::Chat)),
        cont(3, Act::Stop)
    );
    assert_eq!(
        r.route(&with("", Entrance::Terminal, |q| {
            q.intent = Some(Intent::Stop);
            q.answers = vec![Answer {
                kind: AskKind::Session,
                choice: id(3),
            }];
        })),
        cont(3, Act::Stop)
    );
}

#[test]
fn reply_answered_with_the_waiting_session_gone_asks() {
    // The onboarding guide was docs' waiting work; by the time [Reply] is
    // answered it is gone, and docs holds one other session: ask, never it.
    let q = with("add a status badge on the docs repo", Entrance::Chat, |q| {
        q.answers = vec![Answer {
            kind: AskKind::NewOrReply,
            choice: choice::REPLY.into(),
        }]
    });
    let gone = Routing::new(
        Arc::new(FakeHeld::with(
            board()
                .into_iter()
                .filter(|h| h.session != id(7))
                .chain(std::iter::once(HeldSession {
                    session: id(16),
                    title: "Fix typos".into(),
                    project: "docs".into(),
                    state: SessionState::Running,
                    ..board()[0].clone()
                }))
                .collect(),
        )),
        projects,
    )
    .with_clock(|| NOW);
    assert_eq!(asks(&gone.route(&q)), Some(AskKind::Session));
}

// ---- Running work a chat started ----

/// A sentence from the Telegram chat.
fn tg(sentence: &str) -> Request {
    with(sentence, Entrance::Chat, |q| {
        q.origin = Some(Origin::Chat {
            chat: "telegram".into(),
            message: 7,
        })
    })
}

fn tg_focus(r: &Routing, n: u32) {
    focus(r, n, Entrance::Chat, tg("").origin);
}

/// `held`'s session `n`, moved.
fn moved(held: &FakeHeld, n: u32, f: impl FnOnce(&mut HeldSession)) {
    let mut all = held.held.lock().unwrap();
    f(all.iter_mut().find(|h| h.session == id(n)).unwrap());
}

/// The question's choice ids.
fn offered(routed: &Routed) -> Vec<String> {
    match routed {
        Routed::Ask(a) => a.choices.iter().map(|c| c.id.clone()).collect(),
        other => panic!("asks, got {other:?}"),
    }
}

fn picked(sentence: &str, choice: &str) -> Request {
    let mut q = tg(sentence);
    q.answers = vec![Answer {
        kind: AskKind::NewOrReply,
        choice: choice.into(),
    }];
    q
}

#[test]
fn a_chats_focus_lasts_while_its_session_goes_and_15_minutes_after() {
    use SessionState::*;
    let hours = 5 * 60 * MIN;
    for state in [Queued, Cloning, Running, Waiting] {
        let (r, held, clock) = router_and_held(chat_board());
        tg_focus(&r, 3);
        moved(&held, 3, |h| h.state = state);
        clock.store(NOW + hours, Ordering::SeqCst);
        // Another entrance's focus set meanwhile drops no chat's.
        focus(&r, 1, Entrance::Terminal, None);
        assert_eq!(
            r.route(&tg("make the hero darker")),
            cont(3, Act::Message),
            "{state:?}, hours on"
        );
    }
    // Its turn ended hours after the last word to it: 15 minutes from then.
    let after = |ended: Option<i64>, now: i64| {
        let (r, held, clock) = router_and_held(chat_board());
        tg_focus(&r, 3);
        moved(&held, 3, |h| (h.state, h.ended_ms) = (Idle, ended));
        clock.store(now, Ordering::SeqCst);
        r.route(&tg("make the hero darker"))
    };
    let ended = NOW + hours;
    assert_eq!(
        after(Some(ended), ended + FOCUS_MS),
        cont(3, Act::Message),
        "at 15 minutes, still the focus"
    );
    assert_eq!(
        asks(&after(Some(ended), ended + FOCUS_MS + 1)),
        Some(AskKind::Project)
    );
    // An older record does not say when: 15 minutes from the last word.
    assert_eq!(after(None, NOW + FOCUS_MS), cont(3, Act::Message));
    assert_eq!(
        asks(&after(None, NOW + FOCUS_MS + 1)),
        Some(AskKind::Project)
    );
}

#[test]
fn a_chats_focus_follows_a_queued_start_under_the_id_it_begins_with() {
    let (r, held, clock) = router_and_held(chat_board());
    tg_focus(&r, 3);
    moved(&held, 3, |h| {
        h.session = id(30);
        h.accepted_as = Some(id(3));
    });
    clock.store(NOW + 60 * MIN, Ordering::SeqCst);
    assert_eq!(r.route(&tg("make the hero darker")), cont(30, Act::Message));
    // A reply to its line, and [Not that one] on it, carry the first id too.
    let mut reply = tg("make the hero darker");
    reply.reply_to = Some(ReplyTo::Session { session: id(3) });
    assert_eq!(r.route(&reply), cont(30, Act::Message));
    let mut undone = tg("make the hero darker in cloud");
    undone.not = Some(Not {
        session: id(3),
        undo: Undo::Message {
            message: fake::MESSAGE.into(),
        },
    });
    assert!(!offered(&r.route(&undone)).contains(&id(30)));
}

#[test]
fn the_terminals_and_an_agents_focus_still_end_at_15_minutes() {
    for e in [Entrance::Terminal, Entrance::Mcp] {
        let (r, _, clock) = router_and_held(chat_board());
        focus(&r, 3, e, None);
        clock.store(NOW + FOCUS_MS + 1, Ordering::SeqCst);
        assert_eq!(
            asks(&r.route(&req("make the hero darker", e))),
            Some(AskKind::Project),
            "{e:?}, its session still running"
        );
    }
}

#[test]
fn a_chat_naming_a_project_reaches_its_one_running_session_and_can_undo_it() {
    let (r, _) = router_over(chat_board());
    let s = "make the hero darker in cloud";
    assert_eq!(r.route(&tg(s)), cont(3, Act::Message));
    // [Not that one]: new work is one tap away, never that session again.
    let undone = |answer: Option<&str>| {
        let mut q = answer.map_or_else(|| tg(s), |a| picked(s, a));
        q.not = Some(Not {
            session: id(3),
            undo: Undo::Message {
                message: fake::MESSAGE.into(),
            },
        });
        r.route(&q)
    };
    let choices = offered(&undone(None));
    assert_eq!(choices[0], choice::NEW);
    assert!(!choices.contains(&id(3)));
    assert_eq!(
        undone(Some(choice::NEW)),
        start("cloud", "Make the hero darker")
    );
    assert_eq!(asks(&undone(Some(&id(3)))), Some(AskKind::Session));
    // Another machine's start placed here is never read as a message.
    let mut placed = tg(s);
    placed.remote = true;
    assert_eq!(r.route(&placed), start("cloud", "Make the hero darker"));
}

#[test]
fn two_running_sessions_or_a_focus_elsewhere_ask_which_with_new_work() {
    let (r, _) = router_over(chat_board());
    let web = "make the hero darker in web";
    let Routed::Ask(a) = r.route(&tg(web)) else {
        panic!("asks")
    };
    assert_eq!(a.question, "New work, or a reply to one of these?");
    assert_eq!(a.choices[0].label, "New work");
    assert_eq!(a.choices[1].label, "Redo the hero");
    assert_eq!(
        offered(&Routed::Ask(a)),
        [choice::NEW.to_string(), id(17), id(18)]
    );
    assert_eq!(r.route(&picked(web, &id(18))), cont(18, Act::Message));
    assert_eq!(
        r.route(&picked(web, choice::NEW)),
        start("web", "Make the hero darker")
    );
    // Ask first's yes, to the start it named, starts it.
    let mut yes = picked(web, choice::NEW);
    yes.answers.push(Answer {
        kind: AskKind::ConfirmStart,
        choice: choice::YES.into(),
    });
    assert_eq!(r.route(&yes), start("web", "Make the hero darker"));
    // One gone since it was offered is asked again, never guessed.
    assert_eq!(asks(&r.route(&picked(web, &id(8)))), Some(AskKind::Session));
    // The focus in another project: that one, and the one named.
    let (r, _) = router_over(chat_board());
    tg_focus(&r, 17);
    assert_eq!(
        offered(&r.route(&tg("make the hero darker in cloud"))),
        [choice::NEW.to_string(), id(17), id(3)]
    );
}

/// "claude" names no session where only Codex runs: not the Codex one.
#[test]
fn a_verb_whose_words_fit_no_session_never_reaches_the_one_running_there() {
    let codex = || {
        let mut all = chat_board();
        all.retain(|h| h.session == id(3));
        assert_eq!(all[0].harness, Harness::Codex);
        all
    };
    for s in [
        "ask claude to rework billing in cloud",
        "continue the billing work in cloud",
    ] {
        for focused in [None, Some(3)] {
            let (r, _) = router_over(codex());
            if let Some(n) = focused {
                tg_focus(&r, n);
            }
            assert_eq!(
                offered(&r.route(&tg(s))),
                [choice::NEW.to_string(), id(3)],
                "{s}, focus {focused:?}"
            );
            assert_eq!(r.route(&picked(s, &id(3))), cont(3, Act::Message));
        }
    }
    // Nothing a chat started runs there: new work, as before.
    let (r, _) = router_over(chat_board());
    assert_eq!(
        r.route(&tg("continue the billing work in gruntas")),
        start("gruntas", "Continue the billing work")
    );
}

/// A harness's name with a project beside it: what is offered.
#[test]
fn a_harness_named_with_a_project_leaves_out_its_sessions_elsewhere() {
    let s = "ask claude to rework billing in cloud";
    let (r, _) = router_over(one_claude_board());
    assert_eq!(offered(&r.route(&tg(s))), [choice::NEW.to_string(), id(3)]);
    assert_eq!(
        r.route(&picked(s, choice::NEW)),
        start("cloud", "Ask claude to rework billing")
    );
    // One of several is in cloud: it, or new work, and never one elsewhere.
    let (r, _) = router_over(chat_board());
    assert_eq!(offered(&r.route(&tg(s))), [choice::NEW.to_string(), id(13)]);
    assert_eq!(r.route(&picked(s, &id(13))), cont(13, Act::Message));
    // A title with the harness's name in it may be the one meant.
    let mut all = one_claude_board();
    all[0].title = "Bump codex to 2".into();
    let (r, _) = router_over(all);
    assert_eq!(
        offered(&r.route(&tg("ask codex to rework billing in cloud"))),
        [choice::NEW.to_string(), id(3), id(1)]
    );
    // The project given beside the sentence counts as named in it.
    let mut given = tg("ask claude to rework billing");
    given.project = Some("cloud".into());
    let (r, _) = router_over(one_claude_board());
    assert_eq!(offered(&r.route(&given)), [choice::NEW.to_string(), id(3)]);
    // A stop never takes the one elsewhere, nor new work.
    let stop = tg("stop claude - it broke billing in cloud");
    assert_eq!(asks(&r.route(&stop)), Some(AskKind::Session));
}

/// A reply, or a session named, with words that may say new work: asks.
#[test]
fn a_named_session_and_words_that_may_be_new_work_ask() {
    let (r, _) = router_over(chat_board());
    tg_focus(&r, 3);
    let reply = |s: &str| {
        let mut q = tg(s);
        q.reply_to = Some(ReplyTo::Session { session: id(3) });
        r.route(&q)
    };
    for s in [
        "bump tokio as a separate task",
        "start a new session for the footer",
    ] {
        assert_eq!(offered(&reply(s)), [choice::NEW.to_string(), id(3)], "{s}");
    }
    // A thing to build, or a no to new work, is for the session named.
    for s in ["add a new task list", "don't do it as a separate task"] {
        assert_eq!(reply(s), cont(3, Act::Message), "{s}");
    }
    assert_eq!(
        r.route(&tg("tell it to add a new task list")),
        cont(3, Act::Message)
    );
}

/// Two machines may spell a project's case apart.
#[test]
fn a_project_held_in_another_case_is_the_same_project() {
    let spelled = |n: u32, project: &str| {
        let mut all = chat_board();
        all.iter_mut().find(|h| h.session == id(n)).unwrap().project = project.into();
        router_over(all).0
    };
    let s = "make the hero darker in cloud";
    assert_eq!(spelled(3, "Cloud").route(&tg(s)), cont(3, Act::Message));
    // As the focus, it is no focus elsewhere.
    let r = spelled(3, "Cloud");
    tg_focus(&r, 3);
    assert_eq!(r.route(&tg(s)), cont(3, Act::Message));
    // Rule 6, at the terminal: what waits there is asked about.
    let docs = spelled(7, "Docs").route(&req("add a status badge in docs", Entrance::Terminal));
    assert_eq!(asks(&docs), Some(AskKind::NewOrReply));
    // [Wrong place] never offers the place it was.
    let mut undone = tg(s);
    undone.not = Some(Not {
        session: id(3),
        undo: Undo::Start,
    });
    let places = offered(&spelled(3, "Cloud").route(&undone));
    assert!(!places.iter().any(|p| p.eq_ignore_ascii_case("cloud")));
}

#[test]
fn a_queued_start_or_a_reply_to_stopped_work_asks_before_it_steers() {
    let s = "make the hero darker in cloud";
    // Queued, and not the focus: it may be about that start, or new work.
    let (r, held, _) = router_and_held(chat_board());
    moved(&held, 3, |h| h.state = SessionState::Queued);
    assert_eq!(offered(&r.route(&tg(s))), [choice::NEW.to_string(), id(3)]);
    tg_focus(&r, 3);
    assert_eq!(r.route(&tg(s)), cont(3, Act::Message), "queued, the focus");
    // A reply to work since stopped does not mean the one running there.
    let (r, held, _) = router_and_held(chat_board());
    moved(&held, 19, |h| h.state = SessionState::Ended);
    let mut reply = tg(s);
    reply.reply_to = Some(ReplyTo::Session { session: id(19) });
    assert_eq!(offered(&r.route(&reply)), [choice::NEW.to_string(), id(3)]);
}

#[test]
fn a_start_said_yes_to_is_never_a_message_to_one_begun_meanwhile() {
    let (r, _) = router_over(chat_board());
    let mut yes = tg("bump tokio in cloud");
    yes.answers = vec![Answer {
        kind: AskKind::ConfirmStart,
        choice: choice::YES.into(),
    }];
    assert_eq!(r.route(&yes), start("cloud", "Bump tokio"));
}

/// A chat's "stop … if …" offers that session a message, never its end.
#[test]
fn a_chats_stop_that_goes_on_is_offered_as_a_message() {
    let (r, _) = router_over(chat_board());
    let s = "stop the health check if the db is down in cloud";
    assert_eq!(offered(&r.route(&tg(s))), [choice::NEW.to_string(), id(3)]);
    assert_eq!(r.route(&picked(s, &id(3))), cont(3, Act::Message));
    assert_eq!(
        r.route(&tg("stop everything if the db is down")),
        Routed::Route(Route::StopAll),
        "which confirms first"
    );
}

/// The harness a chat's request asks for counts as one its sentence names.
#[test]
fn a_harness_asked_for_beside_the_sentence_is_not_the_other_ones() {
    let (r, _) = router_over(chat_board());
    let asked = |h: Harness| {
        let mut q = tg("bump tokio in cloud");
        q.harness = Some(h);
        r.route(&q)
    };
    assert_eq!(asked(Harness::Codex), cont(3, Act::Message));
    assert_eq!(
        offered(&asked(Harness::Claude)),
        [choice::NEW.to_string(), id(3)]
    );
}

#[test]
fn a_chats_new_work_is_new_even_beside_running_work() {
    let (r, _) = router_over(chat_board());
    tg_focus(&r, 3);
    assert_eq!(
        r.route(&tg("new work: bump tokio in cloud")),
        start("cloud", "New work: bump tokio")
    );
    assert_eq!(
        asks(&r.route(&tg("new: bump tokio"))),
        Some(AskKind::Project),
        "no project named: Where?, never the focus"
    );
    // Naming a session, by its words or as "it", the two disagree: it asks.
    for s in [
        "tell the checkout one to bump tokio as a separate task",
        "tell it to bump tokio as a separate task",
    ] {
        let routed = r.route(&tg(s));
        assert_eq!(asks(&routed), Some(AskKind::NewOrReply), "{s}");
        assert_eq!(offered(&routed)[0], choice::NEW, "{s}");
    }
    // So in a reply.
    let mut reply = tg("new work: bump tokio in cloud");
    reply.reply_to = Some(ReplyTo::Session { session: id(3) });
    assert_eq!(offered(&r.route(&reply)), [choice::NEW.to_string(), id(3)]);
}

// ---- Naming (D7) ----

#[test]
fn stop_the_agent_asks() {
    let (r, _) = router();
    assert_eq!(
        asks(&r.route(&req("stop the agent", Entrance::Terminal))),
        Some(AskKind::Session)
    );
    // Even with a focus: session words name no one.
    focus(&r, 3, Entrance::Terminal, None);
    assert_eq!(
        asks(&r.route(&req("stop the agent", Entrance::Terminal))),
        Some(AskKind::Session)
    );
    // A pronoun is the focus.
    assert_eq!(
        r.route(&req("stop it", Entrance::Terminal)),
        cont(3, Act::Stop)
    );
    assert!(
        matches!(r.name("the agent"), Named::Ask(a) if a.kind == AskKind::Session && a.choices.len() == 14),
        "every session not stopped"
    );
}

#[test]
fn checkout_matching_two_sessions_asks_a_pick_one() {
    let (r, _) = router();
    let Routed::Ask(a) = r.route(&req("stop the checkout one", Entrance::Chat)) else {
        panic!("asks")
    };
    assert_eq!(a.kind, AskKind::Session);
    assert_eq!(
        a.choices.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        [id(5), id(4)],
        "latest first"
    );
    let details: Vec<&str> = a
        .choices
        .iter()
        .map(|c| c.detail.as_deref().unwrap())
        .collect();
    assert_eq!(
        details,
        ["shop-api · running · 10 min", "shop · running · 2 h"],
        "told apart by state and time"
    );
    assert!(
        a.choices
            .iter()
            .all(|c| c.label == "Checkout totals are off"),
        "D19: titles, no ids"
    );
    let Named::PickOne(c) = r.name("checkout") else {
        panic!("a pick-one")
    };
    assert_eq!((c.len(), c[0].age_secs, c[1].age_secs), (2, 600, 7200));
    // The project's name tells them apart in the words.
    assert_eq!(r.name("the checkout one in shop"), Named::One(id(4)));
}

#[test]
fn tell_the_pairing_task_resolves_and_an_id_still_resolves() {
    let (r, _) = router();
    assert_eq!(
        r.route(&req(
            "tell the pairing task to use the new socket",
            Entrance::Chat
        )),
        cont(6, Act::Message)
    );
    assert_eq!(r.name("the pairing task"), Named::One(id(6)));
    assert_eq!(r.name(&id(13)), Named::One(id(13)));
    assert_eq!(
        r.route(&with("trim more", Entrance::Terminal, |q| q.intent =
            Some(Intent::Message { to: id(13) }))),
        cont(13, Act::Message)
    );
    assert_eq!(
        r.route(&with(&id(13), Entrance::Terminal, |q| q.intent =
            Some(Intent::Stop))),
        cont(13, Act::Stop)
    );
    // A stopped session's id names nothing.
    assert!(matches!(r.name(&id(8)), Named::Ask(_)));
}

#[test]
fn naming_is_by_whole_words_of_the_title() {
    let (r, _) = router();
    assert!(
        matches!(r.name("the checkouts one"), Named::Ask(_)),
        "checkouts is not checkout: whole words"
    );
    assert!(
        matches!(r.name("the login fix"), Named::One(s) if s == id(1)),
        "any order"
    );
    assert_eq!(
        r.name("the codex one in cloud"),
        Named::One(id(3)),
        "harness and project words"
    );
    assert!(
        matches!(r.name("do it"), Named::Ask(_)),
        "words that leave nothing ask"
    );
}

// ---- 30 sentences, 0 wrong acts ----

/// What a sentence must come to: an act, or a question of a kind.
#[derive(Debug, PartialEq)]
enum Want {
    Act(Routed),
    Asks(AskKind),
    Unplaced,
}

type Setup = Box<dyn Fn(&mut Request)>;

/// A sentence, its entrance, the focus, what else the request carries, and
/// what it must come to.
type Case = (&'static str, Entrance, Option<u32>, Setup, Want);

/// Sentences about new tasks and sessions that may ask for what a program
/// does, or say where a bug shows, as well as for new work: each asks, over
/// [`chat_board`], with no focus, its cloud session or the docs one.
const MAYBE_NEW: [&str; 94] = [
    "log each retry as a separate task in cloud",
    "show every import as a new task in cloud",
    "make checkout open in a new session in cloud",
    "start fresh work on tokio in cloud",
    "create a new task to clean up old carts every night in cloud",
    "create a new agent to answer refunds in cloud",
    "create a new session, then redirect to the cart in cloud",
    "open a new session to Postgres in cloud",
    "log all retries as a separate task in cloud",
    "log failed retries as a new task in cloud",
    "show imports as a new task in cloud",
    "after logout, in a new session, the cart is empty in cloud",
    "in a new session - the cart is empty in cloud",
    "start a new session for users who log in again in cloud",
    // Their close variants.
    "create a new session to remember the cart in cloud",
    "start a new session to Postgres in cloud",
    "start a new task to clean up old carts in cloud",
    "open a new session - the cart is empty in cloud",
    "the cart is empty, in a new session in cloud",
    "log all retries, as a separate task in cloud",
    "separately log failed retries in cloud",
    // New work, but in words that could be either.
    "bump tokio in cloud as a separate task",
    "new work, bump tokio in cloud",
    "new, bump tokio in cloud",
    // A session asked for in other words.
    "start a new codex session in cloud to bump tokio",
    "start another codex in cloud to bump tokio",
    "start a second session in cloud to bump tokio",
    "start codex in cloud to bump tokio",
    "let's spin up an agent in cloud to bump tokio",
    "bump tokio in cloud, as its own task",
    "bump tokio in a session of its own in cloud",
    "run two new jobs in cloud to bump tokio and serde",
    "start another one in cloud to bump tokio",
    "spin up another one in cloud to bump tokio",
    "start another in cloud to bump tokio",
    "bump tokio in cloud on its own",
    "bump tokio in cloud in parallel",
    "bump tokio in cloud, separate from the health check",
    // The running one set aside.
    "don't touch the running session, bump tokio in cloud",
    "leave the health check alone and bump tokio in cloud",
    "unrelated, bump tokio in cloud",
    "bump tokio in cloud, not in the running session",
    "bump tokio in cloud, don't use the running session",
    "bump tokio in cloud independently",
    "update the readme in cloud, separate to the health check",
    "update the readme in cloud\u{2014}separate",
    // A harness it does not run.
    "start a new claude session in cloud to bump tokio",
    "use claude to bump tokio in cloud",
    "bump tokio in cloud with claude's help",
    // "…, as a new …" after words that may describe a program.
    "that shouldn't be shown, as a separate task in cloud",
    "we can't ship that, as a separate task in cloud",
    "treat a refresh, as a new session in cloud",
    "answer refunds, as a separate agent in cloud",
    "implement refunds, as a separate agent in cloud",
    // So may a colon, a dash, or nothing.
    "create a new session: set the cookie, then redirect in cloud",
    "create a new session in cloud",
    "open a new session in cloud",
    "in a new session: the cart is empty in cloud",
    "separate: header, footer in cloud",
    "separate - header, footer in cloud",
    "new - the cart is empty in cloud",
    "separate work: home, office in cloud",
    // It says it is new or separate, with no session word by it.
    "this is separate, bump tokio in cloud",
    "this is new: bump tokio in cloud",
    "bump tokio in cloud, it's separate",
    "another one: bump tokio in cloud",
    "something else: bump tokio in cloud",
    "new PR in cloud: bump tokio",
    "bump tokio in cloud in a separate PR",
    "bump tokio in cloud on a separate branch",
    "not related to the health check: bump tokio in cloud",
    "don't mix this with the health check: bump tokio in cloud",
    // Their close variants.
    "this is separate so bump tokio in cloud",
    "bump tokio in cloud, keep it separate",
    "a completely different thing - bump tokio in cloud",
    "bump tokio in cloud in its own pull request",
    "on another note, bump tokio in cloud",
    "bump tokio in cloud, independent of the health check",
    "nothing to do with the health check: bump tokio in cloud",
    "this isn't part of the health check, bump tokio in cloud",
    // A clause that only says so, by any name.
    "new piece of work: bump tokio in cloud",
    "separate piece of work, bump tokio in cloud",
    "this is a new piece of work, a pricing page in cloud",
    "I have a separate request for cloud: add a pricing page",
    "do something separate in cloud: bump tokio",
    "bump tokio in cloud, completely separate",
    "bump tokio in cloud (separate)",
    "bump tokio in cloud as something separate",
    // Their close variants.
    "bump tokio in cloud as something new",
    "I have a separate request for cloud to add a pricing page",
    "separate request\nadd a pricing page in cloud",
    "make this a separate request: add a pricing page in cloud",
    "bump tokio in cloud, a separate request",
    "bump tokio in cloud, should be separate",
];

/// Follow-ups with those words about what is built: each goes to the cloud
/// session, with no focus or that one.
const NOT_NEW: [&str; 8] = [
    "add a new hero in cloud",
    "add a new hero, darker than the old one in cloud",
    "replace the old hero with the new one in cloud",
    "separate the header from the hero in cloud",
    "put the total on its own line in cloud",
    "make the hero darker, it's too bright in cloud",
    "I want you to add a new hero, darker than the old one in cloud",
    "make the hero darker, a different blue in cloud",
];

/// A chat's stops that may say what the work is to do: each asks, with no
/// focus, the cloud session or another as it.
const MAYBE_STOP: [&str; 11] = [
    "stop the health check if the db is down in cloud",
    "stop the health check, if the db is down in cloud",
    "stop the health check to save connections in cloud",
    "stop the health check with a timeout in cloud",
    "stop the health check that pings the db in cloud",
    "stop if the db is down in cloud",
    "stop the health check, it should only run at night in cloud",
    "stop the health check: only run it at night in cloud",
    "stop the health check - it should only run at night in cloud",
    "stop the health check, run it at night in cloud",
    "stop the health check - just move it to a cron job in cloud",
];

/// Running work a chat started, over [`chat_board`].
fn chat_cases() -> Vec<Case> {
    let mut cases = chat_acts();
    for s in MAYBE_NEW.into_iter().chain(MAYBE_STOP) {
        for focus in [None, Some(3), Some(7)] {
            cases.push((
                s,
                Entrance::Chat,
                focus,
                Box::new(|_: &mut Request| {}),
                Want::Asks(AskKind::NewOrReply),
            ));
        }
    }
    for s in NOT_NEW {
        for focus in [None, Some(3)] {
            cases.push((
                s,
                Entrance::Chat,
                focus,
                Box::new(|_: &mut Request| {}),
                Want::Act(cont(3, Act::Message)),
            ));
        }
    }
    cases
}

/// [`chat_board`] with one Claude session, in gruntas (1), beside the Codex
/// one a chat started in cloud (3).
fn one_claude_board() -> Vec<HeldSession> {
    let mut all = chat_board();
    all.retain(|h| [id(1), id(3)].contains(&h.session));
    all
}

/// A harness's name with a project named beside it, over
/// [`one_claude_board`]: never the session in another project.
fn one_claude_cases() -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    let mut case = |s, entrance, focus, want| {
        cases.push((s, entrance, focus, Box::new(|_: &mut Request| {}), want));
    };
    for s in [
        "ask claude to rework billing in cloud",
        "tell claude to use cents in cloud",
        "ask the claude one to use cents in cloud",
    ] {
        for focus in [None, Some(3), Some(1)] {
            case(s, Entrance::Chat, focus, Want::Asks(AskKind::NewOrReply));
        }
    }
    let to = |n| Want::Act(cont(n, Act::Message));
    // There, or with no project named, the name singles it out.
    case(
        "tell claude to use cents in gruntas",
        Entrance::Chat,
        None,
        to(1),
    );
    case(
        "tell codex to use cents in cloud",
        Entrance::Chat,
        None,
        to(3),
    );
    case("tell claude to use cents", Entrance::Chat, Some(3), to(1));
    // Title words beat the project.
    case(
        "tell the login one to use cents in cloud",
        Entrance::Chat,
        None,
        to(1),
    );
    // No session runs in docs: new work there.
    case(
        "ask claude to rework billing in docs",
        Entrance::Chat,
        None,
        Want::Act(start("docs", "Ask claude to rework billing")),
    );
    // The terminal's as before.
    case(
        "tell claude to use cents in cloud",
        Entrance::Terminal,
        None,
        to(1),
    );
    cases
}

fn chat_acts() -> Vec<Case> {
    use Entrance::*;
    let none = |_: &mut Request| {};
    vec![
        // One chat-started session running there, or waiting: it takes it.
        (
            "make the hero darker in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "make the hero darker in cloud",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "use cents in shop",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(20, Act::Message)),
        ),
        // Two, or a focus elsewhere: asks.
        (
            "make the hero darker in web",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "make the hero darker in web",
            Chat,
            Some(17),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "make the hero darker in cloud",
            Chat,
            Some(17),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "bump tokio in gruntas",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // Only terminal-started work there, or a turn done: as before.
        (
            "bump tokio in gruntas",
            Chat,
            None,
            Box::new(none),
            Want::Act(start("gruntas", "Bump tokio")),
        ),
        (
            "add a status badge on the docs repo",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "rotate the signing key in keys",
            Chat,
            None,
            Box::new(none),
            Want::Act(start("keys", "Rotate the signing key")),
        ),
        // The focus there but done, or a machine that does not say what
        // started its session: cannot tell.
        (
            "rotate the signing key in keys",
            Chat,
            Some(19),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "retry twice in shop-api",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // The focus with no project named.
        (
            "make the hero darker",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "add a new task list",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // It says it is new or separate work.
        (
            "new work: bump tokio in cloud",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "New work: bump tokio")),
        ),
        (
            "bump tokio in cloud, as a separate task",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "Bump tokio, as a separate task")),
        ),
        (
            "start a new session to bump tokio in web",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("web", "Start a new session to bump tokio")),
        ),
        (
            "new: bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        (
            "add a new task list in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // Words that name another session, or none: never the one there.
        (
            "continue the billing work in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "continue the billing work in cloud",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "continue to rework billing in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // Several Claude sessions are held, one of them in cloud.
        (
            "ask claude to rework billing in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // Plainly new.
        (
            "create a new session in cloud to bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "Create a new session to bump tokio")),
        ),
        (
            "open a new session in cloud to bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "Open a new session to bump tokio")),
        ),
        (
            "new session in cloud to bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "New session to bump tokio")),
        ),
        (
            "start a new session in cloud",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "Start a new session")),
        ),
        (
            "new: add a health check in cloud",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "New: add a health check")),
        ),
        // A harness named with no project: the focus, only if it runs it.
        (
            "start a new claude session to bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "start a new claude session to bump tokio",
            Chat,
            Some(7),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "start a new claude session to bump tokio",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        (
            "use claude to bump tokio",
            Chat,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "bump tokio with codex",
            Chat,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        // A stop that names it and no more, or says why after a dash.
        (
            "stop the health check in cloud",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(3, Act::Stop)),
        ),
        (
            "stop the health check - it broke",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(3, Act::Stop)),
        ),
        // The terminal's stop, as before.
        (
            "stop the health check if the db is down in cloud",
            Terminal,
            None,
            Box::new(none),
            Want::Act(cont(3, Act::Stop)),
        ),
        // The terminal and agents: rule 3 as before.
        (
            "use claude to bump tokio",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "continue the billing work in cloud",
            Terminal,
            None,
            Box::new(none),
            Want::Act(start("cloud", "Continue the billing work")),
        ),
        (
            "make the hero darker in cloud",
            Terminal,
            None,
            Box::new(none),
            Want::Act(start("cloud", "Make the hero darker")),
        ),
        (
            "make the hero darker in cloud",
            Mcp,
            Some(3),
            Box::new(none),
            Want::Act(start("cloud", "Make the hero darker")),
        ),
        (
            "make the hero darker in web",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "new work: bump tokio",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
    ]
}

#[test]
fn thirty_sentences_route_with_0_wrong_acts() {
    use Entrance::*;
    fn tg(m: i64) -> Option<Origin> {
        Some(Origin::Chat {
            chat: "telegram".into(),
            message: m,
        })
    }
    let none = |_: &mut Request| {};
    let cases: Vec<Case> = vec![
        // The spec's examples.
        (
            "stop the checkout one",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell the pairing task to use the new socket",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(6, Act::Message)),
        ),
        (
            "fix it",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        (
            "fix it",
            Terminal,
            None,
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        // Rule 1.
        (
            "also cover refunds in cloud",
            Chat,
            None,
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(4) })),
            Want::Act(cont(4, Act::Message)),
        ),
        (
            "go on",
            Chat,
            None,
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(14) })),
            Want::Act(cont(14, Act::Message)),
        ),
        // Rule 2.
        (
            "stop the checkout one in shop-api",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(5, Act::Stop)),
        ),
        (
            "ask the webhooks one whether it retried",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(15, Act::Message)),
        ),
        (
            "message the dark mode one: try again",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(10, Act::Message)),
        ),
        (
            "please continue the onboarding guide",
            Chat,
            None,
            Box::new(none),
            Want::Act(cont(7, Act::Message)),
        ),
        (
            "stop the agent",
            Terminal,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "stop the rotate registry keys one",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "stop everything",
            Chat,
            None,
            Box::new(none),
            Want::Act(Routed::Route(Route::StopAll)),
        ),
        (
            "tell the deploy one to wait",
            Chat,
            Some(3),
            Box::new(|q| q.origin = tg(9)),
            Want::Asks(AskKind::Session),
        ),
        // Rule 3.
        (
            "bump tokio in gruntas",
            Chat,
            None,
            Box::new(none),
            Want::Act(start("gruntas", "Bump tokio")),
        ),
        (
            "fix the cart badge in shop",
            Chat,
            None,
            Box::new(none),
            Want::Act(start("shop", "Fix the cart badge")),
        ),
        (
            "fix the sync for cloud in gruntas",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        (
            "also add a readiness probe in gruntas",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(start("gruntas", "Also add a readiness probe")),
        ),
        // Rule 4.
        (
            "also add a readiness probe",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "stop it",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Stop)),
        ),
        (
            "stop the checkout one in shop",
            Terminal,
            Some(3),
            Box::new(|q| q.intent = Some(Intent::New)),
            Want::Act(start("shop", "Stop the checkout one")),
        ),
        (
            "",
            Terminal,
            Some(13),
            Box::new(|q| q.intent = Some(Intent::Stop)),
            Want::Act(cont(13, Act::Stop)),
        ),
        // Rule 5.
        (
            "fix the footer links",
            Terminal,
            None,
            Box::new(|q| q.folder = Some("/home/p/src/keys/site".into())),
            Want::Act(start("keys", "Fix the footer links")),
        ),
        (
            "fix the footer links",
            Terminal,
            None,
            Box::new(|q| q.folder = Some("/home/p/src/keys/../../etc".into())),
            Want::Asks(AskKind::Project),
        ),
        // Rule 6.
        (
            "add a status badge on the docs repo",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        // Rule 7, and what the assistant gets.
        (
            "thanks, that's all for today",
            Chat,
            None,
            Box::new(none),
            Want::Unplaced,
        ),
        (
            "what's on today?",
            Chat,
            Some(3),
            Box::new(|q| q.origin = tg(9)),
            Want::Unplaced,
        ),
        (
            "what's on today?",
            Mcp,
            None,
            Box::new(none),
            Want::Asks(AskKind::Project),
        ),
        (
            "what\u{2019}s on today?",
            Chat,
            None,
            Box::new(|q| q.origin = tg(9)),
            Want::Unplaced,
        ),
        (
            "how\u{2019}s it going?",
            Chat,
            Some(3),
            Box::new(|q| q.origin = tg(9)),
            Want::Unplaced,
        ),
        // A reply to stopped work, "tell it to …", another machine's.
        (
            "also rotate the signing key",
            Chat,
            Some(3),
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(8) })),
            Want::Asks(AskKind::Project),
        ),
        (
            "tell it to rebase",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "tell it to rebase",
            Terminal,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "also add a readiness probe",
            Terminal,
            Some(3),
            Box::new(|q| q.remote = true),
            Want::Asks(AskKind::Project),
        ),
        // "The one about …" reads on; a reply to stopped work reads rule 2.
        (
            "stop the one about the login test",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(1, Act::Stop)),
        ),
        (
            "stop the one that keeps failing",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "stop the checkout one",
            Chat,
            Some(3),
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(8) })),
            Want::Asks(AskKind::Session),
        ),
        (
            "thanks",
            Chat,
            Some(3),
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(8) })),
            Want::Unplaced,
        ),
        (
            "thanks, it's fine on shop now",
            Chat,
            None,
            Box::new(|q| q.origin = tg(9)),
            Want::Unplaced,
        ),
        // Any name ends at "to"; a stale reply naming its project starts there.
        (
            "tell the agent to add a health check",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell this one to rebase",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        (
            "fix the cart badge in shop",
            Chat,
            Some(3),
            Box::new(|q| q.reply_to = Some(ReplyTo::Session { session: id(8) })),
            Want::Act(start("shop", "Fix the cart badge")),
        ),
        // Round 4: "the agent" stops at about / that; `,` `:` end a name.
        (
            "ask the agent about the health check",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell the agent that the login test is flaky",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell the agent: add a health check",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell it, add a health check",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Act(cont(1, Act::Message)),
        ),
        // A stale reply: never the folder's project; a project given
        // with the request (rule 3) still starts there.
        (
            "rotate the signing key",
            Terminal,
            None,
            Box::new(|q| {
                q.reply_to = Some(ReplyTo::Session { session: id(8) });
                q.folder = Some("/home/p/src/keys".into());
            }),
            Want::Asks(AskKind::Project),
        ),
        (
            "fix the cart badge",
            Chat,
            None,
            Box::new(|q| {
                q.reply_to = Some(ReplyTo::Session { session: id(8) });
                q.project = Some("shop".into());
            }),
            Want::Act(start("shop", "Fix the cart badge")),
        ),
        // Round 5: a leading end or dash keeps the rest as evidence, and
        // where it and the focus disagree, asks.
        (
            "continue to fix the login test",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "ask about the health check",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "continue to fix the login test",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Act(cont(1, Act::Message)),
        ),
        (
            "continue to fix the login test",
            Terminal,
            None,
            Box::new(none),
            Want::Act(cont(1, Act::Message)),
        ),
        (
            "ask if the login test passes",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "continue - fix the login test",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "continue to add tests",
            Terminal,
            Some(3),
            Box::new(none),
            Want::Act(cont(3, Act::Message)),
        ),
        // A list asks; filler alone is the focus; an id before a comma.
        (
            "stop login, checkout and webhooks",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "tell pairing, login and checkout to rebase",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "stop login, checkout",
            Chat,
            None,
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        // A leading end with a named project: rule 3 beats the focus.
        (
            "continue to add a refund button in docs",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Asks(AskKind::NewOrReply),
        ),
        (
            "continue to add a refund button",
            Terminal,
            Some(1),
            Box::new(|q| q.project = Some("web".into())),
            Want::Act(start("web", "Continue to add a refund button")),
        ),
        (
            "continue to fix the login test in gruntas",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Act(cont(1, Act::Message)),
        ),
        // A whole tie with the focus: two matches, a pick-one.
        (
            "ask about checkout totals",
            Terminal,
            Some(4),
            Box::new(none),
            Want::Asks(AskKind::Session),
        ),
        (
            "continue now",
            Terminal,
            Some(1),
            Box::new(none),
            Want::Act(cont(1, Act::Message)),
        ),
        (
            "stop 0190f3c2-0000-7000-8000-000000000004, now",
            Terminal,
            None,
            Box::new(none),
            Want::Act(cont(4, Act::Stop)),
        ),
        // Commands and undo.
        (
            "",
            Terminal,
            None,
            Box::new(|q| q.intent = Some(Intent::StopAll)),
            Want::Act(Routed::Route(Route::StopAll)),
        ),
        (
            "tell the checkout one to use cents",
            Chat,
            None,
            Box::new(|q| {
                q.not = Some(Not {
                    session: id(4),
                    undo: Undo::Message {
                        message: fake::MESSAGE.into(),
                    },
                })
            }),
            Want::Asks(AskKind::Session),
        ),
        (
            "fix the cart badge in shop",
            Chat,
            None,
            Box::new(|q| {
                q.not = Some(Not {
                    session: id(4),
                    undo: Undo::Start,
                })
            }),
            Want::Asks(AskKind::Project),
        ),
    ];
    assert!(cases.len() >= 30, "{}", cases.len());
    let mut wrong = wrong_acts(board, &cases);
    wrong.extend(wrong_acts(chat_board, &chat_cases()));
    wrong.extend(wrong_acts(one_claude_board, &one_claude_cases()));
    assert!(wrong.is_empty(), "wrong acts:\n{}", wrong.join("\n"));
}

/// The `cases` that came to anything else, each on a fresh `board`.
fn wrong_acts(board: fn() -> Vec<HeldSession>, cases: &[Case]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (sentence, entrance, focused, setup, want) in cases {
        let (r, _) = router_over(board());
        let mut q = req(sentence, *entrance);
        setup(&mut q);
        if let Some(n) = focused {
            focus(
                &r,
                *n,
                *entrance,
                q.origin.clone().map(|o| match o {
                    Origin::Chat { chat, .. } => Origin::Chat { chat, message: 1 },
                    o => o,
                }),
            );
        }
        let got = match r.route(&q) {
            Routed::Ask(a) => Want::Asks(a.kind),
            Routed::Unplaced => Want::Unplaced,
            routed => Want::Act(routed),
        };
        println!(
            "{:<9} {:<48} {:?}",
            format!("{entrance:?}"),
            format!("{sentence:?}"),
            got
        );
        if got != *want {
            wrong.push(format!(
                "{entrance:?} {sentence:?}: want {want:?}, got {got:?}"
            ));
        }
    }
    wrong
}

// ---- The sweep: names route by D7, and instruction words pick a session
// only as D7 lets them ----

/// What a sweep name names, by D7.
#[derive(Clone, Copy)]
enum Names {
    /// A bare pronoun: the focus, or asks without one.
    Pronoun,
    /// Session or stop words alone: asks.
    Vague,
    /// "the one": vague, but it reads on past `about` / `with` / `that`
    /// to its own words ("the one about the login test").
    ReadsOn,
    /// Two sessions: a pick-one.
    Two,
    /// Exactly this session.
    One(u32),
}

/// The sweep's verbs.
const SWEEP_VERBS: [(&str, Act); 5] = [
    ("stop", Act::Stop),
    ("tell", Act::Message),
    ("ask", Act::Message),
    ("message", Act::Message),
    ("continue", Act::Message),
];

/// The sweep's names.
const SWEEP_NAMES: [(&str, Names); 9] = [
    ("it", Names::Pronoun),
    ("this one", Names::Pronoun),
    ("that one", Names::Pronoun),
    ("the agent", Names::Vague),
    ("the task", Names::Vague),
    ("the one", Names::ReadsOn),
    ("the checkout one", Names::Two),
    ("the one about the login test", Names::One(1)),
    ("the pairing task", Names::One(6)),
];

/// Each shares its words with one title: the login test's (1) or the
/// health check's (3).
const SWEEP_INSTRUCTIONS: [(&str, u32); 2] = [("fix the login test", 1), ("add a health check", 3)];

/// The sweep's endings, and whether "the one" reads on past them.
const SWEEP_ENDINGS: [(&str, bool); 10] = [
    (" to ", false),
    (" whether ", false),
    (" if ", false),
    (" about ", true),
    (" with ", true),
    (" that ", true),
    (": ", false),
    (", ", false),
    (" - ", false),
    ("", false),
];

/// The sweep's leading ends and dash.
const SWEEP_LEADS: [&str; 5] = [" to ", " about ", " if ", " whether ", " - "];

/// (suffix, the request's project, the project named)
const SWEEP_PROJECTS: [(&str, Option<&str>, Option<&str>); 4] = [
    ("", None, None),
    (" in docs", None, Some("docs")),
    (" in gruntas", None, Some("gruntas")),
    ("", Some("web"), Some("web")),
];

/// One sweep case's entrance, focus, verb and instruction.
#[derive(Clone, Copy)]
struct SweepAt {
    entrance: Entrance,
    focused: Option<u32>,
    verb: &'static str,
    act: Act,
    instruction: &'static str,
    instructed: u32,
}

/// Calls `f` for every entrance, focus, verb and instruction.
fn sweep_each(mut f: impl FnMut(SweepAt)) {
    for entrance in [Entrance::Terminal, Entrance::Chat] {
        for focused in [None, Some(1), Some(3)] {
            for (verb, act) in SWEEP_VERBS {
                for (instruction, instructed) in SWEEP_INSTRUCTIONS {
                    f(SweepAt {
                        entrance,
                        focused,
                        verb,
                        act,
                        instruction,
                        instructed,
                    });
                }
            }
        }
    }
}

/// A router focused as the case says.
fn sweep_router(at: SweepAt) -> Routing {
    let (r, _) = router();
    if let Some(n) = at.focused {
        focus(&r, n, at.entrance, None);
    }
    r
}

/// The sweep's tally: cases run, and the wrong ones.
#[derive(Default)]
struct Sweep {
    cases: usize,
    wrong: Vec<String>,
}

impl Sweep {
    fn check<T: PartialEq + std::fmt::Debug>(
        &mut self,
        want: T,
        got: T,
        what: impl FnOnce() -> String,
    ) {
        self.cases += 1;
        if got != want {
            self.wrong
                .push(format!("{}: want {want:?}, got {got:?}", what()));
        }
    }
}

/// Whether a chat's stop goes on past its name: it asks, and never stops.
fn stop_goes_on(at: SweepAt, ending: &str) -> bool {
    at.entrance == Entrance::Chat
        && at.act == Act::Stop
        && ending.contains(|c: char| c.is_alphabetic())
}

/// What a named sentence should route to, by D7.
fn names_want(at: SweepAt, names: Names, ending: &str, soft: bool) -> Want {
    let to = |n: u32| Want::Act(cont(n, at.act));
    let ask = Want::Asks(AskKind::Session);
    match names {
        Names::ReadsOn if soft && !ending.is_empty() => to(at.instructed),
        _ if stop_goes_on(at, ending) => Want::Asks(AskKind::NewOrReply),
        Names::Pronoun => at.focused.map(to).unwrap_or(ask),
        Names::Vague | Names::ReadsOn | Names::Two => ask,
        Names::One(n) => to(n),
    }
}

/// One `{verb} {name}{ending}{instruction}` case.
fn sweep_name(
    sweep: &mut Sweep,
    at: SweepAt,
    (name, names): (&str, Names),
    (ending, soft): (&str, bool),
) {
    let SweepAt {
        entrance,
        focused,
        verb,
        instruction,
        ..
    } = at;
    let sentence = if ending.is_empty() {
        format!("{verb} {name}")
    } else {
        format!("{verb} {name}{ending}{instruction}")
    };
    let want = names_want(at, names, ending, soft);
    let got = match sweep_router(at).route(&req(&sentence, entrance)) {
        Routed::Ask(a) => Want::Asks(a.kind),
        Routed::Unplaced => Want::Unplaced,
        routed => Want::Act(routed),
    };
    sweep.check(want, got, || {
        format!("{entrance:?} focus {focused:?} {sentence:?}")
    });
}

/// Where a leading-end sentence routes, in the sweep's terms.
#[derive(Debug, PartialEq)]
enum Lead {
    Cont(u32),
    Asks(AskKind),
    Start(String),
    Other(String),
}

/// The project a sweep session lives in.
fn sweep_project_of(n: u32) -> &'static str {
    match n {
        1 => "gruntas",
        3 => "cloud",
        _ => unreachable!(),
    }
}

/// What a leading-end sentence should route to.
fn lead_want(at: SweepAt, suffix: &str, named: Option<&str>) -> Lead {
    let instructed = at.instructed;
    // The session the words fit wholly: the project's word is a word of
    // its sessions.
    let fits = match named {
        Some(p) if !suffix.is_empty() => Some(instructed).filter(|&n| sweep_project_of(n) == p),
        _ => Some(instructed),
    };
    let focus_counts = at
        .focused
        .filter(|&f| named.is_none_or(|p| p == sweep_project_of(f)));
    match (focus_counts, fits) {
        (Some(f), _) if f != instructed => Lead::Asks(AskKind::Session),
        (Some(f), _) => Lead::Cont(f),
        (None, Some(n)) => Lead::Cont(n),
        (None, None) if at.act == Act::Stop => Lead::Asks(AskKind::Session),
        // From a chat, a focus in another project asks before new work.
        (None, None) if at.entrance == Entrance::Chat && at.focused.is_some() => {
            Lead::Asks(AskKind::NewOrReply)
        }
        (None, None) => match named {
            Some("docs") => Lead::Asks(AskKind::NewOrReply),
            Some(p) => Lead::Start(p.into()),
            None => unreachable!(),
        },
    }
}

/// Where a leading-end sentence did route.
fn lead_got(routed: Routed, act: Act) -> Lead {
    match routed {
        Routed::Ask(a) => Lead::Asks(a.kind),
        Routed::Route(Route::Continue { session, act: a })
            if a == act && session.len() == id(0).len() =>
        {
            match (1..=15).find(|&n| id(n) == session) {
                Some(n) => Lead::Cont(n),
                None => Lead::Other(session),
            }
        }
        Routed::Route(Route::Start { project, .. }) => Lead::Start(project),
        routed => Lead::Other(format!("{routed:?}")),
    }
}

/// One `{verb}{lead}{instruction}{suffix}` case.
fn sweep_lead(
    sweep: &mut Sweep,
    at: SweepAt,
    lead: &str,
    (suffix, given, named): (&str, Option<&str>, Option<&str>),
) {
    let SweepAt {
        entrance,
        focused,
        verb,
        act,
        instruction,
        ..
    } = at;
    let sentence = format!("{verb}{lead}{instruction}{suffix}");
    let want = if stop_goes_on(at, lead) {
        Lead::Asks(AskKind::NewOrReply)
    } else {
        lead_want(at, suffix, named)
    };
    let q = with(&sentence, entrance, |q| {
        q.project = given.map(str::to_string)
    });
    let got = lead_got(sweep_router(at).route(&q), act);
    sweep.check(want, got, || {
        format!("{entrance:?} focus {focused:?} project {given:?} {sentence:?}")
    });
}

/// Every verb, name and ending, with and without a focus. Instruction words
/// pick a session in two ways only, both D7's: "the one" reads on past
/// ` about ` / ` with ` / ` that ` to its own words (the module docs), so
/// "tell the one that fix the login test" names the login test's session;
/// and a leading end or dash (`{verb} to {instruction}`) leaves no name,
/// so the instruction's words are the evidence, weighed against the focus.
/// A chat's stop that goes on past its name asks (`stop_goes_on`).
#[test]
fn the_sweep_names_route_by_d7() {
    let mut sweep = Sweep::default();
    sweep_each(|at| {
        for name in SWEEP_NAMES {
            for ending in SWEEP_ENDINGS {
                sweep_name(&mut sweep, at, name, ending);
            }
        }
    });
    // A leading end or dash: no name, the instruction is the evidence.
    // Without a focus, or with the focus it fits, it acts there; with
    // another focus, rule 2 and the focus disagree, and it asks. A project
    // named (` in <project>` or the request's) other than the focus's
    // beats the focus (rule 3): the words name a session only if they fit
    // one wholly, else rule 3 places it (docs: id 7 waits, New or Reply;
    // web, gruntas: nothing waits, new work), and a stop asks.
    sweep_each(|at| {
        for lead in SWEEP_LEADS {
            for project in SWEEP_PROJECTS {
                sweep_lead(&mut sweep, at, lead, project);
            }
        }
    });
    let Sweep { cases, wrong } = sweep;
    println!("{cases} cases, {} wrong", wrong.len());
    assert!(
        wrong.is_empty(),
        "{} of {cases} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

// ---- Requests at once (OC03) ----

fn telegram() -> Option<Origin> {
    Some(Origin::Chat {
        chat: "telegram".into(),
        message: 1,
    })
}

/// `sentence` from the chat, come in now: its place given.
fn comes_in(r: &Routing, sentence: &str) -> Request {
    let mut q = with(sentence, Entrance::Chat, |q| q.origin = telegram());
    q.turn = r.arrived(&q);
    q
}

/// The focus is the latest request's, not the last to end: a start is it
/// from when it is held, keeps it as its harness names it, and takes it back
/// from nothing said since.
#[test]
fn oc03_the_focus_is_the_latest_requests_whichever_ends_first() {
    let held = Arc::new(FakeHeld::with(board()));
    let r = Routing::new(held.clone(), projects).with_clock(|| NOW);
    let hero = comes_in(&r, "make the hero calmer in shop");
    assert_eq!(r.route(&hero), start("shop", "Make the hero calmer"));
    let as_held = |n: u32| {
        let mut h = board()[0].clone();
        (h.session, h.title) = (id(n), "Make the hero calmer".into());
        h
    };
    held.put(as_held(90));
    r.accepted(&hero, &id(90));
    let stop = comes_in(&r, "stop it");
    assert_eq!(r.route(&stop), cont(90, Act::Stop), "before it began");
    r.began(&id(90), &id(91));
    let mut reply = comes_in(&r, "use blue");
    reply.reply_to = Some(ReplyTo::Session { session: id(90) });
    assert_eq!(r.route(&reply), cont(90, Act::Message), "not renamed yet");
    assert_eq!(r.route(&comes_in(&r, "stop it")), cont(90, Act::Stop));
    held.put(as_held(91));
    assert_eq!(
        r.route(&comes_in(&r, "stop it")),
        cont(91, Act::Stop),
        "being renamed: one session, not two"
    );
    held.remove(&id(90));
    assert_eq!(r.route(&comes_in(&r, "stop it")), cont(91, Act::Stop));
    // What was offered or replied to under its first id is still it.
    let mut reply = comes_in(&r, "use blue");
    reply.reply_to = Some(ReplyTo::Session { session: id(90) });
    assert_eq!(r.route(&reply), cont(91, Act::Message));
    // Another is named, then the start ends: the focus stays the other's.
    assert_eq!(
        r.route(&comes_in(&r, "tell the pairing task to rebase")),
        cont(6, Act::Message)
    );
    let mut started = fake::started();
    if let gruntas_core::direction::Decision::Started(s) = &mut started {
        s.session = id(91);
    }
    r.acted(&hero, &started);
    assert_eq!(r.route(&comes_in(&r, "stop it")), cont(6, Act::Stop));
}

/// A start with no record yet: what relies on it waits, and past the wait
/// asks, never acting on the focus before it. What does not rely on it
/// waits for nothing.
#[test]
fn oc03_what_means_a_start_with_no_record_yet_waits_then_asks() {
    let hold = std::time::Duration::from_millis(300);
    let (r, _) = router();
    let r = r.with_hold(hold);
    focus(&r, 3, Entrance::Chat, telegram());
    let at_once = |q: &Request, want: Routed| {
        let at = std::time::Instant::now();
        assert_eq!(r.route(q), want, "{}", q.sentence);
        assert!(at.elapsed() < hold, "{} waited", q.sentence);
    };
    let waits = |q: &Request, want: AskKind| {
        let at = std::time::Instant::now();
        assert_eq!(asks(&r.route(q)), Some(want), "{}", q.sentence);
        assert!(at.elapsed() >= hold, "{} did not wait", q.sentence);
        r.acted(q, &fake::asked());
    };
    // Not routed yet, and then with nothing to name it by but its words.
    // Plainly new work, which a chat starts beside the session it is on.
    let hero = comes_in(&r, "new work: make the hero calmer in shop");
    waits(&comes_in(&r, "stop it"), AskKind::Session);
    let begins = start("shop", "New work: make the hero calmer");
    assert_eq!(r.route(&hero), begins);
    waits(&comes_in(&r, "stop it"), AskKind::Session);
    waits(&comes_in(&r, "stop the hero one"), AskKind::Session);
    waits(&comes_in(&r, "also add a footer"), AskKind::Project);
    let named = comes_in(&r, "stop the onboarding one");
    let work = comes_in(&r, "new work: bump serde in cloud");
    at_once(&named, cont(7, Act::Stop));
    at_once(&work, start("cloud", "New work: bump serde"));
}

/// New work that ends with no session, whatever it says, is no reason for
/// "stop it" to fall back to the session before it: it asks, typed before
/// that is known or after. What names a session is the focus again.
#[test]
fn oc03_a_start_that_ends_with_no_session_leaves_stop_it_asking() {
    let refused = fake::refused(gruntas_core::direction::failure::Failure::NoClone);
    for ended in [refused, fake::confirm()] {
        let (r, _) = router();
        focus(&r, 3, Entrance::Chat, telegram());
        let hero = comes_in(&r, "new work: make the hero calmer in shop");
        let begins = start("shop", "New work: make the hero calmer");
        assert_eq!(r.route(&hero), begins);
        let stop = comes_in(&r, "stop it");
        std::thread::scope(|s| {
            let routed = s.spawn(|| r.route(&stop));
            std::thread::sleep(std::time::Duration::from_millis(50));
            r.acted(&hero, &ended);
            let routed = routed.join().unwrap();
            assert_eq!(asks(&routed), Some(AskKind::Session), "before: {ended:?}");
        });
        let after = r.route(&comes_in(&r, "stop it"));
        assert_eq!(asks(&after), Some(AskKind::Session), "after: {ended:?}");
        let named = comes_in(&r, "tell the pairing task to rebase");
        assert_eq!(r.route(&named), cont(6, Act::Message));
        assert_eq!(r.route(&comes_in(&r, "stop it")), cont(6, Act::Stop));
    }
}

/// New work the rules themselves ask about (`Where?`) is no start yet, and
/// "stop it" after it is not about the session before it.
#[test]
fn oc03_new_work_asked_about_leaves_stop_it_asking() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, telegram());
    let hero = comes_in(&r, "make the hero calmer in shop and in web");
    assert_eq!(asks(&r.route(&hero)), Some(AskKind::Project));
    let stop = r.route(&comes_in(&r, "stop it"));
    assert_eq!(asks(&stop), Some(AskKind::Session));
}

/// After [Not that one], "stop it" is not about the session ruled out: it
/// asks, as the undone message did.
#[test]
fn oc03_a_session_ruled_out_is_not_what_stop_it_means() {
    let (r, _) = router();
    focus(&r, 4, Entrance::Chat, telegram());
    let mut undo = req("tell the checkout one to use cents", Entrance::Chat);
    undo.origin = telegram();
    undo.not = Some(Not {
        session: id(4),
        undo: Undo::Message {
            message: fake::MESSAGE.into(),
        },
    });
    undo.turn = r.arrived(&undo);
    assert_eq!(asks(&r.route(&undo)), Some(AskKind::Session));
    let stop = r.route(&comes_in(&r, "stop it"));
    assert_eq!(asks(&stop), Some(AskKind::Session), "{stop:?}");
}

/// "stop it" is about what came in before it: never the session before a
/// start that was refused, though another was refused since; and never work
/// typed after it.
#[test]
fn oc03_stop_it_is_about_what_came_in_before_it() {
    let refused = fake::refused(gruntas_core::direction::failure::Failure::NoClone);
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, telegram());
    let first = comes_in(&r, "new work: make the hero calmer in shop");
    let begins = start("shop", "New work: make the hero calmer");
    assert_eq!(r.route(&first), begins);
    let stop = comes_in(&r, "stop it");
    let second = comes_in(&r, "new work: make the footer calmer in web");
    let begins = start("web", "New work: make the footer calmer");
    assert_eq!(r.route(&second), begins);
    r.acted(&first, &refused);
    r.acted(&second, &refused);
    assert_eq!(asks(&r.route(&stop)), Some(AskKind::Session));

    let (r, _) = router();
    let hero = comes_in(&r, "make the hero calmer in shop");
    r.route(&hero);
    let stop = comes_in(&r, "stop it");
    let later = comes_in(&r, "tell the pairing task to rebase");
    std::thread::scope(|s| {
        let routed = s.spawn(|| r.route(&stop));
        assert_eq!(r.route(&later), cont(6, Act::Message));
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut started = fake::started();
        if let gruntas_core::direction::Decision::Started(s) = &mut started {
            s.session = id(90);
        }
        r.acted(&hero, &started);
        assert_eq!(routed.join().unwrap(), cont(90, Act::Stop));
    });
}

/// [Stop] on a session's own line stops that session, whatever the focus.
#[test]
fn oc03_a_stop_that_replies_to_a_session_stops_it_not_the_focus() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Chat, None);
    let stop = with("", Entrance::Chat, |q| {
        q.intent = Some(Intent::Stop);
        q.reply_to = Some(ReplyTo::Session { session: id(6) });
    });
    assert_eq!(r.route(&stop), cont(6, Act::Stop));
}

// ---- A chat's running work, with requests at once (OC03 and OC05) ----

/// A session a chat started in shop, as the start path holds it.
fn hero_held(n: u32, state: SessionState) -> HeldSession {
    HeldSession {
        session: id(n),
        title: "Make the hero calmer".into(),
        project: "shop".into(),
        entrance: Entrance::Chat,
        state,
        started_ms: NOW,
        ..fake::held_session()
    }
}

/// A chat's start, held and then begun under its harness's id, is what a
/// follow-up hours later is about, by the focus and by its project; and for
/// 15 minutes past its turn, whatever other entrances did meanwhile.
#[test]
fn a_chats_start_begun_under_a_new_id_is_followed_up_hours_later() {
    use SessionState::*;
    let (r, held, clock) = router_and_held(board());
    let hero = comes_in(&r, "make the hero calmer in shop");
    assert_eq!(r.route(&hero), start("shop", "Make the hero calmer"));
    held.put(hero_held(90, Queued));
    r.accepted(&hero, &id(90));
    r.began(&id(90), &id(91));
    held.put(HeldSession {
        accepted_as: Some(id(90)),
        ..hero_held(91, Running)
    });
    held.remove(&id(90));
    let mut started = fake::started();
    if let gruntas_core::direction::Decision::Started(s) = &mut started {
        s.session = id(91);
    }
    r.acted(&hero, &started);
    let later = NOW + 5 * 60 * MIN;
    clock.store(later, Ordering::SeqCst);
    // Another entrance's request drops what is past its time, never this.
    let mut other = req("tell the pairing task to rebase", Entrance::Terminal);
    other.turn = r.arrived(&other);
    assert_eq!(r.route(&other), cont(6, Act::Message));
    for s in ["make it darker", "make the hero darker in shop"] {
        let q = comes_in(&r, s);
        clock.fetch_add(60 * MIN, Ordering::SeqCst);
        assert_eq!(r.route(&q), cont(91, Act::Message), "{s}");
    }
    let ended = later + 5 * 60 * MIN;
    moved(&held, 91, |h| (h.state, h.ended_ms) = (Idle, Some(ended)));
    clock.store(ended + FOCUS_MS, Ordering::SeqCst);
    // Not from a message just sent: from its end.
    let fresh = |at: i64| {
        let (r, held, clock) = router_and_held(board());
        held.put(hero_held(90, Running));
        r.accepted(&comes_in(&r, "make the hero calmer in shop"), &id(90));
        moved(&held, 90, |h| (h.state, h.ended_ms) = (Idle, Some(ended)));
        clock.store(at, Ordering::SeqCst);
        r.route(&comes_in(&r, "make it darker"))
    };
    assert_eq!(r.route(&comes_in(&r, "stop it")), cont(91, Act::Stop));
    assert_eq!(fresh(ended + FOCUS_MS), cont(90, Act::Message));
    assert_eq!(asks(&fresh(ended + FOCUS_MS + 1)), Some(AskKind::Project));
}

/// `New work, or a reply to …?` left unanswered is not the end of a chat's
/// focus: the next message is still about the session going, hours on. "Stop
/// it" asks, and so does everything after an undo.
#[test]
fn a_question_whether_it_is_new_leaves_a_chats_focus_to_messages() {
    let (r, _, clock) = router_and_held(chat_board());
    tg_focus(&r, 3);
    let hour = |n: i64| clock.store(NOW + n * 60 * MIN, Ordering::SeqCst);
    for n in 1..4 {
        hour(n);
        let q = comes_in(&r, "add a new task list");
        let asked = r.route(&q);
        assert_eq!(asks(&asked), Some(AskKind::NewOrReply));
        r.acted(&q, &fake::asked());
    }
    hour(5);
    let stop = r.route(&comes_in(&r, "stop it"));
    assert_eq!(asks(&stop), Some(AskKind::Session), "{stop:?}");
    let next = comes_in(&r, "make the hero darker");
    assert_eq!(r.route(&next), cont(3, Act::Message));
    assert_eq!(r.route(&comes_in(&r, "stop it")), cont(3, Act::Stop));
    // [Not that one] rules the session out: no message goes back to it.
    let mut undone = tg("make the hero darker in cloud");
    undone.not = Some(Not {
        session: id(3),
        undo: Undo::Message {
            message: fake::MESSAGE.into(),
        },
    });
    undone.turn = r.arrived(&undone);
    assert_eq!(asks(&r.route(&undone)), Some(AskKind::NewOrReply));
    let next = r.route(&comes_in(&r, "make the hero darker"));
    assert_eq!(asks(&next), Some(AskKind::Project));
}

/// The terminal's own `New work, or a reply to …?` still leaves no focus.
#[test]
fn a_question_whether_it_is_new_ends_the_terminals_focus() {
    let (r, _) = router();
    focus(&r, 3, Entrance::Terminal, None);
    let waiting = r.route(&req("add a status badge in docs", Entrance::Terminal));
    assert_eq!(asks(&waiting), Some(AskKind::NewOrReply));
    let next = r.route(&req("make the hero darker", Entrance::Terminal));
    assert_eq!(asks(&next), Some(AskKind::Project));
}

/// A project named beside a start with no record yet: waited for only where
/// it may be what the sentence is about, or work elsewhere; never where the
/// answer is a question whichever it is.
#[test]
fn a_named_project_waits_for_a_start_only_where_that_can_change_the_answer() {
    let hold = std::time::Duration::from_millis(300);
    let timed = |r: &Routing, s: &str| {
        let q = comes_in(r, s);
        let at = std::time::Instant::now();
        let routed = r.route(&q);
        r.acted(&q, &fake::asked());
        (routed, at.elapsed() >= hold)
    };
    let (r, _) = router_over(chat_board());
    let r = r.with_hold(hold);
    let hero = comes_in(&r, "new work: make the hero calmer in gruntas");
    let begins = start("gruntas", "New work: make the hero calmer");
    assert_eq!(r.route(&hero), begins);
    // Two run in web, and one that may be new work in cloud: asks at once.
    for (s, offers) in [
        ("make the hero darker in web", vec![id(17), id(18)]),
        ("add a new task list in cloud", vec![id(3)]),
        ("use claude to bump tokio in cloud", vec![id(3)]),
    ] {
        let (routed, waited) = timed(&r, s);
        assert_eq!(offered(&routed)[1..], offers, "{s}");
        assert!(!waited, "{s}");
    }
    // One runs in cloud, none a chat's in gruntas: that start may be the
    // focus elsewhere, or there. Past the wait it asks, and guesses nothing.
    for s in ["make it darker in cloud", "make it darker in gruntas"] {
        let (routed, waited) = timed(&r, s);
        assert_eq!(asks(&routed), Some(AskKind::NewOrReply), "{s}");
        assert!(waited, "{s}");
    }
    // Held in time, it is what the sentence is about.
    let (r, held, _) = router_and_held(board());
    let hero = comes_in(&r, "make the hero calmer in shop");
    r.route(&hero);
    let follow = comes_in(&r, "make it darker in shop");
    std::thread::scope(|s| {
        let routed = s.spawn(|| r.route(&follow));
        std::thread::sleep(std::time::Duration::from_millis(50));
        held.put(hero_held(90, SessionState::Queued));
        r.accepted(&hero, &id(90));
        assert_eq!(routed.join().unwrap(), cont(90, Act::Message));
    });
}

/// A chat's start another machine took is a chat's before that machine
/// announces it, and one session once it does, under a new id too.
#[test]
fn a_chats_start_on_another_machine_takes_its_follow_up_before_it_is_announced() {
    let sent = || {
        let (r, held, _) = router_and_held(board());
        let hero = comes_in(&r, "make the hero calmer in shop");
        assert_eq!(r.route(&hero), start("shop", "Make the hero calmer"));
        let mut started = fake::started();
        if let gruntas_core::direction::Decision::Started(s) = &mut started {
            (s.session, s.project) = (id(90), "shop".into());
            s.state = SessionState::Running;
        }
        r.acted(&hero, &started);
        (r, held)
    };
    // Not the focus of the chat asking: known by what started it alone.
    let elsewhere = |s: &str| {
        with(s, Entrance::Chat, |q| {
            q.origin = Some(Origin::Chat {
                chat: "slack".into(),
                message: 1,
            })
        })
    };
    let (r, held) = sent();
    let s = "make the hero darker in shop";
    assert_eq!(r.route(&elsewhere(s)), cont(90, Act::Message));
    held.put(HeldSession {
        accepted_as: Some(id(90)),
        ..hero_held(91, SessionState::Running)
    });
    assert_eq!(r.route(&elsewhere(s)), cont(91, Act::Message));
    assert_eq!(
        r.route(&comes_in(&r, "make it darker")),
        cont(91, Act::Message)
    );
}
