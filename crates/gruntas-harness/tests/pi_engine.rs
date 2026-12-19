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
use gruntas_client::direction::Profile;
use gruntas_harness::engine::{Engine, EngineError, EngineEvent, HistoryItem, Steer, Steers, TurnContext, TurnEnd};
use gruntas_harness::pi::gate::GateSocket;
use gruntas_harness::pi::{self, Launch, Launched, PiConfig, PiEngine, Setup};
use gruntas_harness::protocol::{BudgetLimits, Item, ModelRef, PermissionMode};
use serde_json::{json, Value};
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
        for d in ["session", "repo", "gates"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        World { root: root.canonicalize().unwrap() }
    }

    fn session_dir(&self) -> PathBuf {
        self.root.join("session")
    }

    fn cwd(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn config(&self, setup: Setup, extension: &Path) -> PiConfig {
        PiConfig { account: "claude:work".into(), setup, extension: extension.to_path_buf(), gates: self.root.join("gates"), check: Arc::new(FakeCheck::new(Some(Verdict::Allow))), proof_within: Duration::from_secs(20) }
    }
}

/// One turn's context, its stop switch and its steering queue.
struct Turn {
    ctx: TurnContext,
    stop: watch::Sender<bool>,
    steers: Steers,
}

fn turn(w: &World, n: u32, prompt: &str, model: &str, backend_session: Option<String>, env: Vec<(String, String)>) -> Turn {
    let (stop, cancel) = watch::channel(false);
    let steers = Steers::default();
    let session_id = "0190f3c2-0000-7000-8000-00000000d107";
    let ctx = TurnContext {
        session_id: session_id.into(),
        turn_id: format!("t{n}"),
        model: ModelRef { instance: "claude:work".into(), model: model.into() },
        history: vec![HistoryItem { item: Item::UserText { text: prompt.into(), images: vec![], origin: None }, response: None }],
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
        budget: gruntas_harness::budget::Budget::new(BudgetLimits::default(), session_id, &w.root, Arc::new(|_: &str, _: &str, _: &_| None), "anthropic", model, &[]),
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
async fn run<F: std::future::Future<Output = ()>>(engine: &PiEngine, t: Turn, during: impl FnOnce(watch::Sender<bool>, Steers) -> F) -> (Result<TurnEnd, EngineError>, Vec<EngineEvent>, Steers) {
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
            EngineEvent::ItemCompleted { item: Item::AssistantText { text }, .. } => Some(format!("assistant: {text}")),
            EngineEvent::ItemCompleted { item: Item::UserText { text, .. }, .. } => Some(format!("user: {text}")),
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
    seen: Arc<Mutex<Seen>>,
}

impl FakePi {
    fn new(gate: GateSays) -> FakePi {
        FakePi { gate, hold_steers: false, seen: Arc::default() }
    }

    fn commands(&self) -> Vec<String> {
        self.seen.lock().unwrap().commands.iter().map(|c| c["type"].as_str().unwrap_or_default().to_string()).collect()
    }

    fn sent(&self, kind: &str) -> Vec<String> {
        self.seen.lock().unwrap().commands.iter().filter(|c| c["type"] == kind).map(|c| c["message"].as_str().unwrap_or_default().to_string()).collect()
    }

    fn launches(&self) -> Vec<Started> {
        self.seen.lock().unwrap().launches.clone()
    }
}

impl Launch for FakePi {
    fn launch<'a>(&'a self, args: Vec<String>, env: Vec<(String, String)>, _remove: Vec<String>, _cwd: &'a Path) -> gruntas_harness::engine::BoxFuture<'a, Result<Launched, EngineError>> {
        Box::pin(async move {
            self.seen.lock().unwrap().launches.push((args.clone(), env.clone()));
            let (ours, theirs) = tokio::io::duplex(1 << 20);
            let (r, w) = tokio::io::split(ours);
            tokio::spawn(fake_pi(self.clone(), args, env, theirs));
            Ok(Launched { stdin: Box::new(w), stdout: Box::new(r), child: None })
        })
    }
}

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).map(|i| args[i + 1].clone())
}

