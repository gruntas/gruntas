//! Adding a machine by link (Onboarding 2 spec, D7, D9, D21; R-ONB2-12,
//! R-ONB2-19): the `AddMachine` act's vectors (`fixtures/
//! add_machine_vectors.json`, which `make wasm-test` holds the
//! WebAssembly build to as well), D9's rule clause by clause, the pins,
//! the claim, the sealed order, `PairA::with_code` and lock mode.

// Under `make wasm-test` these run in WebAssembly, against the core as the browser links it.
use gruntas_core::add_machine::{
    self, AddMachine, AtTerminal, Claim, Held, Locks, Machine, Order, PinWitness, Pins, Refusal,
    RequestKind, Seen,
};
use gruntas_core::approval::{self, ApprovalKey, ApprovalKeys, Listed, Target, publish};
use gruntas_core::device_chain::{Chain, Change, Kind, Subject};
use gruntas_core::e2e::{self, DeviceId, DeviceKey, SigningKey};
use gruntas_core::pairing::{
    Binding, Expected, NewDevice, PairA, PairB, Paired, PairingCode, PeerKind,
};
use gruntas_core::remote::Remote;
use gruntas_core::user_key::{UserKey, UserKeys};
use serde_json::Value;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const VECTORS: &str = include_str!("fixtures/add_machine_vectors.json");
const PERSON: &str = "u_42";
const T: u64 = 1_790_000_000;

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_second(T as i64).unwrap()
}

fn at(offset: i64) -> String {
    jiff::Timestamp::from_second(T as i64 + offset)
        .unwrap()
        .to_string()
}

/// B's keys, fixed so the vectors' key hash is.
fn b_keys() -> (DeviceKey, SigningKey) {
    (
        DeviceKey::from_secret(&[8; 32]).unwrap(),
        SigningKey::from_secret(&[9; 32]).unwrap(),
    )
}

fn act() -> AddMachine {
    let (d, s) = b_keys();
    AddMachine {
        person: PERSON.into(),
        request: "rq_7f3a9c2e1b4d6f80".into(),
        kind: RequestKind::Machine,
        key_hash: add_machine::key_hash(&d.public(), &s.public()).to_string(),
        name: "ada-mbp".into(),
        os: "macOS".into(),
        expires: at(600),
    }
}

fn approver() -> ApprovalKey {
    ApprovalKey::from_seed(&e2e::unhex(vectors()["seed"].as_str().unwrap()).unwrap()).unwrap()
}

/// The person's list: two machines (`arch`, `studio`) and a browser.
struct World {
    chain: Chain,
    keys: UserKeys,
    arch: (DeviceKey, SigningKey),
    studio: (DeviceKey, SigningKey),
    browser: (DeviceKey, SigningKey),
    record: ApprovalKeys,
    first: UserKey,
}

fn subject(kind: Kind, name: &str, k: &(DeviceKey, SigningKey)) -> Subject {
    Subject {
        kind,
        name: name.into(),
        os: "linux".into(),
        device: k.0.public(),
        signing: k.1.public(),
    }
}

fn world() -> World {
    let arch = (DeviceKey::generate(), SigningKey::generate());
    let studio = (DeviceKey::generate(), SigningKey::generate());
    let browser = (DeviceKey::generate(), SigningKey::generate());
    let (chain, first) =
        Chain::start(subject(Kind::Device, "arch", &arch), &arch.1, None, T).unwrap();
    let (chain, _) = chain
        .batch(
            &first.newest,
            vec![
                Change::Add(subject(Kind::Device, "studio", &studio)),
                Change::Add(subject(Kind::Browser, "Chrome on arch", &browser)),
            ],
            arch.0.id(),
            &arch.1,
            T,
        )
        .unwrap();
    let published = publish(PERSON, &browser.0.id(), &browser.1, &approver()).unwrap();
    let record = ApprovalKeys::default().with(published, &chain);
    let keys = UserKeys::new(first.newest.clone(), []).unwrap();
    World {
        chain,
        keys,
        arch,
        studio,
        browser,
        record,
        first: first.newest,
    }
}

impl World {
    fn listed(&self) -> Listed {
        self.record.listed(PERSON, &self.chain).remove(0)
    }

    /// `arch` pinned the browser's key, at its terminal.
    fn pinned(&self) -> Vec<add_machine::Pin> {
        vec![
            add_machine::pin(
                PERSON,
                &self.arch.0.id(),
                &self.arch.1,
                &self.listed(),
                terminal(),
            )
            .unwrap(),
        ]
    }

    fn machine<'a>(
        &'a self,
        pins: &'a [add_machine::Pin],
        remote: Remote,
        locked: bool,
    ) -> Machine<'a> {
        Machine {
            person: PERSON,
            chain: &self.chain,
            keys: &self.record,
            pins: Pins {
                signed: pins,
                terminal: &[],
            },
            remote,
            locked,
            now: now(),
        }
    }

    /// `m` judges the act from the browser, as new.
    fn accept(
        &self,
        m: &Machine<'_>,
        act: &AddMachine,
        a: &approval::Approval,
    ) -> Result<Listed, Refusal> {
        add_machine::accept(m, &mut Seen::default(), &self.browser.0.id(), act, a)
    }
}

fn terminal() -> PinWitness<'static> {
    PinWitness::Terminal(AtTerminal::confirm(true, true, false).unwrap())
}

fn hex(b: &[u8]) -> String {
    e2e::hex(b)
}

