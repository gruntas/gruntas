//! The assistant on pi (D2, D5): one `pi` per run in RPC mode, with none
//! of pi's own resources, none of the person's pi configuration, and two
//! extensions of gruntas's — the carried gruntas extension's provider-only
//! entry, so pi's Claude turns run through Claude Code on the designated
//! account, and the assistant's tools (`pi-tools.js`), whose every call
//! pi hands to this daemon:
//!
//! ```text
//! pi --mode rpc --no-session --no-extensions --no-mcp --no-skills
//!    --no-prompt-templates --no-themes --no-context-files --no-approve
//!    --offline --agent-dir <fresh> --tools assistant_status,…
//!    -e <carried gruntas.js> -e <the assistant's tools> --model gruntas/<model>
//!    (GRUNTAS_PI_PROVIDER_ONLY=1, GRUNTAS_PI_ACCOUNT=<account>)
//! ```
//!
//! A tool call reaches the daemon as an `editor` request of RPC mode's
//! extension UI, titled with the tool's name, its arguments the text; the
//! daemon's answer is the call's result. Any other dialog is cancelled.
//!
//! **The proof, on every run, in two halves.** pi records the tools it
//! declares to the model as system messages (`toolsAdded`/`toolsRemoved`,
//! read with RPC's `get_messages`): before each call is answered, and once
//! more as the run settles, they must be the allow-list exactly
//! (`assistant::exactly_allowed`), or the run is stopped and refused
//! naming the difference. pi's Claude Code is started by the provider with
//! no built-in tool and pi's tools alone; the provider checks the tools
//! Claude Code reports and stops a turn with one more (npm/pi's
//! `claude/check.ts`), which this adapter reads as the harness refused
//! (`BEYOND_PI`). Checked against pi 1.7.0 and `claude` 2.1.332 (the live
//! test `as06b_live_pi_*`).
//!
//! The carried extension is the one `gruntas pi extension` writes (asked of
//! the `gruntas` the adapter is given, as pi's `@gruntas/pi` loader asks),
//! with the Agent SDK beside it. Nothing of gruntas's own environment
//! reaches pi but the two variables above.

use super::claude::{Proc, STDERR_TAIL};
use super::{Adapter, Run, RunEnd, RunError, RunKind, Tools, serve};
use crate::engine::BoxFuture;
use gruntas_client::assistant;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The cheaper model for triage runs (D14), as pi's gruntas provider names it.
pub const TRIAGE_MODEL: &str = "claude-sonnet-5-5";

/// The environment variable selecting the carried extension's provider-only
/// entry (npm/pi's `gruntas.ts`).
pub const PROVIDER_ONLY: &str = "GRUNTAS_PI_PROVIDER_ONLY";

/// What pi's gruntas provider says when it stopped a turn whose Claude Code
/// reported a tool beyond pi's (npm/pi's `claude/check.ts`).
pub const BEYOND_PI: &str = "Claude Code reported tools beyond pi's";

/// What it says when Claude Code answered before reporting its tools.
const UNREPORTED: &str = "Claude Code answered before reporting its tools";

/// The title prefix of the editor request a tool call is.
const ASK: &str = "gruntas-assistant:";

/// The assistant's tools as a pi extension, the list left out.
const TOOLS_JS: &str = include_str!("pi-tools.js");
const TOOLS_MARKER: &str = "/* gruntas: tools */ []";

/// How long `gruntas pi extension` may take (it may fetch the Agent SDK once).
const CARRIED_TIMEOUT: Duration = Duration::from_secs(60);

/// How long pi has to accept the prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(60);

/// The pi adapter, on one Claude Code account.
pub struct PiAdapter {
    account: String,
    pi: PathBuf,
    gruntas: PathBuf,
    /// Where runs start: the daemon's own directory for them.
    cwd: PathBuf,
}

impl PiAdapter {
    /// On `account` (a Claude Code account's gruntas name), running `pi`,
    /// and `gruntas` for the carried extension.
    pub fn new(account: &str, pi: PathBuf, gruntas: PathBuf, cwd: PathBuf) -> PiAdapter {
        PiAdapter {
            account: account.to_string(),
            pi,
            gruntas,
            cwd,
        }
    }
}

