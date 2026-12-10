//! The assistant's records, rules, plans, allow-list and basis check
//! (the assistant's spec, D3, D5, D8, D9, D11–D13; AS01): records sealed
//! to the person with the writer's signature inside, refused for a wrong
//! signer, a lower revision or content over a cap; the basis check every
//! target runs, accepting a valid rule answer and plan step and refusing
//! each failing condition by name; and the fakes the slices test with.

use gruntas_core::assistant::basis::{self, Basis, BasisRefusal, Cites, Sent, Setting, Target};
use gruntas_core::assistant::fake::{MemoryRegistry, Person, ScriptedRun, decision};
use gruntas_core::assistant::{
    self, ApprovedPlan, AssistantRecord, Brief, FollowUp, FollowUpOn, LedgerEntry, MAX_FOLLOW_UPS,
    MAX_RULES, Notebook, Opened, Plan, PreviousDesignation, RecordKind, RecordRefusal, RecordStore,
    Rule, SignedRecord, Step, Stored, StoredRecommendation, TOOLS, step_hash,
};
use gruntas_core::e2e::{self, Label};
use gruntas_core::lists::{Choice, Decision, NewDecision};
use gruntas_core::protocol::{Origin, OriginKind, OriginRole};
use serde_json::json;

const PROJECT: &str = "github.com/acme/app";
const LIST: &str = "integration/billing";
const DECISION: &str = "0190f3c2-0000-4000-8000-0000000000d1";
const LEASE: &str = "2026-11-20T08:00:00Z";
const NOW: &str = "2026-11-29T09:00:00Z";

fn person() -> Person {
    Person::new("usr_1", &["laptop", "studio", "phone"])
}

fn rule() -> Rule {
    Rule {
        id: "rule-1".into(),
        project: PROJECT.into(),
        kind: "merge-order".into(),
        list: None,
        labels: vec!["merge now".into(), "wait".into()],
        answer: "merge now".into(),
        statement: "Merge a green ticket into the train as soon as it is reviewed.".into(),
        accepted_at: "2026-11-28T10:00:00Z".into(),
    }
}

fn a_decision() -> Decision {
    decision(
        DECISION,
        PROJECT,
        LIST,
        Some("merge-order"),
        &["merge now", "wait"],
    )
}

/// The assistant on the studio, reaching the laptop and the studio, with
/// the rule and nothing approved.
fn record(p: &Person) -> AssistantRecord {
    AssistantRecord {
        rules: vec![rule()],
        ..p.designated("studio", &["laptop", "studio"], LEASE)
    }
}

fn assistant() -> Origin {
    Origin {
        kind: OriginKind::Agent,
        session_id: None,
        device: None,
        attendance: None,
        via: None,
        role: Some(OriginRole::Assistant),
    }
}

fn now() -> jiff::Timestamp {
    NOW.parse().unwrap()
}

fn opened<T: assistant::Body>(
    p: &Person,
    sealed: &[u8],
    seen: Option<u64>,
) -> Result<Opened<T>, RecordRefusal> {
    assistant::open_record(sealed, &p.reader(seen))
}

/// AS01: both records round-trip, signed; the signer and revision come
/// back with the body.
#[test]
fn as01_records_round_trip_with_signatures() {
    let p = person();
    let r = AssistantRecord {
        focus: Some("billing ships today".into()),
        ..record(&p)
    };
    let sealed = p.seal("phone", &r, 3).unwrap();
    let got: Opened<AssistantRecord> = opened(&p, &sealed, None).unwrap();
    assert_eq!(
        (got.record, got.revision, got.signer),
        (r.clone(), 3, p.device("phone").id())
    );

    let nb = Notebook {
        epoch: 1,
        follow_ups: vec![FollowUp {
            at: NOW.into(),
            on: FollowUpOn::Decision {
                machine: p.device("laptop").id().to_string(),
                id: DECISION.into(),
            },
            kind: "check-again".into(),
        }],
        recommendations: vec![StoredRecommendation {
            machine: p.device("laptop").id().to_string(),
            decision: DECISION.into(),
            option: "a".into(),
            why: "It is green.".into(),
            evidence: vec!["art_1".into()],
        }],
        briefs: vec![Brief {
            id: "brief-1".into(),
            at: NOW.into(),
            text: "Gruntas answered 4 overnight.\nTwo wait on you.".into(),
            decisions: Vec::new(),
            gaps: Vec::new(),
            wrap: false,
        }],
        ledger_head: Some("ab".repeat(32)),
        ..Notebook::default()
    };
    let sealed = p.seal("studio", &nb, 7).unwrap();
    let got: Opened<Notebook> = assistant::open_notebook(
        &Stored {
            revision: 7,
            device: None,
            sealed,
        },
        &p.reader(Some(7)),
        &r,
        false,
    )
    .unwrap();
    assert_eq!(got.record, nb);
}