/// pi 1.10 in RPC mode, as far as the engine drives it.
async fn fake_pi(me: FakePi, args: Vec<String>, env: Vec<(String, String)>, io: tokio::io::DuplexStream) {
    let var = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    // The gate, as it loads: one connection, held for pi's life.
    let _gate = match &me.gate {
        GateSays::Nothing => None,
        says => {
            let first = match says {
                GateSays::First(m) => m.clone(),
                _ => GateMessage::Loaded { nonce: var(pi_gate::NONCE_ENV) },
            };
            let mut s = tokio::net::UnixStream::connect(var(pi_gate::SOCKET_ENV)).await.unwrap();
            s.write_all(format!("{}\n", serde_json::to_string(&first).unwrap()).as_bytes()).await.unwrap();
            Some(s)
        }
    };
    // Its session file, in the session directory gruntas gave it.
    let file = match arg(&args, "--session") {
        Some(f) => PathBuf::from(f),
        None => PathBuf::from(arg(&args, "--session-dir").unwrap()).join("fake-session.jsonl"),
    };
    let (r, mut w) = tokio::io::split(io);
    let mut lines = BufReader::new(r).lines();
    let mut pi = FakeRun { me, file, queued: Vec::new(), running: false, settling: false };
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
            "get_state" => vec![ok("get_state", json!({"sessionFile": self.file.display().to_string(), "sessionId": "fake"}))],
            // pi runs a prompt starting with `/` as an extension command.
            "prompt" if text.starts_with('/') => {
                self.me.seen.lock().unwrap().ran_commands.push(text);
                vec![ok("prompt", json!({"disposition": "handled"}))]
            }
            "prompt" if self.running => {
                self.queued.push(text);
                vec![ok("prompt", json!({"disposition": "queued"}))]
            }
            "prompt" => {
                std::io::Write::write_all(&mut std::fs::OpenOptions::new().create(true).append(true).open(&self.file).unwrap(), format!("{text}\n").as_bytes()).unwrap();
                let mut out = vec![ok("prompt", json!({"disposition": "started"})), json!({"type": "agent_start"}), user(&text)];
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
            "clear_queue" => vec![ok("clear_queue", json!({"steering": std::mem::take(&mut self.queued), "followUp": []}))],
            "abort" => {
                let mut out = Vec::new();
                if std::mem::take(&mut self.running) {
                    out.push(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "partial"}], "stopReason": "aborted"}}));
                    out.push(json!({"type": "agent_settled", "aborted": true}));
                }
                out.push(json!({"id": id, "type": "response", "command": "abort", "success": true}));
                out
            }
            other => panic!("the fake pi was sent {other}"),
        }
    }
}

fn trusted() -> Setup {
    Setup { profile: Profile::Safe, trusted: true }
}

fn engine(w: &World, fake: &FakePi, setup: Setup) -> PiEngine {
    PiEngine::new(w.config(setup, Path::new("/carried/gruntas.js")), Arc::new(fake.clone()))
}

// ---- fake RPC ----

/// One turn: the gate proves itself, the prompt goes, pi's answer comes
/// back as items, and the turn ends at `agent_settled`.
#[tokio::test]
async fn one_turn() {
    let w = World::new("one");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(&e, turn(&w, 1, "fix the login test", "claude-opus-5-5", None, vec![]), nothing).await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(texts(&evs), ["assistant: echo: fix the login test"]);
    assert_eq!(fake.commands(), ["get_state", "prompt"]);
    let file = backend_session(&evs).expect("pi's session file is the backend session");
    assert!(Path::new(&file).starts_with(w.session_dir().join("pi")), "pi's session lives under gruntas: {file}");
    assert!(evs.iter().any(|e| matches!(e, EngineEvent::ResponseCompleted { usage, .. } if usage.input_tokens == 4)));
    let (args, env) = &fake.launches()[0];
    assert_eq!(arg(args, "--model").as_deref(), Some("gruntas/claude-opus-5-5"));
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
    let (end, evs, _) = run(&e, turn(&w, 2, "second", "m", file.clone(), vec![]), nothing).await;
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
    let (end, evs, _) = run(&e, turn(&w, 1, "/review the auth module", "m", None, vec![]), nothing).await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert!(fake.seen.lock().unwrap().ran_commands.is_empty(), "no command ran");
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
    let (end, evs, _) = run(&e, turn(&w, 1, "wait for me", "m", None, vec![]), |_, steers| async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        steers.push(Steer::from("/also check the logout path")).unwrap();
    })
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(fake.sent("steer"), [" /also check the logout path"], "a steer is text too");
    assert_eq!(texts(&evs), ["user: /also check the logout path", "assistant: took:  /also check the logout path"]);
    assert_eq!(fake.commands(), ["get_state", "prompt", "steer"]);
}

