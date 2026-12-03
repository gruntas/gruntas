//! The other side of the key origin's end-to-end test (`web/keys/test/e2e.test.mjs`,
//! `make keys-e2e`): a stand-in registry, one machine already on the
//! person's device list that is also a host, and the real `gruntas devices
//! add` on it. Test infrastructure, never shipped.
//!
//! It speaks JSON lines on stdin and stdout, so the browser test drives it
//! without knowing any of the above:
//!
//!   → (on start)  {"api", "user", "token", "reader", "host"}  (`token` is the browser's key, `reader` the session's)
//!   ← {"cmd":"add"}      `gruntas devices add` starts: {"code", "machine"}
//!   ← {"cmd":"telegram", "answers"}  `gruntas telegram` starts, its questions
//!                        answered by `answers` (`y|y`…): {"code", "session", "machine"}
//!   ← {"cmd":"added"}    waits for either to end: {"ok", "said", "listed": [[name, kind]…], "config"}
//!   ← {"cmd":"remote", "level"}  the host's `remote` setting from now: {"remote"}
//!   ← {"cmd":"heard"}    the commands the host took, as it read them: {"heard": […]}
//!   ← {"cmd":"quit"}
//!
//! The host publishes a presence and a status board, the assistant record
//! that designates it and a notebook with a recommendation, and answers
//! what a browser device sends it as a host does, under its `remote`
//! setting (steer until told, or `gruntas telegram`'s second yes): `ping`;
//! `lists`, with an open decision whose question carries markup, an answer
//! under a rule still to be overridden, a permission prompt and a failed
//! list; `decide` (an Allow held to the approval key pinned in its config);
//! `message` and `interrupt`; `read`, a transcript page; and `ring`, for
//! one nonce (`RING_NONCE`) that names the open decision. The Mini App's
//! test (TG09) drives it.
//!
//! The stand-in registry cannot yet take a browser the way the real one will
//! (the session-held pairing relay is the registry's to build): the browser
//! test relays the pairing itself, as the browser's own key, which is how
//! `gruntas sync join` talks to it too.

use gruntas_client::device_chain::{Chain, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceId, DeviceSigner};
use gruntas_client::host_command::{self, HostAnswer, HostCommand};
use gruntas_client::keystore::Keystore;
use gruntas_client::presence::{self, Announcement};
use gruntas_client::recovery::RecoveryKit;
use gruntas_client::status::{self, Board};
use gruntas_client::user_key::UserKeys;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LAPTOP: &str = "krowk_sk_browser#laptop";
const BROWSER: &str = "krowk_sk_browser#browser";

fn now() -> u64 {
    jiff::Timestamp::now().as_second() as u64
}

fn gruntas(bin: &PathBuf, home: &PathBuf, api: &str, args: &[&str], answers: &str) -> Command {
    let mut c = Command::new(bin);
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_TOKEN", LAPTOP)
        .env("GRUNTAS_DEVICE_NAME", "studio")
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_NO_HOST_SECS", "3")
        .env("GRUNTAS_TEST_ANSWERS", answers)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn entries(api: &str, token: &str) -> Vec<SignedEntry> {
    let list = gruntas_api::Client::new(api, token).device_list_all().unwrap();
    list.entries.iter().map(|e| SignedEntry::from_parts(e2e::unhex(&e.entry).unwrap(), &e2e::unhex(&e.signatures).unwrap()).unwrap()).collect()
}

fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    rx
}

