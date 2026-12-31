//! `gruntas sync host` and `gruntas sync attach` as a person runs them, two
//! machines in one test: A hosts a session it made with `gruntas -p`, B
//! attaches it and answers A's approvals and interrupts its turn by typing
//! slash commands on stdin (todo 22a). And `sync host` for a session A does
//! not have fails at once, saying so, rather than hanging (todo 22b). And
//! the direct path with no setup (ticket 42): the host goes direct with the
//! registry's published ticket keys, or says in one line why it does not.
//! And `gruntas machines` listing the machines that host, with no Tailscale tag
//! (ticket 43). And a subagent of A's turn stopped alone from B by its id,
//! and opened by `sync attach` on a third machine, which reads its
//! history there and stops it (R-SUB-12). And `gruntas sync new`
//! from B starting a session on A's host daemon and following it, or
//! refusing, with nothing sent, a host that is offline, a directory it did
//! not offer and a model it cannot run (R-HOST-4). And automatic
//! allocation's machines (`alloc_…`): `gruntas machines`, gruntas-mcp's
//! delegate and collect, and a target that drops mid-task. And `gruntas
//! server start`, `stop --if-idle` and `logs` against a live daemon (R-SRV-7).
//! Against the stand-in registry, the reference relay and the fake
//! `claude` beside the Claude Code tests.

#![cfg(all(feature = "harness", unix))]

#[path = "../../gruntas-harness/tests/common/fake.rs"]
mod fake;
#[path = "common/pty.rs"]
mod pty;

use gruntas_client::e2e::{self, AccountKey};
use gruntas_client::keystore::Keystore;
#[path = "common/device_list.rs"]
mod device_list;
use device_list::People;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_sync_cli_000000000000000000000";
const ANSWER: &str = "the-answer-marker-5c2e";
/// What the model answers a prompt typed into `sync attach` on B.
const ATTACH_ANSWER: &str = "attach-round-trip-answer-81aa";

/// A prompt A's Claude Code answers with its rate limit.
const LIMITED: &str = "past-the-limit-prompt-3e0a";

/// A prompt A's Claude Code answers, its five hours 96% used: an early offer.
const NEARLY_OUT: &str = "nearly-out-prompt-7b1d";

/// A task handed to another machine, which makes `delegated.txt`.
const DELEGATED: &str = "write-the-delegated-file-9d41";
/// A task long enough for its machine to be dropped under it, and to
/// outlast the test's bound, so only the drop can end it.
const TEN_MINUTE_TASK: &str = "a-ten-minute-task-4c07";

/// A task that writes a file with the Write tool, which gruntas is asked
/// about, and then runs a command.
const WRITES: &str = "write-a-file-and-run-a-command-6b20";

/// A task that runs for `SLOW_SECS`, long enough for the server or the
/// session that asked for it to end under it, and then makes
/// `survived.txt`.
const SLOW_TASK: &str = "a-task-that-takes-a-while-2f90";
const SLOW_SECS: u64 = 12;

/// A task as `SLOW_TASK`, silent for `QUIET_SECS`, as in a long build, which
/// leaves a process running in the background.
const QUIET_TASK: &str = "a-task-with-a-long-build-83d5";
const QUIET_SECS: u64 = 60;

/// A task that ends its turn to go on later, having done nothing.
const GOES_ON_LATER: &str = "a-task-that-stops-to-wait-77e1";

/// A task that makes `half.txt`, and would be a minute more at it: one to
/// kill part way. Going on, it is told so in words that hold `GOES_ON`, and
/// makes `rest.txt` in `REST_SECS`.
const HALF_TASK: &str = "a-task-killed-half-way-51d3";
const GOES_ON: &str = "ended part way";
const REST_SECS: u64 = 4;

/// The model each machine's fake `claude` plays: a section a prompt
/// matches (`@when`), the marker for any other. A prompt to make a file
/// asks for a Bash call (an approval) and makes it once allowed; a long
/// answer is typed until it is interrupted; two agents, as Claude Code ran
/// them once, the sleeper waiting to be stopped.
fn scenario_text() -> String {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../gruntas-harness/tests/fixtures/claude");
    let limited = std::fs::read_to_string(fixtures.join("limited.jsonl")).unwrap();
    let limited = limited.split("\n---\n").next().unwrap().trim_end().to_string();
    let low = std::fs::read_to_string(fixtures.join("low.jsonl")).unwrap().replace("claude-code answered", ANSWER);
    // A long answer, four words in when the interrupt comes: the stream
    // stops there, and Claude Code ends the message as aborted.
    let event = |e: serde_json::Value| serde_json::json!({"type": "stream_event", "event": e, "session_id": "{{SESSION}}", "parent_tool_use_id": null}).to_string();
    let mut long = vec![
        event(serde_json::json!({"type": "message_start", "message": {"model": "{{MODEL}}", "id": "msg_long", "type": "message", "role": "assistant", "content": [], "usage": {"input_tokens": 3, "output_tokens": 1}}})),
        event(serde_json::json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})),
    ];
    for i in 0..4 {
        long.push(event(serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": format!("word{i} ")}})));
        long.push("@sleep 0.02".into());
    }
    let long = long.join("\n");
    let interrupted = r#"{"type":"assistant","message":{"model":"{{MODEL}}","id":"msg_long","type":"message","role":"assistant","content":[{"type":"text","text":"word0 word1 word2 word3 "}]},"parent_tool_use_id":null,"session_id":"{{SESSION}}","aborted":true}
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]},"parent_tool_use_id":null,"session_id":"{{SESSION}}"}
{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming","errors":[],"session_id":"{{SESSION}}"}"#;
    let sections = [
        // First: a task that goes on elsewhere is told what it was, too.
        format!("@when {GOES_ON}\n@touch rest.txt\n@sleep {REST_SECS}\n{}", fake::answer("went on, and made rest.txt")),
        format!("@when {HALF_TASK}\n@touch half.txt\n@sleep 60\n@touch whole.txt\n{}", fake::answer("made whole.txt")),
        format!("@when make the allowed file\n{}\n@touch allowed.txt\n{}", fake::asks_bash("toolu_allowed", "touch allowed.txt"), fake::answer("made it")),
        format!("@when make the denied file\n{}\n{}", fake::asks_bash("toolu_denied", "touch denied.txt"), "@touch denied.txt\n".to_string() + &fake::answer("did not")),
        format!("@when a long answer\n{long}\n@await-interrupt\n{interrupted}"),
        format!("@when run two agents\n{}", agents().0),
        format!("@when {LIMITED}\n{limited}"),
        format!("@when {NEARLY_OUT}\n{}", low.trim_end()),
        format!("@when attach round trip\n{}", fake::answer(ATTACH_ANSWER)),
        // A handed-over task: one file made, then done; or a long one, for
        // a machine to drop under (ten minutes at this pace).
        format!("@when {DELEGATED}\n@touch delegated.txt\n{}", fake::answer("made delegated.txt")),
        format!("@when {WRITES}\n{}\n{}\n@touch ran.txt\n{}", fake::writes("toolu_write", "written.txt"), fake::asks_bash("toolu_run", "touch ran.txt"), fake::answer("tried both")),
        format!("@when {TEN_MINUTE_TASK}\n{}", fake::typed(30_000, 0.02, "taskword", 1)),
        format!("@when {SLOW_TASK}\n@sleep {SLOW_SECS}\n@touch survived.txt\n{}", fake::answer("made survived.txt")),
        format!("@when {QUIET_TASK}\n@grandchild\n@sleep {QUIET_SECS}\n@touch survived.txt\n{}", fake::answer("made survived.txt")),
        format!("@when {GOES_ON_LATER}\n{}", fake::answer("The suite is running. I'll go on when the tests finish.")),
        // Every user line holds this: the answer to anything else.
        format!("@when \"type\":\"user\"\n{}", fake::answer(&format!("{ANSWER} one two three"))),
    ];
    sections.join("\n---\n") + "\n"
}

/// Claude Code's recorded turn of two agents, as scenario lines, the
/// fake waiting where the recording stopped the one called `sleeper`; and
/// that agent's task id.
fn agents() -> (String, String) {
    let raw = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../gruntas-harness/tests/fixtures/claude/recorded/agents_parallel.txt")).unwrap();
    let printed: Vec<serde_json::Value> = raw.lines().filter_map(|l| l.strip_prefix("<< ")).map(|j| serde_json::from_str(j).unwrap()).collect();
    let sleeper = printed.iter().find(|m| m["subtype"] == "task_started" && m["description"] == "sleeper").unwrap()["task_id"].as_str().unwrap().to_string();
    let init = printed.iter().position(|m| m["subtype"] == "init").unwrap();
    let mut lines = Vec::new();
    for m in &printed[init + 1..] {
        let said_stopped = m["task_id"] == sleeper.as_str() && (m["patch"]["status"] == "killed" || m["status"] == "stopped");
        match m["type"].as_str() {
            _ if said_stopped && m["subtype"] == "task_updated" => lines.push("@await-stop".to_string()),
            _ if said_stopped => {}
            Some("control_request" | "control_response") => {}
            _ if m["isReplay"] == true => {}
            _ => lines.push(m.to_string()),
        }
    }
    (lines.join("\n"), sleeper)
}

struct World {
    /// In every path the world makes: the tests run side by side in one
    /// process under `cargo test`.
    name: String,
    root: PathBuf,
    api: String,
    relay: String,
    /// The fake `claude`'s scenario, every machine's.
    scenario: PathBuf,
    account: AccountKey,
    /// The person's device list, which every machine is put on.
    people: std::sync::Mutex<People>,
    /// How far the registry's clock runs ahead: a test lets a lease lapse
    /// without waiting it out.
    shift: std::sync::Arc<std::sync::atomic::AtomicI64>,
    _registry: gruntas_devregistry::Running,
}

/// One machine: a home with its own device keys, on the person's device
/// list with a key of its own, a repository to work in, and a runtime
/// directory of its own for its daemon — short, as a socket path must be.
struct Machine {
    home: PathBuf,
    repo: PathBuf,
    run: PathBuf,
    env: Vec<(String, String)>,
    /// The registry as this machine's device.
    api: gruntas_api::Client,
}

impl World {
    fn new(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("gruntas-sync-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let shift = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config { clock: Some(gruntas_devregistry::shifted_clock(shift.clone())), ..Default::default() }).unwrap();
        let api = format!("{}/v1", registry.url());
        let relay = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay_url = format!("ws://{}", relay.local_addr().unwrap());
        let roster = format!(r#"{{"ticketKeys": {{"{}": "{}"}}}}"#, e2e::hex(&gruntas_devregistry::TICKET_KID), e2e::hex(&gruntas_devregistry::ticket_public_key()));
        let roster = gruntas_harness::relay::Roster::parse(&roster).unwrap();
        std::thread::spawn(move || gruntas_harness::relay::run(relay, gruntas_harness::relay::Config { roster, origin: None, limits: Default::default(), state: None, origins: Vec::new(), whois: None, pin: None }));
        let root = root.canonicalize().unwrap();
        let scenario = root.join("scenario.jsonl");
        std::fs::write(&scenario, scenario_text()).unwrap();
        World { name: name.into(), root, api, relay: relay_url, scenario, account: AccountKey::generate(), people: Default::default(), shift, _registry: registry }
    }

    /// The environment that gives a machine's home Claude Code — the fake,
    /// first on PATH, signed in — and trusts its repository.
    fn claude(&self, home: &std::path::Path, repo: &std::path::Path) -> Vec<(String, String)> {
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // `fake::binary()` is the harness crate's path, not this one's.
        std::os::unix::fs::symlink(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../gruntas-harness/tests/fixtures/claude/fake-claude"), bin.join("claude")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/fake-login"), "").unwrap();
        std::fs::write(home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [repo]}).to_string()).unwrap();
        vec![
            ("PATH".into(), format!("{}:/usr/bin:/bin", bin.display())),
            ("FAKE_CLAUDE_SCENARIO".into(), self.scenario.display().to_string()),
            ("FAKE_CLAUDE_LOG".into(), home.join("fake-claude.log").display().to_string()),
        ]
    }

    fn machine(&self, name: &str) -> Machine {
        let home = self.root.join(name);
        let repo = home.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(home.join(".gruntas")).unwrap();
        // Scripts pipe commands into `sync attach` in most of these tests: an
        // agent with no session to the host, which only `any` lets steer
        // (D6). The tests of the setting itself set their own.
        std::fs::write(home.join(".gruntas/config.json"), serde_json::json!({"steer": "any"}).to_string()).unwrap();
        let run = PathBuf::from(format!("/tmp/gruntas-sc-{}-{name}-{}", self.name, std::process::id()));
        let _ = std::fs::remove_dir_all(&run);
        std::fs::create_dir_all(&run).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ks = Keystore::new(&home.join(".gruntas"));
        ks.recover(AccountKey::from_bytes(*self.account.as_bytes())).unwrap();
        let api = {
            let mut people = self.people.lock().unwrap();
            people.enlist(&ks, name);
            // A host reads the registry's list before it seals.
            people.publish(&self.api, TOKEN);
            people.client(&self.api, TOKEN, people.len() - 1)
        };
        let mut env = vec![
            ("HOME".into(), home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), run.display().to_string()),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            ("GRUNTAS_HOST_IDLE".into(), "5".into()),
            ("GRUNTAS_TEST_POWER".into(), "ac".into()),
            ("GRUNTAS_API_URL".into(), self.api.clone()),
            ("GRUNTAS_TOKEN".into(), device_list::key(TOKEN, name)),
            ("GRUNTAS_RELAY_URL".into(), self.relay.clone()),
            // No tailscaled unless a test fakes one: never the one this
            // machine may run.
            ("GRUNTAS_TAILSCALE_SOCKET".into(), run.join("no-tailscaled.sock").display().to_string()),
        ];
        env.extend(self.claude(&home, &repo));
        Machine { home, repo, run, env, api }
    }

    /// A machine that has not set sync up: a home with a config.json and
    /// no keys at all, its registry and relay `api` and `relay`.
    fn bare(&self, name: &str, api: &str, relay: &str) -> (PathBuf, Vec<(String, String)>, PathBuf) {
        let home = self.root.join(name);
        let repo = home.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(home.join(".gruntas")).unwrap();
        std::fs::write(home.join(".gruntas/config.json"), "{}").unwrap();
        let run = PathBuf::from(format!("/tmp/gruntas-sc-{}-{name}-{}", self.name, std::process::id()));
        let _ = std::fs::remove_dir_all(&run);
        std::fs::create_dir_all(&run).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut env = vec![
            ("HOME".into(), home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), run.display().to_string()),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            ("GRUNTAS_HOST_IDLE".into(), "5".into()),
            ("GRUNTAS_TEST_POWER".into(), "ac".into()),
            ("GRUNTAS_API_URL".into(), api.into()),
            ("GRUNTAS_TOKEN".into(), device_list::key(TOKEN, name)),
            ("GRUNTAS_RELAY_URL".into(), relay.into()),
            ("GRUNTAS_TAILSCALE_SOCKET".into(), run.join("no-tailscaled.sock").display().to_string()),
        ];
        env.extend(self.claude(&home, &repo));
        (repo, env, run)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Machine {
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args).env_clear().envs(self.env.iter().map(|(k, v)| (k, v))).current_dir(&self.repo);
        c
    }

    /// Where this machine's daemon makes worktrees.
    fn worktrees(&self) -> PathBuf {
        self.home.join(".local/share/gruntas/worktrees")
    }

    /// This machine's device id, as the registry knows it.
    fn device(&self) -> String {
        Keystore::new(&self.home.join(".gruntas")).device().unwrap().unwrap().id().to_string()
    }

    /// The one session this machine has logged.
    fn session(&self) -> String {
        let dir = self.home.join(".gruntas/sessions");
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.len() == 36).expect("a session was logged")
    }

    /// The tasks in processes of their own here (OC07), oldest first.
    fn tasks(&self) -> Vec<gruntas_harness::detached::Record> {
        gruntas_harness::detached::all(&self.home.join(".gruntas")).into_iter().map(|(_, r)| r).collect()
    }

    /// The agent of the task `t` killed, and not the `gruntas` that runs it:
    /// as the kernel does, which takes the largest process.
    fn kill_agent(&self, t: &gruntas_harness::detached::Record) {
        assert!(Command::new("pkill").args(["-9", "-P", &t.pid.unwrap().to_string()]).status().unwrap().success(), "{t:?} runs no agent");
    }

    /// Every one of those processes killed, with what it started: as the
    /// kernel does when memory runs out, or the machine going. The task's
    /// own first: it would say that its backend was killed.
    fn kill_tasks(&self) {
        for pid in self.tasks().iter().filter(|t| t.ended.is_none()).filter_map(|t| t.pid) {
            let started = Command::new("pgrep").args(["-P", &pid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            for pid in std::iter::once(pid.to_string().as_str()).chain(started.split_whitespace()) {
                let _ = Command::new("kill").args(["-9", pid]).stderr(Stdio::null()).status();
            }
        }
    }

    /// The processes the fake `claude` left in the background here.
    fn left_behind(&self) -> Vec<u32> {
        let log = std::fs::read_to_string(self.home.join("fake-claude.log")).unwrap_or_default();
        log.lines().filter_map(|l| l.strip_prefix("grandchild ")?.trim().parse().ok()).collect()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // A task outlives its server: not this test, though.
        self.kill_tasks();
        for pid in self.left_behind() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).stderr(Stdio::null()).status();
        }
        let _ = self.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// A running `gruntas`, its stdout and stderr read line by line.
struct Running {
    child: Child,
    out: mpsc::Receiver<String>,
    err: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Running {
    fn spawn(mut c: Command) -> Running {
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let lines = |r: Box<dyn std::io::Read + Send>| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for l in BufReader::new(r).lines().map_while(Result::ok) {
                    let _ = tx.send(l);
                }
            });
            rx
        };
        let out = lines(Box::new(child.stdout.take().unwrap()));
        let err = lines(Box::new(child.stderr.take().unwrap()));
        Running { child, out, err, seen: Vec::new() }
    }

    fn type_line(&mut self, line: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    /// Reads stdout until a line passes `want`, failing on a command A
    /// refused.
    fn until(&mut self, what: &str, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        self.heard(what, true, want)
    }

    /// Reads stdout until a line passes `want`; with `refusing`, failing on
    /// a command A refused first.
    fn heard(&mut self, what: &str, refusing: bool, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        self.heard_within(what, refusing, Duration::from_secs(20), want)
    }

    /// `heard`, waiting up to `within`.
    fn heard_within(&mut self, what: &str, refusing: bool, within: Duration, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            let Ok(l) = self.out.recv_timeout(Duration::from_millis(100)) else { continue };
            self.seen.push(l.clone());
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) else { continue };
            assert!(!(refusing && v["type"] == "sync.acked" && !v["error"].is_null()), "A refused a command: {l}");
            if want(&v) {
                return v;
            }
        }
        panic!("no {what} within {within:?}: {:#?}\nstderr: {:?}", self.seen, self.err.try_iter().collect::<Vec<_>>());
    }

    /// Reads stderr until a line passes `want`.
    fn said(&mut self, what: &str, want: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            let Ok(l) = self.err.recv_timeout(Duration::from_millis(100)) else { continue };
            if want(&l) {
                return l;
            }
            seen.push(l);
        }
        panic!("no {what} on stderr within 20s: {seen:#?}\nstdout: {:#?}", self.seen);
    }

    fn stderr(&self) -> Vec<String> {
        self.err.try_iter().collect()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is(kind: &'static str) -> impl Fn(&serde_json::Value) -> bool {
    move |v| v["type"] == kind
}

/// R-PERM-2 through the command line (todo 22a): B, attached with `gruntas
/// sync attach`, allows one of A's tool calls with `/approve`, refuses
/// another with `/deny`, and stops a turn with `/interrupt`. Each
/// `approval.requested` line carries its requestId, and stderr says what
/// answers it.
#[test]
fn r_perm_2_sync_attach_approves_denies_and_interrupts_from_stdin() {
    let w = World::new("attach");
    let a = w.machine("a");
    let b = w.machine("b");
    let made = a.command(&["-p", "hello", "--model", "claude/sonnet"]).output().unwrap();
    assert!(made.status.success(), "A makes a session: {}", String::from_utf8_lossy(&made.stderr));
    let session = a.session();

    let mut host = Running::spawn(a.command(&["sync", "host", &session]));
    // B attaches once A's bridge has put the session in the registry.
    let deadline = Instant::now() + Duration::from_secs(20);
    while a.api.show_sync_session(&session).is_err() {
        assert!(Instant::now() < deadline && host.child.try_wait().unwrap().is_none(), "A syncs the session: {:?}", host.stderr());
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);

    // Allowed: the file is made once B says so, and not before.
    view.type_line("make the allowed file");
    let req = view.until("an approval", is("approval.requested"));
    let id = req["requestId"].as_str().expect("the line carries its requestId").to_string();
    assert!(!a.repo.join("allowed.txt").exists(), "A waits on B");
    view.type_line(&format!("/approve {id}"));
    view.until("the turn's end", is("result"));
    assert!(a.repo.join("allowed.txt").exists(), "B's /approve ran the call on A");

    // Denied: the turn ends without it.
    view.type_line("make the denied file");
    let req = view.until("an approval", is("approval.requested"));
    let id = req["requestId"].as_str().unwrap().to_string();
    view.type_line(&format!("/deny {id}"));
    view.until("the turn's end", is("result"));
    assert!(!a.repo.join("denied.txt").exists(), "B's /deny refused the call");

    // Interrupted: part way through a long answer.
    view.type_line("give me a long answer");
    view.until("the answer starting", |v| v.to_string().contains("word3"));
    view.type_line("/interrupt");
    let result = view.until("the turn's end", is("result"));
    assert_eq!(result["status"], "interrupted", "B's /interrupt stopped the turn: {result}");
    assert_eq!(result["result"], "word0 word1 word2 word3 ", "the answer as far as it got: {result}");

    // Said on stderr beside each approval line: what answers it.
    let said = view.stderr();
    assert!(said.iter().any(|l| l.contains("wants approval") && l.contains("/approve")), "stderr names the command that answers: {said:?}");
    assert!(host.child.try_wait().unwrap().is_none(), "A still hosts: {:?}", host.stderr());
}

/// R-SUB-12 through the command line: B, attached with `gruntas sync
/// attach`, stops one of the agents of A's turn with `/interrupt` and the
/// id its `subagent.started` line names, and the turn goes on to its answer.
#[test]
fn r_sub_12_sync_attach_stops_one_subagent_by_its_id() {
    let w = World::new("child");
    let a = w.machine("a");
    let b = w.machine("b");
    let (_host, session) = hosted(&w, &a);
    let sleeper = agents().1;
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);
    view.type_line("run two agents");
    let started = view.until("the sleeper", |v| v["type"] == "subagent.started" && v.to_string().contains(&sleeper));
    let child = started["subagentSessionId"].as_str().expect("the line names the child").to_string();
    view.type_line(&format!("/interrupt {child}"));
    let ended = view.until("the subagent's end", |v| v["type"] == "turn.completed" && v["sessionId"] == child.as_str());
    assert_eq!(ended["status"], "interrupted", "{ended}");
    let result = view.until("the turn's end", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!(result["status"], "completed", "the turn went on past its stopped subagent: {result}");
}

/// Todo 29b: a prompt from `gruntas sync attach` that A's daemon refuses
/// before its turn starts — a Claude Code session made with `-p --trust`,
/// its repository on no trusted list — is acked with the refusal, not
/// acked as taken and then never heard of again. Once A trusts the
/// repository, B's next prompt runs, with nothing restarted.
#[test]
fn sync_attach_hears_a_prompt_the_host_refuses_as_untrusted_and_the_next_runs_once_trusted() {
    let w = World::new("untrusted");
    let a = w.machine("a");
    let b = w.machine("b");
    // A's repository on no trusted list.
    std::fs::remove_file(a.home.join(".gruntas/trusted.json")).unwrap();
    let added = a.command(&["providers", "add", "claude", "--json"]).output().unwrap();
    assert!(added.status.success(), "A adds Claude Code: {}", String::from_utf8_lossy(&added.stderr));
    let made = a.command(&["-p", "hello", "--model", "claude/sonnet", "--trust"]).output().unwrap();
    assert!(made.status.success(), "A makes a session: {}", String::from_utf8_lossy(&made.stderr));
    let trusted = a.home.join(".gruntas/trusted.json");
    assert!(!trusted.exists(), "--trust is for one run");
    let session = a.session();
    let host = Running::spawn(a.command(&["sync", "host", &session]));
    let deadline = Instant::now() + Duration::from_secs(20);
    while a.api.show_sync_session(&session).is_err() {
        assert!(Instant::now() < deadline, "A syncs the session: {:?}", host.stderr());
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);
    view.type_line("hello from b");
    let acked = view.heard("the refusal", false, is("sync.acked"));
    assert!(acked["error"].as_str().is_some_and(|e| e.contains("untrusted_directory")), "B hears why A refused: {acked}\nA: {:?}", host.stderr());
    assert_eq!(view.seen.iter().filter(|l| l.contains("\"turn.started\"")).count(), 1, "no turn ran on A but its first: {:?}", view.seen);

    std::fs::write(&trusted, serde_json::json!({"directories": [a.repo]}).to_string()).unwrap();
    view.type_line("hello again from b");
    let acked = view.until("the ack", is("sync.acked"));
    assert!(acked["error"].is_null(), "{acked}");
    let result = view.until("the turn's end", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!(result["status"], "completed", "the turn ran once A trusted the repository: {result}");
}

/// R-SWITCH-4, R-INST-7, R-CRED-1: a turn B prompts with `gruntas sync
/// attach` that hits the limit of A's instance is named on B's stderr with
/// the instance A offers, and `/switch` takes it as the terminal does: a
/// `switchModel` to it, then, once A has taken that, the prompt again,
/// which runs there. With no offer waiting, `/switch` sends nothing.
#[test]
fn r_switch_4_sync_attach_names_a_limits_offer_and_switch_takes_it() {
    let w = World::new("offer");
    let a = w.machine("a");
    let b = w.machine("b");
    let other = personal(&w, &a);
    let (_host, session) = hosted_on(&a, "claude/sonnet");
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);

    view.type_line("/switch");
    view.said("the refusal", |l| l == "gruntas: no switch offer is waiting");
    view.type_line(&format!("say {LIMITED}"));
    let result = view.until("the limited turn's end", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!(result["switchOffer"]["to"]["instance"], "claude:personal", "{result}");
    view.said("the offer", |l| l == "gruntas: claude/sonnet is at its limit. Continue on claude:personal/sonnet with /switch");

    view.type_line("/switch");
    let result = view.until("the turn again", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!((result["status"].as_str(), result["model"]["instance"].as_str()), (Some("completed"), Some("claude:personal")), "{result}");
    assert!(result["result"].as_str().is_some_and(|r| r.contains("on the other")), "{result}");
    let log = std::fs::read_to_string(a.home.join(".gruntas/sessions").join(&session).join("events.jsonl")).unwrap();
    let events: Vec<serde_json::Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let switched: Vec<_> = events.iter().filter(|e| e["type"] == "model.switched").collect();
    assert_eq!(switched.len(), 1, "{switched:?}");
    assert_eq!(switched[0]["to"]["instance"], "claude:personal");
    let turns: Vec<_> = events.iter().filter(|e| e["type"] == "turn.started").collect();
    assert_eq!(turns.last().unwrap()["model"]["instance"], "claude:personal", "the prompt again ran on the offered instance");
    assert_eq!(turns.len(), 3, "hello, the limited turn, and once again: {turns:?}");
    assert!(prompts(&other).last().is_some_and(|p| p.contains(LIMITED)), "B's last prompt was sent again");
}

/// R-ROLL-12, D10: an early offer, from a turn that succeeded, is named on
/// B's stderr, and `/switch` takes it with a `switchModel` alone: the prompt
/// is not sent again.
#[test]
fn r_roll_12_sync_attach_switch_takes_an_early_offer_without_sending_again() {
    let w = World::new("early");
    let a = w.machine("a");
    let b = w.machine("b");
    let other = personal(&w, &a);
    let (_host, session) = hosted_on(&a, "claude/sonnet");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // Five hours 90% used before the turn takes it to 96%; the other
    // account seen with room, on the same model.
    let usage = gruntas_harness::usage::Usage::in_home(&a.home.join(".gruntas"));
    for (instance, used) in [("claude", 90.0), ("claude:personal", 20.0)] {
        usage.record_instance(instance, instance, &["sonnet".to_string()], now).unwrap();
        let limit = gruntas_harness::protocol::LimitStatus { status: gruntas_harness::protocol::LimitState::Allowed, window: Some("five_hour".into()), used_percent: Some(used), resets_at_ms: Some(now + 3_600_000) };
        usage.record_limit(instance, &limit, now).unwrap();
    }
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);

    view.type_line(&format!("say {NEARLY_OUT}"));
    let result = view.until("the turn's end", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!((result["status"].as_str(), result["switchOffer"]["early"].as_bool()), (Some("completed"), Some(true)), "{result}");
    view.said("the offer", |l| l.starts_with("gruntas: claude/sonnet is running low. Continue on claude:personal/sonnet ("));
    view.type_line("/switch");
    view.until("the switch", |v| v["type"] == "model.switched" && v["to"]["instance"] == "claude:personal");
    std::thread::sleep(Duration::from_millis(500));
    assert!(prompts(&other).is_empty(), "nothing was sent again");
    let log = std::fs::read_to_string(a.home.join(".gruntas/sessions").join(&session).join("events.jsonl")).unwrap();
    let turns = log.lines().filter(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["type"] == "turn.started").count();
    assert_eq!(turns, 2, "hello and the early one, no third");
}

/// A second Claude Code account on A, `claude:personal`, answering
/// everything with the marker "on the other": its fake's log.
fn personal(w: &World, a: &Machine) -> PathBuf {
    let dir = a.home.join("claude-personal");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fake-login"), "").unwrap();
    let scenario = w.root.join("other.jsonl");
    std::fs::write(&scenario, format!("@when \"type\":\"user\"\n{}\n", fake::answer(&format!("{ANSWER} on the other")))).unwrap();
    let log = a.home.join("claude-personal.log");
    let env = serde_json::json!({"FAKE_CLAUDE_SCENARIO": scenario, "FAKE_CLAUDE_LOG": log});
    let config = serde_json::json!({"steer": "any", "instances": {"claude:personal": {"kind": "claude-code", "configDir": dir, "env": env}}});
    std::fs::write(a.home.join(".gruntas/config.json"), config.to_string()).unwrap();
    log
}

/// The prompts a fake `claude` logging to `log` was sent.
fn prompts(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log).unwrap_or_default().lines().filter_map(|l| l.strip_prefix("in ")).filter(|l| l.starts_with(r#"{"type":"user""#)).map(String::from).collect()
}

/// A's session made with `gruntas -p` and hosted by `gruntas sync host`, synced
/// to the registry: the host's process, and the session's id.
fn hosted(w: &World, a: &Machine) -> (Running, String) {
    let _ = w;
    hosted_on(a, "claude/sonnet")
}

/// `hosted`, the session made on `model`.
fn hosted_on(a: &Machine, model: &str) -> (Running, String) {
    let made = a.command(&["-p", "hello", "--model", model]).output().unwrap();
    assert!(made.status.success(), "A makes a session: {}", String::from_utf8_lossy(&made.stderr));
    let session = a.session();
    let host = Running::spawn(a.command(&["sync", "host", &session]));
    let deadline = Instant::now() + Duration::from_secs(20);
    while a.api.show_sync_session(&session).is_err() {
        assert!(Instant::now() < deadline, "A syncs the session: {:?}", host.stderr());
        std::thread::sleep(Duration::from_millis(50));
    }
    (host, session)
}

/// R-CUT-9, D3: `gruntas sync attach` on a terminal prints stream-json as it
/// does without one — the session's history, the host's presence — takes a
/// prompt typed on stdin (acked), and ends with stdin once it is answered.
#[test]
fn r_cut_9_sync_attach_on_a_terminal_prints_stream_json_and_takes_stdin_commands() {
    let w = World::new("ptyattach");
    let a = w.machine("a");
    let b = w.machine("b");
    let (host, session) = hosted(&w, &a);
    let mut c = b.command(&["sync", "attach", &session]);
    c.env("TERM", "xterm-256color");
    let mut t = pty::Pty::spawn(c, 120, 40);
    for what in [ANSWER, "\"sync.host\""] {
        assert!(t.wait_for(what, Duration::from_secs(20)).is_some(), "no {what:?}: {:?}\nA: {:?}", t.text(), host.stderr());
    }
    t.write(b"attach round trip\r");
    assert!(t.wait_for("\"sync.acked\"", Duration::from_secs(20)).is_some(), "no ack: {:?}", t.text());
    assert!(t.wait_for(ATTACH_ANSWER, Duration::from_secs(20)).is_some(), "no answer: {:?}", t.text());
    assert!(!t.text().contains("Attached to"), "nothing is drawn: {:?}", t.text());
    t.write(b"\x04");
    assert!(t.wait(Duration::from_secs(20)).is_some_and(|s| s.success()), "attach ends with stdin: {:?}", t.text());
}

/// R-CUT-9: `gruntas --resume` of a session only another machine holds, on a
/// terminal, follows it through sync as stream-json and says so on stderr.
#[test]
fn r_cut_9_resume_of_a_synced_session_on_a_terminal_follows_it_as_stream_json() {
    let w = World::new("ptyresume");
    let a = w.machine("a");
    let b = w.machine("b");
    let (host, session) = hosted(&w, &a);
    let mut c = b.command(&["--resume", &session]);
    c.env("TERM", "xterm-256color");
    let mut t = pty::Pty::spawn(c, 120, 40);
    for what in [ANSWER, "following it through sync as stream-json", "\"sync.host\""] {
        assert!(t.wait_for(what, Duration::from_secs(20)).is_some(), "no {what:?}: {:?}\nA: {:?}", t.text(), host.stderr());
    }
    t.write(b"\x04");
    assert!(t.wait(Duration::from_secs(20)).is_some_and(|s| s.success()), "B leaves: {:?}", t.text());
}

/// D11: `gruntas sync attach` printing stream-json ends when its stdin does,
/// once the command sent before it ended has been answered.
#[test]
fn d11_sync_attach_as_jsonl_ends_with_stdin_once_its_commands_are_answered() {
    let w = World::new("eof");
    let a = w.machine("a");
    let b = w.machine("b");
    let (_host, session) = hosted(&w, &a);
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);
    view.type_line("hello again");
    drop(view.child.stdin.take());
    view.until("its ack", is("sync.acked"));
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = view.child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "attach ends with stdin: {:?}", view.seen);
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}: {:?}", view.stderr());
}

/// Todo 22b: `gruntas sync host` for a session this machine has no log of
/// ends at once with the fix, and writes nothing to the registry — before,
/// it took the session's lease and then waited, silent, forever.
#[test]
fn sync_host_of_a_session_this_machine_does_not_have_fails_fast() {
    let w = World::new("unknown");
    let a = w.machine("a");
    let id = "01a0ec7b-2222-7000-8000-000000000022";
    let started = Instant::now();
    let mut c = a.command(&["sync", "host", id]);
    let out = c.stdin(Stdio::null()).output().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10), "it did not wait: {:?}", started.elapsed());
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no session") && err.contains("gruntas server"), "says why and what to do: {err}");
    assert_eq!(a.api.show_sync_session(id).unwrap_err().status, 404, "nothing was made in the registry");
}

