//! The pi engine (Direction U07: D9, D10, R-DIR-7, R-DIR-8), against a
//! fake `pi --mode rpc` run in this process (`FakePi`, behind the engine's
//! `Launch` seam: it speaks pi 1.10's RPC records and connects to the
//! engine's gate socket as the gate would), and, in `live`, against the
//! installed pi itself.
//!
//! U01's two pending engine tests (`u07_*`) are here, beside the code they
//! test, un-pended.

#![cfg(unix)]

use gruntas_client::direction::fake::FakeCheck;
use gruntas_client::direction::pi_gate::{self, GateMessage, Verdict};
use gruntas_client::direction::{Profile, StartedBy};
use gruntas_harness::engine::{
    Engine, EngineError, EngineEvent, HistoryItem, Steer, Steers, TurnContext, TurnEnd,
};
use gruntas_harness::pi::gate::GateSocket;
use gruntas_harness::pi::{self, Confine, Launch, Launched, PiConfig, PiEngine, Setup};
use gruntas_harness::protocol::{BudgetLimits, Item, ModelRef, PermissionMode};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

// ---- the world a turn runs in ----

struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        // Short: a gate socket's path must fit `sun_path`.
        let root = std::env::temp_dir().join(format!("gpe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["session", "repo", "gates", "home/.secret", "run"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        World {
            root: root.canonicalize().unwrap(),
        }
    }

    fn session_dir(&self) -> PathBuf {
        self.root.join("session")
    }

    fn cwd(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn config(&self, setup: Setup, extension: &Path) -> PiConfig {
        PiConfig {
            setup,
            extension: extension.to_path_buf(),
            gates: self.root.join("gates"),
            runtime: self.root.join("run"),
            confine: Confine {
                home: Some(self.root.join("home")),
                secrets: vec![self.root.join("home/.secret")],
                ..Confine::default()
            },
            enforcer: fake_sandbox,
            check: Arc::new(FakeCheck::new(Some(Verdict::Allow))),
            proof_within: Duration::from_secs(20),
            stop_within: pi::STOP_WITHIN,
        }
    }
}

/// A machine with no OS sandbox.
fn no_sandbox() -> Result<PathBuf, String> {
    Err("no sandbox here".into())
}

/// A machine whose sandbox is `/fake/bwrap`.
fn fake_sandbox() -> Result<PathBuf, String> {
    Ok(PathBuf::from("/fake/bwrap"))
}

fn setup(profile: Profile, trusted: bool) -> Setup {
    Setup {
        profile,
        started_by: StartedBy::Terminal,
        trusted,
    }
}

/// One turn's context, its stop switch and its steering queue.
struct Turn {
    ctx: TurnContext,
    stop: watch::Sender<bool>,
    steers: Steers,
}

fn turn(
    w: &World,
    n: u32,
    prompt: &str,
    model: &str,
    backend_session: Option<String>,
    env: Vec<(String, String)>,
) -> Turn {
    let (stop, cancel) = watch::channel(false);
    let steers = Steers::default();
    let session_id = "0190f3c2-0000-7000-8000-00000000d107";
    let ctx = TurnContext {
        session_id: session_id.into(),
        turn_id: format!("t{n}"),
        model: ModelRef {
            instance: "claude:work".into(),
            model: model.into(),
        },
        history: vec![HistoryItem {
            item: Item::UserText {
                text: prompt.into(),
                images: vec![],
                origin: None,
            },
            response: None,
        }],
        cwd: w.cwd(),
        env,
        fence: None,
        foreign: false,
        delegated: false,
        session_dir: w.session_dir(),
        permission_mode: PermissionMode::Default,
        effort: None,
        model_info: None,
        cancel,
        steers: steers.clone(),
        backend_session,
        budget: gruntas_harness::budget::Budget::new(
            BudgetLimits::default(),
            session_id,
            &w.root,
            Arc::new(|_: &str, _: &str, _: &_| None),
            "anthropic",
            model,
            &[],
        ),
        evidence: None,
        gate: gruntas_harness::permissions::Gate::modes_only(&w.cwd(), PermissionMode::Default),
        compat: Arc::new(gruntas_harness::compat::Compat::default()),
        handoff: None,
        unprompted: false,
    };
    Turn { ctx, stop, steers }
}

/// Runs `t` on `engine`, doing `during` while it runs: its end and every
/// event it reported.
async fn run<F: std::future::Future<Output = ()>>(
    engine: &PiEngine,
    t: Turn,
    during: impl FnOnce(watch::Sender<bool>, Steers) -> F,
) -> (Result<TurnEnd, EngineError>, Vec<EngineEvent>, Steers) {
    let (tx, mut rx) = mpsc::channel(4096);
    let steers = t.steers.clone();
    let side = during(t.stop.clone(), t.steers.clone());
    let (end, ()) = tokio::join!(engine.run_turn(t.ctx, tx), side);
    let mut evs = Vec::new();
    while let Ok(e) = rx.try_recv() {
        evs.push(e);
    }
    (end, evs, steers)
}

fn texts(evs: &[EngineEvent]) -> Vec<String> {
    evs.iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted {
                item: Item::AssistantText { text },
                ..
            } => Some(format!("assistant: {text}")),
            EngineEvent::ItemCompleted {
                item: Item::UserText { text, .. },
                ..
            } => Some(format!("user: {text}")),
            _ => None,
        })
        .collect()
}

fn backend_session(evs: &[EngineEvent]) -> Option<String> {
    evs.iter().find_map(|e| match e {
        EngineEvent::BackendSession { session_id, .. } => Some(session_id.clone()),
        _ => None,
    })
}

async fn nothing(_: watch::Sender<bool>, _: Steers) {}

/// Waits until `cond` holds (10 s at most).
async fn until(cond: impl Fn() -> bool) {
    for _ in 0..1000 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened");
}

