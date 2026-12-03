//! The assistant record with attribution (Telegram spec D14, R-TG-10;
//! TG04): the record of kind `assistantV2`, each widening entry signed by
//! the device that added it and, from a browser, approved with its approval
//! key; read by a machine as it pinned that key, migrated from the old
//! kind, and refused by an older build's reader.

use gruntas_core::approval::{ApprovalKey, Pin};
use gruntas_core::assistant::attributed::{self, BrowserWrite, Followed, WriteError};
use gruntas_core::assistant::basis::{self, Basis, Cites, Sent, Setting, Target};
use gruntas_core::assistant::designation::{self, Writer};
use gruntas_core::assistant::fake::{decision, MemoryRegistry, Person};
use gruntas_core::assistant::{open_record, open_stored, step_hash, AssistantRecord, OpenRecord, Plan, RecordKind, RecordStore, Rule, Step, Stored};
use gruntas_core::lists::Choice;
use gruntas_core::protocol::{Origin, OriginKind, OriginRole};

const PERSON: &str = "usr_1";
const PROJECT: &str = "github.com/acme/app";
const LEASE: &str = "2026-11-20T08:00:00Z";
const NOW: &str = "2026-11-29T09:00:00Z";

fn person() -> Person {
    Person::with_browsers(PERSON, &["laptop", "studio"], &["phone"])
}

fn now() -> jiff::Timestamp {
    NOW.parse().unwrap()
}

fn rule(id: &str) -> Rule {
    Rule { id: id.into(), project: PROJECT.into(), kind: "merge-order".into(), list: None, labels: vec!["merge now".into(), "wait".into()], answer: "merge now".into(), statement: "Merge a green ticket as soon as it is reviewed.".into(), accepted_at: "2026-11-28T10:00:00Z".into() }
}

fn key() -> ApprovalKey {
    ApprovalKey::from_seed(&[7; 32]).unwrap()
}

/// The phone's approval key, pinned.
fn pins(p: &Person) -> Vec<Pin> {
    vec![Pin { device: p.device("phone").id().to_string(), fingerprint: key().fingerprint() }]
}

fn at<'a>(p: &'a Person, pins: &'a [Pin]) -> OpenRecord<'a> {
    OpenRecord { pins, ..p.reader(None) }
}

/// The record a machine (`by`) writes through the store: `change` applied
/// to what it follows, as `designation::update` writes it.
fn machine_writes(p: &Person, registry: &MemoryRegistry, by: &str, change: impl Fn(&AssistantRecord) -> AssistantRecord) -> AssistantRecord {
    let d = p.device(by);
    let store = registry.as_device(d.id());
    let reader = at(p, &[]);
    let w = Writer { store: &store, at: &reader, me: &d.id(), signing: &d.signing };
    designation::update(&w, |r| Ok::<_, ()>((change(r), ()))).unwrap().0.record
}

/// The studio designated, reaching the laptop and the studio, with a rule.
fn on(p: &Person, registry: &MemoryRegistry) -> AssistantRecord {
    machine_writes(p, registry, "studio", |_| AssistantRecord { rules: vec![rule("rule-1")], ..p.designated("studio", &["laptop", "studio"], LEASE) })
}

/// The phone's write, put through the store as the Mini App sends it.
fn phone_writes(p: &Person, registry: &MemoryRegistry, w: &BrowserWrite, key: Option<&ApprovalKey>) -> Result<(), String> {
    let phone = p.device("phone");
    let row = registry.row(RecordKind::AssistantV2);
    let put = attributed::browser_put(row.as_ref(), &at(p, &[]), w, &phone.id(), &phone.signing, key, now().as_millisecond())?;
    registry.as_device(phone.id()).put(RecordKind::AssistantV2, &put.sealed, put.revision, put.replaces).map_err(|e| format!("{e:?}"))?;
    Ok(())
}

/// The record as a machine holding `pins` follows it.
fn followed(p: &Person, registry: &MemoryRegistry, pins: &[Pin]) -> Followed {
    attributed::follow(&registry.as_device(p.device("laptop").id()), &at(p, pins)).unwrap().unwrap()
}

