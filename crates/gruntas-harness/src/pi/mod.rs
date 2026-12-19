//! The pi engine (Direction D9, D10): a started session on pi, headless.
//! One `pi --mode rpc` per session, kept between turns, on `--model
//! gruntas/<model>` and the chosen account, its turns reported as
//! `EngineEvent`s (`stream`).
//!
//! ```text
//! pi --mode rpc --session-dir <the session's dir>/pi [--session <file>]
//!    --approve | --no-approve  -e <carried gruntas.js> --model gruntas/<model>
//!    (GRUNTAS_PI_ACCOUNT=<account>, GRUNTAS_PI_LAUNCHED=<pi's pid>,
//!     GRUNTAS_PI_GATE_SOCKET=<socket>, GRUNTAS_PI_GATE_NONCE=<nonce>)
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
//! - **A project's extensions** (and every other resource pi's project
//!   trust guards: `.pi/` settings, MCP servers, skills, prompts) load only
//!   in a clone this machine trusts, and never in a session started from a
//!   chat ([`Setup::project_extensions`]): `--approve`, else `--no-approve`,
//!   which pi applies before any extension or saved decision.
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
//!   the steers pi had not delivered go back to the host's queue.
//! - **Resume.** pi keeps its session under the gruntas session's own
//!   directory (`--session-dir`), and the engine reports the file as the
//!   backend session: after a daemon restart, the next turn's pi opens it
//!   (`--session`).
//! - **Tested versions** ([`TESTED`]): any other pi is refused with one line.

pub mod gate;
pub mod stream;

use crate::engine::{BoxFuture, Engine, EngineError, EngineEvent, Events, Steer, TurnContext, TurnEnd};
use crate::protocol::{Item, WireApi};
use gate::GateSocket;
use gruntas_client::direction::pi_gate::{self, PermissionCheck};
use gruntas_client::direction::Profile;
use serde_json::{json, Value};
use std::collections::VecDeque;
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
pub const SYSTEM_NOTE: &str = "(pi's own system prompt and tools: gruntas sends none and does not see them)";

/// How long pi has to prove its gate loaded, by default.
pub const PROOF_WITHIN: Duration = Duration::from_secs(60);

/// How long `pi --version` may take.
const VERSION_WITHIN: Duration = Duration::from_secs(30);

/// How long pi has to answer a command the engine waits on between turns.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// What a session's pi loads (D9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// The profile the session started under (`HeldSession::profile`).
    pub profile: Profile,
    /// This machine trusts the clone the session's worktree is of.
    pub trusted: bool,
}

impl Setup {
    /// Whether the project's own extensions load: in a trusted clone, and
    /// never in a session started from a chat (an unknown profile is one).
    pub fn project_extensions(&self) -> bool {
        self.trusted && self.profile.or_narrowest() != Profile::Chat
    }
}

/// A session's pi.
#[derive(Clone)]
pub struct PiConfig {
    /// The Claude Code account the gruntas provider runs on.
    pub account: String,
    pub setup: Setup,
    /// The carried gruntas extension (`gruntas pi extension`): the gruntas
    /// provider, and the gate.
    pub extension: PathBuf,
    /// Where each pi's gate socket is made: under the gruntas home.
    pub gates: PathBuf,
    /// The daemon's permission check, for every call the gate asks about.
    pub check: Arc<dyn PermissionCheck>,
    pub proof_within: Duration,
}

/// pi's argument list (all after `pi`): `model` on the gruntas provider,
/// its sessions kept in `sessions`, resuming `resume` (a session file) when
/// there is one.
pub fn args(setup: &Setup, model: &str, extension: &Path, sessions: &Path, resume: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec!["--mode".into(), "rpc".into(), "--session-dir".into(), sessions.display().to_string()];
    if let Some(file) = resume {
        a.extend(["--session".into(), file.to_string()]);
    }
    a.push(if setup.project_extensions() { "--approve" } else { "--no-approve" }.into());
    a.extend(["-e".into(), extension.display().to_string()]);
    a.extend(["--model".into(), format!("gruntas/{model}")]);
    a
}