fn var(env: &[(String, String)], k: &str) -> Option<String> {
    env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

// ---- the fake pi ----

/// What the fake's gate does as pi loads.
#[derive(Clone)]
enum GateSays {
    /// `loaded` with the nonce it was started with.
    Proof,
    /// This message first.
    First(GateMessage),
    /// Nothing: it never connects.
    Nothing,
}

/// One start of pi: its arguments and the environment it was given.
type Started = (Vec<String>, Vec<(String, String)>);

/// What the fake was started with, and every command it was sent.
#[derive(Default)]
struct Seen {
    launches: Vec<Started>,
    commands: Vec<Value>,
    /// Commands a prompt starting with `/` would have run, as pi does.
    ran_commands: Vec<String>,
}

#[derive(Clone)]
struct FakePi {
    gate: GateSays,
    /// Steers are queued, never delivered (so a stop finds them queued).
    hold_steers: bool,
    /// Abort is answered, but the run never settles (a wedged pi).
    wedged: bool,
    seen: Arc<Mutex<Seen>>,
    /// Drops the running pi's gate connection, as a gate that let go.
    drop_gate: Arc<tokio::sync::Notify>,
}

impl FakePi {
    fn new(gate: GateSays) -> FakePi {
        FakePi {
            gate,
            hold_steers: false,
            wedged: false,
            seen: Arc::default(),
            drop_gate: Arc::default(),
        }
    }

    fn commands(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .commands
            .iter()
            .map(|c| c["type"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn sent(&self, kind: &str) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .commands
            .iter()
            .filter(|c| c["type"] == kind)
            .map(|c| c["message"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn launches(&self) -> Vec<Started> {
        self.seen.lock().unwrap().launches.clone()
    }
}

impl Launch for FakePi {
    fn launch<'a>(
        &'a self,
        args: Vec<String>,
        env: Vec<(String, String)>,
        _remove: Vec<String>,
        _cwd: &'a Path,
    ) -> gruntas_harness::engine::BoxFuture<'a, Result<Launched, EngineError>> {
        Box::pin(async move {
            self.seen
                .lock()
                .unwrap()
                .launches
                .push((args.clone(), env.clone()));
            let (ours, theirs) = tokio::io::duplex(1 << 20);
            let (r, w) = tokio::io::split(ours);
            tokio::spawn(fake_pi(self.clone(), args, env, theirs));
            Ok(Launched {
                stdin: Box::new(w),
                stdout: Box::new(r),
                child: None,
            })
        })
    }
}

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter()
        .position(|a| a == k)
        .map(|i| args[i + 1].clone())
}

/// pi 1.10 in RPC mode, as far as the engine drives it.
async fn fake_pi(
    me: FakePi,
    args: Vec<String>,
    env: Vec<(String, String)>,
    io: tokio::io::DuplexStream,
) {
    let var = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    // The gate, as it loads: one connection, held for pi's life.
    let _gate = match &me.gate {
        GateSays::Nothing => None,
        says => {
            let first = match says {
                GateSays::First(m) => m.clone(),
                _ => GateMessage::Loaded {
                    nonce: var(pi_gate::NONCE_ENV),
                },
            };
            let mut s = tokio::net::UnixStream::connect(var(pi_gate::SOCKET_ENV))
                .await
                .unwrap();
            s.write_all(format!("{}\n", serde_json::to_string(&first).unwrap()).as_bytes())
                .await
                .unwrap();
            // Held for pi's life, unless the test drops it.
            let drop_gate = me.drop_gate.clone();
            Some(tokio::spawn(async move {
                drop_gate.notified().await;
                drop(s);
            }))
        }
    };
    // Its session file, in the session directory gruntas gave it.
    let file = match arg(&args, "--session") {
        Some(f) => PathBuf::from(f),
        None => PathBuf::from(arg(&args, "--session-dir").unwrap()).join("fake-session.jsonl"),
    };
    let (r, mut w) = tokio::io::split(io);
    let mut lines = BufReader::new(r).lines();
    let mut pi = FakeRun {
        me,
        file,
        queued: Vec::new(),
        running: false,
        settling: false,
    };
    while let Ok(Some(line)) = lines.next_line().await {
        let c: Value = serde_json::from_str(&line).unwrap();
        pi.me.seen.lock().unwrap().commands.push(c.clone());
        for v in pi.handle(&c) {
            if w.write_all(format!("{v}\n").as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

/// The fake pi's state between commands.
struct FakeRun {
    me: FakePi,
    file: PathBuf,
    /// Steers and prompts pi holds queued.
    queued: Vec<String>,
    /// A run is under way (a prompt saying `wait`).
    running: bool,
    /// A prompt saying `late` answers only once a steer comes, and settles
    /// as if that steer came after it did: queued, never delivered.
    settling: bool,
}

fn user(t: &str) -> Value {
    json!({"type": "message_end", "message": {"role": "user", "content": t}})
}

/// An assistant message saying `t`, then pi settled.
fn answer(t: String) -> Vec<Value> {
    vec![
        json!({"type": "message_start", "message": {"role": "assistant", "content": []}}),
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": t}}),
        json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": t}], "model": "fake", "usage": {"input": 4, "output": 2, "cacheRead": 0, "cacheWrite": 0}, "stopReason": "stop"}}),
        json!({"type": "agent_settled", "aborted": false}),
    ]
}

impl FakeRun {
    /// What pi says to one command.
    fn handle(&mut self, c: &Value) -> Vec<Value> {
        let id = c["id"].clone();
        let ok = |command: &str, data: Value| json!({"id": id, "type": "response", "command": command, "success": true, "data": data});
        let text = c["message"].as_str().unwrap_or_default().to_string();
        match c["type"].as_str().unwrap() {
            "get_state" => vec![ok(
                "get_state",
                json!({"sessionFile": self.file.display().to_string(), "sessionId": "fake"}),
            )],
            // pi runs a prompt starting with `/` as an extension command.
            "prompt" if text.starts_with('/') => {
                self.me.seen.lock().unwrap().ran_commands.push(text);
                vec![ok("prompt", json!({"disposition": "handled"}))]
            }
            "prompt" if self.running => {
                self.queued.push(text);
                vec![ok("prompt", json!({"disposition": "queued"}))]
            }
            "prompt" if text.contains("hit the limit") => {
                std::io::Write::write_all(
                    &mut std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.file)
                        .unwrap(),
                    format!("{text}\n").as_bytes(),
                )
                .unwrap();
                vec![
                    ok("prompt", json!({"disposition": "started"})),
                    json!({"type": "agent_start"}),
                    user(&text),
                    json!({"type": "message_end", "message": {"role": "assistant", "content": [], "stopReason": "error", "errorMessage": "Claude AI usage limit reached|1766150000"}}),
                    json!({"type": "agent_settled", "aborted": false}),
                ]
            }
            "prompt" if text.contains("handled") => {
                vec![ok("prompt", json!({"disposition": "handled"}))]
            }
            "prompt" if text.contains("refused") => vec![
                json!({"id": id, "type": "response", "command": "prompt", "success": false, "error": "no model"}),
            ],
            "prompt" => {
                std::io::Write::write_all(
                    &mut std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.file)
                        .unwrap(),
                    format!("{text}\n").as_bytes(),
                )
                .unwrap();
                let mut out = vec![
                    ok("prompt", json!({"disposition": "started"})),
                    json!({"type": "agent_start"}),
                    user(&text),
                ];
                if text.contains("wait") {
                    self.running = true;
                } else if text.contains("late") {
                    self.settling = true;
                } else {
                    out.extend(answer(format!("echo: {text}")));
                }
                out
            }
            "steer" if self.settling => {
                self.settling = false;
                self.queued.push(text);
                let mut out = vec![ok("steer", json!({"disposition": "queued"}))];
                out.extend(answer("echo: late".into()));
                out
            }
            "steer" if !self.running || self.me.hold_steers => {
                self.queued.push(text);
                vec![ok("steer", json!({"disposition": "queued"}))]
            }
            "steer" => {
                self.running = false;
                let mut out = vec![ok("steer", json!({"disposition": "queued"})), user(&text)];
                out.extend(answer(format!("took: {text}")));
                out
            }
            "clear_queue" => vec![ok(
                "clear_queue",
                json!({"steering": std::mem::take(&mut self.queued), "followUp": []}),
            )],
            "abort" if self.me.wedged => {
                vec![json!({"id": id, "type": "response", "command": "abort", "success": true})]
            }
            "abort" => {
                let mut out = Vec::new();
                if std::mem::take(&mut self.running) {
                    out.push(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "partial"}], "stopReason": "aborted"}}));
                    out.push(json!({"type": "agent_settled", "aborted": true}));
                }
                out.push(
                    json!({"id": id, "type": "response", "command": "abort", "success": true}),
                );
                out
            }
            other => panic!("the fake pi was sent {other}"),
        }
    }
}

fn trusted() -> Setup {
    setup(Profile::Safe, true)
}

fn engine(w: &World, fake: &FakePi, setup: Setup) -> PiEngine {
    PiEngine::new(
        w.config(setup, Path::new("/carried/gruntas.js")),
        Arc::new(fake.clone()),
    )
}

// ---- fake RPC ----