/// R-ONB2-12: the act's signature input, its signature under the vectors'
/// approval key, and the key hash, as the shared vectors give them; a
/// claim's, a pin's and lock mode's signatures by a fixed machine key.
#[test]
fn b01_the_act_matches_the_shared_vectors() {
    let v = vectors();
    let key = approver();
    assert_eq!(hex(&key.public()), v["key"].as_str().unwrap());
    let (d, s) = b_keys();
    assert_eq!(
        add_machine::key_hash(&d.public(), &s.public()).to_string(),
        v["keyHash"].as_str().unwrap()
    );
    let cases = v["acts"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    for c in cases {
        let act: AddMachine = serde_json::from_value(c["act"].clone()).unwrap();
        assert_eq!(
            hex(&act.message().unwrap()),
            c["message"].as_str().unwrap(),
            "{act:?}"
        );
        let a = act.approve(&key).unwrap();
        assert_eq!(a.signature, c["signature"].as_str().unwrap(), "{act:?}");
        assert_eq!(hex(&act.hash().unwrap()), c["hash"].as_str().unwrap());
    }
    let act: AddMachine = serde_json::from_value(cases[0]["act"].clone()).unwrap();
    let machine = DeviceId([0xA1; 16]);
    let signing = SigningKey::from_secret(&[7; 32]).unwrap();
    assert_eq!(
        serde_json::to_value(Claim::new(&act, &machine, &signing).unwrap()).unwrap(),
        v["claim"]
    );
    let listed = Listed {
        device: DeviceId([0xB2; 16]),
        name: "Chrome".into(),
        fingerprint: key.fingerprint(),
    };
    assert_eq!(
        serde_json::to_value(
            add_machine::pin(PERSON, &machine, &signing, &listed, terminal()).unwrap()
        )
        .unwrap(),
        v["pin"]
    );
    let lock = Locks::default()
        .lock(
            PERSON,
            "2026-12-17T09:00:00Z".parse().unwrap(),
            &machine,
            &signing,
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&lock).unwrap(), v["lock"]);
    let held = Locks {
        machines: vec![Held {
            machine: machine.to_string(),
            locked: 1,
            lifted: 0,
            signed: 1,
            lock: lock.signature.clone(),
        }],
    };
    let unlock = held
        .unlock(
            PERSON,
            "2026-12-17T09:05:00Z".parse().unwrap(),
            &machine,
            &signing,
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap()
        .remove(0);
    assert_eq!(serde_json::to_value(&unlock).unwrap(), v["unlock"]);
}

/// An act that is not well formed has no signature input.
#[test]
fn b01_an_act_that_is_not_well_formed_is_not_signed() {
    for bad in [
        AddMachine {
            person: String::new(),
            ..act()
        },
        AddMachine {
            request: "rq/../x".into(),
            ..act()
        },
        AddMachine {
            request: "r".repeat(65),
            ..act()
        },
        AddMachine {
            key_hash: act().key_hash.to_uppercase(),
            ..act()
        },
        AddMachine {
            key_hash: "ab".into(),
            ..act()
        },
        AddMachine {
            name: "ada\u{202e}bpm".into(),
            ..act()
        },
        AddMachine {
            name: "n".repeat(65),
            ..act()
        },
        AddMachine {
            os: String::new(),
            ..act()
        },
        AddMachine {
            expires: "2026-12-17T10:00:00+01:00".into(),
            ..act()
        },
        AddMachine {
            expires: "soon".into(),
            ..act()
        },
    ] {
        assert!(bad.message().is_err(), "{bad:?}");
        assert!(bad.approve(&approver()).is_err(), "{bad:?}");
    }
    assert!(
        AddMachine {
            kind: RequestKind::Browser,
            ..act()
        }
        .approve(&approver())
        .is_err(),
        "only a machine's request is signed"
    );
}

/// D9, R-ONB2-12: an approval from a pinned browser's key passes, and
/// each clause alone refuses it.
#[test]
fn b01_the_rule_takes_a_pinned_approval_and_refuses_each_clause() {
    let w = world();
    let pins = w.pinned();
    let a = act().approve(&approver()).unwrap();
    let taken = w
        .accept(&w.machine(&pins, Remote::Steer, false), &act(), &a)
        .unwrap();
    assert_eq!(
        (taken.device, taken.name.as_str()),
        (w.browser.0.id(), "Chrome on arch"),
        "the toast names the browser"
    );
    for remote in [Remote::Answer, Remote::Full] {
        assert!(
            w.accept(&w.machine(&pins, remote, false), &act(), &a)
                .is_ok(),
            "{remote:?}"
        );
    }

    let code = |m: &Machine<'_>, act: &AddMachine, a: &approval::Approval| {
        w.accept(m, act, a).unwrap_err().code()
    };
    // remote off refuses, and another machine takes it.
    assert_eq!(
        code(&w.machine(&pins, Remote::Off, false), &act(), &a),
        "remote_off"
    );
    // Lock mode, first of all.
    assert_eq!(
        code(&w.machine(&pins, Remote::Steer, true), &act(), &a),
        "locked"
    );
    assert_eq!(
        code(&w.machine(&pins, Remote::Off, true), &act(), &a),
        "locked"
    );
    // A machine-kind request only.
    let browser_kind = AddMachine {
        kind: RequestKind::Browser,
        ..act()
    };
    assert_eq!(
        code(&w.machine(&pins, Remote::Steer, false), &browser_kind, &a),
        "not_a_machine"
    );
}

/// D9: the key must be an approver's, pinned by a machine on the list, and
/// the order's sender.
#[test]
fn b01_the_rule_takes_only_a_pinned_approvers_key() {
    let w = world();
    let pins = w.pinned();
    let a = act().approve(&approver()).unwrap();
    let code = |m: &Machine<'_>, act: &AddMachine, a: &approval::Approval| {
        w.accept(m, act, a).unwrap_err().code()
    };
    // Pinned: nothing pinned, a pin by the browser itself, a pin by a
    // device off the list, a forged pin, a pin for another person, an
    // unpublished key, a key the sender did not publish.
    assert_eq!(
        code(&w.machine(&[], Remote::Steer, false), &act(), &a),
        "approval_not_pinned"
    );
    let by_browser = vec![
        add_machine::pin(
            PERSON,
            &w.browser.0.id(),
            &w.browser.1,
            &w.listed(),
            terminal(),
        )
        .unwrap(),
    ];
    assert_eq!(
        code(&w.machine(&by_browser, Remote::Steer, false), &act(), &a),
        "approval_not_pinned",
        "a browser pins nothing"
    );
    let stranger = (DeviceKey::generate(), SigningKey::generate());
    let by_stranger = vec![
        add_machine::pin(
            PERSON,
            &stranger.0.id(),
            &stranger.1,
            &w.listed(),
            terminal(),
        )
        .unwrap(),
    ];
    assert_eq!(
        code(&w.machine(&by_stranger, Remote::Steer, false), &act(), &a),
        "approval_not_pinned",
        "a device off the list"
    );
    let mut forged = pins.clone();
    forged[0].signature = "00".repeat(64);
    assert_eq!(
        code(&w.machine(&forged, Remote::Steer, false), &act(), &a),
        "approval_not_pinned",
        "a pin the machine did not sign"
    );
    let theirs = vec![
        add_machine::pin(
            "u_other",
            &w.arch.0.id(),
            &w.arch.1,
            &w.listed(),
            terminal(),
        )
        .unwrap(),
    ];
    assert_eq!(
        code(&w.machine(&theirs, Remote::Steer, false), &act(), &a),
        "approval_not_pinned",
        "a pin for another person"
    );
    let other = ApprovalKey::from_seed(&[5; 32]).unwrap();
    assert_eq!(
        code(
            &w.machine(&pins, Remote::Steer, false),
            &act(),
            &act().approve(&other).unwrap()
        ),
        "approval_not_pinned",
        "an unpublished key"
    );
    let r = add_machine::accept(
        &w.machine(&pins, Remote::Steer, false),
        &mut Seen::default(),
        &w.arch.0.id(),
        &act(),
        &a,
    );
    assert_eq!(
        r.unwrap_err().code(),
        "approval_not_pinned",
        "the approver is not the sender"
    );
    // An approval key's publication by a browser no longer on the list.
    let mut gone = w.record.clone();
    gone.keys[0].device = DeviceId([0xEE; 16]).to_string();
    let m = Machine {
        keys: &gone,
        ..w.machine(&pins, Remote::Steer, false)
    };
    assert_eq!(code(&m, &act(), &a), "approval_not_pinned");
}

