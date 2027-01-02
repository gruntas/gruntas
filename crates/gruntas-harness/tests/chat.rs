//! The chat on the daemons (the chat-first Telegram spec): rings that carry
//! their content and buttons, replies and presses answering decisions and
//! messaging sessions, follow-ups, Gruntas answering and acting on what the
//! person writes. Each test is a later ticket's acceptance criterion, landed
//! ignored by TC01 and named with its ticket (`tcNN_`), for that ticket to
//! fill in and un-ignore. They build on `gruntas_client::chat`: the wire
//! shapes (`ChatUpdate`, `ChatSend`, `AssistantFlag`), `ChatUpdate::act`
//! (what an update asks, D2), `ChatAct::admit` (the `remote` and
//! reversibility check, D3, D6, D16) and `assistant::basis::Cites::Chat`
//! (D14). The relay's (TC02) are in web/ring/src/relay.test.ts, the Mini
//! App's (TC07) in web/keys/test/e2e.test.mjs.

#[path = "common/scratch.rs"]
mod scratch;

// TC03 — Ring with the question and its options, answer by a tap or a reply.

mod tc03_support {
    use gruntas_client::chat::{ChatInput, ChatItem, ChatSend, ChatUpdate};
    use gruntas_client::e2e::DeviceId;
    use gruntas_client::lists::NewDecision;
    use gruntas_client::ring::Class;
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::chat::Machine;
    use gruntas_harness::sync::rings::{self, Item, Ringer, Unsent};
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    pub const PROJECT: &str = "github.com/acme/storefront";
    const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000000a1";
    pub const D1: &str = "0190f3c2-0000-4000-8000-0000000000d1";
    pub const D2: &str = "0190f3c2-0000-4000-8000-0000000000d2";
    const UPDATE: &str = "0190f3c2-0000-4000-8000-0000000000e1";

    /// The registry as a test sees it: every message the machine asked it to send.
    #[derive(Default)]
    pub struct Registry(pub RefCell<Vec<ChatSend>>);

    impl Ringer for Registry {
        fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), Unsent> {
            Ok(())
        }
        fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
            self.0.borrow_mut().push(m.clone());
            Ok(())
        }
    }

    /// A home whose daemon owns the list `train`, held by `HOLDER`, with
    /// decision D1 (reversible) and D2 (not marked), both asking which store.
    /// `remote` is the machine's setting.
    pub fn home(name: &str, remote: &str) -> (PathBuf, PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("gruntas-tc03-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (sessions, dir) = (home.join("sessions"), home.join("daemon"));
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            home.join("config.json"),
            format!(r#"{{"remote":"{remote}"}}"#),
        )
        .unwrap();
        let now = jiff::Timestamp::now();
        let ask = |key: &str, reversible: bool| NewDecision {
            key: key.into(),
            question: "Which payment provider?".into(),
            options: vec!["Stripe".into(), "Adyen".into()],
            reversible,
            ..NewDecision::default()
        };
        Store::update(&dir, now, |s| {
            s.put(
                PROJECT,
                "train",
                Claim {
                    title: "Train".into(),
                    holder: HOLDER.into(),
                    ..Claim::default()
                },
                now,
            )?;
            s.ask(PROJECT, "train", ask("one", true), HOLDER, now, || {
                D1.into()
            })?;
            s.ask(PROJECT, "train", ask("two", false), HOLDER, now, || {
                D2.into()
            })
            .map(|_| ())
        })
        .unwrap()
        .unwrap();
        (home, sessions, dir)
    }

    pub fn decision(dir: &Path, id: &str) -> gruntas_client::lists::Decision {
        Store::read(dir, jiff::Timestamp::now())
            .unwrap()
            .decision(id)
            .unwrap()
            .clone()
    }

    pub fn update(input: ChatInput) -> ChatUpdate {
        ChatUpdate {
            id: UPDATE.into(),
            at: "2026-12-06T10:00:00Z".into(),
            input,
        }
    }

    /// The ring for decision `id` queued and sent: its messages.
    pub fn rung(dir: &Path, registry: &Registry, id: &str) -> Vec<ChatSend> {
        let now = jiff::Timestamp::now();
        let d = decision(dir, id);
        rings::ring_saying(
            dir,
            Class::Decision,
            1,
            Item::Decision {
                decision: id.into(),
                project: PROJECT.into(),
                list: "train".into(),
            },
            &format!("decision:{id}"),
            now,
            Some(gruntas_harness::sync::chat::decision(&d)),
        )
        .unwrap();
        rings::flush(dir, registry, "studio", &DeviceId([7; 16]), now).unwrap();
        registry.0.borrow_mut().drain(..).collect()
    }

    pub fn machine<'a>(dir: &'a Path, sessions: &'a Path, device: &'a DeviceId) -> Machine<'a> {
        Machine {
            dir,
            sessions,
            name: "studio",
            user: "usr_person",
            device,
        }
    }

    pub fn press(to: i64, option: &str, id: &str) -> ChatUpdate {
        update(ChatInput::Button {
            to,
            reference: format!("option:{option}"),
            item: ChatItem::Decision {
                decision: id.into(),
            },
        })
    }
}

use gruntas_client::chat::{self, Button, ChatInput, ChatItem, ChatSend};
use gruntas_client::e2e::DeviceId;
use gruntas_client::lists::{Choice, DecisionState};
use gruntas_client::ring::Class;
use gruntas_harness::sync::chat::{Handled, handle};
use tc03_support::*;

#[test]
fn tc03_a_tapped_option_answers_a_reversible_decision_and_the_ring_shows_the_answer() {
    let (_home, sessions, dir) = home("tap", "steer");
    let registry = Registry::default();
    let sent = rung(&dir, &registry, D1);
    let [
        ChatSend::Message {
            id,
            label,
            text,
            buttons,
            item,
            ring,
            ..
        },
    ] = sent.as_slice()
    else {
        panic!("{sent:?}")
    };
    assert_eq!(
        label.as_ref().unwrap().line(),
        "studio · storefront · Decision"
    );
    assert_eq!(text, "**Which payment provider?**");
    assert_eq!(
        buttons
            .iter()
            .map(|b| matches!(b, Button::Press { .. }))
            .collect::<Vec<_>>(),
        [true, true]
    );
    assert_eq!(
        (item, ring),
        (
            &Some(ChatItem::Decision {
                decision: D1.into()
            }),
            &Some(Class::Decision)
        )
    );

    let me = DeviceId([7; 16]);
    assert_eq!(
        handle(
            &machine(&dir, &sessions, &me),
            &press(41, "a", D1),
            &registry,
            jiff::Timestamp::now()
        ),
        Handled::Done
    );
    let d = decision(&dir, D1);
    assert_eq!(d.state, DecisionState::Answered);
    let answer = d.answer.unwrap();
    assert_eq!(
        (answer.choice, answer.by.via.as_deref()),
        (Choice::Option("a".into()), Some("telegram"))
    );
    let edits = registry.0.borrow();
    let [
        ChatSend::Edit {
            of, text, buttons, ..
        },
    ] = edits.as_slice()
    else {
        panic!("{edits:?}")
    };
    assert_eq!(
        (of.as_str(), text.as_str(), buttons.len()),
        (id.as_str(), "Answered: Stripe.", 0)
    );
    drop(edits);

    // A second tap on the same ring is said in words, and changes nothing.
    registry.0.borrow_mut().clear();
    assert_eq!(
        handle(
            &machine(&dir, &sessions, &me),
            &press(41, "b", D1),
            &registry,
            jiff::Timestamp::now()
        ),
        Handled::Done
    );
    assert!(
        matches!(registry.0.borrow().as_slice(), [ChatSend::Message { text, .. }] if text == "This was already answered.")
    );
    assert_eq!(
        decision(&dir, D1).answer.unwrap().choice,
        Choice::Option("a".into())
    );
}

/// A ring still waiting (the registry hasn't taken it yet) when its
/// decision is answered by a tap in the chat never goes out with live
/// buttons: the tap's edit says the answer, and the next flush sends nothing
/// for it. That holds for a rule's answer's ring the tap overrides too,
/// which only `handle` withdraws.
#[test]
fn tc03_a_ring_still_waiting_when_a_tap_answers_its_decision_never_goes_out_with_buttons() {
    use gruntas_client::lists::Answerer;
    use gruntas_client::protocol::{OriginKind, OriginRole};
    use gruntas_harness::daemon::lists::Store;
    use gruntas_harness::sync::chat::{message_id, rule_answer};
    use gruntas_harness::sync::rings::{self, Item};
    let me = DeviceId([7; 16]);
    let item = Item::Decision {
        decision: D1.into(),
        project: PROJECT.into(),
        list: "train".into(),
    };
    for (name, class) in [("waiting", Class::Decision), ("override", Class::RuleAnswer)] {
        let (_home, sessions, dir) = home(name, "steer");
        let now = jiff::Timestamp::now();
        let spoken = if class == Class::RuleAnswer {
            // D1 answered Stripe by a rule first.
            let rule = Answerer {
                user: "usr_person".into(),
                device: "d".into(),
                kind: OriginKind::Agent,
                session: None,
                via: None,
                role: Some(OriginRole::Assistant),
            };
            Store::update(&dir, now, |s| {
                s.answer(D1, &Choice::Option("a".into()), rule, now)
                    .map(|_| ())
            })
            .unwrap()
            .unwrap();
            rule_answer(&decision(&dir, D1))
        } else {
            gruntas_harness::sync::chat::decision(&decision(&dir, D1))
        };
        // Queued, and not yet taken by the registry.
        assert!(
            rings::ring_saying(&dir, class, 1, item.clone(), &format!("{name}:{D1}"), now, Some(spoken))
                .unwrap()
        );
        let nonce = rings::rung_for(&dir, D1).remove(0).nonce;

        let registry = Registry::default();
        assert_eq!(
            handle(
                &machine(&dir, &sessions, &me),
                &press(41, "b", D1),
                &registry,
                now
            ),
            Handled::Done,
            "{name}"
        );
        assert_eq!(
            decision(&dir, D1).answer.unwrap().choice,
            Choice::Option("b".into()),
            "{name}"
        );
        rings::flush(&dir, &registry, "studio", &me, now).unwrap();
        let sent = registry.0.borrow();
        assert!(
            matches!(sent.as_slice(), [ChatSend::Edit { of, text, buttons, .. }] if *of == message_id(&nonce, 0) && text == "Answered: Adyen." && buttons.is_empty()),
            "{name}: {sent:?}"
        );
        assert!(
            !sent.iter().any(|m| matches!(m, ChatSend::Message { id, .. } if *id == message_id(&nonce, 0))),
            "{name}: the ring never went out"
        );
    }
}

#[test]
fn tc03_a_reply_in_own_words_answers_a_reversible_decision() {
    let (_home, sessions, dir) = home("reply", "steer");
    let registry = Registry::default();
    rung(&dir, &registry, D1);
    let reply = update(ChatInput::Reply {
        message: 52,
        to: 41,
        text: "Mollie, it's cheaper".into(),
        item: Some(ChatItem::Decision {
            decision: D1.into(),
        }),
        quoted: None,
    });
    let me = DeviceId([7; 16]);
    assert_eq!(
        handle(
            &machine(&dir, &sessions, &me),
            &reply,
            &registry,
            jiff::Timestamp::now()
        ),
        Handled::Done
    );
    let answer = decision(&dir, D1).answer.unwrap();
    assert_eq!(
        (answer.choice, answer.by.via.as_deref()),
        (
            Choice::Text("Mollie, it's cheaper".into()),
            Some("telegram")
        )
    );
    assert!(
        matches!(registry.0.borrow().as_slice(), [ChatSend::Edit { text, buttons, .. }] if text == "Answered: Mollie, it's cheaper." && buttons.is_empty())
    );
}

#[test]
fn tc03_a_decision_not_marked_reversible_shows_only_approve_with_face_id() {
    let (_home, sessions, dir) = home("faceid", "steer");
    let registry = Registry::default();
    let sent = rung(&dir, &registry, D2);
    let [ChatSend::Message { buttons, .. }] = sent.as_slice() else {
        panic!("{sent:?}")
    };
    assert!(
        matches!(buttons.as_slice(), [Button::FaceId { text, .. }] if text == "Approve with Face ID"),
        "{buttons:?}"
    );

    // A reply to it is refused in words that point at Face ID, with its button; nothing is answered.
    registry.0.borrow_mut().clear();
    let reply = update(ChatInput::Reply {
        message: 52,
        to: 41,
        text: "Adyen".into(),
        item: Some(ChatItem::Decision {
            decision: D2.into(),
        }),
        quoted: None,
    });
    let me = DeviceId([7; 16]);
    handle(
        &machine(&dir, &sessions, &me),
        &reply,
        &registry,
        jiff::Timestamp::now(),
    );
    let said = registry.0.borrow();
    let [ChatSend::Message { text, buttons, .. }] = said.as_slice() else {
        panic!("{said:?}")
    };
    assert!(
        text.contains("Face ID") && matches!(buttons.as_slice(), [Button::FaceId { .. }]),
        "{text} {buttons:?}"
    );
    assert_eq!(decision(&dir, D2).state, DecisionState::Open);
}

#[test]
fn tc03_a_machine_at_remote_off_refuses_the_tap_naming_the_command() {
    let (_home, sessions, dir) = home("off", "off");
    let registry = Registry::default();
    rung(&dir, &registry, D1);
    let me = DeviceId([7; 16]);
    assert_eq!(
        handle(
            &machine(&dir, &sessions, &me),
            &press(41, "a", D1),
            &registry,
            jiff::Timestamp::now()
        ),
        Handled::Done
    );
    let said = registry.0.borrow();
    let [ChatSend::Message { text, .. }] = said.as_slice() else {
        panic!("{said:?}")
    };
    assert_eq!(
        text,
        "studio doesn't take this from your phone. On studio, run gruntas remote answer."
    );
    assert_eq!(decision(&dir, D1).state, DecisionState::Open);
}

