//! The central store's records (central state CS01; R-CST-3, R-CST-4,
//! R-CST-8, R-CST-11): the shared vectors every implementation opens alike
//! (`fixtures/store_vectors.json`, which `gruntas/cloud`'s registry reuses),
//! and the id key's mint race and rotation.
//!
//! The vectors are a person's device list at user key generation 2 (one
//! device removed), the keys, and sealed records each with what opening it
//! gives: a body, or a refusal's code. What is deterministic — ids, the
//! signed message, the question hash, padding — is checked byte for byte;
//! a sealed record is random per seal, so it is checked by opening it.
//! `UPDATE=1 cargo test -p gruntas-core --test store` writes the file again.
//!
//! Under `make wasm-test` the vectors run in WebAssembly too, against the
//! core as the browser links it.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::device_chain::{Chain, SignedEntry};
use gruntas_core::e2e::{self, DeviceId, SigningPublic};
use gruntas_core::store::fold::{self, Context, ListRecord};
use gruntas_core::store::intent::{self, PersonKey};
use gruntas_core::store::{self, IdKey, Kind, Pin, Reader, RecordId, Stored};
use gruntas_core::user_key::{UserKey, UserKeys};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("fixtures/store_vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

fn id(v: &Value) -> RecordId {
    RecordId::parse(v.as_str().unwrap()).unwrap()
}

/// The reader's side of the vectors: the verified list and the keys.
struct World {
    chain: Chain,
    keys: UserKeys,
    ids: IdKey,
    person: String,
}

impl World {
    fn from(v: &Value) -> World {
        let entries: Vec<SignedEntry> = v["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| SignedEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signatures"])).unwrap())
            .collect();
        let chain = Chain::verify(&entries, None).unwrap();
        let k = &v["userKeys"];
        let newest = UserKey::from_bytes(
            k["generation"].as_u64().unwrap() as u32,
            unhex(&k["key"]).try_into().unwrap(),
        )
        .unwrap();
        let keys = UserKeys::new(newest, k["wraps"].as_array().unwrap().iter().map(unhex)).unwrap();
        World {
            chain,
            keys,
            ids: IdKey::from_bytes(unhex(&v["idKey"]).try_into().unwrap()),
            person: v["person"].as_str().unwrap().into(),
        }
    }

    fn reader(&self) -> Reader<'_> {
        Reader {
            keys: &self.keys,
            chain: &self.chain,
        }
    }
}

fn stored(r: &Value) -> Stored {
    let kind: Kind = serde_json::from_value(r["kind"].clone()).unwrap();
    Stored {
        id: id(&r["id"]),
        kind,
        version: r["version"].as_u64().unwrap(),
        sealed: unhex(&r["sealed"]),
    }
}

fn pin(p: &Value) -> Option<Pin> {
    (!p.is_null()).then(|| Pin {
        version: p["version"].as_u64().unwrap(),
        hash: unhex(&p["hash"]).try_into().unwrap(),
    })
}

#[test]
fn cs01_every_record_vector_opens_or_is_refused_with_its_own_reason() {
    let v = vectors();
    let w = World::from(&v);
    let cases = v["records"].as_array().unwrap();
    let mut codes = std::collections::BTreeSet::new();
    for c in cases {
        let got = store::open(&stored(c), pin(&c["pin"]).as_ref(), &w.reader());
        match (&c["expect"]["refused"], got) {
            (Value::Null, Ok(o)) => {
                assert_eq!(
                    o.signer.to_string(),
                    c["expect"]["signer"].as_str().unwrap(),
                    "{}",
                    c["case"]
                );
                assert_eq!(
                    o.body,
                    c["expect"]["body"].as_str().unwrap(),
                    "{}",
                    c["case"]
                );
                assert_eq!(
                    o.pin,
                    Pin::of(o.version, &unhex(&c["sealed"])),
                    "{}",
                    c["case"]
                );
            }
            (Value::String(code), Err(r)) => {
                assert_eq!(r.code(), code, "{}: {r}", c["case"]);
                codes.insert(code.clone());
            }
            (want, got) => panic!("{}: wanted {want}, got {got:?}", c["case"]),
        }
    }
    for code in [
        "unlisted_signer",
        "older_generation",
        "rollback",
        "broken_chain",
        "fork",
        "bad_signature",
        "unpadded",
        "record_unreadable",
    ] {
        assert!(codes.contains(code), "no vector is refused {code}");
    }
}

#[test]
fn cs01_ids_messages_hashes_and_padding_are_the_vectors_byte_for_byte() {
    let v = vectors();
    let w = World::from(&v);
    let ids = &v["ids"];
    let device = DeviceId(unhex(&ids["device"]).try_into().unwrap());
    let answer: [u8; 16] = unhex(&ids["answer"]).try_into().unwrap();
    assert_eq!(
        w.ids.session(ids["session"].as_str().unwrap()),
        id(&ids["sessionId"])
    );
    assert_eq!(w.ids.head(&device), id(&ids["headId"]));
    assert_eq!(w.ids.changes(&device, 7), id(&ids["changes7Id"]));
    assert_eq!(w.ids.answer(&answer), id(&ids["answerId"]));
    assert_eq!(
        w.ids.retraction(&answer, &DeviceId([7; 16])),
        id(&ids["retractionId"])
    );
    for p in ids["projects"].as_array().unwrap() {
        let project = w.ids.project(p["remote"].as_str().unwrap());
        match &p["project"] {
            Value::Null => assert_eq!(project, None, "{}", p["remote"]),
            want => {
                let project = project.unwrap_or_else(|| panic!("{} names no project", p["remote"]));
                assert_eq!(
                    e2e::hex(&project.0),
                    want.as_str().unwrap(),
                    "{}",
                    p["remote"]
                );
                assert_eq!(
                    w.ids.list(&project, "cs01"),
                    id(&p["listCs01"]),
                    "{}",
                    p["remote"]
                );
            }
        }
    }
    let m = &v["signedMessage"];
    let got = store::signed_message(
        serde_json::from_value(m["kind"].clone()).unwrap(),
        &id(&m["id"]),
        m["version"].as_u64().unwrap(),
        &unhex(&m["previous"]).try_into().unwrap(),
        &DeviceId(unhex(&m["signer"]).try_into().unwrap()),
        m["body"].as_str().unwrap().as_bytes(),
    );
    assert_eq!(e2e::hex(&got), m["bytes"].as_str().unwrap());
    let q = &v["questionHash"];
    assert_eq!(
        e2e::hex(&intent::question_hash(
            &serde_json::from_value(q["decision"].clone()).unwrap()
        )),
        q["hash"].as_str().unwrap()
    );
    for p in v["padding"].as_array().unwrap() {
        let kind: Kind = serde_json::from_value(p[0].clone()).unwrap();
        assert_eq!(
            kind.padded(p[1].as_u64().unwrap() as usize),
            p[2].as_u64().unwrap() as usize,
            "{p}"
        );
    }
}

