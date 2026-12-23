//! The logins answer (the login copy spec, R-LOGIN-6, R-LOGIN-8, R-LOGIN-9;
//! docs/security/crypto.md → Login copy): a fixed vector a reader in
//! another language is held to, and each way an answer must be refused —
//! a wrong signer, a signer not on the list or removed from it, a browser
//! signer, a wrong recipient, another command id — each by its own test.
//!
//! The logins here are placeholders that match no vendor's token prefix.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
use gruntas_core::e2e::{DeviceKey, SigningKey, hex, unhex};
use gruntas_core::host_command::{self, HostAnswer, HostCommand};
use gruntas_core::logins::{
    Answer, Entry, Kind, LABEL_LOGINS_V1, LABEL_LOGINS_V1_KEY, Login, MAX_SEALED, Reason, open,
    seal,
};
use gruntas_core::remote::Remote;
use gruntas_core::user_key::{UserKey, UserKeys};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const TIME: u64 = 1_790_000_000;
/// The `logins` command the vector answers.
const ID: &str = "0190f3c2-0000-4000-8000-00000000c0de";
const CLAUDE_LOGIN: &[u8] = b"placeholder-claude-login-0001";
const CODEX_LOGIN: &[u8] = b"{\"placeholder\":\"codex-login-0001\"}";

/// The holder: X25519 secret 0x11…, Ed25519 seed 0x22….
fn holder() -> (DeviceKey, SigningKey) {
    (
        DeviceKey::from_secret(&[0x11; 32]).unwrap(),
        SigningKey::from_secret(&[0x22; 32]).unwrap(),
    )
}

/// The target, which asked: X25519 secret 0x33…, Ed25519 seed 0x44….
fn target() -> (DeviceKey, SigningKey) {
    (
        DeviceKey::from_secret(&[0x33; 32]).unwrap(),
        SigningKey::from_secret(&[0x44; 32]).unwrap(),
    )
}

/// Another device: X25519 secret 0x55…, Ed25519 seed 0x66….
fn other() -> (DeviceKey, SigningKey) {
    (
        DeviceKey::from_secret(&[0x55; 32]).unwrap(),
        SigningKey::from_secret(&[0x66; 32]).unwrap(),
    )
}

fn subject(kind: DeviceKind, name: &str, keys: &(DeviceKey, SigningKey)) -> Subject {
    Subject {
        kind,
        name: name.into(),
        os: if kind == DeviceKind::Device {
            "Linux".into()
        } else {
            String::new()
        },
        device: keys.0.public(),
        signing: keys.1.public(),
    }
}

/// A list `first` started, with `second` on it as `kind`, and the user key
/// it is at.
fn list(
    first: (&str, &(DeviceKey, SigningKey)),
    second: (&str, &(DeviceKey, SigningKey)),
    kind: DeviceKind,
) -> (Chain, UserKey) {
    let (chain, started) = Chain::start(
        subject(DeviceKind::Device, first.0, first.1),
        &first.1.1,
        None,
        TIME,
    )
    .unwrap();
    let chain = chain
        .batch(
            &started.newest,
            vec![Change::Add(subject(kind, second.0, second.1))],
            first.1.0.id(),
            &first.1.1,
            TIME,
        )
        .unwrap()
        .0;
    (chain, started.newest)
}

/// The target's list: itself, with the holder on it as `kind`.
fn chain_with_holder(kind: DeviceKind) -> Chain {
    list(("x86", &target()), ("arch", &holder()), kind).0
}

/// The holder's own list: itself, with the target on it as `kind`.
fn holders_chain(kind: DeviceKind) -> Chain {
    list(("arch", &holder()), ("x86", &target()), kind).0
}

fn answer() -> Answer {
    Answer {
        entries: vec![
            Entry::Login {
                account: "claude:work".into(),
                kind: Kind::Claude,
                login: Login::new(CLAUDE_LOGIN.to_vec()),
            },
            Entry::NotShared {
                account: "claude:trip".into(),
                reason: Reason::NotShared,
            },
            Entry::Login {
                account: "codex:team".into(),
                kind: Kind::Codex,
                login: Login::new(CODEX_LOGIN.to_vec()),
            },
            Entry::NotShared {
                account: "codex".into(),
                reason: Reason::NotFile,
            },
        ],
    }
}

