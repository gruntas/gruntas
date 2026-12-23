//! The pi engine (Direction D9, D10): a started session on pi, headless.
//! One `pi --mode rpc` per session, kept between turns, on `--model
//! gruntas/<model>` and the turn's account, its turns reported as
//! `EngineEvent`s (`stream`).
//!
//! ```text
//! pi --mode rpc --session-dir <the session's dir>/pi [--session <file>]
//!    --approve | --no-approve
//!    [--no-builtin-tools --tools gruntas_bash --no-mcp -e <the sandbox extension>]
//!    -e <carried gruntas.js> --model gruntas/<model>
//!    (GRUNTAS_PI_ACCOUNT=<account>, GRUNTAS_PI_LAUNCHED=<pi's pid>,
//!     GRUNTAS_PI_GATE_SOCKET=<socket>, GRUNTAS_PI_GATE_NONCE=<nonce>
//!     [, GRUNTAS_PI_SANDBOX=<the sandbox's command line, a file>])
//! ```
//!
//! - **The person's own setup.** No `--agent-dir`, `--no-skills`,
//!   `--no-context-files` or `--no-extensions`: pi loads the person's
//!   settings, skills, extensions and AGENTS.md as it does at their
//!   terminal. The model is on the gruntas provider the carried extension
//!   registers, on the account `GRUNTAS_PI_ACCOUNT` names; the installed
//!   `@gruntas/pi` loader stands aside (`GRUNTAS_PI_LAUNCHED` is pi's own
//!   pid, `launch::PI_LAUNCHED`), so gruntas's extension loads once, last
//!   on the command line.
//! - **The account is the turn's** (`ModelRef::instance`). When the host
//!   rolls a session over to another account, the next turn's pi is started
//!   again on it, on the same session file, so the conversation goes with
//!   it; a limit pi's model hits is reported as one (`model_failed`), so
//!   the host's rollover starts.
//! - **A project's extensions** (and every other resource pi's project
//!   trust guards: `.pi/` settings, MCP servers, skills, prompts) load only
//!   in a clone this machine trusts, and never in a session started from a
//!   chat ([`Setup::project_extensions`]), and never in a sandboxed one:
//!   `--approve`, else `--no-approve`, which pi applies before any
//!   extension or saved decision. A sandboxed pi's commands could write
//!   `.pi/` in the worktree, and what is there loads in pi's own process,
//!   outside the sandbox, the next time pi starts: so its sandbox keeps
//!   `.pi` read-only too (as Claude's keeps `.claude`), and what a turn's
//!   commands leave of the fenced directories that were not there is
//!   removed when the turn ends (`sandbox::Unfenced`).
//! - **The sandbox** ([`Confine`]). pi has none of its own, and its model
//!   provider runs in its own process, on the gruntas home, so pi itself
//!   cannot be put in one. A session kept out of the gruntas home
//!   (`TurnContext::fence`) or started from a chat (D13) runs with one tool,
//!   a `bash` named `gruntas_bash`, from the engine's own extension, whose every command runs in
//!   gruntas's OS sandbox (`sandbox`, the workspace profile: the person's
//!   home and the gruntas home hidden, the environment an allowlist); pi's
//!   own file tools, the person's extensions' tools and MCP are not given
//!   to the model. Where that sandbox cannot run, or for a teammate's
//!   session (`TurnContext::foreign`), the turn is refused
//!   (`fence_unsupported`): it never runs wider.
//! - **The gate first** (D10, `gate`): no prompt is sent until the gate
//!   proves itself loaded on the socket made for this pi. No proof within
//!   [`PiConfig::proof_within`], or the proven connection lost: the pi is
//!   let go of, and the turn fails.
//! - **A `/` sentence is text** ([`as_text`]): pi runs a prompt starting
//!   with `/` as an extension command, a skill or a template; the engine
//!   sends it with a space ahead, so it reaches the model as typed.
//! - **Message and stop.** A message while a turn runs is pi's `steer`
//!   (one at a time, pi's default); when idle, the host's next turn is a
//!   `prompt` to the same pi, its setup unchanged. A stop is `clear_queue`
//!   then `abort`: pi stays up with its session, the worktree untouched, and
//!   the steers pi had not delivered go back to the host's queue. A pi that
//!   does not settle within [`PiConfig::stop_within`] of a stop is let go of.
//! - **Resume.** pi keeps its session under the gruntas session's own
//!   directory (`--session-dir`), and the engine reports the file as the
//!   backend session: after a daemon restart, the next turn's pi opens it
//!   (`--session`), and only a file in that directory.
//! - **Tested versions** ([`TESTED`]): any other pi is refused with one line.
//! - **Letting go of a pi** stops what its tools started too: pi runs each
//!   command in a process group of its own, so each group under pi is
//!   killed with pi's (`kill_tree`); a sandboxed command's goes with its
//!   sandbox (`--die-with-parent`).

pub mod check;
pub mod gate;
pub mod stream;

use crate::engine::{
    BoxFuture, Engine, EngineError, EngineEvent, Events, Steer, TurnContext, TurnEnd,
};
use crate::protocol::{Item, WireApi};
use gate::GateSocket;
use gruntas_client::direction::pi_gate::{self, PermissionCheck};
use gruntas_client::direction::{Profile, StartedBy};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};

/// The backend's name on its `BackendSession`.
pub const BACKEND: &str = "pi";

/// The pi versions the engine runs: tested on 1.10.0 (the fake RPC tests
/// and the live test, `tests/pi_engine.rs`). From the first, up to but not
/// including the second.
pub const TESTED: ((u64, u64, u64), (u64, u64, u64)) = ((1, 10, 0), (1, 11, 0));

/// What the turn's context record says of the system prompt and tools.
pub const SYSTEM_NOTE: &str =
    "(pi's own system prompt and tools: gruntas sends none and does not see them)";

/// How long pi has to prove its gate loaded, by default.
pub const PROOF_WITHIN: Duration = Duration::from_secs(60);

/// How long a stop may take to land: past it, the pi is let go of (its
/// session file is kept) and the turn ends interrupted.
pub const STOP_WITHIN: Duration = Duration::from_secs(10);

/// pi's environment variable naming the file that holds the sandbox's
/// command line, for the sandbox extension ([`SANDBOX_EXTENSION`]).
pub const SANDBOX_ENV: &str = "GRUNTAS_PI_SANDBOX";

/// How long `pi --version` may take.
const VERSION_WITHIN: Duration = Duration::from_secs(30);

/// How long pi has to answer a command the engine waits on between turns.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// The sandbox extension's tool: a name of its own, since `--tools bash`
/// would turn pi's own `bash` back on (pi 1.10, seen live) where the
/// extension did not load. Allowed alone, a name nothing else gives leaves
/// no shell at all then.
pub const SANDBOX_TOOL: &str = "gruntas_bash";

