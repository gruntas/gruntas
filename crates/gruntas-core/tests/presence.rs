//! A host's announcement, sealed to the person's devices (R-HOST-3,
//! R-E2E-1): what opens it, what refuses it, and what the sealed bytes do
//! not say. The device lists are built as `device_chain_corpus.rs` builds
//! its cases, with deterministic keys.

use gruntas_core::device_chain::{Action, Chain, Entry, Kind, SignedEntry, Subject};
use gruntas_core::e2e::{self, DeviceId, DeviceKey, Label, SigningKey, hex};
use gruntas_core::presence::{
    self, AnnouncedInstance, AnnouncedRepository, Announcement, Capacity, NotAccepting, Slots,
};
use gruntas_core::protocol::{LimitState, LimitStatus};
use gruntas_core::recovery::RecoveryKit;
use gruntas_core::user_key::{UserKey, UserKeys};

const T: u64 = 1_790_000_000;

struct K {
    key: DeviceKey,
    signing: SigningKey,
    name: &'static str,
    kind: Kind,
}

impl K {
    fn device(n: u8, name: &'static str) -> K {
        K {
            key: DeviceKey::from_secret(&[n; 32]).unwrap(),
            signing: SigningKey::from_secret(&[n + 100; 32]).unwrap(),
            name,
            kind: Kind::Device,
        }
    }

    fn kit(n: u8) -> K {
        let d = RecoveryKit::from_bytes([n; 16]).device();
        K {
            key: d.key,
            signing: d.signing,
            name: "recovery kit",
            kind: Kind::Recovery,
        }
    }

    fn id(&self) -> DeviceId {
        self.key.id()
    }

    fn subject(&self) -> Subject {
        Subject {
            kind: self.kind,
            name: self.name.into(),
            os: if self.kind == Kind::Device {
                "linux".into()
            } else {
                String::new()
            },
            device: self.key.public(),
            signing: self.signing.public(),
        }
    }
}

fn user_key(g: u32) -> UserKey {
    UserKey::from_bytes(g, [g as u8; 32]).unwrap()
}

/// Generation 1 alone, or generation 2 holding a wrap of 1.
fn keys(g: u32) -> UserKeys {
    match g {
        1 => UserKeys::new(user_key(1), []).unwrap(),
        2 => UserKeys::new(
            user_key(2),
            [user_key(2).wrap_previous(&user_key(1)).unwrap()],
        )
        .unwrap(),
        _ => unreachable!(),
    }
}

