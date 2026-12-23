//! Way A's enrolment (D15, R-ONB-26; engineering/crypto.md → Enrolment over
//! a trusted channel), byte for byte: the JSON lines, the proof's and the
//! approval's signed bytes and signatures under fixed keys, and a sealed
//! challenge that opens to fixed bytes. Then the exchange itself: it
//! completes, and a tampered proof, a proof over the wrong challenge, a
//! name the chain refuses and a confusable name each go as they must.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::device_chain::Kind;
use gruntas_core::e2e::{DeviceId, DeviceKey, SigningKey, hex, unhex};
use gruntas_core::enrol::{self, Message};
use gruntas_core::pairing::NewDevice;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const USER: &str = "usr_0192f5a07e1c7cc39d1a5b6f";

fn b_keys() -> (DeviceKey, SigningKey) {
    (
        DeviceKey::from_secret(&[1; 32]).unwrap(),
        SigningKey::from_secret(&[2; 32]).unwrap(),
    )
}

fn a_device() -> DeviceId {
    DeviceKey::from_secret(&[3; 32]).unwrap().id()
}

fn b(name: &str) -> NewDevice {
    let (device, signing) = b_keys();
    NewDevice {
        kind: Kind::Device,
        device: device.public(),
        signing: signing.public(),
        name: name.into(),
        os: "Linux".into(),
    }
}

const B_NONCE: [u8; 32] = [4; 32];
const A_NONCE: [u8; 32] = [5; 32];
const CHALLENGE: [u8; 32] = [6; 32];

/// One line of each type, with the fields fixed, as it goes over the wire.
const LINES: &[&str] = &[
    r#"{"t":"hello","v":1,"version":"0.60.0","os":"Linux","state":"new","x25519":"X25519","ed25519":"ED25519","name":"studio","nonce":"0404040404040404040404040404040404040404040404040404040404040404"}"#,
    r#"{"t":"accept","a_device":"A_DEVICE","user_id":"usr_0192f5a07e1c7cc39d1a5b6f","name":"studio","nonce":"0505050505050505050505050505050505050505050505050505050505050505","challenge":"0606"}"#,
    r#"{"t":"proof","signature":"0707"}"#,
    r#"{"t":"confirm_code","code":"BCDF-GHJK"}"#,
    r#"{"t":"payload","payload":"7b7d"}"#,
    r#"{"t":"joined","seq":3,"name":"studio"}"#,
    r#"{"t":"event","text":"plugin added"}"#,
];

const PROOF_MESSAGE: &str = "6772756e7461732f656e726f6c2f7631bd7b3ec4b97728ff96ad793233fc210f97600b1f412f2eabe05995110207758ca4e09292b651c278b9772c569f5fa9bb13d906b46ab68c9df9dc2b4409f8a2098139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394000673747564696f00054c696e7578001c7573725f303139326635613037653163376363333964316135623666040404040404040404040404040404040404040404040404040404040404040405050505050505050505050505050505050505050505050505050505050505050606060606060606060606060606060606060606060606060606060606060606";
const PROOF_SIGNATURE: &str = "1acdee22b1bc3b8f0b858beaf5efcd720dda76fc0a6a14e7942ebee28bc8ccf3fafa47603c83f26a0ef7a7855b1ffb93c5f4e6f74e963f0a4f66f0ea4c3a5208";
const APPROVAL_MESSAGE: &str = "6772756e7461732f617070726f76652f76310009424344462d47484a4b97600b1f412f2eabe05995110207758c001b77735f303132333435363738396162636465663031323334353637000000006ab13dd8";
const APPROVAL_SIGNATURE: &str = "4e31a7a9eb60e0c7c949c35735f4af09d09fb05baf2f4e047ce4204abfb37813cd59e0f6686a331aa9e9ce510dfdbc3cb08423fd5ae6d4daf7d3e7d86d537d0b";
/// `CHALLENGE` sealed to B's key, from A's device and nonce.
const SEALED_CHALLENGE: &str = "9f116dcc89b30311c8597e301ca1c2d2281ea55223603b09e2ac6d5d04863170f32aec758ba2b44d45823d2c898e7c062239225c55481c1ff21dca6a4d6033bac9c3c15c1526d4ae4bdb30a7bcc4e9d3";

