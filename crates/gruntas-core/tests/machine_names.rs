//! The machine names contract (MN01; D4–D8, D11, R-NAME-1, R-NAME-2,
//! R-NAME-3): the shared vectors every implementation reads alike
//! (`fixtures/machine_names_vectors.json`, which the browser device reads
//! through `gruntas-wasm` and `gruntas/cloud` may reuse), and the names
//! record sealed, opened and held to the central store's pins, written
//! with one conflict retry.
//!
//! The vectors' inputs are hand-written; every `expect` is what this build
//! gives, checked here case by case. `UPDATE=1 cargo test -p gruntas-core
//! --test machine_names` writes the expects again.
//!
//! Under `make wasm-test` all of it runs in WebAssembly too, against the
//! core as the browser links it.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use gruntas_core::assistant::fake::{MemoryRegistry, Person};
use gruntas_core::assistant::{Fetched, PutError, RecordKind, RecordStore, StoreRefusal, Stored};
use gruntas_core::machine_names::{
    self as names, Change, ChangedBy, Context, Held, Machine, Names, NamesError,
};
use gruntas_core::store::{Pin, Reader, Refusal, Writer};
use jiff::Timestamp;
use serde_json::{Value, json};

const VECTORS: &str = include_str!("fixtures/machine_names_vectors.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).unwrap()
}

fn machines(v: &Value) -> Vec<Machine> {
    v["machines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| Machine {
            device: m["device"].as_str().unwrap().into(),
            chain_name: m["chainName"].as_str().unwrap().into(),
            tailscale: m["tailscale"].as_str().map(Into::into),
        })
        .collect()
}

fn refused(code: &str, message: String) -> Value {
    json!({"refused": code, "message": message})
}

fn checked(r: Result<String, names::NameRefusal>) -> Value {
    r.map_or_else(
        |e| refused(e.code(), e.to_string()),
        |h| json!({"handle": h}),
    )
}

fn view_json(v: &names::View) -> Value {
    json!({"name": v.name, "chosen": v.chosen, "handle": v.handle, "aliases": v.aliases, "retired": v.retired})
}

/// Every case's expect, as this build gives it.
fn expects(v: &Value) -> Value {
    let now: Timestamp = v["now"].as_str().unwrap().parse().unwrap();
    let ms = machines(v);
    let record: Names = serde_json::from_value(v["record"].clone()).unwrap();
    let by = ChangedBy::Person {
        device: ms[0].device.clone(),
    };
    let cases = |k: &str, f: &dyn Fn(&Value) -> Value| {
        v[k].as_array().unwrap().iter().map(f).collect::<Vec<_>>()
    };
    json!({
        "handles": cases("handles", &|c| json!(names::handle(c["name"].as_str().unwrap()))),
        "names": cases("names", &|c| checked(names::check_name(c["name"].as_str().unwrap()))),
        "aliases": cases("aliases", &|c| checked(names::check_alias(c["alias"].as_str().unwrap()))),
        "changes": cases("changes", &|c| {
            let change: Change = serde_json::from_value(c["change"].clone()).unwrap();
            let mut r = record.clone();
            match r.apply(c["device"].as_str().unwrap(), &change, &by, now, &ms) {
                Ok(a) => json!({"message": a.message(), "ring": a.ring(), "after": view_json(&a.after)}),
                Err(e) => refused(e.code(), e.to_string()),
            }
        }),
        "resolutions": cases("resolutions", &|c| match record.resolve(c["reference"].as_str().unwrap(), &ms, now) {
            Ok((m, how)) => json!({"device": m.device, "matched": how.code()}),
            Err(e) => refused(e.code(), e.to_string()),
        }),
    })
}