fn main() {
    let bin = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("gruntas");
    assert!(bin.exists(), "build the binary first: cargo build -p gruntas --features harness");
    let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
    let api = format!("{}/v1", registry.url());
    let home = std::env::temp_dir().join(format!("gruntas-browser-world-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".gruntas")).unwrap();
    let home = home.canonicalize().unwrap();

    // The studio, set up as `sync init` sets a device up.
    let store = Keystore::new(&home.join(".gruntas"));
    let device = store.device_key().unwrap();
    let signing = store.signing_key().unwrap();
    let kit = RecoveryKit::generate().device();
    let me = Subject { kind: Kind::Device, name: "studio".into(), os: "Linux".into(), device: device.public(), signing: signing.public() };
    let recovery = Subject { kind: Kind::Recovery, name: "recovery kit".into(), os: String::new(), device: kit.key.public(), signing: kit.signing.public() };
    let (_, batch) = Chain::start(me, &signing, Some((recovery, &kit.signing)), now()).unwrap();
    let post = gruntas_api::sync::ListPost {
        entries: batch.entries.iter().map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes()))).collect(),
        links: vec![],
        wraps: batch.wraps.iter().map(|(d, w)| (d.to_string(), e2e::hex(w))).collect(),
        start_over: false,
    };
    let host: DeviceId = device.id();
    let client = gruntas_api::Client::new(&api, LAPTOP).signed_by(DeviceSigner::new(host, store.signing_key().unwrap()).shared());
    client.init_device_list(&post).unwrap();
    store.save_user_keys(&UserKeys::new(batch.newest.clone(), []).unwrap()).unwrap();
    store.save_device_list(&batch.entries).unwrap();
    let user = gruntas_api::Client::new(&api, BROWSER).verify_key().unwrap().user_id;

    // The assistant record that designates the studio, and its notebook,
    // with Gruntas's recommendation for the open decision.
    {
        use gruntas_client::assistant::{attributed, seal_record, AssistantRecord, Designation, Notebook, StoredRecommendation};
        let keys = store.user_keys().unwrap().unwrap();
        let generation = Chain::verify(&entries(&api, LAPTOP), None).unwrap().generation();
        let on = AssistantRecord {
            epoch: EPOCH,
            designation: Some(Designation { device: host.to_string(), account: "claude:work".into(), harness: None, epoch: EPOCH, previous: None, reach: vec![host.to_string()], lease_start: "2026-11-30T00:00:00Z".into(), brief: "08:30".into() }),
            ..AssistantRecord::default()
        };
        let written = attributed::attribute(None, &AssistantRecord::default(), &on, &user, &host, &signing).unwrap();
        client.put_person_record("assistantV2", &seal_record(&written, &user, 1, &host, &signing, &keys, generation).unwrap(), 1, 0).unwrap();
        let recommendation = StoredRecommendation { machine: host.to_string(), decision: OPEN.into(), option: "b".into(), why: "Adyen already settles the EU accounts.".into(), evidence: vec![] };
        let notebook = Notebook { epoch: EPOCH, recommendations: vec![recommendation], ..Notebook::default() };
        client.put_person_record("notebook", &seal_record(&notebook, &user, 1, &host, &signing, &keys, generation).unwrap(), 1, 0).unwrap();
    }

    // The host: a presence and a board, refreshed, and every command a
    // browser may send answered as a host answers it.
    let world = Arc::new(Mutex::new(Host { remote: gruntas_client::remote::Remote::Steer, heard: Vec::new(), lists: fixture() }));
    let host_api = api.clone();
    let host_world = Arc::clone(&world);
    let host_home = home.clone();
    std::thread::spawn(move || {
        let announcement = Announcement {
            device: host.to_string(),
            name: "studio".into(),
            os: "Linux".into(),
            version: "dev".into(),
            online_since_ms: jiff::Timestamp::now().as_millisecond(),
            instances: vec![],
            directories: vec!["/home/me/storefront".into()],
            sessions: vec![WORKING.into(), STALLED.into()],
            capacity: None,
            repositories: vec![],
            accepting: true,
            steer: None,
            form: Some(presence::Form::Laptop),
            assistant_record: 1,
        };
        let task = |id: &str, state: status::TaskState, said: &str| status::Task {
            id: id.into(),
            status: status::TaskStatus { state, message: Some(status::Message::text(format!("m-{id}"), said)), timestamp: "2026-11-30T06:00:00Z".into() },
            history: vec![],
            metadata: status::TaskMetadata::default(),
        };
        let board = Board {
            device: host.to_string(),
            published_at: "2026-11-30T06:00:00Z".into(),
            sessions: vec![WORKING.into(), STALLED.into()],
            tasks: vec![task(WORKING, status::TaskState::Working, "Wiring the <b>checkout</b> form"), task(STALLED, status::TaskState::InputRequired, "Which staging database should I migrate?")],
            load_history: vec![status::LoadSample { at: "2026-11-30T05:50:00Z".into(), in_use: 1, total: 4, percent: 25 }, status::LoadSample { at: "2026-11-30T06:00:00Z".into(), in_use: 2, total: 4, percent: 50 }],
        };
        loop {
            let chain = Chain::verify(&entries(&host_api, LAPTOP), None).unwrap();
            let keys = store.user_keys().unwrap().unwrap();
            let generation = chain.generation();
            let put = client.put_presence(&presence::seal(&announcement, &keys, generation, &host).unwrap(), 30);
            let _ = client.put_status_board(&status::seal_board(&board, &keys, generation, &host).unwrap());
            for c in put.map(|p| p.commands).unwrap_or_default() {
                let Some(from) = DeviceId::parse(&c.from) else { continue };
                let mut w = host_world.lock().unwrap();
                let answer = match host_command::open_command(&c.sealed, &c.id, &from, &host, &keys, &chain, w.remote) {
                    Err(_) => continue,
                    Ok(Err(refused)) => refused,
                    Ok(Ok(command)) => {
                        w.heard.push(serde_json::to_value(&command).unwrap());
                        let pins = gruntas_client::approval::Pin::read(std::fs::read(host_home.join(".gruntas/config.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).as_ref().and_then(|c| c.get(gruntas_client::approval::PINS_KEY)));
                        w.answer(command, &from, &chain, &pins)
                    }
                };
                let (sealed, record) = host_command::seal_answer_or_record(&answer, &c.id, &host, &from, &keys, generation).unwrap();
                if let Some(record) = record {
                    let _ = client.put_answer_record(&c.id, &record);
                }
                let _ = client.answer_host_command(&c.id, &sealed);
            }
            drop(chain);
            std::thread::sleep(Duration::from_millis(300));
        }
    });

    let out = |v: serde_json::Value| {
        println!("{v}");
        std::io::stdout().flush().unwrap();
    };
    out(serde_json::json!({ "api": api, "user": user, "token": BROWSER, "reader": LAPTOP, "host": host.to_string() }));

    let mut adding: Option<(Child, Receiver<String>)> = None;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let cmd: serde_json::Value = serde_json::from_str(&line).unwrap();
        match cmd["cmd"].as_str() {
            Some(c @ ("add" | "telegram")) => {
                let args: &[&str] = if c == "add" { &["devices", "add"] } else { &["telegram"] };
                let mut a = gruntas(&bin, &home, &api, args, cmd["answers"].as_str().unwrap_or("")).spawn().unwrap();
                let rx = lines(&mut a);
                let deadline = Instant::now() + Duration::from_secs(30);
                let (mut code, mut session) = (None, None);
                while code.is_none() && Instant::now() < deadline {
                    let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
                    if let Some(c) = l.trim().strip_prefix("Code: ") {
                        code = Some(c.split_whitespace().next().unwrap().to_string());
                    }
                    if let Some((_, s)) = l.split_once("?startapp=") {
                        session = Some(s.trim().to_string());
                    }
                }
                out(serde_json::json!({ "code": code, "session": session, "machine": host.to_string() }));
                adding = Some((a, rx));
            }
            Some("remote") => {
                let level = gruntas_client::remote::Remote::parse(cmd["level"].as_str().unwrap_or_default()).unwrap();
                world.lock().unwrap().remote = level;
                out(serde_json::json!({ "remote": level.name() }));
            }
            Some("heard") => out(serde_json::json!({ "heard": world.lock().unwrap().heard })),
            Some("added") => {
                let (mut a, rx) = adding.take().expect("add first");
                let deadline = Instant::now() + Duration::from_secs(60);
                while a.try_wait().unwrap().is_none() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let ok = a.try_wait().unwrap().is_some_and(|s| s.success());
                let _ = a.kill();
                let said = rx.try_iter().collect::<Vec<_>>().join("\n");
                let chain = Chain::verify(&entries(&api, LAPTOP), None).unwrap();
                let listed: Vec<_> = chain.devices().iter().map(|d| serde_json::json!([d.name, format!("{:?}", d.kind).to_lowercase()])).collect();
                let config: serde_json::Value = std::fs::read(home.join(".gruntas/config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                if let Some(level) = config.get("remote").and_then(|r| r.as_str()).and_then(|r| gruntas_client::remote::Remote::parse(r).ok()) {
                    world.lock().unwrap().remote = level;
                }
                out(serde_json::json!({ "ok": ok, "said": said, "listed": listed, "config": config }));
            }
            _ => break,
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// The assistant record's epoch here, which a step-up is approved under.
const EPOCH: u64 = 1;
/// The sessions on the studio's board: one working, one waiting for input.
const WORKING: &str = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";
const STALLED: &str = "1e1e1e1e-1e1e-4e1e-8e1e-1e1e1e1e1e1e";
/// The decisions: one open, one answered under a rule, one permission prompt.
const OPEN: &str = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
const RULED: &str = "6c2d8a0f-3b5e-4f70-9b2c-4d6e8f0a2b3c";
const PROMPT: &str = "7d3e9b1a-4c6f-4a81-8c3d-5e7f9a1b3c4d";
const SECOND: &str = "8e4fa2b3-5d7a-4b92-9d4e-6f8a0b2c4d5e";
const SECOND_PROMPT: &str = "9f50b3c4-6e8b-4ca3-8e5f-7a9b1c3d5e6f";
/// The one nonce the studio rang, for the open decision.
const RING_NONCE: &str = "00112233445566778899aabbccddeeff";

/// What the studio's host holds, as the test drives it.
struct Host {
    remote: gruntas_client::remote::Remote,
    heard: Vec<serde_json::Value>,
    lists: gruntas_client::lists::ListsPage,
}

/// The studio's lists and decisions. The open decision's question and an
/// option carry markup, which the Mini App must show as text.
fn fixture() -> gruntas_client::lists::ListsPage {
    let ago = |minutes: i64| (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(minutes)).to_string();
    let decision = |id: &str, key: &str, question: &str, options: &[&str]| {
        serde_json::json!({
            "id": id, "key": key, "project": "github.com/acme/storefront", "list": "checkout", "question": question,
            "options": options.iter().enumerate().map(|(i, l)| { let id = ["a", "b", "c"][i]; serde_json::json!({ "id": id, "label": l }) }).collect::<Vec<_>>(),
            "openedBy": WORKING, "openedAt": ago(5), "state": "open"
        })
    };
    let mut open = decision(OPEN, "provider", "<img src=x onerror=\"window.pwned=1\">Which payment provider for <b>checkout</b>?", &["Stripe", "Adyen <i>EU</i>"]);
    open["recommendation"] = serde_json::json!({ "option": "a", "why": "Stripe has the SDK we already use." });
    let mut ruled = decision(RULED, "retry", "Retry the flaky payment test?", &["Retry", "Skip"]);
    ruled["kind"] = "retry".into();
    ruled["reversible"] = true.into();
    ruled["state"] = "answered".into();
    ruled["answer"] = serde_json::json!({ "choice": { "option": "a" }, "by": { "user": "u", "device": "00", "kind": "agent", "role": "assistant" }, "at": ago(2) });
    let second = decision(SECOND, "flag", "Name the feature flag?", &["checkout_v2", "new_checkout"]);
    let permission = |id: &str, key: &str, command: &str| {
        let mut p = decision(id, key, "Allow Bash?", &["Allow once", "Deny"]);
        p["kind"] = "permission".into();
        p["permission"] = serde_json::json!({ "tool": "Bash", "input": { "command": command }, "call": key });
        p
    };
    let prompt = permission(PROMPT, "perm-1", "rm -rf node_modules");
    let second_prompt = permission(SECOND_PROMPT, "perm-2", "npm test -- --grep checkout");
    let failed = serde_json::json!({
        "project": "github.com/acme/storefront", "key": "migrate", "title": "Migrate the orders table", "state": "failed",
        "holder": { "session": STALLED, "since": ago(60) }, "counts": { "done": 1, "total": 3, "blocked": 0, "failed": 1 }, "openDecisions": 0, "updatedAt": ago(10)
    });
    let working = serde_json::json!({
        "project": "github.com/acme/storefront", "key": "checkout", "title": "Checkout", "state": "waiting",
        "holder": { "session": WORKING, "since": ago(60) }, "counts": { "done": 2, "total": 5, "blocked": 1, "failed": 0 }, "openDecisions": 1, "updatedAt": ago(5)
    });
    serde_json::from_value(serde_json::json!({ "at": ago(0), "lists": [working, failed], "decisions": [open, second, ruled, prompt, second_prompt] })).unwrap()
}

impl Host {
    /// A command the host took, answered as a host answers it.
    fn answer(&mut self, command: HostCommand, from: &DeviceId, chain: &Chain, pins: &[gruntas_client::approval::Pin]) -> HostAnswer {
        use gruntas_client::lists::{Answer, Answerer, Choice, DecisionState};
        match command {
            HostCommand::Ping { .. } => HostAnswer::Pong { session: None },
            HostCommand::Lists(_) => HostAnswer::Lists(Box::new(self.lists.clone())),
            HostCommand::Decide(d) => {
                let Some(decision) = self.lists.decisions.iter_mut().find(|x| x.id == d.decision) else {
                    return HostAnswer::refused("unknown_decision", "no such decision here");
                };
                if let Some(p) = decision.permission.as_deref()
                    && d.choice == Choice::Option(gruntas_client::permission::ALLOW.into())
                {
                    let Some(approval) = d.approval.as_ref() else { return HostAnswer::refused("not_permitted", "Allow is a step-up") };
                    let input_hash = gruntas_client::permission::input_hash(&decision.opened_by, &p.tool, p.input.as_ref().unwrap()).unwrap();
                    let target = gruntas_client::approval::Target { machine: "studio", remote: self.remote, pins, epoch: EPOCH, chain };
                    if let Err(e) = gruntas_client::approval::accept(&target, from, &gruntas_client::approval::Act::Permission { input_hash }, approval) {
                        return HostAnswer::refused(e.code(), e.to_string());
                    }
                }
                let by = Answerer { user: "u".into(), device: from.to_string(), kind: d.origin.kind.clone(), session: None, via: d.origin.via.clone(), role: None };
                let replaced = decision.answer.as_ref().filter(|a| a.by.role.is_some()).map(|a| a.choice.clone());
                decision.answer = Some(Answer { choice: d.choice.clone(), by, at: jiff::Timestamp::now().to_string(), replaced });
                decision.state = DecisionState::Answered;
                HostAnswer::Decided(Box::new(decision.clone()))
            }
            HostCommand::Message { session, .. } | HostCommand::Interrupt { session, .. } => HostAnswer::Delivered { session },
            HostCommand::Read { session, .. } => HostAnswer::Page(host_command::TranscriptPage { session, text: "[you] Add Adyen behind a flag.\n[agent] Done: <script>alert(1)</script> is escaped in the template.".into(), next: None }),
            HostCommand::Ring(q) if q.nonce == RING_NONCE => HostAnswer::Ring(Box::new(gruntas_client::ring::Rang {
                class: gruntas_client::ring::Class::Decision,
                item: gruntas_client::ring::Item::Decision { decision: OPEN.into(), project: "github.com/acme/storefront".into(), list: "checkout".into() },
                at: jiff::Timestamp::now().to_string(),
            })),
            HostCommand::Ring(_) => HostAnswer::refused("unknown_ring", "this machine rang no such nonce in the last 7 days"),
            _ => HostAnswer::refused("unknown_command", "the studio's stand-in host answers only what a browser sends"),
        }
    }
}
