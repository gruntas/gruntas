//! The other side of the key origin's end-to-end test (`web/keys/test/e2e.test.mjs`,
//! `make keys-e2e`): a stand-in registry, one machine already on the
//! person's device list that is also a host, and the real `gruntas devices
//! add` on it. Test infrastructure, never shipped.
//!
//! It speaks JSON lines on stdin and stdout, so the browser test drives it
//! without knowing any of the above:
//!
//!   → (on start)  {"api", "user", "token", "reader", "host"}  (`token` is the browser's key, `reader` the session's)
//!   ← {"cmd":"add", "answers"}  `gruntas devices add` starts, its yes to the
//!                        new client given by `answers` (`y`, as the person
//!                        types it; none is a no): {"code", "machine"}
//!   ← {"cmd":"telegram", "answers"}  `gruntas telegram` starts, its questions
//!                        answered by `answers` (`y|y|y`…): {"code", "session", "machine"}
//!   ← {"cmd":"added"}    waits for either to end: {"ok", "said", "listed": [[name, kind]…], "config"}
//!   ← {"cmd":"remote", "level"}  the host's `remote` setting from now: {"remote"}
//!   ← {"cmd":"heard"}    the commands the host took, as it read them: {"heard": […]}
//!   ← {"cmd":"assistant"} what the designated machine follows now (below)
//!   ← {"cmd":"pin", "name"}  pins the approval key the browser device `name`
//!                        published in the person's `approvalKeys` record, as
//!                        `gruntas remote full` lists and pins it (the desktop
//!                        inbox, TG10, and the Mini App after pairing, TG08):
//!                        {"pins", "fingerprint"} (none until it is there)
//!   ← {"cmd":"lock"}     lock mode on at the studio, as it keeps it
//!                        (`add_link::Kept`), so the next `devices add`
//!                        tells the browser it pairs: {"locked"}
//!   ← {"cmd":"rotate"}   a spare machine added and removed by the studio,
//!                        rotating the user key, which the studio takes up:
//!                        {"generation"}
//!   ← {"cmd":"first"}    a first-ever machine (the onboarding-link spec, D12):
//!                        a fresh home's plain `gruntas setup`, on a
//!                        terminal, prints its add link: {"link"}
//!   ← {"cmd":"first-done"}  waits for that setup to end: {"ok", "said",
//!                        "listed": [[name, kind]…], "config"} of its home
//!   ← {"cmd":"quit"}
//!
//! The host publishes a presence and a status board, and answers what a
//! browser device sends it as a host does, under the `remote` setting in
//! its config (steer until told, or `gruntas telegram`'s last yes): `ping`;
//! `lists`, with an open decision whose question carries markup, an answer
//! under a rule still to be overridden, a permission prompt and a failed
//! list; `decide` (an Allow held to the approval key pinned in its config);
//! `message` and `interrupt`; `read`, a transcript page; and `ring`, for
//! the nonces below: the open decision, the two permission prompts, a plan,
//! a rule proposal, and an older machine's ring, whose answer names
//! no `remote` level. `ping` and `ring` answer the host's level. The Mini
//! App's tests (TG09, TC07) drive it.
//!
//! It is the assistant's designated machine too (the Telegram spec, D9,
//! TG11), standing in for the daemon and its runs: it writes the
//! attributed assistant record designating itself and a notebook holding a
//! cap pause, a rule proposal and a brief; it answers `assistantRequest`
//! (a plan of one step for a request, the brief for one that asks for it),
//! `ledger` and `lower`; and it follows the record as a machine does, under
//! the approval keys it pinned (`attributed::follow`), carrying out each
//! plan approved there whose steps hash as the notebook's. `assistant`
//! answers what that following counts: {"on", "epoch", "rules", "lapses",
//! "resumedAt", "focus", "briefAt", "wrapAt", "carried", "remote"}.
//!
//! The notebook holds Gruntas's recommendation for the open decision too.
//!
//! The stand-in registry cannot yet take a browser the way the real one will
//! (the session-held pairing relay is the registry's to build): the browser
//! test relays the pairing itself, as the browser's own key, which is how
//! `gruntas sync join` talks to it too.

#[path = "../tests/common/plugins.rs"]
mod plugins;
#[path = "../tests/common/pty.rs"]
mod pty;