/// Writes the expects into `fixtures/machine_names_vectors.json` when
/// `UPDATE=1`; otherwise holds this build to every one of them.
#[test]
fn mn01_every_vector_gives_its_expect() {
    let v = vectors();
    let fresh = expects(&v);
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var("UPDATE").as_deref() == Ok("1") {
        let mut v = v;
        for (k, list) in fresh.as_object().unwrap() {
            for (case, expect) in v[k]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .zip(list.as_array().unwrap())
            {
                case["expect"] = expect.clone();
            }
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/machine_names_vectors.json"
        );
        std::fs::write(path, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
        return;
    }
    for (k, list) in fresh.as_object().unwrap() {
        for (case, mine) in v[k]
            .as_array()
            .unwrap()
            .iter()
            .zip(list.as_array().unwrap())
        {
            assert_eq!(
                &case["expect"], mine,
                "{k}: {case}; run UPDATE=1 cargo test -p gruntas-core --test machine_names"
            );
        }
    }
}

/// The acceptance criteria's own cases, named, beside the file's.
#[test]
fn mn01_handles_refusals_and_resolution_hold_to_the_spec() {
    assert_eq!(names::handle("Elvinas' Mac"), "elvinas-mac");
    assert_eq!(names::handle("Žalias Mac"), "zalias-mac");
    let long = "Ž".repeat(32) + &"b".repeat(32);
    assert_eq!(long.chars().count(), 64);
    assert!(names::check_name(&long).unwrap().len() <= names::MAX_HANDLE);

    let v = vectors();
    let codes: Vec<&str> = v["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["expect"]["refused"].as_str())
        .collect();
    for code in [
        "reserved_handle",
        "empty_handle",
        "too_many_aliases",
        "name_character",
        "name_length",
        "name_taken",
        "not_an_alias",
        "nothing_to_undo",
        "nothing_to_clear",
        "unknown_machine",
    ] {
        assert!(
            codes.contains(&code),
            "the vectors refuse a change with {code}"
        );
    }
    let said = |i: usize| {
        v["changes"][i]["expect"]["message"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        said(2),
        "\"studio\" is already an alias of MacBook-Pro.local."
    );
    let res = |r: &str| {
        v["resolutions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["reference"] == r)
            .unwrap()["expect"]
            .clone()
    };
    assert_eq!(
        res("mac")["message"],
        "\"mac\" names two machines: MacBook-Pro.local and mac-mini. Name one by its handle."
    );
    assert_eq!(res("nope")["refused"], "unknown_machine");
    assert_eq!(res("ELVINAS-ARCH")["matched"], "handle");
    assert_eq!(res(" arch ")["matched"], "alias");
    assert_eq!(res("primevise-arch-machine-1")["matched"], "chainName");
    assert_eq!(res("primevise-arch")["matched"], "tailscale");
    assert_eq!(
        res("primevise-old")["matched"],
        "alias",
        "a retired handle resolves for 7 days"
    );
    // Onboarding A's D4: a generic Tailscale default (the raw host name) is
    // never shown; the clean name the machine joined with is. It still
    // answers to it.
    let change = |device: &str, op: &str| {
        v["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["device"] == device && c["change"]["op"] == op)
            .unwrap()["expect"]
            .clone()
    };
    assert_eq!(
        change(&"9".repeat(32), "aliasAdd")["after"]["name"],
        "elvinas-mbp"
    );
    assert_eq!(res("desktop-rc87616")["matched"], "tailscale");
    // D5: a retired handle that is also a live Tailscale name is not free.
    let deskish = v["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["change"]["name"] == "Deskish")
        .unwrap()["expect"]
        .clone();
    assert_eq!(
        deskish["message"],
        "\"deskish\" is already the Tailscale name of Box F."
    );
    assert_eq!(
        res("long-gone")["refused"],
        "unknown_machine",
        "and then not"
    );
}

/// R-ONB2-7, Onboarding A's D5: a rename onto a name another of the
/// person's machines used to have takes it, and that machine stops
/// answering to it; a name another machine has now is refused, naming the
/// machine and as what.
#[test]
fn r_onb2_7_a_rename_takes_a_former_name_and_a_refusal_says_whose_and_why() {
    let ms = vec![
        Machine {
            device: "aa".repeat(16),
            chain_name: "laptop".into(),
            tailscale: None,
        },
        Machine {
            device: "bb".repeat(16),
            chain_name: "desk".into(),
            tailscale: Some("desk-ts".into()),
        },
    ];
    let by = ChangedBy::Person {
        device: ms[0].device.clone(),
    };
    let now: Timestamp = "2026-12-12T12:00:00Z".parse().unwrap();
    let mut r = Names::default();
    r.apply(
        &ms[0].device,
        &Change::Rename {
            name: "Studio".into(),
        },
        &by,
        now,
        &ms,
    )
    .unwrap();
    r.apply(
        &ms[0].device,
        &Change::Rename { name: "Lap".into() },
        &by,
        now,
        &ms,
    )
    .unwrap();
    assert_eq!(
        r.resolve("studio", &ms, now).unwrap().0.device,
        ms[0].device,
        "studio is the laptop's former name"
    );
    // The desk takes it: the laptop no longer answers to it.
    let a = r
        .apply(
            &ms[1].device,
            &Change::Rename {
                name: "Studio".into(),
            },
            &by,
            now,
            &ms,
        )
        .unwrap();
    assert_eq!(a.after.handle.as_deref(), Some("studio"));
    assert_eq!(
        r.resolve("studio", &ms, now).unwrap().0.device,
        ms[1].device
    );
    assert!(
        r.view(&ms[0], now).retired.is_empty(),
        "{:?}",
        r.view(&ms[0], now)
    );
    // And one's own former name back: the laptop's `lap` is its own.
    r.apply(
        &ms[0].device,
        &Change::Rename {
            name: "Laptop Two".into(),
        },
        &by,
        now,
        &ms,
    )
    .unwrap();
    r.apply(
        &ms[0].device,
        &Change::Rename { name: "Lap".into() },
        &by,
        now,
        &ms,
    )
    .unwrap();
    // Every other clash names the holder and why.
    r.apply(
        &ms[0].device,
        &Change::AliasAdd {
            alias: "build".into(),
        },
        &by,
        now,
        &ms,
    )
    .unwrap();
    let said = |r: &mut Names, change: Change| {
        r.apply(&ms[1].device, &change, &by, now, &ms)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        said(
            &mut r,
            Change::Rename {
                name: "Build".into()
            }
        ),
        "\"build\" is already an alias of Lap."
    );
    assert_eq!(
        said(&mut r, Change::Rename { name: "Lap".into() }),
        "\"lap\" is already the name of Lap."
    );
    assert_eq!(
        said(
            &mut r,
            Change::AliasAdd {
                alias: "laptop".into()
            }
        ),
        "\"laptop\" is already the name Lap joined with."
    );
    let r2 = &mut Names::default();
    r2.apply(
        &ms[1].device,
        &Change::Rename {
            name: "Desk".into(),
        },
        &by,
        now,
        &ms,
    )
    .unwrap();
    assert_eq!(
        r2.apply(
            &ms[0].device,
            &Change::Rename {
                name: "Desk TS".into()
            },
            &by,
            now,
            &ms
        )
        .unwrap_err()
        .to_string(),
        "\"desk-ts\" is already the Tailscale name of Desk."
    );
}

/// A replaced handle stays an alias for 7 days, and undo restores the
/// previous names once.
#[test]
fn mn01_a_rename_retires_its_handle_for_7_days_and_undoes_once() {
    let ms = vec![
        Machine {
            device: "aa".repeat(16),
            chain_name: "primevise-arch-machine-1".into(),
            tailscale: None,
        },
        Machine {
            device: "bb".repeat(16),
            chain_name: "mac-mini".into(),
            tailscale: None,
        },
    ];
    let by = ChangedBy::Session {
        device: ms[1].device.clone(),
        session: "01a2b3c4".into(),
    };
    let now: Timestamp = "2026-12-12T12:00:00Z".parse().unwrap();
    let mut r = Names::default();
    let a = r
        .apply(
            &ms[0].device,
            &Change::Rename {
                name: "Elvinas' Arch".into(),
            },
            &by,
            now,
            &ms,
        )
        .unwrap();
    assert_eq!(
        a.message(),
        "Renamed primevise-arch-machine-1 to \"Elvinas' Arch\" (elvinas-arch)."
    );
    assert_eq!(
        a.ring(),
        "primevise-arch-machine-1 is now elvinas-arch (renamed by session 01a2…)"
    );
    r.apply(
        &ms[0].device,
        &Change::Rename {
            name: "Studio".into(),
        },
        &by,
        now,
        &ms,
    )
    .unwrap();
    let week = |d: i64| {
        now.checked_add(jiff::SignedDuration::from_hours(24 * d))
            .unwrap()
    };
    assert_eq!(
        r.resolve("elvinas-arch", &ms, week(6)).unwrap().0.device,
        ms[0].device
    );
    assert!(r.resolve("elvinas-arch", &ms, week(7)).is_err());
    let undone = r
        .apply(&ms[0].device, &Change::Undo, &by, now, &ms)
        .unwrap();
    assert_eq!(undone.after.handle.as_deref(), Some("elvinas-arch"));
    assert_eq!(
        r.resolve("studio", &ms, now).unwrap().0.device,
        ms[0].device,
        "the handle undo replaced is retired too"
    );
    assert_eq!(
        r.apply(&ms[0].device, &Change::Undo, &by, now, &ms)
            .unwrap_err()
            .code(),
        "nothing_to_undo",
        "once"
    );
    assert_eq!(
        r.apply(
            &ms[1].device,
            &Change::Rename {
                name: "Elvinas Arch".into()
            },
            &by,
            now,
            &ms
        )
        .unwrap_err()
        .to_string(),
        "\"elvinas-arch\" is already the name of Elvinas' Arch."
    );

    // A Tailscale rename onto a chosen name: both show as "mac", so the
    // refusal names them by their chain names.
    let mut r = Names::default();
    r.apply(
        &ms[0].device,
        &Change::Rename { name: "mac".into() },
        &by,
        now,
        &ms,
    )
    .unwrap();
    let ms = vec![
        ms[0].clone(),
        Machine {
            tailscale: Some("MAC".into()),
            ..ms[1].clone()
        },
    ];
    assert_eq!(
        r.resolve("mac", &ms, now).unwrap_err().to_string(),
        "\"mac\" names two machines: primevise-arch-machine-1 and mac-mini. Name one by its handle."
    );
}

struct World {
    p: Person,
    ms: Vec<Machine>,
}

impl World {
    fn new() -> World {
        let p = Person::new("u_1", &["laptop", "desk"]);
        let ms = p
            .devices
            .iter()
            .map(|d| Machine {
                device: d.id().to_string(),
                chain_name: d.name.clone(),
                tailscale: None,
            })
            .collect();
        World { p, ms }
    }
    fn writer(&self, name: &str) -> Writer<'_> {
        let d = self.p.device(name);
        Writer {
            device: d.id(),
            signing: &d.signing,
            keys: &self.p.keys,
            current_generation: self.p.chain.generation(),
        }
    }
    fn reader(&self) -> Reader<'_> {
        Reader {
            keys: &self.p.keys,
            chain: &self.p.chain,
        }
    }
    fn names(&self, alias: &str) -> Names {
        let mut n = Names::default();
        n.machines
            .entry(self.ms[0].device.clone())
            .or_default()
            .aliases
            .push(alias.into());
        n
    }
    fn seal(&self, n: &Names, revision: u64, previous: Option<&Pin>) -> Vec<u8> {
        names::seal(n, &self.p.id, revision, previous, &self.writer("laptop")).unwrap()
    }
}

#[test]
fn mn01_the_record_seals_signs_opens_and_holds_to_the_pins() {
    let w = World::new();
    let r1 = w.seal(&w.names("one"), 1, None);
    assert_eq!(r1.len() % 1024, 0, "padded to a multiple of 1 KiB");
    let h1 = names::open(&r1, 1, &w.p.id, None, &w.reader()).unwrap();
    assert_eq!(h1.names, w.names("one"));
    assert_eq!(h1.signer, w.p.device("laptop").id());
    let r2 = w.seal(&w.names("two"), 2, Some(&h1.pin));
    let h2 = names::open(&r2, 2, &w.p.id, Some(&h1.pin), &w.reader()).unwrap();

    let code = |sealed: &[u8], rev: u64, pin: &Pin| {
        names::open(sealed, rev, &w.p.id, Some(pin), &w.reader())
            .unwrap_err()
            .code()
    };
    assert_eq!(code(&r1, 1, &h2.pin), "rollback");
    let other2 = w.seal(&w.names("other"), 2, Some(&h1.pin));
    assert_eq!(code(&other2, 2, &h2.pin), "fork");
    let r3_off = w.seal(&w.names("three"), 3, Some(&Pin::of(2, &other2)));
    assert_eq!(code(&r3_off, 3, &h2.pin), "broken_chain");
    let r3 = w.seal(&w.names("three"), 3, Some(&h2.pin));
    assert!(names::open(&r3, 3, &w.p.id, Some(&h2.pin), &w.reader()).is_ok());
    assert!(
        names::open(&r3, 4, &w.p.id, Some(&h2.pin), &w.reader()).is_err(),
        "served at another revision than signed"
    );
    assert!(
        names::open(&r1, 1, "u_2", None, &w.reader()).is_err(),
        "another person's"
    );

    let stranger = Person::new("u_1", &["laptop"]);
    let d = stranger.device("laptop");
    let forged = names::seal(
        &w.names("x"),
        &w.p.id,
        1,
        None,
        &Writer {
            device: d.id(),
            signing: &d.signing,
            keys: &w.p.keys,
            current_generation: 1,
        },
    )
    .unwrap();
    assert_eq!(
        names::open(&forged, 1, &w.p.id, None, &w.reader())
            .unwrap_err()
            .code(),
        "unlisted_signer"
    );
}

#[test]
fn mn01_a_withheld_or_rolled_back_record_is_refused_and_the_last_good_kept() {
    let w = World::new();
    let reg = MemoryRegistry::new();
    let client = reg.as_device(w.p.device("laptop").id());
    let r1 = w.seal(&w.names("one"), 1, None);
    client.put(RecordKind::MachineNames, &r1, 1, 0).unwrap();
    let h1 = names::read(&client, &w.p.id, None, &w.reader())
        .unwrap()
        .unwrap();
    let r2 = w.seal(&w.names("two"), 2, Some(&h1.pin));
    client.put(RecordKind::MachineNames, &r2, 2, 1).unwrap();
    let h2 = names::read(&client, &w.p.id, Some(&h1), &w.reader())
        .unwrap()
        .unwrap();
    assert_eq!(
        names::read(&client, &w.p.id, Some(&h2), &w.reader())
            .unwrap()
            .as_ref(),
        Some(&h2),
        "nothing newer: the one held"
    );

    reg.set_row(
        RecordKind::MachineNames,
        Stored {
            revision: 3,
            device: None,
            sealed: r1.clone(),
        },
    );
    assert!(
        matches!(
            names::read(&client, &w.p.id, Some(&h2), &w.reader()),
            Err(NamesError::Refused(Refusal::Rollback { .. }))
        ),
        "older bytes served as newer"
    );

    struct Gone;
    impl RecordStore for Gone {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            unreachable!()
        }
        fn get(&self, _: RecordKind, _: u64) -> Result<Fetched, StoreRefusal> {
            Ok(Fetched::Absent)
        }
    }
    assert!(
        matches!(
            names::read(&Gone, &w.p.id, Some(&h2), &w.reader()),
            Err(NamesError::Refused(Refusal::Rollback { pinned: 2, got: 0 }))
        ),
        "a record withheld after one was pinned"
    );
}

#[test]
fn mn01_a_conflicting_write_rereads_rechecks_and_retries_once() {
    let w = World::new();
    let reg = MemoryRegistry::new();
    let (laptop, desk) = (
        reg.as_device(w.p.device("laptop").id()),
        reg.as_device(w.p.device("desk").id()),
    );
    let now: Timestamp = "2026-12-12T12:00:00Z".parse().unwrap();
    let (wl, wd, r) = (w.writer("laptop"), w.writer("desk"), w.reader());
    let cx = |writer| Context {
        person: &w.p.id,
        writer,
        reader: &r,
        machines: &w.ms,
        by: ChangedBy::Person {
            device: w.ms[0].device.clone(),
        },
        now,
    };
    let (cl, cd) = (cx(&wl), cx(&wd));

    let (held, _) = names::write(
        &laptop,
        None,
        &w.ms[0].device,
        &Change::Rename {
            name: "Laptop One".into(),
        },
        &cl,
    )
    .unwrap();
    assert_eq!(held.revision, 1);
    let (_, _) = names::write(
        &desk,
        Some(&held),
        &w.ms[1].device,
        &Change::AliasAdd {
            alias: "studio".into(),
        },
        &cd,
    )
    .unwrap();
    // The laptop still holds revision 1: its write conflicts, reads 2 and
    // lands at 3 with both changes.
    let (h3, a) = names::write(
        &laptop,
        Some(&held),
        &w.ms[0].device,
        &Change::AliasAdd {
            alias: "lap".into(),
        },
        &cl,
    )
    .unwrap();
    assert_eq!(h3.revision, 3);
    assert_eq!(a.after.aliases, vec!["lap".to_owned()]);
    assert_eq!(
        h3.names.machines[&w.ms[1].device].aliases,
        vec!["studio".to_owned()]
    );
    // Re-checked against what landed: the clash is refused.
    let refused = names::write(
        &laptop,
        Some(&held),
        &w.ms[0].device,
        &Change::Rename {
            name: "Studio".into(),
        },
        &cl,
    )
    .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "\"studio\" is already an alias of desk."
    );

    struct Busy(MemoryRegistry, gruntas_core::e2e::DeviceId);
    impl RecordStore for Busy {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            Err(PutError::Conflict { stored: 9 })
        }
        fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
            self.0.as_device(self.1).get(kind, known)
        }
    }
    let busy = Busy(reg.clone(), w.p.device("laptop").id());
    let held3: Held = names::read(&laptop, &w.p.id, None, &r).unwrap().unwrap();
    assert!(
        matches!(
            names::write(&busy, Some(&held3), &w.ms[0].device, &Change::Clear, &cl),
            Err(NamesError::Conflict { stored: 9 })
        ),
        "a second conflict is reported"
    );
}