/// D9: a valid signature over this act, for this person, unexpired with
/// skew, and an unseen request, which taking it records.
#[test]
fn b01_the_rule_takes_a_valid_unexpired_unseen_act() {
    let w = world();
    let pins = w.pinned();
    let a = act().approve(&approver()).unwrap();
    let code = |m: &Machine<'_>, act: &AddMachine, a: &approval::Approval| {
        w.accept(m, act, a).unwrap_err().code()
    };
    assert_eq!(
        code(
            &w.machine(&pins, Remote::Steer, false),
            &AddMachine {
                person: "u_other".into(),
                ..act()
            },
            &a
        ),
        "approval_invalid",
        "another person"
    );
    // A valid signature, over this act.
    let mut bad = a.clone();
    bad.signature = "00".repeat(64);
    assert_eq!(
        code(&w.machine(&pins, Remote::Steer, false), &act(), &bad),
        "approval_invalid"
    );
    for changed in [
        AddMachine {
            name: "evil".into(),
            ..act()
        },
        AddMachine {
            os: "Linux".into(),
            ..act()
        },
        AddMachine {
            key_hash: "z".repeat(16),
            ..act()
        },
        AddMachine {
            request: "rq_other".into(),
            ..act()
        },
        AddMachine {
            expires: at(500),
            ..act()
        },
    ] {
        assert_eq!(
            code(&w.machine(&pins, Remote::Steer, false), &changed, &a),
            "approval_invalid",
            "{changed:?}"
        );
    }
    // Unexpired, with skew: two minutes late passes, a second more does
    // not; ten minutes ahead plus skew passes, a second more does not.
    for (expires, ok) in [
        (-120, true),
        (-121, false),
        (720, true),
        (721, false),
        (3600, false),
    ] {
        let act = AddMachine {
            expires: at(expires),
            ..act()
        };
        let r = w.accept(
            &w.machine(&pins, Remote::Steer, false),
            &act,
            &act.approve(&approver()).unwrap(),
        );
        assert_eq!(r.is_ok(), ok, "expires {expires}: {r:?}");
        if !ok {
            assert_eq!(r.unwrap_err(), Refusal::Expired);
        }
    }
    // Unseen: taking it records it, so the same order replayed is refused.
    let mut seen = Seen::default();
    let m = w.machine(&pins, Remote::Steer, false);
    assert!(add_machine::accept(&m, &mut seen, &w.browser.0.id(), &act(), &a).is_ok());
    assert!(seen.contains(&act().request));
    assert_eq!(
        add_machine::accept(&m, &mut seen, &w.browser.0.id(), &act(), &a)
            .unwrap_err()
            .code(),
        "seen"
    );
    let again = AddMachine {
        expires: at(700),
        ..act()
    };
    assert_eq!(
        add_machine::accept(
            &m,
            &mut seen,
            &w.browser.0.id(),
            &again,
            &again.approve(&approver()).unwrap()
        )
        .unwrap_err()
        .code(),
        "seen",
        "a second approval of one request"
    );
    // A refusal records nothing.
    let mut untouched = Seen::default();
    assert!(add_machine::accept(&m, &mut untouched, &w.browser.0.id(), &act(), &bad).is_err());
    assert!(!untouched.contains(&act().request));
}

/// D9: a terminal pin of this machine's own counts as its pin.
#[test]
fn b01_a_terminal_pin_counts_as_this_machines_pin() {
    let w = world();
    let terminal = vec![approval::Pin {
        device: w.browser.0.id().to_string(),
        fingerprint: approver().fingerprint(),
    }];
    let m = Machine {
        pins: Pins {
            signed: &[],
            terminal: &terminal,
        },
        ..w.machine(&[], Remote::Steer, false)
    };
    assert!(
        w.accept(&m, &act(), &act().approve(&approver()).unwrap())
            .is_ok()
    );
}

/// D9: the rule is not the step-up acts' rule. An add passes at `remote`
/// steer with no terminal pin, where a step-up act is refused; and an add's
/// approval never passes for a step-up act, nor the reverse.
#[test]
fn b01_the_rule_is_separate_from_the_step_up_rule() {
    let w = world();
    let pins = w.pinned();
    let a = act().approve(&approver()).unwrap();
    assert!(
        w.accept(&w.machine(&pins, Remote::Steer, false), &act(), &a)
            .is_ok()
    );
    let resume = approval::Act::Resume {
        day: "2026-12-17".into(),
    };
    let target = Target {
        machine: "arch",
        remote: Remote::Steer,
        pins: &[],
        epoch: 1,
        chain: &w.chain,
    };
    assert_eq!(
        approval::accept(&target, &w.browser.0.id(), &resume, &a)
            .unwrap_err()
            .code(),
        "remote_too_low"
    );
    let full = Target {
        remote: Remote::Full,
        ..target
    };
    assert_eq!(
        approval::accept(&full, &w.browser.0.id(), &resume, &a)
            .unwrap_err()
            .code(),
        "approval_not_pinned",
        "the add's pins are no terminal pin"
    );
    let terminal = [approval::Pin {
        device: w.browser.0.id().to_string(),
        fingerprint: approver().fingerprint(),
    }];
    let pinned = Target {
        pins: &terminal,
        ..full
    };
    assert_eq!(
        approval::accept(&pinned, &w.browser.0.id(), &resume, &a)
            .unwrap_err()
            .code(),
        "approval_invalid",
        "an add's approval is no step-up act's"
    );
    let step_up = approver().approve(&resume, 1).unwrap();
    assert_eq!(
        w.accept(&w.machine(&pins, Remote::Steer, false), &act(), &step_up)
            .unwrap_err()
            .code(),
        "approval_invalid",
        "a step-up act's approval is no add's"
    );
}

