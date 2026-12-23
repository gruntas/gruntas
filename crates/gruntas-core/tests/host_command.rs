//! A command one device sends a host, and its answer, sealed to the
//! person's devices and bound to the command's id and both devices
//! (R-HOST-4, R-E2E-1): what opens, what refuses, and what is dropped
//! unread. The device lists are built as `presence.rs` builds them.

use gruntas_core::device_chain::{Action, Chain, Entry, Kind, SignedEntry, Subject};
use gruntas_core::e2e::{self, DeviceId, DeviceKey, Label, SigningKey, hex};
use gruntas_core::host_command::{
    self, ExecTask, HistoryOffer, HostAnswer, HostCommand, JobRef, RunRefusal, RunTask,
};
use gruntas_core::protocol::{BudgetLimits, ModelRef, PermissionMode};
use gruntas_core::recovery::RecoveryKit;
use gruntas_core::remote::{Lowered, Remote};
use gruntas_core::user_key::{UserKey, UserKeys};

const T: u64 = 1_790_000_000;
const ID: &str = "0190f3c1-8a2b-7c4d-9e5f-0a1b2c3d4e5f";
const OTHER_ID: &str = "0190f3c1-8a2b-7c4d-9e5f-0a1b2c3d4e60";

struct K {
    key: DeviceKey,
    signing: SigningKey,
    name: &'static str,
    kind: Kind,
}

impl K {
    fn device(n: u8, name: &'static str) -> K {
        K {
            key: DeviceKey::from_secret(&[n; 32]).unwrap(),
            signing: SigningKey::from_secret(&[n + 100; 32]).unwrap(),
            name,
            kind: Kind::Device,
        }
    }

    fn kit(n: u8) -> K {
        let d = RecoveryKit::from_bytes([n; 16]).device();
        K {
            key: d.key,
            signing: d.signing,
            name: "recovery kit",
            kind: Kind::Recovery,
        }
    }

    fn id(&self) -> DeviceId {
        self.key.id()
    }

    fn subject(&self) -> Subject {
        Subject {
            kind: self.kind,
            name: self.name.into(),
            os: if self.kind == Kind::Device {
                "linux".into()
            } else {
                String::new()
            },
            device: self.key.public(),
            signing: self.signing.public(),
        }
    }
}

fn user_key(g: u32) -> UserKey {
    UserKey::from_bytes(g, [g as u8; 32]).unwrap()
}

fn keys(g: u32) -> UserKeys {
    match g {
        1 => UserKeys::new(user_key(1), []).unwrap(),
        2 => UserKeys::new(
            user_key(2),
            [user_key(2).wrap_previous(&user_key(1)).unwrap()],
        )
        .unwrap(),
        _ => unreachable!(),
    }
}