/// #206's review, M2: before it seals anything, a host takes the device
/// list from the registry and extends its pin with it, so a machine that
/// slept through a removal never seals under the generation it left
/// behind. A registry that cannot be asked is a refusal — the kept list is
/// never used in its place.
#[test]
fn sync_host_refuses_when_the_registry_cannot_give_it_the_device_list() {
    let w = World::new("stale-list");
    let a = w.machine("a");
    let id = "01a0ec7b-3333-7000-8000-000000000033";
    let log = a.home.join(".gruntas/sessions").join(id);
    std::fs::create_dir_all(&log).unwrap();
    std::fs::write(log.join(gruntas_harness::log::EVENTS_FILE), "").unwrap();
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_api = format!("http://{}/v1", dead.local_addr().unwrap());
    drop(dead);
    let started = Instant::now();
    let out = a.command(&["sync", "host", id]).env("GRUNTAS_API_URL", &dead_api).stdin(Stdio::null()).output().unwrap();
    assert!(started.elapsed() < Duration::from_secs(60), "it did not wait: {:?}", started.elapsed());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("machine list"), "refused, and says why: {err}");
    assert_eq!(a.api.show_sync_session(id).unwrap_err().status, 404, "nothing was sealed or made in the registry");
}

/// A native session stored before its gruntas.db row took its log's id is
/// listed under another id; `sync host` takes that one too, and hosts the
/// log it binds to rather than refusing it as unknown.
#[test]
fn sync_host_takes_the_id_an_older_store_listed_a_session_under() {
    let w = World::new("store-id");
    let a = w.machine("a");
    let log_id = "01a0ec7b-4444-7000-8000-000000000044";
    let log = a.home.join(".gruntas/sessions").join(log_id);
    std::fs::create_dir_all(&log).unwrap();
    std::fs::write(log.join(gruntas_harness::log::EVENTS_FILE), "").unwrap();
    let home = a.home.display().to_string();
    let env = |k: &str| if k == "HOME" { home.clone() } else { String::new() };
    let conn = gruntas_store::open(&env).unwrap();
    let binding = gruntas_store::Binding { provider: "krowk".into(), harness: "krowk".into(), foreign_session_id: log_id.into(), ..Default::default() };
    let th = gruntas_store::Thread { worktree: gruntas_store::Worktree { path: a.repo.display().to_string(), ..Default::default() }, binding, ..Default::default() };
    gruntas_store::Writer::new(&conn).ingest(&th).unwrap();
    let store_id: String = conn.query_row("SELECT id FROM session", [], |r| r.get(0)).unwrap();
    assert_ne!(store_id, log_id, "a row minted its own id, as before");

    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_api = format!("http://{}/v1", dead.local_addr().unwrap());
    drop(dead);
    let out = a.command(&["sync", "host", &store_id]).env("GRUNTAS_API_URL", &dead_api).stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("no session"), "the store's id names the log: {err}");
    assert!(!out.status.success() && err.contains("machine list"), "it got as far as the registry: {err}");
}

/// A tailscaled on a unix socket in `dir` answering `status` with `status`.
fn tailscaled(dir: &std::path::Path, status: serde_json::Value) -> PathBuf {
    let socket = dir.join("ts.sock");
    let l = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                match std::io::Read::read(&mut c, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => raw.extend_from_slice(&buf[..n]),
                }
            }
            let _ = write!(c, "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{status}");
        }
    });
    socket
}

fn on_tailscale(m: &mut Machine, status: serde_json::Value) {
    let socket = tailscaled(&m.run, status);
    m.env.retain(|(k, _)| k != "GRUNTAS_TAILSCALE_SOCKET");
    m.env.push(("GRUNTAS_TAILSCALE_SOCKET".into(), socket.display().to_string()));
}

/// Ticket 43: on a tailnet with no tags and no policy, `gruntas machines` on B
/// lists A — the machine of B's person that hosts a synced session — by
/// its device list name, hosting, and reachable directly over the node A
/// kept in the session's sealed index. A peer on the tailnet that is not
/// on the device list is not listed; B itself, which hosts nothing, is
/// (Onboarding A's D15: every machine on the list), and never silent.
/// With Tailscale down on B, A is listed still, not direct.
#[test]
fn r_net_4_hosts_lists_your_machines_that_host_with_no_tailscale_tags() {
    let w = World::new("hosts");
    let mut a = w.machine("a");
    let mut b = w.machine("b");
    on_tailscale(&mut a, serde_json::json!({"BackendState": "Running", "Self": {"HostName": "a-box", "DNSName": "a-box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.1"], "UserID": 1, "Online": true}, "Peer": {}}));
    let (host, session) = hosted(&w, &a);
    // Hosting is the lease, which the bridge takes after it publishes.
    let deadline = Instant::now() + Duration::from_secs(20);
    while a.api.show_sync_session(&session).ok().and_then(|s| s.lease).is_none() {
        assert!(Instant::now() < deadline, "A holds the lease: {:?}", host.stderr());
        std::thread::sleep(Duration::from_millis(50));
    }
    let peers = serde_json::json!({
        "k1": {"HostName": "a-box", "DNSName": "a-box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.1"], "UserID": 1, "Online": true},
        "k2": {"HostName": "stranger", "DNSName": "stranger.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"], "UserID": 2, "Online": true}});
    let b_plain = b.env.clone();
    on_tailscale(&mut b, serde_json::json!({"BackendState": "Running", "Self": {"HostName": "b-box", "DNSName": "b-box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.3"], "UserID": 1, "Online": true}, "Peer": peers}));

    let out = b.command(&["hosts", "--json"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hosts = v["machines"].as_array().unwrap();
    assert_eq!(hosts.len(), 2, "A, and B itself: {v}");
    assert!(hosts.iter().any(|h| h["thisMachine"] == true && h["silent"] == false), "{v}");
    let h = &hosts[0];
    assert_eq!(h["silent"], false, "hosting, and online on the tailnet: {h}");
    assert_eq!((h["name"].as_str(), h["hosting"].as_bool(), h["online"].as_bool(), h["direct"].as_bool(), h["thisMachine"].as_bool(), h["sessions"].as_u64()), (Some("a-box"), Some(true), Some(true), Some(true), Some(false), Some(1)), "{h}");
    assert_eq!(h["dnsName"], "a-box.tail1.ts.net");
    // D7 (machine names, MN03): no chosen name, so it shows its Tailscale
    // default, with its chain name beside it in --json.
    assert_eq!((h["handle"].as_str(), h["chainName"].as_str(), h["tailscale"].as_str(), h["chosen"].as_bool()), (Some("a-box"), Some("a"), Some("a-box"), Some(false)), "{h}");

    let human = b.command(&["hosts", "--format", "human"]).output().unwrap();
    let human = String::from_utf8_lossy(&human.stdout);
    // A's daemon may have announced A by now: its lines follow, indented.
    assert!(human.lines().any(|l| (l.starts_with("✓ ") || l.starts_with("! ")) && l.contains("a-box")), "{human}");
    let shown = String::from_utf8_lossy(&b.command(&["machines", "show", "a-box", "--format", "human"]).output().unwrap().stdout).into_owned();
    assert!(shown.contains("reachable directly") && shown.lines().any(|l| l.trim_start().starts_with("Hosts") && l.contains("1 session")), "{shown}");

    b.env = b_plain;
    let out = b.command(&["hosts", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["tailscale"], false);
    // Tailscale off here, A's node as `gruntas machines` kept it names it.
    assert_eq!((v["machines"][0]["name"].as_str(), v["machines"][0]["direct"].as_bool()), (Some("a-box"), Some(false)), "{v}");
}

/// A tailscaled on a unix socket in `dir`, answering `status` for a node
/// whose tailnet address is loopback, in `state`.
fn fake_tailscaled(dir: &std::path::Path, state: &'static str) -> PathBuf {
    tailscaled(dir, serde_json::json!({"BackendState": state, "Self": {"HostName": "a", "DNSName": "localhost.", "TailscaleIPs": ["127.0.0.1"], "Addrs": [], "UserID": 1, "Online": true}, "Peer": {}}))
}

/// What B's `sync attach` says of its path, until `want` passes.
fn path_until(view: &mut Running, want: &str) -> serde_json::Value {
    view.until(want, |v| v["type"] == "sync.path" && v["path"] == want)
}

/// Ticket 42: with Tailscale up and no gruntas variable set, the host fetches
/// the registry's ticket keys itself, keeps them, and B's session moves to
/// the direct path. It fetches at every hosting: keys kept from before — a
/// key since rotated out — give way to what the registry publishes now.
#[test]
fn r_net_1_sync_host_goes_direct_with_the_ticket_keys_the_registry_publishes() {
    let w = World::new("direct-keys");
    let mut a = w.machine("a");
    let b = w.machine("b");
    let socket = fake_tailscaled(&a.run, "Running");
    a.env.retain(|(k, _)| k != "GRUNTAS_TAILSCALE_SOCKET");
    a.env.push(("GRUNTAS_TAILSCALE_SOCKET".into(), socket.display().to_string()));
    assert!(!a.env.iter().any(|(k, _)| k == "GRUNTAS_RELAY_TICKET_KEYS"));
    let kept = a.home.join(".gruntas/cache/relay-ticket-keys.json");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    std::fs::write(&kept, serde_json::json!({"registry": w.api, "fetchedMs": now, "ticketKeys": {e2e::hex(&gruntas_devregistry::TICKET_KID): "ab".repeat(32)}}).to_string()).unwrap();

    let (host, session) = hosted(&w, &a);
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    let moved = path_until(&mut view, "direct over Tailscale");
    assert!(moved["via"].as_str().unwrap_or_default().starts_with("ws://127.0.0.1:"), "{moved}");
    assert!(!host.stderr().iter().any(|l| l.contains("no direct path")), "A offered a direct path");

    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(kept["registry"], w.api.as_str());
    assert_eq!(kept["ticketKeys"][e2e::hex(&gruntas_devregistry::TICKET_KID)], e2e::hex(&gruntas_devregistry::ticket_public_key()));
}

/// Ticket 42: with Tailscale stopped, the host says in one line that there
/// is no direct path and why, and the session goes by the relay; it asks
/// the registry for no keys it cannot use.
#[test]
fn r_net_1_with_tailscale_stopped_the_host_says_why_in_one_line_and_goes_by_the_relay() {
    let w = World::new("direct-stopped");
    let mut a = w.machine("a");
    let b = w.machine("b");
    let socket = fake_tailscaled(&a.run, "Stopped");
    a.env.retain(|(k, _)| k != "GRUNTAS_TAILSCALE_SOCKET");
    a.env.push(("GRUNTAS_TAILSCALE_SOCKET".into(), socket.display().to_string()));

    let (host, session) = hosted(&w, &a);
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    path_until(&mut view, "relay");
    view.type_line("still by the relay");
    view.until("the turn's end", is("result"));
    let said: Vec<_> = host.stderr().into_iter().filter(|l| l.contains("direct path")).collect();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("Tailscale isn't running: it is Stopped"), "{said:?}");
    assert!(!a.home.join(".gruntas/cache/relay-ticket-keys.json").exists(), "no keys fetched");
}

/// Ticket 42: `GRUNTAS_RELAY_TICKET_KEYS` still wins over the registry's
/// keys, for a stand-in registry: keys that are not the registry's let no
/// viewer onto the direct path, though the registry publishes its own.
#[test]
fn r_net_1_gruntas_relay_ticket_keys_overrides_the_published_keys() {
    let w = World::new("direct-override");
    let mut a = w.machine("a");
    let b = w.machine("b");
    let socket = fake_tailscaled(&a.run, "Running");
    let keys = a.run.join("keys.json");
    std::fs::write(&keys, format!(r#"{{"ticketKeys": {{"{}": "{}"}}}}"#, e2e::hex(&gruntas_devregistry::TICKET_KID), "ab".repeat(32))).unwrap();
    a.env.retain(|(k, _)| k != "GRUNTAS_TAILSCALE_SOCKET");
    a.env.push(("GRUNTAS_TAILSCALE_SOCKET".into(), socket.display().to_string()));
    a.env.push(("GRUNTAS_RELAY_TICKET_KEYS".into(), keys.display().to_string()));

    let (host, session) = hosted(&w, &a);
    let mut view = Running::spawn(b.command(&["sync", "attach", &session]));
    path_until(&mut view, "relay");
    // Past the time B's race for a direct path takes.
    std::thread::sleep(gruntas_harness::sync::viewer::PROBE + Duration::from_secs(2));
    view.type_line("still by the relay");
    view.until("the turn's end", is("result"));
    assert!(!view.seen.iter().any(|l| l.contains("direct over")), "B joined under keys A does not hold: {:?}", view.seen);
    assert!(!a.home.join(".gruntas/cache/relay-ticket-keys.json").exists(), "the registry's keys were not fetched");
    let said = host.stderr();
    assert!(!said.iter().any(|l| l.contains("no direct path")), "A listened, under the named keys: {said:?}");
    assert!(said.iter().any(|l| l.contains("bad_ticket")), "B raced the direct path and its ticket was refused there: {said:?}");
}

/// Waits until `m`'s registry shows `session` with no lease, or panics.
fn no_lease(m: &Machine, session: &str, within: Duration) {
    let deadline = Instant::now() + within;
    while a_lease(m, session).is_some() {
        assert!(Instant::now() < deadline, "A still holds session {session}'s lease");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn a_lease(m: &Machine, session: &str) -> Option<String> {
    m.api.show_sync_session(session).ok().and_then(|s| s.lease).map(|l| l.device)
}

/// `gruntas sync status --json`'s data on `m`, with `env` added.
fn sync_status(m: &Machine, env: &[(&str, &str)]) -> serde_json::Value {
    let out = m.command(&["sync", "status", "--json"]).envs(env.iter().copied()).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["data"].clone()
}

/// R-SYNC-3, R-HOST-2 (ticket 95): A runs a turn in its host daemon with no
/// sync command — kept up as `gruntas machines always-on on` keeps it, with no idle
/// exit — and B lists the session within 5 seconds of the command's start,
/// then follows a prompt it sends to its result. `gruntas sync status` on A
/// counts the bridge, `gruntas sync host` of the session says it is synced
/// already, and `gruntas host stop` gives the lease back as the daemon exits.
#[test]
fn r_sync_3_a_daemon_session_is_listed_elsewhere_with_no_sync_command() {
    let w = World::new("auto");
    let mut a = w.machine("a");
    let b = w.machine("b");
    a.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE");
    a.env.push(("GRUNTAS_HOST_IDLE".into(), "0".into()));
    let started = Instant::now();
    let made = a.command(&["-p", "--daemon", "hello", "--model", "claude/sonnet"]).stdin(Stdio::null()).output().unwrap();
    assert!(made.status.success(), "A runs a turn in its daemon: {}", String::from_utf8_lossy(&made.stderr));
    let session = a.session();
    let host_log = || std::fs::read_to_string(a.home.join(".gruntas/host.log")).unwrap_or_default();

    let listed = loop {
        let out = b.command(&["sync", "sessions", "--json"]).stdin(Stdio::null()).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if v["sessions"].as_array().is_some_and(|l| l.iter().any(|s| s["id"] == session.as_str())) {
            break started.elapsed();
        }
        assert!(started.elapsed() < Duration::from_secs(5), "B never listed {session} within 5 s: {v}\nA's host.log: {}", host_log());
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("listed on B {listed:?} after A's command started");

    // B follows it, live: a prompt it sends runs on A, and its result comes back.
    let mut view = Running::spawn(b.command(&["sync", "attach", &session, "--json"]));
    view.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);
    view.type_line("hello from b");
    let result = view.until("the turn's end", |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!(result["status"], "completed", "{result}");
    assert!(result["result"].as_str().is_some_and(|r| r.contains(ANSWER)), "{result}");
    drop(view);

    let data = sync_status(&a, &[]);
    assert!(data["bridged"].as_u64().is_some_and(|n| n >= 1), "A's daemon bridges it: {data}");
    assert_eq!((data["autoSync"]["on"].as_bool(), data["directory"]["synced"].as_bool()), (Some(true), Some(true)), "{data}");
    // Off as this shell reads it, while the daemon — started with another
    // environment — syncs: said, rather than left as a plain "off".
    let human = a.command(&["sync", "status", "--format", "human"]).env("GRUNTAS_SYNC_AUTO", "0").stdin(Stdio::null()).output().unwrap();
    let human = String::from_utf8_lossy(&human.stdout);
    assert!(human.contains("auto-sync: off (GRUNTAS_SYNC_AUTO)") && human.contains("the running gruntas server still syncs 1 session(s)"), "{human}");

    let again = a.command(&["sync", "host", &session]).stdin(Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(again.status.success() && said.contains("synced already by this machine's host daemon"), "{said}{}", String::from_utf8_lossy(&again.stderr));

    assert!(a_lease(&a, &session).is_some(), "A holds the lease while its daemon runs");
    let stopped = a.command(&["host", "stop"]).stdin(Stdio::null()).output().unwrap();
    assert!(stopped.status.success(), "{}", String::from_utf8_lossy(&stopped.stderr));
    // The exit grace gave it back, rather than leaving it to lapse (60 s).
    no_lease(&a, &session, Duration::from_secs(15));
}

/// R-SYNC-3 (ticket 95): `gruntas sync status` says whether automatic sync is
/// on and why not, whether this directory is synced or what opts it out,
/// and how many sessions the host daemon bridges — none running here.
#[test]
fn r_sync_3_sync_status_says_what_applies_here() {
    let w = World::new("autostatus");
    let a = w.machine("a");
    let data = sync_status(&a, &[]);
    assert_eq!(data["autoSync"], serde_json::json!({"on": true, "why": null}), "{data}");
    assert_eq!(data["directory"], serde_json::json!({"synced": true, "optedOutBy": null}), "{data}");
    assert_eq!(data["bridged"], 0, "{data}");
    let human = a.command(&["sync", "status", "--format", "human"]).stdin(Stdio::null()).output().unwrap();
    let human = String::from_utf8_lossy(&human.stdout);
    for line in ["auto-sync: on", "this directory: synced", "bridged: 0 (no host daemon running)"] {
        assert!(human.lines().any(|l| l == line), "{line:?} in {human}");
    }

    let data = sync_status(&a, &[("GRUNTAS_SYNC_AUTO", "0")]);
    assert_eq!(data["autoSync"], serde_json::json!({"on": false, "why": "GRUNTAS_SYNC_AUTO"}), "{data}");
    assert_eq!(data["directory"]["synced"], false, "{data}");

    let repo = a.repo.display().to_string();
    std::fs::write(a.home.join(".gruntas/config.json"), serde_json::json!({"sync": {"exclude": [repo]}}).to_string()).unwrap();
    let data = sync_status(&a, &[]);
    assert_eq!(data["directory"]["synced"], false, "{data}");
    assert!(data["directory"]["optedOutBy"].as_str().is_some_and(|by| by.contains("sync.exclude") && by.contains(&repo)), "names the entry: {data}");
    let human = a.command(&["sync", "status", "--format", "human"]).stdin(Stdio::null()).output().unwrap();
    let human = String::from_utf8_lossy(&human.stdout);
    assert!(human.lines().any(|l| l == format!("this directory: opted out by sync.exclude ({repo})")), "{human}");

    std::fs::write(a.home.join(".gruntas/config.json"), r#"{"sync": {"auto": "no"}}"#).unwrap();
    let data = sync_status(&a, &[]);
    assert_eq!(data["autoSync"]["on"], false, "a policy that does not read is off: {data}");
    assert!(data["autoSync"]["why"].as_str().is_some_and(|w| w.contains("sync.auto")), "{data}");
}

/// A listener that counts the connections made to it.
fn counting() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = n.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(c);
        }
    });
    (addr, n)
}

/// R-SYNC-1 (ticket 95): a machine that has not set sync up runs a turn in
/// its host daemon as before, and neither the registry nor the relay hears
/// from it — not one connection. `gruntas sync status` fails `not_set_up`,
/// saying automatic sync is off until it is.
#[test]
fn r_sync_1_a_machine_without_sync_makes_no_sync_call() {
    let w = World::new("nosync");
    let ((api, api_seen), (relay, relay_seen)) = (counting(), counting());
    let (repo, env, run) = w.bare("bare", &format!("http://{api}/v1"), &format!("ws://{relay}"));
    let command = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args).env_clear().envs(env.iter().map(|(k, v)| (k, v))).current_dir(&repo).stdin(Stdio::null());
        c
    };
    let made = command(&["-p", "--daemon", "hello", "--model", "claude/sonnet"]).output().unwrap();
    assert!(made.status.success(), "the turn runs: {}", String::from_utf8_lossy(&made.stderr));
    assert!(String::from_utf8_lossy(&made.stdout).contains(ANSWER));
    std::thread::sleep(Duration::from_secs(3));
    let seen = (api_seen.load(std::sync::atomic::Ordering::SeqCst), relay_seen.load(std::sync::atomic::Ordering::SeqCst));
    // The supervisor was told of the turn, and its check stopped at the set-up.
    let log = std::fs::read_to_string(repo.parent().unwrap().join(".gruntas/host.log")).unwrap_or_default();

    let status = command(&["sync", "status"]).output().unwrap();
    let _ = command(&["host", "stop", "--force"]).output();
    let _ = std::fs::remove_dir_all(&run);
    assert_eq!(seen, (0, 0), "no connection to the registry or the relay");
    assert!(log.contains("automatic sync is not set up here"), "the daemon's check ran: {log}");
    let err = String::from_utf8_lossy(&status.stderr);
    assert!(!status.status.success() && err.contains("not_set_up") && err.contains("Not set up on this machine"), "{err}");
}

/// R-SYNC-3 (ticket 95), failing closed in the daemon itself: on a machine
/// with sync set up, a turn in the host daemon syncs nothing when
/// config.json turns automatic sync off, or when the session's directory
/// opts out with `.gruntas/no-sync` — the registry never hears of the
/// session, and host.log says why.
#[test]
fn r_sync_3_the_daemon_syncs_nothing_the_policy_leaves_out() {
    let w = World::new("autooff");
    let off = w.machine("a");
    std::fs::write(off.home.join(".gruntas/config.json"), r#"{"sync": {"auto": false}}"#).unwrap();
    let marked = w.machine("b");
    std::fs::create_dir_all(marked.repo.join(".gruntas")).unwrap();
    std::fs::write(marked.repo.join(".gruntas/no-sync"), "").unwrap();
    for (m, why) in [(&off, "automatic sync is off (sync.auto in config.json)"), (&marked, "opts")] {
        let made = m.command(&["-p", "--daemon", "hello", "--model", "claude/sonnet"]).stdin(Stdio::null()).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let session = m.session();
        let deadline = Instant::now() + Duration::from_secs(10);
        let log = loop {
            let log = std::fs::read_to_string(m.home.join(".gruntas/host.log")).unwrap_or_default();
            if log.contains(why) {
                break log;
            }
            assert!(Instant::now() < deadline, "host.log never said {why:?}: {log}");
            std::thread::sleep(Duration::from_millis(50));
        };
        if why == "opts" {
            assert!(log.contains(&format!("session {session} is not synced automatically")) && log.contains(".gruntas/no-sync"), "{log}");
        }
        assert_eq!(m.api.show_sync_session(&session).unwrap_err().status, 404, "the registry never heard of {session}");
    }
}

/// R-HOST-3, R-NET-4: A's host daemon runs with sync set up and no
/// Tailscale anywhere; B's `gruntas machines --json` lists A as announced and
/// online, with its instances and its trusted repository, and the text
/// says so under A's line.
#[test]
fn r_host_3_gruntas_hosts_shows_an_announced_host_online_with_no_tailscale() {
    let w = World::new("announced");
    let mut a = w.machine("a");
    let b = w.machine("b");
    a.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE");
    a.env.push(("GRUNTAS_HOST_IDLE".into(), "0".into()));
    std::fs::write(a.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [a.repo]}).to_string()).unwrap();
    let made = a.command(&["-p", "--daemon", "hello", "--model", "claude/sonnet"]).stdin(Stdio::null()).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let deadline = Instant::now() + Duration::from_secs(20);
    let (v, h) = loop {
        let out = b.command(&["hosts", "--json"]).stdin(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        if let Some(h) = v["machines"].as_array().and_then(|l| l.iter().find(|h| h["name"] == "a" && h["announced"] == true)).cloned() {
            break (v, h);
        }
        assert!(Instant::now() < deadline, "B never saw A announced: {v}\nA's host.log: {}", std::fs::read_to_string(a.home.join(".gruntas/host.log")).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(250));
    };
    assert_eq!((v["tailscale"].as_bool(), v["unopened"].as_u64()), (Some(false), Some(0)), "{v}");
    // Nothing answered: that is said, not that Tailscale is stopped.
    assert!(v["tailscaleReason"].as_str().is_some_and(|s| s.contains("no-tailscaled.sock")), "{v}");
    assert_eq!((h["online"].as_bool(), h["direct"].as_bool(), h["thisMachine"].as_bool()), (Some(true), Some(false), Some(false)), "online with no Tailscale: {h}");
    assert!(h["lastSeen"].as_str().is_some_and(|s| !s.is_empty()) && h["version"].as_str().is_some_and(|s| !s.is_empty()), "{h}");
    let claude = h["instances"].as_array().unwrap().iter().find(|i| i["kind"] == "claude-code").cloned().unwrap_or_default();
    assert_eq!((claude["ready"].as_bool(), claude["state"].as_str()), (Some(true), Some("ready")), "{h}");
    assert!(claude["models"].as_array().is_some_and(|m| !m.is_empty()), "{h}");
    assert_eq!(h["directories"], serde_json::json!([a.repo]), "{h}");
    // R-AUP-17: its auto-upgrade, through the announcement: a test build
    // is a source build, which auto-upgrade never touches.
    assert_eq!(h["autoUpgrade"]["state"], "unsupported", "{h}");

    let human = b.command(&["hosts", "--format", "human"]).stdin(Stdio::null()).output().unwrap();
    let human = String::from_utf8_lossy(&human.stdout);
    // The table row; the rest of what it announced is `machines show`'s.
    assert!(human.lines().any(|l| l.starts_with("✓ a ") || l.starts_with("! a ")), "{human}");
    let shown = String::from_utf8_lossy(&b.command(&["machines", "show", "a", "--format", "human"]).stdin(Stdio::null()).output().unwrap().stdout).into_owned();
    let has = |key: &str, part: &str| shown.lines().any(|l| l.trim_start().starts_with(key) && l.contains(part));
    assert!(shown.contains("online") && has("Reach", "gruntas can't see Tailscale here: tailscaled") && !shown.contains("Tailscale isn't running") && has("Ready", "claude (") && has("Directories", "") && has("Upgrades", "unsupported: "), "{shown}");
}

/// A with sync set up, its repository trusted and its host daemon kept up
/// by `gruntas host serve`, announced; and B, a second home on the same
/// person's list, which has seen A's announcement.
fn serving(w: &World) -> (Machine, Machine, Running) {
    let mut a = w.machine("a");
    let b = w.machine("b");
    a.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE");
    a.env.push(("GRUNTAS_HOST_IDLE".into(), "0".into()));
    std::fs::write(a.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [a.repo]}).to_string()).unwrap();
    let serve = Running::spawn(a.command(&["host", "serve"]));
    a_as_b_sees_it(&b, &a, |h| h["announced"] == true && h["online"] == true);
    (a, b, serve)
}

