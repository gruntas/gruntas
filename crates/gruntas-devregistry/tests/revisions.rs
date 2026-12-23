//! Artifact revisions against the stand-in (the artifact-revisions spec):
//! revise, conflict, the ledger read, restore and the ledger keys, each
//! response held to the shape `artifact_revisions_wire.json` pins, and every
//! ledger it serves verified by the CLI's own verifier.

mod common;

use common::*;
use gruntas_client::e2e::hex;
use gruntas_client::revision::{self, Ledger};
use serde_json::{Value, json};

const OTHER_KEY: &str = "krowk_sk_other";

fn wire() -> Value {
    serde_json::from_str(include_str!(
        "../../gruntas-core/tests/fixtures/artifact_revisions_wire.json"
    ))
    .unwrap()
}

/// A value's shape: its keys and their types, all the way down, without
/// the values a fixture only gives as examples. A production record's keys
/// are the registry's to choose, so only that it is an object counts.
fn shape(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        if k == "record" {
                            json!("object")
                        } else {
                            shape(v)
                        },
                    )
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.first().map(shape).into_iter().collect()),
        Value::String(_) => json!("string"),
        Value::Number(_) => json!("number"),
        Value::Bool(_) => json!("bool"),
        Value::Null => json!("null"),
    }
}

fn wire_error(name: &str) -> Value {
    wire()["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .unwrap()["response"]
        .clone()
}

/// A refusal with the status, code and shape the fixture names.
fn assert_refusal(r: &Response, name: &str) {
    let want = wire_error(name);
    assert_eq!(
        r.status,
        want["status"].as_u64().unwrap() as u16,
        "{name}: {}",
        r.text()
    );
    assert_eq!(r.code(), name);
    assert_eq!(shape(&r.json()), shape(&want["body"]), "{name}'s shape");
}

fn declare_revision(s: &Server, token: &str, revises: &str, body: &str, extra: Value) -> Response {
    let mut artifact = json!({"filename": "a.txt", "content_type": "text/plain", "byte_size": body.len(), "revises": revises, "note": format!("now {body}")});
    artifact
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    request(
        "POST",
        &s.at("/v1/artifacts"),
        token,
        "application/json",
        &json!({ "artifact": artifact }).to_string(),
    )
}

/// Declared against `revises`, uploaded and finalized.
fn revise(s: &Server, token: &str, revises: &str, body: &str) -> Value {
    let r = declare_revision(s, token, revises, body, json!({}));
    assert_eq!(r.status, 201, "declare = {}", r.text());
    let payload = r.json();
    assert_eq!(put(&upload_url(&payload), body), 200);
    let r = finalize(s, token, &payload);
    assert_eq!(r.status, 200, "finalize = {}", r.text());
    r.json()
}

fn ledger(s: &Server, token: &str, slug: &str) -> Value {
    let r = request(
        "GET",
        &s.at(&format!("/v1/artifacts/{slug}/revisions")),
        token,
        "",
        "",
    );
    assert_eq!(r.status, 200, "revisions = {}", r.text());
    r.json()
}

fn verify(export: &Value) -> Result<revision::Verified, revision::Refused> {
    Ledger::from_json(export)?.verify(&revision::pinned(true), None)
}

#[test]
fn r_rev_11_a_revision_appends_to_the_head_and_reads_its_place() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    assert!(
        must_show(&s, TEST_KEY, &v1).get("revision").is_none(),
        "an artifact never revised reads as before"
    );
    let v2 = revise(&s, TEST_KEY, &v1, "two");
    let w = wire();
    assert_eq!(
        shape(&v2["revision"]),
        shape(&w["finalize_revision"]["response"]["body"]["revision"])
    );
    assert_eq!(
        (v2["revision"]["n"].as_u64(), v2["revision"]["of"].as_u64()),
        (Some(2), Some(2))
    );
    assert_eq!(v2["revision"]["note"], "now two");
    let v3 = revise(&s, TEST_KEY, str_of(&v2, "slug"), "three");
    // The middle one, read: every relation, as the fixture's.
    let middle = must_show(&s, TEST_KEY, str_of(&v2, "slug"));
    assert_eq!(
        shape(&middle["revision"]),
        shape(&w["artifact_read"]["response"]["body"]["revision"])
    );
    assert_eq!(middle["revision"]["head"], v3["slug"]);
    assert!(
        middle["revision"]["relations"]["successor-version"]
            .as_str()
            .unwrap()
            .ends_with(str_of(&v3, "slug"))
    );
    assert!(
        middle["revision"]["relations"]["predecessor-version"]
            .as_str()
            .unwrap()
            .ends_with(&v1)
    );
}

