//! What the paired device seals to the new one, and the new device's
//! checks on it (R-E2E-3; engineering/devices.md in Canon → Adding a
//! device), in gruntas-core so every client runs the one check
//! (R-CLIENT-1): the reply checks on the device it adds, and each way it
//! must not — another device added, another signer, another signing key,
//! another generation, another device's wrap, a newer format, not JSON at
//! all.
//!
//! A's list has been through a removal before B joins, so the user key is
//! at generation 2 and the reply carries generation 1 wrapped under it.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::add_machine::{AtTerminal, LockMode, Locks, MAX_RECORD_ENTRIES};
use gruntas_core::device_chain::{Batch, Chain, Change, Kind, SignedEntry, Subject};
use gruntas_core::e2e::{DeviceKey, SigningKey};
use gruntas_core::pairing::NewDevice;
use gruntas_core::pairing_payload::{check, seal};
use gruntas_core::user_key::UserKeys;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const TIME: u64 = 1_790_000_000;

struct Device {
    key: DeviceKey,
    signing: SigningKey,
    name: &'static str,
}

impl Device {
    fn new(name: &'static str) -> Device {
        Device {
            key: DeviceKey::generate(),
            signing: SigningKey::generate(),
            name,
        }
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

    /// The device as it introduces itself to the pairing.
    fn me(&self) -> NewDevice {
        NewDevice {
            kind: Kind::Device,
            device: self.key.public(),
            signing: self.signing.public(),
            name: self.name.into(),
            os: "linux".into(),
        }
    }
}

/// A's side before the add: its chain, its entries, its keys, and the
/// generation-2 wrap it holds for itself.
struct A {
    device: Device,
    chain: Chain,
    entries: Vec<SignedEntry>,
    keys: UserKeys,
    own_wrap: Vec<u8>,
}

/// A starts a list, adds and removes C (the removal makes generation 2),
/// and holds every generation.
fn a() -> A {
    let a = Device::new("a-desktop");
    let c = Device::new("c-laptop");
    let (chain, first) = Chain::start(a.subject(), &a.signing, None, TIME).unwrap();
    let (chain, added) = chain
        .batch(
            &first.newest,
            vec![Change::Add(c.subject())],
            a.key.id(),
            &a.signing,
            TIME,
        )
        .unwrap();
    let (chain, removed) = chain
        .batch(
            &added.newest,
            vec![Change::Remove(c.subject())],
            a.key.id(),
            &a.signing,
            TIME,
        )
        .unwrap();
    assert_eq!(chain.generation(), 2);
    let own_wrap = removed
        .wraps
        .iter()
        .find(|(d, _)| *d == a.key.id())
        .unwrap()
        .1
        .clone();
    let entries = [first.entries, added.entries, removed.entries.clone()].concat();
    let keys = UserKeys::new(removed.newest, removed.links).unwrap();
    A {
        device: a,
        chain,
        entries,
        keys,
        own_wrap,
    }
}

impl A {
    /// `signer` adds `who`, as `seal_reply` does: the whole chain with the
    /// add on its end, and the wrap the batch made for `who`.
    fn add(&self, who: &Device, signer: &Device) -> (Chain, Vec<SignedEntry>, Batch) {
        let (next, batch) = self
            .chain
            .batch(
                self.keys.newest(),
                vec![Change::Add(who.subject())],
                signer.key.id(),
                &signer.signing,
                TIME,
            )
            .unwrap();
        let all = [self.entries.clone(), batch.entries.clone()].concat();
        (next, all, batch)
    }
}

fn wrap_for(batch: &Batch, who: &Device) -> Vec<u8> {
    batch
        .wraps
        .iter()
        .find(|(d, _)| *d == who.key.id())
        .unwrap()
        .1
        .clone()
}

fn refused(payload: &[u8], a: &A, b: &Device) -> String {
    match check(payload, a.device.key.id(), &b.me(), &b.key) {
        Ok(_) => panic!("the payload checked"),
        Err(e) => e,
    }
}

#[test]
fn r_e2e_3_a_sealed_payload_checks_on_the_device_it_adds() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    let checked = check(&payload, a.device.key.id(), &b.me(), &b.key).unwrap();
    assert_eq!(checked.chain, next);
    assert_eq!(checked.chain.head().seq, 3);
    assert_eq!(checked.entries.len(), all.len());
    assert!(
        checked
            .entries
            .iter()
            .zip(&all)
            .all(|(x, y)| x.bytes == y.bytes && x.signatures_bytes() == y.signatures_bytes())
    );
    assert_eq!(checked.keys.newest(), a.keys.newest());
    // Generation 1 opens too: the new machine reads sessions sealed before
    // it joined.
    assert_eq!(checked.keys.open(1).unwrap(), a.keys.open(1).unwrap());
}

#[test]
fn r_e2e_3_a_last_entry_adding_another_device_is_refused() {
    let a = a();
    let (b, other) = (Device::new("b-macbook"), Device::new("someone-else"));
    // A signs the add and sends its own key; only the subject added is
    // not B, so the entry check is what refuses it.
    let (next, all, batch) = a.add(&other, &a.device);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &other),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    assert!(refused(&payload, &a, &b).contains("does not add exactly this device"));
}