/// A's row in B's `gruntas machines --json`, once it passes `want`.
fn a_as_b_sees_it(b: &Machine, a: &Machine, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let out = b.command(&["hosts", "--json"]).stdin(Stdio::null()).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if let Some(h) = v["machines"].as_array().and_then(|l| l.iter().find(|h| h["name"] == "a")).filter(|h| want(h)) {
            return h.clone();
        }
        assert!(Instant::now() < deadline, "B never saw A as wanted: {v}\nA's host.log: {}", std::fs::read_to_string(a.home.join(".gruntas/host.log")).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Make `repo` a real repository with one commit on `main`: a start there
/// makes a worktree from its default branch.
fn committed(repo: &Path) {
    let out = Command::new("git").current_dir(repo).args(["-c", "init.defaultBranch=main", "init", "-q"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new("git").current_dir(repo).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// The commands the stand-in holds, by its own read.
fn commands_held(w: &World) -> Vec<serde_json::Value> {
    let url = format!("{}/_host_commands", w.api.trim_end_matches("/v1"));
    let body = ureq::get(&url).call().unwrap().body_mut().read_to_string().unwrap();
    serde_json::from_str::<serde_json::Value>(&body).unwrap()["commands"].as_array().cloned().unwrap()
}

/// `gruntas sync new` on B, run to its end, refused: its stderr.
fn sync_new_refused(w: &World, b: &Machine, args: &[&str]) -> String {
    let out = b.command(&[&["sync", "new"], args].concat()).stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "refused: {err}{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(commands_held(w), Vec::<serde_json::Value>::new(), "nothing was sent: {err}");
    err
}

/// R-HOST-4, R-SYNC-2: B starts a session on A with `gruntas sync new` and
/// follows it as stream-json; the turn runs on A, which holds it — `gruntas
/// sync sessions` on A lists it — and its lines reach B.
#[test]
fn r_host_4_sync_new_starts_a_session_on_a_and_b_follows_it_live() {
    let w = World::new("new");
    let (a, b, _serve) = serving(&w);
    committed(&a.repo);
    let repo = a.repo.display().to_string();
    let mut view = Running::spawn(b.command(&["sync", "new", "--host", "A", "--cwd", &repo, "--json", "say hi"]));
    view.said("the wait", |l| l == "gruntas: asked a to start the session, waiting for it (up to 10 s)…");
    // A's next refresh takes the command up, within 10 s, and its
    // automatic sync the session; a loaded runner is given room for both.
    let started = view.heard_within("the turn", true, Duration::from_secs(45), |v| v["type"] == "turn.started");
    let h = a_as_b_sees_it(&b, &a, |h| h["announced"] == true);
    let first = h["instances"].as_array().unwrap().iter().find(|i| i["ready"] == true && i["models"][0].is_string()).cloned().unwrap();
    assert_eq!(started["model"], serde_json::json!({"instance": first["name"], "model": first["models"][0]}), "A's first ready model: {started}");
    let answer = view.until("the answer", |v| v["type"] == "item.completed" && v["item"]["kind"] == "assistantText");
    assert!(answer["item"]["text"].as_str().is_some_and(|t| t.contains(ANSWER)), "{answer}");
    view.until("the turn's end", |v| v["type"] == "turn.completed");
    let session = started["sessionId"].as_str().unwrap().to_string();
    drop(view);
    let held = commands_held(&w);
    assert_eq!(held.iter().map(|c| c["answered"].as_bool()).collect::<Vec<_>>(), [Some(true)], "one command, answered: {held:?}");

    let out = a.command(&["sync", "sessions", "--json"]).stdin(Stdio::null()).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let listed = v["sessions"].as_array().unwrap().iter().find(|s| s["id"] == session.as_str()).cloned().unwrap_or_else(|| panic!("A lists {session}: {v}"));
    // In a fresh worktree of the clone, never the clone itself (the
    // Direction spec, D2).
    let cwd = listed["cwd"].as_str().unwrap_or_default();
    assert!(cwd != repo && Path::new(cwd).starts_with(a.worktrees()), "{listed}");
    // A has the log: the one writer (R-SYNC-2).
    assert_eq!(a.session(), session);
}

/// R-EASE-10: `gruntas sessions new --on` starts a session on A as `sync new
/// --host` does; `gruntas sessions` on B then lists it after B's own, under A's
/// name, as data too, and `sessions attach` follows it.
#[test]
fn r_ease_10_sessions_lists_every_machine_and_new_on_and_attach_work() {
    let w = World::new("easenew");
    let (a, b, _serve) = serving(&w);
    committed(&a.repo);
    let repo = a.repo.display().to_string();
    let mut view = Running::spawn(b.command(&["sessions", "new", "--on", "A", "--cwd", &repo, "--json", "say hi"]));
    let started = view.heard_within("the turn", true, Duration::from_secs(45), |v| v["type"] == "turn.started");
    view.until("the turn's end", |v| v["type"] == "turn.completed");
    let session = started["sessionId"].as_str().unwrap().to_string();
    drop(view);

    // A's automatic sync takes the session up to the registry shortly after;
    // a loaded runner is given room.
    let deadline = Instant::now() + Duration::from_secs(60);
    let listed = loop {
        let out = b.command(&["sessions", "--json"]).stdin(Stdio::null()).output().unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if let Some(s) = v["data"]["sessions"].as_array().and_then(|l| l.iter().find(|s| s["id"] == session.as_str())) {
            break s.clone();
        }
        assert!(Instant::now() < deadline, "B never listed {session}: {v}");
        std::thread::sleep(Duration::from_millis(250));
    };
    assert_eq!((listed["machine"].as_str(), listed["this_machine"].as_bool(), listed["synced"].as_bool()), (Some("a"), Some(false), Some(true)), "{listed}");
    // `--on` and `--cwd` start in a fresh worktree too (D2).
    let dir = listed["directory"].as_str().unwrap_or_default();
    assert!(dir != repo && Path::new(dir).starts_with(a.worktrees()), "{listed}");
    let out = b.command(&["sessions", "--format", "human"]).stdin(Stdio::null()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Machine") && text.lines().any(|l| l.contains(&session) && l.split_whitespace().any(|w| w == "a")), "{text}");

    let mut view = Running::spawn(b.command(&["sessions", "attach", &session, "--json"]));
    view.heard_within("the host", true, Duration::from_secs(45), |v| v["type"] == "sync.host" && v["present"] == true);
}

/// R-EASE-10: the `sync` forms and `sessions sync` work as before and are
/// left out of the help lists; `help --all` still has them.
#[test]
fn r_ease_10_the_old_forms_stay_but_are_hidden() {
    let w = World::new("easehid");
    let b = w.machine("b");
    let help = |args: &[&str]| String::from_utf8_lossy(&b.command(args).stdin(Stdio::null()).output().unwrap().stdout).into_owned();
    let (sessions, sync, all) = (help(&["help", "sessions"]), help(&["help", "sync"]), help(&["help", "--all"]));
    let has = |text: &str, usage: &str| text.lines().any(|l| l.trim_start().starts_with(usage));
    assert!(has(&sessions, "attach ") && has(&sessions, "take ") && has(&sessions, "new "), "{sessions}");
    assert!(!sessions.contains("gruntas sessions sync") && !has(&sessions, "sync [--no-network]"), "{sessions}");
    assert!(!has(&sync, "sessions") && !has(&sync, "attach") && !has(&sync, "take") && !has(&sync, "new") && has(&sync, "status"), "{sync}");
    for old in ["sync sessions", "sync attach", "sync take", "sync new", "sessions sync"] {
        assert!(has(&all, old), "{old} is in help --all: {all}");
    }
    // Still routed: refused for want of keys or a session id, not as unknown.
    for args in [&["sync", "sessions"][..], &["sync", "attach", "x"], &["sync", "take", "x"], &["sync", "new", "--host", "a", "--cwd", "/x", "hi"], &["sessions", "attach", "x"], &["sessions", "take", "x"], &["sessions", "new", "--on", "a", "--cwd", "/x", "hi"]] {
        let out = b.command(args).stdin(Stdio::null()).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("No command called") && !err.contains("No flag called"), "{args:?}: {err}");
    }
}

/// R-HOST-4: A stopped cleanly takes its presence with it. B's `sync new`
/// says A is offline and how to bring it up, and sends nothing.
#[test]
fn r_host_4_an_offline_host_is_refused_and_nothing_is_sent() {
    let w = World::new("newoff");
    let (a, b, mut serve) = serving(&w);
    let stopped = a.command(&["host", "stop"]).stdin(Stdio::null()).output().unwrap();
    assert!(stopped.status.success(), "{}", String::from_utf8_lossy(&stopped.stderr));
    // Its presence goes as it exits, after `host stop` has returned.
    let deadline = Instant::now() + Duration::from_secs(20);
    while serve.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "A's daemon never exited: {:?}", serve.stderr());
        std::thread::sleep(Duration::from_millis(100));
    }
    let presences = || ureq::get(&format!("{}/_presences", w.api.trim_end_matches("/v1"))).call().unwrap().body_mut().read_to_string().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while serde_json::from_str::<serde_json::Value>(&presences()).unwrap()["presences"] != serde_json::json!([]) {
        assert!(Instant::now() < deadline, "A's presence stayed: {}", presences());
        std::thread::sleep(Duration::from_millis(100));
    }
    let err = sync_new_refused(&w, &b, &["--host", "a", "--cwd", &a.repo.display().to_string(), "say hi"]);
    assert!(err.contains("a is offline (") && err.contains("): start gruntas there, or gruntas server install"), "{err}");
    let err = sync_new_refused(&w, &b, &["--host", "nobody", "--cwd", "/x", "say hi"]);
    // D8 (machine names, MN03): refused listing what the machines answer to.
    assert!(err.contains("No machine answers to") && err.contains("nobody") && err.contains("Name one of: a, b."), "{err}");
}

/// R-HOST-4: a directory A did not announce — its home, untrusted — is
/// refused from the announcement, naming what A does offer; nothing is sent.
#[test]
fn r_host_4_a_directory_a_did_not_offer_is_refused() {
    let w = World::new("newdir");
    let (a, b, _serve) = serving(&w);
    let home = a.home.display().to_string();
    let err = sync_new_refused(&w, &b, &["--host", "a", "--cwd", &format!("{home}/"), "say hi"]);
    assert!(err.contains(&format!("a does not offer {home}; it offers: {}", a.repo.display())), "{err}");
}

/// R-SWITCH-4, R-HOST-4: a model on an instance A does not have, or has
/// and not ready, is refused with the fix A announced; nothing is sent.
#[test]
fn r_switch_4_a_model_a_cannot_run_is_refused_with_the_fix() {
    let w = World::new("newmodel");
    let (a, b, _serve) = serving(&w);
    let repo = a.repo.display().to_string();
    let err = sync_new_refused(&w, &b, &["--host", "a", "--cwd", &repo, "--model", "nope/x", "say hi"]);
    assert!(err.contains("a can't run nope/x: it has no instance nope: its instances: "), "{err}");
    let h = a_as_b_sees_it(&b, &a, |h| h["announced"] == true);
    let unready = h["instances"].as_array().unwrap().iter().find(|i| i["ready"] == false && i["fix"].is_string()).cloned().unwrap_or_else(|| panic!("A announces an instance that is not ready: {h}"));
    let (name, fix) = (unready["name"].as_str().unwrap(), unready["fix"].as_str().unwrap());
    let err = sync_new_refused(&w, &b, &["--host", "a", "--cwd", &repo, "--model", &format!("{name}/some-model"), "say hi"]);
    assert!(err.contains(&format!("a can't run {name}/some-model: {fix}")), "{err}");
}

/// R-HOST-4: the host picks the permissions. `sync new` has no
/// `--permission-mode`, and refuses one as an unknown flag before it asks
/// anything; its help offers none.
#[test]
fn r_host_4_sync_new_offers_no_permission_mode() {
    let w = World::new("newmode");
    let b = w.machine("b");
    let err = sync_new_refused(&w, &b, &["--host", "a", "--cwd", "/x", "--permission-mode", "unhinged", "say hi"]);
    assert!(err.contains("unknown flag --permission-mode for gruntas sync new"), "{err}");
    let help = b.command(&["help", "sync", "new"]).stdin(Stdio::null()).output().unwrap();
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--host") && help.contains("--cwd") && help.contains("--model") && !help.lines().any(|l| l.trim_start().starts_with("--permission-mode")), "{help}");
}

/// `git args…` in `dir`, which must succeed.
fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]).args(args).current_dir(dir).env_remove("GIT_DIR").output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Kills every `gruntas sync take <session>` still running: the take a host
/// ran for a `take` command hosts the session until stopped, detached from
/// the daemon that started it.
struct Takes(String);

impl Drop for Takes {
    fn drop(&mut self) {
        let want = format!("sync\0take\0{}\0", self.0);
        let running = || -> Vec<i32> {
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().to_string_lossy().parse::<i32>().ok().filter(|_| std::fs::read(e.path().join("cmdline")).is_ok_and(|c| c.windows(want.len()).any(|w| w == want.as_bytes()))))
                .collect()
        };
        // SAFETY: signals to processes this test started.
        let signal = |sig| running().into_iter().for_each(|pid| {
            unsafe { libc::kill(pid, sig) };
        });
        signal(libc::SIGTERM);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !running().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        signal(libc::SIGKILL);
    }
}

/// A, B and C on one person's list. A and B hold clones of one repository
/// with a commit, and B's host daemon is kept up offering its clone, with
/// `b_env` its environment's change; A hosts a session it made in its
/// clone with `gruntas sync host`. C, a third home that never hosts (as a
/// viewer would), sees B announced.
struct Moving {
    // Dropped first, in this order: the take B ran, then the hosts, then
    // the machines, whose drops stop their daemons for good.
    _takes: Takes,
    _serve: Running,
    _host_a: Running,
    a: Machine,
    b: Machine,
    c: Machine,
    session: String,
    ids: [gruntas_client::e2e::DeviceId; 3],
}

impl Moving {
    fn new(w: &World, b_env: impl FnOnce(&mut Vec<(String, String)>)) -> Moving {
        let a = w.machine("a");
        let mut b = w.machine("b");
        let c = w.machine("c");
        let origin = w.root.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q"]);
        std::fs::write(origin.join("README.md"), "one\n").unwrap();
        git(&origin, &["add", "README.md"]);
        git(&origin, &["commit", "-q", "-m", "one"]);
        for m in [&a, &b] {
            std::fs::remove_dir_all(&m.repo).unwrap();
            git(&w.root, &["clone", "-q", &origin.display().to_string(), &m.repo.display().to_string()]);
        }
        b.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE");
        b.env.push(("GRUNTAS_HOST_IDLE".into(), "0".into()));
        let mut env = b.env.clone();
        b_env(&mut env);
        std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
        let mut serve = b.command(&["host", "serve"]);
        serve.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
        let serve = Running::spawn(serve);
        let (host_a, session) = hosted(w, &a);
        let takes = Takes(session.clone());
        let device = |m: &Machine| Keystore::new(&m.home.join(".gruntas")).device().unwrap().unwrap().id();
        let ids = [device(&a), device(&b), device(&c)];
        let deadline = Instant::now() + Duration::from_secs(20);
        while !c.api.list_presences().unwrap_or_default().iter().any(|p| p.device == ids[1].to_string() && p.online) {
            assert!(Instant::now() < deadline, "B never announced itself: {}", std::fs::read_to_string(b.home.join(".gruntas/host.log")).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(250));
        }
        Moving { _takes: takes, _serve: serve, _host_a: host_a, a, b, c, session, ids }
    }

    /// C's take `n` of the session into B's `cwd`, sent through gruntas-api
    /// as a viewer sends it, and B's answer, opened.
    fn ask(&self, w: &World, n: u32, cwd: &std::path::Path) -> gruntas_client::host_command::HostAnswer {
        self.ask_as(w, n, cwd, None)
    }

