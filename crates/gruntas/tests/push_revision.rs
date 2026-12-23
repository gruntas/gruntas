//! `gruntas push --revises` against the stand-in registry (RV04, R-REV-30 to
//! R-REV-32): a v2 and a v3 that name their chain, a link accepted wherever a
//! slug is, one file only and refused before any upload, and the conflict
//! that names the head. The binary runs as a subprocess with an empty
//! environment and a temporary HOME, as `wire_shape.rs` does.

use serde_json::Value;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

struct Gruntas {
    home: PathBuf,
    api: String,
}

impl Gruntas {
    /// Whether it succeeded, and what it printed (stdout and stderr).
    fn run(&self, args: &[&str], keyed: bool, json: bool) -> (bool, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        cmd.args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("GRUNTAS_API_URL", &self.api)
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .current_dir(self.home.parent().unwrap());
        // Piped, the CLI answers JSON unless it is asked for the human form.
        cmd.args(if json { ["--json"] } else { ["--format=human"] });
        if keyed {
            cmd.env("GRUNTAS_TOKEN", "krowk_sk_test");
        }
        let out = cmd.output().unwrap();
        (
            out.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (ok, out) = self.run(args, true, true);
        assert!(ok, "gruntas {} failed:\n{out}", args.join(" "));
        serde_json::from_str(&out).unwrap()
    }

    fn count(&self) -> usize {
        self.ok(&["artifacts", "list"])["data"]["artifacts"]
            .as_array()
            .unwrap()
            .len()
    }
}

fn setup() -> (gruntas_devregistry::Running, Gruntas, PathBuf) {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "gruntas-rv04-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let dir = dir.canonicalize().unwrap();
    let g = Gruntas {
        home: dir.join("home"),
        api: format!("{}/v1", registry.url()),
    };
    (registry, g, dir)
}

fn write(dir: &std::path::Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p.display().to_string()
}

fn slug(v: &Value) -> String {
    v["data"]["artifacts"][0]["slug"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_push_with_revises_makes_v2_and_v3_and_names_the_chain_and_a_link_stands_for_a_slug() {
    let (_registry, g, dir) = setup();
    let v1 = slug(&g.ok(&["push", &write(&dir, "chart.txt", "one")]));

    let (ok, out) = g.run(
        &[
            "push",
            &write(&dir, "chart.txt", "two"),
            "--revises",
            &v1,
            "--note",
            "Fix the legend",
        ],
        true,
        false,
    );
    assert!(ok, "{out}");
    let pushed = out
        .lines()
        .find(|l| l.contains("Pushed v2 of chn_"))
        .unwrap_or_else(|| panic!("no `Pushed v2 of chn_…` line:\n{out}"));
    assert!(pushed.contains("→ http"), "{pushed}");

    // The head is v2 now; naming it by its card link is naming it by slug.
    let v2 = g.ok(&["artifacts", "list"])["data"]["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["slug"].as_str().unwrap().to_string())
        .find(|s| *s != v1)
        .unwrap();
    let v3 = g.ok(&[
        "push",
        &write(&dir, "chart.txt", "three"),
        "--revises",
        &format!("https://gruntas.com/a/{v2}"),
        "--note",
        "Again",
    ]);
    let rev = &v3["data"]["artifacts"][0]["revision"];
    assert_eq!((rev["n"].as_i64(), rev["of"].as_i64()), (Some(3), Some(3)));
    assert!(rev["chain"].as_str().unwrap().starts_with("chn_"));
    assert_eq!(rev["head"].as_str().unwrap(), slug(&v3));
}

#[test]
fn more_than_one_file_with_revises_is_refused_before_any_upload() {
    let (_registry, g, dir) = setup();
    let v1 = slug(&g.ok(&["push", &write(&dir, "a.txt", "one")]));
    let before = g.count();
    let (ok, out) = g.run(
        &[
            "push",
            &write(&dir, "b.txt", "x"),
            &write(&dir, "c.txt", "y"),
            "--revises",
            &v1,
        ],
        true,
        true,
    );
    assert!(!ok);
    assert!(out.contains("revise_one_file"), "{out}");
    assert_eq!(g.count(), before, "nothing was uploaded");
}

#[test]
fn a_conflict_prints_one_line_that_names_the_head() {
    let (_registry, g, dir) = setup();
    let v1 = slug(&g.ok(&["push", &write(&dir, "a.txt", "one")]));
    let v2 = slug(&g.ok(&[
        "push",
        &write(&dir, "a.txt", "two"),
        "--revises",
        &v1,
        "--note",
        "n",
    ]));
    let before = g.count();

    let (ok, out) = g.run(
        &[
            "push",
            &write(&dir, "a.txt", "late"),
            "--revises",
            &v1,
            "--note",
            "stale",
        ],
        true,
        false,
    );
    assert!(!ok);
    let want = format!(
        "Revising {v1} failed: it is v1 and the head is {v2} (v2). Look at it, then push with --revises {v2}."
    );
    assert_eq!(out.lines().filter(|l| l.contains('✗')).count(), 1, "{out}");
    assert!(out.contains(&want), "want `{want}` in:\n{out}");
    assert!(
        !out.contains("still open"),
        "the run the refused push opened is closed quietly:\n{out}"
    );
    assert_eq!(g.count(), before, "the refused declare made nothing");

    // Structured, for a caller that reads fields.
    let (_, json) = g.run(
        &["push", &write(&dir, "a.txt", "late"), "--revises", &v1],
        true,
        true,
    );
    let body: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(body["error"]["error"], "revision_conflict");
    assert_eq!(
        body["error"]["head"],
        serde_json::json!({ "slug": v2, "n": 2 })
    );
    assert!(body["error"]["chain"].as_str().unwrap().starts_with("chn_"));
}

#[test]
fn other_refusals_are_one_plain_line_each() {
    let (_registry, g, dir) = setup();
    let anonymous = {
        let (ok, out) = g.run(&["push", &write(&dir, "a.txt", "one")], false, true);
        assert!(ok, "{out}");
        slug(&serde_json::from_str(&out).unwrap())
    };
    let file = write(&dir, "b.txt", "two");
    let refused = |args: &[&str], keyed: bool| {
        let (ok, out) = g.run(args, keyed, false);
        assert!(!ok, "{out}");
        out
    };
    // A note alone would be dropped silently.
    assert!(
        refused(&["push", &file, "--note", "x"], true).contains("A note belongs to a revision")
    );
    // Keyless: needs a key, before anything is sent.
    assert!(
        refused(&["push", &file, "--revises", &anonymous], false)
            .contains("Revising needs an API key")
    );
    // An anonymous artifact must be claimed first (D7).
    assert!(
        refused(&["push", &file, "--revises", &anonymous], true)
            .contains(&format!("Claim {anonymous} first"))
    );
    // A blank --revises (an unset variable) is not "no --revises": it would push a plain new artifact.
    let before = g.count();
    assert!(
        refused(&["push", &file, "--revises", ""], true).contains("Pass the artifact to revise")
    );
    assert_eq!(g.count(), before);
    // --private is the chain's to decide.
    assert!(
        refused(&["push", &file, "--revises", &anonymous, "--private"], true)
            .contains("leave --private out")
    );
    assert!(
        refused(
            &["push", &file, "--revises", "art_zzzzzzzzzzzzzzzzzzzzzzzz"],
            true
        )
        .contains("No artifact art_zzzzzzzzzzzzzzzzzzzzzzzz")
    );
}