/// The answer as it opens: in account-name order.
fn opened() -> Answer {
    let mut a = answer();
    a.entries.sort_by(|x, y| x.account().cmp(y.account()));
    a
}

fn fresh() -> Vec<u8> {
    let h = holder();
    seal(
        &answer(),
        ID,
        (h.0.id(), &h.1),
        &target().0.id(),
        &holders_chain(DeviceKind::Device),
    )
    .unwrap()
}

/// A record `seal` made once, with the keys above: HPKE's ephemeral, the
/// content key and the nonce are random, so the bytes are fixed here.
const VECTOR: &str = include_str!("fixtures/logins_answer.hex");

fn vector() -> Vec<u8> {
    unhex(VECTOR.trim()).unwrap()
}

#[test]
fn lc02_the_labels_are_fixed() {
    assert_eq!(LABEL_LOGINS_V1, b"gruntas/logins/v1");
    assert_eq!(LABEL_LOGINS_V1_KEY, b"gruntas/logins/v1-key");
}

#[test]
fn lc02_the_vector_opens_to_its_answer_for_the_machine_that_asked() {
    let got = open(
        &vector(),
        ID,
        &target().0,
        &holder().0.id(),
        &chain_with_holder(DeviceKind::Device),
    )
    .unwrap();
    assert_eq!(got, opened());
    // The command's id is lower case on the wire, however it is written here.
    assert_eq!(
        open(
            &vector(),
            &ID.to_uppercase(),
            &target().0,
            &holder().0.id(),
            &chain_with_holder(DeviceKind::Device)
        )
        .unwrap(),
        opened()
    );
    // One recipient, the target: `version | suite | count = 1 | its device id`.
    let v = vector();
    assert_eq!(
        (&v[..4], &v[4..20]),
        (&[1u8, 1, 0, 1][..], &target().0.id().0[..])
    );
}

#[test]
fn lc02_a_wrong_signer_is_refused() {
    // The registry's forgery: sealed to the target, which needs only its
    // public key, under the holder's id, but signed by a key of its own.
    let h = holder();
    let forged = seal(
        &answer(),
        ID,
        (h.0.id(), &SigningKey::generate()),
        &target().0.id(),
        &holders_chain(DeviceKind::Device),
    )
    .unwrap();
    assert!(
        open(
            &forged,
            ID,
            &target().0,
            &h.0.id(),
            &chain_with_holder(DeviceKind::Device)
        )
        .is_err()
    );
    // Another of the person's machines answering in the holder's place: a
    // good signature, but not the machine asked.
    let o = other();
    let t = target();
    let (chain, user) = list(("x86", &t), ("arch", &h), DeviceKind::Device);
    let chain = chain
        .batch(
            &user,
            vec![Change::Add(subject(DeviceKind::Device, "mini", &o))],
            t.0.id(),
            &t.1,
            TIME,
        )
        .unwrap()
        .0;
    let theirs = seal(&answer(), ID, (o.0.id(), &o.1), &t.0.id(), &chain).unwrap();
    assert!(
        open(&theirs, ID, &t.0, &o.0.id(), &chain).is_ok(),
        "it opens as the other machine's own answer"
    );
    assert!(
        open(&theirs, ID, &t.0, &h.0.id(), &chain).is_err(),
        "and never as the holder's"
    );
}

#[test]
fn lc02_a_signer_not_on_the_list_or_removed_from_it_is_refused() {
    let t = target();
    let (alone, _) =
        Chain::start(subject(DeviceKind::Device, "x86", &t), &t.1, None, TIME).unwrap();
    assert!(
        open(&vector(), ID, &t.0, &holder().0.id(), &alone).is_err(),
        "never on the list"
    );
    let (listed, user) = list(("x86", &t), ("arch", &holder()), DeviceKind::Device);
    let removed = listed
        .batch(
            &user,
            vec![Change::Remove(subject(
                DeviceKind::Device,
                "arch",
                &holder(),
            ))],
            t.0.id(),
            &t.1,
            TIME,
        )
        .unwrap()
        .0;
    assert!(removed.removed(holder().0.id()));
    assert!(
        open(&vector(), ID, &t.0, &holder().0.id(), &removed).is_err(),
        "removed from it"
    );
}