/// The engine's own pi extension for a sandboxed pi: `gruntas_bash`, each command
/// run as `<the sandbox's command line> -- bash -c <command>`, that line
/// read from the file `GRUNTAS_PI_SANDBOX` names when the command runs (the
/// engine writes it each turn, as the workspace is then). No line, no
/// command. It takes neither the person's `shellCommandPrefix` nor their
/// `shellPath`, which would run outside the sandbox. pi is started with no
/// built-in tool and only [`SANDBOX_TOOL`] allowed, so an extension that
/// did not load leaves no shell at all, never pi's own.
pub const SANDBOX_EXTENSION: &str = r#"// gruntas's sandbox for a pi it runs: written by the pi engine, do not edit.
import { readFileSync } from "node:fs";
import { createBashTool } from "@earendil-works/pi-coding-agent";

const quote = (s) => "'" + String(s).replaceAll("'", "'\\''") + "'";

export default function (pi) {
  const file = process.env.GRUNTAS_PI_SANDBOX;
  const line = () => {
    if (!file) throw new Error("gruntas: this session's sandbox is not set, so no command runs");
    const a = JSON.parse(readFileSync(file, "utf8"));
    if (!Array.isArray(a) || a.length < 2 || !a.every((x) => typeof x === "string")) throw new Error("gruntas: this session's sandbox is not set, so no command runs");
    return a;
  };
  const bash = createBashTool(process.cwd(), {
    spawnHook: ({ command, cwd, env }) => ({ command: "exec " + [...line(), "--", "bash", "-c", command].map(quote).join(" "), cwd, env }),
  });
  pi.registerTool({ ...bash, name: "gruntas_bash", label: "bash" });
}
"#;

/// What a session's pi loads (D9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// The profile the session started under (`HeldSession::profile`).
    pub profile: Profile,
    /// Who started it (`HeldSession::started_by`).
    pub started_by: StartedBy,
    /// This machine trusts the clone the session's worktree is of.
    pub trusted: bool,
}

impl Setup {
    /// Started from a chat, as U01 reads it: by who started it or by its
    /// profile, an unknown one being a chat.
    pub fn chat_started(&self) -> bool {
        self.profile.or_narrowest() == Profile::Chat
            || self.started_by.or_narrowest() == StartedBy::Chat
    }

    /// Whether the project's own extensions load: in a trusted clone, and
    /// never in a session started from a chat.
    pub fn project_extensions(&self) -> bool {
        self.trusted && !self.chat_started()
    }
}

/// What a sandboxed pi's commands are kept from: what gruntas's own bash
/// tool's sandbox plan is made of (`permissions::Policy`, as
/// `worktree::setup::sandbox` takes it).
#[derive(Debug, Clone, Default)]
pub struct Confine {
    /// The person's home, replaced by an empty one.
    pub home: Option<PathBuf>,
    /// Read back into it read-only: skills.
    pub read_dirs: Vec<PathBuf>,
    /// Never written: Claude Code's home, an instance's.
    pub protected: Vec<PathBuf>,
    /// Hidden: the gruntas home (`Policy::secrets`); a fence's hidden paths
    /// are added to them.
    pub secrets: Vec<PathBuf>,
}

/// A session's pi.
#[derive(Clone)]
pub struct PiConfig {
    pub setup: Setup,
    /// The carried gruntas extension (`gruntas pi extension`): the gruntas
    /// provider, and the gate.
    pub extension: PathBuf,
    /// Where each pi's gate socket is made: under the gruntas home.
    pub gates: PathBuf,
    /// Where one is made when `gates` is too deep for a socket's path: the
    /// daemon's runtime directory for that home
    /// (`slots::runtime_dir(..).join(daemon::home_key(home))`), the person's
    /// alone and hidden from sandboxes as the gruntas home is.
    pub runtime: PathBuf,
    /// What a sandboxed pi's commands are kept from.
    pub confine: Confine,
    /// The sandbox's program here, or why there is none
    /// (`sandbox::enforcer`; a test's stand-in).
    pub enforcer: fn() -> Result<PathBuf, String>,
    /// The daemon's permission check, for every call the gate asks about.
    pub check: Arc<dyn PermissionCheck>,
    pub proof_within: Duration,
    /// How long a stop may take to land ([`STOP_WITHIN`]).
    pub stop_within: Duration,
}

/// bubblewrap, as gruntas's own sandbox finds it: `PiConfig::enforcer`.
pub fn bubblewrap() -> Result<PathBuf, String> {
    crate::sandbox::enforcer().map(Path::to_path_buf)
}

/// pi's argument list (all after `pi`): `model` on the gruntas provider,
/// its sessions kept in `sessions`, resuming `resume` (a session file) when
/// there is one; with only the sandbox's `bash` when `sandboxed` names the
/// sandbox extension, and then no project resource, a trusted clone's
/// either (its `.pi` is the sandbox's to reach).
pub fn args(
    setup: &Setup,
    model: &str,
    extension: &Path,
    sessions: &Path,
    resume: Option<&str>,
    sandboxed: Option<&Path>,
) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--mode".into(),
        "rpc".into(),
        "--session-dir".into(),
        sessions.display().to_string(),
    ];
    if let Some(file) = resume {
        a.extend(["--session".into(), file.to_string()]);
    }
    a.push(
        if setup.project_extensions() && sandboxed.is_none() {
            "--approve"
        } else {
            "--no-approve"
        }
        .into(),
    );
    if let Some(ext) = sandboxed {
        a.extend(
            [
                "--no-builtin-tools",
                "--tools",
                SANDBOX_TOOL,
                "--no-mcp",
                "-e",
            ]
            .map(String::from),
        );
        a.push(ext.display().to_string());
    }
    a.extend(["-e".into(), extension.display().to_string()]);
    a.extend(["--model".into(), format!("gruntas/{model}")]);
    a
}

/// The sentence as pi takes it as text: pi runs one starting with `/` as
/// an extension command, a skill or a template (it checks the first
/// character exactly), so that one goes with a space ahead.
pub fn as_text(sentence: &str) -> String {
    if sentence.starts_with('/') {
        format!(" {sentence}")
    } else {
        sentence.to_string()
    }
}

/// Whether pi says a version the engine runs: `Err` is the one line said.
pub fn check_version(said: &str) -> Result<(), String> {
    let ((a, b, c), (x, y, z)) = TESTED;
    let tested = format!("{a}.{b}.{c} up to {x}.{y}");
    let v = said.split_whitespace().last().unwrap_or_default();
    let parts: Vec<u64> = v
        .split(['.', '-', '+'])
        .take(3)
        .map_while(|p| p.parse().ok())
        .collect();
    let Some(&[major, minor, patch]) = parts
        .get(..3)
        .map(|p| <&[u64; 3]>::try_from(p).expect("three"))
    else {
        return Err(format!(
            "pi did not say its version, and gruntas runs pi {tested} only: install pi {a}.{b}"
        ));
    };
    let v = (major, minor, patch);
    if v >= (a, b, c) && v < (x, y, z) {
        Ok(())
    } else {
        Err(format!(
            "pi {major}.{minor}.{patch} is not a version gruntas runs ({tested}): install pi {a}.{b}"
        ))
    }
}

