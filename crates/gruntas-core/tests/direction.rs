//! Direction's wire (D1): the request and decision as checked in
//! (fixtures/direction_wire.json), round-tripped through the
//! machine-to-machine command, and read by a side older or newer than
//! the other. `GRUNTAS_BLESS=1` rewrites the fixture.

use gruntas_core::device_chain::{Action as ChainAction, Chain, Entry, Kind, SignedEntry, Subject};
use gruntas_core::direction::failure::{self, Failure};
use gruntas_core::direction::hooks::{End, Outcome, Pr, Route, SessionEnded};
use gruntas_core::direction::{
    Act, Answer, AskKind, Decision, Entrance, Harness, Intent, Not, Origin, ReplyTo, Request,
    RoutesChatsFlag, StartedBy, Undo, fake,
};
use gruntas_core::e2e::{DeviceId, DeviceKey, SigningKey};
use gruntas_core::host_command::{self, HostAnswer, HostCommand};
use gruntas_core::remote::Remote;
use gruntas_core::user_key::{UserKey, UserKeys};

const ID: &str = "0190f3c1-8a2b-7c4d-9e5f-0a1b2c3d4e5f";
const SESSION: &str = fake::SESSION;

struct K {
    key: DeviceKey,
    signing: SigningKey,
    name: &'static str,
}

impl K {
    fn new(n: u8, name: &'static str) -> K {
        K {
            key: DeviceKey::from_secret(&[n; 32]).unwrap(),
            signing: SigningKey::from_secret(&[n + 100; 32]).unwrap(),
            name,
        }
    }

    fn id(&self) -> DeviceId {
        self.key.id()
    }

    fn subject(&self) -> Subject {
        Subject {
            kind: Kind::Device,
            name: self.name.into(),
            os: "linux".into(),
            device: self.key.public(),
            signing: self.signing.public(),
        }
    }
}

fn keys() -> UserKeys {
    UserKeys::new(UserKey::from_bytes(1, [1; 32]).unwrap(), []).unwrap()
}

/// The machine that routes chats, and the machine that sends it a chat's
/// sentence, on a list started with the recovery kit.
fn two() -> (K, K, Chain) {
    let (host, sender) = (K::new(1, "studio"), K::new(2, "laptop"));
    let kit = gruntas_core::recovery::RecoveryKit::from_bytes([1; 16]).device();
    let kit_subject = Subject {
        kind: Kind::Recovery,
        name: "recovery kit".into(),
        os: String::new(),
        device: kit.key.public(),
        signing: kit.signing.public(),
    };
    let key_id = UserKey::from_bytes(1, [1; 32]).unwrap().id();
    let g = Entry {
        seq: 0,
        prev: [0; 32],
        action: ChainAction::Add,
        subjects: vec![host.subject(), kit_subject],
        generation: 1,
        key_id,
        time: 1_790_000_000,
        signers: Vec::new(),
    };
    let g: SignedEntry = g
        .sign(&[(host.id(), &host.signing), (kit.key.id(), &kit.signing)])
        .unwrap();
    let add = Entry {
        seq: 1,
        prev: g.hash(),
        action: ChainAction::Add,
        subjects: vec![sender.subject()],
        generation: 1,
        key_id,
        time: 1_790_000_001,
        signers: Vec::new(),
    };
    let add = add.sign(&[(host.id(), &host.signing)]).unwrap();
    let chain = Chain::verify(&[g, add], None).unwrap();
    (host, sender, chain)
}

fn full_request() -> Request {
    Request {
        sentence: "fix the flaky login test in gruntas".into(),
        entrance: Entrance::Chat,
        reply_to: Some(ReplyTo::Session {
            session: SESSION.into(),
        }),
        project: Some("gruntas".into()),
        harness: Some(Harness::Codex),
        folder: Some("/home/someone/gruntas".into()),
        wait: true,
        answers: vec![
            Answer {
                kind: AskKind::Project,
                choice: "gruntas".into(),
            },
            Answer {
                kind: AskKind::ConfirmStart,
                choice: "yes".into(),
            },
        ],
        not: Some(Not {
            session: fake::OTHER.into(),
            undo: Undo::Message {
                message: fake::MESSAGE.into(),
            },
        }),
        origin: Some(Origin::Chat {
            chat: "telegram".into(),
            message: 4242,
        }),
        intent: Some(Intent::Message {
            to: "the login one".into(),
        }),
        needs: vec!["not".into(), "intent".into()],
        sent_at_ms: Some(1_790_000_000_000),
        attendance: Some(gruntas_core::protocol::Attendance::Unattended),
        remote: false,
        sent_from: None,
    }
}

