//! `gruntas history` and `gruntas verify` (artifact revisions, R-REV-33 to
//! R-REV-35), the built binary against the stand-in registry: the ledger
//! printed and exported, verified online and offline, refused with its
//! reason code when tampered or rolled back, and the heads it has seen kept
//! in gruntas's home.

#![cfg(feature = "harness")]

use serde_json::{Value, json};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};

const KEY: &str = "krowk_sk_test";

fn call(method: &str, url: &str, token: &str, body: &str) -> (u16, String) {
    call_as(method, url, token, "application/json", body)
}

fn call_as(method: &str, url: &str, token: &str, content_type: &str, body: &str) -> (u16, String) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    if !token.is_empty() {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let mut res = agent
        .run(
            req.header("Content-Type", content_type)
                .body(body.to_owned())
                .unwrap(),
        )
        .unwrap();
    (
        res.status().as_u16(),
        res.body_mut().read_to_string().unwrap(),
    )
}

struct World {
    _registry: gruntas_devregistry::Running,
    api: String,
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let root =
            std::env::temp_dir().join(format!("gruntas-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        World {
            api: format!("{}/v1", registry.url()),
            _registry: registry,
            root: root.canonicalize().unwrap(),
        }
    }

    fn gruntas_at(&self, api: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.root.join("user"))
            .env("GRUNTAS_HOME", self.root.join("home"))
            .env("GRUNTAS_API_URL", api)
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_TOKEN", KEY)
            .current_dir(self.root.join("work"))
            .output()
            .unwrap()
    }

    fn gruntas(&self, args: &[&str]) -> Output {
        self.gruntas_at(&self.api, args)
    }

    /// A first artifact, then `more` restores of it: a chain of `1 + more`.
    fn chain(&self, more: usize) -> Vec<String> {
        let decl = json!({"artifact": {"filename": "a.txt", "content_type": "text/plain", "byte_size": 3}});
        let (status, body) = call(
            "POST",
            &format!("{}/artifacts", self.api),
            KEY,
            &decl.to_string(),
        );
        assert_eq!(status, 201, "{body}");
        let d: Value = serde_json::from_str(&body).unwrap();
        let slug = d["slug"].as_str().unwrap().to_owned();
        assert_eq!(
            call_as(
                "PUT",
                d["upload"]["url"].as_str().unwrap(),
                "",
                "text/plain",
                "one"
            )
            .0,
            200
        );
        assert_eq!(
            call(
                "PUT",
                &format!("{}/artifacts/{slug}/finalization", self.api),
                KEY,
                ""
            )
            .0,
            200
        );
        let mut slugs = vec![slug.clone()];
        for _ in 0..more {
            let (status, body) = call(
                "POST",
                &format!("{}/artifacts/{slug}/restorations", self.api),
                KEY,
                "",
            );
            assert_eq!(status, 201, "{body}");
            slugs.push(
                serde_json::from_str::<Value>(&body).unwrap()["slug"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        slugs
    }

    fn export(&self, slug: &str) -> Value {
        let out = self.gruntas(&["history", slug, "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn save(&self, name: &str, export: &Value) -> String {
        let p = self.root.join(name);
        std::fs::write(&p, export.to_string()).unwrap();
        p.to_string_lossy().into_owned()
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn r_rev_33_history_prints_the_ledger_and_exports_what_verify_file_takes() {
    let w = World::new("history");
    let slugs = w.chain(2);
    // Any link of the chain reads all of it.
    let out = w.gruntas(&["history", &slugs[1], "--format", "human"]);
    assert!(out.status.success(), "{}", text(&out));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let rows: Vec<&str> = said.lines().collect();
    assert!(rows[0].contains("3 revisions"), "{said}");
    assert_eq!(rows.len(), 4, "{said}");
    assert!(
        rows[1].starts_with("v1  ") && rows[3].starts_with("v3  "),
        "{said}"
    );
    assert!(
        rows[3].contains("\"Restored v1\"") && rows[3].contains("live"),
        "{said}"
    );

    let export = w.export(&slugs[2]);
    assert_eq!(export["format"], "gruntas/revision-ledger/v1");
    assert_eq!(export["revisions"].as_array().unwrap().len(), 3);
    let (_, direct) = call(
        "GET",
        &format!("{}/artifacts/{}/revisions", w.api, slugs[0]),
        KEY,
        "",
    );
    assert_eq!(
        export,
        serde_json::from_str::<Value>(&direct).unwrap(),
        "--json is the registry's export, untouched"
    );
}

#[test]
fn r_rev_34_verify_checks_the_ledger_and_every_revisions_bytes() {
    let w = World::new("verify");
    let slugs = w.chain(2);
    let out = w.gruntas(&["verify", &slugs[0], "--format", "human"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        said.starts_with("Verified 3 revisions, head v3 ")
            && said.contains(", signed by ledger key lk_"),
        "{said}"
    );
    assert!(!said.contains("Offline"), "{said}");

    // A deleted revision still verifies, and is counted.
    assert_eq!(
        call(
            "DELETE",
            &format!("{}/artifacts/{}", w.api, slugs[1]),
            KEY,
            ""
        )
        .0,
        204
    );
    let out = w.gruntas(&["verify", &slugs[2], "--format", "human"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .starts_with("Verified 3 revisions (1 deleted), head v3 "),
        "{}",
        text(&out)
    );

    let json: Value =
        serde_json::from_slice(&w.gruntas(&["verify", &slugs[0], "--format", "json"]).stdout)
            .unwrap();
    assert_eq!(
        (
            json["ok"].as_bool(),
            json["data"]["revisions"].as_u64(),
            json["data"]["deleted"].as_u64(),
            json["data"]["bytes_checked"].as_bool()
        ),
        (Some(true), Some(3), Some(1), Some(true)),
        "{json}"
    );
}

#[test]
fn r_rev_34_verify_file_needs_no_network_and_a_tampered_export_is_refused_with_its_reason() {
    let w = World::new("offline");
    let slugs = w.chain(2);
    let export = w.export(&slugs[0]);
    let file = w.save("ledger.json", &export);
    // The registry is nowhere: a port nothing listens on.
    let dead = "http://127.0.0.1:1/v1";
    let out = w.gruntas_at(dead, &["verify", "--file", &file, "--format", "human"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        said.starts_with("Verified 3 revisions, head v3 ") && said.contains("Offline"),
        "{said}"
    );

    // A signature changed.
    let mut bad = export.clone();
    let sig = bad["revisions"][1]["signature"]
        .as_str()
        .unwrap()
        .to_owned();
    bad["revisions"][1]["signature"] = json!(format!(
        "{}{}",
        if sig.starts_with('0') { "1" } else { "0" },
        &sig[1..]
    ));
    let out = w.gruntas_at(
        dead,
        &[
            "verify",
            "--file",
            &w.save("bad-signature.json", &bad),
            "--format",
            "human",
        ],
    );
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert!(text(&out).contains("bad_signature"), "{}", text(&out));
    let json = w.gruntas_at(
        dead,
        &[
            "verify",
            "--file",
            &w.save("bad-signature.json", &bad),
            "--format",
            "json",
        ],
    );
    let err: Value = serde_json::from_slice(&json.stderr)
        .or_else(|_| serde_json::from_slice(&json.stdout))
        .unwrap();
    assert_eq!(
        (
            err["error"]["error"].as_str(),
            err["error"]["reason"].as_str(),
            err["error"]["revision"].as_u64()
        ),
        (Some("ledger_refused"), Some("bad_signature"), Some(2)),
        "{err}"
    );

    // A revision dropped from the middle.
    let mut gap = export.clone();
    gap["revisions"].as_array_mut().unwrap().remove(1);
    let out = w.gruntas_at(
        dead,
        &[
            "verify",
            "--file",
            &w.save("gap.json", &gap),
            "--format",
            "human",
        ],
    );
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert!(
        text(&out).contains("n_gap") || text(&out).contains("prev_mismatch"),
        "{}",
        text(&out)
    );

    // Not an export at all.
    let junk = w.root.join("junk.json");
    std::fs::write(&junk, "nope").unwrap();
    assert_eq!(
        w.gruntas_at(dead, &["verify", "--file", junk.to_str().unwrap()])
            .status
            .code(),
        Some(4 - 3),
        "a usage error, not a refusal"
    );
}

#[test]
fn r_rev_35_a_rolled_back_or_forked_ledger_is_refused_after_a_head_was_seen() {
    let w = World::new("rollback");
    let slugs = w.chain(2);
    let export = w.export(&slugs[0]);
    assert_eq!(w.gruntas(&["verify", &slugs[0]]).status.code(), Some(0));

    // The memory is in gruntas's home, never the working directory.
    let kept = std::fs::read_to_string(w.root.join("home/revision-heads.json")).unwrap();
    assert!(
        kept.contains(export["chain"].as_str().unwrap()) && kept.contains("\"n\": 3"),
        "{kept}"
    );
    assert!(
        std::fs::read_dir(w.root.join("work"))
            .unwrap()
            .next()
            .is_none(),
        "nothing is left in the working directory"
    );

    // The same chain, cut back to its first two revisions: a valid ledger, but older.
    let mut older = export.clone();
    older["revisions"].as_array_mut().unwrap().truncate(2);
    let out = w.gruntas_at(
        "http://127.0.0.1:1/v1",
        &[
            "verify",
            "--file",
            &w.save("older.json", &older),
            "--format",
            "human",
        ],
    );
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert!(text(&out).contains("head_older"), "{}", text(&out));

    // A head remembered that this ledger does not carry: it forks.
    let mut seen: Value = serde_json::from_str(&kept).unwrap();
    let chain = export["chain"].as_str().unwrap().to_owned();
    seen["chains"][&chain]["hash"] = json!("ab".repeat(32));
    std::fs::write(w.root.join("home/revision-heads.json"), seen.to_string()).unwrap();
    let out = w.gruntas(&["verify", &slugs[2], "--format", "human"]);
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert!(text(&out).contains("head_forked"), "{}", text(&out));

    // A memory that cannot be read is a refusal, not a clean slate.
    std::fs::write(w.root.join("home/revision-heads.json"), "{").unwrap();
    let out = w.gruntas(&["verify", &slugs[2], "--format", "human"]);
    assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    assert!(
        text(&out).contains("revision-heads.json is not valid"),
        "{}",
        text(&out)
    );
}

#[test]
fn r_rev_34_an_unreachable_registry_is_not_a_refusal() {
    let w = World::new("unreachable");
    let slugs = w.chain(0);
    let out = w.gruntas_at("http://127.0.0.1:1/v1", &["verify", &slugs[0]]);
    assert_eq!(out.status.code(), Some(6), "{}", text(&out));
    assert!(!w.root.join("home/revision-heads.json").exists());
}

/// R-REV-33: `gruntas_history` is listed, and returns the ledger: rows as
/// text, the registry's export as the structured result.
#[test]
fn r_rev_33_gruntas_history_is_listed_and_returns_the_ledger() {
    use std::io::Write;
    let w = World::new("mcp");
    let slugs = w.chain(1);
    let export = w.export(&slugs[0]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_gruntas-mcp"))
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", w.root.join("user"))
        .env("GRUNTAS_HOME", w.root.join("home"))
        .env("GRUNTAS_API_URL", &w.api)
        .env("GRUNTAS_TOKEN", KEY)
        .current_dir(w.root.join("work"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let frames = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "gruntas_history", "arguments": {"slug": slugs[1]}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "gruntas_history", "arguments": {}}}),
    ];
    let mut stdin = child.stdin.take().unwrap();
    for f in &frames {
        writeln!(stdin, "{f}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let tools = replies[0]["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "gruntas_history"),
        "listed"
    );
    let result = &replies[1]["result"];
    assert_eq!(result["isError"], json!(false), "{result}");
    assert_eq!(
        result["structuredContent"], export,
        "the structured result is the export"
    );
    assert!(
        result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("2 revisions"),
        "{result}"
    );
    assert_eq!(
        replies[2]["result"]["isError"],
        json!(true),
        "a slug is required"
    );
}