/// A record whose signer is removed from the list is refused, until a
/// device still on it writes the names it accepted again (`rewrap`), under
/// the new generation: then every reader takes it, and nothing is lost.
#[test]
fn mn01_a_removed_signers_record_is_rewrapped_by_a_listed_device() {
    use gruntas_core::device_chain::{Change as ChainChange, Kind, Subject};
    use gruntas_core::user_key::UserKeys;
    let w = World::new();
    let reg = MemoryRegistry::new();
    let (laptop, desk) = (w.p.device("laptop"), w.p.device("desk"));
    let sealed = w.seal(&w.names("one"), 1, None);
    reg.as_device(laptop.id())
        .put(RecordKind::MachineNames, &sealed, 1, 0)
        .unwrap();
    let held = names::read(&reg.as_device(desk.id()), &w.p.id, None, &w.reader())
        .unwrap()
        .unwrap();
    assert!(!names::stale(&held, &w.reader()));

    let gone = Subject {
        kind: Kind::Device,
        name: laptop.name.clone(),
        os: "linux".into(),
        device: laptop.key.public(),
        signing: laptop.signing.public(),
    };
    let (chain, removed) =
        w.p.chain
            .batch(
                w.p.keys.newest(),
                vec![ChainChange::Remove(gone)],
                desk.id(),
                &desk.signing,
                1_800_000_000,
            )
            .unwrap();
    let keys = UserKeys::new(removed.newest, removed.links).unwrap();
    let after = Reader {
        keys: &keys,
        chain: &chain,
    };
    assert!(names::stale(&held, &after));
    assert_eq!(
        names::read(&reg.as_device(desk.id()), &w.p.id, None, &after)
            .unwrap_err()
            .to_string(),
        NamesError::Refused(Refusal::UnlistedSigner {
            signer: laptop.id().to_string()
        })
        .to_string()
    );

    let by = Writer {
        device: desk.id(),
        signing: &desk.signing,
        keys: &keys,
        current_generation: chain.generation(),
    };
    let fresh = names::rewrap(&reg.as_device(desk.id()), &held, &w.p.id, &by, &after).unwrap();
    assert_eq!(
        (fresh.revision, fresh.generation, fresh.names.clone()),
        (2, 2, held.names.clone())
    );
    assert!(!names::stale(&fresh, &after));
    let read = names::read(&reg.as_device(desk.id()), &w.p.id, Some(&held), &after)
        .unwrap()
        .unwrap();
    assert_eq!(
        read.names, held.names,
        "every reader takes the rewrap, chained from what it pinned"
    );
    assert!(
        matches!(
            names::rewrap(&reg.as_device(desk.id()), &held, &w.p.id, &by, &after),
            Err(NamesError::Conflict { stored: 2 })
        ),
        "a second rewrap of the same revision loses the race"
    );
}

