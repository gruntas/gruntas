//! The revision-ledger corpus (artifact-revisions spec, R-REV-5): every
//! accept and refuse rule of `gruntas_core::revision`'s verifier as a case
//! the registry's suite replays, written to
//! `tests/fixtures/revision_ledger_corpus.json`, so the registry never
//! stores an entry the CLI refuses.
//!
//! Every key and signature is deterministic (Ed25519 signs
//! deterministically), so the file is too. This test fails when the
//! committed file differs from what it would write;
//! `GRUNTAS_UPDATE_CORPUS=1 cargo test -p gruntas-core --test
//! revision_ledger_corpus` rewrites it after an intended change.
//!
//! A case holds a ledger export (`ledger`, exactly what
//! `GET /v1/artifacts/:slug/revisions` serves), the bytes a verifier
//! fetched for some revisions (`bytes`, hex by n), the head it remembers
//! (`head`, or null), and what reading then verifying it under the
//! corpus's `keys` returns: accepted with the chain's head and counts, or
//! refused with a reason code and the revision number (null for the ledger
//! as a whole). The codes are this file's contract.

use gruntas_core::e2e::hex;
use gruntas_core::revision::{
    DEV_SEED, Entry, Head, Ledger, LedgerKey, MAX_REVISIONS, Metadata, Revision, Signer,
    content_digest,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const T: u64 = 1_790_000_000;
const CHAIN: &str = "chn_0c0ffee0c0ffee0c0ffee0c0";
const GENERATOR: &str = "crates/gruntas-core/tests/revision_ledger_corpus.rs (gruntas)";
const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/revision_ledger_corpus.json"
);
const SECOND_SEED: [u8; 32] = [0x2e; 32];
const STRANGER_SEED: [u8; 32] = [0x5a; 32];

fn keys() -> Vec<LedgerKey> {
    vec![
        Signer::from_seed(&DEV_SEED).key(),
        Signer::from_seed(&SECOND_SEED).key(),
    ]
}

/// Revision n's bytes, metadata and slug.
fn content(n: u32) -> Vec<u8> {
    format!("revision {n} of the chart\n").into_bytes()
}

fn metadata(n: u32) -> Metadata {
    let mut record = BTreeMap::new();
    record.insert("agent".into(), "claude-code".into());
    record.insert("commit".into(), format!("{:040x}", n));
    record.insert("model".into(), "claude-opus-5-5".into());
    Metadata {
        note: if n == 1 {
            String::new()
        } else {
            format!("Fix the legend, take {n}")
        },
        filename: "chart.txt".into(),
        content_type: "text/plain".into(),
        byte_size: content(n).len() as u64,
        run: if n.is_multiple_of(2) {
            format!("run_{n:024}")
        } else {
            String::new()
        },
        record,
    }
}

fn slug(n: u32) -> String {
    format!("art_{n:024x}")
}

fn entry(n: u32, prev: [u8; 32]) -> Entry {
    Entry {
        chain: CHAIN.into(),
        n,
        prev,
        content: content_digest(&content(n)),
        metadata: metadata(n).digest().unwrap(),
        created: T + u64::from(n) * 60,
    }
}

fn revision(signed: gruntas_core::revision::SignedEntry, n: u32) -> Revision {
    Revision {
        signed,
        slug: slug(n),
        deleted_at: None,
        metadata: Some(metadata(n)),
        url: Some(format!("https://gruntas.com/a/{}/chart.txt", slug(n))),
        bytes: None,
    }
}

/// A chain of `len`, each revision signed by `signer`.
fn chain_by(len: u32, signer: &Signer) -> Vec<Revision> {
    let mut out: Vec<Revision> = Vec::new();
    for n in 1..=len {
        let prev = out.last().map_or([0; 32], |r| r.signed.hash());
        out.push(revision(signer.sign(&entry(n, prev)).unwrap(), n));
    }
    out
}

fn chain(len: u32) -> Vec<Revision> {
    chain_by(len, &Signer::from_seed(&DEV_SEED))
}

