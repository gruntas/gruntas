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

#[test]
#[ignore = "TC03: tapping an option on a reversible decision's ring answers it on its machine, via telegram, and the message becomes \"Answered: <option>.\" with no buttons"]
fn tc03_a_tapped_option_answers_a_reversible_decision_and_the_ring_shows_the_answer() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: replying to a reversible decision's ring in own words answers it with those words"]
fn tc03_a_reply_in_own_words_answers_a_reversible_decision() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a decision not marked reversible rings with only \"Approve with Face ID\""]
fn tc03_a_decision_not_marked_reversible_shows_only_approve_with_face_id() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a machine at remote off refuses the tap in words naming the command that raises it"]
fn tc03_a_machine_at_remote_off_refuses_the_tap_naming_the_command() {
    unimplemented!("TC03")
}

#[test]
#[ignore = "TC03: a digest has one labelled line and button per folded item, and each sends that item in full"]
fn tc03_a_digest_has_one_button_per_folded_item_that_sends_it_in_full() {
    unimplemented!("TC03")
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
        rings::observe(&daemon, &[], None, &me, t0).unwrap();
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
        rings::observe(&daemon, &[], None, &me, t3).unwrap();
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
        rings::observe(&daemon, &[], None, &me, t0).unwrap();
        message_at(&daemon, "0190f3c2-0000-4000-8000-0000000000c3", 814, t1);
        opens(&daemon, "cart", true, "0190f3c2-0000-4000-8000-0000000000d1", t2);
        // The rings see it first, and keep it from ringing: it is the follow-up's.
        watch.observe(&daemon, &[], t3);
        rings::observe(&daemon, &[], None, &me, t3).unwrap();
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
            "studio doesn't take this from your phone. On studio, run `gruntas remote steer`."
        );
        assert!(
            !daemon.join(follow::FILE).exists() || pending(&daemon).as_array().unwrap().is_empty()
        );
    }
}

// TC05 — Have Gruntas answer what the person writes in the chat.

#[test]
#[ignore = "TC05: free text gets typing and a reply within about 10 seconds on an idle machine, or \"Working on it…\" first"]
fn tc05_free_text_gets_typing_then_a_reply_or_working_on_it() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: a question about status is answered from the machines' status; a transcript is read only from machines at remote full"]
fn tc05_status_is_answered_and_transcripts_read_only_at_remote_full() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: a second question can refer to the first (\"and the other one?\") within 24 hours"]
fn tc05_a_follow_up_question_has_the_last_24_hours_as_context() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: the designation flag is announced on gruntas assistant on, withdrawn on off, and moved on move"]
fn tc05_the_designation_flag_follows_on_off_and_move() {
    unimplemented!("TC05")
}

#[test]
#[ignore = "TC05: the 201st chat request in a day is answered with one line saying the cap and when it resets"]
fn tc05_the_201st_request_in_a_day_says_the_cap_and_when_it_resets() {
    unimplemented!("TC05")
}

// TC06 — Let Gruntas act on what the person writes: message, interrupt, answer.

#[test]
#[ignore = "TC06: \"Tell <session> to <x>\" delivers to that session and replies with what was sent and to whom; the act is in the ledger with the chat message id"]
fn tc06_tell_a_session_delivers_and_the_ledger_has_the_chat_message_id() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: \"Stop <session>\" interrupts it; with nothing running it says so"]
fn tc06_stop_a_session_interrupts_it_or_says_nothing_runs() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: \"Answer <decision> with <option>\" answers a reversible decision; a non-reversible one gets the Face ID button"]
fn tc06_answer_a_reversible_decision_or_send_the_face_id_button() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: two sessions matching the words get a question back, not an act"]
fn tc06_an_ambiguous_target_gets_a_question_back() {
    unimplemented!("TC06")
}

#[test]
#[ignore = "TC06: a target with assistant off, out of reach, or below the needed remote refuses, and Gruntas relays the refusal in words"]
fn tc06_a_target_that_refuses_is_relayed_in_words() {
    unimplemented!("TC06")
}