/// The removed device wrote once more before its removal: one listed
/// device read that write and another did not. The rewrap goes over it,
/// chaining from the bytes stored, so both take it and neither is locked
/// out, and a reader served another write at that revision refuses it.
#[test]
fn mn01_a_removed_signers_last_write_is_rewrapped_over_for_every_reader() {
    use gruntas_core::device_chain::{Change as ChainChange, Kind, Subject};
    use gruntas_core::user_key::UserKeys;
    let p = Person::new("u_1", &["laptop", "desk", "studio"]);
    let reg = MemoryRegistry::new();
    let (laptop, desk, studio) = (p.device("laptop"), p.device("desk"), p.device("studio"));
    let before = Reader {
        keys: &p.keys,
        chain: &p.chain,
    };
    let by_laptop = Writer {
        device: laptop.id(),
        signing: &laptop.signing,
        keys: &p.keys,
        current_generation: p.chain.generation(),
    };
    let mut n = Names::default();
    n.machines
        .entry(laptop.id().to_string())
        .or_default()
        .aliases
        .push("one".into());
    let r1 = names::seal(&n, &p.id, 1, None, &by_laptop).unwrap();
    reg.as_device(laptop.id())
        .put(RecordKind::MachineNames, &r1, 1, 0)
        .unwrap();
    let at1 = names::read(&reg.as_device(desk.id()), &p.id, None, &before)
        .unwrap()
        .unwrap();
    n.machines
        .get_mut(&laptop.id().to_string())
        .unwrap()
        .aliases = vec!["last".into()];
    let r2 = names::seal(&n, &p.id, 2, Some(&at1.pin), &by_laptop).unwrap();
    reg.as_device(laptop.id())
        .put(RecordKind::MachineNames, &r2, 2, 1)
        .unwrap();
    let studio_at2 = names::read(&reg.as_device(studio.id()), &p.id, None, &before)
        .unwrap()
        .unwrap();
    let forked2 = names::seal(&Names::default(), &p.id, 2, Some(&at1.pin), &by_laptop).unwrap();

    let gone = Subject {
        kind: Kind::Device,
        name: laptop.name.clone(),
        os: "linux".into(),
        device: laptop.key.public(),
        signing: laptop.signing.public(),
    };
    let (chain, removed) = p
        .chain
        .batch(
            p.keys.newest(),
            vec![ChainChange::Remove(gone)],
            desk.id(),
            &desk.signing,
            1_800_000_000,
        )
        .unwrap();
    let keys = UserKeys::new(removed.newest, removed.links).unwrap();
    let after = Reader {
        keys: &keys,
        chain: &chain,
    };
    let by_desk = Writer {
        device: desk.id(),
        signing: &desk.signing,
        keys: &keys,
        current_generation: chain.generation(),
    };
    let fresh = names::rewrap(&reg.as_device(desk.id()), &at1, &p.id, &by_desk, &after).unwrap();
    assert_eq!(
        (fresh.revision, fresh.names.clone()),
        (3, at1.names.clone()),
        "the desk's names, over the removed laptop's last write"
    );

    let row = reg.row(RecordKind::MachineNames).unwrap();
    assert!(
        names::open(&row.sealed, 3, &p.id, Some(&at1.pin), &after).is_ok(),
        "a reader that pinned revision 1 takes it"
    );
    assert!(
        names::open(&row.sealed, 3, &p.id, Some(&studio_at2.pin), &after).is_ok(),
        "and so does the one that accepted revision 2"
    );
    assert_eq!(
        names::open(&row.sealed, 3, &p.id, Some(&Pin::of(2, &forked2)), &after)
            .unwrap_err()
            .code(),
        "broken_chain",
        "one served another revision 2 refuses it"
    );
}