/// TG04: a machine-written record round-trips: the store holds the
/// attributed kind only, every entry signed by the machine, and what it
/// reads back is what it wrote.
#[test]
fn tg04_a_machine_written_record_round_trips() {
    let (p, registry) = (person(), MemoryRegistry::new());
    let wrote = on(&p, &registry);
    assert!(registry.row(RecordKind::Assistant).is_none(), "nothing is written in the old kind");
    let f = followed(&p, &registry, &[]);
    assert_eq!(f.opened.record, wrote);
    assert_eq!(f.opened.revision, 1);
    let written = f.written.unwrap();
    let studio = p.device("studio").id().to_string();
    assert_eq!(written.designation.as_ref().unwrap().device, studio);
    assert_eq!(written.rules.iter().map(|r| (r.entry.id.as_str(), r.device.as_str(), r.approval.is_none())).collect::<Vec<_>>(), [("rule-1", studio.as_str(), true)]);
    // Changed by another machine: the unchanged entries keep their signer.
    machine_writes(&p, &registry, "laptop", |r| AssistantRecord { rules: [r.rules.clone(), vec![rule("rule-2")]].concat(), focus: Some("billing".into()), ..r.clone() });
    let written = followed(&p, &registry, &[]).written.unwrap();
    let signers: Vec<&str> = written.rules.iter().map(|r| r.device.as_str()).collect();
    assert_eq!(signers, [studio.clone(), p.device("laptop").id().to_string()]);
    assert_eq!(written.designation.unwrap().device, studio, "the designation as the studio signed it");
    assert_eq!(written.focus.as_deref(), Some("billing"));
}

/// TG04: a rule the phone accepted with its approval counts on a machine
/// that pinned the phone's key; unpinned, or with no approval, or with an
/// approval by another key, it is ignored there. The record still reads.
#[test]
fn tg04_a_browser_rule_counts_only_with_an_approval_under_a_pin() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    phone_writes(&p, &registry, &BrowserWrite::AcceptRule { rule: rule("rule-2") }, Some(&key())).unwrap();
    let ids = |f: &Followed| f.opened.record.rules.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&followed(&p, &registry, &pins(&p))), ["rule-1", "rule-2"], "pinned: counted");
    assert_eq!(ids(&followed(&p, &registry, &[])), ["rule-1"], "unpinned: ignored");
    let other = vec![Pin { device: p.device("phone").id().to_string(), fingerprint: ApprovalKey::from_seed(&[8; 32]).unwrap().fingerprint() }];
    assert_eq!(ids(&followed(&p, &registry, &other)), ["rule-1"], "pinned to another key: ignored");

    // No approval at all: refused at the phone, and, written anyway, ignored.
    assert!(phone_writes(&p, &registry, &BrowserWrite::AcceptRule { rule: rule("rule-3") }, None).unwrap_err().contains("approval key"));
    let mut written = followed(&p, &registry, &pins(&p)).written.unwrap();
    let phone = p.device("phone");
    written.rules.push(attributed::sign(rule("rule-3"), written.epoch, PERSON, &phone.id(), &phone.signing, None).unwrap());
    // An approval of another act (the rule's deletion) passes for nothing.
    let wrong = key().approve(&gruntas_core::approval::Act::RuleDelete { rule: rule("rule-4") }, written.epoch).unwrap();
    written.rules.push(attributed::sign(rule("rule-4"), written.epoch, PERSON, &phone.id(), &phone.signing, Some(wrong)).unwrap());
    let r = written.counted(PERSON, &p.chain, &pins(&p)).unwrap();
    assert_eq!(r.rules.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["rule-1", "rule-2"]);

    // A machine that does not count the phone's rule carries it when it
    // writes, so a machine that pinned the key still counts it.
    machine_writes(&p, &registry, "laptop", |r| AssistantRecord { focus: Some("billing".into()), ..r.clone() });
    assert_eq!(ids(&followed(&p, &registry, &pins(&p))), ["rule-1", "rule-2"]);
}

/// TG04: a designation a browser signed refuses the record; a browser's
/// only write of it is `off`, which raises the epoch and leaves the
/// machine's designation as it was.
#[test]
fn tg04_a_browser_designation_other_than_off_is_refused() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    let mut written = followed(&p, &registry, &[]).written.unwrap();
    let phone = p.device("phone");
    let mut d = written.designation.as_ref().unwrap().entry.clone();
    d.device = phone.id().to_string();
    written.designation = Some(attributed::sign(d, written.epoch, PERSON, &phone.id(), &phone.signing, None).unwrap());
    let refused = written.counted(PERSON, &p.chain, &pins(&p)).unwrap_err();
    assert_eq!(refused.code(), "wrong_signer", "{refused}");

    // `off` from the phone: the epoch up, the designation the studio's.
    phone_writes(&p, &registry, &BrowserWrite::Off, None).unwrap();
    let f = followed(&p, &registry, &[]);
    assert_eq!(f.opened.record.epoch, 2);
    assert!(f.opened.record.current().is_none(), "the assistant is off");
    assert_eq!(f.written.unwrap().designation.unwrap().device, p.device("studio").id().to_string());
    assert!(phone_writes(&p, &registry, &BrowserWrite::Off, None).unwrap_err().contains("off"));
}