#[test]
fn lc02_a_browser_signer_is_refused() {
    assert!(
        open(
            &vector(),
            ID,
            &target().0,
            &holder().0.id(),
            &chain_with_holder(DeviceKind::Browser)
        )
        .is_err()
    );
}

#[test]
fn lc02_a_wrong_recipient_is_refused() {
    let chain = chain_with_holder(DeviceKind::Device);
    // Another device's key does not open the target's record.
    assert!(open(&vector(), ID, &other().0, &holder().0.id(), &chain).is_err());
    assert!(
        open(&vector(), ID, &holder().0, &holder().0.id(), &chain).is_err(),
        "not even the holder's own"
    );
    // A record sealed to two devices is refused by each, though each has a
    // slot and the body is one `open` takes: the same body to the target
    // alone opens, so the count of recipients is what refuses it.
    let h = holder();
    let body = body_of(0, &[]);
    assert_eq!(
        open(
            &signed(&body, &[target().0.public()]),
            ID,
            &target().0,
            &h.0.id(),
            &chain
        )
        .unwrap(),
        Answer::default()
    );
    for to in [
        [target().0.public(), other().0.public()],
        [other().0.public(), target().0.public()],
    ] {
        let two = signed(&body, &to);
        assert!(open(&two, ID, &target().0, &h.0.id(), &chain).is_err());
        assert!(open(&two, ID, &other().0, &h.0.id(), &chain).is_err());
    }
}

/// `body`, signed by the holder and sealed to `to` as `seal` does it,
/// whatever it holds: what a holder that is the person's own machine, and
/// no longer theirs to trust, can send.
fn signed(body: &[u8], to: &[gruntas_core::e2e::DevicePublic]) -> Vec<u8> {
    let h = holder();
    gruntas_core::e2e::seal_to_devices(
        LABEL_LOGINS_V1,
        LABEL_LOGINS_V1_KEY,
        &h.0.id(),
        &h.1,
        to,
        body,
    )
    .unwrap()
}

/// A body for the command `ID` that says it has `count` entries, and has `entries`.
fn body_of(count: u16, entries: &[u8]) -> Vec<u8> {
    [
        &[1u8, ID.len() as u8][..],
        ID.as_bytes(),
        &count.to_be_bytes(),
        entries,
    ]
    .concat()
}

/// A login entry's bytes, its length as `len` says it.
fn login_entry(account: &[u8], kind: u8, len: u32, login: &[u8]) -> Vec<u8> {
    [
        &[1u8, account.len() as u8][..],
        account,
        &[kind],
        &len.to_be_bytes(),
        login,
    ]
    .concat()
}

/// A not-shared entry's bytes.
fn named_entry(account: &[u8], reason: u8) -> Vec<u8> {
    [&[2u8, account.len() as u8][..], account, &[reason]].concat()
}

fn opens(body: &[u8]) -> Result<Answer, gruntas_core::e2e::Error> {
    open(
        &signed(body, &[target().0.public()]),
        ID,
        &target().0,
        &holder().0.id(),
        &chain_with_holder(DeviceKind::Device),
    )
}

