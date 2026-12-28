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
    let clock = Arc::new(AtomicI64::new(NOW));
    let c = clock.clone();
    let r = Routing::new(Arc::new(FakeHeld::with(board())), projects)
        .with_clock(move || c.load(Ordering::SeqCst));
    (r, clock)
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
    type Setup = Box<dyn Fn(&mut Request)>;
    let cases: Vec<(&str, Entrance, Option<u32>, Setup, Want)> = vec![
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
    let mut wrong = Vec::new();
    for (sentence, entrance, focused, setup, want) in &cases {
        let (r, _) = router();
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
    assert!(wrong.is_empty(), "wrong acts:\n{}", wrong.join("\n"));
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

/// What a named sentence should route to, by D7.
fn names_want(at: SweepAt, names: Names, ending: &str, soft: bool) -> Want {
    let to = |n: u32| Want::Act(cont(n, at.act));
    let ask = Want::Asks(AskKind::Session);
    match names {
        Names::Pronoun => at.focused.map(to).unwrap_or(ask),
        Names::ReadsOn if soft && !ending.is_empty() => to(at.instructed),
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
    let want = lead_want(at, suffix, named);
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
    let hero = comes_in(&r, "make the hero calmer in shop");
    waits(&comes_in(&r, "stop it"), AskKind::Session);
    assert_eq!(r.route(&hero), start("shop", "Make the hero calmer"));
    waits(&comes_in(&r, "stop it"), AskKind::Session);
    waits(&comes_in(&r, "stop the hero one"), AskKind::Session);
    waits(&comes_in(&r, "also add a footer"), AskKind::Project);
    let named = comes_in(&r, "stop the onboarding one");
    let work = comes_in(&r, "bump serde in cloud");
    at_once(&named, cont(7, Act::Stop));
    at_once(&work, start("cloud", "Bump serde"));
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
        let hero = comes_in(&r, "make the hero calmer in shop");
        r.route(&hero);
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
    let first = comes_in(&r, "make the hero calmer in shop");
    r.route(&first);
    let stop = comes_in(&r, "stop it");
    let second = comes_in(&r, "make the footer calmer in web");
    r.route(&second);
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
