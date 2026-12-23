//! The approval key and step-up acts (Telegram spec, D10, R-TG-9): the
//! signature input's vectors (`fixtures/approval_vectors.json`), which the
//! browser's WebAssembly build is held to as well (`make wasm-test` runs
//! this file there), and the check a target runs on a step-up act from a
//! browser device.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::approval::{
    self, Act, ApprovalKey, ApprovalKeys, DelegatedStarts, Pin, StepUpRefusal, Target, accept,
    publish,
};
use gruntas_core::assistant::Rule;
use gruntas_core::device_chain::{Chain, Change, Kind, Subject};
use gruntas_core::e2e::{self, DeviceKey, SigningKey};
use gruntas_core::remote::Remote;
use serde_json::Value;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const VECTORS: &str = include_str!("fixtures/approval_vectors.json");
const PERSON: &str = "u_42";

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn seed() -> Vec<u8> {
    e2e::unhex(vectors()["seed"].as_str().unwrap()).unwrap()
}

/// TG03: every act's signature input and signature, from a fixed seed, as
/// the vectors give them; the key and its fingerprint too.
#[test]
fn tg03_the_signature_input_matches_the_shared_vectors() {
    let v = vectors();
    let key = ApprovalKey::from_seed(&seed()).unwrap();
    assert_eq!(e2e::hex(&key.public()), v["key"].as_str().unwrap());
    assert_eq!(key.fingerprint(), v["fingerprint"].as_str().unwrap());
    let cases = v["vectors"].as_array().unwrap();
    assert_eq!(cases.len(), 7, "one of each act, and a rule with no list");
    for c in cases {
        let act: Act = serde_json::from_value(c["act"].clone()).unwrap();
        let epoch = c["epoch"].as_u64().unwrap();
        assert_eq!(
            e2e::hex(&approval::message(&act, epoch).unwrap()),
            c["message"].as_str().unwrap(),
            "{act:?}"
        );
        let a = key.approve(&act, epoch).unwrap();
        assert_eq!(a.signature, c["signature"].as_str().unwrap(), "{act:?}");
        assert_eq!(a.key, v["key"].as_str().unwrap());
    }
}

/// TG05 (D12): a permission prompt's canonical input and input hash, as
/// the shared vectors give them (`fixtures/permission_vectors.json`), and
/// the Allow's signature input over that hash.
#[test]
fn tg05_the_permission_input_hash_matches_the_shared_vectors() {
    use gruntas_core::permission::{canonical, input_hash};
    let v: Value = serde_json::from_str(include_str!("fixtures/permission_vectors.json")).unwrap();
    let cases = v["vectors"].as_array().unwrap();
    assert_eq!(cases.len(), 4);
    for c in cases {
        let (session, tool, input) = (
            c["session"].as_str().unwrap(),
            c["tool"].as_str().unwrap(),
            &c["input"],
        );
        assert_eq!(
            canonical(input).unwrap(),
            c["canonical"].as_str().unwrap(),
            "{tool}"
        );
        let hash = input_hash(session, tool, input).unwrap();
        assert_eq!(hash, c["hash"].as_str().unwrap(), "{tool}");
        approval::message(&Act::Permission { input_hash: hash }, 1).unwrap();
    }
    // Another session, tool or input is another hash.
    let c = &cases[0];
    let (session, tool, input) = (
        c["session"].as_str().unwrap(),
        c["tool"].as_str().unwrap(),
        &c["input"],
    );
    let mut other = input.clone();
    other["command"] = "cargo test; rm -rf ~".into();
    let hash = input_hash(session, tool, input).unwrap();
    for h in [
        input_hash("0190f3c2-0000-7000-8000-0000000000ab", tool, input),
        input_hash(session, "Bas", &serde_json::json!({"h": 1})),
        input_hash(session, tool, &other),
    ] {
        assert_ne!(h.unwrap(), hash);
    }
}