/// The other requests the entrances send: each intent, an undo of a
/// start, an agent's call from inside its session.
fn more_requests() -> Vec<Request> {
    let with = |sentence: &str, entrance, f: &dyn Fn(&mut Request)| {
        let mut r = Request::new(sentence, entrance);
        f(&mut r);
        r
    };
    vec![
        with("stop the login flicker", Entrance::Terminal, &|r| {
            r.intent = Some(Intent::New)
        }),
        with("", Entrance::Terminal, &|r| r.intent = Some(Intent::Stop)),
        with("", Entrance::Chat, &|r| r.intent = Some(Intent::StopAll)),
        with("fix the cart badge", Entrance::Chat, &|r| {
            r.not = Some(Not {
                session: SESSION.into(),
                undo: Undo::Start,
            })
        }),
        with("fix the cart badge", Entrance::Mcp, &|r| {
            r.origin = Some(Origin::Session {
                session: fake::OTHER.into(),
            })
        }),
        with("go", Entrance::Terminal, &|r| {
            r.answers = vec![
                Answer {
                    kind: AskKind::ConfirmStart,
                    choice: "always".into(),
                },
                Answer {
                    kind: AskKind::ConfirmStopAll,
                    choice: "yes".into(),
                },
            ]
        }),
    ]
}

fn all_requests() -> Vec<Request> {
    [
        Request::new("fix the flaky login test", Entrance::Terminal),
        full_request(),
    ]
    .into_iter()
    .chain(more_requests())
    .collect()
}

fn decisions() -> Vec<Decision> {
    vec![
        fake::started(),
        fake::queued(),
        fake::sent(),
        fake::stopped(),
        fake::stopped_all(),
        fake::asked(),
        fake::confirm(),
        fake::pick_session(),
        fake::refused(Failure::NoClone),
        fake::unplaced(),
        fake::withdrawn(),
        Decision::Unknown,
    ]
}

/// The hook shapes that cross a process or a machine: routes, an outcome
/// with each PR result, a held session, and the registry's flag.
fn hooks() -> serde_json::Value {
    let ended = SessionEnded {
        session: SESSION.into(),
        branch: "gruntas/fix-the-login-test".into(),
        changed: true,
        end: End::Done,
        reason: None,
    };
    serde_json::json!({
        "routes": [
            Route::Start { project: "gruntas".into(), title: "Fix the login test".into(), harness: Some(Harness::Pi) },
            Route::Continue { session: SESSION.into(), act: Act::Message },
            Route::Continue { session: SESSION.into(), act: Act::Stop },
            Route::StopAll,
            Route::Withdraw { session: SESSION.into(), message: fake::MESSAGE.into() },
        ],
        "outcomes": [
            Outcome { ended: ended.clone(), pr: Pr::Opened { url: "https://github.com/gruntas/gruntas/pull/1".into() } },
            Outcome { ended: ended.clone(), pr: Pr::NoSignIn { branch: ended.branch.clone(), command: "gh pr create --head 'gruntas/fix-the-login-test' --title 'Fix the login test'".into() } },
            Outcome { ended: SessionEnded { end: End::Stopped, ..ended.clone() }, pr: Pr::NotDone },
            Outcome { ended: SessionEnded { changed: false, ..ended.clone() }, pr: Pr::NoChanges },
            Outcome { ended: ended.clone(), pr: Pr::Failed(gruntas_core::direction::Refusal { code: "push_refused".into(), line: "origin refused the push".into(), fix: gruntas_core::direction::Fix { label: "In its worktree, run".into(), command: "git push origin 'gruntas/fix-the-login-test'".into() } }) },
        ],
        "heldSession": fake::held_session(),
        "routesChatsFlag": RoutesChatsFlag { account: "usr_1".into(), routes: true },
    })
}