/// A steer pi queued as it settled is not left in pi's queue (an idle pi
/// runs none): taken back and sent as the next prompt, in the same turn.
#[tokio::test]
async fn a_steer_sent_as_pi_settles_is_not_lost() {
    let w = World::new("late");
    let fake = FakePi::new(GateSays::Proof);
    let e = engine(&w, &fake, trusted());
    let (end, evs, _) = run(&e, turn(&w, 1, "late", "m", None, vec![]), |_, steers| async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        steers.push(Steer::from("one more thing")).unwrap();
    })
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    assert_eq!(fake.commands(), ["get_state", "prompt", "steer", "clear_queue", "prompt"]);
    assert_eq!(texts(&evs), ["assistant: echo: late", "user: one more thing", "assistant: echo: one more thing"]);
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
    let (end, evs, steers) = run(&e, turn(&w, 1, "wait, then build it", "m", None, vec![]), |stop, steers| async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        steers.push(Steer::from("and the docs")).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        stop.send_replace(true);
    })
    .await;
    assert_eq!(end.unwrap(), TurnEnd::Interrupted);
    assert_eq!(fake.commands(), ["get_state", "prompt", "steer", "clear_queue", "abort"]);
    assert_eq!(steers.take().into_iter().map(|s| s.text).collect::<Vec<_>>(), ["and the docs"], "the undelivered steer is back in gruntas's queue");
    let file = backend_session(&evs).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("wait, then build it"), "the session is kept");
    let (end, evs, _) = run(&e, turn(&w, 2, "carry on", "m", Some(file), vec![]), nothing).await;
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
        let (end, evs, _) = run(&e, turn(&w, 1, "remember the kiwi", "m", None, vec![]), nothing).await;
        end.unwrap();
        e.shutdown().await;
        backend_session(&evs).unwrap()
    };
    let after = FakePi::new(GateSays::Proof);
    let e = engine(&w, &after, trusted());
    let (end, _, _) = run(&e, turn(&w, 2, "which fruit?", "m", Some(file.clone()), vec![]), nothing).await;
    assert_eq!(end.unwrap(), TurnEnd::Completed);
    let (args, _) = &after.launches()[0];
    assert_eq!(arg(args, "--session").as_deref(), Some(file.as_str()), "{args:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "remember the kiwi\nwhich fruit?\n");
}

/// R-DIR-8: an idle continue keeps the session's profile and account: the
/// same pi between turns, and a pi started again (after pi exited) with
/// the same setup, extensions and account.
#[tokio::test]
async fn an_idle_continue_keeps_its_profile_and_account() {
    let w = World::new("keep");
    for setup in [Setup { profile: Profile::Safe, trusted: true }, Setup { profile: Profile::Chat, trusted: true }] {
        let fake = FakePi::new(GateSays::Proof);
        let e = engine(&w, &fake, setup);
        let (_, evs, _) = run(&e, turn(&w, 1, "one", "m", None, vec![]), nothing).await;
        let file = backend_session(&evs);
        run(&e, turn(&w, 2, "two", "m", file.clone(), vec![]), nothing).await.0.unwrap();
        // A stopped turn, then an idle continue: still the same pi.
        let (end, _, _) = run(&e, turn(&w, 3, "wait", "m", file.clone(), vec![]), |stop, _| async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            stop.send_replace(true);
        })
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Interrupted);
        run(&e, turn(&w, 4, "after", "m", file.clone(), vec![]), nothing).await.0.unwrap();
        let launches = fake.launches();
        assert_eq!(launches.len(), 1, "{setup:?}: one pi across idle continues");
        let flags = |a: &[String]| a.iter().filter(|x| x.starts_with("--") && *x != "--session").cloned().collect::<Vec<_>>();
        let (first, env) = &launches[0];
        assert_eq!(first.contains(&"--approve".to_string()), setup.project_extensions());
        // A second engine for the session, as after a restart: the same
        // flags, account and model.
        let again = FakePi::new(GateSays::Proof);
        let e2 = engine(&w, &again, setup);
        run(&e2, turn(&w, 5, "five", "m", file, vec![]), nothing).await.0.unwrap();
        let (second, env2) = &again.launches()[0];
        assert_eq!(flags(first), flags(second), "{setup:?}");
        assert_eq!(arg(first, "--model"), arg(second, "--model"));
        let account = |env: &[(String, String)]| env.iter().find(|(k, _)| k == "GRUNTAS_PI_ACCOUNT").cloned();
        assert_eq!(account(env), account(env2));
    }
}

