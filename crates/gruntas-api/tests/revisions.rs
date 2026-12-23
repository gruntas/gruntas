//! RV04: the client's revise call against the wire fixtures and the
//! stand-in registry (R-REV-30, R-REV-31).

use gruntas_api::Client;
use gruntas_api::spec::{Spec, inspect, revision_target};
use serde_json::{Value, json};
use std::net::TcpListener;

fn wire() -> Value {
    serde_json::from_str(include_str!(
        "../../gruntas-core/tests/fixtures/artifact_revisions_wire.json"
    ))
    .unwrap()
}

fn file(name: &str, body: &str) -> Spec {
    let dir = std::env::temp_dir().join(format!("gruntas-api-rv04-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    inspect(path.to_str().unwrap()).unwrap()
}

#[test]
fn a_revising_spec_declares_the_fixtures_fields_and_a_plain_one_adds_none() {
    let want: Vec<String> = wire()["declare_revision"]["request"]["body"]["artifact"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let mut spec = file("chart.txt", "hello");
    spec.revises = "art_x".into();
    spec.note = "Fix the legend colours".into();
    let sent = serde_json::to_value(&spec).unwrap();
    for key in want {
        assert!(sent.get(&key).is_some(), "the declare lacks `{key}`");
    }
    let plain = serde_json::to_value(file("chart.txt", "hello")).unwrap();
    assert!(plain.get("revises").is_none() && plain.get("note").is_none());
}

#[test]
fn the_conflict_names_the_head_in_one_line_and_in_fields() {
    let running = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let c = Client::new(&format!("{}/v1", running.url()), "krowk_sk_test");
    let v1 = c.push(&file("a.txt", "one")).unwrap();
    let mut spec = file("a.txt", "two");
    (spec.revises, spec.note) = (v1.slug.clone(), "second".into());
    let v2 = c.push(&spec).unwrap();
    assert_eq!(v2.revision.as_ref().map(|r| (r.n, r.of)), Some((2, 2)));
    let mut spec = file("a.txt", "three");
    (spec.revises, spec.note) = (v2.slug.clone(), "third".into());
    let v3 = c.push(&spec).unwrap();
    assert_eq!(
        v3.revision.as_ref().map(|r| (r.n, r.of, r.head.as_str())),
        Some((3, 3, v3.slug.as_str()))
    );
    assert_eq!(v3.revision.unwrap().chain, v2.revision.unwrap().chain);

    let mut stale = file("a.txt", "late");
    stale.revises = v2.slug.clone();
    let e = c.push(&stale).unwrap_err();
    assert_eq!(e.code(), "revision_conflict");
    assert_eq!(
        e.fix(),
        format!(
            "Revising {} failed: it is v2 and the head is {} (v3). Look at it, then push with --revises {}",
            v2.slug, v3.slug, v3.slug
        )
    );
    assert_eq!(e.body["head"], json!({ "slug": v3.slug, "n": 3 }));
}

#[test]
fn a_revision_is_one_file_with_a_key_and_a_slug_or_a_link() {
    let ok = |files, revises: &str, note: &str, private, keyed| {
        revision_target(
            files,
            Some(revises).filter(|r| *r != "<none>"),
            note,
            private,
            keyed,
        )
    };
    assert_eq!(
        ok(1, "<none>", "", false, true).unwrap(),
        "",
        "no revision asked for"
    );
    assert_eq!(
        ok(1, "", "", false, true).unwrap_err().code(),
        "bad_revises",
        "given but blank is not absent"
    );
    assert!(ok(1, "  ", "", false, true).is_err());
    assert_eq!(
        ok(1, "art_abcdefghijklmnopqrstuvwx", "", false, true).unwrap(),
        "art_abcdefghijklmnopqrstuvwx"
    );
    assert_eq!(
        ok(
            1,
            "https://gruntas.com/a/art_abcdefghijklmnopqrstuvwx",
            "n",
            false,
            true
        )
        .unwrap(),
        "art_abcdefghijklmnopqrstuvwx"
    );
    assert_eq!(
        ok(2, "art_x", "", false, true).unwrap_err().code(),
        "revise_one_file"
    );
    assert_eq!(
        ok(1, "art_x", "", false, false).unwrap_err().code(),
        "revision_needs_key"
    );
    assert_eq!(
        ok(1, "art_x", "", true, true).unwrap_err().code(),
        "revision_visibility"
    );
    assert_eq!(
        ok(1, "<none>", "note", false, true).unwrap_err().code(),
        "note_needs_revises"
    );
}
