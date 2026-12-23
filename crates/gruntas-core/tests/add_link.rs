//! The add link's fragment and key hash (the onboarding-link spec, D7,
//! D21), held to the shared vectors in `fixtures/add_link_wire.json`, which
//! the registry (gruntas/cloud C01, C03) and the stand-in read for the wire
//! shapes beside them. Under `make wasm-test` it runs in WebAssembly too,
//! against the core as the browser links it.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::add_link::{self, Fragment, KeyHash, Route};
use gruntas_core::e2e::{DevicePublic, SigningPublic, unhex};
use gruntas_core::pairing::PairingCode;
use serde_json::Value;

const WIRE: &str = include_str!("fixtures/add_link_wire.json");

fn wire() -> Value {
    serde_json::from_str(WIRE).unwrap()
}

fn key(hex: &Value) -> [u8; 32] {
    unhex(hex.as_str().unwrap()).unwrap().try_into().unwrap()
}

#[test]
fn the_constants_are_the_vectors() {
    let w = wire();
    let f = &w["fragment"];
    assert_eq!(f["link_base"], add_link::LINK_BASE);
    assert_eq!(
        f["alphabet"],
        std::str::from_utf8(add_link::ALPHABET).unwrap()
    );
    let code_alphabet: String = gruntas_core::pairing::ALPHABET
        .iter()
        .map(|b| b.to_ascii_lowercase() as char)
        .collect();
    assert_eq!(f["code_alphabet"], code_alphabet);
    assert_eq!(
        w["key_hash"]["label"],
        std::str::from_utf8(add_link::LABEL_ADD_LINK_KEY_V1).unwrap()
    );
}

#[test]
fn key_hashes_match_the_vectors() {
    for v in wire()["key_hash"]["vectors"].as_array().unwrap() {
        let got = add_link::key_hash(
            &DevicePublic(key(&v["device"])),
            &SigningPublic(key(&v["signing"])),
        );
        assert_eq!(got.as_str(), v["expect"], "{v}");
        assert_eq!(KeyHash::parse(got.as_str()), Some(got));
    }
}

#[test]
fn a_key_hash_binds_both_keys() {
    let (d, s) = (DevicePublic([1; 32]), SigningPublic([2; 32]));
    let h = add_link::key_hash(&d, &s);
    assert_ne!(
        h,
        add_link::key_hash(&DevicePublic([1; 32]), &SigningPublic([3; 32])),
        "another signing key"
    );
    assert_ne!(
        h,
        add_link::key_hash(&DevicePublic([3; 32]), &s),
        "another device key"
    );
    assert_ne!(
        h,
        add_link::key_hash(&DevicePublic([2; 32]), &SigningPublic([1; 32])),
        "the two swapped"
    );
}

#[test]
fn valid_fragments_read_and_print_as_the_vectors() {
    for v in wire()["fragment"]["valid"].as_array().unwrap() {
        let name = &v["name"];
        let f =
            Fragment::parse(v["fragment"].as_str().unwrap()).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(f.route.as_str(), v["route"], "{name}");
        assert_eq!(
            std::str::from_utf8(f.code.as_bytes()).unwrap(),
            v["code"],
            "{name}: the code reads canonical, as SPAKE2 takes it"
        );
        assert_eq!(f.key_hash.as_str(), v["key_hash"], "{name}");
        assert_eq!(
            add_link::link(&f.route, &f.code, &f.key_hash).as_str(),
            v["link"],
            "{name}"
        );
        let printed = add_link::fragment(&f.route, &f.code, &f.key_hash);
        assert_eq!(
            Some(printed.as_str()),
            v["fragment"]
                .as_str()
                .unwrap()
                .strip_prefix('#')
                .or(v["fragment"].as_str()),
            "{name}"
        );
    }
}

#[test]
fn invalid_fragments_are_refused() {
    for v in wire()["fragment"]["invalid"].as_array().unwrap() {
        assert!(
            Fragment::parse(v["fragment"].as_str().unwrap()).is_none(),
            "{}",
            v["name"]
        );
    }
}

#[test]
fn a_generated_link_reads_back() {
    let route = Route::generate();
    assert_eq!(route.as_str().len(), add_link::ROUTE_LEN);
    assert_ne!(route, Route::generate(), "65 random bits");
    let code = PairingCode::generate();
    let key_hash = add_link::key_hash(&DevicePublic([7; 32]), &SigningPublic([8; 32]));
    let link = add_link::link(&route, &code, &key_hash);
    let fragment = link
        .as_str()
        .strip_prefix(&format!("{}#", add_link::LINK_BASE))
        .unwrap();
    let back = Fragment::parse(fragment).unwrap();
    assert!(
        !format!("{back:?}").contains(
            &std::str::from_utf8(code.as_bytes())
                .unwrap()
                .to_ascii_lowercase()
        ),
        "Debug never shows the code"
    );
    assert_eq!(back.code.as_bytes(), code.as_bytes());
    assert_eq!((back.route, back.key_hash), (route, key_hash));
}

/// Every call the adding machine makes is the contract's: each names an
/// endpoint the fixture holds, or the wire it already speaks.
#[test]
fn the_adding_machines_calls_are_in_the_contract() {
    let w = wire();
    let calls = w["adding_machine"]["calls"].as_array().unwrap();
    for c in calls {
        match (c.get("endpoint"), c.get("today")) {
            (Some(e), None) => assert!(
                w["endpoints"].get(e.as_str().unwrap()).is_some(),
                "{c}: no such endpoint"
            ),
            (None, Some(t)) => assert!(!t.as_str().unwrap().is_empty(), "{c}"),
            _ => panic!("{c}: names an endpoint or today's wire, one of them"),
        }
    }
    for e in ["machine_claim", "fetch_claimed", "pairing_open_link"] {
        assert!(
            calls.iter().any(|c| c["endpoint"] == e),
            "{e} is one of the adding machine's calls"
        );
    }
}