fn fill(line: &str) -> String {
    let (device, signing) = b_keys();
    line.replace("X25519", &hex(&device.public().0))
        .replace("ED25519", &hex(&signing.public().0))
        .replace("A_DEVICE", &a_device().to_string())
}

#[test]
fn enrol_vectors() {
    let me = b("studio");
    let (device, signing) = b_keys();
    // The lines: each parses, and writes back byte for byte.
    for line in LINES {
        let line = fill(line);
        let m = Message::parse(&line).unwrap_or_else(|| panic!("{line}"));
        assert_eq!(m.line(), format!("{line}\n"));
    }
    let hello = Message::parse(&fill(LINES[0])).unwrap();
    assert!(matches!(hello, Message::Hello { ref name, .. } if name == "studio"));

    let proof = enrol::proof_message(a_device(), &me, USER, &B_NONCE, &A_NONCE, &CHALLENGE);
    let signature = enrol::proof_signature(
        &signing,
        a_device(),
        &me,
        USER,
        &B_NONCE,
        &A_NONCE,
        &CHALLENGE,
    )
    .unwrap();
    let approval = enrol::approval_message(
        "BCDF-GHJK",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_600,
    )
    .unwrap();
    let approved = enrol::sign_approval(
        &SigningKey::from_secret(&[3; 32]).unwrap(),
        "BCDF-GHJK",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_600,
    )
    .unwrap();
    assert!(proof.starts_with(b"gruntas/enrol/v1"));
    assert_eq!(hex(&proof), PROOF_MESSAGE);
    assert_eq!(hex(&signature), PROOF_SIGNATURE);
    assert!(approval.starts_with(b"gruntas/approve/v1"));
    assert_eq!(hex(&approval), APPROVAL_MESSAGE);
    assert_eq!(hex(&approved), APPROVAL_SIGNATURE);
    let a_signing = SigningKey::from_secret(&[3; 32]).unwrap().public();
    assert!(enrol::verify_approval(
        &a_signing,
        &approved,
        "BCDF-GHJK",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_600
    ));
    // Any other code, device, workspace, expiry or signer: refused.
    assert!(!enrol::verify_approval(
        &a_signing,
        &approved,
        "BCDF-GHJM",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_600
    ));
    assert!(!enrol::verify_approval(
        &a_signing,
        &approved,
        "BCDF-GHJK",
        a_device(),
        "ws_0123456789abcdef01234567",
        1_790_000_600
    ));
    assert!(!enrol::verify_approval(
        &a_signing,
        &approved,
        "BCDF-GHJK",
        me.id(),
        "ws_other",
        1_790_000_600
    ));
    assert!(!enrol::verify_approval(
        &a_signing,
        &approved,
        "BCDF-GHJK",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_601
    ));
    assert!(!enrol::verify_approval(
        &signing.public(),
        &approved,
        "BCDF-GHJK",
        me.id(),
        "ws_0123456789abcdef01234567",
        1_790_000_600
    ));

    let sealed = unhex(SEALED_CHALLENGE).unwrap();
    assert_eq!(
        enrol::open_challenge(&sealed, &device, a_device(), &A_NONCE),
        Some(CHALLENGE)
    );
    // Only B's key, from A's device and nonce, opens it.
    assert_eq!(
        enrol::open_challenge(
            &sealed,
            &DeviceKey::from_secret(&[9; 32]).unwrap(),
            a_device(),
            &A_NONCE
        ),
        None
    );
    assert_eq!(
        enrol::open_challenge(&sealed, &device, me.id(), &A_NONCE),
        None
    );
    assert_eq!(
        enrol::open_challenge(&sealed, &device, a_device(), &B_NONCE),
        None
    );
}

