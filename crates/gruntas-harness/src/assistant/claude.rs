//! The assistant on Claude Code (D2, D5): one headless `claude` per run, on
//! the designated account's config directory, started with no built-in
//! tool, none of the account's settings, plugins, hooks, skills, commands
//! or MCP servers, and one MCP server of the daemon's own:
//!
//! ```text
//! claude -p --input-format stream-json --output-format stream-json --verbose
//!        --tools "" --setting-sources "" --safe-mode --disable-slash-commands
//!        --strict-mcp-config --mcp-config '{"mcpServers":{"gruntas-assistant":{"type":"sdk",…}}}'
//!        --no-session-persistence --permission-mode default --permission-prompt-tool stdio
//!        [--model sonnet]
//! ```
//!
//! The server is in-process (`sdk`): Claude Code sends each JSON-RPC
//! message to it as an `mcp_message` control request on the same pipes,
//! and the daemon answers it (`super::mcp`), so nothing the run's
//! environment holds grants the assistant anything. Every call it would
//! make is also asked as `can_use_tool` and allowed only for the
//! allow-list's own names.
//!
//! **The proof, on every run.** Claude Code reports the tools a run has in
//! its `system`/`init` line. Until those are the allow-list exactly
//! (`assistant::exactly_allowed`, under the server's `mcp__<server>__`
//! names), no tool call is answered; when they are not, the process is
//! stopped and the run refused naming the difference — the harness is not
//! run with less. Checked against `claude` 2.1.332: with these flags a run
//! reports no tool but the server's (`tests/assistant.rs`, the live test).
//!
//! Compliance as the backend's (`crate::claude`): the binary as the user
//! installed it, no system prompt — the run's instructions are its prompt —
//! and only `CLAUDE_CONFIG_DIR` and the instance's own environment set;
//! the instance's own `args` are not passed, since they could name tools.

use super::{Adapter, Run, RunEnd, RunError, RunKind, SERVER, Tools, mcp};
use crate::engine::BoxFuture;
use crate::instances::Backend;
use gruntas_client::assistant;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// The harness's cheaper model, for triage runs (D14).
pub const TRIAGE_MODEL: &str = "sonnet";

/// How long the process has to answer `initialize`, as the backend's.
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a process asked to exit (stdin closed) gets before it is killed.
const EXIT_GRACE: Duration = Duration::from_secs(5);

/// The end of stderr a failure names.
pub(super) const STDERR_TAIL: usize = 2048;

/// The Claude Code adapter, on one account.
pub struct ClaudeAdapter {
    backend: Backend,
    /// Where runs start: an empty directory, so no project's files are
    /// the run's working directory.
    cwd: PathBuf,
}

impl ClaudeAdapter {
    pub fn new(backend: Backend, cwd: PathBuf) -> ClaudeAdapter {
        ClaudeAdapter { backend, cwd }
    }
}

/// The `--mcp-config` naming the daemon's in-process server, and only it.
pub fn mcp_config() -> String {
    json!({"mcpServers": {SERVER: {"type": "sdk", "name": SERVER}}}).to_string()
}

/// The whole argument list of a run on `model` (none: the account's default).
pub fn args(model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        // No built-in tool: no shell, edit, network, agent, skill or
        // scheduling tool.
        "--tools",
        "",
        // None of the account's settings files, so none of their hooks,
        // permissions or plugins.
        "--setting-sources",
        "",
        // No installed plugin, hook, skill, CLAUDE.md, custom agent or command.
        "--safe-mode",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--mcp-config",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(mcp_config());
    a.extend(
        [
            "--no-session-persistence",
            "--permission-mode",
            "default",
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(String::from),
    );
    if let Some(m) = model {
        a.extend(["--model".into(), m.into()]);
    }
    a
}

/// The tools a `system`/`init` line reports, under the allow-list's names:
/// the server's prefix taken off its own, anything else kept whole, so it
/// counts as more than the allow-list.
pub fn reported(init: &Value) -> Vec<String> {
    let prefix = format!("mcp__{SERVER}__");
    init.get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|t| t.as_str().unwrap_or("(not a name)"))
        .map(|t| t.strip_prefix(&prefix).unwrap_or(t).to_string())
        .collect()
}

/// A `can_use_tool` answer: allowed only for one of the allow-list's tools
/// on the daemon's server.
fn permission(req: &Value) -> Value {
    let tool = req
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let allowed = tool
        .strip_prefix(&format!("mcp__{SERVER}__"))
        .is_some_and(|t| assistant::TOOLS.contains(&t));
    if allowed {
        json!({"behavior": "allow", "updatedInput": req.get("input").cloned().unwrap_or_else(|| json!({}))})
    } else {
        json!({"behavior": "deny", "message": format!("the assistant has no tool {tool:?}")})
    }
}