/// What `pi --version` printed: its stdout, or its stderr when stdout said
/// nothing (a Node warning on stderr is not the version).
pub fn version_said(stdout: &[u8], stderr: &[u8]) -> String {
    let out = String::from_utf8_lossy(stdout).trim().to_string();
    if out.is_empty() {
        String::from_utf8_lossy(stderr).trim().to_string()
    } else {
        out
    }
}

/// Why pi's model call failed, as the host reads it: a usage or rate limit
/// pi's provider reports (Claude Code's own error, or the API's 429) is
/// `usage_limit` or `rate_limited`, with when it lifts when that is said,
/// so the host's rollover answers it; anything else is `pi_error`.
pub fn model_failed(error: &str, instance: &str) -> EngineError {
    let said = gruntas_client::lists::clean(error);
    let lower = said.to_lowercase();
    // An account's limit, as said: not a context window's ("context limit
    // reached"), which another account would hit the same.
    let usage = ["usage limit", "out of usage", "hit your limit"]
        .iter()
        .any(|w| lower.contains(w));
    // A 429 only as the status: leading the message, or named as one.
    let lead = lower.trim_start();
    let status = (lead.starts_with("429")
        && !lead[3..].starts_with(|c: char| c.is_ascii_alphanumeric()))
        || ["status 429", "status: 429", "status code 429", "http 429"]
            .iter()
            .any(|w| lower.contains(w));
    let rate = lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
        || status;
    if !usage && !rate {
        return EngineError::new("pi_error", format!("pi's model call failed: {said}"));
    }
    // Claude Code's `usage limit reached|<epoch seconds>`.
    let resets = said
        .split('|')
        .nth(1)
        .and_then(|t| t.trim().get(..10))
        .and_then(|t| t.parse::<i64>().ok())
        .map(|s| s * 1000);
    let until = resets
        .map(|ms| format!(" until {}", crate::host::clock(ms)))
        .unwrap_or_default();
    let code = if usage { "usage_limit" } else { "rate_limited" };
    EngineError::new(
        code,
        format!("pi's model on {instance} is limited{until} ({said})"),
    )
    .with_status(429)
    .with_resets(resets)
}

/// A pi started: its pipes, and the process when there is one.
pub struct Launched {
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub child: Option<tokio::process::Child>,
}

/// How a pi is started: the installed one ([`PiBinary`]), or a test's fake.
pub trait Launch: Send + Sync {
    /// Starts pi with `args`, `env` added to its environment and `remove`
    /// taken out of it, in `cwd`.
    fn launch<'a>(
        &'a self,
        args: Vec<String>,
        env: Vec<(String, String)>,
        remove: Vec<String>,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<Launched, EngineError>>;
}

/// The installed pi: found once as an absolute path (the pi whose version
/// is checked is the pi started), its version checked, then started by
/// `sh`, which `exec`s it so the launched mark names pi's own pid, in a
/// process group of its own.
pub struct PiBinary {
    pub pi: PathBuf,
}

impl PiBinary {
    /// pi as an absolute path: as given, or found on `PATH`'s absolute
    /// entries, never from a working directory.
    pub fn resolved(&self) -> Result<PathBuf, EngineError> {
        self.resolved_on(&std::env::var("PATH").unwrap_or_default())
    }

    /// `resolved`, on `path` as `PATH`.
    pub fn resolved_on(&self, path: &str) -> Result<PathBuf, EngineError> {
        let (a, b) = (TESTED.0.0, TESTED.0.1);
        if self.pi.is_absolute() {
            return Ok(self.pi.clone());
        }
        let missing = || {
            EngineError::new(
                "pi_missing",
                format!("pi was not found on an absolute PATH entry: install pi {a}.{b}"),
            )
        };
        if self.pi.components().count() != 1 {
            return Err(missing());
        }
        let absolute: Vec<&str> = path
            .split(':')
            .filter(|d| Path::new(d).is_absolute())
            .collect();
        crate::instances::find_binary(&self.pi.to_string_lossy(), &absolute.join(":"))
            .filter(|p| p.is_absolute())
            .ok_or_else(missing)
    }

    /// The version check alone: `Err` is the one line.
    pub async fn version(&self) -> Result<(), EngineError> {
        version_of(&self.resolved()?).await
    }
}

async fn version_of(pi: &Path) -> Result<(), EngineError> {
    let mut cmd = tokio::process::Command::new(pi);
    cmd.arg("--version")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = match tokio::time::timeout(VERSION_WITHIN, cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return Err(EngineError::new(
                "pi_missing",
                format!(
                    "pi could not be started ({e}): install pi {}.{}",
                    TESTED.0.0, TESTED.0.1
                ),
            ));
        }
        Err(_) => {
            return Err(EngineError::new(
                "pi_version",
                format!(
                    "pi did not say its version within {} s",
                    VERSION_WITHIN.as_secs()
                ),
            ));
        }
    };
    check_version(&version_said(&out.stdout, &out.stderr))
        .map_err(|line| EngineError::new("pi_version", line))
}

impl Launch for PiBinary {
    fn launch<'a>(
        &'a self,
        args: Vec<String>,
        env: Vec<(String, String)>,
        remove: Vec<String>,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<Launched, EngineError>> {
        Box::pin(async move {
            let pi = self.resolved()?;
            version_of(&pi).await?;
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(format!(
                    "{}=$$ exec \"$0\" \"$@\"",
                    crate::launch::PI_LAUNCHED
                ))
                .arg(&pi)
                .args(&args);
            for k in &remove {
                cmd.env_remove(k);
            }
            cmd.envs(env)
                .current_dir(cwd)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            #[cfg(unix)]
            cmd.process_group(0);
            let mut child = cmd.spawn().map_err(|e| {
                EngineError::new("pi_missing", format!("pi could not be started: {e}"))
            })?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| EngineError::new("pi_pipes", "pi's stdin could not be opened"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| EngineError::new("pi_pipes", "pi's stdout could not be opened"))?;
            Ok(Launched {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                child: Some(child),
            })
        })
    }
}

/// One running pi, kept between turns.
struct Proc {
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    lines: Lines<BufReader<Box<dyn AsyncRead + Send + Unpin>>>,
    /// Records read while waiting on an answer, for the turn to take.
    held: VecDeque<Value>,
    gate: Arc<GateSocket>,
    child: Option<tokio::process::Child>,
    next: u64,
    /// pi's session file: the backend session, what a resume opens.
    session: Option<String>,
    /// The account it runs on.
    account: String,
    /// Whether it runs sandboxed: a turn that needs the sandbox never runs
    /// on a pi started without it.
    sandboxed: bool,
    /// Let go of after this turn: a stop that did not land.
    spent: bool,
}