fn sign(e: &Entry, by: &[&K]) -> SignedEntry {
    e.sign(
        &by.iter()
            .map(|k| (k.key.id(), &k.signing))
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

fn after(prev: &SignedEntry, action: Action, subject: Subject, g: u32, time: u64) -> Entry {
    let seq = Entry::decode(&prev.bytes).unwrap().seq + 1;
    Entry {
        seq,
        prev: prev.hash(),
        action,
        subjects: vec![subject],
        generation: g,
        key_id: user_key(g).id(),
        time,
        signers: Vec::new(),
    }
}

/// The host, the phone that sends it commands, a tablet and the kit.
struct World {
    host: K,
    phone: K,
    tablet: K,
    kit: K,
}

fn world() -> World {
    World {
        host: K::device(1, "host"),
        phone: K::device(2, "phone"),
        tablet: K::device(3, "tablet"),
        kit: K::kit(1),
    }
}

fn entries(w: &World) -> Vec<SignedEntry> {
    let g = sign(
        &Entry {
            seq: 0,
            prev: [0; 32],
            action: Action::Add,
            subjects: vec![w.host.subject(), w.kit.subject()],
            generation: 1,
            key_id: user_key(1).id(),
            time: T,
            signers: Vec::new(),
        },
        &[&w.host, &w.kit],
    );
    let p = sign(
        &after(&g, Action::Add, w.phone.subject(), 1, T + 1),
        &[&w.host],
    );
    let t = sign(
        &after(&p, Action::Add, w.tablet.subject(), 1, T + 2),
        &[&w.host],
    );
    vec![g, p, t]
}

fn chain(w: &World) -> Chain {
    Chain::verify(&entries(w), None).unwrap()
}

/// The list after the host removes `gone`, which rotates to generation 2.
fn chain_without(w: &World, gone: &K) -> Chain {
    let mut e = entries(w);
    let r = sign(
        &after(e.last().unwrap(), Action::Remove, gone.subject(), 2, T + 3),
        &[&w.host],
    );
    e.push(r);
    Chain::verify(&e, None).unwrap()
}

fn start() -> HostCommand {
    HostCommand::Start {
        cwd: "/home/someone/secret-project".into(),
        model: ModelRef {
            instance: "anthropic".into(),
            model: "claude-opus-5-5".into(),
        },
        prompt: "fix the secret-flaky test".into(),
        sending_session: None,
    }
}

#[test]
fn r_host_4_a_command_and_its_answer_open_on_the_other_side() {
    let w = world();
    let c = chain(&w);
    let sealed =
        host_command::seal_command(&start(), ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap();
    assert_eq!(
        host_command::open_command(
            &sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer
        )
        .unwrap(),
        Ok(start())
    );
    // The registry keeps ids lower case: an id sent upper case still opens.
    let upper = host_command::seal_command(
        &start(),
        &ID.to_uppercase(),
        &w.phone.id(),
        &w.host.id(),
        &keys(1),
        1,
    )
    .unwrap();
    assert!(
        host_command::open_command(
            &upper,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer
        )
        .unwrap()
        .is_ok()
    );

    for answer in [
        HostAnswer::Started {
            session_id: "0190f3c2-0000-7000-8000-000000000001".into(),
        },
        HostAnswer::refused("no_instance", "no instance nope — add one"),
    ] {
        let sealed =
            host_command::seal_answer(&answer, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                .unwrap(),
            answer
        );
    }
}

/// SL06 (D5): a ping, for a machine or a session, and its pong open on the
/// other side; a session id no host would hold is refused as it opens.
#[test]
fn sl06_a_ping_and_its_pong_open_on_the_other_side() {
    use gruntas_core::host_command::SessionPing;
    use gruntas_core::status::Health;
    let w = world();
    let c = chain(&w);
    for ping in [
        HostCommand::Ping { session: None },
        HostCommand::Ping {
            session: Some("0190f3c2-0000-7000-8000-000000000001".into()),
        },
    ] {
        let sealed =
            host_command::seal_command(&ping, ID, &w.phone.id(), &w.host.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_command(
                &sealed,
                ID,
                &w.phone.id(),
                &w.host.id(),
                &keys(1),
                &c,
                Remote::Steer
            )
            .unwrap(),
            Ok(ping)
        );
    }
    for bad in ["", "a\nb", &"x".repeat(host_command::MAX_SESSION_ID + 1)] {
        let sealed = host_command::seal_command(
            &HostCommand::Ping {
                session: Some(bad.into()),
            },
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            1,
        )
        .unwrap();
        assert!(
            matches!(host_command::open_command(&sealed, ID, &w.phone.id(), &w.host.id(), &keys(1), &c, Remote::Steer).unwrap(), Err(HostAnswer::Refused { code, .. }) if code == "bad_command"),
            "{bad:?}"
        );
    }
    let session = SessionPing {
        health: Health::Serving,
        last_activity: Some("2026-11-23T11:59:00Z".into()),
        at: "2026-11-23T12:00:30Z".into(),
    };
    assert_eq!(
        session.quiet_for(),
        Some(jiff::SignedDuration::from_secs(90)),
        "by the host's clock alone"
    );
    for pong in [
        HostAnswer::Pong {
            session: None,
            remote: None,
        },
        HostAnswer::Pong {
            session: Some(session),
            remote: Some("steer".into()),
        },
    ] {
        let sealed =
            host_command::seal_answer(&pong, ID, &w.host.id(), &w.phone.id(), &keys(1), 1).unwrap();
        assert_eq!(
            host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                .unwrap(),
            pong
        );
    }
}

#[test]
fn r_e2e_1_a_sealed_command_names_no_directory_model_or_prompt() {
    let w = world();
    let sealed =
        host_command::seal_command(&start(), ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap();
    let hexed = hex(&sealed);
    for secret in ["secret-project", "claude-opus-5-5", "secret-flaky"] {
        assert!(
            !sealed.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{secret} is in the sealed bytes"
        );
        assert!(
            !hexed.contains(&hex(secret.as_bytes())),
            "{secret} is in the sealed bytes' hex"
        );
    }
}

#[test]
fn r_e2e_1_a_command_moved_to_another_id_or_pair_of_devices_does_not_open() {
    let w = world();
    let c = chain(&w);
    let sealed =
        host_command::seal_command(&start(), ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap();
    let moved = [
        (OTHER_ID, w.phone.id(), w.host.id()),
        (ID, w.tablet.id(), w.host.id()),
        (ID, w.phone.id(), w.tablet.id()),
        (ID, w.host.id(), w.phone.id()),
    ];
    for (id, from, to) in moved {
        let e = host_command::open_command(&sealed, id, &from, &to, &keys(1), &c, Remote::Steer)
            .unwrap_err();
        assert!(e.contains("does not open"), "{id} {from} {to}: {e}");
    }
    // An answer is no command, and a command no answer.
    let answer = host_command::seal_answer(
        &HostAnswer::refused("x", "y"),
        ID,
        &w.phone.id(),
        &w.host.id(),
        &keys(1),
        1,
    )
    .unwrap();
    assert!(
        host_command::open_command(
            &answer,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer
        )
        .is_err()
    );
    assert!(
        host_command::open_answer(&sealed, ID, &w.phone.id(), &w.host.id(), &keys(1), &c).is_err()
    );
    // Nor does an answer moved to another command.
    let answer = host_command::seal_answer(
        &HostAnswer::refused("x", "y"),
        ID,
        &w.host.id(),
        &w.phone.id(),
        &keys(1),
        1,
    )
    .unwrap();
    assert!(
        host_command::open_answer(&answer, OTHER_ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
            .is_err()
    );
}

#[test]
fn r_host_4_a_command_from_a_removed_device_is_refused() {
    let w = world();
    // The tablet seals before it learns it was removed.
    let sealed =
        host_command::seal_command(&start(), ID, &w.tablet.id(), &w.host.id(), &keys(1), 1)
            .unwrap();
    let e = host_command::open_command(
        &sealed,
        ID,
        &w.tablet.id(),
        &w.host.id(),
        &keys(2),
        &chain_without(&w, &w.tablet),
        Remote::Steer,
    )
    .unwrap_err();
    assert!(e.contains("not on your device list"), "{e}");
    // And one the removed tablet writes as the phone's, under the
    // generation it still holds, is refused by generation.
    let forged =
        host_command::seal_command(&start(), ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap();
    let e = host_command::open_command(
        &forged,
        ID,
        &w.phone.id(),
        &w.host.id(),
        &keys(2),
        &chain_without(&w, &w.tablet),
        Remote::Steer,
    )
    .unwrap_err();
    assert!(
        e.contains("generation 1, older than the generation 2"),
        "{e}"
    );
}

#[test]
fn r_host_4_a_command_from_the_recovery_kit_is_refused() {
    let w = world();
    let sealed =
        host_command::seal_command(&start(), ID, &w.kit.id(), &w.host.id(), &keys(1), 1).unwrap();
    let e = host_command::open_command(
        &sealed,
        ID,
        &w.kit.id(),
        &w.host.id(),
        &keys(1),
        &chain(&w),
        Remote::Steer,
    )
    .unwrap_err();
    assert!(e.contains("recovery kit"), "{e}");
}

/// The remote side picks the place, the model and the words, never the
/// permissions: what else a command carries opens, and is dropped.
#[test]
fn r_host_4_a_commands_extra_fields_are_dropped_unread() {
    let w = world();
    let json = br#"{"type":"start","cwd":"/w","model":{"instance":"anthropic","model":"m"},"prompt":"hi","permissionMode":"unhinged","toolset":"grok","effort":"max","budget":{"maxUsd":1000}}"#;
    let sealed = e2e::seal_to_person(
        &keys(1),
        1,
        Label::HostCommand,
        &host_command::binding(ID, &w.phone.id(), &w.host.id()),
        json,
    )
    .unwrap();
    let opened = host_command::open_command(
        &sealed,
        ID,
        &w.phone.id(),
        &w.host.id(),
        &keys(1),
        &chain(&w),
        Remote::Steer,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        opened,
        HostCommand::Start {
            cwd: "/w".into(),
            model: ModelRef {
                instance: "anthropic".into(),
                model: "m".into()
            },
            prompt: "hi".into(),
            sending_session: None
        }
    );
}

#[test]
fn r_host_4_an_unknown_command_is_answered_unknown_command() {
    let w = world();
    let seal = |json: &[u8]| {
        e2e::seal_to_person(
            &keys(1),
            1,
            Label::HostCommand,
            &host_command::binding(ID, &w.phone.id(), &w.host.id()),
            json,
        )
        .unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Steer,
        )
        .unwrap()
    };
    let Err(HostAnswer::Refused { code, .. }) = open(&seal(br#"{"type":"takeUp","session":"s"}"#))
    else {
        panic!("opened")
    };
    assert_eq!(code, "unknown_command");
    let Err(HostAnswer::Refused { code, .. }) = open(&seal(br#"{"type":"start","cwd":"/w"}"#))
    else {
        panic!("opened")
    };
    assert_eq!(code, "bad_command");
    let long = serde_json::json!({"type": "start", "cwd": "/w", "model": {"instance": "a", "model": "m"}, "prompt": "x".repeat(host_command::MAX_PROMPT + 1)});
    let Err(HostAnswer::Refused { code, .. }) = open(&seal(&serde_json::to_vec(&long).unwrap()))
    else {
        panic!("opened")
    };
    assert_eq!(code, "prompt_too_long", "the host holds the limit too");
}

#[test]
fn r_host_4_a_command_past_what_the_registry_carries_is_refused_on_seal() {
    let w = world();
    let HostCommand::Start { cwd, model, .. } = start() else {
        unreachable!()
    };
    let long = HostCommand::Start {
        cwd,
        model,
        prompt: "x".repeat(host_command::MAX_SEALED),
        sending_session: None,
    };
    let e = host_command::seal_command(&long, ID, &w.phone.id(), &w.host.id(), &keys(1), 1)
        .unwrap_err();
    assert!(e.contains("Shorten the prompt"), "{e}");
}

#[test]
fn r_host_4_a_long_refusal_is_cut_to_fit_what_the_registry_carries() {
    let w = world();
    // Plain, wide, and what JSON escapes six times over: each fits.
    for message in [
        "é".repeat(host_command::MAX_ANSWER),
        "\"".repeat(host_command::MAX_ANSWER),
        "\u{1b}".repeat(host_command::MAX_ANSWER),
    ] {
        let long = HostAnswer::refused(&"\u{7}".repeat(200), message);
        let sealed =
            host_command::seal_answer(&long, ID, &w.host.id(), &w.phone.id(), &keys(1), 1).unwrap();
        assert!(sealed.len() <= host_command::MAX_ANSWER);
        let HostAnswer::Refused { code, message } = host_command::open_answer(
            &sealed,
            ID,
            &w.host.id(),
            &w.phone.id(),
            &keys(1),
            &chain(&w),
        )
        .unwrap() else {
            panic!()
        };
        assert!(
            serde_json::to_string(&code).unwrap().len() <= host_command::MAX_CODE + 2
                && serde_json::to_string(&message).unwrap().len() <= host_command::MAX_MESSAGE + 2
                && message.ends_with('…'),
            "{} {}",
            code.len(),
            message.len()
        );
    }
}

/// R-HAND-4, R-HOST-4: a `take`, the phone asking a host to take a session
/// up, opens on the host as sent, with unknown fields dropped; its `Taken`
/// answer opens on the phone; and a session id that isn't one is refused
/// before the host passes it anywhere.
#[test]
fn r_hand_4_a_take_and_its_answer_open_on_the_other_side() {
    let w = world();
    let c = chain(&w);
    let take = HostCommand::Take {
        session_id: "0190f3c2-0000-7000-8000-000000000001".into(),
        cwd: "/home/someone/clone".into(),
        origin: None,
        from_log: None,
    };
    let sealed =
        host_command::seal_command(&take, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap();
    assert_eq!(
        host_command::open_command(
            &sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer
        )
        .unwrap(),
        Ok(take.clone())
    );
    let taken = HostAnswer::Taken {
        session_id: "0190f3c2-0000-7000-8000-000000000001".into(),
    };
    let sealed =
        host_command::seal_answer(&taken, ID, &w.host.id(), &w.phone.id(), &keys(1), 1).unwrap();
    assert_eq!(
        host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).unwrap(),
        taken
    );

    let seal = |json: &[u8]| {
        e2e::seal_to_person(
            &keys(1),
            1,
            Label::HostCommand,
            &host_command::binding(ID, &w.phone.id(), &w.host.id()),
            json,
        )
        .unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer,
        )
        .unwrap()
    };
    let extra = br#"{"type":"take","sessionId":"0190f3c2-0000-7000-8000-000000000001","cwd":"/w","permissionMode":"unhinged"}"#;
    assert_eq!(
        open(&seal(extra)),
        Ok(HostCommand::Take {
            session_id: "0190f3c2-0000-7000-8000-000000000001".into(),
            cwd: "/w".into(),
            origin: None,
            from_log: None
        })
    );
    for bad in [
        br#"{"type":"take","sessionId":"--help","cwd":"/w"}"#.as_slice(),
        br#"{"type":"take","cwd":"/w"}"#,
    ] {
        let Err(HostAnswer::Refused { code, .. }) = open(&seal(bad)) else {
            panic!("opened")
        };
        assert_eq!(code, "bad_command");
    }
}

/// A `run` from `from`, its job named `job_key`.
fn run(from: &DeviceId) -> HostCommand {
    HostCommand::Run(RunTask {
        origin: "github.com/someone/secret-project".into(),
        model: ModelRef {
            instance: "claude:work".into(),
            model: "claude-opus-5-5".into(),
        },
        job: JobRef {
            session: "0190f3c2-0000-7000-8000-000000000001".into(),
            transport: "art_0123456789abcdef".into(),
            key: "ab".repeat(32),
        },
        budget: BudgetLimits {
            max_usd: Some(2.5),
            max_tokens: None,
        },
        requested_by: from.to_string(),
        sending_session: None,
        permission_mode: Some(PermissionMode::Plan),
        not_after_ms: 1_790_000_030_000,
        clone_url: Some("https://github.com/someone/secret-project.git".into()),
        history: Some(HistoryOffer {
            addresses: vec!["100.64.0.7:41234".into()],
            key: "cd".repeat(32),
        }),
    })
}

/// R-ALLOC-3: a `run` opens on the host as sent, with the wire names canon
/// documents, and each answer it gets opens on the supervisor's machine.
#[test]
fn r_alloc_3_a_run_and_its_answers_open_on_the_other_side() {
    let w = world();
    let c = chain(&w);
    let sealed = host_command::seal_command(
        &run(&w.phone.id()),
        ID,
        &w.phone.id(),
        &w.host.id(),
        &keys(1),
        1,
    )
    .unwrap();
    assert_eq!(
        host_command::open_command(
            &sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer
        )
        .unwrap(),
        Ok(run(&w.phone.id()))
    );
    assert!(
        sealed.len() <= host_command::MAX_SEALED,
        "a run is far within the 16 KB a command may seal to"
    );
    for secret in [
        "secret-project",
        "claude:work",
        &"ab".repeat(32),
        &"cd".repeat(32),
        "100.64.0.7",
    ] {
        assert!(
            !sealed.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{secret} is in the sealed bytes"
        );
    }
    let me = w.phone.id().to_string();
    let wire = serde_json::to_value(run(&w.phone.id())).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "run", "origin": "github.com/someone/secret-project", "model": {"instance": "claude:work", "model": "claude-opus-5-5"}, "job": {"session": "0190f3c2-0000-7000-8000-000000000001", "transport": "art_0123456789abcdef", "key": "ab".repeat(32)}, "budget": {"maxUsd": 2.5}, "requestedBy": me, "permissionMode": "plan", "notAfterMs": 1_790_000_030_000i64, "cloneUrl": "https://github.com/someone/secret-project.git", "history": {"addresses": ["100.64.0.7:41234"], "key": "cd".repeat(32)}})
    );
    let bare = serde_json::json!({"type": "run", "origin": "o", "model": {"instance": "anthropic", "model": "m"}, "job": {"session": "0190f3c2-0000-7000-8000-000000000001", "transport": "art_1", "key": "ab".repeat(32)}, "requestedBy": me, "notAfterMs": 1});
    let HostCommand::Run(t) = serde_json::from_value(bare).unwrap() else {
        panic!("not a run")
    };
    assert_eq!(
        (t.budget, t.permission_mode),
        (BudgetLimits::default(), None),
        "neither budget nor mode is needed"
    );
    assert_eq!(
        (t.clone_url, t.history),
        (None, None),
        "FL21, FL22: a run from an older supervisor names no clone URL and offers no history"
    );

    let mut answers = vec![HostAnswer::Started {
        session_id: "0190f3c2-0000-7000-8000-000000000002".into(),
    }];
    answers.extend(RunRefusal::ALL.map(|r| r.answer("a fix line")));
    for answer in answers {
        let sealed =
            host_command::seal_answer(&answer, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                .unwrap(),
            answer
        );
    }
}

/// R-ALLOC-3: the refusal codes are the spec's, each read back as itself.
#[test]
fn r_alloc_3_the_refusal_codes_are_the_specs() {
    let codes: Vec<&str> = RunRefusal::ALL.iter().map(|r| r.code()).collect();
    assert_eq!(
        codes,
        [
            "no_clone",
            "no_model",
            "no_slot",
            "not_accepting",
            "on_battery",
            "machine_limit",
            "bad_job",
            "untrusted"
        ]
    );
    for r in RunRefusal::ALL {
        assert_eq!(RunRefusal::of(r.code()), Some(r));
    }
    assert_eq!(RunRefusal::of("unknown_command"), None);
}

/// R-ALLOC-3: a job named as no stored job is is answered `bad_job`, and a
/// `run` that says it is from another device than its sender's is refused.
#[test]
fn r_alloc_3_a_run_is_refused_for_a_bad_job_or_another_devices_name() {
    let w = world();
    let seal = |c: &HostCommand| {
        host_command::seal_command(c, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Steer,
        )
        .unwrap()
    };
    let HostCommand::Run(good) = run(&w.phone.id()) else {
        unreachable!()
    };
    for job in [
        JobRef {
            session: "--help".into(),
            ..good.job.clone()
        },
        JobRef {
            transport: "../x".into(),
            ..good.job.clone()
        },
        JobRef {
            key: "zz".repeat(32),
            ..good.job.clone()
        },
    ] {
        let Err(HostAnswer::Refused { code, .. }) = open(&seal(&HostCommand::Run(RunTask {
            job,
            ..good.clone()
        }))) else {
            panic!("opened")
        };
        assert_eq!(code, "bad_job");
    }
    let Err(HostAnswer::Refused { code, .. }) = open(&seal(&run(&w.tablet.id()))) else {
        panic!("opened")
    };
    assert_eq!(
        code, "bad_command",
        "a run from the phone naming the tablet"
    );
}

/// FL25: an `exec` opens on the host as sent, the command line in its job
/// alone; one naming another device, a job no stored job is named as, or
/// artifact globs past the bounds is refused; a browser can't send one.
#[test]
fn fl25_an_exec_opens_as_sent_and_is_held_to_a_runs_checks() {
    let w = world();
    let seal = |c: &HostCommand| {
        host_command::seal_command(c, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Full,
        )
        .unwrap()
    };
    let HostCommand::Run(r) = run(&w.phone.id()) else {
        unreachable!()
    };
    let good = ExecTask {
        origin: r.origin.clone(),
        job: r.job.clone(),
        artifacts: vec!["target/*.xml".into()],
        requested_by: w.phone.id().to_string(),
        not_after_ms: r.not_after_ms,
    };
    assert_eq!(
        open(&seal(&HostCommand::Exec(good.clone()))),
        Ok(HostCommand::Exec(good.clone()))
    );
    let wire = serde_json::to_value(HostCommand::Exec(good.clone())).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "exec", "origin": r.origin, "job": serde_json::to_value(&r.job).unwrap(), "artifacts": ["target/*.xml"], "requestedBy": w.phone.id().to_string(), "notAfterMs": r.not_after_ms})
    );
    let refused = |t: ExecTask| match open(&seal(&HostCommand::Exec(t))) {
        Err(HostAnswer::Refused { code, .. }) => code,
        other => panic!("opened: {other:?}"),
    };
    assert_eq!(
        refused(ExecTask {
            requested_by: w.tablet.id().to_string(),
            ..good.clone()
        }),
        "bad_command"
    );
    assert_eq!(
        refused(ExecTask {
            job: JobRef {
                key: "zz".repeat(32),
                ..good.job.clone()
            },
            ..good.clone()
        }),
        "bad_job"
    );
    assert_eq!(
        refused(ExecTask {
            artifacts: vec!["a".into(); host_command::MAX_ARTIFACTS + 1],
            ..good.clone()
        }),
        "bad_command"
    );
    assert_eq!(
        refused(ExecTask {
            artifacts: vec!["x\u{1b}[2J".into()],
            ..good.clone()
        }),
        "bad_command"
    );
    let browser = host_command::admit(
        wire,
        &w.phone.id(),
        Some(host_command::Browser {
            remote: Remote::Full,
            machine: "studio",
        }),
    );
    assert!(matches!(browser, Err(HostAnswer::Refused { code, .. }) if code == "not_for_browser"));
}

/// Slice 05 (D13): the stricter of two modes, in the documented order,
/// either way round.
#[test]
fn alloc_05_the_stricter_of_two_modes() {
    use PermissionMode::*;
    let order = [Plan, Default, AcceptEdits, BypassPermissions, Unhinged];
    for (i, a) in order.iter().enumerate() {
        for (j, b) in order.iter().enumerate() {
            let want = order[i.min(j)];
            assert_eq!(host_command::stricter(*a, *b), want, "{a:?} and {b:?}");
        }
    }
}

/// The shapes a transport is held to wherever it is named.
#[test]
fn r_alloc_3_a_transport_is_held_to_its_shape() {
    assert!(
        host_command::slug_shaped("art_0123")
            && !host_command::slug_shaped("../x")
            && !host_command::slug_shaped("")
    );
    assert!(
        host_command::key_shaped(&"ab".repeat(32))
            && !host_command::key_shaped(&"zz".repeat(32))
            && !host_command::key_shaped("ab")
    );
}

/// R-SEC-3 (D4, D7): a `start` and a `run` may name the session that sent
/// them, a `take` its origin; each opens without them, as an older sender
/// wrote it.
#[test]
fn r_sec_3_a_host_command_may_name_its_sending_session_and_origin() {
    use gruntas_core::protocol::{Origin, OriginKind};
    let w = world();
    let c = chain(&w);
    let opened = |json: &str| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::HostCommand,
            &host_command::binding(ID, &w.phone.id(), &w.host.id()),
            json.as_bytes(),
        )
        .unwrap();
        match host_command::open_command(
            &sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer,
        ) {
            Ok(Ok(c)) => c,
            other => panic!("{json}: {other:?}"),
        }
    };
    let s = "0190f3c2-0000-7000-8000-0000000000aa";
    let start = format!(
        r#"{{"type":"start","cwd":"/w","model":{{"instance":"anthropic","model":"m"}},"prompt":"hi","sendingSession":"{s}"}}"#
    );
    assert!(
        matches!(opened(&start), HostCommand::Start { sending_session: Some(ref x), .. } if x == s)
    );
    let take = format!(
        r#"{{"type":"take","sessionId":"{s}","cwd":"/w","origin":{{"kind":"agent","sessionId":"{s}","device":"laptop"}}}}"#
    );
    let want = Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id: Some(s.into()),
        device: Some("laptop".into()),
        attendance: None,
        via: None,
    };
    assert!(matches!(opened(&take), HostCommand::Take { origin: Some(ref o), .. } if *o == want));
    let HostCommand::Run(mut task) = run(&w.phone.id()) else {
        unreachable!()
    };
    task.sending_session = Some(s.into());
    let json = serde_json::to_value(HostCommand::Run(task.clone())).unwrap();
    assert_eq!(json["sendingSession"], s);
    assert!(
        matches!(opened(&json.to_string()), HostCommand::Run(t) if t.sending_session.as_deref() == Some(s))
    );
    // Absent: a `run` of an older supervisor opens, and writes no field.
    task.sending_session = None;
    assert!(
        serde_json::to_value(HostCommand::Run(task))
            .unwrap()
            .get("sendingSession")
            .is_none()
    );
}