/// The same revision with its entry replaced, re-signed.
fn resign(r: &Revision, e: &Entry, signer: &Signer) -> Revision {
    Revision {
        signed: signer.sign(e).unwrap(),
        ..r.clone()
    }
}

fn tombstone(r: &mut Revision) {
    r.deleted_at = Some("2026-12-11T09:00:00Z".into());
    r.metadata = None;
    r.url = None;
}

fn ledger(revisions: Vec<Revision>) -> Ledger {
    Ledger {
        chain: CHAIN.into(),
        visibility: "public".into(),
        revisions,
    }
}

/// Reads and verifies an export as a client does: parse, then put the
/// fetched bytes beside their revisions, then verify.
fn run(export: &Value, bytes: &BTreeMap<u32, Vec<u8>>, head: Option<Head>) -> Value {
    let verdict = Ledger::from_json(export).and_then(|mut l| {
        for (n, b) in bytes {
            if let Some(r) = l.revisions.get_mut(*n as usize - 1) {
                r.bytes = Some(b.clone());
            }
        }
        l.verify(&keys(), head)
    });
    match verdict {
        Ok(v) => {
            json!({ "accept": { "chain": v.chain, "head": { "n": v.head.n, "hash": hex(&v.head.hash) }, "revisions": v.revisions, "tombstones": v.tombstones, "key_ids": v.key_ids } })
        }
        Err(r) => json!({ "refuse": { "code": r.code, "n": r.n } }),
    }
}

fn head(revisions: &[Revision], n: u32) -> Option<Head> {
    Some(Head {
        n,
        hash: revisions[n as usize - 1].signed.hash(),
    })
}

fn case(
    name: &str,
    rule: &str,
    export: Value,
    bytes: BTreeMap<u32, Vec<u8>>,
    head: Option<Head>,
) -> Value {
    let expect = run(&export, &bytes, head);
    json!({
        "name": name,
        "rule": rule,
        "ledger": export,
        "bytes": bytes.iter().map(|(n, b)| (n.to_string(), json!(hex(b)))).collect::<serde_json::Map<_, _>>(),
        "head": head.map(|h| json!({ "n": h.n, "hash": hex(&h.hash) })),
        "expect": expect,
    })
}

fn no_bytes() -> BTreeMap<u32, Vec<u8>> {
    BTreeMap::new()
}

