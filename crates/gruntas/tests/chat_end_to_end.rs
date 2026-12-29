//! TC08 (the chat-first Telegram spec): the chat end to end on the stand-in
//! registry (gruntas-devregistry, which serves the chat's routes as the
//! registry's RC01 and RC02 do). Two of one person's machines, each a home
//! of its own with its own `gruntas host serve`, driven by the real
//! `gruntas` and `gruntas-mcp` binaries:
//!
//! - the desk runs Gruntas, its account the fake `claude` playing a script;
//! - the laptop is where the agents work.
//!
//! The test plays the person in the chat through the stand-in's own routes
//! (`POST /_chat/updates` holds an update for a machine, `GET /_chat` shows
//! what each machine sent): a ring goes out with its buttons, a tap answers
//! its reversible decision, a reply reaches a session and its follow-up
//! comes back, free text gets Gruntas's reply on the designated machine,
//! and a tap at `remote off` is refused in words naming `gruntas remote`.
//! Nothing the person or an agent wrote reaches either machine's logs. Run
//! with `--nocapture` for the step-by-step transcript.

#![cfg(all(feature = "harness", unix))]

#[path = "common/pty.rs"]
mod pty;
#[allow(dead_code)]
#[path = "common/device_list.rs"]
mod device_list;

use device_list::People;
use gruntas_client::chat::{Button, ChatItem, ChatSend};
use gruntas_client::keystore::Keystore;
use gruntas_client::lists::{Choice, DecisionState};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_chat_end_to_end_000000000000000";
const DESK: usize = 0;
const LAPTOP: usize = 1;
const NAMES: [&str; 2] = ["desk", "laptop"];
const KEY: &str = "integration/the-chat";
const WAIT: Duration = Duration::from_secs(90);

struct Home {
    home: PathBuf,
    run: PathBuf,
    serve: Option<Child>,
}

struct World {
    registry: gruntas_devregistry::Running,
    api: String,
    root: PathBuf,
    people: People,
    homes: Vec<Home>,
    repo: PathBuf,
}