/// D9: an untrusted clone loads no project extension; a chat start loads
/// none, trusted or not.
#[tokio::test]
async fn an_untrusted_clone_and_a_chat_start_load_no_project_extension() {
    let w = World::new("ext");
    for (setup, loads) in [
        (Setup { profile: Profile::Safe, trusted: true }, true),
        (Setup { profile: Profile::SafeAllow, trusted: true }, true),
        (Setup { profile: Profile::Safe, trusted: false }, false),
        (Setup { profile: Profile::Chat, trusted: true }, false),
        (Setup { profile: Profile::Unknown, trusted: true }, false),
    ] {
        let fake = FakePi::new(GateSays::Proof);
        let e = engine(&w, &fake, setup);
        run(&e, turn(&w, 1, "go", "m", None, vec![]), nothing).await.0.unwrap();
        let (args, _) = &fake.launches()[0];
        assert_eq!(args.contains(&"--approve".to_string()), loads, "{setup:?}: {args:?}");
        assert_eq!(args.contains(&"--no-approve".to_string()), !loads, "{setup:?}: {args:?}");
    }
}

/// D10: with no gate proof, there is no first prompt.
#[tokio::test]
async fn with_no_gate_proof_there_is_no_first_prompt() {
    let w = World::new("noproof");
    for says in [GateSays::Nothing, GateSays::First(GateMessage::Loaded { nonce: "not-the-nonce".into() })] {
        let fake = FakePi::new(says);
        let mut cfg = w.config(trusted(), Path::new("/carried/gruntas.js"));
        cfg.proof_within = Duration::from_millis(500);
        let e = PiEngine::new(cfg, Arc::new(fake.clone()));
        let (end, _, _) = run(&e, turn(&w, 1, "rm -rf the world", "m", None, vec![]), nothing).await;
        let err = end.unwrap_err();
        assert_eq!(err.code, "pi_gate_unproven");
        assert_eq!(err.message.lines().count(), 1);
        assert!(fake.commands().is_empty(), "nothing at all was sent: {:?}", fake.commands());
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
            assert_eq!(e.message, format!("pi {said} is not a version gruntas runs (1.10.0 up to 1.11): install pi 1.10"));
        }
    }
}

// ---- U01's pending tests, un-pended ----

/// U07's engine: whether it runs a turn, given what the gate sent first.
async fn engine_runs_turn(first: Option<&GateMessage>, nonce: &str) -> bool {
    let w = World::new("first");
    let parent = w.root.join("gates");
    let g = GateSocket::bind(&parent, "s1", Arc::new(FakeCheck::new(Some(Verdict::Allow)))).unwrap();
    // The nonce the engine started the gate with is the socket's own; a
    // test's `nonce` names it, so a first line with `nonce` proves it.
    if let Some(m) = first {
        let m = match m {
            GateMessage::Loaded { nonce: n } if n == nonce => GateMessage::Loaded { nonce: g.nonce().to_string() },
            other => other.clone(),
        };
        let mut s = tokio::net::UnixStream::connect(g.path()).await.unwrap();
        s.write_all(format!("{}\n", serde_json::to_string(&m).unwrap()).as_bytes()).await.unwrap();
        let ran = tokio::time::timeout(Duration::from_millis(500), g.proven()).await.unwrap_or(false);
        drop(s);
        return ran;
    }
    tokio::time::timeout(Duration::from_millis(300), g.proven()).await.unwrap_or(false)
}