#[test]
fn r_e2e_3_a_last_entry_signed_by_a_device_other_than_the_pairing_one_is_refused() {
    let mut a = a();
    let d = Device::new("d-server");
    // D is on the list, holds the key, and signs an add of exactly B; A
    // paired and sends its own key, so only the signer is wrong.
    let (chain, batch) = a
        .chain
        .batch(
            a.keys.newest(),
            vec![Change::Add(d.subject())],
            a.device.key.id(),
            &a.device.signing,
            TIME,
        )
        .unwrap();
    a.chain = chain;
    a.entries.extend(batch.entries);
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &d);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    assert!(refused(&payload, &a, &b).contains("signed by the device that paired it"));
}

#[test]
fn r_e2e_3_a_pairing_device_whose_signing_key_differs_from_the_one_sent_is_refused() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &SigningKey::generate().public(),
        None,
        false,
        &[],
    );
    assert!(refused(&payload, &a, &b).contains("not on the chain with the signing key it sent"));
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &b.signing.public(),
        None,
        false,
        &[],
    );
    assert!(refused(&payload, &a, &b).contains("not on the chain with the signing key it sent"));
}

#[test]
fn r_e2e_3_a_generation_that_is_not_the_chains_is_refused() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    for generation in [next.generation() - 1, next.generation() + 1] {
        let payload = seal(
            &all,
            &a.keys,
            generation,
            &wrap_for(&batch, &b),
            &a.device.signing.public(),
            None,
            false,
            &[],
        );
        assert!(refused(&payload, &a, &b).contains("not the generation the chain leaves current"));
    }
}

#[test]
fn r_e2e_3_a_wrap_for_another_device_is_refused() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, _) = a.add(&b, &a.device);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &a.own_wrap,
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    assert!(refused(&payload, &a, &b).contains("wrapped for another device"));
}

#[test]
fn r_e2e_3_a_version_2_payload_is_refused() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    let mut json: serde_json::Value = serde_json::from_slice(&payload).unwrap();
    json["v"] = 2.into();
    assert_eq!(
        refused(&serde_json::to_vec(&json).unwrap(), &a, &b),
        "the reply is from a newer gruntas"
    );
}

#[test]
fn r_e2e_3_bytes_that_are_not_json_are_refused() {
    let a = a();
    let b = Device::new("b-macbook");
    for bytes in [&b"\x00\x01not json"[..], b"", b"{\"v\":1"] {
        assert_eq!(
            refused(bytes, &a, &b),
            "the reply is not a payload gruntas reads"
        );
    }
}

/// BC02: a browser checks the reply that adds it as a browser — and no
/// other kind: an entry adding it as a machine, or a browser added as one
/// it is not, is refused.
#[test]
fn bc02_a_payload_adding_a_browser_checks_only_as_a_browser() {
    let a = a();
    let b = Device::new("b-firefox");
    let as_browser = |d: &Device| Subject {
        kind: Kind::Browser,
        os: "Linux".into(),
        ..d.subject()
    };
    let me = NewDevice {
        kind: Kind::Browser,
        os: "Linux".into(),
        ..b.me()
    };
    let (next, batch) = a
        .chain
        .batch(
            a.keys.newest(),
            vec![Change::Add(as_browser(&b))],
            a.device.key.id(),
            &a.device.signing,
            TIME,
        )
        .unwrap();
    let all = [a.entries.clone(), batch.entries.clone()].concat();
    let payload = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    let checked = check(&payload, a.device.key.id(), &me, &b.key).unwrap();
    assert_eq!(
        checked
            .chain
            .devices()
            .iter()
            .find(|d| d.id() == b.key.id())
            .unwrap()
            .kind,
        Kind::Browser
    );
    // The same reply, for a device that bound itself as a machine.
    assert!(
        check(
            &payload,
            a.device.key.id(),
            &NewDevice {
                kind: Kind::Device,
                os: "Linux".into(),
                ..b.me()
            },
            &b.key
        )
        .is_err()
    );
}