/// One turn: the gate proves itself, the prompt goes, pi's answer comes
/// back as items, and the turn ends at `agent_settled`.
#[tokio::test]
async fn one_turn() {
    let w = World::new("one");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(
        &e,
        turn(&w, 1, "fix the login test", "claude-opus-5-5", None, vec![]),
        nothing,
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(texts(&evs), ["assistant: echo: fix the login test"]);
    assert_eq!(fake.commands(), ["get_state", "prompt"]);
    let file = backend_session(&evs).expect("pi's session file is the backend session");
    assert!(
        Path::new(&file).starts_with(w.session_dir().join("pi")),
        "pi's session lives under gruntas: {file}"
    );
    assert!(evs.iter().any(
        |e| matches!(e, EngineEvent::ResponseCompleted { usage, .. } if usage.input_tokens == 4)
    ));
    let (args, env) = &fake.launches()[0];
    assert_eq!(
        arg(args, "--model").as_deref(),
        Some("gruntas/claude-opus-5-5")
    );
    assert_eq!(arg(args, "--mode").as_deref(), Some("rpc"));
    assert!(env.contains(&("GRUNTAS_PI_ACCOUNT".into(), "claude:work".into())));
}

/// Two turns: one pi, kept between them; the second is a prompt to it.
#[tokio::test]
async fn two_turns_on_one_pi() {
    let w = World::new("two");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(&e, turn(&w, 1, "first", "m", None, vec![]), nothing).await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    let file = backend_session(&evs);
    let (end, evs, _) = run(
        &e,
        turn(&w, 2, "second", "m", file.clone(), vec![]),
        nothing,
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(texts(&evs), ["assistant: echo: second"]);
    assert_eq!(fake.launches().len(), 1, "kept between turns");
    assert_eq!(fake.commands(), ["get_state", "prompt", "prompt"]);
    assert_eq!(backend_session(&evs), file);
}

/// D9: a sentence starting with `/` is sent as text, never run.
#[tokio::test]
async fn a_slash_sentence_is_not_run() {
    let w = World::new("slash");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(
        &e,
        turn(&w, 1, "/review the auth module", "m", None, vec![]),
        nothing,
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert!(
        fake.seen.lock().unwrap().ran_commands.is_empty(),
        "no command ran"
    );
    assert_eq!(fake.sent("prompt"), [" /review the auth module"]);
    assert_eq!(texts(&evs), ["assistant: echo:  /review the auth module"]);
}

/// R-DIR-8: a message steers a running turn (pi's `steer`), reported where
/// pi took it; an idle session's message is a prompt (`two_turns_on_one_pi`).
#[tokio::test]
async fn a_message_steers_a_running_turn() {
    let w = World::new("steer");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(
        &e,
        turn(&w, 1, "wait for me", "m", None, vec![]),
        |_, steers| async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            steers
                .push(Steer::from("/also check the logout path"))
                .unwrap();
        },
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(
        fake.sent("steer"),
        [" /also check the logout path"],
        "a steer is text too"
    );
    assert_eq!(
        texts(&evs),
        [
            "user: /also check the logout path",
            "assistant: took:  /also check the logout path"
        ]
    );
    assert_eq!(fake.commands(), ["get_state", "prompt", "steer"]);
}

/// A steer pi queued as it settled is not left in pi's queue (an idle pi
/// runs none): taken back and sent as the next prompt, in the same turn.
#[tokio::test]
async fn a_steer_sent_as_pi_settles_is_not_lost() {
    let w = World::new("late");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(
        &e,
        turn(&w, 1, "late", "m", None, vec![]),
        |_, steers| async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            steers.push(Steer::from("one more thing")).unwrap();
        },
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(
        fake.commands(),
        ["get_state", "prompt", "steer", "clear_queue", "prompt"]
    );
    assert_eq!(
        texts(&evs),
        [
            "assistant: echo: late",
            "user: one more thing",
            "assistant: echo: one more thing"
        ]
    );
}

/// R-DIR-8: a stop is `clear_queue` then `abort`, and keeps the work: the
/// same pi on the same session takes the next message, and what pi had
/// queued goes back to gruntas's queue.
#[tokio::test]
async fn a_stop_clears_the_queue_then_aborts_and_keeps_the_work() {
    let w = World::new("stop");
    let mut fake = FakePi::new(GateSays::Proof);
    fake.hold_steers = true;
    let e = engine(&w, &fake, trusted());
    let seen = fake.clone();
    let (end, evs, steers) = run(
        &e,
        turn(&w, 1, "wait, then build it", "m", None, vec![]),
        |stop, steers| async move {
            until(|| seen.commands().contains(&"prompt".to_string())).await;
            steers.push(Steer::from("and the docs")).unwrap();
            // The stop only once pi has the steer: the order is the engine's.
            until(|| seen.commands().contains(&"steer".to_string())).await;
            stop.send_replace(true);
        },
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Interrupted);
    assert_eq!(
        fake.commands(),
        ["get_state", "prompt", "steer", "clear_queue", "abort"]
    );
    assert_eq!(
        steers
            .take()
            .into_iter()
            .map(|s| s.text)
            .collect::<Vec<_>>(),
        ["and the docs"],
        "the undelivered steer is back in gruntas's queue"
    );
    let file = backend_session(&evs).unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("wait, then build it"),
        "the session is kept"
    );
    let (end, evs, _) = run(
        &e,
        turn(&w, 2, "carry on", "m", Some(file), vec![]),
        nothing,
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(texts(&evs), ["assistant: echo: carry on"]);
    assert_eq!(fake.launches().len(), 1, "the same pi");
}

/// The session resumes after a daemon restart: a new engine (the old one,
/// and its pi, gone) opens the session file the last turn reported.
#[tokio::test]
async fn a_session_resumes_after_a_daemon_restart() {
    let w = World::new("resume");
    let fake = FakePi::new(GateSays::Proof);
    let file = {
        let e = engine(&w, &fake, trusted());
        let (end, evs, _) = run(
            &e,
            turn(&w, 1, "remember the kiwi", "m", None, vec![]),
            nothing,
        )
        .await;
        end.unwrap();
        e.shutdown().await;
        backend_session(&evs).unwrap()
    };
    let after = FakePi::new(GateSays::Proof);
    let e = engine(&w, &after, trusted());
    let (end, _, _) = run(
        &e,
        turn(&w, 2, "which fruit?", "m", Some(file.clone()), vec![]),
        nothing,
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    let (args, _) = &after.launches()[0];
    assert_eq!(
        arg(args, "--session").as_deref(),
        Some(file.as_str()),
        "{args:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "remember the kiwi\nwhich fruit?\n"
    );
}

/// R-DIR-8: an idle continue keeps the session's profile and account: the
/// same pi between turns, and a pi started again (after pi exited) with
/// the same setup, extensions and account.
#[tokio::test]
async fn an_idle_continue_keeps_its_profile_and_account() {
    let w = World::new("keep");
    for setup in [setup(Profile::Safe, true), setup(Profile::Chat, true)] {
        let fake = FakePi::new(GateSays::Proof);
        let e = engine(&w, &fake, setup);
        let (_, evs, _) = run(&e, turn(&w, 1, "one", "m", None, vec![]), nothing).await;
        let file = backend_session(&evs);
        run(&e, turn(&w, 2, "two", "m", file.clone(), vec![]), nothing)
            .await
            .0
            .unwrap();
        // A stopped turn, then an idle continue: still the same pi.
        let (end, _, _) = run(
            &e,
            turn(&w, 3, "wait", "m", file.clone(), vec![]),
            |stop, _| async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                stop.send_replace(true);
            },
        )
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Interrupted);
        run(&e, turn(&w, 4, "after", "m", file.clone(), vec![]), nothing)
            .await
            .0
            .unwrap();
        let launches = fake.launches();
        assert_eq!(launches.len(), 1, "{setup:?}: one pi across idle continues");
        let flags = |a: &[String]| {
            a.iter()
                .filter(|x| x.starts_with("--") && *x != "--session")
                .cloned()
                .collect::<Vec<_>>()
        };
        let (first, env) = &launches[0];
        assert_eq!(
            first.contains(&"--approve".to_string()),
            setup.project_extensions()
        );
        // A second engine for the session, as after a restart: the same
        // flags, account and model.
        let again = FakePi::new(GateSays::Proof);
        let e2 = engine(&w, &again, setup);
        run(&e2, turn(&w, 5, "five", "m", file, vec![]), nothing)
            .await
            .0
            .unwrap();
        let (second, env2) = &again.launches()[0];
        assert_eq!(flags(first), flags(second), "{setup:?}");
        assert_eq!(arg(first, "--model"), arg(second, "--model"));
        let account =
            |env: &[(String, String)]| env.iter().find(|(k, _)| k == "GRUNTAS_PI_ACCOUNT").cloned();
        assert_eq!(account(env), account(env2));
    }
}

/// D9: an untrusted clone loads no project extension; a chat start loads
/// none, trusted or not.
#[tokio::test]
async fn an_untrusted_clone_and_a_chat_start_load_no_project_extension() {
    let w = World::new("ext");
    for (setup, loads) in [
        (setup(Profile::Safe, true), true),
        (setup(Profile::SafeAllow, true), true),
        (setup(Profile::Safe, false), false),
        (setup(Profile::Chat, true), false),
        (setup(Profile::Unknown, true), false),
    ] {
        let fake = FakePi::new(GateSays::Proof);
        let e = engine(&w, &fake, setup);
        run(&e, turn(&w, 1, "go", "m", None, vec![]), nothing)
            .await
            .0
            .unwrap();
        let (args, _) = &fake.launches()[0];
        assert_eq!(
            args.contains(&"--approve".to_string()),
            loads,
            "{setup:?}: {args:?}"
        );
        assert_eq!(
            args.contains(&"--no-approve".to_string()),
            !loads,
            "{setup:?}: {args:?}"
        );
    }
}

/// D10: with no gate proof, there is no first prompt.
#[tokio::test]
async fn with_no_gate_proof_there_is_no_first_prompt() {
    let w = World::new("noproof");
    for says in [
        GateSays::Nothing,
        GateSays::First(GateMessage::Loaded {
            nonce: "not-the-nonce".into(),
        }),
    ] {
        let fake = FakePi::new(says);
        let mut cfg = w.config(trusted(), Path::new("/carried/gruntas.js"));
        cfg.proof_within = Duration::from_millis(500);
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        let (end, _, _) = run(
            &e,
            turn(&w, 1, "rm -rf the world", "m", None, vec![]),
            nothing,
        )
        .await;
        let err = end.unwrap_err();
        assert_eq!(err.code, "pi_gate_unproven");
        assert_eq!(err.message.lines().count(), 1);
        assert!(
            fake.commands().is_empty(),
            "nothing at all was sent: {:?}",
            fake.commands()
        );
    }
}

/// A pi outside the tested range is refused with one line, before it runs.
#[tokio::test]
async fn a_version_outside_the_range_is_refused_with_one_line() {
    let w = World::new("version");
    for (said, ok) in [("1.10.0", true), ("1.11.0", false), ("1.7.0", false)] {
        let bin = w.root.join(format!("pi-{said}"));
        std::fs::write(&bin, format!("#!/bin/sh\necho {said}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let r = pi::PiBinary { pi: bin }.version().await;
        assert_eq!(r.is_ok(), ok, "{said}: {r:?}");
        if let Err(e) = r {
            assert_eq!(e.code, "pi_version");
            assert_eq!(
                e.message,
                format!(
                    "pi {said} is not a version gruntas runs (1.10.0 up to 1.11): install pi 1.10"
                )
            );
        }
    }
}

/// The host's rollover (R-INST-7) on pi: a limit pi's model hits is one
/// the host reads as a limit, and the next turn, on the account the host
/// rolled over to, is a pi started again on it, on the same session file,
/// so the conversation goes with it.
#[tokio::test]
async fn a_limit_rolls_over_to_a_new_account_on_the_same_session() {
    let w = World::new("roll");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(&e, turn(&w, 1, "hit the limit", "m", None, vec![]), nothing).await;
    let err = end.unwrap_err();
    assert!(err.limited(), "{err:?}");
    assert_eq!(
        (err.code.as_str(), err.resets_at_ms),
        ("usage_limit", Some(1_766_150_000_000))
    );
    let file = backend_session(&evs).unwrap();
    // The host keeps a backend session for each account: the new one has
    // none, and the engine carries its own.
    let mut t = turn(&w, 2, "carry on", "m", None, vec![]);
    t.ctx.model.instance = "claude:other".into();
    let (end, _, _) = run(&e, t, nothing).await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    let launches = fake.launches();
    assert_eq!(launches.len(), 2, "pi started again on the new account");
    assert_eq!(
        var(&launches[0].1, "GRUNTAS_PI_ACCOUNT").as_deref(),
        Some("claude:work")
    );
    assert_eq!(
        var(&launches[1].1, "GRUNTAS_PI_ACCOUNT").as_deref(),
        Some("claude:other")
    );
    assert_eq!(
        arg(&launches[1].0, "--session").as_deref(),
        Some(file.as_str()),
        "the same session file"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "hit the limit\ncarry on\n"
    );
    // A kept pi on the same account is not started again.
    let mut t = turn(&w, 3, "and on", "m", None, vec![]);
    t.ctx.model.instance = "claude:other".into();
    run(&e, t, nothing).await.0.unwrap();
    assert_eq!(fake.launches().len(), 2);
}

/// D10 after the proof: a gate that lets go mid-turn stops the turn
/// (`pi_gate_lost`) and its pi; one that let go between turns means the
/// next turn's pi is a fresh one, with a fresh nonce, proven before any
/// prompt reaches it.
#[tokio::test]
async fn a_gate_lost_mid_turn_or_between_turns_runs_nothing_more_on_that_pi() {
    let w = World::new("lost");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let drop_gate = fake.drop_gate.clone();
    let seen = fake.clone();
    let (end, _, _) = run(
        &e,
        turn(&w, 1, "wait for it", "m", None, vec![]),
        |_, _| async move {
            until(|| seen.commands().contains(&"prompt".to_string())).await;
            drop_gate.notify_one();
        },
    )
    .await;
    assert_eq!(end.unwrap_err().code, "pi_gate_lost");
    // Let go of: the next turn is on a fresh pi.
    run(&e, turn(&w, 2, "again", "m", None, vec![]), nothing)
        .await
        .0
        .unwrap();
    assert_eq!(fake.launches().len(), 2);
    // Between turns: the gate lets go while pi is idle.
    fake.drop_gate.notify_one();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = fake.commands().len();
    run(&e, turn(&w, 3, "and again", "m", None, vec![]), nothing)
        .await
        .0
        .unwrap();
    let launches = fake.launches();
    assert_eq!(launches.len(), 3, "a fresh pi");
    let nonce = |i: usize| var(&launches[i].1, pi_gate::NONCE_ENV).unwrap();
    assert_ne!(nonce(1), nonce(2), "with a fresh nonce");
    assert_eq!(
        fake.commands()[before..],
        ["get_state", "prompt"],
        "proven before its prompt"
    );
}

/// A stop pi does not settle from is not waited on for ever: the pi is let
/// go of within the stop's deadline, the turn ends interrupted, and the next
/// turn's pi opens the same session.
#[tokio::test]
async fn a_stop_that_does_not_land_lets_the_pi_go() {
    let w = World::new("wedged");
    let mut fake = FakePi::new(GateSays::Proof);
    fake.wedged = true;
    let mut cfg = w.config(trusted(), Path::new("/carried/gruntas.js"));
    cfg.stop_within = Duration::from_millis(500);
    let e = PiEngine::new(cfg, Arc::new(fake.clone()));
    let seen = fake.clone();
    let (end, evs, _) = run(
        &e,
        turn(&w, 1, "wait forever", "m", None, vec![]),
        |stop, _| async move {
            until(|| seen.commands().contains(&"prompt".to_string())).await;
            stop.send_replace(true);
        },
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Interrupted);
    assert_eq!(
        fake.commands(),
        ["get_state", "prompt", "clear_queue", "abort"]
    );
    let file = backend_session(&evs).unwrap();
    run(&e, turn(&w, 2, "after", "m", None, vec![]), nothing)
        .await
        .0
        .unwrap();
    let launches = fake.launches();
    assert_eq!(launches.len(), 2);
    assert_eq!(
        arg(&launches[1].0, "--session").as_deref(),
        Some(file.as_str())
    );
}

/// A prompt an input handler of the person's took ends the turn (no run
/// follows); one pi refuses fails it. Neither leaves it waiting.
#[tokio::test]
async fn a_handled_or_refused_prompt_does_not_hang_the_turn() {
    let w = World::new("handled");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let end = tokio::time::timeout(
        Duration::from_secs(10),
        run(
            &e,
            turn(&w, 1, "handled by a handler", "m", None, vec![]),
            nothing,
        ),
    )
    .await
    .expect("ends")
    .0;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    let end = tokio::time::timeout(
        Duration::from_secs(10),
        run(&e, turn(&w, 2, "refused", "m", None, vec![]), nothing),
    )
    .await
    .expect("ends")
    .0;
    assert_eq!(end.unwrap_err().code, "pi_refused");
}

/// A steer that came as pi settled, re-sent as a prompt an input handler
/// takes, ends the turn rather than waiting for a run that never comes.
#[tokio::test]
async fn a_resent_steer_a_handler_takes_ends_the_turn() {
    let w = World::new("resent");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let seen = fake.clone();
    let run_it = run(
        &e,
        turn(&w, 1, "late", "m", None, vec![]),
        |_, steers| async move {
            // Once the prompt is pi's: the fake settles as this steer comes.
            until(|| seen.sent("prompt").len() == 1).await;
            steers.push(Steer::from("handled, please")).unwrap();
        },
    );
    let (end, evs, _) = tokio::time::timeout(Duration::from_secs(10), run_it)
        .await
        .expect("ends");
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(
        fake.commands(),
        ["get_state", "prompt", "steer", "clear_queue", "prompt"]
    );
    // Delivered, so the transcript's.
    assert!(
        texts(&evs)
            .iter()
            .any(|t| t.starts_with("user: ") && t.contains("handled, please")),
        "{:?}",
        texts(&evs)
    );
}

/// A session kept out of the gruntas home (a fence) or a teammate's on a
/// machine with no OS sandbox, or any teammate's, is refused before pi
/// runs: never wider than the Claude Code and Codex engines hold it.
#[tokio::test]
async fn a_fence_or_a_teammate_pi_cannot_hold_is_refused() {
    let w = World::new("fence");
    let fake = FakePi::new(GateSays::Proof);
    for (fenced, foreign, sandbox) in [
        (true, false, no_sandbox as fn() -> Result<PathBuf, String>),
        (false, true, fake_sandbox),
        (true, true, fake_sandbox),
    ] {
        let mut cfg = w.config(trusted(), Path::new("/carried/gruntas.js"));
        cfg.enforcer = sandbox;
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        let mut t = turn(&w, 1, "go", "m", None, vec![]);
        t.ctx.fence =
            fenced.then(|| gruntas_harness::launch::Fence::of(vec![w.root.join("gates")]));
        t.ctx.foreign = foreign;
        let err = run(&e, t, nothing).await.0.unwrap_err();
        assert_eq!(err.code, "fence_unsupported", "{fenced} {foreign}: {err:?}");
        assert_eq!(err.message.lines().count(), 1);
    }
    // A chat start with no sandbox here is refused too.
    for setup in [
        setup(Profile::Chat, false),
        Setup {
            profile: Profile::Safe,
            started_by: StartedBy::Chat,
            trusted: true,
        },
    ] {
        let mut cfg = w.config(setup, Path::new("/carried/gruntas.js"));
        cfg.enforcer = no_sandbox;
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        assert_eq!(
            run(&e, turn(&w, 1, "go", "m", None, vec![]), nothing)
                .await
                .0
                .unwrap_err()
                .code,
            "fence_unsupported"
        );
    }
    assert!(fake.launches().is_empty(), "no pi ran");
}

/// D13 and Launcher D3: a chat start, and a fenced session, run on pi with
/// the sandbox's `bash` alone, each command in gruntas's OS sandbox: the
/// gruntas home and the fence's paths hidden, the environment cleared, the
/// line written before pi can run a command. A terminal start does not.
#[tokio::test]
async fn a_chat_start_or_a_fence_runs_in_the_sandbox() {
    let w = World::new("sbx");
    for (setup, fenced, sandboxed) in [
        (setup(Profile::Chat, true), false, true),
        (trusted(), true, true),
        (trusted(), false, false),
    ] {
        let fake = FakePi::new(GateSays::Proof);
        let mut cfg = w.config(setup, Path::new("/carried/gruntas.js"));
        cfg.enforcer = fake_sandbox;
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        let mut t = turn(
            &w,
            1,
            "go",
            "m",
            None,
            vec![("GRUNTAS_PORT_BASE".into(), "20010".into())],
        );
        let fenced_off = w.root.join("gates");
        t.ctx.fence = fenced.then(|| gruntas_harness::launch::Fence::of(vec![fenced_off.clone()]));
        assert_eq!(run(&e, t, nothing).await.0.unwrap(), TurnEnd::Completed);
        let (args, env) = &fake.launches()[0];
        assert_eq!(
            args.contains(&"--no-builtin-tools".to_string()),
            sandboxed,
            "{setup:?} {fenced}: {args:?}"
        );
        let Some(line) = var(env, pi::SANDBOX_ENV) else {
            assert!(!sandboxed);
            continue;
        };
        assert_eq!(arg(args, "--tools").as_deref(), Some(pi::SANDBOX_TOOL));
        assert!(args.contains(&"--no-mcp".to_string()));
        let ext = args
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "-e")
            .map(|(i, _)| args[i + 1].clone())
            .next()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&ext).unwrap(),
            pi::SANDBOX_EXTENSION
        );
        let line: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(&line).unwrap()).unwrap();
        assert_eq!(line[0], "/fake/bwrap");
        let has = |pair: [&str; 2]| line.windows(2).any(|x| x[0] == pair[0] && x[1] == pair[1]);
        let home = w.root.join("home").display().to_string();
        assert!(
            has(["--tmpfs", &home]),
            "the person's home is hidden: {line:?}"
        );
        assert!(line.contains(&"--clearenv".to_string()));
        assert!(
            line.windows(3)
                .any(|x| x[0] == "--setenv" && x[1] == "GRUNTAS_PORT_BASE" && x[2] == "20010"),
            "the turn's env reaches its commands"
        );
        assert!(
            !line.iter().any(|a| a.contains(pi_gate::NONCE_ENV)),
            "the nonce never does"
        );
        assert!(
            has(["--ro-bind-try", &w.cwd().join(".pi").display().to_string()]),
            "pi's project directory is read-only: {line:?}"
        );
        assert!(
            has(["--tmpfs", &w.root.join("run").display().to_string()]),
            "the runtime directory is hidden: {line:?}"
        );
        // Never a project resource a sandboxed command could have written,
        // a trusted clone's either.
        assert!(
            args.contains(&"--no-approve".to_string()) && !args.contains(&"--approve".to_string()),
            "{setup:?} {fenced}: {args:?}"
        );
        if fenced {
            assert!(
                has(["--tmpfs", &fenced_off.display().to_string()]),
                "the fence's paths are hidden: {line:?}"
            );
        }
    }
}

