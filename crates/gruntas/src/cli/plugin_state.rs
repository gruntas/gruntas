//! FL06: where the gruntas plugin stands in each agent's config home, for
//! `gruntas doctor`: the plugin, its MCP server and its hooks, each read
//! from the files Claude Code and Codex keep in the home. No vendor CLI is
//! run, and nothing is written: the command that fixes a row is said, never
//! run, and takes the plugin from where this build takes it (a release
//! build's own copy, R-AUP-16).

use super::plugins::{Act, HARNESSES, Origin};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The plugin as both harnesses name it.
const ID: &str = "gruntas@gruntas";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// In place, and from this gruntas.
    Current,
    /// From another version.
    Outdated,
    Missing,
    /// Codex has not trusted the hooks (`/hooks`).
    Untrusted,
    /// Something else sits where the plugin goes; gruntas leaves it alone.
    Foreign,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Current => "current",
            State::Outdated => "outdated",
            State::Missing => "missing",
            State::Untrusted => "untrusted",
            State::Foreign => "foreign",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn harness(self) -> &'static super::plugins::Harness {
        &HARNESSES[match self {
            Agent::Claude => 0,
            Agent::Codex => 1,
        }]
    }

    /// The variable that points the agent at a config home.
    pub fn var(self) -> &'static str {
        match self {
            Agent::Claude => "CLAUDE_CONFIG_DIR",
            Agent::Codex => "CODEX_HOME",
        }
    }

    /// The home the agent uses when the variable is not set, under `HOME`.
    pub fn default_dir(self) -> &'static str {
        match self {
            Agent::Claude => ".claude",
            Agent::Codex => ".codex",
        }
    }

    /// The plugin's version as this gruntas was built with it.
    pub fn ours(self) -> String {
        let shipped = match self {
            Agent::Claude => include_str!("../../../../.claude-plugin/plugin.json"),
            Agent::Codex => include_str!("../../../../.codex-plugin/plugin.json"),
        };
        serde_json::from_str::<Value>(shipped)
            .ok()
            .and_then(|v| v["version"].as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

/// One agent install: a config home, and where the plugin stands in it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub agent: Agent,
    pub home: PathBuf,
    /// The gruntas accounts that run in this home.
    pub accounts: Vec<String>,
    /// The installed plugin's version, when there is one of ours.
    pub version: Option<String>,
    pub plugin: State,
    pub mcp: State,
    pub hooks: State,
}

impl Row {
    pub fn read(agent: Agent, home: &Path, accounts: Vec<String>) -> Row {
        let ours = agent.ours();
        let (version, plugin, mcp, hooks) = match agent {
            Agent::Claude => claude(home, &ours),
            Agent::Codex => codex(home, &ours),
        };
        Row {
            agent,
            home: home.to_path_buf(),
            accounts,
            version,
            plugin,
            mcp,
            hooks,
        }
    }

    pub fn needs_fixing(&self) -> bool {
        [self.plugin, self.mcp, self.hooks]
            .iter()
            .any(|s| *s != State::Current)
    }

    /// The variable and home the agent's commands run with for this row:
    /// none for the agent's default home, which needs no variable.
    pub fn on(
        &self,
        user_home: &str,
        env: &dyn Fn(&str) -> String,
    ) -> Option<(&'static str, &Path)> {
        let set = env(self.agent.var());
        let default = gruntas_api::home::lexical(&if set.is_empty() {
            Path::new(user_home).join(self.agent.default_dir())
        } else {
            PathBuf::from(set)
        });
        (user_home.is_empty() || self.home != default)
            .then_some((self.agent.var(), self.home.as_path()))
    }

    /// The command that fixes the row, run against its home, from
    /// `origin`: none when nothing needs fixing. `user_home` and `env` tell
    /// whether the home is the agent's default, which needs no variable.
    /// An outdated plugin is moved to `origin` as it is updated, as its
    /// source is not read here.
    pub fn fix(
        &self,
        user_home: &str,
        env: &dyn Fn(&str) -> String,
        origin: &Origin,
    ) -> Option<String> {
        let h = self.agent.harness();
        let on = self
            .on(user_home, env)
            .map_or_else(String::new, |(var, home)| {
                format!("{var}={} ", gruntas_harness::worktree::manage::quote(home))
            });
        let states = [self.plugin, self.mcp, self.hooks];
        Some(if states.contains(&State::Foreign) {
            origin.by_hand(h, Act::Foreign, &on)
        } else if states.contains(&State::Missing) {
            origin.by_hand(h, Act::Install, &on)
        } else if states.contains(&State::Outdated) {
            origin.by_hand(h, Act::Switch, &on)
        } else if states.contains(&State::Untrusted) {
            format!("run {on}codex, type /hooks and trust the gruntas hooks")
        } else {
            return None;
        })
    }

    pub fn json(&self, user_home: &str, env: &dyn Fn(&str) -> String, origin: &Origin) -> Value {
        let mut v = json!({
            "agent": self.agent.harness().bin,
            "home": self.home.display().to_string(),
            "accounts": self.accounts,
            "plugin": self.plugin.as_str(),
            "mcp": self.mcp.as_str(),
            "hooks": self.hooks.as_str(),
        });
        if let Some(version) = &self.version {
            v["version"] = json!(version);
        }
        if let Some(fix) = self.fix(user_home, env, origin) {
            v["fix"] = json!(fix);
        }
        v
    }
}

type Parts = (Option<String>, State, State, State);

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// The plugin in `dir`, by its manifest: ours or not, which version, and
/// whether it carries the MCP server; `hooks` judges its hooks.
fn installed(
    dir: &Path,
    manifest: &str,
    ours: &str,
    hooks: impl FnOnce(&Value, State) -> State,
) -> Parts {
    let Some(m) = read_json(&dir.join(manifest)) else {
        // A record pointing nowhere is no plugin; a directory without our
        // manifest is someone else's.
        let s = if dir.exists() {
            State::Foreign
        } else {
            State::Missing
        };
        return (None, s, s, s);
    };
    if m["name"] != "gruntas" {
        return (None, State::Foreign, State::Foreign, State::Foreign);
    }
    let version = m["version"].as_str().unwrap_or_default().to_string();
    let plugin = if version == ours {
        State::Current
    } else {
        State::Outdated
    };
    let mcp = if m["mcpServers"]["gruntas"].is_object() {
        plugin
    } else {
        State::Missing
    };
    let hooks = hooks(&m, plugin);
    (Some(version), plugin, mcp, hooks)
}

/// Claude Code's record of its plugins, `plugins/installed_plugins.json`:
/// the user-scope install of ours, and the manifest where it went.
fn claude(home: &Path, ours: &str) -> Parts {
    let record = read_json(&home.join("plugins/installed_plugins.json")).unwrap_or(Value::Null);
    let entries = record["plugins"][ID]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let entry = entries
        .iter()
        .find(|e| e["scope"] == "user")
        .or(entries.first());
    let Some(dir) = entry
        .and_then(|e| e["installPath"].as_str())
        .map(PathBuf::from)
    else {
        return (None, State::Missing, State::Missing, State::Missing);
    };
    installed(&dir, ".claude-plugin/plugin.json", ours, |_, plugin| {
        if dir.join("hooks/hooks.json").is_file() {
            plugin
        } else {
            State::Missing
        }
    })
}

/// Codex's: the plugin enabled in `config.toml`, its copy under
/// `plugins/cache`, and a trust (`hooks.state`) for every hook it declares.
fn codex(home: &Path, ours: &str) -> Parts {
    let missing = (None, State::Missing, State::Missing, State::Missing);
    let config = toml_keys(&std::fs::read_to_string(home.join("config.toml")).unwrap_or_default());
    let get = |path: &[&str]| {
        config
            .iter()
            .find(|(k, _)| k.iter().map(String::as_str).eq(path.iter().copied()))
            .map(|(_, v)| v.as_str())
    };
    let enabled = config
        .iter()
        .any(|(k, _)| k.len() > 2 && k[0] == "plugins" && k[1] == ID)
        && get(&["plugins", ID, "enabled"]) != Some("false");
    if !enabled {
        return missing;
    }
    // Codex keeps a copy per version: this gruntas's if there, else the newest.
    let cache = home.join("plugins/cache/gruntas/gruntas");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&cache)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    // Calendar versions, compared by number: 2026.12 is after 2026.9.
    versions.sort_by_key(|p| {
        p.file_name().map(|n| {
            n.to_string_lossy()
                .split('.')
                .map(|n| n.parse::<u64>().unwrap_or(0))
                .collect::<Vec<_>>()
        })
    });
    let Some(dir) = versions
        .iter()
        .find(|p| p.file_name().is_some_and(|n| n == ours))
        .or(versions.last())
        .cloned()
    else {
        return missing;
    };
    installed(&dir, ".codex-plugin/plugin.json", ours, |m, plugin| {
        let Some(rel) = m["hooks"]
            .as_str()
            .map(|p| p.trim_start_matches("./").to_string())
        else {
            return State::Missing;
        };
        let Some(declared) = read_json(&dir.join(&rel)) else {
            return State::Missing;
        };
        let keys = hook_keys(&declared, &rel);
        if keys.is_empty() {
            return State::Missing;
        }
        if keys
            .iter()
            .all(|k| get(&["hooks", "state", k, "trusted_hash"]).is_some_and(|h| !h.is_empty()))
        {
            plugin
        } else {
            State::Untrusted
        }
    })
}