fn agent() -> gruntas_core::protocol::Origin {
    use gruntas_core::protocol::{Origin, OriginKind};
    Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id: Some("0190f3c2-0000-7000-8000-0000000000aa".into()),
        device: Some("laptop".into()),
        attendance: None,
        via: None,
    }
}

const GOD_SESSION: &str = "0190f3c2-0000-7000-8000-000000000001";

/// GA01 (D1–D5): the god agent's four commands open on the host as sent,
/// with the wire names the tools and older hosts see.
#[test]
fn ga01_the_god_agents_commands_open_on_the_other_side() {
    let w = world();
    let c = chain(&w);
    let commands = [
        HostCommand::Read {
            session: GOD_SESSION.into(),
            page: None,
        },
        HostCommand::Read {
            session: GOD_SESSION.into(),
            page: Some("before:4096".into()),
        },
        HostCommand::Changes {
            since: "2026-11-24T10:00:00Z".into(),
        },
        HostCommand::Message {
            session: GOD_SESSION.into(),
            text: "rebase first".into(),
            origin: agent(),
        },
        HostCommand::Interrupt {
            session: GOD_SESSION.into(),
            origin: agent(),
        },
    ];
    for command in commands {
        let sealed =
            host_command::seal_command(&command, ID, &w.phone.id(), &w.host.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_command(
                &sealed,
                ID,
                &w.phone.id(),
                &w.host.id(),
                &keys(1),
                &c,
                Remote::Steer
            )
            .unwrap(),
            Ok(command)
        );
    }
    let wire = serde_json::to_value(HostCommand::Message {
        session: GOD_SESSION.into(),
        text: "t".into(),
        origin: agent(),
    })
    .unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "message", "session": GOD_SESSION, "text": "t", "origin": {"kind": "agent", "sessionId": "0190f3c2-0000-7000-8000-0000000000aa", "device": "laptop"}})
    );
    assert_eq!(
        serde_json::to_value(HostCommand::Read {
            session: GOD_SESSION.into(),
            page: None
        })
        .unwrap(),
        serde_json::json!({"type": "read", "session": GOD_SESSION})
    );
}

