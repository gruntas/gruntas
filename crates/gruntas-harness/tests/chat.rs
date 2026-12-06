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
    assert_eq!(text, "Which payment provider?");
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
        "studio doesn't take this from your phone. On studio, run `gruntas remote answer`."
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
        "studio · storefront · Decision — Which payment provider?"
    );
    assert!(
        b.starts_with("studio · storefront · Decision — Which payment provider?"),
        "{b}"
    );
    let ChatSend::Message { text, .. } = &one[0] else {
        panic!()
    };
    assert_eq!(text, "Which payment provider?", "the ring in full");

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

#[test]
#[ignore = "TC04: replying to a session's follow-up delivers the text to it, recorded with via telegram and the chat message's id"]
fn tc04_a_reply_to_a_sessions_follow_up_delivers_to_it_with_the_chat_message_id() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: after that message the session's finish posts one follow-up with its status summary; a later finish posts nothing unless messaged again"]
fn tc04_a_messaged_session_reports_its_first_finish_once() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a session that asks a decision after the message posts the follow-up with the decision's buttons, and no separate ring"]
fn tc04_a_decision_asked_after_the_message_comes_as_the_follow_up_not_a_ring() {
    unimplemented!("TC04")
}

#[test]
#[ignore = "TC04: a Codex session answers in one line why it can't be steered"]
fn tc04_a_codex_session_says_in_one_line_why_it_cant_be_steered() {
    unimplemented!("TC04")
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