fn sign(e: &Entry, by: &[&K]) -> SignedEntry {
    e.sign(
        &by.iter()
            .map(|k| (k.key.id(), &k.signing))
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

fn after(prev: &SignedEntry, action: Action, subject: Subject, g: u32, time: u64) -> Entry {
    let seq = Entry::decode(&prev.bytes).unwrap().seq + 1;
    Entry {
        seq,
        prev: prev.hash(),
        action,
        subjects: vec![subject],
        generation: g,
        key_id: user_key(g).id(),
        time,
        signers: Vec::new(),
    }
}

struct World {
    laptop: K,
    phone: K,
    tablet: K,
    kit: K,
}

fn world() -> World {
    World {
        laptop: K::device(1, "laptop"),
        phone: K::device(2, "phone"),
        tablet: K::device(3, "tablet"),
        kit: K::kit(1),
    }
}

/// The laptop and the kit, then the phone and the tablet, at generation 1.
fn entries(w: &World) -> Vec<SignedEntry> {
    let g = sign(
        &Entry {
            seq: 0,
            prev: [0; 32],
            action: Action::Add,
            subjects: vec![w.laptop.subject(), w.kit.subject()],
            generation: 1,
            key_id: user_key(1).id(),
            time: T,
            signers: Vec::new(),
        },
        &[&w.laptop, &w.kit],
    );
    let p = sign(
        &after(&g, Action::Add, w.phone.subject(), 1, T + 1),
        &[&w.laptop],
    );
    let t = sign(
        &after(&p, Action::Add, w.tablet.subject(), 1, T + 2),
        &[&w.laptop],
    );
    vec![g, p, t]
}

fn chain(w: &World) -> Chain {
    Chain::verify(&entries(w), None).unwrap()
}

/// The list after the phone removes `gone`, which rotates to generation 2.
fn chain_without(w: &World, gone: &K) -> Chain {
    let mut e = entries(w);
    let r = sign(
        &after(e.last().unwrap(), Action::Remove, gone.subject(), 2, T + 3),
        &[&w.phone],
    );
    e.push(r);
    Chain::verify(&e, None).unwrap()
}

fn record(me: &DeviceId) -> Announcement {
    Announcement {
        device: me.to_string(),
        name: "work laptop".into(),
        os: "linux".into(),
        version: "0.31.0".into(),
        online_since_ms: 1_790_000_000_000,
        instances: vec![AnnouncedInstance {
            name: "anthropic".into(),
            kind: "anthropic".into(),
            ready: true,
            state: "ready".into(),
            fix: None,
            models: vec!["claude-opus-5-5".into(), "claude-sonnet-5-5".into()],
            limit: Some(LimitStatus {
                status: LimitState::Warning,
                window: Some("five_hour".into()),
                used_percent: Some(81.0),
                resets_at_ms: Some(1_790_000_600_000),
            }),
            login: None,
            windows: Vec::new(),
        }],
        directories: vec!["/home/someone/Repositories/secret-project".into()],
        sessions: vec!["0123456789abcdef0123456789abcdef".into()],
        capacity: Some(Capacity {
            cores: 16,
            load_1m: 3.25,
            free_memory: 9 << 30,
            memory_pressure: None,
            build_slots: Slots {
                in_use: 3,
                total: 3,
            },
            agent_slots: Slots {
                in_use: 1,
                total: 32,
            },
        }),
        repositories: vec![AnnouncedRepository {
            directory: "/home/someone/Repositories/secret-project".into(),
            origin: "github.com/someone/secret-project".into(),
        }],
        accepting: true,
        not_accepting_reason: None,
        steer: Some(gruntas_core::presence::Steer::Attended),
        form: Some(gruntas_core::presence::Form::Laptop),
        capabilities: Vec::new(),
        assistant_record: 0,
        teammates: None,
        auto_upgrade: None,
        ..Default::default()
    }
}

#[test]
fn r_host_3_an_announcement_sealed_on_one_device_opens_on_another() {
    let w = world();
    let (a, c) = (record(&w.laptop.id()), chain(&w));
    let sealed = presence::seal(&a, &keys(1), c.generation(), &w.laptop.id()).unwrap();
    // The phone holds the same user keys and the same verified list.
    let opened = presence::open(&sealed, &w.laptop.id(), &keys(1), &c).unwrap();
    assert_eq!(
        opened,
        Announcement {
            name: "laptop".into(),
            ..a
        }
    );
}

#[test]
fn r_e2e_1_the_sealed_announcement_names_no_device_model_or_directory() {
    let w = world();
    let a = record(&w.laptop.id());
    let sealed = presence::seal(&a, &keys(1), 1, &w.laptop.id()).unwrap();
    let hexed = hex(&sealed);
    for secret in [
        "work laptop",
        "claude-opus-5-5",
        "/home/someone/Repositories/secret-project",
        "secret-project",
    ] {
        assert!(
            !sealed.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "{secret} is in the sealed bytes"
        );
        assert!(
            !hexed.contains(&hex(secret.as_bytes())),
            "{secret} is in the sealed bytes' hex"
        );
    }
}

#[test]
fn r_e2e_1_an_announcement_opened_as_another_devices_is_refused() {
    let w = world();
    let c = chain(&w);
    let sealed = presence::seal(&record(&w.laptop.id()), &keys(1), 1, &w.laptop.id()).unwrap();
    // The registry moves the laptop's record to the tablet's row.
    let e = presence::open(&sealed, &w.tablet.id(), &keys(1), &c).unwrap_err();
    assert!(e.contains("does not open with your user key"), "{e}");
}

#[test]
fn r_e2e_1_an_announcement_under_a_generation_this_device_lacks_is_refused_by_generation() {
    let w = world();
    let c = chain_without(&w, &w.tablet);
    let sealed = presence::seal(
        &record(&w.laptop.id()),
        &keys(2),
        c.generation(),
        &w.laptop.id(),
    )
    .unwrap();
    let e = presence::open(&sealed, &w.laptop.id(), &keys(1), &c).unwrap_err();
    assert!(e.contains("generation 2"), "{e}");
}

#[test]
fn r_e2e_1_a_host_behind_the_lists_generation_does_not_seal() {
    let w = world();
    let e = presence::seal(&record(&w.laptop.id()), &keys(1), 2, &w.laptop.id()).unwrap_err();
    assert!(e.contains("generation 2"), "{e}");
}

#[test]
fn r_host_3_an_announcement_from_a_removed_device_is_refused() {
    let w = world();
    // The tablet seals before it learns it was removed.
    let sealed = presence::seal(&record(&w.tablet.id()), &keys(1), 1, &w.tablet.id()).unwrap();
    let e = presence::open(
        &sealed,
        &w.tablet.id(),
        &keys(2),
        &chain_without(&w, &w.tablet),
    )
    .unwrap_err();
    assert!(e.contains("not on your device list"), "{e}");
}

#[test]
fn r_host_3_an_announcement_from_the_recovery_kit_is_refused() {
    let w = world();
    let sealed = presence::seal(&record(&w.kit.id()), &keys(1), 1, &w.kit.id()).unwrap();
    let e = presence::open(&sealed, &w.kit.id(), &keys(1), &chain(&w)).unwrap_err();
    assert!(e.contains("recovery kit"), "{e}");
}

#[test]
fn r_host_3_an_announcement_about_another_device_is_refused() {
    let w = world();
    // Sealed bound to the laptop, but saying it is the phone.
    let json = serde_json::to_vec(&record(&w.phone.id())).unwrap();
    let sealed =
        e2e::seal_to_person(&keys(1), 1, Label::Presence, &w.laptop.id().0, &json).unwrap();
    let e = presence::open(&sealed, &w.laptop.id(), &keys(1), &chain(&w)).unwrap_err();
    assert!(e.contains("about another device"), "{e}");
    // And `seal` will not write one.
    assert!(presence::seal(&record(&w.phone.id()), &keys(1), 1, &w.laptop.id()).is_err());
}

#[test]
fn r_host_3_an_announcement_over_its_bounds_is_refused_on_seal() {
    let w = world();
    let me = w.laptop.id();
    let long = Announcement {
        name: "x".repeat(65),
        ..record(&me)
    };
    assert!(
        presence::seal(&long, &keys(1), 1, &me)
            .unwrap_err()
            .contains("name")
    );
    let control = Announcement {
        directories: vec!["/tmp/\x1b[2Jgone".into()],
        ..record(&me)
    };
    assert!(
        presence::seal(&control, &keys(1), 1, &me)
            .unwrap_err()
            .contains("control character")
    );
    let mut many = record(&me);
    many.instances = vec![many.instances[0].clone(); 33];
    assert!(
        presence::seal(&many, &keys(1), 1, &me)
            .unwrap_err()
            .contains("instances")
    );
    let mut models = record(&me);
    models.instances[0].models = (0..21).map(|n| format!("model-{n}")).collect();
    assert!(
        presence::seal(&models, &keys(1), 1, &me)
            .unwrap_err()
            .contains("models")
    );
    let big = Announcement {
        sessions: vec!["0123456789abcdef0123456789abcdef".into(); 256],
        directories: vec!["/d".repeat(100); 64],
        ..record(&me)
    };
    assert!(
        presence::seal(&big, &keys(1), 1, &me)
            .unwrap_err()
            .contains("bytes")
    );
}

/// R-ALLOC-1: the allocation fields are held to bounds of their own: no
/// more than `MAX_REPOSITORIES`, no control character in a directory or
/// origin, and a load that is a number.
#[test]
fn r_alloc_1_the_allocation_fields_are_held_to_their_bounds() {
    let w = world();
    let me = w.laptop.id();
    let repo = |i: usize| AnnouncedRepository {
        directory: format!("/r/{i}"),
        origin: format!("github.com/a/{i}"),
    };
    let many = Announcement {
        repositories: (0..=presence::MAX_REPOSITORIES).map(repo).collect(),
        ..record(&me)
    };
    assert!(
        presence::seal(&many, &keys(1), 1, &me)
            .unwrap_err()
            .contains("repositories")
    );
    let spoof = Announcement {
        repositories: vec![AnnouncedRepository {
            directory: "/r".into(),
            origin: "github.com/\u{202e}a".into(),
        }],
        ..record(&me)
    };
    assert!(
        presence::seal(&spoof, &keys(1), 1, &me)
            .unwrap_err()
            .contains("control character")
    );
    let mut wild = record(&me);
    wild.capacity.as_mut().unwrap().load_1m = -1.0;
    assert!(
        presence::seal(&wild, &keys(1), 1, &me)
            .unwrap_err()
            .contains("load")
    );
    let mut none = record(&me);
    none.capacity.as_mut().unwrap().cores = 0;
    assert!(
        presence::seal(&none, &keys(1), 1, &me)
            .unwrap_err()
            .contains("no cores")
    );
    let mut over = record(&me);
    over.capacity.as_mut().unwrap().agent_slots = Slots {
        in_use: 33,
        total: 32,
    };
    assert!(
        presence::seal(&over, &keys(1), 1, &me)
            .unwrap_err()
            .contains("slots in use")
    );
}

/// R-ALLOC-1: a capacity this build cannot read, from a newer host, reads
/// as none, and the rest of the record still opens.
#[test]
fn r_alloc_1_a_capacity_this_build_cannot_read_reads_as_none() {
    let w = world();
    let me = w.laptop.id();
    let mut json = serde_json::to_value(record(&me)).unwrap();
    json["capacity"]["load1m"] = serde_json::json!({"oneMinute": 3.2});
    let sealed = e2e::seal_to_person(
        &keys(1),
        1,
        Label::Presence,
        &me.0,
        &serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
    let opened = presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap();
    assert_eq!(
        (opened.capacity, opened.accepting, opened.repositories.len()),
        (None, true, 1)
    );
}

/// R-ALLOC-1, D14: a record from a host older than automatic allocation
/// opens with no capacity, no repositories, and not accepting, so no
/// supervisor hands it a task it would not know.
#[test]
fn r_alloc_1_an_older_hosts_record_reads_as_not_accepting() {
    let w = world();
    let me = w.laptop.id();
    let mut json = serde_json::to_value(record(&me)).unwrap();
    for gone in ["capacity", "repositories", "accepting"] {
        json.as_object_mut().unwrap().remove(gone);
    }
    let sealed = e2e::seal_to_person(
        &keys(1),
        1,
        Label::Presence,
        &me.0,
        &serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
    let opened = presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap();
    assert_eq!(
        (opened.capacity, opened.repositories.len(), opened.accepting),
        (None, 0, false)
    );
    // The wire names, which canon documents.
    let wire = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(
        wire["capacity"],
        serde_json::json!({"cores": 16, "load1m": 3.25, "freeMemory": 9u64 << 30, "buildSlots": {"inUse": 3, "total": 3}, "agentSlots": {"inUse": 1, "total": 32}})
    );
    assert_eq!(
        wire["repositories"][0]["origin"],
        "github.com/someone/secret-project"
    );
    assert_eq!(wire["accepting"], true);
}

/// R-SRV-8: a record says why it is not accepting as `notAcceptingReason`;
/// one from an older host, without the field, opens and reads as
/// `accept_off`, and a reason this device does not know as `Other`.
#[test]
fn r_srv_8_a_record_without_a_reason_reads_as_accept_off() {
    let w = world();
    let me = w.laptop.id();
    let opened = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let mut json = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(
        json.get("notAcceptingReason"),
        None,
        "none while it accepts"
    );
    assert_eq!(opened(&json).not_accepting(), None);
    json["accepting"] = false.into();
    assert_eq!(opened(&json).not_accepting(), Some(NotAccepting::AcceptOff));
    json["notAcceptingReason"] = "on_battery".into();
    assert_eq!(opened(&json).not_accepting(), Some(NotAccepting::OnBattery));
    json["notAcceptingReason"] = "on_holiday".into();
    assert_eq!(opened(&json).not_accepting(), Some(NotAccepting::Other));
    let a = Announcement {
        accepting: false,
        not_accepting_reason: Some(NotAccepting::OnBattery),
        ..record(&me)
    };
    assert_eq!(
        serde_json::to_value(&a).unwrap()["notAcceptingReason"],
        "on_battery"
    );
}

/// Auto-upgrade R-AUP-17: a machine says its auto-upgrade as
/// `autoUpgrade`, absent when it says nothing. A record without it (an
/// older machine's) opens with none, never off; one this device cannot
/// read reads as none, and a state it does not know as `other`. An older
/// reader opens the new record, the field ignored.
#[test]
fn r_aup_17_auto_upgrade_is_optional_lenient_and_skipped_when_empty() {
    use gruntas_core::presence::{AutoUpgrade, UpgradeState};
    let w = world();
    let me = w.laptop.id();
    let opened = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let mut json = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(json.get("autoUpgrade"), None, "skipped when empty");
    assert_eq!(
        opened(&json).auto_upgrade,
        None,
        "an older machine shows nothing"
    );
    let upgrade = AutoUpgrade {
        state: UpgradeState::Blocked,
        reason: Some("checksums.txt is not signed by the release workflow".into()),
        staged: Some("2026.12.12".into()),
        restart_due_ms: Some(1_790_010_000_000),
    };
    let a = Announcement {
        auto_upgrade: Some(upgrade.clone()),
        ..record(&me)
    };
    let wire = serde_json::to_value(&a).unwrap();
    assert_eq!(
        wire["autoUpgrade"],
        serde_json::json!({"state": "blocked", "reason": "checksums.txt is not signed by the release workflow", "staged": "2026.12.12", "restartDueMs": 1_790_010_000_000u64})
    );
    assert_eq!(opened(&wire).auto_upgrade, Some(upgrade));
    json["autoUpgrade"] = serde_json::json!({"state": "canary", "staged": "2026.12.13"});
    assert_eq!(
        opened(&json).auto_upgrade.map(|u| (u.state, u.staged)),
        Some((UpgradeState::Other, Some("2026.12.13".into())))
    );
    json["autoUpgrade"] = serde_json::json!({"state": 7});
    assert_eq!(
        opened(&json).auto_upgrade,
        None,
        "one that does not read reads as none"
    );
    // The release before auto-upgrade, which knows nothing of it.
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Older {
        device: String,
        version: String,
    }
    let older: Older = serde_json::from_value(wire).unwrap();
    assert_eq!(
        (older.device, older.version),
        (me.to_string(), "0.31.0".to_string())
    );
    // A longer reason than this build trims to, a newer peer's, still opens.
    json["autoUpgrade"] = serde_json::json!({"state": "paused", "reason": "x".repeat(presence::MAX_UPGRADE_REASON + 1)});
    assert_eq!(
        opened(&json)
            .auto_upgrade
            .and_then(|u| u.reason)
            .map(|r| r.len()),
        Some(presence::MAX_UPGRADE_REASON + 1)
    );
}

/// FL10: a machine about to sleep says `asleep`, absent when awake; a record
/// without it (an older machine's) opens awake; and a reader that knows
/// nothing of it (an older one, whose record ignores fields it does not
/// know) opens the new record.
#[test]
fn fl10_asleep_is_optional_and_an_older_reader_opens_it() {
    let w = world();
    let me = w.laptop.id();
    let opened = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let awake = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(awake.get("asleep"), None, "skipped when awake");
    assert!(!opened(&awake).asleep);
    let wire = serde_json::to_value(Announcement {
        asleep: true,
        ..record(&me)
    })
    .unwrap();
    assert_eq!(wire["asleep"], true);
    assert!(opened(&wire).asleep);
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Older {
        device: String,
        accepting: bool,
    }
    let older: Older = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        (older.device, older.accepting),
        (me.to_string(), record(&me).accepting)
    );
    // This build, as the older reader of a newer field, opens it alike.
    let mut newer = wire;
    newer["somethingNewer"] = serde_json::json!({"x": 1});
    assert!(opened(&newer).asleep);
}

/// FL12: a machine says what it can run as `features`, absent when it says
/// nothing; a record without it (an older machine's) opens with none; an
/// older reader opens the new record; and a shared machine's copy for its
/// teammates carries it, for their tasks' needs (FL13).
#[test]
fn fl12_features_are_optional_and_an_older_reader_opens_them() {
    let w = world();
    let me = w.laptop.id();
    let opened = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let none = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(none.get("features"), None, "skipped when empty");
    assert!(opened(&none).features.is_empty());
    let tags = vec!["macos".to_string(), "arm64".into(), "xcode".into()];
    let wire = serde_json::to_value(Announcement {
        features: tags.clone(),
        ..record(&me)
    })
    .unwrap();
    assert_eq!(
        wire["features"],
        serde_json::json!(["macos", "arm64", "xcode"])
    );
    assert_eq!(opened(&wire).features, tags);
    #[derive(serde::Deserialize)]
    struct Older {
        device: String,
    }
    assert_eq!(
        serde_json::from_value::<Older>(wire).unwrap().device,
        me.to_string()
    );
    let shared = Announcement {
        features: tags.clone(),
        teammates: Some(presence::Teammates {
            owner: "aa".repeat(32),
            clusters: Vec::new(),
            shareable: Vec::new(),
            slots: presence::Slots {
                in_use: 0,
                total: 1,
            },
            spend: Vec::new(),
            people_list_at: 0,
        }),
        ..record(&me)
    };
    assert_eq!(shared.for_teammates(1).unwrap().features, tags);
}

/// FL14, FL17: a machine says it is attended, what can be booked of its
/// memory and what a task of each repository is learned to need; absent
/// when it says nothing, and an older reader opens the record.
#[test]
fn fl17_bookable_memory_and_task_sizes_are_optional() {
    let w = world();
    let me = w.laptop.id();
    let none = serde_json::to_value(record(&me)).unwrap();
    for key in ["attended", "bookableMemory", "taskSizes"] {
        assert_eq!(none.get(key), None, "{key} skipped when empty");
    }
    let a = Announcement {
        attended: true,
        bookable_memory: Some(3 << 30),
        task_sizes: [("github.com/acme/app".to_string(), 6u64 << 30)].into(),
        ..record(&me)
    };
    let wire = serde_json::to_value(&a).unwrap();
    assert_eq!(
        (
            wire["attended"].clone(),
            wire["bookableMemory"].clone(),
            wire["taskSizes"]["github.com/acme/app"].clone()
        ),
        (
            serde_json::json!(true),
            serde_json::json!(3u64 << 30),
            serde_json::json!(6u64 << 30)
        )
    );
    let back: Announcement = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(back, a);
    #[derive(serde::Deserialize)]
    struct Older {
        device: String,
    }
    assert_eq!(
        serde_json::from_value::<Older>(wire).unwrap().device,
        me.to_string()
    );
}

/// Slice 02 (R-ALLOC-1, D7): SSH and HTTPS forms of one repository's
/// origin are the same string, and a local path is none.
#[test]
fn alloc_02_ssh_and_https_origins_normalise_alike() {
    let want = Some("github.com/Acme/app".to_string());
    for url in [
        "git@github.com:Acme/app.git",
        "https://github.com/Acme/app",
        "https://user@GitHub.com/Acme/app.git",
        "https://ann:ghp_secret@github.com/Acme/app.git",
        "ssh://git@github.com/Acme/app.git",
        "https://github.com/Acme/app/",
    ] {
        assert_eq!(presence::normalise_origin(url), want, "{url}");
    }
    assert_eq!(presence::normalise_origin("/srv/git/app.git"), None);
}

#[test]
fn a_port_a_secret_or_a_local_form_never_reaches_the_origin() {
    let want = Some("git.example.com/a/b".to_string());
    assert_eq!(
        presence::normalise_origin("ssh://git@[::1]:2222/a/b.git/"),
        Some("[::1]/a/b".into())
    );
    for url in [
        "ssh://git@Git.Example.com:2222/a/b.git",
        "https://tok:x-oauth@git.example.com:8443/a/b.git/",
        "ann:secret@git.example.com:a/b.git",
        "https://git.example.com/a/b.git?x=1#y",
        "https://ann:sec#1@git.example.com/a/b.git",
        "ann:sec#1@git.example.com:a/b",
    ] {
        assert_eq!(presence::normalise_origin(url), want, "{url}");
    }
    for url in [
        "",
        "file:///srv/app.git",
        "./app",
        "../app.git",
        "~/app",
        "C:/repos/app",
        "C:\\repos\\app",
        "https://github.com",
        "https://github.com/",
        "ann:sec/ret@git.example.com:a/b",
        "https://ann:sec/ret@git.example.com/a/b",
        "\\\\?\\C:\\x",
    ] {
        assert_eq!(presence::normalise_origin(url), None, "{url}");
    }
}

#[test]
fn r_host_3_an_announcement_over_its_bounds_is_refused_on_open() {
    let w = world();
    let me = w.laptop.id();
    let long = Announcement {
        os: "y".repeat(33),
        ..record(&me)
    };
    let sealed = e2e::seal_to_person(
        &keys(1),
        1,
        Label::Presence,
        &me.0,
        &serde_json::to_vec(&long).unwrap(),
    )
    .unwrap();
    assert!(
        presence::open(&sealed, &me, &keys(1), &chain(&w))
            .unwrap_err()
            .contains("OS")
    );
}

#[test]
fn r_e2e_1_records_listing_one_and_three_directories_seal_to_the_same_length() {
    let w = world();
    let me = w.laptop.id();
    let one = record(&me);
    let three = Announcement {
        directories: vec![
            "/home/someone/a".into(),
            "/home/someone/b".into(),
            "/home/someone/c".into(),
        ],
        ..record(&me)
    };
    let (a, b) = (
        presence::seal(&one, &keys(1), 1, &me).unwrap(),
        presence::seal(&three, &keys(1), 1, &me).unwrap(),
    );
    assert_eq!(a.len(), b.len());
    // The padded JSON is a whole number of 1,024-byte blocks.
    let plain = e2e::open_from_person(&a, Label::Presence, &me.0, &keys(1)).unwrap();
    assert_eq!(plain.len() % presence::PAD, 0);
}

#[test]
fn r_host_3_the_opened_name_and_os_are_the_device_lists() {
    let w = world();
    let me = w.laptop.id();
    let claim = Announcement {
        name: "the phone".into(),
        os: "ios".into(),
        ..record(&me)
    };
    let opened = presence::open(
        &presence::seal(&claim, &keys(1), 1, &me).unwrap(),
        &me,
        &keys(1),
        &chain(&w),
    )
    .unwrap();
    assert_eq!(
        (opened.name.as_str(), opened.os.as_str()),
        ("laptop", "linux")
    );
}

#[test]
fn r_host_3_a_newer_hosts_fields_are_ignored() {
    let w = world();
    let me = w.laptop.id();
    let json = format!(
        r#"{{"device":"{me}","name":"laptop","os":"linux","version":"9.0.0","onlineSinceMs":1,"gpu":"lots","instances":[{{"name":"a","kind":"a","ready":false,"state":"keyNotSet","weight":3}}]}}"#
    );
    let sealed = e2e::seal_to_person(&keys(1), 1, Label::Presence, &me.0, json.as_bytes()).unwrap();
    let opened = presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap();
    assert_eq!(
        (
            opened.version.as_str(),
            opened.instances[0].state.as_str(),
            opened.directories.len()
        ),
        ("9.0.0", "keyNotSet", 0)
    );
}

#[test]
fn r_e2e_1_a_changed_byte_does_not_open() {
    let w = world();
    let me = w.laptop.id();
    let sealed = presence::seal(&record(&me), &keys(1), 1, &me).unwrap();
    for i in [1, 3, 10, 60, sealed.len() - 1] {
        let mut b = sealed.clone();
        b[i] ^= 1;
        assert!(
            presence::open(&b, &me, &keys(1), &chain(&w)).is_err(),
            "byte {i}"
        );
    }
    let mut newer = sealed.clone();
    newer[0] = 2;
    assert!(
        presence::open(&newer, &me, &keys(1), &chain(&w))
            .unwrap_err()
            .contains("Upgrade gruntas")
    );
}

#[test]
fn r_e2e_1_a_removed_device_cannot_forge_a_current_devices_announcement() {
    let w = world();
    // The tablet, removed, still holds generation 1, and writes a record
    // as the laptop's for the registry to serve.
    let json = serde_json::to_vec(&record(&w.laptop.id())).unwrap();
    let forged =
        e2e::seal_to_person(&keys(1), 1, Label::Presence, &w.laptop.id().0, &json).unwrap();
    let e = presence::open(
        &forged,
        &w.laptop.id(),
        &keys(2),
        &chain_without(&w, &w.tablet),
    )
    .unwrap_err();
    assert!(
        e.contains("generation 1, older than the generation 2"),
        "{e}"
    );
}

#[test]
fn r_host_3_a_limit_state_added_since_reads_as_no_limit() {
    let w = world();
    let me = w.laptop.id();
    let json = format!(
        r#"{{"device":"{me}","name":"laptop","os":"linux","version":"9.0.0","onlineSinceMs":1,"instances":[{{"name":"a","kind":"a","ready":true,"state":"ready","limit":{{"status":"throttled"}}}}]}}"#
    );
    let sealed = e2e::seal_to_person(&keys(1), 1, Label::Presence, &me.0, json.as_bytes()).unwrap();
    assert_eq!(
        presence::open(&sealed, &me, &keys(1), &chain(&w))
            .unwrap()
            .instances[0]
            .limit,
        None
    );
}

#[test]
fn r_host_3_a_bidi_override_is_refused_like_a_control_character() {
    let w = world();
    let me = w.laptop.id();
    let spoof = Announcement {
        directories: vec!["/home/someone/\u{202e}txt.exe".into()],
        ..record(&me)
    };
    assert!(
        presence::seal(&spoof, &keys(1), 1, &me)
            .unwrap_err()
            .contains("control character")
    );
}

#[test]
fn r_host_3_a_sealed_announcement_one_byte_over_the_bound_is_refused_before_it_opens() {
    let w = world();
    let me = w.laptop.id();
    let most = presence::MAX_JSON.div_ceil(presence::PAD) * presence::PAD;
    let fits = e2e::seal_to_person(&keys(1), 1, Label::Presence, &me.0, &vec![b' '; most]).unwrap();
    assert!(
        presence::open(&fits, &me, &keys(1), &chain(&w))
            .unwrap_err()
            .contains("does not decode")
    );
    let over =
        e2e::seal_to_person(&keys(1), 1, Label::Presence, &me.0, &vec![b' '; most + 1]).unwrap();
    assert!(
        presence::open(&over, &me, &keys(1), &chain(&w))
            .unwrap_err()
            .contains("longer than")
    );
}

/// IC01: a machine's form is sealed in its presence and opens with it; a
/// machine that does not know its form says nothing, rather than null.
#[test]
fn ic01_a_known_form_opens_and_an_unknown_one_is_absent() {
    let w = world();
    let me = w.laptop.id();
    let c = chain(&w);
    for form in [
        presence::Form::Desktop,
        presence::Form::Laptop,
        presence::Form::Mini,
    ] {
        let a = Announcement {
            form: Some(form),
            ..record(&me)
        };
        let sealed = presence::seal(&a, &keys(1), c.generation(), &me).unwrap();
        assert_eq!(
            presence::open(&sealed, &me, &keys(1), &c).unwrap().form,
            Some(form)
        );
    }
    let wire = |a: &Announcement| serde_json::to_value(a).unwrap();
    assert_eq!(wire(&record(&me))["form"], "laptop");
    let unknown = Announcement {
        form: None,
        ..record(&me)
    };
    assert!(wire(&unknown).get("form").is_none(), "absent, not null");
    let sealed = presence::seal(&unknown, &keys(1), c.generation(), &me).unwrap();
    assert_eq!(
        presence::open(&sealed, &me, &keys(1), &c).unwrap().form,
        None
    );
}

/// IC01: a form this build does not know (a shape added since) reads as
/// none, and the rest of the record still opens.
#[test]
fn ic01_a_form_added_since_reads_as_none() {
    let w = world();
    let me = w.laptop.id();
    for odd in [
        serde_json::json!("tablet"),
        serde_json::json!(7),
        serde_json::Value::Null,
    ] {
        let mut json = serde_json::to_value(record(&me)).unwrap();
        json["form"] = odd;
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(&json).unwrap(),
        )
        .unwrap();
        let opened = presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap();
        assert_eq!((opened.form, opened.accepting), (None, true));
    }
}

/// IC01: a reader built before `form` (the first fields' types, as they
/// were) reads a record that carries it and ignores the field.
#[test]
fn ic01_a_reader_from_before_form_ignores_it() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Previous {
        device: String,
        name: String,
        os: String,
        version: String,
        online_since_ms: i64,
        #[serde(default)]
        sessions: Vec<String>,
        #[serde(default)]
        accepting: bool,
    }
    let me = world().laptop.id();
    let a = record(&me);
    assert_eq!(a.form, Some(presence::Form::Laptop));
    let old: Previous = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
    assert_eq!(
        old,
        Previous {
            device: a.device.clone(),
            name: a.name.clone(),
            os: a.os.clone(),
            version: a.version.clone(),
            online_since_ms: a.online_since_ms,
            sessions: a.sessions.clone(),
            accepting: true
        }
    );
}

/// CL01 (the clusters spec, R-CLU-10): a shared machine announces its
/// owner, its clusters, its shareable instances and its teammate slots,
/// and a record without them — an older host's, or a machine in no
/// cluster — is never usable by teammates.
#[test]
fn r_clu_10_an_announcement_without_the_teammate_fields_is_not_usable_by_teammates() {
    use gruntas_core::presence::{ClusterRef, Teammates};
    let w = world();
    let me = w.laptop.id();
    let shared = Teammates {
        owner: "ab".repeat(32),
        clusters: vec![ClusterRef {
            workspace: "acme".into(),
            cluster: "default".into(),
        }],
        shareable: vec!["anthropic".into()],
        slots: Slots {
            in_use: 0,
            total: 2,
        },
        spend: Vec::new(),
        people_list_at: 0,
    };
    let a = Announcement {
        teammates: Some(shared.clone()),
        ..record(&me)
    };
    assert!(a.usable_by_teammates());
    assert_eq!(
        a.shareable_models().collect::<Vec<_>>(),
        ["claude-opus-5-5", "claude-sonnet-5-5"]
    );
    let wire = serde_json::to_value(&a).unwrap();
    assert_eq!(
        wire["teammates"],
        serde_json::json!({"owner": "ab".repeat(32), "clusters": [{"workspace": "acme", "cluster": "default"}], "shareable": ["anthropic"], "slots": {"inUse": 0, "total": 2}})
    );
    let sealed = presence::seal(&a, &keys(1), 1, &me).unwrap();
    assert_eq!(
        presence::open(&sealed, &me, &keys(1), &chain(&w))
            .unwrap()
            .teammates,
        Some(shared.clone())
    );

    // An older host's record: no field at all.
    let old = record(&me);
    assert!(
        !serde_json::to_value(&old)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("teammates")
    );
    assert!(!old.usable_by_teammates());
    assert_eq!(old.shareable_models().count(), 0);
    // A field this build cannot read reads as none.
    let mut json = serde_json::to_value(&a).unwrap();
    json["teammates"] = serde_json::json!({"owner": 7});
    let sealed = e2e::seal_to_person(
        &keys(1),
        1,
        Label::Presence,
        &me.0,
        &serde_json::to_vec(&json).unwrap(),
    )
    .unwrap();
    assert!(
        !presence::open(&sealed, &me, &keys(1), &chain(&w))
            .unwrap()
            .usable_by_teammates()
    );
    // In no cluster, sharing nothing ready, or with no slots: not usable.
    for t in [
        Teammates {
            clusters: Vec::new(),
            ..shared.clone()
        },
        Teammates {
            shareable: vec!["claude:personal".into()],
            ..shared.clone()
        },
        Teammates {
            slots: Slots::default(),
            ..shared.clone()
        },
    ] {
        assert!(
            !Announcement {
                teammates: Some(t),
                ..record(&me)
            }
            .usable_by_teammates()
        );
    }
    // More in use than the cap is refused.
    let over = Announcement {
        teammates: Some(Teammates {
            slots: Slots {
                in_use: 3,
                total: 2,
            },
            ..shared
        }),
        ..record(&me)
    };
    assert!(presence::seal(&over, &keys(1), 1, &me).is_err());
}

/// CL05 (the clusters spec, R-CLU-10, R-CLU-18): a shared machine's copy
/// for its teammates carries what placement needs — shareable instances,
/// origins, capacity, accepting, the offer and the people list's time —
/// and not its directories, sessions, other accounts or the owner's spend.
/// It opens on a teammate's device it was sealed to, signed by the
/// machine, and on no other device; a changed byte, another signer or
/// another owner is refused.
#[test]
fn cl05_a_teammates_copy_opens_only_on_the_teammate_devices_it_was_sealed_to() {
    use gruntas_core::presence::{ClusterRef, TeammateSpend, Teammates};
    let w = world();
    let me = w.laptop.id();
    let owner = chain(&w);
    let mut a = record(&me);
    a.instances.push(AnnouncedInstance {
        name: "claude:personal".into(),
        kind: "claude".into(),
        ready: true,
        state: "ready".into(),
        fix: None,
        models: vec!["claude-opus-5-5".into()],
        limit: None,
        login: None,
        windows: Vec::new(),
    });
    a.teammates = Some(Teammates {
        owner: hex(&owner.root()),
        clusters: vec![ClusterRef {
            workspace: "acme".into(),
            cluster: "default".into(),
        }],
        shareable: vec!["anthropic".into()],
        slots: Slots {
            in_use: 1,
            total: 2,
        },
        spend: vec![TeammateSpend {
            teammate: "aa".into(),
            name: "Dana".into(),
            instance: "anthropic".into(),
            sessions: 1,
            tokens: 1,
            generated: 1,
            usd: 0.5,
            unpriced: false,
        }],
        people_list_at: 0,
    });
    let copy = a.for_teammates(T).unwrap();
    assert_eq!(
        copy.instances
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["anthropic"],
        "only shareable instances"
    );
    assert!(copy.directories.is_empty() && copy.sessions.is_empty() && copy.steer.is_none());
    assert_eq!(
        copy.repositories,
        vec![AnnouncedRepository {
            directory: String::new(),
            origin: "github.com/someone/secret-project".into()
        }]
    );
    let offer = copy.teammates.as_ref().unwrap();
    assert!(offer.spend.is_empty() && offer.people_list_at == T && offer.slots.in_use == 1);
    assert_eq!(copy.capacity, a.capacity);

    // Dana's two devices, on her own list; Eve's one, not sealed to.
    let (dana_desk, dana_mini, eve) = (
        K::device(41, "desk"),
        K::device(42, "mini"),
        K::device(43, "eve"),
    );
    let sealed = presence::seal_for_teammates(
        &copy,
        &me,
        &w.laptop.signing,
        &[dana_desk.key.public(), dana_mini.key.public()],
    )
    .unwrap();
    for secret in [
        "/home/someone/Repositories/secret-project",
        "secret-project",
        "claude:personal",
    ] {
        assert!(
            !sealed.windows(secret.len()).any(|x| x == secret.as_bytes()),
            "{secret} is in the sealed bytes"
        );
    }
    for d in [&dana_desk, &dana_mini] {
        let opened = presence::open_from_teammate(&sealed, &me, &owner, &d.key).unwrap();
        assert_eq!(
            opened,
            Announcement {
                name: "laptop".into(),
                ..copy.clone()
            },
            "the name is the owner's list's"
        );
    }
    assert!(
        presence::open_from_teammate(&sealed, &me, &owner, &eve.key).is_err(),
        "not sealed to Eve"
    );
    let mut changed = sealed.clone();
    let mid = changed.len() / 2;
    changed[mid] ^= 1;
    assert!(
        presence::open_from_teammate(&changed, &me, &owner, &dana_desk.key).is_err(),
        "a changed byte"
    );
    // Signed by the phone, claimed as the laptop's: the signature is the laptop's to give.
    let forged =
        presence::seal_for_teammates(&copy, &me, &w.phone.signing, &[dana_desk.key.public()])
            .unwrap();
    assert!(
        presence::open_from_teammate(&forged, &me, &owner, &dana_desk.key).is_err(),
        "another device's signature"
    );
    // A record naming another owner than the list it is read against.
    let other = Announcement {
        teammates: Some(Teammates {
            owner: "cd".repeat(32),
            ..offer.clone()
        }),
        ..copy.clone()
    };
    let sealed =
        presence::seal_for_teammates(&other, &me, &w.laptop.signing, &[dana_desk.key.public()])
            .unwrap();
    assert!(
        presence::open_from_teammate(&sealed, &me, &owner, &dana_desk.key)
            .unwrap_err()
            .contains("another owner")
    );
    // A machine that offers nothing has no teammates' copy.
    assert!(record(&me).for_teammates(T).is_none());
    assert!(
        presence::seal_for_teammates(
            &record(&me),
            &me,
            &w.laptop.signing,
            &[dana_desk.key.public()]
        )
        .is_err()
    );
    assert!(
        presence::seal_for_teammates(&copy, &me, &w.laptop.signing, &[]).is_err(),
        "sealed to nobody"
    );
}

/// FL18: an instance announces its login's key and its usage windows,
/// absent when it has none. A device older than them opens the record, its
/// instances read as before; a window this device cannot read empties the
/// list rather than refusing the record; more windows than the bound, or a
/// use that is not a percentage, are refused on seal; and a teammate's copy
/// carries neither the login nor its usage.
#[test]
fn fl18_usage_windows_are_optional_bounded_and_read_by_older_devices() {
    use gruntas_core::presence::AnnouncedWindow;
    let w = world();
    let me = w.laptop.id();
    let opened = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let plain = serde_json::to_value(record(&me)).unwrap();
    assert_eq!(
        (
            plain["instances"][0].get("windows"),
            plain["instances"][0].get("login")
        ),
        (None, None),
        "skipped when empty"
    );
    let window = |name: &str, used: f64, seen: i64| AnnouncedWindow {
        window: name.into(),
        status: LimitState::Allowed,
        used_percent: Some(used),
        resets_at_ms: Some(seen + 3_600_000),
        seen_at_ms: seen,
    };
    let mut a = record(&me);
    a.instances[0].login = Some("0123456789abcdef01234567".into());
    a.instances[0].windows = vec![
        window("five_hour", 30.0, 1_790_000_100_000),
        window("seven_day", 70.0, 1_790_000_000_000),
    ];
    let sealed = presence::seal(&a, &keys(1), 1, &me).unwrap();
    assert_eq!(
        presence::open(&sealed, &me, &keys(1), &chain(&w))
            .unwrap()
            .instances,
        a.instances,
        "both windows travel"
    );
    let wire = serde_json::to_value(&a).unwrap();
    assert_eq!(
        wire["instances"][0]["windows"][1],
        serde_json::json!({"window": "seven_day", "status": "allowed", "usedPercent": 70.0, "resetsAtMs": 1_790_003_600_000u64, "seenAtMs": 1_790_000_000_000u64})
    );
    // The instance as the release before FL18 read it.
    #[derive(serde::Deserialize)]
    struct OlderInstance {
        name: String,
        models: Vec<String>,
        limit: Option<LimitStatus>,
    }
    #[derive(serde::Deserialize)]
    struct Older {
        instances: Vec<OlderInstance>,
    }
    let older: Older = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        (
            older.instances[0].name.as_str(),
            older.instances[0].models.len(),
            older.instances[0].limit.as_ref().map(|l| l.status)
        ),
        ("anthropic", 2, Some(LimitState::Warning))
    );
    let mut newer = wire.clone();
    newer["instances"][0]["windows"][0]["status"] = serde_json::json!("exhausted");
    assert_eq!(
        opened(&newer).instances[0].windows,
        Vec::new(),
        "a list this device cannot read reads as empty"
    );
    let mut over = a.clone();
    over.instances[0].windows = (0..=presence::MAX_WINDOWS as i64)
        .map(|i| window(&format!("w{i}"), 1.0, i))
        .collect();
    assert!(
        presence::seal(&over, &keys(1), 1, &me).is_err(),
        "more windows than the bound"
    );
    let mut wrong = a.clone();
    wrong.instances[0].windows[0].used_percent = Some(f64::NAN);
    assert!(
        presence::seal(&wrong, &keys(1), 1, &me).is_err(),
        "a use that is not a percentage"
    );
    a.teammates = Some(presence::Teammates {
        shareable: vec!["anthropic".into()],
        ..Default::default()
    });
    let shared = a.for_teammates(1).unwrap();
    assert_eq!(
        (
            shared.instances[0].login.as_deref(),
            shared.instances[0].windows.len()
        ),
        (None, 0),
        "the owner's accounts stay the owner's"
    );
}