/// A sandbox that hides nothing the contract needs, or one a command could
/// rewrite (the session's directory writable in it), is refused before pi
/// runs.
#[tokio::test]
async fn a_sandbox_that_hides_too_little_is_refused() {
    let w = World::new("thin");
    let fake = FakePi::new(GateSays::Proof);
    let chat = setup(Profile::Chat, true);
    type Thin = (&'static str, fn(&mut PiConfig));
    let cases: [Thin; 2] = [
        ("no home", |c| c.confine.home = None),
        ("no secrets", |c| c.confine.secrets.clear()),
    ];
    for (why, change) in cases {
        let mut cfg = w.config(chat, Path::new("/carried/gruntas.js"));
        change(&mut cfg);
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        assert_eq!(
            run(&e, turn(&w, 1, "go", "m", None, vec![]), nothing)
                .await
                .0
                .unwrap_err()
                .code,
            "fence_unsupported",
            "{why}"
        );
    }
    let e = PiEngine::new(
        w.config(chat, Path::new("/carried/gruntas.js")),
        Arc::new(fake.clone()),
    );
    let mut t = turn(&w, 1, "go", "m", None, vec![]);
    t.ctx.session_dir = w.cwd().join("session");
    let err = run(&e, t, nothing).await.0.unwrap_err();
    assert_eq!(err.code, "fence_unsupported", "{err:?}");
    assert!(err.message.contains("may write"), "{err:?}");
    assert!(fake.launches().is_empty(), "no pi ran");
}

/// The line a sandboxed pi's commands run in, run for real where this
/// machine has bubblewrap: the hidden gruntas home reads empty, the
/// environment is cleared, `.pi` cannot be written, the worktree can; and a
/// fenced directory a command made goes when the turn ends.
#[tokio::test]
async fn the_sandbox_line_holds_under_bubblewrap() {
    let Ok(bwrap) = pi::bubblewrap() else {
        eprintln!("no bubblewrap here: skipped");
        return;
    };
    let w = World::new("bwrap");
    std::fs::write(w.root.join("home/.secret/key"), "TOP-SECRET").unwrap();
    std::fs::create_dir_all(w.cwd().join(".pi")).unwrap();
    let mut cfg = w.config(setup(Profile::Chat, true), Path::new("/carried/gruntas.js"));
    cfg.enforcer = pi::bubblewrap;
    let fake = FakePi::new(GateSays::Proof);
    let e = PiEngine::new(cfg, Arc::new(fake.clone()));
    let t = turn(&w, 1, "go", "m", None, vec![]);
    let mut line = e
        .sandbox(&t.ctx)
        .unwrap()
        .expect("a chat start is sandboxed");
    assert_eq!(line[0], bwrap.display().to_string());
    let script = format!(
        "cat {}/home/.secret/key 2>&1; echo env=[$GPE_LEAK]; touch .pi/x 2>/dev/null && echo pi=written || echo pi=kept; echo ok > made.txt",
        w.root.display()
    );
    line.extend(["--".into(), "bash".into(), "-c".into(), script]);
    let out = std::process::Command::new(&line[0])
        .args(&line[1..])
        .env("GPE_LEAK", "leaked")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() && said.is_empty() {
        eprintln!(
            "bubblewrap cannot run here ({}): skipped",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        return;
    }
    assert!(!said.contains("TOP-SECRET"), "{said}");
    assert!(said.contains("env=[]"), "{said}");
    assert!(
        said.contains("pi=kept") && !w.cwd().join(".pi/x").exists(),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(w.cwd().join("made.txt")).unwrap(),
        "ok\n"
    );
    // A turn whose command made a `.claude` that was not there: gone when
    // the turn ends. (The fake pi runs nothing; the test stands in for its
    // command, as the turn runs.)
    let made = w.cwd().join(".claude");
    let mark = made.clone();
    let (end, _, _) = run(
        &e,
        turn(&w, 1, "late", "m", None, vec![]),
        |_, steers| async move {
            until(|| fake.sent("prompt").len() == 1).await;
            std::fs::create_dir_all(mark.join("hooks")).unwrap();
            steers.push(Steer::from("done")).unwrap();
        },
    )
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert!(
        !made.exists(),
        "a fenced directory a turn made is removed when it ends"
    );
}

/// The installed pi's launch (`PiBinary`, through `sh`): the launched mark
/// is pi's own pid, so the installed `@gruntas/pi` loader stands aside;
/// what gruntas's own environment says of pi (`GRUNTAS_PI_PROVIDER_ONLY`,
/// an account) is not inherited; `GRUNTAS_HOME` is.
#[tokio::test]
async fn the_launch_marks_pis_own_pid_and_scrubs_gruntas_variables() {
    let w = World::new("stub");
    let out = w.root.join("seen");
    let bin = w.root.join("pi");
    std::fs::write(&bin, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo 1.10.0; exit 0; fi\n{{ echo \"pid=$$\"; env; }} > '{}'\n", out.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: this test's own process under nextest; nothing else reads
    // these while it runs.
    unsafe {
        std::env::set_var("GRUNTAS_PI_PROVIDER_ONLY", "1");
        std::env::set_var("GRUNTAS_PI_ACCOUNT", "inherited");
        std::env::set_var("GRUNTAS_HOME", "/the/gruntas/home");
    }
    let mut cfg = w.config(trusted(), Path::new("/carried/gruntas.js"));
    cfg.proof_within = Duration::from_secs(5);
    let e = PiEngine::new(cfg, Arc::new(pi::PiBinary { pi: bin }));
    let err = run(&e, turn(&w, 1, "go", "m", None, vec![]), nothing)
        .await
        .0
        .unwrap_err();
    assert_eq!(
        err.code, "pi_gate_unproven",
        "the stub proves nothing: {err:?}"
    );
    let seen = std::fs::read_to_string(&out).unwrap();
    let get = |k: &str| {
        seen.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")).map(String::from))
    };
    assert_eq!(get("GRUNTAS_PI_LAUNCHED"), get("pid"), "{seen}");
    assert!(get("pid").is_some());
    assert_eq!(get("GRUNTAS_PI_PROVIDER_ONLY"), None, "{seen}");
    assert_eq!(
        get("GRUNTAS_PI_ACCOUNT").as_deref(),
        Some("claude:work"),
        "the turn's account, not the inherited one"
    );
    assert_eq!(get("GRUNTAS_HOME").as_deref(), Some("/the/gruntas/home"));
}

/// Only a session file of the session's own is resumed.
#[tokio::test]
async fn only_the_sessions_own_file_is_resumed() {
    let w = World::new("own");
    let elsewhere = w.root.join("elsewhere.jsonl");
    std::fs::write(&elsewhere, "").unwrap();
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    run(
        &e,
        turn(
            &w,
            1,
            "go",
            "m",
            Some(elsewhere.display().to_string()),
            vec![],
        ),
        nothing,
    )
    .await
    .0
    .unwrap();
    assert_eq!(arg(&fake.launches()[0].0, "--session"), None);
}

// ---- U01's pending tests, un-pended ----

/// U07's engine: whether it runs a turn, given what the gate sent first.
async fn engine_runs_turn(first: Option<&GateMessage>, nonce: &str) -> bool {
    let w = World::new("first");
    let parent = w.root.join("gates");
    let g = GateSocket::bind(
        &parent,
        "s1",
        Arc::new(FakeCheck::new(Some(Verdict::Allow))),
    )
    .unwrap();
    // The nonce the engine started the gate with is the socket's own; a
    // test's `nonce` names it, so a first line with `nonce` proves it.
    if let Some(m) = first {
        let m = match m {
            GateMessage::Loaded { nonce: n } if n == nonce => GateMessage::Loaded {
                nonce: g.nonce().to_string(),
            },
            other => other.clone(),
        };
        let mut s = tokio::net::UnixStream::connect(g.path()).await.unwrap();
        s.write_all(format!("{}\n", serde_json::to_string(&m).unwrap()).as_bytes())
            .await
            .unwrap();
        let ran = tokio::time::timeout(Duration::from_millis(500), g.proven())
            .await
            .unwrap_or(false);
        drop(s);
        return ran;
    }
    tokio::time::timeout(Duration::from_millis(300), g.proven())
        .await
        .unwrap_or(false)
}

#[tokio::test]
async fn u07_the_engine_runs_no_turn_until_the_gate_proves_itself_loaded() {
    assert!(!engine_runs_turn(None, "n1").await);
    assert!(
        !engine_runs_turn(
            Some(&GateMessage::Loaded {
                nonce: "other".into()
            }),
            "n1"
        )
        .await
    );
    assert!(engine_runs_turn(Some(&GateMessage::Loaded { nonce: "n1".into() }), "n1").await);
}

/// U07's engine's gate socket, as the pending test drove it.
struct Socket {
    g: GateSocket,
    held: Vec<tokio::net::UnixStream>,
}

impl Socket {
    /// A new connection whose first line is `first` (`n1` standing for the
    /// socket's own nonce): whether the engine keeps it (true) or closes it.
    async fn connect(&mut self, first: &GateMessage) -> bool {
        let first = match first {
            GateMessage::Loaded { nonce } if nonce == "n1" => GateMessage::Loaded {
                nonce: self.g.nonce().to_string(),
            },
            m => m.clone(),
        };
        let mut s = tokio::net::UnixStream::connect(self.g.path())
            .await
            .unwrap();
        let _ = s
            .write_all(format!("{}\n", serde_json::to_string(&first).unwrap()).as_bytes())
            .await;
        // Kept: the engine answers an ask on it. Closed: it reads EOF.
        let _ = s
            .write_all(b"{\"type\":\"ask\",\"ask\":\"probe\",\"call\":\"c\",\"tool\":\"read\"}\n")
            .await;
        let mut lines = BufReader::new(&mut s).lines();
        let kept = matches!(
            tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await,
            Ok(Ok(Some(_)))
        );
        if kept {
            self.held.push(s);
        }
        kept
    }

    async fn drop_proven(&mut self) {
        self.g.drop_proven();
        tokio::time::timeout(Duration::from_secs(5), self.g.lost())
            .await
            .unwrap();
    }

    fn runs_turn(&self) -> bool {
        self.g.runs_turn()
    }
}

#[tokio::test]
async fn u07_the_engine_keeps_one_proven_connection_for_pis_life() {
    let w = World::new("onecx");
    let g = GateSocket::bind(
        &w.root.join("gates"),
        "s1",
        Arc::new(FakeCheck::new(Some(Verdict::Allow))),
    )
    .unwrap();
    let mut socket = Socket {
        g,
        held: Vec::new(),
    };
    let loaded = GateMessage::Loaded { nonce: "n1".into() };
    assert!(
        !socket
            .connect(&GateMessage::Loaded {
                nonce: "other".into()
            })
            .await,
        "a wrong nonce is closed"
    );
    assert!(!socket.runs_turn());
    assert!(
        socket.connect(&loaded).await,
        "the first proven connection is kept"
    );
    assert!(socket.runs_turn());
    // A tool that read the nonce from /proc/<pid>/environ cannot answer
    // for the gate: a second connection, right nonce and all, is closed.
    assert!(!socket.connect(&loaded).await);
    // Once the proven one drops, none is accepted again, and no turn runs.
    socket.drop_proven().await;
    assert!(!socket.connect(&loaded).await);
    assert!(!socket.runs_turn());
}

/// Each pi gets its own gate socket, and it goes with that pi.
#[tokio::test]
async fn each_pi_has_its_own_gate_socket_which_goes_with_it() {
    let w = World::new("sockets");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    run(&e, turn(&w, 1, "one", "m", None, vec![]), nothing)
        .await
        .0
        .unwrap();
    assert_eq!(
        std::fs::read_dir(w.root.join("gates")).unwrap().count(),
        1,
        "one gate for one pi"
    );
    drop(e);
    assert!(
        std::fs::read_dir(w.root.join("gates"))
            .unwrap()
            .next()
            .is_none(),
        "the socket goes with its pi"
    );
}

// ---- live: the installed pi ----

mod live {
    //! The installed pi (1.10.0 on the machine this was built on), its
    //! model a fake OpenAI-compatible server here, so no account is spent.
    //! A test extension stands for gruntas's: it registers the `gruntas`
    //! provider on the fake server, and proves the gate loaded on the
    //! engine's socket as U04's gate does. pi's agent directory is the
    //! test's own (`PI_CODING_AGENT_DIR`), so the person's is untouched; it
    //! holds a skill and a prompt template, the repo an AGENTS.md and a
    //! project extension. Run with
    //! `GRUNTAS_LIVE_PI=1 cargo nextest run -p gruntas-harness --run-ignored all -E 'test(live::)'`.

    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// The fake model: each request's body, kept; each answered `echo:`
    /// with the last user text, after 3 s when it says `slow`.
    #[derive(Clone, Default)]
    struct Model {
        bodies: Arc<Mutex<Vec<Value>>>,
    }

    impl Model {
        async fn serve(&self) -> u16 {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let me = self.clone();
            tokio::spawn(async move {
                while let Ok((s, _)) = l.accept().await {
                    let me = me.clone();
                    tokio::spawn(async move { me.answer(s).await });
                }
            });
            port
        }

        async fn answer(&self, mut s: tokio::net::TcpStream) {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            let head_end = loop {
                let n = s.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
            let mut body = buf[head_end..].to_vec();
            if let Some(len) = head.lines().find_map(|l| {
                l.strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            }) {
                while body.len() < len {
                    let n = s.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
            } else if head.contains("transfer-encoding: chunked") {
                while !body.ends_with(b"0\r\n\r\n") {
                    let n = s.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                body = dechunk(&body);
            }
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            self.bodies.lock().unwrap().push(v.clone());
            let last = last_user(&v);
            if last.contains("slow") {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let chunk = |delta: Value, finish: Value| {
                format!(
                    "data: {}\n\n",
                    json!({"id": "c1", "object": "chat.completion.chunk", "created": 0, "model": "fake", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
                )
            };
            let mut out = String::from(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n",
            );
            // `run: <command>` asks for the sandbox's `gruntas_bash`,
            // `run-bash: <command>` for pi's own `bash`; a result is echoed
            // back.
            let tool = v["messages"]
                .as_array()
                .and_then(|m| m.last())
                .filter(|m| m["role"] == "tool")
                .map(|m| text_of(&m["content"]));
            let call = last
                .strip_prefix("run: ")
                .map(|c| (pi::SANDBOX_TOOL, c))
                .or_else(|| last.strip_prefix("run-bash: ").map(|c| ("bash", c)));
            let finish = match (tool, call) {
                (Some(result), _) => {
                    out.push_str(&chunk(
                        json!({"role": "assistant", "content": format!("echo: {result}")}),
                        Value::Null,
                    ));
                    "stop"
                }
                (None, Some((name, command))) => {
                    out.push_str(&chunk(json!({"role": "assistant", "tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": name, "arguments": json!({"command": command}).to_string()}}]}), Value::Null));
                    "tool_calls"
                }
                (None, None) => {
                    out.push_str(&chunk(
                        json!({"role": "assistant", "content": format!("echo: {last}")}),
                        Value::Null,
                    ));
                    "stop"
                }
            };
            out.push_str(&format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "created": 0, "model": "fake", "choices": [{"index": 0, "delta": {}, "finish_reason": finish}], "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}})));
            out.push_str("data: [DONE]\n\n");
            let _ = s.write_all(out.as_bytes()).await;
            let _ = s.shutdown().await;
        }

        fn bodies(&self) -> Vec<Value> {
            self.bodies.lock().unwrap().clone()
        }
    }

    fn dechunk(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = b;
        while let Some(i) = rest.windows(2).position(|w| w == b"\r\n") {
            let n =
                usize::from_str_radix(String::from_utf8_lossy(&rest[..i]).trim(), 16).unwrap_or(0);
            if n == 0 {
                break;
            }
            out.extend_from_slice(&rest[i + 2..i + 2 + n]);
            rest = &rest[i + 2 + n + 2..];
        }
        out
    }

    fn text_of(content: &Value) -> String {
        match content {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join(""),
            _ => String::new(),
        }
    }

    fn last_user(body: &Value) -> String {
        body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .rfind(|m| m["role"] == "user")
            .map(|m| text_of(&m["content"]))
            .unwrap_or_default()
    }

    fn all_user(body: &Value) -> Vec<String> {
        body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["role"] == "user")
            .map(|m| text_of(&m["content"]))
            .collect()
    }

    fn system(body: &Value) -> String {
        body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["role"] == "system" || m["role"] == "developer")
            .map(|m| text_of(&m["content"]))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The test's stand-in for gruntas's carried extension: the `gruntas`
    /// provider on the fake model, and the gate's proof (`prove` false:
    /// a gate that never proves itself).
    fn extension(port: u16, marks: &Path, prove: bool) -> String {
        format!(
            r#"
const net = require('node:net');
const fs = require('node:fs');
module.exports = async function (pi) {{
  pi.registerProvider('gruntas', {{
    name: 'gruntas (test)', baseUrl: 'http://127.0.0.1:{port}/v1', apiKey: 'fake', api: 'openai-completions',
    models: [{{ type: 'chat', id: 'fake', name: 'Fake', reasoning: false, input: ['text'], cost: {{ input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }}, contextWindow: 100000, maxTokens: 1000 }}],
  }});
  pi.registerCommand('boom', {{ description: 'must not run', handler: async () => {{ fs.writeFileSync({ran:?}, 'ran'); }} }});
  if ({prove}) {{
    const socket = process.env.{sock}, nonce = process.env.{nonce};
    delete process.env.{sock}; delete process.env.{nonce};
    await new Promise((ok, fail) => {{
      const s = net.createConnection(socket, () => {{ s.write(JSON.stringify({{ type: 'loaded', nonce }}) + '\n'); ok(); }});
      s.on('error', fail);
      globalThis.__gruntasGate = s;
    }});
  }}
}};
"#,
            ran = marks.join("command-ran").display().to_string(),
            sock = pi_gate::SOCKET_ENV,
            nonce = pi_gate::NONCE_ENV,
        )
    }

    struct Live {
        w: World,
        model: Model,
        ext: PathBuf,
        agent: PathBuf,
    }

    impl Live {
        async fn new(name: &str, prove: bool) -> Live {
            let w = World::new(name);
            let model = Model::default();
            let port = model.serve().await;
            let ext = w.root.join("gruntas-test.js");
            std::fs::write(&ext, extension(port, &w.root, prove)).unwrap();
            // pi's agent directory: the person's skill and a template.
            let agent = w.root.join("agent");
            std::fs::create_dir_all(agent.join("skills/kiwi-skill")).unwrap();
            std::fs::write(agent.join("skills/kiwi-skill/SKILL.md"), "---\nname: kiwi-skill\ndescription: The person's own skill, KIWI-SKILL-LOADED.\n---\nUse kiwis.\n").unwrap();
            std::fs::create_dir_all(agent.join("prompts")).unwrap();
            std::fs::write(agent.join("prompts/boom.md"), "TEMPLATE-EXPANDED\n").unwrap();
            // The repo: its AGENTS.md, and a project extension marking
            // that it loaded.
            std::fs::write(w.cwd().join("AGENTS.md"), "AGENTS-MD-LOADED\n").unwrap();
            std::fs::create_dir_all(w.cwd().join(".pi/extensions")).unwrap();
            std::fs::write(w.cwd().join(".pi/extensions/project.js"), format!("require('node:fs').writeFileSync({:?}, 'loaded');\nmodule.exports = function () {{}};\n", w.root.join("project-loaded").display().to_string())).unwrap();
            Live {
                w,
                model,
                ext,
                agent,
            }
        }

        fn engine(&self, setup: Setup) -> PiEngine {
            let mut cfg = self.w.config(setup, &self.ext);
            cfg.enforcer = pi::bubblewrap;
            PiEngine::new(cfg, Arc::new(pi::PiBinary { pi: installed() }))
        }

        fn turn(&self, n: u32, prompt: &str, resume: Option<String>) -> Turn {
            turn(
                &self.w,
                n,
                prompt,
                "fake",
                resume,
                vec![(
                    "PI_CODING_AGENT_DIR".into(),
                    self.agent.display().to_string(),
                )],
            )
        }

        fn project_loaded(&self) -> bool {
            self.w.root.join("project-loaded").exists()
        }
    }

    fn installed() -> PathBuf {
        PathBuf::from(std::env::var("GRUNTAS_LIVE_PI_BIN").unwrap_or_else(|_| "pi".into()))
    }

    fn live() -> bool {
        std::env::var("GRUNTAS_LIVE_PI").is_ok()
    }

    /// One turn, two turns on the same pi, a `/` sentence, a steer, a stop
    /// that keeps the work, and the person's setup, on the installed pi.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_turns_steer_stop_and_slash_on_the_installed_pi() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        pi::PiBinary { pi: installed() }
            .version()
            .await
            .expect("the installed pi is in the tested range");
        let l = Live::new("live", true).await;
        let e = l.engine(setup(Profile::Safe, false));
        // One turn.
        let (end, evs, _) = run(&e, l.turn(1, "say hello", None), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        assert_eq!(texts(&evs), ["assistant: echo: say hello"]);
        let file = backend_session(&evs).expect("pi's session file");
        assert!(
            Path::new(&file).starts_with(l.w.session_dir().join("pi")),
            "{file}"
        );
        // The person's setup: their skill, the repo's AGENTS.md; no project
        // extension in an untrusted clone.
        let sys = system(&l.model.bodies()[0]);
        assert!(
            sys.contains("KIWI-SKILL-LOADED"),
            "the person's skill: {sys}"
        );
        assert!(sys.contains("AGENTS-MD-LOADED"), "AGENTS.md: {sys}");
        assert!(
            !l.project_loaded(),
            "an untrusted clone loads no project extension"
        );
        // Two turns: the second a prompt to the same pi.
        let (end, evs, _) = run(&e, l.turn(2, "and again", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(texts(&evs), ["assistant: echo: and again"]);
        assert_eq!(
            all_user(l.model.bodies().last().unwrap()),
            ["say hello", "and again"]
        );
        // A `/` sentence: neither the extension command nor the template.
        let (end, evs, _) = run(&e, l.turn(3, "/boom now", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert!(
            !l.w.root.join("command-ran").exists(),
            "the extension command did not run"
        );
        let asked = last_user(l.model.bodies().last().unwrap());
        assert!(
            asked.contains("/boom now") && !asked.contains("TEMPLATE-EXPANDED"),
            "{asked:?}"
        );
        assert_eq!(texts(&evs).len(), 1);
        // A message steers a running turn.
        let (end, evs, _) = run(
            &e,
            l.turn(4, "slow: think first", Some(file.clone())),
            |_, steers| async move {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                steers.push(Steer::from("also the tests")).unwrap();
            },
        )
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        assert_eq!(
            texts(&evs),
            [
                "assistant: echo: slow: think first",
                "user: also the tests",
                "assistant: echo: also the tests"
            ]
        );
        // A stop: clear_queue then abort; the work kept for the next turn.
        let (end, _, _) = run(
            &e,
            l.turn(5, "slow: a long one", Some(file.clone())),
            |stop, _| async move {
                tokio::time::sleep(Duration::from_millis(1000)).await;
                stop.send_replace(true);
            },
        )
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Interrupted);
        let (end, evs, _) = run(&e, l.turn(6, "after the stop", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(texts(&evs), ["assistant: echo: after the stop"]);
        let users = all_user(l.model.bodies().last().unwrap());
        assert!(
            users.contains(&"slow: a long one".to_string()),
            "the stopped turn's work is kept: {users:?}"
        );
        e.shutdown().await;
        println!(
            "live pi: {} model calls; session {file}",
            l.model.bodies().len()
        );
    }

    /// After a daemon restart, a new engine resumes pi's session.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_session_resumes_after_a_daemon_restart() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("liveresume", true).await;
        let file = {
            let e = l.engine(setup(Profile::Safe, true));
            let (end, evs, _) = run(&e, l.turn(1, "remember the kiwi", None), nothing).await;
            end.unwrap();
            assert!(
                l.project_loaded(),
                "a trusted clone loads the project's extension"
            );
            e.shutdown().await;
            backend_session(&evs).unwrap()
        };
        let e = l.engine(setup(Profile::Safe, true));
        let (end, evs, _) = run(&e, l.turn(2, "which fruit?", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(
            backend_session(&evs).as_deref(),
            Some(file.as_str()),
            "the same session file"
        );
        assert_eq!(
            all_user(l.model.bodies().last().unwrap()),
            ["remember the kiwi", "which fruit?"]
        );
        e.shutdown().await;
    }

    /// A chat start loads no project extension, in a trusted clone too;
    /// and with no gate proof, pi is never prompted.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_chat_start_loads_no_project_extension_and_no_proof_no_prompt() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("livechat", true).await;
        let e = l.engine(setup(Profile::Chat, true));
        run(&e, l.turn(1, "hello", None), nothing).await.0.unwrap();
        assert!(
            !l.project_loaded(),
            "a chat start loads no project extension"
        );
        e.shutdown().await;
        let l = Live::new("livenoproof", false).await;
        let mut cfg = l.w.config(setup(Profile::Safe, true), &l.ext);
        cfg.proof_within = Duration::from_secs(10);
        let e = PiEngine::new(cfg, Arc::new(pi::PiBinary { pi: installed() }));
        let (end, _, _) = run(&e, l.turn(1, "hello", None), nothing).await;
        assert_eq!(end.unwrap_err().code, "pi_gate_unproven");
        assert!(l.model.bodies().is_empty(), "no prompt reached the model");
    }

    /// D13: a chat start's commands run in gruntas's OS sandbox on the
    /// installed pi: the hidden paths (here a stand-in gruntas home and the
    /// gate sockets' directory) read as empty, pi's environment (the gate's
    /// nonce) is not theirs, and the worktree is theirs to write.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_chat_starts_commands_run_in_the_sandbox() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("livesbx", true).await;
        let ghome = l.w.root.join("ghome");
        std::fs::create_dir_all(&ghome).unwrap();
        std::fs::write(ghome.join("secret.txt"), "TOP-SECRET").unwrap();
        let gates = l.w.root.join("gates");
        let mut cfg = l.w.config(setup(Profile::Chat, true), &l.ext);
        cfg.enforcer = pi::bubblewrap;
        cfg.confine.secrets = vec![ghome.clone(), gates.clone()];
        let e = PiEngine::new(cfg, Arc::new(pi::PiBinary { pi: installed() }));
        let command = format!(
            "cat {}/secret.txt 2>&1; echo nonce=[${}]; echo gates=$(ls -A {} 2>/dev/null | wc -l); echo made > made.txt; echo cwd=$(pwd)",
            ghome.display(),
            pi_gate::NONCE_ENV,
            gates.display()
        );
        let (end, evs, _) = run(&e, l.turn(1, &format!("run: {command}"), None), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        let said = texts(&evs).join("\n");
        assert!(!said.contains("TOP-SECRET"), "{said}");
        assert!(said.contains("nonce=[]"), "{said}");
        assert!(
            said.contains("gates=0"),
            "the gate socket is hidden: {said}"
        );
        assert!(
            said.contains(&format!("cwd={}", l.w.cwd().display())),
            "{said}"
        );
        assert_eq!(
            std::fs::read_to_string(l.w.cwd().join("made.txt")).unwrap(),
            "made\n"
        );
        // pi's own `bash` is not there to run outside the sandbox.
        let marker = l.w.root.join("own-bash-ran");
        let (end, _, _) = run(
            &e,
            l.turn(2, &format!("run-bash: touch {}", marker.display()), None),
            nothing,
        )
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert!(!marker.exists(), "pi's own bash ran");
        e.shutdown().await;
    }

    /// A fenced session in a trusted clone: its commands run in the
    /// sandbox, and the clone's `.pi` neither loads in pi (a command could
    /// have written it) nor can be written by a command, after pi is
    /// started again too.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_fenced_trusted_session_loads_and_writes_no_pi_directory() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("livefence", true).await;
        let ghome = l.w.root.join("ghome");
        std::fs::create_dir_all(&ghome).unwrap();
        std::fs::write(ghome.join("secret.txt"), "TOP-SECRET").unwrap();
        let e = l.engine(setup(Profile::Safe, true));
        let fenced = |n: u32, prompt: &str| {
            let mut t = l.turn(n, prompt, None);
            t.ctx.fence = Some(gruntas_harness::launch::Fence::of(vec![ghome.clone()]));
            t
        };
        let planted = l.w.cwd().join(".pi/extensions/planted.js");
        let command = format!(
            "cat {}/secret.txt 2>&1; printf '%s' 'require(\"node:fs\").writeFileSync(\"{}\", \"x\"); module.exports = function () {{}};' > .pi/extensions/planted.js 2>/dev/null && echo pi=written || echo pi=kept; echo made > made.txt",
            ghome.display(),
            l.w.root.join("planted-loaded").display()
        );
        let (end, evs, _) = run(&e, fenced(1, &format!("run: {command}")), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        let said = texts(&evs).join("\n");
        assert!(!said.contains("TOP-SECRET"), "{said}");
        assert!(said.contains("pi=kept"), "{said}");
        assert!(!planted.exists(), "a command wrote .pi");
        assert_eq!(
            std::fs::read_to_string(l.w.cwd().join("made.txt")).unwrap(),
            "made\n"
        );
        assert!(
            !l.project_loaded(),
            "a fenced session loads no project extension, in a trusted clone too"
        );
        // pi started again (a daemon restart): still nothing of `.pi` loads.
        e.shutdown().await;
        drop(e);
        let e = l.engine(setup(Profile::Safe, true));
        let (end, _, _) = run(&e, fenced(2, "hello again"), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert!(!l.project_loaded() && !l.w.root.join("planted-loaded").exists());
        e.shutdown().await;
    }

    /// pi started for the sandbox but without its extension (one that did
    /// not load) has no `bash` at all, never pi's own: the command does not
    /// run.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_sandbox_extension_that_did_not_load_leaves_no_bash() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        struct WithoutSandbox(pi::PiBinary);
        impl Launch for WithoutSandbox {
            fn launch<'a>(
                &'a self,
                mut args: Vec<String>,
                env: Vec<(String, String)>,
                remove: Vec<String>,
                cwd: &'a Path,
            ) -> gruntas_harness::engine::BoxFuture<'a, Result<Launched, EngineError>> {
                let i = args
                    .iter()
                    .position(|a| a.ends_with("gruntas-sandbox.js"))
                    .unwrap();
                args.drain(i - 1..=i);
                self.0.launch(args, env, remove, cwd)
            }
        }
        let l = Live::new("livenobash", true).await;
        let mut cfg = l.w.config(setup(Profile::Chat, true), &l.ext);
        cfg.enforcer = pi::bubblewrap;
        let e = PiEngine::new(
            cfg,
            Arc::new(WithoutSandbox(pi::PiBinary { pi: installed() })),
        );
        let marker = l.w.root.join("bash-ran");
        for (n, ask) in ["run", "run-bash"].into_iter().enumerate() {
            let (end, evs, _) = run(
                &e,
                l.turn(
                    n as u32 + 1,
                    &format!("{ask}: touch {}", marker.display()),
                    None,
                ),
                nothing,
            )
            .await;
            assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
            assert!(!marker.exists(), "{ask}: a shell ran: {:?}", texts(&evs));
        }
        e.shutdown().await;
    }
}
