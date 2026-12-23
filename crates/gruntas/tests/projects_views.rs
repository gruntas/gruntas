//! PJ04 (the projects spec, D10, D19, R-PRJ-8, R-PRJ-16): `gruntas
//! projects`, `gruntas project [p]` and gruntas_projects, run as a person
//! and an agent run them. Two of PJ04's acceptance tests live here, beside
//! the CLI they run (moved from crates/gruntas-harness/tests/projects.rs):
//! a project argument named by D10, and the MCP tool's JSON against
//! `--json`. The two-machine reading is there; the goldens are under
//! tests/golden/cases/projects-*.

#![cfg(all(feature = "harness", unix))]

use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ORIGIN: &str = "github.com/trip1/gruntas";
const LOCAL_ID: &str = "0011223344556677";

/// A home with no sync set up, its daemon's lists holding the release
/// train (a blocked task, an open decision) and a local repository's
/// notes, and that repository (`scratch`, no remote).
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let root =
            PathBuf::from("/tmp").join(format!("gruntas-pj04-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("work/scratch/.git");
        std::fs::create_dir_all(repo.join("gruntas")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();
        std::fs::write(repo.join("config"), "[core]\n\tbare = false\n").unwrap();
        std::fs::write(repo.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(repo.join("gruntas/local-id"), LOCAL_ID).unwrap();
        let h = Home(root);
        let env = h.env();
        let dir = gruntas_harness::daemon::dir(&|k: &str| {
            env.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        })
        .unwrap();
        let at = "2026-12-01T00:00:00Z";
        let list = |project: &str, key: &str, tasks: Value| json!({"project": project, "key": key, "title": key, "state": "working", "holder": {"session": "s1", "since": at}, "tasks": tasks, "createdAt": at, "updatedAt": at});
        let lists = json!({
            "lists": [
                list(ORIGIN, "release-train", json!([{"id": "PJ01", "title": "contract", "state": "done"}, {"id": "PJ02", "title": "resolver", "state": "working"}, {"id": "PJ04", "title": "views", "state": "blocked", "dependsOn": ["PJ02"]}])),
                list(&format!("local:{LOCAL_ID}"), "notes", json!([{"id": "t1", "title": "try it", "state": "done"}])),
            ],
            "decisions": [{"id": "3f000000-0000-4000-8000-000000000001", "key": "order", "project": ORIGIN, "list": "release-train", "question": "Merge order for the train?", "options": [{"id": "a", "label": "PJ02 first"}, {"id": "b", "label": "PJ04 first"}], "openedBy": "s1", "openedAt": at, "state": "open"}]
        });
        std::fs::write(dir.join("lists.json"), lists.to_string()).unwrap();
        h
    }

    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            ("HOME", self.0.join("home").display().to_string()),
            ("XDG_RUNTIME_DIR", self.0.join("run").display().to_string()),
            ("GRUNTAS_API_URL", "http://127.0.0.1:9".into()),
            ("GRUNTAS_NO_UPDATE_CHECK", "1".into()),
        ]
    }

    fn scratch(&self) -> PathBuf {
        self.0.join("work/scratch")
    }

    fn command(&self, bin: &str, cwd: &Path) -> Command {
        let mut c = Command::new(bin);
        c.env_clear().envs(self.env()).current_dir(cwd);
        c
    }

    /// `gruntas <args> --json` run in `cwd`: whether it succeeded, and its
    /// envelope.
    fn cli(&self, args: &[&str], cwd: &Path) -> (bool, Value) {
        let out = self
            .command(env!("CARGO_BIN_EXE_gruntas"), cwd)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let said = if out.status.success() {
            &out.stdout
        } else {
            &out.stderr
        };
        (
            out.status.success(),
            serde_json::from_slice(said).unwrap_or_else(|e| {
                panic!(
                    "{args:?}: {e}: {}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                )
            }),
        )
    }

    /// gruntas_projects called with `args` through gruntas-mcp in `cwd`:
    /// its result.
    fn mcp(&self, args: Value, cwd: &Path) -> Value {
        let mut child = self
            .command(env!("CARGO_BIN_EXE_gruntas-mcp"), cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let calls = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "gruntas_projects", "arguments": args}}),
        ];
        {
            let mut stdin = child.stdin.take().unwrap();
            for c in calls {
                writeln!(stdin, "{c}").unwrap();
            }
        }
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        last["result"].clone()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn pj04_a_project_argument_goes_through_the_d10_resolver_and_an_unknown_one_gets_the_close_match_error()
 {
    let h = Home::new("d10");
    let here = h.scratch();
    // Every step of D10 that names the train's project names its page.
    for arg in [
        "gruntas",
        "GRUNTAS",
        "github.com/trip1/gruntas",
        "https://github.com/Trip1/Gruntas.git",
        "trip1/gruntas",
    ] {
        let (ok, v) = h.cli(&["project", arg], &here);
        assert!(ok, "{arg}: {v}");
        assert_eq!(
            (v["data"]["alias"].as_str(), v["data"]["origin"].as_str()),
            (Some("gruntas"), Some(ORIGIN)),
            "{arg}"
        );
    }
    // `.` is the resolver's, and the local project reads by its alias.
    for arg in [".", "scratch", "local:scratch"] {
        let (ok, v) = h.cli(&["project", arg], &here);
        assert!(ok, "{arg}: {v}");
        assert_eq!(
            (v["data"]["alias"].as_str(), v["data"]["local"].as_bool()),
            (Some("scratch"), Some(true)),
            "{arg}: {v}"
        );
    }
    // Unknown: an error naming the close match and gruntas projects, never
    // an empty page; the MCP tool says the same.
    let (ok, v) = h.cli(&["project", "grunt"], &here);
    assert!(!ok);
    assert_eq!(v["error"]["error"], "unknown_project");
    assert_eq!(
        (
            v["error"]["message"].as_str(),
            v["error"]["why"].as_str(),
            v["error"]["fix_command"].as_str()
        ),
        (
            Some("No project called grunt"),
            Some("Did you mean gruntas (github.com/trip1/gruntas)?"),
            Some("gruntas projects")
        )
    );
    let r = h.mcp(json!({"project": "grunt"}), &here);
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("No project called grunt. Did you mean gruntas (github.com/trip1/gruntas)? See every project: gruntas projects"), "{r}");
}