#[test]
fn tc03_a_digest_has_one_button_per_folded_item_that_sends_it_in_full() {
    // The registry folds rings past the budget and composes the digest
    // from them (D18); what the machine owes it is each ring whole, with
    // a label to line up by. A brief longer than a message goes in full
    // across messages, in order.
    let (_home, _sessions, dir) = home("digest", "steer");
    let registry = Registry::default();
    let one = rung(&dir, &registry, D1);
    let two = rung(&dir, &registry, D2);
    let line = |m: &ChatSend| match m {
        ChatSend::Message { label, text, .. } => chat::digest_line(label.as_ref(), text),
        _ => panic!(),
    };
    let (a, b) = (line(&one[0]), line(&two[0]));
    assert_eq!(
        a,
        "studio · storefront · Decision · **Which payment provider?**"
    );
    assert!(
        b.starts_with("studio · storefront · Decision · **Which payment provider?**"),
        "{b}"
    );
    let ChatSend::Message { text, .. } = &one[0] else {
        panic!()
    };
    assert!(text.starts_with("**Which payment provider?**"), "the ring in full: {text}");

    let long: String = (0..1200).map(|i| format!("line {i}\n")).collect();
    let spoken = gruntas_harness::sync::chat::plain(None, "Brief", &long);
    let parts =
        gruntas_harness::sync::chat::messages("studio", Class::Brief, &"ab".repeat(16), &spoken);
    assert!(parts.len() > 1);
    let joined: Vec<String> = parts
        .iter()
        .map(|m| match m {
            ChatSend::Message { text, .. } => text.clone(),
            _ => panic!(),
        })
        .collect();
    assert!(joined.iter().all(|t| t.chars().count() <= chat::MAX_BODY));
    assert_eq!(
        joined.join("\n").split_whitespace().collect::<Vec<_>>(),
        long.split_whitespace().collect::<Vec<_>>()
    );
    let ids: std::collections::BTreeSet<_> = parts
        .iter()
        .map(|m| match m {
            ChatSend::Message { id, .. } => id.clone(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(ids.len(), parts.len(), "each message has its own id");
    assert!(parts.iter().all(|m| m.check().is_ok()));
}

// TC04 — Message a session by replying, and report back what it did.

mod tc04 {
    use gruntas_client::chat::{Button, ChatInput, ChatItem, ChatSend, ChatUpdate};
    use gruntas_client::host_command::{HostAnswer, refusal};
    use gruntas_client::lists::NewDecision;
    use gruntas_client::remote::Remote;
    use gruntas_client::ring::{Class, RingRequest};
    use gruntas_client::status::{Message, Task, TaskMetadata, TaskState, TaskStatus};
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::follow::{self, Chatter, Machine};
    use gruntas_harness::sync::god::inbox::{self, Steer};
    use gruntas_harness::sync::god::run;
    use gruntas_harness::sync::rings::{self, Ringer, Unsent};
    use jiff::Timestamp;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::scratch;

    const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000a1";
    const OTHER: &str = "01a0ec7b-0000-7000-8000-0000000000a2";
    const PROJECT: &str = "github.com/acme/storefront";

    fn t(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    /// The chat, as the registry would take it.
    #[derive(Default)]
    struct Chat(RefCell<Vec<ChatSend>>);

    impl Chatter for Chat {
        fn send(&self, m: &ChatSend) -> Result<(), Unsent> {
            self.0.borrow_mut().push(m.clone());
            Ok(())
        }
    }

    impl Chat {
        /// What was said, as `(label line, text)`.
        fn said(&self) -> Vec<(String, String)> {
            self.0
                .borrow()
                .iter()
                .map(|m| match m {
                    ChatSend::Message { label, text, .. } => (
                        label.as_ref().map(|l| l.line()).unwrap_or_default(),
                        text.clone(),
                    ),
                    other => panic!("not a message: {other:?}"),
                })
                .collect()
        }
    }

    #[derive(Default)]
    struct Rang(RefCell<Vec<RingRequest>>);

    impl Ringer for Rang {
        fn ring(&self, r: &RingRequest) -> Result<(), Unsent> {
            self.0.borrow_mut().push(r.clone());
            Ok(())
        }
    }

    fn reply(id: &str, message: i64, text: &str, session: &str) -> ChatUpdate {
        ChatUpdate {
            id: id.into(),
            at: "2026-12-06T10:00:00Z".into(),
            input: ChatInput::Reply {
                message,
                to: 801,
                text: text.into(),
                item: Some(ChatItem::Session {
                    session: session.into(),
                }),
                quoted: None,
            },
        }
    }

    fn task(session: &str, state: TaskState, summary: &str, at: &str) -> Task {
        let mut metadata = TaskMetadata::default();
        metadata.gruntas.project = Some(gruntas_client::status::Field::agent(PROJECT.to_string()));
        Task {
            id: session.into(),
            status: TaskStatus {
                state,
                message: (!summary.is_empty()).then(|| Message::text("m", summary)),
                timestamp: at.into(),
            },
            history: Vec::new(),
            metadata,
        }
    }

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let root = scratch::root(&format!("tc04-{name}"));
        let daemon = root.join("run");
        std::fs::create_dir_all(&daemon).unwrap();
        (daemon, root.join("sessions"))
    }

    /// The Claude Code mod, acking the one steer it finds in `session`'s inbox.
    fn mod_acks(daemon: PathBuf, session: &'static str) -> std::thread::JoinHandle<Steer> {
        std::thread::spawn(move || {
            let file = inbox::path(&daemon, session);
            for _ in 0..200 {
                if let Some(line) = std::fs::read_to_string(&file)
                    .ok()
                    .and_then(|f| f.lines().next().map(String::from))
                {
                    let steer: Steer = serde_json::from_str(&line).unwrap();
                    std::fs::write(
                        inbox::acks_path(&daemon, session),
                        format!(
                            "{}\n",
                            serde_json::json!({"id": steer.id(), "outcome": "delivered"})
                        ),
                    )
                    .unwrap();
                    return steer;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("nothing in the inbox")
        })
    }

    fn deliver_to_inbox<'a>(daemon: &'a Path) -> impl Fn(&Steer) -> HostAnswer + 'a {
        move |s| inbox::deliver_in(daemon, SESSION, s, Duration::from_secs(5), run::NO_MOD)
    }

    fn steer_machine(tasks: &[Task]) -> Machine<'_> {
        Machine {
            name: "studio",
            remote: Remote::Steer,
            tasks,
        }
    }

    fn pending(daemon: &Path) -> serde_json::Value {
        serde_json::from_slice::<serde_json::Value>(
            &std::fs::read(daemon.join(follow::FILE)).unwrap(),
        )
        .unwrap()["pending"]
            .clone()
    }

    #[test]
    fn tc04_a_reply_to_a_sessions_follow_up_delivers_to_it_with_the_chat_message_id() {
        let (daemon, _) = dirs("reply");
        let acker = mod_acks(daemon.clone(), SESSION);
        let handled = follow::reply(
            &daemon,
            &steer_machine(&[]),
            &reply(
                "0190f3c2-0000-4000-8000-0000000000c3",
                814,
                "use Stripe",
                SESSION,
            ),
            &deliver_to_inbox(&daemon),
            t("2026-12-06T10:00:00Z"),
        )
        .unwrap();
        assert!(handled);
        let Steer::Message { text, origin, .. } = acker.join().unwrap() else {
            panic!("not a message")
        };
        // The person's message, via telegram, framed so the session sees it.
        assert_eq!(
            text,
            "<steer from a person on studio via telegram>\nuse Stripe\n</steer>"
        );
        assert_eq!(
            (origin.kind, origin.via.as_deref()),
            (
                gruntas_client::protocol::OriginKind::Person,
                Some("telegram")
            )
        );
        // Recorded with the chat message's id (D25), awaiting its follow-up.
        let p = pending(&daemon);
        assert_eq!(
            (p[0]["session"].as_str(), p[0]["message"].as_i64()),
            (Some(SESSION), Some(814))
        );
    }

    #[test]
    fn tc04_a_messaged_session_reports_its_first_finish_once() {
        let (daemon, _) = dirs("finish");
        let chat = Chat::default();
        let said = |tasks: &[Task], now: &str| {
            follow::observe(&daemon, "studio", tasks, None, t(now)).unwrap();
            follow::flush(&daemon, &chat, t(now)).unwrap();
        };
        let message = |id: &str, n: i64, now: &str| {
            let acker = mod_acks(daemon.clone(), SESSION);
            follow::reply(
                &daemon,
                &steer_machine(&[]),
                &reply(id, n, "keep going", SESSION),
                &deliver_to_inbox(&daemon),
                t(now),
            )
            .unwrap();
            acker.join().unwrap();
            let _ = std::fs::remove_file(inbox::path(&daemon, SESSION));
            let _ = std::fs::remove_file(inbox::acks_path(&daemon, SESSION));
        };
        // Finished before the message: not its outcome.
        message(
            "0190f3c2-0000-4000-8000-0000000000c3",
            814,
            "2026-12-06T10:00:00Z",
        );
        said(
            &[task(
                SESSION,
                TaskState::Completed,
                "old news",
                "2026-12-06T09:59:00Z",
            )],
            "2026-12-06T10:00:05Z",
        );
        assert!(chat.said().is_empty());
        // Working, then finished: one follow-up, with the status summary.
        said(
            &[task(
                SESSION,
                TaskState::Working,
                "",
                "2026-12-06T10:00:10Z",
            )],
            "2026-12-06T10:00:15Z",
        );
        said(
            &[task(
                SESSION,
                TaskState::Completed,
                "Stripe wired in, tests green",
                "2026-12-06T10:05:00Z",
            )],
            "2026-12-06T10:05:05Z",
        );
        assert_eq!(
            chat.said(),
            [(
                "studio · storefront · Finished".to_string(),
                "Stripe wired in, tests green".to_string()
            )]
        );
        assert!(
            matches!(&chat.0.borrow()[0], ChatSend::Message { item: Some(ChatItem::Session { session }), ring: None, .. } if session == SESSION),
            "a reply to it goes to the session"
        );
        // A later finish posts nothing …
        said(
            &[task(
                SESSION,
                TaskState::Completed,
                "and one more thing",
                "2026-12-06T10:30:00Z",
            )],
            "2026-12-06T10:30:05Z",
        );
        assert_eq!(chat.said().len(), 1);
        // … unless the person messaged it again; a failure says why.
        message(
            "0190f3c2-0000-4000-8000-0000000000c4",
            820,
            "2026-12-06T11:00:00Z",
        );
        said(
            &[task(
                SESSION,
                TaskState::Failed,
                "tests red",
                "2026-12-06T11:10:00Z",
            )],
            "2026-12-06T11:10:05Z",
        );
        assert_eq!(
            chat.said()[1],
            (
                "studio · storefront · Failed".to_string(),
                "tests red".to_string()
            )
        );
    }

    #[test]
    fn tc04_a_decision_asked_after_the_message_comes_as_the_follow_up_not_a_ring() {
        let (daemon, _) = dirs("asks");
        let (t0, t1, t2, t3) = (
            t("2026-12-06T10:00:00Z"),
            t("2026-12-06T10:01:00Z"),
            t("2026-12-06T10:02:00Z"),
            t("2026-12-06T10:03:00Z"),
        );
        let me = gruntas_client::e2e::DeviceId([7; 16]);
        // The machine's first look, so what follows is news.
        let mut watch = gruntas_harness::sync::god::changes::Watch::default();
        watch.observe(&daemon, &[], t0);
        rings::observe(&daemon, &[], None, &me, false, t0).unwrap();
        let acker = mod_acks(daemon.clone(), SESSION);
        follow::reply(
            &daemon,
            &steer_machine(&[]),
            &reply(
                "0190f3c2-0000-4000-8000-0000000000c3",
                814,
                "which database?",
                SESSION,
            ),
            &deliver_to_inbox(&daemon),
            t1,
        )
        .unwrap();
        acker.join().unwrap();
        let ask = |key: &str, reversible: bool| NewDecision {
            key: key.into(),
            kind: Some("pick-db".into()),
            question: format!("Use Postgres for {key}?"),
            options: vec!["Postgres".into(), "SQLite".into()],
            reversible,
            ..NewDecision::default()
        };
        let list = Claim {
            title: "Storefront".into(),
            holder: SESSION.into(),
            ..Default::default()
        };
        Store::update(&daemon, t2, |s| {
            s.put(PROJECT, "shop", list, t2).map(|_| ())
        })
        .unwrap()
        .unwrap();
        Store::update(&daemon, t2, |s| {
            s.ask(PROJECT, "shop", ask("cart", true), SESSION, t2, || {
                "0190f3c2-0000-4000-8000-0000000000d1".into()
            })
            .map(|_| ())
        })
        .unwrap()
        .unwrap();
        // A second one it opened, not reversible: it is said too, with Face ID.
        Store::update(&daemon, t2, |s| {
            s.ask(PROJECT, "shop", ask("tax", false), SESSION, t2, || {
                "0190f3c2-0000-4000-8000-0000000000d3".into()
            })
            .map(|_| ())
        })
        .unwrap()
        .unwrap();
        // Another session's decision rings as it always did.
        Store::update(&daemon, t2, |s| {
            s.ask(PROJECT, "shop", ask("other", true), OTHER, t2, || {
                "0190f3c2-0000-4000-8000-0000000000d2".into()
            })
            .map(|_| ())
        })
        .unwrap()
        .unwrap();

        let store = Store::read(&daemon, t3).ok();
        watch.observe(&daemon, &[], t3);
        rings::observe(&daemon, &[], None, &me, false, t3).unwrap();
        follow::observe(&daemon, "studio", &[], store.as_ref(), t3).unwrap();
        let chat = Chat::default();
        follow::flush(&daemon, &chat, t3).unwrap();
        let ring = Rang::default();
        rings::flush(&daemon, &ring, "studio", &me, t3).unwrap();
        assert_eq!(
            ring.0.borrow().iter().map(|r| r.class).collect::<Vec<_>>(),
            [Class::Decision],
            "one ring: the other session's, not the messaged session's"
        );

        let sent = chat.0.borrow();
        assert_eq!(sent.len(), 2, "{sent:?}");
        let ChatSend::Message {
            label,
            text,
            buttons,
            item,
            ring: none,
            ..
        } = &sent[0]
        else {
            panic!("{sent:?}")
        };
        let ChatSend::Message { buttons: face, .. } = &sent[1] else {
            panic!("{sent:?}")
        };
        assert!(matches!(&face[..], [Button::FaceId { text, .. }] if text == "Approve with Face ID"), "{face:?}");
        assert_eq!(label.as_ref().unwrap().line(), "studio · storefront · Asks");
        assert_eq!(text, "Use Postgres for cart?");
        assert_eq!(
            buttons
                .iter()
                .map(|b| match b {
                    Button::Press { text, reference } => (text.as_str(), reference.as_str()),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>(),
            [("Postgres", "option:a"), ("SQLite", "option:b")]
        );
        assert_eq!(
            (item, none),
            (
                &Some(ChatItem::Decision {
                    decision: "0190f3c2-0000-4000-8000-0000000000d1".into()
                }),
                &None
            )
        );

        // Said once; and it rings no more, later either.
        follow::observe(&daemon, "studio", &[], store.as_ref(), t3).unwrap();
        follow::flush(&daemon, &chat, t3).unwrap();
        assert_eq!(chat.0.borrow().len(), 2);
    }

    /// `key`, a decision `SESSION` asks at `now` in a fresh list.
    fn opens(daemon: &Path, key: &str, reversible: bool, id: &'static str, now: Timestamp) {
        let list = Claim {
            title: "Storefront".into(),
            holder: SESSION.into(),
            ..Default::default()
        };
        Store::update(daemon, now, |s| s.put(PROJECT, "shop", list, now).map(|_| ()))
            .unwrap()
            .unwrap();
        let ask = NewDecision {
            key: key.into(),
            kind: Some("pick-db".into()),
            question: format!("Use Postgres for {key}?"),
            options: vec!["Postgres".into(), "SQLite".into()],
            reversible,
            ..NewDecision::default()
        };
        Store::update(daemon, now, |s| {
            s.ask(PROJECT, "shop", ask, SESSION, now, || id.into()).map(|_| ())
        })
        .unwrap()
        .unwrap();
    }

    fn message_at(daemon: &Path, id: &str, n: i64, now: Timestamp) {
        let acker = mod_acks(daemon.to_path_buf(), SESSION);
        follow::reply(
            daemon,
            &steer_machine(&[]),
            &reply(id, n, "which database?", SESSION),
            &deliver_to_inbox(daemon),
            now,
        )
        .unwrap();
        acker.join().unwrap();
        let _ = std::fs::remove_file(inbox::path(daemon, SESSION));
        let _ = std::fs::remove_file(inbox::acks_path(daemon, SESSION));
    }

    /// A session that opens a decision the moment it reads the message (as
    /// the message is being delivered) still has it as the follow-up's, never
    /// a ring: the message is remembered before it goes.
    #[test]
    fn tc04_a_decision_opened_as_the_message_arrives_is_the_follow_ups() {
        let (daemon, _) = dirs("asks-at-once");
        let (t0, t1, t2) = (t("2026-12-06T10:00:00Z"), t("2026-12-06T10:01:00Z"), t("2026-12-06T10:02:00Z"));
        let me = gruntas_client::e2e::DeviceId([7; 16]);
        let mut watch = gruntas_harness::sync::god::changes::Watch::default();
        watch.observe(&daemon, &[], t0);
        rings::observe(&daemon, &[], None, &me, false, t0).unwrap();
        let list = Claim { title: "Storefront".into(), holder: SESSION.into(), ..Default::default() };
        Store::update(&daemon, t0, |s| s.put(PROJECT, "shop", list, t0).map(|_| ())).unwrap().unwrap();
        // The session reads the message and asks at once, while it is
        // being delivered; and, looking in that instant, the rings see the
        // decision.
        let opened = |_: &Steer| {
            Store::update(&daemon, t1, |s| {
                let ask = NewDecision { key: "cart".into(), question: "Use Postgres for cart?".into(), options: vec!["Postgres".into(), "SQLite".into()], reversible: true, ..NewDecision::default() };
                s.ask(PROJECT, "shop", ask, SESSION, t1, || "0190f3c2-0000-4000-8000-0000000000e1".into()).map(|_| ())
            })
            .unwrap()
            .unwrap();
            watch_and_ring(&daemon, &me, t1);
            HostAnswer::Delivered { session: SESSION.into() }
        };
        follow::reply(&daemon, &steer_machine(&[]), &reply("0190f3c2-0000-4000-8000-0000000000e2", 815, "which database?", SESSION), &opened, t1).unwrap();
        let store = Store::read(&daemon, t2).ok();
        rings::observe(&daemon, &[], None, &me, false, t2).unwrap();
        follow::observe(&daemon, "studio", &[], store.as_ref(), t2).unwrap();
        let ring = Rang::default();
        rings::flush(&daemon, &ring, "studio", &me, t2).unwrap();
        assert!(ring.0.borrow().is_empty(), "no ring of its own: {:?}", ring.0.borrow().iter().map(|r| r.class).collect::<Vec<_>>());
        let chat = Chat::default();
        follow::flush(&daemon, &chat, t2).unwrap();
        let sent = chat.0.borrow();
        assert!(matches!(&sent[..], [ChatSend::Message { label: Some(l), text, .. }] if l.kind == "Asks" && text == "Use Postgres for cart?"), "{sent:?}");
    }

    /// The rings' look as the announce loop takes it, in the middle of a delivery.
    fn watch_and_ring(daemon: &Path, me: &gruntas_client::e2e::DeviceId, now: jiff::Timestamp) {
        let mut watch = gruntas_harness::sync::god::changes::Watch::default();
        watch.observe(daemon, &[], now);
        rings::observe(daemon, &[], None, me, false, now).unwrap();
    }

    #[test]
    fn tc04_a_decision_kept_from_ringing_is_still_said_when_a_second_message_comes_first() {
        let (daemon, _) = dirs("second");
        let (t0, t1, t2, t3, t4, t5) = (
            t("2026-12-06T10:00:00Z"),
            t("2026-12-06T10:01:00Z"),
            t("2026-12-06T10:02:00Z"),
            t("2026-12-06T10:02:30Z"),
            t("2026-12-06T10:03:00Z"),
            t("2026-12-06T10:04:00Z"),
        );
        let me = gruntas_client::e2e::DeviceId([7; 16]);
        let mut watch = gruntas_harness::sync::god::changes::Watch::default();
        watch.observe(&daemon, &[], t0);
        rings::observe(&daemon, &[], None, &me, false, t0).unwrap();
        message_at(&daemon, "0190f3c2-0000-4000-8000-0000000000c3", 814, t1);
        opens(&daemon, "cart", true, "0190f3c2-0000-4000-8000-0000000000d1", t2);
        // The rings see it first, and keep it from ringing: it is the follow-up's.
        watch.observe(&daemon, &[], t3);
        rings::observe(&daemon, &[], None, &me, false, t3).unwrap();
        // The person writes again before the follow-up looks.
        message_at(&daemon, "0190f3c2-0000-4000-8000-0000000000c4", 820, t4);
        let store = Store::read(&daemon, t5).ok();
        follow::observe(&daemon, "studio", &[], store.as_ref(), t5).unwrap();
        let chat = Chat::default();
        follow::flush(&daemon, &chat, t5).unwrap();
        let ring = Rang::default();
        rings::flush(&daemon, &ring, "studio", &me, t5).unwrap();
        assert!(ring.0.borrow().is_empty(), "{:?}", ring.0.borrow());
        assert_eq!(
            chat.said(),
            [(
                "studio · storefront · Asks".to_string(),
                "Use Postgres for cart?".to_string()
            )]
        );
    }

    #[test]
    fn tc04_a_face_id_button_that_cant_be_kept_leaves_the_question_to_the_next_look() {
        let (daemon, _) = dirs("nonce");
        let (t1, t2, t3, t4) = (
            t("2026-12-06T10:01:00Z"),
            t("2026-12-06T10:02:00Z"),
            t("2026-12-06T10:03:00Z"),
            t("2026-12-06T10:04:00Z"),
        );
        message_at(&daemon, "0190f3c2-0000-4000-8000-0000000000c3", 814, t1);
        opens(&daemon, "tax", false, "0190f3c2-0000-4000-8000-0000000000d3", t2);
        let decision = Store::read(&daemon, t3)
            .unwrap()
            .decisions()
            .iter()
            .find(|d| d.id == "0190f3c2-0000-4000-8000-0000000000d3")
            .cloned()
            .unwrap();
        // The rings' nonces can't be read, so no Face ID button can be kept.
        std::fs::write(daemon.join(rings::NONCES), b"not json").unwrap();
        let store = Store::read(&daemon, t3).ok();
        let chat = Chat::default();
        follow::observe(&daemon, "studio", &[], store.as_ref(), t3).unwrap();
        follow::flush(&daemon, &chat, t3).unwrap();
        assert!(chat.said().is_empty(), "no Asks without its button");
        assert_eq!(pending(&daemon).as_array().unwrap().len(), 1, "still owed");
        assert!(follow::claims(&daemon, &decision), "and still kept from ringing");
        // Once it can be kept, the next look says it, with the button.
        std::fs::remove_file(daemon.join(rings::NONCES)).unwrap();
        follow::observe(&daemon, "studio", &[], store.as_ref(), t4).unwrap();
        follow::flush(&daemon, &chat, t4).unwrap();
        let sent = chat.0.borrow();
        assert!(
            matches!(&sent[..], [ChatSend::Message { buttons, .. }] if matches!(&buttons[..], [Button::FaceId { .. }])),
            "{sent:?}"
        );
        assert!(pending(&daemon).as_array().unwrap().is_empty());
    }

    #[test]
    fn tc04_a_codex_session_says_in_one_line_why_it_cant_be_steered() {
        use gruntas_client::protocol::{Activity, PluginHarness, Registration};
        let (daemon, sessions) = dirs("codex");
        let mut registry = gruntas_harness::daemon::registry::Registry::default();
        registry.apply(&Activity::Register(Registration {
            session_id: SESSION.into(),
            harness: PluginHarness::Codex,
            harness_pid: None,
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: None,
        }));
        registry.save(&daemon).unwrap();
        let cant = |_: &Steer| match run::target_in(&daemon, &sessions, SESSION) {
            Err(refused) => refused,
            Ok(target) => panic!("steerable: {target:?}"),
        };
        let chat = Chat::default();
        follow::reply(
            &daemon,
            &steer_machine(&[]),
            &reply(
                "0190f3c2-0000-4000-8000-0000000000c3",
                814,
                "use Stripe",
                SESSION,
            ),
            &cant,
            t("2026-12-06T10:00:00Z"),
        )
        .unwrap();
        follow::flush(&daemon, &chat, t("2026-12-06T10:00:01Z")).unwrap();
        let said = chat.said();
        assert_eq!(said.len(), 1);
        assert!(
            said[0].1.starts_with("can't steer this session yet:")
                && said[0].1.contains("Codex")
                && !said[0].1.contains('\n'),
            "{said:?}"
        );
        assert!(
            matches!(run::target_in(&daemon, &sessions, SESSION), Err(HostAnswer::Refused { code, .. }) if code == refusal::CANT_STEER)
        );
        // Nothing was delivered, so no follow-up is owed.
        follow::observe(
            &daemon,
            "studio",
            &[task(
                SESSION,
                TaskState::Completed,
                "done",
                "2026-12-06T11:00:00Z",
            )],
            None,
            t("2026-12-06T11:00:05Z"),
        )
        .unwrap();
        follow::flush(&daemon, &chat, t("2026-12-06T11:00:06Z")).unwrap();
        assert_eq!(chat.said().len(), 1);
    }

    #[test]
    fn tc04_a_machine_below_steer_refuses_the_message_in_words_and_delivers_nothing() {
        let (daemon, _) = dirs("remote");
        let chat = Chat::default();
        let never = |_: &Steer| -> HostAnswer { panic!("delivered") };
        for remote in [Remote::Answer, Remote::Off] {
            let m = Machine {
                name: "studio",
                remote,
                tasks: &[],
            };
            follow::reply(
                &daemon,
                &m,
                &reply(
                    "0190f3c2-0000-4000-8000-0000000000c3",
                    814,
                    "use Stripe",
                    SESSION,
                ),
                &never,
                t("2026-12-06T10:00:00Z"),
            )
            .unwrap();
        }
        follow::flush(&daemon, &chat, t("2026-12-06T10:00:01Z")).unwrap();
        let said = chat.said();
        assert_eq!(said.len(), 2);
        assert_eq!(
            said[0].1,
            "studio doesn't take this from your phone. On studio, run gruntas remote steer."
        );
        assert!(
            !daemon.join(follow::FILE).exists() || pending(&daemon).as_array().unwrap().is_empty()
        );
    }
}

// TC05 — Have Gruntas answer what the person writes in the chat.

#[cfg(unix)]
mod tc05 {
    use gruntas_client::chat::{AssistantFlag, ChatInput, ChatSend, ChatUpdate};
    use gruntas_client::host_command::{AssistantReply, HostAnswer};
    use gruntas_client::remote::Remote;
    use gruntas_harness::assistant::chat::{CHAT_REQUESTS, Gated};
    use gruntas_harness::assistant::Tools;
    use gruntas_harness::sync::chat::{Desk, Host, Link};
    use jiff::Timestamp;
    use serde_json::json;
    use std::sync::Mutex;
    use std::time::Duration;

    const NOW: &str = "2026-12-06T12:00:00Z";

    /// The registry's side: updates held, and everything a machine sent.
    #[derive(Default)]
    struct Registry {
        held: Mutex<Vec<ChatUpdate>>,
        acked: Mutex<Vec<String>>,
        sent: Mutex<Vec<ChatSend>>,
        flags: Mutex<Vec<AssistantFlag>>,
    }

    impl Link for Registry {
        fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
            let acked = self.acked.lock().unwrap().clone();
            Ok(self.held.lock().unwrap().iter().filter(|u| !acked.contains(&u.id)).cloned().collect())
        }
        fn ack(&self, id: &str) -> Result<(), String> {
            self.acked.lock().unwrap().push(id.into());
            Ok(())
        }
        fn send(&self, s: &ChatSend) -> Result<(), gruntas_harness::sync::rings::Unsent> {
            self.sent.lock().unwrap().push(s.clone());
            Ok(())
        }
        fn flag(&self, f: &AssistantFlag) -> Result<(), String> {
            self.flags.lock().unwrap().push(f.clone());
            Ok(())
        }
    }

    impl Registry {
        fn text(&self, n: u8, message: i64, text: &str) {
            let id = format!("00000000-0000-4000-8000-0000000000{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id, at: NOW.into(), input: ChatInput::Text { message, text: text.into() } });
        }
        /// What the person saw, in order: "typing", or the message's text.
        fn seen(&self) -> Vec<String> {
            self.sent
                .lock()
                .unwrap()
                .iter()
                .map(|s| match s {
                    ChatSend::Typing => "typing".to_string(),
                    ChatSend::Pin { .. } => "pin".to_string(),
                    ChatSend::Message { text, label, .. } => format!("{}: {text}", label.as_ref().map_or(String::new(), |l| l.kind.clone())),
                    ChatSend::Edit { text, .. } => format!("edit: {text}"),
                })
                .collect()
        }
    }

    struct Machine {
        designated: Mutex<bool>,
        remote: Remote,
        takes: Duration,
        asked: Mutex<Vec<String>>,
        replies: Mutex<Vec<String>>,
        /// The run is refused before it starts (busy, paused): not counted.
        refuses: Mutex<bool>,
        /// The run panics.
        panics: Mutex<bool>,
    }

    impl Machine {
        fn new() -> Machine {
            Machine { designated: Mutex::new(true), remote: Remote::Steer, takes: Duration::ZERO, asked: Mutex::default(), replies: Mutex::default(), refuses: Mutex::new(false), panics: Mutex::new(false) }
        }
    }

    impl Host for Machine {
        fn designated(&self) -> bool {
            *self.designated.lock().unwrap()
        }
        fn name(&self) -> String {
            "studio".into()
        }
        fn account(&self) -> Option<String> {
            Some("acct_1".into())
        }
        fn remote(&self) -> Remote {
            self.remote
        }
        fn ask(&self, text: &str, _message: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
            if *self.refuses.lock().unwrap() {
                return HostAnswer::refused("busy", "too little of this request's time is left to run it (this one was not counted)");
            }
            assert!(!*self.panics.lock().unwrap(), "the run panicked");
            // Sure to start: counted, as the daemon's run counts it.
            if let Err(used) = take() {
                return HostAnswer::refused("chat_requests_used", used);
            }
            std::thread::sleep(self.takes);
            let mut asked = self.asked.lock().unwrap();
            asked.push(text.into());
            let reply = self.replies.lock().unwrap().get(asked.len() - 1).cloned().unwrap_or_else(|| "ok".into());
            HostAnswer::Reply(Box::new(AssistantReply { text: reply, plan: None, brief: None }))
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc05-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn desk(d: &std::path::Path, typing: u64, working: u64) -> Desk {
        Desk::new(d.to_path_buf()).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(typing), Duration::from_millis(working))
    }

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    #[test]
    fn tc05_free_text_gets_typing_then_a_reply_or_working_on_it() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("typing"));
        m.replies.lock().unwrap().push("studio's checkout list is stuck".into());
        r.text(1, 10, "what's stuck?");
        desk(&d, 5_000, 10_000).pass(&r, &m, now());
        assert_eq!(r.seen(), ["typing", "Gruntas: studio's checkout list is stuck"], "an idle machine: typing, then the reply, labelled as Gruntas");
        assert_eq!(r.acked.lock().unwrap().len(), 1);
        // A second delivery of the same update is the same update, to a
        // desk started afresh (a restart) too: acknowledged, not asked again (TC08).
        r.acked.lock().unwrap().clear();
        desk(&d, 20, 10_000).pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), 1, "taken once, across a restart");
        assert_eq!(r.acked.lock().unwrap().len(), 1, "and acknowledged again");
        // A run that takes longer: "Working on it…" first, typing kept up, then the answer.
        let (r, mut m, d) = (Registry::default(), Machine::new(), dir("working"));
        m.takes = Duration::from_millis(400);
        r.text(2, 11, "summarise everything");
        desk(&d, 50, 120).pass(&r, &m, now());
        let seen = r.seen();
        assert!(seen.iter().filter(|s| *s == "typing").count() >= 3, "{seen:?}");
        let working = seen.iter().position(|s| s == "Gruntas: Working on it…").expect("Working on it…");
        assert_eq!(seen.iter().filter(|s| s.contains("Working on it")).count(), 1, "said once");
        assert_eq!(seen.last().unwrap(), "Gruntas: ok");
        assert!(working < seen.len() - 1);
        // Not at `steer`: refused in words naming the command, nothing run.
        let (r, mut m, d) = (Registry::default(), Machine::new(), dir("refused"));
        m.remote = Remote::Answer;
        r.text(3, 12, "hello");
        desk(&d, 20, 1000).pass(&r, &m, now());
        assert!(m.asked.lock().unwrap().is_empty());
        assert_eq!(r.seen(), ["Gruntas: studio doesn't take this from your phone. On studio, run gruntas remote steer."]);
    }

    /// In a build that unwinds (tests, dev builds), a run that panics is a
    /// refusal and the desk goes on; a release build aborts (`panic = "abort"`).
    #[test]
    fn tc05_a_run_that_panics_is_refused_and_the_desk_goes_on() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("panics"));
        let mut desk = desk(&d, 20, 10_000);
        *m.panics.lock().unwrap() = true;
        r.text(1, 10, "what's stuck?");
        desk.pass(&r, &m, now());
        assert_eq!(r.seen().last().unwrap(), "Gruntas: Gruntas's run failed");
        assert_eq!(r.acked.lock().unwrap().len(), 1, "answered, so taken");
        *m.panics.lock().unwrap() = false;
        r.text(2, 11, "and now?");
        desk.pass(&r, &m, now());
        assert_eq!(r.seen().last().unwrap(), "Gruntas: ok");
    }

    struct Inner;
    impl Tools for Inner {
        fn call<'a>(&'a self, name: &'a str, _: &'a serde_json::Value) -> gruntas_harness::engine::BoxFuture<'a, Result<serde_json::Value, String>> {
            Box::pin(async move { Ok(json!({ "inner": name })) })
        }
    }

    #[tokio::test]
    async fn tc05_status_is_answered_and_transcripts_read_only_at_remote_full() {
        use gruntas_client::assistant::tool;
        let read = |s: &str, _: Option<&str>| Ok(json!({ "session": s, "text": "[you] hi" }));
        let t = json!({ "machine": "studio", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        let ask = |_: &str, _: &gruntas_client::host_command::HostCommand, _: Duration| Err(("none".to_string(), "no machine".to_string()));
        let gated = |remote| Gated { inner: &Inner, remote, me: vec!["ab".into(), "studio".into()], status: json!({ "machines": [{ "name": "studio", "online": true }, { "name": "laptop", "online": false }] }), read: &read, acts: gruntas_harness::assistant::chat::Acts::new(1, 1, Vec::new(), Vec::new(), Vec::new(), &ask) };
        for remote in [Remote::Answer, Remote::Steer] {
            let g = gated(remote);
            assert_eq!(g.call(tool::STATUS, &json!({})).await.unwrap()["machines"].as_array().unwrap().len(), 2, "status needs no more than steer");
            assert!(g.call(tool::TRANSCRIPT, &t).await.unwrap_err().contains("gruntas remote full"));
            assert!(g.call(tool::LEDGER, &json!({})).await.unwrap_err().contains("gruntas remote full"));
        }
        let g = gated(Remote::Full);
        assert_eq!(g.call(tool::TRANSCRIPT, &t).await.unwrap()["text"], "[you] hi");
        assert_eq!(g.call(tool::LEDGER, &json!({})).await.unwrap()["inner"], tool::LEDGER);
        let elsewhere = json!({ "machine": "laptop", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        assert!(g.call(tool::TRANSCRIPT, &elsewhere).await.is_err(), "a machine whose level is not known here is never read");
    }

    #[test]
    fn tc05_a_follow_up_question_has_the_last_24_hours_as_context() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("context"));
        m.replies.lock().unwrap().push("The checkout list and the billing list.".into());
        r.text(1, 10, "which lists are stuck?");
        let mut desk = desk(&d, 20, 10_000);
        desk.pass(&r, &m, now());
        r.text(2, 11, "and the other one?");
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_mins(3));
        let asked = m.asked.lock().unwrap();
        assert!(!asked[0].contains("The chat so far"), "{}", asked[0]);
        assert!(asked[1].contains("[person] which lists are stuck?") && asked[1].contains("[gruntas] The checkout list and the billing list.") && asked[1].ends_with("and the other one?"), "{}", asked[1]);
        // A day later it is forgotten.
        drop(asked);
        r.text(3, 12, "and the other one?");
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_hours(25));
        assert!(!m.asked.lock().unwrap()[2].contains("which lists are stuck?"));
    }

    #[test]
    fn tc05_the_designation_flag_follows_on_off_and_move() {
        let (r, studio, laptop) = (Registry::default(), Machine::new(), Machine::new());
        *laptop.designated.lock().unwrap() = false;
        let (ds, dl) = (dir("flag-studio"), dir("flag-laptop"));
        let (mut s, mut l) = (desk(&ds, 20, 1000), desk(&dl, 20, 1000));
        // `gruntas assistant on` on studio: announced once, not on every pass.
        s.pass(&r, &studio, now());
        s.pass(&r, &studio, now());
        l.pass(&r, &laptop, now());
        assert_eq!(*r.flags.lock().unwrap(), [AssistantFlag { account: "acct_1".into(), runs: true }]);
        // `move` to laptop: studio withdraws, laptop announces. A fresh desk (a restart) withdraws too.
        *studio.designated.lock().unwrap() = false;
        *laptop.designated.lock().unwrap() = true;
        desk(&ds, 20, 1000).pass(&r, &studio, now());
        l.pass(&r, &laptop, now());
        let flags = r.flags.lock().unwrap().iter().map(|f| f.runs).collect::<Vec<_>>();
        assert_eq!(flags, [true, false, true]);
        // `gruntas assistant off`: withdrawn; and a machine never designated sends nothing.
        *laptop.designated.lock().unwrap() = false;
        l.pass(&r, &laptop, now());
        assert!(!r.flags.lock().unwrap().last().unwrap().runs);
        let before = r.flags.lock().unwrap().len();
        desk(&dir("flag-never"), 20, 1000).pass(&r, &studio, now());
        assert_eq!(r.flags.lock().unwrap().len(), before);
        // Not designated: free text is left where it is, for the machine that is.
        r.text(9, 1, "hello");
        l.pass(&r, &laptop, now());
        assert!(r.acked.lock().unwrap().is_empty() && laptop.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn tc05_the_201st_request_in_a_day_says_the_cap_and_when_it_resets() {
        let (r, m, d) = (Registry::default(), Machine::new(), dir("cap"));
        let mut desk = desk(&d, 20, 10_000);
        // A request refused before its run starts (busy, paused, the
        // designation) is not counted: all 200 still run after it.
        *m.refuses.lock().unwrap() = true;
        r.text(251, 1, "busy?");
        r.held.lock().unwrap().last_mut().unwrap().id = "eeeeeeee-0000-4000-8000-000000000000".into();
        desk.pass(&r, &m, now());
        assert!(r.seen().last().unwrap().contains("not counted"));
        *m.refuses.lock().unwrap() = false;
        for n in 0..CHAT_REQUESTS {
            r.text((n % 250) as u8, i64::from(n), "hi");
            // Distinct ids: the id's last byte repeats, so each is told apart by its first.
            let mut held = r.held.lock().unwrap();
            let last = held.last_mut().unwrap();
            last.id = format!("{n:08x}-0000-4000-8000-000000000000");
        }
        desk.pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize);
        let before = r.sent.lock().unwrap().len();
        r.held.lock().unwrap().push(ChatUpdate { id: "ffffffff-0000-4000-8000-000000000000".into(), at: NOW.into(), input: ChatInput::Text { message: 999, text: "one more".into() } });
        desk.pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize, "the 201st never ran");
        let sent = r.seen();
        let line = &sent[before..];
        assert_eq!(line.len(), 1, "{line:?}");
        assert!(line[0].contains("200 requests") && line[0].contains("2026-12-07 00:00 UTC"), "{line:?}");
        // The next day counts again.
        r.held.lock().unwrap().push(ChatUpdate { id: "ffffffff-0000-4000-8000-000000000001".into(), at: NOW.into(), input: ChatInput::Text { message: 1000, text: "again".into() } });
        desk.pass(&r, &m, now() + jiff::SignedDuration::from_hours(13));
        assert_eq!(m.asked.lock().unwrap().len(), CHAT_REQUESTS as usize + 1);
    }
}