/// TG04: a rule the phone deleted is gone on every machine, pinned or not:
/// a deletion only narrows.
#[test]
fn tg04_a_browser_deletion_is_honoured() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    assert!(phone_writes(&p, &registry, &BrowserWrite::DeleteRule { rule: "rule-1".into() }, None).unwrap_err().contains("approval key"), "the Face ID is asked");
    phone_writes(&p, &registry, &BrowserWrite::DeleteRule { rule: "rule-1".into() }, Some(&key())).unwrap();
    assert!(followed(&p, &registry, &[]).opened.record.rules.is_empty());
    assert!(followed(&p, &registry, &pins(&p)).opened.record.rules.is_empty());
}

/// TG04: the phone's daily writes need no approval key: focus and the
/// brief's and wrap's times, top-level fields every machine takes.
#[test]
fn tg04_focus_and_the_times_are_written_from_the_phone() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    phone_writes(&p, &registry, &BrowserWrite::Focus { focus: Some("billing".into()) }, None).unwrap();
    phone_writes(&p, &registry, &BrowserWrite::Times { brief_at: Some("07:15".into()), wrap_at: Some("18:30".into()) }, None).unwrap();
    let r = followed(&p, &registry, &[]).opened.record;
    assert_eq!((r.focus.as_deref(), r.brief_at.as_deref(), r.wrap_at.as_deref()), (Some("billing"), Some("07:15"), Some("18:30")));
    assert!(phone_writes(&p, &registry, &BrowserWrite::Times { brief_at: Some("7am".into()), wrap_at: None }, None).is_err());
}

/// TG04: the old kind's record is copied into the new one at the first
/// write of this release, signed by the writing machine, and the old one
/// is written off: a reader of the previous release (the old kind only)
/// finds the assistant off and refuses every action. With no old record,
/// it finds none, which refuses every action too.
#[test]
fn tg04_a_v1_only_reader_finds_no_v2_record_and_refuses() {
    let (p, registry) = (person(), MemoryRegistry::new());
    // The previous release's record: the old kind, the assistant on.
    let old = AssistantRecord { rules: vec![rule("rule-1")], ..p.designated("studio", &["laptop", "studio"], LEASE) };
    let sealed = p.seal("studio", &old, 1).unwrap();
    registry.set_row(RecordKind::Assistant, Stored { revision: 1, device: None, sealed });
    // Read by this release while no attributed record exists.
    let f = followed(&p, &registry, &[]);
    assert_eq!((f.opened.record.clone(), f.written.is_none()), (old.clone(), true));
    // The first write copies it, signed by the writer.
    machine_writes(&p, &registry, "laptop", |r| AssistantRecord { focus: Some("billing".into()), ..r.clone() });
    let f = followed(&p, &registry, &[]);
    assert_eq!(f.opened.record, AssistantRecord { focus: Some("billing".into()), ..old.clone() });
    let laptop = p.device("laptop").id().to_string();
    assert!(f.written.as_ref().unwrap().rules.iter().all(|r| r.device == laptop));
    assert_eq!(f.written.unwrap().designation.unwrap().device, laptop);

    // The previous release's reader: the old kind, as it opens it.
    let v1 = |registry: &MemoryRegistry| -> AssistantRecord {
        match registry.as_device(p.device("laptop").id()).get(RecordKind::Assistant, 0).unwrap() {
            gruntas_core::assistant::Fetched::Record(row) => open_stored(&row, &p.reader(None)).unwrap().record,
            _ => AssistantRecord::default(),
        }
    };
    let refuses = |r: &AssistantRecord| {
        let target = Target { record: r, machine: p.device("laptop").id(), setting: Setting::On, now: now() };
        let (studio, origin) = (p.device("studio").id(), assistant());
        let b = Basis { epoch: r.epoch, cites: Cites::Rule { rule: "rule-1".into() } };
        let d = decision("0190f3c2-0000-4000-8000-0000000000d1", PROJECT, "integration/billing", Some("merge-order"), &["merge now", "wait"]);
        basis::rule_answer(&target, &Sent { from: &studio, origin: &origin, basis: &b }, &d, &Choice::Option("a".into())).unwrap_err().code()
    };
    let seen_by_v1 = v1(&registry);
    assert!(seen_by_v1.current().is_none() && seen_by_v1.rules.is_empty(), "written off: {seen_by_v1:?}");
    assert_eq!(refuses(&seen_by_v1), "assistant_off");
    // Never an old record: the previous release finds none.
    let fresh = MemoryRegistry::new();
    on(&p, &fresh);
    assert!(fresh.row(RecordKind::Assistant).is_none());
    assert_eq!(refuses(&v1(&fresh)), "assistant_off");
    // And the new kind's bytes do not open as the old kind.
    let row = fresh.row(RecordKind::AssistantV2).unwrap();
    assert!(open_record::<AssistantRecord>(&row.sealed, &p.reader(None)).is_err());
}