#[tokio::test]
async fn u07_the_engine_runs_no_turn_until_the_gate_proves_itself_loaded() {
    assert!(!engine_runs_turn(None, "n1").await);
    assert!(!engine_runs_turn(Some(&GateMessage::Loaded { nonce: "other".into() }), "n1").await);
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
            GateMessage::Loaded { nonce } if nonce == "n1" => GateMessage::Loaded { nonce: self.g.nonce().to_string() },
            m => m.clone(),
        };
        let mut s = tokio::net::UnixStream::connect(self.g.path()).await.unwrap();
        let _ = s.write_all(format!("{}\n", serde_json::to_string(&first).unwrap()).as_bytes()).await;
        // Kept: the engine answers an ask on it. Closed: it reads EOF.
        let _ = s.write_all(b"{\"type\":\"ask\",\"ask\":\"probe\",\"call\":\"c\",\"tool\":\"read\"}\n").await;
        let mut lines = BufReader::new(&mut s).lines();
        let kept = matches!(tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await, Ok(Ok(Some(_))));
        if kept {
            self.held.push(s);
        }
        kept
    }

    async fn drop_proven(&mut self) {
        self.g.drop_proven();
        tokio::time::timeout(Duration::from_secs(5), self.g.lost()).await.unwrap();
    }

    fn runs_turn(&self) -> bool {
        self.g.runs_turn()
    }
}