/// TG03: an act that is not well formed has no signature input, so a
/// signer and a verifier never read it two ways.
#[test]
fn tg03_an_act_that_is_not_well_formed_is_not_signed() {
    let h = "ab".repeat(32);
    for bad in [
        Act::Plan {
            steps: vec![],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        Act::Plan {
            steps: vec![h.to_uppercase()],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        Act::Plan {
            steps: vec!["ab".into()],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        Act::Plan {
            steps: vec![h.clone(); 11],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        Act::Plan {
            steps: vec![h.clone()],
            approved_at: "2026-12-02T10:00:00+01:00".into(),
        },
        Act::Plan {
            steps: vec![h.clone()],
            approved_at: "now".into(),
        },
        Act::Lease {
            lapses: "2026-12-31T09:00:00+01:00".into(),
        },
        Act::Lease {
            lapses: "soon".into(),
        },
        Act::Resume {
            day: "2026-12-2".into(),
        },
        Act::Permission {
            input_hash: format!("{h}00"),
        },
        Act::RuleAccept {
            rule: Rule {
                labels: vec!["only".into()],
                ..rule()
            },
        },
    ] {
        assert!(approval::message(&bad, 1).is_err(), "{bad:?}");
    }
}

fn rule() -> Rule {
    Rule {
        id: "r1".into(),
        project: "github.com/acme/app".into(),
        kind: "merge-order".into(),
        list: None,
        labels: vec!["merge".into(), "wait".into()],
        answer: "merge".into(),
        statement: "Merge when green.".into(),
        accepted_at: "2026-12-02T09:00:00Z".into(),
    }
}

/// A person's list: a machine, and a phone paired as a browser device.
struct World {
    chain: Chain,
    phone: e2e::DeviceId,
    phone_signing: SigningKey,
    machine: e2e::DeviceId,
}

fn world() -> World {
    let (machine, machine_signing) = (DeviceKey::generate(), SigningKey::generate());
    let (phone, phone_signing) = (DeviceKey::generate(), SigningKey::generate());
    let subject = |kind, name: &str, d: &DeviceKey, s: &SigningKey| Subject {
        kind,
        name: name.into(),
        os: "iOS".into(),
        device: d.public(),
        signing: s.public(),
    };
    let (chain, first) = Chain::start(
        subject(Kind::Device, "box", &machine, &machine_signing),
        &machine_signing,
        None,
        1_790_000_000,
    )
    .unwrap();
    let (chain, _) = chain
        .batch(
            &first.newest,
            vec![Change::Add(subject(
                Kind::Browser,
                "Telegram on iPhone",
                &phone,
                &phone_signing,
            ))],
            machine.id(),
            &machine_signing,
            1_790_000_000,
        )
        .unwrap();
    World {
        chain,
        phone: phone.id(),
        phone_signing,
        machine: machine.id(),
    }
}

fn pin(w: &World, key: &ApprovalKey) -> Vec<Pin> {
    vec![Pin {
        device: w.phone.to_string(),
        fingerprint: key.fingerprint(),
    }]
}

fn target<'a>(w: &'a World, remote: Remote, pins: &'a [Pin], epoch: u64) -> Target<'a> {
    Target {
        machine: "box",
        remote,
        pins,
        epoch,
        chain: &w.chain,
    }
}

/// TG03 (D10, R-TG-9): a pinned key's approval passes at full; the same
/// at steer is refused `remote_too_low`; an unpinned key, or the pinned key
/// from another device, `approval_not_pinned`; under an old epoch, or for
/// another act, `approval_invalid`.
#[test]
fn tg03_a_target_takes_a_step_up_act_only_at_full_under_a_pinned_key() {
    let w = world();
    let key = ApprovalKey::from_seed(&seed()).unwrap();
    let pins = pin(&w, &key);
    let plan = Act::Plan {
        steps: vec!["11".repeat(32), "22".repeat(32)],
        approved_at: "2026-12-02T09:00:00Z".into(),
    };
    let approval = key.approve(&plan, 7).unwrap();
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &plan,
            &approval
        ),
        Ok(())
    );

    for remote in [Remote::Steer, Remote::Answer, Remote::Off] {
        let Err(refused) = accept(&target(&w, remote, &pins, 7), &w.phone, &plan, &approval) else {
            panic!("{remote:?} took it")
        };
        assert_eq!(refused.code(), "remote_too_low");
        assert!(
            refused
                .to_string()
                .contains("On box, run gruntas remote full"),
            "{refused}"
        );
    }

    let other = ApprovalKey::from_seed(&[9; 32]).unwrap();
    let unpinned = other.approve(&plan, 7).unwrap();
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &plan,
            &unpinned
        )
        .unwrap_err()
        .code(),
        "approval_not_pinned"
    );
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &[], 7),
            &w.phone,
            &plan,
            &approval
        )
        .unwrap_err()
        .code(),
        "approval_not_pinned",
        "nothing pinned"
    );
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.machine,
            &plan,
            &approval
        )
        .unwrap_err()
        .code(),
        "approval_not_pinned",
        "the key is pinned for the phone, and a machine is no browser"
    );
    let mut theirs = pins.clone();
    theirs[0].device = w.machine.to_string();
    assert_eq!(
        approval::verify(&plan, 7, &w.phone, &approval, &theirs)
            .unwrap_err()
            .code(),
        "approval_not_pinned",
        "pinned for another device"
    );

    let old = key.approve(&plan, 6).unwrap();
    assert_eq!(
        accept(&target(&w, Remote::Full, &pins, 7), &w.phone, &plan, &old)
            .unwrap_err()
            .code(),
        "approval_invalid",
        "an old epoch"
    );

    let restamped = Act::Plan {
        steps: vec!["11".repeat(32), "22".repeat(32)],
        approved_at: "2026-12-03T09:00:00Z".into(),
    };
    for another in [
        Act::Plan {
            steps: vec!["11".repeat(32)],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        Act::Plan {
            steps: vec!["22".repeat(32), "11".repeat(32)],
            approved_at: "2026-12-02T09:00:00Z".into(),
        },
        restamped,
        Act::Permission {
            input_hash: "11".repeat(32),
        },
        Act::RuleAccept { rule: rule() },
    ] {
        assert_eq!(
            accept(
                &target(&w, Remote::Full, &pins, 7),
                &w.phone,
                &another,
                &approval
            )
            .unwrap_err()
            .code(),
            "approval_invalid",
            "{another:?}"
        );
    }
    let mut changed = rule();
    let rule_approval = key.approve(&Act::RuleAccept { rule: rule() }, 7).unwrap();
    changed.answer = "wait".into();
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &Act::RuleAccept { rule: changed },
            &rule_approval
        )
        .unwrap_err()
        .code(),
        "approval_invalid",
        "a rule with another answer"
    );
    let deleted = key.approve(&Act::RuleDelete { rule: rule() }, 7).unwrap();
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &Act::RuleAccept { rule: rule() },
            &deleted
        )
        .unwrap_err()
        .code(),
        "approval_invalid",
        "a deletion's approval is no acceptance"
    );
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &Act::RuleDelete { rule: rule() },
            &deleted
        ),
        Ok(())
    );

    let mut forged = approval.clone();
    forged.signature = "00".repeat(64);
    assert_eq!(
        accept(
            &target(&w, Remote::Full, &pins, 7),
            &w.phone,
            &plan,
            &forged
        )
        .unwrap_err()
        .code(),
        "approval_invalid"
    );
}