#[test]
fn r_rev_11_a_stale_head_is_refused_at_declare_and_at_finalize() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    let v2 = revise(&s, TEST_KEY, &v1, "two");
    let r = declare_revision(&s, TEST_KEY, &v1, "late", json!({}));
    assert_refusal(&r, "revision_conflict");
    let d = &r.json()["error"]["details"];
    assert_eq!(
        (d["head"]["slug"].as_str(), d["head"]["n"].as_u64()),
        (Some(str_of(&v2, "slug")), Some(2))
    );
    assert_eq!(d["chain"], v2["revision"]["chain"]);
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("is v1; the head is {} (v2)", str_of(&v2, "slug")))
    );

    // Two declares on one head: both are told yes, exactly one lands.
    let a = declare_revision(&s, TEST_KEY, str_of(&v2, "slug"), "a", json!({})).json();
    let b = declare_revision(&s, TEST_KEY, str_of(&v2, "slug"), "b", json!({})).json();
    assert_eq!(put(&upload_url(&a), "a"), 200);
    assert_eq!(put(&upload_url(&b), "b"), 200);
    assert_eq!(finalize(&s, TEST_KEY, &a).status, 200);
    assert_refusal(&finalize(&s, TEST_KEY, &b), "revision_conflict");
    assert_eq!(
        ledger(&s, TEST_KEY, &v1)["revisions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn r_rev_10_only_the_owning_workspace_revises() {
    let s = Server::new();
    let public = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    assert_refusal(
        &declare_revision(&s, OTHER_KEY, &public, "x", json!({})),
        "revision_forbidden",
    );
    assert_refusal(
        &declare_revision(&s, "", &public, "x", json!({})),
        "revision_forbidden",
    );
    let body = json!({"artifact": {"filename": "p.txt", "content_type": "text/plain", "byte_size": 1, "visibility": "private"}});
    let private_decl = request(
        "POST",
        &s.at("/v1/artifacts"),
        TEST_KEY,
        "application/json",
        &body.to_string(),
    )
    .json();
    assert_eq!(put_signed(&private_decl, b"p"), 200);
    assert_eq!(finalize(&s, TEST_KEY, &private_decl).status, 200);
    let r = declare_revision(&s, OTHER_KEY, str_of(&private_decl, "slug"), "x", json!({}));
    assert_eq!(
        (r.status, r.code().as_str()),
        (404, "not_found"),
        "a private chain's existence is private"
    );
    let r = request(
        "POST",
        &s.at(&format!("/v1/artifacts/{public}/restorations")),
        OTHER_KEY,
        "",
        "",
    );
    assert_refusal(&r, "revision_forbidden");

    // An anonymous artifact is claimed before it is revised.
    let anon = ready_artifact(&s, "", "anon");
    assert_refusal(
        &declare_revision(&s, TEST_KEY, str_of(&anon, "slug"), "x", json!({})),
        "revision_needs_claim",
    );
    assert_eq!(
        claim(
            &s,
            TEST_KEY,
            str_of(&anon, "slug"),
            str_of(&anon, "claim_token")
        )
        .status,
        200
    );
    revise(&s, TEST_KEY, str_of(&anon, "slug"), "claimed");
}

#[test]
fn r_rev_13_a_revision_takes_its_chains_visibility() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    assert_refusal(
        &declare_revision(&s, TEST_KEY, &v1, "x", json!({"visibility": "private"})),
        "revision_visibility",
    );
    let r = declare_revision(&s, TEST_KEY, &v1, "x", json!({"visibility": "public"}));
    assert_eq!(
        r.status,
        201,
        "naming the chain's own visibility is fine: {}",
        r.text()
    );
}

#[test]
fn r_rev_14_a_chain_holds_a_thousand() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    for _ in 1..revision::MAX_REVISIONS {
        let r = request(
            "POST",
            &s.at(&format!("/v1/artifacts/{v1}/restorations")),
            TEST_KEY,
            "",
            "",
        );
        assert_eq!(r.status, 201, "{}", r.text());
    }
    let export = ledger(&s, TEST_KEY, &v1);
    let head = export["revisions"].as_array().unwrap().last().unwrap()["slug"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_refusal(
        &declare_revision(&s, TEST_KEY, &head, "x", json!({})),
        "revision_limit",
    );
    assert_refusal(
        &request(
            "POST",
            &s.at(&format!("/v1/artifacts/{v1}/restorations")),
            TEST_KEY,
            "",
            "",
        ),
        "revision_limit",
    );
    assert_eq!(verify(&export).unwrap().revisions, revision::MAX_REVISIONS);
}