/// D7 step 4: the order is sealed only to a machine, opened only by one,
/// only from a browser, and the code is never in the clear.
#[test]
fn b01_the_act_travels_only_sealed_to_machines() {
    let w = world();
    let order = || {
        Order::new(
            act(),
            act().approve(&approver()).unwrap(),
            PairingCode::parse("K7QF9M3X").unwrap(),
        )
    };
    let (browser, arch) = (w.browser.0.id(), w.arch.0.id());
    let sealed = order()
        .seal("cmd-1", &browser, &arch, &w.chain, &w.keys)
        .unwrap();
    for clear in [
        &b"K7QF9M3X"[..],
        b"ada-mbp",
        act().key_hash.as_bytes(),
        act().request.as_bytes(),
    ] {
        assert!(
            !sealed.windows(clear.len()).any(|x| x == clear),
            "{}",
            String::from_utf8_lossy(clear)
        );
    }
    let opened = Order::open(&sealed, "cmd-1", &browser, &arch, &w.keys, &w.chain).unwrap();
    assert_eq!((opened.act().clone(), opened.from()), (act(), browser));
    // Its code only once the rule took it, with what B's MAC must cover.
    let pins = w.pinned();
    let mut seen = Seen::default();
    let taken = opened
        .accept(&w.machine(&pins, Remote::Steer, false), &mut seen)
        .unwrap();
    assert_eq!(taken.code.as_bytes(), b"K7QF9M3X");
    assert_eq!(
        taken.expect,
        Expected {
            key_hash: act().key_hash,
            name: "ada-mbp".into(),
            os: "macOS".into()
        }
    );
    let again = Order::open(&sealed, "cmd-1", &browser, &arch, &w.keys, &w.chain).unwrap();
    assert_eq!(
        again
            .accept(&w.machine(&pins, Remote::Steer, false), &mut seen)
            .unwrap_err()
            .code(),
        "seen",
        "replayed"
    );
    // Another act under the same request, approved by nobody: no code.
    let junk = Order::new(
        AddMachine {
            key_hash: "abcdefghjkmnpqrs".into(),
            ..act()
        },
        act().approve(&approver()).unwrap(),
        PairingCode::parse("K7QF9M3X").unwrap(),
    );
    let junk = Order::open(
        &junk
            .seal("cmd-1", &browser, &arch, &w.chain, &w.keys)
            .unwrap(),
        "cmd-1",
        &browser,
        &arch,
        &w.keys,
        &w.chain,
    )
    .unwrap();
    assert!(
        junk.act().message().is_ok(),
        "a well-formed act, so it is refused for its approval, not its form"
    );
    assert_eq!(
        junk.accept(
            &w.machine(&pins, Remote::Steer, false),
            &mut Seen::default()
        )
        .unwrap_err()
        .code(),
        "approval_invalid"
    );
    assert!(
        order()
            .seal("cmd-1", &browser, &browser, &w.chain, &w.keys)
            .is_err(),
        "never to a browser"
    );
    assert!(
        order()
            .seal("cmd-1", &w.studio.0.id(), &arch, &w.chain, &w.keys)
            .is_err(),
        "never from a machine"
    );
    assert!(
        order()
            .seal("cmd-1", &browser, &DeviceId([0xEE; 16]), &w.chain, &w.keys)
            .is_err(),
        "never off the list"
    );
    assert!(
        Order::open(&sealed, "cmd-2", &browser, &arch, &w.keys, &w.chain).is_err(),
        "moved to another id"
    );
    assert!(
        Order::open(
            &sealed,
            "cmd-1",
            &browser,
            &w.studio.0.id(),
            &w.keys,
            &w.chain
        )
        .is_err(),
        "moved to another machine"
    );
    assert!(
        Order::open(&sealed, "cmd-1", &w.studio.0.id(), &arch, &w.keys, &w.chain).is_err(),
        "said to be from a machine"
    );
    let host = gruntas_core::host_command::seal_command(
        &gruntas_core::host_command::HostCommand::Ping { session: None },
        "cmd-1",
        &browser,
        &arch,
        &w.keys,
        1,
    )
    .unwrap();
    assert!(
        Order::open(&host, "cmd-1", &browser, &arch, &w.keys, &w.chain).is_err(),
        "a host command is no order"
    );
    let other = UserKeys::new(UserKey::from_bytes(1, [3; 32]).unwrap(), []).unwrap();
    assert!(
        Order::open(&sealed, "cmd-1", &browser, &arch, &other, &w.chain).is_err(),
        "another person's key"
    );
}

/// A machine as A, and B, paired through `PairA::with_code`. `b_name` and
/// `b_os` are what B's MAC covers.
fn with_code(
    expect: Expected,
    b: &(DeviceKey, SigningKey),
    b_name: &str,
    b_os: &str,
) -> Result<(), e2e::Error> {
    let a_device = DeviceId([0xA1; 16]);
    let code = PairingCode::parse("K7QF9M3X").unwrap();
    let a = PairA::with_code(PERSON, a_device, code, expect)?;
    let me = NewDevice {
        kind: Kind::Device,
        device: b.0.public(),
        signing: b.1.public(),
        name: b_name.into(),
        os: b_os.into(),
    };
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: PERSON.into(),
        a_device,
        b_device: me.id(),
        b_kind: Kind::Device,
    };
    let (pb, hello) = PairB::start(binding, PairingCode::parse("K7QF9M3X").unwrap(), me)?;
    let (a, spake) = a.receive_hello(&hello)?;
    let (_, confirm) = pb.receive_spake(&spake)?;
    a.receive_confirm(&confirm).map(|_| ())
}

/// D7 step 5: A pairs with B's code, and aborts unless B's MAC'd keys,
/// name and OS are the approved ones.
#[test]
fn b01_pair_a_with_code_aborts_on_a_key_name_or_os_mismatch() {
    let b = b_keys();
    let expect = || Expected {
        key_hash: act().key_hash,
        name: "ada-mbp".into(),
        os: "macOS".into(),
    };
    assert!(with_code(expect(), &b, "ada-mbp", "macOS").is_ok());
    assert!(
        with_code(expect(), &b, "ada-mbp-2", "macOS").is_err(),
        "name"
    );
    assert!(with_code(expect(), &b, "ada-mbp", "Linux").is_err(), "OS");
    let attacker = (DeviceKey::generate(), SigningKey::generate());
    assert!(
        with_code(expect(), &attacker, "ada-mbp", "macOS").is_err(),
        "keys"
    );
    let swapped_signing = (
        DeviceKey::from_secret(&[8; 32]).unwrap(),
        SigningKey::generate(),
    );
    assert!(
        with_code(expect(), &swapped_signing, "ada-mbp", "macOS").is_err(),
        "the signing key alone"
    );
}

/// D7 step 5: `with_code` pairs a machine only; a browser's v2 hello is
/// refused.
#[test]
fn b01_pair_a_with_code_pairs_a_machine_only() {
    let a_device = DeviceId([0xA1; 16]);
    let a = PairA::with_code(
        PERSON,
        a_device,
        PairingCode::parse("K7QF9M3X").unwrap(),
        Expected {
            key_hash: act().key_hash,
            name: "Chrome".into(),
            os: "macOS".into(),
        },
    )
    .unwrap();
    let b = b_keys();
    let me = NewDevice {
        kind: Kind::Browser,
        device: b.0.public(),
        signing: b.1.public(),
        name: "Chrome".into(),
        os: "macOS".into(),
    };
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: PERSON.into(),
        a_device,
        b_device: me.id(),
        b_kind: Kind::Browser,
    };
    let (_, hello) = PairB::start(binding, PairingCode::parse("K7QF9M3X").unwrap(), me).unwrap();
    assert!(a.receive_hello(&hello).is_err());
}