/// AS01 (D3): the assistant record from the recovery kit or from a device
/// off the list, and a notebook from any but the designated device under
/// the current epoch, are refused naming the signer.
#[test]
fn as01_a_wrong_signer_is_refused_naming_why() {
    let p = person();
    let r = record(&p);
    // The kit holds the person's keys but writes nothing.
    let kit = &p.kit;
    let sealed = assistant::seal_record(&r, &p.id, 1, &kit.id(), &kit.signing, &p.keys, 1).unwrap();
    let refused = opened::<AssistantRecord>(&p, &sealed, None).unwrap_err();
    assert!(
        matches!(refused, RecordRefusal::WrongSigner { ref why, .. } if why.contains("recovery kit")),
        "{refused}"
    );
    // A device of another person's, sealing with this person's keys.
    let other = Person::new("usr_2", &["intruder"]);
    let d = other.device("intruder");
    let sealed = assistant::seal_record(&r, &p.id, 1, &d.id(), &d.signing, &p.keys, 1).unwrap();
    let refused = opened::<AssistantRecord>(&p, &sealed, None).unwrap_err();
    assert!(
        matches!(refused, RecordRefusal::WrongSigner { ref why, .. } if why.contains("not on your device list")),
        "{refused}"
    );

    // The notebook's writer is the studio, under epoch 1.
    let nb = |by: &str, epoch: u64| Stored {
        revision: 1,
        device: None,
        sealed: p
            .seal(
                by,
                &Notebook {
                    epoch,
                    ..Notebook::default()
                },
                1,
            )
            .unwrap(),
    };
    let writer = |row: &Stored, r: &AssistantRecord, adopting: bool| {
        assistant::open_notebook(row, &p.reader(None), r, adopting).map(|_| ())
    };
    let refused = writer(&nb("laptop", 1), &r, false).unwrap_err();
    assert_eq!(refused.code(), "wrong_signer");
    assert!(
        refused.to_string().contains("designated device"),
        "{refused}"
    );
    let refused = writer(&nb("studio", 0), &r, false).unwrap_err();
    assert!(refused.to_string().contains("epoch 0"), "{refused}");
    // Off (the epoch raised past the designation's): nobody writes it.
    let off = AssistantRecord {
        epoch: 2,
        ..r.clone()
    };
    assert!(
        writer(&nb("studio", 1), &off, false)
            .unwrap_err()
            .to_string()
            .contains("off")
    );

    // Moved to the laptop under epoch 2: the laptop adopts the studio's
    // notebook of epoch 1 once, and only when adopting.
    let mut moved = p.designated("laptop", &["laptop"], LEASE);
    moved.epoch = 2;
    let d = moved.designation.as_mut().unwrap();
    d.epoch = 2;
    d.previous = Some(PreviousDesignation {
        device: p.device("studio").id().to_string(),
        epoch: 1,
    });
    assert!(writer(&nb("studio", 1), &moved, false).is_err());
    writer(&nb("studio", 1), &moved, true).unwrap();
    assert!(writer(&nb("phone", 1), &moved, true).is_err());
    writer(&nb("laptop", 2), &moved, false).unwrap();
    // Turned off since: nobody adopts it either.
    let moved_then_off = AssistantRecord {
        epoch: 3,
        ..moved.clone()
    };
    assert!(
        writer(&nb("studio", 1), &moved_then_off, true)
            .unwrap_err()
            .to_string()
            .contains("off")
    );
}

/// AS01 (D3): the signature covers the body, so a device's signature lifted
/// onto other content, another revision or the other record does not
/// verify; nor does a record sealed to another person.
#[test]
fn as01_a_signature_moved_onto_other_content_does_not_verify() {
    let p = person();
    let sealed = p
        .seal(
            "studio",
            &Notebook {
                epoch: 1,
                ..Notebook::default()
            },
            4,
        )
        .unwrap();
    let plain = e2e::open_from_person(&sealed, Label::Notebook, p.id.as_bytes(), &p.keys).unwrap();
    let signed: SignedRecord = serde_json::from_slice(&plain).unwrap();
    let reseal = |s: &SignedRecord, label: Label| {
        e2e::seal_to_person(
            &p.keys,
            1,
            label,
            p.id.as_bytes(),
            &serde_json::to_vec(s).unwrap(),
        )
        .unwrap()
    };

    let lifted = SignedRecord {
        body: serde_json::to_string(&Notebook {
            epoch: 1,
            ledger_head: Some("00".repeat(32)),
            ..Notebook::default()
        })
        .unwrap(),
        ..signed.clone()
    };
    assert!(
        matches!(opened::<Notebook>(&p, &reseal(&lifted, Label::Notebook), None), Err(RecordRefusal::WrongSigner { ref why, .. }) if why.contains("does not verify"))
    );
    let bumped = SignedRecord {
        revision: 5,
        ..signed.clone()
    };
    assert!(matches!(
        opened::<Notebook>(&p, &reseal(&bumped, Label::Notebook), None),
        Err(RecordRefusal::WrongSigner { .. })
    ));
    let other_signer = SignedRecord {
        signer: p.device("laptop").id().to_string(),
        ..signed.clone()
    };
    assert!(matches!(
        opened::<Notebook>(&p, &reseal(&other_signer, Label::Notebook), None),
        Err(RecordRefusal::WrongSigner { .. })
    ));
    // The notebook passed off as the assistant record: the label and the
    // kind both refuse it.
    assert!(matches!(
        opened::<AssistantRecord>(&p, &sealed, None),
        Err(RecordRefusal::Unreadable(_))
    ));
    let as_record = SignedRecord {
        kind: RecordKind::Assistant,
        ..signed
    };
    assert!(
        opened::<AssistantRecord>(&p, &reseal(&as_record, Label::AssistantRecord), None).is_err()
    );
    // Another person's reader opens nothing.
    let other = Person::new("usr_2", &["laptop"]);
    assert!(matches!(
        assistant::open_record::<Notebook>(&sealed, &other.reader(None)),
        Err(RecordRefusal::Unreadable(_))
    ));
}

/// AS01 (D3): a revision lower than one seen is refused naming both; the
/// same one opens.
#[test]
fn as01_a_lower_revision_is_refused() {
    let p = person();
    let sealed = p.seal("phone", &record(&p), 4).unwrap();
    let refused = opened::<AssistantRecord>(&p, &sealed, Some(5)).unwrap_err();
    assert_eq!(refused, RecordRefusal::LowerRevision { seen: 5, got: 4 });
    assert_eq!(
        refused.to_string(),
        "the record is at revision 4, lower than revision 5 this device has seen"
    );
    assert!(opened::<AssistantRecord>(&p, &sealed, Some(4)).is_ok());
    // A registry that relabels the record with another revision is caught.
    let row = |revision| Stored {
        revision,
        device: Some(p.device("phone").id().to_string()),
        sealed: sealed.clone(),
    };
    assert!(assistant::open_stored(&row(4), &p.reader(None)).is_ok());
    let relabelled = assistant::open_stored(&row(9), &p.reader(None)).unwrap_err();
    assert_eq!(
        relabelled.to_string(),
        "the record does not read: it is signed at revision 4 but the registry holds it as revision 9"
    );
}