/// The wire shape, checked in: a bare request, a full one, and a decision
/// of every kind.
#[test]
fn d1_the_request_and_decision_wire_shape_is_checked_in() {
    let shape = serde_json::json!({
        "requests": all_requests(),
        "decisions": decisions(),
        "refusals": Failure::ALL.map(failure::example),
        "hooks": hooks(),
    });
    let text = format!("{}\n", serde_json::to_string_pretty(&shape).unwrap());
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/direction_wire.json"
    );
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(file, &text).unwrap();
    }
    assert_eq!(
        text,
        std::fs::read_to_string(file).unwrap_or_default(),
        "the direction wire changed: a shape an older side reads (GRUNTAS_BLESS=1 rewrites it)"
    );
    // And it reads back as it was.
    let back: serde_json::Value = serde_json::from_str(&text).unwrap();
    let requests: Vec<Request> = serde_json::from_value(back["requests"].clone()).unwrap();
    assert_eq!(
        requests,
        [
            Request::new("fix the flaky login test", Entrance::Terminal),
            full_request()
        ]
        .into_iter()
        .chain(more_requests())
        .collect::<Vec<_>>()
    );
    let ds: Vec<Decision> = serde_json::from_value(back["decisions"].clone()).unwrap();
    assert_eq!(ds, decisions());
    let outcomes: Vec<Outcome> = serde_json::from_value(back["hooks"]["outcomes"].clone()).unwrap();
    assert_eq!(serde_json::to_value(outcomes).unwrap(), hooks()["outcomes"]);
    let routes: Vec<Route> = serde_json::from_value(back["hooks"]["routes"].clone()).unwrap();
    assert_eq!(serde_json::to_value(routes).unwrap(), hooks()["routes"]);
}

/// D1: a request and each decision go through the machine-to-machine
/// command and its answer, sealed and opened, as they were sent.
#[test]
fn d1_a_request_and_its_decision_round_trip_through_the_host_command() {
    let (host, sender, chain) = two();
    for request in [
        Request::new("fix the flaky login test", Entrance::Terminal),
        full_request(),
    ]
    .into_iter()
    .chain(more_requests())
    {
        let c = HostCommand::Direct(request.clone());
        let sealed =
            host_command::seal_command(&c, ID, &sender.id(), &host.id(), &keys(), 1).unwrap();
        assert_eq!(
            host_command::open_command(
                &sealed,
                ID,
                &sender.id(),
                &host.id(),
                &keys(),
                &chain,
                Remote::Steer
            )
            .unwrap(),
            Ok(HostCommand::Direct(request))
        );
    }
    for d in decisions() {
        let answer = HostAnswer::Directed(Box::new(d));
        let (sealed, record) =
            host_command::seal_answer_or_record(&answer, ID, &host.id(), &sender.id(), &keys(), 1)
                .unwrap();
        assert!(record.is_none(), "a decision fits an answer");
        assert_eq!(
            host_command::open_answer(&sealed, ID, &host.id(), &sender.id(), &keys(), &chain)
                .unwrap(),
            answer
        );
    }
}