    /// `ask`, the take carrying `origin`.
    fn ask_as(&self, w: &World, n: u32, cwd: &std::path::Path, origin: Option<gruntas_client::protocol::Origin>) -> gruntas_client::host_command::HostAnswer {
        let take = gruntas_client::host_command::HostCommand::Take { session_id: self.session.clone(), cwd: cwd.display().to_string(), origin, from_log: None };
        self.send(w, n, &take)
    }

    /// C's `take` `n`, sent to B, and B's answer, opened.
    fn send(&self, w: &World, n: u32, take: &gruntas_client::host_command::HostCommand) -> gruntas_client::host_command::HostAnswer {
        use gruntas_client::host_command;
        let [_, b, c] = &self.ids;
        let keys = Keystore::new(&self.c.home.join(".gruntas")).user_keys().unwrap().unwrap();
        let chain = w.people.lock().unwrap().chain().clone();
        let id = format!("0190f3c1-8a2b-4c4d-9e5f-{n:012x}");
        let sealed = host_command::seal_command(take, &id, c, b, &keys, chain.generation()).unwrap();
        self.c.api.send_host_command(&b.to_string(), &id, &sealed).unwrap();
        // B sees it at its next refresh, within 10 s, and the take waits on
        // A's handoff: a loaded runner is given room for both.
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(sealed) = self.c.api.host_command(&b.to_string(), &id).unwrap().answer {
                return host_command::open_answer(&sealed, &id, b, c, &keys, &chain).unwrap();
            }
            assert!(Instant::now() < deadline, "B never answered: {}", std::fs::read_to_string(self.b.home.join(".gruntas/host.log")).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// The session's lease, as C reads it: whose device.
    fn holder(&self) -> Option<String> {
        a_lease(&self.c, &self.session)
    }
}

/// R-HAND-4, R-HAND-1, R-SYNC-2, R-HOST-4: C, a third device that never
/// hosts (as a viewer), moves A's session to B. A directory B does not
/// offer is refused first, and nothing moves. Then a `take` into B's clone
/// of the session's repository: B runs `gruntas sync take` itself and answers
/// `taken`; the lease is B's, B's log has `session.moved`, and the next
/// prompt, sent from C, runs on B.
#[test]
fn r_hand_4_a_third_device_moves_a_session_from_a_to_b() {
    use gruntas_client::host_command::HostAnswer;
    let w = World::new("take");
    let m = Moving::new(&w, |_| {});
    let (a_id, b_id) = (m.ids[0].to_string(), m.ids[1].to_string());
    let session = m.session.clone();

    let refused = m.ask(&w, 1, &m.b.home);
    assert!(matches!(&refused, HostAnswer::Refused { code, .. } if code == "directory_not_offered"), "{refused:?}");
    assert_eq!(m.holder(), Some(a_id), "nothing moved");

    let taken = m.ask(&w, 2, &m.b.repo);
    assert_eq!(taken, HostAnswer::Taken { session_id: session.clone() }, "B's take.log: {}", std::fs::read_to_string(m.b.home.join(format!(".gruntas/takes/{session}.log"))).unwrap_or_default());
    assert_eq!(m.holder(), Some(b_id), "the lease is B's (R-SYNC-2)");
    let b_log = || std::fs::read_to_string(m.b.home.join(".gruntas/sessions").join(&session).join("events.jsonl")).unwrap_or_default();
    assert!(b_log().contains("\"session.moved\""), "B's log has session.moved: {}", b_log());

    // The next prompt, from C, runs on B.
    let mut view = Running::spawn(m.c.command(&["sync", "attach", &session, "--json"]));
    view.heard_within("the host", true, Duration::from_secs(60), |v| v["type"] == "sync.host" && v["present"] == true);
    view.type_line("hello from c on b");
    let result = view.heard_within("the turn's end", true, Duration::from_secs(60), |v| v["type"] == "result" && v["sessionId"] == session.as_str());
    assert_eq!(result["status"], "completed", "{result}");
    assert!(b_log().contains("hello from c on b"), "the turn ran on B: {}", b_log());
    let a_log = std::fs::read_to_string(m.a.home.join(".gruntas/sessions").join(&session).join("events.jsonl")).unwrap_or_default();
    assert!(!a_log.contains("hello from c on b"), "and not on A");
}

/// Central state D18, D16 (CS09): A's machine asleep — its host gone, its
/// lease lapsed — a person continues the session on B from its synced log:
/// a `take` with `fromLog` naming the repository. While A's lease holds, B's
/// `gruntas sync take --from-log` refuses, since a handoff can move the work;
/// once it lapses, B picks its own clone of that repository, continues the
/// session there in a fresh worktree at the pushed commits, keeping its id
/// (so a list it holds follows it), and hosts it.
#[test]
fn cs09_a_session_whose_host_sleeps_continues_on_another_machine_from_its_synced_log() {
    use gruntas_client::host_command::{HostAnswer, HostCommand};
    use gruntas_client::protocol::{Attendance, Origin, OriginKind};
    let w = World::new("fromlog");
    let mut m = Moving::new(&w, |_| {});
    // B's clone names the repository by a remote that is a project (a local
    // path, or an insteadOf rewriting to one, is a local project: projects
    // D5), its commits fetched from the local origin by hand, since that
    // remote can't be reached.
    let origin = w.root.join("origin").display().to_string();
    git(&m.b.repo, &["remote", "set-url", "origin", "https://git.example.invalid/acme/app.git"]);
    let fetch = || git(&m.b.repo, &["fetch", "--quiet", &origin, "+refs/heads/*:refs/remotes/origin/*"]);
    fetch();
    let person = Some(Origin { role: None, kind: OriginKind::Person, session_id: None, device: None, attendance: Some(Attendance::Attended), via: None });
    let cont = |project: &str| HostCommand::Take { session_id: m.session.clone(), cwd: String::new(), origin: person.clone(), from_log: Some(project.into()) };

    let none = m.send(&w, 1, &cont("git.example.invalid/acme/other"));
    assert!(matches!(&none, HostAnswer::Refused { code, .. } if code == "no_clone"), "{none:?}");
    let awake = m.send(&w, 2, &cont("git.example.invalid/acme/app"));
    let HostAnswer::Refused { code, message } = &awake else { panic!("not refused while A hosts: {awake:?}") };
    assert!(code == "take_refused" && message.contains("has a host that is up"), "a host that is up hands its work over instead: {message}");
    assert_eq!(m.holder(), Some(m.ids[0].to_string()), "nothing moved");

    // A sleeps: its host gone without a word, its lease lapsed.
    let _ = m._host_a.child.kill();
    let _ = m._host_a.child.wait();
    w.shift.store((gruntas_harness::sync::host::LEASE_TTL as i64 + 5) * 1000, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(m.holder(), None, "A's lease lapsed");

    fetch();
    let taken = m.send(&w, 3, &cont("git.example.invalid/acme/app"));
    assert_eq!(taken, HostAnswer::Taken { session_id: m.session.clone() }, "B's take.log: {}", std::fs::read_to_string(m.b.home.join(format!(".gruntas/takes/{}.log", m.session))).unwrap_or_default());
    let deadline = Instant::now() + Duration::from_secs(30);
    while m.holder() != Some(m.ids[1].to_string()) {
        assert!(Instant::now() < deadline, "B never took the lease");
        std::thread::sleep(Duration::from_millis(250));
    }
    let take_log = std::fs::read_to_string(m.b.home.join(format!(".gruntas/takes/{}.log", m.session))).unwrap_or_default();
    assert!(take_log.contains("from its synced log") && take_log.contains("uncommitted work on its last machine stays there"), "{take_log}");
    let b_log = std::fs::read_to_string(m.b.home.join(".gruntas/sessions").join(&m.session).join("events.jsonl")).unwrap_or_default();
    assert!(b_log.contains("\"session.moved\""), "the session keeps its id and its log on B: {b_log}");
}

/// R-CRED-1, R-HAND-4: B has no Claude Code for the instance the session runs on.
/// C's take into B's clone is refused by B's own take, before anything
/// moves, with its fix as the message; the session stays on A.
#[test]
fn r_cred_1_a_take_b_cannot_run_is_refused_with_its_fix_and_the_session_stays() {
    use gruntas_client::host_command::HostAnswer;
    let w = World::new("takeno");
    let m = Moving::new(&w, |env| {
        env.retain(|(k, _)| k != "PATH");
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
    });
    let refused = m.ask(&w, 1, &m.b.repo);
    let HostAnswer::Refused { code, message } = &refused else { panic!("not refused: {refused:?}") };
    assert_eq!(code, "take_refused", "{message}");
    assert!(message.contains("stays where it is") && !message.contains('{'), "the take's own fix: {message}");
    assert_eq!(m.holder(), Some(m.ids[0].to_string()), "the session stays on A");
}

/// R-SEC-4, D4: a take, as a host command, is held to B's `steer` setting
/// before B moves anything: an agent that is unattended, or that names no
/// session, is refused under `attended` — naming the setting and how a
/// person changes it — and the session stays on A; once a person sets `any`
/// the same take moves it.
#[test]
fn r_sec_4_a_take_is_held_to_the_steer_setting_of_the_host_that_takes() {
    use gruntas_client::host_command::HostAnswer;
    use gruntas_client::protocol::{Attendance, Origin, OriginKind};
    let w = World::new("takesteer");
    let m = Moving::new(&w, |_| {});
    let agent = |session: Option<&str>, attendance| Some(Origin { role: None, kind: OriginKind::Agent, session_id: session.map(String::from), device: None, attendance, via: None });
    let other = "01a0ec7b-0000-7000-8000-0000000000b2";
    std::fs::write(m.b.home.join(".gruntas/config.json"), serde_json::json!({"steer": "attended"}).to_string()).unwrap();
    for (n, who, origin) in [(1, "an agent with no session", agent(None, None)), (2, "an unattended agent", agent(Some(other), Some(Attendance::Unattended)))] {
        let refused = m.ask_as(&w, n, &m.b.repo, origin);
        let HostAnswer::Refused { code, message } = &refused else { panic!("{who}: not refused: {refused:?}") };
        assert_eq!(code, "steer_refused", "{who}: {message}");
        assert!(message.contains("steer setting is attended") && message.contains("gruntas config set steer") && message.contains("terminal"), "{who}: {message}");
        assert_eq!(m.holder(), Some(m.ids[0].to_string()), "{who}: the session stays on A");
    }
    std::fs::write(m.b.home.join(".gruntas/config.json"), serde_json::json!({"steer": "any"}).to_string()).unwrap();
    let taken = m.ask_as(&w, 3, &m.b.repo, agent(None, None));
    assert_eq!(taken, HostAnswer::Taken { session_id: m.session.clone() }, "B's take.log: {}", std::fs::read_to_string(m.b.home.join(format!(".gruntas/takes/{}.log", m.session))).unwrap_or_default());
    assert_eq!(m.holder(), Some(m.ids[1].to_string()), "under `any` the take moved it");
}

/// R-SEC-5, D6: `sync attach` marks what it sends as a person's only when its
/// input is a terminal. Piped, it is an agent with no session, which A's
/// default `attended` refuses; on a terminal the same line passes the setting
/// (and A answers that no turn is running).
#[test]
fn r_sec_5_sync_attach_is_a_person_only_on_a_terminal() {
    let w = World::new("attachorigin");
    let a = w.machine("a");
    let b = w.machine("b");
    let (host, session) = hosted(&w, &a);
    std::fs::remove_file(a.home.join(".gruntas/config.json")).unwrap();

    let mut piped = Running::spawn(b.command(&["sync", "attach", &session]));
    piped.until("the host", |v| v["type"] == "sync.host" && v["present"] == true);
    piped.type_line("/interrupt");
    let acked = piped.heard("its refusal", false, |v| v["type"] == "sync.acked" && !v["error"].is_null());
    let error = acked["error"].as_str().unwrap();
    assert!(error.contains("steer setting is attended") && error.contains("gruntas config set steer") && error.contains("terminal"), "{error}");
    drop(piped.child.stdin.take());

    let mut c = b.command(&["sync", "attach", &session]);
    c.env("TERM", "xterm-256color");
    let mut t = pty::Pty::spawn(c, 120, 40);
    assert!(t.wait_for("\"sync.host\"", Duration::from_secs(20)).is_some(), "{:?}\nA: {:?}", t.text(), host.stderr());
    t.write(b"/interrupt\r");
    assert!(t.wait_for("no turn running", Duration::from_secs(20)).is_some(), "a person's passes the setting: {:?}", t.text());
    assert!(!t.text().contains("steer setting"), "{:?}", t.text());
    t.write(b"\x04");
    assert!(t.wait(Duration::from_secs(20)).is_some(), "{:?}", t.text());
}

/// A and B with one repository, real clones of one origin announced as
/// `github.com/acme/app`; A trusting it, taking edits without asking,
/// letting tasks run commands (OC07), and
/// serving, announced as accepting work; B having seen it so.
fn allocating(w: &World) -> (Machine, Machine, Running) {
    let mut a = w.machine("a");
    let b = w.machine("b");
    let git = |dir: &std::path::Path, args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]).args(args).current_dir(dir).stdout(Stdio::null()).status().unwrap().success(), "git {args:?}");
    let seed = w.root.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q"]);
    std::fs::write(seed.join("lib.rs"), "fn a() {}\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "base"]);
    git(&w.root, &["clone", "-q", "--bare", "seed", "origin.git"]);
    for m in [&a, &b] {
        std::fs::remove_dir_all(&m.repo).unwrap();
        git(&w.root, &["clone", "-q", "origin.git", m.repo.to_str().unwrap()]);
        git(&m.repo, &["remote", "set-url", "origin", "https://github.com/acme/app.git"]);
    }
    a.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE");
    a.env.push(("GRUNTAS_HOST_IDLE".into(), "0".into()));
    // A has room whatever the runner's load: A and B are one machine, and a
    // full test run on a 3-core runner reads busy by load (R-ALLOC-1), so
    // a task with no host waited placement's ten minutes for room (DC02).
    // Nobody at its keyboard either, so no person's reserve comes off it
    // (FL14) on a desktop in use.
    a.env.push((gruntas_harness::sync::announce::IDLE_ROOM.into(), "idle".into()));
    a.env.retain(|(k, _)| k != "GRUNTAS_TEST_ATTENDED");
    a.env.push(("GRUNTAS_TEST_ATTENDED".into(), "no".into()));
    std::fs::write(a.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [a.repo]}).to_string()).unwrap();
    std::fs::write(a.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "acceptEdits"}, "sync": {"commands": true}}).to_string()).unwrap();
    let serve = Running::spawn(a.command(&["host", "serve"]));
    let _ = machines_row(&b, "a", |m| m["online"] == true && m["accepting"] == true && m["runsCommands"] == true && m["repositories"].as_array().is_some_and(|r| !r.is_empty()));
    (a, b, serve)
}

/// Whether A lets tasks run commands (OC07), as its person sets it there;
/// B having seen it so.
fn lets_commands(a: &Machine, b: &Machine, on: bool) {
    let out = a.command(&["server", "commands", if on { "on" } else { "off" }]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let _ = machines_row(b, "a", |m| m["runsCommands"] == on);
}

/// `name`'s row in `m`'s `gruntas machines --json`, once it passes `want`.
fn machines_row(m: &Machine, name: &str, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let out = m.command(&["machines", "--json"]).stdin(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        if let Some(row) = v["machines"].as_array().and_then(|l| l.iter().find(|r| r["name"] == name)).filter(|r| want(r)) {
            return row.clone();
        }
        assert!(Instant::now() < deadline, "never saw {name} as wanted: {v}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// gruntas-mcp on `m`, in its repository, spoken to a line at a time.
struct Mcp {
    child: Child,
    /// None once closed, as by a client that went.
    stdin: Option<std::process::ChildStdin>,
    out: mpsc::Receiver<serde_json::Value>,
    next: u64,
}

impl Mcp {
    fn start(m: &Machine) -> Mcp {
        Mcp::start_in(m, &[])
    }

    fn start_in(m: &Machine, env: &[(&str, &str)]) -> Mcp {
        Mcp::start_at(m, &m.repo, env)
    }

    /// gruntas-mcp on `m`, run in `dir`, as a session started there.
    fn start_at(m: &Machine, dir: &Path, env: &[(&str, &str)]) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gruntas-mcp")).env_clear().envs(m.env.iter().map(|(k, v)| (k, v))).envs(env.iter().copied()).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, out) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(serde_json::from_str(&line).unwrap_or_default());
            }
        });
        let mut mcp = Mcp { child, stdin, out, next: 0 };
        mcp.ask("initialize", serde_json::json!({"protocolVersion": "2025-06-18"}));
        mcp
    }

    fn ask(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.send(method, params);
        self.out.recv_timeout(Duration::from_secs(400)).expect("gruntas-mcp answered")
    }

    /// A request, its answer not waited for: its id.
    fn send(&mut self, method: &str, params: serde_json::Value) -> u64 {
        self.next += 1;
        writeln!(self.stdin.as_mut().unwrap(), "{}", serde_json::json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params})).unwrap();
        self.next
    }

    /// A tool called and, once it is under way, cancelled, as by Esc in the
    /// client: gruntas-mcp answers the next request at once, and not that one.
    fn cancelled(&mut self, tool: &str, arguments: serde_json::Value) {
        let id = self.send("tools/call", serde_json::json!({"name": tool, "arguments": arguments}));
        assert!(self.out.recv_timeout(Duration::from_secs(2)).is_err(), "{tool} waits");
        writeln!(self.stdin.as_mut().unwrap(), "{}", serde_json::json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}})).unwrap();
        let ping = self.send("ping", serde_json::json!({}));
        let next = self.out.recv_timeout(Duration::from_secs(5)).expect("answered while the task goes on");
        assert_eq!(next["id"], ping, "{next}");
    }

    /// Its client gone: whether it ends by itself, soon.
    fn left(&mut self) -> bool {
        self.stdin = None;
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(5) {
            if self.child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// A tool's result: its text, and whether it is an error.
    fn call(&mut self, tool: &str, arguments: serde_json::Value) -> (String, bool, serde_json::Value) {
        let r = self.ask("tools/call", serde_json::json!({"name": tool, "arguments": arguments}));
        let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
        (text, r["result"]["isError"] == true, r["result"]["structuredContent"].clone())
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Every build slot of `m` held, as a machine running CI holds them.
fn all_build_slots(m: &Machine) -> Vec<gruntas_harness::slots::Slot> {
    let pool = gruntas_harness::slots::Pool::new(m.run.join("gruntas"), "build-slots", 64);
    std::iter::from_fn(|| pool.try_take().unwrap()).collect()
}

/// Slice 03 (R-ALLOC-2, D16): B's `gruntas machines` lists A with its
/// capacity, repository and acceptance and, for the current repository,
/// ready; `--json` carries the same; `gruntas machines` prints the same.
#[test]
fn alloc_03_gruntas_machines_lists_each_machine_and_hosts_is_its_alias() {
    let w = World::new("machines");
    let (_a, b, _serve) = allocating(&w);
    let row = machines_row(&b, "a", |_| true);
    assert!(row["capacity"]["cores"].as_u64().is_some_and(|c| c >= 1) && row["capacity"]["agentSlots"]["total"].as_u64().is_some_and(|t| t >= 1), "{row}");
    assert_eq!(row["repositories"][0]["origin"], "github.com/acme/app", "{row}");
    assert_eq!(row["here"], "ready", "ready for B's repository: {row}");
    let shape = |args: &[&str]| -> serde_json::Value {
        let v: serde_json::Value = serde_json::from_slice(&b.command(args).stdin(Stdio::null()).output().unwrap().stdout).unwrap();
        v["machines"].as_array().unwrap().iter().map(|m| (m["name"].clone(), m.as_object().unwrap().keys().cloned().collect::<Vec<_>>())).map(|(n, k)| serde_json::json!([n, k])).collect()
    };
    assert_eq!(shape(&["hosts", "--json"]), shape(&["machines", "--json"]), "gruntas machines is gruntas machines");
    let human = String::from_utf8_lossy(&b.command(&["machines", "--format", "human"]).stdin(Stdio::null()).output().unwrap().stdout).into_owned();
    assert!(human.lines().any(|l| l.starts_with("✓ a ")) && human.contains("ready"), "{human}");
}

/// MN04 (the machine names spec, R-NAME-7, D8, D11): B, a person at its
/// terminal, renames A by its chain name, gives it an alias and undoes
/// that, each saying the handle; an unknown machine gets D8's words; and
/// gruntas_rename makes the same change, saying the handle too.
#[test]
fn mn04_gruntas_machines_rename_and_alias_say_the_handle() {
    let w = World::new("rename");
    let (_a, mut b, _serve) = allocating(&w);
    b.env.push(("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL".into(), "1".into()));
    let run = |args: &[&str]| {
        let out = b.command(args).stdin(Stdio::null()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    assert_eq!(run(&["machines", "rename", "a", "Elvinas'", "Arch", "--format", "human"]), (true, r#"Renamed a to "Elvinas' Arch" (elvinas-arch)."#.into(), String::new()));
    assert_eq!(run(&["machines", "alias", "add", "ELVINAS-ARCH", "Studio", "--format", "human"]).1, r#"Elvinas' Arch (elvinas-arch) now also answers to "studio"."#);
    assert_eq!(run(&["machines", "rename", "--undo", "studio", "--format", "human"]).1, r#"Restored Elvinas' Arch to "Elvinas' Arch" (elvinas-arch)."#);
    let (ok, _, err) = run(&["machines", "rename", "nowhere", "x"]);
    assert!(!ok && err.contains(r#"No machine answers to \"nowhere\""#) && err.contains("elvinas-arch"), "{err}");
    let (ok, out, err) = run(&["machines", "rename", "--clear", "elvinas-arch", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    assert!(ok && v["data"]["handle"] == "a" && v["data"]["changed"] == true, "{out}{err}");
    // D10: an agent's marker makes it an agent even where the person would
    // be taken as at hand, and one with no session is refused, nothing
    // changed.
    let out = b.command(&["machines", "rename", "a", "Agent", "Box"]).env("CLAUDECODE", "1").stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("not_permitted") && err.contains("rename setting is attended"), "{err}");
    let mut mcp = Mcp::start(&b);
    let (said, err, data) = mcp.call("gruntas_rename", serde_json::json!({"machine": "a", "name": "Build Box"}));
    assert!(!err && said == r#"Renamed a to "Build Box" (build-box)."# && data["handle"] == "build-box", "{said} {data}");
}

/// MEM03 (the memory spec, D3, D4, D9; R-MEM-4 to R-MEM-8, R-MEM-19):
/// gruntas_remember on B, a session the person attends, against the
/// stand-in registry. A note goes to the session's project, everywhere,
/// or a project named as gruntas commands name one; replace and forget go
/// by id, an unknown one refused by name; each answer is one line and the
/// request to show it; `gruntas memory` holds what was said.
#[test]
fn mem03_gruntas_remember_adds_replaces_and_forgets_by_id_in_the_list_named() {
    let w = World::new("remember");
    let b = w.machine("b");
    repo_of(&b);
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")]);
    let mut say = |args: serde_json::Value| {
        let (said, err, data) = mcp.call("gruntas_remember", args);
        assert!(!err, "{said}");
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines.len(), 2, "one line and the request to show it: {said}");
        assert_eq!(lines[1], "Show the person the line above, word for word.");
        (lines[0].to_string(), data)
    };
    let (line, data) = say(serde_json::json!({"op": "add", "text": "It has to work with any model, not only Claude"}));
    let id = data["note"]["id"].as_str().unwrap().to_string();
    let date = data["note"]["date"].as_str().unwrap().to_string();
    assert_eq!(line, format!("Remembered (project github.com/acme/app): {id} {date} It has to work with any model, not only Claude"));
    let (line, _) = say(serde_json::json!({"op": "add", "text": "An example I give is an example, never the scope", "everywhere": true}));
    assert!(line.starts_with("Remembered (everywhere): ") && line.ends_with(" An example I give is an example, never the scope"), "{line}");
    let (line, named) = say(serde_json::json!({"op": "add", "text": "Use pnpm,\u{7} never npm", "project": "https://github.com/acme/app.git"}));
    assert!(line.starts_with("Remembered (project github.com/acme/app): ") && line.ends_with(" Use pnpm, never npm"), "control characters removed, the project named by its origin: {line}");
    let (line, _) = say(serde_json::json!({"op": "add", "text": "Keep the CLI quiet", "project": "."}));
    assert!(line.starts_with("Remembered (project github.com/acme/app): ") && line.ends_with(" Keep the CLI quiet"), "{line}");
    let (line, _) = say(serde_json::json!({"op": "replace", "id": id, "text": "It has to work with any model and any harness"}));
    assert_eq!(line, format!("Replaced (project github.com/acme/app): {id} {date} It has to work with any model and any harness"));
    let forgotten = named["note"]["id"].as_str().unwrap();
    let (line, _) = say(serde_json::json!({"op": "forget", "id": forgotten}));
    assert!(line.starts_with(&format!("Forgot (project github.com/acme/app): {forgotten} ")) && line.ends_with(" Use pnpm, never npm"), "{line}");
    for (op, args) in [("forget", serde_json::json!({"op": "forget", "id": forgotten})), ("replace", serde_json::json!({"op": "replace", "id": "0badc0de", "text": "x"}))] {
        let (said, err, _) = mcp.call("gruntas_remember", args);
        let id = if op == "forget" { forgotten } else { "0badc0de" };
        assert!(err && said.contains("gruntas failed: unknown_note") && said.contains(&format!("No note has id {id}.")), "{op}: {said}");
    }
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "x", "project": "no-such-project-7f"}));
    assert!(err && said.contains("no_project") && said.contains("everywhere: true"), "{said}");
    let out = b.command(&["memory", "--json"]).stdin(Stdio::null()).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let texts = |l: &serde_json::Value| l.as_array().map(|a| a.iter().map(|n| n["text"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()).unwrap_or_default();
    assert_eq!(texts(&v["data"]["everywhere"]), ["An example I give is an example, never the scope"], "{v}");
    assert_eq!((v["data"]["project"]["key"].as_str(), texts(&v["data"]["project"]["notes"])), (Some("github.com/acme/app"), vec!["It has to work with any model and any harness".to_string(), "Keep the CLI quiet".to_string()]), "{v}");
}

/// MEM03 (R-MEM-4, R-MEM-7, R-MEM-8, R-MEM-3, R-MEM-19): outside any
/// repository a note that names no list is refused, saying to name a
/// project or use everywhere; a session the person neither attends nor
/// started is refused and still reads; a secret is refused, and neither
/// the answer nor anything gruntas keeps repeats it; several lines or
/// past 300 characters is refused naming the limit; a full list says to
/// make room and save again; a save that can't reach the registry
/// answers Not saved, with why, for the person.
#[test]
fn mem03_gruntas_remember_refuses_what_it_should_and_says_why() {
    let w = World::new("remember-refused");
    let b = w.machine("b");
    repo_of(&b);
    let attended = [("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")];
    let outside = b.home.join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();
    let mut mcp = Mcp::start_at(&b, &outside, &attended);
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Answer in British English"}));
    assert!(err && said.contains("no_project") && said.contains("Name the project") && said.contains("everywhere: true"), "{said}");
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Answer in British English", "everywhere": true}));
    assert!(!err && said.starts_with("Remembered (everywhere): ") && said.lines().next().unwrap().ends_with(" Answer in British English"), "{said}");
    drop(mcp);

    let mut mcp = Mcp::start_in(&b, &attended);
    const SECRET: &str = "AKIAIOSFODNN7EXAMPLE";
    let (said, err, data) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": format!("Deploy with {SECRET} from now on")}));
    assert!(err && said.contains("note_secret") && said.contains("looks like a secret"), "{said} {data}");
    assert!(!said.contains("AKIA") && !data.to_string().contains("AKIA"), "{said} {data}");
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use pnpm\nnot npm"}));
    assert!(err && said.contains("gruntas failed: note_lines") && said.contains("one line of at most 300 characters"), "{said}");
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "a".repeat(301)}));
    assert!(err && said.contains("gruntas failed: note_length") && said.contains("at most 300 characters"), "{said}");
    let note = "n".repeat(290);
    let full = (0..40).find_map(|_| {
        let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": note, "project": "github.com/acme/full"}));
        err.then_some(said)
    });
    let said = full.expect("the list fills");
    assert!(said.contains("gruntas failed: list_full") && said.contains("Make room first: replace a note with a shorter one, merge two notes into one, or forget one no longer needed; then save again."), "{said}");
    drop(mcp);
    // Nothing gruntas keeps on this machine holds the secret.
    let mut stack = vec![b.home.clone(), b.run.clone()];
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            stack.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !p.is_symlink()));
        } else if let Ok(bytes) = std::fs::read(&p) {
            assert!(!String::from_utf8_lossy(&bytes).contains(SECRET), "{} holds the secret", p.display());
        }
    }

    // R-MEM-7: no attended or started session here (an agent's marker,
    // and no registration), refused; it still reads.
    let mut mcp = Mcp::start_in(&b, &[("CLAUDECODE", "1")]);
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use tabs"}));
    assert!(err && said.contains("gruntas failed: not_permitted") && said.contains("neither"), "{said}");
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "forget", "id": "0badc0de"}));
    assert!(err && said.contains("not_permitted"), "{said}");
    let (said, err, data) = mcp.call("gruntas_remember", serde_json::json!({"op": "list"}));
    assert!(!err && said.contains("Answer in British English") && data["everywhere"][0]["text"] == "Answer in British English", "{said} {data}");
    drop(mcp);

    // R-MEM-19: the registry unreachable.
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1"), ("GRUNTAS_API_URL", "http://127.0.0.1:9/v1")]);
    let (said, err, data) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use tabs", "everywhere": true}));
    assert!(!err && data["saved"] == false && said.starts_with("Not saved: ") && said.lines().nth(1) == Some("Show the person the line above, word for word."), "{said}");
    drop(mcp);

    // R-MEM-19: a machine whose keys can't be had can't sync either.
    let bare = b.home.join("no-keys");
    std::fs::create_dir_all(bare.join(".gruntas")).unwrap();
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1"), ("HOME", bare.to_str().unwrap())]);
    let (said, err, data) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use tabs", "everywhere": true}));
    assert!(!err && data["saved"] == false && said.starts_with("Not saved: this machine could not sync your memory: ") && said.lines().nth(1) == Some("Show the person the line above, word for word."), "{said}");
}

/// MEM03 (R-MEM-7): a session registered under another registered
/// session's harness (a `claude -p` an attended agent started from its
/// shell, which may read as attended) is refused and still reads; the
/// same session with no agent's session above it saves.
#[test]
fn mem03_gruntas_remember_refuses_a_session_another_agents_session_started() {
    let w = World::new("remember-nested");
    let b = w.machine("b");
    let env: std::collections::HashMap<String, String> = b.env.iter().cloned().collect();
    let dir = gruntas_harness::daemon::dir(&|k: &str| env.get(k).cloned().unwrap_or_default()).unwrap();
    // The MCP server's ancestors: this test process, and the one that
    // started it, each taken as a harness that registered a session.
    let me = std::process::id();
    let above: u32 = std::fs::read_to_string("/proc/self/stat").unwrap().rsplit_once(')').unwrap().1.split_whitespace().nth(1).unwrap().parse().unwrap();
    let register = |sessions: &[(&str, u32)]| {
        let s: serde_json::Map<String, serde_json::Value> = sessions.iter().map(|(id, pid)| (id.to_string(), serde_json::json!({"sessionId": id, "harness": "claude", "harnessPid": pid}))).collect();
        std::fs::write(dir.join(gruntas_harness::daemon::registry::FILE), serde_json::json!({ "sessions": s }).to_string()).unwrap();
    };
    register(&[("child", me), ("parent", above)]);
    let mut mcp = Mcp::start(&b);
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use tabs", "everywhere": true}));
    assert!(err && said.contains("gruntas failed: not_permitted") && said.contains("started by another agent's session"), "{said}");
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "list", "everywhere": true}));
    assert!(!err && said.contains("No notes"), "{said}");
    drop(mcp);
    register(&[("child", me)]);
    let mut mcp = Mcp::start(&b);
    let (said, err, _) = mcp.call("gruntas_remember", serde_json::json!({"op": "add", "text": "Use tabs", "everywhere": true}));
    assert!(!err && said.starts_with("Remembered (everywhere): "), "{said}");
}