impl Drop for Proc {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self
            .child
            .as_ref()
            .and_then(|c| c.id())
            .and_then(|p| i32::try_from(p).ok())
        {
            kill_tree(pid);
        }
    }
}

/// Kills `pid`'s process group (pi's own, `process_group(0)`) and the group
/// of each process under it: pi 1.10 runs each command in a session and
/// group of its own, which a signal to pi's group alone does not reach, and
/// a SIGKILL gives pi no chance to end them itself. Never gruntas's own
/// group.
#[cfg(unix)]
pub fn kill_tree(pid: i32) {
    // SAFETY: getpgrp has no preconditions.
    let ours = unsafe { libc::getpgrp() };
    let mut groups: Vec<i32> = descendants(pid)
        .into_iter()
        .map(|(_, pgrp)| pgrp)
        .filter(|g| *g > 1 && *g != ours && *g != pid)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    // SAFETY: signals to process groups under the pi this engine started,
    // and to pi's own group, which this engine made.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
        for g in groups {
            libc::kill(-g, libc::SIGKILL);
        }
    }
}

/// Every process under `pid`, as `/proc` holds them now: each one's pid
/// and process group. Empty where there is no `/proc`.
#[cfg(unix)]
fn descendants(pid: i32) -> Vec<(i32, i32)> {
    // (pid, parent, group), from `/proc/<pid>/stat`: after the command's
    // `)`, the state, the parent, the group.
    let procs: Vec<(i32, i32, i32)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let mut f = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().skip(1);
            Some((p, f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect();
    let mut out: Vec<(i32, i32)> = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        for &(p, pp, g) in &procs {
            if pp == parent && !out.iter().any(|(o, _)| *o == p) {
                out.push((p, g));
                parents.push(p);
            }
        }
    }
    out
}

impl Proc {
    async fn send(&mut self, mut v: Value) -> Result<String, EngineError> {
        self.next += 1;
        let id = format!("g{}", self.next);
        v["id"] = Value::from(id.clone());
        let line = format!("{v}\n");
        self.stdin.write_all(line.as_bytes()).await.map_err(gone)?;
        self.stdin.flush().await.map_err(gone)?;
        Ok(id)
    }

    async fn read(&mut self) -> Result<Value, EngineError> {
        if let Some(v) = self.held.pop_front() {
            return Ok(v);
        }
        loop {
            let Some(line) = self.lines.next_line().await.map_err(gone)? else {
                return Err(EngineError::new(
                    "pi_exited",
                    "pi exited. Its session is kept: send the message again to resume it",
                ));
            };
            if let Ok(v) = serde_json::from_str::<Value>(line.trim_end_matches('\r')) {
                return Ok(v);
            }
        }
    }

    /// Sends `v` and waits for its answer, keeping what came between.
    async fn ask(&mut self, v: Value) -> Result<Value, EngineError> {
        let id = self.send(v).await?;
        let mut between = Vec::new();
        let answer = tokio::time::timeout(ANSWER_WITHIN, async {
            loop {
                let r =
                    self.lines.next_line().await.map_err(gone)?.ok_or_else(|| {
                        EngineError::new("pi_exited", "pi exited before it answered")
                    })?;
                let Ok(r) = serde_json::from_str::<Value>(r.trim_end_matches('\r')) else {
                    continue;
                };
                if r["type"] == "response" && r["id"] == id.as_str() {
                    return Ok::<Value, EngineError>(r);
                }
                between.push(r);
            }
        })
        .await
        .map_err(|_| {
            EngineError::new(
                "pi_unanswered",
                format!("pi did not answer within {} s", ANSWER_WITHIN.as_secs()),
            )
        })??;
        self.held.extend(between);
        if answer["success"] != true {
            return Err(EngineError::new(
                "pi_refused",
                format!(
                    "pi refused {}: {}",
                    answer["command"].as_str().unwrap_or("a command"),
                    answer["error"].as_str().unwrap_or("no reason given")
                ),
            ));
        }
        Ok(answer)
    }
}

fn gone(e: std::io::Error) -> EngineError {
    EngineError::new(
        "pi_exited",
        format!(
            "pi's pipes closed ({e}). Its session is kept: send the message again to resume it"
        ),
    )
}

fn unsupported(why: impl std::fmt::Display) -> EngineError {
    EngineError::new("fence_unsupported", why.to_string())
}

/// The pi engine: one session's pi.
pub struct PiEngine {
    cfg: PiConfig,
    launch: Arc<dyn Launch>,
    proc: tokio::sync::Mutex<Option<Proc>>,
    /// The session file this engine's pi last had: what a pi started again
    /// (on another account, or after one was let go of) opens.
    session: std::sync::Mutex<Option<String>>,
}

impl PiEngine {
    pub fn new(cfg: PiConfig, launch: Arc<dyn Launch>) -> PiEngine {
        PiEngine {
            cfg,
            launch,
            proc: tokio::sync::Mutex::new(None),
            session: std::sync::Mutex::new(None),
        }
    }

    /// The sandbox's command line for this turn (`bwrap <args>`, the
    /// command after it), when the turn runs in one; refused where it must
    /// and cannot.
    pub fn sandbox(&self, ctx: &TurnContext) -> Result<Option<Vec<String>>, EngineError> {
        Ok(self.sandbox_plan(ctx)?.map(|(line, _)| line))
    }

    /// `sandbox`, with the plan the line is laid out from.
    fn sandbox_plan(
        &self,
        ctx: &TurnContext,
    ) -> Result<Option<(Vec<String>, crate::sandbox::Plan)>, EngineError> {
        if ctx.foreign {
            return Err(unsupported(
                "this is a teammate's session, which gruntas holds on Claude Code and Codex only, not on pi",
            ));
        }
        if ctx.fence.is_none() && !self.cfg.setup.chat_started() {
            return Ok(None);
        }
        let bwrap = (self.cfg.enforcer)().map_err(|why| {
            unsupported(format!(
                "this session runs only in a sandbox, and pi has none of its own: {why}"
            ))
        })?;
        let c = &self.cfg.confine;
        // A sandbox that hides neither the person's home nor the gruntas
        // home hides nothing the contract needs it to.
        let Some(home) = c.home.as_deref() else {
            return Err(unsupported(
                "this session runs only in a sandbox, and gruntas was not told the person's home to hide from it",
            ));
        };
        if c.secrets.is_empty() {
            return Err(unsupported(
                "this session runs only in a sandbox, and gruntas was not told the gruntas home to hide from it",
            ));
        }
        // The daemon's runtime directory, where a gate socket may be, too.
        let mut secrets = c.secrets.clone();
        secrets.push(self.cfg.runtime.clone());
        for h in ctx.fence.iter().flat_map(|f| &f.hidden) {
            if !secrets.contains(h) {
                secrets.push(h.clone());
            }
        }
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if secrets
            .iter()
            .any(|s| canon(&ctx.cwd).starts_with(canon(s)))
        {
            return Err(unsupported(format!(
                "this session's folder, {}, is inside what its sandbox hides",
                ctx.cwd.display()
            )));
        }
        use crate::sandbox::{By, Plan, Profile as Reach, Sandbox};
        // pi's own project directory: what loads in pi's process, outside
        // the sandbox, when pi next starts.
        let mut protected = c.protected.clone();
        protected.push(ctx.cwd.join(".pi"));
        let plan = Plan::new(
            Sandbox {
                profile: Reach::Workspace,
                by: By::Bubblewrap,
            },
            &ctx.cwd,
            &[],
            &c.read_dirs,
            &protected,
            &secrets,
            Some(home),
        );
        if let Some(why) = &plan.refused {
            return Err(unsupported(format!(
                "this session's sandbox cannot be made: {why}"
            )));
        }
        // The session's directory holds the sandbox's own line and
        // extension: a command that could write it would choose its own.
        let session_dir = canon(&ctx.session_dir);
        if plan.writable.iter().any(|w| session_dir.starts_with(w)) && !plan.hides(&session_dir) {
            return Err(unsupported(format!(
                "this session's directory, {}, is inside what its sandbox may write",
                ctx.session_dir.display()
            )));
        }
        let mut line = vec![bwrap.display().to_string()];
        line.extend(plan.bwrap_args());
        for (k, v) in &ctx.env {
            line.extend(["--setenv".into(), k.clone(), v.clone()]);
        }
        Ok(Some((line, plan)))
    }

    /// Starts this session's pi on `account`, resuming `resume`, and waits
    /// for its gate's proof: no proof, no pi.
    async fn start(
        &self,
        ctx: &TurnContext,
        account: &str,
        resume: Option<String>,
        sandboxed: bool,
    ) -> Result<Proc, EngineError> {
        let sessions = ctx.session_dir.join("pi");
        std::fs::create_dir_all(&sessions).map_err(|e| {
            EngineError::new(
                "pi_session_dir",
                format!("{} could not be made: {e}", sessions.display()),
            )
        })?;
        // Only a session file of this session's own.
        let within = sessions.canonicalize().unwrap_or_else(|_| sessions.clone());
        let resume = resume.filter(|f| {
            Path::new(f).is_file()
                && Path::new(f)
                    .canonicalize()
                    .is_ok_and(|c| c.starts_with(&within))
        });
        let gate = match GateSocket::bind(&self.cfg.gates, &ctx.session_id, self.cfg.check.clone())
        {
            Ok(g) => g,
            // A gruntas home too deep for a socket's path: the daemon's own
            // runtime directory, still a 0700 directory of its own.
            Err(e) if gate::too_long(&e) => GateSocket::bind(
                &self.cfg.runtime.join("pi"),
                &ctx.session_id,
                self.cfg.check.clone(),
            )
            .map_err(|e| {
                EngineError::new(
                    "pi_gate",
                    format!("pi's gate socket could not be made: {e}"),
                )
            })?,
            Err(e) => {
                return Err(EngineError::new(
                    "pi_gate",
                    format!("pi's gate socket could not be made: {e}"),
                ));
            }
        };
        let model = ctx.model.model.as_str();
        let mut env: Vec<(String, String)> = ctx.env.clone();
        env.push((crate::launch::PI_ACCOUNT.into(), account.to_string()));
        env.push((
            pi_gate::SOCKET_ENV.into(),
            gate.path().display().to_string(),
        ));
        env.push((pi_gate::NONCE_ENV.into(), gate.nonce().to_string()));
        let ext = sessions.join("gruntas-sandbox.js");
        if sandboxed {
            write_private(&ext, SANDBOX_EXTENSION.as_bytes()).map_err(|e| {
                unsupported(format!("the sandbox's extension could not be written: {e}"))
            })?;
            env.push((
                SANDBOX_ENV.into(),
                sessions.join("sandbox.json").display().to_string(),
            ));
        }
        // Nothing of gruntas's own reaches pi but what is set above and the
        // gruntas home the account is found in.
        let set: Vec<String> = env.iter().map(|(k, _)| k.clone()).collect();
        let remove: Vec<String> = std::env::vars_os()
            .map(|(k, _)| k.to_string_lossy().to_string())
            .filter(|k| k.starts_with("GRUNTAS_") && k != "GRUNTAS_HOME" && !set.contains(k))
            .collect();
        let launched = self
            .launch
            .launch(
                args(
                    &self.cfg.setup,
                    model,
                    &self.cfg.extension,
                    &sessions,
                    resume.as_deref(),
                    sandboxed.then_some(ext.as_path()),
                ),
                env,
                remove,
                &ctx.cwd,
            )
            .await?;
        let gate = Arc::new(gate);
        let mut p = Proc {
            stdin: launched.stdin,
            lines: BufReader::new(launched.stdout).lines(),
            held: VecDeque::new(),
            gate: gate.clone(),
            child: launched.child,
            next: 0,
            session: None,
            account: account.to_string(),
            sandboxed,
            spent: false,
        };
        // No proof, no prompt (D10). pi exiting first is no proof either.
        let proven = tokio::select! {
            ok = tokio::time::timeout(self.cfg.proof_within, gate.proven()) => ok.unwrap_or(false),
            _ = exited(&mut p) => false,
        };
        if !proven {
            return Err(EngineError::new(
                "pi_gate_unproven",
                "pi's gruntas gate did not prove itself loaded, so nothing was sent to pi: run gruntas pi extension",
            ));
        }
        let state = p.ask(json!({"type": "get_state"})).await?;
        p.session = state["data"]["sessionFile"].as_str().map(String::from);
        Ok(p)
    }

    async fn turn(
        &self,
        p: &mut Proc,
        ctx: &mut TurnContext,
        events: &Events,
    ) -> Result<TurnEnd, EngineError> {
        let gate = p.gate.clone();
        let _ = events
            .send(EngineEvent::Context {
                system: SYSTEM_NOTE.into(),
                tools: Vec::new(),
            })
            .await;
        if let Some(file) = &p.session {
            let _ = events
                .send(EngineEvent::BackendSession {
                    backend: BACKEND.into(),
                    session_id: file.clone(),
                    transcript: Some(file.clone()),
                    billing: None,
                })
                .await;
        }
        let prompt = match ctx.history.last().map(|h| &h.item) {
            Some(Item::UserText { text, .. }) => text.clone(),
            _ => {
                return Err(EngineError::new(
                    "empty_prompt",
                    "a pi turn needs the prompt as its last item",
                ));
            }
        };
        let first = p
            .send(json!({"type": "prompt", "message": as_text(&prompt)}))
            .await?;
        let mut run = Run {
            t: stream::Translate::new(&ctx.turn_id),
            prompts: HashSet::from([first]),
            run_coming: false,
            running: false,
            echoes_to_skip: 1,
            sent: VecDeque::new(),
            stop: Stop::No,
            last: None,
        };
        let mut stop_by: Option<tokio::time::Instant> = None;
        loop {
            let r = tokio::select! {
                r = p.read() => r?,
                _ = crate::engine::cancelled(&mut ctx.cancel), if run.stop == Stop::No => {
                    // A stop: what pi holds queued first, then the run.
                    run.stop = Stop::Clearing(p.send(json!({"type": "clear_queue"})).await?);
                    stop_by = Some(tokio::time::Instant::now() + self.cfg.stop_within);
                    continue;
                }
                _ = tokio::time::sleep_until(stop_by.unwrap_or_else(tokio::time::Instant::now)), if stop_by.is_some() => {
                    // A pi that does not stop is let go of: its session
                    // file is kept, and what it had not delivered goes back.
                    ctx.steers.put_back(run.sent.drain(..).map(|(_, s)| s).collect());
                    p.spent = true;
                    return Ok(TurnEnd::Interrupted);
                }
                _ = ctx.steers.arrived(), if run.stop == Stop::No => {
                    for s in ctx.steers.take() {
                        let id = p.send(json!({"type": "steer", "message": as_text(&s.framed())})).await?;
                        run.sent.push_back((id, s));
                    }
                    continue;
                }
                _ = gate.lost() => {
                    return Err(EngineError::new("pi_gate_lost", "pi's gruntas gate let go of gruntas mid-turn, so pi was stopped. Its session is kept"));
                }
            };
            if let Some(end) = run.on(&r, p, ctx, events).await? {
                return Ok(end);
            }
        }
    }
}

/// Writes `bytes` to `path` as the person's alone, replacing what was
/// there in one step.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    std::io::Write::write_all(&mut o.open(&tmp)?, bytes)?;
    std::fs::rename(&tmp, path)
}