/// FL23: the interfaces a machine can be woken by and its subnets are
/// optional, skipped when empty, sealed with the rest (the hardware address
/// is in neither the clear bytes nor their hex), unreadable ones read as
/// none, bounded, and never in the copy a teammate gets.
#[test]
fn fl23_wake_interfaces_are_optional_sealed_bounded_and_never_for_teammates() {
    use gruntas_core::presence::WakeInterface;
    let w = world();
    let me = w.laptop.id();
    let mac = "aa:bb:cc:5e:7a:11";
    let wake = vec![WakeInterface {
        mac: mac.into(),
        subnets: vec!["192.168.1.0/24".into()],
        verified: true,
    }];
    let a = Announcement {
        wake: wake.clone(),
        subnets: vec!["192.168.1.0/24".into()],
        capabilities: vec![presence::WAKE.into()],
        ..record(&me)
    };
    let wire = serde_json::to_value(&a).unwrap();
    assert_eq!(
        serde_json::to_value(record(&me)).unwrap().get("wake"),
        None,
        "skipped when empty"
    );
    assert_eq!(wire["wake"][0]["mac"], mac);
    assert!(a.can(presence::WAKE));

    let sealed = presence::seal(&a, &keys(1), 1, &me).unwrap();
    let opened = presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap();
    assert_eq!((opened.wake, opened.subnets), (wake, a.subnets.clone()));
    for needle in [
        mac.as_bytes().to_vec(),
        hex(mac.as_bytes()).into_bytes(),
        b"aabbcc5e7a11".to_vec(),
        b"192.168.1.0".to_vec(),
    ] {
        assert!(
            !sealed.windows(needle.len()).any(|w| w == needle.as_slice()),
            "{} is in the sealed bytes",
            String::from_utf8_lossy(&needle)
        );
    }

    // A list this reader cannot read reads as none, rather than refusing the record.
    let open = |json: &serde_json::Value| {
        let sealed = e2e::seal_to_person(
            &keys(1),
            1,
            Label::Presence,
            &me.0,
            &serde_json::to_vec(json).unwrap(),
        )
        .unwrap();
        presence::open(&sealed, &me, &keys(1), &chain(&w)).unwrap()
    };
    let mut odd = wire.clone();
    odd["wake"] = serde_json::json!([{"mac": 7, "something": "newer"}]);
    odd["subnets"] = serde_json::json!("not a list");
    let got = open(&odd);
    assert!(got.wake.is_empty() && got.subnets.is_empty());

    // Bounded, and a control character in an address is refused with the rest.
    let many = Announcement {
        wake: (0..=presence::MAX_WAKE)
            .map(|n| WakeInterface {
                mac: format!("aa:bb:cc:00:00:{n:02x}"),
                subnets: Vec::new(),
                verified: false,
            })
            .collect(),
        ..record(&me)
    };
    assert!(many.check().is_err());
    let spoofed = Announcement {
        wake: vec![WakeInterface {
            mac: "aa:bb:cc:00:00:01\u{202e}".into(),
            subnets: Vec::new(),
            verified: false,
        }],
        ..record(&me)
    };
    assert!(spoofed.check().is_err());

    // A teammate's copy carries neither.
    let shared = Announcement {
        teammates: Some(presence::Teammates {
            owner: "aa".into(),
            clusters: Vec::new(),
            shareable: Vec::new(),
            slots: Slots {
                in_use: 0,
                total: 1,
            },
            spend: Vec::new(),
            people_list_at: 0,
        }),
        ..a
    };
    let copy = shared.for_teammates(T).unwrap();
    assert!(copy.wake.is_empty() && copy.subnets.is_empty());
    assert!(!serde_json::to_string(&copy).unwrap().contains(mac));
}