/// R-LOGIN-9: a record the holder signed for this machine and this command
/// is still read strictly: a body that is not the layout to the byte is
/// refused whole.
#[test]
fn lc02_a_signed_body_that_is_not_the_layout_is_refused() {
    let work = login_entry(b"claude:work", 1, 3, b"abc");
    let codex = named_entry(b"codex", 2);
    let good = body_of(2, &[&work[..], &codex].concat());
    assert_eq!(
        opens(&good).unwrap().entries,
        [
            Entry::Login {
                account: "claude:work".into(),
                kind: Kind::Claude,
                login: Login::new(b"abc".to_vec())
            },
            Entry::NotShared {
                account: "codex".into(),
                reason: Reason::NotFile
            }
        ],
        "the hand-built body is the layout"
    );
    // Cut anywhere, an entry among it: every shorter body is refused.
    for n in 0..good.len() {
        assert!(opens(&good[..n]).is_err(), "cut to {n} bytes");
    }
    let version = |v: u8| [&[v][..], &good[1..]].concat();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("version 0", version(0)),
        ("version 2", version(2)),
        (
            "more entries counted than are there",
            body_of(3, &[&work[..], &codex].concat()),
        ),
        (
            "fewer entries counted than are there",
            body_of(1, &[&work[..], &codex].concat()),
        ),
        ("no entry counted, one there", body_of(0, &codex)),
        ("one trailing byte", [&good[..], &[0]].concat()),
        (
            "an unknown tag",
            body_of(1, &[&[3u8, 5][..], b"codex", &[1]].concat()),
        ),
        (
            "tag 0",
            body_of(1, &[&[0u8, 5][..], b"codex", &[1]].concat()),
        ),
        ("kind 0", body_of(1, &login_entry(b"claude", 0, 3, b"abc"))),
        ("kind 3", body_of(1, &login_entry(b"claude", 3, 3, b"abc"))),
        ("reason 0", body_of(1, &named_entry(b"codex", 0))),
        ("reason 5", body_of(1, &named_entry(b"codex", 5))),
        (
            "a login of no bytes",
            body_of(1, &login_entry(b"claude", 1, 0, b"")),
        ),
        (
            "a login said to be longer than the body",
            body_of(1, &login_entry(b"claude", 1, 4, b"abc")),
        ),
        (
            "a login said to be 4 GiB",
            body_of(1, &login_entry(b"claude", 1, 0xFFFF_FFFF, b"abc")),
        ),
        (
            "a login shorter than its bytes",
            body_of(1, &login_entry(b"claude", 1, 2, b"abc")),
        ),
        (
            "an account named twice",
            body_of(
                2,
                &[named_entry(b"codex", 1), named_entry(b"codex", 2)].concat(),
            ),
        ),
        (
            "an account named twice, once with a login",
            body_of(
                2,
                &[
                    login_entry(b"codex", 2, 3, b"abc"),
                    named_entry(b"codex", 2),
                ]
                .concat(),
            ),
        ),
        (
            "accounts out of order",
            body_of(2, &[&codex[..], &work].concat()),
        ),
        ("a name of no bytes", body_of(1, &named_entry(b"", 1))),
        (
            "a name that is not UTF-8",
            body_of(1, &named_entry(&[b'c', 0xff, 0xfe], 1)),
        ),
    ];
    for (what, body) in cases {
        assert!(opens(&body).is_err(), "{what}");
    }
    // Another command's id, signed and sealed as well as any.
    let other_id = [
        &[1u8, ID.len() as u8][..],
        ID.replace("c0de", "c0df").as_bytes(),
        &[0, 0],
    ]
    .concat();
    assert!(opens(&other_id).is_err());
    assert!(opens(&[1, 0, 0, 0]).is_err(), "no command id");
}

/// The target makes an account's directory from its name, so a name
/// `providers add` would refuse is refused here: from a holder
/// whose signature is good, and by a holder before it seals.
#[test]
fn lc02_an_account_name_that_could_not_name_an_account_is_refused() {
    let h = holder();
    let names: [&[u8]; 12] = [
        b"codex:../../x",
        b"../x",
        b"a/b",
        b"a\\b",
        b"claude work",
        b"claude\twork",
        b"claude\nwork",
        b".",
        b"..",
        b"claude:\xe2\x80\xaework",
        b"claude\xc2\xa0work",
        b"/etc/x",
    ];
    for name in names {
        let shown = String::from_utf8_lossy(name).escape_debug().to_string();
        assert!(
            opens(&body_of(1, &login_entry(name, 2, 3, b"abc"))).is_err(),
            "a login for {shown}"
        );
        assert!(
            opens(&body_of(1, &named_entry(name, 1))).is_err(),
            "{shown} named"
        );
        let account = String::from_utf8(name.to_vec()).unwrap();
        assert!(!gruntas_core::logins::account_fits(&account), "{shown}");
        let asked = Answer {
            entries: vec![Entry::Login {
                account: account.clone(),
                kind: Kind::Codex,
                login: Login::new(b"abc".to_vec()),
            }],
        };
        assert!(
            seal(
                &asked,
                ID,
                (h.0.id(), &h.1),
                &target().0.id(),
                &holders_chain(DeviceKind::Device)
            )
            .is_err(),
            "sealing {shown}"
        );
        // Nor does a `logins` command carry one.
        let Err(HostAnswer::Refused { code, .. }) = host_command::admit(
            serde_json::json!({ "type": "logins", "have": [account] }),
            &other().0.id(),
            None,
        ) else {
            panic!("{shown} was taken")
        };
        assert_eq!(code, "bad_command");
    }
    // The names `providers add` makes are all taken.
    for name in [
        "claude",
        "codex",
        "claude:work",
        "codex:team-2",
        "claude:elvinas.herder_2",
        "kimi",
        "claude:..x",
    ] {
        assert!(gruntas_core::logins::account_fits(name), "{name}");
        assert!(
            opens(&body_of(1, &named_entry(name.as_bytes(), 1))).is_ok(),
            "{name}"
        );
    }
}