/// B's repository made a clone of github.com/acme/app, as a project's is.
fn repo_of(m: &Machine) {
    let git = |args: &[&str]| assert!(Command::new("git").args(["-c", "init.defaultBranch=main"]).args(args).current_dir(&m.repo).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success(), "git {args:?}");
    std::fs::remove_dir_all(m.repo.join(".git")).unwrap();
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "https://github.com/acme/app.git"]);
}

/// FL23: `gruntas machines wake` on a machine that is awake says so and
/// sends nothing, as the command and as gruntas_wake; an unknown machine
/// gets the machine names' words; no hardware address is printed in `gruntas
/// machines --json`, and A's announcement carries the wake capability.
#[test]
fn fl23_gruntas_machines_wake_says_an_awake_machine_is_awake() {
    let w = World::new("wake");
    let (_a, b, _serve) = allocating(&w);
    let run = |args: &[&str]| {
        let out = b.command(args).stdin(Stdio::null()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, said, err) = run(&["machines", "wake", "a", "--format", "human"]);
    assert!(ok && said == "a is already awake", "{said} {err}");
    let (ok, out, err) = run(&["machines", "wake", "a", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    assert!(ok && v["data"]["woke"] == true && v["data"]["alreadyAwake"] == true, "{out}{err}");
    let (ok, _, err) = run(&["machines", "wake", "nowhere"]);
    assert!(!ok && err.contains("No machine answers to"), "{err}");
    let (ok, _, err) = run(&["machines", "wake"]);
    assert!(!ok && err.contains("missing_argument"), "{err}");
    let row = machines_row(&b, "a", |m| m["online"] == true);
    assert_eq!((&row["asleep"], &row["canWake"]), (&serde_json::json!(false), &serde_json::Value::Null), "{row}");
    let (_, listed, _) = run(&["machines", "--json"]);
    assert!(!listed.contains("wake\":") && !listed.to_lowercase().contains("mac\""), "no hardware address is listed: {listed}");
    let mut mcp = Mcp::start(&b);
    let (said, err, data) = mcp.call("gruntas_wake", serde_json::json!({"machine": "a"}));
    assert!(!err && said == "a is already awake" && data["alreadyAwake"] == true, "{said} {data}");
    let (said, err, _) = mcp.call("gruntas_wake", serde_json::json!({}));
    assert!(err && said.contains("takes machine"), "{said}");
}

/// R-SRV-8, R-SRV-9: A serving on battery is announced not accepting,
/// `on_battery`; B's `gruntas machines`, its `--json` and gruntas_machines
/// say so and that it takes work again on mains power, never `accept on`,
/// and a task pinned to A is ruled out for it.
#[test]
fn r_srv_8_a_machine_on_battery_is_announced_so_and_takes_no_task() {
    let w = World::new("battery");
    let (mut a, b, serve) = allocating(&w);
    drop(serve);
    a.env.retain(|(k, _)| k != "GRUNTAS_TEST_POWER");
    a.env.push(("GRUNTAS_TEST_POWER".into(), "battery".into()));
    let _serve = Running::spawn(a.command(&["host", "serve"]));
    let row = machines_row(&b, "a", |m| m["online"] == true && m["notAcceptingReason"] == "on_battery");
    assert_eq!((&row["accepting"], &row["here"]), (&serde_json::json!(false), &serde_json::json!("on battery. It takes work again on mains power")), "{row}");
    let human = String::from_utf8_lossy(&b.command(&["machines", "--format", "human"]).stdin(Stdio::null()).output().unwrap().stdout).into_owned();
    assert!(human.contains("a takes no work: on battery") && !human.contains("accept on"), "{human}");
    let mut mcp = Mcp::start(&b);
    let (said, err, machines) = mcp.call("gruntas_machines", serde_json::json!({}));
    assert!(!err, "{said}");
    let listed = machines["machines"].as_array().and_then(|l| l.iter().find(|r| r["name"] == "a")).cloned().unwrap_or_default();
    assert_eq!(listed["notAcceptingReason"], "on_battery", "{machines}");
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "a"}));
    assert!(!err, "{said}");
    let (said, _, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(said.contains("a is on battery. It takes work again on mains power") && !said.contains("accept on"), "{said}");
}

/// FL12, FL13: A announces what it can run, its OS among it, which B's
/// `gruntas machines --json` and gruntas_machines list as its features; a
/// need gruntas has no tag for is refused, listing the tags it has.
#[test]
fn fl12_machines_list_what_each_can_run() {
    let w = World::new("features");
    let (_a, b, _serve) = allocating(&w);
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    let has_os = |m: &serde_json::Value| m["features"].as_array().is_some_and(|f| f.iter().any(|t| t == os));
    let row = machines_row(&b, "a", has_os);
    assert!(has_os(&row), "{row}");
    let mut mcp = Mcp::start(&b);
    let (said, err, machines) = mcp.call("gruntas_machines", serde_json::json!({}));
    assert!(!err, "{said}");
    let listed = machines["machines"].as_array().and_then(|l| l.iter().find(|r| r["name"] == "a")).cloned().unwrap_or_default();
    assert!(has_os(&listed), "{machines}");
    let (said, err, _) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "needs": ["tpu"]}));
    assert!(err && said.contains("gruntas knows no tpu: needs takes macos, linux, windows, arm64, amd64, xcode, cuda, gpu, docker, browser, android"), "{said}");
}

/// Slice 08 (R-ALLOC-11, D18): from gruntas-mcp on B, a task pinned to A is
/// delegated, collected while it runs, and collected again once done, its
/// file (the fake's `@touch`, empty) landed in B's working tree.
#[test]
fn alloc_08_gruntas_mcp_delegates_collects_and_lands_the_result() {
    let w = World::new("delegate");
    let (_a, b, _serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "a"}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap_or_else(|| panic!("a task id: {started}")).to_string();
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 0}));
    assert!(!err && said.contains("still running"), "{said}");
    // FL04: no task_id waits for the newest unfinished task, and names it.
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({}));
    assert!(!err, "{said}");
    // FL05: the line of where it ran and what it used comes first.
    let (line, rest) = said.split_once('\n').unwrap_or_default();
    assert!(line.starts_with("done on a in ") && line.contains(" tokens (claude)"), "{said}");
    assert!(rest.starts_with(&format!("No task_id given: waited for task {id}")), "{said}");
    assert_eq!(done["task_id"], id.as_str(), "{done}");
    assert_eq!(done["machine"], "a", "{done}");
    assert_eq!(done["account"], "claude", "{done}");
    assert!(done["wall_seconds"].is_u64() && done["tokens"].as_i64().is_some_and(|t| t > 0), "{done}");
    // A peak where the machine reports one, which Linux does.
    if cfg!(target_os = "linux") {
        assert!(done["peak_memory_bytes"].as_u64().is_some_and(|b| b > 0) && line.contains(" · peak "), "{done}");
    }
    // Finished, it is no longer picked: `{}` asks for a task_id.
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({}));
    assert!(err && said.contains("needs a task_id"), "{said}");
    assert_eq!(std::fs::read_to_string(b.repo.join("delegated.txt")).unwrap(), "", "the change is in B's working tree");
}

/// `gruntas -p --on a <args>` on `b`: whether it succeeded, its stdout and
/// its stderr.
fn placed_on_a(b: &Machine, args: &[&str]) -> (bool, String, String) {
    let out = b.command(&[&["-p", "--on", "a"], args].concat()).stdin(Stdio::null()).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A17: on a machine whose own mode asks before every edit, a task placed
/// with `--permission-mode acceptEdits` writes in its worktree, and the file
/// lands here; its command is still denied. The line of where it runs names
/// the account (A18). OC07: with `unhinged`, or no mode said, it will run
/// commands, and a machine whose person has not let tasks run them refuses
/// it before it starts, naming the one command that lets it; once they did,
/// it runs there with nobody asked, and says so.
#[test]
fn a17_a_placed_task_asked_to_accept_edits_writes_in_its_worktree() {
    let w = World::new("a17-edits");
    let (a, b, _serve) = allocating(&w);
    std::fs::create_dir_all(a.repo.join(".claude")).unwrap();
    std::fs::write(a.repo.join(".claude/settings.local.json"), serde_json::json!({"permissions": {"defaultMode": "default"}}).to_string()).unwrap();
    let written = b.repo.join("written.txt");
    lets_commands(&a, &b, false);

    for asked in [&[WRITES][..], &["--permission-mode", "unhinged", WRITES]] {
        let (ok, out, err) = placed_on_a(&b, asked);
        assert!(!ok && out.is_empty() && err.contains("a does not let tasks run commands: at a terminal on a, run: gruntas server commands on"), "{out}{err}");
    }
    assert!(!written.exists() && a.tasks().is_empty(), "nothing was started");
    // An edit refused with nobody to ask, and nothing done: never done.
    let (ok, out, err) = placed_on_a(&b, &["--permission-mode", "default", WRITES]);
    assert!(!ok && out.starts_with("The task is not done: it changed nothing, and what it asked to do was refused: Write ") && err.contains("task_unfinished"), "{out}{err}");

    let (ok, out, err) = placed_on_a(&b, &["--permission-mode", "acceptEdits", WRITES]);
    assert!(ok && written.exists(), "{out}{err}");
    assert!(out.contains("Denied") && out.contains("Bash ") && !out.contains("Write ") && !b.repo.join("ran.txt").exists(), "a command still needs a rule: {out}");
    assert!(err.contains("→ a · claude") && !err.contains("acceptEdits"), "{err}");
    std::fs::remove_file(&written).unwrap();

    // A machine is called by its handle; "you asked for" echoes what was typed (A20).
    lets_commands(&a, &b, true);
    let out = b.command(&["-p", "--on", "A", "--permission-mode", "unhinged", WRITES]).stdin(Stdio::null()).output().unwrap();
    let (ok, out, err) = (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    assert!(ok && written.exists() && b.repo.join("ran.txt").exists() && !out.contains("Denied"), "its command ran: {out}{err}");
    assert!(err.contains("→ a · claude") && err.contains("· you asked for A\n") && err.contains("! a runs it in bypassPermissions at most, as you let it there"), "{err}");
}

/// OC07: only a person at a terminal of a machine lets tasks run commands
/// there: not a pipe, nor an agent though it has the terminal; they are told
/// the risk first. Anyone takes it back.
#[test]
fn oc07_only_a_person_at_the_machine_lets_tasks_run_commands() {
    let w = World::new("oc07-let");
    let (command, home, run) = server_machine(&w, "a");
    let setting = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(home.join(".gruntas/config.json")).unwrap()).unwrap()["sync"]["commands"].clone();
    let (code, v) = json_of(&mut command(&["server", "commands", "on", "--json"]));
    assert_eq!((code, v["error"]["error"].as_str()), (Some(1), Some("confirmation_required")), "{v}");
    let agent = json_of(command(&["server", "commands", "on", "--json"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("CLAUDECODE", "1")).1;
    assert!(agent["error"]["fix"].as_str().unwrap().contains("an agent cannot turn it on"), "{agent}");
    assert!(setting().is_null(), "nothing was set");
    let out = command(&["server", "commands", "on"]).env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1").env("GRUNTAS_TEST_ANSWERS", "y").output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("run any command on this one, as you, with nobody asked first"), "{said}");
    assert_eq!(setting(), true);
    let out = command(&["server", "commands", "off"]).env("CLAUDECODE", "1").output().unwrap();
    assert!(out.status.success() && setting().is_null(), "{}", String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&run);
}

/// Waits for `m` to have `n` tasks of its own, each with its session known.
fn tasks_running(m: &Machine, n: usize) -> Vec<gruntas_harness::detached::Record> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let t = m.tasks();
        if t.len() >= n && t.iter().all(|t| t.session.is_some() || t.kind != gruntas_harness::detached::Kind::Run && t.pid.is_some()) {
            return t;
        }
        assert!(Instant::now() < deadline, "no task runs: {t:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until B is told that A runs the task `id`: a machine gone before it
/// answers is one that did not take it.
fn running_on_a(mcp: &mut Mcp, id: &serde_json::Value) {
    let since = Instant::now();
    loop {
        let (said, _, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 1}));
        assert!(said.contains("still running"), "{said}");
        if said.contains("running on a") {
            return;
        }
        assert!(since.elapsed() < Duration::from_secs(60), "never started on A: {said}");
    }
}

/// OC07: a task A runs for B outlives A's server, killed under it: it is in
/// a session of its own, the next server finds and follows it, and its
/// result lands in B's working tree.
#[test]
fn oc07_a_task_outlives_the_server_that_started_it() {
    let w = World::new("oc07-outlives");
    let (a, b, mut serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "host": "a"}));
    assert!(!err, "{said}");
    let task = tasks_running(&a, 1).remove(0);
    let pid = task.pid.unwrap();
    let ps = |f: &str, pid: u32| String::from_utf8_lossy(&Command::new("ps").args(["-o", f, "-p", &pid.to_string()]).output().unwrap().stdout).trim().to_string();
    assert_ne!(ps("pgid=", pid), ps("pgid=", serve.child.id()), "not in the server's process group");
    serve.child.kill().unwrap();
    let _ = serve.child.wait();
    let mut next = Running::spawn(a.command(&["host", "serve"]));
    next.said("that it follows the task", |l| l.contains("following 1 task") && l.contains(&task.id));
    assert!(gruntas_harness::daemon::registry::alive(pid), "the task went with the server");
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && done["status"] == "done" && done["machine"] == "a", "{said}");
    assert!(b.repo.join("survived.txt").exists(), "{said}");
}

/// OC07: a task on A goes on with A's server stopped, saying nothing for
/// longer than a machine that announces nothing is waited for
/// (`GRUNTAS_TEST_LOST_SECS`): B neither fails it nor stops it, since its
/// own process shows it lives, and its result lands.
#[test]
fn oc07_a_quiet_task_is_not_lost_with_its_server_stopped() {
    const LOST_SECS: u64 = 20;
    const { assert!(QUIET_SECS > 2 * LOST_SECS + 10) };
    let w = World::new("oc07-quiet");
    let (a, b, serve) = allocating(&w);
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_TEST_LOST_SECS", &LOST_SECS.to_string())]);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": QUIET_TASK, "host": "a"}));
    assert!(!err, "{said}");
    let task = tasks_running(&a, 1).remove(0);
    running_on_a(&mut mcp, &started["task_id"]);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    assert!(gruntas_harness::daemon::registry::alive(task.pid.unwrap()), "the task went with the server");
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && done["status"] == "done" && done["machine"] == "a", "{said}");
    assert!(b.repo.join("survived.txt").exists(), "{said}");
}

/// OC07, on Linux: a server that runs as a service, as `gruntas server
/// install` has it, starts a task in a scope beside its own, so stopping
/// the service leaves the task running to its end; and what the task left
/// in the background ends with it. Skipped with no systemd user manager.
#[test]
fn oc07_a_task_outlives_the_service_that_started_it() {
    let manager = std::env::var("XDG_RUNTIME_DIR").ok().filter(|_| cfg!(target_os = "linux") && Command::new("systemctl").args(["--user", "show-environment"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()));
    let Some(manager) = manager else {
        eprintln!("skipped: no systemd user manager here");
        return;
    };
    struct Service(String);
    impl Service {
        fn stop(&self) {
            let _ = Command::new("systemctl").args(["--user", "stop", &self.0]).stderr(Stdio::null()).status();
        }
    }
    impl Drop for Service {
        fn drop(&mut self) {
            self.stop();
        }
    }
    let w = World::new("oc07-service");
    let (a, b, serve) = allocating(&w);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    // A's runtime directory is its own, and its manager this machine's.
    for name in ["bus", "systemd"] {
        std::os::unix::fs::symlink(Path::new(&manager).join(name), a.run.join(name)).unwrap();
    }
    let service = Service(format!("gruntas-test-{}.service", std::process::id()));
    let mut run = Command::new("systemd-run");
    run.args(["--user", "--quiet", "--collect", &format!("--unit={}", service.0), &format!("--working-directory={}", a.repo.display())]);
    run.args(a.env.iter().map(|(k, v)| format!("--setenv={k}={v}"))).args(["--", env!("CARGO_BIN_EXE_gruntas"), "host", "serve"]);
    assert!(run.status().unwrap().success(), "the service did not start");
    let _ = machines_row(&b, "a", |m| m["online"] == true && m["accepting"] == true && m["repositories"].as_array().is_some_and(|r| !r.is_empty()));
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": QUIET_TASK, "host": "a"}));
    assert!(!err, "{said}");
    let task = tasks_running(&a, 1).remove(0);
    let pid = task.pid.unwrap();
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
    assert!(cgroup.contains(&format!("/gruntas-task-{}.scope", task.id)), "no scope of its own: {cgroup}");
    running_on_a(&mut mcp, &started["task_id"]);
    service.stop();
    assert!(gruntas_harness::daemon::registry::alive(pid), "the task went with the service");
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && done["status"] == "done" && b.repo.join("survived.txt").exists(), "{said}");
    assert!(!a.left_behind().is_empty());
    let deadline = Instant::now() + Duration::from_secs(30);
    while a.left_behind().into_iter().any(gruntas_harness::daemon::registry::alive) {
        assert!(Instant::now() < deadline, "what it left in the background runs on");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// OC07: with commands let on B, a task that stays on B still runs none in
/// `plan`, its directory's or its asker's: it is refused before it starts,
/// saying why, delegated at once or queued in the backlog, and one that runs
/// none runs in `plan`. So it is where only the checkout's own
/// `settings.local.json` says `plan`. In no such mode it runs them.
#[test]
fn oc07_a_task_here_is_held_to_plan() {
    let w = World::new("oc07-plan");
    let (a, mut b, _serve) = allocating(&w);
    // So that B alone may take one queued for any machine, and has room.
    lets_commands(&a, &b, false);
    b.env.retain(|(k, _)| k != "GRUNTAS_TEST_ATTENDED");
    b.env.extend([(gruntas_harness::sync::announce::IDLE_ROOM.into(), "idle".into()), ("GRUNTAS_TEST_ATTENDED".into(), "no".into())]);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    let settings =|mode: &str| std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": mode}, "sync": {"commands": true}}).to_string()).unwrap();
    let modes = || std::fs::read_to_string(b.home.join("fake-claude.log")).unwrap_or_default().lines().filter_map(|l| l.strip_prefix("permission-mode ").map(String::from)).collect::<Vec<_>>();
    // A session of B's, whose one turn ran in plan.
    settings("default");
    let made = b.command(&["-p", "--permission-mode", "plan", "--model", "claude/sonnet", "hello"]).stdin(Stdio::null()).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let session = b.session();
    let before = modes().len();
    let delegate = |mcp: &mut Mcp, commands: bool| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "b", "commands": commands}));
        assert!(!err, "{said}");
        mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}))
    };
    for (dir, env, whose) in [("plan", &[][..], "this directory's settings"), ("default", &[("GRUNTAS_SESSION", session.as_str())][..], "what asked for it")] {
        settings(dir);
        let mut mcp = Mcp::start_in(&b, env);
        let (said, err, _) = delegate(&mut mcp, true);
        assert!(err && said.contains("plan mode, which runs no commands") && said.contains(whose), "{said}");
        assert_eq!((b.tasks().len(), modes().len()), (0, before), "nothing was started");
    }
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_SESSION", &session)]);
    let (said, err, _) = delegate(&mut mcp, false);
    assert!(!err && modes()[before..] == ["plan"], "{said} {:?}", modes());
    // Queued by that session, it is held to its mode in the backlog's own
    // process too, which knows no session.
    let queued_is_refused = |mcp: &mut Mcp| {
        let (said, err, queued) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "detach": true}));
        assert!(!err, "{said}");
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let (said, _, now) = mcp.call("gruntas_backlog", serde_json::json!({"task_id": queued["task_id"]}));
            if now["status"] == "failed" {
                assert!(said.contains("plan mode, which runs no commands"), "{said}");
                break;
            }
            assert!(now["status"] != "done" && Instant::now() < deadline, "{said}");
            std::thread::sleep(Duration::from_millis(250));
        }
        assert_eq!(modes()[before..], ["plan"], "it was not started");
    };
    queued_is_refused(&mut mcp);
    // The directory's plan is in a file git ignores, which the worktree a
    // queued task runs in lacks: the clone's holds it.
    let local = b.repo.join(".claude/settings.local.json");
    std::fs::create_dir_all(b.repo.join(".claude")).unwrap();
    std::fs::write(b.repo.join(".git/info/exclude"), ".claude/settings.local.json\n").unwrap();
    std::fs::write(&local, serde_json::json!({"permissions": {"defaultMode": "plan"}}).to_string()).unwrap();
    let mut mcp = Mcp::start(&b);
    let (said, err, _) = delegate(&mut mcp, true);
    assert!(err && said.contains("plan mode, which runs no commands"), "{said}");
    queued_is_refused(&mut mcp);
    std::fs::remove_file(&local).unwrap();
    let (_, _, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": WRITES, "host": "b"}));
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && b.repo.join("ran.txt").exists(), "{said}");
}