/// The key Codex records each hook's trust under:
/// `<plugin>:<file>:<event in snake case>:<group>:<handler>`.
fn hook_keys(declared: &Value, rel: &str) -> Vec<String> {
    let snake = |event: &str| {
        let mut s = String::new();
        for (i, c) in event.chars().enumerate() {
            if c.is_uppercase() && i > 0 {
                s.push('_');
            }
            s.extend(c.to_lowercase());
        }
        s
    };
    let mut keys = Vec::new();
    for (event, groups) in declared["hooks"].as_object().into_iter().flatten() {
        for (g, group) in groups.as_array().into_iter().flatten().enumerate() {
            for h in 0..group["hooks"].as_array().map_or(0, Vec::len) {
                keys.push(format!("{ID}:{rel}:{}:{g}:{h}", snake(event)));
            }
        }
    }
    keys
}

/// Every key of a TOML file, as the dotted path from the root and its value
/// as written (a string's quotes taken off): enough for the tables, dotted
/// keys and one-line inline tables Codex writes, without a TOML parser.
fn toml_keys(text: &str) -> Vec<(Vec<String>, String)> {
    let mut table: Vec<String> = Vec::new();
    let mut out = Vec::new();
    // Inside a multi-line string, whose lines are none of the file's own.
    let mut within: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        if let Some(q) = within {
            if line.matches(q).count() % 2 == 1 {
                within = None;
            }
            continue;
        }
        if let Some(q) = ["\"\"\"", "'''"]
            .into_iter()
            .find(|q| line.matches(q).count() % 2 == 1)
        {
            within = Some(q);
            continue;
        }
        if line.starts_with("[[") {
            // An array of tables: nothing here is read from one.
            table = vec!["[[".into()];
        } else if let Some(header) = line.strip_prefix('[') {
            let header = header.rsplit_once(']').map_or(header, |(h, _)| h);
            table = split_outside_quotes(header, '.')
                .iter()
                .map(|p| unquote(p))
                .collect();
        } else if !line.starts_with('#') {
            assign(&table, line, &mut out);
        }
    }
    out
}