/// One turn under way.
struct Run {
    t: stream::Translate,
    /// Prompts sent and not yet answered.
    prompts: HashSet<String>,
    /// A prompt pi took to run (not one an input handler of the person's
    /// handled): an `agent_settled` is coming.
    run_coming: bool,
    /// pi is running (`agent_start` without its `agent_settled`).
    running: bool,
    /// The prompt's own user message is the history's; each later one is a
    /// steer taken, oldest first.
    echoes_to_skip: usize,
    /// Steers sent to pi and not yet taken, oldest first, by the id of the
    /// command that sent each.
    sent: VecDeque<(String, Steer)>,
    stop: Stop,
    /// How the last assistant message ended.
    last: Option<stream::Ended>,
}

impl Run {
    /// One of pi's records: the turn's end, when it ended.
    async fn on(
        &mut self,
        r: &Value,
        p: &mut Proc,
        ctx: &mut TurnContext,
        events: &Events,
    ) -> Result<Option<TurnEnd>, EngineError> {
        match r["type"].as_str() {
            Some("response") => self.response(r, p, ctx, events).await,
            Some("agent_start") => {
                self.running = true;
                Ok(None)
            }
            Some("message_end") if r["message"]["role"] == "user" => {
                if self.echoes_to_skip > 0 {
                    self.echoes_to_skip -= 1;
                } else if let Some((_, s)) = self.sent.pop_front() {
                    for ev in self.t.user(s.item()) {
                        let _ = events.send(ev).await;
                    }
                }
                Ok(None)
            }
            Some("extension_ui_request") => {
                // No person answers pi's dialogs headless: each is
                // cancelled. The gate asks on its own socket.
                if matches!(
                    r["method"].as_str(),
                    Some("select" | "confirm" | "input" | "editor")
                ) {
                    let cancelled =
                        json!({"type": "extension_ui_response", "id": r["id"], "cancelled": true});
                    p.stdin
                        .write_all(format!("{cancelled}\n").as_bytes())
                        .await
                        .map_err(gone)?;
                }
                Ok(None)
            }
            Some("agent_settled") => {
                self.running = false;
                self.run_coming = false;
                self.settled(r, p, ctx).await
            }
            _ => {
                let (evs, ended) = self.t.record(r);
                for ev in evs {
                    let _ = events.send(ev).await;
                }
                if ended.is_some() {
                    self.last = ended;
                }
                Ok(None)
            }
        }
    }

