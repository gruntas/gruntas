//! Pairing by a short code (ticket D2, engineering/devices.md in Canon →
//! Adding a device): the code, the flow both ways, each way it must fail,
//! and the SPAKE2 crate held to the vectors magic-wormhole interoperates
//! with.

use gruntas_core::device_chain::Kind;
// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::e2e::{DeviceKey, SigningKey};
use gruntas_core::pairing::{
    ALPHABET, AwaitAck, AwaitConfirm, AwaitReply, Binding, NewDevice, PairA, PairB, Paired,
    PairingCode, PeerKind,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const USER: &str = "0192f5a0-7e1c-7cc3-9d1a-5b6f00000001";
const PAYLOAD: &[u8] = b"chain + wrap + signer key, opaque to pairing";

struct Sides {
    a_device: gruntas_core::e2e::DeviceId,
    b: NewDevice,
}

fn sides() -> Sides {
    let b = NewDevice {
        kind: Kind::Device,
        device: DeviceKey::generate().public(),
        signing: SigningKey::generate().public(),
        name: "elvinas-macbook".into(),
        os: "macOS".into(),
    };
    Sides {
        a_device: DeviceKey::generate().id(),
        b,
    }
}

/// The code as B's person types it off A's screen: a new value, since a
/// `PairingCode` is neither `Clone` nor reusable.
fn typed(a: &PairA) -> PairingCode {
    PairingCode::parse(&a.code().to_string()).unwrap()
}

fn binding(s: &Sides) -> Binding {
    Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: USER.into(),
        a_device: s.a_device,
        b_device: s.b.id(),
        b_kind: Kind::Device,
    }
}

/// Every message of one pairing, in order, and the states each side is
/// left in before the last step.
struct Run {
    hello: Vec<u8>,
    confirm: Vec<u8>,
    reply: Vec<u8>,
    ack: Vec<u8>,
}

