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
//!   ← {"cmd":"quit"}
//!
//! The host publishes a presence and a status board, and answers every
//! `ping` it is sent, as a host does (the browser's, here).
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

    // The host: a presence and a board, refreshed, and every ping answered.
    let host_api = api.clone();
    std::thread::spawn(move || {
        let announcement = Announcement {
            device: host.to_string(),
            name: "studio".into(),
            os: "Linux".into(),
            version: "dev".into(),
            online_since_ms: jiff::Timestamp::now().as_millisecond(),
            instances: vec![],
            directories: vec!["/home/me/storefront".into()],
            sessions: vec!["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".into()],
            capacity: None,
            repositories: vec![],
            accepting: true,
            steer: None,
            form: Some(presence::Form::Laptop),
            assistant_record: 0,
        };
        let board = Board { device: host.to_string(), published_at: "2026-11-30T06:00:00Z".into(), sessions: vec!["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".into()], tasks: vec![], load_history: vec![status::LoadSample { at: "2026-11-30T05:50:00Z".into(), in_use: 1, total: 4, percent: 25 }, status::LoadSample { at: "2026-11-30T06:00:00Z".into(), in_use: 2, total: 4, percent: 50 }] };
        loop {
            let chain = Chain::verify(&entries(&host_api, LAPTOP), None).unwrap();
            let keys = store.user_keys().unwrap().unwrap();
            let generation = chain.generation();
            let put = client.put_presence(&presence::seal(&announcement, &keys, generation, &host).unwrap(), 30);
            let _ = client.put_status_board(&status::seal_board(&board, &keys, generation, &host).unwrap());
            for c in put.map(|p| p.commands).unwrap_or_default() {
                let Some(from) = DeviceId::parse(&c.from) else { continue };
                if let Ok(Ok(HostCommand::Ping { .. })) = host_command::open_command(&c.sealed, &c.id, &from, &host, &keys, &chain, gruntas_client::remote::Remote::Steer) {
                    let answer = host_command::seal_answer(&HostAnswer::Pong { session: None }, &c.id, &host, &from, &keys, generation).unwrap();
                    let _ = client.answer_host_command(&c.id, &answer);
                }
            }
            std::thread::sleep(Duration::from_millis(500));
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
                out(serde_json::json!({ "ok": ok, "said": said, "listed": listed, "config": config }));
            }
            _ => break,
        }
    }
    let _ = std::fs::remove_dir_all(&home);
}
