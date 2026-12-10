//! BRD-1, R-CLIENT-1: `gruntas-core` is what the browser device links,
//! compiled for wasm32-unknown-unknown, so it links no networking, no libc
//! and no home directory: nothing it pulls in on that target — directly or
//! through another crate — may be gruntas-api (the registry client and
//! gruntas's home), an HTTP or TLS stack, a runtime, or libc.
//!
//! Like gruntas-client's own test this holds the whole resolved graph, from
//! `cargo metadata`, here filtered to the browser's target, where getrandom
//! asks the browser rather than libc. Dev-dependencies are left out, since
//! no client links a test's. `make core-wasm` then builds it there.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::process::Command;

/// What a client links without.
const FORBIDDEN: &[&str] = &[
    "gruntas-api",
    "gruntas-harness",
    "ureq",
    "rustls",
    "tokio",
    "reqwest",
    "libc",
];

const ROOT: &str = "gruntas-core";

/// The browser's target.
const WASM: &str = "wasm32-unknown-unknown";

/// Each forbidden crate `ROOT` reaches over normal and build edges, with
/// the path it is reached by, from `cargo metadata --format-version 1`.
fn violations(metadata: &Value) -> Vec<String> {
    let names: HashMap<&str, &str> = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .expect("resolve")
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n))
        .collect();
    let root = names
        .iter()
        .find(|(_, n)| **n == ROOT)
        .map(|(id, _)| *id)
        .expect("gruntas-core is in the graph");
    let mut out = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut stack = vec![(root, ROOT.to_string())];
    while let Some((id, path)) = stack.pop() {
        for dep in nodes[id]["deps"].as_array().into_iter().flatten() {
            let linked = dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].as_str() != Some("dev"));
            let dep_id = dep["pkg"].as_str().unwrap();
            if !linked || !seen.insert(dep_id) {
                continue;
            }
            let name = names[dep_id];
            let path = format!("{path} -> {name}");
            // Named where it first comes in, not again for what it brings.
            if FORBIDDEN.contains(&name) {
                out.push(path);
                continue;
            }
            stack.push((dep_id, path));
        }
    }
    out.sort();
    out
}

/// Not `--offline`, unlike the crypto boundary's `--no-deps` call: the
/// resolved graph needs every locked package's manifest, other targets'
/// included, which a runner that built for one target has not fetched.
/// Filtered to `platform`, or the whole graph for None.
fn metadata_for(platform: Option<&str>) -> Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    let mut args = vec![
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--manifest-path",
        root,
    ];
    if let Some(p) = platform {
        args.extend(["--filter-platform", p]);
    }
    let out = Command::new(cargo)
        .args(args)
        .output()
        .expect("cargo metadata runs");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata is JSON")
}

#[test]
fn brd_1_gruntas_core_links_no_network_home_or_libc_on_the_browsers_target() {
    // The forbidden crates are in the workspace's graph, so their absence
    // from gruntas-core's means something.
    let all = metadata_for(None);
    let names: Vec<&str> = all["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    for name in FORBIDDEN {
        assert!(
            names.contains(name),
            "{name} is not in the workspace's graph: the test proves nothing"
        );
    }
    let wasm = metadata_for(Some(WASM));
    let found = violations(&wasm);
    assert!(
        found.is_empty(),
        "gruntas-core links none of {FORBIDDEN:?} on {WASM} (BRD-1): {found:?}"
    );
    // Randomness reaches the browser through getrandom's wasm_js backend.
    let reached = reached(&wasm);
    assert!(
        reached.contains("getrandom") && reached.contains("wasm-bindgen"),
        "getrandom's wasm_js backend is on for {WASM}: {reached:?}"
    );
}

/// The check fails when it should: the real graph with gruntas-api added to
/// gruntas-core directly, libc reached through it as a build dependency,
/// and tokio on one target — and a dev-dependency on tokio, which no
/// client links, not counted.
#[test]
fn brd_1_the_dependency_graph_test_fails_when_gruntas_core_gains_one() {
    let mut m = metadata_for(None);
    let id = |m: &Value, name: &str| {
        m["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (core, api, libc, tokio) = (
        id(&m, ROOT),
        id(&m, "gruntas-api"),
        id(&m, "libc"),
        id(&m, "tokio"),
    );
    let add = |m: &mut Value, from: &str, to: &str, kind: Value, target: Value| {
        let node = m["resolve"]["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == from)
            .unwrap();
        node["deps"].as_array_mut().unwrap().push(serde_json::json!({"name": "x", "pkg": to, "dep_kinds": [{"kind": kind, "target": target}]}));
    };

    // gruntas-api links libc already; this makes it a build dependency too.
    add(&mut m, &core, &api, Value::Null, Value::Null);
    add(&mut m, &core, &tokio, Value::Null, "cfg(windows)".into());
    let found = violations(&m);
    assert!(
        found.contains(&"gruntas-core -> gruntas-api".to_string()),
        "{found:?}"
    );
    assert!(
        found.contains(&"gruntas-core -> tokio".to_string()),
        "a target-specific dependency: {found:?}"
    );
    assert!(
        !found
            .iter()
            .any(|f| f.starts_with("gruntas-core -> gruntas-api -> ")),
        "named where it first comes in: {found:?}"
    );

    let mut dev = metadata_for(Some(WASM));
    assert!(violations(&dev).is_empty(), "the real graph is clean first");
    add(&mut dev, &core, &tokio, "dev".into(), Value::Null);
    add(&mut dev, &core, &libc, "dev".into(), Value::Null);
    assert!(
        violations(&dev).is_empty(),
        "a dev-dependency is not linked: {:?}",
        violations(&dev)
    );
}

/// Every crate's name `ROOT` reaches over normal and build edges.
fn reached(metadata: &Value) -> HashSet<String> {
    let names: HashMap<&str, &str> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| (n["id"].as_str().unwrap(), n))
        .collect();
    let root = names
        .iter()
        .find(|(_, n)| **n == ROOT)
        .map(|(id, _)| *id)
        .unwrap();
    let mut seen = HashSet::from([root]);
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        for dep in nodes[id]["deps"].as_array().into_iter().flatten() {
            let dep_id = dep["pkg"].as_str().unwrap();
            if dep["dep_kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|k| k["kind"].as_str() != Some("dev"))
                && seen.insert(dep_id)
            {
                stack.push(dep_id);
            }
        }
    }
    seen.into_iter().map(|id| names[id].to_string()).collect()
}