/// AS01 (D3): 201 rules, 101 follow-ups and a record that seals to more
/// than 256 KB are refused naming the cap, writing and reading.
#[test]
fn as01_content_over_a_cap_is_refused_naming_it() {
    let p = person();
    let rules = (0..=MAX_RULES)
        .map(|i| Rule {
            id: format!("rule-{i}"),
            ..rule()
        })
        .collect();
    let refused = p
        .seal(
            "phone",
            &AssistantRecord {
                rules,
                ..record(&p)
            },
            1,
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the record is refused: the rules (201) is over its cap of 200"
    );
    let follow_ups = vec![
        FollowUp {
            at: NOW.into(),
            on: FollowUpOn::List {
                project: PROJECT.into(),
                key: LIST.into()
            },
            kind: "stalled".into()
        };
        MAX_FOLLOW_UPS + 1
    ];
    let refused = p
        .seal(
            "studio",
            &Notebook {
                follow_ups,
                ..Notebook::default()
            },
            1,
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the record is refused: the follow-ups (101) is over its cap of 100"
    );
    let recommendations = (0..1000)
        .map(|i| StoredRecommendation {
            machine: "m".into(),
            decision: format!("d{i}"),
            option: "a".into(),
            why: "w".repeat(300),
            evidence: Vec::new(),
        })
        .collect();
    let refused = p
        .seal(
            "studio",
            &Notebook {
                recommendations,
                ..Notebook::default()
            },
            1,
        )
        .unwrap_err();
    assert!(
        refused.to_string().contains("over its cap of 262144"),
        "{refused}"
    );
    let refused = opened::<Notebook>(&p, &vec![1; assistant::MAX_SEALED + 1], None).unwrap_err();
    assert!(
        refused.to_string().contains("over its cap of 262144"),
        "{refused}"
    );
    // A statement over 200 characters, and one with a bidirectional
    // override, are refused.
    let long = Rule {
        statement: "s".repeat(201),
        ..rule()
    };
    assert!(
        p.seal(
            "phone",
            &AssistantRecord {
                rules: vec![long],
                ..record(&p)
            },
            1
        )
        .unwrap_err()
        .to_string()
        .contains("cap of 200")
    );
    let bidi = Rule {
        statement: "Merge \u{202e}now".into(),
        ..rule()
    };
    assert!(
        p.seal(
            "phone",
            &AssistantRecord {
                rules: vec![bidi],
                ..record(&p)
            },
            1
        )
        .unwrap_err()
        .to_string()
        .contains("bidirectional")
    );
    // A plan of 11 steps, and a step's text over 2,000 characters.
    let msg = |text: String| Step::Message {
        machine: "m".into(),
        session: "0190f3c2-0000-7000-8000-0000000000b1".into(),
        text,
    };
    let plan = |steps| Notebook {
        plans: vec![Plan {
            id: "plan-1".into(),
            steps,
            proposed_at: NOW.into(),
        }],
        ..Notebook::default()
    };
    assert!(
        p.seal("studio", &plan(vec![msg("go".into()); 11]), 1)
            .unwrap_err()
            .to_string()
            .contains("cap of 10")
    );
    assert!(
        p.seal("studio", &plan(vec![msg("é".repeat(2001))]), 1)
            .unwrap_err()
            .to_string()
            .contains("cap of 2000")
    );
    assert!(
        p.seal("studio", &plan(vec![msg("é".repeat(2000))]), 1)
            .is_ok()
    );
    // A message or interrupt step whose session is no session id.
    let away = Step::Interrupt {
        machine: "m".into(),
        session: "../../x".into(),
    };
    assert!(
        p.seal("studio", &plan(vec![away]), 1)
            .unwrap_err()
            .to_string()
            .contains("not a session id")
    );
    // A plan approved twice in one record.
    let a = ApprovedPlan {
        plan: "plan-1".into(),
        steps: vec!["h".into()],
        approved_at: NOW.into(),
        epoch: 1,
        device: p.device("phone").id().to_string(),
    };
    let twice = AssistantRecord {
        plans: vec![a.clone(), ApprovedPlan { epoch: 2, ..a }],
        ..record(&p)
    };
    assert!(
        p.seal("phone", &twice, 1)
            .unwrap_err()
            .to_string()
            .contains("approved twice")
    );
}

fn target<'a>(
    r: &'a AssistantRecord,
    p: &'a Person,
    machine: &str,
) -> (Target<'a>, gruntas_core::e2e::DeviceId) {
    let id = p.device(machine).id();
    (
        Target {
            record: r,
            machine: id,
            setting: Setting::On,
            now: now(),
        },
        id,
    )
}

fn rule_basis(epoch: u64) -> Basis {
    Basis {
        epoch,
        cites: Cites::Rule {
            rule: "rule-1".into(),
        },
    }
}