/// TG03 (D10): the target counts delegated starts by its own day: 20 pass,
/// the 21st is refused `cap_reached`, and the next day counts afresh.
#[test]
fn tg03_the_21st_delegated_start_in_a_day_is_refused() {
    let mut starts = DelegatedStarts::default();
    for n in 1..=20 {
        assert_eq!(starts.claim("2026-12-02"), Ok(n));
    }
    assert_eq!(starts.claim("2026-12-02"), Err(StepUpRefusal::CapReached));
    assert_eq!(StepUpRefusal::CapReached.code(), "cap_reached");
    assert_eq!(
        starts.claim("2026-12-02"),
        Err(StepUpRefusal::CapReached),
        "still refused"
    );
    assert_eq!(starts.claim("2026-12-03"), Ok(1));
}

/// TG03 (D10): a published key counts only when its own browser device's
/// signature verifies, for this person, and the device is a browser on
/// the list; publishing again replaces the device's key.
#[test]
fn tg03_a_published_approval_key_counts_only_signed_by_its_browser_device() {
    let w = world();
    let key = ApprovalKey::from_seed(&seed()).unwrap();
    let published = publish(PERSON, &w.phone, &w.phone_signing, &key).unwrap();
    let record = ApprovalKeys::default().with(published.clone(), &w.chain);
    let listed = record.listed(PERSON, &w.chain);
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (
            listed[0].device,
            listed[0].name.as_str(),
            listed[0].fingerprint.as_str()
        ),
        (w.phone, "Telegram on iPhone", key.fingerprint().as_str())
    );
    assert!(
        record.listed("u_other", &w.chain).is_empty(),
        "another person's"
    );

    let mut swapped = published.clone();
    swapped.key = e2e::hex(&ApprovalKey::from_seed(&[9; 32]).unwrap().public());
    assert!(
        ApprovalKeys {
            keys: vec![swapped]
        }
        .listed(PERSON, &w.chain)
        .is_empty(),
        "a key the device did not sign"
    );
    let by_machine = publish(PERSON, &w.machine, &SigningKey::generate(), &key).unwrap();
    assert!(
        ApprovalKeys {
            keys: vec![by_machine]
        }
        .listed(PERSON, &w.chain)
        .is_empty(),
        "a machine has no approval key"
    );

    let again = publish(
        PERSON,
        &w.phone,
        &w.phone_signing,
        &ApprovalKey::from_seed(&[5; 32]).unwrap(),
    )
    .unwrap();
    let record = record.with(again.clone(), &w.chain);
    assert_eq!(record.keys, vec![again], "one key per device");
}