#[test]
fn pj04_gruntas_projects_returns_the_overview_and_with_project_the_page_and_its_json_matches_json()
{
    let h = Home::new("mcp");
    let here = h.scratch();
    let (ok, overview) = h.cli(&["projects"], &here);
    assert!(ok, "{overview}");
    let r = h.mcp(json!({}), &here);
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(
        r["structuredContent"], overview["data"],
        "the overview's JSON is `gruntas projects --json`'s"
    );
    let aliases: Vec<&str> = overview["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["alias"].as_str().unwrap())
        .collect();
    assert_eq!(aliases, ["gruntas", "scratch"]);
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("<agent-text from \"gruntas projects\">\ngruntas   github.com/trip1/gruntas    lists 1/3 · 1 blocked   1 decision\n"), "the agents' text, framed as theirs: {text}");

    for p in ["gruntas", "scratch"] {
        let (ok, page) = h.cli(&["project", p], &here);
        assert!(ok, "{page}");
        let r = h.mcp(json!({"project": p}), &here);
        assert_eq!(
            r["structuredContent"], page["data"],
            "{p}'s page is `gruntas project {p} --json`'s"
        );
    }
    let r = h.mcp(json!({"project": "gruntas"}), &here);
    assert_eq!(
        r["structuredContent"]["lists"][0]["blockedTasks"][0],
        json!({"id": "PJ04", "title": "views", "why": "waiting on PJ02"})
    );
    assert_eq!(
        r["structuredContent"]["decisions"][0]["question"],
        "Merge order for the train?"
    );
    assert_eq!(
        h.mcp(json!({"project": 3}), &here)["isError"],
        true,
        "a project is a name"
    );
}

/// PJ08 (D22, R-PRJ-18): `gruntas project set cluster <c>` and `set cluster
/// none`, run in the repository, write its Project record, and the
/// cluster shows in `gruntas projects` and `gruntas project`, then is gone.
/// The local project's record is kept here alone; with no registry to
/// ask, a qualified name is taken as spelt and said to be unchecked. The
/// two-machine round trip through the store is in
/// crates/gruntas-harness/tests/projects.rs (pj08).
#[test]
fn pj08_project_set_cluster_and_none_write_the_record_and_show_in_both_views() {
    let h = Home::new("cluster");
    let here = h.scratch();
    let (ok, v) = h.cli(&["project", "set", "cluster", "acme/design"], &here);
    assert!(ok, "{v}");
    assert_eq!(
        (v["alias"].as_str(), v["cluster"].as_str()),
        (Some("scratch"), Some("acme/design")),
        "{v}"
    );
    let (_, overview) = h.cli(&["projects"], &here);
    let row = overview["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["alias"] == "scratch")
        .cloned()
        .unwrap();
    assert_eq!(row["cluster"], "acme/design", "{overview}");
    let (_, page) = h.cli(&["project", "."], &here);
    assert_eq!(page["data"]["cluster"], "acme/design", "{page}");
    let text = h
        .command(env!("CARGO_BIN_EXE_gruntas"), &here)
        .args(["project", "scratch", "--format", "human"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .lines()
            .any(|l| l == "Cluster    acme/design"),
        "{}",
        String::from_utf8_lossy(&text.stdout)
    );

    let said = h
        .command(env!("CARGO_BIN_EXE_gruntas"), &here)
        .args([
            "project",
            "set",
            "cluster",
            "acme/design",
            "--format",
            "human",
        ])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&said.stdout);
    assert!(
        said.starts_with("scratch's cluster is design in workspace acme (not checked: "),
        "{said}"
    );
    let (ok, v) = h.cli(&["project", "set", "cluster", "none"], &here);
    assert!(ok, "{v}");
    assert_eq!(
        (v["alias"].as_str(), &v["cluster"]),
        (Some("scratch"), &Value::Null),
        "{v}"
    );
    let (_, overview) = h.cli(&["projects"], &here);
    assert!(
        overview["data"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["cluster"].is_null()),
        "{overview}"
    );
    let (_, page) = h.cli(&["project", "."], &here);
    assert!(page["data"]["cluster"].is_null(), "{page}");

    // A name that is no cluster's is refused before anything is written.
    let (ok, v) = h.cli(&["project", "set", "cluster", "a/b/c"], &here);
    assert!(!ok);
    assert_eq!(v["error"]["error"], "bad_argument", "{v}");
    let (ok, v) = h.cli(&["project", "set", "colour", "red"], &here);
    assert!(!ok, "{v}");
}