/// OC07: with commands not let on B, a task that stays on B and will run
/// some is refused before it starts, with the one fix, unless its worktree
/// has a rule that allows every command: not one the checkout's
/// `settings.local.json` alone holds, nor one that allows some commands; nor
/// where its asker's mode is stricter than a directory's that asks nobody.
#[test]
fn oc07_a_task_here_that_could_not_run_its_commands_is_not_started() {
    let w = World::new("oc07-rules");
    let (_a, b, _serve) = allocating(&w);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    std::fs::create_dir_all(b.repo.join(".claude")).unwrap();
    std::fs::write(b.repo.join(".git/info/exclude"), ".claude/settings.local.json\n").unwrap();
    let made = b.command(&["-p", "--permission-mode", "acceptEdits", "--model", "claude/sonnet", "hello"]).stdin(Stdio::null()).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let session = b.session();
    let (config, local) = (b.home.join(".gruntas/config.json"), b.repo.join(".claude/settings.local.json"));
    let allows = |rule: &str| serde_json::json!({"permissions": {"allow": [rule]}}).to_string();
    let bypass = serde_json::json!({"permissions": {"defaultMode": "bypassPermissions"}}).to_string();
    let delegate = |env: &[(&str, &str)]| {
        let mut mcp = Mcp::start_in(&b, env);
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": WRITES, "host": "b"}));
        assert!(!err, "{said}");
        let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
        (said, err)
    };
    let asker = [("GRUNTAS_SESSION", session.as_str())];
    for (file, text, env) in [(&local, allows("Bash(touch:*)"), &[][..]), (&local, allows("Bash"), &[]), (&config, allows("Bash(ls:*)"), &[]), (&config, bypass, &asker)] {
        std::fs::write(file, &text).unwrap();
        let (said, err) = delegate(env);
        assert!(err && said.contains("does not let tasks run commands") && said.contains("gruntas server commands on"), "{text}: {said}");
        assert!(b.tasks().is_empty() && !b.repo.join("written.txt").exists(), "{text}: nothing was started");
        std::fs::remove_file(file).unwrap();
    }
    std::fs::write(&config, allows("Bash")).unwrap();
    let (said, err) = delegate(&[]);
    assert!(!err && b.repo.join("ran.txt").exists(), "{said}");
}

/// Waits for the task `id` of `m` to pass `want`.
fn task_is(m: &Machine, id: &str, what: &str, want: impl Fn(&gruntas_harness::detached::Record) -> bool) -> gruntas_harness::detached::Record {
    let deadline = Instant::now() + Duration::from_secs(150);
    loop {
        if let Some(t) = m.tasks().into_iter().find(|t| t.id == id).filter(|t| want(t)) {
            return t;
        }
        assert!(Instant::now() < deadline, "task {id} is not {what}: {:#?}", m.tasks());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the agent of `t`, a task that was killed, went on.
fn went_on(t: &gruntas_harness::detached::Record) -> bool {
    t.back.as_ref().is_some_and(|b| b.begun_ms.is_some()) && t.pid.is_some()
}

/// Waits for `file` in the worktree the task `t` of `m` works in, which its
/// session's log names.
fn in_its_worktree(m: &Machine, t: &gruntas_harness::detached::Record, file: &str) {
    let log = m.home.join(".gruntas/sessions").join(t.session.as_ref().unwrap()).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let cwd = std::fs::read_to_string(&log).ok().and_then(|l| serde_json::from_str::<serde_json::Value>(l.lines().next()?).ok()).and_then(|e| e["cwd"].as_str().map(PathBuf::from));
        if cwd.is_some_and(|d| d.join(file).exists()) {
            return;
        }
        assert!(Instant::now() < deadline, "no {file} in the worktree of {t:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// OC08, OC07: a task whose process on A is killed, A still there, goes on
/// by itself, in its own worktree and session, and its result lands where
/// it was asked for with what it had made before. Another, killed again
/// once it had gone on, is an error that says it was lost, within a minute.
#[test]
fn oc08_a_killed_task_on_another_machine_goes_on_once() {
    let w = World::new("oc08-remote");
    let (a, b, _serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let mut delegate = |n: usize| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": format!("{HALF_TASK} {n}"), "host": "a"}));
        assert!(!err, "{said}");
        let task = tasks_running(&a, n).pop().unwrap();
        in_its_worktree(&a, &task, "half.txt");
        (started, task)
    };
    let (started, one) = delegate(1);
    // Its agent alone: the process that ran it goes with it.
    a.kill_agent(&a.tasks()[0]);
    let went = task_is(&a, &one.id, "gone on", went_on);
    assert_eq!(went.session, one.session, "in the session it had");
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && done["status"] == "done" && done["machine"] == "a" && said.contains("went on, and made rest.txt"), "{said}");
    assert!(b.repo.join("half.txt").exists() && b.repo.join("rest.txt").exists() && !b.repo.join("whole.txt").exists(), "{said}");

    let mut delegate = |n: usize| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": format!("{HALF_TASK} {n}"), "host": "a"}));
        assert!(!err, "{said}");
        let task = tasks_running(&a, n).pop().unwrap();
        in_its_worktree(&a, &task, "half.txt");
        (started, task)
    };
    let (started, two) = delegate(2);
    a.kill_tasks();
    task_is(&a, &two.id, "gone on", went_on);
    in_its_worktree(&a, &two, "rest.txt");
    a.kill_tasks();
    let killed = Instant::now();
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(err && said.contains("lost on a after ") && said.contains("The task was lost on a: its process is gone"), "{said}");
    assert!(killed.elapsed() < Duration::from_secs(60), "{:?}", killed.elapsed());
    let lost = task_is(&a, &two.id, "ended", |t| t.ended.is_some()).ended.unwrap();
    assert!(lost.why.contains("a second time: it was resumed once"), "{lost:?}");
}

/// OC07, OC08: a task that runs on this machine outlives the gruntas-mcp
/// that started it, killed under it: the next one says it runs, waits for it
/// as for its own, and its changes land. With no server here, one whose
/// process is killed goes on all the same, and one killed again is lost.
#[test]
fn oc07_a_task_here_outlives_the_session_that_asked_for_it() {
    let w = World::new("oc07-here");
    let (_a, b, _serve) = allocating(&w);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    let mut mcp = Mcp::start(&b);
    // With nothing here that lets a child run a command, one that would is
    // not started.
    let (said, _, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "host": "b"}));
    let (told, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(err && told.contains("b does not let tasks run commands") && b.tasks().is_empty(), "{said} {told}");

    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "host": "b", "commands": false}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    let task = tasks_running(&b, 1).remove(0);
    assert_eq!(task.id, id, "found again by the id it was given");
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    let mut mcp = Mcp::start(&b);
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 0}));
    assert!(!err && now["status"] == "running", "{said}");
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && now["status"] == "done" && now["machine"] == "b", "{said}");
    assert!(b.repo.join("survived.txt").exists(), "{said}");

    let (_, _, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": HALF_TASK, "host": "b", "commands": false}));
    let id = started["task_id"].as_str().unwrap().to_string();
    let task = task_is(&b, &id, "at work", |t| t.session.is_some());
    in_its_worktree(&b, &task, "half.txt");
    b.kill_agent(&task);
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && now["status"] == "done" && said.contains("It was stopped once (its process is gone") && said.contains("and went on where it was."), "{said}");
    assert!(b.repo.join("half.txt").exists() && b.repo.join("rest.txt").exists() && !b.repo.join("whole.txt").exists(), "{said}");

    let (_, _, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": HALF_TASK, "host": "b", "commands": false}));
    let id = started["task_id"].as_str().unwrap().to_string();
    let task = task_is(&b, &id, "at work", |t| t.session.is_some());
    in_its_worktree(&b, &task, "half.txt");
    b.kill_tasks();
    task_is(&b, &id, "gone on", went_on);
    in_its_worktree(&b, &task, "rest.txt");
    b.kill_tasks();
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(err && said.contains("The task was lost on b") && said.contains("is not started a third time. It did not finish") && said.contains("What it had done is in the worktree "), "{said}");
}

/// OC07: two backlog tasks queued one after the other, each in a process of
/// its own that outlives the gruntas-mcp that queued it, keep their results
/// on branches of their own; and one whose process is killed goes on with
/// what it had made (OC08), while another, killed again, reads as lost within
/// a minute, in the backlog, from another machine too. With no server to
/// write so, it is lost where it ran, and unreachable, not lost, from another
/// machine, which cannot tell it from one asleep.
#[test]
fn oc07_backlog_tasks_keep_their_own_branches_and_a_killed_one_is_lost() {
    let w = World::new("oc07-backlog");
    let (a, mut b, _serve) = allocating(&w);
    b.env.push((gruntas_harness::sync::announce::IDLE_ROOM.into(), "idle".into()));
    b.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE" && k != "GRUNTAS_TEST_ATTENDED");
    b.env.extend([("GRUNTAS_HOST_IDLE".into(), "0".into()), ("GRUNTAS_TEST_ATTENDED".into(), "no".into())]);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "acceptEdits"}}).to_string()).unwrap();
    let here = Running::spawn(b.command(&["host", "serve"]));
    let mut mcp = Mcp::start(&b);
    let mut queue = |task: &str| {
        let (said, err, queued) = mcp.call("gruntas_delegate", serde_json::json!({"task": task, "detach": true, "commands": false}));
        assert!(!err, "{said}");
        queued["task_id"].as_str().unwrap().to_string()
    };
    let (one, two) = (queue(DELEGATED), queue(DELEGATED));
    let (half, long) = (queue(HALF_TASK), queue(HALF_TASK));
    assert_eq!(one[..8], two[..8], "queued within the minute");
    let _ = tasks_running(&b, 4);
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    let shown = |m: &Machine, id: &str| serde_json::from_slice::<serde_json::Value>(&m.command(&["backlog", "show", id, "--json"]).stdin(Stdio::null()).output().unwrap().stdout).unwrap_or_default()["data"].clone();
    let until = |m: &Machine, id: &str, state: &str, within: u64| {
        let deadline = Instant::now() + Duration::from_secs(within);
        loop {
            let t = shown(m, id);
            if t["state"] == state {
                return t;
            }
            assert!(Instant::now() < deadline, "{id} is not {state}: {t}\n{:?}", m.tasks());
            std::thread::sleep(Duration::from_millis(250));
        }
    };
    let (first, second) = (until(&b, &one, "done", 120), until(&b, &two, "done", 120));
    assert_eq!((first["detail"]["branch"].as_str(), second["detail"]["branch"].as_str()), (Some(format!("gruntas/backlog/{one}").as_str()), Some(format!("gruntas/backlog/{two}").as_str())));
    for id in [&half, &long] {
        let task = task_is(&b, id, "at work", |t| t.session.is_some());
        in_its_worktree(&b, &task, "half.txt");
    }
    b.kill_tasks();
    assert_eq!(shown(&b, &long)["state"], "running", "it is not lost meanwhile");
    task_is(&b, &half, "gone on", went_on);
    let task = task_is(&b, &long, "gone on", went_on);
    in_its_worktree(&b, &task, "rest.txt");
    // The server, then it alone.
    drop(here);
    let _ = Command::new("kill").args(["-9", &task.pid.unwrap().to_string()]).status();
    let lost = until(&b, &long, "lost", 20);
    assert!(lost["detail"]["reason"].as_str().unwrap().contains("its process is gone"), "{lost}");
    let went = until(&b, &half, "done", 120);
    let made = Command::new("git").args(["show", "--name-only", "--format=", went["detail"]["branch"].as_str().unwrap()]).current_dir(&b.repo).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&made.stdout).lines().collect::<Vec<_>>(), ["half.txt", "rest.txt"], "{went}");
    let away = until(&a, &long, "unreachable", 120);
    assert_eq!(away["detail"]["unreachable"], true, "{away}");
    let _here = Running::spawn(b.command(&["host", "serve"]));
    let killed = Instant::now();
    let lost = until(&a, &long, "lost", 60);
    assert!(lost["detail"]["reason"].as_str().unwrap().contains("its process is gone") && killed.elapsed() < Duration::from_secs(60), "{lost}");
}

/// The session on `m` that this test plays, as pi's extension does: it is
/// registered with `m`'s server, reads its inbox and says what it took.
struct Hearing {
    heard: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    away: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000e5";

/// `SESSION`, one of `harness`, registered with `m`'s server as this test's:
/// the server's directory.
fn registered(m: &Machine, harness: gruntas_harness::protocol::PluginHarness) -> PathBuf {
    use gruntas_harness::protocol::{Activity, Attendance, Registration};
    let env = m.env.clone();
    let socket = gruntas_harness::daemon::socket(&|k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < deadline, "no server on {}", m.home.display());
        std::thread::sleep(Duration::from_millis(50));
    }
    let me = Registration { session_id: SESSION.into(), harness, harness_pid: Some(std::process::id()), config_home: None, cwd: Some(m.repo.display().to_string()), repository: None, transcript_path: None, attendance: Some(Attendance::Attended) };
    gruntas_harness::hook::send(&socket, "/", "test", Activity::Register(me)).unwrap();
    let daemon = socket.parent().unwrap().to_path_buf();
    while gruntas_harness::daemon::registry::Registry::read(&daemon).get(SESSION).is_none() {
        assert!(Instant::now() < deadline, "the session is not registered");
        std::thread::sleep(Duration::from_millis(50));
    }
    daemon
}

impl Hearing {
    fn on(m: &Machine) -> Hearing {
        use gruntas_harness::sync::god::inbox;
        let daemon = registered(m, gruntas_harness::protocol::PluginHarness::Pi);
        let h = Hearing { heard: Default::default(), away: Default::default() };
        let (heard, away) = (h.heard.clone(), h.away.clone());
        std::thread::spawn(move || {
            let mut acks = String::new();
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if away.load(std::sync::atomic::Ordering::SeqCst) {
                    continue;
                }
                for l in std::fs::read_to_string(inbox::path(&daemon, SESSION)).unwrap_or_default().lines() {
                    let Ok(inbox::Steer::Message { id, text, .. }) = serde_json::from_str(l) else { continue };
                    if !acks.contains(&id) {
                        heard.lock().unwrap().push(text);
                        acks.push_str(&format!("{{\"id\":\"{id}\",\"outcome\":\"delivered\"}}\n"));
                        let _ = std::fs::write(inbox::acks_path(&daemon, SESSION), &acks);
                    }
                }
            }
        });
        h
    }

    /// What it has heard of the task `id`.
    fn of(&self, id: &str) -> Vec<String> {
        self.heard.lock().unwrap().iter().filter(|t| t.contains(id)).cloned().collect()
    }

    fn hears(&self, id: &str, within: u64) -> String {
        let deadline = Instant::now() + Duration::from_secs(within);
        loop {
            if let Some(t) = self.of(id).pop() {
                return t;
            }
            assert!(Instant::now() < deadline, "nothing was heard of {id}: {:?}", self.heard.lock().unwrap());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// B with a server of its own, which stays up, and room whatever the runner
/// does until `file` says `pressed`.
fn serves(b: &mut Machine) -> PathBuf {
    let file = b.home.join("room");
    b.env.retain(|(k, _)| k != "GRUNTAS_HOST_IDLE" && k != "GRUNTAS_TEST_ATTENDED" && k != gruntas_harness::sync::announce::IDLE_ROOM);
    b.env.extend([("GRUNTAS_HOST_IDLE".into(), "0".into()), ("GRUNTAS_TEST_ATTENDED".into(), "no".into()), (gruntas_harness::sync::announce::IDLE_ROOM.into(), format!("file:{}", file.display()))]);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "acceptEdits"}, "sync": {"commands": true}}).to_string()).unwrap();
    file
}

/// OC08: the session that delegated a task is woken with its end, whether
/// or not the gruntas-mcp it asked still runs, and once: not when it
/// collected the end itself, and later when it was away. What it started
/// before its gruntas-mcp was restarted it collects and cancels as before.
#[test]
fn oc08_a_restarted_session_keeps_its_tasks_and_hears_each_end_once() {
    let w = World::new("oc08-hears");
    let (a, mut b, _serve) = allocating(&w);
    serves(&mut b);
    let _here = Running::spawn(b.command(&["host", "serve"]));
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let start = |mcp: &mut Mcp, task: &str, host: &str| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": task, "host": host}));
        assert!(!err && said.contains("You are told when it ends"), "{said}");
        started["task_id"].as_str().unwrap().to_string()
    };
    // One it waits for itself; one that ends as it does nothing.
    let collected = start(&mut mcp, DELEGATED, "a");
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": collected}));
    assert!(!err, "{said}");
    let told = start(&mut mcp, DELEGATED, "a");
    let heard = me.hears(&told, 60);
    assert!(heard.starts_with("<steer from an agent on a>\nThe task you delegated, ") && heard.contains("is done.") && heard.contains("made delegated.txt"), "{heard}");
    // Three under way, on A and here, as the gruntas-mcp is killed.
    let there = start(&mut mcp, SLOW_TASK, "a");
    let here = start(&mut mcp, SLOW_TASK, "b");
    let stopped = start(&mut mcp, TEN_MINUTE_TASK, "a");
    let _ = (tasks_running(&a, 4), tasks_running(&b, 1));
    let since = Instant::now();
    while !mcp.call("gruntas_collect", serde_json::json!({"task_id": stopped, "wait_seconds": 1})).0.contains("running on a") {
        assert!(since.elapsed() < Duration::from_secs(60));
    }
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    me.away.store(true, std::sync::atomic::Ordering::SeqCst);
    // What runs here already is not refused for a mode set since (OC07).
    std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "plan"}, "sync": {"commands": true}}).to_string()).unwrap();
    let mut mcp = Mcp::start(&b);
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": stopped, "cancel": true}));
    assert!(!err && now["status"] == "canceled", "{said}");
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": there}));
    assert!(!err && now["status"] == "done" && now["machine"] == "a", "{said}");
    assert!(b.repo.join("survived.txt").exists(), "landed where it was asked for: {said}");
    // The other ends with nobody asking, and its session away.
    task_is(&b, &here, "over", |t| t.ended.is_some());
    std::thread::sleep(Duration::from_secs(12));
    assert!(me.of(&here).is_empty());
    me.away.store(false, std::sync::atomic::Ordering::SeqCst);
    let heard = me.hears(&here, 60);
    assert!(heard.contains("is done.") && heard.contains("made survived.txt"), "{heard}");
    std::thread::sleep(Duration::from_secs(12));
    let times = |id: &str| me.of(id).len();
    assert_eq!((times(&collected), times(&told), times(&there), times(&here), times(&stopped)), (0, 1, 0, 1, 0), "{:?}", me.heard.lock().unwrap());
}

/// OC08: a session that collects a task from before its gruntas-mcp was
/// restarted hears its end from that alone, though another process drives
/// the task by then.
#[test]
fn oc08_a_collect_after_a_restart_is_the_only_word_of_the_end() {
    let w = World::new("oc08-collects");
    let (a, mut b, _serve) = allocating(&w);
    serves(&mut b);
    let _here = Running::spawn(b.command(&["host", "serve"]));
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "host": "a"}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    let _ = tasks_running(&a, 1);
    let since = Instant::now();
    while !mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 1})).0.contains("running on a") {
        assert!(since.elapsed() < Duration::from_secs(60));
    }
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    let mut mcp = Mcp::start(&b);
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && now["status"] == "done", "{said}");
    // As long as whoever would tell it goes on trying.
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(me.of(&id), Vec::<String>::new(), "it collected the end itself");
}

/// OC08: an end is not heard from a collect nobody waits for any more: its
/// session is told it, once, when it cancelled the collect, or the command
/// it waited for, and when it went while it waited, and came back.
#[test]
fn oc08_an_end_a_collect_was_cut_off_from_is_told() {
    let w = World::new("oc08-cutoff");
    let (_a, mut b, _serve) = allocating(&w);
    serves(&mut b);
    let _here = Running::spawn(b.command(&["host", "serve"]));
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let start = |mcp: &mut Mcp| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "host": "a"}));
        assert!(!err && said.contains("You are told when it ends"), "{said}");
        started["task_id"].as_str().unwrap().to_string()
    };
    let cancelled = start(&mut mcp);
    mcp.cancelled("gruntas_collect", serde_json::json!({"task_id": cancelled}));
    let heard = me.hears(&cancelled, 90);
    assert!(heard.contains("is done.") && heard.contains("made survived.txt"), "{heard}");
    mcp.cancelled("gruntas_run", serde_json::json!({"command": "sleep 6; echo ran", "host": "a"}));
    let ran = me.hears("(run: sleep 6; echo ran)", 90);
    assert!(ran.contains("is done."), "{ran}");
    let gone = start(&mut mcp);
    while !mcp.call("gruntas_collect", serde_json::json!({"task_id": gone, "wait_seconds": 1})).0.contains("running on a") {}
    mcp.send("tools/call", serde_json::json!({"name": "gruntas_collect", "arguments": {"task_id": gone}}));
    std::thread::sleep(Duration::from_secs(1));
    assert!(mcp.left(), "it waits for nobody");
    let heard = me.hears(&gone, 90);
    assert!(heard.contains("is done."), "{heard}");
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!((me.of(&cancelled).len(), me.of("(run: sleep 6; echo ran)").len(), me.of(&gone).len()), (1, 1, 1), "{:?}", me.heard.lock().unwrap());
}

/// OC08: a collect of a task from before its gruntas-mcp has its session
/// hear the end once its answer is written, and not when it was cancelled,
/// its client went, or nobody reads what it writes; and one asked for as the
/// end is being sent waits for that.
#[test]
fn oc08_an_end_is_heard_once_its_answer_is_read() {
    use gruntas_harness::handles::{self, End, Handle, Kind};
    let w = World::new("oc08-heard");
    let b = w.machine("b");
    let home = b.home.join(".gruntas");
    // One this test drives, as another process would.
    let driven = || {
        let h = Handle::new(&gruntas_store::new_id(), Kind::Task, "tidy the docs", Some(SESSION.into()));
        let dir = handles::create(&home, &h, None).unwrap();
        let mine = handles::drive(&dir).unwrap();
        (h.id, dir, mine)
    };
    let end = |dir: &std::path::Path| handles::end(dir, End::new("done", "tidied", serde_json::json!({"status": "done"})));
    let heard = |dir: &std::path::Path| {
        // Marked just after the answer is written.
        std::thread::sleep(Duration::from_millis(500));
        handles::read(dir).unwrap().heard_ms.is_some()
    };
    let alone = |dir: &std::path::Path| {
        let f = std::fs::File::create(dir.join("tell.lock")).unwrap();
        f.try_lock().map(|()| f)
    };
    let collect = |id: &str| serde_json::json!({"name": "gruntas_collect", "arguments": {"task_id": id}});

    let mut mcp = Mcp::start(&b);
    let (id, dir, _mine) = driven();
    mcp.cancelled("gruntas_collect", serde_json::json!({"task_id": id}));
    end(&dir);
    assert!(!heard(&dir), "cancelled");
    drop(alone(&dir).expect("whoever tells it can"));
    // Being sent as it is asked for.
    let sending = alone(&dir).unwrap();
    mcp.send("tools/call", collect(&id));
    assert!(mcp.out.recv_timeout(Duration::from_secs(2)).is_err(), "answered while it is being sent");
    drop(sending);
    let answer = mcp.out.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(answer["result"]["content"][0]["text"] == "tidied" && heard(&dir), "{answer}");

    let (id, dir, _mine) = driven();
    mcp.send("tools/call", collect(&id));
    std::thread::sleep(Duration::from_secs(2));
    assert!(mcp.left(), "it waits for nobody");
    end(&dir);
    assert!(!heard(&dir) && alone(&dir).is_ok(), "its client went");

    let (id, dir, _mine) = driven();
    end(&dir);
    let mut unread = Command::new(env!("CARGO_BIN_EXE_gruntas-mcp")).env_clear().envs(b.env.iter().map(|(k, v)| (k, v))).current_dir(&b.repo).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    drop(unread.stdout.take());
    writeln!(unread.stdin.as_mut().unwrap(), "{}", serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": collect(&id)})).unwrap();
    // Its stdin stays open: `wait` would close it.
    let since = Instant::now();
    while unread.try_wait().unwrap().is_none() {
        assert!(since.elapsed() < Duration::from_secs(20), "it goes on with nobody reading");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!heard(&dir) && alone(&dir).is_ok(), "nobody read it");
}

/// OC08: a session nothing can be sent to is not promised word of a task's
/// end, but told to collect it.
#[test]
fn oc08_a_session_that_cannot_be_woken_is_told_to_collect() {
    let w = World::new("oc08-codex");
    let (_a, mut b, _serve) = allocating(&w);
    serves(&mut b);
    let _here = Running::spawn(b.command(&["host", "serve"]));
    registered(&b, gruntas_harness::protocol::PluginHarness::Codex);
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "a"}));
    assert!(!err && !said.contains("You are told when it ends") && said.contains("only gruntas_collect says what came of it"), "{said}");
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && now["status"] == "done", "{said}");
}

