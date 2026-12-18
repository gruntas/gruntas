//! Direction's wire (D1): the request and decision as checked in
//! (fixtures/direction_wire.json), round-tripped through the
//! machine-to-machine command, and read by a side older or newer than
//! the other. `GRUNTAS_BLESS=1` rewrites the fixture.

use gruntas_core::device_chain::{Action as ChainAction, Chain, Entry, Kind, SignedEntry, Subject};
use gruntas_core::direction::failure::{self, Failure};
use gruntas_core::direction::{fake, Answer, Decision, Entrance, Harness, ReplyTo, Request};
use gruntas_core::e2e::{DeviceId, DeviceKey, SigningKey};
use gruntas_core::host_command::{self, HostAnswer, HostCommand};
use gruntas_core::remote::Remote;
use gruntas_core::user_key::{UserKey, UserKeys};

const ID: &str = "0190f3c1-8a2b-7c4d-9e5f-0a1b2c3d4e5f";
const SESSION: &str = "0190f3c2-0000-7000-8000-00000000d101";

struct K {
    key: DeviceKey,
    signing: SigningKey,
    name: &'static str,
}

impl K {
    fn new(n: u8, name: &'static str) -> K {
        K { key: DeviceKey::from_secret(&[n; 32]).unwrap(), signing: SigningKey::from_secret(&[n + 100; 32]).unwrap(), name }
    }

    fn id(&self) -> DeviceId {
        self.key.id()
    }

    fn subject(&self) -> Subject {
        Subject { kind: Kind::Device, name: self.name.into(), os: "linux".into(), device: self.key.public(), signing: self.signing.public() }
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
    let kit_subject = Subject { kind: Kind::Recovery, name: "recovery kit".into(), os: String::new(), device: kit.key.public(), signing: kit.signing.public() };
    let key_id = UserKey::from_bytes(1, [1; 32]).unwrap().id();
    let g = Entry { seq: 0, prev: [0; 32], action: ChainAction::Add, subjects: vec![host.subject(), kit_subject], generation: 1, key_id, time: 1_790_000_000, signers: Vec::new() };
    let g: SignedEntry = g.sign(&[(host.id(), &host.signing), (kit.key.id(), &kit.signing)]).unwrap();
    let add = Entry { seq: 1, prev: g.hash(), action: ChainAction::Add, subjects: vec![sender.subject()], generation: 1, key_id, time: 1_790_000_001, signers: Vec::new() };
    let add = add.sign(&[(host.id(), &host.signing)]).unwrap();
    let chain = Chain::verify(&[g, add], None).unwrap();
    (host, sender, chain)
}

fn full_request() -> Request {
    Request {
        sentence: "fix the flaky login test in gruntas".into(),
        entrance: Entrance::Chat,
        reply_to: Some(ReplyTo::Session { session: SESSION.into() }),
        project: Some("gruntas".into()),
        harness: Some(Harness::Codex),
        folder: Some("/home/someone/gruntas".into()),
        wait: true,
        answer: Some(Answer { question: "project".into(), choice: "gruntas".into() }),
    }
}

fn decisions() -> Vec<Decision> {
    vec![fake::started(), fake::sent(), fake::asked(), fake::refused(Failure::Queued), Decision::Unknown]
}

/// The wire shape, checked in: a bare request, a full one, and a decision
/// of every kind.
#[test]
fn d1_the_request_and_decision_wire_shape_is_checked_in() {
    let shape = serde_json::json!({
        "requests": [Request::new("fix the flaky login test", Entrance::Terminal), full_request()],
        "decisions": decisions(),
        "refusals": Failure::ALL.map(failure::example),
    });
    let text = format!("{}\n", serde_json::to_string_pretty(&shape).unwrap());
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/direction_wire.json");
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(file, &text).unwrap();
    }
    assert_eq!(text, std::fs::read_to_string(file).unwrap_or_default(), "the direction wire changed: a shape an older side reads (GRUNTAS_BLESS=1 rewrites it)");
    // And it reads back as it was.
    let back: serde_json::Value = serde_json::from_str(&text).unwrap();
    let requests: Vec<Request> = serde_json::from_value(back["requests"].clone()).unwrap();
    assert_eq!(requests, [Request::new("fix the flaky login test", Entrance::Terminal), full_request()]);
    let ds: Vec<Decision> = serde_json::from_value(back["decisions"].clone()).unwrap();
    assert_eq!(ds, decisions());
}