#[test]
fn cs01_ssh_and_https_remotes_of_one_repository_give_one_project() {
    let w = World::from(&vectors());
    let names = [
        "git@github.com:Gruntas/Gruntas.git",
        "https://github.com/Gruntas/Gruntas",
        "ssh://git@GitHub.com:22/Gruntas/Gruntas.git",
        "https://user:token@github.com/Gruntas/Gruntas.git/",
    ];
    let projects: Vec<_> = names.iter().map(|n| w.ids.project(n).unwrap()).collect();
    assert!(projects.windows(2).all(|p| p[0] == p[1]), "{projects:?}");
    assert_ne!(
        w.ids.project("git@github.com:gruntas/gruntas.git"),
        Some(projects[0]),
        "the path's case is kept"
    );
    assert_eq!(w.ids.project("/home/me/repo"), None, "no origin, no list");
    assert_ne!(
        IdKey::mint().project(names[0]),
        Some(projects[0]),
        "under another id key, another project"
    );
}

#[test]
fn cs01_every_fold_vector_gives_its_effective_answer() {
    let v = vectors();
    let w = World::from(&v);
    for c in v["fold"].as_array().unwrap() {
        let record: ListRecord = serde_json::from_value(c["record"].clone()).unwrap();
        let list = id(&c["list"]);
        let answers: Vec<intent::Answered> = c["answers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                intent::open_answer(&stored(a), &w.person, &w.ids, &w.reader())
                    .unwrap_or_else(|e| panic!("{}: {e}", c["case"]))
            })
            .collect();
        let keys: Vec<PersonKey> = c["approvalKeys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| PersonKey {
                device: DeviceId(unhex(&k["device"]).try_into().unwrap()),
                key: SigningPublic(unhex(&k["key"]).try_into().unwrap()),
            })
            .collect();
        let cx = Context {
            list: &list,
            holder_device: Some(DeviceId(unhex(&c["holderDevice"]).try_into().unwrap())),
            approval_keys: &keys,
            now: c["now"].as_str().unwrap().parse().unwrap(),
        };
        let got: Vec<Value> = fold::fold(&record, &answers, &cx)
            .iter()
            .map(folded_json)
            .collect();
        assert_eq!(Value::Array(got), c["expect"], "{}", c["case"]);
    }
}

/// Every fold vector's answers, reversed and given twice: the same result
/// (every reader folds alike, whatever order the feed gave them in). And
/// read by a clock well behind the answers' creation, every intent is
/// `invalid`, so a future signed time wins nothing.
#[test]
fn cs01_the_fold_hangs_on_no_order_and_takes_no_future_time() {
    let v = vectors();
    let w = World::from(&v);
    for c in v["fold"].as_array().unwrap() {
        let record: ListRecord = serde_json::from_value(c["record"].clone()).unwrap();
        let list = id(&c["list"]);
        let answers: Vec<intent::Answered> = c["answers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| intent::open_answer(&stored(a), &w.person, &w.ids, &w.reader()).unwrap())
            .collect();
        let keys: Vec<PersonKey> = c["approvalKeys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| PersonKey {
                device: DeviceId(unhex(&k["device"]).try_into().unwrap()),
                key: SigningPublic(unhex(&k["key"]).try_into().unwrap()),
            })
            .collect();
        let now: jiff::Timestamp = c["now"].as_str().unwrap().parse().unwrap();
        let cx = Context {
            list: &list,
            holder_device: Some(DeviceId(unhex(&c["holderDevice"]).try_into().unwrap())),
            approval_keys: &keys,
            now,
        };
        let mut shuffled: Vec<_> = answers.iter().rev().cloned().collect();
        shuffled.extend(answers.iter().cloned());
        assert_eq!(
            fold::fold(&record, &shuffled, &cx),
            fold::fold(&record, &answers, &cx),
            "{}",
            c["case"]
        );

        // Withdrawn, a decision takes no answer, even one ruled applied.
        let mut withdrawn = record.clone();
        withdrawn
            .decisions
            .iter_mut()
            .for_each(|d| d.state = gruntas_core::lists::DecisionState::Withdrawn);
        for f in fold::fold(&withdrawn, &answers, &cx) {
            assert!(
                f.effective.is_none() && f.queued.is_empty() && f.replaced.is_empty(),
                "{}: {f:?}",
                c["case"]
            );
            assert!(
                f.ignored.iter().all(|(_, r)| r.code() == "closed"),
                "{}: {f:?}",
                c["case"]
            );
        }

        let earliest = answers
            .iter()
            .filter_map(|a| match &a.what {
                intent::Answer::Intent { intent, .. } => {
                    Some(intent.created_at.parse::<jiff::Timestamp>().unwrap())
                }
                intent::Answer::Retraction { .. } => None,
            })
            .min();
        let Some(earliest) = earliest else { continue };
        let behind = Context {
            now: earliest - jiff::SignedDuration::from_hours(1),
            ..cx
        };
        for f in fold::fold(&record, &answers, &behind) {
            if f.effective.as_ref().is_some_and(|e| e.applied) {
                continue;
            }
            assert!(
                f.effective.is_none() && f.queued.is_empty(),
                "{}: {f:?}",
                c["case"]
            );
            assert!(
                f.ignored.iter().all(|(_, r)| matches!(
                    r.code(),
                    "invalid" | "already_applied" | "closed" | "question_changed"
                )),
                "{}: {f:?}",
                c["case"]
            );
        }
    }
}

/// A fold's result as the vectors write it.
fn folded_json(f: &fold::Folded) -> Value {
    json!({
        "decision": f.decision,
        "effective": f.effective.as_ref().map(|e| json!({"answer": e.answer, "choice": e.choice, "by": e.by, "applied": e.applied})),
        "queued": f.queued,
        "replaced": f.replaced,
        "ignored": f.ignored.iter().map(|(a, r)| json!([a, r.code()])).collect::<Vec<_>>(),
    })
}