impl Adapter for ClaudeAdapter {
    fn harness(&self) -> &'static str {
        "Claude Code"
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
            let mut proc = self.spawn(run.model.as_deref())?;
            let ended = drive(&mut proc.child, run, tools).await;
            proc.end(ended).await
        })
    }
}

/// A run's harness process: its own process group, registered so a gruntas
/// that exits stops it, and killed whole when let go of.
pub(super) struct Proc {
    pub(super) child: tokio::process::Child,
    pid: Option<u32>,
    /// The end of what it wrote to stderr, read as it is written so a full
    /// pipe never stalls it.
    stderr: Arc<Mutex<String>>,
    /// The task reading stderr, ending when the process closes it.
    drained: Option<tokio::task::JoinHandle<()>>,
}

impl Proc {
    /// `cmd` started in its own process group, piped, stderr's end kept;
    /// `what` names it in a failure.
    pub(super) fn start(mut cmd: tokio::process::Command, what: &str) -> Result<Proc, RunError> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| RunError::Failed(format!("{what} could not be started: {e}")))?;
        let pid = child.id();
        crate::group::register(pid);
        let stderr = Arc::new(Mutex::new(String::new()));
        let drained = child.stderr.take().map(|mut err| {
            let keep = stderr.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = err.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut s = keep.lock().unwrap_or_else(|e| e.into_inner());
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if s.len() > 2 * STDERR_TAIL {
                        let cut = s
                            .char_indices()
                            .rev()
                            .nth(STDERR_TAIL)
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        s.drain(..cut);
                    }
                }
            })
        });
        Ok(Proc {
            child,
            pid,
            stderr,
            drained,
        })
    }

    /// The run over, `ended` as it ended: a failure names the end of
    /// stderr; the process gets its grace to exit outside the run's time,
    /// then is stopped with everything it started. A run refused, or
    /// dropped before this (past its limit), stops it at once.
    pub(super) async fn end(mut self, ended: Result<RunEnd, RunError>) -> Result<RunEnd, RunError> {
        let ended = match ended {
            // Refused: stopped at once, with everything it started, never
            // given its grace.
            Err(RunError::Refused(why)) => {
                drop(self);
                return Err(RunError::Refused(why));
            }
            Err(RunError::Failed(why)) => {
                // What it said last, once read: its reason for exiting.
                if let Some(drained) = self.drained.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(1), drained).await;
                }
                Err(RunError::Failed(self.with_stderr(&why)))
            }
            other => other,
        };
        tokio::spawn(async move {
            let _ = tokio::time::timeout(EXIT_GRACE, self.child.wait()).await;
            drop(self);
        });
        ended
    }

    /// `why`, with the end of stderr, as text a record may keep.
    fn with_stderr(&self, why: &str) -> String {
        let err = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        let err = err.trim();
        let why = if err.is_empty() {
            why.to_string()
        } else {
            format!("{why}: {err}")
        };
        gruntas_client::lists::clean(&why)
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self
            .pid
            .and_then(|p| i32::try_from(p).ok())
            .filter(|p| *p > 0)
        {
            // SAFETY: a signal to the group this process made (process_group(0)).
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        crate::group::release(self.pid);
    }
}

impl ClaudeAdapter {
    fn spawn(&self, model: Option<&str>) -> Result<Proc, RunError> {
        let b = &self.backend;
        let binary = b.path.clone().unwrap_or_else(|| PathBuf::from(&b.binary));
        std::fs::create_dir_all(&self.cwd).map_err(|e| {
            RunError::Failed(format!("{} could not be made: {e}", self.cwd.display()))
        })?;
        let mut cmd = tokio::process::Command::new(&binary);
        cmd.args(args(model)).current_dir(&self.cwd);
        let (remove, set) = crate::claude::environment(b);
        for k in remove {
            cmd.env_remove(k);
        }
        // Nothing of gruntas's own reaches the run.
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GRUNTAS_") {
                cmd.env_remove(k);
            }
        }
        cmd.envs(set);
        Proc::start(cmd, &b.binary)
    }
}