/// GA01: what a host takes of the god agent's commands: a session id, a
/// time, text within bounds, and only an agent's steer.
#[test]
fn ga01_the_god_agents_commands_are_held_to_their_shapes() {
    use gruntas_core::protocol::OriginKind;
    let w = world();
    let seal = |c: &HostCommand| {
        host_command::seal_command(c, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Steer,
        )
        .unwrap()
    };
    let person = gruntas_core::protocol::Origin {
        kind: OriginKind::Person,
        ..agent()
    };
    let bad = [
        HostCommand::Read {
            session: "../../etc/passwd".into(),
            page: None,
        },
        HostCommand::Read {
            session: GOD_SESSION.into(),
            page: Some("x".repeat(host_command::MAX_CURSOR + 1)),
        },
        HostCommand::Changes {
            since: "yesterday".into(),
        },
        HostCommand::Message {
            session: GOD_SESSION.into(),
            text: " ".into(),
            origin: agent(),
        },
        HostCommand::Message {
            session: GOD_SESSION.into(),
            text: "x".repeat(host_command::MAX_STEER_TEXT + 1),
            origin: agent(),
        },
        HostCommand::Message {
            session: GOD_SESSION.into(),
            text: "hi".into(),
            origin: person.clone(),
        },
        HostCommand::Interrupt {
            session: GOD_SESSION.into(),
            origin: person,
        },
    ];
    for c in bad {
        assert!(
            matches!(open(&seal(&c)), Err(HostAnswer::Refused { ref code, .. }) if code == "bad_command"),
            "{c:?}"
        );
    }
}

/// GA01 (D3, R-GOD-8): each answer opens on the asking side; one too big
/// for the 4 KB answer goes in the answer record, the answer pointing at
/// it, and the record opens to the whole answer, bound as the answer is.
#[test]
fn ga01_an_answer_too_big_goes_in_the_answer_record() {
    use gruntas_core::host_command::{Change, ChangesSince, TranscriptPage};
    let w = world();
    let c = chain(&w);
    let small = [
        HostAnswer::Delivered {
            session: GOD_SESSION.into(),
        },
        HostAnswer::Changes(ChangesSince {
            since: "2026-11-24T10:00:00Z".into(),
            at: "2026-11-24T10:05:00Z".into(),
            changes: vec![Change {
                session: GOD_SESSION.into(),
                at: "2026-11-24T10:01:00Z".into(),
                state: Some(gruntas_core::status::TaskState::Completed),
                summary: Some("PR opened".into()),
                list: None,
                project: None,
                upgrade: None,
            }],
        }),
        HostAnswer::refused(host_command::refusal::NOTHING_RUNNING, "nothing is running"),
    ];
    for answer in small {
        let (sealed, record) = host_command::seal_answer_or_record(
            &answer,
            ID,
            &w.host.id(),
            &w.phone.id(),
            &keys(1),
            1,
        )
        .unwrap();
        assert!(record.is_none(), "{answer:?}");
        assert_eq!(
            host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                .unwrap(),
            answer
        );
    }
    let page = HostAnswer::Page(TranscriptPage {
        session: GOD_SESSION.into(),
        text: "é".repeat(6 * 1024),
        next: Some("before:12288".into()),
    });
    let (sealed, record) =
        host_command::seal_answer_or_record(&page, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
            .unwrap();
    assert_eq!(
        host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).unwrap(),
        HostAnswer::Recorded
    );
    let record = record.expect("a record");
    assert!(record.len() <= host_command::MAX_RECORD);
    assert_eq!(
        host_command::open_record(&record, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).unwrap(),
        page
    );
    // Bound to the command and its devices, and no answer itself.
    assert!(
        host_command::open_record(&record, OTHER_ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
            .is_err()
    );
    assert!(
        host_command::open_answer(&record, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).is_err()
    );
    // A record holds an answer, never a pointer; past 64 KB it is refused.
    assert!(
        host_command::seal_record(
            &HostAnswer::Recorded,
            ID,
            &w.host.id(),
            &w.phone.id(),
            &keys(1),
            1
        )
        .is_err()
    );
    let huge = HostAnswer::Page(TranscriptPage {
        session: GOD_SESSION.into(),
        text: "x".repeat(host_command::MAX_RECORD),
        next: None,
    });
    assert!(
        host_command::seal_answer_or_record(&huge, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
            .is_err()
    );
}

/// GA01 (D8): an older host refuses a command it does not know as
/// `unknown_command`, which the tools say as "that machine needs updating";
/// any other refusal is its own fix line.
#[test]
fn ga01_an_older_hosts_refusal_reads_as_needs_updating() {
    let older = HostAnswer::refused(
        "unknown_command",
        "this host does not know the command \"read\" — upgrade gruntas on it",
    );
    assert!(older.needs_updating());
    assert!(
        older
            .refusal_line("studio")
            .unwrap()
            .starts_with("studio: that machine needs updating")
    );
    let refused = HostAnswer::refused(
        host_command::refusal::CANT_STEER,
        "can't steer this session yet: it runs in Codex",
    );
    assert!(!refused.needs_updating());
    assert_eq!(
        refused.refusal_line("studio").unwrap(),
        "studio: can't steer this session yet: it runs in Codex"
    );
    assert_eq!(
        HostAnswer::Delivered {
            session: GOD_SESSION.into()
        }
        .refusal_line("studio"),
        None
    );
}

const DECISION: &str = "0190f3c2-0000-4000-8000-0000000000d1";

fn a_decision() -> gruntas_core::lists::Decision {
    use gruntas_core::lists::{Answer, Answerer, Choice, Decision, DecisionOption, DecisionState};
    use gruntas_core::protocol::OriginKind;
    Decision {
        kind: None,
        id: DECISION.into(),
        key: "store".into(),
        project: "github.com/acme/app".into(),
        list: "integration/lists".into(),
        task: None,
        question: "Which store?".into(),
        context: None,
        options: vec![
            DecisionOption {
                id: "a".into(),
                label: "json".into(),
            },
            DecisionOption {
                id: "b".into(),
                label: "sqlite".into(),
            },
        ],
        recommendation: None,
        reversible: true,
        evidence: vec!["art_1".into()],
        blocks: vec!["LD02".into()],
        opened_by: GOD_SESSION.into(),
        opened_at: "2026-11-28T10:00:00Z".into(),
        state: DecisionState::Answered,
        answer: Some(Answer {
            choice: Choice::Option("b".into()),
            by: Answerer {
                role: None,
                user: "usr_1".into(),
                device: "00".repeat(16),
                kind: OriginKind::Person,
                session: None,
                via: Some("chat".into()),
            },
            at: "2026-11-28T10:05:00Z".into(),
            replaced: None,
        }),
        permission: None,
        group: None,
        resolved_at: None,
        asked_again: None,
    }
}

/// LD01 (D6, D12): `lists` and `decide` open on the host as sent, with the
/// wire names the tools and older hosts see.
#[test]
fn ld01_the_lists_and_decide_commands_open_on_the_other_side() {
    use gruntas_core::host_command::{DecideRequest, ListsQuery};
    use gruntas_core::lists::Choice;
    let w = world();
    let c = chain(&w);
    let via = gruntas_core::protocol::Origin {
        via: Some("chat".into()),
        ..agent()
    };
    let commands = [
        HostCommand::Lists(ListsQuery::default()),
        HostCommand::Lists(ListsQuery {
            project: Some("github.com/acme/app".into()),
            key: Some("integration/lists".into()),
            page: Some("tasks:50".into()),
            also: Vec::new(),
        }),
        HostCommand::Decide(DecideRequest {
            decision: DECISION.into(),
            choice: Choice::Option("b".into()),
            origin: agent(),
            approval: None,
        }),
        HostCommand::Decide(DecideRequest {
            decision: DECISION.into(),
            choice: Choice::Text("both, json first".into()),
            origin: via.clone(),
            approval: None,
        }),
    ];
    for command in commands {
        let sealed =
            host_command::seal_command(&command, ID, &w.phone.id(), &w.host.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_command(
                &sealed,
                ID,
                &w.phone.id(),
                &w.host.id(),
                &keys(1),
                &c,
                Remote::Steer
            )
            .unwrap(),
            Ok(command)
        );
    }
    assert_eq!(
        serde_json::to_value(HostCommand::Lists(ListsQuery::default())).unwrap(),
        serde_json::json!({"type": "lists"})
    );
    let wire = serde_json::to_value(HostCommand::Decide(DecideRequest {
        decision: DECISION.into(),
        choice: Choice::Option("b".into()),
        origin: via,
        approval: None,
    }))
    .unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "decide", "decision": DECISION, "choice": {"option": "b"}, "origin": {"kind": "agent", "sessionId": "0190f3c2-0000-7000-8000-0000000000aa", "device": "laptop", "via": "chat"}})
    );
}

