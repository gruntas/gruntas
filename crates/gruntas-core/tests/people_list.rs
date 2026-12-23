//! The clusters contract (CL01; R-CLU-1, R-CLU-8, R-CLU-26, D4, D5, D29):
//! the people list and the machine cluster record as shared vectors every
//! implementation reads alike (`fixtures/people_list_vectors.json`, which
//! `gruntas/cloud`'s registry reuses). Every key is derived from a fixed
//! seed and Ed25519 is deterministic, so the whole file is byte for byte
//! what this build makes: `UPDATE=1 cargo test -p gruntas-core --test
//! people_list` writes it again.
//!
//! The file holds four people's device lists (`chains`), one valid people
//! list using every entry kind and the state it leaves (`list`, `state`),
//! lists each refused with its code (`refusals`), and cluster records each
//! verified or refused with its code (`clusterRecords`). A registry needs
//! only `people_list::link` (seq and prev) to refuse a write that does not
//! chain; a client runs the whole verifier.
//!
//! Under `make wasm-test` the vectors run in WebAssembly too.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::cluster::SignedRecord;
use gruntas_core::device_chain::{Chain, Head, SignedEntry as DeviceEntry};
use gruntas_core::e2e::{self, hex};
use gruntas_core::people_list::{self, PeopleList, SignedEntry};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("fixtures/people_list_vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

fn chains(v: &Value) -> Vec<(String, Chain)> {
    v["chains"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(who, es)| {
            let entries: Vec<DeviceEntry> = es
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    DeviceEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signatures"])).unwrap()
                })
                .collect();
            (who.clone(), Chain::verify(&entries, None).unwrap())
        })
        .collect()
}

fn entries(v: &Value) -> Vec<SignedEntry> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| SignedEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signature"])).unwrap())
        .collect()
}

fn pin(p: &Value) -> Option<Head> {
    (!p.is_null()).then(|| Head {
        seq: p["seq"].as_u64().unwrap(),
        hash: unhex(&p["hash"]).try_into().unwrap(),
    })
}

/// The state a verified list leaves, as the file writes it.
fn state(l: &PeopleList) -> Value {
    json!({
        "workspace": l.workspace(),
        "head": {"seq": l.head().seq, "hash": hex(&l.head().hash)},
        "time": l.time(),
        "owner": hex(l.owner()),
        "people": l.people().iter().map(|p| json!({"root": hex(&p.root), "epoch": p.epoch, "user": p.user, "name": p.name})).collect::<Vec<_>>(),
        "admins": l.admins().iter().map(|a| hex(a)).collect::<Vec<_>>(),
        "clusters": l.clusters().iter().map(|c| json!({"name": c.name, "people": c.people.iter().map(|p| hex(p)).collect::<Vec<_>>()})).collect::<Vec<_>>(),
    })
}

/// Every field of a cluster record, as the file writes it.
fn record_json(r: &gruntas_core::cluster::Record) -> Value {
    json!({"workspace": r.workspace, "cluster": r.cluster, "machine": hex(&r.machine.0), "revision": r.revision,
        "state": match r.state { gruntas_core::cluster::State::In => "in", gruntas_core::cluster::State::Left => "left" },
        "slots": r.slots, "instances": r.instances, "time": r.time, "owner": hex(&r.owner), "signer": hex(&r.signer.0)})
}

