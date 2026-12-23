//! The chat's contract (the chat-first Telegram spec, TC01): its wire
//! shapes round-trip as the fixtures the registry and the relay copy write
//! them (`fixtures/chat_wire.json`), and a machine judges a chat act by its
//! `remote` level and the decision's reversibility (D3, D6, D16, R-TC-10).

use gruntas_core::assistant::basis::{Basis, Cites};
use gruntas_core::chat::{
    Act, AssistantFlag, ChatAct, ChatInput, ChatItem, ChatRefusal, ChatSend, ChatUpdate, MAX_TEXT,
    Press, VIA, telegram_text,
};
use gruntas_core::lists::Choice;
use gruntas_core::protocol::OriginKind;
use gruntas_core::remote::Remote;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn corpus() -> Value {
    serde_json::from_str(include_str!("fixtures/chat_wire.json")).unwrap()
}

fn cases<'a>(c: &'a Value, key: &str) -> &'a [Value] {
    c[key]
        .as_array()
        .unwrap_or_else(|| panic!("no {key} in the corpus"))
}

/// `json` read as `T` and written again, unchanged.
fn round_trip<T: Serialize + DeserializeOwned>(name: &str, json: &Value) -> T {
    let t: T = serde_json::from_value(json.clone())
        .unwrap_or_else(|e| panic!("{name}: does not read: {e}"));
    assert_eq!(
        &serde_json::to_value(&t).unwrap(),
        json,
        "{name}: does not round-trip"
    );
    t
}

#[test]
fn tc01_every_chat_update_round_trips_and_names_the_message_its_act_records() {
    let c = corpus();
    for case in cases(&c, "updates") {
        let name = case["name"].as_str().unwrap();
        let u: ChatUpdate = round_trip(name, &case["json"]);
        assert_eq!(u.check(), Ok(()), "{name}");
        assert_eq!(u.message(), case["message"].as_i64().unwrap(), "{name}");
    }
}

#[test]
fn tc01_every_send_round_trips_and_renders_as_the_relay_sends_it() {
    let c = corpus();
    for case in cases(&c, "sends") {
        let name = case["name"].as_str().unwrap();
        let s: ChatSend = round_trip(name, &case["json"]);
        assert_eq!(s.check(), Ok(()), "{name}");
        let rendered = match &s {
            ChatSend::Message { label, text, .. } | ChatSend::Edit { label, text, .. } => {
                Some(telegram_text(label.as_ref(), text))
            }
            ChatSend::Typing | ChatSend::Pin { .. } => None,
        };
        assert_eq!(rendered.as_deref(), case["telegramText"].as_str(), "{name}");
    }
}

#[test]
fn tc01_the_designation_flag_and_the_chat_basis_round_trip() {
    let c = corpus();
    for case in cases(&c, "flags") {
        let f: AssistantFlag = round_trip(case["name"].as_str().unwrap(), &case["json"]);
        assert_eq!(f.check(), Ok(()));
    }
    for case in cases(&c, "bases") {
        let b: Basis = round_trip(case["name"].as_str().unwrap(), &case["json"]);
        assert_eq!(b.cites, Cites::Chat { message: 812 });
    }
    assert!(
        serde_json::from_value::<AssistantFlag>(
            serde_json::json!({"account": "usr_1", "runs": true, "machine": "studio"})
        )
        .is_err(),
        "the flag says nothing else of the assistant (D17)"
    );
}

#[test]
fn tc01_a_shape_out_of_bounds_reads_but_fails_its_check() {
    let c = corpus();
    for case in cases(&c, "invalid") {
        let (why, json) = (case["why"].as_str().unwrap(), &case["json"]);
        let checked = match case["shape"].as_str().unwrap() {
            "update" => serde_json::from_value::<ChatUpdate>(json.clone())
                .unwrap()
                .check(),
            "send" => serde_json::from_value::<ChatSend>(json.clone())
                .unwrap()
                .check(),
            "flag" => serde_json::from_value::<AssistantFlag>(json.clone())
                .unwrap()
                .check(),
            other => panic!("no shape {other}"),
        };
        assert!(checked.is_err(), "{why}: passed its check");
    }
    let long = ChatUpdate {
        id: "0190f3c2-0000-4000-8000-0000000000c1".into(),
        at: "2026-12-06T10:00:00Z".into(),
        input: ChatInput::Text {
            message: 1,
            text: "é".repeat(MAX_TEXT + 1),
        },
    };
    assert!(long.check().is_err(), "Telegram's limit is in characters");
}