/// A registry answering a conflict with a stored revision at the top of the
/// range gets an error, never a wrapped revision.
#[test]
fn mn01_a_conflict_at_the_last_revision_is_refused_not_wrapped() {
    let w = World::new();
    struct Top(MemoryRegistry);
    impl RecordStore for Top {
        fn put(&self, _: RecordKind, _: &[u8], _: u64, _: u64) -> Result<Stored, PutError> {
            Err(PutError::Conflict { stored: u64::MAX })
        }
        fn get(&self, _: RecordKind, _: u64) -> Result<Fetched, StoreRefusal> {
            Ok(Fetched::Record(
                self.0.row(RecordKind::MachineNames).unwrap(),
            ))
        }
    }
    let reg = MemoryRegistry::new();
    let laptop = w.p.device("laptop");
    let sealed = w.seal(&w.names("one"), 1, None);
    reg.as_device(laptop.id())
        .put(RecordKind::MachineNames, &sealed, 1, 0)
        .unwrap();
    let held = names::read(&reg.as_device(laptop.id()), &w.p.id, None, &w.reader())
        .unwrap()
        .unwrap();
    let mut stuck = Stored {
        revision: u64::MAX,
        ..reg.row(RecordKind::MachineNames).unwrap()
    };
    let stranger = Person::new("u_1", &["laptop"]);
    let d = stranger.device("laptop");
    stuck.sealed = names::seal(
        &w.names("x"),
        &w.p.id,
        1,
        None,
        &Writer {
            device: d.id(),
            signing: &d.signing,
            keys: &w.p.keys,
            current_generation: 1,
        },
    )
    .unwrap();
    reg.set_row(RecordKind::MachineNames, stuck);
    assert!(names::rewrap(&Top(reg), &held, &w.p.id, &w.writer("desk"), &w.reader()).is_err());
}