/// AS01 (D9, D12): a rule answer passes on the owning machine when every
/// condition holds, and each failing one is refused by name.
#[test]
fn as01_the_basis_check_judges_a_rule_answer() {
    let p = person();
    let r = record(&p);
    let (t, _) = target(&r, &p, "laptop");
    let studio = p.device("studio").id();
    let origin = assistant();
    let b = rule_basis(1);
    let sent = Sent {
        from: &studio,
        origin: &origin,
        basis: &b,
    };
    let merge = Choice::Option("a".into());
    assert_eq!(
        basis::rule_answer(&t, &sent, &a_decision(), &merge)
            .unwrap()
            .id,
        "rule-1"
    );

    let code = |t: &Target<'_>, s: &Sent<'_>, d: &Decision, c: &Choice| {
        basis::rule_answer(t, s, d, c).unwrap_err().code()
    };
    // The decision's side of D9.
    let other = |f: &dyn Fn(&mut Decision)| {
        let mut d = a_decision();
        f(&mut d);
        d
    };
    assert_eq!(
        code(&t, &sent, &a_decision(), &Choice::Option("b".into())),
        "rule_answer"
    );
    assert_eq!(
        code(&t, &sent, &a_decision(), &Choice::Text("merge now".into())),
        "rule_answer"
    );
    assert_eq!(
        code(
            &t,
            &sent,
            &other(&|d| d.project = "github.com/acme/other".into()),
            &merge
        ),
        "rule_project"
    );
    assert_eq!(
        code(&t, &sent, &other(&|d| d.kind = None), &merge),
        "rule_kind"
    );
    assert_eq!(
        basis::rule_answer(&t, &sent, &other(&|d| d.kind = None), &merge)
            .unwrap_err()
            .to_string(),
        "the decision has no kind, so no rule answers it"
    );
    assert_eq!(
        code(
            &t,
            &sent,
            &other(&|d| d.kind = Some("deploy-target".into())),
            &merge
        ),
        "rule_kind"
    );
    assert_eq!(
        code(
            &t,
            &sent,
            &other(&|d| d.options[1].label = "later".into()),
            &merge
        ),
        "rule_labels"
    );
    assert_eq!(
        code(
            &t,
            &sent,
            &decision(
                DECISION,
                PROJECT,
                LIST,
                Some("merge-order"),
                &["merge now", "wait", "ask"]
            ),
            &merge
        ),
        "rule_labels"
    );
    assert_eq!(
        code(
            &t,
            &sent,
            &decision(
                DECISION,
                PROJECT,
                LIST,
                Some("merge-order"),
                &["merge now", "merge now"]
            ),
            &merge
        ),
        "rule_labels"
    );
    assert_eq!(
        code(&t, &sent, &other(&|d| d.reversible = false), &merge),
        "not_reversible"
    );
    // The rule's side: narrowed to another list, deleted.
    let narrowed = AssistantRecord {
        rules: vec![Rule {
            list: Some("integration/other".into()),
            ..rule()
        }],
        ..r.clone()
    };
    assert_eq!(
        code(
            &target(&narrowed, &p, "laptop").0,
            &sent,
            &a_decision(),
            &merge
        ),
        "rule_list"
    );
    let on_list = AssistantRecord {
        rules: vec![Rule {
            list: Some(LIST.into()),
            ..rule()
        }],
        ..r.clone()
    };
    assert!(
        basis::rule_answer(
            &target(&on_list, &p, "laptop").0,
            &sent,
            &a_decision(),
            &merge
        )
        .is_ok()
    );
    let deleted = AssistantRecord {
        rules: Vec::new(),
        ..r.clone()
    };
    assert_eq!(
        code(
            &target(&deleted, &p, "laptop").0,
            &sent,
            &a_decision(),
            &merge
        ),
        "no_rule"
    );
    // A step's basis where a rule's is due.
    let step = Basis {
        epoch: 1,
        cites: Cites::Step {
            plan: "plan-1".into(),
            index: 0,
        },
    };
    assert_eq!(
        code(
            &t,
            &Sent {
                basis: &step,
                ..sent
            },
            &a_decision(),
            &merge
        ),
        "wrong_basis"
    );
}

/// AS01 (D12, D13): the checks every action shares — the setting, the
/// origin, the designation, the sender, the epoch, the lease and the reach
/// — each refuse by name.
#[test]
fn as01_the_basis_check_judges_the_sender() {
    let p = person();
    let r = record(&p);
    let (t, _) = target(&r, &p, "laptop");
    let (studio, laptop) = (p.device("studio").id(), p.device("laptop").id());
    let (origin, b) = (assistant(), rule_basis(1));
    let sent = Sent {
        from: &studio,
        origin: &origin,
        basis: &b,
    };
    let merge = Choice::Option("a".into());
    let refusal =
        |t: &Target<'_>, s: &Sent<'_>| basis::rule_answer(t, s, &a_decision(), &merge).unwrap_err();

    let off_here = Target {
        setting: Setting::Off,
        ..target(&r, &p, "laptop").0
    };
    assert_eq!(refusal(&off_here, &sent), BasisRefusal::SettingOff);
    assert!(
        refusal(&off_here, &sent)
            .to_string()
            .contains("assistant setting is off")
    );
    let plain = Origin {
        role: None,
        ..assistant()
    };
    assert_eq!(
        refusal(
            &t,
            &Sent {
                origin: &plain,
                ..sent
            }
        )
        .code(),
        "not_assistant"
    );
    let person = Origin {
        kind: OriginKind::Person,
        ..assistant()
    };
    assert_eq!(
        refusal(
            &t,
            &Sent {
                origin: &person,
                ..sent
            }
        )
        .code(),
        "not_assistant"
    );
    let other_role: Origin =
        serde_json::from_value(json!({"kind": "agent", "role": "butler"})).unwrap();
    assert_eq!(other_role.role, Some(OriginRole::Other));
    assert_eq!(
        refusal(
            &t,
            &Sent {
                origin: &other_role,
                ..sent
            }
        )
        .code(),
        "not_assistant"
    );
    assert_eq!(
        refusal(
            &t,
            &Sent {
                from: &laptop,
                ..sent
            }
        )
        .code(),
        "not_designated"
    );
    let old = rule_basis(0);
    assert_eq!(
        refusal(
            &t,
            &Sent {
                basis: &old,
                ..sent
            }
        ),
        BasisRefusal::OldEpoch {
            sent: 0,
            current: 1
        }
    );
    // Off: the record's epoch raised past the designation's.
    let off = AssistantRecord {
        epoch: 2,
        ..r.clone()
    };
    assert_eq!(
        refusal(
            &target(&off, &p, "laptop").0,
            &Sent {
                basis: &rule_basis(2),
                ..sent
            }
        )
        .code(),
        "assistant_off"
    );
    let never = AssistantRecord::default();
    assert_eq!(
        refusal(&target(&never, &p, "laptop").0, &sent).code(),
        "assistant_off"
    );
    // The lease lapses 30 days after it started.
    let lapsed = Target {
        now: "2026-12-20T08:00:00Z".parse().unwrap(),
        ..target(&r, &p, "laptop").0
    };
    assert_eq!(
        refusal(&lapsed, &sent),
        BasisRefusal::LeaseLapsed {
            lapsed: "2026-12-20T08:00:00Z".into()
        }
    );
    let last_second = Target {
        now: "2026-12-20T07:59:59Z".parse().unwrap(),
        ..target(&r, &p, "laptop").0
    };
    assert!(basis::rule_answer(&last_second, &sent, &a_decision(), &merge).is_ok());
    // A lease that starts later than the clock allows would run past 30
    // days from now: refused, with 2 minutes of clock difference allowed.
    let early = |now: &str| Target {
        now: now.parse().unwrap(),
        ..target(&r, &p, "laptop").0
    };
    assert_eq!(
        refusal(&early("2026-11-20T07:57:59Z"), &sent),
        BasisRefusal::LeaseNotStarted {
            start: LEASE.into()
        }
    );
    assert!(
        basis::rule_answer(&early("2026-11-20T07:58:00Z"), &sent, &a_decision(), &merge).is_ok()
    );
    // The phone is not in the reach.
    assert_eq!(
        refusal(&target(&r, &p, "phone").0, &sent).code(),
        "not_in_reach"
    );
}