/// A newer sender's fields are dropped unread; a newer host's decision or
/// enum value reads as unknown, never as a refusal of the whole answer.
#[test]
fn d1_a_newer_sides_shapes_read_on_an_older_one() {
    let r: Request = serde_json::from_str(r#"{"sentence":"go","entrance":"watch","harness":"gemini","replyTo":{"kind":"thread","id":7},"tone":"brief"}"#).unwrap();
    assert_eq!(
        (r.entrance, r.harness, r.reply_to.clone()),
        (
            Entrance::Unknown,
            Some(Harness::Unknown),
            Some(ReplyTo::Unknown)
        )
    );
    assert!(
        r.newer().is_some(),
        "read, but not acted on: refused as needing an update"
    );
    let d: Decision = serde_json::from_str(r#"{"decision":"unplaced"}"#).unwrap();
    assert_eq!(d, Decision::Unplaced);
    let d: Decision = serde_json::from_str(r#"{"decision":"scheduled","at":"18:30"}"#).unwrap();
    assert_eq!(d, Decision::Unknown);
    let d: Decision = serde_json::from_str(r#"{"decision":"started","session":"s","title":"Fix it","project":"gruntas","harness":"gemini","colour":"red"}"#).unwrap();
    assert!(
        matches!(d, Decision::Started(s) if s.harness == Harness::Unknown && s.machine.is_none())
    );
    let d: Decision = serde_json::from_str(r#"{"decision":"refused","code":"someFuture","line":"Not yet","fix":{"label":"Update","command":"gruntas upgrade"}}"#).unwrap();
    assert!(matches!(d, Decision::Refused(r) if r.failure().is_none()));
    // A newer state or act: shown as running, and as sent with no undo.
    let d: Decision = serde_json::from_str(r#"{"decision":"sent","session":"s","title":"Fix it","project":"gruntas","state":"paused","act":"pause"}"#).unwrap();
    assert!(
        matches!(d, Decision::Sent(s) if s.state == gruntas_core::direction::SessionState::Unknown && s.act == Act::Unknown)
    );
    // From an older host: running, a message.
    let d: Decision = serde_json::from_str(
        r#"{"decision":"started","session":"s","title":"Fix it","project":"gruntas"}"#,
    )
    .unwrap();
    assert!(
        matches!(d, Decision::Started(s) if s.state == gruntas_core::direction::SessionState::Running && s.act == Act::Message)
    );
    let a: gruntas_core::direction::Asked =
        serde_json::from_str(r#"{"kind":"pickDate","question":"When?"}"#).unwrap();
    assert_eq!(a.kind, AskKind::Unknown);
    let pr: Pr = serde_json::from_str(r#"{"pr":"draft","url":"x"}"#).unwrap();
    assert_eq!(pr, Pr::Unknown);
    let e: End = serde_json::from_str(r#""timedOut""#).unwrap();
    assert_eq!(e, End::Unknown);
    let route: Route = serde_json::from_str(r#"{"to":"continue","session":"s"}"#).unwrap();
    assert_eq!(
        route,
        Route::Continue {
            session: "s".into(),
            act: Act::Message
        }
    );
}

/// An unknown entrance is a chat for every policy purpose: nothing a newer
/// side adds widens what a start may do (D13).
#[test]
fn d13_an_unknown_entrance_reads_as_a_chat() {
    assert_eq!(Entrance::Unknown.or_narrowest(), Entrance::Chat);
    assert_eq!(Entrance::Unknown.started_by(), StartedBy::Chat);
    assert_eq!(Entrance::Assistant.started_by(), StartedBy::Chat);
    assert_eq!(StartedBy::Unknown.or_narrowest(), StartedBy::Chat);
    assert_eq!(Entrance::Terminal.or_narrowest(), Entrance::Terminal);
}

/// What this side cannot read of a request it does not act on as absent:
/// a newer reply-to, harness, origin or answer is refused as needing an
/// update, never routed (a reply read as none could start new work).
#[test]
fn d1_a_request_this_side_cannot_read_needs_an_update() {
    let from = K::new(2, "laptop").id();
    for newer in [
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "replyTo": {"kind": "thread", "id": 7}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "harness": "gemini"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "origin": {"kind": "watch", "id": 1}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "answers": [{"kind": "pickDate", "choice": "x"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "terminal", "intent": {"kind": "rename", "to": "x"}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "not": {"session": SESSION, "undo": {"kind": "rename"}}}),
        // A must-understand field this side does not know.
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "needs": ["schedule"], "schedule": "18:30"}),
    ] {
        let a = host_command::admit(newer.clone(), &from, None).unwrap_err();
        assert!(a.needs_updating(), "{newer}: {a:?}");
    }
    // An unknown entrance is admitted, and read as a chat.
    assert!(
        host_command::admit(
            serde_json::json!({"type": "direct", "sentence": "go", "entrance": "watch"}),
            &from,
            None
        )
        .is_ok()
    );
    // A field this side knows, named in needs, is fine.
    assert!(host_command::admit(serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "needs": ["not", "intent"]}), &from, None).is_ok());
    assert!(host_command::admit(serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "needs": ["sentence", "entrance"]}), &from, None).is_ok());
}

/// D13: an agent's start that says no session it came from is held to a
/// chat's limits; one from inside a session is an agent's.
#[test]
fn d13_an_mcp_start_with_no_origin_is_held_as_a_chat() {
    let mut r = Request::new("fix it", Entrance::Mcp);
    assert_eq!(r.started_by(), StartedBy::Chat);
    r.origin = Some(Origin::Session {
        session: SESSION.into(),
    });
    assert_eq!(r.started_by(), StartedBy::Agent);
    // A chat origin vouches for no agent.
    r.origin = Some(Origin::Chat {
        chat: "telegram".into(),
        message: 1,
    });
    assert_eq!(r.started_by(), StartedBy::Chat);
    // The entrance alone says agent; policy reads the request's.
    assert_eq!(Entrance::Mcp.started_by(), StartedBy::Agent);
    assert_eq!(
        Request::new("fix it", Entrance::Terminal).started_by(),
        StartedBy::Terminal
    );
    assert_eq!(
        Request::new("fix it", Entrance::Unknown).started_by(),
        StartedBy::Chat
    );
    // `gruntas sessions new` in a session's own shell is its agent's start,
    // never the person's own.
    let mut t = Request::new("fix it", Entrance::Terminal);
    t.origin = Some(Origin::Session {
        session: SESSION.into(),
    });
    assert_eq!(t.started_by(), StartedBy::Agent);
}

/// A host older than `direct` answers `unknown_command`, said as "needs
/// updating"; so does a host with no action installed.
#[test]
fn d1_an_older_host_refuses_direct_as_needing_updating() {
    let older = HostAnswer::refused(
        host_command::refusal::UNKNOWN_COMMAND,
        "this machine does not know the command \"direct\". Upgrade gruntas on it",
    );
    assert!(older.needs_updating());
}

/// A request is held to its shape as it opens.
#[test]
fn d1_a_request_is_held_to_its_shape() {
    let from = K::new(2, "laptop").id();
    let admit = |v: serde_json::Value| host_command::admit(v, &from, None);
    assert!(
        admit(serde_json::json!({"type": "direct", "sentence": "fix it", "entrance": "mcp"}))
            .is_ok()
    );
    // A stop names the focus with no words; stop --all needs none.
    assert!(admit(serde_json::json!({"type": "direct", "sentence": "", "entrance": "terminal", "intent": {"kind": "stop"}})).is_ok());
    assert!(admit(serde_json::json!({"type": "direct", "sentence": "", "entrance": "chat", "intent": {"kind": "stopAll"}})).is_ok());
    assert!(admit(serde_json::json!({"type": "direct", "sentence": "go", "entrance": "terminal", "answers": [{"kind": "confirmStart", "choice": "always"}]})).is_ok());
    for bad in [
        serde_json::json!({"type": "direct", "sentence": "  ", "entrance": "mcp"}),
        serde_json::json!({"type": "direct", "sentence": "x".repeat(gruntas_core::direction::MAX_SENTENCE + 1), "entrance": "mcp"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "replyTo": {"kind": "session", "session": "../etc"}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "project": "a\u{200b}b"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "folder": "/a\nb"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "answers": [{"kind": "project", "choice": ""}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "answers": [{"kind": "project", "choice": "a"}, {"kind": "project", "choice": "b"}]}),
        serde_json::json!({"type": "direct", "sentence": "\u{200b}\u{1b}", "entrance": "mcp"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "not": {"session": "../etc", "undo": {"kind": "start"}}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "not": {"session": SESSION}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "not": {"session": SESSION, "undo": {"kind": "message", "message": ""}}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "intent": {"kind": "message", "to": " "}}),
        serde_json::json!({"type": "direct", "sentence": " ", "entrance": "chat", "intent": {"kind": "new"}}),
        // Go ahead is set only by a person at a terminal (D3): not from
        // inside a session either.
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "terminal", "origin": {"kind": "session", "session": SESSION}, "answers": [{"kind": "confirmStart", "choice": "always"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "mcp", "answers": [{"kind": "confirmStart", "choice": "always"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "answers": [{"kind": "confirmStart", "choice": "always"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "assistant", "answers": [{"kind": "confirmStart", "choice": "always"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "watch", "answers": [{"kind": "confirmStart", "choice": "always"}]}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "mcp", "origin": {"kind": "session", "session": "x y"}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "origin": {"kind": "chat", "chat": "Tele Gram", "message": 1}}),
        serde_json::json!({"type": "direct", "sentence": "go"}),
    ] {
        assert!(
            matches!(admit(bad.clone()), Err(HostAnswer::Refused { code, .. }) if code == "bad_command"),
            "{bad}"
        );
    }
    // No browser sends it yet: Telegram reaches it through the machine
    // that routes chats (U06).
    let browser = host_command::Browser {
        remote: Remote::Full,
        machine: "studio",
    };
    assert!(
        matches!(host_command::admit(serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat"}), &from, Some(browser)), Err(HostAnswer::Refused { code, .. }) if code == "not_for_browser")
    );
}

/// The sealed command names no sentence, project or folder.
#[test]
fn r_e2e_1_a_sealed_direct_names_nothing_it_carries() {
    let (host, sender, _) = two();
    let sealed = host_command::seal_command(
        &HostCommand::Direct(full_request()),
        ID,
        &sender.id(),
        &host.id(),
        &keys(),
        1,
    )
    .unwrap();
    for word in ["flaky", "gruntas", "/home/someone"] {
        assert!(
            !sealed.windows(word.len()).any(|w| w == word.as_bytes()),
            "{word}"
        );
    }
}

/// The announcement field that says a machine routes chats: said only
/// when true, false from an older host.
#[test]
fn u06_the_announcement_says_a_machine_routes_chats() {
    let a = fake::routing_announcement();
    let json = serde_json::to_value(&a).unwrap();
    assert_eq!(json["routesChats"], true);
    let older: gruntas_core::presence::Announcement = serde_json::from_value(serde_json::json!({"device": "00", "name": "n", "os": "linux", "version": "1", "onlineSinceMs": 0})).unwrap();
    assert!(!older.routes_chats);
    assert!(
        serde_json::to_value(&older)
            .unwrap()
            .get("routesChats")
            .is_none()
    );
}
