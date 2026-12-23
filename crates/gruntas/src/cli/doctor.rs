//! `gruntas doctor`: describes a broken setup rather than being stopped by one,
//! so the workspace is resolved by hand and every check reports what it found.

use super::health::{self, Check, Lookup};
use super::workspace::resolve_workspace;
use super::{Ctx, VERSION};
use crate::output::Format;
use gruntas_api::Client;
use gruntas_api::creds::{self, TOKEN_SOURCE_NONE};
use serde_json::{Map, Value, json};

pub(crate) fn doctor(ctx: &mut Ctx) -> Result<(), gruntas_api::Error> {
    // D6: the repairs come first, so the checks below say how it is after.
    #[cfg(all(feature = "harness", unix))]
    let repaired = repaired(ctx);
    let resolved = resolve_workspace(ctx);
    let ws = resolved
        .as_ref()
        .map(|(w, _)| w.clone())
        .unwrap_or_default();
    let client = Client::new(
        &gruntas_api::base_url_for(ctx.f.dev, ctx.io.env),
        &creds::read_token(ctx.io.env, &ws),
    );

    let mut report = Map::new();
    report.insert("version".into(), json!(VERSION));
    report.insert(
        "runtime".into(),
        json!(format!(
            "rust {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
    );
    report.insert("api".into(), json!(client.base_url));
    report.insert("registry".into(), json!(registry_mode(ctx, &client)));
    report.insert("api_status".into(), json!(probe(&client)));
    report.insert("authenticated".into(), json!(client.authenticated()));
    report.insert(
        "token_source".into(),
        json!(creds::token_source(ctx.io.env, &ws)),
    );
    let signed_in = client.authenticated();
    let verified = signed_in.then(|| client.verify_key());
    report.insert("key".into(), json!(key_summary(&verified)));
    report.insert("workspace".into(), json!(workspace_summary(ctx, &resolved)));
    // Runs are where metadata goes, and they need a key.
    report.insert("runs_available".into(), json!(client.authenticated()));
    report.insert("credentials".into(), json!(creds::credentials_text()));
    report.insert("config".into(), json!(config_summary()));
    report.insert("store".into(), store_check(ctx));
    report.insert("pricing".into(), pricing_check(ctx));
    // The accounts are read once: each vendor CLI is asked here, and the
    // providers, rollover and server lines all read the answer.
    #[cfg(feature = "harness")]
    let (reports, accounts_ready, seen_by, note) = match super::status::reports(ctx) {
        Ok((cfg, registry, own)) => {
            let s = super::status::seen(ctx, &registry, own);
            (Ok((cfg, registry, s.reports)), Some(s.ready), s.by, s.note)
        }
        Err(e) => (Err(e), None, "shell", None),
    };
    #[cfg(not(feature = "harness"))]
    let accounts_ready = None;
    #[cfg(feature = "harness")]
    {
        let mut providers = providers_check(&reports);
        if let Some(n) = note {
            providers["note"] = json!(n);
        }
        report.insert("providers".into(), providers);
        report.insert("accountsSeenBy".into(), json!(seen_by));
        report.insert("rollover".into(), rollover_check(&reports));
    }
    #[cfg(not(feature = "harness"))]
    report.insert("providers".into(), providers_check(ctx));
    report.insert("sandbox".into(), sandbox_check(ctx));
    report.insert(
        "context".into(),
        serde_json::to_value(crate::runctx::detect(ctx.io.env)).expect("context serializes"),
    );
    let checks = all_checks(ctx, &report, signed_in, &verified, accounts_ready);
    let failing = checks.iter().filter(|c| c["status"] == "fail").count();
    report.insert("checks".into(), Value::Array(checks));
    #[cfg(all(feature = "harness", unix))]
    match repaired {
        Some(Ok(r)) => {
            report.insert("fixed".into(), json!(r.fixed));
            report.insert("left".into(), json!(r.left));
        }
        Some(Err(())) => {
            report.insert("repair".into(), json!(IN_A_TERMINAL));
        }
        None => {}
    }

    if ctx.format != Format::Human {
        ctx.emit(&crate::output::encode(&report))?;
    } else {
        #[cfg(all(feature = "harness", unix))]
        let name = match super::health::Machine::here(ctx, signed_in) {
            super::health::Machine::Registered { name, .. } => name,
            _ => super::machine::host_name(),
        };
        #[cfg(not(all(feature = "harness", unix)))]
        let name = super::machine::host_name();
        let text = if ctx.f.detail {
            human(&report, &name, ctx.colour)
        } else {
            screen(&report, &name, ctx.colour).join("\n")
        };
        let _ = writeln!(ctx.io.stdout, "{text}");
    }
    // Exits non-zero exactly when a check failed: a warning is worth knowing,
    // and is no failure.
    match failing {
        0 => Ok(()),
        n => Err(crate::output::problem::Problem::new(
            "doctor_failed",
            if n == 1 {
                "1 check failed".to_string()
            } else {
                format!("{n} checks failed")
            },
        )
        .into()),
    }
}

/// Every check, in the order of importance, each as `name`, `status`,
/// `message` and — for anything that did not pass — the `fix`.
fn all_checks(
    ctx: &Ctx,
    report: &Map<String, Value>,
    signed_in: bool,
    verified: &Option<Result<gruntas_api::types::Key, gruntas_api::Error>>,
    accounts_ready: Option<bool>,
) -> Vec<Value> {
    let lookup = match verified {
        None => Lookup::Unchecked,
        Some(Ok(k)) => Lookup::Ok {
            email: k.email.clone(),
            workspace: k.workspace.clone(),
        },
        // A key is bad when the registry says so; any other answer (down,
        // slow, rate-limited) leaves it neither good nor bad.
        Some(Err(e)) if matches!(e.status, 401 | 403) => Lookup::Rejected(e.code()),
        Some(Err(_)) => Lookup::Offline,
    };
    let (mut ours, machine) = health::local(ctx, signed_in, &lookup, accounts_ready);
    let plan = verified
        .as_ref()
        .and_then(|v| v.as_ref().ok())
        .map(|k| k.plan.as_str());
    ours.extend([
        health::trusted(&health::trust_here(ctx)),
        health::recovery_kit(&machine),
        health::plan(plan, &machine),
    ]);
    // FL15: why heavy commands run uncapped, where they do (the build that
    // runs them).
    #[cfg(feature = "harness")]
    {
        let max = super::prompt::load_instances()
            .ok()
            .and_then(|c| c.builds.max_memory)
            .as_deref()
            .and_then(gruntas_harness::memcap::parse);
        ours.push(health::memory_cap(
            gruntas_harness::memcap::unavailable(),
            gruntas_harness::children::memory_bytes()
                .map(|total| gruntas_harness::memcap::cap(total, max)),
        ));
    }
    let mut out: Vec<Value> = ours.iter().map(Check::json).collect();
    // The older checks, which carry a `hint` for the fix.
    let mut older = ["providers", "store", "pricing", "rollover", "sandbox"]
        .into_iter()
        .filter_map(|k| report.get(k))
        .map(|c| {
            let mut c = c.clone();
            if c["status"] != "pass"
                && let Some(hint) = c.get("hint").cloned()
            {
                c["fix"] = hint;
            }
            c
        });
    // The models come before this directory's trust, the rest after.
    let at = out
        .iter()
        .position(|c| c["name"] == "trust")
        .unwrap_or(out.len());
    out.splice(at..at, older.next());
    out.extend(older);
    #[cfg(feature = "harness")]
    out.extend(super::plugin_state::check(ctx));
    #[cfg(feature = "harness")]
    out.extend(plugin_checks(ctx));
    #[cfg(all(feature = "harness", unix))]
    out.extend(project_check(ctx));
    out
}

/// A clone still on a former origin of its project (projects D8): the
/// `git remote set-url` line that points it at the current one.
#[cfg(all(feature = "harness", unix))]
fn project_check(ctx: &Ctx) -> Option<Value> {
    let dir = gruntas_harness::daemon::dir(ctx.io.env).ok()?;
    let cwd = std::env::current_dir().ok()?;
    gruntas_client::project::cached(&cwd).project()?;
    let (message, fix) =
        gruntas_harness::sync::projects::moved(&dir, super::store_lists().as_ref(), &cwd)?;
    Some(json!({ "name": "project_origin", "status": "warn", "message": message, "fix": fix }))
}

/// One line per harness here whose config homes `agent_plugins` does not
/// read (pi): whether its own plugin list holds the gruntas plugin
/// (R-ONB-7). A missing plugin is a warning, never a failure.
#[cfg(feature = "harness")]
fn plugin_checks(ctx: &Ctx) -> Vec<Value> {
    use super::plugins::{HARNESSES, Standing, standing};
    HARNESSES
        .iter()
        .filter(|h| !matches!(h.bin, "claude" | "codex"))
        .filter_map(|h| match standing(ctx, h) {
            Standing::NoHarness => None,
            // From GitHub or npm, where this release has its own: it works,
            // and setup or upgrade moves it.
            Standing::Current | Standing::Remote => Some(json!({ "name": format!("plugin_{}", h.bin), "status": "pass", "message": format!("{} has the gruntas plugin", h.name) })),
            Standing::Missing => Some(json!({ "name": format!("plugin_{}", h.bin), "status": "warn", "message": format!("{} has no gruntas plugin", h.name), "fix": "gruntas setup" })),
            Standing::Unknown => Some(json!({ "name": format!("plugin_{}", h.bin), "status": "warn", "message": format!("{} did not list its plugins, so whether it has the gruntas plugin is not known", h.name), "fix": "gruntas setup status" })),
        })
        .collect()
}

/// The command a check's fix names, and its words around it: `(said,
/// command)`. A fix that is only a command is that command.
fn fix_of(fix: &str) -> (String, String) {
    let fix = fix.trim();
    // A command alone: gruntas's, or the one tool it names.
    let tools = [
        "gruntas ", "git ", "sudo ", "codex", "claude", "npm ", "brew ",
    ];
    if tools.iter().any(|t| fix.starts_with(t))
        && !fix.contains(['`', ';', ','])
        && !fix.contains(". ")
    {
        return (String::new(), fix.to_string());
    }
    // A fix that is under each row, or a block to add: --detail has it.
    if under_the_check(fix) {
        return (
            "See it under the check".to_string(),
            "gruntas doctor --detail".to_string(),
        );
    }
    // A gruntas command said in prose, with no backticks: from "gruntas"
    // to the end of its clause.
    if !fix.contains('`')
        && let Some(at) = fix.find("gruntas ")
    {
        let cmd = &fix[at..];
        let end = [". ", ", or ", ", then ", "; "]
            .iter()
            .filter_map(|sep| cmd.find(sep))
            .min()
            .unwrap_or(cmd.len());
        let said = fix[..at]
            .trim_end_matches(|c: char| c == ':' || c == ',' || c.is_whitespace())
            .trim_end_matches(" run")
            .trim()
            .to_string();
        return (said, cmd[..end].trim_end_matches('.').to_string());
    }
    let lines = crate::output::fix::fix_lines(fix);
    let cmd = lines
        .iter()
        .map(|l| l.cmd.clone())
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    let said = lines
        .first()
        .map(|l| l.say.trim_end_matches('.').to_string())
        .unwrap_or_default();
    (said, cmd)
}

/// Whether a fix lives under its check (a row each, a block to add), which
/// only `--detail` shows.
fn under_the_check(fix: &str) -> bool {
    ["under each", "this block", "each ✗ line", "below"]
        .iter()
        .any(|w| fix.contains(w))
}

/// A check that passed with something to look at: `(what to look at, its
/// command)`. An installed server that is not well is a pass in the JSON
/// (as `always_on` was); a person reads it as one to look at.
fn passed_but(message: &str) -> Option<(String, Option<String>)> {
    let rest = message
        .strip_prefix("The server is installed, but")?
        .trim_start_matches(':')
        .trim();
    // Its command, where the message ends on one.
    match rest
        .rfind(": gruntas ")
        .or_else(|| rest.rfind(", gruntas "))
    {
        Some(at) => Some((
            rest[..at].to_string(),
            Some(rest[at + 2..].trim_end_matches('.').to_string()),
        )),
        None => Some((rest.to_string(), None)),
    }
}

/// `gruntas doctor` (CLI language D11): this machine and its version,
/// each failure and warning on a line, how many other checks passed, and
/// one `→` for the first failure (else warning). With `--fix`: a line per
/// repair, what still needs the person, and the one `→`. Every check with
/// its fix is `--detail`.
fn screen(report: &Map<String, Value>, machine: &str, colour: bool) -> Vec<String> {
    use crate::output::ui::{Glyph, facts, hint_lines};
    let text = |c: &Value, k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let checks: Vec<&Value> = report
        .get("checks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let sentence = |s: String| crate::output::fix::capitalised(s.trim_end_matches('.'));
    // One line a check: what it says first, within the line (--detail has it whole).
    let cut_any = std::cell::Cell::new(false);
    let one_line = |s: String| {
        let whole = s.clone();
        let cut = [": ", " ("]
            .iter()
            .filter_map(|sep| s.find(sep))
            .filter(|i| *i > 20)
            .min()
            .unwrap_or(s.len());
        let mut s = s[..cut].to_string();
        while s.chars().count() > 66 {
            match s.rfind(", ") {
                Some(i) if i > 20 => s.truncate(i),
                _ => {
                    s = s.chars().take(65).collect::<String>() + "…";
                    break;
                }
            }
        }
        if s.len() < whole.trim_end_matches('.').len() {
            cut_any.set(true);
        }
        sentence(s)
    };
    let mut lines = vec![
        facts(
            colour,
            &[
                machine.to_string(),
                format!(
                    "gruntas {}",
                    report
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ),
            ],
        ),
        String::new(),
    ];
    let fixing = report.get("fixed").and_then(Value::as_array);
    if let Some(fixed) = fixing {
        for f in fixed.iter().filter_map(Value::as_str) {
            lines.push(format!(
                "{} {}",
                Glyph::Ok.paint(colour),
                sentence(f.to_string())
            ));
        }
        let left: Vec<&str> = report
            .get("left")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if fixed.is_empty() && left.is_empty() {
            lines.push(format!(
                "{} Nothing to fix: the server needs no repair",
                Glyph::Ok.paint(colour)
            ));
        }
        for l in left {
            // Left alone on purpose is to look at; the rest needs the person.
            let glyph = if l.contains("as you left it") || l.contains("next command") {
                Glyph::Warn
            } else {
                Glyph::Fail
            };
            lines.push(format!(
                "{} {}",
                glyph.paint(colour),
                sentence(l.to_string())
            ));
        }
    }
    // What to say: each failure, then each thing to look at, with its fix
    // as `(said, command)`; a passed-but check among the latter.
    let mut said: Vec<(Glyph, String, (String, String))> = Vec::new();
    for c in checks.iter().filter(|c| c["status"] == "fail") {
        said.push((
            Glyph::Fail,
            one_line(text(c, "message")),
            fix_of(&text(c, "fix")),
        ));
    }
    for c in &checks {
        match (c["status"].as_str(), passed_but(&text(c, "message"))) {
            (Some("warn"), _) => said.push((
                Glyph::Warn,
                one_line(text(c, "message")),
                fix_of(&text(c, "fix")),
            )),
            (Some("pass"), Some((what, cmd))) => said.push((
                Glyph::Warn,
                one_line(what),
                (String::new(), cmd.unwrap_or_default()),
            )),
            _ => {}
        }
    }
    for (glyph, line, _) in &said {
        lines.push(format!("{} {line}", glyph.paint(colour)));
    }
    let passed = checks
        .iter()
        .filter(|c| c["status"] == "pass" && passed_but(&text(c, "message")).is_none())
        .count();
    if passed > 0 {
        let other = if said.is_empty() { "" } else { " other" };
        lines.push(format!(
            "{} {passed}{other} check{} passed",
            Glyph::Ok.paint(colour),
            if passed == 1 { "" } else { "s" }
        ));
    }
    if let Some(repair) = report.get("repair").and_then(Value::as_str) {
        lines.push(format!(
            "{} {}",
            Glyph::Warn.paint(colour),
            sentence(repair.to_string())
        ));
    }
    // This shell reads the accounts otherwise than the server (A14).
    for c in checks.iter().filter(|c| !text(c, "note").is_empty()) {
        lines.push(crate::output::paint(
            colour,
            crate::output::DIM,
            &format!("  {}", text(c, "note")),
        ));
    }
    if cut_any.get() {
        lines.push(crate::output::paint(
            colour,
            crate::output::DIM,
            "  In full: gruntas doctor --detail",
        ));
    }
    // The one next action: the first fix said, a failure's before a look's.
    if let Some((_, _, (fix_said, cmd))) = said
        .iter()
        .find(|(_, _, (s, c))| !s.is_empty() || !c.is_empty())
    {
        let needs_you = if fixing.is_some() {
            "This one needs you"
        } else {
            "Fix it"
        };
        lines.push(String::new());
        if cmd.is_empty() {
            lines.push(format!(
                "{} {needs_you}: {}",
                crate::output::paint(colour, crate::output::BOLD, "→"),
                sentence(fix_said.clone())
            ));
        } else {
            let label = match (fix_said.is_empty(), fixing.is_some()) {
                (true, _) => needs_you.to_string(),
                (false, true) => format!("{needs_you}. {}", sentence(fix_said.clone())),
                (false, false) => sentence(fix_said.clone()),
            };
            lines.extend(hint_lines(colour, &label, cmd));
        }
    }
    lines
}

/// The report for a person: the facts as a table, then each check with a
/// mark for how it went and, when it did not pass, what fixes it.
fn human(report: &Map<String, Value>, machine: &str, colour: bool) -> String {
    use crate::output::ui::{Glyph, facts};
    use crate::output::{DIM, paint};
    const FACTS: [(&str, &str); 12] = [
        ("version", "Version"),
        ("runtime", "Runtime"),
        ("api", "API"),
        ("registry", "Mode"),
        ("api_status", "API status"),
        ("authenticated", "Signed in"),
        ("token_source", "Key from"),
        ("key", "Key"),
        ("workspace", "Workspace"),
        ("runs_available", "Runs"),
        ("credentials", "Credentials"),
        ("config", "Config"),
    ];
    let mut lines = vec![
        facts(
            colour,
            &[
                machine.to_string(),
                format!(
                    "gruntas {}",
                    report
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                ),
            ],
        ),
        String::new(),
    ];
    let pairs = FACTS.iter().filter_map(|(k, label)| {
        let v = match report.get(*k)? {
            Value::String(s) => s.clone(),
            Value::Bool(true) => "yes".into(),
            Value::Bool(false) => "no".into(),
            other => other.to_string(),
        };
        Some((label.to_string(), v))
    });
    let mut pairs: Vec<(String, String)> = pairs.collect();
    if let Some(Value::Object(context)) = report
        .get("context")
        .filter(|c| c.as_object().is_some_and(|m| !m.is_empty()))
    {
        let said: Vec<String> = context
            .iter()
            .map(|(k, v)| {
                format!(
                    "{k}={}",
                    v.as_str().map_or_else(|| v.to_string(), str::to_string)
                )
            })
            .collect();
        pairs.push(("Detected".into(), said.join(" · ")));
    }
    // Values wrapped under themselves, within the line.
    let w = pairs
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    for (k, v) in &pairs {
        let first = format!("  {k}{}   ", " ".repeat(w - k.chars().count()));
        let hang = " ".repeat(first.chars().count());
        lines.extend(crate::output::ui::wrap(v, 72, &first, &hang));
    }
    lines.push(String::new());
    let mark = |status: &str| match status {
        "pass" => Glyph::Ok.paint(colour),
        "skip" => paint(colour, DIM, "-"),
        "warn" => Glyph::Warn.paint(colour),
        _ => Glyph::Fail.paint(colour),
    };
    for check in report
        .get("checks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let text = |key: &str| check.get(key).and_then(Value::as_str).unwrap_or_default();
        // Passed with something to look at is a `!`: a ✓ never says "but".
        let status = if text("status") == "pass" && passed_but(text("message")).is_some() {
            "warn"
        } else {
            text("status")
        };
        lines.extend(crate::output::ui::wrap(
            &crate::output::fix::capitalised(text("message")),
            72,
            &format!("{} ", mark(status)),
            "  ",
        ));
        // Under one that did not pass: its fix, and the settings to add.
        if text("status") != "pass" && !text("fix").is_empty() {
            // Here the fix is shown under its check: said whole.
            let (said, cmd) = if under_the_check(text("fix")) {
                (text("fix").to_string(), String::new())
            } else {
                fix_of(text("fix"))
            };
            if !said.is_empty() {
                lines.extend(
                    crate::output::ui::wrap(
                        &crate::output::fix::capitalised(&said),
                        72,
                        "  ",
                        "  ",
                    )
                    .into_iter()
                    .map(|l| paint(colour, DIM, &l)),
                );
            }
            if !cmd.is_empty() {
                lines.push(format!("    {cmd}"));
            }
        }
        if let Some(block) = check.get("block").filter(|_| text("status") != "pass") {
            let block = serde_json::to_string_pretty(block).expect("a block serializes");
            lines.extend(block.lines().map(|l| format!("    {l}")));
        }
        // This shell reads the accounts otherwise than the server (A14).
        if !text("note").is_empty() {
            lines.push(paint(colour, DIM, &format!("  {}", text("note"))));
        }
        for row in check["rows"].as_array().into_iter().flatten() {
            let part = |k: &str| row[k].as_str().unwrap_or_default();
            let accounts: Vec<&str> = row["accounts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let accounts = if accounts.is_empty() {
                String::new()
            } else {
                format!(" ({})", accounts.join(", "))
            };
            lines.push(format!(
                "  {} {}{accounts}: plugin {} · MCP server {} · hooks {}",
                part("agent"),
                part("home"),
                part("plugin"),
                part("mcp"),
                part("hooks")
            ));
            if !part("fix").is_empty() {
                lines.push(format!("    {}", part("fix")));
            }
        }
    }
    // `--fix`: what it repaired, and what it left and why.
    if let Some(fixed) = report.get("fixed").and_then(Value::as_array) {
        lines.push(String::new());
        let left: Vec<&str> = report
            .get("left")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if fixed.is_empty() && left.is_empty() {
            lines.push(format!(
                "{} Nothing to fix: the server needs no repair",
                Glyph::Ok.paint(colour)
            ));
        }
        lines.extend(
            fixed
                .iter()
                .filter_map(Value::as_str)
                .map(|f| format!("{} Fixed: {f}", Glyph::Ok.paint(colour))),
        );
        lines.extend(
            left.iter()
                .map(|l| format!("{} {l}", Glyph::Warn.paint(colour))),
        );
    }
    if let Some(repair) = report.get("repair").and_then(Value::as_str) {
        lines.push(String::new());
        lines.push(format!("{} {repair}", Glyph::Warn.paint(colour)));
    }
    lines.join("\n")
}

#[cfg(feature = "sessions")]
fn store_check(ctx: &Ctx) -> Value {
    serde_json::to_value(gruntas_store::check(ctx.io.env)).expect("check serializes")
}

/// The agent build carries no session store, and says so rather than
/// reporting on a file it cannot open.
#[cfg(not(feature = "sessions"))]
fn store_check(_: &Ctx) -> Value {
    json!({ "name": "store", "status": "skip", "message": "this build carries no session store" })
}

/// How old the prices are, read from the cache's sidecar — never fetched:
/// doctor has no business on the network for this. Over 30 days old, or no
/// cache at all, is a warning with the command that fixes it.
#[cfg(feature = "sessions")]
fn pricing_check(ctx: &Ctx) -> Value {
    const STALE_DAYS: i64 = 30;
    // The store's clock, which the golden cases can hold still.
    let now = gruntas_store::now_ms();
    let fresh = crate::pricing::Freshness::of(ctx.io.env);
    let status = match fresh.age_days(now) {
        Some(d) if d <= STALE_DAYS => "pass",
        _ => "warn",
    };
    let mut v = json!({ "name": "pricing", "status": status, "message": fresh.describe(now) });
    if status == "warn" {
        v["hint"] = json!(
            "run gruntas pricing refresh, or gruntas sessions sync, which refreshes prices once a day"
        );
    }
    if let Some(d) = fresh.age_days(now) {
        v["age_days"] = json!(d);
    }
    v
}

#[cfg(not(feature = "sessions"))]
fn pricing_check(_: &Ctx) -> Value {
    json!({ "name": "pricing", "status": "skip", "message": "this build carries no prices" })
}

/// The accounts as `status::reports` reads them.
#[cfg(feature = "harness")]
type Reports = (
    gruntas_harness::instances::InstancesConfig,
    gruntas_harness::instances::Registry,
    Vec<gruntas_harness::readiness::Report>,
);

/// Whether any provider instance can run a turn here, by the readiness
/// check `gruntas providers list --check` prints — each instance's state, and the command
/// with the sources and fixes. A warning, not a failure, when none is: a
/// machine that only pushes evidence needs no provider.
#[cfg(feature = "harness")]
fn providers_check(reports: &Result<Reports, gruntas_api::Error>) -> Value {
    let reports = match reports {
        Ok((_, _, r)) => r,
        Err(e) => return json!({ "name": "providers", "status": "warn", "message": e.fix() }),
    };
    let ready: Vec<&str> = reports
        .iter()
        .filter(|r| r.readiness.is_ready())
        .map(|r| r.instance.as_str())
        .collect();
    let message = match ready.as_slice() {
        [] => format!("none of {} instances is ready", reports.len()),
        r => format!(
            "{} of {} instances ready: {}",
            r.len(),
            reports.len(),
            r.join(", ")
        ),
    };
    let states: Map<String, Value> = reports
        .iter()
        .map(|r| (r.instance.clone(), json!(r.readiness.state())))
        .collect();
    let mut v = json!({ "name": "providers", "status": if ready.is_empty() { "warn" } else { "pass" }, "message": message, "instances": states });
    v["hint"] = json!(
        "run gruntas connect to add one, or gruntas providers list --check for where each key or login comes from"
    );
    v
}

/// The agent build runs no model, so it has no provider to check.
#[cfg(not(feature = "harness"))]
fn providers_check(_: &Ctx) -> Value {
    json!({ "name": "providers", "status": "skip", "message": "this build runs no model" })
}

/// What rollover ignores in `rolloverOrder` (D5): a warning naming each
/// entry, so a list written for an older rule is not silently half-used.
#[cfg(feature = "harness")]
fn rollover_check(reports: &Result<Reports, gruntas_api::Error>) -> Value {
    let ignored = match reports {
        Ok((_, registry, _)) => registry.ignored_rollover_entries(),
        Err(e) => return json!({ "name": "rollover", "status": "warn", "message": e.fix() }),
    };
    if ignored.is_empty() {
        return json!({ "name": "rollover", "status": "pass", "message": "rolloverOrder has nothing ignored" });
    }
    json!({ "name": "rollover", "status": "warn", "message": ignored.join("; "), "ignored": ignored, "hint": "edit rolloverOrder in ~/.gruntas/config.json: list instances of one kind, without a model" })
}

/// D9, R-KIT-8: whether the settings of each Claude config home gruntas
/// knows, and of the default one, carry the sandbox block that keeps a
/// session out of the gruntas home; the block to add when one does not.
/// Read, never written: the person's settings are theirs to change. A
/// warning, not a failure: the plugin runs without it.
fn sandbox_check(ctx: &Ctx) -> Value {
    let skip = |why: &str| json!({ "name": "sandbox", "status": "skip", "message": why });
    if cfg!(not(unix)) {
        return skip("Claude Code's sandbox does not run on this platform");
    }
    let Ok(home) = gruntas_api::home::resolve(ctx.io.env) else {
        return skip("there is no gruntas home to keep agents out of");
    };
    let homes = claude_homes(ctx);
    if homes.is_empty() {
        return skip("there is no Claude config home to check");
    }
    let user_home = ctx.env("HOME");
    let settings: Vec<Value> = homes
        .iter()
        .map(|dir| {
            let path = dir.join("settings.json");
            let gaps = match std::fs::read(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    sandbox_gaps(&Value::Null, &home, &user_home, dir)
                }
                Err(e) => vec![format!("unreadable: {e}")],
                Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
                    Ok(v) => sandbox_gaps(&v, &home, &user_home, dir),
                    Err(e) => vec![format!("not JSON: {e}")],
                },
            };
            json!({ "path": path.display().to_string(), "gaps": gaps })
        })
        .collect();
    let lacking: Vec<String> = settings
        .iter()
        .filter(|s| s["gaps"].as_array().is_some_and(|g| !g.is_empty()))
        .map(|s| {
            format!(
                "{} ({})",
                s["path"].as_str().unwrap_or_default(),
                s["gaps"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    if lacking.is_empty() {
        let n = settings.len();
        return json!({ "name": "sandbox", "status": "pass", "message": format!("the sandbox block keeps agents out of {} in {}", home.display(), if n == 1 { "the one Claude settings file".to_string() } else { format!("all {n} Claude settings files") }), "settings": settings });
    }
    json!({
        "name": "sandbox",
        "status": "warn",
        "message": format!("Claude sessions can read {} without the sandbox block: {}", home.display(), lacking.join("; ")),
        "hint": "add this block to each settings.json named (gruntas never edits them)",
        "settings": settings,
        "block": sandbox_block(&home),
    })
}

/// The Claude config homes gruntas knows: the default, `~/.claude`, and
/// each Claude Code instance's.
fn claude_homes(ctx: &Ctx) -> Vec<std::path::PathBuf> {
    let mut homes = Vec::new();
    let user_home = ctx.env("HOME");
    if !user_home.trim().is_empty() {
        homes.push(std::path::PathBuf::from(user_home).join(".claude"));
    }
    #[cfg(feature = "harness")]
    if let Ok(cfg) = super::prompt::load_instances() {
        let reg = gruntas_harness::instances::Registry::resolve(&cfg, ctx.io.env);
        homes.extend(
            reg.instances
                .values()
                .filter(|i| i.wire_api == gruntas_harness::protocol::WireApi::ClaudeCode)
                .filter_map(|i| i.backend.as_ref()?.home.clone()),
        );
    }
    let mut seen = std::collections::HashSet::new();
    homes.retain(|h| seen.insert(h.clone()));
    homes
}

/// The settings that keep a Claude session out of `home`: the sandbox on,
/// no session without it, no command outside it, the home unreadable to
/// commands, and a `Read` deny rule for Claude's own file tools (`//` is
/// Claude Code's spelling of an absolute path in a rule).
fn sandbox_block(home: &std::path::Path) -> Value {
    let home = home.display().to_string();
    json!({
        "sandbox": { "enabled": true, "failIfUnavailable": true, "allowUnsandboxedCommands": false, "filesystem": { "denyRead": [home] } },
        "permissions": { "deny": [format!("Read(/{home}/**)")] },
    })
}

/// What `settings` lacks of `sandbox_block`, a phrase each; none when it
/// carries all of it. A path may name the home absolutely, with Claude's
/// `//`, or under `~/`.
fn sandbox_gaps(
    settings: &Value,
    home: &std::path::Path,
    user_home: &str,
    dir: &std::path::Path,
) -> Vec<String> {
    // The directory an entry names; a rule's must end in `/**`, and its
    // `/path` is relative to the settings file, so it names none here.
    let path_of = |entry: &str, rule: bool| -> Option<std::path::PathBuf> {
        let e = entry.trim();
        let e = if rule {
            e.strip_suffix("/**")?
        } else {
            e.trim_end_matches("/**")
        };
        // `/`, `//` and `/**` are the root.
        let e = match e.trim_end_matches('/') {
            "" if e.starts_with('/') || entry.trim().starts_with('/') => "/",
            t => t,
        };
        let user_home = user_home.trim();
        let abs = if e == "~" && !user_home.is_empty() {
            user_home.to_string()
        } else if let Some(rest) = e.strip_prefix("~/").filter(|_| !user_home.is_empty()) {
            format!("{}/{rest}", user_home.trim_end_matches('/'))
        } else if let Some(rest) = e.strip_prefix("//") {
            format!("/{rest}")
        } else if !rule && e.starts_with('/') {
            e.to_string()
        } else {
            return None;
        };
        Some(gruntas_api::home::lexical(std::path::Path::new(&abs)))
    };
    // A sandbox path with no prefix is relative to the settings file's
    // directory. `..` is taken as written, in every form.
    let within = |entry: &str| {
        path_of(entry, false).or_else(|| {
            let e = entry.trim();
            (!e.is_empty() && !e.starts_with('~'))
                .then(|| gruntas_api::home::lexical(&dir.join(e.trim_end_matches("/**"))))
        })
    };
    let names_home = |entry: &str, rule: bool| path_of(entry, rule).is_some_and(|p| p == home);
    let sandbox = &settings["sandbox"];
    let mut gaps = Vec::new();
    if sandbox["enabled"] != true {
        gaps.push("the sandbox is not enabled".to_string());
    }
    if sandbox["failIfUnavailable"] != true {
        gaps.push("no failIfUnavailable".into());
    }
    if sandbox["allowUnsandboxedCommands"] != false {
        gaps.push("unsandboxed commands allowed".into());
    }
    if !sandbox["filesystem"]["denyRead"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|p| names_home(p, false))
    {
        gaps.push("the gruntas home not in filesystem.denyRead".into());
    }
    // allowRead wins over denyRead where they meet.
    if sandbox["filesystem"]["allowRead"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(within)
        .any(|p| home.starts_with(&p) || p.starts_with(home))
    {
        gaps.push("filesystem.allowRead opens the gruntas home again".into());
    }
    let denied = settings["permissions"]["deny"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|r| r.trim().strip_prefix("Read(")?.strip_suffix(')'))
        .any(|p| names_home(p, true));
    if !denied {
        gaps.push("no Read deny rule for the gruntas home".into());
    }
    gaps
}

fn registry_mode(ctx: &Ctx, client: &Client) -> &'static str {
    if client.base_url == gruntas_api::DEV_BASE_URL.trim_end_matches('/') {
        "local"
    } else if !ctx.env("GRUNTAS_API_URL").is_empty() {
        "custom (GRUNTAS_API_URL)"
    } else {
        "production"
    }
}

/// The service descriptor at the root: needs no key, and names the service,
/// so a URL pointing at the website is caught too.
fn probe(client: &Client) -> String {
    match client.root() {
        Ok(s) if s.service.is_empty() => "reachable, but not a gruntas registry".into(),
        Ok(s) => format!("reachable ({}, {})", s.service, s.versions.join(" ")),
        Err(e) if e.status != 0 => format!("reachable (HTTP {}): {}", e.status, e.code()),
        Err(e) => match e
            .body
            .get("detail")
            .and_then(Value::as_str)
            .filter(|d| !d.is_empty())
        {
            Some(detail) => format!("unreachable ({}) {detail}", e.code()),
            None => format!("unreachable: {}", e.code()),
        },
    }
}

fn key_summary(verified: &Option<Result<gruntas_api::types::Key, gruntas_api::Error>>) -> String {
    match verified {
        None => "none: uploads will be anonymous".into(),
        Some(Ok(k)) if !k.name.is_empty() => format!("{} ({}) {}", k.key_id, k.workspace, k.name),
        Some(Ok(k)) => format!("{} ({})", k.key_id, k.workspace),
        Some(Err(e)) => format!("rejected: {}", e.code()),
    }
}

fn workspace_summary(ctx: &Ctx, resolved: &Result<(String, String), gruntas_api::Error>) -> String {
    let (ws, source) = match resolved {
        Err(e) => return format!("unresolvable: {}", e.fix()),
        Ok(r) => r,
    };
    if !ws.is_empty() {
        if creds::read_token(ctx.io.env, ws).is_empty() {
            return format!(
                "{ws} ({source}): but no key is stored for it, so every command here fails"
            );
        }
        if !ctx.env("GRUNTAS_TOKEN").is_empty() {
            return format!(
                "{ws} ({source}): but GRUNTAS_TOKEN is set and wins; uploads land wherever that key acts, and gruntas whoami names it"
            );
        }
        return format!("{ws} ({source})");
    }
    if let Some(id) = creds::read_identity(ctx.io.env, "") {
        return format!("{} (stored default)", id.workspace);
    }
    if creds::token_source(ctx.io.env, "") == TOKEN_SOURCE_NONE {
        return "none: uploads will be anonymous".into();
    }
    "unknown: not recorded at login; gruntas whoami asks the registry".into()
}

fn config_summary() -> String {
    let existing = |p: std::path::PathBuf| {
        if p.exists() {
            p.display().to_string()
        } else {
            format!("{} (absent)", p.display())
        }
    };
    let mut parts = vec![match crate::config::global_path() {
        Ok(p) => format!("global {}", existing(p)),
        Err(_) => "global (no home directory)".into(),
    }];
    if let Some(repo) = crate::config::repo_path("") {
        parts.push(format!("repo {}", existing(repo)));
    }
    parts.join(", ")
}

/// What a sandboxed doctor says, which cannot reach the server's files.
#[cfg(all(feature = "harness", unix))]
const IN_A_TERMINAL: &str = "Run in a terminal: gruntas doctor --fix";

/// What `doctor --fix` did (D6): each repair, and what it left and why.
#[cfg(all(feature = "harness", unix))]
#[derive(Debug, Default)]
struct Repairs {
    fixed: Vec<String>,
    left: Vec<String>,
}

/// `--fix`'s repairs, logged; with none asked, none. Err: gruntas's home
/// cannot be written here (Claude Code's sandbox, say), so no repair can
/// be, asked or not, and the person is sent to a terminal.
#[cfg(all(feature = "harness", unix))]
fn repaired(ctx: &mut Ctx) -> Option<Result<Repairs, ()>> {
    let Ok(home) = gruntas_api::home::dir(ctx.io.env) else {
        return None;
    };
    // A file of this process's own, made and taken away again.
    let probe = home.join(format!(".doctor-{}", std::process::id()));
    let writable = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
        .is_ok();
    let _ = std::fs::remove_file(&probe);
    if !writable {
        // A sandbox may hide the home, which then reads as no directory.
        let absent =
            matches!(std::fs::metadata(&home), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        return (!absent).then_some(Err(()));
    }
    if !ctx.f.fix {
        return None;
    }
    let r = fix(ctx);
    let session = ["GRUNTAS_SESSION", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .map(|k| ctx.env(k))
        .find(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "none".into());
    let said = |v: &[String]| {
        if v.is_empty() {
            "nothing".to_string()
        } else {
            v.join("; ")
        }
    };
    log(
        ctx,
        &format!(
            "gruntas doctor --fix (session {session}): fixed {}; left {}",
            said(&r.fixed),
            said(&r.left)
        ),
    );
    Some(Ok(r))
}

/// One line in the server's log, `host.log`, stamped, beside the daemon's.
#[cfg(all(feature = "harness", unix))]
pub(crate) fn log(ctx: &Ctx, line: &str) {
    use std::io::Write;
    if let Ok(path) = super::host::log_path(ctx)
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(f, "{} {line}", jiff::Timestamp::now());
    }
}

/// Whether a turn runs in the server now: its own answer, else, while its
/// process lives, the sessions it keeps (`status.json`), which a server
/// too busy to answer still has.
#[cfg(all(feature = "harness", unix))]
fn turns_run(
    ctx: &Ctx,
    running: Option<&gruntas_harness::protocol::HostStatus>,
    state: Option<&gruntas_harness::daemon::state::ServerState>,
    mismatched: bool,
) -> bool {
    use gruntas_harness::daemon;
    if let Some(d) = running {
        return d.sessions.iter().any(|s| s.running);
    }
    // One on another protocol runs, though it answers nothing, and is old
    // enough that it may never have written `server.json`.
    let lives = mismatched
        || state.is_some_and(|s| s.answering && s.pid.is_some_and(daemon::registry::alive));
    lives
        && daemon::dir(ctx.io.env).is_ok_and(|dir| {
            daemon::tasks::Tasks::read(&dir)
                .tasks()
                .any(|t| t.status.state == gruntas_client::status::TaskState::Working)
        })
}

/// Why the answering server `pid` is unseen by the person's other machines
/// where a restart, which re-arms its announcing, may change it: none when
/// it is seen, or when the refusal is one no restart changes (sync off, no
/// plan, a network or registry down: `not_the_releases`), which is said.
#[cfg(all(feature = "harness", unix))]
fn silent(
    state: Option<&gruntas_harness::daemon::state::ServerState>,
    pid: u32,
) -> Result<bool, String> {
    use gruntas_harness::daemon::state::Unseen;
    let Some(unseen) = state
        .filter(|s| s.pid == Some(pid))
        .and_then(|s| s.unseen(jiff::Timestamp::now().as_millisecond()))
    else {
        return Ok(false);
    };
    match unseen {
        Unseen::Refused(e) if e.not_the_releases() => Err(format!(
            "{}: {}, a restart would not change that",
            super::health::NOT_VISIBLE,
            e.message
        )),
        _ => Ok(true),
    }
}

/// Whether the service file is one an earlier release wrote, or another
/// binary's: one that restarts only after a failure (`on-failure`,
/// `SuccessfulExit`), or that names no `exe`.
#[cfg(all(feature = "harness", unix))]
fn outdated(text: &str, exe: &std::path::Path) -> bool {
    text.contains("Restart=on-failure")
        || text.contains("SuccessfulExit")
        || !text.contains(&exe.display().to_string())
}

/// The binary the service file names, and its version, when it is not
/// `exe` and is no older a gruntas than this one: still there, and newer,
/// or of a version that does not compare (a build). Such a service is not
/// pointed at this binary, which may be a second install or a build that
/// goes away.
#[cfg(all(feature = "harness", unix))]
fn kept(text: &str, exe: &std::path::Path) -> Option<(std::path::PathBuf, String)> {
    let named = gruntas_harness::daemon::service::named_exe(text)?;
    // Only a gruntas is asked its version: a wrapper script may ignore
    // `--version` and start a server, or never end.
    if named == exe || !named.is_file() || named.file_name().is_none_or(|n| n != "gruntas") {
        return None;
    }
    let version = version_of(&named, KEPT_WITHIN)?;
    (!version.is_empty() && !gruntas_harness::daemon::older(&version, super::VERSION))
        .then_some((named, version))
}

/// How long `kept` waits for a binary's `--version`.
#[cfg(all(feature = "harness", unix))]
const KEPT_WITHIN: std::time::Duration = std::time::Duration::from_secs(3);

/// What `bin --version` prints, if it succeeds within `limit`; killed past it.
#[cfg(all(feature = "harness", unix))]
fn version_of(bin: &std::path::Path, limit: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(bin)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    // Read on a thread: a child of its own may hold the pipe past its exit.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let said = rx
        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        .ok()?;
    status.success().then(|| said.trim().to_string())
}

/// D6's repairs, of this machine's server only: restarted (which re-arms
/// its announcing), registered again with its service manager from this
/// binary's own path, its service file rewritten when an earlier release
/// wrote it. Never one the person stopped or declined, never one running
/// turns. Below this line nothing else is called: the test that guards it
/// reads the rest of this file.
#[cfg(all(feature = "harness", unix))]
fn fix(ctx: &mut Ctx) -> Repairs {
    use gruntas_harness::daemon::{self, service, state as server_state};
    let mut r = Repairs::default();
    let state = gruntas_api::home::dir(ctx.io.env)
        .ok()
        .and_then(|h| server_state::read(&h));
    if super::server::declined() || state.as_ref().is_some_and(|s| s.off.is_some()) {
        r.left
            .push("The server is off, as you left it. To start it: gruntas server start".into());
        return r;
    }
    let asked = daemon::status(ctx.io.env, super::VERSION);
    // An older release on another protocol refuses this one's hello: it
    // runs, stale, and only its service manager can stop it.
    let mismatched = matches!(&asked, Err(e) if e.code == "protocol_mismatch");
    let running = asked.ok().flatten();
    if turns_run(ctx, running.as_ref(), state.as_ref(), mismatched) {
        r.left.push(
            "The server is running turns, so it was left as it is. Run this again once they finish"
                .into(),
        );
        return r;
    }
    // This binary's version as `server status` reads it: a test build's
    // stamp included (an auto-upgrade fixture's release).
    let here = super::running_version();
    let stale = running
        .as_ref()
        .filter(|d| d.gruntas_version != here)
        .map(|d| d.gruntas_version.clone());
    // Only an older release's server is stale: a newer one, or one whose
    // version does not compare (a prerelease, a build), is left as it is.
    if let Some(v) = stale.as_ref().filter(|v| !daemon::older(v, &here)) {
        r.left.push(format!("The server runs gruntas {v}, which this {here} does not replace, so it was left as it is"));
        return r;
    }
    let silent = match running.as_ref().map(|d| silent(state.as_ref(), d.pid)) {
        Some(Err(why)) => {
            r.left.push(why);
            false
        }
        Some(Ok(s)) => s,
        None => false,
    };
    let platform = service::Platform::here();
    let file = service::path(platform, ctx.io.env)
        .ok()
        .filter(|f| f.is_file());
    let Some(file) = file else {
        // No service: a server started to stay (an edge case's yes, or the
        // `@reboot` line's), started again the same way. One started on
        // demand is started again by the next command, as it was.
        let crashed = state
            .as_ref()
            .is_some_and(|s| s.crashed(daemon::registry::alive));
        let stays = super::host::detached_on(ctx.io.env) || super::server_on::edge(ctx).is_some();
        let on_demand = !stays
            || running
                .as_ref()
                .is_some_and(|d| d.mode.as_deref() == Some("on_demand"));
        if mismatched {
            r.left.push("The server runs an older gruntas this one cannot reach; it runs this one once it next exits".into());
            return r;
        }
        if running.is_none() && !(crashed && stays) {
            r.left.push(if crashed {
                "The server ran on demand: the next gruntas command starts it again".into()
            } else {
                "The server is not installed. To install it: gruntas server install".into()
            });
            return r;
        }
        if stale.is_some() || silent {
            if let Err(e) = daemon::stop(ctx.io.env, super::VERSION, true) {
                r.left
                    .push(format!("The server was not restarted: {}", e.message));
                return r;
            }
            if on_demand {
                r.fixed.push(
                    "stopped the server, and the next gruntas command starts it again".into(),
                );
                return r;
            }
        } else if running.is_some() {
            return r;
        }
        match super::server_on::stay(ctx) {
            Ok(()) => r.fixed.push(if running.is_some() {
                "restarted the server, which re-arms its announcing".into()
            } else {
                "started the server again".into()
            }),
            Err(e) => r
                .left
                .push(format!("The server did not start: {}", e.fix())),
        }
        return r;
    };
    let exe = daemon::own_exe().unwrap_or_default();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    // The person's `server install --login` stays theirs: at login, no linger.
    let login = service::for_login(&text);
    let other = kept(&text, &exe);
    if let Some((named, v)) = &other {
        r.left.push(format!(
            "The service runs {} (gruntas {v}), so it was not pointed at this one",
            named.display()
        ));
    }
    let old = other.is_none() && outdated(&text, &exe);
    let unloaded = !super::server_on::loaded(ctx);
    if running.is_some() && stale.is_none() && !silent && !old && !unloaded {
        return r;
    }
    if mismatched {
        // SAFETY: getuid has no preconditions and cannot fail.
        let _ = super::host::ran(
            ctx.io.env,
            &service::stop(platform, unsafe { libc::getuid() }),
        );
        // One the service did not start (on demand, detached) outlives
        // that: the pid its record names, which runs no turn (above).
        if let Some(pid) = state
            .as_ref()
            .and_then(|s| s.pid)
            .filter(|p| daemon::registry::alive(*p))
            && let Ok(pid) = libc::pid_t::try_from(pid)
        {
            // SAFETY: kill sends a signal and has no memory effects.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    // Stopped for its manager to start it again, on this release, with a
    // new announcer; a forced stop still refuses a turn that began since.
    if running.is_some()
        && (stale.is_some() || silent)
        && let Err(e) = daemon::stop(ctx.io.env, super::VERSION, true)
    {
        r.left
            .push(format!("The server was not restarted: {}", e.message));
        return r;
    }
    // Another binary's service is started as it is, through its manager.
    let up = match other {
        Some(_) if unloaded => super::server_on::register(ctx),
        // SAFETY: getuid has no preconditions and cannot fail.
        Some(_)
            if !super::host::ran(
                ctx.io.env,
                &service::start(platform, unsafe { libc::getuid() }),
            ) =>
        {
            Err(gruntas_api::fail(
                "service_failed",
                "its service manager did not start it",
            ))
        }
        Some(_) => Ok(()),
        None => super::server_on::bring_up(ctx, login),
    };
    match up {
        Ok(()) => {
            if old {
                r.fixed.push(format!(
                    "rewrote the service from {}, so it restarts after any exit you didn't ask for",
                    exe.display()
                ));
            }
            if unloaded {
                r.fixed.push(format!(
                    "registered the service again with {}",
                    if platform == service::Platform::Launchd {
                        "launchd"
                    } else {
                        "systemd"
                    }
                ));
            }
            match (&stale, silent, running.is_some()) {
                _ if mismatched => r.fixed.push(format!(
                    "restarted the server, from an older gruntas on {here}"
                )),
                (Some(v), ..) => r
                    .fixed
                    .push(format!("restarted the server, from gruntas {v} on {here}")),
                (None, true, _) => r
                    .fixed
                    .push("restarted the server, which re-arms its announcing".into()),
                (None, false, false) => r.fixed.push("started the server again".into()),
                _ => {}
            }
        }
        Err(e) => r
            .left
            .push(format!("The server did not come back: {}", e.fix())),
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-CLI-11: doctor, --fix and --detail, from one report, as goldens
    /// the lint holds (tests/cli_screens.rs).
    #[test]
    fn r_cli_11_the_screens_as_goldens() {
        use serde_json::json;
        // One line after another (the repairs' own test reads this file for
        // the words a repair must never call).
        let lines_of = |l: Vec<String>| {
            l.iter().fold(String::new(), |a, x| {
                if a.is_empty() {
                    x.clone()
                } else {
                    a + "\n" + x
                }
            })
        };
        let golden = |name: &str, text: &str| {
            let file = std::path::PathBuf::from(format!(
                "{}/tests/fixtures/screens/{name}.txt",
                env!("CARGO_MANIFEST_DIR")
            ));
            let text = format!("{text}\n");
            if std::env::var_os("GRUNTAS_BLESS").is_some() {
                std::fs::write(&file, &text).unwrap();
            }
            assert_eq!(
                text,
                std::fs::read_to_string(&file).unwrap_or_default(),
                "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
            );
        };
        let mut checks = vec![
            json!({"name": "trust", "status": "fail", "message": "~/code/app is not trusted, or something in it that can run code changed", "fix": "gruntas trust"}),
            json!({"name": "server", "status": "pass", "message": "The server is installed, but: Installed, but not running: gruntas server start"}),
            json!({"name": "sandbox", "status": "warn", "message": "5 Claude accounts can read ~/.gruntas: their settings have no sandbox block", "fix": ""}),
        ];
        checks.extend((0..10).map(|i| json!({"name": format!("ok{i}"), "status": "pass", "message": format!("check {i} passed")})));
        let report: Map<String, Value> = serde_json::from_value(json!({"version": "2026.12.26", "runtime": "rust linux/x86_64", "api": "https://api.gruntas.com/v1", "registry": "production", "authenticated": true, "checks": checks})).unwrap();
        golden(
            "doctor",
            &format!(
                "$ gruntas doctor\n{}",
                lines_of(screen(&report, "primevise-arch", false))
            ),
        );
        golden(
            "doctor.colour",
            &format!(
                "$ gruntas doctor\n{}",
                lines_of(screen(&report, "primevise-arch", true))
            ),
        );
        golden(
            "list-doctor-detail",
            &format!(
                "$ gruntas doctor --detail\n{}",
                human(&report, "primevise-arch", false)
            ),
        );
        let mut fixed = report.clone();
        fixed.insert(
            "fixed".into(),
            json!([
                "restarted the server on 2026.12.26",
                "the server announced, seen by mbp-m3 and mbp-x86"
            ]),
        );
        fixed.insert("left".into(), json!([]));
        fixed["checks"] = json!([checks[0].clone()]);
        golden(
            "doctor-fix",
            &format!(
                "$ gruntas doctor --fix\n{}",
                lines_of(screen(&fixed, "primevise-arch", false))
            ),
        );
    }
    use std::path::Path;

    /// R-ONB2-6: `kept` asks only a binary named gruntas its version, and
    /// gives up on one that does not answer within its deadline.
    #[cfg(all(feature = "harness", unix))]
    #[test]
    fn r_onb2_6_kept_asks_only_gruntas_and_not_for_long() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().display().to_string()
            + &format!("/gruntas-onb2-6-kept-{}", std::process::id());
        let script = |name: &str, body: &str| {
            let p = std::path::PathBuf::from(format!("{dir}/{name}"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let unit = |p: &Path| format!("ExecStart={} server run\n", p.display());
        let me = Path::new("/elsewhere/gruntas");
        let newer = script("newer/gruntas", "echo 2099.1.0");
        assert_eq!(
            kept(&unit(&newer), me),
            Some((newer.clone(), "2099.1.0".to_string()))
        );
        let wrapper = script("run-gruntas", "echo 2099.1.0");
        assert_eq!(kept(&unit(&wrapper), me), None, "a wrapper is never run");
        let hangs = script("hangs/gruntas", "sleep 30");
        let t = std::time::Instant::now();
        assert_eq!(
            version_of(&hangs, std::time::Duration::from_millis(300)),
            None
        );
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            t.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `gruntas run` passes the block doctor asks a settings file for, so a
    /// launched session is kept out of the home exactly as one doctor passes.
    #[cfg(feature = "harness")]
    #[test]
    fn the_launcher_carries_the_block_doctor_asks_for() {
        let home = Path::new("/u/me/.gruntas");
        assert_eq!(
            gruntas_harness::launch::claude_sandbox(&[home.to_path_buf()]),
            sandbox_block(home)
        );
    }

    #[test]
    fn kt07_the_sandbox_block_is_found_however_the_home_is_spelled_and_each_gap_is_named() {
        let home = Path::new("/u/me/.gruntas");
        let claude = Path::new("/u/me/.claude");
        assert_eq!(
            sandbox_gaps(&sandbox_block(home), home, "/u/me", claude),
            Vec::<String>::new()
        );
        let tilde = json!({
            "sandbox": { "enabled": true, "failIfUnavailable": true, "allowUnsandboxedCommands": false, "filesystem": { "denyRead": ["~/.gruntas/"] } },
            "permissions": { "deny": ["Bash(rm:*)", "Read(~/.gruntas/**)"] },
        });
        assert_eq!(
            sandbox_gaps(&tilde, home, "/u/me", claude),
            Vec::<String>::new()
        );
        assert_eq!(sandbox_gaps(&Value::Null, home, "/u/me", claude).len(), 5);
        // Unsandboxed commands are allowed unless refused; a rule's `/path`
        // is relative to its settings file; another directory is not the home.
        let half = json!({
            "sandbox": { "enabled": true, "failIfUnavailable": true, "filesystem": { "denyRead": ["/u/me/.gruntas-old"] } },
            "permissions": { "deny": ["Read(/u/me/.gruntas/**)", "Read(//u/me/.gruntas)"] },
        });
        assert_eq!(
            sandbox_gaps(&half, home, "/u/me", claude),
            [
                "unsandboxed commands allowed",
                "the gruntas home not in filesystem.denyRead",
                "no Read deny rule for the gruntas home"
            ]
        );
        assert_eq!(
            sandbox_block(home)["permissions"]["deny"][0],
            "Read(//u/me/.gruntas/**)"
        );
        // allowRead wins over denyRead: the home, a directory above it or one
        // in it opens it again; another does not.
        for (opened, entry) in [
            (true, "~"),
            (true, "/u/me/.gruntas/accounts"),
            (true, "//u/"),
            (true, "//"),
            (true, "/**"),
            (true, ".."),
            (true, "../.gruntas/sessions"),
            (true, "~/.."),
            (true, "/u/me/.claude/.."),
            (false, "./projects"),
            (false, "/u/me/src"),
            (false, "~/.gruntas-old"),
        ] {
            let mut s = sandbox_block(home);
            s["sandbox"]["filesystem"]["allowRead"] = json!([entry]);
            assert_eq!(
                sandbox_gaps(&s, home, "/u/me", claude)
                    == ["filesystem.allowRead opens the gruntas home again"],
                opened,
                "{entry}"
            );
        }
        // HOME=/ keeps `~` meaning the root.
        let root = Path::new("/.gruntas");
        let mut s = sandbox_block(root);
        s["sandbox"]["filesystem"]["denyRead"] = json!(["~/.gruntas"]);
        s["permissions"]["deny"] = json!(["Read(~/.gruntas/**)"]);
        assert_eq!(sandbox_gaps(&s, root, "/", claude), Vec::<String>::new());
    }
}