/// D7 step 5, R-ONB2-19: two machines with valid claims add B once. The
/// registry keeps one claim per request, and only its machine acts; a
/// registry that hands each machine its own claim gets two pairings
/// against one code, and B, answering one hello, confirms one of them.
#[test]
fn b01_two_machines_with_valid_claims_add_once() {
    let w = world();
    let act = act();
    let (arch, studio) = (w.arch.0.id(), w.studio.0.id());
    let by_arch = Claim::new(&act, &arch, &w.arch.1).unwrap();
    let by_studio = Claim::new(&act, &studio, &w.studio.1).unwrap();
    // The registry kept the first.
    let kept = &by_arch;
    let acting: Vec<_> = [&arch, &studio]
        .into_iter()
        .filter(|m| kept.is_mine(&act, m, &w.chain))
        .collect();
    assert_eq!(acting, vec![&arch]);
    // Claims that are not one's own, or not for this act, or not signed by
    // the machine, never act.
    assert!(!by_studio.is_mine(&act, &arch, &w.chain));
    assert!(!by_arch.is_mine(
        &AddMachine {
            request: "rq_other".into(),
            ..act.clone()
        },
        &arch,
        &w.chain
    ));
    let forged = Claim::new(&act, &arch, &w.studio.1).unwrap();
    assert!(
        !forged.is_mine(&act, &arch, &w.chain),
        "signed by another machine's key"
    );
    assert!(
        !Claim::new(&act, &w.browser.0.id(), &w.browser.1)
            .unwrap()
            .is_mine(&act, &w.browser.0.id(), &w.chain),
        "a browser never acts"
    );

    // Hostile: both acts. B sends one hello, which the registry copies to
    // both; B takes one answer, and only that machine sees B confirm.
    let b = b_keys();
    let expect = || Expected {
        key_hash: act.key_hash.clone(),
        name: "ada-mbp".into(),
        os: "macOS".into(),
    };
    let me = NewDevice {
        kind: Kind::Device,
        device: b.0.public(),
        signing: b.1.public(),
        name: "ada-mbp".into(),
        os: "macOS".into(),
    };
    let a1 = PairA::with_code(
        PERSON,
        arch,
        PairingCode::parse("K7QF9M3X").unwrap(),
        expect(),
    )
    .unwrap();
    let a2 = PairA::with_code(
        PERSON,
        studio,
        PairingCode::parse("K7QF9M3X").unwrap(),
        expect(),
    )
    .unwrap();
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: PERSON.into(),
        a_device: arch,
        b_device: me.id(),
        b_kind: Kind::Device,
    };
    let (pb, hello) = PairB::start(binding, PairingCode::parse("K7QF9M3X").unwrap(), me).unwrap();
    let (a1, spake1) = a1.receive_hello(&hello).unwrap();
    let (a2, _spake2) = a2.receive_hello(&hello).unwrap();
    let (_, confirm) = pb.receive_spake(&spake1).unwrap();
    let added = [
        a1.receive_confirm(&confirm).is_ok(),
        a2.receive_confirm(&confirm).is_ok(),
    ];
    assert_eq!(added, [true, false]);
}