#[test]
fn cl01_the_valid_list_verifies_to_its_state_and_every_link_chains() {
    let v = vectors();
    let cs: Vec<Chain> = chains(&v).into_iter().map(|(_, c)| c).collect();
    let es = entries(&v["list"]);
    let ws = v["state"]["workspace"].as_str().unwrap();
    let l = PeopleList::verify(&es, None, &cs, ws).unwrap();
    assert_eq!(state(&l), v["state"]);
    // Another workspace's reader refuses it.
    assert_eq!(
        PeopleList::verify(&es, None, &cs, "ws_other")
            .unwrap_err()
            .code(),
        "unchained"
    );
    // Pinned at its own head, at an earlier entry, and extended one by one.
    assert_eq!(PeopleList::verify(&es, Some(l.head()), &cs, ws).unwrap(), l);
    assert!(
        PeopleList::verify(
            &es,
            Some(Head {
                seq: 3,
                hash: es[3].hash()
            }),
            &cs,
            ws
        )
        .is_ok()
    );
    let mut grown = PeopleList::verify(&es[..1], None, &cs, ws).unwrap();
    for (i, e) in es.iter().enumerate().skip(1) {
        let (seq, prev) = people_list::link(&e.bytes).unwrap();
        assert_eq!((seq, prev), (i as u64, es[i - 1].hash()), "entry {i}");
        assert_eq!(hex(&e.hash()), v["list"][i]["hash"].as_str().unwrap());
        grown = grown.extend(e, &cs).unwrap();
    }
    assert_eq!(grown, l);
    // Freshness reads the head's time.
    assert!(!l.stale(l.time() + people_list::STALE_AFTER));
    assert!(l.stale(l.time() + people_list::STALE_AFTER + 1));
    // A head dated far ahead of the reader's clock is not fresh either.
    assert!(!l.stale(l.time() - people_list::CLOCK_SKEW));
    assert!(l.stale(l.time() - people_list::CLOCK_SKEW - 1));
    // The default cluster is everyone on the list; a named one its people.
    let carol: [u8; 32] = unhex(&v["state"]["people"][2]["root"]).try_into().unwrap();
    let bob: [u8; 32] = unhex(&v["state"]["people"][1]["root"]).try_into().unwrap();
    assert!(l.in_cluster(&bob, people_list::DEFAULT_CLUSTER) && !l.in_cluster(&bob, "design"));
    assert!(
        l.in_cluster(&carol, "design") && !l.in_cluster(&[9; 32], people_list::DEFAULT_CLUSTER)
    );
}

#[test]
fn cl01_every_refused_list_is_refused_with_its_own_code() {
    let v = vectors();
    let cs: Vec<Chain> = chains(&v).into_iter().map(|(_, c)| c).collect();
    let mut codes = std::collections::BTreeSet::new();
    for c in v["refusals"].as_array().unwrap() {
        let ws = v["state"]["workspace"].as_str().unwrap();
        let got = PeopleList::verify(&entries(&c["entries"]), pin(&c["pin"]), &cs, ws);
        let want = c["code"].as_str().unwrap();
        assert_eq!(
            got.as_ref().map_err(|e| e.code()).err(),
            Some(want),
            "{}: {got:?}",
            c["case"]
        );
        codes.insert(want);
    }
    for code in [
        "rollback",
        "fork",
        "not_admin",
        "unchained",
        "unknown_signer",
        "bad_signature",
        "malformed",
        "newer",
        "invalid",
    ] {
        assert!(codes.contains(code), "no vector is refused as {code}");
    }
}