/// The sentence as pi takes it as text: pi runs one starting with `/` as
/// an extension command, a skill or a template (it checks the first
/// character exactly), so that one goes with a space ahead.
pub fn as_text(sentence: &str) -> String {
    if sentence.starts_with('/') { format!(" {sentence}") } else { sentence.to_string() }
}

/// Whether pi says a version the engine runs: `Err` is the one line said.
pub fn check_version(said: &str) -> Result<(), String> {
    let ((a, b, c), (x, y, z)) = TESTED;
    let tested = format!("{a}.{b}.{c} up to {x}.{y}");
    let v = said.split_whitespace().last().unwrap_or_default();
    let parts: Vec<u64> = v.split(['.', '-', '+']).take(3).map_while(|p| p.parse().ok()).collect();
    let Some(&[major, minor, patch]) = parts.get(..3).map(|p| <&[u64; 3]>::try_from(p).expect("three")) else {
        return Err(format!("pi did not say its version, and gruntas runs pi {tested} only: install pi {a}.{b}"));
    };
    let v = (major, minor, patch);
    if v >= (a, b, c) && v < (x, y, z) {
        Ok(())
    } else {
        Err(format!("pi {major}.{minor}.{patch} is not a version gruntas runs ({tested}): install pi {a}.{b}"))
    }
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
    fn launch<'a>(&'a self, args: Vec<String>, env: Vec<(String, String)>, remove: Vec<String>, cwd: &'a Path) -> BoxFuture<'a, Result<Launched, EngineError>>;
}

/// The installed pi: its version checked, then started by `sh`, which
/// `exec`s it so the launched mark names pi's own pid.
pub struct PiBinary {
    pub pi: PathBuf,
}

impl PiBinary {
    /// The version check alone: `Err` is the one line.
    pub async fn version(&self) -> Result<(), EngineError> {
        let mut cmd = tokio::process::Command::new(&self.pi);
        cmd.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
        let out = match tokio::time::timeout(VERSION_WITHIN, cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => return Err(EngineError::new("pi_missing", format!("pi could not be started ({e}): install pi {}.{}", TESTED.0.0, TESTED.0.1))),
            Err(_) => return Err(EngineError::new("pi_version", format!("pi did not say its version within {} s", VERSION_WITHIN.as_secs()))),
        };
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        check_version(said.trim()).map_err(|line| EngineError::new("pi_version", line))
    }
}

impl Launch for PiBinary {
    fn launch<'a>(&'a self, args: Vec<String>, env: Vec<(String, String)>, remove: Vec<String>, cwd: &'a Path) -> BoxFuture<'a, Result<Launched, EngineError>> {
        Box::pin(async move {
            self.version().await?;
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c").arg(format!("{}=$$ exec \"$0\" \"$@\"", crate::launch::PI_LAUNCHED)).arg(&self.pi).args(&args);
            for k in &remove {
                cmd.env_remove(k);
            }
            cmd.envs(env).current_dir(cwd).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
            let mut child = cmd.spawn().map_err(|e| EngineError::new("pi_missing", format!("pi could not be started: {e}")))?;
            let stdin = child.stdin.take().ok_or_else(|| EngineError::new("pi_pipes", "pi's stdin could not be opened"))?;
            let stdout = child.stdout.take().ok_or_else(|| EngineError::new("pi_pipes", "pi's stdout could not be opened"))?;
            Ok(Launched { stdin: Box::new(stdin), stdout: Box::new(stdout), child: Some(child) })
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
    _child: Option<tokio::process::Child>,
    next: u64,
    /// pi's session file: the backend session, what a resume opens.
    session: Option<String>,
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
                return Err(EngineError::new("pi_exited", "pi exited. Its session is kept: send the message again to resume it"));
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
                let r = self.lines.next_line().await.map_err(gone)?.ok_or_else(|| EngineError::new("pi_exited", "pi exited before it answered"))?;
                let Ok(r) = serde_json::from_str::<Value>(r.trim_end_matches('\r')) else { continue };
                if r["type"] == "response" && r["id"] == id.as_str() {
                    return Ok::<Value, EngineError>(r);
                }
                between.push(r);
            }
        })
        .await
        .map_err(|_| EngineError::new("pi_unanswered", format!("pi did not answer within {} s", ANSWER_WITHIN.as_secs())))??;
        self.held.extend(between);
        if answer["success"] != true {
            return Err(EngineError::new("pi_refused", format!("pi refused {}: {}", answer["command"].as_str().unwrap_or("a command"), answer["error"].as_str().unwrap_or("no reason given"))));
        }
        Ok(answer)
    }
}