use gruntas_client::approval::{PINS_KEY, Pin};
use gruntas_client::assistant::attributed::{self, Floors};
use gruntas_client::assistant::{
    self as assistant, AssistantRecord, Brief, Designation, LedgerEntry, Notebook, OpenRecord,
    Pause, PauseReason, Plan, RecordKind, RecordStore, RuleProposal, Step, StoredRecommendation,
};
use gruntas_client::device_chain::{Chain, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceId, DeviceSigner};
use gruntas_client::host_command::{self, AssistantReply, HostAnswer, HostCommand, LedgerPage};
use gruntas_client::keystore::Keystore;
use gruntas_client::presence::{self, Announcement};
use gruntas_client::recovery::RecoveryKit;
use gruntas_client::remote::Remote;
use gruntas_client::status::{self, Board};
use gruntas_client::user_key::UserKeys;
use gruntas_harness::sync::records::Registry;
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

/// A fresh machine's plain `gruntas setup` in `root`: no account, the
/// server declined (so setup at a terminal asks nothing), a signed-in fake
/// `claude` and the current plugin, over ssh (no browser to open), as
/// crates/gruntas/tests/new_machine_join.rs runs it.
fn first_setup(bin: &PathBuf, root: &std::path::Path, api: &str) -> Command {
    let _ = std::fs::remove_dir_all(root);
    let home = root.join("home");
    for d in [
        home.join(".gruntas"),
        root.join("bin"),
        home.join(".claude"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(
        home.join(".gruntas/config.json"),
        "{\"server\": {\"declined\": true}}\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../gruntas-harness/tests/fixtures/claude/fake-claude"),
        root.join("bin/claude"),
    )
    .unwrap();
    std::fs::write(home.join(".claude/fake-login"), "").unwrap();
    plugins::install_current(&home);
    let mut c = Command::new(bin);
    c.args(["setup"])
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .env("HOME", &home)
        .env("TERM", "xterm-256color")
        .env("NO_COLOR", "1")
        .env("SSH_CONNECTION", "x 1 y 2")
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_DEVICE_NAME", "studio-first")
        .env("GRUNTAS_TAILSCALE_SOCKET", root.join("no-tailscale.sock"))
        .env("GRUNTAS_TEST_ADD_LINK_POLL_MS", "100")
        .env("GRUNTAS_TEST_ROOT", "0")
        .env("GRUNTAS_TEST_CONTAINER", "0")
        .current_dir(root);
    c
}

fn entries(api: &str, token: &str) -> Vec<SignedEntry> {
    let list = gruntas_api::Client::new(api, token)
        .device_list_all()
        .unwrap();
    list.entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(
                e2e::unhex(&e.entry).unwrap(),
                &e2e::unhex(&e.signatures).unwrap(),
            )
            .unwrap()
        })
        .collect()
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
    let bin = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("gruntas");
    assert!(
        bin.exists(),
        "build the binary first: cargo build -p gruntas --features harness"
    );
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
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
    let me = Subject {
        kind: Kind::Device,
        name: "studio".into(),
        os: "Linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let recovery = Subject {
        kind: Kind::Recovery,
        name: "recovery kit".into(),
        os: String::new(),
        device: kit.key.public(),
        signing: kit.signing.public(),
    };
    let (_, batch) = Chain::start(me, &signing, Some((recovery, &kit.signing)), now()).unwrap();
    let post = gruntas_api::sync::ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: vec![],
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    };
    let host: DeviceId = device.id();
    let client = gruntas_api::Client::new(&api, LAPTOP)
        .signed_by(DeviceSigner::new(host, store.signing_key().unwrap()).shared());
    client.init_device_list(&post).unwrap();
    store
        .save_user_keys(&UserKeys::new(batch.newest.clone(), []).unwrap())
        .unwrap();
    store.save_device_list(&batch.entries).unwrap();
    let user = gruntas_api::Client::new(&api, BROWSER)
        .verify_key()
        .unwrap()
        .user_id;

    // The assistant record that designates the studio, and its notebook,
    // with Gruntas's recommendation for the open decision.
    let config = home.join(".gruntas/config.json");
    let mut designated = Designated::start(&api, &home.join(".gruntas"), &user, host);
    let follows = Arc::new(Mutex::new(serde_json::json!({})));
    let following = Arc::clone(&follows);

    // The host: a presence and a board, refreshed, and every command a
    // browser may send answered as a host answers it.
    let world = Arc::new(Mutex::new(Host {
        heard: Vec::new(),
        lists: fixture(),
    }));
    // Held by the host for each round, and by a rotation while the list
    // and the studio's keys disagree.
    let pause = Arc::new(Mutex::new(()));
    let host_pause = Arc::clone(&pause);
    let host_api = api.clone();
    let host_world = Arc::clone(&world);
    let host_config = config.clone();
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
            not_accepting_reason: None,
            steer: None,
            form: Some(presence::Form::Laptop),
            capabilities: Vec::new(),
            assistant_record: 1,
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        };
        let task = |id: &str, state: status::TaskState, said: &str| status::Task {
            id: id.into(),
            status: status::TaskStatus {
                state,
                message: Some(status::Message::text(format!("m-{id}"), said)),
                timestamp: "2026-11-30T06:00:00Z".into(),
            },
            history: vec![],
            metadata: status::TaskMetadata::default(),
        };
        let board = Board {
            device: host.to_string(),
            published_at: "2026-11-30T06:00:00Z".into(),
            sessions: vec![WORKING.into(), STALLED.into()],
            tasks: vec![
                task(
                    WORKING,
                    status::TaskState::Working,
                    "Wiring the <b>checkout</b> form",
                ),
                task(
                    STALLED,
                    status::TaskState::InputRequired,
                    "Which staging database should I migrate?",
                ),
            ],
            load_history: vec![
                status::LoadSample {
                    at: "2026-11-30T05:50:00Z".into(),
                    in_use: 1,
                    total: 4,
                    percent: 25,
                },
                status::LoadSample {
                    at: "2026-11-30T06:00:00Z".into(),
                    in_use: 2,
                    total: 4,
                    percent: 50,
                },
            ],
        };
        loop {
            let round = host_pause.lock().unwrap();
            let chain = Chain::verify(&entries(&host_api, LAPTOP), None).unwrap();
            let keys = store.user_keys().unwrap().unwrap();
            let generation = chain.generation();
            let put = client.put_presence(
                &presence::seal(&announcement, &keys, generation, &host).unwrap(),
                30,
            );
            let _ = client
                .put_status_board(&status::seal_board(&board, &keys, generation, &host).unwrap());
            let raw: serde_json::Map<String, serde_json::Value> = std::fs::read(&host_config)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let remote = raw
                .get("remote")
                .and_then(|r| r.as_str())
                .and_then(|r| Remote::parse(r).ok())
                .unwrap_or(Remote::Steer);
            let pins = Pin::read(raw.get(PINS_KEY));
            for c in put.map(|p| p.commands).unwrap_or_default() {
                let Some(from) = DeviceId::parse(&c.from) else {
                    continue;
                };
                let mut w = host_world.lock().unwrap();
                let answer = match host_command::open_command(
                    &c.sealed, &c.id, &from, &host, &keys, &chain, remote,
                ) {
                    Err(_) => continue,
                    Ok(Err(refused)) => refused,
                    Ok(Ok(command)) => {
                        w.heard.push(serde_json::to_value(&command).unwrap());
                        match command {
                            HostCommand::AssistantRequest(_)
                            | HostCommand::Ledger(_)
                            | HostCommand::Lower { .. } => {
                                designated.answer(command, &host_config, &keys, &chain)
                            }
                            command => w.answer(command, &from, &chain, &pins, remote),
                        }
                    }
                };
                let (sealed, record) = host_command::seal_answer_or_record(
                    &answer, &c.id, &host, &from, &keys, generation,
                )
                .unwrap();
                if let Some(record) = record {
                    let _ = client.put_answer_record(&c.id, &record);
                }
                let _ = client.answer_host_command(&c.id, &sealed);
            }
            *following.lock().unwrap() = designated.follow(&keys, &chain, &pins, remote);
            drop(chain);
            drop(round);
            std::thread::sleep(Duration::from_millis(300));
        }
    });

    let out = |v: serde_json::Value| {
        println!("{v}");
        std::io::stdout().flush().unwrap();
    };
    out(
        serde_json::json!({ "api": api, "user": user, "token": BROWSER, "reader": LAPTOP, "host": host.to_string() }),
    );

    let mut adding: Option<(Child, Receiver<String>)> = None;
    let mut first: Option<(pty::Pty, PathBuf)> = None;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let cmd: serde_json::Value = serde_json::from_str(&line).unwrap();
        match cmd["cmd"].as_str() {
            Some(c @ ("add" | "telegram")) => {
                let args: &[&str] = if c == "add" {
                    &["devices", "add"]
                } else {
                    &["telegram"]
                };
                let mut a = gruntas(
                    &bin,
                    &home,
                    &api,
                    args,
                    cmd["answers"].as_str().unwrap_or(""),
                )
                .spawn()
                .unwrap();
                let rx = lines(&mut a);
                let deadline = Instant::now() + Duration::from_secs(30);
                let (mut code, mut session) = (None, None);
                while code.is_none() && Instant::now() < deadline {
                    let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) else {
                        continue;
                    };
                    if let Some(c) = l.trim().strip_prefix("Code: ") {
                        code = Some(c.split_whitespace().next().unwrap().to_string());
                    }
                    if let Some((_, s)) = l.split_once("?startapp=") {
                        session = Some(s.trim().to_string());
                    }
                }
                out(
                    serde_json::json!({ "code": code, "session": session, "machine": host.to_string() }),
                );
                adding = Some((a, rx));
            }
            Some("remote") => {
                let level = Remote::parse(cmd["level"].as_str().unwrap_or_default()).unwrap();
                let mut raw: serde_json::Map<String, serde_json::Value> = std::fs::read(&config)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                raw.insert("remote".into(), level.name().into());
                std::fs::write(&config, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
                out(serde_json::json!({ "remote": level.name() }));
            }
            Some("first") => {
                let root = std::env::temp_dir()
                    .join(format!("gruntas-browser-first-{}", std::process::id()));
                let t = pty::Pty::spawn(first_setup(&bin, &root, &api), 100, 40);
                let link = t
                    .wait_for("https://gruntas.com/add#", Duration::from_secs(30))
                    .map(|_| {
                        std::thread::sleep(Duration::from_millis(300));
                        let text = t.text();
                        let at = text.find("https://gruntas.com/add#").unwrap();
                        text[at..].split_whitespace().next().unwrap().to_owned()
                    });
                out(serde_json::json!({ "link": link, "said": link.is_none().then(|| t.text()) }));
                first = Some((t, root));
            }
            Some("first-done") => {
                let (mut t, root) = first.take().expect("first first");
                let status = t.wait(Duration::from_secs(60));
                let said = t.text();
                let home = root.join("home");
                let listed: Vec<_> = Keystore::new(&home.join(".gruntas"))
                    .device_list()
                    .ok()
                    .flatten()
                    .map(|c| {
                        c.devices()
                            .iter()
                            .map(|d| {
                                serde_json::json!([d.name, format!("{:?}", d.kind).to_lowercase()])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let config: serde_json::Value = std::fs::read(home.join(".gruntas/config.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                out(
                    serde_json::json!({ "ok": status.is_some_and(|s| s.success()), "said": said, "listed": listed, "config": config }),
                );
                let _ = std::fs::remove_dir_all(&root);
            }
            Some("heard") => out(serde_json::json!({ "heard": world.lock().unwrap().heard })),
            Some("assistant") => out(follows.lock().unwrap().clone()),
            Some("pin") => {
                use gruntas_client::approval::ApprovalKeys;
                use gruntas_client::assistant::{Fetched, open_record};
                let chain = Chain::verify(&entries(&api, LAPTOP), None).unwrap();
                let keystore = Keystore::new(&home.join(".gruntas"));
                let keys = keystore.user_keys().unwrap().unwrap();
                let reader = gruntas_api::Client::new(&api, LAPTOP)
                    .signed_by(DeviceSigner::new(host, keystore.signing_key().unwrap()).shared());
                let at = OpenRecord {
                    person: &user,
                    keys: &keys,
                    chain: &chain,
                    seen: None,
                    pins: &[],
                    epoch: 0,
                    attributed: false,
                    floors: &Floors::default(),
                };
                let listed = match Registry(&reader).get(RecordKind::ApprovalKeys, 0) {
                    Ok(Fetched::Record(row)) => open_record::<ApprovalKeys>(&row.sealed, &at)
                        .unwrap()
                        .record
                        .listed(&user, &chain),
                    _ => Vec::new(),
                };
                let Some(key) = listed
                    .into_iter()
                    .find(|l| Some(l.name.as_str()) == cmd["name"].as_str())
                else {
                    out(serde_json::json!({ "pins": 0, "fingerprint": null }));
                    continue;
                };
                let mut raw: serde_json::Map<String, serde_json::Value> = std::fs::read(&config)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                let mut pins: Vec<Pin> = Pin::read(raw.get(PINS_KEY))
                    .into_iter()
                    .filter(|p| p.device != key.device.to_string())
                    .collect();
                pins.push(Pin {
                    device: key.device.to_string(),
                    fingerprint: key.fingerprint.clone(),
                });
                raw.insert(PINS_KEY.into(), serde_json::to_value(&pins).unwrap());
                std::fs::write(&config, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
                out(serde_json::json!({ "pins": pins.len(), "fingerprint": key.fingerprint }));
            }
            Some("lock") => {
                use gruntas_client::add_machine::AtTerminal;
                use gruntas_harness::sync::add_link::Kept;
                let gruntas_home = home.join(".gruntas");
                let keystore = Keystore::new(&gruntas_home);
                let chain = Chain::verify(&entries(&api, LAPTOP), None).unwrap();
                let mut kept = Kept::read(&gruntas_home).unwrap();
                let lock = kept
                    .locks
                    .lock(
                        &user,
                        jiff::Timestamp::now(),
                        &host,
                        &keystore.signing_key().unwrap(),
                        AtTerminal::confirm(true, true, false).unwrap(),
                    )
                    .unwrap();
                kept.locks.take(&user, &chain, &[lock]);
                kept.write(&gruntas_home).unwrap();
                out(serde_json::json!({ "locked": kept.locks.on() }));
            }
            Some("rotate") => {
                use gruntas_client::device_chain::Change;
                let _held = pause.lock().unwrap();
                let keystore = Keystore::new(&home.join(".gruntas"));
                let (device, signing) = (
                    keystore.device_key().unwrap(),
                    keystore.signing_key().unwrap(),
                );
                let client = gruntas_api::Client::new(&api, LAPTOP)
                    .signed_by(DeviceSigner::new(host, keystore.signing_key().unwrap()).shared());
                let post = |b: &gruntas_client::device_chain::Batch| gruntas_api::sync::ListPost {
                    entries: b
                        .entries
                        .iter()
                        .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
                        .collect(),
                    links: b.links.iter().map(|l| e2e::hex(l)).collect(),
                    wraps: b
                        .wraps
                        .iter()
                        .map(|(d, w)| (d.to_string(), e2e::hex(w)))
                        .collect(),
                    start_over: false,
                };
                let mut all = entries(&api, LAPTOP);
                let chain = Chain::verify(&all, None).unwrap();
                let keys = keystore.user_keys().unwrap().unwrap();
                let spare = Subject {
                    kind: Kind::Device,
                    name: "spare".into(),
                    os: "Linux".into(),
                    device: e2e::DeviceKey::generate().public(),
                    signing: e2e::SigningKey::generate().public(),
                };
                let (chain, added) = chain
                    .batch(
                        keys.newest(),
                        vec![Change::Add(spare.clone())],
                        host,
                        &signing,
                        now(),
                    )
                    .unwrap();
                client.append_device_list(&post(&added)).unwrap();
                all.extend(added.entries.iter().cloned());
                let (chain, removed) = chain
                    .batch(
                        keys.newest(),
                        vec![Change::Remove(spare)],
                        host,
                        &signing,
                        now(),
                    )
                    .unwrap();
                client.append_device_list(&post(&removed)).unwrap();
                all.extend(removed.entries.iter().cloned());
                let mine = &removed.wraps.iter().find(|(d, _)| *d == host).unwrap().1;
                let adopted = UserKeys::adopt(
                    keys.newest(),
                    mine,
                    chain.generation(),
                    chain.key_id(),
                    &device,
                    removed.links.clone(),
                )
                .unwrap();
                keystore.save_user_keys(&adopted).unwrap();
                keystore.save_device_list(&all).unwrap();
                out(serde_json::json!({ "generation": chain.generation() }));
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
                let listed: Vec<_> = chain
                    .devices()
                    .iter()
                    .map(|d| serde_json::json!([d.name, format!("{:?}", d.kind).to_lowercase()]))
                    .collect();
                let config: serde_json::Value = std::fs::read(&config)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                out(
                    serde_json::json!({ "ok": ok, "said": said, "listed": listed, "config": config }),
                );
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
/// The nonces the studio rang: the open decision's; the permission
/// prompts' (the first, then the second); the plan's (`CHAT_PLAN`) and the
/// rule proposal's (q1); and one an older machine
/// rang, whose answer says no level (the chat-first Telegram spec, D4, D22).
const RING_NONCE: &str = "00112233445566778899aabbccddeeff";
const PROMPT_NONCE: &str = "10112233445566778899aabbccddeeff";
const SECOND_PROMPT_NONCE: &str = "11112233445566778899aabbccddeeff";
const PLAN_NONCE: &str = "20112233445566778899aabbccddeeff";
const PROPOSAL_NONCE: &str = "30112233445566778899aabbccddeeff";
const OLDER_NONCE: &str = "40112233445566778899aabbccddeeff";
/// The plan Gruntas proposed in the chat, which `PLAN_NONCE` names.
const CHAT_PLAN: &str = "p7";

/// What the studio's host holds, as the test drives it.
struct Host {
    heard: Vec<serde_json::Value>,
    lists: gruntas_client::lists::ListsPage,
}

/// The studio's lists and decisions. The open decision's question and an
/// option carry markup, which the Mini App must show as text.
fn fixture() -> gruntas_client::lists::ListsPage {
    let ago = |minutes: i64| {
        (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(minutes)).to_string()
    };
    let decision = |id: &str, key: &str, question: &str, options: &[&str]| {
        serde_json::json!({
            "id": id, "key": key, "project": "github.com/acme/storefront", "list": "checkout", "question": question,
            "options": options.iter().enumerate().map(|(i, l)| { let id = ["a", "b", "c"][i]; serde_json::json!({ "id": id, "label": l }) }).collect::<Vec<_>>(),
            "openedBy": WORKING, "openedAt": ago(5), "state": "open"
        })
    };
    let mut open = decision(
        OPEN,
        "provider",
        "<img src=x onerror=\"window.pwned=1\">Which payment provider for <b>checkout</b>?",
        &["Stripe", "Adyen <i>EU</i>"],
    );
    open["recommendation"] =
        serde_json::json!({ "option": "a", "why": "Stripe has the SDK we already use." });
    let mut ruled = decision(
        RULED,
        "retry",
        "Retry the flaky payment test?",
        &["Retry", "Skip"],
    );
    ruled["kind"] = "retry".into();
    ruled["reversible"] = true.into();
    ruled["state"] = "answered".into();
    ruled["answer"] = serde_json::json!({ "choice": { "option": "a" }, "by": { "user": "u", "device": "00", "kind": "agent", "role": "assistant" }, "at": ago(2) });
    let second = decision(
        SECOND,
        "flag",
        "Name the feature flag?",
        &["checkout_v2", "new_checkout"],
    );
    let permission = |id: &str, key: &str, command: &str| {
        let mut p = decision(id, key, "Allow Bash?", &["Allow once", "Deny"]);
        p["kind"] = "permission".into();
        p["permission"] =
            serde_json::json!({ "tool": "Bash", "input": { "command": command }, "call": key });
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
    fn answer(
        &mut self,
        command: HostCommand,
        from: &DeviceId,
        chain: &Chain,
        pins: &[Pin],
        remote: Remote,
    ) -> HostAnswer {
        use gruntas_client::lists::{Answer, Answerer, Choice, DecisionState};
        match command {
            HostCommand::Ping { .. } => HostAnswer::Pong { session: None, remote: Some(remote.name().into()) },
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
                    let target = gruntas_client::approval::Target { machine: "studio", remote, pins, epoch: EPOCH, chain };
                    if let Err(e) = gruntas_client::approval::accept(&target, from, &gruntas_client::approval::Act::Permission { input_hash }, approval) {
                        return HostAnswer::refused(e.code(), e.to_string());
                    }
                }
                let by = Answerer { user: "u".into(), device: from.to_string(), kind: d.origin.kind, session: None, via: d.origin.via.clone(), role: None };
                let replaced = decision.answer.as_ref().filter(|a| a.by.role.is_some()).map(|a| a.choice.clone());
                decision.answer = Some(Answer { choice: d.choice.clone(), by, at: jiff::Timestamp::now().to_string(), replaced });
                decision.state = DecisionState::Answered;
                HostAnswer::Decided(Box::new(decision.clone()))
            }
            HostCommand::Message { session, .. } | HostCommand::Interrupt { session, .. } => HostAnswer::Delivered { session },
            HostCommand::Read { session, .. } => HostAnswer::Page(host_command::TranscriptPage { session, text: "[you] Add Adyen behind a flag.\n[agent] Done: <script>alert(1)</script> is escaped in the template.".into(), next: None }),
            HostCommand::Ring(q) => {
                use gruntas_client::ring::{Class, Item, Rang};
                let decision = |id: &str| Item::Decision { decision: id.into(), project: "github.com/acme/storefront".into(), list: "checkout".into() };
                let level = Some(remote.name().to_string());
                let (class, item, remote) = match q.nonce.as_str() {
                    RING_NONCE => (Class::Decision, decision(OPEN), level),
                    PROMPT_NONCE => (Class::Permission, decision(PROMPT), level),
                    SECOND_PROMPT_NONCE => (Class::Permission, decision(SECOND_PROMPT), level),
                    PLAN_NONCE => (Class::Decision, Item::Plan { plan: CHAT_PLAN.into() }, level),
                    PROPOSAL_NONCE => (Class::Decision, Item::RuleProposal { proposal: "q1".into() }, level),
                    OLDER_NONCE => (Class::Decision, decision(SECOND), None),
                    _ => return HostAnswer::refused("unknown_ring", "this machine rang no such nonce in the last 7 days"),
                };
                HostAnswer::Ring(Box::new(Rang { class, item, at: jiff::Timestamp::now().to_string(), remote }))
            }
            _ => HostAnswer::refused("unknown_command", "the studio's stand-in host answers only what a browser sends"),
        }
    }
}

/// The session the host's board shows, which a plan's step messages.
const SESSION: &str = WORKING;

/// The designated machine's part (TG11): the records it writes, the
/// commands it answers for the assistant, and the plans it carried out.
struct Designated {
    client: gruntas_api::Client,
    store: Keystore,
    person: String,
    me: DeviceId,
    notebook: Notebook,
    notebook_revision: u64,
    ledger: Vec<LedgerEntry>,
    carried: Vec<String>,
}

impl Designated {
    /// The record designating `me` (its lease in its last 3 days, so the
    /// renewal is asked) and the notebook beside it.
    fn start(api: &str, dir: &std::path::Path, person: &str, me: DeviceId) -> Designated {
        let store = Keystore::new(dir);
        let client = gruntas_api::Client::new(api, LAPTOP)
            .signed_by(DeviceSigner::new(me, store.signing_key().unwrap()).shared());
        let keys = store.user_keys().unwrap().unwrap();
        let chain = store.device_list().unwrap().unwrap();
        let now = jiff::Timestamp::now();
        let ago = |hours: i64| {
            now.checked_sub(jiff::SignedDuration::from_hours(hours))
                .unwrap()
                .to_string()
        };
        let record = AssistantRecord {
            epoch: 1,
            designation: Some(Designation {
                device: me.to_string(),
                account: "claude:work".into(),
                harness: None,
                epoch: 1,
                previous: None,
                reach: vec![me.to_string()],
                lease_start: ago(28 * 24),
                brief: "08:30".into(),
            }),
            ..AssistantRecord::default()
        };
        let floors = Floors::default();
        let at = OpenRecord {
            person,
            keys: &keys,
            chain: &chain,
            seen: None,
            pins: &[],
            epoch: 0,
            attributed: true,
            floors: &floors,
        };
        attributed::write(
            &Registry(&client),
            &at,
            &me,
            &store.signing_key().unwrap(),
            None,
            &record,
            0,
        )
        .unwrap();
        let notebook = Notebook {
            epoch: 1,
            pause: Some(Pause {
                reason: PauseReason::Runs,
                since: ago(1),
            }),
            rule_proposals: vec![RuleProposal {
                id: "q1".into(),
                project: "github.com/acme/storefront".into(),
                kind: "dependency-bump".into(),
                labels: vec!["Merge it".into(), "Wait".into()],
                answer: "Merge it".into(),
                statement: "Merge a patch bump of a dependency once its checks pass.".into(),
                from: vec!["d1".into(), "d2".into()],
                proposed_at: ago(2),
            }],
            // The plan Gruntas proposed in the chat, which a ring's Face ID button names.
            plans: vec![Plan {
                id: CHAT_PLAN.into(),
                steps: [
                    "Replace the card form with Stripe Elements",
                    "Run the checkout tests and fix what fails",
                ]
                .map(|t| Step::Message {
                    machine: me.to_string(),
                    session: SESSION.into(),
                    text: t.into(),
                })
                .to_vec(),
                proposed_at: now.to_string(),
            }],
            recommendations: vec![StoredRecommendation {
                machine: me.to_string(),
                decision: OPEN.into(),
                option: "b".into(),
                why: "Adyen already settles the EU accounts.".into(),
                evidence: vec![],
            }],
            ..Notebook::default()
        };
        let mut d = Designated {
            client,
            store,
            person: person.into(),
            me,
            notebook,
            notebook_revision: 0,
            ledger: vec![],
            carried: vec![],
        };
        d.note("assistant_status", "read the person's machines", "ok");
        d.save_notebook(&keys, &chain);
        d
    }

    fn save_notebook(&mut self, keys: &gruntas_client::user_key::UserKeys, chain: &Chain) {
        let revision = self.notebook_revision + 1;
        let sealed = assistant::seal_record(
            &self.notebook,
            &self.person,
            revision,
            &self.me,
            &self.store.signing_key().unwrap(),
            keys,
            chain.generation(),
        )
        .unwrap();
        Registry(&self.client)
            .put(
                RecordKind::Notebook,
                &sealed,
                revision,
                self.notebook_revision,
            )
            .unwrap();
        self.notebook_revision = revision;
    }

    fn note(&mut self, tool: &str, summary: &str, outcome: &str) {
        let prev = self.ledger.last().map(LedgerEntry::hash);
        let entry = LedgerEntry {
            seq: self.ledger.len() as u64,
            at: jiff::Timestamp::now().to_string(),
            run: "r1".into(),
            tool: tool.into(),
            summary: summary.into(),
            outcome: outcome.into(),
            why: None,
            prev,
        };
        self.ledger.push(entry);
    }

    /// An assistant's command, answered as the designated daemon does.
    fn answer(
        &mut self,
        command: HostCommand,
        config: &std::path::Path,
        keys: &gruntas_client::user_key::UserKeys,
        chain: &Chain,
    ) -> HostAnswer {
        let now = jiff::Timestamp::now().to_string();
        match command {
            HostCommand::AssistantRequest(ask) if ask.text.to_lowercase().contains("brief") => {
                let brief = Brief {
                    id: "b1".into(),
                    at: now,
                    text: "Your brief: 4 answered by your rules overnight, 2 waiting on you."
                        .into(),
                    ..Brief::default()
                };
                self.notebook.briefs.push(brief.clone());
                self.save_notebook(keys, chain);
                HostAnswer::Reply(Box::new(AssistantReply {
                    text: brief.text,
                    plan: None,
                    brief: Some(brief.id),
                }))
            }
            HostCommand::AssistantRequest(ask) => {
                // Numbered apart from the plan the chat proposed.
                let id = format!(
                    "p{}",
                    self.notebook
                        .plans
                        .iter()
                        .filter(|p| p.id != CHAT_PLAN)
                        .count()
                        + 1
                );
                let step = Step::Message {
                    machine: self.me.to_string(),
                    session: SESSION.into(),
                    text: format!("Do as the person asked: {}", ask.text.trim()),
                };
                self.notebook.plans.push(Plan {
                    id: id.clone(),
                    steps: vec![step],
                    proposed_at: now,
                });
                self.save_notebook(keys, chain);
                self.note(
                    "assistant_propose_plan",
                    &format!("proposed plan {id}"),
                    "ok",
                );
                HostAnswer::Reply(Box::new(AssistantReply {
                    text: "I can do that: one message to the storefront session. Review the plan."
                        .into(),
                    plan: Some(id),
                    brief: None,
                }))
            }
            HostCommand::Ledger(q) => {
                let entries: Vec<LedgerEntry> = self.ledger.iter().rev().cloned().collect();
                let page = q
                    .page
                    .as_deref()
                    .and_then(|p| p.parse::<usize>().ok())
                    .unwrap_or(0);
                let next = (entries.len() > page + 20).then(|| (page + 20).to_string());
                HostAnswer::Ledger(Box::new(LedgerPage {
                    entries: entries.into_iter().skip(page).take(20).collect(),
                    next,
                }))
            }
            HostCommand::Lower { setting, value } => {
                let mut raw: serde_json::Map<String, serde_json::Value> = std::fs::read(config)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default();
                let current = raw
                    .get(setting.key())
                    .and_then(|v| v.as_str())
                    .unwrap_or("steer")
                    .to_string();
                if !setting.narrows(&value, &current) {
                    return HostAnswer::refused(
                        host_command::refusal::WIDEN_ON_TERMINAL,
                        format!("{value} is wider than {current}: only a terminal raises it"),
                    );
                }
                raw.insert(setting.key().into(), value.clone().into());
                std::fs::write(config, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
                HostAnswer::Lowered { setting, value }
            }
            other => HostAnswer::refused(
                host_command::refusal::UNKNOWN_COMMAND,
                format!("the browser world's host does not run {other:?}"),
            ),
        }
    }

    /// The record as this machine follows it, under `pins`: each plan
    /// approved there whose steps hash as the notebook's proposal carried
    /// out once; what counts, for the test to read.
    fn follow(
        &mut self,
        keys: &gruntas_client::user_key::UserKeys,
        chain: &Chain,
        pins: &[Pin],
        remote: Remote,
    ) -> serde_json::Value {
        let floors = Floors::default();
        let at = OpenRecord {
            person: &self.person,
            keys,
            chain,
            seen: None,
            pins,
            epoch: 0,
            attributed: true,
            floors: &floors,
        };
        let record = match attributed::follow(&Registry(&self.client), &at) {
            Ok(Some(f)) => f.opened.record,
            Ok(None) => AssistantRecord::default(),
            Err(e) => return serde_json::json!({ "error": format!("{e:?}") }),
        };
        let now = jiff::Timestamp::now();
        let due: Vec<Plan> = self
            .notebook
            .plans
            .iter()
            .filter(|p| {
                !self.carried.contains(&p.id)
                    && assistant::plans::in_force(&record, &p.id, now)
                        .is_some_and(|a| a.steps == p.hashes())
            })
            .cloned()
            .collect();
        for p in due {
            self.note(
                "assistant_plan_step",
                &format!("plan {} step 1: a message to session {SESSION}", p.id),
                "ok",
            );
            self.carried.push(p.id);
        }
        let d = record.current();
        serde_json::json!({
            "on": d.is_some(),
            "epoch": record.epoch,
            "rules": record.rules.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
            "lapses": d.and_then(assistant::designation::lease_lapses).map(|t| t.to_string()),
            "resumedAt": record.resumed_at,
            "focus": record.focus,
            "briefAt": record.brief_at,
            "wrapAt": record.wrap_at,
            "carried": self.carried,
            "remote": remote.name(),
        })
    }
}