/// The assistant's tools as the pi extension the run loads: each name in
/// the allow-list with what it is for.
pub fn tools_extension() -> String {
    let tools: Vec<Value> = assistant::TOOLS
        .iter()
        .map(|t| json!({"name": t, "description": super::description(t)}))
        .collect();
    TOOLS_JS.replacen(TOOLS_MARKER, &Value::from(tools).to_string(), 1)
}

/// The whole argument list of a run on `model` (pi's gruntas provider's
/// id), with the carried `extension`, the assistant's `tools` extension and
/// a fresh `agent_dir`.
pub fn args(extension: &Path, tools: &Path, agent_dir: &Path, model: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "--mode",
        "rpc",
        "--no-session",
        // None of pi's built-in or discovered extensions, MCP servers,
        // skills, prompt templates, themes, AGENTS.md or project files.
        "--no-extensions",
        "--no-mcp",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
        "--no-context-files",
        "--no-approve",
        "--offline",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    // None of the person's pi settings, packages or logins.
    a.extend(["--agent-dir".into(), agent_dir.display().to_string()]);
    // Exactly the allow-list: no built-in tool, no `codemode` or `tool_search`.
    a.extend(["--tools".into(), assistant::TOOLS.join(",")]);
    a.extend([
        "-e".into(),
        extension.display().to_string(),
        "-e".into(),
        tools.display().to_string(),
    ]);
    a.extend(["--model".into(), format!("gruntas/{model}")]);
    a
}

/// The tools pi declared to the model, from `get_messages`' messages: its
/// system messages' `toolsAdded` and `toolsRemoved`, replayed in order.
/// None when it declared none yet (no system message).
pub fn declared(messages: &Value) -> Option<Vec<String>> {
    let mut tools: Vec<String> = Vec::new();
    let mut any = false;
    for m in messages
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "system")
    {
        any = true;
        for t in m["toolsAdded"].as_array().into_iter().flatten() {
            let name = t["name"].as_str().unwrap_or("(not a name)").to_string();
            if !tools.contains(&name) {
                tools.push(name);
            }
        }
        for t in m["toolsRemoved"].as_array().into_iter().flatten() {
            let name = t["name"].as_str().unwrap_or_default();
            tools.retain(|x| x != name);
        }
    }
    any.then_some(tools)
}

/// The declared tools of `messages`, refused unless they are the allow-list.
fn proved(messages: &Value) -> Result<Vec<String>, RunError> {
    let tools = declared(messages).ok_or_else(|| {
        RunError::Refused("pi declared no tools to the model before the run used them".into())
    })?;
    assistant::exactly_allowed(tools.iter().map(String::as_str)).map_err(RunError::Refused)?;
    Ok(tools)
}

impl Adapter for PiAdapter {
    fn harness(&self) -> &'static str {
        "pi"
    }

    fn model(&self, kind: RunKind) -> Option<String> {
        (kind == RunKind::Triage).then(|| TRIAGE_MODEL.to_string())
    }

    fn run<'a>(
        &'a self,
        run: &'a Run,
        tools: &'a dyn Tools,
    ) -> BoxFuture<'a, Result<RunEnd, RunError>> {
        Box::pin(async move {
            std::fs::create_dir_all(&self.cwd).map_err(|e| {
                RunError::Failed(format!("{} could not be made: {e}", self.cwd.display()))
            })?;
            let extension = self.carried().await?;
            let scratch = Scratch::new(&self.cwd)?;
            let model = run
                .model
                .clone()
                .unwrap_or_else(|| crate::instances::DEFAULT_MODEL.to_string());
            let mut cmd = tokio::process::Command::new(&self.pi);
            cmd.args(args(&extension, &scratch.tools, &scratch.agent, &model))
                .current_dir(&self.cwd);
            // Nothing of gruntas's own reaches pi but the entry, the account
            // and the gruntas home the account is found in.
            for (k, _) in std::env::vars_os() {
                if k.to_string_lossy().starts_with("GRUNTAS_") && k != "GRUNTAS_HOME" {
                    cmd.env_remove(k);
                }
            }
            cmd.env_remove("PI_CODING_AGENT_DIR")
                .env(PROVIDER_ONLY, "1")
                .env(crate::launch::PI_ACCOUNT, &self.account);
            let mut proc = Proc::start(cmd, "pi")?;
            let ended = drive(&mut proc.child, run, tools).await;
            let ended = proc.end(ended).await;
            drop(scratch);
            ended
        })
    }
}

