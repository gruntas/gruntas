//! R-ONB-8 and D9: the plugin manifests start the MCP server through one
//! launcher, which runs `gruntas-mcp` when it is on the PATH and `npx` only
//! when it is not, so a machine with gruntas and no Node runs the server.

#![cfg(unix)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const MANIFESTS: [&str; 3] = [
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    "gemini-extension.json",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The `gruntas` MCP server entry of a manifest.
fn server(manifest: &str) -> Value {
    let text = std::fs::read_to_string(root().join(manifest)).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    v["mcpServers"]["gruntas"].clone()
}

/// The launcher's shell script: the argument after `-c`.
fn script(entry: &Value) -> String {
    assert_eq!(entry["command"], "sh", "{entry}");
    let args = entry["args"].as_array().unwrap();
    assert_eq!(args[0], "-c", "{entry}");
    args[1].as_str().unwrap().to_string()
}

#[test]
fn every_manifest_starts_the_server_through_the_same_launcher() {
    let scripts: Vec<String> = MANIFESTS.iter().map(|m| script(&server(m))).collect();
    assert!(scripts.windows(2).all(|w| w[0] == w[1]), "{scripts:?}");
    assert!(scripts[0].contains("exec gruntas-mcp"), "{}", scripts[0]);
    assert!(
        scripts[0].contains("exec npx -y @gruntas/mcp"),
        "{}",
        scripts[0]
    );
}

#[test]
fn the_codex_manifest_keeps_its_environment_variables() {
    let entry = server(".codex-plugin/plugin.json");
    assert_eq!(
        entry["env_vars"],
        serde_json::json!(["XDG_RUNTIME_DIR", "GRUNTAS_HOME"])
    );
}

/// With `gruntas-mcp` on the PATH and nothing else (no node, no npx), the
/// launcher runs the binary itself.
#[test]
fn the_launcher_runs_gruntas_mcp_when_it_is_on_the_path() {
    let dir = std::env::temp_dir().join(format!("gruntas-mcp-launcher-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stub = dir.join("gruntas-mcp");
    std::fs::write(&stub, "#!/bin/sh\necho \"stub $*\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(script(&server(MANIFESTS[0])))
        .arg("sh")
        .env_clear()
        .env("PATH", &dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "stub");
}

/// Without `gruntas-mcp` on the PATH, the launcher runs `npx -y @gruntas/mcp`.
#[test]
fn the_launcher_falls_back_to_npx_without_gruntas_mcp() {
    let dir = std::env::temp_dir().join(format!("gruntas-npx-launcher-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stub = dir.join("npx");
    std::fs::write(&stub, "#!/bin/sh\necho \"npx $*\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(script(&server(MANIFESTS[0])))
        .arg("sh")
        .env_clear()
        .env("PATH", &dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "npx -y @gruntas/mcp"
    );
}