impl World {
    fn new() -> World {
        let registry = gruntas_devregistry::start(std::net::TcpListener::bind("127.0.0.1:0").unwrap(), Default::default()).unwrap();
        let api = format!("{}/v1", registry.url());
        let root = std::env::temp_dir().join(format!("gruntas-tc08-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let account = gruntas_client::e2e::AccountKey::generate();
        let mut w = World { registry, api, repo: root.join("laptop/app"), root, people: People::default(), homes: Vec::new() };
        for machine in NAMES {
            let home = w.root.join(machine);
            std::fs::create_dir_all(home.join(".gruntas")).unwrap();
            std::fs::write(home.join(".gruntas/config.json"), "{}").unwrap();
            let ks = Keystore::new(&home.join(".gruntas"));
            ks.recover(gruntas_client::e2e::AccountKey::from_bytes(*account.as_bytes())).unwrap();
            w.people.enlist(&ks, machine);
            let run = PathBuf::from(format!("/tmp/gruntas-tc08-{machine}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&run);
            std::fs::create_dir_all(&run).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
            w.homes.push(Home { home, run, serve: None });
        }
        w.people.publish(&w.api, TOKEN);
        std::fs::create_dir_all(&w.repo).unwrap();
        for args in [&["init", "-q"][..], &["remote", "add", "origin", "https://github.com/acme/app.git"]] {
            assert!(Command::new("git").args(args).current_dir(&w.repo).env("HOME", &w.homes[LAPTOP].home).status().unwrap().success());
        }
        w.script("say Nothing needs you.");
        w
    }

    /// The desk's account, `claude:work`, the fake playing `script`.
    fn script(&self, script: &str) {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../gruntas-harness/tests/fixtures/claude/fake-claude-assistant");
        let config = json!({ "instances": { "claude:work": {
            "kind": "claude-code",
            "binary": fake.display().to_string(),
            "configDir": self.root.join("desk/claude-work").display().to_string(),
            "env": { "FAKE_ASSISTANT_SCRIPT": script, "FAKE_ASSISTANT_LOG": self.root.join("fake.log").display().to_string() },
        } } });
        std::fs::write(self.homes[DESK].home.join(".gruntas/config.json"), config.to_string()).unwrap();
    }

    fn env(&self, i: usize) -> Vec<(String, String)> {
        let h = &self.homes[i];
        vec![
            ("HOME".into(), h.home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), h.run.display().to_string()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            ("GRUNTAS_HOST_IDLE".into(), "0".into()),
            ("GRUNTAS_TEST_POWER".into(), "ac".into()),
            ("GRUNTAS_TEST_CHAT_RUN_SECS".into(), "15".into()),
            ("GRUNTAS_API_URL".into(), self.api.clone()),
            ("GRUNTAS_TOKEN".into(), device_list::key(TOKEN, NAMES[i])),
            ("GRUNTAS_RELAY_URL".into(), "ws://127.0.0.1:9".into()),
            ("GRUNTAS_TAILSCALE_SOCKET".into(), h.run.join("no-tailscaled.sock").display().to_string()),
        ]
    }

    fn command(&self, i: usize, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args).env_clear().envs(self.env(i)).current_dir(&self.homes[i].home);
        c
    }

    fn device(&self, i: usize) -> String {
        self.people.chain().devices()[i].id().to_string()
    }

    fn serve(&mut self, i: usize) {
        let log = std::fs::File::create(self.homes[i].run.join("serve.log")).unwrap();
        let c = self.command(i, &["host", "serve"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log).spawn().unwrap();
        self.homes[i].serve = Some(c);
        let device = self.device(i);
        self.until(&format!("{} announced", NAMES[i]), i, || self.people.client(&self.api, TOKEN, LAPTOP).list_presences().is_ok_and(|p| p.iter().any(|p| p.online && p.device.eq_ignore_ascii_case(&device))));
        // Its rings have looked once: what is asked from now on rings.
        let dir = self.dir(i);
        self.until(&format!("{}'s rings look", NAMES[i]), i, || gruntas_harness::sync::rings::place(&dir).join(gruntas_harness::sync::rings::FILE).exists());
    }

    /// Machine `i`'s daemon stopped.
    fn halt(&mut self, i: usize) {
        let _ = self.command(i, &["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if let Some(mut c) = self.homes[i].serve.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Machine `i`'s daemon stopped and started again.
    fn restart(&mut self, i: usize) {
        self.halt(i);
        let log = self.homes[i].run.join("serve.log");
        let before = std::fs::read_to_string(&log).unwrap_or_default();
        self.serve(i);
        // Its first life's log kept, for the check that nothing written is in it.
        let _ = std::fs::write(self.homes[i].run.join("serve-0.log"), before);
    }

    fn until(&self, what: &str, i: usize, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}: never\n{}\n{:#}", self.logs(i), self.chat());
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn logs(&self, i: usize) -> String {
        let mut out = std::fs::read_to_string(self.homes[i].run.join("serve-0.log")).unwrap_or_default();
        out += &std::fs::read_to_string(self.homes[i].run.join("serve.log")).unwrap_or_default();
        out += &std::fs::read_to_string(self.homes[i].home.join(".gruntas/host.log")).unwrap_or_default();
        out
    }

    fn dir(&self, i: usize) -> PathBuf {
        let env: std::collections::HashMap<String, String> = self.env(i).into_iter().collect();
        gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap()
    }

    /// A stand-in-only call on the registry: its status line and JSON body.
    fn stand_in(&self, method: &str, path: &str, body: &str) -> (String, Value) {
        use std::io::{Read, Write};
        let mut conn = std::net::TcpStream::connect(self.registry.addr()).unwrap();
        write!(conn, "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        let (head, rest) = answer.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_string(), serde_json::from_str(rest).unwrap_or(Value::Null))
    }

    fn chat(&self) -> Value {
        self.stand_in("GET", "/_chat", "").1
    }

    /// What machine `i` sent the chat, in order.
    fn sent(&self, i: usize) -> Vec<ChatSend> {
        let device = self.device(i);
        self.chat()["sends"].as_array().unwrap().iter().filter(|s| s["device"].as_str().unwrap().eq_ignore_ascii_case(&device)).map(|s| serde_json::from_value(s["send"].clone()).unwrap()).collect()
    }

    /// The person does `input` in the chat, for machine `i`, as update `n`.
    fn person(&self, i: usize, n: u8, input: Value) {
        let update = json!({ "id": format!("0190f3c2-0000-7000-8000-0000000008{n:02x}"), "at": jiff::Timestamp::now().to_string(), "input": input });
        let (status, _) = self.stand_in("POST", "/_chat/updates", &json!({ "device": self.device(i), "update": update }).to_string());
        assert!(status.contains("204"), "{status}");
        eprintln!("[person → {}] {input}\n", NAMES[i]);
    }

    /// The first message machine `i` sent that `f` picks, once it has.
    fn message(&self, i: usize, what: &str, f: impl Fn(&ChatSend) -> bool) -> ChatSend {
        let mut found = None;
        self.until(what, i, || {
            found = self.sent(i).into_iter().find(|s| f(s));
            found.is_some()
        });
        let m = found.unwrap();
        eprintln!("[{} → chat] {}\n", NAMES[i], serde_json::to_string(&m).unwrap());
        m
    }

    fn terminal(&self, i: usize, args: &[&str], asked: &str, answer: &str) -> (String, bool) {
        let mut t = pty::Pty::spawn(self.command(i, args), 160, 50);
        if !asked.is_empty() {
            assert!(t.wait_for(asked, WAIT).is_some(), "{args:?} never asked {asked:?}: {:?}", t.text());
            t.write(format!("{answer}\r").as_bytes());
        }
        let status = t.wait(WAIT).unwrap_or_else(|| panic!("{args:?} did not end: {:?}", t.text()));
        (t.text(), status.success())
    }

    /// A Claude Code session on the laptop, started or ended in the
    /// project's checkout through the plugin's hook, attended when `attended`.
    fn session(&self, session: &str, start: bool, attended: bool) {
        use std::io::Write;
        let event = if start { "SessionStart" } else { "SessionEnd" };
        let payload = json!({ "session_id": session, "cwd": self.repo.display().to_string(), "hook_event_name": event, "source": "startup", "reason": "exit" });
        let mut c = self.command(LAPTOP, &["hook", "claude", event]);
        if attended {
            c.env(gruntas_harness::hook::ATTENDED_PID, std::process::id().to_string());
        }
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
        assert!(child.wait().unwrap().success(), "{event} {session}");
        let dir = self.dir(LAPTOP);
        self.until(&format!("{session} {event}"), LAPTOP, || gruntas_harness::daemon::registry::Registry::load(&dir).get(session).is_some() == start);
    }

    /// `gruntas-mcp` on the laptop, as its live session runs it.
    fn tool(&self, tool: &str, args: Value) -> Value {
        use std::io::Write;
        let lines = [
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#.to_string(),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } }).to_string(),
        ];
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas-mcp"));
        c.env_clear().envs(self.env(LAPTOP)).current_dir(&self.repo);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(format!("{}\n", lines.join("\n")).as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let answers: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(answers.len(), 2, "{tool}: {answers:?} {}", String::from_utf8_lossy(&out.stderr));
        let r = answers[1]["result"].clone();
        assert_eq!(r["isError"], false, "{tool}: {r}");
        r["structuredContent"].clone()
    }

    /// The live session asks a reversible decision on the list: its id.
    fn ask(&self, key: &str, question: &str) -> String {
        self.tool("gruntas_list", json!({ "key": KEY, "title": "The chat" }));
        let asked = self.tool("gruntas_ask", json!({ "list": KEY, "key": key, "question": question, "options": ["Merge", "Wait"], "reversible": true }));
        let id = asked["decision"]["id"].as_str().unwrap().to_string();
        eprintln!("[laptop] an agent asks {question:?}: decision {id}\n");
        id
    }

    fn decision(&self, id: &str) -> gruntas_client::lists::Decision {
        gruntas_harness::daemon::lists::Store::load(&self.dir(LAPTOP), jiff::Timestamp::now()).unwrap().decision(id).unwrap().clone()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for i in 0..self.homes.len() {
            let _ = self.command(i, &["host", "stop", "--force"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            if let Some(mut c) = self.homes[i].serve.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = std::fs::remove_dir_all(&self.homes[i].run);
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The gruntas plugin's mod in a Claude Code session, as this test stands
/// in for it: it reads the session's inbox and acks each steer delivered.
struct Mod {
    steers: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Mod {
    fn reading(daemon: PathBuf, session: &str) -> Mod {
        use std::io::Write;
        let (steers, stop) = (std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new())), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let inbox = gruntas_harness::sync::god::inbox::path(&daemon, session);
        let acks = gruntas_harness::sync::god::inbox::acks_path(&daemon, session);
        let (kept, stopped) = (steers.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                for line in std::fs::read_to_string(&inbox).unwrap_or_default().lines() {
                    let Ok(steer) = serde_json::from_str::<Value>(line) else { continue };
                    let mut kept = kept.lock().unwrap();
                    if steer["type"] == "notice" || kept.iter().any(|k| k["id"] == steer["id"]) {
                        continue;
                    }
                    let ack = json!({ "id": steer["id"], "outcome": "delivered" });
                    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&acks).unwrap();
                    writeln!(f, "{ack}").unwrap();
                    kept.push(steer);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        Mod { steers, stop }
    }
}

impl Drop for Mod {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn presses(buttons: &[Button]) -> Vec<String> {
    buttons.iter().filter_map(|b| if let Button::Press { reference, .. } = b { Some(reference.clone()) } else { None }).collect()
}

fn is_item(item: &Option<ChatItem>, decision: &str) -> bool {
    matches!(item, Some(ChatItem::Decision { decision: d }) if d == decision)
}

/// Steps 8b and 8c. `d2` is the decision whose tap was refused, `refusals`
/// how many times that was said.
fn outlives_a_reboot(w: &mut World, d2: &str, refusals: impl Fn(&World) -> usize) {
    eprintln!("== 8b. an older gruntas's state is moved to the home as the daemon starts, the turn it was cut short in taken up, and what came of it said once");
    // Its harness's session is not on this machine, so it cannot go on.
    let held = gruntas_client::direction::HeldSession { session: "01a0ec7b-0000-7000-8000-0000000008d1".into(), worktree: w.repo.display().to_string(), profile: gruntas_client::direction::Profile::Safe, ..gruntas_client::direction::fake::held_session() };
    let (run, lasting) = (w.dir(LAPTOP).join("held.json"), w.homes[LAPTOP].home.join(".gruntas/daemon"));
    w.halt(LAPTOP);
    std::fs::write(&run, json!([held]).to_string()).unwrap();
    w.serve(LAPTOP);
    let gave_up = |w: &World| w.sent(LAPTOP).iter().filter(|s| matches!(s, ChatSend::Message { text, .. } if text.starts_with("✗ Failed · Fix the login test · gruntas"))).count();
    w.until("why it could not go on", LAPTOP, || gave_up(w) == 1);
    let ChatSend::Message { buttons, .. } = w.message(LAPTOP, "a way to try again", |s| matches!(s, ChatSend::Message { text, .. } if text.starts_with("✗ Failed"))) else { unreachable!() };
    assert_eq!(presses(&buttons), ["dir:again"]);
    assert!(!run.exists() && lasting.join("held.json").exists());

    eprintln!("== 8c. a reboot, which empties the runtime directory: nothing is said again, and no update taken twice");
    w.halt(LAPTOP);
    std::fs::remove_dir_all(run.parent().unwrap()).unwrap();
    w.serve(LAPTOP);
    w.person(LAPTOP, 4, json!({ "kind": "button", "to": 505, "reference": "option:b", "item": { "what": "decision", "decision": d2 } }));
    w.until("every update acknowledged", LAPTOP, || w.chat()["held"].as_array().unwrap().is_empty());
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!((refusals(w), gave_up(w)), (1, 1));
    assert!(run.parent().unwrap().join("host.sock").exists() && !lasting.join("host.sock").exists());
}

#[test]
fn tc08_the_chat_end_to_end_on_the_registry() {
    let mut w = World::new();
    w.serve(DESK);
    w.serve(LAPTOP);

    eprintln!("== 1. Gruntas on the desk: the desk tells the registry it runs Gruntas (D17)");
    let (said, ok) = w.terminal(LAPTOP, &["assistant", "on", "--host", "desk", "--account", "claude:work"], "Turn the assistant on? [y/N]", "y");
    assert!(ok, "{said}");
    let desk = w.device(DESK);
    w.until("the desk's flag", DESK, || w.chat()["flags"].as_array().unwrap().iter().any(|f| f["device"].as_str().unwrap().eq_ignore_ascii_case(&desk) && f["flag"]["runs"] == true));

    eprintln!("== 2. a ring goes out with its buttons");
    let worker = "01a0ec7b-0000-7000-8000-0000000008c1";
    w.session(worker, true, true);
    let mod_ = Mod::reading(w.dir(LAPTOP), worker);
    let d1 = w.ask("merge-order", "Merge the checkout branch first?");
    let ring = w.message(LAPTOP, "the decision's ring", |s| matches!(s, ChatSend::Message { item, .. } if is_item(item, &d1)));
    let ChatSend::Message { id: ring_id, label, text, buttons, ring: class, .. } = ring else { unreachable!() };
    assert_eq!(label.unwrap().line(), "laptop · app · Decision");
    assert_eq!(text, "**Merge the checkout branch first?**");
    assert_eq!(presses(&buttons), ["option:a", "option:b"]);
    assert!(class.is_some(), "a ring, held to the person's ring preferences");

    eprintln!("== 3. a tap answers the reversible decision, and the ring shows the answer");
    w.person(LAPTOP, 1, json!({ "kind": "button", "to": 501, "reference": "option:a", "item": { "what": "decision", "decision": d1 } }));
    w.until("the tap answers", LAPTOP, || w.decision(&d1).state == DecisionState::Answered);
    let answer = w.decision(&d1).answer.unwrap();
    assert_eq!((answer.choice, answer.by.via.as_deref()), (Choice::Option("a".into()), Some("telegram")));
    w.message(LAPTOP, "the ring's edit", |s| matches!(s, ChatSend::Edit { of, text, buttons, .. } if *of == ring_id && text == "Answered: Merge." && buttons.is_empty()));

    eprintln!("== 4. a reply reaches the session, and its follow-up comes back");
    w.person(LAPTOP, 2, json!({ "kind": "reply", "message": 502, "to": 503, "text": "use Stripe for the checkout", "item": { "what": "session", "session": worker } }));
    w.until("the session has the person's message", LAPTOP, || mod_.steers.lock().unwrap().iter().any(|s| s["text"].as_str().is_some_and(|t| t.contains("use Stripe for the checkout"))));
    let steer = mod_.steers.lock().unwrap().iter().find(|s| s["type"] == "message").cloned().unwrap();
    assert_eq!(steer["origin"]["via"], "telegram", "{steer}");
    let d2 = w.ask("provider", "Stripe or Adyen for refunds?");
    let follow = w.message(LAPTOP, "the follow-up", |s| matches!(s, ChatSend::Message { item, .. } if is_item(item, &d2)));
    let ChatSend::Message { label, text, buttons, ring: class, .. } = follow else { unreachable!() };
    assert_eq!((label.unwrap().kind.as_str(), text.as_str()), ("Asks", "Stripe or Adyen for refunds?"));
    assert_eq!(presses(&buttons), ["option:a", "option:b"]);
    assert!(class.is_none(), "a follow-up answers the person: never a ring");

    eprintln!("== 5. free text gets Gruntas's reply on the designated machine");
    w.script("say Nothing is stuck: one decision waits on the laptop.");
    w.person(DESK, 3, json!({ "kind": "text", "message": 504, "text": "what's stuck?" }));
    let reply = w.message(DESK, "Gruntas's reply", |s| matches!(s, ChatSend::Message { label: Some(l), .. } if l.kind == "Gruntas"));
    let ChatSend::Message { text, .. } = reply else { unreachable!() };
    assert_eq!(text, "Nothing is stuck: one decision waits on the laptop.");
    assert!(w.sent(DESK).iter().any(|s| matches!(s, ChatSend::Typing)), "typing… while it ran");

    eprintln!("== 5b. a run that works on holds up nothing, and one out of time says so in one line (OC03)");
    w.script("sleep 120\nsay Too late.");
    w.person(DESK, 6, json!({ "kind": "text", "message": 507, "text": "why did the release slip?" }));
    let log = w.root.join("fake.log");
    w.until("its run works", DESK, || std::fs::read_to_string(&log).unwrap_or_default().contains("sleeper"));
    w.person(DESK, 7, json!({ "kind": "text", "message": 508, "text": "how is it going?" }));
    let words = |s: &ChatSend| if let ChatSend::Message { text, .. } = s { text.clone() } else { String::new() };
    let late = w.message(DESK, "out of time", |s| words(s).contains("ran out of time"));
    assert_eq!(words(&late), "Gruntas ran out of time on that and stopped after 15 seconds. Anything it already did stays done");
    let sent: Vec<String> = w.sent(DESK).iter().map(words).collect();
    let at = |t: &str| sent.iter().position(|s| s.contains(t)).unwrap_or_else(|| panic!("{t}: {sent:?}"));
    assert!(at("Nothing you asked for here is in progress") < at("ran out of time"), "answered while the run worked: {sent:?}");
    assert!(!sent.iter().any(|s| s.contains("Too late")));

    eprintln!("== 6. the registry down: nothing the person wrote is lost, and it arrives once it is back");
    let said = |m: &Mod, words: &str| m.steers.lock().unwrap().iter().filter(|s| s["text"].as_str().is_some_and(|t| t.contains(words))).count();
    w.stand_in("PUT", "/_chat/outage", r#"{"down":true}"#);
    w.person(LAPTOP, 5, json!({ "kind": "reply", "message": 506, "to": 503, "text": "and keep the old keys", "item": { "what": "session", "session": worker } }));
    std::thread::sleep(Duration::from_secs(8));
    assert_eq!(said(&mod_, "keep the old keys"), 0, "the registry is down");
    w.stand_in("PUT", "/_chat/outage", r#"{"down":false}"#);
    w.until("the message once the registry is back", LAPTOP, || said(&mod_, "keep the old keys") == 1);

    eprintln!("== 7. at remote off, a tap is refused in words naming gruntas remote");
    let (said, ok) = w.terminal(LAPTOP, &["remote", "off"], "Set remote to off? [y/N]", "y");
    assert!(ok, "{said}");
    w.person(LAPTOP, 4, json!({ "kind": "button", "to": 505, "reference": "option:b", "item": { "what": "decision", "decision": d2 } }));
    let refusal = w.message(LAPTOP, "the refusal", |s| matches!(s, ChatSend::Message { text, .. } if text.contains("gruntas remote")));
    let ChatSend::Message { text, .. } = refusal else { unreachable!() };
    assert_eq!(text, "laptop doesn't take this from your phone. On laptop, run gruntas remote answer.");
    assert_eq!(w.decision(&d2).state, DecisionState::Open, "nothing answered");

    eprintln!("== 8. a restart: an update taken before, delivered again, is acknowledged and not taken twice");
    let refusals = |w: &World| w.sent(LAPTOP).iter().filter(|s| matches!(s, ChatSend::Message { text, .. } if text.contains("gruntas remote"))).count();
    assert_eq!(refusals(&w), 1);
    w.restart(LAPTOP);
    w.person(LAPTOP, 4, json!({ "kind": "button", "to": 505, "reference": "option:b", "item": { "what": "decision", "decision": d2 } }));
    w.until("every update acknowledged", LAPTOP, || w.chat()["held"].as_array().unwrap().is_empty());
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(refusals(&w), 1, "the tap was taken once");

    outlives_a_reboot(&mut w, &d2, refusals);

    eprintln!("== 9. nothing written in the chat is in a log");
    for i in [DESK, LAPTOP] {
        let logs = w.logs(i);
        for written in ["use Stripe for the checkout", "what's stuck?", "Nothing is stuck", "why did the release slip?", "how is it going?", "Merge the checkout branch first?", "Stripe or Adyen"] {
            assert!(!logs.contains(written), "{written:?} in {}'s logs:\n{logs}", NAMES[i]);
        }
    }
    w.session(worker, false, true);
}