fn cases() -> Vec<Value> {
    let dev = Signer::from_seed(&DEV_SEED);
    let mut out = Vec::new();
    let mut add =
        |name: &str,
         rule: &str,
         export: Value,
         bytes: BTreeMap<u32, Vec<u8>>,
         head: Option<Head>| out.push(case(name, rule, export, bytes, head));
    let five = {
        let mut c = chain(5);
        tombstone(&mut c[2]);
        c
    };

    // Accepted.
    add(
        "chain_of_one",
        "an artifact never revised is a chain of one",
        ledger(chain(1)).to_json(),
        no_bytes(),
        None,
    );
    add(
        "chain_of_five_one_tombstone",
        "a tombstone keeps its entry, digests and signature; the chain still verifies",
        ledger(five.clone()).to_json(),
        no_bytes(),
        None,
    );
    add(
        "bytes_match",
        "bytes a verifier fetched match their entry's content digest",
        ledger(chain(2)).to_json(),
        (1..=2).map(|n| (n, content(n))).collect(),
        None,
    );
    {
        let mut c = chain(2);
        let prev = c[1].signed.hash();
        c.push(revision(
            Signer::from_seed(&SECOND_SEED)
                .sign(&entry(3, prev))
                .unwrap(),
            3,
        ));
        add(
            "rotated_key",
            "entries under two pinned keys verify, each under its own",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
    }
    add(
        "head_same",
        "a machine takes the head it remembers",
        ledger(five.clone()).to_json(),
        no_bytes(),
        head(&five, 5),
    );
    add(
        "head_extended",
        "a machine takes a ledger that extends the head it remembers",
        ledger(five.clone()).to_json(),
        no_bytes(),
        head(&five, 3),
    );

    // The ledger as a whole.
    add(
        "empty",
        "a ledger has at least one revision",
        ledger(vec![]).to_json(),
        no_bytes(),
        None,
    );
    {
        let mut l = ledger(chain(1)).to_json();
        l["revisions"] = Value::Array(vec![json!({}); MAX_REVISIONS + 1]);
        add(
            "too_long",
            "a chain holds at most 1,000 revisions; counted before any entry is read",
            l,
            no_bytes(),
            None,
        );
        let mut f = ledger(chain(1)).to_json();
        f["format"] = json!("gruntas/revision-ledger/v2");
        add(
            "unknown_format",
            "the export's format is gruntas/revision-ledger/v1",
            f,
            no_bytes(),
            None,
        );
    }

    // One entry's encoding and export.
    {
        let mut l = ledger(chain(2)).to_json();
        let e = l["revisions"][1]["entry"].as_str().unwrap().to_owned();
        let flipped = format!(
            "{}{:x}{}",
            &e[..100],
            u8::from_str_radix(&e[100..101], 16).unwrap() ^ 1,
            &e[101..]
        );
        l["revisions"][1]["entry"] = json!(flipped);
        add(
            "byte_changed",
            "any byte of an entry changed is refused: its hash no longer matches",
            l,
            no_bytes(),
            None,
        );
    }
    {
        // The byte changed and the hash shown recomputed: the signature catches it.
        let mut c = chain(2);
        c[1].signed.bytes[90] ^= 1;
        add(
            "byte_changed_hash_recomputed",
            "an entry changed with its hash recomputed fails its signature",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
    }
    {
        let mut l = ledger(chain(2)).to_json();
        l["revisions"][1]["sha256"] = json!(hex(&[7; 32]));
        add(
            "fields_mismatch",
            "the fields an export shows are its entry's",
            l,
            no_bytes(),
            None,
        );
    }
    {
        let mut c = chain(1);
        c[0].signed.bytes[19] = 2;
        add(
            "unknown_version",
            "an entry's version is 1",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
        let mut c = chain(1);
        c[0].signed.bytes.push(0);
        add(
            "trailing_bytes",
            "an entry has no trailing bytes",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
    }

    // Order and chaining.
    {
        let c = chain(2);
        let mut e = entry(3, c[1].signed.hash());
        e.n = 4;
        let mut gap = c.clone();
        gap.push(resign(&revision(c[1].signed.clone(), 3), &e, &dev));
        add(
            "n_gap",
            "n is one more than the entry before it",
            ledger(gap).to_json(),
            no_bytes(),
            None,
        );
        let mut e = entry(2, c[1].signed.hash());
        e.n = 2;
        let mut repeat = c.clone();
        repeat.push(resign(&revision(c[1].signed.clone(), 3), &e, &dev));
        add(
            "n_repeat",
            "no n appears twice",
            ledger(repeat).to_json(),
            no_bytes(),
            None,
        );
        let mut e = entry(2, [0; 32]);
        e.n = 2;
        add(
            "starts_at_two",
            "a ledger starts at n = 1",
            ledger(vec![resign(&c[0], &e, &dev)]).to_json(),
            no_bytes(),
            None,
        );
        let mut fork = c.clone();
        fork[1] = resign(&c[1], &entry(2, [9; 32]), &dev);
        add(
            "prev_mismatch",
            "prev is the previous entry's hash",
            ledger(fork).to_json(),
            no_bytes(),
            None,
        );
        add(
            "genesis_prev",
            "n = 1 names no previous entry",
            ledger(vec![resign(&c[0], &entry(1, [1; 32]), &dev)]).to_json(),
            no_bytes(),
            None,
        );
        let mut e = entry(2, c[0].signed.hash());
        e.chain = "chn_another".into();
        add(
            "chain_mismatch",
            "every entry is in the export's chain",
            ledger(vec![c[0].clone(), resign(&c[1], &e, &dev)]).to_json(),
            no_bytes(),
            None,
        );
    }

    // Signatures and keys.
    {
        let mut c = chain(2);
        c[1].signed.signature[0] ^= 1;
        add(
            "bad_signature",
            "every signature verifies, strictly",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
        let mut c = chain(2);
        c[1].signed.key_id = Signer::from_seed(&SECOND_SEED).key().id;
        add(
            "key_id_swapped",
            "a signature verifies under the key its id names, not another pinned one",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
        add(
            "unknown_key",
            "an entry under a key id this release does not pin is refused",
            ledger(chain_by(2, &Signer::from_seed(&STRANGER_SEED))).to_json(),
            no_bytes(),
            None,
        );
    }

    // Metadata, bytes and tombstones.
    {
        let mut c = chain(2);
        c[1].metadata.as_mut().unwrap().note = "Something else".into();
        add(
            "note_changed",
            "a note is the one its entry's metadata digest signed",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
        let mut c = chain(2);
        c[1].metadata
            .as_mut()
            .unwrap()
            .record
            .insert("model".into(), "another".into());
        add(
            "record_changed",
            "the production record is the one its entry signed",
            ledger(c).to_json(),
            no_bytes(),
            None,
        );
        add(
            "content_mismatch",
            "bytes a verifier fetched that are not the entry's are refused",
            ledger(chain(2)).to_json(),
            [(2, b"tampered".to_vec())].into(),
            None,
        );
        let mut t = five.clone();
        t[2].metadata = Some(metadata(3));
        add(
            "tombstone_note",
            "a tombstone carries no note",
            ledger(t).to_json(),
            no_bytes(),
            None,
        );
        let mut t = five.clone();
        t[2].url = Some("https://gruntas.com/a/x/chart.txt".into());
        add(
            "tombstone_link",
            "a tombstone carries no byte link",
            ledger(t).to_json(),
            no_bytes(),
            None,
        );
        add(
            "tombstone_bytes",
            "a tombstone has no bytes to fetch",
            ledger(five.clone()).to_json(),
            [(3, content(3))].into(),
            None,
        );
    }

    // The head a machine remembers.
    {
        add(
            "head_older",
            "a machine refuses a ledger shorter than the head it remembers",
            ledger(five[..3].to_vec()).to_json(),
            no_bytes(),
            head(&five, 5),
        );
        let mut rogue = five[..2].to_vec();
        let prev = rogue[1].signed.hash();
        let mut e = entry(3, prev);
        e.created += 1;
        rogue.push(revision(dev.sign(&e).unwrap(), 3));
        add(
            "head_forked",
            "a machine refuses a ledger with another entry at the head it remembers",
            ledger(rogue).to_json(),
            no_bytes(),
            head(&five, 3),
        );
    }
    out
}

fn corpus() -> String {
    let v = json!({
        "generator": GENERATOR,
        "about": "Revision-ledger verifier cases (artifact-revisions spec, R-REV-1 to R-REV-6). `ledger` is the export GET /v1/artifacts/:slug/revisions serves; `bytes` the revision bytes a verifier fetched, hex by n; `head` the head it remembers, or null; `keys` the pinned ledger keys; expect is Ledger::from_json then Ledger::verify. Codes and n are the contract; see the generator's module doc.",
        "keys": keys().iter().map(|k| json!({ "id": k.id, "public_key": hex(&k.public) })).collect::<Vec<_>>(),
        "cases": cases(),
    });
    serde_json::to_string_pretty(&v).unwrap() + "\n"
}

/// The committed corpus is exactly what this generator writes.
#[test]
fn r_rev_5_the_revision_ledger_corpus_is_current() {
    let fresh = corpus();
    if std::env::var_os("GRUNTAS_UPDATE_CORPUS").is_some() {
        std::fs::write(PATH, &fresh).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(PATH).unwrap_or_default();
    assert!(
        committed == fresh,
        "tests/fixtures/revision_ledger_corpus.json is stale: rerun with GRUNTAS_UPDATE_CORPUS=1 and commit it"
    );
}

/// Each case comes out the way its rule says: a sanity check on the
/// cases, so a rule is not recorded the wrong way round.
#[test]
fn r_rev_4_the_corpus_covers_every_refusal() {
    let v: Value = serde_json::from_str(&corpus()).unwrap();
    let cases = v["cases"].as_array().unwrap();
    let get = |n: &str| {
        cases
            .iter()
            .find(|c| c["name"] == n)
            .unwrap_or_else(|| panic!("no case {n}"))
    };
    for n in [
        "chain_of_one",
        "chain_of_five_one_tombstone",
        "bytes_match",
        "rotated_key",
        "head_same",
        "head_extended",
    ] {
        assert!(
            get(n)["expect"]["accept"].is_object(),
            "{n} should be accepted: {}",
            get(n)["expect"]
        );
    }
    assert_eq!(
        get("chain_of_five_one_tombstone")["expect"]["accept"]["tombstones"],
        1
    );
    assert_eq!(
        get("chain_of_five_one_tombstone")["expect"]["accept"]["revisions"],
        5
    );
    let refused = |n: &str, code: &str, at: Value| {
        assert_eq!(
            get(n)["expect"]["refuse"],
            json!({ "code": code, "n": at }),
            "{n}"
        );
    };
    refused("empty", "empty", Value::Null);
    refused("too_long", "too_long", Value::Null);
    refused("unknown_format", "malformed", Value::Null);
    refused("byte_changed", "hash_mismatch", json!(2));
    refused("byte_changed_hash_recomputed", "bad_signature", json!(2));
    refused("fields_mismatch", "fields_mismatch", json!(2));
    refused("unknown_version", "unknown_version", json!(1));
    refused("trailing_bytes", "malformed", json!(1));
    refused("n_gap", "n_gap", json!(3));
    refused("n_repeat", "n_gap", json!(3));
    refused("starts_at_two", "n_gap", json!(1));
    refused("prev_mismatch", "prev_mismatch", json!(2));
    refused("genesis_prev", "prev_mismatch", json!(1));
    refused("chain_mismatch", "chain_mismatch", json!(2));
    refused("bad_signature", "bad_signature", json!(2));
    refused("key_id_swapped", "bad_signature", json!(2));
    refused("unknown_key", "unknown_key", json!(1));
    refused("note_changed", "metadata_mismatch", json!(2));
    refused("record_changed", "metadata_mismatch", json!(2));
    refused("content_mismatch", "content_mismatch", json!(2));
    refused("tombstone_note", "tombstone_content", json!(3));
    refused("tombstone_link", "tombstone_content", json!(3));
    refused("tombstone_bytes", "tombstone_content", json!(3));
    refused("head_older", "head_older", json!(3));
    refused("head_forked", "head_forked", json!(3));
}

/// Every single-byte change of any entry in an accepted ledger is refused
/// (the ticket's acceptance), whether or not the hash shown follows it.
#[test]
fn r_rev_4_any_single_byte_change_is_refused() {
    let mut five = chain(5);
    tombstone(&mut five[2]);
    let keys = keys();
    assert!(ledger(five.clone()).verify(&keys, None).is_ok());
    for i in 0..five.len() {
        for at in 0..five[i].signed.bytes.len() {
            let mut c = five.clone();
            c[i].signed.bytes[at] ^= 0x01;
            assert!(
                ledger(c.clone()).verify(&keys, None).is_err(),
                "entry {i} byte {at}"
            );
            assert!(Ledger::from_json(&ledger(five.clone()).to_json()).is_ok());
            let mut export = ledger(five.clone()).to_json();
            export["revisions"][i]["entry"] = json!(hex(&c[i].signed.bytes));
            assert!(
                Ledger::from_json(&export)
                    .and_then(|l| l.verify(&keys, None))
                    .is_err(),
                "export entry {i} byte {at}"
            );
        }
    }
}

/// An export round-trips through the reader unchanged.
#[test]
fn r_rev_6_the_export_round_trips() {
    let mut five = chain(5);
    tombstone(&mut five[2]);
    let l = ledger(five);
    assert_eq!(Ledger::from_json(&l.to_json()).unwrap(), l);
}