/// The run, from `initialize` to its `result`.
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
    stdin.write_all(send(json!({"type": "control_request", "request_id": "assistant_init", "request": {"subtype": "initialize"}})).as_bytes()).await.map_err(gone)?;
    let mut checked: Option<Vec<String>> = None;
    let mut prompted = false;
    let answer_by = tokio::time::Instant::now() + INITIALIZE_TIMEOUT;
    loop {
        let next = if prompted {
            lines.next_line().await
        } else {
            tokio::time::timeout_at(answer_by, lines.next_line())
                .await
                .map_err(|_| {
                    RunError::Failed(format!(
                        "it did not answer initialize within {} seconds — is it Claude Code?",
                        INITIALIZE_TIMEOUT.as_secs()
                    ))
                })?
        };
        let Some(line) = next.map_err(gone)? else {
            return Err(RunError::Failed(
                "Claude Code exited before the run ended".into(),
            ));
        };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match (msg["type"].as_str(), msg["subtype"].as_str()) {
            (Some("control_response"), _)
                if msg.pointer("/response/request_id").and_then(Value::as_str)
                    == Some("assistant_init") =>
            {
                if msg.pointer("/response/subtype").and_then(Value::as_str) == Some("error") {
                    return Err(RunError::Failed(format!(
                        "Claude Code refused initialize: {}",
                        msg.pointer("/response/error")
                            .and_then(Value::as_str)
                            .unwrap_or("no reason given")
                    )));
                }
                if !prompted {
                    prompted = true;
                    let user = json!({"type": "user", "message": {"role": "user", "content": run.prompt}, "parent_tool_use_id": null, "session_id": ""});
                    stdin.write_all(send(user).as_bytes()).await.map_err(gone)?;
                }
            }
            (Some("control_request"), _) => {
                let id = msg["request_id"].clone();
                let req = &msg["request"];
                let response = match req["subtype"].as_str() {
                    Some("mcp_message") if req["server_name"] == SERVER => {
                        json!({"mcp_response": mcp(&req["message"], tools, checked.is_some()).await})
                    }
                    Some("can_use_tool") if checked.is_some() => permission(req),
                    Some("can_use_tool") => {
                        json!({"behavior": "deny", "message": "the run's tools have not been checked yet"})
                    }
                    other => {
                        let refused = json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": format!("the assistant does not answer {other:?}")}});
                        stdin
                            .write_all(send(refused).as_bytes())
                            .await
                            .map_err(gone)?;
                        continue;
                    }
                };
                let answer = json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}});
                stdin
                    .write_all(send(answer).as_bytes())
                    .await
                    .map_err(gone)?;
            }
            (Some("system"), Some("init")) => {
                let tools = reported(&msg);
                assistant::exactly_allowed(tools.iter().map(String::as_str))
                    .map_err(RunError::Refused)?;
                checked = Some(tools);
            }
            (Some("result"), _) => {
                let output = msg["result"].as_str().unwrap_or_default().to_string();
                if msg["is_error"] == true {
                    return Err(RunError::Failed(format!(
                        "Claude Code reported an error: {}",
                        output.chars().take(STDERR_TAIL).collect::<String>()
                    )));
                }
                let Some(tools) = checked else {
                    return Err(RunError::Refused(
                        "Claude Code ended the run without reporting its tools".into(),
                    ));
                };
                return Ok(RunEnd { tools, output });
            }
            _ => {}
        }
    }
}

fn gone(e: std::io::Error) -> RunError {
    RunError::Failed(format!("Claude Code's pipes closed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_started_with_no_tool_setting_plugin_or_server_of_the_accounts() {
        let a = args(Some("sonnet"));
        let pair = |k: &str| a.iter().position(|x| x == k).map(|i| a[i + 1].as_str());
        assert_eq!(pair("--tools"), Some(""));
        assert_eq!(pair("--setting-sources"), Some(""));
        assert_eq!(pair("--model"), Some("sonnet"));
        assert_eq!(pair("--permission-mode"), Some("default"));
        for flag in [
            "--safe-mode",
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(a.iter().any(|x| x == flag), "{flag} in {a:?}");
        }
        assert_eq!(pair("--mcp-config"), Some(mcp_config().as_str()));
        assert!(
            !args(None).iter().any(|x| x == "--model"),
            "the account's default model"
        );
    }

    #[test]
    fn only_the_allow_lists_tools_on_its_own_server_are_permitted() {
        let ok = permission(
            &json!({"tool_name": format!("mcp__{SERVER}__{}", assistant::tool::STATUS), "input": {"x": 1}}),
        );
        assert_eq!(ok["behavior"], "allow");
        assert_eq!(ok["updatedInput"], json!({"x": 1}));
        for t in [
            "Bash",
            "mcp__gruntas__session_info",
            &format!("mcp__{SERVER}__Bash"),
            &format!("mcp__other__{}", assistant::tool::STATUS),
        ] {
            assert_eq!(
                permission(&json!({"tool_name": t}))["behavior"],
                "deny",
                "{t}"
            );
        }
    }

    #[test]
    fn reported_tools_lose_only_the_servers_prefix() {
        let init = json!({"tools": [format!("mcp__{SERVER}__assistant_status"), "Bash", "mcp__x__assistant_status"]});
        assert_eq!(
            reported(&init),
            ["assistant_status", "Bash", "mcp__x__assistant_status"]
        );
    }
}
