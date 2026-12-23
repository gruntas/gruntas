//! The gruntas plugin as the agents keep it on disk, for tests that need it
//! current (FL06's doctor rows, FL08's first-run offer).

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The gruntas plugin as this gruntas ships it, installed in `home`'s
/// default Claude Code and Codex config homes, Codex's hooks trusted.
pub fn install_current(home: &Path) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let version = |m: &str| {
        serde_json::from_str::<Value>(&std::fs::read_to_string(root.join(m)).unwrap()).unwrap()["version"].as_str().unwrap().to_string()
    };
    let put = |p: PathBuf, body: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    };
    let v = version(".claude-plugin/plugin.json");
    let dir = home.join(format!(".claude/plugins/cache/gruntas/gruntas/{v}"));
    put(
        dir.join(".claude-plugin/plugin.json"),
        &std::fs::read_to_string(root.join(".claude-plugin/plugin.json")).unwrap(),
    );
    put(
        dir.join("hooks/hooks.json"),
        &std::fs::read_to_string(root.join("hooks/hooks.json")).unwrap(),
    );
    put(home.join(".claude/plugins/installed_plugins.json"), &json!({"version": 2, "plugins": {"gruntas@gruntas": [{"scope": "user", "installPath": dir, "version": v}]}}).to_string());
    let v = version(".codex-plugin/plugin.json");
    let dir = home.join(format!(".codex/plugins/cache/gruntas/gruntas/{v}"));
    put(
        dir.join(".codex-plugin/plugin.json"),
        &std::fs::read_to_string(root.join(".codex-plugin/plugin.json")).unwrap(),
    );
    let hooks = std::fs::read_to_string(root.join("hooks/codex.json")).unwrap();
    put(dir.join("hooks/codex.json"), &hooks);
    let mut config = "[plugins.\"gruntas@gruntas\"]\nenabled = true\n".to_string();
    for (event, groups) in serde_json::from_str::<Value>(&hooks).unwrap()["hooks"]
        .as_object()
        .unwrap()
    {
        let snake: String = event
            .chars()
            .enumerate()
            .flat_map(|(i, c)| {
                (i > 0 && c.is_uppercase())
                    .then_some('_')
                    .into_iter()
                    .chain(c.to_lowercase())
            })
            .collect();
        for (g, group) in groups.as_array().unwrap().iter().enumerate() {
            for h in 0..group["hooks"].as_array().unwrap().len() {
                config.push_str(&format!("[hooks.state.\"gruntas@gruntas:hooks/codex.json:{snake}:{g}:{h}\"]\ntrusted_hash = \"sha256:00\"\n"));
            }
        }
    }
    put(home.join(".codex/config.toml"), &config);
}