/// The ticket's acceptance: the verifier accepts the stand-in's export, and
/// refuses it after any single byte of an entry changes.
#[test]
fn r_rev_6_the_ledger_verifies_and_any_byte_changed_does_not() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    let v2 = revise(&s, TEST_KEY, &v1, "two");
    let v3 = revise(&s, TEST_KEY, str_of(&v2, "slug"), "three");
    assert_eq!(take_down(&s, TEST_KEY, str_of(&v2, "slug"), "").status, 204);
    let export = ledger(&s, TEST_KEY, str_of(&v3, "slug"));
    let w = wire();
    assert_eq!(
        shape(&export["revisions"][0]),
        shape(&w["revisions"]["response"]["body"]["revisions"][0]),
        "a standing revision"
    );
    assert_eq!(
        shape(&export["revisions"][1]),
        shape(&w["revisions"]["response"]["body"]["revisions"][2]),
        "a tombstone"
    );
    let v = verify(&export).unwrap();
    assert_eq!((v.revisions, v.tombstones, v.head.n), (3, 1, 3));

    // The bytes behind each standing revision are the ones its entry signed.
    let mut l = Ledger::from_json(&export).unwrap();
    for (r, body) in l.revisions.iter_mut().zip(["one", "", "three"]) {
        if r.deleted_at.is_none() {
            r.bytes = Some(request("GET", r.url.as_deref().unwrap(), TEST_KEY, "", "").body);
            assert_eq!(r.bytes.as_deref(), Some(body.as_bytes()));
        }
    }
    l.verify(&revision::pinned(true), None).unwrap();
    assert_eq!(
        l.verify(&revision::pinned(false), None).unwrap_err().code,
        "unknown_key",
        "a release trusts no dev key against production"
    );

    for (i, r) in export["revisions"].as_array().unwrap().iter().enumerate() {
        let bytes = gruntas_client::e2e::unhex(r["entry"].as_str().unwrap()).unwrap();
        for at in 0..bytes.len() {
            let mut b = bytes.clone();
            b[at] ^= 0x80;
            let mut tampered = export.clone();
            tampered["revisions"][i]["entry"] = json!(hex(&b));
            assert!(
                verify(&tampered).is_err(),
                "revision {i}, byte {at} changed, verified"
            );
        }
    }
}

#[test]
fn r_rev_19_a_restore_appends_a_copy_as_the_new_head() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    let v2 = revise(&s, TEST_KEY, &v1, "two");
    let r = request(
        "POST",
        &s.at(&format!("/v1/artifacts/{v1}/restorations")),
        TEST_KEY,
        "",
        "",
    );
    assert_eq!(r.status, 201, "{}", r.text());
    let restored = r.json();
    let w = wire();
    assert_eq!(
        shape(&restored),
        shape(&w["restoration"]["response"]["body"])
    );
    assert_eq!(
        (
            restored["revision"]["n"].as_u64(),
            restored["revision"]["note"].as_str()
        ),
        (Some(3), Some("Restored v1"))
    );
    assert_eq!(
        request("GET", str_of(&restored, "file_url"), TEST_KEY, "", "").text(),
        "one"
    );
    assert_ne!(restored["slug"], v2["slug"]);
    assert_eq!(
        must_show(&s, TEST_KEY, &v1)["revision"]["head"],
        restored["slug"],
        "every revision names the new head"
    );
    verify(&ledger(&s, TEST_KEY, &v1)).unwrap();
}

#[test]
fn r_rev_16_the_ledger_keys_are_served_keyless_and_pinned() {
    let s = Server::new();
    let r = request("GET", &s.at("/v1/ledger_keys"), "", "", "");
    assert_eq!(r.status, 200, "{}", r.text());
    let keys = r.json();
    let w = wire();
    assert_eq!(
        keys, w["ledger_keys"]["response"]["body"],
        "the stand-in's key is the fixture's"
    );
    let dev = revision::Signer::from_seed(&revision::DEV_SEED).key();
    assert_eq!(keys["ledger_keys"][0]["id"], dev.id);
    assert_eq!(keys["ledger_keys"][0]["public_key"], hex(&dev.public));
}

/// The fixture's own ledger is a real one: the corpus's
/// chain_of_five_one_tombstone, verifying under its keys.
#[test]
fn r_rev_6_the_fixtures_ledger_verifies() {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../gruntas-core/tests/fixtures/revision_ledger_corpus.json"
    ))
    .unwrap();
    let case = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "chain_of_five_one_tombstone")
        .unwrap();
    assert_eq!(
        wire()["revisions"]["response"]["body"],
        case["ledger"],
        "the wire fixture's ledger is stale against the corpus"
    );
    let v = verify(&wire()["revisions"]["response"]["body"]).unwrap();
    assert_eq!((v.revisions, v.tombstones), (5, 1));
}

/// An artifact never revised answers its ledger as a chain of one.
#[test]
fn r_rev_15_a_never_revised_artifact_is_a_chain_of_one() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    assert_eq!(verify(&ledger(&s, TEST_KEY, &v1)).unwrap().revisions, 1);
    assert_eq!(
        request(
            "GET",
            &s.at(&format!("/v1/artifacts/{v1}/revisions")),
            OTHER_KEY,
            "",
            ""
        )
        .status,
        200,
        "a public chain reads for anyone"
    );
}

/// What an entry signed is what the ledger shows, whatever changes on the
/// artifact afterwards (R-REV-12): a run attached later breaks nothing.
#[test]
fn r_rev_12_the_ledger_shows_the_metadata_as_signed() {
    let s = Server::new();
    let v1 = str_of(&ready_artifact(&s, TEST_KEY, "one"), "slug").to_owned();
    let v2 = revise(&s, TEST_KEY, &v1, "two");
    let run = open_run(&s, TEST_KEY);
    assert_eq!(attach(&s, TEST_KEY, str_of(&v2, "slug"), &run).status, 200);
    let export = ledger(&s, TEST_KEY, &v1);
    assert_eq!(export["revisions"][1]["metadata"]["run"], "");
    verify(&export).unwrap();
}