fn gone(e: std::io::Error) -> EngineError {
    EngineError::new("pi_exited", format!("pi's pipes closed ({e}). Its session is kept: send the message again to resume it"))
}

/// The pi engine: one session's pi.
pub struct PiEngine {
    cfg: PiConfig,
    launch: Arc<dyn Launch>,
    proc: tokio::sync::Mutex<Option<Proc>>,
}

impl PiEngine {
    pub fn new(cfg: PiConfig, launch: Arc<dyn Launch>) -> PiEngine {
        PiEngine { cfg, launch, proc: tokio::sync::Mutex::new(None) }
    }

    /// Starts this session's pi, and waits for its gate's proof: no proof,
    /// no pi.
    async fn start(&self, ctx: &TurnContext) -> Result<Proc, EngineError> {
        let sessions = ctx.session_dir.join("pi");
        std::fs::create_dir_all(&sessions).map_err(|e| EngineError::new("pi_session_dir", format!("{} could not be made: {e}", sessions.display())))?;
        let resume = ctx.backend_session.as_deref().filter(|f| Path::new(f).is_file());
        let gate = match GateSocket::bind(&self.cfg.gates, &ctx.session_id, self.cfg.check.clone()) {
            Ok(g) => g,
            // A gruntas home too deep for a socket's path: the person's own
            // runtime directory instead, still a 0700 directory of its own.
            Err(_) => GateSocket::bind(&std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("gruntas-pi"), &ctx.session_id, self.cfg.check.clone()).map_err(|e| EngineError::new("pi_gate", format!("pi's gate socket could not be made: {e}")))?,
        };
        let model = ctx.model.model.as_str();
        let mut env: Vec<(String, String)> = ctx.env.clone();
        env.push((crate::launch::PI_ACCOUNT.into(), self.cfg.account.clone()));
        env.push((pi_gate::SOCKET_ENV.into(), gate.path().display().to_string()));
        env.push((pi_gate::NONCE_ENV.into(), gate.nonce().to_string()));
        // Nothing of gruntas's own reaches pi but what is set above and the
        // gruntas home the account is found in.
        let set: Vec<String> = env.iter().map(|(k, _)| k.clone()).collect();
        let remove: Vec<String> = std::env::vars_os().map(|(k, _)| k.to_string_lossy().to_string()).filter(|k| k.starts_with("GRUNTAS_") && k != "GRUNTAS_HOME" && !set.contains(k)).collect();
        let launched = self.launch.launch(args(&self.cfg.setup, model, &self.cfg.extension, &sessions, resume), env, remove, &ctx.cwd).await?;
        let gate = Arc::new(gate);
        let mut p = Proc { stdin: launched.stdin, lines: BufReader::new(launched.stdout).lines(), held: VecDeque::new(), gate: gate.clone(), _child: launched.child, next: 0, session: None };
        // No proof, no prompt (D10). pi exiting first is no proof either.
        let proven = tokio::select! {
            ok = tokio::time::timeout(self.cfg.proof_within, gate.proven()) => ok.unwrap_or(false),
            _ = exited(&mut p) => false,
        };
        if !proven {
            return Err(EngineError::new("pi_gate_unproven", "pi's gruntas gate did not prove itself loaded, so nothing was sent to pi: run gruntas pi extension"));
        }
        let state = p.ask(json!({"type": "get_state"})).await?;
        p.session = state["data"]["sessionFile"].as_str().map(String::from);
        Ok(p)
    }