    async fn response(
        &mut self,
        r: &Value,
        p: &mut Proc,
        ctx: &mut TurnContext,
        events: &Events,
    ) -> Result<Option<TurnEnd>, EngineError> {
        let id = r["id"].as_str().unwrap_or_default().to_string();
        if self.prompts.remove(&id) {
            if r["success"] != true {
                ctx.steers
                    .put_back(self.sent.drain(..).map(|(_, s)| s).collect());
                return Err(EngineError::new(
                    "pi_refused",
                    format!(
                        "pi refused the prompt: {}",
                        r["error"].as_str().unwrap_or("no reason given")
                    ),
                ));
            }
            if r["data"]["disposition"] != "handled" {
                self.run_coming = true;
                return Ok(None);
            }
            // Taken by an input handler of the person's: delivered, and no
            // run follows for it, and it is the transcript's as a steer pi
            // took is. When nothing else is coming, pi is idle.
            if let Some((_, s)) = self
                .sent
                .iter()
                .position(|(sid, _)| *sid == id)
                .and_then(|i| self.sent.remove(i))
            {
                for ev in self.t.user(s.item()) {
                    let _ = events.send(ev).await;
                }
            }
            if self.prompts.is_empty() && !self.run_coming && !self.running {
                return self.idle(p, ctx).await;
            }
        } else if matches!(&self.stop, Stop::Clearing(c) if *c == id) {
            // What pi had queued and not delivered goes back.
            ctx.steers
                .put_back(self.sent.drain(..).map(|(_, s)| s).collect());
            self.stop = Stop::Aborting(p.send(json!({"type": "abort"})).await?);
        } else if r["success"] == false && self.sent.iter().any(|(sid, _)| *sid == id) {
            ctx.steers
                .put_back(self.sent.drain(..).map(|(_, s)| s).collect());
            return Err(EngineError::new(
                "pi_refused",
                format!(
                    "pi refused a message: {}",
                    r["error"].as_str().unwrap_or("no reason given")
                ),
            ));
        }
        Ok(None)
    }

    async fn settled(
        &mut self,
        r: &Value,
        p: &mut Proc,
        ctx: &mut TurnContext,
    ) -> Result<Option<TurnEnd>, EngineError> {
        if self.stop != Stop::No || r["aborted"] == true {
            // pi clears what it held itself: it goes back to the host.
            ctx.steers
                .put_back(self.sent.drain(..).map(|(_, s)| s).collect());
            return Ok(Some(TurnEnd::Interrupted));
        }
        self.idle(p, ctx).await
    }