/// A change that changes nothing writes nothing, and keeps the undo of
/// the change before.
#[test]
fn mn01_a_change_that_changes_nothing_writes_nothing() {
    let w = World::new();
    let reg = MemoryRegistry::new();
    let laptop = reg.as_device(w.p.device("laptop").id());
    let (wl, r) = (w.writer("laptop"), w.reader());
    let cx = Context {
        person: &w.p.id,
        writer: &wl,
        reader: &r,
        machines: &w.ms,
        by: ChangedBy::Person {
            device: w.ms[0].device.clone(),
        },
        now: "2026-12-12T12:00:00Z".parse().unwrap(),
    };
    let (h1, _) = names::write(
        &laptop,
        None,
        &w.ms[0].device,
        &Change::Rename {
            name: "Laptop One".into(),
        },
        &cx,
    )
    .unwrap();
    let (h2, _) = names::write(
        &laptop,
        Some(&h1),
        &w.ms[0].device,
        &Change::AliasAdd {
            alias: "lap".into(),
        },
        &cx,
    )
    .unwrap();
    let (h3, a) = names::write(
        &laptop,
        Some(&h2),
        &w.ms[0].device,
        &Change::AliasAdd {
            alias: "LAP".into(),
        },
        &cx,
    )
    .unwrap();
    assert!(a.unchanged);
    assert_eq!(h3, h2, "nothing written");
    assert_eq!(
        h3.names.machines[&w.ms[0].device]
            .previous
            .as_ref()
            .unwrap()
            .aliases,
        Vec::<String>::new(),
        "the undo of the alias add stays"
    );
}