/// LD01: what a host takes of `lists` and `decide`: names within bounds and
/// kept as given (no characters cleaning would take out), a decision id, an
/// option a to f or text within 1,000 characters, an answer from an agent
/// naming its session — never a person's, which another device can only
/// claim.
#[test]
fn ld01_lists_and_decide_are_held_to_their_shapes() {
    use gruntas_core::host_command::{DecideRequest, ListsQuery};
    use gruntas_core::lists::Choice;
    use gruntas_core::protocol::OriginKind;
    let w = world();
    let seal = |c: &HostCommand| {
        host_command::seal_command(c, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Steer,
        )
        .unwrap()
    };
    let decide = |decision: &str, choice: Choice, origin| {
        HostCommand::Decide(DecideRequest {
            decision: decision.into(),
            choice,
            origin,
            approval: None,
        })
    };
    let bad = [
        HostCommand::Lists(ListsQuery {
            project: Some("p\u{1b}".into()),
            ..ListsQuery::default()
        }),
        HostCommand::Lists(ListsQuery {
            key: Some("a\u{200b}b".into()),
            ..ListsQuery::default()
        }),
        HostCommand::Lists(ListsQuery {
            key: Some("ab ".into()),
            ..ListsQuery::default()
        }),
        HostCommand::Lists(ListsQuery {
            project: Some("p".into()),
            key: Some("k".repeat(121)),
            page: None,
            also: Vec::new(),
        }),
        HostCommand::Lists(ListsQuery {
            project: Some("p".into()),
            key: Some("k".into()),
            page: Some(String::new()),
            also: Vec::new(),
        }),
        decide("../d", Choice::Option("a".into()), agent()),
        decide(DECISION, Choice::Option("g".into()), agent()),
        decide(DECISION, Choice::Text(" ".into()), agent()),
        decide(DECISION, Choice::Text("é".repeat(1001)), agent()),
        decide(
            DECISION,
            Choice::Option("a".into()),
            gruntas_core::protocol::Origin {
                session_id: None,
                ..agent()
            },
        ),
        decide(
            DECISION,
            Choice::Option("a".into()),
            gruntas_core::protocol::Origin {
                via: Some("v".repeat(65)),
                ..agent()
            },
        ),
        decide(
            DECISION,
            Choice::Option("a".into()),
            gruntas_core::protocol::Origin {
                via: Some("ch\u{202e}at".into()),
                ..agent()
            },
        ),
        decide(
            DECISION,
            Choice::Option("a".into()),
            gruntas_core::protocol::Origin {
                kind: OriginKind::Person,
                session_id: None,
                ..agent()
            },
        ),
    ];
    for c in bad {
        assert!(
            matches!(open(&seal(&c)), Err(HostAnswer::Refused { ref code, .. }) if code == "bad_command"),
            "{c:?}"
        );
    }
    // A thousand characters of text, multibyte, is within bounds, counted
    // as kept: control characters don't count.
    assert!(
        open(&seal(&decide(
            DECISION,
            Choice::Text("é".repeat(1000)),
            agent()
        )))
        .is_ok()
    );
    assert!(
        open(&seal(&decide(
            DECISION,
            Choice::Text(format!("{}\u{7}", "é".repeat(1000))),
            agent()
        )))
        .is_ok()
    );
    // A list by its key alone is looked up in every project.
    assert!(
        open(&seal(&HostCommand::Lists(ListsQuery {
            key: Some("integration/lists".into()),
            ..ListsQuery::default()
        })))
        .is_ok()
    );
}

/// LD01: a machine's lists over the 4 KB answer go in the answer record;
/// a decided answer fits the answer itself.
#[test]
fn ld01_lists_answers_go_in_the_answer_record_when_over_4_kb() {
    use gruntas_core::lists::ListsPage;
    let w = world();
    let c = chain(&w);
    let decided = HostAnswer::Decided(Box::new(a_decision()));
    let (sealed, record) =
        host_command::seal_answer_or_record(&decided, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
            .unwrap();
    assert!(record.is_none());
    assert_eq!(
        host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).unwrap(),
        decided
    );
    let page = HostAnswer::Lists(Box::new(ListsPage {
        at: "2026-11-28T10:06:00Z".into(),
        lists: Vec::new(),
        tasks: None,
        decisions: vec![a_decision(); 20],
        next: None,
    }));
    let (sealed, record) =
        host_command::seal_answer_or_record(&page, ID, &w.host.id(), &w.phone.id(), &keys(1), 1)
            .unwrap();
    assert_eq!(
        host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c).unwrap(),
        HostAnswer::Recorded
    );
    assert_eq!(
        host_command::open_record(
            &record.unwrap(),
            ID,
            &w.host.id(),
            &w.phone.id(),
            &keys(1),
            &c
        )
        .unwrap(),
        page
    );
}

/// LD01: an older peer reads what a newer one sends with the new optional
/// fields — an origin's `via`, a change's `list` — as it read it before,
/// and a newer one reads an older one's without them.
#[test]
fn ld01_older_peers_decode_the_new_optional_fields() {
    use gruntas_core::host_command::{Change, ListChange, ListEvent};
    use gruntas_core::protocol::Origin;
    // The shapes as the release before this one had them.
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct OlderOrigin {
        kind: gruntas_core::protocol::OriginKind,
        session_id: Option<String>,
        device: Option<String>,
    }
    #[derive(serde::Deserialize, Debug)]
    #[serde(rename_all = "camelCase")]
    struct OlderChange {
        session: String,
        summary: Option<String>,
    }
    let via = Origin {
        via: Some("chat".into()),
        ..agent()
    };
    let older: OlderOrigin = serde_json::from_value(serde_json::to_value(&via).unwrap()).unwrap();
    assert_eq!(
        older,
        OlderOrigin {
            kind: via.kind,
            session_id: via.session_id.clone(),
            device: via.device.clone()
        }
    );
    let read: Origin = serde_json::from_value(
        serde_json::json!({"kind": "agent", "sessionId": "s", "device": "laptop"}),
    )
    .unwrap();
    assert_eq!(read.via, None);

    let change = Change {
        session: GOD_SESSION.into(),
        at: "2026-11-28T10:00:00Z".into(),
        state: None,
        summary: None,
        list: Some(ListChange {
            event: ListEvent::DecisionOpened,
            project: "github.com/acme/app".into(),
            key: "integration/lists".into(),
            title: "Lists".into(),
            decision: Some(DECISION.into()),
        }),
        project: Some("github.com/acme/app".into()),
        upgrade: None,
    };
    let older: OlderChange =
        serde_json::from_value(serde_json::to_value(&change).unwrap()).unwrap();
    assert_eq!((older.session.as_str(), older.summary), (GOD_SESSION, None));
    // An event a later build adds reads as `other`, not as an answer that
    // does not read.
    let later: Change = serde_json::from_value(serde_json::json!({"session": GOD_SESSION, "at": "2026-11-28T10:00:00Z", "list": {"event": "listMoved", "project": "p", "key": "k", "title": "t"}})).unwrap();
    assert_eq!(later.list.unwrap().event, ListEvent::Other);
    // A record with a field this build does not know still reads.
    let mut d = serde_json::to_value(a_decision()).unwrap();
    d["answeredInThread"] = serde_json::json!("t-1");
    assert_eq!(
        serde_json::from_value::<gruntas_core::lists::Decision>(d).unwrap(),
        a_decision()
    );
}

/// Auto-upgrade R-AUP-18: a machine's auto-upgrade event is a change of
/// the machine's own (`MACHINE_SESSION`), its words in `summary`. A reader
/// older than it reads the change, the event ignored; an event a later
/// build adds reads as `other`.
#[test]
fn r_aup_18_older_peers_read_a_machines_upgrade_change() {
    use gruntas_core::host_command::{Change, MACHINE_SESSION, UpgradeChange, UpgradeEvent};
    let change = Change {
        session: MACHINE_SESSION.into(),
        at: "2026-12-12T03:10:00Z".into(),
        state: None,
        summary: Some(
            "rolled back from 2026.12.12 to 2026.12.11: it exited within its first 5 minutes"
                .into(),
        ),
        list: None,
        project: None,
        upgrade: Some(UpgradeChange {
            event: UpgradeEvent::RolledBack,
            version: "2026.12.12".into(),
            from: Some("2026.12.11".into()),
            reason: Some("it exited within its first 5 minutes".into()),
        }),
    };
    let wire = serde_json::to_value(&change).unwrap();
    assert_eq!(
        wire["upgrade"],
        serde_json::json!({"event": "rolledBack", "version": "2026.12.12", "from": "2026.12.11", "reason": "it exited within its first 5 minutes"})
    );
    assert_eq!(
        serde_json::from_value::<Change>(wire.clone()).unwrap(),
        change
    );
    // The release before auto-upgrade: its whole `Change`, as it was.
    #[derive(serde::Deserialize, Debug)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct OlderChange {
        session: String,
        at: String,
        state: Option<gruntas_core::status::TaskState>,
        summary: Option<String>,
        list: Option<gruntas_core::host_command::ListChange>,
        project: Option<String>,
    }
    let older: OlderChange = serde_json::from_value(wire).unwrap();
    assert_eq!(
        (older.session.as_str(), older.state, older.list.is_none()),
        ("machine", None, true)
    );
    assert!(older.summary.unwrap().starts_with("rolled back"));
    let answer = HostAnswer::Changes(host_command::ChangesSince {
        since: "2026-12-12T00:00:00Z".into(),
        at: "2026-12-12T03:10:00Z".into(),
        changes: vec![change],
    });
    let read: HostAnswer = serde_json::from_value(serde_json::to_value(&answer).unwrap()).unwrap();
    assert_eq!(read, answer);
    let later: Change = serde_json::from_value(serde_json::json!({"session": "machine", "at": "2026-12-12T03:10:00Z", "upgrade": {"event": "canaried", "version": "2026.12.13"}})).unwrap();
    assert_eq!(later.upgrade.map(|u| u.event), Some(UpgradeEvent::Other));
}