#[test]
fn lc02_another_command_id_is_refused() {
    let chain = chain_with_holder(DeviceKind::Device);
    assert!(
        open(
            &vector(),
            "0190f3c2-0000-4000-8000-00000000c0df",
            &target().0,
            &holder().0.id(),
            &chain
        )
        .is_err()
    );
    assert!(open(&vector(), "", &target().0, &holder().0.id(), &chain).is_err());
}

#[test]
fn lc02_a_record_changed_in_transit_or_under_another_label_is_refused() {
    let chain = chain_with_holder(DeviceKind::Device);
    let record = vector();
    for at in [0, 1, 3, 4, 30, 70, 110, record.len() - 70, record.len() - 1] {
        let mut changed = record.clone();
        changed[at] ^= 1;
        assert!(
            open(&changed, ID, &target().0, &holder().0.id(), &chain).is_err(),
            "byte {at}"
        );
    }
    assert!(
        open(
            &record[..record.len() - 1],
            ID,
            &target().0,
            &holder().0.id(),
            &chain
        )
        .is_err()
    );
    // The same construction under another record's labels is no logins answer.
    let h = holder();
    let presence = gruntas_core::e2e::seal_to_devices(
        gruntas_core::e2e::LABEL_TEAMMATE_PRESENCE_V1,
        gruntas_core::e2e::LABEL_TEAMMATE_PRESENCE_V1_KEY,
        &h.0.id(),
        &h.1,
        &[target().0.public()],
        b"\x01\x00\x00\x00",
    )
    .unwrap();
    assert!(open(&presence, ID, &target().0, &h.0.id(), &chain).is_err());
}

#[test]
fn lc02_a_holder_seals_only_to_an_active_machine_on_its_own_list() {
    let h = holder();
    let me = (h.0.id(), &h.1);
    let asker = target().0.id();
    // A browser, a device not on the list, a removed one, and itself.
    assert!(
        seal(
            &answer(),
            ID,
            me,
            &asker,
            &holders_chain(DeviceKind::Browser)
        )
        .is_err(),
        "a browser device"
    );
    let (alone, _) =
        Chain::start(subject(DeviceKind::Device, "arch", &h), &h.1, None, TIME).unwrap();
    assert!(
        seal(&answer(), ID, me, &asker, &alone).is_err(),
        "not on the list"
    );
    let (listed, user) = list(("arch", &h), ("x86", &target()), DeviceKind::Device);
    let removed = listed
        .batch(
            &user,
            vec![Change::Remove(subject(
                DeviceKind::Device,
                "x86",
                &target(),
            ))],
            h.0.id(),
            &h.1,
            TIME,
        )
        .unwrap()
        .0;
    assert!(
        seal(&answer(), ID, me, &asker, &removed).is_err(),
        "removed from it"
    );
    assert!(
        seal(
            &answer(),
            ID,
            me,
            &h.0.id(),
            &holders_chain(DeviceKind::Device)
        )
        .is_err(),
        "itself"
    );
    // The recipient's key is the list's: nothing the request says reaches `seal`.
    let twice = Answer {
        entries: vec![
            Entry::NotShared {
                account: "codex".into(),
                reason: Reason::NotFile,
            },
            Entry::NotShared {
                account: "codex".into(),
                reason: Reason::NotShared,
            },
        ],
    };
    assert!(
        seal(&twice, ID, me, &asker, &holders_chain(DeviceKind::Device)).is_err(),
        "an account named twice"
    );
}