fn assign(prefix: &[String], text: &str, out: &mut Vec<(Vec<String>, String)>) {
    let Some(eq) = split_outside_quotes(text, '=')
        .first()
        .map(String::len)
        .filter(|n| *n < text.len())
    else {
        return;
    };
    let (key, value) = (&text[..eq], text[eq + 1..].trim());
    let mut path = prefix.to_vec();
    path.extend(split_outside_quotes(key, '.').iter().map(|p| unquote(p)));
    if let Some(inner) = value
        .strip_prefix('{')
        .and_then(|v| v.trim_end().strip_suffix('}'))
    {
        for part in split_outside_quotes(inner, ',') {
            assign(&path, part.trim(), out);
        }
        return;
    }
    // A comment after the value.
    let value = split_outside_quotes(value, '#').swap_remove(0);
    out.push((path, unquote(&value)));
}

/// `s` split at each `sep` outside a quoted string or an inline table.
fn split_outside_quotes(s: &str, sep: char) -> Vec<String> {
    let (mut parts, mut cur, mut quote, mut depth) = (Vec::new(), String::new(), None, 0usize);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some('"'), '\\') => {
                cur.push(c);
                cur.extend(chars.next());
                continue;
            }
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => depth = depth.saturating_sub(1),
            (None, c) if c == sep && depth == 0 => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    parts.push(cur);
    parts
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        return inner.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    s.strip_prefix('\'')
        .and_then(|r| r.strip_suffix('\''))
        .unwrap_or(s)
        .to_string()
}