/// LD01 (D11, D12): one list, one task and one decision at their caps, in
/// the widest characters, fit a `lists` page together, and a page filled to
/// its budget fits the answer record once sealed.
#[test]
fn ld01_a_page_at_its_budget_fits_the_answer_record() {
    use gruntas_core::lists::*;
    let w = world();
    let wide = |n: usize| "𝄞".repeat(n);
    let t = ListTask {
        id: wide(MAX_NAME),
        title: wide(MAX_TITLE),
        reference: Some(wide(MAX_NOTE)),
        depends_on: vec![wide(MAX_NAME); MAX_DEPENDS],
        state: ListTaskState::Blocked,
        estimate_minutes: Some(u32::MAX),
        started_at: Some("2026-11-28T10:00:00.123456789Z".into()),
        finished_at: Some("2026-11-28T10:00:00.123456789Z".into()),
        pr: Some(wide(MAX_NAME)),
        note: Some(wide(MAX_NOTE)),
        evidence: vec![format!("art_{}", "x".repeat(60)); MAX_EVIDENCE],
        decision: Some(DECISION.into()),
    };
    let mut d = a_decision();
    (d.key, d.project, d.list, d.question, d.context) = (
        wide(MAX_NAME),
        wide(MAX_NOTE),
        wide(MAX_NAME),
        wide(MAX_QUESTION),
        Some(wide(MAX_CONTEXT)),
    );
    d.options = OPTION_IDS
        .iter()
        .map(|id| DecisionOption {
            id: id.to_string(),
            label: wide(MAX_OPTION),
        })
        .collect();
    d.recommendation = Some(Recommendation {
        option: "a".into(),
        why: wide(MAX_NOTE),
    });
    (d.evidence, d.blocks, d.task) = (
        t.evidence.clone(),
        vec![wide(MAX_NAME); MAX_DEPENDS],
        Some(wide(MAX_NAME)),
    );
    let holder = Holder {
        session: GOD_SESSION.into(),
        started_by: Some(GOD_SESSION.into()),
        since: "2026-11-28T10:00:00Z".into(),
        health: Some(gruntas_core::status::Health::Serving),
        last_activity: Some("2026-11-28T10:00:00Z".into()),
    };
    let summary = ListSummary {
        project: wide(MAX_NOTE),
        key: wide(MAX_NAME),
        title: wide(MAX_TITLE),
        reference: Some(wide(MAX_NOTE)),
        state: ListState::Waiting,
        holder,
        pr: Some(wide(MAX_NAME)),
        counts: ListCounts::default(),
        open_decisions: 9,
        updated_at: "2026-11-28T10:00:00Z".into(),
        finished_at: None,
    };
    let one = ListsPage {
        at: "2026-11-28T10:00:00Z".into(),
        lists: vec![summary.clone()],
        tasks: Some(TaskPage {
            project: wide(MAX_NOTE),
            key: wide(MAX_NAME),
            from: 0,
            total: 200,
            tasks: vec![t.clone()],
        }),
        decisions: vec![d.clone()],
        next: Some("x".repeat(host_command::MAX_CURSOR)),
    };
    let size = |p: &ListsPage| {
        serde_json::to_vec(&HostAnswer::Lists(Box::new(p.clone())))
            .unwrap()
            .len()
    };
    assert!(
        size(&one) <= PAGE_BUDGET,
        "one of each is {} bytes",
        size(&one)
    );
    // Filled to the budget, sealed, within the record.
    let mut full = one.clone();
    while size(&full) + serde_json::to_vec(&t).unwrap().len() < PAGE_BUDGET {
        full.tasks.as_mut().unwrap().tasks.push(t.clone());
    }
    let sealed = host_command::seal_record(
        &HostAnswer::Lists(Box::new(full)),
        ID,
        &w.host.id(),
        &w.phone.id(),
        &keys(1),
        1,
    )
    .unwrap();
    assert!(
        sealed.len() <= host_command::MAX_RECORD,
        "{} bytes sealed",
        sealed.len()
    );
}

/// LD01 (D11): untrusted text loses its control characters and the
/// characters that reorder or hide text on a terminal.
#[test]
fn ld01_untrusted_text_is_cleaned() {
    use gruntas_core::lists::{Choice, DecisionOption, capped, clean};
    assert_eq!(clean("  a\tb\nc\u{1b}[2J\u{7}  "), "a b c[2J");
    assert_eq!(
        clean("pay \u{202e}gnp.exe\u{202c} now\u{200b}\u{2066}!\u{2069}\u{feff}"),
        "pay gnp.exe now!"
    );
    // Tag characters (hidden text an LLM reads), soft hyphens and the other
    // format characters go; the line and paragraph separators are spaces.
    assert_eq!(
        clean(
            "ok\u{e0001}\u{e0069}\u{e0067}\u{e007f}\u{ad}\u{180e}\u{fff9}\u{1d173}\u{206a}\u{2028}go\u{2029}on\u{85}now"
        ),
        "ok go on now"
    );
    assert_eq!(
        capped("the title", &"é".repeat(121), 120)
            .unwrap_err()
            .to_string(),
        "the title (121 characters) is over its cap of 120"
    );
    let options = [
        DecisionOption {
            id: "a".into(),
            label: "x".into(),
        },
        DecisionOption {
            id: "b".into(),
            label: "y".into(),
        },
    ];
    assert_eq!(
        Choice::Option("b".into()).cleaned(&options).unwrap(),
        Choice::Option("b".into())
    );
    assert_eq!(
        Choice::Option("c".into())
            .cleaned(&options)
            .unwrap_err()
            .code(),
        "bad_arguments"
    );
    assert_eq!(
        Choice::Text(" yes,\u{1b} json ".into())
            .cleaned(&options)
            .unwrap(),
        Choice::Text("yes, json".into())
    );
    assert_eq!(
        Choice::Text("x".repeat(1001))
            .cleaned(&options)
            .unwrap_err()
            .code(),
        "over_cap"
    );
    assert_eq!(
        Choice::Text("\u{7}".into())
            .cleaned(&options)
            .unwrap_err()
            .code(),
        "bad_arguments"
    );
}

/// BC07, TG02 (browser-device spec, D9; Telegram spec, D10): a host takes
/// from a browser what its `remote` level takes, from the shared corpus:
/// each command at its level and every level above, refused
/// `remote_too_low` below it naming the level and the command that raises
/// it, and a command no level takes refused `not_for_browser` at every
/// level. A command type the corpus does not classify fails here, so a
/// command added later is decided on purpose. Machines are never refused
/// for being a browser.
#[test]
fn tg02_a_host_takes_from_a_browser_what_its_remote_level_takes() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/browser_host_commands.json")).unwrap();
    let from = K::device(2, "browser").id();
    for case in corpus["cases"].as_array().unwrap() {
        let name = case["type"].as_str().unwrap();
        let wire = case["command"].clone();
        let needed = case["remote"].as_str().map(|r| Remote::parse(r).unwrap());
        assert_eq!(
            Remote::needed(name),
            needed,
            "{name}: the corpus and the host agree"
        );
        for level in Remote::ALL {
            let at = Some(host_command::Browser {
                remote: level,
                machine: "studio",
            });
            let got = host_command::admit(wire.clone(), &from, at);
            match needed {
                Some(n) if n <= level => {
                    got.unwrap_or_else(|a| {
                        panic!("{name} from a browser at {}: {a:?}", level.name())
                    });
                }
                Some(n) => assert_eq!(
                    got,
                    Err(HostAnswer::refused(
                        "remote_too_low",
                        format!(
                            "studio doesn't take this from a phone. On studio, run gruntas remote {}.",
                            n.name()
                        )
                    )),
                    "{name} at {}",
                    level.name()
                ),
                None => assert_eq!(
                    got,
                    Err(HostAnswer::refused(
                        "not_for_browser",
                        format!(
                            "a browser may send only ping, lower, lists, decide, ring, showDecision, message, interrupt, continue, assistantRequest, read, changes, ledger, not {name:?}"
                        )
                    )),
                    "{name} at {}",
                    level.name()
                ),
            }
        }
        // Never refused for being a browser's when it is not one.
        if let Err(HostAnswer::Refused { code, .. }) = host_command::admit(wire, &from, None) {
            assert!(
                code != host_command::refusal::NOT_FOR_BROWSER
                    && code != host_command::refusal::REMOTE_TOO_LOW,
                "{name}: {code}"
            );
        }
    }
}

/// TG02 (D10): the default is steer, which takes what a browser took
/// before the setting: ping, lists, decide, message and interrupt, and
/// `lower`, taken at every level; and since the chat (chat-first spec,
/// D6, TC01), a request to the assistant; and a decision's card shown
/// again in the person's own chat (D8), which answers nothing; and since
/// the central store, `continue` (a take from the synced log, central
/// state D18).
#[test]
fn tg02_the_default_is_steer_and_takes_what_a_browser_took_before() {
    assert_eq!(Remote::default(), Remote::Steer);
    assert_eq!(
        Remote::Steer.commands(),
        [
            "ping",
            "lower",
            "lists",
            "decide",
            "ring",
            "showDecision",
            "message",
            "interrupt",
            "continue",
            "assistantRequest"
        ]
    );
    assert_eq!(Remote::Off.commands(), ["ping", "lower"]);
}

/// TG02 (D10, D11): a `lower` names one of the four settings and one of
/// its values; `narrows` takes a value no wider than the current one.
#[test]
fn tg02_lower_names_a_setting_and_one_of_its_values() {
    let from = K::device(2, "browser").id();
    let at = Some(host_command::Browser {
        remote: Remote::Off,
        machine: "studio",
    });
    for (setting, value) in [
        ("remote", "answer"),
        ("steer", "children"),
        ("decide", "attended"),
        ("permissions", "deny"),
    ] {
        let c = host_command::admit(
            serde_json::json!({"type": "lower", "setting": setting, "value": value}),
            &from,
            at,
        )
        .unwrap();
        assert!(
            matches!(c, HostCommand::Lower { value: ref v, .. } if v == value),
            "{c:?}"
        );
    }
    for bad in [
        serde_json::json!({"type": "lower", "setting": "remote", "value": "any"}),
        serde_json::json!({"type": "lower", "setting": "rollover", "value": "off"}),
        serde_json::json!({"type": "lower", "setting": "steer"}),
    ] {
        assert!(
            matches!(host_command::admit(bad.clone(), &from, at), Err(HostAnswer::Refused { code, .. }) if code == "bad_command"),
            "{bad}"
        );
    }
    assert!(
        Lowered::Remote.narrows("off", "full")
            && Lowered::Remote.narrows("steer", "steer")
            && !Lowered::Remote.narrows("full", "steer")
    );
    assert!(
        Lowered::Steer.narrows("children", "any") && !Lowered::Decide.narrows("any", "attended")
    );
    assert!(
        Lowered::Permissions.narrows("deny", "allow")
            && !Lowered::Permissions.narrows("allow", "off")
    );
    // A current value it does not know is taken as the narrowest.
    assert!(
        Lowered::Remote.narrows("off", "everything")
            && !Lowered::Remote.narrows("answer", "everything")
    );
    assert_eq!(
        Lowered::Permissions.key(),
        "permissionPrompts",
        "never Claude Code's permissions object"
    );
}