#[test]
fn lc02_a_fresh_seal_round_trips_and_shows_no_login_or_name() {
    let record = fresh();
    assert_ne!(
        hex(&record),
        VECTOR.trim(),
        "a fresh ephemeral, content key and nonce each time"
    );
    assert_eq!(record.len(), vector().len());
    assert_eq!(
        open(
            &record,
            ID,
            &target().0,
            &holder().0.id(),
            &chain_with_holder(DeviceKind::Device)
        )
        .unwrap(),
        opened()
    );
    for clear in [
        CLAUDE_LOGIN,
        CODEX_LOGIN,
        b"claude:work",
        b"codex",
        ID.as_bytes(),
    ] {
        assert!(
            !record.windows(clear.len()).any(|w| w == clear),
            "nothing of the body is in the clear"
        );
    }
}

#[test]
fn lc02_logins_that_do_not_fit_are_named_too_large_in_name_order() {
    let h = holder();
    let big = |n: usize| Login::new(vec![b'x'; n]);
    let entries = vec![
        Entry::Login {
            account: "codex:c".into(),
            kind: Kind::Codex,
            login: big(12_000),
        },
        Entry::Login {
            account: "codex:a".into(),
            kind: Kind::Codex,
            login: big(12_000),
        },
        Entry::NotShared {
            account: "claude".into(),
            reason: Reason::NotShared,
        },
        Entry::Login {
            account: "codex:b".into(),
            kind: Kind::Codex,
            login: big(12_000),
        },
        Entry::Login {
            account: "codex:d".into(),
            kind: Kind::Codex,
            login: big(2_000),
        },
    ];
    let record = seal(
        &Answer { entries },
        ID,
        (h.0.id(), &h.1),
        &target().0.id(),
        &holders_chain(DeviceKind::Device),
    )
    .unwrap();
    assert!(record.len() <= MAX_SEALED);
    let got = open(
        &record,
        ID,
        &target().0,
        &h.0.id(),
        &chain_with_holder(DeviceKind::Device),
    )
    .unwrap();
    let shape: Vec<(&str, Option<Reason>)> = got
        .entries
        .iter()
        .map(|e| {
            (
                e.account(),
                match e {
                    Entry::NotShared { reason, .. } => Some(*reason),
                    Entry::Login { .. } => None,
                },
            )
        })
        .collect();
    // The third does not fit what the first two left; the smaller one after it does.
    assert_eq!(
        shape,
        [
            ("claude", Some(Reason::NotShared)),
            ("codex:a", None),
            ("codex:b", None),
            ("codex:c", Some(Reason::TooLarge)),
            ("codex:d", None)
        ]
    );

    // One login bigger than any answer is named, and never keeps the rest back.
    let entries = vec![
        Entry::Login {
            account: "codex:a".into(),
            kind: Kind::Codex,
            login: big(MAX_SEALED),
        },
        Entry::Login {
            account: "codex:b".into(),
            kind: Kind::Codex,
            login: big(100),
        },
    ];
    let record = seal(
        &Answer { entries },
        ID,
        (h.0.id(), &h.1),
        &target().0.id(),
        &holders_chain(DeviceKind::Device),
    )
    .unwrap();
    let got = open(
        &record,
        ID,
        &target().0,
        &h.0.id(),
        &chain_with_holder(DeviceKind::Device),
    )
    .unwrap();
    assert_eq!(
        got.entries[0],
        Entry::NotShared {
            account: "codex:a".into(),
            reason: Reason::TooLarge
        }
    );
    assert!(matches!(&got.entries[1], Entry::Login { account, .. } if account == "codex:b"));

    // The largest record is `MAX_SEALED` to the byte, and it opens.
    let overhead = 2 + 2 + 16 + 32 + 32 + 16 + 24 + 16 + 64;
    let fill = MAX_SEALED - overhead - (2 + ID.len() + 2) - (2 + 1 + 1 + 4);
    let exact = |n: usize| {
        seal(
            &Answer {
                entries: vec![Entry::Login {
                    account: "c".into(),
                    kind: Kind::Claude,
                    login: big(n),
                }],
            },
            ID,
            (h.0.id(), &h.1),
            &target().0.id(),
            &holders_chain(DeviceKind::Device),
        )
        .unwrap()
    };
    let record = exact(fill);
    assert_eq!(record.len(), MAX_SEALED);
    assert!(
        matches!(&open(&record, ID, &target().0, &h.0.id(), &chain_with_holder(DeviceKind::Device)).unwrap().entries[0], Entry::Login { login, .. } if login.len() == fill)
    );
    let over = open(
        &exact(fill + 1),
        ID,
        &target().0,
        &h.0.id(),
        &chain_with_holder(DeviceKind::Device),
    )
    .unwrap();
    assert_eq!(
        over.entries,
        [Entry::NotShared {
            account: "c".into(),
            reason: Reason::TooLarge
        }]
    );
}