// TC06 — Let Gruntas act on what the person writes: message, interrupt, answer.
//
// A chat run's acting tools (`assistant::chat::Acts`, through `Gated` and the
// ledger) on the designated machine, studio, each act sent to the machine
// that holds its target and judged there by the target's own code
// (`sync::acts::act`), with the registry's transport stood in by a call.

#[cfg(unix)]
mod tc06 {
    use gruntas_client::assistant::basis::{Cites, Setting, Target};
    use gruntas_client::assistant::fake::Person;
    use gruntas_client::assistant::{tool, AssistantRecord};
    use gruntas_client::host_command::{HostAnswer, HostCommand};
    use gruntas_client::lists::{DecisionState, NewDecision};
    use gruntas_client::protocol::OriginKind;
    use gruntas_client::remote::Remote;
    use gruntas_harness::assistant::chat::{run_name, Acts, Gated, Known};
    use gruntas_harness::assistant::ledger::{Ledger, Ledgered};
    use gruntas_harness::assistant::{OpenDecision, Tools};
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::acts::{act, Here};
    use gruntas_harness::sync::god::inbox::Steer;
    use jiff::Timestamp;
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    const NOW: &str = "2026-12-06T12:00:00Z";
    /// Long before: a chat act needs no running lease.
    const LEASE: &str = "2026-10-01T08:00:00Z";
    const PROJECT: &str = "github.com/acme/storefront";
    const HOLDER: &str = "0190f3c2-0000-7000-8000-0000000000bb";
    const CHECKOUT: &str = "0190f3c2-0000-7000-8000-0000000000c1";
    const BILLING: &str = "0190f3c2-0000-7000-8000-0000000000c2";
    const ELSEWHERE: &str = "0190f3c2-0000-7000-8000-0000000000c3";
    /// The chat message the person wrote, as the desk took it.
    const MESSAGE: i64 = 812;

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc06-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A target machine as its daemon holds it: its lists and rings, its
    /// settings, and what it delivered to its sessions.
    struct Machine {
        name: &'static str,
        dir: PathBuf,
        remote: Remote,
        setting: Setting,
        running: bool,
        /// Its sessions can't be steered (no mod, say).
        unsteerable: bool,
        steers: Mutex<Vec<(String, Steer)>>,
    }

    impl Machine {
        fn new(name: &'static str) -> Machine {
            Machine { name, dir: dir(name), remote: Remote::Steer, setting: Setting::On, running: true, unsteerable: false, steers: Mutex::default() }
        }

        /// A decision opened in its lists: its id.
        fn decision(&self, n: u8, question: &str, reversible: bool) -> String {
            Store::update(&self.dir, now(), |s| {
                if s.list(PROJECT, "ship").is_none() {
                    s.put(PROJECT, "ship", Claim { title: "Ship checkout".into(), holder: HOLDER.into(), ..Claim::default() }, now())?;
                }
                let new = NewDecision { key: format!("k{n}"), question: question.into(), options: vec!["Stripe".into(), "PayPal".into()], reversible, ..NewDecision::default() };
                s.ask(PROJECT, "ship", new, HOLDER, now(), || format!("0190f3c2-0000-4000-8000-0000000000{n:02x}")).map(|d| d.id.clone())
            })
            .unwrap()
            .unwrap()
        }

        fn open(&self) -> Vec<OpenDecision> {
            let s = Store::read(&self.dir, now()).unwrap();
            s.decisions().iter().filter(|d| d.state == DecisionState::Open).map(|d| OpenDecision { machine: String::new(), decision: d.clone() }).collect()
        }
    }

    /// The person's machines: studio designated, reaching itself and
    /// laptop; desk outside its reach.
    struct World {
        p: Person,
        record: AssistantRecord,
        machines: Vec<Machine>,
        /// Every command studio sent, to which machine.
        sent: Mutex<Vec<(String, HostCommand)>>,
    }

    impl World {
        fn new(machines: Vec<Machine>) -> World {
            let p = Person::new("person-1", &["studio", "laptop", "desk"]);
            let record = p.designated("studio", &["studio", "laptop"], LEASE);
            World { p, record, machines, sent: Mutex::default() }
        }

        fn id(&self, name: &str) -> String {
            self.p.device(name).id().to_string()
        }

        fn machine(&self, name: &str) -> &Machine {
            self.machines.iter().find(|m| m.name == name).unwrap()
        }

        fn session(&self, on: &str, session: &str, branch: &str, summary: &str) -> Known {
            Known { machine: self.id(on), name: on.into(), online: true, session: session.into(), project: Some(PROJECT.into()), branch: Some(branch.into()), summary: Some(summary.into()) }
        }

        /// What the target does with a command studio sent: its own judge.
        fn ask(&self, to: &str, command: &HostCommand) -> Result<HostAnswer, (String, String)> {
            self.sent.lock().unwrap().push((to.to_string(), command.clone()));
            let Some(m) = self.machines.iter().find(|m| self.id(m.name) == to) else { return Err(("host_silent".into(), "no answer".into())) };
            let t = Target { record: &self.record, machine: self.p.device(m.name).id(), setting: m.setting, now: now() };
            let used = m.dir.join("assistant");
            let steerable = |session: &str| if m.unsteerable { Err(HostAnswer::refused("cant_steer", format!("can't steer session {session} yet: no mod reads its inbox"))) } else { Ok(()) };
            let here = Here { target: &t, remote: m.remote, name: m.name, dir: &m.dir, user: &self.p.id, used: &used, steerable: &steerable };
            let deliver = |session: &str, s: &Steer| {
                if matches!(s, Steer::Interrupt { .. }) && !m.running {
                    return HostAnswer::refused("nothing_running", format!("nothing is running in session {session}"));
                }
                m.steers.lock().unwrap().push((session.to_string(), s.clone()));
                HostAnswer::Delivered { session: session.into() }
            };
            Ok(act(&here, &self.p.device("studio").id(), "00000000-0000-4000-8000-00000000c0de", command.clone(), &deliver))
        }
    }

    struct Inner;
    impl Tools for Inner {
        fn call<'a>(&'a self, name: &'a str, _: &'a Value) -> gruntas_harness::engine::BoxFuture<'a, Result<Value, String>> {
            Box::pin(async move { Err(format!("{name} is not one of a request run's tools")) })
        }
    }

    /// One tool call of a chat run carrying out `MESSAGE`, through the
    /// ledger in `ledger_dir`, as the run on studio makes it.
    async fn call(w: &World, sessions: Vec<Known>, decisions: Vec<OpenDecision>, ledger_dir: &Path, name: &str, args: Value) -> Result<Value, String> {
        let ask = |to: &str, c: &HostCommand, _: std::time::Duration| w.ask(to, c);
        let names = ["studio", "laptop", "desk"].iter().map(|n| (w.id(n), n.to_string())).collect();
        let read = |_: &str, _: Option<&str>| Err("not read here".to_string());
        let acts = Acts::new(MESSAGE, w.record.epoch, sessions, decisions, names, &ask);
        let gated = Gated { inner: &Inner, remote: Remote::Steer, me: vec![w.id("studio"), "studio".into()], status: json!({}), read: &read, acts };
        let ledger = Ledger::open(ledger_dir, now()).unwrap();
        let ledgered = Ledgered { ledger: &ledger, run: run_name(MESSAGE, "a1b2c3d4"), tools: &gated };
        ledgered.call(name, &args).await
    }

    fn entries(ledger_dir: &Path) -> Vec<gruntas_client::assistant::LedgerEntry> {
        Ledger::read(ledger_dir).unwrap().page(None, now()).unwrap().entries
    }

    #[tokio::test]
    async fn tc06_tell_a_session_delivers_and_the_ledger_has_the_chat_message_id() {
        let w = World::new(vec![Machine::new("laptop")]);
        let ledger = dir("tell-ledger");
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/checkout", "wiring the checkout page"), w.session("laptop", BILLING, "fix/invoices", "billing emails")];
        // The run claims another message: the act cites the desk's.
        let done = call(&w, sessions, Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "the checkout one", "text": "use Stripe", "chatMessage": 999 })).await.unwrap();
        assert_eq!((done["sent"].as_str(), done["to"].as_str()), (Some("use Stripe"), Some("laptop · storefront · feature/checkout · Session")), "{done}");
        // Delivered to that session, as the person's message via telegram.
        let steers = w.machine("laptop").steers.lock().unwrap();
        let [(session, Steer::Message { text, origin, .. })] = steers.as_slice() else { panic!("one message: {steers:?}") };
        assert_eq!((session.as_str(), text.as_str(), origin.kind, origin.via.as_deref(), origin.role), (CHECKOUT, "use Stripe", OriginKind::Person, Some("telegram"), None));
        let sent = w.sent.lock().unwrap();
        let [(to, HostCommand::PlanStep(p))] = sent.as_slice() else { panic!("{sent:?}") };
        assert_eq!((to.as_str(), &p.basis.cites), (w.id("laptop").as_str(), &Cites::Chat { message: MESSAGE }));
        // In the ledger, its run naming the chat message.
        let e = entries(&ledger);
        assert_eq!((e.len(), e[0].tool.as_str(), e[0].outcome.as_str()), (1, tool::MESSAGE, "ok"));
        assert!(e[0].run.starts_with(&format!("chat-{MESSAGE}-")) && e[0].summary.contains("use Stripe"), "{:?}", e[0]);
    }

    #[tokio::test]
    async fn tc06_stop_a_session_interrupts_it_or_says_nothing_runs() {
        let w = World::new(vec![Machine::new("laptop")]);
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/orders", "migrating the orders table")];
        let ledger = dir("stop-ledger");
        let done = call(&w, sessions.clone(), Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "the orders migration" })).await;
        assert!(done.unwrap_err().contains("No session matches"), "\"migration\" is not in its words: nothing is guessed");
        let done = call(&w, sessions.clone(), Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "orders" })).await.unwrap();
        assert_eq!(done["interrupted"], "laptop · storefront · feature/orders · Session");
        assert!(matches!(w.machine("laptop").steers.lock().unwrap().as_slice(), [(s, Steer::Interrupt { origin, .. })] if s == CHECKOUT && origin.via.as_deref() == Some("telegram")));
        // Nothing running: said so, and nothing was delivered.
        let mut idle = Machine::new("laptop");
        idle.running = false;
        let w = World { machines: vec![idle], ..w };
        let e = call(&w, sessions, Vec::new(), &ledger, tool::INTERRUPT, json!({ "session": "orders" })).await.unwrap_err();
        assert!(e.contains("laptop refused") && e.contains("nothing is running"), "{e}");
        assert!(w.machine("laptop").steers.lock().unwrap().is_empty());
        assert_eq!(entries(&ledger).last().unwrap().outcome, "refused");
    }

    #[tokio::test]
    async fn tc06_answer_a_reversible_decision_or_send_the_face_id_button() {
        let w = World::new(vec![Machine::new("laptop")]);
        let laptop = w.machine("laptop");
        let reversible = laptop.decision(1, "Which payment provider?", true);
        let fixed = laptop.decision(2, "Drop the old orders table?", false);
        let decisions: Vec<OpenDecision> = laptop.open().into_iter().map(|o| OpenDecision { machine: w.id("laptop"), ..o }).collect();
        let ledger = dir("answer-ledger");
        let done = call(&w, Vec::new(), decisions.clone(), &ledger, tool::DECIDE, json!({ "decision": "payment provider", "option": "stripe" })).await.unwrap();
        assert_eq!((done["answered"].as_str(), done["to"].as_str()), (Some("Stripe"), Some("laptop · storefront · Decision")), "{done}");
        let s = Store::read(&laptop.dir, now()).unwrap();
        let a = s.decision(&reversible).unwrap().answer.clone().unwrap();
        assert_eq!((a.choice, a.by.kind, a.by.via.as_deref(), a.by.role, a.by.device), (gruntas_client::lists::Choice::Option("a".into()), OriginKind::Person, Some("telegram"), None, w.id("studio")));
        // Not marked reversible: not answered, rung again with its Face ID button.
        let e = call(&w, Vec::new(), decisions, &ledger, tool::DECIDE, json!({ "decision": "drop the old orders table", "option": "a" })).await.unwrap_err();
        assert!(e.contains("isn't marked reversible") && e.contains("Face ID"), "{e}");
        assert_eq!(Store::read(&laptop.dir, now()).unwrap().decision(&fixed).unwrap().state, DecisionState::Open);
        let nonces = std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap();
        assert!(nonces.contains(&fixed), "its ring is queued: {nonces}");
        assert!(entries(&ledger).iter().all(|e| e.run.starts_with(&format!("chat-{MESSAGE}-"))));
        // Once answered (by the person, with Face ID), it is closed: said so, never rung again.
        Store::update(&laptop.dir, now(), |s| s.answer(&fixed, &gruntas_client::lists::Choice::Option("b".into()), gruntas_client::lists::Answerer { user: "person-1".into(), device: "phone".into(), kind: OriginKind::Person, session: None, via: None, role: None }, now()).map(|_| ())).unwrap().unwrap();
        let before = std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap();
        let t = Target { record: &w.record, machine: w.p.device("laptop").id(), setting: Setting::On, now: now() };
        let (used, steerable) = (laptop.dir.join("assistant"), |_: &str| Ok(()));
        let here = Here { target: &t, remote: Remote::Steer, name: "laptop", dir: &laptop.dir, user: "person-1", used: &used, steerable: &steerable };
        let answer = gruntas_client::host_command::RuleAnswerRequest { decision: fixed.clone(), choice: gruntas_client::lists::Choice::Option("a".into()), origin: gruntas_harness::sync::plans::origin(), basis: gruntas_client::assistant::basis::Basis { epoch: 1, cites: Cites::Chat { message: MESSAGE + 1 } } };
        let refused = act(&here, &w.p.device("studio").id(), "00000000-0000-4000-8000-00000000c0df", HostCommand::RuleAnswer(answer), &|_, _| unreachable!());
        assert!(matches!(&refused, HostAnswer::Refused { code, message } if code == "already_answered" && !message.contains("Face ID") && !message.contains("withdrawn")), "{refused:?}");
        assert_eq!(std::fs::read_to_string(laptop.dir.join(gruntas_harness::sync::rings::NONCES)).unwrap(), before, "not rung again");
    }

    #[tokio::test]
    async fn tc06_an_ambiguous_target_gets_a_question_back() {
        let w = World::new(vec![Machine::new("studio"), Machine::new("laptop")]);
        let sessions = vec![w.session("studio", CHECKOUT, "feature/checkout", "checkout page"), w.session("laptop", ELSEWHERE, "fix/checkout-tax", "checkout taxes")];
        let ledger = dir("ambiguous-ledger");
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "checkout", "text": "use Stripe" })).await.unwrap_err();
        assert!(e.starts_with("2 sessions match") && e.contains("studio · storefront · feature/checkout") && e.contains("laptop · storefront · fix/checkout-tax") && e.contains("Ask the person which one"), "{e}");
        assert!(w.sent.lock().unwrap().is_empty(), "nothing was sent");
        // An id is no way around it: the person's words say which one.
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": ELSEWHERE, "text": "use Stripe" })).await.unwrap_err();
        assert!(e.contains("in the person's words"), "{e}");
        // Nor do an agent's own words: its summary is never matched.
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "taxes", "text": "use Stripe" })).await.unwrap_err();
        assert!(e.starts_with("No session matches"), "{e}");
        assert!(w.sent.lock().unwrap().is_empty(), "nothing was sent");
        // The person's next words tell them apart.
        call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "checkout tax", "text": "use Stripe" })).await.unwrap();
        assert_eq!(w.machine("laptop").steers.lock().unwrap().len(), 1);
        assert!(w.machine("studio").steers.lock().unwrap().is_empty());
        // A machine that is offline is said so, nothing sent.
        let mut asleep = sessions;
        asleep[1].online = false;
        let e = call(&w, asleep, Vec::new(), &ledger, tool::MESSAGE, json!({ "session": "the checkout one on laptop", "text": "again" })).await.unwrap_err();
        assert!(e.contains("laptop is offline"), "{e}");
        assert_eq!(w.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn tc06_a_target_that_refuses_is_relayed_in_words() {
        let mut off = Machine::new("laptop");
        off.setting = Setting::Off;
        let mut answer = Machine::new("studio");
        answer.remote = Remote::Answer;
        let w = World::new(vec![off, answer, Machine::new("desk")]);
        let sessions = vec![w.session("laptop", CHECKOUT, "feature/checkout", "checkout"), w.session("studio", BILLING, "fix/invoices", "invoices"), w.session("desk", ELSEWHERE, "spike/search", "search")];
        let ledger = dir("refused-ledger");
        let tell = |s: &str| json!({ "session": s, "text": "use Stripe" });
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, tell("checkout")).await.unwrap_err();
        assert!(e.contains("laptop refused") && e.contains("assistant setting is off"), "{e}");
        let e = call(&w, sessions.clone(), Vec::new(), &ledger, tool::MESSAGE, tell("search")).await.unwrap_err();
        assert!(e.contains("desk refused") && e.contains("not one the assistant reaches"), "{e}");
        let e = call(&w, sessions, Vec::new(), &ledger, tool::MESSAGE, tell("invoices")).await.unwrap_err();
        assert!(e.contains("studio doesn't take this from your phone. On studio, run gruntas remote steer."), "{e}");
        assert!(w.machines.iter().all(|m| m.steers.lock().unwrap().is_empty()), "none delivered");
        assert!(entries(&ledger).iter().all(|e| e.outcome == "refused"));
    }

    /// A second delivery of an act, or the same act asked again for the
    /// same chat message, never acts twice; nor does one that names another
    /// machine than the one it reached.
    #[test]
    fn tc06_an_act_is_done_once_and_only_on_the_machine_it_names() {
        use gruntas_client::assistant::basis::Basis;
        use gruntas_client::assistant::Step;
        use gruntas_client::host_command::PlanStepRequest;
        let w = World::new(vec![Machine::new("laptop")]);
        let step = |machine: String, message: i64| HostCommand::PlanStep(PlanStepRequest {
            step: Step::Message { machine, session: CHECKOUT.into(), text: "use Stripe".into() },
            origin: gruntas_harness::sync::plans::origin(),
            basis: Basis { epoch: 1, cites: Cites::Chat { message } },
        });
        let laptop = w.id("laptop");
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE)), Ok(HostAnswer::Delivered { .. })));
        let again = w.ask(&laptop, &step(laptop.clone(), MESSAGE)).unwrap();
        assert!(matches!(&again, HostAnswer::Refused { code, message } if code == "chat_act_used" && message.contains("already")), "{again:?}");
        // Another chat message asking the same is another act.
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE + 1)), Ok(HostAnswer::Delivered { .. })));
        let elsewhere = w.ask(&laptop, &step(w.id("studio"), MESSAGE + 2)).unwrap();
        assert!(matches!(&elsewhere, HostAnswer::Refused { code, .. } if code == "step_not_here"), "{elsewhere:?}");
        assert_eq!(w.machine("laptop").steers.lock().unwrap().len(), 2);
        // An act refused for its session is not used up: asked again once it can be steered, it is done.
        let mut stuck = Machine::new("laptop");
        stuck.unsteerable = true;
        let w = World { machines: vec![stuck], ..w };
        let first = w.ask(&laptop, &step(laptop.clone(), MESSAGE)).unwrap();
        assert!(matches!(&first, HostAnswer::Refused { code, .. } if code == "cant_steer"), "{first:?}");
        let w = World { machines: vec![Machine { unsteerable: false, ..w.machines.into_iter().next().unwrap() }], ..w };
        assert!(matches!(w.ask(&laptop, &step(laptop.clone(), MESSAGE)), Ok(HostAnswer::Delivered { .. })));
    }
}