#[test]
fn cl01_every_cluster_record_verifies_or_is_refused_with_its_own_code() {
    let v = vectors();
    let cs = chains(&v);
    for c in v["clusterRecords"].as_array().unwrap() {
        let owner = &cs
            .iter()
            .find(|(w, _)| w == c["verifiedAgainst"].as_str().unwrap())
            .unwrap()
            .1;
        let got = SignedRecord::from_parts(unhex(&c["bytes"]), &unhex(&c["signature"]))
            .unwrap()
            .verify(owner);
        match c["expect"].as_str().unwrap() {
            "ok" => {
                let r = got.unwrap_or_else(|e| panic!("{}: {e}", c["case"]));
                assert_eq!(record_json(&r), c["record"], "{}", c["case"]);
            }
            code => assert_eq!(got.map_err(|e| e.code).err(), Some(code), "{}", c["case"]),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;

    /// Writes `fixtures/people_list_vectors.json` when `UPDATE=1`;
    /// otherwise holds the file to what this build derives, byte for byte.
    #[test]
    fn cl01_the_vectors_file_is_current() {
        let fresh = serde_json::to_string_pretty(&generate::vectors()).unwrap() + "\n";
        if std::env::var("UPDATE").as_deref() == Ok("1") {
            std::fs::write(
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/people_list_vectors.json"
                ),
                fresh,
            )
            .unwrap();
            return;
        }
        assert!(
            fresh == VECTORS,
            "run UPDATE=1 cargo test -p gruntas-core --test people_list"
        );
    }

    mod generate {
        use super::*;
        use gruntas_core::cluster::{Record, State};
        use gruntas_core::device_chain::{Action, Entry as DeviceList, Kind, Subject};
        use gruntas_core::e2e::{DeviceId, DeviceKey, SigningKey};
        use gruntas_core::people_list::{Change, Entry, Person, Signer};
        use gruntas_core::user_key::UserKeyId;

        const T: u64 = 1_790_000_000;
        const WS: &str = "ws_acme";

        struct Dev {
            key: DeviceKey,
            signing: SigningKey,
            name: &'static str,
        }

        impl Dev {
            fn new(seed: u8, name: &'static str) -> Dev {
                Dev {
                    key: DeviceKey::from_secret(&[seed; 32]).unwrap(),
                    signing: SigningKey::from_secret(&[seed.wrapping_add(100); 32]).unwrap(),
                    name,
                }
            }
            fn id(&self) -> DeviceId {
                self.key.id()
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
        }

        /// A person: their device list, built from fixed keys.
        struct Who {
            name: &'static str,
            devs: Vec<Dev>,
            entries: Vec<DeviceEntry>,
            chain: Chain,
        }

        impl Who {
            fn new(seed: u8, name: &'static str) -> Who {
                let first = Dev::new(seed, "desk");
                let e = DeviceList {
                    seq: 0,
                    prev: [0; 32],
                    action: Action::Add,
                    subjects: vec![first.subject()],
                    generation: 1,
                    key_id: UserKeyId([seed; 16]),
                    time: T,
                    signers: Vec::new(),
                }
                .sign(&[(first.id(), &first.signing)])
                .unwrap();
                let chain = Chain::verify(std::slice::from_ref(&e), None).unwrap();
                Who {
                    name,
                    devs: vec![first],
                    entries: vec![e],
                    chain,
                }
            }
            /// Adds a device, signed by the first.
            fn add(&mut self, seed: u8, name: &'static str) {
                let d = Dev::new(seed, name);
                let e = self
                    .chain
                    .next_entry(Action::Add, d.subject(), T + 1)
                    .sign(&[(self.devs[0].id(), &self.devs[0].signing)])
                    .unwrap();
                self.push(e);
                self.devs.push(d);
            }
            /// Removes device `i`, signed by the first.
            fn remove(&mut self, i: usize) {
                let mut e = self
                    .chain
                    .next_entry(Action::Remove, self.devs[i].subject(), T + 2);
                e.generation += 1;
                e.key_id = UserKeyId([0xee; 16]);
                let e = e
                    .sign(&[(self.devs[0].id(), &self.devs[0].signing)])
                    .unwrap();
                self.push(e);
            }
            fn push(&mut self, e: DeviceEntry) {
                self.chain = self.chain.extend(&e).unwrap();
                self.entries.push(e);
            }
            fn root(&self) -> [u8; 32] {
                self.chain.root()
            }
            fn person(&self) -> Person {
                Person {
                    root: self.root(),
                    epoch: 1,
                    device_seq: self.chain.head().seq,
                    user: format!("user_{}", self.name),
                    name: self.name[..1].to_uppercase() + &self.name[1..],
                }
            }
            fn signer(&self, dev: usize, device_seq: u64) -> Signer {
                Signer {
                    root: self.root(),
                    device_seq,
                    device: self.devs[dev].id(),
                }
            }
        }

        struct World {
            alice: Who,
            bob: Who,
            carol: Who,
            dave: Who,
            chains: Vec<Chain>,
        }

        fn world() -> World {
            let mut alice = Who::new(1, "alice");
            alice.add(2, "laptop");
            alice.remove(1);
            let mut bob = Who::new(3, "bob");
            bob.add(6, "laptop");
            let (carol, dave) = (Who::new(4, "carol"), Who::new(5, "dave"));
            let chains = vec![
                alice.chain.clone(),
                bob.chain.clone(),
                carol.chain.clone(),
                dave.chain.clone(),
            ];
            World {
                alice,
                bob,
                carol,
                dave,
                chains,
            }
        }

        fn wire(e: &SignedEntry) -> Value {
            json!({"bytes": hex(&e.bytes), "signature": hex(&e.signature), "hash": hex(&e.hash())})
        }

        /// The valid list, every kind once at least; built entry by entry.
        fn valid(w: &World) -> Vec<SignedEntry> {
            let (a, b) = (&w.alice, &w.bob);
            // Started while alice's device list was at entry 0.
            let (_, start) = PeopleList::start(
                WS,
                Person {
                    device_seq: 0,
                    ..a.person()
                },
                &Chain::verify(&a.entries[..1], None).unwrap(),
                a.devs[0].id(),
                &a.devs[0].signing,
                T,
            )
            .unwrap();
            let mut es = vec![start];
            let steps: Vec<(Change, &Who, usize, u64)> = vec![
                (Change::Add(b.person()), a, 1, 1),
                (Change::Add(w.carol.person()), a, 0, 1),
                (Change::AdminOn(b.root()), a, 0, 1),
                (Change::CreateCluster("design".into()), b, 0, 1),
                (Change::ClusterAdd("design".into(), w.carol.root()), b, 0, 1),
                (Change::ClusterAdd("design".into(), b.root()), b, 0, 1),
                (Change::ClusterRemove("design".into(), b.root()), b, 0, 1),
                (Change::AdminOff(b.root()), a, 0, 2),
                (Change::Add(w.dave.person()), a, 0, 2),
                (Change::Remove(w.dave.root()), a, 0, 2),
                (Change::Refresh, a, 0, 2),
            ];
            for (i, (change, who, dev, seq)) in steps.into_iter().enumerate() {
                let l = PeopleList::verify(&es, None, &w.chains, WS).unwrap();
                es.push(
                    l.next_entry(change, who.signer(dev, seq), T + 10 * (i as u64 + 1))
                        .sign(&who.devs[dev].signing)
                        .unwrap(),
                );
            }
            es
        }

        /// The list `prefix` long, then one more entry.
        fn then(
            w: &World,
            es: &[SignedEntry],
            prefix: usize,
            change: Change,
            who: &Who,
            dev: usize,
            seq: u64,
        ) -> Vec<SignedEntry> {
            let l = PeopleList::verify(&es[..prefix], None, &w.chains, WS).unwrap();
            let mut out = es[..prefix].to_vec();
            out.push(
                l.next_entry(change, who.signer(dev, seq), T + 1000)
                    .sign(&who.devs[dev].signing)
                    .unwrap(),
            );
            out
        }

        fn refusals(w: &World, es: &[SignedEntry]) -> Vec<Value> {
            let (a, b, c) = (&w.alice, &w.bob, &w.carol);
            let mallory = Who::new(9, "mallory");
            let head = |es: &[SignedEntry]| json!({"seq": es.len() - 1, "hash": hex(&es.last().unwrap().hash())});
            let mut cases: Vec<(&str, Vec<SignedEntry>, Value, &str)> = Vec::new();
            cases.push((
                "an older list than the pin: a rollback",
                es[..8].to_vec(),
                head(es),
                "rollback",
            ));
            let fork = then(
                w,
                es,
                5,
                Change::ClusterAdd("design".into(), a.root()),
                b,
                0,
                1,
            );
            cases.push((
                "another entry at the pinned seq: a fork",
                es.to_vec(),
                head(&fork),
                "fork",
            ));
            cases.push((
                "a person who is not an admin adds someone",
                then(w, es, 3, Change::Add(mallory.person()), c, 0, 0),
                Value::Null,
                "not_admin",
            ));
            cases.push((
                "an admin who is not the owner makes an admin",
                then(w, es, 4, Change::AdminOn(c.root()), b, 0, 1),
                Value::Null,
                "not_admin",
            ));
            cases.push((
                "entry 0 signed by someone other than the person it names",
                vec![
                    Entry {
                        seq: 0,
                        prev: [0; 32],
                        workspace: WS.into(),
                        change: Change::Start(a.person()),
                        time: T,
                        signer: b.signer(0, 0),
                    }
                    .sign(&b.devs[0].signing)
                    .unwrap(),
                ],
                Value::Null,
                "not_admin",
            ));
            let mut skip = es[..3].to_vec();
            skip.push(es[4].clone());
            cases.push(("an entry that skips one", skip, Value::Null, "unchained"));
            let l2 = PeopleList::verify(&es[..2], None, &w.chains, WS).unwrap();
            let mut bad_prev = l2.next_entry(Change::Add(c.person()), a.signer(0, 1), T + 1000);
            bad_prev.prev = [0x55; 32];
            cases.push((
                "an entry whose prev is not the head's hash",
                [
                    es[..2].to_vec(),
                    vec![bad_prev.sign(&a.devs[0].signing).unwrap()],
                ]
                .concat(),
                Value::Null,
                "unchained",
            ));
            let mut other_ws = l2.next_entry(Change::Add(c.person()), a.signer(0, 1), T + 1000);
            other_ws.workspace = "ws_other".into();
            cases.push((
                "an entry lifted from another workspace",
                [
                    es[..2].to_vec(),
                    vec![other_ws.sign(&a.devs[0].signing).unwrap()],
                ]
                .concat(),
                Value::Null,
                "unchained",
            ));
            cases.push((
                "a list that does not begin at a start entry",
                es[1..].to_vec(),
                Value::Null,
                "unchained",
            ));
            cases.push((
                "the registry adds a person, signed by a device not on the admin's list",
                then(
                    w,
                    es,
                    3,
                    Change::Add(mallory.person()),
                    &Who {
                        devs: vec![Dev::new(9, "desk")],
                        ..Who::new(1, "alice")
                    },
                    0,
                    2,
                ),
                Value::Null,
                "unknown_signer",
            ));
            cases.push((
                "a device removed from the admin's list signs after its removal",
                then(w, es, 9, Change::Refresh, a, 1, 2),
                Value::Null,
                "unknown_signer",
            ));
            cases.push((
                "an admin signs at an older device list than before",
                then(w, es, 10, Change::Refresh, a, 0, 1),
                Value::Null,
                "unknown_signer",
            ));
            cases.push((
                "someone not on the list signs an entry",
                then(w, es, 3, Change::Refresh, &mallory, 0, 0),
                Value::Null,
                "not_admin",
            ));
            let mut forged = es[..4].to_vec();
            forged[3].signature[0] ^= 1;
            cases.push((
                "a signature that does not verify",
                forged,
                Value::Null,
                "bad_signature",
            ));
            let mut trailing = es[..2].to_vec();
            trailing[1].bytes.push(0);
            cases.push(("trailing bytes", trailing, Value::Null, "malformed"));
            let mut newer = es[..12].to_vec();
            let kind_at = newer[11].bytes.len() - (8 + 32 + 8 + 16) - 1;
            newer[11].bytes[kind_at] = 16;
            cases.push((
                "a kind Projects reserves, newer than this version reads",
                newer,
                Value::Null,
                "newer",
            ));
            cases.push((
                "the owner is removed",
                then(w, es, 4, Change::Remove(a.root()), a, 0, 1),
                Value::Null,
                "invalid",
            ));
            cases.push((
                "an admin who is not the owner removes an admin",
                then(w, es, 4, Change::Remove(a.root()), b, 0, 1),
                Value::Null,
                "not_admin",
            ));
            cases.push((
                "a new admin signs below the device seq they were added at",
                then(w, es, 4, Change::Refresh, b, 0, 0),
                Value::Null,
                "unknown_signer",
            ));
            let two_admins = then(w, es, 4, Change::AdminOn(c.root()), a, 0, 1);
            cases.push((
                "an admin who is not the owner removes another such admin",
                then(w, &two_admins, 5, Change::Remove(c.root()), b, 0, 1),
                Value::Null,
                "not_admin",
            ));
            cases.push((
                "a registry user already on the list, under another device list",
                then(
                    w,
                    es,
                    3,
                    Change::Add(Person {
                        user: "user_bob".into(),
                        ..mallory.person()
                    }),
                    a,
                    0,
                    1,
                ),
                Value::Null,
                "invalid",
            ));
            cases.push((
                "a person added twice",
                then(w, es, 3, Change::Add(b.person()), a, 0, 1),
                Value::Null,
                "invalid",
            ));
            cases.push((
                "a cluster that does not exist",
                then(
                    w,
                    es,
                    4,
                    Change::ClusterAdd("ops".into(), c.root()),
                    b,
                    0,
                    1,
                ),
                Value::Null,
                "invalid",
            ));
            cases.push((
                "a removed person put in a cluster",
                then(
                    w,
                    es,
                    11,
                    Change::ClusterAdd("design".into(), w.dave.root()),
                    a,
                    0,
                    2,
                ),
                Value::Null,
                "invalid",
            ));
            cases.into_iter().map(|(case, entries, pin, code)| json!({"case": case, "entries": entries.iter().map(wire).collect::<Vec<_>>(), "pin": pin, "code": code})).collect()
        }

        fn records(w: &World) -> Vec<Value> {
            let a = &w.alice;
            let base = Record {
                workspace: WS.into(),
                cluster: "default".into(),
                machine: a.devs[0].id(),
                revision: 1,
                state: State::In,
                slots: 2,
                instances: vec!["openrouter".into(), "work-api".into()],
                time: T,
                owner: a.root(),
                signer: a.devs[0].id(),
            };
            let wire = |case: &str, r: &Record, by: &SigningKey, against: &str, expect: &str| {
                let s = r.sign(by).unwrap();
                json!({"case": case, "bytes": hex(&s.bytes), "signature": hex(&s.signature), "verifiedAgainst": against, "expect": expect,
                    "record": record_json(r)})
            };
            let left = Record {
                revision: 2,
                state: State::Left,
                slots: 0,
                instances: Vec::new(),
                time: T + 5,
                ..base.clone()
            };
            let named = Record {
                cluster: "design".into(),
                instances: vec!["work-api".into()],
                slots: 1,
                ..base.clone()
            };
            let mut out = vec![
                wire(
                    "a machine joins the default cluster",
                    &base,
                    &a.devs[0].signing,
                    "alice",
                    "ok",
                ),
                wire("it leaves again", &left, &a.devs[0].signing, "alice", "ok"),
                wire(
                    "a machine joins a named cluster",
                    &named,
                    &a.devs[0].signing,
                    "alice",
                    "ok",
                ),
                wire(
                    "verified against another person's device list",
                    &base,
                    &a.devs[0].signing,
                    "bob",
                    "not_owner",
                ),
                wire(
                    "about a machine removed from its owner's list",
                    &Record {
                        machine: a.devs[1].id(),
                        ..base.clone()
                    },
                    &a.devs[0].signing,
                    "alice",
                    "not_owner",
                ),
                wire(
                    "signed by a device not on its owner's list",
                    &Record {
                        signer: w.bob.devs[0].id(),
                        ..base.clone()
                    },
                    &w.bob.devs[0].signing,
                    "alice",
                    "unknown_signer",
                ),
                wire(
                    "signed by a device removed from its owner's list",
                    &Record {
                        signer: a.devs[1].id(),
                        ..base.clone()
                    },
                    &a.devs[1].signing,
                    "alice",
                    "unknown_signer",
                ),
            ];
            let mut bad = wire(
                "a signature that does not verify",
                &base,
                &a.devs[0].signing,
                "alice",
                "bad_signature",
            );
            bad["signature"] = json!(hex(&{
                let mut s = base.sign(&a.devs[0].signing).unwrap().signature;
                s[0] ^= 1;
                s
            }));
            out.push(bad);
            let mut trailing = wire(
                "trailing bytes",
                &base,
                &a.devs[0].signing,
                "alice",
                "malformed",
            );
            trailing["bytes"] = json!(format!("{}00", trailing["bytes"].as_str().unwrap()));
            out.push(trailing);
            // Bytes no writer makes, laid out by hand: each refused before
            // its signature is looked at, so it carries none that verifies.
            let raw = |r: &Record, state: u8, instances: &[&str]| {
                let text = |b: &mut Vec<u8>, t: &str| {
                    b.extend_from_slice(&(t.len() as u16).to_be_bytes());
                    b.extend_from_slice(t.as_bytes());
                };
                let mut b = vec![1];
                text(&mut b, &r.workspace);
                text(&mut b, &r.cluster);
                b.extend_from_slice(&r.machine.0);
                b.extend_from_slice(&r.revision.to_be_bytes());
                b.push(state);
                b.extend_from_slice(&r.slots.to_be_bytes());
                b.push(instances.len() as u8);
                instances.iter().for_each(|i| text(&mut b, i));
                b.extend_from_slice(&r.time.to_be_bytes());
                b.extend_from_slice(&r.owner);
                b.extend_from_slice(&r.signer.0);
                b
            };
            let mut hand = |case: &str, bytes: Vec<u8>, expect: &str| {
                out.push(json!({"case": case, "bytes": hex(&bytes), "signature": hex(&[0; 64]), "verifiedAgainst": "alice", "expect": expect}))
            };
            assert_eq!(
                raw(&base, 1, &["openrouter", "work-api"]),
                base.encode().unwrap(),
                "the hand layout is the record's"
            );
            hand(
                "a machine that left still sharing slots",
                raw(
                    &Record {
                        slots: 2,
                        ..base.clone()
                    },
                    2,
                    &[],
                ),
                "invalid",
            );
            hand(
                "its instances out of order",
                raw(&base, 1, &["work-api", "openrouter"]),
                "invalid",
            );
            hand(
                "revision 0",
                raw(
                    &Record {
                        revision: 0,
                        ..base.clone()
                    },
                    1,
                    &["work-api"],
                ),
                "invalid",
            );
            hand(
                "a cluster named like default's",
                raw(
                    &Record {
                        cluster: "Design".into(),
                        ..base.clone()
                    },
                    1,
                    &["work-api"],
                ),
                "invalid",
            );
            hand("an unknown state", raw(&base, 3, &[]), "malformed");
            out
        }

        pub fn vectors() -> Value {
            let w = world();
            let es = valid(&w);
            let l = PeopleList::verify(&es, None, &w.chains, WS).unwrap();
            let chains: serde_json::Map<String, Value> = [&w.alice, &w.bob, &w.carol, &w.dave]
                .iter()
                .map(|p| (p.name.to_string(), json!(p.entries.iter().map(|e| json!({"bytes": hex(&e.bytes), "signatures": hex(&e.signatures_bytes())})).collect::<Vec<_>>())))
                .collect();
            json!({
                "signatureLabel": String::from_utf8(people_list::SIGNATURE_LABEL.to_vec()).unwrap(),
                "clusterRecordLabel": String::from_utf8(gruntas_core::cluster::SIGNATURE_LABEL.to_vec()).unwrap(),
                "chains": chains,
                "list": es.iter().map(wire).collect::<Vec<_>>(),
                "state": state(&l),
                "refusals": refusals(&w, &es),
                "clusterRecords": records(&w),
            })
        }
    }
}