fn full_run(s: &Sides) -> (Run, Paired, Vec<u8>) {
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let code = PairingCode::parse(&a.code().to_string().to_lowercase()).unwrap();
    let (b, hello) = PairB::start(binding(s), code, s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    let a = a.receive_confirm(&confirm).unwrap();
    assert_eq!(a.device(), &s.b, "A shows exactly what B's MAC covered");
    let (a, reply) = a.approve(PAYLOAD).unwrap();
    let received = b.receive_reply(&reply).unwrap();
    assert_eq!(received.payload(), PAYLOAD);
    let (payload, ack) = received.acknowledge();
    let paired = a.receive_ack(&ack).unwrap();
    (
        Run {
            hello,
            confirm,
            reply,
            ack,
        },
        paired,
        payload.to_vec(),
    )
}

/// A and B up to B waiting for the reply and A holding B's confirmation.
fn to_confirm(s: &Sides) -> (AwaitConfirm, AwaitReply, Vec<u8>) {
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = PairB::start(binding(s), typed(&a), s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    (a, b, confirm)
}

fn to_ack(s: &Sides) -> (AwaitAck, Vec<u8>, Vec<u8>) {
    let (a, b, confirm) = to_confirm(s);
    let (a, reply) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    let (_, ack) = b.receive_reply(&reply).unwrap().acknowledge();
    (a, reply, ack)
}

fn flip(m: &[u8], i: usize) -> Vec<u8> {
    let mut m = m.to_vec();
    m[i] ^= 0x01;
    m
}

// ------------------------------------------------------------------ code

#[test]
fn d2_the_code_is_eight_symbols_of_crockford_base32_less_0_and_1() {
    assert_eq!(ALPHABET.len(), 30);
    for bad in b"01OILU" {
        assert!(!ALPHABET.contains(bad), "{}", *bad as char);
    }
    for _ in 0..200 {
        let c = PairingCode::generate();
        let shown = c.to_string();
        assert_eq!(shown.len(), 9);
        assert_eq!(&shown[4..5], "-");
        assert!(c.as_bytes().iter().all(|b| ALPHABET.contains(b)));
    }
}

#[test]
fn d2_the_code_draws_every_symbol() {
    // Rejection sampling over the OS source: in 400 codes (3200 symbols)
    // each of 30 symbols is all but certain to appear.
    let mut seen = [false; 256];
    for _ in 0..400 {
        for b in PairingCode::generate().as_bytes() {
            seen[*b as usize] = true;
        }
    }
    assert!(ALPHABET.iter().all(|b| seen[*b as usize]));
}

#[test]
fn d2_the_code_parser_ignores_case_spaces_and_dashes_only() {
    let want = PairingCode::parse("K7QF-9M3X").unwrap();
    assert_eq!(want.to_string(), "K7QF-9M3X");
    for typed in [
        "k7qf9m3x",
        "k7qf 9m3x",
        " K7QF - 9M3X ",
        "k-7-q-f-9-m-3-x",
        "K7QF-9M3X\n",
        "\tk7qf-9m3x\r\n",
    ] {
        assert_eq!(
            PairingCode::parse(typed).map(|c| *c.as_bytes()),
            Some(*want.as_bytes()),
            "{typed:?}"
        );
    }
    for typed in [
        "",
        "K7QF-9M3",
        "K7QF-9M3XX",
        "K7QF-9M30",
        "K7QF-9M31",
        "K7QF-9M3O",
        "K7QF-9M3I",
        "K7QF-9M3L",
        "K7QF-9M3U",
        "K7QF_9M3X",
        "K7QF\t9M3X",
        "K7QF\n9M3X",
        "K7QF.9M3X",
        "K7QF-9M3Ⅹ",
        "Ｋ7QF-9M3X",
    ] {
        assert!(PairingCode::parse(typed).is_none(), "{typed:?}");
    }
    assert_eq!(
        format!("{want:?}"),
        "PairingCode(…)",
        "Debug never shows the code"
    );
}

// ----------------------------------------------------------- the flow

#[test]
fn d2_a_pairing_completes_and_both_sides_agree() {
    let s = sides();
    let (_, paired, payload) = full_run(&s);
    assert_eq!(payload, PAYLOAD);
    assert_eq!(paired.device(), &s.b);
    assert_eq!(paired.binding(), &binding(&s));
}

/// One wrong guess ends it on both sides: A's state is consumed by the
/// failed confirmation (there is no value left to try the right code
/// against), and B never gets a reply that opens.
#[test]
fn d2_a_wrong_code_is_one_guess_then_dead_on_both_sides() {
    let s = sides();
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let mut wrong = a.code().to_string();
    let last = wrong.pop().unwrap();
    wrong.push(if last == 'Z' { 'Y' } else { 'Z' });
    let wrong = PairingCode::parse(&wrong).unwrap();
    let (b, hello) = PairB::start(binding(&s), wrong, s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    assert!(a.receive_confirm(&confirm).is_err());
    // Nothing A could send opens at B: the best a registry has is a reply
    // from another pairing, and that is refused too.
    let (other, _, _) = full_run(&sides());
    assert!(b.receive_reply(&other.reply).is_err());
}

#[test]
fn d2_the_code_a_generates_is_new_every_time() {
    let s = sides();
    let a1 = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let a2 = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    assert_ne!(a1.code().as_bytes(), a2.code().as_bytes());
}

// ------------------------------------------------------ swapped identities

fn swapped_fails_at_a(bind_b: Binding, kind_a: PeerKind, user_a: &str, s: &Sides) {
    let a = PairA::new(kind_a, user_a, s.a_device).unwrap();
    let (b, hello) = PairB::start(bind_b, typed(&a), s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (_, confirm) = b.receive_spake(&spake).unwrap();
    assert!(a.receive_confirm(&confirm).is_err());
}

/// Only kind 1 (same-person device) is defined; ticket 32 defines kind 2
/// with its own fields under the same label.
#[test]
fn d2_the_only_peer_kind_is_same_person_device() {
    let s = sides();
    let (_, paired, _) = full_run(&s);
    assert_eq!(paired.binding().kind, PeerKind::SamePersonDevice);
}

#[test]
fn d2_a_swapped_user_fails() {
    let s = sides();
    swapped_fails_at_a(
        Binding {
            user_id: "someone-else".into(),
            ..binding(&s)
        },
        PeerKind::SamePersonDevice,
        USER,
        &s,
    );
}

/// A registry that routes B to the wrong paired device (or lies to B about
/// A's id) makes the keys differ.
#[test]
fn d2_a_swapped_paired_device_fails() {
    let s = sides();
    swapped_fails_at_a(
        Binding {
            a_device: DeviceKey::generate().id(),
            ..binding(&s)
        },
        PeerKind::SamePersonDevice,
        USER,
        &s,
    );
}

/// B binds one device id and confirms another key: refused, even with the
/// code right, because A checks the hello's id is the confirmed key's.
#[test]
fn d2_a_new_device_whose_key_is_not_its_id_is_refused() {
    let s = sides();
    let other = DeviceKey::generate().public();
    assert!(
        PairB::start(
            Binding {
                b_device: other.id(),
                ..binding(&s)
            },
            PairingCode::generate(),
            s.b.clone()
        )
        .is_err()
    );
    // At A: rewrite the hello's device id in flight.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, mut hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
    hello[2..18].copy_from_slice(&other.id().0);
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (_, confirm) = b.receive_spake(&spake).unwrap();
    assert!(a.receive_confirm(&confirm).is_err());
}

#[test]
fn d2_a_name_or_os_a_terminal_would_misprint_is_refused() {
    let s = sides();
    for (name, os) in [
        ("", "macOS"),
        ("x", ""),
        ("evil\x1b[2J", "macOS"),
        ("x", "mac\nOS"),
        ("a\u{202E}koobcam", "macOS"),
        ("elvinas-macbook\u{200B}", "macOS"),
        ("x", "mac\u{2028}OS"),
        ("soft\u{00AD}hyphen", "macOS"),
        ("tag\u{E0041}", "macOS"),
        ("x", "\u{FEFF}macOS"),
        (&"n".repeat(129) as &str, "macOS"),
    ] {
        let me = NewDevice {
            name: name.into(),
            os: os.into(),
            ..s.b.clone()
        };
        assert!(
            PairB::start(binding(&s), PairingCode::generate(), me).is_err(),
            "{name:?} {os:?}"
        );
    }
}

// ------------------------------------------------------- tampering, each step

#[test]
fn d2_a_tampered_hello_fails() {
    let s = sides();
    // Every byte: the header, the device id, the SPAKE2 message.
    let probe = {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        PairB::start(binding(&s), typed(&a), s.b.clone())
            .unwrap()
            .1
            .len()
    };
    for i in 0..probe {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        let (b, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
        let Ok((a, spake)) = a.receive_hello(&flip(&hello, i)) else {
            continue;
        };
        let (_, confirm) = b.receive_spake(&spake).unwrap();
        assert!(a.receive_confirm(&confirm).is_err(), "byte {i}");
    }
}

#[test]
fn d2_a_tampered_spake_message_fails() {
    let s = sides();
    for i in 0..35 {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        let (b, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
        let (a, spake) = a.receive_hello(&hello).unwrap();
        let Ok((_, confirm)) = b.receive_spake(&flip(&spake, i)) else {
            continue;
        };
        assert!(a.receive_confirm(&confirm).is_err(), "byte {i}");
    }
}

/// n1 of #198's review: a peer's SPAKE2 point of small order, or spelled
/// non-canonically, is refused on either side before any key is derived.
#[test]
fn d2_a_small_order_or_non_canonical_spake_point_is_refused() {
    let s = sides();
    let bad = [
        // The identity, a point of order 2 and one of order 4.
        "0100000000000000000000000000000000000000000000000000000000000000",
        "ecffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
        "0000000000000000000000000000000000000000000000000000000000000080",
        // The identity again, its y written as p + 1: not canonical.
        "eeffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    ];
    let point = |hex: &str| {
        (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
    };
    for p in bad {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        let (_, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
        let forged = [&hello[..hello.len() - 32], &point(p)].concat();
        assert!(a.receive_hello(&forged).is_err(), "A took {p}");

        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        let (b, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
        let (_, spake) = a.receive_hello(&hello).unwrap();
        let forged = [&spake[..spake.len() - 32], &point(p)].concat();
        assert!(b.receive_spake(&forged).is_err(), "B took {p}");
    }
}

#[test]
fn d2_a_tampered_confirmation_fails() {
    let s = sides();
    let len = to_confirm(&s).2.len();
    for i in 0..len {
        let (a, _, confirm) = to_confirm(&s);
        assert!(a.receive_confirm(&flip(&confirm, i)).is_err(), "byte {i}");
    }
    let (a, _, mut confirm) = to_confirm(&s);
    confirm.push(0);
    assert!(a.receive_confirm(&confirm).is_err(), "a trailing byte");
}

#[test]
fn d2_a_tampered_reply_fails() {
    let s = sides();
    let len = to_ack(&s).1.len();
    for i in 0..len {
        let (a, b, confirm) = to_confirm(&s);
        let (_, reply) = a
            .receive_confirm(&confirm)
            .unwrap()
            .approve(PAYLOAD)
            .unwrap();
        assert!(b.receive_reply(&flip(&reply, i)).is_err(), "byte {i}");
    }
    let (a, b, confirm) = to_confirm(&s);
    let (_, reply) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    assert!(
        b.receive_reply(&reply[..reply.len() - 1]).is_err(),
        "truncated"
    );
}

#[test]
fn d2_a_tampered_ack_fails() {
    let s = sides();
    let len = to_ack(&s).2.len();
    for i in 0..len {
        let (a, _, ack) = to_ack(&s);
        assert!(a.receive_ack(&flip(&ack, i)).is_err(), "byte {i}");
    }
}

/// Each MAC names what it is: B's confirmation MAC presented as the ack
/// (same length, same key) is refused.
#[test]
fn d2_one_mac_cannot_stand_in_for_another() {
    let s = sides();
    let (a, b, confirm) = to_confirm(&s);
    let (a, _reply) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    drop(b);
    let forged = [&[1u8, 5][..], &confirm[confirm.len() - 32..]].concat();
    assert!(a.receive_ack(&forged).is_err());
}

// ----------------------------------------------------- replays across sessions

/// A reply recorded from one pairing, replayed into a second pairing with
/// the same devices, the same person and even the same code, opens nothing.
#[test]
fn d2_a_replayed_reply_is_refused() {
    let s = sides();
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
    let shown = a.code().to_string();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    let (_, reply1) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    assert!(b.receive_reply(&reply1).is_ok());

    // Session two: a registry holding the code (it never does, but grant it)
    // still cannot make the first reply open, since each side's SPAKE2
    // scalar is fresh.
    let (b2, _hello2) = PairB::start(
        binding(&s),
        PairingCode::parse(&shown).unwrap(),
        s.b.clone(),
    )
    .unwrap();
    let (b2, _) = b2.receive_spake(&spake).unwrap();
    assert!(b2.receive_reply(&reply1).is_err());
}

#[test]
fn d2_a_reply_from_another_session_is_refused() {
    let s = sides();
    let (run1, _, _) = full_run(&s);
    let (_, b2, _) = to_confirm(&s);
    assert!(b2.receive_reply(&run1.reply).is_err());
}

#[test]
fn d2_a_confirmation_or_ack_from_another_session_is_refused() {
    let s = sides();
    let (run1, _, _) = full_run(&s);
    let (a2, _, _) = to_confirm(&s);
    assert!(a2.receive_confirm(&run1.confirm).is_err());
    let (a3, _, _) = to_ack(&s);
    assert!(a3.receive_ack(&run1.ack).is_err());
    // A replayed hello against a fresh A with another code fails at the
    // confirmation, whatever B answers.
    let a4 = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (a4, _) = a4.receive_hello(&run1.hello).unwrap();
    assert!(a4.receive_confirm(&run1.confirm).is_err());
}

// ------------------------------------------------ SPAKE2 interoperability

/// The RNG the vectors' scalars come out of: curve25519-dalek's
/// `Scalar::random` reduces 64 bytes wide, so the scalar's own 32
/// little-endian bytes and 32 zeros give back exactly that scalar.
struct Fixed([u8; 64], usize);

impl spake2::rand_core::TryRng for Fixed {
    type Error = std::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        unreachable!()
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        unreachable!()
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        dst.copy_from_slice(&self.0[self.1..self.1 + dst.len()]);
        self.1 += dst.len();
        Ok(())
    }
}

impl spake2::rand_core::TryCryptoRng for Fixed {}

fn fixed(le: &str) -> Fixed {
    let mut b = [0u8; 64];
    b[..32].copy_from_slice(&gruntas_core::e2e::unhex(le).unwrap());
    Fixed(b, 0)
}

/// python-spake2's asymmetric vector (password "password", idA "idA",
/// idB "idB"), which magic-wormhole's own implementation produces and the
/// spake2 crate reproduces in its private test: here through the public
/// API gruntas calls, so a change to the crate that broke interop fails here.
/// The scalars are the vector's decimal ones, as 32 little-endian bytes.
#[test]
fn d2_spake2_matches_the_magic_wormhole_vectors() {
    use spake2::{Ed25519Group, Identity, Password, Spake2};
    let pw = Password::new(b"password");
    let (id_a, id_b) = (Identity::new(b"idA"), Identity::new(b"idB"));
    let (sa, msg_a) = Spake2::<Ed25519Group>::start_a_with_rng(
        &pw,
        &id_a,
        &id_b,
        fixed("25184061a70b1142f1a9f043a52cf7033dc308b5a0a32e42b003ecd59c2ac605"),
    );
    let (sb, msg_b) = Spake2::<Ed25519Group>::start_b_with_rng(
        &pw,
        &id_a,
        &id_b,
        fixed("9fb5e845084e0cbe27ac8b4d3af139b33f3f8a047d4234e2d45d33c5cd367b0f"),
    );
    let hex = gruntas_core::e2e::hex;
    assert_eq!(
        hex(&msg_a),
        "416fc960df73c9cf8ed7198b0c9534e2e96a5984bfc5edc023fd24dacf371f2af9"
    );
    assert_eq!(
        hex(&msg_b),
        "42354e97b88406922b1df4bea1d7870f17aed3dba7c720b313edae315b00959309"
    );
    let ka = sa.finish(&msg_b).unwrap();
    let kb = sb.finish(&msg_a).unwrap();
    assert_eq!(ka, kb);
    assert_eq!(
        hex(&ka),
        "712295de7219c675ddd31942184aa26e0a957cf216bc230d165b215047b520c1"
    );
}

// ------------------------------------------------------------- hardening

/// A user id past `MAX_USER_ID` is refused with an error on both sides,
/// never a panic, whatever a registry hands B.
#[test]
fn d2_an_overlong_user_id_is_an_error_not_a_panic() {
    let s = sides();
    for n in [65, 65_504, 65_535, 70_000] {
        let long = "u".repeat(n);
        assert!(
            PairA::new(PeerKind::SamePersonDevice, long.clone(), s.a_device).is_err(),
            "{n}"
        );
        assert!(
            PairB::start(
                Binding {
                    user_id: long,
                    ..binding(&s)
                },
                PairingCode::generate(),
                s.b.clone()
            )
            .is_err(),
            "{n}"
        );
    }
    assert!(PairA::new(PeerKind::SamePersonDevice, "", s.a_device).is_err());
    assert!(PairA::new(PeerKind::SamePersonDevice, "u".repeat(64), s.a_device).is_ok());
}

/// B's code is consumed by `start`: once moved in, the caller holds nothing
/// to start again with (`PairingCode` is not `Clone`; the doc test on it
/// shows `clone` does not compile). A second pairing needs a new code, and
/// a new parse of the same string is the caller's rule to refuse, as
/// `PairB::start`'s doc says.
#[test]
fn d2_bs_code_is_consumed_by_start() {
    type Start =
        fn(Binding, PairingCode, NewDevice) -> Result<(PairB, Vec<u8>), gruntas_core::e2e::Error>;
    let _by_value: Start = PairB::start;
    let s = sides();
    let code = PairingCode::generate();
    let (_b, _hello) = PairB::start(binding(&s), code, s.b.clone()).unwrap();
    // `code` is moved: using it here would not compile.
}

// ---------------------------------------------------- v2: a browser (BC02)

fn browser_sides() -> Sides {
    let mut s = sides();
    s.b.kind = Kind::Browser;
    s.b.name = "Firefox on Linux".into();
    s
}

fn browser_binding(s: &Sides) -> Binding {
    Binding {
        b_kind: Kind::Browser,
        ..binding(s)
    }
}

/// B's hello, A's SPAKE2 message and B's confirmation for `s`, B waiting.
fn browser_to_confirm(s: &Sides) -> (PairA, Vec<u8>) {
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (_, hello) = PairB::start(browser_binding(s), typed(&a), s.b.clone()).unwrap();
    (a, hello)
}

#[test]
fn bc02_a_browser_pairs_by_v2_and_a_machine_by_v1() {
    let s = browser_sides();
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = PairB::start(browser_binding(&s), typed(&a), s.b.clone()).unwrap();
    assert_eq!(
        &hello[..3],
        &[2, 1, 3],
        "version 2, hello, the browser kind"
    );
    let (a, spake) = a.receive_hello(&hello).unwrap();
    assert_eq!(&spake[..2], &[2, 2]);
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    assert_eq!(&confirm[..2], &[2, 3]);
    let confirmed = a.receive_confirm(&confirm).unwrap();
    assert_eq!(
        confirmed.device(),
        &s.b,
        "A shows exactly what B's MAC covered, its kind included"
    );
    assert_eq!(confirmed.device().kind, Kind::Browser);
    assert_eq!(confirmed.binding().b_kind, Kind::Browser);
    let (a, reply) = confirmed.approve(PAYLOAD).unwrap();
    assert_eq!(&reply[..2], &[2, 4]);
    let received = b.receive_reply(&reply).unwrap();
    assert_eq!(received.payload(), PAYLOAD);
    let (_, ack) = received.acknowledge();
    assert_eq!(&ack[..2], &[2, 5]);
    assert_eq!(a.receive_ack(&ack).unwrap().device().kind, Kind::Browser);
    // A machine's messages are v1, byte for byte as before.
    let (run, paired, _) = full_run(&sides());
    assert_eq!(&run.hello[..2], &[1, 1]);
    assert_eq!(paired.device().kind, Kind::Device);
}

/// A registry that turns a machine's hello into a browser's, or the reverse,
/// is not followed through: the pairing fails before A is asked anything.
#[test]
fn bc02_a_kind_changed_in_transit_fails_pairing() {
    // A browser's hello made a machine's: A answers as for a machine (v1),
    // which B, a browser, refuses.
    let s = browser_sides();
    let (a, hello) = browser_to_confirm(&s);
    let as_machine = [&[1u8, 1][..], &hello[3..]].concat();
    let (_, spake) = a.receive_hello(&as_machine).unwrap();
    let b = PairB::start(browser_binding(&s), PairingCode::generate(), s.b.clone())
        .unwrap()
        .0;
    assert!(b.receive_spake(&spake).is_err());

    // A machine's hello made a browser's: A answers as for a browser (v2),
    // which B, a machine, refuses.
    let m = sides();
    let a = PairA::new(PeerKind::SamePersonDevice, USER, m.a_device).unwrap();
    let (b, hello) = PairB::start(binding(&m), typed(&a), m.b.clone()).unwrap();
    let as_browser = [&[2u8, 1, 3][..], &hello[2..]].concat();
    let (_, spake) = a.receive_hello(&as_browser).unwrap();
    assert!(b.receive_spake(&spake).is_err());

    // Every version byte rewritten to match the lie: the keys still differ,
    // so B's confirmation does not check at A.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, m.a_device).unwrap();
    let (b, hello) = PairB::start(binding(&m), typed(&a), m.b.clone()).unwrap();
    let (a, spake) = a
        .receive_hello(&[&[2u8, 1, 3][..], &hello[2..]].concat())
        .unwrap();
    // A machine's SPAKE2 message: v1, and without a browser's last byte.
    let mut spake = spake[..spake.len() - 1].to_vec();
    spake[0] = 1;
    let (_, mut confirm) = b.receive_spake(&spake).unwrap();
    confirm[0] = 2;
    assert!(a.receive_confirm(&confirm).is_err());
}

#[test]
fn bc02_a_v2_hello_for_anything_but_a_browser_is_refused() {
    let s = browser_sides();
    for kind in [0u8, 1, 2, 4, 255] {
        let (a, hello) = browser_to_confirm(&s);
        let mut bad = hello.clone();
        bad[2] = kind;
        assert!(a.receive_hello(&bad).is_err(), "kind {kind}");
    }
}

#[test]
fn bc02_b_starts_only_as_the_kind_it_binds() {
    let s = browser_sides();
    // The binding says machine, the device says browser.
    assert!(PairB::start(binding(&s), PairingCode::generate(), s.b.clone()).is_err());
    // A recovery device never pairs.
    let kit = NewDevice {
        kind: Kind::Recovery,
        ..s.b.clone()
    };
    assert!(
        PairB::start(
            Binding {
                b_kind: Kind::Recovery,
                ..binding(&s)
            },
            PairingCode::generate(),
            kit
        )
        .is_err()
    );
}

/// B06 (onboarding spec D9): a browser's pairing carries its approval key's
/// fingerprint under B's MAC, and A reads it only from a pairing that
/// completed; one added, stripped or changed in transit fails at A, a
/// machine carries none, and a pairing without one reads as before. B
/// carries it only to an A whose SPAKE2 message says it reads one: an
/// older A pairs the browser without it.
#[test]
fn b06_a_browsers_pairing_carries_its_approval_key() {
    let fp = [0x5Au8; 16];
    let s = browser_sides();
    let start = |a: &PairA| {
        PairB::start_with_approval(browser_binding(&s), typed(a), s.b.clone(), fp).unwrap()
    };
    // Carried: A reads it once B acked, and the confirmation is 16 bytes longer.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = start(&a);
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    let (a, reply) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    let (_, ack) = b.receive_reply(&reply).unwrap().acknowledge();
    assert_eq!(
        a.receive_ack(&ack).unwrap().approval().as_deref(),
        Some("5a".repeat(16).as_str())
    );

    // Without one, a browser's pairing reads as before, and carries none.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = PairB::start(browser_binding(&s), typed(&a), s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, plain) = b.receive_spake(&spake).unwrap();
    let (a, reply) = a.receive_confirm(&plain).unwrap().approve(PAYLOAD).unwrap();
    let (_, ack) = b.receive_reply(&reply).unwrap().acknowledge();
    assert_eq!(a.receive_ack(&ack).unwrap().approval(), None);
    assert_eq!(confirm.len(), plain.len() + 16);

    // A machine on a CLI from before B06 ends its SPAKE2 message without the
    // byte that says it reads a key: B carries none, and they pair as before.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = start(&a);
    let (a, spake) = a.receive_hello(&hello).unwrap();
    assert_eq!(spake.len(), 2 + 33 + 1, "A says it reads a key");
    let older = &spake[..spake.len() - 1];
    let (b, unpinned) = b.receive_spake(older).unwrap();
    assert_eq!(
        unpinned.len(),
        plain.len(),
        "no key for an A that reads none"
    );
    let (a, reply) = a
        .receive_confirm(&unpinned)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    let (_, ack) = b.receive_reply(&reply).unwrap().acknowledge();
    assert_eq!(
        a.receive_ack(&ack).unwrap().approval(),
        None,
        "paired, nothing to pin"
    );
    // Any other trailing byte is refused, and a machine's SPAKE2 message has none.
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = start(&a);
    let (_, spake) = a.receive_hello(&hello).unwrap();
    assert!(
        b.receive_spake(&[&spake[..spake.len() - 1], &[2u8][..]].concat())
            .is_err()
    );
    let m = sides();
    let a = PairA::new(PeerKind::SamePersonDevice, USER, m.a_device).unwrap();
    let (b, hello) = PairB::start(binding(&m), typed(&a), m.b.clone()).unwrap();
    let (_, spake) = a.receive_hello(&hello).unwrap();
    assert_eq!(
        spake.len(),
        2 + 33,
        "a machine's SPAKE2 message is unchanged"
    );
    assert!(
        b.receive_spake(&[&spake[..], &[1u8][..]].concat()).is_err(),
        "v1 takes no marker"
    );

    // Changed, stripped or added by the registry: B's MAC fails at A.
    let at = confirm.len() - 32 - 16;
    let changed = |c: &[u8]| flip(c, at);
    let stripped = |c: &[u8]| [&c[..at], &c[at + 16..]].concat();
    for (what, tamper) in [
        ("changed", &changed as &dyn Fn(&[u8]) -> Vec<u8>),
        ("stripped", &stripped),
    ] {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
        let (b, hello) = start(&a);
        let (a, spake) = a.receive_hello(&hello).unwrap();
        let (_, confirm) = b.receive_spake(&spake).unwrap();
        assert!(a.receive_confirm(&tamper(&confirm)).is_err(), "{what}");
    }
    let a = PairA::new(PeerKind::SamePersonDevice, USER, s.a_device).unwrap();
    let (b, hello) = PairB::start(browser_binding(&s), typed(&a), s.b.clone()).unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (_, confirm) = b.receive_spake(&spake).unwrap();
    let at = confirm.len() - 32;
    assert!(
        a.receive_confirm(&[&confirm[..at], &fp[..], &confirm[at..]].concat())
            .is_err(),
        "added"
    );

    // A machine carries none: refused at B, and 16 more bytes refused at A.
    let m = sides();
    assert!(
        PairB::start_with_approval(binding(&m), PairingCode::generate(), m.b.clone(), fp).is_err()
    );
    let (a, _, confirm) = to_confirm(&m);
    let at = confirm.len() - 32;
    assert!(
        a.receive_confirm(&[&confirm[..at], &fp[..], &confirm[at..]].concat())
            .is_err(),
        "a machine's confirmation with a key"
    );
}

// ------------------------------------------------- kind 2, a workspace invite

const ADMIN: &str = "usr_admin";
const DANA: &str = "usr_dana";
const WS: &str = "ws_acme";

fn member(root: [u8; 32]) -> gruntas_core::pairing::Member {
    gruntas_core::pairing::Member {
        workspace: WS.into(),
        invitee: DANA.into(),
        root,
    }
}

fn member_binding(s: &Sides) -> Binding {
    Binding {
        kind: PeerKind::WorkspaceMember,
        user_id: ADMIN.into(),
        a_device: s.a_device,
        b_device: s.b.id(),
        b_kind: Kind::Device,
    }
}

/// The admin's side to B's confirmation and B's to the reply, with B
/// claiming `claimed` as its root in the hello and binding `bound`.
fn invite_run(
    s: &Sides,
    bound: gruntas_core::pairing::Member,
    tamper_root: Option<[u8; 32]>,
) -> Result<(Paired, Vec<u8>), ()> {
    let a = PairA::invite(WS, ADMIN, DANA, s.a_device).unwrap();
    let (b, mut hello) =
        PairB::join_workspace(member_binding(s), bound, typed(&a), s.b.clone()).unwrap();
    if let Some(r) = tamper_root {
        hello[18..50].copy_from_slice(&r);
    }
    let (a, spake) = a.receive_hello(&hello).map_err(|_| ())?;
    let (b, confirm) = b.receive_spake(&spake).map_err(|_| ())?;
    let a = a.receive_confirm(&confirm).map_err(|_| ())?;
    let (a, reply) = a.approve(PAYLOAD).map_err(|_| ())?;
    let received = b.receive_reply(&reply).map_err(|_| ())?;
    assert_eq!(received.member().unwrap().workspace, WS);
    let (payload, ack) = received.acknowledge();
    Ok((a.receive_ack(&ack).map_err(|_| ())?, payload.to_vec()))
}

#[test]
fn cl02_a_workspace_invite_binds_the_workspace_both_people_and_the_joiners_root() {
    let s = sides();
    let (paired, payload) = invite_run(&s, member([7; 32]), None).unwrap();
    assert_eq!(payload, PAYLOAD);
    assert_eq!(paired.binding().kind, PeerKind::WorkspaceMember);
    assert_eq!(
        paired.member(),
        Some(&member([7; 32])),
        "A learns the root B's MAC covered"
    );
}

#[test]
fn cl02_a_root_swapped_in_the_hello_fails() {
    // A registry that serves the admin another device list holding B's
    // keys must also change the root the hello names: the keys then differ.
    let s = sides();
    assert!(invite_run(&s, member([7; 32]), Some([8; 32])).is_err());
}

#[test]
fn cl02_another_workspace_or_invitee_fails() {
    let s = sides();
    for other in [
        gruntas_core::pairing::Member {
            workspace: "ws_other".into(),
            invitee: DANA.into(),
            root: [7; 32],
        },
        gruntas_core::pairing::Member {
            workspace: WS.into(),
            invitee: "usr_eve".into(),
            root: [7; 32],
        },
    ] {
        assert!(invite_run(&s, other, None).is_err());
    }
}

#[test]
fn cl02_a_device_pairing_and_a_workspace_invite_never_cross() {
    let s = sides();
    // B joins a workspace against a device pairing's code, and the reverse.
    let a = PairA::new(PeerKind::SamePersonDevice, ADMIN, s.a_device).unwrap();
    let (_, hello) =
        PairB::join_workspace(member_binding(&s), member([7; 32]), typed(&a), s.b.clone()).unwrap();
    assert!(
        a.receive_hello(&hello).is_err(),
        "a kind 2 hello is longer than kind 1's"
    );
    let a = PairA::invite(WS, ADMIN, DANA, s.a_device).unwrap();
    let (_, hello) = PairB::start(binding(&s), typed(&a), s.b.clone()).unwrap();
    assert!(a.receive_hello(&hello).is_err());
    assert!(
        PairA::new(PeerKind::WorkspaceMember, ADMIN, s.a_device).is_err(),
        "kind 2 opens by PairA::invite"
    );
}

/// B08 (the onboarding-link spec, D12): a first-ever machine pairs the
/// browser that signed it in under its own link's code. That browser's
/// pairing carries its approval key as any browser's does; a machine's
/// hello is refused, and a wrong code fails at the confirmation.
#[test]
fn b08_a_first_browser_pairs_under_the_links_code_and_only_a_browser_does() {
    let fp = [0x3Cu8; 16];
    let s = browser_sides();
    let link_code = PairingCode::generate().to_string();
    let a =
        PairA::first_browser(USER, s.a_device, PairingCode::parse(&link_code).unwrap()).unwrap();
    let (b, hello) = PairB::start_with_approval(
        browser_binding(&s),
        PairingCode::parse(&link_code).unwrap(),
        s.b.clone(),
        fp,
    )
    .unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (b, confirm) = b.receive_spake(&spake).unwrap();
    let (a, reply) = a
        .receive_confirm(&confirm)
        .unwrap()
        .approve(PAYLOAD)
        .unwrap();
    let (_, ack) = b.receive_reply(&reply).unwrap().acknowledge();
    assert_eq!(
        a.receive_ack(&ack).unwrap().approval().as_deref(),
        Some("3c".repeat(16).as_str())
    );

    // A machine's hello, under the right code: refused.
    let m = sides();
    let a =
        PairA::first_browser(USER, m.a_device, PairingCode::parse(&link_code).unwrap()).unwrap();
    let (_, hello) = PairB::start(
        binding(&m),
        PairingCode::parse(&link_code).unwrap(),
        m.b.clone(),
    )
    .unwrap();
    assert!(
        a.receive_hello(&hello).is_err(),
        "a machine is never added by a first browser's pairing"
    );

    // Another code (a browser that never read the link): fails at A.
    let a =
        PairA::first_browser(USER, s.a_device, PairingCode::parse(&link_code).unwrap()).unwrap();
    let (b, hello) = PairB::start_with_approval(
        browser_binding(&s),
        PairingCode::generate(),
        s.b.clone(),
        fp,
    )
    .unwrap();
    let (a, spake) = a.receive_hello(&hello).unwrap();
    let (_, confirm) = b.receive_spake(&spake).unwrap();
    assert!(a.receive_confirm(&confirm).is_err());
}