/// FL23: a hardware address is six hex pairs, unicast and not zero; a
/// subnet is a network address with a LAN-sized prefix; the magic packet is
/// six `ff` and sixteen copies of the address.
#[test]
fn fl23_addresses_subnets_and_the_magic_packet_read_strictly() {
    assert_eq!(
        presence::mac_bytes("AA:bb:cc:00:11:22"),
        Some([0xaa, 0xbb, 0xcc, 0, 0x11, 0x22])
    );
    for bad in [
        "",
        "aa:bb:cc:00:11",
        "aa:bb:cc:00:11:22:33",
        "aa-bb-cc-00-11-22",
        "aa:bb:cc:00:11:2",
        "aa:bb:cc:00:11:zz",
        "00:00:00:00:00:00",
        "ff:ff:ff:ff:ff:ff",
        "01:00:5e:00:00:01",
        "+a:bb:cc:00:11:22",
        " a:bb:cc:00:11:22",
    ] {
        assert_eq!(presence::mac_bytes(bad), None, "{bad:?}");
    }
    assert_eq!(
        presence::mac_text([0xaa, 0xb, 0xcc, 0, 0x11, 0x22]),
        "aa:0b:cc:00:11:22"
    );
    assert_eq!(
        presence::subnet_of("192.168.1.0/24"),
        Some(("192.168.1.0".parse().unwrap(), 24))
    );
    assert_eq!(presence::subnet_of("10.0.0.0/8").map(|s| s.1), Some(8));
    for bad in [
        "192.168.1.7/24",
        "192.168.1.0/31",
        "192.168.1.0/32",
        "10.0.0.0/7",
        "192.168.1.0",
        "192.168.1.0/",
        "192.168.1.0/x",
        "::1/64",
        "192.168.1.0/024x",
    ] {
        assert_eq!(presence::subnet_of(bad), None, "{bad:?}");
    }
    assert_eq!(
        presence::broadcast_of("192.168.1.0".parse().unwrap(), 24).to_string(),
        "192.168.1.255"
    );
    assert_eq!(
        presence::broadcast_of("10.8.0.0".parse().unwrap(), 13).to_string(),
        "10.15.255.255"
    );
    let packet = presence::magic_packet([1, 2, 3, 4, 5, 6]);
    assert_eq!(packet[..6], [0xff; 6]);
    assert!(packet[6..].chunks(6).all(|c| c == [1, 2, 3, 4, 5, 6]) && packet[6..].len() == 96);
}