/// OC08: what `gruntas -p --on` keeps of the task it placed, the prompt and
/// the changes it was sent, is gone once it has landed, failed or been
/// detached from.
#[test]
fn oc08_a_placed_job_is_not_kept_once_nobody_follows_it() {
    let w = World::new("oc08-let-go");
    let (_a, b, _serve) = allocating(&w);
    let left = || std::fs::read_dir(b.home.join(".gruntas/handles")).map(|d| d.flatten().map(|e| e.path()).collect::<Vec<_>>());
    let (ok, out, err) = placed_on_a(&b, &[DELEGATED]);
    assert!(ok && b.repo.join("delegated.txt").exists(), "{out}{err}");
    assert_eq!(left().expect("it was kept while it ran"), Vec::<PathBuf>::new(), "landed");
    let (ok, out, err) = placed_on_a(&b, &["--permission-mode", "default", WRITES]);
    assert!(!ok && err.contains("task_unfinished"), "{out}{err}");
    assert_eq!(left().unwrap(), Vec::<PathBuf>::new(), "not done");
    let (ok, out, err) = placed_on_a(&b, &["-d", SLOW_TASK]);
    assert!(ok, "{out}{err}");
    assert_eq!(left().unwrap(), Vec::<PathBuf>::new(), "detached");
}

/// OC08: so for a backlog task no session asked for, whose runner here
/// placed it on another machine: its job is kept while it runs there, for a
/// runner that comes back, and gone once its end is said.
#[test]
fn oc08_a_backlog_tasks_placed_job_goes_with_its_end() {
    let w = World::new("oc08-backlog-job");
    let (a, mut b, _serve) = allocating(&w);
    let room = serves(&mut b);
    std::fs::write(&room, "pressed").unwrap();
    let _here = Running::spawn(b.command(&["host", "serve"]));
    let mut mcp = Mcp::start(&b);
    let (said, err, queued) = mcp.call("gruntas_delegate", serde_json::json!({"task": SLOW_TASK, "detach": true}));
    assert!(!err, "{said}");
    let id = queued["task_id"].as_str().unwrap().to_string();
    let kept = b.home.join(".gruntas/handles").join(&id);
    let until = |what: &str, is: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !is() {
            assert!(Instant::now() < deadline, "never {what}: {:?} {:?}", a.tasks(), b.tasks());
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    until("placed on a", &|| kept.join("job").exists() && kept.join("placed.json").exists());
    assert!(!kept.join("handle.json").exists(), "nobody's handle is of it");
    let state = || serde_json::from_slice::<serde_json::Value>(&b.command(&["backlog", "show", &id, "--json"]).stdin(Stdio::null()).output().unwrap().stdout).unwrap_or_default()["data"]["state"].clone();
    until("done", &|| state() == "done");
    until("let go", &|| !kept.exists());
}

/// OC08: a killed task is not started into the pressure that killed it: it
/// waits, saying so, and goes on once that is over; or, when it is not over
/// in time, on another machine with room, from what it had made, and its
/// result lands as if it had never left. So for one of this machine's own,
/// and for one another machine sent.
#[test]
fn oc08_a_killed_task_waits_for_room_or_goes_on_elsewhere() {
    let w = World::new("oc08-room");
    let (mut a, mut b, serve) = allocating(&w);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let (room_a, room_b) = (serves(&mut a), serves(&mut b));
    a.env.push(("GRUNTAS_TEST_ELSEWHERE_SECS".into(), "5".into()));
    let _there = Running::spawn(a.command(&["host", "serve"]));
    let _here = Running::spawn(b.command(&["host", "serve"]));
    for (m, name) in [(&b, "a"), (&a, "b")] {
        let _ = machines_row(m, name, |m| m["online"] == true && m["accepting"] == true && m["runsCommands"] == true && m["repositories"].as_array().is_some_and(|r| !r.is_empty()));
    }
    let mut mcp = Mcp::start(&b);
    let mut start = |host: &str, on: &Machine, n: usize| {
        let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": HALF_TASK, "host": host}));
        assert!(!err, "{said}");
        let task = tasks_running(on, n).pop().unwrap();
        let task = task_is(on, &task.id, "at work", |t| t.session.is_some());
        in_its_worktree(on, &task, "half.txt");
        (started["task_id"].as_str().unwrap().to_string(), task)
    };
    // Here, with two minutes before another is asked: it waits.
    let (waits, task) = start("b", &b, 1);
    std::fs::write(&room_b, "pressed").unwrap();
    b.kill_tasks();
    let t = task_is(&b, &task.id, "waiting for room", |t| t.waiting.as_ref().is_some_and(|w| w.contains("this one has none now (its memory is under pressure")));
    std::thread::sleep(Duration::from_secs(8));
    assert!(t.back.unwrap().begun_ms.is_none() && !went_on(&b.tasks().pop().unwrap()), "not into the pressure");
    std::fs::write(&room_b, "").unwrap();
    task_is(&b, &task.id, "gone on", went_on);
    // On A, which stays pressed: it goes on here.
    let (moves, task) = start("a", &a, 1);
    std::fs::write(&room_a, "pressed").unwrap();
    a.kill_tasks();
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": waits}));
    assert!(!err && done["status"] == "done", "{said}");
    for f in ["half.txt", "rest.txt"] {
        std::fs::remove_file(b.repo.join(f)).unwrap();
    }
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": moves}));
    assert!(!err && done["status"] == "done" && done["machine"] == "a" && said.contains("went on, and made rest.txt"), "{said}");
    assert!(b.repo.join("half.txt").exists() && b.repo.join("rest.txt").exists() && !b.repo.join("whole.txt").exists(), "{said}");
    let went = a.tasks().into_iter().find(|t| t.id == task.id).unwrap();
    assert!(went.back.unwrap().away.is_some(), "on another machine");
    assert_eq!(b.tasks().iter().filter(|t| t.kind == gruntas_harness::detached::Kind::Run).count(), 1, "on B");
}

/// The registry as a machine reaches it, until `cut`: the network that goes
/// from under it, and comes back.
struct Wire {
    api: String,
    cut: std::sync::Arc<std::sync::atomic::AtomicBool>,
    open: std::sync::Arc<std::sync::Mutex<Vec<std::net::TcpStream>>>,
}

impl Wire {
    fn to(api: &str) -> Wire {
        let to = api.trim_start_matches("http://").trim_end_matches("/v1").to_string();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let w = Wire { api: format!("http://{}/v1", listener.local_addr().unwrap()), cut: Default::default(), open: Default::default() };
        let (cut, open) = (w.cut.clone(), w.open.clone());
        std::thread::spawn(move || {
            for from in listener.incoming().flatten() {
                if cut.load(std::sync::atomic::Ordering::SeqCst) {
                    continue;
                }
                let Ok(there) = std::net::TcpStream::connect(&to) else { continue };
                open.lock().unwrap().extend([from.try_clone().unwrap(), there.try_clone().unwrap()]);
                for (mut a, mut b) in [(from.try_clone().unwrap(), there.try_clone().unwrap()), (there, from)] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut a, &mut b);
                        let _ = b.shutdown(std::net::Shutdown::Write);
                    });
                }
            }
        });
        w
    }

    fn cut(&self, cut: bool) {
        self.cut.store(cut, std::sync::atomic::Ordering::SeqCst);
        if cut {
            self.open.lock().unwrap().drain(..).for_each(|c| drop(c.shutdown(std::net::Shutdown::Both)));
        }
    }
}

/// The backlog task `id` as `m` shows it, once it is `state`.
fn backlog_is(m: &Machine, id: &str, state: &str, within: u64) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(within);
    loop {
        let out = m.command(&["backlog", "show", id, "--json"]).stdin(Stdio::null()).output().unwrap();
        let t = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap_or_default()["data"].clone();
        if t["state"] == state {
            return t;
        }
        assert!(Instant::now() < deadline, "{id} is not {state}: {t}\n{}{:#?}", String::from_utf8_lossy(&out.stderr), m.tasks());
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// What the person's chat was sent that names `what`.
fn chat_of(w: &World, what: &str) -> Vec<String> {
    let body = ureq::get(&format!("{}/_chat", w.api.trim_end_matches("/v1"))).call().unwrap().body_mut().read_to_string().unwrap();
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    v["sends"].as_array().unwrap().iter().filter_map(|s| s["send"]["text"].as_str()).filter(|t| t.contains(what)).map(String::from).collect()
}

/// The files the last commit of `branch` changed in `m`'s repository.
fn on_branch(m: &Machine, branch: &str) -> Vec<String> {
    let out = Command::new("git").args(["show", "--name-only", "--format=", branch]).current_dir(&m.repo).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
}

/// A and B with servers of their own, B's registry behind a `Wire`, and each
/// taking the other for silent after `silent` seconds; B's `claude` plays
/// `on_b` before what A's does.
fn watching(w: &World, silent: &str, on_b: &str) -> (Machine, Machine, Wire, [Running; 2]) {
    let (mut a, mut b, serve) = allocating(w);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let wire = Wire::to(&w.api);
    serves(&mut b);
    let scenario = w.root.join("on-b.jsonl");
    std::fs::write(&scenario, format!("{on_b}\n---\n{}", scenario_text())).unwrap();
    b.env.retain(|(k, _)| k != "GRUNTAS_API_URL" && k != "FAKE_CLAUDE_SCENARIO");
    b.env.extend([("GRUNTAS_API_URL".into(), wire.api.clone()), ("FAKE_CLAUDE_SCENARIO".into(), scenario.display().to_string())]);
    for m in [&mut a, &mut b] {
        m.env.push((gruntas_harness::sync::takeover::SILENT_SECS.into(), silent.into()));
    }
    let servers = [&a, &b].map(|m| Running::spawn(m.command(&["host", "serve"])));
    for (m, name) in [(&b, "a"), (&a, "b")] {
        let _ = machines_row(m, name, |m| m["online"] == true && m["accepting"] == true && m["runsCommands"] == true && m["repositories"].as_array().is_some_and(|r| !r.is_empty()));
    }
    (a, b, wire, servers)
}

/// OC09: B, running two backlog tasks, is cut off without warning. A takes
/// both over, once, and runs them from the start; the person is told once,
/// with where they went. One of B's copies ends meanwhile, and one is still
/// at it as B returns: within a minute both have stopped, what they did is
/// on branches of B's, and A's results stand. The session on B that queued
/// them hears A's outcomes.
#[test]
fn oc09_a_machine_cut_off_and_back_leaves_its_tasks_to_the_other() {
    let w = World::new("oc09-cut");
    let long = "a-task-b-never-ends-6d02";
    let on_b = format!("@when {long}\n@touch copy.txt\n@sleep 900\n{}\n---\n@when {DELEGATED}\n@touch ended.txt\n@sleep 20\n{}", fake::answer("never said"), fake::answer("ended on b"));
    let (a, b, wire, _servers) = watching(&w, "30", &on_b);
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let mut queue = |task: &str| {
        let (said, err, queued) = mcp.call("gruntas_delegate", serde_json::json!({"task": task, "detach": true}));
        assert!(!err, "{said}");
        queued["task_id"].as_str().unwrap().to_string()
    };
    let (cut, ends) = (queue(long), queue(DELEGATED));
    for (id, file) in [(&cut, "copy.txt"), (&ends, "ended.txt")] {
        let task = task_is(&b, id, "at work", |t| t.session.is_some());
        in_its_worktree(&b, &task, file);
    }
    wire.cut(true);
    let (first, second) = (backlog_is(&a, &cut, "done", 180), backlog_is(&a, &ends, "done", 180));
    for t in [&first, &second] {
        assert_eq!((&t["detail"]["by"], &t["taken_over_from"]), (&a.device().into(), &b.device().into()), "{t}");
    }
    assert_eq!(a.tasks().iter().filter(|t| t.kind == gruntas_harness::detached::Kind::Backlog).count(), 2, "each started once: {:#?}", a.tasks());
    assert_eq!(on_branch(&a, &format!("gruntas/backlog/{ends}")), ["delegated.txt"]);
    let since = Instant::now();
    while chat_of(&w, "**b** has gone silent").is_empty() {
        assert!(since.elapsed() < Duration::from_secs(60), "nobody told the person");
        std::thread::sleep(Duration::from_millis(500));
    }
    let said = chat_of(&w, "**b** has gone silent");
    assert!(said[0].contains("2 backlog tasks moved to a, and started again there."), "{said:?}");
    // B's are still at it: one at its work, one trying to say it is done.
    assert!(b.tasks().iter().all(|t| t.ended.is_none()), "{:#?}", b.tasks());

    wire.cut(false);
    let back = Instant::now();
    for id in [&cut, &ends] {
        task_is(&b, id, "stopped", |t| t.ended.is_some());
    }
    assert!(back.elapsed() < Duration::from_secs(60), "{:?}", back.elapsed());
    assert_eq!(on_branch(&b, &format!("gruntas/backlog/{cut}-copy")), ["copy.txt"]);
    assert_eq!(on_branch(&b, &format!("gruntas/backlog/{ends}")), ["ended.txt"]);
    let heard = me.hears(&ends, 60);
    assert!(heard.contains("is done.") && heard.contains("made delegated.txt") && heard.contains("taken over from device"), "{heard}");
    assert!(me.hears(&cut, 60).contains("is done."));
    std::thread::sleep(Duration::from_secs(20));
    for (id, was) in [(&cut, &first), (&ends, &second)] {
        assert_eq!(backlog_is(&b, id, "done", 30)["detail"], was["detail"], "A's result stands");
        assert_eq!(me.of(id).len(), 1, "{:?}", me.of(id));
    }
    assert_eq!(chat_of(&w, "**b**").len(), 1, "{:?}", chat_of(&w, "**b**"));
}

/// OC09, OC07: a machine whose server is stopped is no dead one: its backlog
/// task runs on, answers the machine that asks, and ends where it was, with
/// nothing said to the person.
#[test]
fn oc09_a_stopped_servers_task_is_left_to_it() {
    let w = World::new("oc09-stopped");
    let slow = "a-task-that-outlives-its-server-1c77";
    let on_b = format!("@when {slow}\n@touch started.txt\n@sleep 100\n@touch ended.txt\n{}", fake::answer("ended on b"));
    let (a, b, _wire, [_there, here]) = watching(&w, "30", &on_b);
    let mut mcp = Mcp::start(&b);
    let (said, err, queued) = mcp.call("gruntas_delegate", serde_json::json!({"task": slow, "detach": true}));
    assert!(!err, "{said}");
    let id = queued["task_id"].as_str().unwrap().to_string();
    let task = task_is(&b, &id, "at work", |t| t.session.is_some());
    in_its_worktree(&b, &task, "started.txt");
    assert!(b.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success());
    drop(here);
    let done = backlog_is(&a, &id, "done", 180);
    assert_eq!((&done["detail"]["by"], &done["taken_over_from"]), (&b.device().into(), &serde_json::Value::Null), "{done}");
    assert_eq!(on_branch(&b, &format!("gruntas/backlog/{id}")), ["ended.txt", "started.txt"]);
    assert!(a.tasks().is_empty(), "{:#?}", a.tasks());
    assert_eq!(chat_of(&w, "**b**"), Vec::<String>::new());
}

/// OC09: B restarts, everything on it gone at once and what its runtime
/// directory held with it, its network up only a while later. Its server
/// settles what it had: a task killed for the first time goes on, one that
/// had been before is lost, and the result of one it had sent to A lands;
/// each said once to the session that asked.
#[test]
fn oc09_after_a_reboot_every_task_is_settled_and_said_once() {
    let w = World::new("oc09-reboot");
    let (a, b, wire, [_there, mut here]) = watching(&w, "900", "@when no-such-task-0000\n@sleep 1");
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let mut start = |args: serde_json::Value| {
        let (said, err, started) = mcp.call("gruntas_delegate", args);
        assert!(!err, "{said}");
        started["task_id"].as_str().unwrap().to_string()
    };
    let half = |id: &str| {
        let task = task_is(&b, id, "at work", |t| t.session.is_some());
        in_its_worktree(&b, &task, "half.txt");
        task
    };
    let twice = start(serde_json::json!({"task": format!("{HALF_TASK} twice"), "detach": true}));
    let queued = start(serde_json::json!({"task": format!("{HALF_TASK} queued"), "detach": true}));
    let here_too = start(serde_json::json!({"task": format!("{HALF_TASK} here"), "host": "b"}));
    let sent = start(serde_json::json!({"task": QUIET_TASK, "host": "a"}));
    let _ = tasks_running(&a, 1);
    half(&queued);
    half(&here_too);
    b.kill_agent(&half(&twice));
    let again = task_is(&b, &twice, "gone on", went_on);
    in_its_worktree(&b, &again, "rest.txt");
    // The power goes: every process of B's, its session's too.
    me.away.store(true, std::sync::atomic::Ordering::SeqCst);
    wire.cut(true);
    here.child.kill().unwrap();
    let _ = here.child.wait();
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    b.kill_tasks();
    for e in std::fs::read_dir(&b.run).unwrap().flatten() {
        let _ = std::fs::remove_dir_all(e.path());
        let _ = std::fs::remove_file(e.path());
    }
    let _again = Running::spawn(b.command(&["host", "serve"]));
    // Long enough for more than one of the few runs a killed task has to
    // come back in, were each to give up with no network.
    std::thread::sleep(Duration::from_secs(50));
    let waits = b.tasks().into_iter().find(|t| t.id == queued).unwrap();
    assert!(waits.ended.is_none() && waits.back.as_ref().is_some_and(|b| b.starts == 1), "one run waits for the network: {waits:?}");
    wire.cut(false);
    let _ = registered(&b, gruntas_harness::protocol::PluginHarness::Pi);
    me.away.store(false, std::sync::atomic::Ordering::SeqCst);

    let went = backlog_is(&b, &queued, "done", 120);
    assert_eq!(on_branch(&b, went["detail"]["branch"].as_str().unwrap()), ["half.txt", "rest.txt"], "{went}");
    let lost = backlog_is(&b, &twice, "lost", 60);
    assert!(lost["detail"]["reason"].as_str().unwrap().contains("its process is gone"), "{lost}");
    for (id, what) in [(&queued, "is done."), (&twice, "was lost."), (&here_too, "is done."), (&sent, "is done.")] {
        assert!(me.hears(id, 120).contains(what), "{id}: {:?}", me.of(id));
    }
    assert!(b.repo.join("survived.txt").exists(), "what A did landed");
    std::thread::sleep(Duration::from_secs(12));
    for id in [&queued, &twice, &here_too, &sent] {
        assert_eq!(me.of(id).len(), 1, "{:?}", me.of(id));
    }
}

/// OC08, on Linux with a systemd user manager: a task's scope killed whole,
/// as systemd-oomd kills one, is a task that comes back, in a scope of its
/// own again; and both are gone once it is done. Skipped where there is no
/// user manager to make a scope.
#[cfg(target_os = "linux")]
#[test]
fn oc08_a_task_whose_scope_is_killed_comes_back_in_another() {
    let w = World::new("oc08-scope");
    let (_a, b, _serve) = allocating(&w);
    let runtime = std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_default();
    let systemctl = |args: &[&str]| Command::new("systemctl").arg("--user").args(args).output();
    if !runtime.join("bus").exists() || !systemctl(&["show", "-p", "Version"]).is_ok_and(|o| o.status.success()) || !gruntas_harness::detached::scoped(&gruntas_harness::memcap::seen()) {
        eprintln!("skipped: no systemd user manager here");
        return;
    }
    // The person's manager, reached from the machine's own runtime directory.
    for f in ["bus", "systemd"] {
        std::os::unix::fs::symlink(runtime.join(f), b.run.join(f)).unwrap();
    }
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": HALF_TASK, "host": "b", "commands": false}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    let task = task_is(&b, &id, "at work", |t| t.session.is_some());
    in_its_worktree(&b, &task, "half.txt");
    let scope = |t: &gruntas_harness::detached::Record| std::fs::read_to_string(format!("/proc/{}/cgroup", t.pid.unwrap())).unwrap().trim().rsplit('/').next().unwrap().to_string();
    let first = format!("gruntas-task-{id}.scope");
    assert_eq!(scope(&task), first);
    assert!(systemctl(&["kill", "--signal=KILL", &first]).unwrap().status.success());
    let task = task_is(&b, &id, "gone on", went_on);
    assert_eq!(scope(&task), format!("gruntas-task-{id}-1.scope"));
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && done["status"] == "done", "{said}");
    assert!(b.repo.join("half.txt").exists() && b.repo.join("rest.txt").exists(), "{said}");
    let left = || String::from_utf8_lossy(&systemctl(&["list-units", "--all", "--plain", "--no-legend", &format!("gruntas-task-{id}*")]).unwrap().stdout).into_owned();
    let until = Instant::now() + Duration::from_secs(20);
    while !left().trim().is_empty() {
        assert!(Instant::now() < until, "{}", left());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// OC08: 2026-12-27 again. Five tasks, on two machines and in the backlog;
/// both servers killed twice, the gruntas-mcp that delegated them with them,
/// and the tasks killed for memory, the machine pressed for a while after.
/// Every one is done, none is lost without a word, and the session that
/// delegated them hears each end once.
#[test]
fn oc08_the_day_every_agent_was_killed() {
    let w = World::new("oc08-day");
    let (mut a, mut b, serve) = allocating(&w);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let (room_a, room_b) = (serves(&mut a), serves(&mut b));
    // Agent slots to spare whatever the runner's cores: on four, two tasks at
    // work on B leave A roomier, and the backlog's one is rightly placed there
    // instead of on B, where this looks for it.
    for m in [&a, &b] {
        std::fs::write(m.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "acceptEdits"}, "sync": {"commands": true}, "subagents": {"maxHost": 64}}).to_string()).unwrap();
    }
    let up = |m: &Machine| Running::spawn(m.command(&["host", "serve"]));
    let mut servers = [up(&a), up(&b)];
    let _ = machines_row(&b, "a", |m| m["online"] == true && m["accepting"] == true && m["runsCommands"] == true && m["repositories"].as_array().is_some_and(|r| !r.is_empty()));
    let me = Hearing::on(&b);
    let mut mcp = Mcp::start(&b);
    let mut ids = Vec::new();
    for asked in [serde_json::json!({"host": "a"}), serde_json::json!({"host": "a"}), serde_json::json!({"host": "b"}), serde_json::json!({"host": "b"}), serde_json::json!({"detach": true})] {
        let mut args = asked;
        args["task"] = serde_json::json!(HALF_TASK);
        let (said, err, started) = mcp.call("gruntas_delegate", args);
        assert!(!err, "{said}");
        ids.push(started["task_id"].as_str().unwrap().to_string());
    }
    let restart = |servers: &mut [Running; 2]| {
        for (s, m) in servers.iter_mut().zip([&a, &b]) {
            s.child.kill().unwrap();
            let _ = s.child.wait();
            *s = up(m);
        }
    };
    for (m, n) in [(&a, 2), (&b, 3)] {
        for t in tasks_running(m, n) {
            let t = task_is(m, &t.id, "at work", |t| t.session.is_some());
            in_its_worktree(m, &t, "half.txt");
        }
    }
    let since = Instant::now();
    for id in &ids[..2] {
        while !mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 1})).0.contains("running on a") {
            assert!(since.elapsed() < Duration::from_secs(60));
        }
    }
    restart(&mut servers);
    mcp.child.kill().unwrap();
    let _ = mcp.child.wait();
    let _mcp = Mcp::start(&b);
    // Memory runs out: the tasks go, and the servers again.
    for room in [&room_a, &room_b] {
        std::fs::write(room, "pressed").unwrap();
    }
    a.kill_tasks();
    b.kill_tasks();
    restart(&mut servers);
    std::thread::sleep(Duration::from_secs(25));
    for t in a.tasks().iter().chain(&b.tasks()) {
        assert!(!went_on(t) && t.ended.is_none(), "neither into the pressure nor lost: {t:?}");
    }
    for room in [&room_a, &room_b] {
        std::fs::write(room, "").unwrap();
    }
    for id in &ids {
        let heard = me.hears(id, 240);
        assert!(heard.contains("is done.") && heard.contains("went on, and made rest.txt"), "{heard}");
    }
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(ids.iter().map(|id| me.of(id).len()).collect::<Vec<_>>(), [1; 5], "{:#?}", me.heard.lock().unwrap());
    assert!(b.repo.join("half.txt").exists() && b.repo.join("rest.txt").exists());
    assert!(a.tasks().iter().chain(&b.tasks()).all(|t| t.ended.as_ref().is_some_and(|e| e.how == gruntas_harness::detached::How::Over)), "{:#?} {:#?}", a.tasks(), b.tasks());
}

/// OC07: a task that ends its turn saying it will go on later is not done.
#[test]
fn oc07_a_task_that_stops_to_wait_is_not_done() {
    let w = World::new("oc07-later");
    let (_a, b, _serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let (_, _, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": GOES_ON_LATER, "host": "a"}));
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && done["status"] == "unfinished" && said.starts_with("NOT DONE on a after "), "{said}");
    assert!(done["unfinished"].as_str().unwrap().contains("I'll go on when the tests finish"), "{done}");
}

/// OC07: of a checkout another session works in too, a delegated task
/// carries the asking session's changes alone, and the answer says what it
/// left out.
#[test]
fn oc07_a_delegated_task_carries_only_its_sessions_changes() {
    let w = World::new("oc07-own");
    let (_a, b, _serve) = allocating(&w);
    // Two sessions of B's in the one checkout, as gruntas logs them.
    let session = |id: &str, file: &str| {
        let dir = b.home.join(".gruntas/sessions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let event = |body: serde_json::Value| {
            let mut e = serde_json::json!({"id": format!("{id}-{file}"), "parentId": null, "sessionId": id, "timeMs": 1_600_000_000_000i64});
            e.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
            e.to_string()
        };
        let lines = [
            event(serde_json::json!({"type": "session.started", "cwd": b.repo, "gruntasVersion": "dev", "protocolVersion": 1})),
            event(serde_json::json!({"type": "item.completed", "turnId": "t", "itemId": "i", "item": {"kind": "toolCall", "callId": "c", "name": "Edit", "input": {"file_path": b.repo.join(file)}}})),
        ];
        std::fs::write(dir.join("events.jsonl"), lines.join("\n") + "\n").unwrap();
        std::fs::write(b.repo.join(file), "changed\n").unwrap();
    };
    let (mine, theirs) = ("0190f3c2-0000-7000-8000-00000000000a", "0190f3c2-0000-7000-8000-00000000000b");
    session(mine, "mine.rs");
    session(theirs, "theirs.rs");
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_SESSION", mine)]);
    let (said, err, started) = mcp.call("gruntas_run", serde_json::json!({"command": "ls *.rs", "host": "a"}));
    assert!(!err && started["output"] == "lib.rs\nmine.rs", "{said}");
    assert_eq!(started["left_out"], serde_json::json!(["theirs.rs"]), "{said}");
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "a"}));
    assert!(!err && said.contains("theirs.rs") && started["left_out"] == serde_json::json!(["theirs.rs"]), "{said}");
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && b.repo.join("delegated.txt").exists(), "{said}");
    assert_eq!(std::fs::read_to_string(b.repo.join("theirs.rs")).unwrap(), "changed\n", "left as it was");
}