/// TG02 (D10): whether a sender is a browser is its kind on the verified
/// list, and a refusal names the host by its name there; a machine is
/// never held to `remote`, whatever the command says of itself.
#[test]
fn tg02_open_command_judges_a_browser_by_its_kind_on_the_list() {
    let w = World {
        tablet: K {
            kind: Kind::Browser,
            ..K::device(3, "Telegram on iPhone")
        },
        ..world()
    };
    let c = chain(&w);
    let read = HostCommand::Read {
        session: GOD_SESSION.into(),
        page: None,
    };
    let open = |from: &K, remote: Remote| {
        let sealed =
            host_command::seal_command(&read, ID, &from.id(), &w.host.id(), &keys(1), 1).unwrap();
        host_command::open_command(&sealed, ID, &from.id(), &w.host.id(), &keys(1), &c, remote)
            .unwrap()
    };
    assert_eq!(
        open(&w.tablet, Remote::Steer),
        Err(HostAnswer::refused(
            "remote_too_low",
            "host doesn't take this from a phone. On host, run gruntas remote full."
        ))
    );
    assert_eq!(open(&w.tablet, Remote::Full), Ok(read.clone()));
    assert_eq!(
        open(&w.phone, Remote::Off),
        Ok(read.clone()),
        "a machine is never held to remote"
    );
}

/// BC07: every command type a host knows is classified in the corpus.
#[test]
fn bc07_every_command_the_host_knows_is_classified() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/browser_host_commands.json")).unwrap();
    let classified: Vec<&str> = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["type"].as_str().unwrap())
        .collect();
    // The command types are the tags of the schema's top-level variants;
    // a nested enum's tags (a repository read's, a basis's) are not commands.
    let schema = serde_json::to_value(schemars::schema_for!(HostCommand)).unwrap();
    let known: std::collections::BTreeSet<&str> = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v["properties"]["type"]["const"]
                .as_str()
                .expect("each variant is tagged")
        })
        .collect();
    // `continue` is a `take` from the synced log, classified on its own.
    let classified: std::collections::BTreeSet<&str> = classified
        .into_iter()
        .filter(|t| *t != "someFutureCommand" && *t != "continue")
        .collect();
    if let Some(t) = classified.difference(&known).next() {
        panic!("{t} is no command the host knows");
    }
    assert_eq!(
        known, classified,
        "a command type was added to HostCommand: classify it in browser_host_commands.json"
    );
}

/// BC07: a browser's steer and answer are the person's own, which it sends
/// as a person and never as an agent; every other device sends an agent's.
#[test]
fn bc07_a_browsers_steers_carry_the_person_and_other_devices_the_agent() {
    let from = K::device(2, "browser").id();
    let sess = "0190f3c2-0000-7000-8000-0000000000aa";
    let person = serde_json::json!({"kind": "person"});
    let agent = serde_json::json!({"kind": "agent", "sessionId": sess});
    let msg = |o: &serde_json::Value| serde_json::json!({"type": "message", "session": sess, "text": "go", "origin": o});
    let int = |o: &serde_json::Value| serde_json::json!({"type": "interrupt", "session": sess, "origin": o});
    let dec = |o: &serde_json::Value| serde_json::json!({"type": "decide", "decision": "0190f3c2-0000-4000-8000-0000000000d1", "choice": {"text": "yes"}, "origin": o});
    let makes: [&dyn Fn(&serde_json::Value) -> serde_json::Value; 3] = [&msg, &int, &dec];
    for make in makes {
        assert!(
            host_command::admit(
                make(&person),
                &from,
                Some(host_command::Browser {
                    remote: Remote::Steer,
                    machine: "studio"
                })
            )
            .is_ok()
        );
        assert!(
            host_command::admit(
                make(&agent),
                &from,
                Some(host_command::Browser {
                    remote: Remote::Steer,
                    machine: "studio"
                })
            )
            .is_err(),
            "an agent's origin from a browser"
        );
        assert!(host_command::admit(make(&agent), &from, None).is_ok());
        assert!(
            host_command::admit(make(&person), &from, None).is_err(),
            "a person's origin from another device"
        );
    }
    let named = serde_json::json!({"kind": "person", "sessionId": sess});
    assert!(
        host_command::admit(
            dec(&named),
            &from,
            Some(host_command::Browser {
                remote: Remote::Steer,
                machine: "studio"
            })
        )
        .is_err(),
        "a browser's answer names no session"
    );
}

fn the_assistant() -> gruntas_core::protocol::Origin {
    gruntas_core::protocol::Origin {
        role: Some(gruntas_core::protocol::OriginRole::Assistant),
        session_id: None,
        device: None,
        ..agent()
    }
}

fn assistant_commands() -> Vec<HostCommand> {
    use gruntas_core::assistant::Step;
    use gruntas_core::assistant::basis::{Basis, Cites};
    use gruntas_core::host_command::{
        AssistantAsk, LedgerQuery, PlanStepRequest, RepoRead, RepoReadRequest, RuleAnswerRequest,
    };
    let step = Step::Message {
        machine: "00".repeat(16),
        session: GOD_SESSION.into(),
        text: "Ship billing first.".into(),
    };
    vec![
        HostCommand::RepoRead(RepoReadRequest {
            project: "github.com/acme/app".into(),
            list: "integration/billing".into(),
            read: RepoRead::File {
                path: "src/lib.rs".into(),
            },
        }),
        HostCommand::RepoRead(RepoReadRequest {
            project: "github.com/acme/app".into(),
            list: "integration/billing".into(),
            read: RepoRead::Diff {
                revisions: Some("main..HEAD".into()),
                paths: vec!["src".into()],
            },
        }),
        HostCommand::Ledger(LedgerQuery::default()),
        HostCommand::PlanStep(PlanStepRequest {
            step,
            origin: the_assistant(),
            basis: Basis {
                epoch: 3,
                cites: Cites::Step {
                    plan: "plan-1".into(),
                    index: 0,
                },
            },
        }),
        HostCommand::RuleAnswer(RuleAnswerRequest {
            decision: DECISION.into(),
            choice: gruntas_core::lists::Choice::Option("a".into()),
            origin: the_assistant(),
            basis: Basis {
                epoch: 3,
                cites: Cites::Rule {
                    rule: "rule-1".into(),
                },
            },
        }),
        HostCommand::AssistantRequest(AssistantAsk {
            text: "brief me".into(),
            origin: agent(),
        }),
    ]
}

/// AS01: the assistant's five commands open on the other side as sent,
/// under the wire names an older host refuses as unknown, which the asking
/// side says as "that machine needs updating".
#[test]
fn as01_the_assistants_commands_open_and_older_hosts_refuse_them() {
    let w = world();
    let c = chain(&w);
    let mut types = std::collections::BTreeSet::new();
    for command in assistant_commands() {
        types.insert(
            serde_json::to_value(&command).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string(),
        );
        let sealed =
            host_command::seal_command(&command, ID, &w.phone.id(), &w.host.id(), &keys(1), 1)
                .unwrap();
        assert_eq!(
            host_command::open_command(
                &sealed,
                ID,
                &w.phone.id(),
                &w.host.id(),
                &keys(1),
                &c,
                Remote::Steer
            )
            .unwrap(),
            Ok(command)
        );
    }
    assert_eq!(
        types,
        host_command::ASSISTANT_COMMANDS
            .iter()
            .map(|t| t.to_string())
            .collect()
    );
    // The commands the host before them knew: each of the new ones is
    // unknown there, refused as it refuses any it does not know.
    let older = [
        "start",
        "take",
        "run",
        "ping",
        "read",
        "changes",
        "message",
        "interrupt",
        "lists",
        "decide",
    ];
    assert!(
        host_command::ASSISTANT_COMMANDS
            .iter()
            .all(|t| !older.contains(t))
    );
    let unknown = {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::HostCommand,
            &host_command::binding(ID, &w.phone.id(), &w.host.id()),
            br#"{"type":"assistantMove"}"#,
        )
        .unwrap();
        host_command::open_command(
            &sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &c,
            Remote::Steer,
        )
        .unwrap()
        .unwrap_err()
    };
    assert!(unknown.needs_updating());
    assert!(
        unknown
            .refusal_line("studio")
            .unwrap()
            .starts_with("studio: that machine needs updating")
    );
    let wire = serde_json::to_value(&assistant_commands()[4]).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "ruleAnswer", "decision": DECISION, "choice": {"option": "a"}, "origin": {"kind": "agent", "role": "assistant"}, "basis": {"epoch": 3, "cites": {"type": "rule", "rule": "rule-1"}}})
    );
}