/// TC06 (the chat-first Telegram spec, D14): an act on a chat message's
/// word passes on designation, epoch, reach and the setting, with no lease
/// running and no rule or plan; it returns the message's id. A rule or a
/// plan step citing the chat message is refused as the wrong basis.
#[test]
fn tc06_the_basis_check_judges_an_act_on_the_chats_word() {
    let p = person();
    let r = record(&p);
    let (t, _) = target(&r, &p, "laptop");
    let (studio, laptop) = (p.device("studio").id(), p.device("laptop").id());
    let origin = assistant();
    let chat = Basis {
        epoch: 1,
        cites: Cites::Chat { message: 812 },
    };
    let sent = Sent {
        from: &studio,
        origin: &origin,
        basis: &chat,
    };
    assert_eq!(basis::chat_act(&t, &sent), Ok(812));
    // No lease needed: long after it lapsed, and before it starts.
    let lapsed = Target {
        now: "2027-03-01T08:00:00Z".parse().unwrap(),
        ..target(&r, &p, "laptop").0
    };
    assert_eq!(basis::chat_act(&lapsed, &sent), Ok(812));
    let code = |t: &Target<'_>, s: &Sent<'_>| basis::chat_act(t, s).unwrap_err().code();
    assert_eq!(
        code(
            &Target {
                setting: Setting::Off,
                ..target(&r, &p, "laptop").0
            },
            &sent
        ),
        "assistant_setting_off"
    );
    assert_eq!(
        code(
            &t,
            &Sent {
                from: &laptop,
                ..sent
            }
        ),
        "not_designated"
    );
    let person_origin = Origin {
        kind: OriginKind::Person,
        ..assistant()
    };
    assert_eq!(
        code(
            &t,
            &Sent {
                origin: &person_origin,
                ..sent
            }
        ),
        "not_assistant",
        "the person's own origin is the target's to give, never the command's"
    );
    let old = Basis {
        epoch: 0,
        ..chat.clone()
    };
    assert_eq!(
        code(
            &t,
            &Sent {
                basis: &old,
                ..sent
            }
        ),
        "old_epoch"
    );
    assert_eq!(
        code(
            &target(
                &AssistantRecord {
                    epoch: 2,
                    ..r.clone()
                },
                &p,
                "laptop"
            )
            .0,
            &Sent {
                basis: &Basis {
                    epoch: 2,
                    ..chat.clone()
                },
                ..sent
            }
        ),
        "assistant_off"
    );
    assert_eq!(code(&target(&r, &p, "phone").0, &sent), "not_in_reach");
    let rule = rule_basis(1);
    assert_eq!(
        code(
            &t,
            &Sent {
                basis: &rule,
                ..sent
            }
        ),
        "wrong_basis"
    );
    // Neither a rule answer nor a plan step passes on the chat's word.
    assert_eq!(
        basis::rule_answer(&t, &sent, &a_decision(), &Choice::Option("a".into()))
            .unwrap_err()
            .code(),
        "wrong_basis"
    );
    let step = plan(&p).steps[0].clone();
    assert_eq!(
        basis::plan_step(&t, &sent, &step, &mut |_| true)
            .unwrap_err()
            .code(),
        "wrong_basis"
    );
}

fn plan(p: &Person) -> Plan {
    let laptop = p.device("laptop").id().to_string();
    Plan {
        id: "plan-1".into(),
        steps: vec![
            Step::Message {
                machine: laptop.clone(),
                session: "0190f3c2-0000-7000-8000-0000000000b1".into(),
                text: "Ship billing first.".into(),
            },
            Step::Interrupt {
                machine: laptop.clone(),
                session: "0190f3c2-0000-7000-8000-0000000000b2".into(),
            },
            Step::Delegate {
                machine: p.device("studio").id().to_string(),
                repository: PROJECT.into(),
                directory: "/src/app".into(),
                harness: "claude".into(),
                account: "claude:work".into(),
                model: "sonnet".into(),
                text: "Write the release notes.".into(),
            },
        ],
        proposed_at: "2026-11-29T08:50:00Z".into(),
    }
}

fn approved(p: &Person, plan: &Plan, at: &str, epoch: u64) -> AssistantRecord {
    let a = ApprovedPlan {
        plan: plan.id.clone(),
        steps: plan.hashes(),
        approved_at: at.into(),
        epoch,
        device: p.device("phone").id().to_string(),
    };
    AssistantRecord {
        plans: vec![a],
        ..record(p)
    }
}