/// The largest record rides a `logins` answer, in hex, within a command's
/// answer record.
#[test]
fn lc02_the_largest_record_fits_a_commands_answer_record() {
    let (h, t) = (holder(), target());
    let (chain, user) = list(("x86", &t), ("arch", &h), DeviceKind::Device);
    let keys = UserKeys::new(user, []).unwrap();
    let a = HostAnswer::Logins {
        sealed: hex(&vec![0xab; MAX_SEALED]),
    };
    let (answer, record) = host_command::seal_answer_or_record(
        &a,
        ID,
        &h.0.id(),
        &t.0.id(),
        &keys,
        chain.generation(),
    )
    .unwrap();
    let record = record.expect("too big for the 4 KB an answer is");
    assert!(record.len() <= host_command::MAX_RECORD);
    assert_eq!(
        host_command::open_answer(&answer, ID, &h.0.id(), &t.0.id(), &keys, &chain).unwrap(),
        HostAnswer::Recorded
    );
    assert_eq!(
        host_command::open_record(&record, ID, &h.0.id(), &t.0.id(), &keys, &chain).unwrap(),
        a
    );
}

/// R-LOGIN-6: a `logins` command names accounts to leave out and nothing
/// else; no `remote` level takes it from a browser device.
#[test]
fn lc02_the_command_carries_only_names_and_is_never_taken_from_a_browser() {
    let from = other().0.id();
    let wire = serde_json::json!({ "type": "logins", "have": ["claude", "codex:team"] });
    assert_eq!(
        serde_json::to_value(HostCommand::Logins {
            have: vec!["claude".into(), "codex:team".into()]
        })
        .unwrap(),
        wire
    );
    assert_eq!(
        host_command::admit(wire.clone(), &from, None),
        Ok(HostCommand::Logins {
            have: vec!["claude".into(), "codex:team".into()]
        })
    );
    assert_eq!(
        host_command::admit(serde_json::json!({ "type": "logins" }), &from, None),
        Ok(HostCommand::Logins { have: vec![] })
    );
    for level in Remote::ALL {
        let Err(HostAnswer::Refused { code, .. }) = host_command::admit(
            wire.clone(),
            &from,
            Some(host_command::Browser {
                remote: level,
                machine: "arch",
            }),
        ) else {
            panic!("taken from a browser at {}", level.name())
        };
        assert_eq!(
            code,
            host_command::refusal::NOT_FOR_BROWSER,
            "at {}",
            level.name()
        );
    }
    for bad in [
        serde_json::json!(["claude\u{202e}"]),
        serde_json::json!([""]),
        serde_json::json!(vec!["a"; 257]),
    ] {
        let Err(HostAnswer::Refused { code, .. }) = host_command::admit(
            serde_json::json!({ "type": "logins", "have": bad }),
            &from,
            None,
        ) else {
            panic!("{bad} was taken")
        };
        assert_eq!(code, "bad_command");
    }
    // The answer is the sealed record and nothing beside it.
    assert_eq!(
        serde_json::to_value(HostAnswer::Logins {
            sealed: "01".into()
        })
        .unwrap(),
        serde_json::json!({ "type": "logins", "sealed": "01" })
    );
}

/// `cargo test -p gruntas-core --test logins -- --ignored print` makes a new vector.
#[test]
#[ignore = "prints a new vector"]
fn print_a_new_vector() {
    println!("{}", hex(&fresh()));
}