/// The answer records a fold vector names, refused at open when they are
/// not what they say: an intent moved to another answer's id.
#[test]
fn cs01_an_intent_under_another_answers_id_is_refused() {
    let v = vectors();
    let w = World::from(&v);
    let c = &v["fold"][0]["answers"][0];
    let mut moved = stored(c);
    moved.id = w.ids.answer(&[9; 16]);
    assert_eq!(
        intent::open_answer(&moved, &w.person, &w.ids, &w.reader())
            .unwrap_err()
            .code(),
        "record_unreadable",
        "the seal binds the id"
    );
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    //! What only runs natively: the id key against the person records'
    //! conditional write, a rotation, and writing the vectors.

    use super::*;
    use gruntas_core::assistant::fake::{MemoryRegistry, Person};
    use gruntas_core::assistant::{
        Fetched, PutError, RecordKind, RecordStore, StoreRefusal, Stored as Row,
    };
    use gruntas_core::device_chain::{Change, Kind as DeviceKind, Subject};
    use gruntas_core::e2e::SigningKey;
    use gruntas_core::lists::Choice;
    use gruntas_core::store::Writer;
    use gruntas_core::store::id_key;
    use std::cell::Cell;

    /// A registry that, the first time, answers a read as though no id key
    /// were there: two devices both see none, as when they mint at once.
    struct Racing<S> {
        inner: S,
        unseen: Cell<bool>,
    }

    impl<S: RecordStore> RecordStore for Racing<S> {
        fn put(
            &self,
            kind: RecordKind,
            sealed: &[u8],
            revision: u64,
            replaces: u64,
        ) -> Result<Row, PutError> {
            self.inner.put(kind, sealed, revision, replaces)
        }
        fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
            if self.unseen.replace(false) {
                return Ok(Fetched::Absent);
            }
            self.inner.get(kind, known)
        }
    }

    fn writer<'a>(p: &'a Person, name: &str) -> Writer<'a> {
        let d = p.device(name);
        Writer {
            device: d.id(),
            signing: &d.signing,
            keys: &p.keys,
            current_generation: p.chain.generation(),
        }
    }

    #[test]
    fn cs01_two_devices_minting_the_id_key_at_once_end_with_one() {
        let p = Person::new("user-1", &["alpha", "bravo"]);
        let registry = MemoryRegistry::new();
        let r = Reader {
            keys: &p.keys,
            chain: &p.chain,
        };
        let a = Racing {
            inner: registry.as_device(p.device("alpha").id()),
            unseen: Cell::new(true),
        };
        let b = Racing {
            inner: registry.as_device(p.device("bravo").id()),
            unseen: Cell::new(true),
        };
        let (ka, ra) = id_key::establish(&a, &p.id, &writer(&p, "alpha"), &r).unwrap();
        let (kb, rb) = id_key::establish(&b, &p.id, &writer(&p, "bravo"), &r).unwrap();
        assert_eq!((ka.clone(), ra), (kb, rb), "the loser adopts the winner's");
        assert_eq!(registry.row(RecordKind::StoreIdKey).unwrap().revision, 1);
        let (again, _) = id_key::establish(
            &registry.as_device(p.device("bravo").id()),
            &p.id,
            &writer(&p, "bravo"),
            &r,
        )
        .unwrap();
        assert_eq!(again, ka, "a later device reads the one there");
    }

    #[test]
    fn cs01_rotating_the_user_key_leaves_every_record_id_unchanged() {
        let mut p = Person::new("user-1", &["alpha", "bravo", "charlie"]);
        let registry = MemoryRegistry::new();
        let alpha = registry.as_device(p.device("alpha").id());
        let (key, revision) = id_key::establish(
            &alpha,
            &p.id,
            &writer(&p, "alpha"),
            &Reader {
                keys: &p.keys,
                chain: &p.chain,
            },
        )
        .unwrap();
        let project = key.project("git@github.com:gruntas/gruntas.git").unwrap();
        let before = [
            key.list(&project, "cs01"),
            key.session("s-1"),
            key.head(&p.device("bravo").id()),
        ];
        let list_v1 = store::seal(
            &store::Write {
                kind: Kind::List,
                id: before[0],
                version: 1,
                previous: None,
                body: b"{\"v\":1}",
            },
            &writer(&p, "bravo"),
        )
        .unwrap();
        let answer_v1 = store::seal(
            &store::Write {
                kind: Kind::Answer,
                id: key.answer(&[5; 16]),
                version: 1,
                previous: None,
                body: b"{\"a\":1}",
            },
            &writer(&p, "bravo"),
        )
        .unwrap();
        let charlies = store::seal(
            &store::Write {
                kind: Kind::Answer,
                id: key.answer(&[6; 16]),
                version: 1,
                previous: None,
                body: b"{\"a\":2}",
            },
            &writer(&p, "charlie"),
        )
        .unwrap();

        // Charlie is removed: the user key goes to generation 2.
        let charlie = p.device("charlie");
        let removed = Subject {
            kind: DeviceKind::Device,
            name: "charlie".into(),
            os: "linux".into(),
            device: charlie.key.public(),
            signing: charlie.signing.public(),
        };
        let first = &p.devices[0];
        let (chain, batch) = p
            .chain
            .batch(
                p.keys.newest(),
                vec![Change::Remove(removed)],
                first.id(),
                &first.signing,
                1_790_000_100,
            )
            .unwrap();
        p.chain = chain;
        p.keys = UserKeys::new(batch.newest, batch.links).unwrap();
        assert_eq!(p.chain.generation(), 2);

        let r = Reader {
            keys: &p.keys,
            chain: &p.chain,
        };
        let revision = id_key::rewrap(&alpha, &key, revision, &p.id, &writer(&p, "alpha")).unwrap();
        let row = registry.row(RecordKind::StoreIdKey).unwrap();
        assert_eq!(row.revision, revision);
        assert_eq!(
            e2e::person_generation(&row.sealed).unwrap(),
            2,
            "rewrapped under the new generation"
        );
        let reread = id_key::open(&row.sealed, row.revision, &p.id, &r).unwrap();
        let project = reread
            .project("https://github.com/gruntas/gruntas")
            .unwrap();
        assert_eq!(
            [
                reread.list(&project, "cs01"),
                reread.session("s-1"),
                reread.head(&p.device("bravo").id())
            ],
            before,
            "every id as it was"
        );

        // A record sealed before the rotation is refused until resealed;
        // resealed at the next version, it chains on from the old one.
        let old = Stored {
            id: before[0],
            kind: Kind::List,
            version: 1,
            sealed: list_v1.bytes.clone(),
        };
        assert_eq!(
            store::open(&old, None, &r).unwrap_err().code(),
            "older_generation"
        );
        let list_v2 = store::seal(
            &store::Write {
                kind: Kind::List,
                id: before[0],
                version: 2,
                previous: Some(&list_v1.bytes),
                body: b"{\"v\":2}",
            },
            &writer(&p, "bravo"),
        )
        .unwrap();
        let opened = store::open(
            &Stored {
                id: before[0],
                kind: Kind::List,
                version: 2,
                sealed: list_v2.bytes,
            },
            Some(&list_v1.pin),
            &r,
        )
        .unwrap();
        assert_eq!(opened.body, "{\"v\":2}");

        // An answer is written once, so it cannot be resealed: one sealed
        // before the rotation still opens while its signer is listed.
        let answer = Stored {
            id: key.answer(&[5; 16]),
            kind: Kind::Answer,
            version: 1,
            sealed: answer_v1.bytes,
        };
        assert_eq!(store::open(&answer, None, &r).unwrap().generation, 1);
        let by_charlie = Stored {
            id: key.answer(&[6; 16]),
            kind: Kind::Answer,
            version: 1,
            sealed: charlies.bytes,
        };
        assert_eq!(
            store::open(&by_charlie, None, &r).unwrap_err().code(),
            "unlisted_signer",
            "a removed device's answer does not"
        );
    }

    #[test]
    fn cs01_a_list_write_over_the_cap_is_refused_naming_it() {
        let p = Person::new("user-1", &["alpha"]);
        let body = serde_json::to_vec(&json!({"notes": "x".repeat(store::MAX_SEALED)})).unwrap();
        let err = store::seal(
            &store::Write {
                kind: Kind::List,
                id: RecordId([1; 32]),
                version: 1,
                previous: None,
                body: &body,
            },
            &writer(&p, "alpha"),
        )
        .unwrap_err();
        assert_eq!(err.code(), "too_large");
        assert!(err.to_string().contains("262144"), "{err}");
    }

    #[test]
    fn cs01_every_kind_seals_to_its_padded_size() {
        let p = Person::new("user-1", &["alpha"]);
        for kind in Kind::ALL {
            for n in [0, 900, 1500, 5000] {
                let body = serde_json::to_vec(&json!({"pad": "y".repeat(n)})).unwrap();
                let (version, previous) = (1, None);
                let s = store::seal(
                    &store::Write {
                        kind,
                        id: RecordId([2; 32]),
                        version,
                        previous,
                        body: &body,
                    },
                    &writer(&p, "alpha"),
                )
                .unwrap();
                assert_eq!(kind.padded(s.bytes.len()), s.bytes.len(), "{kind:?} {n}");
                assert!(s.bytes.len() >= store::PAD_UNIT);
            }
        }
        assert_eq!(
            store::seal(
                &store::Write {
                    kind: Kind::Answer,
                    id: RecordId([2; 32]),
                    version: 2,
                    previous: Some(b"x"),
                    body: b"{}"
                },
                &writer(&p, "alpha")
            )
            .unwrap_err()
            .code(),
            "broken_chain",
            "an answer is written once"
        );
    }

    /// Writes `fixtures/store_vectors.json` when `UPDATE=1`; otherwise
    /// checks that the deterministic part of the file is what this build
    /// derives, so a change to an id or a message fails here first.
    #[test]
    fn cs01_the_vectors_file_is_current() {
        let fresh = generate::vectors();
        if std::env::var("UPDATE").as_deref() == Ok("1") {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/store_vectors.json"
            );
            std::fs::write(path, serde_json::to_string_pretty(&fresh).unwrap() + "\n").unwrap();
            return;
        }
        let on_file = vectors();
        for k in ["ids", "signedMessage", "questionHash", "padding"] {
            let w = World::from(&on_file);
            let mine = generate::deterministic(&w.ids);
            assert_eq!(
                mine[k], on_file[k],
                "{k}: run UPDATE=1 cargo test -p gruntas-core --test store"
            );
        }
        let cases = |v: &Value, k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|c| c["case"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cases(&fresh, "records"),
            cases(&on_file, "records"),
            "run UPDATE=1 cargo test -p gruntas-core --test store"
        );
        assert_eq!(
            cases(&fresh, "fold"),
            cases(&on_file, "fold"),
            "run UPDATE=1 cargo test -p gruntas-core --test store"
        );
        let expects = |v: &Value| {
            v["fold"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["expect"].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            expects(&fresh),
            expects(&on_file),
            "run UPDATE=1 cargo test -p gruntas-core --test store"
        );
    }

    mod generate {
        use super::*;
        use gruntas_core::lists::{
            Answer, Answerer, Decision, DecisionOption, DecisionState, Holder, List, ListState,
        };
        use gruntas_core::protocol::OriginKind;
        use gruntas_core::store::fold::{Ruling, Verdict};
        use gruntas_core::store::intent::{AnswerIntent, IntentOrigin};

        const T: u64 = 1_790_000_000;

        struct Dev {
            name: &'static str,
            kind: DeviceKind,
            key: e2e::DeviceKey,
            signing: SigningKey,
        }

        impl Dev {
            fn new(name: &'static str, kind: DeviceKind) -> Dev {
                Dev {
                    name,
                    kind,
                    key: e2e::DeviceKey::generate(),
                    signing: SigningKey::generate(),
                }
            }
            fn subject(&self) -> Subject {
                Subject {
                    kind: self.kind,
                    name: self.name.into(),
                    os: if self.kind == DeviceKind::Browser {
                        String::new()
                    } else {
                        "linux".into()
                    },
                    device: self.key.public(),
                    signing: self.signing.public(),
                }
            }
            fn id(&self) -> DeviceId {
                self.key.id()
            }
        }

        struct Gen {
            alpha: Dev,
            bravo: Dev,
            charlie: Dev,
            phone: Dev,
            stranger: Dev,
            approval: SigningKey,
            stray_approval: SigningKey,
            chain: Chain,
            entries: Vec<SignedEntry>,
            keys: UserKeys,
            old_keys: UserKeys,
            ids: IdKey,
        }

        impl Gen {
            fn new() -> Gen {
                let (alpha, bravo, charlie, phone, stranger) = (
                    Dev::new("alpha", DeviceKind::Device),
                    Dev::new("bravo", DeviceKind::Device),
                    Dev::new("charlie", DeviceKind::Device),
                    Dev::new("phone", DeviceKind::Browser),
                    Dev::new("stranger", DeviceKind::Device),
                );
                let (chain, start) =
                    Chain::start(alpha.subject(), &alpha.signing, None, T).unwrap();
                let mut entries = start.entries.clone();
                let (chain, added) = chain
                    .batch(
                        &start.newest,
                        vec![
                            Change::Add(bravo.subject()),
                            Change::Add(charlie.subject()),
                            Change::Add(phone.subject()),
                        ],
                        alpha.id(),
                        &alpha.signing,
                        T + 1,
                    )
                    .unwrap();
                entries.extend(added.entries);
                let (chain, removed) = chain
                    .batch(
                        &start.newest,
                        vec![Change::Remove(charlie.subject())],
                        alpha.id(),
                        &alpha.signing,
                        T + 2,
                    )
                    .unwrap();
                entries.extend(removed.entries);
                let keys = UserKeys::new(removed.newest, removed.links).unwrap();
                let old_keys = UserKeys::new(start.newest, []).unwrap();
                Gen {
                    alpha,
                    bravo,
                    charlie,
                    phone,
                    stranger,
                    approval: SigningKey::generate(),
                    stray_approval: SigningKey::generate(),
                    chain,
                    entries,
                    keys,
                    old_keys,
                    ids: IdKey::mint(),
                }
            }

            fn writer<'a>(&'a self, d: &'a Dev) -> Writer<'a> {
                Writer {
                    device: d.id(),
                    signing: &d.signing,
                    keys: &self.keys,
                    current_generation: self.chain.generation(),
                }
            }
        }

        fn rec(
            case: &str,
            kind: Kind,
            id: RecordId,
            version: u64,
            sealed: &[u8],
            pin: Option<Pin>,
            expect: Value,
        ) -> Value {
            json!({"case": case, "kind": kind, "id": id.to_string(), "version": version, "sealed": e2e::hex(sealed), "pin": pin.map(|p| json!({"version": p.version, "hash": e2e::hex(&p.hash)})), "expect": expect})
        }

        fn ok(signer: &Dev, body: &str) -> Value {
            json!({"signer": signer.id().to_string(), "body": body})
        }

        fn refused(code: &str) -> Value {
            json!({"refused": code})
        }

        pub fn deterministic(ids: &IdKey) -> Value {
            let device = DeviceId([0x11; 16]);
            let answer = [0x22; 16];
            let remotes = [
                "git@github.com:Gruntas/Gruntas.git",
                "https://github.com/Gruntas/Gruntas",
                "ssh://git@github.com/Gruntas/Gruntas.git",
                "https://github.com/gruntas/gruntas.git",
                "/home/me/repo",
            ];
            let projects: Vec<Value> = remotes
                .iter()
                .map(|r| match ids.project(r) {
                    Some(p) => json!({"remote": r, "project": e2e::hex(&p.0), "listCs01": ids.list(&p, "cs01").to_string()}),
                    None => json!({"remote": r, "project": null}),
                })
                .collect();
            let decision = sample_decision("d-0", true);
            let body = "{\"hello\":\"store\"}";
            let message = store::signed_message(
                Kind::List,
                &RecordId([0x33; 32]),
                2,
                &[0x44; 32],
                &device,
                body.as_bytes(),
            );
            json!({
                "ids": {"device": device.to_string(), "answer": e2e::hex(&answer), "session": "0190f3c2-0000-7000-8000-000000000001",
                    "sessionId": ids.session("0190f3c2-0000-7000-8000-000000000001").to_string(), "headId": ids.head(&device).to_string(),
                    "changes7Id": ids.changes(&device, 7).to_string(), "answerId": ids.answer(&answer).to_string(), "retractionId": ids.retraction(&answer, &DeviceId([7; 16])).to_string(), "projects": projects},
                "signedMessage": {"kind": Kind::List, "id": RecordId([0x33; 32]).to_string(), "version": 2, "previous": e2e::hex(&[0x44; 32]), "signer": device.to_string(), "body": body, "bytes": e2e::hex(&message)},
                "questionHash": {"decision": decision, "hash": e2e::hex(&intent::question_hash(&decision))},
                "padding": [[Kind::Session, 1, 1024], [Kind::Session, 1024, 1024], [Kind::Session, 1025, 2048], [Kind::Answer, 3000, 3072], [Kind::Head, 0, 1024], [Kind::List, 1, 1024], [Kind::List, 1025, 2048], [Kind::List, 3000, 4096], [Kind::Changes, 40000, 65536], [Kind::List, 262144, 262144]],
            })
        }

        fn sample_decision(id: &str, reversible: bool) -> Decision {
            Decision {
                id: id.into(),
                key: format!("key-{id}"),
                project: "github.com/gruntas/gruntas".into(),
                list: "cs01".into(),
                task: None,
                kind: None,
                question: "Which store?".into(),
                context: None,
                options: ["central", "per machine"]
                    .iter()
                    .zip(gruntas_core::lists::OPTION_IDS)
                    .map(|(l, i)| DecisionOption {
                        id: i.into(),
                        label: l.to_string(),
                    })
                    .collect(),
                recommendation: None,
                reversible,
                evidence: Vec::new(),
                blocks: Vec::new(),
                opened_by: "0190f3c2-0000-7000-8000-0000000000aa".into(),
                opened_at: "2026-12-04T08:00:00Z".into(),
                state: DecisionState::Open,
                answer: None,
                resolved_at: None,
                asked_again: None,
                permission: None,
                group: None,
            }
        }

        fn sample_list() -> List {
            List {
                project: "github.com/gruntas/gruntas".into(),
                key: "cs01".into(),
                title: "Central state".into(),
                reference: None,
                state: ListState::Working,
                holder: Holder {
                    session: "0190f3c2-0000-7000-8000-0000000000bb".into(),
                    started_by: None,
                    since: "2026-12-04T07:00:00Z".into(),
                    health: None,
                    last_activity: None,
                },
                pr: None,
                tasks: Vec::new(),
                created_at: "2026-12-04T07:00:00Z".into(),
                updated_at: "2026-12-04T08:00:00Z".into(),
                finished_at: None,
            }
        }

        /// One answer a fold case holds.
        struct A<'a> {
            by: &'a Dev,
            person: bool,
            approval: Option<&'a SigningKey>,
            verified: bool,
            decision: &'a Decision,
            choice: Choice,
            created: &'a str,
            answer: [u8; 16],
            question: Option<[u8; 32]>,
            /// Sealed under generation 1, before charlie's removal.
            old: bool,
        }

        impl<'a> A<'a> {
            fn new(by: &'a Dev, decision: &'a Decision, n: u8, created: &'a str) -> A<'a> {
                A {
                    by,
                    person: false,
                    approval: None,
                    verified: false,
                    decision,
                    choice: Choice::Option("a".into()),
                    created,
                    answer: [n; 16],
                    question: None,
                    old: false,
                }
            }
            fn person(mut self, approval: Option<&'a SigningKey>) -> Self {
                self.person = true;
                self.approval = approval;
                self
            }
            fn id(&self) -> String {
                e2e::hex(&self.answer)
            }
        }

        fn seal_answer(g: &Gen, list: &RecordId, a: &A<'_>) -> Value {
            let created: jiff::Timestamp = a.created.parse().unwrap();
            let not_after =
                jiff::Timestamp::from_second(created.as_second() + intent::INTENT_SECONDS).unwrap();
            let i = AnswerIntent {
                format: intent::INTENT_V1,
                user: "user-1".into(),
                list: list.to_string(),
                decision: a.decision.id.clone(),
                question: e2e::hex(
                    &a.question
                        .unwrap_or_else(|| intent::question_hash(a.decision)),
                ),
                choice: a.choice.clone(),
                device: a.by.id().to_string(),
                origin: IntentOrigin {
                    kind: if a.person {
                        OriginKind::Person
                    } else {
                        OriginKind::Agent
                    },
                    session: (!a.person).then(|| "0190f3c2-0000-7000-8000-0000000000cc".into()),
                    attended: true,
                    via: None,
                    role: None,
                    ancestry: Vec::new(),
                },
                basis: None,
                generation: if a.old { 1 } else { 2 },
                answer: a.id(),
                created_at: a.created.into(),
                not_after: not_after.to_string(),
                verified: a.verified,
            };
            let old = Writer {
                device: a.by.id(),
                signing: &a.by.signing,
                keys: &g.old_keys,
                current_generation: 1,
            };
            let (id, s) = intent::seal_intent(
                &i,
                a.approval,
                &g.ids,
                &if a.old { old } else { g.writer(a.by) },
            )
            .unwrap();
            json!({"kind": Kind::Answer, "id": id.to_string(), "version": 1, "sealed": e2e::hex(&s.bytes)})
        }

        fn seal_retraction(g: &Gen, by: &Dev, of: &A<'_>) -> Value {
            let (id, s) = intent::seal_retraction(
                &of.id(),
                &of.decision.id,
                "2026-12-04T09:30:00Z",
                &g.ids,
                &g.writer(by),
            )
            .unwrap();
            json!({"kind": Kind::Retraction, "id": id.to_string(), "version": 1, "sealed": e2e::hex(&s.bytes)})
        }

        fn ruling(a: &A<'_>, verdict: Verdict, by: &Dev) -> Ruling {
            Ruling {
                answer: a.id(),
                decision: a.decision.id.clone(),
                verdict,
                by: by.id().to_string(),
                at: "2026-12-04T09:45:00Z".into(),
            }
        }

        fn eff(a: &A<'_>, by: &str, applied: bool) -> Value {
            json!({"answer": a.id(), "choice": a.choice, "by": by, "applied": applied})
        }

        fn fold_case(
            g: &Gen,
            case: &str,
            decisions: Vec<Decision>,
            rulings: Vec<Ruling>,
            answers: Vec<Value>,
            now: &str,
            expect: Value,
        ) -> Value {
            let list = g.ids.list(
                &g.ids.project("git@github.com:gruntas/gruntas.git").unwrap(),
                "cs01",
            );
            let record = ListRecord {
                list: sample_list(),
                decisions,
                rulings,
            };
            json!({"case": case, "list": list.to_string(), "record": record, "answers": answers, "holderDevice": g.bravo.id().to_string(),
                "approvalKeys": [{"device": g.phone.id().to_string(), "key": e2e::hex(&g.approval.public().0)}], "now": now, "expect": expect})
        }

        fn folded(
            decision: &str,
            effective: Value,
            queued: Vec<String>,
            replaced: Vec<String>,
            ignored: Vec<(String, &str)>,
        ) -> Value {
            json!({"decision": decision, "effective": effective, "queued": queued, "replaced": replaced, "ignored": ignored.into_iter().map(|(a, c)| json!([a, c])).collect::<Vec<_>>()})
        }

        pub fn vectors() -> Value {
            let g = Gen::new();
            let w_old = Writer {
                device: g.alpha.id(),
                signing: &g.alpha.signing,
                keys: &g.old_keys,
                current_generation: 1,
            };
            let list_id = g.ids.list(
                &g.ids.project("git@github.com:gruntas/gruntas.git").unwrap(),
                "cs01",
            );
            let session_id = g.ids.session("0190f3c2-0000-7000-8000-000000000001");
            let write = |kind, id, version, previous, body: &str, by: &Writer<'_>| {
                store::seal(
                    &store::Write {
                        kind,
                        id,
                        version,
                        previous,
                        body: body.as_bytes(),
                    },
                    by,
                )
                .unwrap()
            };
            let (b1, b2, b2x) = (
                "{\"title\":\"one\"}",
                "{\"title\":\"two\"}",
                "{\"title\":\"forked\"}",
            );
            let v1 = write(Kind::List, list_id, 1, None, b1, &g.writer(&g.bravo));
            let v2 = write(
                Kind::List,
                list_id,
                2,
                Some(&v1.bytes),
                b2,
                &g.writer(&g.bravo),
            );
            let v2_fork = write(
                Kind::List,
                list_id,
                2,
                Some(&v1.bytes),
                b2x,
                &g.writer(&g.alpha),
            );
            let v2_unchained = write(
                Kind::List,
                list_id,
                2,
                Some(b"some other version"),
                b2,
                &g.writer(&g.bravo),
            );
            let session = write(
                Kind::Session,
                session_id,
                1,
                None,
                "{\"state\":\"working\"}",
                &g.writer(&g.alpha),
            );
            let stranger = write(
                Kind::Session,
                session_id,
                1,
                None,
                "{\"state\":\"working\"}",
                &g.writer(&g.stranger),
            );
            let removed = write(
                Kind::Session,
                session_id,
                1,
                None,
                "{\"state\":\"working\"}",
                &g.writer(&g.charlie),
            );
            let old = write(
                Kind::Session,
                session_id,
                1,
                None,
                "{\"state\":\"working\"}",
                &w_old,
            );
            let forged = write(
                Kind::Session,
                session_id,
                1,
                None,
                "{\"state\":\"working\"}",
                &Writer {
                    device: g.alpha.id(),
                    signing: &g.bravo.signing,
                    keys: &g.keys,
                    current_generation: 2,
                },
            );
            let head_body = store::head::Head {
                device: g.alpha.id().to_string(),
                published_at: "2026-12-04T09:00:00Z".into(),
                records: vec![store::head::HeadEntry {
                    id: session_id.to_string(),
                    kind: Kind::Session,
                    version: 1,
                }],
            };
            let (head_id, head) =
                store::head::seal_head(&head_body, 1, None, &g.ids, &g.writer(&g.alpha)).unwrap();
            let head_json = serde_json::to_string(&head_body).unwrap();
            let mut short = session.bytes.clone();
            short.truncate(1000);
            let records = vec![
                rec(
                    "a session record opens",
                    Kind::Session,
                    session_id,
                    1,
                    &session.bytes,
                    None,
                    ok(&g.alpha, "{\"state\":\"working\"}"),
                ),
                rec(
                    "a list's first version opens with no pin",
                    Kind::List,
                    list_id,
                    1,
                    &v1.bytes,
                    None,
                    ok(&g.bravo, b1),
                ),
                rec(
                    "the next version chains from the pinned one",
                    Kind::List,
                    list_id,
                    2,
                    &v2.bytes,
                    Some(v1.pin),
                    ok(&g.bravo, b2),
                ),
                rec(
                    "the pinned version again opens",
                    Kind::List,
                    list_id,
                    2,
                    &v2.bytes,
                    Some(v2.pin),
                    ok(&g.bravo, b2),
                ),
                rec(
                    "a version past the next is taken: the ones between are gone",
                    Kind::List,
                    list_id,
                    2,
                    &v2.bytes,
                    Some(Pin {
                        version: 0,
                        hash: [0; 32],
                    }),
                    ok(&g.bravo, b2),
                ),
                rec(
                    "a head opens",
                    Kind::Head,
                    head_id,
                    1,
                    &head.bytes,
                    None,
                    ok(&g.alpha, &head_json),
                ),
                rec(
                    "a lower version than the pin is a rollback",
                    Kind::List,
                    list_id,
                    1,
                    &v1.bytes,
                    Some(v2.pin),
                    refused("rollback"),
                ),
                rec(
                    "bytes older than the pin served as a later version are a rollback",
                    Kind::List,
                    list_id,
                    3,
                    &v1.bytes,
                    Some(v2.pin),
                    refused("rollback"),
                ),
                rec(
                    "the pinned version with other bytes is a fork",
                    Kind::List,
                    list_id,
                    2,
                    &v2_fork.bytes,
                    Some(v2.pin),
                    refused("fork"),
                ),
                rec(
                    "the next version not chaining from the pin is a broken chain",
                    Kind::List,
                    list_id,
                    2,
                    &v2_unchained.bytes,
                    Some(v1.pin),
                    refused("broken_chain"),
                ),
                rec(
                    "a signer never on the list",
                    Kind::Session,
                    session_id,
                    1,
                    &stranger.bytes,
                    None,
                    refused("unlisted_signer"),
                ),
                rec(
                    "a signer removed from the list",
                    Kind::Session,
                    session_id,
                    1,
                    &removed.bytes,
                    None,
                    refused("unlisted_signer"),
                ),
                rec(
                    "sealed under an older generation",
                    Kind::Session,
                    session_id,
                    1,
                    &old.bytes,
                    None,
                    refused("older_generation"),
                ),
                rec(
                    "signed by another device's key",
                    Kind::Session,
                    session_id,
                    1,
                    &forged.bytes,
                    None,
                    refused("bad_signature"),
                ),
                rec(
                    "served under another id",
                    Kind::Session,
                    g.ids.session("another"),
                    1,
                    &session.bytes,
                    None,
                    refused("record_unreadable"),
                ),
                rec(
                    "served as another kind",
                    Kind::Head,
                    session_id,
                    1,
                    &session.bytes,
                    None,
                    refused("record_unreadable"),
                ),
                rec(
                    "served at another version",
                    Kind::List,
                    list_id,
                    3,
                    &v2.bytes,
                    None,
                    refused("record_unreadable"),
                ),
                rec(
                    "cut short of its padding",
                    Kind::Session,
                    session_id,
                    1,
                    &short,
                    None,
                    refused("unpadded"),
                ),
            ];

            // The fold.
            let d = sample_decision("d-1", true);
            let hard = sample_decision("d-2", false);
            let mut applied_d = sample_decision("d-3", true);
            let mut withdrawn = sample_decision("d-4", true);
            withdrawn.state = DecisionState::Withdrawn;
            let agent = A::new(&g.alpha, &d, 1, "2026-12-04T09:00:00Z");
            let phone = A {
                choice: Choice::Option("b".into()),
                ..A::new(&g.phone, &d, 2, "2026-12-04T09:10:00Z").person(Some(&g.approval))
            };
            let terminal = A {
                choice: Choice::Option("a".into()),
                ..A::new(&g.bravo, &d, 3, "2026-12-04T09:20:00Z").person(None)
            };
            let daemon_person = A::new(&g.alpha, &d, 4, "2026-12-04T09:05:00Z").person(None);
            let mut cases = vec![
                fold_case(
                    &g,
                    "a person's answer stands over an agent's the holder accepted, until applied",
                    vec![d.clone()],
                    vec![ruling(&agent, Verdict::Accepted, &g.bravo)],
                    vec![
                        seal_answer(&g, &list_id, &agent),
                        seal_answer(&g, &list_id, &phone),
                    ],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        eff(&phone, "person", false),
                        vec![],
                        vec![agent.id()],
                        vec![]
                    )]),
                ),
                fold_case(
                    &g,
                    "the later person's answer stands over the earlier",
                    vec![d.clone()],
                    vec![],
                    vec![
                        seal_answer(&g, &list_id, &phone),
                        seal_answer(&g, &list_id, &terminal),
                    ],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        eff(&terminal, "person", false),
                        vec![],
                        vec![phone.id()],
                        vec![]
                    )]),
                ),
                fold_case(
                    &g,
                    "a person's answer from another machine's daemon is an agent's, queued for a ruling",
                    vec![d.clone()],
                    vec![],
                    vec![seal_answer(&g, &list_id, &daemon_person)],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![daemon_person.id()],
                        vec![],
                        vec![]
                    )]),
                ),
                fold_case(
                    &g,
                    "an agent's answer counts only once ruled accepted",
                    vec![d.clone()],
                    vec![],
                    vec![seal_answer(&g, &list_id, &agent)],
                    "2026-12-04T10:00:00Z",
                    json!([folded("d-1", Value::Null, vec![agent.id()], vec![], vec![])]),
                ),
                fold_case(
                    &g,
                    "an agent's answer the holder refused reads the ruling's reason",
                    vec![d.clone()],
                    vec![ruling(
                        &agent,
                        Verdict::Refused {
                            reason: "decide is children".into(),
                        },
                        &g.bravo,
                    )],
                    vec![seal_answer(&g, &list_id, &agent)],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(agent.id(), "refused")]
                    )]),
                ),
                fold_case(
                    &g,
                    "an intent with another question's hash is ignored",
                    vec![d.clone()],
                    vec![],
                    vec![seal_answer(
                        &g,
                        &list_id,
                        &A {
                            question: Some([7; 32]),
                            ..A::new(&g.phone, &d, 5, "2026-12-04T09:10:00Z")
                                .person(Some(&g.approval))
                        },
                    )],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(e2e::hex(&[5; 16]), "question_changed")]
                    )]),
                ),
                fold_case(
                    &g,
                    "an intent past its notAfter is ignored",
                    vec![d.clone()],
                    vec![],
                    vec![seal_answer(&g, &list_id, &phone)],
                    "2026-12-12T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(phone.id(), "expired")]
                    )]),
                ),
                fold_case(
                    &g,
                    "free text from a remote surface needs the fresh passkey or Face ID",
                    vec![d.clone()],
                    vec![],
                    vec![seal_answer(
                        &g,
                        &list_id,
                        &A {
                            choice: Choice::Text("use the registry".into()),
                            ..A::new(&g.phone, &d, 6, "2026-12-04T09:10:00Z")
                                .person(Some(&g.approval))
                        },
                    )],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(e2e::hex(&[6; 16]), "step_up_required")]
                    )]),
                ),
                {
                    let unverified = A::new(&g.phone, &hard, 7, "2026-12-04T09:10:00Z")
                        .person(Some(&g.approval));
                    let verified = A {
                        verified: true,
                        ..A::new(&g.phone, &hard, 8, "2026-12-04T09:11:00Z")
                            .person(Some(&g.approval))
                    };
                    fold_case(
                        &g,
                        "an answer to a decision not marked reversible needs it too, and stands with it",
                        vec![hard.clone()],
                        vec![],
                        vec![
                            seal_answer(&g, &list_id, &unverified),
                            seal_answer(&g, &list_id, &verified),
                        ],
                        "2026-12-04T10:00:00Z",
                        json!([folded(
                            "d-2",
                            eff(&verified, "person", false),
                            vec![],
                            vec![],
                            vec![(unverified.id(), "step_up_required")]
                        )]),
                    )
                },
                {
                    let stray = A::new(&g.phone, &d, 9, "2026-12-04T09:10:00Z")
                        .person(Some(&g.stray_approval));
                    fold_case(
                        &g,
                        "an approval by a key the reader does not take",
                        vec![d.clone()],
                        vec![],
                        vec![seal_answer(&g, &list_id, &stray)],
                        "2026-12-04T10:00:00Z",
                        json!([folded(
                            "d-1",
                            Value::Null,
                            vec![],
                            vec![],
                            vec![(stray.id(), "approval_invalid")]
                        )]),
                    )
                },
                fold_case(
                    &g,
                    "a retraction by its sender before a ruling removes the intent",
                    vec![d.clone()],
                    vec![],
                    vec![
                        seal_answer(&g, &list_id, &agent),
                        seal_retraction(&g, &g.alpha, &agent),
                    ],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(agent.id(), "retracted")]
                    )]),
                ),
                fold_case(
                    &g,
                    "a retraction by another device is not its",
                    vec![d.clone()],
                    vec![],
                    vec![
                        seal_answer(&g, &list_id, &agent),
                        seal_retraction(&g, &g.bravo, &agent),
                    ],
                    "2026-12-04T10:00:00Z",
                    json!([folded("d-1", Value::Null, vec![agent.id()], vec![], vec![])]),
                ),
                fold_case(
                    &g,
                    "a person's answer the holder's machine refused reads its refusal (CS06)",
                    vec![d.clone()],
                    vec![ruling(
                        &phone,
                        Verdict::Refused {
                            reason: "approval not pinned".into(),
                        },
                        &g.bravo,
                    )],
                    vec![seal_answer(&g, &list_id, &phone)],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(phone.id(), "refused")]
                    )]),
                ),
                fold_case(
                    &g,
                    "another machine's refusal of a person's answer does not count (CS06)",
                    vec![d.clone()],
                    vec![ruling(
                        &phone,
                        Verdict::Refused {
                            reason: "approval not pinned".into(),
                        },
                        &g.alpha,
                    )],
                    vec![seal_answer(&g, &list_id, &phone)],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        eff(&phone, "person", false),
                        vec![],
                        vec![],
                        vec![]
                    )]),
                ),
                fold_case(
                    &g,
                    "a retraction after the ruling comes too late",
                    vec![d.clone()],
                    vec![ruling(&agent, Verdict::Accepted, &g.bravo)],
                    vec![
                        seal_answer(&g, &list_id, &agent),
                        seal_retraction(&g, &g.alpha, &agent),
                    ],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-1",
                        eff(&agent, "agent", false),
                        vec![],
                        vec![],
                        vec![]
                    )]),
                ),
            ];
            {
                let asked = sample_decision("d-3", true);
                let first = A::new(&g.alpha, &asked, 10, "2026-12-04T09:00:00Z");
                let late =
                    A::new(&g.phone, &asked, 11, "2026-12-04T09:50:00Z").person(Some(&g.approval));
                applied_d.state = DecisionState::Applied;
                applied_d.answer = Some(Answer {
                    choice: first.choice.clone(),
                    by: Answerer {
                        user: "user-1".into(),
                        device: g.alpha.id().to_string(),
                        kind: OriginKind::Agent,
                        session: Some("0190f3c2-0000-7000-8000-0000000000cc".into()),
                        via: None,
                        role: None,
                    },
                    at: "2026-12-04T09:40:00Z".into(),
                    replaced: None,
                });
                let (a1, a2) = (
                    seal_answer(&g, &list_id, &first),
                    seal_answer(&g, &list_id, &late),
                );
                cases.push(fold_case(
                    &g,
                    "a person's answer after the holder applied one reads already_applied",
                    vec![applied_d.clone()],
                    vec![
                        ruling(&first, Verdict::Accepted, &g.bravo),
                        ruling(&first, Verdict::Applied, &g.bravo),
                    ],
                    vec![a1, a2],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-3",
                        eff(&first, "agent", true),
                        vec![],
                        vec![],
                        vec![(e2e::hex(&[11; 16]), "already_applied")]
                    )]),
                ));
            }
            {
                let any = A::new(&g.phone, &withdrawn, 12, "2026-12-04T09:10:00Z")
                    .person(Some(&g.approval));
                cases.push(fold_case(
                    &g,
                    "a withdrawn decision takes no answer",
                    vec![withdrawn.clone()],
                    vec![],
                    vec![seal_answer(&g, &list_id, &any)],
                    "2026-12-04T10:00:00Z",
                    json!([folded(
                        "d-4",
                        Value::Null,
                        vec![],
                        vec![],
                        vec![(any.id(), "closed")]
                    )]),
                ));
            }

            {
                let before = A {
                    old: true,
                    ..A::new(&g.phone, &d, 13, "2026-12-04T09:10:00Z").person(Some(&g.approval))
                };
                cases.push(fold_case(&g, "an answer sealed before a rotation still counts: written once, it is never resealed", vec![d.clone()], vec![], vec![seal_answer(&g, &list_id, &before)], "2026-12-04T10:00:00Z", json!([folded("d-1", eff(&before, "person", false), vec![], vec![], vec![])])));
            }

            let mut out = json!({
                "about": "Shared vectors of the central store's records (central state CS01): a person's device list at user key generation 2 (charlie removed), the newest user key and the wrap of generation 1 under it, the id key, and sealed records each with what opening it gives — its signer and body, or a refusal's code — against the pin given; ids, the signed message, the question hash and padding byte for byte; and fold cases, each a list record, the answer records for it and the effective answer of each decision. Regenerate with UPDATE=1 cargo test -p gruntas-core --test store.",
                "person": "user-1",
                "chain": g.entries.iter().map(|e| json!({"bytes": e2e::hex(&e.bytes), "signatures": e2e::hex(&e.signatures_bytes())})).collect::<Vec<_>>(),
                "userKeys": {"generation": g.keys.newest().generation(), "key": e2e::hex(g.keys.newest().as_bytes()), "wraps": g.keys.wraps().map(|(_, w)| e2e::hex(w)).collect::<Vec<_>>()},
                "idKey": e2e::hex(g.ids.as_bytes()),
                "records": records,
                "fold": cases,
            });
            let det = deterministic(&g.ids);
            for (k, v) in det.as_object().unwrap() {
                out[k] = v.clone();
            }
            out
        }
    }
}