/// AS01 (D11, D12): an approved step passes on the machine it names, and
/// an unapproved, altered, moved, expired, replayed or misdirected one, or
/// one approved under another epoch, is refused by name.
#[test]
fn as01_the_basis_check_judges_a_plan_step() {
    let p = person();
    let plan = plan(&p);
    let r = approved(&p, &plan, "2026-11-29T08:55:00Z", 1);
    let (t, _) = target(&r, &p, "laptop");
    let studio = p.device("studio").id();
    let origin = assistant();
    let step = |index: u32| Basis {
        epoch: 1,
        cites: Cites::Step {
            plan: "plan-1".into(),
            index,
        },
    };
    let mut unused = |_: &str| true;
    let (b0, b1, b2) = (step(0), step(1), step(2));
    let sent = |b| Sent {
        from: &studio,
        origin: &origin,
        basis: b,
    };
    assert_eq!(
        basis::plan_step(&t, &sent(&b0), &plan.steps[0], &mut unused).unwrap(),
        step_hash("plan-1", 0, &plan.steps[0])
    );
    assert!(basis::plan_step(&t, &sent(&b1), &plan.steps[1], &mut unused).is_ok());
    // The delegation runs on the studio, and is refused on the laptop.
    assert_eq!(
        basis::plan_step(&t, &sent(&b2), &plan.steps[2], &mut unused)
            .unwrap_err()
            .code(),
        "step_not_here"
    );
    assert!(
        basis::plan_step(
            &target(&r, &p, "studio").0,
            &sent(&b2),
            &plan.steps[2],
            &mut unused
        )
        .is_ok()
    );

    let code = |t: &Target<'_>, b: &Basis, s: &Step| {
        basis::plan_step(
            t,
            &Sent {
                from: &studio,
                origin: &origin,
                basis: b,
            },
            s,
            &mut |_: &str| true,
        )
        .unwrap_err()
        .code()
    };
    let altered = Step::Message {
        machine: p.device("laptop").id().to_string(),
        session: "0190f3c2-0000-7000-8000-0000000000b1".into(),
        text: "Ship everything.".into(),
    };
    assert_eq!(code(&t, &b0, &altered), "step_not_approved");
    assert_eq!(code(&t, &b1, &plan.steps[0]), "step_not_approved");
    let other_plan = Basis {
        epoch: 1,
        cites: Cites::Step {
            plan: "plan-2".into(),
            index: 0,
        },
    };
    assert_eq!(code(&t, &other_plan, &plan.steps[0]), "step_not_approved");
    assert_eq!(
        code(&target(&record(&p), &p, "laptop").0, &b0, &plan.steps[0]),
        "step_not_approved"
    );
    // Claimed once, durably: a second delivery of the step is refused, and
    // a step that fails another check claims nothing.
    let mut claimed = std::collections::BTreeSet::new();
    let mut claim = |h: &str| claimed.insert(h.to_string());
    assert!(basis::plan_step(&t, &sent(&b0), &plan.steps[0], &mut claim).is_ok());
    assert_eq!(
        basis::plan_step(&t, &sent(&b0), &plan.steps[0], &mut claim)
            .unwrap_err()
            .code(),
        "step_used"
    );
    assert_eq!(
        basis::plan_step(&t, &sent(&b2), &plan.steps[2], &mut claim)
            .unwrap_err()
            .code(),
        "step_not_here"
    );
    assert_eq!(claimed.len(), 1);
    assert_eq!(code(&t, &rule_basis(1), &plan.steps[0]), "wrong_basis");
    // Approved under epoch 1, now epoch 2 (an off then on): void.
    let mut again = approved(&p, &plan, "2026-11-29T08:55:00Z", 1);
    again.epoch = 2;
    again.designation.as_mut().unwrap().epoch = 2;
    let b0_2 = Basis {
        epoch: 2,
        cites: Cites::Step {
            plan: "plan-1".into(),
            index: 0,
        },
    };
    assert_eq!(
        basis::plan_step(
            &target(&again, &p, "laptop").0,
            &sent(&b0_2),
            &plan.steps[0],
            &mut unused
        )
        .unwrap_err(),
        BasisRefusal::ApprovedUnderOldEpoch {
            approved: 1,
            current: 2
        }
    );
    // 30 minutes after approval, with 2 of clock difference either way.
    let at = |now: &str| Target {
        now: now.parse().unwrap(),
        ..target(&r, &p, "laptop").0
    };
    assert!(
        basis::plan_step(
            &at("2026-11-29T09:27:00Z"),
            &sent(&b0),
            &plan.steps[0],
            &mut unused
        )
        .is_ok()
    );
    assert_eq!(
        code(&at("2026-11-29T09:27:01Z"), &b0, &plan.steps[0]),
        "plan_expired"
    );
    assert!(
        basis::plan_step(
            &at("2026-11-29T08:53:00Z"),
            &sent(&b0),
            &plan.steps[0],
            &mut unused
        )
        .is_ok()
    );
    assert_eq!(
        code(&at("2026-11-29T08:52:59Z"), &b0, &plan.steps[0]),
        "plan_expired"
    );
}