/// R-ONB2-13 (B06): A may name the account it is signed in as, which the
/// pairing authenticates, for a browser's approval page; a payload without
/// it reads as before, and a label that isn't email-shaped is dropped,
/// never shown: A has it from the registry, so it is held to an email's
/// shape.
#[test]
fn b06_a_payload_names_the_account_for_the_browser_to_show() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    let named = |account: Option<&str>| {
        let payload = seal(
            &all,
            &a.keys,
            next.generation(),
            &wrap_for(&batch, &b),
            &a.device.signing.public(),
            account,
            false,
            &[],
        );
        check(&payload, a.device.key.id(), &b.me(), &b.key)
            .unwrap()
            .account
    };
    assert_eq!(
        named(Some("ada@example.com")).as_deref(),
        Some("ada@example.com")
    );
    assert_eq!(named(None), None);
    let plain = seal(
        &all,
        &a.keys,
        next.generation(),
        &wrap_for(&batch, &b),
        &a.device.signing.public(),
        None,
        false,
        &[],
    );
    assert!(
        !String::from_utf8_lossy(&plain).contains("account"),
        "a payload without one is the old format"
    );
    assert_eq!(
        check(&plain, a.device.key.id(), &b.me(), &b.key)
            .unwrap()
            .account,
        None
    );
    assert_eq!(
        named(Some("a.b+c@sub.example.co")).as_deref(),
        Some("a.b+c@sub.example.co")
    );
    let long = format!("{}@example.com", "a".repeat(250));
    for bad in [
        "",
        "ada@example.com\nyes",
        "ada\u{202e}@example.com",
        &"a".repeat(255),
        &long,
        "Your machines are safe. Click Add",
        "ada",
        "@example.com",
        "ada@",
        "ada@@example.com",
        "a@b@c",
        "ada @example.com",
        "ada@example.com\u{a0}",
    ] {
        assert_eq!(named(Some(bad)), None, "{bad:?}");
    }
    // A label written by another sealer that skipped the rule is dropped by the reader.
    let mut v: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    v["account"] = "ada\u{0007}@example.com".into();
    assert_eq!(
        check(
            &serde_json::to_vec(&v).unwrap(),
            a.device.key.id(),
            &b.me(),
            &b.key
        )
        .unwrap()
        .account,
        None
    );
}

/// To-do 10619423892 (D9): the lock records A holds ride in the reply as
/// sent, for B to take into lock mode before it serves anything. B takes
/// them as it takes any it reads (`Locks::take`): only what a machine on
/// the chain the reply verified signed for the person, so a forged lock
/// locks nothing and a forged unlock lifts nothing. A payload without them
/// is the old format, and one carrying more than a record holds is refused.
#[test]
fn lc_a_payload_carries_the_lock_records_a_holds() {
    let a = a();
    let b = Device::new("b-macbook");
    let (next, all, batch) = a.add(&b, &a.device);
    let (person, now, at) = (
        "usr_1",
        jiff::Timestamp::from_second(TIME as i64).unwrap(),
        AtTerminal::confirm(true, true, false).unwrap(),
    );
    let sealed = |locks: &[LockMode]| {
        seal(
            &all,
            &a.keys,
            next.generation(),
            &wrap_for(&batch, &b),
            &a.device.signing.public(),
            None,
            false,
            locks,
        )
    };
    let taken = |locks: &[LockMode]| {
        let checked = check(&sealed(locks), a.device.key.id(), &b.me(), &b.key).unwrap();
        assert_eq!(checked.locks, locks, "carried as sent");
        let mut held = Locks::default();
        held.take(person, &checked.chain, &checked.locks);
        held.on()
    };
    let lock = Locks::default()
        .lock(person, now, &a.device.key.id(), &a.device.signing, at)
        .unwrap();
    assert!(taken(std::slice::from_ref(&lock)), "A's lock holds at B");
    // A machine not on the list: its lock locks nothing, its unlock of A's
    // lock lifts nothing.
    let stranger = Device::new("stranger");
    let mut held = Locks::default();
    held.take(person, &next, std::slice::from_ref(&lock));
    let forged_unlock = held
        .unlock(person, now, &stranger.key.id(), &stranger.signing, at)
        .unwrap();
    assert!(
        taken(&[[lock.clone()].as_slice(), &forged_unlock].concat()),
        "a forged unlock lifts nothing"
    );
    let forged_lock = Locks::default()
        .lock(person, now, &stranger.key.id(), &stranger.signing, at)
        .unwrap();
    assert!(!taken(&[forged_lock]), "a forged lock locks nothing");
    // A's own lock for another person, or with its signature broken.
    let other = Locks::default()
        .lock("usr_2", now, &a.device.key.id(), &a.device.signing, at)
        .unwrap();
    assert!(!taken(&[other]), "another person's lock locks nothing here");
    let broken = LockMode {
        seq: lock.seq + 1,
        ..lock.clone()
    };
    assert!(
        !taken(&[broken]),
        "a lock whose signature fails locks nothing"
    );
    // A's own unlock, carried with its lock, lifts it, as from the registry.
    let unlock = held
        .unlock(person, now, &a.device.key.id(), &a.device.signing, at)
        .unwrap();
    assert!(
        !taken(&[[lock.clone()].as_slice(), &unlock].concat()),
        "A's unlock lifts its lock"
    );
    // None carried: the old format, read as before.
    let plain = sealed(&[]);
    assert!(
        !String::from_utf8_lossy(&plain).contains("locks"),
        "a payload without them is the old format"
    );
    assert!(
        check(&plain, a.device.key.id(), &b.me(), &b.key)
            .unwrap()
            .locks
            .is_empty()
    );
    // The cap is what a published record may hold (the review's m3): B
    // never keeps more lock records from a reply than from the registry.
    assert_eq!(
        check(
            &sealed(&vec![lock.clone(); MAX_RECORD_ENTRIES]),
            a.device.key.id(),
            &b.me(),
            &b.key
        )
        .unwrap()
        .locks
        .len(),
        MAX_RECORD_ENTRIES
    );
    assert!(refused(&sealed(&vec![lock; MAX_RECORD_ENTRIES + 1]), &a, &b).contains("lock records"));
}