/// The agent installs on this machine: each Claude Code and Codex config
/// home gruntas knows whose agent is here — the agent's default home when
/// it is on the `PATH`, and each connected account's that exists and whose
/// binary was found. A home left behind by an agent since removed is none.
pub(super) fn rows(ctx: &super::Ctx) -> Vec<Row> {
    homes(ctx)
        .into_iter()
        .map(|(agent, home, accounts)| Row::read(agent, &home, accounts))
        .collect()
}

/// The config homes `rows` reads, each with its agent and accounts: where
/// discovery looks for sessions too (W1 D5).
pub(super) fn homes(ctx: &super::Ctx) -> Vec<(Agent, PathBuf, Vec<String>)> {
    use gruntas_harness::protocol::WireApi;
    let user_home = ctx.env("HOME");
    let mut homes: Vec<(Agent, PathBuf, Vec<String>)> = Vec::new();
    let mut add = |agent: Agent, home: PathBuf, account: Option<String>| {
        let home = gruntas_api::home::lexical(&home);
        match homes.iter_mut().find(|(a, h, _)| *a == agent && *h == home) {
            Some((_, _, accounts)) => accounts.extend(account),
            None => homes.push((agent, home, account.into_iter().collect())),
        }
    };
    for agent in [Agent::Claude, Agent::Codex] {
        let set = ctx.env(agent.var());
        let default = if !set.is_empty() {
            Some(PathBuf::from(set))
        } else {
            Some(user_home.as_str())
                .filter(|h| !h.trim().is_empty())
                .map(|h| Path::new(h).join(agent.default_dir()))
        };
        if let Some(d) = default.filter(|_| agent.harness().found(ctx.io.env).is_some()) {
            add(agent, d, None);
        }
    }
    if let Ok(cfg) = super::prompt::load_instances() {
        let reg = gruntas_harness::instances::Registry::resolve(&cfg, ctx.io.env);
        for (name, i) in &reg.instances {
            let agent = match i.wire_api {
                WireApi::ClaudeCode => Agent::Claude,
                WireApi::CodexAppServer => Agent::Codex,
                _ => continue,
            };
            if let Some(home) = i
                .backend
                .as_ref()
                .filter(|b| b.path.is_some())
                .and_then(|b| b.home.clone())
                .filter(|h| h.is_dir())
            {
                add(agent, home, Some(name.clone()));
            }
        }
    }
    homes
}

/// Doctor's check: one row per agent install, failing when one needs
/// fixing, each such row with its command.
pub(super) fn check(ctx: &super::Ctx) -> Option<Value> {
    let rows = rows(ctx);
    if rows.is_empty() {
        return None;
    }
    Some(check_of(
        &rows,
        &ctx.env("HOME"),
        ctx.io.env,
        &Origin::of(ctx),
    ))
}