#[tokio::test]
async fn u07_the_engine_keeps_one_proven_connection_for_pis_life() {
    let w = World::new("onecx");
    let g = GateSocket::bind(&w.root.join("gates"), "s1", Arc::new(FakeCheck::new(Some(Verdict::Allow)))).unwrap();
    let mut socket = Socket { g, held: Vec::new() };
    let loaded = GateMessage::Loaded { nonce: "n1".into() };
    assert!(!socket.connect(&GateMessage::Loaded { nonce: "other".into() }).await, "a wrong nonce is closed");
    assert!(!socket.runs_turn());
    assert!(socket.connect(&loaded).await, "the first proven connection is kept");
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
    run(&e, turn(&w, 1, "one", "m", None, vec![]), nothing).await.0.unwrap();
    assert_eq!(std::fs::read_dir(w.root.join("gates")).unwrap().count(), 1, "one gate for one pi");
    drop(e);
    assert!(std::fs::read_dir(w.root.join("gates")).unwrap().next().is_none(), "the socket goes with its pi");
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
            if let Some(len) = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())) {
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
            let reply = format!("echo: {last}");
            let chunk = |delta: Value, finish: Value| format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "created": 0, "model": "fake", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}));
            let mut out = String::from("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n");
            out.push_str(&chunk(json!({"role": "assistant", "content": reply}), Value::Null));
            out.push_str(&format!("data: {}\n\n", json!({"id": "c1", "object": "chat.completion.chunk", "created": 0, "model": "fake", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 7, "completion_tokens": 3, "total_tokens": 10}})));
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
            let n = usize::from_str_radix(String::from_utf8_lossy(&rest[..i]).trim(), 16).unwrap_or(0);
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
            Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(""),
            _ => String::new(),
        }
    }

    fn last_user(body: &Value) -> String {
        body["messages"].as_array().into_iter().flatten().rfind(|m| m["role"] == "user").map(|m| text_of(&m["content"])).unwrap_or_default()
    }

    fn all_user(body: &Value) -> Vec<String> {
        body["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "user").map(|m| text_of(&m["content"])).collect()
    }

    fn system(body: &Value) -> String {
        body["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "system" || m["role"] == "developer").map(|m| text_of(&m["content"])).collect::<Vec<_>>().join("\n")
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
            Live { w, model, ext, agent }
        }

        fn engine(&self, setup: Setup) -> PiEngine {
            PiEngine::new(self.w.config(setup, &self.ext), Arc::new(pi::PiBinary { pi: installed() }))
        }

        fn turn(&self, n: u32, prompt: &str, resume: Option<String>) -> Turn {
            turn(&self.w, n, prompt, "fake", resume, vec![("PI_CODING_AGENT_DIR".into(), self.agent.display().to_string())])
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
        pi::PiBinary { pi: installed() }.version().await.expect("the installed pi is in the tested range");
        let l = Live::new("live", true).await;
        let e = l.engine(Setup { profile: Profile::Safe, trusted: false });
        // One turn.
        let (end, evs, _) = run(&e, l.turn(1, "say hello", None), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        assert_eq!(texts(&evs), ["assistant: echo: say hello"]);
        let file = backend_session(&evs).expect("pi's session file");
        assert!(Path::new(&file).starts_with(l.w.session_dir().join("pi")), "{file}");
        // The person's setup: their skill, the repo's AGENTS.md; no project
        // extension in an untrusted clone.
        let sys = system(&l.model.bodies()[0]);
        assert!(sys.contains("KIWI-SKILL-LOADED"), "the person's skill: {sys}");
        assert!(sys.contains("AGENTS-MD-LOADED"), "AGENTS.md: {sys}");
        assert!(!l.project_loaded(), "an untrusted clone loads no project extension");
        // Two turns: the second a prompt to the same pi.
        let (end, evs, _) = run(&e, l.turn(2, "and again", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(texts(&evs), ["assistant: echo: and again"]);
        assert_eq!(all_user(l.model.bodies().last().unwrap()), ["say hello", "and again"]);
        // A `/` sentence: neither the extension command nor the template.
        let (end, evs, _) = run(&e, l.turn(3, "/boom now", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert!(!l.w.root.join("command-ran").exists(), "the extension command did not run");
        let asked = last_user(l.model.bodies().last().unwrap());
        assert!(asked.contains("/boom now") && !asked.contains("TEMPLATE-EXPANDED"), "{asked:?}");
        assert_eq!(texts(&evs).len(), 1);
        // A message steers a running turn.
        let (end, evs, _) = run(&e, l.turn(4, "slow: think first", Some(file.clone())), |_, steers| async move {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            steers.push(Steer::from("also the tests")).unwrap();
        })
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Completed, "{evs:?}");
        assert_eq!(texts(&evs), ["assistant: echo: slow: think first", "user: also the tests", "assistant: echo: also the tests"]);
        // A stop: clear_queue then abort; the work kept for the next turn.
        let (end, _, _) = run(&e, l.turn(5, "slow: a long one", Some(file.clone())), |stop, _| async move {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            stop.send_replace(true);
        })
        .await;
        assert_eq!(end.unwrap(), TurnEnd::Interrupted);
        let (end, evs, _) = run(&e, l.turn(6, "after the stop", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(texts(&evs), ["assistant: echo: after the stop"]);
        let users = all_user(l.model.bodies().last().unwrap());
        assert!(users.contains(&"slow: a long one".to_string()), "the stopped turn's work is kept: {users:?}");
        e.shutdown().await;
        println!("live pi: {} model calls; session {file}", l.model.bodies().len());
    }

    /// After a daemon restart, a new engine resumes pi's session.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_session_resumes_after_a_daemon_restart() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("liveresume", true).await;
        let file = {
            let e = l.engine(Setup { profile: Profile::Safe, trusted: true });
            let (end, evs, _) = run(&e, l.turn(1, "remember the kiwi", None), nothing).await;
            end.unwrap();
            assert!(l.project_loaded(), "a trusted clone loads the project's extension");
            e.shutdown().await;
            backend_session(&evs).unwrap()
        };
        let e = l.engine(Setup { profile: Profile::Safe, trusted: true });
        let (end, evs, _) = run(&e, l.turn(2, "which fruit?", Some(file.clone())), nothing).await;
        assert_eq!(end.unwrap(), TurnEnd::Completed);
        assert_eq!(backend_session(&evs).as_deref(), Some(file.as_str()), "the same session file");
        assert_eq!(all_user(l.model.bodies().last().unwrap()), ["remember the kiwi", "which fruit?"]);
        e.shutdown().await;
    }

    /// A chat start loads no project extension, in a trusted clone too;
    /// and with no gate proof, pi is never prompted.
    #[tokio::test]
    #[ignore = "runs the installed pi (no account: its model is a fake here)"]
    async fn live_a_chat_start_loads_no_project_extension_and_no_proof_no_prompt() {
        assert!(live(), "set GRUNTAS_LIVE_PI=1");
        let l = Live::new("livechat", true).await;
        let e = l.engine(Setup { profile: Profile::Chat, trusted: true });
        run(&e, l.turn(1, "hello", None), nothing).await.0.unwrap();
        assert!(!l.project_loaded(), "a chat start loads no project extension");
        e.shutdown().await;
        let l = Live::new("livenoproof", false).await;
        let mut cfg = l.w.config(Setup { profile: Profile::Safe, trusted: true }, &l.ext);
        cfg.proof_within = Duration::from_secs(10);
        let e = PiEngine::new(cfg, Arc::new(pi::PiBinary { pi: installed() }));
        let (end, _, _) = run(&e, l.turn(1, "hello", None), nothing).await;
        assert_eq!(end.unwrap_err().code, "pi_gate_unproven");
        assert!(l.model.bodies().is_empty(), "no prompt reached the model");
    }
}