/// D1: a request and each decision go through the machine-to-machine
/// command and its answer, sealed and opened, as they were sent.
#[test]
fn d1_a_request_and_its_decision_round_trip_through_the_host_command() {
    let (host, sender, chain) = two();
    for request in [Request::new("fix the flaky login test", Entrance::Terminal), full_request()] {
        let c = HostCommand::Direct(request.clone());
        let sealed = host_command::seal_command(&c, ID, &sender.id(), &host.id(), &keys(), 1).unwrap();
        assert_eq!(host_command::open_command(&sealed, ID, &sender.id(), &host.id(), &keys(), &chain, Remote::Steer).unwrap(), Ok(HostCommand::Direct(request)));
    }
    for d in decisions() {
        let answer = HostAnswer::Directed(Box::new(d));
        let (sealed, record) = host_command::seal_answer_or_record(&answer, ID, &host.id(), &sender.id(), &keys(), 1).unwrap();
        assert!(record.is_none(), "a decision fits an answer");
        assert_eq!(host_command::open_answer(&sealed, ID, &host.id(), &sender.id(), &keys(), &chain).unwrap(), answer);
    }
}

/// A newer sender's fields are dropped unread; a newer host's decision or
/// enum value reads as unknown, never as a refusal of the whole answer.
#[test]
fn d1_a_newer_sides_shapes_read_on_an_older_one() {
    let r: Request = serde_json::from_str(r#"{"sentence":"go","entrance":"watch","harness":"gemini","replyTo":{"kind":"thread","id":7},"tone":"brief"}"#).unwrap();
    assert_eq!((r.entrance, r.harness, r.reply_to), (Entrance::Unknown, Some(Harness::Unknown), Some(ReplyTo::Unknown)));
    let d: Decision = serde_json::from_str(r#"{"decision":"scheduled","at":"18:30"}"#).unwrap();
    assert_eq!(d, Decision::Unknown);
    let d: Decision = serde_json::from_str(r#"{"decision":"started","session":"s","title":"Fix it","project":"gruntas","harness":"gemini","colour":"red"}"#).unwrap();
    assert!(matches!(d, Decision::Started(s) if s.harness == Harness::Unknown && s.machine.is_none()));
    let d: Decision = serde_json::from_str(r#"{"decision":"refused","code":"someFuture","line":"Not yet","fix":{"label":"Update","command":"gruntas upgrade"}}"#).unwrap();
    assert!(matches!(d, Decision::Refused(r) if r.failure().is_none()));
}

/// A host older than `direct` answers `unknown_command`, said as "needs
/// updating"; so does this one, until U11 installs the action.
#[test]
fn d1_an_older_host_refuses_direct_as_needing_updating() {
    let older = HostAnswer::refused(host_command::refusal::UNKNOWN_COMMAND, "this machine does not know the command \"direct\". Upgrade gruntas on it");
    assert!(older.needs_updating());
}

/// A request is held to its shape as it opens.
#[test]
fn d1_a_request_is_held_to_its_shape() {
    let from = K::new(2, "laptop").id();
    let admit = |v: serde_json::Value| host_command::admit(v, &from, None);
    assert!(admit(serde_json::json!({"type": "direct", "sentence": "fix it", "entrance": "mcp"})).is_ok());
    for bad in [
        serde_json::json!({"type": "direct", "sentence": "  ", "entrance": "mcp"}),
        serde_json::json!({"type": "direct", "sentence": "x".repeat(gruntas_core::direction::MAX_SENTENCE + 1), "entrance": "mcp"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "replyTo": {"kind": "session", "session": "../etc"}}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "project": "a\u{200b}b"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "folder": "/a\nb"}),
        serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat", "answer": {"question": "", "choice": "x"}}),
        serde_json::json!({"type": "direct", "sentence": "go"}),
    ] {
        assert!(matches!(admit(bad.clone()), Err(HostAnswer::Refused { code, .. }) if code == "bad_command"), "{bad}");
    }
    // No browser sends it yet: Telegram reaches it through the machine
    // that routes chats (U06).
    let browser = host_command::Browser { remote: Remote::Full, machine: "studio" };
    assert!(matches!(host_command::admit(serde_json::json!({"type": "direct", "sentence": "go", "entrance": "chat"}), &from, Some(browser)), Err(HostAnswer::Refused { code, .. }) if code == "not_for_browser"));
}

/// The sealed command names no sentence, project or folder.
#[test]
fn r_e2e_1_a_sealed_direct_names_nothing_it_carries() {
    let (host, sender, _) = two();
    let sealed = host_command::seal_command(&HostCommand::Direct(full_request()), ID, &sender.id(), &host.id(), &keys(), 1).unwrap();
    for word in ["flaky", "gruntas", "/home/someone"] {
        assert!(!sealed.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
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
    assert!(serde_json::to_value(&older).unwrap().get("routesChats").is_none());
}