/// The exchange end to end, and A refusing what it must.
#[test]
fn enrol_exchange_and_refusals() {
    let (device, signing) = b_keys();
    let run = |name: &str, listed: &[(DeviceId, String)]| {
        let (joiner, hello) = enrol::hello(b(name), "0.60.0", "new");
        let (await_proof, accept) = enrol::accept(&hello, a_device(), USER, listed)?;
        let (accepted, proof) = joiner.receive_accept(&accept, &device, &signing)?;
        Ok::<_, gruntas_core::e2e::Error>((await_proof, accepted, proof))
    };
    let (await_proof, accepted, proof) = run("studio", &[]).unwrap();
    assert_eq!(accepted.a_device, a_device());
    assert_eq!(accepted.user_id, USER);
    assert_eq!(await_proof.receive_proof(&proof).unwrap(), accepted.me);

    // A tampered proof aborts.
    let (await_proof, _, proof) = run("studio", &[]).unwrap();
    let Message::Proof { signature } = proof else {
        unreachable!()
    };
    let mut bytes = unhex(&signature).unwrap();
    bytes[10] ^= 1;
    assert!(
        await_proof
            .receive_proof(&Message::Proof {
                signature: hex(&bytes)
            })
            .is_err()
    );

    // A proof over another challenge — one B did not open — aborts.
    let (joiner, hello) = enrol::hello(b("studio"), "0.60.0", "new");
    let (await_proof, accept) = enrol::accept(&hello, a_device(), USER, &[]).unwrap();
    let Message::Hello { nonce, .. } = &hello else {
        unreachable!()
    };
    let Message::Accept { nonce: a_nonce, .. } = &accept else {
        unreachable!()
    };
    let (b_nonce, a_nonce): ([u8; 32], [u8; 32]) = (
        unhex(nonce).unwrap().try_into().unwrap(),
        unhex(a_nonce).unwrap().try_into().unwrap(),
    );
    let wrong = enrol::proof_signature(
        &signing,
        a_device(),
        &b("studio"),
        USER,
        &b_nonce,
        &a_nonce,
        &[0; 32],
    )
    .unwrap();
    assert!(
        await_proof
            .receive_proof(&Message::Proof {
                signature: hex(&wrong)
            })
            .is_err()
    );
    drop(joiner);

    // A name that reads like a listed device's gets a suffix (Onboarding
    // A's D4: `-2`, `-3`…); one the chain refuses is refused.
    let other = DeviceKey::from_secret(&[8; 32]).unwrap().id();
    let (_, accepted, _) = run("Studio", &[(other, "studio".into())]).unwrap();
    assert_eq!(accepted.me.name, "Studio-2");
    let (_, accepted, _) = run(
        "studio",
        &[(other, "studio".into()), (other, "studio-2".into())],
    )
    .unwrap();
    assert_eq!(accepted.me.name, "studio-3");
    assert!(run("stu\u{202e}dio", &[]).is_err());
    assert!(run(&"s".repeat(65), &[]).is_err());
    // A long name that must be suffixed is cut so the suffix fits.
    let long = "s".repeat(64);
    let (_, accepted, _) = run(&long, &[(other, long.clone())]).unwrap();
    assert_eq!(accepted.me.name, format!("{}-2", "s".repeat(62)));

    // A browser's suffix is ` (2)`, ` (3)`… (D22), and each kind holds its
    // entry to its own.
    let me = DeviceKey::from_secret(&[9; 32]).unwrap().id();
    let name = |listed: &[&str]| {
        enrol::final_name(
            Kind::Browser,
            "Chrome on macOS",
            me,
            &listed
                .iter()
                .map(|n| (other, n.to_string()))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    };
    assert_eq!(name(&["Brave on macOS"]), "Chrome on macOS");
    assert_eq!(name(&["chrome on macos"]), "Chrome on macOS (2)");
    assert_eq!(
        name(&["Chrome on macOS", "Chrome on macOS (2)"]),
        "Chrome on macOS (3)"
    );
    assert!(enrol::final_of(
        Kind::Browser,
        "Chrome on macOS",
        "Chrome on macOS (3)"
    ));
    for another in ["Chrome on macOS-2", "Brave on macOS", "Chrome on macOS (1)"] {
        assert!(
            !enrol::final_of(Kind::Browser, "Chrome on macOS", another),
            "{another}"
        );
    }
    assert!(!enrol::final_of(Kind::Device, "studio", "studio (2)"));

    // A challenge for another machine does not open here.
    let (_, hello) = enrol::hello(b("studio"), "0.60.0", "new");
    let (_, accept) = enrol::accept(&hello, a_device(), USER, &[]).unwrap();
    let (joiner, _) = enrol::hello(b("studio"), "0.60.0", "new");
    assert!(
        joiner
            .receive_accept(
                &accept,
                &DeviceKey::from_secret(&[9; 32]).unwrap(),
                &signing
            )
            .is_err()
    );
}