#[test]
fn tc01_each_update_asks_the_act_d2_says() {
    let c = corpus();
    let acts: Vec<Result<Act, String>> = cases(&c, "updates")
        .iter()
        .map(|case| {
            serde_json::from_value::<ChatUpdate>(case["json"].clone())
                .unwrap()
                .act()
                .map(|a| a.act)
        })
        .collect();
    let decision = "0190f3c2-0000-4000-8000-0000000000d1".to_string();
    let session = "0190f3c2-0000-7000-8000-0000000000aa".to_string();
    assert_eq!(
        acts,
        vec![
            Ok(Act::Ask {
                text: "what's stuck?".into(),
                quoted: None
            }),
            Ok(Act::Answer {
                decision: decision.clone(),
                choice: Choice::Text("Stripe, and keep the old keys".into())
            }),
            Ok(Act::Message {
                session: session.clone(),
                text: "use Stripe".into()
            }),
            Ok(Act::Ask {
                text: "why did it fail?".into(),
                quoted: Some("studio · storefront · Failed: tests red".into())
            }),
            Ok(Act::Answer {
                decision: decision.clone(),
                choice: Choice::Option("b".into())
            }),
            Ok(Act::Interrupt {
                session: session.clone()
            }),
            Ok(Act::Deny {
                decision: "0190f3c2-0000-4000-8000-0000000000d3".into()
            }),
        ]
    );
    // A press that does not fit its item is no act.
    let press = |reference: &str, item: ChatItem| {
        ChatUpdate {
            id: "0190f3c2-0000-4000-8000-0000000000c1".into(),
            at: "2026-12-06T10:00:00Z".into(),
            input: ChatInput::Button {
                to: 1,
                reference: reference.into(),
                item,
            },
        }
        .act()
    };
    assert!(
        press(
            "stop",
            ChatItem::Decision {
                decision: decision.clone()
            }
        )
        .is_err()
    );
    assert!(press("option:a", ChatItem::Session { session }).is_err());
    assert!(
        press(
            "option:g",
            ChatItem::Decision {
                decision: decision.clone()
            }
        )
        .is_err()
    );
    assert!(press("approve", ChatItem::Decision { decision }).is_err());
    assert_eq!(
        Press::parse(&Press::Option("f".into()).reference()),
        Some(Press::Option("f".into()))
    );
    assert_eq!(Press::parse(&Press::Stop.reference()), Some(Press::Stop));
    assert_eq!(Press::parse(&Press::Deny.reference()), Some(Press::Deny));
    assert!(
        press(
            "deny",
            ChatItem::Session {
                session: "0190f3c2-0000-7000-8000-0000000000aa".into()
            }
        )
        .is_err()
    );
}

#[test]
fn tc01_a_chat_act_is_the_persons_via_telegram() {
    let o = ChatAct::origin();
    assert_eq!(
        (o.kind, o.via.as_deref(), o.session_id, o.device, o.role),
        (OriginKind::Person, Some(VIA), None, None, None)
    );
    assert_eq!(VIA, "telegram");
}

#[test]
fn tc01_a_machine_admits_a_chat_act_by_its_remote_level_and_the_decisions_reversibility() {
    let c = corpus();
    for case in cases(&c, "admit") {
        let remote = Remote::parse(case["remote"].as_str().unwrap()).unwrap();
        let act = ChatAct {
            message: 1,
            act: serde_json::from_value(case["act"].clone()).unwrap(),
        };
        let got = act.admit(remote, "studio", case["reversible"].as_bool().unwrap());
        let want = case["refused"].as_str();
        assert_eq!(got.as_ref().err().map(ChatRefusal::code), want, "{case}");
        if let Err(r) = got {
            assert_eq!(
                Some(r.to_string().as_str()),
                case["says"].as_str(),
                "{case}"
            );
        }
    }
}

#[test]
fn tc01_the_tickets_refusals_in_its_words() {
    let decision = |reversible: bool, choice: Choice, remote: Remote| {
        ChatAct {
            message: 9,
            act: Act::Answer {
                decision: "0190f3c2-0000-4000-8000-0000000000d1".into(),
                choice,
            },
        }
        .admit(remote, "studio", reversible)
    };
    let message = |remote: Remote| {
        ChatAct {
            message: 9,
            act: Act::Message {
                session: "0190f3c2-0000-7000-8000-0000000000aa".into(),
                text: "hi".into(),
            },
        }
        .admit(remote, "studio", false)
    };
    // At answer: a reversible decision yes, a session no, in the ticket's words.
    assert_eq!(
        decision(true, Choice::Option("a".into()), Remote::Answer),
        Ok(())
    );
    assert_eq!(
        message(Remote::Answer).unwrap_err().to_string(),
        "studio doesn't take this from your phone. On studio, run gruntas remote steer."
    );
    // At off: nothing. At steer: both.
    assert!(
        decision(true, Choice::Option("a".into()), Remote::Off).is_err()
            && message(Remote::Off).is_err()
    );
    assert!(
        decision(true, Choice::Option("a".into()), Remote::Steer).is_ok()
            && message(Remote::Steer).is_ok()
    );
    // Own words: only on a reversible decision; else the Face ID path.
    assert_eq!(
        decision(true, Choice::Text("Stripe".into()), Remote::Steer),
        Ok(())
    );
    let refused = decision(false, Choice::Text("Stripe".into()), Remote::Full).unwrap_err();
    assert_eq!(refused, ChatRefusal::NeedsFaceId);
    assert!(refused.to_string().contains("Face ID button"), "{refused}");
}

#[test]
fn tc01_a_request_to_the_assistant_moved_to_steer_and_reading_stays_at_full() {
    assert_eq!(Remote::needed("assistantRequest"), Some(Remote::Steer));
    for read in ["read", "changes", "ledger"] {
        assert_eq!(Remote::needed(read), Some(Remote::Full), "{read}");
    }
    assert!(Remote::Steer.takes("assistantRequest") && !Remote::Answer.takes("assistantRequest"));
    assert!(!Remote::Steer.takes("read") && !Remote::Steer.takes("ledger"));
}