    /// pi is idle: steering that came as it settled starts it again, else
    /// the turn ends as its last message did.
    async fn idle(
        &mut self,
        p: &mut Proc,
        ctx: &mut TurnContext,
    ) -> Result<Option<TurnEnd>, EngineError> {
        // A steer sent as pi settled sits in pi's queue, which an idle pi
        // does not run (pi 1.10 queues an idle `steer`): taken back from
        // it, and sent again below with any that came since.
        if !self.sent.is_empty() {
            p.send(json!({"type": "clear_queue"})).await?;
            ctx.steers
                .put_back(self.sent.drain(..).map(|(_, s)| s).collect());
        }
        if !ctx.steers.close_if_empty() {
            for (i, s) in ctx.steers.take().into_iter().enumerate() {
                let mut cmd = json!({"type": "prompt", "message": as_text(&s.framed())});
                if i > 0 {
                    cmd["streamingBehavior"] = "steer".into();
                }
                let id = p.send(cmd).await?;
                self.prompts.insert(id.clone());
                self.sent.push_back((id, s));
            }
            return Ok(None);
        }
        match &self.last {
            Some(stream::Ended { stop_reason, error }) if stop_reason == "error" => {
                Err(model_failed(
                    error.as_deref().unwrap_or("no reason given"),
                    &ctx.model.instance,
                ))
            }
            _ => Ok(Some(TurnEnd::Completed)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stop {
    No,
    Clearing(String),
    Aborting(String),
}

/// Resolves when pi's stdout ends: it exited. Reads (and drops) nothing a
/// proven pi would say first: pi says nothing before a command.
async fn exited(p: &mut Proc) {
    loop {
        match p.lines.next_line().await {
            Ok(Some(line)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    p.held.push_back(v);
                }
            }
            _ => return,
        }
    }
}

impl Engine for PiEngine {
    fn provider(&self) -> &str {
        "anthropic"
    }

    fn wire_api(&self) -> WireApi {
        WireApi::ClaudeCode
    }

    fn run_turn<'a>(
        &'a self,
        mut ctx: TurnContext,
        events: Events,
    ) -> BoxFuture<'a, Result<TurnEnd, EngineError>> {
        Box::pin(async move {
            // Refused before any pi runs: a fence or a chat start this
            // machine cannot sandbox.
            let planned = self.sandbox_plan(&ctx)?;
            // The fenced directories that are not there yet (`.git`,
            // `.claude`, `.pi`...): what the turn's commands leave of them
            // is removed when the turn ends (dropped), before any git, agent
            // or pi starts there outside the sandbox.
            let _unfenced = planned
                .as_ref()
                .map(|(_, plan)| crate::sandbox::Unfenced::before(plan));
            let line = planned.map(|(line, _)| line);
            let account = ctx.model.instance.clone();
            let mut slot = self.proc.lock().await;
            // A pi whose gate is no longer proven runs no turn, nor one on
            // another account (the host rolled the session over), nor one
            // started without the sandbox this turn needs: let go of, and a
            // fresh one, on the same session file, proves itself again.
            if slot.as_ref().is_some_and(|p| {
                !p.gate.runs_turn()
                    || p.spent
                    || p.account != account
                    || p.sandboxed != line.is_some()
            }) {
                *slot = None;
            }
            // The session file this engine's pi last had is the freshest
            // (the host keeps one for each account); after a restart, the
            // host's.
            let resume = self
                .session
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .or_else(|| ctx.backend_session.clone());
            if let Some(line) = &line {
                // The sandbox as the workspace is now: written before pi
                // can run a command this turn.
                let file = ctx.session_dir.join("pi").join("sandbox.json");
                std::fs::create_dir_all(ctx.session_dir.join("pi"))
                    .map_err(|e| unsupported(format!("the sandbox could not be set: {e}")))?;
                write_private(
                    &file,
                    serde_json::to_string(line).unwrap_or_default().as_bytes(),
                )
                .map_err(|e| unsupported(format!("the sandbox could not be set: {e}")))?;
            }
            if slot.is_none() {
                let p = self.start(&ctx, &account, resume, line.is_some()).await?;
                if p.session.is_some() {
                    *self.session.lock().unwrap_or_else(|e| e.into_inner()) = p.session.clone();
                }
                *slot = Some(p);
            }
            let p = slot.as_mut().expect("started above");
            let r = self.turn(p, &mut ctx, &events).await;
            if r.is_err() || p.spent {
                // pi gone, its gate lost, a stop it did not take, or a turn
                // it could not run: the next turn starts a fresh pi on the
                // same session file.
                *slot = None;
            }
            r
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(mut p) = self.proc.lock().await.take() {
                // An orderly end: stdin closed, as pi's RPC asks.
                let _ = p.stdin.shutdown().await;
                if let Some(c) = p.child.as_mut() {
                    let _ = tokio::time::timeout(Duration::from_secs(5), c.wait()).await;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(profile: Profile, trusted: bool) -> Setup {
        Setup {
            profile,
            started_by: StartedBy::Terminal,
            trusted,
        }
    }

    /// D9: a project's extensions load only in a trusted clone, and never
    /// in a session started from a chat, by its profile or by who started
    /// it.
    #[test]
    fn project_extensions_load_only_in_a_trusted_clone_and_never_from_a_chat() {
        let a = |s: Setup| {
            args(
                &s,
                "m",
                Path::new("/c/gruntas.js"),
                Path::new("/s/pi"),
                None,
                None,
            )
        };
        assert!(a(setup(Profile::Safe, true)).contains(&"--approve".to_string()));
        assert!(a(setup(Profile::SafeAllow, true)).contains(&"--approve".to_string()));
        let chat_by = |started_by| Setup {
            profile: Profile::Safe,
            started_by,
            trusted: true,
        };
        for s in [
            setup(Profile::Safe, false),
            setup(Profile::Chat, true),
            setup(Profile::Chat, false),
            setup(Profile::Unknown, true),
            chat_by(StartedBy::Chat),
            chat_by(StartedBy::Unknown),
        ] {
            let v = a(s);
            assert!(
                v.contains(&"--no-approve".to_string()) && !v.contains(&"--approve".to_string()),
                "{s:?}: {v:?}"
            );
        }
        assert!(a(chat_by(StartedBy::Agent)).contains(&"--approve".to_string()));
        // Sandboxed, a trusted clone's project resources do not load either:
        // its commands could have written them.
        let v = args(
            &setup(Profile::Safe, true),
            "m",
            Path::new("/c/gruntas.js"),
            Path::new("/s/pi"),
            None,
            Some(Path::new("/s/pi/gruntas-sandbox.js")),
        );
        assert!(
            v.contains(&"--no-approve".to_string()) && !v.contains(&"--approve".to_string()),
            "{v:?}"
        );
    }

    /// pi on `PATH`: only an absolute entry is searched, and only a bare
    /// name is looked for there.
    #[cfg(unix)]
    #[test]
    fn pi_is_found_on_an_absolute_path_entry_only() {
        let dir = std::env::temp_dir().join(format!("gpi-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("abs")).unwrap();
        let pi = dir.join("abs/pi");
        std::fs::write(&pi, "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&pi, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bare = PiBinary {
            pi: PathBuf::from("pi"),
        };
        assert_eq!(
            bare.resolved_on(&format!("rel:bin:{}", dir.join("abs").display()))
                .unwrap(),
            pi
        );
        assert_eq!(
            bare.resolved_on("rel:bin:.").unwrap_err().code,
            "pi_missing",
            "a relative entry is never searched"
        );
        for relative in ["./pi", "bin/pi"] {
            assert_eq!(
                PiBinary {
                    pi: PathBuf::from(relative)
                }
                .resolved_on(&dir.join("abs").display().to_string())
                .unwrap_err()
                .code,
                "pi_missing",
                "{relative}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Letting go of pi kills what its commands started, in groups and
    /// sessions of their own, as pi 1.10 runs them.
    #[cfg(target_os = "linux")]
    #[test]
    fn letting_go_kills_the_groups_under_pi() {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        let mut sh = std::process::Command::new("/bin/sh")
            .args(["-c", "setsid -w sleep 300 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let mut first = String::new();
        std::io::BufReader::new(sh.stdout.take().unwrap())
            .read_line(&mut first)
            .unwrap();
        let pid = i32::try_from(sh.id()).unwrap();
        // The command's own tree, in a session of its own.
        let mut under = Vec::new();
        for _ in 0..500 {
            under = descendants(pid);
            if under.iter().any(|(_, g)| *g != pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let own: Vec<i32> = under
            .iter()
            .filter(|(_, g)| *g != pid)
            .map(|(p, _)| *p)
            .collect();
        assert!(
            !own.is_empty(),
            "a command in a group of its own: {under:?}"
        );
        kill_tree(pid);
        let _ = sh.wait();
        let alive = |p: i32| {
            std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| {
                s.rsplit(')')
                    .next()
                    .and_then(|r| r.split_whitespace().next())
                    != Some("Z")
            })
        };
        for _ in 0..500 {
            if !own.iter().any(|p| alive(*p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("what pi's command started outlived it: {own:?}");
    }

    /// The person's setup loads: nothing of pi's is turned off; the
    /// model is on the gruntas provider; gruntas's extension is last.
    #[test]
    fn the_persons_setup_loads_and_the_model_is_on_the_gruntas_provider() {
        let v = args(
            &setup(Profile::Safe, true),
            "claude-opus-5-5",
            Path::new("/c/gruntas.js"),
            Path::new("/s/pi"),
            Some("/s/pi/x.jsonl"),
            None,
        );
        for off in [
            "--no-session",
            "--no-extensions",
            "--no-skills",
            "--no-context-files",
            "--agent-dir",
            "--no-prompt-templates",
            "--offline",
            "--no-builtin-tools",
            "--tools",
        ] {
            assert!(!v.iter().any(|x| x == off), "{off}: {v:?}");
        }
        let pair = |k: &str| v.iter().position(|x| x == k).map(|i| v[i + 1].as_str());
        assert_eq!(pair("--mode"), Some("rpc"));
        assert_eq!(pair("--model"), Some("gruntas/claude-opus-5-5"));
        assert_eq!(pair("--session-dir"), Some("/s/pi"));
        assert_eq!(pair("--session"), Some("/s/pi/x.jsonl"));
        assert_eq!(pair("-e"), Some("/c/gruntas.js"));
    }

    /// Sandboxed, the model gets the sandbox's `bash` alone: no built-in
    /// tool (so none runs outside it, even if its extension did not load),
    /// no other, no MCP; gruntas's extension still last.
    #[test]
    fn a_sandboxed_pi_has_the_sandboxes_bash_alone() {
        let v = args(
            &setup(Profile::Chat, true),
            "m",
            Path::new("/c/gruntas.js"),
            Path::new("/s/pi"),
            None,
            Some(Path::new("/s/pi/gruntas-sandbox.js")),
        );
        let at = |k: &str| v.iter().position(|x| x == k).unwrap();
        assert_eq!(v[at("--tools") + 1], SANDBOX_TOOL);
        assert!(
            v.contains(&"--no-builtin-tools".to_string()) && v.contains(&"--no-mcp".to_string())
        );
        let es: Vec<&str> = v
            .iter()
            .enumerate()
            .filter(|(_, x)| *x == "-e")
            .map(|(i, _)| v[i + 1].as_str())
            .collect();
        assert_eq!(es, ["/s/pi/gruntas-sandbox.js", "/c/gruntas.js"]);
    }

    /// A sentence starting with `/` is sent as text.
    #[test]
    fn a_slash_sentence_is_sent_as_text() {
        assert_eq!(as_text("/review src"), " /review src");
        assert!(!as_text("/skill:x").starts_with('/'));
        assert_eq!(as_text("fix /etc/hosts"), "fix /etc/hosts");
    }

    /// Outside the tested range, one line.
    #[test]
    fn a_version_outside_the_range_is_refused_with_one_line() {
        assert!(check_version("1.10.0").is_ok());
        assert!(check_version("pi 1.10.7").is_ok());
        for v in ["1.9.9", "1.11.0", "2.0.0", "0.1.0", "", "nonsense"] {
            let line = check_version(v).unwrap_err();
            assert_eq!(line.lines().count(), 1, "{line}");
            assert!(line.contains("install pi 1.10"), "{line}");
        }
        assert_eq!(
            check_version("1.11.0").unwrap_err(),
            "pi 1.11.0 is not a version gruntas runs (1.10.0 up to 1.11): install pi 1.10"
        );
    }

    /// The version is stdout's: a warning on stderr does not refuse a pi
    /// in range; stderr counts only when stdout said nothing.
    #[test]
    fn the_version_is_read_from_stdout() {
        let said = version_said(b"1.10.0\n", b"(node:1) ExperimentalWarning: something\n");
        assert!(check_version(&said).is_ok(), "{said}");
        assert_eq!(version_said(b"", b"1.10.2\n"), "1.10.2");
    }

    /// A limit pi's model hit is one the host's rollover answers; any other
    /// failure is not.
    #[test]
    fn a_limit_is_reported_as_one() {
        let e = model_failed("Claude AI usage limit reached|1766150000", "claude:work");
        assert!(e.limited(), "{e:?}");
        assert_eq!(
            (e.code.as_str(), e.status, e.resets_at_ms),
            ("usage_limit", 429, Some(1_766_150_000_000))
        );
        for said in [
            "429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}",
            "Rate limit exceeded",
            "You've hit your limit · resets 3pm",
        ] {
            assert!(model_failed(said, "claude:work").limited(), "{said}");
        }
        for said in [
            "429 Too Many Requests",
            "API error (status 429): slow down",
            "HTTP 429",
        ] {
            assert!(model_failed(said, "claude:work").limited(), "{said}");
        }
        for said in [
            "connection reset",
            "error at line 14290",
            "error at line 429",
            "context limit reached",
            "prompt is too long: context limit reached",
            "4290 tokens",
            "overloaded",
        ] {
            let e = model_failed(said, "claude:work");
            assert!(!e.limited() && e.code == "pi_error", "{said}: {e:?}");
        }
    }
}