fn assistant() -> Origin {
    Origin { kind: OriginKind::Agent, session_id: None, device: None, attendance: None, via: None, role: Some(OriginRole::Assistant) }
}

fn plan(p: &Person) -> Plan {
    let laptop = p.device("laptop").id().to_string();
    Plan { id: "plan-1".into(), steps: vec![Step::Interrupt { machine: laptop, session: "0190f3c2-0000-7000-8000-0000000000b2".into() }], proposed_at: "2026-11-29T08:50:00Z".into() }
}

/// TG04: the basis checks run unchanged on the record as a machine follows
/// it: a rule answer and a plan step a machine wrote pass, and a plan the
/// phone approved passes only where its key is pinned.
#[test]
fn tg04_basis_checks_work_unchanged_against_the_attributed_record() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    let plan = plan(&p);
    machine_writes(&p, &registry, "laptop", |r| {
        let a = gruntas_core::assistant::ApprovedPlan { plan: plan.id.clone(), steps: plan.hashes(), approved_at: "2026-11-29T08:55:00Z".into(), epoch: 1, device: p.device("laptop").id().to_string() };
        AssistantRecord { plans: vec![a], ..r.clone() }
    });
    let r = followed(&p, &registry, &[]).opened.record;
    let target = Target { record: &r, machine: p.device("laptop").id(), setting: Setting::On, now: now() };
    let (studio, origin) = (p.device("studio").id(), assistant());
    let b = Basis { epoch: 1, cites: Cites::Rule { rule: "rule-1".into() } };
    let d = decision("0190f3c2-0000-4000-8000-0000000000d1", PROJECT, "integration/billing", Some("merge-order"), &["merge now", "wait"]);
    assert_eq!(basis::rule_answer(&target, &Sent { from: &studio, origin: &origin, basis: &b }, &d, &Choice::Option("a".into())).unwrap().id, "rule-1");
    let step = Basis { epoch: 1, cites: Cites::Step { plan: "plan-1".into(), index: 0 } };
    let sent = Sent { from: &studio, origin: &origin, basis: &step };
    assert_eq!(basis::plan_step(&target, &sent, &plan.steps[0], &mut |_: &str| true).unwrap(), step_hash("plan-1", 0, &plan.steps[0]));

    // A plan the phone approved, under its key.
    let phoned = Plan { id: "plan-2".into(), ..plan.clone() };
    phone_writes(&p, &registry, &BrowserWrite::ApprovePlan { plan: phoned.id.clone(), steps: phoned.hashes() }, Some(&key())).unwrap();
    let step2 = Basis { epoch: 1, cites: Cites::Step { plan: "plan-2".into(), index: 0 } };
    let judged = |pins: &[Pin]| {
        let r = followed(&p, &registry, pins).opened.record;
        let target = Target { record: &r, machine: p.device("laptop").id(), setting: Setting::On, now: now() };
        basis::plan_step(&target, &Sent { basis: &step2, ..sent }, &phoned.steps[0], &mut |_: &str| true).map_err(|e| e.code())
    };
    assert!(judged(&pins(&p)).is_ok());
    assert_eq!(judged(&[]), Err("step_not_approved"));
}