/// AS01: what a host takes of the assistant's commands as they open: a
/// plan step or a rule answer from the assistant's role only, each citing
/// its own kind of basis, a rule answering with an option, a step within
/// its bounds, a repository read's names and paths printable and bounded.
#[test]
fn as01_the_assistants_commands_are_held_to_their_shapes() {
    use gruntas_core::assistant::basis::Cites;
    use gruntas_core::host_command::{RepoRead, RepoReadRequest};
    let w = world();
    let seal = |c: &HostCommand| {
        host_command::seal_command(c, ID, &w.phone.id(), &w.host.id(), &keys(1), 1).unwrap()
    };
    let open = |sealed: &[u8]| {
        host_command::open_command(
            sealed,
            ID,
            &w.phone.id(),
            &w.host.id(),
            &keys(1),
            &chain(&w),
            Remote::Steer,
        )
        .unwrap()
    };
    let all = assistant_commands();
    let (HostCommand::PlanStep(step), HostCommand::RuleAnswer(rule)) =
        (all[3].clone(), all[4].clone())
    else {
        unreachable!()
    };
    let mut bad = Vec::new();
    bad.push(HostCommand::PlanStep(
        gruntas_core::host_command::PlanStepRequest {
            origin: agent(),
            ..step.clone()
        },
    ));
    bad.push(HostCommand::PlanStep(
        gruntas_core::host_command::PlanStepRequest {
            basis: rule.basis.clone(),
            ..step.clone()
        },
    ));
    let long = gruntas_core::assistant::Step::Message {
        machine: "m".into(),
        session: GOD_SESSION.into(),
        text: "x".repeat(2001),
    };
    bad.push(HostCommand::PlanStep(
        gruntas_core::host_command::PlanStepRequest {
            step: long,
            ..step.clone()
        },
    ));
    // An origin naming a session, attendance or relay of its own: none of
    // it is in the step's hash or the rule.
    let mut via = step.clone();
    via.origin.via = Some("0190f3c2-0000-7000-8000-0000000000b1".into());
    bad.push(HostCommand::PlanStep(via));
    let mut session = rule.clone();
    session.origin.session_id = Some("0190f3c2-0000-7000-8000-0000000000b1".into());
    bad.push(HostCommand::RuleAnswer(session));
    bad.push(HostCommand::RuleAnswer(
        gruntas_core::host_command::RuleAnswerRequest {
            origin: agent(),
            ..rule.clone()
        },
    ));
    bad.push(HostCommand::RuleAnswer(
        gruntas_core::host_command::RuleAnswerRequest {
            basis: step.basis.clone(),
            ..rule.clone()
        },
    ));
    bad.push(HostCommand::RuleAnswer(
        gruntas_core::host_command::RuleAnswerRequest {
            choice: gruntas_core::lists::Choice::Text("merge".into()),
            ..rule.clone()
        },
    ));
    bad.push(HostCommand::RuleAnswer(
        gruntas_core::host_command::RuleAnswerRequest {
            decision: "../d".into(),
            ..rule.clone()
        },
    ));
    let mut cited = rule.clone();
    cited.basis.cites = Cites::Rule {
        rule: "r\u{1b}".into(),
    };
    bad.push(HostCommand::RuleAnswer(cited));
    let read = |read| {
        HostCommand::RepoRead(RepoReadRequest {
            project: "github.com/acme/app".into(),
            list: "integration/billing".into(),
            read,
        })
    };
    bad.push(read(RepoRead::File {
        path: String::new(),
    }));
    bad.push(read(RepoRead::File {
        path: "a\nb".into(),
    }));
    bad.push(read(RepoRead::Log {
        revisions: None,
        paths: vec!["p".into(); 33],
    }));
    bad.push(read(RepoRead::Diff {
        revisions: Some("r".repeat(1025)),
        paths: Vec::new(),
    }));
    bad.push(HostCommand::AssistantRequest(
        gruntas_core::host_command::AssistantAsk {
            text: " ".into(),
            origin: agent(),
        },
    ));
    // An agent's own steer, answer or request labelled as the assistant's.
    bad.push(HostCommand::AssistantRequest(
        gruntas_core::host_command::AssistantAsk {
            text: "brief me".into(),
            origin: the_assistant(),
        },
    ));
    bad.push(HostCommand::Message {
        session: GOD_SESSION.into(),
        text: "go".into(),
        origin: gruntas_core::protocol::Origin {
            role: Some(gruntas_core::protocol::OriginRole::Assistant),
            ..agent()
        },
    });
    bad.push(HostCommand::Interrupt {
        session: GOD_SESSION.into(),
        origin: gruntas_core::protocol::Origin {
            role: Some(gruntas_core::protocol::OriginRole::Assistant),
            ..agent()
        },
    });
    bad.push(HostCommand::Take {
        session_id: GOD_SESSION.into(),
        cwd: "/w".into(),
        origin: Some(gruntas_core::protocol::Origin {
            role: Some(gruntas_core::protocol::OriginRole::Assistant),
            ..agent()
        }),
        from_log: None,
    });
    bad.push(HostCommand::Ledger(
        gruntas_core::host_command::LedgerQuery {
            page: Some(String::new()),
        },
    ));
    for c in bad {
        assert!(
            matches!(open(&seal(&c)), Err(HostAnswer::Refused { ref code, .. }) if code == "bad_command"),
            "{c:?}"
        );
    }
}

/// AS01: the assistant's answers seal as any answer does, the ledger's
/// over 4 KB through the answer record.
#[test]
fn as01_the_assistants_answers_go_through_the_answer_record_when_over_4_kb() {
    use gruntas_core::assistant::LedgerEntry;
    use gruntas_core::host_command::{AssistantReply, LedgerPage, RepoText};
    let w = world();
    let c = chain(&w);
    let entry = LedgerEntry {
        seq: 0,
        at: "2026-11-29T09:00:00Z".into(),
        run: "run-1".into(),
        tool: "assistant_answer".into(),
        summary: "decision d1: a".into(),
        outcome: "ok".into(),
        why: Some("w".repeat(300)),
        prev: None,
    };
    for answer in [
        HostAnswer::Repository(RepoText {
            text: "fn main() {}".into(),
        }),
        HostAnswer::Reply(Box::new(AssistantReply {
            text: "Plan plan-1: gruntas ok plan-1".into(),
            plan: Some("plan-1".into()),
            brief: None,
        })),
        HostAnswer::Ledger(Box::new(LedgerPage {
            entries: vec![entry; 30],
            next: Some("30".into()),
        })),
    ] {
        let (sealed, record) = host_command::seal_answer_or_record(
            &answer,
            ID,
            &w.host.id(),
            &w.phone.id(),
            &keys(1),
            1,
        )
        .unwrap();
        match record {
            None => assert_eq!(
                host_command::open_answer(&sealed, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                    .unwrap(),
                answer
            ),
            Some(r) => assert_eq!(
                host_command::open_record(&r, ID, &w.host.id(), &w.phone.id(), &keys(1), &c)
                    .unwrap(),
                answer
            ),
        }
    }
}

/// TC06 (the chat-first Telegram spec, D14): a plan step or a rule answer
/// may cite the chat message Gruntas carries out, as the assistant's: a
/// message or an interrupt, never new work, and a message id Telegram
/// gives. A browser never sends either.
#[test]
fn tc06_a_step_or_an_answer_on_the_chats_word_opens_as_the_assistants() {
    let from = K::device(2, "studio").id();
    let assistant = serde_json::json!({"kind": "agent", "role": "assistant"});
    let chat = |m: i64| serde_json::json!({"epoch": 3, "cites": {"type": "chat", "message": m}});
    let machine = "00".repeat(16);
    let step = |s: serde_json::Value, m: i64| serde_json::json!({"type": "planStep", "step": s, "origin": assistant, "basis": chat(m)});
    let message = serde_json::json!({"type": "message", "machine": machine, "session": GOD_SESSION, "text": "use Stripe"});
    let interrupt =
        serde_json::json!({"type": "interrupt", "machine": machine, "session": GOD_SESSION});
    let delegate = serde_json::json!({"type": "delegate", "machine": machine, "repository": "github.com/acme/app", "directory": "/src/app", "harness": "claude", "account": "claude:work", "model": "sonnet", "text": "go"});
    let answer = |m: i64| serde_json::json!({"type": "ruleAnswer", "decision": DECISION, "choice": {"option": "a"}, "origin": assistant, "basis": chat(m)});
    for ok in [
        step(message.clone(), 812),
        step(interrupt, 812),
        answer(812),
    ] {
        assert!(host_command::admit(ok.clone(), &from, None).is_ok(), "{ok}");
        assert!(
            host_command::admit(
                ok,
                &from,
                Some(host_command::Browser {
                    remote: Remote::Full,
                    machine: "studio"
                })
            )
            .is_err(),
            "never a browser's"
        );
    }
    let refused = |c: serde_json::Value| match host_command::admit(c, &from, None) {
        Err(HostAnswer::Refused { message, .. }) => message,
        other => panic!("refused: {other:?}"),
    };
    assert!(refused(step(delegate, 812)).contains("delegated only by a plan the person approved"));
    assert!(refused(step(message.clone(), 0)).contains("not one Telegram gives"));
    assert!(refused(answer(-1)).contains("not one Telegram gives"));
    // The person's own origin is the target's to give, never the command's.
    let person = serde_json::json!({"type": "planStep", "step": message, "origin": {"kind": "person", "via": "telegram"}, "basis": chat(812)});
    assert!(refused(person).contains("role assistant"));
}

/// FL23: a `wake` names a hardware address and a subnet as they are
/// announced, and nothing else: no address to send to, and none a host
/// would send a packet toward but its own subnet's broadcast. A browser
/// device never sends one, and a host older than it says so.
#[test]
fn fl23_a_wake_names_an_address_and_a_subnet_and_no_browser_sends_it() {
    let from = K::device(2, "laptop").id();
    let wake =
        |mac: &str, subnet: &str| serde_json::json!({"type": "wake", "mac": mac, "subnet": subnet});
    let ok = host_command::admit(wake("aa:bb:cc:00:11:22", "192.168.1.0/24"), &from, None).unwrap();
    assert_eq!(
        ok,
        HostCommand::Wake {
            mac: "aa:bb:cc:00:11:22".into(),
            subnet: "192.168.1.0/24".into()
        }
    );
    for (mac, subnet) in [
        ("nope", "192.168.1.0/24"),
        ("aa:bb:cc:00:11:22", "192.168.1.7/24"),
        ("aa:bb:cc:00:11:22", "255.255.255.255/32"),
        ("aa:bb:cc:00:11:22", "8.8.8.8"),
        ("ff:ff:ff:ff:ff:ff", "192.168.1.0/24"),
    ] {
        assert!(
            matches!(host_command::admit(wake(mac, subnet), &from, None), Err(HostAnswer::Refused { code, .. }) if code == "bad_command"),
            "{mac} {subnet}"
        );
    }
    // A field the command does not have is ignored, never an address to send to.
    let mut extra = wake("aa:bb:cc:00:11:22", "192.168.1.0/24");
    extra["to"] = serde_json::json!("203.0.113.9");
    assert_eq!(host_command::admit(extra, &from, None).unwrap(), ok);
    let at = Some(host_command::Browser {
        remote: Remote::Full,
        machine: "studio",
    });
    assert!(
        matches!(host_command::admit(wake("aa:bb:cc:00:11:22", "192.168.1.0/24"), &from, at), Err(HostAnswer::Refused { code, .. }) if code == "not_for_browser")
    );
    assert_eq!(Remote::needed("wake"), None);
    // The answer and the command round-trip as the wire has them.
    assert_eq!(
        serde_json::to_value(HostAnswer::Woke {
            subnet: "192.168.1.0/24".into()
        })
        .unwrap(),
        serde_json::json!({"type": "woke", "subnet": "192.168.1.0/24"})
    );
    assert_eq!(
        serde_json::to_value(&ok).unwrap(),
        wake("aa:bb:cc:00:11:22", "192.168.1.0/24")
    );
}