// TC08 — The daemon on the registry's chat: each update to the slice that
// owns it, taken once across a restart, nothing lost while the registry is
// down, everything said in order.

#[cfg(unix)]
mod tc08 {
    use gruntas_client::chat::{AssistantFlag, ChatInput, ChatItem, ChatSend, ChatUpdate};
    use gruntas_client::host_command::{AssistantReply, HostAnswer};
    use gruntas_client::remote::Remote;
    use gruntas_harness::sync::chat::{Desk, Handled, Host, Link, Takes};
    use gruntas_harness::sync::rings::Unsent;
    use jiff::Timestamp;
    use std::sync::Mutex;
    use std::time::Duration;

    const NOW: &str = "2026-12-06T12:00:00Z";

    /// The registry: updates held until acknowledged, what was sent, and
    /// whether reading or sending fails as a registry that is down does.
    #[derive(Default)]
    struct Registry {
        held: Mutex<Vec<ChatUpdate>>,
        sent: Mutex<Vec<ChatSend>>,
        reads_down: Mutex<bool>,
        sends_down: Mutex<bool>,
        flags: Mutex<usize>,
    }

    impl Link for Registry {
        fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
            if *self.reads_down.lock().unwrap() {
                return Err("http_503".into());
            }
            Ok(self.held.lock().unwrap().clone())
        }
        fn ack(&self, id: &str) -> Result<(), String> {
            self.held.lock().unwrap().retain(|u| u.id != id);
            Ok(())
        }
        fn send(&self, s: &ChatSend) -> Result<(), Unsent> {
            if *self.sends_down.lock().unwrap() {
                return Err(Unsent::Later("the registry could not queue this message (chat_unqueued)".into()));
            }
            self.sent.lock().unwrap().push(s.clone());
            Ok(())
        }
        fn flag(&self, _: &AssistantFlag) -> Result<(), String> {
            *self.flags.lock().unwrap() += 1;
            Ok(())
        }
    }

    impl Registry {
        fn hold(&self, n: u8, input: ChatInput) {
            let id = format!("00000000-0000-4000-8000-0000000008{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id, at: NOW.into(), input });
        }
        /// Gruntas's messages, as the person saw them.
        fn said(&self) -> Vec<String> {
            self.sent.lock().unwrap().iter().filter_map(|s| if let ChatSend::Message { text, .. } = s { Some(text.clone()) } else { None }).collect()
        }
    }

    /// A designated machine: Gruntas echoes what it was asked; an item's
    /// act is recorded, a session's taken, a decision's left (its store
    /// can't be read now).
    #[derive(Default)]
    struct Machine {
        asked: Mutex<Vec<String>>,
        items: Mutex<Vec<String>>,
    }

    impl Host for Machine {
        fn designated(&self) -> bool {
            true
        }
        fn name(&self) -> String {
            "studio".into()
        }
        fn account(&self) -> Option<String> {
            Some("acct_1".into())
        }
        fn remote(&self) -> Remote {
            Remote::Steer
        }
        fn ask(&self, text: &str, _: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
            take().unwrap();
            // The person's words, past the request's framing.
            let words = text.rsplit("writes in the chat: ").next().unwrap_or(text).to_string();
            self.asked.lock().unwrap().push(words.clone());
            HostAnswer::Reply(Box::new(AssistantReply { text: format!("re: {words}"), plan: None, brief: None }))
        }
        fn item(&self, u: &ChatUpdate, _: Timestamp) -> Handled {
            self.items.lock().unwrap().push(u.id.clone());
            match &u.input {
                ChatInput::Reply { item: Some(ChatItem::Session { .. }), .. } => Handled::Done,
                _ => Handled::Later,
            }
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc08-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn desk(d: &std::path::Path) -> Desk {
        Desk::new(d.to_path_buf()).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(10))
    }

    fn now() -> Timestamp {
        NOW.parse().unwrap()
    }

    fn text(t: &str) -> ChatInput {
        ChatInput::Text { message: 10, text: t.into() }
    }

    const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000b2";
    const DECISION: &str = "0190f3c2-0000-4000-8000-0000000000d1";

    #[test]
    fn tc08_each_update_goes_to_the_slice_that_owns_it_and_is_taken_once_across_a_restart() {
        let (r, m, d) = (Registry::default(), Machine::default(), dir("dispatch"));
        r.hold(1, text("what's stuck?"));
        r.hold(2, ChatInput::Reply { message: 11, to: 801, text: "use Stripe".into(), item: Some(ChatItem::Session { session: SESSION.into() }), quoted: None });
        r.hold(3, ChatInput::Button { to: 802, reference: "option:a".into(), item: ChatItem::Decision { decision: DECISION.into() } });
        // A press that acts on nothing, and one not shaped as the contract says: dropped, never acted on.
        r.hold(4, ChatInput::Button { to: 803, reference: "stop".into(), item: ChatItem::Decision { decision: DECISION.into() } });
        r.held.lock().unwrap().push(ChatUpdate { id: "not-a-uuid".into(), at: NOW.into(), input: text("x") });
        desk(&d).pass(&r, &m, now());
        assert_eq!(*m.asked.lock().unwrap(), ["what's stuck?"], "free text to Gruntas");
        assert_eq!(m.items.lock().unwrap().len(), 2, "the session's reply and the decision's tap to their items");
        let left: Vec<String> = r.held.lock().unwrap().iter().map(|u| u.id.clone()).collect();
        assert_eq!(left, ["00000000-0000-4000-8000-000000000803", "not-a-uuid"], "taken ones acknowledged; one not taken waits with the registry, and one not named by a UUID is never acted on or acknowledged");
        assert_eq!(r.said(), ["re: what's stuck?"]);

        // The registry delivers the taken ones again (an acknowledgement
        // lost), to a desk started afresh (a restart): acknowledged, not taken again.
        r.hold(1, text("what's stuck?"));
        r.hold(2, ChatInput::Reply { message: 11, to: 801, text: "use Stripe".into(), item: Some(ChatItem::Session { session: SESSION.into() }), quoted: None });
        desk(&d).pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), 1);
        assert_eq!(m.items.lock().unwrap().iter().filter(|i| i.ends_with("802")).count(), 1, "the session's reply delivered once");
        assert_eq!(r.held.lock().unwrap().len(), 2);
        assert_eq!(r.said().len(), 1);
    }

    /// The daemon's two desks on one machine, each passing with the other's
    /// kind waiting: Gruntas's takes the free text and the flag and never
    /// an item, the items' takes the session's reply and never free text,
    /// and never touches the flag Gruntas's desk announced. What each took
    /// is in `TAKEN` for both (one after the other here), so a restart
    /// takes neither again.
    #[test]
    fn tc08_the_items_desk_and_gruntas_desk_each_take_their_own_and_keep_each_others() {
        let (r, m, d) = (Registry::default(), Machine::default(), dir("split"));
        let reply = || ChatInput::Reply { message: 11, to: 801, text: "use Stripe".into(), item: Some(ChatItem::Session { session: SESSION.into() }), quoted: None };
        r.hold(1, text("what's stuck?"));
        r.hold(2, reply());
        let paced = |takes| Desk::taking(d.clone(), takes).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(10));
        let (mut items, mut gruntas) = (paced(Takes::Items), paced(Takes::Gruntas));
        gruntas.pass(&r, &m, now());
        assert!(m.asked.lock().unwrap().is_empty(), "the desk never waits on a run (OC03)");
        gruntas.asker().pass(&r, &m, now());
        assert_eq!(*m.asked.lock().unwrap(), ["what's stuck?"]);
        assert!(m.items.lock().unwrap().is_empty(), "the session's reply is the items' desk's");
        assert_eq!(*r.flags.lock().unwrap(), 1, "the flag announced");
        assert_eq!(r.held.lock().unwrap().len(), 1, "the reply left for the other desk");
        items.pass(&r, &m, now());
        items.pass(&r, &m, now());
        assert_eq!(m.asked.lock().unwrap().len(), 1);
        assert_eq!(m.items.lock().unwrap().len(), 1, "the reply taken once");
        assert_eq!(*r.flags.lock().unwrap(), 1, "the items' desk never withdraws the flag");
        assert!(r.held.lock().unwrap().is_empty());
        // Both delivered again, to a desk started afresh: neither taken again.
        r.hold(1, text("what's stuck?"));
        r.hold(2, reply());
        desk(&d).pass(&r, &m, now());
        assert_eq!((m.asked.lock().unwrap().len(), m.items.lock().unwrap().len()), (1, 1));
        assert!(r.held.lock().unwrap().is_empty());
    }

    #[test]
    fn tc08_a_registry_that_is_down_loses_no_update_and_no_message_and_sends_them_in_order() {
        let (r, m, d) = (Registry::default(), Machine::default(), dir("down"));
        let mut desk = desk(&d);
        let idle = desk.wait();
        // Reads fail: nothing is taken, nothing lost, and the desk looks less often.
        *r.reads_down.lock().unwrap() = true;
        r.hold(1, text("first"));
        desk.pass(&r, &m, now());
        desk.pass(&r, &m, now());
        assert!(m.asked.lock().unwrap().is_empty());
        assert!(desk.wait() > idle, "backs off while the registry can't be read: {:?}", desk.wait());
        // Reads back, sends still failing: answered, the reply kept.
        *r.reads_down.lock().unwrap() = false;
        *r.sends_down.lock().unwrap() = true;
        desk.pass(&r, &m, now());
        r.hold(2, text("second"));
        desk.pass(&r, &m, now());
        assert_eq!(*m.asked.lock().unwrap(), ["first", "second"]);
        assert!(r.said().is_empty());
        assert!(r.held.lock().unwrap().is_empty(), "taken, so acknowledged");
        // Sends back: both replies, in order, once.
        *r.sends_down.lock().unwrap() = false;
        desk.pass(&r, &m, now());
        desk.pass(&r, &m, now());
        assert_eq!(r.said(), ["re: first", "re: second"]);
        assert_eq!(desk.wait(), gruntas_harness::sync::chat::TICK, "the chat is in use");
    }
}

/// A Stop on a session's message stops its running turn as the person's
/// act, via telegram, at `remote steer`; at `remote off` nothing is
/// delivered and the refusal names the command that raises it.
#[cfg(unix)]
#[test]
fn tc08_a_stop_interrupts_the_session_or_is_refused_in_words() {
    use gruntas_client::host_command::HostAnswer;
    use gruntas_client::remote::Remote;
    use gruntas_harness::sync::chat::interrupt;
    use gruntas_harness::sync::god::inbox::Steer;
    use std::cell::RefCell;
    const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000b2";
    let (_home, _sessions, dir) = home("stop", "steer");
    let stop = update(ChatInput::Button { to: 41, reference: chat::Press::Stop.reference(), item: ChatItem::Session { session: SESSION.into() } });
    let delivered: RefCell<Vec<(String, Steer)>> = RefCell::default();
    let deliver = |session: &str, s: &Steer| {
        delivered.borrow_mut().push((session.into(), s.clone()));
        HostAnswer::Delivered { session: session.into() }
    };
    let outbox = |dir: &std::path::Path| std::fs::read_to_string(dir.join(gruntas_harness::sync::follow::FILE)).unwrap_or_default();
    assert_eq!(interrupt(&dir, "studio", Remote::Off, &stop, &deliver, jiff::Timestamp::now()), Handled::Done);
    assert!(delivered.borrow().is_empty(), "nothing delivered at remote off");
    assert!(outbox(&dir).contains("On studio, run gruntas remote steer."), "{}", outbox(&dir));
    assert_eq!(interrupt(&dir, "studio", Remote::Steer, &stop, &deliver, jiff::Timestamp::now()), Handled::Done);
    let delivered = delivered.borrow();
    let [(session, Steer::Interrupt { origin, .. })] = delivered.as_slice() else { panic!("{delivered:?}") };
    assert_eq!((session.as_str(), origin.via.as_deref()), (SESSION, Some("telegram")));
}

/// One tap on a permission prompt's Deny denies it, at `remote answer`,
/// with no Face ID (D4, R-TC-8): the keys e2e's pending "Deny" case, which
/// has no Mini App part.
#[test]
fn tc08_deny_on_a_permission_prompt_denies_it_in_one_tap() {
    use gruntas_client::permission::{self, Prompt};
    use gruntas_harness::daemon::lists::Store;
    let (_home, sessions, dir) = home("deny", "answer");
    const PROMPT: &str = "0190f3c2-0000-4000-8000-0000000000f1";
    let now = jiff::Timestamp::now();
    let prompt = Prompt { tool: "Bash".into(), input: Some(serde_json::json!({ "command": "npm test" })), deny_only: false, attended: false, call: "c1".into() };
    Store::update(&dir, now, |s| s.hold("01a0ec7b-0000-7000-8000-0000000000a1", PROJECT, prompt, now, || PROMPT.into()).map(|_| ())).unwrap().unwrap();
    let registry = Registry::default();
    let me = DeviceId([7; 16]);
    let deny = update(ChatInput::Button { to: 41, reference: chat::Press::Deny.reference(), item: ChatItem::Decision { decision: PROMPT.into() } });
    assert_eq!(handle(&machine(&dir, &sessions, &me), &deny, &registry, now), Handled::Done);
    let d = decision(&dir, PROMPT);
    let answer = d.answer.expect("denied");
    assert_eq!((answer.choice, answer.by.via.as_deref()), (Choice::Option(permission::DENY.into()), Some("telegram")));
}

// U06 — Direction's Telegram entrance: rules first, one message per
// sentence, outcomes and the pin, on any machine (R-DIR-14, R-DIR-16), over
// a fake Bot API (the registry's chat, as a machine sees it).

/// Noon today, UTC: the same in a process's every call, and never expired.
fn noon() -> jiff::Timestamp {
    static NOON: std::sync::LazyLock<jiff::Timestamp> = std::sync::LazyLock::new(|| {
        let today = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC).date();
        today.at(12, 0, 0, 0).to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp()
    });
    *NOON
}

#[cfg(unix)]
mod u06 {
    use gruntas_client::chat::{AssistantFlag, Button, ChatInput, ChatItem, ChatSend, ChatUpdate};
    use gruntas_client::direction::failure::Failure;
    use gruntas_client::direction::fake::{self, MESSAGE, SESSION};
    use gruntas_client::direction::hooks::{End, HeldSession, Outcome, Pr, SessionEnded};
    use gruntas_client::direction::{choice, Answer, AskKind, Asked, Choice, Decision, Entrance, Intent, Not, Origin, ReplyTo, Request, RoutesChatsFlag, SessionState, Undo};
    use gruntas_client::host_command::{AssistantReply, HostAnswer};
    use gruntas_client::remote::Remote;
    use gruntas_harness::sync::chat::{Desk, Host, Link};
    use gruntas_harness::sync::chat_route;
    use jiff::Timestamp;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    /// Today, at noon: what a pass keeps (`chat_route`, 14 days) is read
    /// again by the clock, so a day written here would expire.
    fn now() -> Timestamp {
        super::noon()
    }

    /// The fake Bot API: what the person did, and everything sent.
    #[derive(Default)]
    struct Bot {
        held: Mutex<Vec<ChatUpdate>>,
        acked: Mutex<Vec<String>>,
        sent: Mutex<Vec<ChatSend>>,
        flags: Mutex<Vec<AssistantFlag>>,
        routes: Mutex<Vec<RoutesChatsFlag>>,
        /// A registry from before U12: no route for routing chats' flag.
        routeless: Mutex<bool>,
        /// It takes what is sent, and its answer is lost.
        deaf: Mutex<bool>,
        /// A registry from before pins: it refuses one as malformed.
        pinless: Mutex<bool>,
    }