/// TG04: a write names the revision it replaces, so one made against a
/// record that moved on fails, from a machine and from the phone alike.
#[test]
fn tg04_conditional_writes_still_fail_when_the_record_moved_on() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    let stale = followed(&p, &registry, &[]);
    let stale_row = registry.row(RecordKind::AssistantV2).unwrap();
    machine_writes(&p, &registry, "laptop", |r| AssistantRecord { focus: Some("billing".into()), ..r.clone() });
    let studio = p.device("studio");
    let next = AssistantRecord { focus: Some("other".into()), ..stale.opened.record.clone() };
    let got = attributed::write(&registry.as_device(studio.id()), &at(&p, &[]), &studio.id(), &studio.signing, Some(&stale), &next, 0);
    assert_eq!(got.unwrap_err(), WriteError::Conflict { stored: 2 });
    // The phone's, built on revision 1 and put after revision 2 landed.
    let phone = p.device("phone");
    let put = attributed::browser_put(Some(&stale_row), &at(&p, &[]), &BrowserWrite::Focus { focus: None }, &phone.id(), &phone.signing, None, now().as_millisecond()).unwrap();
    assert_eq!((put.revision, put.replaces), (2, 1));
    let refused = registry.as_device(phone.id()).put(RecordKind::AssistantV2, &put.sealed, put.revision, put.replaces);
    assert!(matches!(refused, Err(gruntas_core::assistant::PutError::Conflict { stored: 2 })), "{refused:?}");
    assert_eq!(followed(&p, &registry, &[]).opened.record.focus.as_deref(), Some("billing"));
}

/// TG04 review: a resume the phone wrote is carried by a machine that does
/// not pin its key, so the machine that does still counts it; and it lifts
/// the pauses of its own day only.
#[test]
fn tg04_a_browser_resume_is_carried_and_holds_to_its_day() {
    let (p, registry) = (person(), MemoryRegistry::new());
    on(&p, &registry);
    phone_writes(&p, &registry, &BrowserWrite::Resume, Some(&key())).unwrap();
    assert_eq!(followed(&p, &registry, &pins(&p)).opened.record.resumed_at.as_deref(), Some("2026-11-29T09:00:00Z"));
    assert_eq!(followed(&p, &registry, &[]).opened.record.resumed_at, None, "unpinned: not counted");
    machine_writes(&p, &registry, "laptop", |r| AssistantRecord { focus: Some("billing".into()), ..r.clone() });
    assert_eq!(followed(&p, &registry, &pins(&p)).opened.record.resumed_at.as_deref(), Some("2026-11-29T09:00:00Z"), "carried");
    // The phone re-signs its resume for the next day under the same
    // approval: it does not count.
    let mut written = followed(&p, &registry, &pins(&p)).written.unwrap();
    let s = written.resume.clone().unwrap();
    let phone = p.device("phone");
    let moved = attributed::Resume { at: "2026-11-30T09:00:00Z".into(), ..s.entry.clone() };
    written.resume = Some(attributed::sign(moved, s.epoch, PERSON, &phone.id(), &phone.signing, s.approval.clone()).unwrap());
    assert_eq!(written.counted(PERSON, &p.chain, &pins(&p)).unwrap().resumed_at, None);
}

/// TG04 review: the old kind was written only from a terminal, so one a
/// browser signed is refused, never copied into the attributed record.
#[test]
fn tg04_an_old_kind_record_a_browser_signed_is_refused() {
    let (p, registry) = (person(), MemoryRegistry::new());
    let forged = p.designated("studio", &["laptop", "studio"], LEASE);
    registry.set_row(RecordKind::Assistant, Stored { revision: 1, device: None, sealed: p.seal("phone", &forged, 1).unwrap() });
    let refused = attributed::follow(&registry.as_device(p.device("laptop").id()), &at(&p, &[])).unwrap_err();
    assert!(matches!(refused, attributed::ReadError::Record(gruntas_core::assistant::RecordRefusal::WrongSigner { .. })), "{refused:?}");
}

/// TG04 review: a device that accepted an attributed record never reads the
/// old kind instead, as a registry withholding the attributed one would
/// have it.
#[test]
fn tg04_a_withheld_attributed_record_is_never_read_as_the_old_kind() {
    let (p, registry) = (person(), MemoryRegistry::new());
    let old = p.designated("studio", &["laptop", "studio"], LEASE);
    registry.set_row(RecordKind::Assistant, Stored { revision: 7, device: None, sealed: p.seal("studio", &old, 7).unwrap() });
    let laptop = registry.as_device(p.device("laptop").id());
    assert!(attributed::follow(&laptop, &at(&p, &[])).unwrap().is_some(), "before any was accepted, the old kind");
    let accepted = OpenRecord { attributed: true, ..at(&p, &[]) };
    assert!(matches!(attributed::follow(&laptop, &accepted), Err(attributed::ReadError::Record(_))));
}