fn check_of(rows: &[Row], user_home: &str, env: &dyn Fn(&str) -> String, origin: &Origin) -> Value {
    let broken = rows.iter().filter(|r| r.needs_fixing()).count();
    let message = match broken {
        0 if rows.len() == 1 => {
            "the gruntas plugin is current in the one agent install".to_string()
        }
        0 => format!(
            "the gruntas plugin is current in all {} agent installs",
            rows.len()
        ),
        n => format!(
            "the gruntas plugin needs fixing in {n} of {} agent installs",
            rows.len()
        ),
    };
    let mut v = json!({
        "name": "agent_plugins",
        "status": if broken == 0 { "pass" } else { "fail" },
        "message": message,
        "rows": rows.iter().map(|r| r.json(user_home, env, origin)).collect::<Vec<_>>(),
    });
    if broken > 0 {
        v["fix"] = json!("run the command under each install that needs fixing");
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let p =
                std::env::temp_dir().join(format!("gruntas-fl06-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Scratch(p)
        }

        fn put(&self, rel: &str, body: &str) {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(name: &str, version: &str) -> String {
        json!({ "name": name, "version": version, "hooks": "./hooks/codex.json", "mcpServers": { "gruntas": { "command": "sh" } } }).to_string()
    }

    /// A Claude config home with the plugin at `version` (none: without it).
    fn claude_home(s: &Scratch, version: Option<&str>) -> PathBuf {
        let home = s.0.join("claude");
        s.put("claude/settings.json", "{}");
        if let Some(v) = version {
            let dir = home.join(format!("plugins/cache/gruntas/gruntas/{v}"));
            s.put(
                &format!("claude/plugins/cache/gruntas/gruntas/{v}/.claude-plugin/plugin.json"),
                &manifest("gruntas", v),
            );
            s.put(
                &format!("claude/plugins/cache/gruntas/gruntas/{v}/hooks/hooks.json"),
                "{}",
            );
            s.put("claude/plugins/installed_plugins.json", &json!({ "version": 2, "plugins": { ID: [{ "scope": "user", "installPath": dir, "version": v }] } }).to_string());
        }
        home
    }

    /// A Codex home with the plugin at `version`, its hooks trusted or not.
    fn codex_home(s: &Scratch, version: &str, trusted: bool) -> PathBuf {
        let home = s.0.join("codex");
        let base = format!("codex/plugins/cache/gruntas/gruntas/{version}");
        s.put(
            &format!("{base}/.codex-plugin/plugin.json"),
            &manifest("gruntas", version),
        );
        s.put(
            &format!("{base}/hooks/codex.json"),
            include_str!("../../../../hooks/codex.json"),
        );
        let mut config = format!(
            "[marketplaces.gruntas]\nsource_type = \"git\"\nsource = \"gruntas/gruntas\"\n\n[plugins.\"{ID}\"]\nenabled = true\n"
        );
        if trusted {
            for k in hook_keys(
                &serde_json::from_str(include_str!("../../../../hooks/codex.json")).unwrap(),
                "hooks/codex.json",
            ) {
                config.push_str(&format!(
                    "\n[hooks.state.\"{k}\"]\ntrusted_hash = \"sha256:ab\"\n"
                ));
            }
        }
        s.put("codex/config.toml", &config);
        home
    }

    fn parts(r: &Row) -> [&'static str; 3] {
        [r.plugin.as_str(), r.mcp.as_str(), r.hooks.as_str()]
    }

    fn no_env(_: &str) -> String {
        String::new()
    }

    /// A source build's: GitHub's marketplace.
    const SOURCE: Origin = Origin { home: None };

    /// A release build's, its own copy in place in `s`'s gruntas home; and
    /// where its Claude Code bundle is.
    fn release(s: &Scratch) -> (Origin, String) {
        let home = s.0.join("gruntas-home");
        let current = gruntas_harness::plugins::current(&home);
        for b in ["claude-code", "codex", "pi"] {
            std::fs::create_dir_all(current.join(b)).unwrap();
        }
        std::fs::write(
            current.join(".bundle.json"),
            format!("{{\"version\":\"{}\"}}", Agent::Claude.ours()),
        )
        .unwrap();
        let at = HARNESSES[0].local(&home).display().to_string();
        (Origin { home: Some(home) }, at)
    }

    #[test]
    fn fl06_current_everywhere_passes() {
        let s = Scratch::new("current");
        let rows = [
            Row::read(
                Agent::Claude,
                &claude_home(&s, Some(&Agent::Claude.ours())),
                vec![],
            ),
            Row::read(
                Agent::Codex,
                &codex_home(&s, &Agent::Codex.ours(), true),
                vec!["codex".into()],
            ),
        ];
        for r in &rows {
            assert_eq!(parts(r), ["current"; 3], "{r:?}");
            assert_eq!(r.fix("/u", &no_env, &SOURCE), None);
        }
        let check = check_of(&rows, "/u", &no_env, &release(&s).0);
        assert_eq!(check["status"], "pass", "{check}");
        assert!(
            check.get("fix").is_none() && check["rows"][1]["accounts"] == json!(["codex"]),
            "{check}"
        );
    }

    #[test]
    fn fl06_a_claude_home_without_the_plugin_is_missing_with_the_install_command_for_that_home() {
        let s = Scratch::new("missing");
        let home = claude_home(&s, None);
        let row = Row::read(Agent::Claude, &home, vec!["claude-work".into()]);
        assert_eq!(parts(&row), ["missing"; 3]);
        let on = format!("CLAUDE_CONFIG_DIR={}", home.display());
        // A release build's own copy (R-AUP-16); a source build's GitHub.
        let (origin, at) = release(&s);
        assert_eq!(
            row.fix("/u", &no_env, &origin).unwrap(),
            format!(
                "{on} claude plugin marketplace add {at} && {on} claude plugin install gruntas@gruntas"
            )
        );
        assert_eq!(
            row.fix("/u", &no_env, &SOURCE).unwrap(),
            format!(
                "{on} claude plugin marketplace add gruntas/gruntas && {on} claude plugin install gruntas@gruntas"
            )
        );
        // A release build whose copy is not in place yet: setup puts it there.
        assert_eq!(
            row.fix(
                "/u",
                &no_env,
                &Origin {
                    home: Some(s.0.join("elsewhere"))
                }
            )
            .unwrap(),
            "gruntas setup"
        );
        // The default home needs no variable.
        let user_home = s.0.parent().unwrap().display().to_string();
        let row = Row {
            home: Path::new(&user_home).join(".claude"),
            ..row
        };
        assert_eq!(
            row.fix(&user_home, &no_env, &origin).unwrap(),
            format!("claude plugin marketplace add {at} && claude plugin install gruntas@gruntas")
        );
        let check = check_of(&[row], &user_home, &no_env, &origin);
        assert_eq!(
            (
                check["status"].as_str(),
                check["rows"][0]["plugin"].as_str()
            ),
            (Some("fail"), Some("missing")),
            "{check}"
        );
        assert!(
            check["rows"][0]["fix"]
                .as_str()
                .unwrap()
                .starts_with("claude plugin marketplace add"),
            "{check}"
        );
    }

    #[test]
    fn fl06_a_codex_home_with_the_plugin_but_untrusted_hooks_is_untrusted_with_how_to_trust_them() {
        let s = Scratch::new("untrusted");
        let home = codex_home(&s, &Agent::Codex.ours(), false);
        let row = Row::read(Agent::Codex, &home, vec![]);
        assert_eq!(parts(&row), ["current", "current", "untrusted"]);
        assert_eq!(
            row.fix("/u", &no_env, &SOURCE).unwrap(),
            format!(
                "run CODEX_HOME={} codex, type /hooks and trust the gruntas hooks",
                home.display()
            )
        );
        // One hook left untrusted is still untrusted.
        let config =
            std::fs::read_to_string(codex_home(&s, &Agent::Codex.ours(), true).join("config.toml"))
                .unwrap();
        s.put(
            "codex/config.toml",
            &config.replace(
                &format!("[hooks.state.\"{ID}:hooks/codex.json:stop:0:0\"]"),
                "[elsewhere]",
            ),
        );
        assert_eq!(
            Row::read(Agent::Codex, &home, vec![]).hooks,
            State::Untrusted
        );
    }

    #[test]
    fn fl06_an_older_plugin_is_outdated_with_the_update_command() {
        let s = Scratch::new("outdated");
        let home = claude_home(&s, Some("2020.01.01"));
        let claude = Row::read(Agent::Claude, &home, vec![]);
        assert_eq!(
            (parts(&claude), claude.version.as_deref()),
            (["outdated"; 3], Some("2020.01.01"))
        );
        let on = format!("CLAUDE_CONFIG_DIR={}", home.display());
        // Moved to a release build's own copy as it is updated, wherever
        // it came from.
        let (origin, at) = release(&s);
        assert_eq!(
            claude.fix("/u", &no_env, &origin).unwrap(),
            format!(
                "{on} claude plugin marketplace add {at} && {on} claude plugin marketplace update gruntas && {on} claude plugin update gruntas@gruntas"
            )
        );
        assert_eq!(
            claude.fix("/u", &no_env, &SOURCE).unwrap(),
            format!(
                "{on} claude plugin marketplace update gruntas && {on} claude plugin update gruntas@gruntas"
            )
        );
        let codex = Row::read(Agent::Codex, &codex_home(&s, "2020.01.01", true), vec![]);
        assert_eq!(parts(&codex), ["outdated"; 3]);
        assert!(
            codex
                .fix("/u", &no_env, &origin)
                .unwrap()
                .ends_with("codex plugin add gruntas@gruntas")
        );
        assert!(
            codex
                .fix("/u", &no_env, &SOURCE)
                .unwrap()
                .ends_with("codex plugin marketplace upgrade gruntas")
        );
        // Of two older copies, the newer by number is the one said.
        let home = codex_home(&s, "2026.9.1", true);
        codex_home(&s, "2026.12.0", true);
        assert_eq!(
            Row::read(Agent::Codex, &home, vec![]).version.as_deref(),
            Some("2026.12.0")
        );
    }

    #[test]
    fn fl06_something_else_where_the_plugin_goes_is_foreign_and_left_alone() {
        let s = Scratch::new("foreign");
        let home = claude_home(&s, Some("1.0.0"));
        s.put(
            "claude/plugins/cache/gruntas/gruntas/1.0.0/.claude-plugin/plugin.json",
            &manifest("not-gruntas", "1.0.0"),
        );
        let row = Row::read(Agent::Claude, &home, vec![]);
        assert_eq!(parts(&row), ["foreign"; 3]);
        assert!(
            row.fix("/u", &no_env, &release(&s).0)
                .unwrap()
                .contains("claude plugin uninstall gruntas@gruntas && "),
            "{row:?}"
        );
        // A Codex plugin switched off counts as not there.
        let home = codex_home(&s, &Agent::Codex.ours(), true);
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        s.put(
            "codex/config.toml",
            &config.replace("enabled = true", "enabled = false"),
        );
        assert_eq!(
            parts(&Row::read(Agent::Codex, &home, vec![])),
            ["missing"; 3]
        );
    }

    #[test]
    fn fl06_codex_trust_is_read_however_the_toml_spells_it() {
        let keys = toml_keys(
            "# c\n[hooks.state]\n\"a:b:stop:0:0\".trusted_hash = \"sha256:1\" # why\n[hooks]\nstate.\"x.y\" = { trusted_hash = 'sha256:2', enabled = false }\n[[hooks.Stop]]\ncommand = \"x\"\n",
        );
        let get = |p: &[&str]| {
            keys.iter()
                .find(|(k, _)| k.iter().map(String::as_str).eq(p.iter().copied()))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            get(&["hooks", "state", "a:b:stop:0:0", "trusted_hash"]).as_deref(),
            Some("sha256:1")
        );
        assert_eq!(
            get(&["hooks", "state", "x.y", "trusted_hash"]).as_deref(),
            Some("sha256:2")
        );
        assert_eq!(
            get(&["hooks", "state", "x.y", "enabled"]).as_deref(),
            Some("false")
        );
        assert_eq!(get(&["command"]), None);
        // A multi-line string's lines are not the file's tables.
        let keys = toml_keys(
            "[a]\nnote = \"\"\"\n[hooks.state.\"k\"]\ntrusted_hash = \"x\"\n\"\"\"\nb = 1\n",
        );
        assert_eq!(
            keys,
            [(vec!["a".to_string(), "b".to_string()], "1".to_string())]
        );
        assert_eq!(
            hook_keys(
                &json!({ "hooks": { "SessionStart": [{ "hooks": [{}] }], "PreToolUse": [{ "hooks": [] }, { "hooks": [{}, {}] }] } }),
                "hooks/codex.json"
            ),
            [
                "gruntas@gruntas:hooks/codex.json:session_start:0:0",
                "gruntas@gruntas:hooks/codex.json:pre_tool_use:1:0",
                "gruntas@gruntas:hooks/codex.json:pre_tool_use:1:1",
            ]
        );
    }
}