impl PiAdapter {
    /// The carried extension's path, as `gruntas pi extension --json` writes
    /// it and says.
    async fn carried(&self) -> Result<PathBuf, RunError> {
        let mut cmd = tokio::process::Command::new(&self.gruntas);
        cmd.args(["pi", "extension", "--json"])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(CARRIED_TIMEOUT, cmd.output())
            .await
            .map_err(|_| {
                RunError::Failed(format!(
                    "gruntas pi extension took longer than {} s",
                    CARRIED_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| {
                RunError::Failed(format!(
                    "{} could not be started to write pi's gruntas extension: {e}",
                    self.gruntas.display()
                ))
            })?;
        let said: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        match said.pointer("/data/extension").and_then(Value::as_str) {
            Some(p) if out.status.success() => {
                // One without the provider-only entry would load gruntas's
                // hooks and leave Claude Code's tools unchecked.
                let carried = std::fs::read_to_string(p).unwrap_or_default();
                if !(carried.contains(PROVIDER_ONLY) && carried.contains(BEYOND_PI)) {
                    return Err(RunError::Refused(format!(
                        "pi's gruntas extension at {p} has no provider-only entry: the gruntas on the PATH ({}) is older than the assistant on pi needs. Upgrade it with gruntas upgrade",
                        self.gruntas.display()
                    )));
                }
                Ok(PathBuf::from(p))
            }
            _ => {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(RunError::Failed(gruntas_client::lists::clean(&format!(
                    "pi's gruntas extension could not be written by gruntas pi extension: {}",
                    err.trim().chars().take(STDERR_TAIL).collect::<String>()
                ))))
            }
        }
    }
}

/// One run's own files: the assistant's tools extension and pi's agent
/// directory, fresh, removed when let go of.
struct Scratch {
    dir: PathBuf,
    tools: PathBuf,
    agent: PathBuf,
}

impl Scratch {
    fn new(cwd: &Path) -> Result<Scratch, RunError> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let own = format!(".pi-run-{}-", std::process::id());
        // A run's files a daemon before this one left (it stopped mid-run).
        for e in std::fs::read_dir(cwd).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(".pi-run-") && !name.starts_with(&own) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let dir = cwd.join(format!("{own}{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        let made = |e: std::io::Error| {
            RunError::Failed(format!("{} could not be made: {e}", dir.display()))
        };
        let _ = std::fs::remove_dir_all(&dir);
        let agent = dir.join("agent");
        std::fs::create_dir_all(&agent).map_err(made)?;
        let tools = dir.join("gruntas-assistant.js");
        std::fs::write(&tools, tools_extension()).map_err(made)?;
        Ok(Scratch { dir, tools, agent })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The run, from its prompt to pi settled.
async fn drive(
    child: &mut tokio::process::Child,
    run: &Run,
    tools: &dyn Tools,
) -> Result<RunEnd, RunError> {
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| RunError::Failed("no stdin".into()))?;
    let mut lines = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| RunError::Failed("no stdout".into()))?,
    )
    .lines();
    let send = |v: Value| format!("{v}\n");
    stdin
        .write_all(
            send(json!({"id": "prompt", "type": "prompt", "message": run.prompt})).as_bytes(),
        )
        .await
        .map_err(gone)?;
    // Each call waiting on its check, by the check's command id.
    let mut waiting: HashMap<String, Value> = HashMap::new();
    let mut checks = 0u64;
    let mut last: Option<Value> = None;
    let mut accepted = false;
    let accept_by = tokio::time::Instant::now() + PROMPT_TIMEOUT;
    loop {
        let next = if accepted {
            lines.next_line().await
        } else {
            tokio::time::timeout_at(accept_by, lines.next_line())
                .await
                .map_err(|_| {
                    RunError::Failed(format!(
                        "it did not accept the prompt within {} seconds. Is it pi?",
                        PROMPT_TIMEOUT.as_secs()
                    ))
                })?
        };
        let Some(line) = next.map_err(gone)? else {
            return Err(RunError::Failed("pi exited before the run ended".into()));
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match msg["type"].as_str() {
            Some("response") => {
                let id = msg["id"].as_str().unwrap_or_default();
                if msg["success"] != true {
                    let why = msg["error"].as_str().unwrap_or("no reason given");
                    return Err(RunError::Failed(format!(
                        "pi refused {}: {why}",
                        msg["command"].as_str().unwrap_or("a command")
                    )));
                }
                if id == "prompt" {
                    let disposition = msg
                        .pointer("/data/disposition")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if disposition != "started" {
                        return Err(RunError::Failed(format!(
                            "pi did not start a run for the prompt ({disposition})"
                        )));
                    }
                    accepted = true;
                } else if id == "final" {
                    let tools = proved(&msg["data"]["messages"])?;
                    return ended(last.as_ref(), tools);
                } else if let Some(call) = waiting.remove(id) {
                    // The tools pi declared, before this call is answered.
                    proved(&msg["data"]["messages"])?;
                    let name = call["title"]
                        .as_str()
                        .unwrap_or_default()
                        .strip_prefix(ASK)
                        .unwrap_or_default();
                    let arguments =
                        serde_json::from_str::<Value>(call["prefill"].as_str().unwrap_or_default())
                            .ok()
                            .filter(Value::is_object)
                            .unwrap_or_else(|| json!({}));
                    let answer = match serve(tools, name, &arguments).await {
                        Ok(v) => json!({"text": v.to_string(), "isError": false}),
                        Err(e) => json!({"text": e, "isError": true}),
                    };
                    let reply = json!({"type": "extension_ui_response", "id": call["id"], "value": answer.to_string()});
                    stdin
                        .write_all(send(reply).as_bytes())
                        .await
                        .map_err(gone)?;
                }
            }
            Some("extension_ui_request") => match msg["method"].as_str() {
                Some("editor") if msg["title"].as_str().is_some_and(|t| t.starts_with(ASK)) => {
                    checks += 1;
                    let id = format!("check-{checks}");
                    stdin
                        .write_all(send(json!({"id": id, "type": "get_messages"})).as_bytes())
                        .await
                        .map_err(gone)?;
                    waiting.insert(id, msg);
                }
                // No dialog of anyone else's is the person's to answer here.
                Some("select" | "confirm" | "input" | "editor") => {
                    let cancelled = json!({"type": "extension_ui_response", "id": msg["id"], "cancelled": true});
                    stdin
                        .write_all(send(cancelled).as_bytes())
                        .await
                        .map_err(gone)?;
                }
                _ => {}
            },
            Some("message_end") if msg["message"]["role"] == "assistant" => {
                last = Some(msg["message"].clone())
            }
            // A tool not the assistant's, about to run: stopped before it does
            // (gruntas's tools extension also blocks it in pi).
            Some("tool_execution_start") => {
                let name = msg["toolName"].as_str().unwrap_or("(not a name)");
                if !assistant::TOOLS.contains(&name) {
                    return Err(RunError::Refused(format!(
                        "pi ran a tool that is not the assistant's: {:?}",
                        gruntas_client::lists::clean(name)
                    )));
                }
            }
            Some("agent_settled") => {
                // The tools once more as the run ends, whether it called any.
                stdin
                    .write_all(send(json!({"id": "final", "type": "get_messages"})).as_bytes())
                    .await
                    .map_err(gone)?;
            }
            _ => {}
        }
    }
}

/// How a settled run ended: its last assistant message's text, or why it
/// has none — a turn the provider stopped for Claude Code's tools refused.
fn ended(last: Option<&Value>, tools: Vec<String>) -> Result<RunEnd, RunError> {
    let Some(m) = last else {
        return Err(RunError::Failed("pi settled without an answer".into()));
    };
    match m["stopReason"].as_str() {
        Some("stop" | "length") => {
            let output = m["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["type"] == "text")
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("");
            Ok(RunEnd { tools, output })
        }
        Some("error") => {
            let why: String = m["errorMessage"]
                .as_str()
                .unwrap_or("no reason given")
                .chars()
                .take(STDERR_TAIL)
                .collect();
            let why = gruntas_client::lists::clean(&why);
            if [BEYOND_PI, UNREPORTED]
                .iter()
                .any(|said| why.starts_with(&format!("gruntas: {said}")))
            {
                Err(RunError::Refused(why))
            } else {
                Err(RunError::Failed(format!("pi reported an error: {why}")))
            }
        }
        other => Err(RunError::Failed(format!(
            "pi ended the run with {}",
            other.unwrap_or("no stop reason")
        ))),
    }
}

fn gone(e: std::io::Error) -> RunError {
    RunError::Failed(format!("pi's pipes closed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_started_with_none_of_pis_resources_and_exactly_the_allow_list() {
        let a = args(
            Path::new("/c/gruntas.js"),
            Path::new("/r/tools.js"),
            Path::new("/r/agent"),
            "claude-sonnet-5-5",
        );
        let pair = |k: &str| a.iter().position(|x| x == k).map(|i| a[i + 1].as_str());
        assert_eq!(pair("--mode"), Some("rpc"));
        assert_eq!(pair("--tools"), Some(assistant::TOOLS.join(",").as_str()));
        assert_eq!(pair("--agent-dir"), Some("/r/agent"));
        assert_eq!(pair("--model"), Some("gruntas/claude-sonnet-5-5"));
        for flag in [
            "--no-session",
            "--no-extensions",
            "--no-mcp",
            "--no-skills",
            "--no-prompt-templates",
            "--no-themes",
            "--no-context-files",
            "--no-approve",
            "--offline",
        ] {
            assert!(a.iter().any(|x| x == flag), "{flag} in {a:?}");
        }
        let extensions: Vec<&str> = a
            .iter()
            .enumerate()
            .filter(|(_, x)| *x == "-e")
            .map(|(i, _)| a[i + 1].as_str())
            .collect();
        assert_eq!(
            extensions,
            ["/c/gruntas.js", "/r/tools.js"],
            "gruntas's two, and only they"
        );
    }

    #[test]
    fn the_tools_extension_registers_exactly_the_allow_list() {
        let js = tools_extension();
        assert!(!js.contains(TOOLS_MARKER));
        let start = js.find("const TOOLS = ").unwrap() + "const TOOLS = ".len();
        let list: Value = serde_json::Deserializer::from_str(&js[start..])
            .into_iter::<Value>()
            .next()
            .unwrap()
            .unwrap();
        let names: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, assistant::TOOLS);
        assert!(js.contains(&format!("const ASK = '{ASK}'")));
    }

    #[test]
    fn declared_tools_replay_the_system_messages() {
        let m = json!([
            {"role": "system", "toolsAdded": [{"name": "a"}, {"name": "b"}]},
            {"role": "user", "toolsAdded": [{"name": "x"}]},
            {"role": "system", "toolsRemoved": [{"name": "a"}], "toolsAdded": [{"name": "c"}]},
        ]);
        assert_eq!(declared(&m), Some(vec!["b".to_string(), "c".to_string()]));
        assert_eq!(declared(&json!([{"role": "user"}])), None);
        assert!(matches!(proved(&json!([])), Err(RunError::Refused(_))));
        let all: Vec<Value> = assistant::TOOLS
            .iter()
            .map(|t| json!({"name": t}))
            .collect();
        assert_eq!(
            proved(&json!([{"role": "system", "toolsAdded": all}])).unwrap(),
            assistant::TOOLS
        );
    }

    #[test]
    fn the_providers_words_are_its_own() {
        let check = include_str!("../../../../npm/pi/src/claude/check.ts");
        for said in [BEYOND_PI, UNREPORTED] {
            assert!(check.contains(said), "{said}");
        }
        assert!(
            include_str!("../../../../npm/pi/src/gruntas.ts")
                .contains(&format!("PROVIDER_ONLY = '{PROVIDER_ONLY}'"))
        );
    }

    #[test]
    fn a_turn_the_provider_stopped_for_claude_codes_tools_is_refused() {
        let stopped = json!({"stopReason": "error", "errorMessage": format!("gruntas: {BEYOND_PI} (Bash), so the turn was stopped")});
        assert!(
            matches!(ended(Some(&stopped), vec![]), Err(RunError::Refused(why)) if why.contains("Bash"))
        );
        for failed in [
            json!({"stopReason": "error", "errorMessage": "overloaded"}),
            json!({"stopReason": "error", "errorMessage": format!("529: {BEYOND_PI}")}),
            json!({"stopReason": "aborted"}),
            json!({"stopReason": "toolUse"}),
        ] {
            assert!(
                matches!(ended(Some(&failed), vec![]), Err(RunError::Failed(_))),
                "{failed}"
            );
        }
        let ok = json!({"stopReason": "stop", "content": [{"type": "thinking", "thinking": "x"}, {"type": "text", "text": "done"}]});
        assert_eq!(
            ended(Some(&ok), vec!["t".into()]).unwrap(),
            RunEnd {
                tools: vec!["t".into()],
                output: "done".into()
            }
        );
    }
}