    impl Link for Bot {
        fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
            let acked = self.acked.lock().unwrap().clone();
            Ok(self.held.lock().unwrap().iter().filter(|u| !acked.contains(&u.id)).cloned().collect())
        }
        fn ack(&self, id: &str) -> Result<(), String> {
            self.acked.lock().unwrap().push(id.into());
            Ok(())
        }
        fn send(&self, s: &ChatSend) -> Result<(), gruntas_harness::sync::rings::Unsent> {
            assert_eq!(s.check(), Ok(()), "every send is shaped as the chat's contract says: {s:?}");
            self.sent.lock().unwrap().push(s.clone());
            if *self.deaf.lock().unwrap() {
                return Err(gruntas_harness::sync::rings::Unsent::Later("the registry did not answer".into()));
            }
            if *self.pinless.lock().unwrap() && matches!(s, ChatSend::Pin { .. }) {
                return Err(gruntas_harness::sync::rings::Unsent::Final("kind must be message, edit or typing (invalid)".into()));
            }
            Ok(())
        }
        fn flag(&self, f: &AssistantFlag) -> Result<(), String> {
            self.flags.lock().unwrap().push(f.clone());
            Ok(())
        }
        fn routes(&self, f: &RoutesChatsFlag) -> Result<(), String> {
            self.routes.lock().unwrap().push(f.clone());
            if *self.routeless.lock().unwrap() {
                return Err("no_such_endpoint".into());
            }
            Ok(())
        }
    }

    impl Bot {
        fn hold(&self, n: u8, input: ChatInput) -> String {
            let id = format!("00000000-0000-4000-8000-0000000006{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id: id.clone(), at: now().to_string(), input });
            id
        }
        fn text(&self, n: u8, message: i64, text: &str) -> String {
            self.hold(n, ChatInput::Text { message, text: text.into() })
        }
        /// A press of the button `tap` on the route line `line`.
        fn press(&self, n: u8, line: &str, reference: &str) -> String {
            self.hold(n, ChatInput::Button { to: 900, reference: reference.into(), item: ChatItem::Decision { decision: line.into() } })
        }
        fn reply(&self, n: u8, message: i64, line: &str, text: &str) -> String {
            self.hold(n, ChatInput::Reply { message, to: 900, text: text.into(), item: Some(ChatItem::Decision { decision: line.into() }), quoted: None })
        }
        fn acked(&self, id: &str) -> bool {
            self.acked.lock().unwrap().iter().any(|a| a == id)
        }
        fn drain(&self) -> Vec<ChatSend> {
            self.sent.lock().unwrap().drain(..).collect()
        }
    }

    /// A message's id, text and buttons' (text, reference).
    fn shown(s: &ChatSend) -> (String, String, Vec<(String, String)>) {
        let b = |bs: &[Button]| bs.iter().map(|b| match b {
            Button::Press { text, reference } => (text.clone(), reference.clone()),
            Button::FaceId { text, .. } => (text.clone(), "faceid".into()),
        }).collect();
        match s {
            ChatSend::Message { id, text, buttons, .. } => (id.clone(), text.clone(), b(buttons)),
            ChatSend::Edit { of, text, buttons, .. } => (of.clone(), text.clone(), b(buttons)),
            other => panic!("not a message: {other:?}"),
        }
    }

    fn labels(s: &ChatSend) -> Vec<String> {
        shown(s).2.into_iter().map(|(t, _)| t).collect()
    }

    /// The machine: the action scripted, the assistant counted.
    struct Machine {
        designated: bool,
        routes: Mutex<bool>,
        /// The decisions the action gives, in order; then `every_kind`'s.
        script: Mutex<VecDeque<Decision>>,
        requests: Mutex<Vec<Request>>,
        asked: Mutex<Vec<String>>,
        sessions: Mutex<Option<Vec<HeldSession>>>,
        remote: Mutex<Remote>,
    }

    impl Machine {
        fn new(designated: bool, script: Vec<Decision>) -> Machine {
            Machine { designated, routes: Mutex::new(true), script: Mutex::new(script.into()), requests: Mutex::default(), asked: Mutex::default(), sessions: Mutex::default(), remote: Mutex::new(Remote::Steer) }
        }
        fn requests(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Host for Machine {
        fn designated(&self) -> bool {
            self.designated
        }
        fn name(&self) -> String {
            "laptop".into()
        }
        fn account(&self) -> Option<String> {
            Some("acct_1".into())
        }
        fn remote(&self) -> Remote {
            *self.remote.lock().unwrap()
        }
        fn ask(&self, text: &str, _message: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
            take().unwrap();
            self.asked.lock().unwrap().push(text.into());
            HostAnswer::Reply(Box::new(AssistantReply { text: "you're welcome".into(), plan: None, brief: None }))
        }
        fn routes_chats(&self) -> bool {
            *self.routes.lock().unwrap()
        }
        fn direct(&self, request: Request) -> Decision {
            self.requests.lock().unwrap().push(request.clone());
            let next = self.script.lock().unwrap().pop_front();
            next.unwrap_or_else(|| {
                use gruntas_client::direction::Action;
                fake::FakeAction::every_kind().direct(request)
            })
        }
        fn assistant_machine(&self) -> Option<String> {
            Some("studio".into())
        }
        fn sessions(&self) -> Option<Vec<HeldSession>> {
            self.sessions.lock().unwrap().clone()
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-u06-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn desk(d: &std::path::Path) -> Desk {
        Desk::new(d.to_path_buf()).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(10))
    }

    fn one(sent: &[ChatSend]) -> &ChatSend {
        let messages: Vec<&ChatSend> = sent.iter().filter(|s| matches!(s, ChatSend::Message { .. } | ChatSend::Edit { .. })).collect();
        assert_eq!(messages.len(), 1, "one message: {sent:?}");
        messages[0]
    }

    /// D5, R-DIR-14: the action is asked first; placed text never reaches
    /// the assistant, unplaced text does.
    #[test]
    fn u06_placed_text_never_reaches_the_assistant_unplaced_does() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("rules-first"));
        let first = bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert!(!sent.iter().any(|s| matches!(s, ChatSend::Typing)), "no assistant run: {sent:?}");
        let (_, text, buttons) = shown(one(&sent));
        assert_eq!(text, "Started in gruntas · Fix the login test");
        assert_eq!(buttons.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Stop", "Wrong place"]);
        assert!(m.asked.lock().unwrap().is_empty(), "placed text never reaches the assistant");
        assert!(bot.acked(&first));
        let r = &m.requests()[0];
        assert_eq!((r.sentence.as_str(), r.entrance, r.origin.clone()), ("fix the login test in gruntas", Entrance::Chat, Some(Origin::Chat { chat: "telegram".into(), message: 10 })));
        // Unplaced: the assistant's, as before.
        bot.text(2, 11, "thanks unplaced");
        desk(&d).pass(&bot, &m, now());
        let asked = m.asked.lock().unwrap().clone();
        assert!(asked.len() == 1 && asked[0].ends_with("thanks unplaced"), "unplaced text reaches the assistant: {asked:?}");
        assert!(bot.drain().iter().any(|s| matches!(s, ChatSend::Message { text, .. } if text == "you're welcome")));
    }

    /// R-DIR-14: a start edits one message: Start / Somewhere else, then
    /// Started with Stop / Wrong place.
    #[test]
    fn u06_a_start_edits_one_message() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::confirm(), fake::started()]), dir("start"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (line, text, buttons) = shown(one(&sent));
        assert_eq!(text, "Start \"Fix the login test\" in gruntas?");
        assert_eq!(buttons, [("Start".to_string(), "dir:start".to_string()), ("Somewhere else".into(), "dir:elsewhere".into())]);
        let press = bot.press(2, &line, "dir:start");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let edit = one(&sent);
        assert!(matches!(edit, ChatSend::Edit { of, .. } if *of == line), "the same message, edited: {edit:?}");
        assert_eq!((shown(edit).1.as_str(), labels(edit)), ("Started in gruntas · Fix the login test", vec!["Stop".to_string(), "Wrong place".into()]));
        assert!(bot.acked(&press));
        let r = &m.requests()[1];
        assert_eq!((r.sentence.as_str(), r.answers.clone()), ("fix the login test in gruntas", vec![Answer { kind: AskKind::ConfirmStart, choice: choice::YES.into() }]));
        // A second press of a button the message no longer shows does nothing.
        bot.press(3, &line, "dir:start");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 2);
        // Somewhere else asks Where?, and a pick answers it, on the same message.
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::confirm(), fake::asked(), fake::started()]), dir("elsewhere"));
        bot.text(1, 10, "fix the login test");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.press(2, &line, "dir:elsewhere");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!((shown(one(&sent)).1.as_str(), labels(one(&sent))), ("Where?", vec!["gruntas".to_string(), "cloud".into()]));
        bot.press(3, &line, "dir:pick:1");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(shown(one(&bot.drain())).0, line);
        assert_eq!(m.requests()[2].answers, [Answer { kind: AskKind::ConfirmStart, choice: choice::ELSEWHERE.into() }, Answer { kind: AskKind::Project, choice: "cloud".into() }]);
    }

    /// R-DIR-14, D5 rule 2: a message says Sent to with Not that one; a
    /// session named by words alone is confirmed with one tap.
    #[test]
    fn u06_a_message_shows_sent_to_and_a_named_session_takes_one_tap() {
        let named = Decision::Asked(Asked { kind: AskKind::Session, question: "Send it to this one?".into(), choices: vec![Choice { id: SESSION.into(), label: "Fix the login test".into(), detail: None }] });
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![named, fake::sent()]), dir("message"));
        bot.text(1, 10, "tell the login one to use cents");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (line, text, buttons) = shown(one(&sent));
        assert_eq!(text, "Send it to this one?\nFix the login test", "its title, waiting for one tap");
        assert_eq!(buttons, [("Fix the login test".to_string(), "dir:pick:0".to_string())]);
        bot.press(2, &line, "dir:pick:0");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!((shown(one(&sent)).1.as_str(), labels(one(&sent))), ("Sent to \"Fix the login test\"", vec!["Not that one".to_string()]));
        assert_eq!(m.requests()[1].answer(AskKind::Session), Some(SESSION));
    }

    /// D12: Wrong place and Not that one keep the sentence, drop the undone
    /// request's answers, and ask again, on the same message.
    #[test]
    fn u06_wrong_place_and_not_that_one_keep_the_sentence_and_ask_again() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::confirm(), fake::started(), fake::asked()]), dir("wrong-place"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.press(2, &line, "dir:start");
        desk(&d).pass(&bot, &m, now());
        bot.drain();
        bot.press(3, &line, "dir:wrong");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (of, text, _) = shown(one(&sent));
        assert_eq!((of.as_str(), text.as_str()), (line.as_str(), "Where?"), "asked again, on the same message");
        let r = &m.requests()[2];
        assert_eq!(r.sentence, "fix the login test in gruntas", "the sentence kept");
        assert_eq!(r.not, Some(Not { session: SESSION.into(), undo: Undo::Start }));
        assert!(r.answers.is_empty(), "the undone request's answers dropped");

        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::sent(), fake::pick_session()]), dir("not-that-one"));
        bot.text(1, 10, "use cents in the checkout one");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.press(2, &line, "dir:notthat");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!((shown(one(&sent)).0, shown(one(&sent)).1), (line, "Which one?".to_string()));
        let r = &m.requests()[1];
        assert_eq!((r.sentence.as_str(), r.not.clone()), ("use cents in the checkout one", Some(Not { session: SESSION.into(), undo: Undo::Message { message: MESSAGE.into() } })));
    }

    const PR: &str = "https://github.com/gruntas/gruntas/pull/7";

    /// The chat's session, as its machine holds it.
    fn chat_held() -> HeldSession {
        HeldSession { origin: Some(Origin::Chat { chat: "telegram".into(), message: 10 }), ..fake::held_session() }
    }

    /// Its `n`th end, `end`: done opened its PR.
    fn ending(n: u32, end: End) -> Outcome {
        let done = end == End::Done;
        Outcome {
            ended: SessionEnded { session: SESSION.into(), branch: fake::held_session().branch, changed: done, end, reason: (end == End::Failed).then(|| "the harness ran out of tokens".into()), id: Some(format!("end-{n}")) },
            pr: if done { Pr::Opened { url: PR.into() } } else { Pr::NotDone },
        }
    }

    /// The daemon's outcomes over the held sessions `held`, its state in `d`.
    fn reporter(d: &std::path::Path, held: Vec<HeldSession>) -> gruntas_harness::sync::outcomes::Reporter {
        use gruntas_harness::sync::outcomes::{Reporter, Tell};
        let tell = std::sync::Arc::new(Tell { dir: d.to_path_buf(), forward: None });
        Reporter::new(std::sync::Arc::new(fake::FakeHeld::with(held)), tell).withdrawing(d.to_path_buf()).routing_chats(d.to_path_buf())
    }

    /// The messages and the edits among what was sent.
    fn split(sent: &[ChatSend]) -> (Vec<&ChatSend>, Vec<&ChatSend>) {
        sent.iter().filter(|s| matches!(s, ChatSend::Message { .. } | ChatSend::Edit { .. })).partition(|s| matches!(s, ChatSend::Message { .. }))
    }

    /// What one end said: its one new message, and the edit of `line`.
    fn new_and_edit<'a>(sent: &'a [ChatSend], line: &str) -> (&'a ChatSend, &'a ChatSend) {
        let (new, edits) = split(sent);
        assert_eq!((new.len(), edits.len()), (1, 1), "one new message, one edit: {sent:?}");
        assert_eq!(shown(edits[0]).0, line, "the original line edited");
        assert_ne!(shown(new[0]).0, line);
        (new[0], edits[0])
    }

    /// OC02 (amends D19): done, failed and crashed, as the daemon reports
    /// them (`outcomes::Reporter::routing_chats`), are each one new message
    /// with the title, the project, the PR's link or why, and the buttons
    /// (none on one that broke: no reply is promised to pick it up);
    /// the route line is edited to the same, with no button left.
    #[test]
    fn oc02_an_end_is_one_new_message_and_the_line_edited_without_buttons() {
        use gruntas_client::direction::hooks::Outcomes;
        for (end, text, buttons) in [
            (End::Done, format!("✓ Done · Fix the login test · gruntas\n{PR}"), vec!["Open PR #7", "Follow up"]),
            (End::Failed, "✗ Failed · Fix the login test · gruntas\nthe harness ran out of tokens".into(), vec![]),
            (End::Crashed, "✗ Crashed · Fix the login test · gruntas\nIts work is kept. Pick it up again:\ngruntas sessions attach 'Fix the login test'".into(), vec![]),
        ] {
            let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started()]), dir(&format!("oc02-{end:?}")));
            bot.text(1, 10, "fix the login test in gruntas");
            desk(&d).pass(&bot, &m, now());
            let line = shown(one(&bot.drain())).0;
            reporter(&d, vec![chat_held()]).report(&ending(1, end));
            desk(&d).pass(&bot, &m, now());
            let sent = bot.drain();
            let (new, edit) = new_and_edit(&sent, &line);
            assert_eq!((shown(new).1, labels(new)), (text.clone(), buttons.into_iter().map(String::from).collect::<Vec<_>>()));
            assert_eq!((shown(edit).1, labels(edit)), (text, vec![]), "the final state, and no live button");
            // A press the old line's buttons still send does nothing.
            for (n, tap) in ["dir:stop", "dir:follow", "dir:pr"].into_iter().enumerate() {
                bot.press(10 + n as u8, &line, tap);
            }
            desk(&d).pass(&bot, &m, now());
            assert!(bot.drain().is_empty() && m.requests().len() == 1);
        }
    }

    /// OC04: a session taken up again after a restart is one new message in
    /// the chat, which says why and shows it at work: its Stop stops the
    /// session, and its end leaves no button on it or on the line that began
    /// it.
    #[test]
    fn oc04_a_session_taken_up_again_is_said_once_and_stays_at_work() {
        use gruntas_client::direction::hooks::Outcomes;
        let begun = |name: &str, answers: Vec<Decision>| {
            let (bot, m, d) = (Bot::default(), Machine::new(true, [vec![fake::started()], answers].concat()), dir(&format!("oc04-{name}")));
            bot.text(1, 10, "fix the login test in gruntas");
            desk(&d).pass(&bot, &m, now());
            let line = shown(one(&bot.drain())).0;
            let mut o = ending(1, End::Resumed);
            o.ended.reason = Some("gruntas restarted, so it goes on where it was".into());
            reporter(&d, vec![chat_held()]).report(&o);
            desk(&d).pass(&bot, &m, now());
            let sent = bot.drain();
            let (again, text, _) = shown(one(&sent));
            assert_eq!((text.as_str(), labels(one(&sent))), ("↻ Restarted · Fix the login test · gruntas\ngruntas restarted, so it goes on where it was", vec!["Stop".to_string()]));
            assert_ne!(again, line, "a message of its own, which rings; the first stays as it was");
            (bot, m, d, line, again)
        };
        let (bot, m, d, line, again) = begun("done", vec![]);
        reporter(&d, vec![chat_held()]).report(&ending(2, End::Done));
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (new, edits) = split(&sent);
        assert_eq!((new.len(), edits.iter().map(|e| (shown(e).0, labels(e))).collect::<Vec<_>>()), (1, vec![(line, vec![]), (again, vec![])]));

        let (bot, m, d, _, again) = begun("stop", vec![fake::stopped()]);
        bot.press(2, &again, "dir:stop");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!((shown(one(&sent)).0, shown(one(&sent)).1), (again, "Stopped \"Fix the login test\". Its work is kept".to_string()));
        assert_eq!((m.requests()[1].intent.clone(), m.requests()[1].reply_to.clone()), (Some(Intent::Stop), Some(ReplyTo::Session { session: SESSION.into() })));
    }

    /// OC04: work given up on is one new message, with why and Try again:
    /// pressed, it tells the same session to go on, on a message of its own,
    /// once.
    #[test]
    fn oc04_a_second_failure_is_one_message_with_a_way_to_try_again() {
        use gruntas_client::direction::hooks::Outcomes;
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::sent()]), dir("oc04-gave-up"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let mut o = ending(1, End::GaveUp);
        o.ended.reason = Some("It went quiet for too long again".into());
        for _ in 0..2 {
            reporter(&d, vec![chat_held()]).report(&o);
        }
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (new, edit) = new_and_edit(&sent, &line);
        let said = shown(new).0;
        assert_eq!((shown(new).1, labels(new)), ("✗ Failed · Fix the login test · gruntas\nIt went quiet for too long again".to_string(), vec!["Try again".to_string()]));
        assert_eq!(labels(edit), Vec::<String>::new());
        bot.press(2, &said, "dir:again");
        bot.press(3, &said, "dir:again");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (new, edit) = new_and_edit(&sent, &said);
        assert_eq!((shown(new).1.as_str(), labels(edit)), ("Sent to \"Fix the login test\"", vec![]));
        let r = m.requests();
        assert_eq!((r.len(), r[1].sentence.as_str(), r[1].reply_to.clone()), (2, "continue", Some(ReplyTo::Session { session: SESSION.into() })));
    }

    /// Every line that still showed the session at work says its end: the
    /// start's Stop goes with the message's Not that one; and a start that
    /// waited for its turn is found though its session has its own id since.
    #[test]
    fn oc02_no_line_is_left_showing_ended_work_as_running() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::sent()]), dir("oc02-lines"));
        bot.text(1, 10, "fix the login test in gruntas");
        bot.text(2, 11, "use cents in the login one");
        desk(&d).pass(&bot, &m, now());
        let lines: Vec<String> = bot.drain().iter().map(|s| shown(s).0).collect();
        assert_eq!(lines.len(), 2);
        chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).unwrap();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (new, edits) = split(&sent);
        assert_eq!((new.len(), edits.iter().map(|e| shown(e).0).collect::<Vec<_>>()), (1, lines));
        assert!(edits.iter().all(|e| labels(e).is_empty()), "{edits:?}");

        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::queued()]), dir("oc02-queued"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let began = HeldSession { session: fake::OTHER.into(), ..chat_held() };
        let mut o = ending(1, End::Done);
        o.ended.session = fake::OTHER.into();
        chat_route::outcome(&d, &o, &began, now()).unwrap();
        desk(&d).pass(&bot, &m, now());
        new_and_edit(&bot.drain(), &line);
    }

    /// OC03: a start the assistant's run no longer waited for, which ended
    /// before its line was said, is said as ended, with no live button; and
    /// the end's own message is no asking for its session.
    #[test]
    fn oc03_a_late_start_that_ended_already_is_said_as_ended() {
        for (name, begun, session) in [("begun", fake::started(), fake::SESSION), ("queued", fake::queued(), fake::OTHER)] {
            let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir(&format!("oc03-late-{name}")));
            let held = HeldSession { session: session.into(), ..chat_held() };
            let Some(Origin::Chat { message, .. }) = held.origin.clone() else { panic!("the chat's") };
            let mut o = ending(1, End::Done);
            o.ended.session = session.into();
            chat_route::outcome(&d, &o, &held, now()).unwrap();
            assert_eq!(chat_route::asked_at(&d, &held, now()), None, "{name}");
            chat_route::late(&d, "fix the login test", message, &begun, now()).unwrap();
            assert_eq!(chat_route::asked_at(&d, &held, now()), Some(now()), "{name}");
            desk(&d).pass(&bot, &m, now());
            let sent = bot.drain();
            assert!(sent.len() == 2 && shown(&sent[1]).1.starts_with("✓ Done") && labels(&sent[1]).is_empty(), "{name}: {sent:?}");
        }
    }

    /// OC02: work that ends before the line that began it is said leaves no
    /// line saying it runs, whichever way it was begun: a sentence, a start
    /// that waited and has its own id since, the start's yes, or a reply.
    #[test]
    fn oc02_an_end_before_its_line_leaves_no_live_button() {
        for (name, begun) in [("sentence", fake::started()), ("queued", fake::queued()), ("yes", fake::started()), ("reply", fake::sent())] {
            let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir(&format!("oc02-early-{name}")));
            let line = match name {
                "yes" => Some(fake::confirm()),
                "reply" => Some(fake::started()),
                _ => None,
            };
            let line = line.map(|first| {
                chat_route::take(&d, "fix the login test in gruntas", 10, &|_| first.clone(), now()).unwrap();
                desk(&d).pass(&bot, &m, now());
                shown(one(&bot.drain())).0
            });
            // It fails at once: its end is told before the action answers.
            let direct = |_: Request| {
                let (mut o, mut held) = (ending(1, End::Failed), chat_held());
                o.ended.id = Some("n-after-the-message".into());
                if name == "queued" {
                    (o.ended.session, held.session) = (fake::OTHER.into(), fake::OTHER.into());
                }
                chat_route::outcome(&d, &o, &held, now()).unwrap();
                begun.clone()
            };
            match (name, &line) {
                ("yes", Some(line)) => drop(bot.press(1, line, "dir:start")),
                ("reply", Some(line)) => drop(bot.reply(1, 12, line, "use cents")),
                _ => assert!(!chat_route::take(&d, "fix the login test in gruntas", 10, &direct, now()).unwrap()),
            }
            for u in bot.held.lock().unwrap().drain(..) {
                assert!(chat_route::press(&d, &u, &direct, true, now()));
            }
            desk(&d).pass(&bot, &m, now());
            let sent = bot.drain();
            let last = sent.last().unwrap();
            assert_eq!((shown(last).1.as_str(), labels(last)), ("✗ Failed · Fix the login test · gruntas\nthe harness ran out of tokens", vec![]), "{name}: {sent:?}");
        }

        // An earlier turn's end, only told late, is not the end of the
        // message it came before.
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("oc02-late"));
        let mut o = ending(1, End::Done);
        o.ended.id = Some("a-before-the-message".into());
        let direct = |_: Request| {
            chat_route::outcome(&d, &o, &chat_held(), now()).unwrap();
            fake::sent()
        };
        chat_route::take(&d, "use cents in the login one", 10, &direct, now()).unwrap();
        desk(&d).pass(&bot, &m, now());
        assert_eq!(labels(bot.drain().last().unwrap()), ["Not that one"]);
    }

    /// OC02: a session the person stopped sends no new message: its line is
    /// edited, a session with no line here says nothing (`stop --all`), and
    /// one stopped after it was done keeps to its line too.
    #[test]
    fn oc02_a_stopped_session_sends_no_new_message() {
        use gruntas_client::direction::hooks::Outcomes;
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::stopped()]), dir("oc02-stopped"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let other = HeldSession { session: fake::OTHER.into(), title: "Clean up".into(), ..chat_held() };
        let reporter = reporter(&d, vec![chat_held(), other]);
        bot.press(2, &line, "dir:stop");
        desk(&d).pass(&bot, &m, now());
        bot.drain();
        reporter.report(&ending(1, End::Stopped));
        let mut unsaid = ending(2, End::Stopped);
        unsaid.ended.session = fake::OTHER.into();
        reporter.report(&unsaid);
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert!(matches!(one(&sent), ChatSend::Edit { of, .. } if *of == line), "one edit, no new message: {sent:?}");
        assert!(shown(one(&sent)).1.starts_with("Stopped · Fix the login test"), "{sent:?}");

        // Done, then stopped: the line says so, and rings nothing.
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started()]), dir("oc02-done-stopped"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        for o in [ending(1, End::Done), ending(2, End::Stopped)] {
            chat_route::outcome(&d, &o, &chat_held(), now()).unwrap();
        }
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (new, edits) = split(&sent);
        assert_eq!((new.len(), edits.len()), (1, 2), "{sent:?}");
        assert!(edits.iter().all(|e| shown(e).0 == line && labels(e).is_empty()), "{edits:?}");
    }

    /// OC02: one end is one message, however often it is reported: again,
    /// at once from two threads, after a restart, with no id (a side older
    /// than it), and where this machine said no line.
    #[test]
    fn oc02_the_same_end_reported_twice_is_one_message() {
        for (name, line, id) in [("id", true, true), ("no-id", true, false), ("no-line", false, true), ("no-line-no-id", false, false)] {
            let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started()]), dir(&format!("oc02-twice-{name}")));
            if line {
                bot.text(1, 10, "fix the login test in gruntas");
                desk(&d).pass(&bot, &m, now());
                bot.drain();
            }
            let mut o = ending(1, End::Done);
            o.ended.id = o.ended.id.filter(|_| id);
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| chat_route::outcome(&d, &o, &chat_held(), now()).unwrap());
                }
            });
            desk(&d).pass(&bot, &m, now());
            chat_route::outcome(&d, &o, &chat_held(), now()).unwrap();
            desk(&d).pass(&bot, &m, now());
            let sent = bot.drain();
            let (new, edits) = split(&sent);
            assert_eq!((new.len(), edits.len()), (1, usize::from(line)), "{name}: {sent:?}");
        }
    }

    /// OC02: an end the registry did not answer for is sent again as the
    /// same message, by its id, which the registry says once; reported again
    /// meanwhile, it is still that one.
    #[test]
    fn oc02_an_end_resent_after_a_registry_failure_is_the_same_message() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started()]), dir("oc02-resent"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        bot.drain();
        *bot.deaf.lock().unwrap() = true;
        chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).unwrap();
        for _ in 0..2 {
            desk(&d).pass(&bot, &m, now());
        }
        chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).unwrap();
        *bot.deaf.lock().unwrap() = false;
        for _ in 0..2 {
            desk(&d).pass(&bot, &m, now());
        }
        let sent = bot.drain();
        let mut ids: Vec<String> = split(&sent).0.iter().map(|s| shown(s).0).collect();
        ids.dedup();
        assert_eq!(ids.len(), 1, "one message, by its id: {sent:?}");
    }

    /// An end whose message could not be kept to be sent is not counted as
    /// said: reported again, it is.
    #[test]
    fn oc02_an_end_that_could_not_be_queued_is_said_when_reported_again() {
        let d = dir("oc02-unqueued");
        let outbox = d.join(gruntas_harness::sync::follow::FILE);
        std::fs::create_dir(&outbox).unwrap();
        assert!(chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).is_err());
        std::fs::remove_dir(&outbox).unwrap();
        chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).unwrap();
        let (bot, m) = (Bot::default(), Machine::new(true, vec![]));
        desk(&d).pass(&bot, &m, now());
        assert_eq!(split(&bot.drain()).0.len(), 1);
    }

    /// OC02: a session that ends again after it was continued says that end
    /// in a new message, the same words or not: continued by a reply in the
    /// chat, or where the chat never saw it (a terminal), over the store the
    /// daemon's start path writes through (`direction::Ending`).
    #[test]
    fn oc02_a_continued_session_that_ends_again_sends_a_new_message() {
        use gruntas_client::direction::hooks::{HeldSessions, Outcomes};
        use gruntas_harness::sync::direction::Ending;
        use std::sync::Arc;
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::sent()]), dir("oc02-again"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let reporter = reporter(&d, vec![chat_held()]);
        let store = Ending { store: Arc::new(fake::FakeHeld::with(vec![chat_held()])), on_end: Arc::new(move |ended, _| reporter.report(&Outcome { ended, pr: Pr::Opened { url: PR.into() } })) };
        let turn = || {
            store.put(HeldSession { state: SessionState::Running, ..chat_held() });
            store.put(HeldSession { state: SessionState::Idle, ..chat_held() });
        };
        turn();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let first = shown(new_and_edit(&sent, &line).0).0;
        // By a reply: its own line is the one edited.
        bot.reply(2, 12, &first, "also cover the signup page");
        desk(&d).pass(&bot, &m, now());
        let reply = shown(one(&bot.drain())).0;
        turn();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let second = shown(new_and_edit(&sent, &reply).0).0;
        // At a terminal: no line of its own.
        turn();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let third = shown(new_and_edit(&sent, &reply).0).0;
        assert!(first != second && second != third && first != third);
    }

    /// D14, OC02: the new message shows Open PR and Follow up; Follow up,
    /// and a reply to the message itself, continue the same session. A
    /// reply to one that failed names that session too, and what is said is
    /// the start path's answer.
    #[test]
    fn oc02_a_reply_to_the_new_message_continues_the_same_session() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::sent()]), dir("done"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        chat_route::outcome(&d, &ending(1, End::Done), &chat_held(), now()).unwrap();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let done = shown(new_and_edit(&sent, &line).0).0;
        bot.press(2, &done, "dir:pr");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(shown(one(&bot.drain())).1, PR);
        bot.press(3, &done, "dir:follow");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (prompt, text, _) = shown(one(&sent));
        assert_eq!(text, "What next for \"Fix the login test\"? Reply to this message");
        bot.reply(4, 12, &prompt, "also cover the signup page");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!(shown(one(&sent)).1, "Sent to \"Fix the login test\"");
        let r = m.requests().last().cloned().unwrap();
        assert_eq!((r.sentence.as_str(), r.reply_to), ("also cover the signup page", Some(ReplyTo::Session { session: SESSION.into() })), "the same session continues");
        assert!(m.asked.lock().unwrap().is_empty());
        // A reply to the Done message itself continues it too.
        bot.reply(5, 13, &done, "and the README");
        desk(&d).pass(&bot, &m, now());
        let r = m.requests().last().cloned().unwrap();
        assert_eq!((r.sentence.as_str(), r.reply_to), ("and the README", Some(ReplyTo::Session { session: SESSION.into() })));
        bot.drain();
        // And to one that failed.
        chat_route::outcome(&d, &ending(2, End::Failed), &chat_held(), now()).unwrap();
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let failed = shown(split(&sent).0[0]).0;
        bot.reply(6, 14, &failed, "try once more");
        desk(&d).pass(&bot, &m, now());
        let r = m.requests().last().cloned().unwrap();
        assert_eq!((r.sentence.as_str(), r.reply_to), ("try once more", Some(ReplyTo::Session { session: SESSION.into() })));
    }

    /// R-DIR-14: questions take at most 3 lines with buttons; Allow needs
    /// Face ID, as today.
    #[test]
    fn u06_questions_take_at_most_three_lines_and_allow_needs_face_id() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::pick_session()]), dir("questions"));
        bot.text(1, 10, "stop the checkout one");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (_, text, buttons) = shown(one(&sent));
        assert!(text.lines().count() <= 3 && buttons.len() == 2, "{text} {buttons:?}");
        // A session's own question, as the ring says it (the chat-first spec):
        // at most 3 lines; an Allow only with Face ID.
        let decision = |reversible: bool, permission: Option<serde_json::Value>| -> gruntas_client::lists::Decision {
            serde_json::from_value(serde_json::json!({"id": SESSION, "key": "k", "project": "github.com/acme/app", "list": "l", "question": "Ship it?\nReally?", "context": "We are close. More words.\nAnd more.", "options": [{"id": "a", "label": "Yes"}, {"id": "b", "label": "No"}], "reversible": reversible, "openedBy": "x", "openedAt": now().to_string(), "state": "open", "permission": permission})).unwrap()
        };
        for reversible in [true, false] {
            let card = gruntas_harness::sync::chat::decision(&decision(reversible, None));
            assert!(card.text.lines().count() <= 3, "{}", card.text);
        }
        let prompt = gruntas_harness::sync::chat::permission_prompt(&decision(false, Some(serde_json::json!({"tool": "Bash", "input": {"command": "rm -rf build"}}))), true).unwrap();
        assert!(prompt.buttons.iter().any(|b| matches!(b, gruntas_harness::sync::chat::Btn::FaceId { text } if text == "Allow with Face ID")));
        assert!(!prompt.buttons.iter().any(|b| matches!(b, gruntas_harness::sync::chat::Btn::Option { .. })), "Allow is never a plain tap");
    }

    /// D18: a failure is one line with one button; the fix's command sits
    /// on its own line and is never a button.
    #[test]
    fn u06_a_failure_is_one_line_with_one_button() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::refused(Failure::AtCap), fake::started()]), dir("failure"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (line, text, buttons) = shown(one(&sent));
        assert_eq!(text, "This machine's limit of 50 sessions a day from a chat is reached. Start it at a terminal:\ngruntas sessions new 'fix the login test in gruntas'");
        assert_eq!(buttons, [("Try again".to_string(), "dir:again".to_string())], "one button, which runs nothing but the same chat request");
        bot.press(2, &line, "dir:again");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(shown(one(&bot.drain())).1, "Started in gruntas · Fix the login test");
        assert_eq!(m.requests()[1].entrance, Entrance::Chat, "still a chat's request");
    }

    /// D17: the pin is sent and pinned once, then edited, never re-sent.
    #[test]
    fn u06_the_pin_is_edited_not_resent() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin"));
        let at = |state| HeldSession { state, ..fake::held_session() };
        *m.sessions.lock().unwrap() = Some(vec![at(SessionState::Waiting), at(SessionState::Running)]);
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (pin, text, _) = shown(&sent[0]);
        assert_eq!(text, "1 need you · 0 ready · 1 running");
        assert_eq!(sent[1], ChatSend::Pin { of: pin.clone() });
        desk(&d).pass(&bot, &m, now());
        assert!(bot.drain().is_empty(), "nothing changed, nothing sent");
        *m.sessions.lock().unwrap() = Some(vec![at(SessionState::Idle), at(SessionState::Running), at(SessionState::Running)]);
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!(sent, [ChatSend::Edit { of: pin.clone(), label: None, text: "0 need you · 1 ready · 2 running".into(), buttons: Vec::new() }], "edited, not re-sent");
        // The designation moves away: the pin says so, and is kept no longer.
        desk(&d).pass(&bot, &Machine::new(false, vec![]), now());
        assert_eq!(bot.drain(), [ChatSend::Edit { of: pin.clone(), label: None, text: chat_route::PIN_MOVED.into(), buttons: Vec::new() }]);
        desk(&d).pass(&bot, &Machine::new(false, vec![]), now());
        assert!(bot.drain().is_empty(), "said once");
        assert!(!d.join(chat_route::PIN).exists());
        // Only the assistant's machine keeps the pin.
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("pin-off"));
        *m.sessions.lock().unwrap() = Some(vec![at(SessionState::Running)]);
        desk(&d).pass(&bot, &m, now());
        assert!(!bot.drain().iter().any(|s| matches!(s, ChatSend::Pin { .. })));
    }

    /// D16: with the assistant's machine away, a placed sentence starts
    /// from another machine, and unplaced text says it waits, once, and is
    /// left for the assistant.
    #[test]
    fn u06_with_the_assistants_machine_away_another_routes_placed_text_and_unplaced_waits() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("failover"));
        let placed = bot.text(1, 10, "fix the login test in gruntas");
        let unplaced = bot.text(2, 11, "what's on today unplaced");
        // One desk, as the daemon's chat thread keeps it.
        let mut kept = desk(&d);
        kept.pass(&bot, &m, now());
        let sent = bot.drain();
        let texts: Vec<String> = sent.iter().map(|s| shown(s).1).collect();
        assert_eq!(texts, ["Started in gruntas · Fix the login test", "Waiting for the assistant. studio is asleep, and the assistant runs there"]);
        assert!(bot.acked(&placed), "started from this machine");
        assert!(!bot.acked(&unplaced), "left with the registry for the assistant's machine");
        assert!(m.asked.lock().unwrap().is_empty(), "no assistant runs off its machine");
        kept.pass(&bot, &m, now());
        assert!(bot.drain().is_empty(), "said once");
        assert_eq!(m.requests().len(), 2, "and not routed again");
        // A machine that does not route chats takes no free text, whatever
        // the registry hands it: it enforces its own setting.
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("failover-off"));
        *m.routes.lock().unwrap() = false;
        let t = bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        assert!(m.requests().is_empty() && !bot.acked(&t) && bot.drain().is_empty());
    }

    /// D16: routing chats is announced by default, and withdrawn once the
    /// person turns it off.
    #[test]
    fn u06_routing_chats_is_announced_by_default_and_not_once_turned_off() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("announce"));
        desk(&d).pass(&bot, &m, now());
        assert_eq!(*bot.routes.lock().unwrap(), [RoutesChatsFlag { account: "acct_1".into(), routes: true }]);
        desk(&d).pass(&bot, &m, now());
        assert_eq!(bot.routes.lock().unwrap().len(), 1, "told once");
        *m.routes.lock().unwrap() = false;
        desk(&d).pass(&bot, &m, now());
        assert_eq!(bot.routes.lock().unwrap().last(), Some(&RoutesChatsFlag { account: "acct_1".into(), routes: false }));
        // Never on, never told.
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("announce-never"));
        *m.routes.lock().unwrap() = false;
        desk(&d).pass(&bot, &m, now());
        assert!(bot.routes.lock().unwrap().is_empty());
    }

    /// A stop from the route line stops that session by reply, with no words.
    #[test]
    fn u06_stop_stops_the_lines_session() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::started(), fake::stopped()]), dir("stop"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.press(2, &line, "dir:stop");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(shown(one(&bot.drain())).1, "Stopped \"Fix the login test\". Its work is kept");
        let r = &m.requests()[1];
        assert_eq!((r.intent.clone(), r.reply_to.clone()), (Some(Intent::Stop), Some(ReplyTo::Session { session: SESSION.into() })));
    }

    // U06 fix round 1: the reviewers' findings, each over the fake Bot API.

    /// D16: a machine with routing off routes nothing, presses and replies
    /// included, whatever the registry hands it; only what reduces (Stop)
    /// is still taken.
    #[test]
    fn u06_routing_off_routes_no_press_and_no_reply() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![fake::confirm(), fake::confirm()]), dir("off-presses"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        assert_eq!(m.requests().len(), 1);
        *m.routes.lock().unwrap() = false;
        let press = bot.press(2, &line, "dir:start");
        let reply = bot.reply(3, 12, &line, "always");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1, "no press and no reply runs the action: {:?}", m.requests());
        let sent = bot.drain();
        assert!(sent.iter().all(|s| matches!(s, ChatSend::Message { text, .. } if text == chat_route::NOT_ROUTING)) && sent.len() == 2, "{sent:?}");
        assert!(bot.acked(&press) && bot.acked(&reply), "answered, not left to come back");
        // The items' desk holds the same line to the same setting.
        bot.press(4, &line, "dir:elsewhere");
        gruntas_harness::sync::chat::Desk::taking(d.clone(), gruntas_harness::sync::chat::Takes::Items).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1);
    }

    /// D16: what reduces is still taken with routing off: a Stop on a
    /// started line stops it.
    #[test]
    fn u06_routing_off_still_takes_a_stop() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![fake::started(), fake::stopped()]), dir("off-stop"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        *m.routes.lock().unwrap() = false;
        bot.press(2, &line, "dir:stop");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(shown(one(&bot.drain())).1, "Stopped \"Fix the login test\". Its work is kept");
    }

    /// D3: a word typed in reply to a confirm never answers it, "always"
    /// included, choices shown or not; and a request built from chat text
    /// that a host would refuse (an answer over `MAX_ANSWER`) never reaches
    /// the action: one line says why.
    #[test]
    fn u06_chat_text_is_held_to_unfit_before_the_action() {
        let bare = Decision::Asked(Asked { kind: AskKind::ConfirmStart, question: "Start \"Fix the login test\" in gruntas?".into(), choices: Vec::new() });
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![bare, Decision::Unplaced]), dir("unfit-always"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.reply(2, 12, &line, "always");
        desk(&d).pass(&bot, &m, now());
        assert!(!m.requests().iter().any(|r| r.answers.iter().any(|a| a.choice == choice::ALWAYS)), "no request carries always: {:?}", m.requests());

        let open = Decision::Asked(Asked { kind: AskKind::Project, question: "Where?".into(), choices: Vec::new() });
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![open]), dir("unfit-long"));
        bot.text(1, 10, "fix the login test");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let long = "a".repeat(gruntas_client::direction::MAX_ANSWER + 1);
        let r = bot.reply(2, 12, &line, &long);
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1, "the action never sees it");
        let sent = bot.drain();
        assert!(shown(one(&sent)).1.starts_with("That can't be sent: an answer is empty, longer than"), "{sent:?}");
        assert!(bot.acked(&r));
        assert!(m.asked.lock().unwrap().is_empty());
    }

    /// The route line's file can't be written: `chat-lines.json`'s temporary
    /// file is a directory.
    fn unwritable_lines(d: &std::path::Path) {
        std::fs::create_dir_all(d.join(format!("{}.{}.tmp", chat_route::LINES, std::process::id()))).unwrap();
    }

    /// One tap acts once: a press whose line can't be written again is
    /// taken anyway, and never runs the action a second time; nor does the
    /// same press delivered again.
    #[test]
    fn u06_one_tap_acts_once_when_its_line_cannot_be_written() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![fake::confirm(), fake::started(), fake::started()]), dir("tap-once"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        unwritable_lines(&d);
        let press = bot.press(2, &line, "dir:start");
        desk(&d).pass(&bot, &m, now());
        assert!(matches!(chat_route::line(&d, &line, now()).and_then(|l| l.decision), Some(Decision::Asked(a)) if a.kind == AskKind::ConfirmStart), "the line could not be written: it still shows the confirm");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 2, "the press ran the action once: {:?}", m.requests());
        assert!(bot.acked(&press));
        // The registry hands the same press again: acknowledged, not run.
        bot.acked.lock().unwrap().clear();
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 2);
    }

    /// A failure to write the route line after the action placed free text
    /// never runs it again, nor through the assistant.
    #[test]
    fn u06_placed_text_whose_line_cannot_be_written_acts_once() {
        for designated in [true, false] {
            let (bot, m, d) = (Bot::default(), Machine::new(designated, vec![fake::started(), fake::started()]), dir(&format!("text-once-{designated}")));
            unwritable_lines(&d);
            let t = bot.text(1, 10, "fix the login test in gruntas");
            desk(&d).pass(&bot, &m, now());
            assert!(!d.join(chat_route::LINES).exists(), "the line could not be written");
            desk(&d).pass(&bot, &m, now());
            assert_eq!(m.requests().len(), 1, "designated {designated}");
            assert!(m.asked.lock().unwrap().is_empty(), "never also the assistant's");
            assert!(bot.acked(&t));
        }
    }

    /// D16: unplaced text off the assistant's machine is left with the
    /// registry, said once, across a restart too, and reaches the assistant
    /// when its machine returns (the registry's half, U12, stood in for by
    /// one fake Bot API both machines read); never acknowledged unanswered.
    #[test]
    fn u06_unplaced_text_off_the_assistants_machine_reaches_it_when_it_returns() {
        let (bot, b, on_b) = (Bot::default(), Machine::new(false, vec![]), dir("waits-b"));
        let t = bot.text(1, 11, "what's on today unplaced");
        desk(&on_b).pass(&bot, &b, now());
        assert!(!bot.acked(&t), "left with the registry");
        assert_eq!(bot.drain().iter().map(|s| shown(s).1).collect::<Vec<_>>(), ["Waiting for the assistant. studio is asleep, and the assistant runs there"]);
        // A restart: neither said nor routed again.
        desk(&on_b).pass(&bot, &b, now());
        assert!(bot.drain().is_empty());
        assert_eq!(b.requests().len(), 1);
        assert!(b.asked.lock().unwrap().is_empty() && !bot.acked(&t));
        // The assistant's machine returns: the registry hands it the text,
        // which the action leaves unplaced and the assistant answers, once.
        let (a, on_a) = (Machine::new(true, vec![]), dir("waits-a"));
        desk(&on_a).pass(&bot, &a, now());
        let asked = a.asked.lock().unwrap().clone();
        assert!(asked.len() == 1 && asked[0].ends_with("what's on today unplaced"), "{asked:?}");
        assert!(bot.acked(&t));
        assert!(bot.drain().iter().any(|s| matches!(s, ChatSend::Message { text, .. } if text == "you're welcome")));
        desk(&on_a).pass(&bot, &a, now());
        desk(&on_b).pass(&bot, &b, now());
        assert_eq!(a.asked.lock().unwrap().len(), 1, "run once");
        assert!(bot.drain().is_empty());
        // B itself becoming the assistant's answers what it left, too.
        let (bot, b, on_b) = (Bot::default(), Machine::new(false, vec![]), dir("waits-b-on"));
        let t = bot.text(1, 11, "what's on today unplaced");
        desk(&on_b).pass(&bot, &b, now());
        let now_on = Machine::new(true, vec![]);
        desk(&on_b).pass(&bot, &now_on, now());
        assert_eq!(now_on.asked.lock().unwrap().len(), 1);
        assert!(bot.acked(&t));
    }

    /// A tap is taken only where the line shows it: a Stop on a Sent to
    /// line (which offers only Not that one) does nothing.
    #[test]
    fn u06_a_stop_the_line_never_offered_does_nothing() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::sent()]), dir("stop-unoffered"));
        bot.text(1, 10, "use cents in the checkout one");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        bot.press(2, &line, "dir:stop");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1);
        assert!(bot.drain().is_empty());
    }

    /// A registry with no route for the flag (before U12) is not asked
    /// again on every pass.
    #[test]
    fn u06_a_registry_without_the_routes_flag_is_not_asked_every_pass() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![]), dir("routeless"));
        *bot.routeless.lock().unwrap() = true;
        let mut kept = desk(&d);
        for _ in 0..3 {
            kept.pass(&bot, &m, now());
        }
        assert_eq!(bot.routes.lock().unwrap().len(), 1);
    }

    /// Below steer, a machine routes nothing from the chat: no free text,
    /// no press and no reply reaches the action; each is refused in one
    /// line. A press on a decision that is no route line (a session's own
    /// question, whose Allow needs Face ID) answers nothing.
    #[test]
    fn u06_below_steer_nothing_reaches_the_action_and_no_press_answers_a_decision() {
        let (bot, m, d) = (Bot::default(), Machine::new(false, vec![fake::confirm()]), dir("remote"));
        bot.text(1, 10, "fix the login test in gruntas");
        desk(&d).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        *m.remote.lock().unwrap() = Remote::Answer;
        bot.text(2, 11, "fix the signup test in gruntas");
        bot.press(3, &line, "dir:start");
        bot.reply(4, 12, &line, "in cloud");
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1, "nothing below steer: {:?}", m.requests());
        assert!(m.asked.lock().unwrap().is_empty());
        assert_eq!(bot.drain().len(), 3, "each refused in one line");
        *m.remote.lock().unwrap() = Remote::Steer;
        bot.hold(5, ChatInput::Button { to: 900, reference: "dir:start".into(), item: ChatItem::Decision { decision: SESSION.into() } });
        desk(&d).pass(&bot, &m, now());
        assert_eq!(m.requests().len(), 1);
        assert_eq!(shown(one(&bot.drain())).1, "This is no longer open.");
    }

    // U06 fix round 2.

    /// D17: a pin whose `Pin` could not be said is said again, once.
    #[test]
    fn u06_a_pin_not_yet_pinned_is_pinned_again() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-retry"));
        *m.sessions.lock().unwrap() = Some(vec![HeldSession { state: SessionState::Running, ..fake::held_session() }]);
        let id = "00000000-0000-4000-8000-00000000a1a1";
        std::fs::write(d.join(chat_route::PIN), format!(r#"{{"id":"{id}","text":"0 need you · 0 ready · 1 running","pinned":false}}"#)).unwrap();
        desk(&d).pass(&bot, &m, now());
        assert_eq!(bot.drain(), [ChatSend::Pin { of: id.into() }]);
        desk(&d).pass(&bot, &m, now());
        assert!(bot.drain().is_empty());
    }

    fn hours(n: i64) -> Timestamp {
        now() + jiff::SignedDuration::from_hours(n)
    }

    fn running(m: &Machine, n: usize) {
        *m.sessions.lock().unwrap() = Some(vec![HeldSession { state: SessionState::Running, ..fake::held_session() }; n]);
    }

    /// OC15: a refused pin is not taken for pinned: the count is still
    /// edited in place, and pinned at most once a day until it is taken.
    #[test]
    fn oc15_a_refused_pin_is_asked_again_once_a_day_and_the_count_is_still_edited() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-refused"));
        *bot.pinless.lock().unwrap() = true;
        running(&m, 1);
        desk(&d).pass(&bot, &m, now());
        let sent = bot.drain();
        let (id, _, _) = shown(&sent[0]);
        let pin = ChatSend::Pin { of: id.clone() };
        assert_eq!(sent[1..], *std::slice::from_ref(&pin));
        let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(chat_route::PIN)).unwrap()).unwrap();
        assert_eq!(kept["pinned"], false, "not taken for pinned: {kept}");
        // Within the day: edited in place, never asked again.
        for h in [1, 12, 23] {
            running(&m, 1 + h as usize);
            desk(&d).pass(&bot, &m, hours(h));
            assert_eq!(bot.drain(), [ChatSend::Edit { of: id.clone(), label: None, text: format!("0 need you · 0 ready · {} running", h + 1), buttons: Vec::new() }]);
        }
        // A day on, once more; refused again, a day more.
        desk(&d).pass(&bot, &m, hours(24));
        assert_eq!(bot.drain(), std::slice::from_ref(&pin));
        desk(&d).pass(&bot, &m, hours(47));
        assert!(bot.drain().is_empty());
        // The registry takes pins now: asked once more, and no more after.
        *bot.pinless.lock().unwrap() = false;
        desk(&d).pass(&bot, &m, hours(48));
        assert_eq!(bot.drain(), [pin]);
        desk(&d).pass(&bot, &m, hours(24 * 9));
        assert!(bot.drain().is_empty(), "pinned");
    }

    /// OC15: a count an older gruntas kept as pinned, its refusal unseen,
    /// is pinned once more, and only once.
    #[test]
    fn oc15_a_count_kept_as_pinned_before_refusals_were_seen_is_pinned_once_more() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-believed"));
        running(&m, 1);
        let id = "00000000-0000-4000-8000-00000000a1a2";
        std::fs::write(d.join(chat_route::PIN), format!(r#"{{"id":"{id}","text":"0 need you · 0 ready · 1 running","pinned":true}}"#)).unwrap();
        desk(&d).pass(&bot, &m, now());
        assert_eq!(bot.drain(), [ChatSend::Pin { of: id.into() }], "the same message, not a new one");
        desk(&d).pass(&bot, &m, hours(24 * 3));
        assert!(bot.drain().is_empty());
    }

    /// OC15: a pin that waited a day for the registry and was dropped never
    /// pinned the message: it is asked again.
    #[test]
    fn oc15_a_pin_dropped_unsent_is_asked_again() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-expired"));
        *bot.deaf.lock().unwrap() = true;
        running(&m, 1);
        desk(&d).pass(&bot, &m, now());
        *bot.deaf.lock().unwrap() = false;
        bot.drain();
        desk(&d).pass(&bot, &m, hours(25));
        assert!(bot.drain().is_empty(), "too old to be said");
        desk(&d).pass(&bot, &m, hours(49));
        assert!(matches!(bot.drain()[..], [ChatSend::Pin { .. }]));
    }

    /// OC15: as in the daemon, where the announcer looks at what the messaged
    /// sessions did (`follow::observe`) before the flush: the pin too old to
    /// be said is still noted as not pinned, and asked again.
    #[test]
    fn oc15_a_pin_too_old_when_the_announcer_looks_first_is_asked_again() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-expired-observed"));
        *bot.deaf.lock().unwrap() = true;
        running(&m, 1);
        desk(&d).pass(&bot, &m, now());
        *bot.deaf.lock().unwrap() = false;
        bot.drain();
        gruntas_harness::sync::follow::observe(&d, "studio", &[], None, hours(25)).unwrap();
        desk(&d).pass(&bot, &m, hours(25));
        assert!(bot.drain().is_empty(), "too old to be said");
        let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(chat_route::PIN)).unwrap()).unwrap();
        assert_eq!(kept["pinned"], false, "not taken for pinned: {kept}");
        desk(&d).pass(&bot, &m, hours(49));
        assert!(matches!(bot.drain()[..], [ChatSend::Pin { .. }]));
    }

    /// OC15: more waits than the outbox holds: the oldest messages go, never
    /// the pin, which would leave the count taken for pinned.
    #[test]
    fn oc15_a_full_outbox_keeps_the_pin() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-crowded"));
        *bot.deaf.lock().unwrap() = true;
        running(&m, 1);
        desk(&d).pass(&bot, &m, now());
        bot.drain();
        let line = |n: usize| ChatSend::Message { id: format!("00000000-0000-4000-8000-{n:012}"), label: None, text: n.to_string(), buttons: Vec::new(), item: None, ring: None };
        gruntas_harness::sync::follow::say_all(&d, (0..210).map(line).collect(), now()).unwrap();
        *bot.deaf.lock().unwrap() = false;
        desk(&d).pass(&bot, &m, hours(1));
        let sent = bot.drain();
        assert_eq!(sent.len(), 200);
        assert!(matches!(sent[0], ChatSend::Pin { .. }), "{:?}", sent[0]);
        assert_eq!(sent[1..], (11..210).map(line).collect::<Vec<_>>());
    }

    /// OC15: the assistant moved while this machine's pin still waited to be
    /// sent: it is not sent after all, so the new machine's stays pinned.
    #[test]
    fn oc15_a_pin_still_waiting_when_the_assistant_moves_is_never_sent() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![]), dir("pin-moved"));
        *bot.deaf.lock().unwrap() = true;
        running(&m, 1);
        desk(&d).pass(&bot, &m, now());
        *bot.deaf.lock().unwrap() = false;
        let id = shown(&bot.drain()[0]).0;
        desk(&d).pass(&bot, &Machine::new(false, vec![]), hours(1));
        let sent = bot.drain();
        assert!(!sent.iter().any(|s| matches!(s, ChatSend::Pin { .. })), "{sent:?}");
        assert_eq!(sent.last(), Some(&ChatSend::Edit { of: id, label: None, text: chat_route::PIN_MOVED.into(), buttons: Vec::new() }));
    }

    /// D16: the assistant's machine takes its own route lines with routing
    /// chats off (a laptop on battery): on the items' desk, as in the
    /// daemon, Start reaches the action and the line says Started.
    #[test]
    fn u06_the_assistants_machine_takes_its_lines_with_routing_off() {
        let (bot, m, d) = (Bot::default(), Machine::new(true, vec![fake::confirm(), fake::started()]), dir("assistant-off"));
        *m.routes.lock().unwrap() = false;
        bot.text(1, 10, "fix the login test in gruntas");
        gruntas_harness::sync::chat::Desk::taking(d.clone(), gruntas_harness::sync::chat::Takes::Gruntas).pass(&bot, &m, now());
        let line = shown(one(&bot.drain())).0;
        let press = bot.press(2, &line, "dir:start");
        gruntas_harness::sync::chat::Desk::taking(d.clone(), gruntas_harness::sync::chat::Takes::Items).pass(&bot, &m, now());
        let sent = bot.drain();
        assert_eq!(m.requests().len(), 2, "the press reached the action");
        assert_eq!(shown(one(&sent)).1, "Started in gruntas · Fix the login test");
        assert!(bot.acked(&press));
    }
}