/// OC07: a task that waits for room starts from the checkout as it was when
/// it was asked for, here and on another machine: what another session
/// changes there meanwhile, in the asker's own file too, or commits, is not
/// in it.
#[test]
fn oc07_a_task_that_waits_carries_nothing_changed_meanwhile() {
    let w = World::new("oc07-waits");
    let (a, b, _serve) = allocating(&w);
    let git = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&b.repo).stdout(Stdio::null()).status().unwrap().success(), "git {args:?}");
    let book = |m: &Machine| gruntas_harness::sizes::Running::book(&m.home.join(".gruntas"), 1 << 50);
    let mut mcp = Mcp::start(&b);
    let asked = |mcp: &mut Mcp, n: usize, task: serde_json::Value, room: gruntas_harness::sizes::Running| {
        let mine = format!("mine{n}.rs");
        std::fs::write(b.repo.join(&mine), "mine\n").unwrap();
        let (said, err, started) = mcp.call("gruntas_delegate", task);
        assert!(!err && started["left_out"].as_array().is_none_or(Vec::is_empty), "{said}");
        let id = started["task_id"].clone();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 0}));
            assert!(!err && now["status"] != "done", "{said}");
            if said.contains("has no room for it now") || now["status"] == "waiting" {
                break;
            }
            assert!(Instant::now() < deadline, "it never waited: {said}");
            std::thread::sleep(Duration::from_millis(250));
        }
        std::fs::write(b.repo.join(&mine), "theirs\n").unwrap();
        std::fs::write(b.repo.join(format!("committed{n}.rs")), "theirs\n").unwrap();
        git(&["add", "--all"]);
        git(&["commit", "-q", "-m", "theirs"]);
        std::fs::write(b.repo.join(format!("theirs{n}.rs")), "theirs\n").unwrap();
        drop(room);
        id
    };
    let carried = |at: &std::path::Path, n: usize, said: &str| {
        let read = |f: &str| std::fs::read_to_string(at.join(format!("{f}{n}.rs"))).ok();
        assert_eq!((read("mine").as_deref(), read("committed"), read("theirs")), (Some("mine\n"), None, None), "{said}");
    };
    // On A, which B knows to have no room before it packs the task for it.
    let full = book(&a);
    let _ = machines_row(&b, "a", |m| m["bookableMemory"] == 0);
    let id = asked(&mut mcp, 1, serde_json::json!({"task": SLOW_TASK, "host": "a"}), full);
    let session = tasks_running(&a, 1).remove(0).session.unwrap();
    let log = std::fs::read_to_string(a.home.join(".gruntas/sessions").join(session).join("events.jsonl")).unwrap();
    let first: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    carried(std::path::Path::new(first["cwd"].as_str().unwrap()), 1, &log);
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && b.repo.join("survived.txt").exists(), "{said}");

    // Here, in its worktree while it works: that goes once its result lands,
    // whether or not its session was restarted meanwhile (OC08).
    std::fs::remove_file(b.repo.join("survived.txt")).unwrap();
    let id = asked(&mut mcp, 2, serde_json::json!({"task": SLOW_TASK, "host": "b", "commands": false}), book(&b));
    let task = task_is(&b, id.as_str().unwrap(), "at work", |t| t.worktree.is_some());
    carried(std::path::Path::new(task.worktree.as_ref().unwrap()), 2, &format!("{task:?}"));
    let (said, err, now) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err && now["status"] == "done" && b.repo.join("survived.txt").exists(), "{said}");
}

/// A17: with no flag, the mode of where the task comes from goes with it:
/// `-p --on` sends this machine's `defaultMode`, and gruntas_delegate the
/// mode of the session that delegates. OC07: where they come from lets
/// nothing run commands on the other machine, whose person does.
#[test]
fn a17_a_placed_task_takes_the_mode_it_was_sent_from() {
    let w = World::new("a17-from");
    let (a, b, _serve) = allocating(&w);
    std::fs::create_dir_all(a.repo.join(".claude")).unwrap();
    std::fs::write(a.repo.join(".claude/settings.local.json"), serde_json::json!({"permissions": {"defaultMode": "default"}}).to_string()).unwrap();
    let written = b.repo.join("written.txt");

    // A session of B's, whose one turn ran in acceptEdits.
    let made = b.command(&["-p", "--permission-mode", "acceptEdits", "--model", "claude/sonnet", "hello"]).stdin(Stdio::null()).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let session = b.session();
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_SESSION", &session)]);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": WRITES, "host": "a", "commands": false}));
    assert!(!err, "{said}");
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
    assert!(!err && written.exists() && !b.repo.join("ran.txt").exists(), "the session's mode: {said}");
    std::fs::remove_file(&written).unwrap();

    std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "bypassPermissions"}}).to_string()).unwrap();
    lets_commands(&a, &b, false);
    let (ok, out, err) = placed_on_a(&b, &[WRITES]);
    assert!(!ok && err.contains("gruntas server commands on") && !written.exists(), "the sender's settings let nothing there: {out}{err}");
    lets_commands(&a, &b, true);
    let (ok, out, err) = placed_on_a(&b, &[WRITES]);
    assert!(ok && written.exists() && b.repo.join("ran.txt").exists(), "{out}{err}");
    assert!(!err.contains("bypassPermissions"), "said for a flag alone: {err}");
}

/// A17: with `--detach` the command returns at once and the turn still runs
/// to its end on the other machine.
#[test]
fn a17_a_detached_task_runs_its_turn() {
    let w = World::new("a17-detach");
    let (a, b, _serve) = allocating(&w);
    let (ok, out, err) = placed_on_a(&b, &["--detach", DELEGATED]);
    assert!(ok && out.is_empty() && err.contains("follow: gruntas sessions attach "), "{out}{err}");
    let log = a.home.join(".gruntas/sessions").join(a.session()).join("events.jsonl");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let events = std::fs::read_to_string(&log).unwrap_or_default();
        if events.contains("\"type\":\"turn.completed\"") {
            assert!(events.contains("made delegated.txt") && events.contains("\"status\":\"completed\""), "{events}");
            break;
        }
        assert!(Instant::now() < deadline, "the turn never ended: {events}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A17: where this shell reads no account as signed in and the server does
/// (macOS's Keychain over ssh), `-p --daemon` runs, with no model and with a
/// bare one; without `--daemon` it is refused as before.
#[test]
fn a17_p_daemon_runs_when_the_server_has_the_account() {
    let w = World::new("a17-daemon");
    let (a, _b, _serve) = serving(&w);
    let shut = a.home.join("shut");
    std::fs::create_dir_all(&shut).unwrap();
    let wrapper = format!("#!/bin/sh\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":false,\"authMethod\":\"none\",\"apiProvider\":\"firstParty\"}}'; exit 1; fi\nexec '{}' \"$@\"\n", a.home.join("bin/claude").display());
    std::fs::write(shut.join("claude"), wrapper).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(shut.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let over_ssh = |args: &[&str]| {
        let out = a.command(args).env("PATH", format!("{}:/usr/bin:/bin", shut.display())).stdin(Stdio::null()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (ok, _, err) = over_ssh(&["-p", "hello"]);
    assert!(!ok && err.contains("none_ready"), "this shell sees none: {err}");
    for args in [&["-p", "--daemon", "hello"][..], &["-p", "--daemon", "--model", "sonnet", "hello"]] {
        let (ok, out, err) = over_ssh(args);
        assert!(ok && out.contains(ANSWER), "{args:?}: {out}{err}");
    }
}

/// `m` on a local branch with a commit its origin never saw and an
/// uncommitted change: the state a task must start from (D8). Its HEAD.
fn mid_work(m: &Machine) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&m.repo).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["checkout", "-q", "-b", "local"]);
    std::fs::write(m.repo.join("unpushed.rs"), "fn u() {}\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "unpushed"]);
    std::fs::write(m.repo.join("lib.rs"), "fn a() {}\nfn uncommitted() {}\n").unwrap();
    git(&["rev-parse", "HEAD"])
}

/// gruntas_machines is `gruntas machines --json`: the same machines with the
/// same fields (their readings move, so the values are not compared).
#[test]
fn gruntas_mcp_machines_lists_what_gruntas_machines_json_does() {
    let w = World::new("mcp-machines");
    let (_a, b, _serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let (said, err, got) = mcp.call("gruntas_machines", serde_json::json!({}));
    assert!(!err, "{said}");
    let cli: serde_json::Value = serde_json::from_slice(&b.command(&["machines", "--json"]).stdin(Stdio::null()).output().unwrap().stdout).unwrap();
    let shape = |v: &serde_json::Value| -> Vec<(String, Vec<String>)> { v["machines"].as_array().unwrap().iter().map(|m| (m["name"].as_str().unwrap().to_string(), m.as_object().unwrap().keys().cloned().collect())).collect() };
    assert_eq!(shape(&got), shape(&cli), "{got}");
    assert!(shape(&got).iter().any(|(n, _)| n == "a"), "{got}");
}

/// A task pinned to this machine runs here, in a worktree of its own, and
/// lands its file in the working tree. (Pinned, since a loaded CI runner
/// can be busy by the rules and so send an unpinned task away.)
#[test]
fn gruntas_mcp_runs_a_task_pinned_here_in_a_worktree() {
    let w = World::new("mcp-here");
    let (_a, b, _serve) = allocating(&w);
    std::fs::write(b.home.join(".gruntas/trusted.json"), serde_json::json!({"directories": [b.repo]}).to_string()).unwrap();
    std::fs::write(b.home.join(".gruntas/config.json"), serde_json::json!({"permissions": {"defaultMode": "acceptEdits"}}).to_string()).unwrap();
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "host": "b", "commands": false}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err, "{said}");
    assert_eq!(done["machine"], "b", "pinned here: {done}");
    assert_eq!(std::fs::read_to_string(b.repo.join("delegated.txt")).unwrap(), "", "{said}");
}

/// Slice 10, the CI case through gruntas-mcp: B has every build slot held,
/// A is idle; a task delegated with no host runs on A from B's exact
/// state, an unpushed commit and an uncommitted change included, and its
/// file lands in B's working tree.
#[test]
fn alloc_10_with_this_machine_busy_gruntas_mcp_runs_the_task_on_the_other() {
    let w = World::new("ci-mcp");
    let (_a, b, _serve) = allocating(&w);
    let a = machines_row(&b, "a", |_| true);
    assert_eq!((a["capacity"]["load1m"].as_f64(), a["capacity"]["freeMemory"].as_u64()), (Some(0.0), Some(16 << 30)), "A has room whatever the runner's load: {a}");
    mid_work(&b);
    let _ci = all_build_slots(&b);
    let mut mcp = Mcp::start(&b);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": DELEGATED, "commands": false}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    // Collected a little at a time, so a task still waiting for room fails
    // here saying why, well inside the test's timeout, rather than in
    // collect's own nine-minute wait.
    let since = Instant::now();
    let (said, err, done) = loop {
        let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id, "wait_seconds": 15}));
        if err || !matches!(done["status"].as_str(), Some("running" | "waiting")) {
            break (said, err, done);
        }
        assert!(since.elapsed() < Duration::from_secs(150), "not done on A in 150 s: {said}");
    };
    assert!(!err, "{said}");
    assert_eq!(done["machine"], "a", "B is busy, so A: {done}");
    assert!(said.contains("build slots in use"), "why A: {said}");
    assert_eq!(std::fs::read_to_string(b.repo.join("delegated.txt")).unwrap(), "");
    assert_eq!(std::fs::read_to_string(b.repo.join("lib.rs")).unwrap(), "fn a() {}\nfn uncommitted() {}\n", "B's own change is kept");
}

/// FL25, the CI case through gruntas-mcp's gruntas_run: B has every build
/// slot held, so a test command runs on A, from B's exact state (its
/// uncommitted change included), with no agent; the answer is its exit code
/// and its output's end, and of what it wrote only the artifact listed comes
/// back into B's working tree. A command answered with a task_id is
/// collected with gruntas_collect.
#[test]
fn fl25_gruntas_run_runs_a_command_on_the_machine_with_room_and_brings_back_its_artifacts() {
    let w = World::new("fl25-run");
    let (_a, b, _serve) = allocating(&w);
    mid_work(&b);
    let _ci = all_build_slots(&b);
    let mut mcp = Mcp::start(&b);
    let command = "grep -c uncommitted lib.rs; mkdir -p out; echo report > out/junit.xml; echo stray > stray.txt; echo 'test a ... FAILED' >&2; exit 3";
    let (said, err, done) = mcp.call("gruntas_run", serde_json::json!({"command": command, "artifacts": ["out/*.xml"]}));
    assert!(!err, "{said}");
    assert_eq!((done["status"].as_str(), done["machine"].as_str(), done["exit_code"].as_i64()), (Some("done"), Some("a"), Some(3)), "{said}");
    assert_eq!(done["output"], "1\ntest a ... FAILED", "the snapshot had B's uncommitted change: {said}");
    assert!(said.starts_with("done on a in ") && said.contains("exit code 3"), "{said}");
    assert_eq!(done["artifacts"], serde_json::json!(["out/junit.xml"]));
    assert_eq!(std::fs::read_to_string(b.repo.join("out/junit.xml")).unwrap(), "report\n");
    assert!(!b.repo.join("stray.txt").exists(), "nothing else it wrote comes back");
    assert_eq!(std::fs::read_to_string(b.repo.join("lib.rs")).unwrap(), "fn a() {}\nfn uncommitted() {}\n", "B's own change is kept");

    let (said, err, started) = mcp.call("gruntas_run", serde_json::json!({"command": "sleep 2; echo late", "wait_seconds": 0}));
    assert!(!err && started["status"] != "done", "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(!err, "{said}");
    assert_eq!((done["exit_code"].as_i64(), done["output"].as_str()), (Some(0), Some("late")), "{said}");
}

/// A command that outlasts its session's lease still answers, with its
/// artifacts: the lease is renewed under it, and taken again when it lapsed
/// meanwhile, as on a network that was gone, whether its renewal finds that
/// or its end does. It is not told as lost.
#[test]
fn fl25_a_long_gruntas_run_answers_after_its_lease_was_renewed_and_after_it_lapsed() {
    let w = World::new("fl25-long");
    let (mut a, b, serve) = allocating(&w);
    let mut mcp = Mcp::start(&b);
    let begun = a.home.join("begun");
    let command = format!("touch '{}'; sleep 6; mkdir -p out; echo report > out/r.txt; echo ran", begun.display());
    let mut collected = |lapse: bool| {
        let (said, err, started) = mcp.call("gruntas_run", serde_json::json!({"command": command, "artifacts": ["out/*.txt"], "host": "a", "wait_seconds": 0}));
        assert!(!err, "{said}");
        let deadline = Instant::now() + Duration::from_secs(60);
        while std::fs::remove_file(&begun).is_err() {
            assert!(Instant::now() < deadline, "it never ran");
            std::thread::sleep(Duration::from_millis(50));
        }
        if lapse {
            // Past the two minutes a run's lease lasts, all at once.
            w.shift.fetch_add(125_000, std::sync::atomic::Ordering::SeqCst);
        }
        let (said, err, done) = mcp.call("gruntas_collect", serde_json::json!({"task_id": started["task_id"]}));
        assert!(!err, "lapsed {lapse}: {said}");
        assert_eq!((done["exit_code"].as_i64(), done["output"].as_str()), (Some(0), Some("ran")), "lapsed {lapse}: {said}");
        assert_eq!(done["artifacts"], serde_json::json!(["out/r.txt"]), "lapsed {lapse}: {said}");
        std::fs::remove_dir_all(b.repo.join("out")).unwrap();
    };
    // It ends before its first renewal: storing its end finds the lapse.
    collected(true);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    a.env.push(("GRUNTAS_TEST_RUN_RENEW_SECS".into(), "1".into()));
    let _serve = Running::spawn(a.command(&["host", "serve"]));
    collected(false);
    collected(true);
}

/// Slice 10 (R-ALLOC-9): A stops announcing mid-task, its daemon gone; B's
/// collect fails within OFFLINE_AFTER, the grace a lost machine has to come
/// back (FL11) and a margin, naming A and where the work is. Pinned to A, it
/// is never run again elsewhere. Both are `LOST_SECS` here instead of a
/// minute and two (`GRUNTAS_TEST_LOST_SECS`), above a host's refresh.
#[test]
fn alloc_10_a_target_that_drops_mid_task_fails_naming_it() {
    const LOST_SECS: u64 = 20;
    let w = World::new("dropped");
    let (a, b, serve) = allocating(&w);
    let mut mcp = Mcp::start_in(&b, &[("GRUNTAS_TEST_LOST_SECS", &LOST_SECS.to_string())]);
    let (said, err, started) = mcp.call("gruntas_delegate", serde_json::json!({"task": TEN_MINUTE_TASK, "host": "a"}));
    assert!(!err, "{said}");
    let id = started["task_id"].as_str().unwrap().to_string();
    // Mid-task: once A has started it, not while it is still being placed.
    running_on_a(&mut mcp, &started["task_id"]);
    drop(serve);
    let _ = a.command(&["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    // The machine goes, so the task's own process does too (OC07).
    a.kill_tasks();
    let dropped = Instant::now();
    let (said, err, _) = mcp.call("gruntas_collect", serde_json::json!({"task_id": id}));
    assert!(err && said.contains("a went offline mid-task; its work is in a worktree there."), "{said}");
    assert!(dropped.elapsed() < Duration::from_secs(2 * LOST_SECS + 40), "within the offline limit, the grace and a margin: {:?}", dropped.elapsed());
}

/// A machine with no sync for `gruntas server`'s own commands: its command
/// line, its home, and its runtime directory, removed with its daemon by
/// the caller.
fn server_machine(w: &World, name: &str) -> (impl Fn(&[&str]) -> Command, PathBuf, PathBuf) {
    let (repo, env, run) = w.bare(name, "http://127.0.0.1:9/v1", "ws://127.0.0.1:9");
    let home = repo.parent().unwrap().to_path_buf();
    let command = move |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args).env_clear().envs(env.iter().map(|(k, v)| (k, v))).current_dir(&repo).stdin(Stdio::null());
        c
    };
    (command, home, run)
}

/// The exit status and the JSON a command printed: its data, or a failure's
/// envelope on stderr.
fn json_of(c: &mut Command) -> (Option<i32>, serde_json::Value) {
    let out = c.output().unwrap();
    let body = if out.stdout.is_empty() { &out.stderr } else { &out.stdout };
    let v = serde_json::from_slice(body).unwrap_or_else(|e| panic!("{e}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    (out.status.code(), v)
}

/// R-SRV-7, against a live daemon: `server start` on one started on demand
/// drops its idle exit and its mode reads `started`; run again it changes
/// nothing; with nothing running it starts one so. `server stop --if-idle`
/// with a turn running exits 4 naming the session and the client, and
/// stops an idle one. Installed, `start` hands no daemon in use to the
/// service.
#[test]
fn r_srv_7_server_start_keeps_the_daemon_up_and_stop_if_idle_stops_only_an_idle_one() {
    let w = World::new("srv7");
    let (command, home, run) = server_machine(&w, "a");
    let status = || json_of(&mut command(&["server", "status", "--json"])).1["data"].clone();
    // On demand, with the bare machine's five idle seconds.
    let made = command(&["-p", "--daemon", "hello", "--model", "claude/sonnet"]).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let before = status();
    assert_eq!((before["daemon"]["mode"].as_str(), before["daemon"]["idleWindow"].as_u64()), (Some("on_demand"), Some(5_000)), "{before}");
    let pid = before["daemon"]["pid"].as_u64();
    let (code, v) = json_of(&mut command(&["server", "start", "--json"]));
    assert_eq!((code, v["data"]["daemon"]["mode"].as_str(), v["data"]["daemon"]["pid"].as_u64()), (Some(0), Some("started"), pid), "{v}");
    assert!(v["data"]["daemon"]["idleWindow"].is_null(), "{v}");
    // Past its window, still up.
    std::thread::sleep(Duration::from_secs(6));
    assert_eq!(status()["daemon"]["pid"].as_u64(), pid, "it exited idle");
    // Again: nothing changes, and it says so.
    let again = command(&["server", "start", "--format", "human"]).output().unwrap();
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(again.status.success() && said.starts_with("The server already runs"), "{said}{}", String::from_utf8_lossy(&again.stderr));
    assert_eq!((status()["daemon"]["pid"].as_u64(), status()["daemon"]["mode"].as_str()), (pid, Some("started")));

    // A turn that runs until it is interrupted, its client connected.
    let mut turn = command(&["-p", "--daemon", "a long answer", "--model", "claude/sonnet"]).stdout(Stdio::piped()).spawn().unwrap();
    let session = running(&status);
    let (code, v) = json_of(&mut command(&["server", "stop", "--if-idle", "--json"]));
    assert_eq!((code, v["error"]["error"].as_str()), (Some(4), Some("server_in_use")), "{v}");
    assert_eq!((v["error"]["details"]["sessions"].clone(), v["error"]["details"]["clients"].as_u64()), (serde_json::json!([session]), Some(1)), "{v}");
    assert!(v["error"]["fix"].as_str().unwrap().contains(&session), "{v}");
    assert_eq!(status()["daemon"]["pid"].as_u64(), pid, "it was stopped");
    let _ = turn.kill();
    let _ = turn.wait();
    // The turn runs on with nobody following it: a signal ends it.
    killed(&status, pid);

    // Installed, the service takes over from a daemon started on demand,
    // but not from one in use. No service manager on its PATH: none is
    // ever run.
    let mut turn = command(&["-p", "--daemon", "a long answer", "--model", "claude/sonnet"]).stdout(Stdio::piped()).spawn().unwrap();
    let session = running(&status);
    let (on_demand, pid) = (status()["daemon"]["mode"].clone(), status()["daemon"]["pid"].as_u64());
    assert_eq!(on_demand, "on_demand");
    let unit = home.join(".config/systemd/user/gruntas-host.service");
    let agent = home.join("Library/LaunchAgents/com.gruntas.host.plist");
    for f in [&unit, &agent] {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "").unwrap();
    }
    let (code, v) = json_of(command(&["server", "start", "--json"]).env("PATH", &run));
    assert_eq!((code, v["error"]["error"].as_str()), (Some(4), Some("server_in_use")), "{v}");
    let fix = v["error"]["fix"].as_str().unwrap();
    assert!(fix.contains(&session) && fix.contains("not handed to the service"), "{v}");
    assert_eq!(status()["daemon"]["pid"].as_u64(), pid, "it was stopped");
    for f in [&unit, &agent] {
        std::fs::remove_file(f).unwrap();
    }
    let _ = turn.kill();
    let _ = turn.wait();
    killed(&status, pid);

    // Nothing runs: one is started, with no idle exit; idle, it stops.
    let (code, v) = json_of(&mut command(&["server", "start", "--json"]));
    assert_eq!((code, v["data"]["daemon"]["mode"].as_str()), (Some(0), Some("started")), "{v}");
    assert_ne!(v["data"]["daemon"]["pid"].as_u64(), pid);
    let (code, v) = json_of(&mut command(&["server", "stop", "--if-idle", "--json"]));
    assert_eq!((code, v["data"]["stopped"].as_u64().is_some()), (Some(0), true), "{v}");
    assert_eq!(status()["running"], false);
    let _ = std::fs::remove_dir_all(&run);
}

/// The session a turn runs in, once one does.
fn running(status: &dyn Fn() -> serde_json::Value) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(s) = status()["daemon"]["sessions"].as_array().and_then(|s| s.iter().find(|s| s["running"] == true).cloned()) {
            return s["sessionId"].as_str().unwrap().to_string();
        }
        assert!(Instant::now() < deadline, "no turn ran: {}", status());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Daemon `pid` signalled, and waited for until it is gone.
fn killed(status: &dyn Fn() -> serde_json::Value, pid: Option<u64>) {
    let _ = Command::new("kill").arg(pid.unwrap().to_string()).status();
    let deadline = Instant::now() + Duration::from_secs(20);
    while status()["running"] == true {
        assert!(Instant::now() < deadline, "the daemon did not exit");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// R-SRV-7: `server logs` prints host.log's last lines, 200 or `-n N`, and
/// `--follow` prints a line appended after it started.
#[test]
fn r_srv_7_server_logs_prints_the_last_lines_and_follows() {
    let w = World::new("srv7logs");
    let (command, home, run) = server_machine(&w, "a");
    let (code, v) = json_of(&mut command(&["server", "logs", "--json"]));
    assert_eq!((code, v["error"]["error"].as_str()), (Some(2), Some("no_log")), "{v}");
    let log = home.join(".gruntas/host.log");
    let lines: String = (0..250).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&log, &lines).unwrap();
    let out = command(&["server", "logs", "-n", "5"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "line 245\nline 246\nline 247\nline 248\nline 249\n");
    let out = command(&["server", "logs"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 200);
    let (code, v) = json_of(&mut command(&["server", "logs", "-n", "2", "--json"]));
    assert_eq!((code, v["data"]["lines"].clone()), (Some(0), serde_json::json!(["line 248", "line 249"])), "{v}");
    let (code, v) = json_of(&mut command(&["server", "logs", "--follow", "--json"]));
    assert_eq!((code, v["error"]["error"].as_str()), (Some(1), Some("bad_flag")), "{v}");
    let follow = Running::spawn(command(&["server", "logs", "--follow", "-n", "1"]));
    assert_eq!(follow.out.recv_timeout(Duration::from_secs(10)).as_deref(), Ok("line 249"));
    std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"appended later\n").unwrap();
    assert_eq!(follow.out.recv_timeout(Duration::from_secs(10)).as_deref(), Ok("appended later"));
    drop(follow);
    let _ = std::fs::remove_dir_all(&run);
}