/// D9: lock mode is set only with a person at a terminal, counts only
/// signed by a machine on the list, and is lifted only by an unlock of
/// that machine's locks up to its number; a registry that withholds,
/// replays or future-dates records does not turn it off.
#[test]
fn b01_lock_mode_is_set_only_at_a_terminal() {
    for (stdin, stderr, ci) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
        (false, false, false),
    ] {
        assert!(
            AtTerminal::confirm(stdin, stderr, ci).is_none(),
            "{stdin} {stderr} {ci}"
        );
    }
    let w = world();
    let t = || AtTerminal::confirm(true, true, false).unwrap();
    let time = |offset: i64| jiff::Timestamp::from_second(T as i64 + offset).unwrap();
    let mut arch = Locks::default();
    let on = arch
        .lock(PERSON, time(0), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    assert!(on.verifies(PERSON, &w.chain));
    assert!(!on.verifies("u_other", &w.chain));
    let by_browser = Locks::default()
        .lock(PERSON, time(0), &w.browser.0.id(), &w.browser.1, t())
        .unwrap();
    assert!(
        !by_browser.verifies(PERSON, &w.chain),
        "a browser never sets it"
    );
    let mut flipped = on.clone();
    flipped.on = false;
    assert!(
        !flipped.verifies(PERSON, &w.chain),
        "a registry can't flip it"
    );
    arch.take(PERSON, &w.chain, std::slice::from_ref(&on));

    let mut studio = Locks::default();
    studio.take(PERSON, &w.chain, &[by_browser, flipped]);
    assert!(!studio.on());
    // An unlock made before this lock lifts nothing of it, whichever comes first.
    let early = Locks::default()
        .unlock(PERSON, time(-60), &w.studio.0.id(), &w.studio.1, t())
        .unwrap()
        .remove(0);
    studio.take(PERSON, &w.chain, &[early, on.clone()]);
    assert!(studio.on());
    // Withheld or replayed: what was taken stays.
    studio.take(PERSON, &w.chain, std::slice::from_ref(&on));
    assert!(studio.on());
    // Unlocked at a terminal by any listed machine holding it, and the
    // unlock arriving before the lock still lifts it.
    let off = studio
        .unlock(PERSON, time(60), &w.studio.0.id(), &w.studio.1, t())
        .unwrap()
        .remove(0);
    studio.take(PERSON, &w.chain, std::slice::from_ref(&off));
    assert!(!studio.on());
    let mut late = Locks::default();
    late.take(PERSON, &w.chain, &[off.clone(), on.clone()]);
    assert!(!late.on());
    // Locked again: the next lock, which the old unlock does not lift.
    arch.take(PERSON, &w.chain, std::slice::from_ref(&off));
    let again = arch
        .lock(PERSON, time(0), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    assert_ne!(again, on, "the same second, the next number");
    studio.take(PERSON, &w.chain, &[again, off]);
    assert!(studio.on());

    // A lock dated far ahead is lifted like any other.
    let far = Locks::default()
        .lock(
            PERSON,
            time(10 * 365 * 86_400),
            &w.studio.0.id(),
            &w.studio.1,
            t(),
        )
        .unwrap();
    let mut fast = Locks::default();
    fast.take(PERSON, &w.chain, std::slice::from_ref(&far));
    let lift = fast
        .unlock(PERSON, time(0), &w.arch.0.id(), &w.arch.1, t())
        .unwrap()
        .remove(0);
    fast.take(PERSON, &w.chain, std::slice::from_ref(&lift));
    assert!(!fast.on());
}

/// D9: a lock outlives its signer's removal on a machine that took it, the
/// removing machine carries it to the others, an unlock of it from any of
/// them lifts it everywhere, and a removed machine's word never counts.
#[test]
fn b01_lock_mode_outlives_its_signers_removal() {
    let w = world();
    let t = || AtTerminal::confirm(true, true, false).unwrap();
    let on = Locks::default()
        .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    let mut studio = Locks::default();
    studio.take(PERSON, &w.chain, std::slice::from_ref(&on));
    let (without_arch, _) = w
        .chain
        .batch(
            &w.first,
            vec![Change::Remove(Subject::of(
                w.chain
                    .devices()
                    .iter()
                    .find(|d| d.id() == w.arch.0.id())
                    .unwrap(),
            ))],
            w.studio.0.id(),
            &w.studio.1,
            T + 10,
        )
        .unwrap();
    assert!(studio.on(), "taken before the removal");
    // A machine that never saw it reads it from the removing machine.
    let carried = studio
        .carry(PERSON, &w.arch.0.id(), now(), &w.studio.0.id(), &w.studio.1)
        .unwrap()
        .unwrap();
    let mut fresh = Locks::default();
    fresh.take(PERSON, &without_arch, &[on.clone(), carried.clone()]);
    assert!(fresh.on());
    studio.take(PERSON, &without_arch, std::slice::from_ref(&carried));
    // Its unlock lifts the removed machine's lock on the machine that saw it.
    let lift = fresh
        .unlock(PERSON, now(), &w.studio.0.id(), &w.studio.1, t())
        .unwrap()
        .remove(0);
    studio.take(PERSON, &without_arch, std::slice::from_ref(&lift));
    assert!(!studio.on());
    // The removed machine's key signs nothing that counts.
    let mut other = Locks::default();
    let late = Locks::default()
        .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    other.take(PERSON, &without_arch, std::slice::from_ref(&late));
    assert!(!other.on());
    let mut kept = Locks::default();
    kept.take(PERSON, &w.chain, std::slice::from_ref(&on));
    let late_off = kept
        .unlock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap()
        .remove(0);
    kept.take(PERSON, &without_arch, std::slice::from_ref(&late_off));
    assert!(kept.on(), "a removed machine can't unlock");
    assert_eq!(
        Locks::default()
            .carry(PERSON, &w.arch.0.id(), now(), &w.studio.0.id(), &w.studio.1)
            .unwrap(),
        None,
        "nothing to carry"
    );
}

/// D9: a machine on the list whose key is stolen cannot defeat lock mode
/// for good: an unlock lifts only a lock it names by signature, so none
/// lifts a lock signed after it, whatever the order records arrive in; a
/// carry of a listed machine counts for nothing; a name the list never held
/// makes no entry; and its counters stay its own.
#[test]
fn b01_a_hostile_listed_machine_cannot_defeat_lock_mode() {
    use add_machine::{LockMode, Named};
    let w = world();
    let t = || AtTerminal::confirm(true, true, false).unwrap();
    let guess = "00".repeat(64);
    // studio's key, stolen: records it signs, as it likes.
    let forge = |on: bool, seq: u64, names: Vec<Named>| {
        sign_lock(
            &LockMode {
                on,
                machine: w.studio.0.id().to_string(),
                seq,
                at: at(0),
                names,
                signature: String::new(),
            },
            &w.studio.1,
        )
    };
    let every = |seq| {
        vec![
            Named {
                machine: w.arch.0.id().to_string(),
                seq,
                lock: guess.clone(),
            },
            Named {
                machine: w.studio.0.id().to_string(),
                seq,
                lock: guess.clone(),
            },
        ]
    };
    let carry_arch = || {
        forge(
            true,
            2,
            vec![Named {
                machine: w.arch.0.id().to_string(),
                seq: u64::MAX,
                lock: guess.clone(),
            }],
        )
    };
    let pre_lifts = [
        forge(false, 1, every(u64::MAX)),
        carry_arch(),
        forge(false, 3, every(1)),
        forge(false, 4, every(2)),
    ];
    // arch's real locks, delivered with the forgeries in one read and in
    // separate ones: each stands.
    let mut arch = Locks::default();
    let on = arch
        .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    assert_eq!(on.seq, 1);
    let mut together = Locks::default();
    together.take(
        PERSON,
        &w.chain,
        &[pre_lifts.as_slice(), std::slice::from_ref(&on)].concat(),
    );
    assert!(together.on(), "delivered with the forged unlocks");
    arch.take(PERSON, &w.chain, &pre_lifts);
    arch.take(PERSON, &w.chain, std::slice::from_ref(&on));
    assert!(arch.on(), "delivered after them");
    // Its own unlock lifts it; its next lock numbers on from its own count.
    let off = arch
        .unlock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    arch.take(PERSON, &w.chain, &off);
    assert!(!arch.on());
    let again = arch
        .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    assert_eq!(again.seq, 3);
    let mut third = Locks::default();
    third.take(
        PERSON,
        &w.chain,
        &[
            pre_lifts.as_slice(),
            &off,
            std::slice::from_ref(&on),
            std::slice::from_ref(&again),
        ]
        .concat(),
    );
    assert!(third.on(), "the old unlock does not lift the next lock");
    // Names the list never held make no entry.
    let junk: Vec<_> = (0..20u8)
        .map(|i| {
            forge(
                true,
                5 + u64::from(i),
                vec![Named {
                    machine: DeviceId([i; 16]).to_string(),
                    seq: 1,
                    lock: guess.clone(),
                }],
            )
        })
        .collect();
    let mut fresh = Locks::default();
    fresh.take(PERSON, &w.chain, &junk);
    assert_eq!(fresh.machines.len(), 1, "only studio's own entry");
    assert_eq!(
        fresh
            .unlock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
            .unwrap()
            .len(),
        1
    );
}

/// The lock record `l` describes, signed by `key` through the public API:
/// one the stolen key's holder could make.
fn sign_lock(l: &add_machine::LockMode, key: &SigningKey) -> add_machine::LockMode {
    use add_machine::Named;
    let machine = DeviceId::parse(&l.machine).unwrap();
    let t = AtTerminal::confirm(true, true, false).unwrap();
    let at: jiff::Timestamp = l.at.parse().unwrap();
    let mut h = Locks {
        machines: vec![Held {
            machine: l.machine.clone(),
            signed: l.seq - 1,
            ..Held::default()
        }],
    };
    for n in &l.names {
        let named = Held {
            machine: n.machine.clone(),
            locked: n.seq,
            lock: n.lock.clone(),
            ..Held::default()
        };
        match h.machines.iter_mut().find(|e| e.machine == n.machine) {
            Some(e) => (e.locked, e.lock) = (named.locked, named.lock),
            None => h.machines.push(named),
        }
    }
    let signed = match (l.on, l.names.first()) {
        (true, None) => h.lock(PERSON, at, &machine, key, t).unwrap(),
        (true, Some(n)) => h
            .carry(
                PERSON,
                &DeviceId::parse(&n.machine).unwrap(),
                at,
                &machine,
                key,
            )
            .unwrap()
            .unwrap(),
        (false, _) => h.unlock(PERSON, at, &machine, key, t).unwrap().remove(0),
    };
    let mut want = l.names.clone();
    if l.on {
        want.truncate(1);
    }
    let mut got = signed.names.clone();
    let key = |n: &Named| (n.machine.clone(), n.seq);
    want.sort_by_key(key);
    got.sort_by_key(key);
    assert_eq!(
        (signed.on, signed.seq, got),
        (l.on, l.seq, want),
        "the forged record is the one described"
    );
    signed
}

/// D9: a pin with a pairing as its witness is made only by the machine
/// that paired that browser, for that browser, and only for the approval
/// key that pairing carried under B's MAC.
#[test]
fn b01_a_machine_pins_only_a_browser_it_paired() {
    let w = world();
    let fp = approver().fingerprint();
    let paired = pair_browser(&w.arch, &w.browser, Some(&fp));
    assert_eq!(
        paired.approval().as_deref(),
        Some(fp.as_str()),
        "the pairing carried the browser's approval key"
    );
    let listed = w.listed();
    let witness = || PinWitness::Paired(&paired);
    let pin = add_machine::pin(PERSON, &w.arch.0.id(), &w.arch.1, &listed, witness()).unwrap();
    let pins = [pin];
    assert_eq!(
        Pins {
            signed: &pins,
            terminal: &[]
        }
        .approvers(PERSON, &w.chain, &w.record)
        .len(),
        1
    );
    assert!(
        add_machine::pin(PERSON, &w.studio.0.id(), &w.studio.1, &listed, witness()).is_err(),
        "another machine's pairing"
    );
    assert!(
        add_machine::pin("u_other", &w.arch.0.id(), &w.arch.1, &listed, witness()).is_err(),
        "another person's pairing"
    );
    let other = Listed {
        device: DeviceId([0xEE; 16]),
        ..listed.clone()
    };
    assert!(
        add_machine::pin(PERSON, &w.arch.0.id(), &w.arch.1, &other, witness()).is_err(),
        "another browser"
    );
    let later_key = ApprovalKey::from_seed(&[5; 32]).unwrap().fingerprint();
    let republished = Listed {
        fingerprint: later_key,
        ..listed
    };
    assert!(
        add_machine::pin(PERSON, &w.arch.0.id(), &w.arch.1, &republished, witness()).is_err(),
        "a key the pairing did not carry"
    );
}

/// D9 (B06): a key the browser publishes after its pairing, outside it, is
/// never pinned by that pairing: not when the pairing carried none, and not
/// when it carried another; and such a key approves no add.
#[test]
fn b06_a_key_published_after_the_pairing_is_not_pinned() {
    let w = world();
    let listed = w.listed();
    let bare = pair_browser(&w.arch, &w.browser, None);
    assert_eq!(bare.approval(), None, "a pairing that carried no key");
    assert!(
        add_machine::pin(
            PERSON,
            &w.arch.0.id(),
            &w.arch.1,
            &listed,
            PinWitness::Paired(&bare)
        )
        .is_err(),
        "a key published after a pairing that carried none"
    );
    let earlier = ApprovalKey::from_seed(&[5; 32]).unwrap().fingerprint();
    let carried = pair_browser(&w.arch, &w.browser, Some(&earlier));
    assert!(
        add_machine::pin(
            PERSON,
            &w.arch.0.id(),
            &w.arch.1,
            &listed,
            PinWitness::Paired(&carried)
        )
        .is_err(),
        "a key published later in place of the one carried"
    );
    let a = act().approve(&approver()).unwrap();
    assert_eq!(
        w.accept(&w.machine(&[], Remote::Steer, false), &act(), &a)
            .unwrap_err()
            .code(),
        "approval_not_pinned",
        "the later key approves no add"
    );
}

/// The machine `a` pairs the browser `b` by today's v2 pairing, carrying
/// the approval key `approval` when given.
fn pair_browser(
    a: &(DeviceKey, SigningKey),
    b: &(DeviceKey, SigningKey),
    approval: Option<&str>,
) -> Paired {
    let pa = PairA::new(PeerKind::SamePersonDevice, PERSON, a.0.id()).unwrap();
    let code = PairingCode::parse(&pa.code().to_string()).unwrap();
    let me = NewDevice {
        kind: Kind::Browser,
        device: b.0.public(),
        signing: b.1.public(),
        name: "Chrome on arch".into(),
        os: "linux".into(),
    };
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: PERSON.into(),
        a_device: a.0.id(),
        b_device: me.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) = match approval {
        Some(fp) => PairB::start_with_approval(
            binding,
            code,
            me,
            e2e::unhex(fp).unwrap().try_into().unwrap(),
        )
        .unwrap(),
        None => PairB::start(binding, code, me).unwrap(),
    };
    let (pa, spake) = pa.receive_hello(&hello).unwrap();
    let (pb, confirm) = pb.receive_spake(&spake).unwrap();
    let (pa, reply) = pa
        .receive_confirm(&confirm)
        .unwrap()
        .approve(b"payload")
        .unwrap();
    let (_, ack) = pb.receive_reply(&reply).unwrap().acknowledge();
    pa.receive_ack(&ack).unwrap()
}

