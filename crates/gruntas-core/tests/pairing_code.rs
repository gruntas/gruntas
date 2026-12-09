//! The relayed pairing code record (the onboarding spec, D6, R-ONB-14):
//! fixed vectors a reader in another language is held to, and each way a
//! record must be refused — sealed to another device, signed by a device
//! that isn't a listed machine, past its expiry, or changed in transit.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;
use gruntas_core::device_chain::{Chain, Change, Kind, Subject};
use gruntas_core::e2e::{hex, unhex, DeviceKey, SigningKey};
use gruntas_core::pairing_code::{open, recipients, seal, Notice, LABEL_PAIRING_CODE_SIGNATURE_V1, LABEL_PAIRING_CODE_V1};

const TIME: u64 = 1_790_000_000;
const EXPIRES: u64 = TIME + 600;

/// The opening device: X25519 secret 0x11…, Ed25519 seed 0x22….
fn opener() -> (DeviceKey, SigningKey) {
    (DeviceKey::from_secret(&[0x11; 32]).unwrap(), SigningKey::from_secret(&[0x22; 32]).unwrap())
}

/// The receiving machine: X25519 secret 0x33….
fn receiver() -> DeviceKey {
    DeviceKey::from_secret(&[0x33; 32]).unwrap()
}

fn subject(kind: Kind, name: &str, key: &DeviceKey, signing: &SigningKey) -> Subject {
    Subject { kind, name: name.into(), os: if kind == Kind::Device { "Linux".into() } else { String::new() }, device: key.public(), signing: signing.public() }
}

/// A chain listing the opener as `kind`: started by the opener itself, or
/// (a chain starts with a machine) by another machine that adds it.
fn chain_with_opener(kind: Kind) -> Chain {
    let (key, signing) = opener();
    if kind == Kind::Device {
        return Chain::start(subject(kind, "laptop", &key, &signing), &signing, None, TIME).unwrap().0;
    }
    let (k, s) = (DeviceKey::from_secret(&[0x66; 32]).unwrap(), SigningKey::from_secret(&[0x77; 32]).unwrap());
    let (chain, first) = Chain::start(subject(Kind::Device, "desk", &k, &s), &s, None, TIME).unwrap();
    chain.batch(&first.newest, vec![Change::Add(subject(kind, "laptop", &key, &signing))], k.id(), &s, TIME).unwrap().0
}

fn notice() -> Notice {
    Notice { pairing: "pai_0123456789abcdef".into(), name: "studio".into(), os: "Linux".into(), code: "K7QF-9M3X".into(), expires_at: EXPIRES }
}

/// A record `seal` made once for the receiver, with the opener's keys
/// above: HPKE's ephemeral is random, so the bytes are fixed here.
const VECTOR: &str = include_str!("fixtures/pairing_code_record.hex");

#[test]
fn ob10_the_labels_are_fixed() {
    assert_eq!(LABEL_PAIRING_CODE_V1, b"gruntas/pairing-code/v1");
    assert_eq!(LABEL_PAIRING_CODE_SIGNATURE_V1, b"gruntas/pairing-code-signature/v1");
}

#[test]
fn ob10_the_vector_opens_to_its_notice_and_only_before_its_expiry() {
    let record = unhex(VECTOR.trim()).unwrap();
    let chain = chain_with_opener(Kind::Device);
    let got = open(&record, &receiver(), &chain, TIME).unwrap();
    assert_eq!(got, notice());
    assert_eq!(got.line(), "studio (Linux) wants to join — code K7QF-9M3X");
    assert!(open(&record, &receiver(), &chain, EXPIRES).is_err(), "refused at its expiry");
    assert!(open(&record, &receiver(), &chain, EXPIRES + 60).is_err(), "and after it");
    assert!(open(&record, &receiver(), &chain, EXPIRES - 12 * 60).is_err(), "an expiry further off than a pairing lives");
}

#[test]
fn ob10_a_record_opens_only_for_its_recipient() {
    let record = unhex(VECTOR.trim()).unwrap();
    let chain = chain_with_opener(Kind::Device);
    assert!(open(&record, &DeviceKey::generate(), &chain, TIME).is_err());
    assert!(open(&record, &opener().0, &chain, TIME).is_err(), "not even the opener's own key");
}

#[test]
fn ob10_a_record_signed_by_anything_but_a_listed_machine_is_refused() {
    let record = unhex(VECTOR.trim()).unwrap();
    // The signer listed as a browser: not a machine.
    assert!(open(&record, &receiver(), &chain_with_opener(Kind::Browser), TIME).is_err());
    // A chain that doesn't list the signer at all.
    let (k, s) = (DeviceKey::from_secret(&[0x44; 32]).unwrap(), SigningKey::from_secret(&[0x55; 32]).unwrap());
    let other = Chain::start(subject(Kind::Device, "desk", &k, &s), &s, None, TIME).unwrap().0;
    assert!(open(&record, &receiver(), &other, TIME).is_err());
    // A registry's forgery: sealed to the receiver, which needs only its
    // public key, but signed by a key of its own under the opener's id.
    let (opener_key, _) = opener();
    let forged_signer = SigningKey::generate();
    let forged = seal(&notice(), (opener_key.id(), &forged_signer), &receiver().public()).unwrap();
    assert!(open(&forged, &receiver(), &chain_with_opener(Kind::Device), TIME).is_err());
}

#[test]
fn ob10_a_record_changed_in_transit_is_refused() {
    let record = unhex(VECTOR.trim()).unwrap();
    let chain = chain_with_opener(Kind::Device);
    for at in [0, 1, 2, 40, record.len() - 1] {
        let mut changed = record.clone();
        changed[at] ^= 1;
        assert!(open(&changed, &receiver(), &chain, TIME).is_err(), "byte {at}");
    }
    assert!(open(&record[..record.len() - 1], &receiver(), &chain, TIME).is_err());
}

#[test]
fn ob10_a_fresh_seal_round_trips_and_goes_only_to_listed_machines() {
    let (key, signing) = opener();
    let chain = chain_with_opener(Kind::Device);
    let record = seal(&notice(), (key.id(), &signing), &receiver().public()).unwrap();
    assert_ne!(hex(&record), VECTOR.trim(), "a fresh HPKE ephemeral each time");
    assert_eq!(open(&record, &receiver(), &chain, TIME).unwrap(), notice());
    assert!(!record.windows(9).any(|w| w == b"K7QF-9M3X"), "the code is never in the clear");
    assert!(recipients(&chain, key.id()).is_empty(), "never the opener itself");
}

/// `cargo test -p gruntas-core --test pairing_code -- --ignored print` makes
/// a new vector.
#[test]
#[ignore = "prints a new vector"]
fn print_a_new_vector() {
    let (key, signing) = opener();
    println!("{}", hex(&seal(&notice(), (key.id(), &signing), &receiver().public()).unwrap()));
}