/// AS01 (D11): a step's hash covers every parameter, the plan's id and the
/// step's place.
#[test]
fn as01_a_steps_hash_covers_every_parameter() {
    let p = person();
    let plan = plan(&p);
    let Step::Delegate {
        machine,
        repository,
        directory,
        harness,
        account,
        model,
        text,
    } = plan.steps[2].clone()
    else {
        unreachable!()
    };
    let base = step_hash("plan-1", 2, &plan.steps[2]);
    let mut seen = std::collections::BTreeSet::from([base.clone()]);
    let variants = [
        Step::Delegate {
            machine: "x".into(),
            repository: repository.clone(),
            directory: directory.clone(),
            harness: harness.clone(),
            account: account.clone(),
            model: model.clone(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository: "x".into(),
            directory: directory.clone(),
            harness: harness.clone(),
            account: account.clone(),
            model: model.clone(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository: repository.clone(),
            directory: "x".into(),
            harness: harness.clone(),
            account: account.clone(),
            model: model.clone(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository: repository.clone(),
            directory: directory.clone(),
            harness: "x".into(),
            account: account.clone(),
            model: model.clone(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository: repository.clone(),
            directory: directory.clone(),
            harness: harness.clone(),
            account: "x".into(),
            model: model.clone(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository: repository.clone(),
            directory: directory.clone(),
            harness: harness.clone(),
            account: account.clone(),
            model: "x".into(),
            text: text.clone(),
        },
        Step::Delegate {
            machine: machine.clone(),
            repository,
            directory,
            harness,
            account,
            model,
            text: "x".into(),
        },
        Step::Message {
            machine: machine.clone(),
            session: "s".into(),
            text: "t".into(),
        },
        Step::Message {
            machine: machine.clone(),
            session: "st".into(),
            text: String::new(),
        },
    ];
    for v in variants {
        assert!(seen.insert(step_hash("plan-1", 2, &v)), "{v:?}");
    }
    assert!(seen.insert(step_hash("plan-2", 2, &plan.steps[2])));
    assert!(seen.insert(step_hash("plan-1", 1, &plan.steps[2])));
    assert_eq!(base, step_hash("plan-1", 2, &plan.steps[2]));
}

/// AS01 (D8): decisions take and return a kind, held to a slug; older
/// peers decode the new fields — a decision's `kind`, an origin's and an
/// answerer's `role` — as they did before.
#[test]
fn as01_decisions_take_a_kind_and_older_peers_read_the_new_fields() {
    let list: gruntas_core::lists::List = serde_json::from_value(json!({"project": PROJECT, "key": LIST, "title": "Billing", "state": "working", "holder": {"session": "s", "since": NOW}, "createdAt": NOW, "updatedAt": NOW})).unwrap();
    let ask = |kind: Option<&str>| {
        NewDecision {
            key: "q".into(),
            question: "Merge now?".into(),
            options: vec!["merge now".into(), "wait".into()],
            kind: kind.map(String::from),
            ..NewDecision::default()
        }
        .into_decision(DECISION.into(), &list, "s", NOW)
    };
    let d = ask(Some("merge-order")).unwrap();
    assert_eq!(d.kind.as_deref(), Some("merge-order"));
    let wire = serde_json::to_value(&d).unwrap();
    assert_eq!(wire["kind"], "merge-order");
    assert_eq!(serde_json::from_value::<Decision>(wire.clone()).unwrap(), d);
    assert_eq!(ask(None).unwrap().kind, None);
    assert!(
        serde_json::to_value(ask(None).unwrap())
            .unwrap()
            .get("kind")
            .is_none()
    );
    for bad in [
        "Merge",
        "merge order",
        "-merge",
        "",
        "m\u{200b}",
        &"k".repeat(41),
    ] {
        assert!(
            ask(Some(bad)).unwrap_err().to_string().contains("kind"),
            "{bad:?}"
        );
    }
    assert!(ask(Some(&"k".repeat(40))).is_ok());

    // The shapes as the release before this one had them.
    #[derive(serde::Deserialize, Debug)]
    #[serde(rename_all = "camelCase")]
    struct OlderDecision {
        id: String,
        question: String,
        reversible: Option<bool>,
    }
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct OlderOrigin {
        kind: OriginKind,
        session_id: Option<String>,
        via: Option<String>,
    }
    let older: OlderDecision = serde_json::from_value(wire).unwrap();
    assert_eq!(
        (older.id.as_str(), older.question.as_str(), older.reversible),
        (DECISION, "Merge now?", None)
    );
    let older: OlderOrigin =
        serde_json::from_value(serde_json::to_value(assistant()).unwrap()).unwrap();
    assert_eq!(
        older,
        OlderOrigin {
            kind: OriginKind::Agent,
            session_id: None,
            via: None
        }
    );
    assert_eq!(
        serde_json::to_value(assistant()).unwrap(),
        json!({"kind": "agent", "role": "assistant"})
    );
    let read: Origin = serde_json::from_value(json!({"kind": "agent", "sessionId": "s"})).unwrap();
    assert_eq!(read.role, None);
}

/// AS01 (D5): the allow-list is the assistant's thirteen tools, and a run
/// reporting one more, one fewer or one twice is not.
#[test]
fn as01_the_allow_list_is_exactly_the_assistants_tools() {
    assert_eq!(TOOLS.len(), 17);
    assert_eq!(
        TOOLS
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        17
    );
    assert!(TOOLS.iter().all(|t| t.starts_with("assistant_")));
    assistant::exactly_allowed(TOOLS).unwrap();
    let mut more = TOOLS.to_vec();
    more.push("Bash");
    assert_eq!(
        assistant::exactly_allowed(more).unwrap_err(),
        "the run's tools are not the assistant's: 1 more (Bash), 0 missing ()"
    );
    assert!(
        assistant::exactly_allowed(TOOLS[1..].to_vec())
            .unwrap_err()
            .contains("1 missing (assistant_status)")
    );
    let mut twice = TOOLS.to_vec();
    twice.push(TOOLS[0]);
    assert!(assistant::exactly_allowed(twice).is_err());
}

/// AS01: the fakes drive a slice's tests with no real run or registry: a
/// write against a stale revision conflicts, an unchanged read downloads
/// nothing, and a run's call to a tool it was not given never reaches the
/// daemon.
#[test]
fn as01_the_fakes_stand_in_for_the_registry_and_a_run() {
    let p = person();
    let registry = MemoryRegistry::new();
    let (phone, laptop) = (
        registry.as_device(p.device("phone").id()),
        registry.as_device(p.device("laptop").id()),
    );
    let one = p.seal("phone", &record(&p), 1).unwrap();
    assert_eq!(
        phone.get(RecordKind::Assistant, 0).unwrap(),
        assistant::Fetched::Absent
    );
    phone.put(RecordKind::Assistant, &one, 1, 0).unwrap();
    // The laptop read revision 1; the phone writes 2; the laptop's write
    // against 1 conflicts and names the stored revision.
    let two = p
        .seal(
            "phone",
            &AssistantRecord {
                focus: Some("billing".into()),
                ..record(&p)
            },
            2,
        )
        .unwrap();
    phone.put(RecordKind::Assistant, &two, 2, 1).unwrap();
    let mine = p.seal("laptop", &record(&p), 2).unwrap();
    assert_eq!(
        laptop.put(RecordKind::Assistant, &mine, 2, 1).unwrap_err(),
        assistant::PutError::Conflict { stored: 2 }
    );
    assert!(
        matches!(laptop.put(RecordKind::Assistant, &mine, 2, 2), Err(assistant::PutError::Refused(ref r)) if r.code == "invalid")
    );
    assert_eq!(registry.downloads(), 0);
    let assistant::Fetched::Record(row) = laptop.get(RecordKind::Assistant, 1).unwrap() else {
        panic!("a changed record is sent")
    };
    assert_eq!(
        (row.revision, row.device.clone()),
        (2, Some(p.device("phone").id().to_string()))
    );
    assert_eq!(
        laptop.get(RecordKind::Assistant, 2).unwrap(),
        assistant::Fetched::Unchanged
    );
    // As the registry: a known revision above the stored one is "nothing newer".
    assert_eq!(
        laptop.get(RecordKind::Assistant, 3).unwrap(),
        assistant::Fetched::Unchanged
    );
    assert_eq!(registry.downloads(), 1);
    assert_eq!(
        laptop.get(RecordKind::Notebook, 0).unwrap(),
        assistant::Fetched::Absent
    );
    let opened = assistant::open_stored(&row, &p.reader(Some(1))).unwrap();
    assert_eq!(opened.record.focus.as_deref(), Some("billing"));
    // A revoked device is refused, naming it.
    registry.revoke(p.device("laptop").id());
    assert_eq!(
        laptop.get(RecordKind::Assistant, 0).unwrap_err().code,
        "device_revoked"
    );
    assert!(
        matches!(laptop.put(RecordKind::Assistant, &mine, 3, 2), Err(assistant::PutError::Refused(ref r)) if r.code == "device_revoked")
    );
    assert!(phone.get(RecordKind::Assistant, 0).is_ok());

    let run = ScriptedRun::new()
        .call(assistant::tool::DECISIONS, json!({}))
        .call("Bash", json!({"command": "rm -rf /"}))
        .call(
            assistant::tool::RECOMMEND,
            json!({"decision": DECISION, "option": "a"}),
        )
        .saying("Two wait on you.");
    assistant::exactly_allowed(run.tools().iter().map(String::as_str)).unwrap();
    let mut reached = Vec::new();
    let ran = run.run(&mut |name, _| {
        reached.push(name.to_string());
        Ok(json!({"ok": true}))
    });
    assert_eq!(
        reached,
        [assistant::tool::DECISIONS, assistant::tool::RECOMMEND]
    );
    assert_eq!(ran.calls[1].result, Err("no such tool: Bash".into()));
    assert_eq!(ran.output, "Two wait on you.");
    let wider = ScriptedRun::new().reporting(&["assistant_status", "Bash"]);
    assert!(assistant::exactly_allowed(wider.tools().iter().map(String::as_str)).is_err());
}

/// AS01 (D4): a ledger entry's hash covers every field, so an edited or
/// dropped entry breaks the chain.
#[test]
fn as01_a_ledger_entrys_hash_covers_every_field() {
    let e = LedgerEntry {
        seq: 0,
        at: NOW.into(),
        run: "run-1".into(),
        tool: assistant::tool::ANSWER.into(),
        summary: "decision d1: a".into(),
        outcome: "ok".into(),
        why: Some("the rule".into()),
        prev: None,
    };
    let edited = [
        LedgerEntry {
            seq: 1,
            ..e.clone()
        },
        LedgerEntry {
            outcome: "rule_kind".into(),
            ..e.clone()
        },
        LedgerEntry {
            why: None,
            ..e.clone()
        },
        LedgerEntry {
            why: Some(String::new()),
            ..e.clone()
        },
        LedgerEntry {
            prev: Some(e.hash()),
            ..e.clone()
        },
    ];
    let mut hashes = std::collections::BTreeSet::from([e.hash()]);
    for x in edited {
        assert!(hashes.insert(x.hash()), "{x:?}");
    }
}

/// AS01: the wire types are the registry's as `gruntas/cloud` landed them
/// (AS02, gruntas/cloud#98): the path under the person, the `record`
/// envelope both ways, and the error codes.
#[test]
fn as01_the_wire_shape_is_the_registrys() {
    use assistant::wire;
    assert_eq!(wire::path(RecordKind::Assistant), "/records/assistant");
    assert_eq!(wire::path(RecordKind::Notebook), "/records/notebook");
    let write = wire::RecordWrite {
        sealed: "00ff".into(),
        revision: 2,
        replaces: 1,
    };
    assert_eq!(
        serde_json::to_value(json!({"record": write})).unwrap(),
        json!({"record": {"sealed": "00ff", "revision": 2, "replaces": 1}})
    );
    let written: wire::Written = serde_json::from_value(json!({"kind": "assistant", "revision": 2, "device": "ab", "updated_at": "2026-11-29T09:00:00.000Z"})).unwrap();
    assert_eq!(written.revision, 2);
    let read: wire::Record = serde_json::from_value(json!({"kind": "notebook", "revision": 3, "device": null, "sealed": "00ff", "updated_at": "2026-11-29T09:00:00.000Z"})).unwrap();
    assert_eq!((read.revision, read.device), (3, None));
    assert_eq!(
        [
            wire::CONFLICT,
            wire::TOO_LARGE,
            wire::INVALID,
            wire::NONE,
            wire::REVOKED
        ],
        [
            "record_conflict",
            "record_too_large",
            "invalid",
            "no_record",
            "device_revoked"
        ]
    );
}