/// R-ONB-32: a machine's announcement opens only at its device's id, naming
/// it and its add entry, signed by another machine on the list; anything
/// else is refused, and the reader shows "how unknown".
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ob13b_a_machine_announcement_opens_only_as_its_device_s() {
    use gruntas_core::assistant::fake::Person;
    use gruntas_core::store::Writer;
    use gruntas_core::store::joined::{
        By, How, MachineAdded, open_machine_added, seal_machine_added,
    };
    let p = Person::new("user-1", &["alpha", "bravo", "charlie"]);
    let ids = IdKey::from_bytes([7; 32]);
    let r = Reader {
        keys: &p.keys,
        chain: &p.chain,
    };
    let listed = |name: &str| {
        p.chain
            .devices()
            .iter()
            .find(|d| d.name == name)
            .unwrap()
            .clone()
    };
    let writer = |name: &str| {
        let d = p.device(name);
        Writer {
            device: d.id(),
            signing: &d.signing,
            keys: &p.keys,
            current_generation: p.chain.generation(),
        }
    };
    let bravo = listed("bravo");
    let body = MachineAdded {
        device: bravo.id().to_string(),
        added: bravo.added,
        how: How::Ssh,
        by: By::Agent {
            harness: "claude".into(),
            session: "s-1".into(),
        },
    };
    let (id, sealed) = seal_machine_added(&body, &ids, &writer("alpha")).unwrap();
    assert_eq!(id, ids.machine_added(&bravo.id()));
    let stored = Stored {
        id,
        kind: Kind::MachineAdded,
        version: 1,
        sealed: sealed.bytes,
    };
    assert_eq!(open_machine_added(&stored, &ids, &r, &bravo).unwrap(), body);
    // Read as another device's: the id is bravo's.
    assert!(open_machine_added(&stored, &ids, &r, &listed("charlie")).is_err());
    // Written by the added machine itself.
    let (_, own) = seal_machine_added(&body, &ids, &writer("bravo")).unwrap();
    assert!(
        open_machine_added(
            &Stored {
                sealed: own.bytes,
                ..stored.clone()
            },
            &ids,
            &r,
            &bravo
        )
        .is_err()
    );
    // Naming another entry.
    let (_, other) = seal_machine_added(
        &MachineAdded {
            added: bravo.added + 9,
            ..body.clone()
        },
        &ids,
        &writer("alpha"),
    )
    .unwrap();
    assert!(
        open_machine_added(
            &Stored {
                sealed: other.bytes,
                ..stored.clone()
            },
            &ids,
            &r,
            &bravo
        )
        .is_err()
    );
    // Bytes the registry made up.
    assert!(
        open_machine_added(
            &Stored {
                sealed: vec![0; 1024],
                ..stored
            },
            &ids,
            &r,
            &bravo
        )
        .is_err()
    );
}