/// `cargo test -p gruntas-core --test add_machine -- --ignored print`
/// prints the vectors file.
#[test]
#[ignore = "prints new vectors"]
fn print_new_vectors() {
    let key = approver();
    let (d, s) = b_keys();
    let first = AddMachine {
        expires: "2026-12-17T09:10:00Z".into(),
        ..act()
    };
    let second = AddMachine {
        person: "7d1f0a52-6a7b-4c0e-9d4b-1f0a526a7b4c".into(),
        request: "rq-0000000000000001".into(),
        name: "vps-3".into(),
        os: "Linux".into(),
        expires: "2026-12-17T23:59:59Z".into(),
        ..act()
    };
    let case = |a: &AddMachine| serde_json::json!({ "act": a, "message": hex(&a.message().unwrap()), "hash": hex(&a.hash().unwrap()), "signature": a.approve(&key).unwrap().signature });
    let machine = DeviceId([0xA1; 16]);
    let signing = SigningKey::from_secret(&[7; 32]).unwrap();
    let listed = Listed {
        device: DeviceId([0xB2; 16]),
        name: "Chrome".into(),
        fingerprint: key.fingerprint(),
    };
    let lock = Locks::default()
        .lock(
            PERSON,
            "2026-12-17T09:00:00Z".parse().unwrap(),
            &machine,
            &signing,
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap();
    let held = Locks {
        machines: vec![Held {
            machine: machine.to_string(),
            locked: 1,
            lifted: 0,
            signed: 1,
            lock: lock.signature.clone(),
        }],
    };
    let unlock = held
        .unlock(
            PERSON,
            "2026-12-17T09:05:00Z".parse().unwrap(),
            &machine,
            &signing,
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap()
        .remove(0);
    let v = serde_json::json!({
        "about": "B01: the AddMachine act's signature input (gruntas_core::add_machine::AddMachine::message), its hash and its Ed25519 signature under the approval key from `seed`; the hash of B's keys from X25519 seed 08…08 and Ed25519 seed 09…09; and a claim, a pin, a lock and the unlock naming it, signed by the machine a1…a1 with Ed25519 seed 07…07, for person u_42. Rust and the WebAssembly build are both held to these.",
        "seed": vectors()["seed"],
        "key": hex(&key.public()),
        "keyHash": add_machine::key_hash(&d.public(), &s.public()).to_string(),
        "acts": [case(&first), case(&second)],
        "claim": Claim::new(&first, &machine, &signing).unwrap(),
        "pin": add_machine::pin(PERSON, &machine, &signing, &listed, terminal()).unwrap(),
        "lock": lock,
        "unlock": unlock,
    });
    println!("{}", serde_json::to_string_pretty(&v).unwrap());
}

/// B06: a writer adds to the pins kept only when they read: absent is none,
/// and a value that doesn't read is an error, never "none" to write over.
#[test]
fn b06_pins_kept_that_dont_read_are_an_error_to_a_writer() {
    use gruntas_core::add_machine::Pin;
    assert_eq!(Pin::read_kept(None).unwrap().len(), 0);
    assert_eq!(
        Pin::read_kept(Some(&serde_json::json!([]))).unwrap().len(),
        0
    );
    for bad in [
        serde_json::json!("not pins"),
        serde_json::json!([{ "machine": 1 }]),
        serde_json::json!({}),
    ] {
        assert!(Pin::read_kept(Some(&bad)).is_err(), "{bad}");
        assert!(
            Pin::read(Some(&bad)).is_empty(),
            "a reader counts none of them"
        );
    }
}

/// The security review: a writer drops from the shared record only what
/// its list settles no longer counts. A pin and a lock by a machine its
/// list has not caught up with yet stay for the readers who can verify
/// them; once that machine is removed, its pin and lock go.
#[test]
fn b03_a_lagging_writer_keeps_what_it_cannot_verify_yet() {
    let w = world();
    let t = || AtTerminal::confirm(true, true, false).unwrap();
    let lagging = w.chain.clone();
    let new = (DeviceKey::generate(), SigningKey::generate());
    let (newer, _) = w
        .chain
        .batch(
            &w.first,
            vec![Change::Add(subject(Kind::Device, "new", &new))],
            w.arch.0.id(),
            &w.arch.1,
            T + 5,
        )
        .unwrap();
    let pin = add_machine::pin(PERSON, &new.0.id(), &new.1, &w.listed(), terminal()).unwrap();
    let lock = Locks::default()
        .lock(PERSON, now(), &new.0.id(), &new.1, t())
        .unwrap();
    let record = add_machine::Record {
        pins: vec![pin.clone()],
        locks: vec![lock.clone()],
    };
    assert!(
        record.verified(PERSON, &lagging).pins.is_empty(),
        "the lagging list can't verify it"
    );
    assert_eq!(record.published(PERSON, &lagging), record, "and keeps it");
    assert_eq!(
        record.published(PERSON, &newer),
        record,
        "the newer list verifies it"
    );
    let (removed, _) = newer
        .batch(
            &w.first,
            vec![Change::Remove(Subject::of(
                newer
                    .devices()
                    .iter()
                    .find(|d| d.id() == new.0.id())
                    .unwrap(),
            ))],
            w.arch.0.id(),
            &w.arch.1,
            T + 10,
        )
        .unwrap();
    assert_eq!(
        record.published(PERSON, &removed),
        add_machine::Record::default(),
        "a removed machine's word goes"
    );
    // A forged entry by a listed machine does not verify, and goes.
    let forged = add_machine::Pin {
        signature: "00".repeat(64),
        ..pin
    };
    assert!(
        add_machine::Record {
            pins: vec![forged],
            locks: Vec::new()
        }
        .published(PERSON, &newer)
        .pins
        .is_empty()
    );
}

/// The security review: lock records are compacted to what lock mode is
/// read from, so a person who locks and unlocks often never fills the
/// record for good, and a reader of the compacted record holds lock mode
/// as a reader of every record would.
#[test]
fn b03_lock_records_are_compacted_and_read_the_same() {
    let w = world();
    let t = || AtTerminal::confirm(true, true, false).unwrap();
    let mut arch = Locks::default();
    let mut all: Vec<add_machine::LockMode> = Vec::new();
    for _ in 0..200 {
        let on = arch
            .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
            .unwrap();
        arch.take(PERSON, &w.chain, std::slice::from_ref(&on));
        all.push(on);
        let off = arch
            .unlock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
            .unwrap();
        arch.take(PERSON, &w.chain, &off);
        all.extend(off);
    }
    // studio locks once and keeps it.
    let studio = Locks::default()
        .lock(PERSON, now(), &w.studio.0.id(), &w.studio.1, t())
        .unwrap();
    all.push(studio.clone());
    let full = add_machine::Record {
        pins: Vec::new(),
        locks: all.clone(),
    };
    let compact = full.published(PERSON, &w.chain);
    assert!(compact.locks.len() <= 4, "{} records", compact.locks.len());
    let read = |r: &add_machine::Record| {
        let mut l = Locks::default();
        l.take(PERSON, &w.chain, &r.locks);
        l
    };
    assert_eq!(read(&compact).on(), read(&full).on());
    assert!(read(&compact).on(), "studio's lock stands");
    // studio's unlock, after: off, read from the compacted record too.
    let off = read(&full)
        .unlock(PERSON, now(), &w.studio.0.id(), &w.studio.1, t())
        .unwrap();
    let mut next = compact.clone();
    next.merge(&add_machine::Record {
        pins: Vec::new(),
        locks: off,
    });
    let next = next.published(PERSON, &w.chain);
    assert!(!read(&next).on(), "unlocked");
    // arch's next lock is numbered past every record it signed.
    let on = read(&next)
        .lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
        .unwrap();
    assert_eq!(
        on.seq,
        arch.lock(PERSON, now(), &w.arch.0.id(), &w.arch.1, t())
            .unwrap()
            .seq
    );
}

/// The security review: a name a removal command would read as a flag, or
/// one that names another machine once trimmed, is not an act's.
#[test]
fn b03_an_act_names_no_flag_and_no_padded_name() {
    for name in ["-rf", "--all", " studio", "studio ", "-"] {
        let a = AddMachine {
            name: name.into(),
            ..act()
        };
        assert!(a.message().is_err(), "{name:?}");
        assert!(a.approve(&approver()).is_err(), "{name:?} is never signed");
    }
    assert!(
        AddMachine {
            name: "studio-2".into(),
            ..act()
        }
        .message()
        .is_ok()
    );
}