// OC03 — Take every message at once, and answer "how is it going?" with no
// model: the desk never waits on an assistant's run.

#[cfg(unix)]
mod oc03 {
    use gruntas_client::chat::{AssistantFlag, ChatInput, ChatSend, ChatUpdate};
    use gruntas_client::direction::fake::{self, FakeHeld};
    use gruntas_client::direction::hooks::{HeldSession, HeldSessions, Outcome, Profile, Route};
    use gruntas_client::direction::routing::Project;
    use gruntas_client::direction::{Act, Decision, Fix, Refusal, Request, SessionRef, SessionState, StoppedAll};
    use gruntas_client::host_command::{AssistantReply, HostAnswer};
    use gruntas_client::remote::Remote;
    use gruntas_harness::sync::chat::{Desk, Host, Link, Takes};
    use gruntas_harness::sync::chat_progress::Work;
    use gruntas_harness::sync::chat_route;
    use gruntas_harness::sync::direction::Parts;
    use gruntas_harness::sync::start::fakes::{FakeEngine, Gate, GateAt};
    use gruntas_harness::sync::start::{Place, Placement, StartPath};
    use jiff::Timestamp;
    use gruntas_harness::sync::chat::{Action, TAKEN};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// How soon a message is acted on, from when the desk receives it.
    const AT_ONCE: Duration = Duration::from_secs(5);