    async fn turn(&self, p: &mut Proc, ctx: &mut TurnContext, events: &Events) -> Result<TurnEnd, EngineError> {
        let gate = p.gate.clone();
        let _ = events.send(EngineEvent::Context { system: SYSTEM_NOTE.into(), tools: Vec::new() }).await;
        if let Some(file) = &p.session {
            let _ = events.send(EngineEvent::BackendSession { backend: BACKEND.into(), session_id: file.clone(), transcript: Some(file.clone()), billing: None }).await;
        }
        let prompt = match ctx.history.last().map(|h| &h.item) {
            Some(Item::UserText { text, .. }) => text.clone(),
            _ => return Err(EngineError::new("empty_prompt", "a pi turn needs the prompt as its last item")),
        };
        let prompt_id = Some(p.send(json!({"type": "prompt", "message": as_text(&prompt)})).await?);
        let mut run = Run { t: stream::Translate::new(&ctx.turn_id), prompt_id, echoes_to_skip: 1, sent: VecDeque::new(), stop: Stop::No, last: None };
        loop {
            let r = tokio::select! {
                r = p.read() => r?,
                _ = crate::engine::cancelled(&mut ctx.cancel), if run.stop == Stop::No => {
                    // A stop: what pi holds queued first, then the run.
                    run.stop = Stop::Clearing(p.send(json!({"type": "clear_queue"})).await?);
                    continue;
                }
                _ = ctx.steers.arrived(), if run.stop == Stop::No => {
                    for s in ctx.steers.take() {
                        p.send(json!({"type": "steer", "message": as_text(&s.framed())})).await?;
                        run.sent.push_back(s);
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

/// One turn under way.
struct Run {
    t: stream::Translate,
    /// The prompt's command id, until pi answers it.
    prompt_id: Option<String>,
    /// The prompt's own user message is the history's; each later one is a
    /// steer taken, oldest first.
    echoes_to_skip: usize,
    /// Steers sent to pi and not yet taken, oldest first.
    sent: VecDeque<Steer>,
    stop: Stop,
    /// How the last assistant message ended.
    last: Option<stream::Ended>,
}

impl Run {
    /// One of pi's records: the turn's end, when it ended.
    async fn on(&mut self, r: &Value, p: &mut Proc, ctx: &mut TurnContext, events: &Events) -> Result<Option<TurnEnd>, EngineError> {
        match r["type"].as_str() {
            Some("response") => self.response(r, p, ctx).await,
            Some("message_end") if r["message"]["role"] == "user" => {
                if self.echoes_to_skip > 0 {
                    self.echoes_to_skip -= 1;
                } else if let Some(s) = self.sent.pop_front() {
                    for ev in self.t.user(s.item()) {
                        let _ = events.send(ev).await;
                    }
                }
                Ok(None)
            }
            Some("extension_ui_request") => {
                // No person answers pi's dialogs headless: each is
                // cancelled. The gate asks on its own socket.
                if matches!(r["method"].as_str(), Some("select" | "confirm" | "input" | "editor")) {
                    let cancelled = json!({"type": "extension_ui_response", "id": r["id"], "cancelled": true});
                    p.stdin.write_all(format!("{cancelled}\n").as_bytes()).await.map_err(gone)?;
                }
                Ok(None)
            }
            Some("agent_settled") => self.settled(r, p, ctx).await,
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

    async fn response(&mut self, r: &Value, p: &mut Proc, ctx: &mut TurnContext) -> Result<Option<TurnEnd>, EngineError> {
        let id = r["id"].as_str().unwrap_or_default();
        if self.prompt_id.as_deref() == Some(id) {
            self.prompt_id = None;
            if r["success"] != true {
                return Err(EngineError::new("pi_refused", format!("pi refused the prompt: {}", r["error"].as_str().unwrap_or("no reason given"))));
            }
            // Taken by an input handler of the person's: no run follows.
            if r["data"]["disposition"] == "handled" && self.sent.is_empty() {
                return Ok(Some(TurnEnd::Completed));
            }
        } else if matches!(&self.stop, Stop::Clearing(c) if c == id) {
            // What pi had queued and not delivered goes back.
            ctx.steers.put_back(self.sent.drain(..).collect());
            self.stop = Stop::Aborting(p.send(json!({"type": "abort"})).await?);
        }
        Ok(None)
    }

    async fn settled(&mut self, r: &Value, p: &mut Proc, ctx: &mut TurnContext) -> Result<Option<TurnEnd>, EngineError> {
        if self.stop != Stop::No || r["aborted"] == true {
            return Ok(Some(TurnEnd::Interrupted));
        }
        // A steer sent as pi settled sits in pi's queue, which an idle pi
        // does not run (pi 1.10 queues an idle `steer`): taken back from
        // it, and sent again below with any that came since.
        if !self.sent.is_empty() {
            p.send(json!({"type": "clear_queue"})).await?;
            ctx.steers.put_back(self.sent.drain(..).collect());
        }
        // Steering that came as pi settled starts it again.
        if !ctx.steers.close_if_empty() {
            for (i, s) in ctx.steers.take().into_iter().enumerate() {
                let mut cmd = json!({"type": "prompt", "message": as_text(&s.framed())});
                if i > 0 {
                    cmd["streamingBehavior"] = "steer".into();
                }
                p.send(cmd).await?;
                self.sent.push_back(s);
            }
            return Ok(None);
        }
        match &self.last {
            Some(stream::Ended { stop_reason, error }) if stop_reason == "error" => Err(EngineError::new("pi_error", format!("pi's model call failed: {}", gruntas_client::lists::clean(error.as_deref().unwrap_or("no reason given"))))),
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

    fn run_turn<'a>(&'a self, mut ctx: TurnContext, events: Events) -> BoxFuture<'a, Result<TurnEnd, EngineError>> {
        Box::pin(async move {
            let mut slot = self.proc.lock().await;
            // A pi whose gate is no longer proven runs no turn: let go of,
            // and a fresh one proves itself again.
            if slot.as_ref().is_some_and(|p| !p.gate.runs_turn()) {
                *slot = None;
            }
            if slot.is_none() {
                *slot = Some(self.start(&ctx).await?);
            }
            let p = slot.as_mut().expect("started above");
            let r = self.turn(p, &mut ctx, &events).await;
            if r.is_err() {
                // pi gone, its gate lost, or a turn it could not run: the
                // next turn starts a fresh pi on the same session file.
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
                if let Some(mut c) = p._child.take() {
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
        Setup { profile, trusted }
    }

    /// D9: a project's extensions load only in a trusted clone, and never
    /// in a session started from a chat.
    #[test]
    fn project_extensions_load_only_in_a_trusted_clone_and_never_from_a_chat() {
        let a = |s: Setup| args(&s, "m", Path::new("/c/gruntas.js"), Path::new("/s/pi"), None);
        assert!(a(setup(Profile::Safe, true)).contains(&"--approve".to_string()));
        assert!(a(setup(Profile::SafeAllow, true)).contains(&"--approve".to_string()));
        for s in [setup(Profile::Safe, false), setup(Profile::Chat, true), setup(Profile::Chat, false), setup(Profile::Unknown, true)] {
            let v = a(s);
            assert!(v.contains(&"--no-approve".to_string()) && !v.contains(&"--approve".to_string()), "{s:?}: {v:?}");
        }
    }

    /// The person's own setup loads: nothing of pi's is turned off; the
    /// model is on the gruntas provider; gruntas's extension is last.
    #[test]
    fn the_persons_setup_loads_and_the_model_is_on_the_gruntas_provider() {
        let v = args(&setup(Profile::Safe, true), "claude-opus-5-5", Path::new("/c/gruntas.js"), Path::new("/s/pi"), Some("/s/pi/x.jsonl"));
        for off in ["--no-session", "--no-extensions", "--no-skills", "--no-context-files", "--agent-dir", "--no-prompt-templates", "--offline"] {
            assert!(!v.iter().any(|x| x == off), "{off}: {v:?}");
        }
        let pair = |k: &str| v.iter().position(|x| x == k).map(|i| v[i + 1].as_str());
        assert_eq!(pair("--mode"), Some("rpc"));
        assert_eq!(pair("--model"), Some("gruntas/claude-opus-5-5"));
        assert_eq!(pair("--session-dir"), Some("/s/pi"));
        assert_eq!(pair("--session"), Some("/s/pi/x.jsonl"));
        assert_eq!(pair("-e"), Some("/c/gruntas.js"));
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
        assert_eq!(check_version("1.11.0").unwrap_err(), "pi 1.11.0 is not a version gruntas runs (1.10.0 up to 1.11): install pi 1.10");
    }
}