    fn now() -> Timestamp {
        super::noon()
    }

    #[derive(Default)]
    struct Bot {
        held: Mutex<Vec<ChatUpdate>>,
        sent: Mutex<Vec<ChatSend>>,
    }

    impl Link for Bot {
        fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
            Ok(self.held.lock().unwrap().clone())
        }
        fn ack(&self, id: &str) -> Result<(), String> {
            self.held.lock().unwrap().retain(|u| u.id != id);
            Ok(())
        }
        fn send(&self, s: &ChatSend) -> Result<(), gruntas_harness::sync::rings::Unsent> {
            assert_eq!(s.check(), Ok(()), "{s:?}");
            self.sent.lock().unwrap().push(s.clone());
            Ok(())
        }
        fn flag(&self, _: &AssistantFlag) -> Result<(), String> {
            Ok(())
        }
    }

    impl Bot {
        fn text(&self, n: u8, text: &str) {
            let id = format!("00000000-0000-4000-8000-0000000003{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id, at: now().to_string(), input: ChatInput::Text { message: i64::from(n), text: text.into() } });
        }
        /// Typed in reply to Gruntas's message `quoted`, which has no item.
        fn reply(&self, n: u8, text: &str, quoted: &str) {
            let id = format!("00000000-0000-4000-8000-0000000003{n:02x}");
            self.held.lock().unwrap().push(ChatUpdate { id, at: now().to_string(), input: ChatInput::Reply { message: i64::from(n), to: 900, text: text.into(), item: None, quoted: Some(quoted.into()) } });
        }
        /// Every message but the pinned count, in order.
        fn said(&self) -> Vec<String> {
            self.sent.lock().unwrap().iter().filter_map(|s| if let ChatSend::Message { text, .. } = s { Some(text.clone()) } else { None }).filter(|t| !t.contains(" need you · ")).collect()
        }
    }

    /// Where a daemon ends: its files as they are then, for the next one.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Dies {
        /// As the action has the message.
        Placing,
        /// Before a question's run is sure to start.
        Asked,
        /// While the run works.
        Running,
    }

    /// An action that holds a sentence with "slow" in it until `go`, as a
    /// start held by its fetch or its turn is, and answers the rest at once.
    #[derive(Default)]
    struct Slow {
        go: AtomicBool,
        handed: Mutex<Vec<String>>,
    }

    /// The assistant's machine. The action takes any sentence with "hero"
    /// in it; a question's run works until `go`.
    struct Machine {
        dir: PathBuf,
        go: AtomicBool,
        running: AtomicBool,
        placed: Mutex<Vec<String>>,
        asked: Mutex<Vec<String>>,
        sessions: Mutex<Option<Vec<HeldSession>>>,
        work: Work,
        refuses: bool,
        dies: Mutex<Option<Dies>>,
        /// The action, when it is called on a thread of its own.
        slow: Option<Arc<Slow>>,
        /// The same, for a test's own action.
        action: Option<Arc<Action>>,
        /// Whether it is the assistant's; if not, it only routes chats.
        designated: bool,
    }

    impl Machine {
        fn new(dir: &Path) -> Machine {
            Machine { dir: dir.into(), go: AtomicBool::new(true), running: AtomicBool::new(false), placed: Mutex::default(), asked: Mutex::default(), sessions: Mutex::default(), work: Work::default(), refuses: false, dies: Mutex::default(), slow: None, action: None, designated: true }
        }
        /// The files as they are now, kept as the daemon that ends here left them.
        fn end(&self, at: Dies) {
            if *self.dies.lock().unwrap() == Some(at) {
                let left = after(&self.dir);
                let _ = std::fs::remove_dir_all(&left);
                std::fs::create_dir_all(&left).unwrap();
                for f in std::fs::read_dir(&self.dir).unwrap().filter_map(Result::ok).filter(|f| f.path().is_file()) {
                    std::fs::copy(f.path(), left.join(f.file_name())).unwrap();
                }
            }
        }
    }

    impl Host for Machine {
        fn designated(&self) -> bool {
            self.designated
        }
        fn routes_chats(&self) -> bool {
            true
        }
        fn action(&self) -> Option<Arc<Action>> {
            if let Some(a) = &self.action {
                return Some(a.clone());
            }
            let slow = self.slow.clone()?;
            Some(Arc::new(move |r: Request| {
                slow.handed.lock().unwrap().push(r.sentence.clone());
                if r.sentence.contains("slow") {
                    until("the slow one goes on", || slow.go.load(Ordering::SeqCst));
                }
                match r.sentence.split(' ').next() {
                    Some("stop") => fake::stopped(),
                    Some("make") => fake::started(),
                    _ => Decision::Unplaced,
                }
            }))
        }
        fn name(&self) -> String {
            "studio".into()
        }
        fn account(&self) -> Option<String> {
            Some("acct_1".into())
        }
        fn remote(&self) -> Remote {
            Remote::Steer
        }
        fn ask(&self, text: &str, _: i64, take: &(dyn Fn() -> Result<(), String> + Sync)) -> HostAnswer {
            if self.refuses {
                return HostAnswer::refused("harness_refused", "no account can run the assistant");
            }
            self.end(Dies::Asked);
            if let Err(why) = take() {
                return HostAnswer::refused("chat_requests_used", why);
            }
            self.end(Dies::Running);
            assert!(!self.running.swap(true, Ordering::SeqCst), "one run at a time");
            let words = text.rsplit("writes in the chat: ").next().unwrap().to_string();
            self.asked.lock().unwrap().push(words.clone());
            while !self.go.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.running.store(false, Ordering::SeqCst);
            HostAnswer::Reply(Box::new(AssistantReply { text: format!("re: {words}"), plan: None, brief: None }))
        }
        fn direct(&self, r: Request) -> Decision {
            if !r.sentence.contains("hero") {
                self.end(Dies::Placing);
                return Decision::Unplaced;
            }
            self.placed.lock().unwrap().push(r.sentence.clone());
            self.end(Dies::Placing);
            match r.sentence.split(' ').next() {
                Some("stop") => fake::stopped(),
                Some("tell") => fake::sent(),
                _ => fake::started(),
            }
        }
        fn sessions(&self) -> Option<Vec<HeldSession>> {
            self.sessions.lock().unwrap().clone()
        }
        fn work(&self, held: &[HeldSession]) -> Vec<Work> {
            vec![self.work.clone(); held.len()]
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-oc03-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn after(d: &Path) -> PathBuf {
        d.with_extension("after")
    }

    /// The daemon's desk for typed text.
    fn desk(d: &Path) -> Desk {
        Desk::taking(d.to_path_buf(), Takes::Gruntas).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(10))
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let started = Instant::now();
        while !f() {
            assert!(started.elapsed() < Duration::from_secs(30), "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// While a run works, a typed stop, steer, new request and question
    /// about the work are each acted on at once; the run's answer comes
    /// when it is ready.
    #[test]
    fn oc03_typed_text_is_acted_on_at_once_while_a_run_works() {
        let d = dir("at-once");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        *m.sessions.lock().unwrap() = Some(vec![fake::held_session()]);
        m.go.store(false, Ordering::SeqCst);
        let mut desk = desk(&d);
        let asker = desk.asker();
        bot.text(1, "why did the build fail?");
        desk.pass(&bot, &m, now());
        std::thread::scope(|s| {
            s.spawn(|| asker.pass(&bot, &m, now()));
            until("the run works", || !m.asked.lock().unwrap().is_empty());
            for (n, text, shows) in [(2, "stop the hero one", "Stopped"), (3, "tell the hero one to use blue", "Sent to"), (4, "make the hero calmer", "Started in"), (5, "how is it going?", "Running")] {
                bot.text(n, text);
                let received = Instant::now();
                desk.pass(&bot, &m, now());
                assert!(received.elapsed() < AT_ONCE, "{text}: {:?}", received.elapsed());
                assert!(bot.said().last().unwrap().contains(shows), "{text}: {:?}", bot.said());
                assert!(bot.held.lock().unwrap().is_empty(), "{text}: taken");
            }
            assert_eq!(m.placed.lock().unwrap().len(), 3);
            assert!(m.running.load(Ordering::SeqCst), "the run still works");
            assert!(!bot.said().iter().any(|t| t.starts_with("re: ")));
            m.go.store(true, Ordering::SeqCst);
        });
        assert_eq!(bot.said().last().unwrap(), "re: why did the build fail?");
    }

    /// A start that takes its time (a slow fetch, a turn that never
    /// begins) holds up neither a stop nor a question typed after it. It is
    /// handed to the action once, acknowledged by neither desk while it is
    /// placed, and says its line when it is.
    #[test]
    fn oc03_a_slow_start_holds_up_no_stop_and_no_question() {
        let d = dir("slow-start");
        let slow = Arc::new(Slow::default());
        let (bot, m) = (Bot::default(), Machine { slow: Some(slow.clone()), sessions: Mutex::new(Some(vec![fake::held_session()])), ..Machine::new(&d) });
        let mut desk = desk(&d);
        bot.text(1, "make the slow hero calmer");
        bot.text(2, "stop the hero one");
        bot.text(3, "how is it going?");
        // As the daemon's thread looks: again as soon as one is placed.
        let mut look = |what: &str, f: &dyn Fn() -> bool| {
            let started = Instant::now();
            while !f() {
                assert!(started.elapsed() < Duration::from_secs(30), "never: {what}: {:?}", bot.said());
                desk.pass(&bot, &m, now());
            }
        };
        let received = Instant::now();
        look("both are answered", &|| bot.said().len() == 2);
        assert!(received.elapsed() < AT_ONCE, "{:?}", received.elapsed());
        let said = bot.said();
        assert!(said.iter().any(|t| t.contains("Stopped")) && said.iter().any(|t| t.contains("Running")), "{said:?}");
        // Still being placed: with the registry, whichever desk looks.
        look("the other two are acknowledged", &|| bot.held.lock().unwrap().len() == 1);
        Desk::taking(d.clone(), Takes::Items).pass(&bot, &m, now());
        assert_eq!(bot.held.lock().unwrap().len(), 1, "the start is not acknowledged yet");
        assert_eq!(bot.said().len(), 2);

        slow.go.store(true, Ordering::SeqCst);
        look("the start says its line", &|| bot.said().last().unwrap().contains("Started in"));
        look("the start is acknowledged", &|| bot.held.lock().unwrap().is_empty());
        assert_eq!(*slow.handed.lock().unwrap(), ["make the slow hero calmer", "stop the hero one"], "each once");
        assert!(!desk.asker().waits());
    }

    /// A message that takes long to place is said once to be on its way, by
    /// its words when no session is held for it yet.
    #[test]
    fn oc03_a_message_still_being_placed_is_said_once_to_be() {
        let d = dir("still");
        let slow = Arc::new(Slow::default());
        let (bot, m) = (Bot::default(), Machine { slow: Some(slow.clone()), ..Machine::new(&d) });
        let mut desk = Desk::taking(d.clone(), Takes::Gruntas).paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::from_secs(4));
        bot.text(1, "make the slow hero calmer");
        desk.pass(&bot, &m, now());
        assert!(bot.said().is_empty(), "not late yet: {:?}", bot.said());
        std::thread::sleep(Duration::from_secs(4));
        for _ in 0..3 {
            desk.pass(&bot, &m, now());
        }
        let said = bot.said();
        assert!(matches!(said.as_slice(), [one] if one.starts_with("Still working on \"make the slow hero calmer\"")), "{said:?}");
        slow.go.store(true, Ordering::SeqCst);
        until("it is placed", || desk.take_placed());
        desk.pass(&bot, &m, now());
        assert!(bot.said().len() == 2 && bot.said()[1].contains("Started in"), "{:?}", bot.said());
    }

    /// The daemon's own action (`direction::build`: the real routing and
    /// start path) behind the desk, over a fake engine and Placer.
    struct Real {
        bot: Bot,
        m: Machine,
        desk: Desk,
        held: Arc<FakeHeld>,
        engine: Arc<FakeEngine>,
        path: StartPath,
        place: Arc<Away>,
        n: u8,
    }

    /// The other machine, `laptop`: a start sent there is answered once the
    /// gate opens, with `answer`.
    struct Away {
        there: bool,
        gate: Arc<Gated>,
        answer: Decision,
        sent: Mutex<Vec<Route>>,
    }

    #[derive(Default)]
    struct Gated {
        reached: AtomicBool,
        go: AtomicBool,
    }

    impl Place for Away {
        fn place(&self, _: &str, _: bool) -> Placement {
            if self.there { Placement::There("laptop".into()) } else { Placement::Here }
        }
        fn forward(&self, _: &str, _: &Request, route: &Route) -> Decision {
            self.sent.lock().unwrap().push(route.clone());
            match route {
                Route::Start { .. } => {
                    self.gate.reached.store(true, Ordering::SeqCst);
                    until("the other machine answers", || self.gate.go.load(Ordering::SeqCst));
                    self.answer.clone()
                }
                Route::Continue { act: Act::Stop, .. } => fake::stopped(),
                _ => fake::sent(),
            }
        }
        fn holder(&self, _: &str) -> Option<String> {
            None
        }
        fn stop_all_elsewhere(&self, _: &Request) -> StoppedAll {
            StoppedAll::default()
        }
    }

    const LOGIN: &str = "0190f3c2-0000-7000-8000-00000000a001";

    impl Real {
        /// The login session just messaged, so in focus; then a start typed,
        /// said to be new work since a chat's sentence naming another project
        /// asks, and held at `gate` as it begins.
        fn starting(name: &str, gate: &Arc<Gate>) -> Real {
            let gate = gate.clone();
            let mut r = Real::new(name, |e| e.gate = Some(gate), None);
            r.types("new work: make the hero calmer in shop");
            let g = r.engine.gate.clone().unwrap();
            until("the start begins", || g.reached.load(Ordering::SeqCst));
            r
        }

        /// The same, the start sent to another machine, which answers it
        /// with `answer` once the gate opens.
        fn sent_away(name: &str, answer: Decision) -> Real {
            let mut r = Real::new(name, |_| {}, Some(answer));
            r.types("new work: make the hero calmer in shop");
            until("the start is sent there", || r.place.gate.reached.load(Ordering::SeqCst));
            r
        }

        fn new(name: &str, engine: impl FnOnce(&mut FakeEngine), away: Option<Decision>) -> Real {
            let d = dir(name);
            let login = HeldSession { session: LOGIN.into(), title: "Fix the login test".into(), project: "gruntas".into(), state: SessionState::Idle, ..fake::held_session() };
            let held = Arc::new(FakeHeld::with(vec![login]));
            let mut e = FakeEngine::new(4);
            engine(&mut e);
            let engine = Arc::new(e);
            let place = Arc::new(Away { there: away.is_some(), gate: Arc::default(), answer: away.unwrap_or(Decision::Unplaced), sent: Mutex::default() });
            struct Shared(Arc<Away>);
            impl Place for Shared {
                fn place(&self, p: &str, l: bool) -> Placement {
                    self.0.place(p, l)
                }
                fn forward(&self, m: &str, r: &Request, to: &Route) -> Decision {
                    self.0.forward(m, r, to)
                }
                fn holder(&self, s: &str) -> Option<String> {
                    self.0.holder(s)
                }
                fn stop_all_elsewhere(&self, r: &Request) -> StoppedAll {
                    self.0.stop_all_elsewhere(r)
                }
            }
            let (action, path) = gruntas_harness::sync::direction::build(Parts {
                here: held.clone(),
                others: Box::new(Vec::new),
                projects: Box::new(|| vec![Project::named("gruntas"), Project::named("shop")]),
                policy: Arc::new(fake::FakePolicy::allow(Profile::Safe)),
                hold: Arc::new(fake::FakeHold::default()),
                engine: engine.clone(),
                place: Arc::new(Shared(place.clone())),
                ask_first: Box::new(|| false),
                on_end: Arc::new(|_, _| {}),
            });
            let m = Machine { action: Some(Arc::new(move |r| gruntas_client::direction::Action::direct(&action, r))), ..Machine::new(&d) };
            let mut r = Real { bot: Bot::default(), m, desk: desk(&d), held, engine, path, place, n: 0 };
            r.types("tell the login one to use cents");
            r.says("Sent to \"Fix the login test\"");
            assert_eq!(r.turns(), [(LOGIN.to_string(), "tell the login one to use cents".to_string())]);
            r
        }

        fn types(&mut self, text: &str) {
            self.n += 1;
            self.bot.text(self.n, text);
            self.desk.pass(&self.bot, &self.m, now());
        }

        /// Until the last line the chat got has `text` in it.
        fn says(&mut self, text: &str) {
            let started = Instant::now();
            while !self.bot.said().last().is_some_and(|s| s.contains(text)) {
                assert!(started.elapsed() < Duration::from_secs(30), "never {text:?}: {:?}", self.bot.said());
                self.desk.pass(&self.bot, &self.m, now());
            }
        }

        fn turns(&self) -> Vec<(String, String)> {
            self.engine.turns.lock().unwrap().iter().map(|(s, t, ..)| (s.clone(), t.clone())).collect()
        }

        fn hero(&self) -> HeldSession {
            self.held.list().into_iter().find(|h| h.title == "New work: make the hero calmer").expect("the hero session")
        }

        /// Nothing more was done to the login session than its first turn.
        fn login_untouched(&self) {
            assert!(!self.engine.stopped.lock().unwrap().iter().any(|s| s == LOGIN), "the login session stopped");
            assert_ne!(self.held.get(LOGIN).unwrap().state, SessionState::Ended);
            assert!(self.path.unread(LOGIN).is_empty(), "sent to the login session");
            assert_eq!(self.turns().iter().filter(|(s, _)| s == LOGIN).count(), 1);
        }
    }

    /// What is typed while a start begins, and names nothing, is about that
    /// start, not the session acted on before it: whether its worktree is
    /// still being made or its first turn has started.
    #[test]
    fn oc03_what_is_typed_as_a_start_begins_is_about_that_start() {
        for at in [GateAt::BeforeReady, GateAt::AfterTurn] {
            // "stop it".
            let gate = Gate::new(at);
            let mut r = Real::starting(&format!("focus-stop-{at:?}"), &gate);
            r.types("stop it");
            r.says("Stopped \"New work: make the hero calmer\"");
            r.login_untouched();
            gate.open();
            until("the start is over", || r.desk.take_placed());
            r.login_untouched();
            assert_eq!(r.hero().state, SessionState::Ended);
            // Nothing of it ran, or what did is stopped.
            let (ran, stopped) = (r.engine.begun.lock().unwrap().len(), r.engine.stopped.lock().unwrap().clone());
            match at {
                GateAt::BeforeReady => assert_eq!((ran, stopped.len()), (0, 0)),
                GateAt::AfterTurn => assert_eq!((ran, stopped), (1, vec![r.hero().session])),
            }

            // "also add a footer".
            let gate = Gate::new(at);
            let mut r = Real::starting(&format!("focus-more-{at:?}"), &gate);
            r.types("also add a footer");
            r.says("Sent to \"New work: make the hero calmer\"");
            r.login_untouched();
            gate.open();
            r.says("Started in shop");
            let hero = r.hero().session;
            assert_eq!(r.path.unread(&hero).len(), 1, "kept for its first turn's end");
            r.path.turn_ended(&hero);
            assert_eq!(r.turns().last().unwrap(), &(hero, "also add a footer".to_string()));
            r.login_untouched();
        }
    }

    /// A start that ends late does not take the focus back from what was
    /// typed since.
    #[test]
    fn oc03_a_start_that_ends_late_takes_no_focus_back() {
        let gate = Gate::new(GateAt::AfterTurn);
        let mut r = Real::starting("focus-late", &gate);
        r.types("tell the login one to round down");
        r.says("Sent to \"Fix the login test\"");
        gate.open();
        r.says("Started in shop");
        r.types("stop it");
        r.says("Stopped \"Fix the login test\"");
        assert_eq!(*r.engine.stopped.lock().unwrap(), [LOGIN]);
        assert_ne!(r.hero().state, SessionState::Ended);
    }

    /// A start being sent to another machine has no record here to name:
    /// what means it, by its words or as "it", waits for it and reaches it
    /// there. What names another session does not wait.
    #[test]
    fn oc03_what_means_a_start_sent_elsewhere_waits_for_it() {
        let there = || Decision::Started(SessionRef { title: "Make the hero calmer".into(), project: "shop".into(), machine: Some("laptop".into()), ..fake::session_ref() });
        for (n, text, act) in [(0, "stop it", Act::Stop), (1, "stop the hero one", Act::Stop), (2, "also add a footer", Act::Message)] {
            let mut r = Real::sent_away(&format!("away-{n}"), there());
            r.types(text);
            r.desk.pass(&r.bot, &r.m, now());
            r.login_untouched();
            assert_eq!(r.bot.said().len(), 1, "it waits: {:?}", r.bot.said());
            r.place.gate.go.store(true, Ordering::SeqCst);
            until("it reaches the other machine", || r.place.sent.lock().unwrap().len() == 2);
            assert_eq!(r.place.sent.lock().unwrap()[1], Route::Continue { session: fake::SESSION.into(), act }, "{text}");
            r.login_untouched();
        }
        let mut r = Real::sent_away("away-other", there());
        r.types("stop the login one");
        r.says("Stopped \"Fix the login test\"");
        assert_eq!(*r.engine.stopped.lock().unwrap(), [LOGIN]);
        r.place.gate.go.store(true, Ordering::SeqCst);
        r.says("Started in shop");
    }

    /// "How is it going?" while a start is still being sent to another
    /// machine, which has no record here, says it is worked on.
    #[test]
    fn oc03_how_it_is_going_tells_of_a_start_still_being_sent() {
        let mut r = Real::sent_away("away-going", fake::started());
        *r.m.sessions.lock().unwrap() = Some(r.held.list());
        r.types("how is it going?");
        let said = r.bot.said();
        assert!(said.last().unwrap().ends_with("\n\nStill working on \"new work: make the hero calmer in shop\""), "{said:?}");
        r.place.gate.go.store(true, Ordering::SeqCst);
        r.says("Started in");
    }

    /// The other machine refuses it: "stop it" typed meanwhile asks which,
    /// and never stops the session before it.
    #[test]
    fn oc03_a_stop_for_a_start_that_was_refused_elsewhere_asks() {
        let mut r = Real::sent_away("away-refused", fake::refused(gruntas_client::direction::failure::Failure::NotOptedIn));
        r.types("stop it");
        r.place.gate.go.store(true, Ordering::SeqCst);
        let asked = |r: &Real| r.bot.said().iter().any(|t| t.starts_with("Which session?"));
        for _ in 0..200 {
            if asked(&r) {
                break;
            }
            r.desk.pass(&r.bot, &r.m, now());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(asked(&r), "{:?}", r.bot.said());
        r.login_untouched();
    }

    /// The other machine does not answer in time, refuses it or asks: "stop
    /// it" typed after that is said, or in the same look as the start, asks
    /// which, and never stops the session before it.
    #[test]
    fn oc03_a_stop_after_a_start_that_came_to_nothing_elsewhere_asks() {
        let no_answer = || Decision::Refused(Refusal { code: "no_answer".into(), line: "laptop did not answer in time. It may still start it there".into(), fix: Fix { label: "See what runs on laptop".into(), command: "gruntas status".into() } });
        for (n, answer, says) in [(0, no_answer(), "It may still start it there"), (1, fake::asked(), "Where?")] {
            let mut r = Real::sent_away(&format!("away-after-{n}"), answer.clone());
            r.place.gate.go.store(true, Ordering::SeqCst);
            r.says(says);
            r.types("stop it");
            r.says("Which session?");
            r.login_untouched();

            let mut r = Real::new(&format!("away-with-{n}"), |_| {}, Some(answer));
            r.place.gate.go.store(true, Ordering::SeqCst);
            r.bot.text(8, "new work: make the hero calmer in shop");
            r.bot.text(9, "stop it");
            let asked = |r: &Real| r.bot.said().iter().any(|t| t.starts_with("Which session?"));
            let started = Instant::now();
            while !asked(&r) {
                assert!(started.elapsed() < Duration::from_secs(30), "never asked: {:?}", r.bot.said());
                r.desk.pass(&r.bot, &r.m, now());
            }
            r.login_untouched();
        }
    }

    /// A start that takes long is said once to be still starting, by its
    /// title and project.
    #[test]
    fn oc03_a_start_that_takes_long_is_said_once_to_be_starting() {
        let gate = Gate::new(GateAt::BeforeReady);
        let mut r = Real::starting("still-starting", &gate);
        *r.m.sessions.lock().unwrap() = Some(r.held.list());
        r.desk = r.desk.paced(jiff::tz::TimeZone::UTC, Duration::from_millis(20), Duration::ZERO);
        for _ in 0..3 {
            r.desk.pass(&r.bot, &r.m, now());
        }
        let said = r.bot.said();
        assert!(said.len() == 2 && said[1].starts_with("Still starting \"New work: make the hero calmer\" in shop"), "{said:?}");
        gate.open();
        r.says("Started in shop");
    }

    /// What a start came to once the assistant's run no longer waited for
    /// it: a start gets its line, one that failed or asks says so.
    #[test]
    fn oc03_a_late_start_of_the_assistants_is_said_whatever_it_came_to() {
        let d = dir("late");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        let mut desk = desk(&d);
        for (n, decision, says) in [(1, fake::started(), "Started in"), (2, fake::refused(gruntas_client::direction::failure::Failure::NotOptedIn), "Nothing was started for \"fix the login test\""), (3, fake::asked(), "Nothing was started yet for \"fix the login test\"")] {
            chat_route::late(&d, "fix the login test", n, &decision, now()).unwrap();
            desk.pass(&bot, &m, now());
            assert!(bot.said().len() == n as usize && bot.said().last().unwrap().starts_with(says), "{:?}", bot.said());
        }
        assert!(chat_route::said_for(&d, 1, now()), "a started one can be stopped from its line");
    }

    /// Text the action takes long to leave unplaced, on a machine that is
    /// not the assistant's, still reaches the assistant's: never
    /// acknowledged, and the chat told once that it waits.
    #[test]
    fn oc03_text_slow_to_leave_unplaced_stays_with_the_registry() {
        let d = dir("slow-unplaced");
        let slow = Arc::new(Slow::default());
        let (bot, m) = (Bot::default(), Machine { slow: Some(slow.clone()), designated: false, ..Machine::new(&d) });
        let mut desk = desk(&d);
        bot.text(1, "why is it so slow?");
        desk.pass(&bot, &m, now());
        desk.pass(&bot, &m, now());
        slow.go.store(true, Ordering::SeqCst);
        until("it is left unplaced", || desk.take_placed());
        for _ in 0..2 {
            desk.pass(&bot, &m, now());
        }
        assert_eq!(bot.held.lock().unwrap().len(), 1, "left for the assistant's machine");
        assert!(bot.said().len() == 1 && bot.said()[0].contains("Waiting for the assistant"), "{:?}", bot.said());
        assert_eq!(slow.handed.lock().unwrap().len(), 1);
        assert!(!chat_route::said_for(&d, 1, now()) && !desk.asker().waits());
    }

    /// "Is it done?" in reply to a message is about what that message says,
    /// so it is the assistant's, with the message; one that names a session
    /// is still answered from the facts.
    #[test]
    fn oc03_a_general_question_in_reply_to_a_message_is_the_assistants() {
        let d = dir("quoted");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        *m.sessions.lock().unwrap() = Some(vec![fake::held_session()]);
        let mut desk = desk(&d);
        bot.reply(1, "is it done?", "The deploy to staging is running");
        desk.pass(&bot, &m, now());
        assert!(bot.said().is_empty(), "no list of sessions: {:?}", bot.said());
        desk.asker().pass(&bot, &m, now());
        assert_eq!(bot.said(), ["re: is it done?"]);
        bot.reply(2, "is the login test done?", "The deploy to staging is running");
        desk.pass(&bot, &m, now());
        assert!(bot.said().last().unwrap().starts_with("Fix the login test"), "{:?}", bot.said());
    }

    /// `file` can't be written in `d`: its temporary file is a directory.
    fn unwritable(d: &Path, file: &str) -> PathBuf {
        let tmp = d.join(format!("{file}.{}.tmp", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        tmp
    }

    /// A message that can't be kept, or remembered as taken, is not acted
    /// on: it stays with the registry, and is acted on once it can be.
    #[test]
    fn oc03_a_message_that_cannot_be_kept_stays_with_the_registry() {
        for (i, file) in ["chat-asks.json", TAKEN].into_iter().enumerate() {
            let d = dir(&format!("unkept-{i}"));
            let (bot, m) = (Bot::default(), Machine::new(&d));
            let mut desk = desk(&d);
            let blocked = unwritable(&d, file);
            bot.text(1, "make the hero calmer");
            desk.pass(&bot, &m, now());
            assert!(m.placed.lock().unwrap().is_empty(), "{file}");
            assert_eq!(bot.held.lock().unwrap().len(), 1, "{file}: with the registry");
            assert!(!desk.asker().waits(), "{file}");
            std::fs::remove_dir(&blocked).unwrap();
            desk.pass(&bot, &m, now());
            desk.pass(&bot, &m, now());
            assert_eq!(m.placed.lock().unwrap().len(), 1, "{file}: acted on once");
            assert!(bot.held.lock().unwrap().is_empty(), "{file}");
        }
    }

    /// A question whose run can't be recorded as started is not started, as
    /// a restart would run it again: the chat says why, and it is not
    /// counted.
    #[test]
    fn oc03_a_run_that_cannot_be_recorded_is_not_started() {
        let d = dir("unrecorded");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        let mut desk = desk(&d);
        bot.text(1, "why Stripe?");
        desk.pass(&bot, &m, now());
        unwritable(&d, "chat-asks.json");
        desk.asker().pass(&bot, &m, now());
        assert!(m.asked.lock().unwrap().is_empty());
        assert!(bot.said().len() == 1 && bot.said()[0].contains("can't save its files"), "{:?}", bot.said());
        assert!(!d.join("chat-requests.json").exists(), "not counted");
    }

    /// A record that does not read is set aside as it is, never written
    /// over, and the chat is told once.
    #[test]
    fn oc03_a_record_that_does_not_read_is_set_aside_and_said() {
        let d = dir("unread");
        std::fs::write(d.join("chat-asks.json"), "{not json").unwrap();
        let (bot, m) = (Bot::default(), Machine::new(&d));
        // The items' desk leaves it to Gruntas's.
        Desk::taking(d.clone(), Takes::Items).pass(&bot, &m, now());
        let mut first = desk(&d);
        bot.text(1, "make the hero calmer");
        first.pass(&bot, &m, now());
        first.pass(&bot, &m, now());
        desk(&d).pass(&bot, &m, now());
        let asides: Vec<_> = std::fs::read_dir(&d).unwrap().filter_map(Result::ok).filter(|f| f.file_name().to_string_lossy().starts_with("chat-asks.json.unread.")).collect();
        assert!(asides.len() == 1 && std::fs::read(asides[0].path()).unwrap() == b"{not json", "{asides:?}");
        let said = bot.said();
        assert!(said.len() == 2 && said[0].contains("couldn't read which of your messages") && said[1].contains("Started in"), "{said:?}");
    }

    /// How work is going is answered with each session's facts, with no
    /// run, when no account can run one.
    #[test]
    fn oc03_how_it_is_going_is_answered_from_the_facts_with_no_account() {
        let d = dir("facts");
        let (bot, mut m) = (Bot::default(), Machine::new(&d));
        m.refuses = true;
        m.work = Work { changed: Some(true), pr: None };
        let started = |mins: i64| (now() - jiff::SignedDuration::from_mins(mins)).as_millisecond();
        let hero = HeldSession { title: "Calmer hero".into(), project: "website".into(), started_ms: started(12), ..fake::held_session() };
        let done = HeldSession { session: fake::OTHER.into(), title: "Minor polish".into(), project: "website".into(), state: SessionState::Idle, started_ms: started(125), ..fake::held_session() };
        // Its end, with the PR, said on its route line.
        let outcome: Outcome = serde_json::from_value(serde_json::json!({
            "ended": { "session": done.session, "branch": done.branch, "changed": true, "end": "done" },
            "pr": { "pr": "opened", "url": "https://github.com/acme/website/pull/7" },
        }))
        .unwrap();
        chat_route::outcome(&d, &outcome, &done, now()).unwrap();
        *m.sessions.lock().unwrap() = Some(vec![hero.clone(), done.clone()]);
        let mut desk = desk(&d);
        bot.text(1, "How is it going?");
        let received = Instant::now();
        desk.pass(&bot, &m, now());
        assert!(received.elapsed() < AT_ONCE);
        let said = bot.said().last().unwrap().clone();
        assert_eq!(said, "Calmer hero · website\nRunning · 12 min · files changed\n\nMinor polish · website\nReady · 2 h · files changed\nhttps://github.com/acme/website/pull/7");
        for hidden in [&hero.session, &done.session, &hero.worktree, &hero.machine] {
            assert!(!said.contains(hidden.as_str()), "{hidden}: {said}");
        }
        assert!(!desk.asker().waits(), "no run is asked for");
        // Said, and the daemon ended before it was taken: said again under
        // the same id, which the registry shows once.
        std::fs::remove_file(d.join(gruntas_harness::sync::chat::TAKEN)).unwrap();
        bot.text(1, "How is it going?");
        desk.pass(&bot, &m, now());
        let ids: Vec<String> = bot.sent.lock().unwrap().iter().filter_map(|s| if let ChatSend::Message { id, text, .. } = s { (*text == said).then(|| id.clone()) } else { None }).collect();
        assert!(ids.len() == 2 && ids[0] == ids[1], "{ids:?}");
        // Another asking is another message.
        bot.text(3, "How is it going?");
        desk.pass(&bot, &m, now());
        assert!(matches!(bot.sent.lock().unwrap().last(), Some(ChatSend::Message { id, .. }) if *id != ids[0]));
        // One the facts can't answer is the assistant's, and says why not.
        bot.text(2, "how is the newsletter going?");
        desk.pass(&bot, &m, now());
        desk.asker().pass(&bot, &m, now());
        assert_eq!(bot.said().last().unwrap(), "no account can run the assistant");
    }

    /// Two questions asked in a row are both answered, in order, the second
    /// told what the first was answered.
    #[test]
    fn oc03_two_questions_in_a_row_are_both_answered_in_order() {
        let d = dir("two");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        m.go.store(false, Ordering::SeqCst);
        let mut desk = desk(&d);
        let asker = desk.asker();
        bot.text(1, "why Stripe?");
        desk.pass(&bot, &m, now());
        std::thread::scope(|s| {
            s.spawn(|| asker.pass(&bot, &m, now()));
            until("the first run works", || m.asked.lock().unwrap().len() == 1);
            bot.text(2, "and why not Adyen?");
            desk.pass(&bot, &m, now());
            m.go.store(true, Ordering::SeqCst);
        });
        assert_eq!(bot.said(), ["re: why Stripe?", "re: and why not Adyen?"]);
        assert!(!asker.waits());
    }

    /// A daemon that ends anywhere between taking a message and dealing
    /// with it leaves one the next daemon answers, or says it can't: never
    /// lost, never acted on twice.
    #[test]
    fn oc03_a_restart_neither_loses_a_message_nor_acts_on_it_twice() {
        // `dies`, what was typed, whether the next daemon asks it again, and what it says.
        for (i, (dies, text, asked, says)) in [
            (Dies::Placing, "make the hero calmer", 0, "Gruntas restarted as it took \"make the hero calmer\"."),
            (Dies::Placing, "why Stripe?", 0, "Gruntas restarted as it took \"why Stripe?\"."),
            (Dies::Asked, "why Stripe?", 1, "re: why Stripe?"),
            (Dies::Running, "why Stripe?", 0, "Gruntas restarted before it answered \"why Stripe?\". Ask it again"),
        ]
        .into_iter()
        .enumerate()
        {
            let d = dir(&format!("restart-{i}"));
            let (bot, m) = (Bot::default(), Machine::new(&d));
            *m.dies.lock().unwrap() = Some(dies);
            bot.text(1, text);
            let delivered = bot.held.lock().unwrap().clone();
            let mut first = desk(&d);
            first.pass(&bot, &m, now());
            first.asker().pass(&bot, &m, now());

            // The next daemon, on what the first left as it ended; the
            // registry delivers again what was never acknowledged.
            let left = after(&d);
            let (bot, next) = (Bot::default(), Machine::new(&left));
            *bot.held.lock().unwrap() = delivered;
            let mut second = desk(&left);
            second.pass(&bot, &next, now());
            second.asker().pass(&bot, &next, now());
            assert!(next.placed.lock().unwrap().is_empty(), "{dies:?} {text}: never handed to the action again");
            assert_eq!(next.asked.lock().unwrap().len(), asked, "{dies:?} {text}");
            let said = bot.said();
            assert!(said.len() == 1 && said[0].starts_with(says), "{dies:?} {text}: {said:?}");
            assert!(bot.held.lock().unwrap().is_empty(), "{dies:?}: acknowledged");
            // And once only: a third daemon has nothing left to say.
            let third = desk(&left);
            third.asker().pass(&bot, &next, now());
            assert_eq!(bot.said().len(), 1, "{dies:?}");
        }
    }

    /// A message kept but not yet taken as the daemon ended was never acted
    /// on: the registry delivers it, and it is acted on once. One placed,
    /// its route line said, says nothing more. Questions that waited behind
    /// a run are answered, in order.
    #[test]
    fn oc03_a_restart_takes_up_what_waited() {
        let d = dir("waited");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        *m.dies.lock().unwrap() = Some(Dies::Placing);
        bot.text(1, "make the hero calmer");
        let delivered = bot.held.lock().unwrap().clone();
        desk(&d).pass(&bot, &m, now());
        let left = after(&d);
        // Not taken: the crash came between the two writes.
        std::fs::remove_file(left.join(gruntas_harness::sync::chat::TAKEN)).unwrap();
        let (bot, next) = (Bot::default(), Machine::new(&left));
        *bot.held.lock().unwrap() = delivered;
        let mut second = desk(&left);
        second.asker().pass(&bot, &next, now());
        second.pass(&bot, &next, now());
        second.asker().pass(&bot, &next, now());
        assert_eq!(next.placed.lock().unwrap().len(), 1);
        assert_eq!(bot.said().len(), 1, "its route line alone: {:?}", bot.said());

        // Placed, its line said, and the daemon ended before it said so here.
        let d = dir("placed");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        *m.dies.lock().unwrap() = Some(Dies::Placing);
        bot.text(1, "make the hero calmer");
        desk(&d).pass(&bot, &m, now());
        std::fs::copy(d.join(chat_route::LINES), after(&d).join(chat_route::LINES)).unwrap();
        let bot = Bot::default();
        desk(&after(&d)).asker().pass(&bot, &m, now());
        assert!(bot.said().is_empty(), "{:?}", bot.said());

        let d = dir("queued");
        let (bot, m) = (Bot::default(), Machine::new(&d));
        let mut first = desk(&d);
        bot.text(1, "why Stripe?");
        bot.text(2, "and why not Adyen?");
        first.pass(&bot, &m, now());
        drop(first);
        desk(&d).asker().pass(&bot, &m, now());
        assert_eq!(bot.said(), ["re: why Stripe?", "re: and why not Adyen?"]);
    }
}
