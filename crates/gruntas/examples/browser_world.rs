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
//!   ← {"cmd":"assistant"} what the designated machine follows now (below)
//!   ← {"cmd":"quit"}
//!
//! The host publishes a presence and a status board, and answers every
//! `ping` it is sent, as a host does (the browser's, here), held to its
//! `remote` setting in its config as a host holds a browser's commands.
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
//! The stand-in registry cannot yet take a browser the way the real one will
//! (the session-held pairing relay is the registry's to build): the browser
//! test relays the pairing itself, as the browser's own key, which is how
//! `gruntas sync join` talks to it too.

use gruntas_client::approval::{Pin, PINS_KEY};
use gruntas_client::assistant::attributed::{self, Floors};
use gruntas_client::assistant::{self as assistant, AssistantRecord, Brief, Designation, LedgerEntry, Notebook, OpenRecord, Pause, PauseReason, Plan, RecordKind, RecordStore, RuleProposal, Step};
use gruntas_client::device_chain::{Chain, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceId, DeviceSigner};
use gruntas_client::host_command::{self, AssistantReply, HostAnswer, HostCommand, LedgerPage};
use gruntas_client::remote::Remote;
use gruntas_harness::sync::records::Registry;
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
    let config = home.join(".gruntas/config.json");
    let mut designated = Designated::start(&api, &home.join(".gruntas"), &user, host);
    let follows = Arc::new(Mutex::new(serde_json::json!({})));
    let following = Arc::clone(&follows);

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
            let raw: serde_json::Map<String, serde_json::Value> = std::fs::read(&config).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let remote = raw.get("remote").and_then(|r| r.as_str()).and_then(|r| Remote::parse(r).ok()).unwrap_or(Remote::Steer);
            for c in put.map(|p| p.commands).unwrap_or_default() {
                let Some(from) = DeviceId::parse(&c.from) else { continue };
                let answer = match host_command::open_command(&c.sealed, &c.id, &from, &host, &keys, &chain, remote) {
                    Ok(Ok(HostCommand::Ping { .. })) => HostAnswer::Pong { session: None },
                    Ok(Ok(command)) => designated.answer(command, &config, &keys, &chain),
                    Ok(Err(refused)) => refused,
                    Err(_) => continue,
                };
                let answer = host_command::seal_answer(&answer, &c.id, &host, &from, &keys, generation).unwrap();
                let _ = client.answer_host_command(&c.id, &answer);
            }
            let pins = Pin::read(raw.get(PINS_KEY));
            *following.lock().unwrap() = designated.follow(&keys, &chain, &pins, remote);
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
            Some("assistant") => out(follows.lock().unwrap().clone()),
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

/// The session the host's board shows, which a plan's step messages.
const SESSION: &str = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";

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
        let client = gruntas_api::Client::new(api, LAPTOP).signed_by(DeviceSigner::new(me, store.signing_key().unwrap()).shared());
        let keys = store.user_keys().unwrap().unwrap();
        let chain = store.device_list().unwrap().unwrap();
        let now = jiff::Timestamp::now();
        let ago = |hours: i64| now.checked_sub(jiff::SignedDuration::from_hours(hours)).unwrap().to_string();
        let record = AssistantRecord {
            epoch: 1,
            designation: Some(Designation { device: me.to_string(), account: "claude:work".into(), harness: None, epoch: 1, previous: None, reach: vec![me.to_string()], lease_start: ago(28 * 24), brief: "08:30".into() }),
            ..AssistantRecord::default()
        };
        let floors = Floors::default();
        let at = OpenRecord { person, keys: &keys, chain: &chain, seen: None, pins: &[], epoch: 0, attributed: true, floors: &floors };
        attributed::write(&Registry(&client), &at, &me, &store.signing_key().unwrap(), None, &record, 0).unwrap();
        let notebook = Notebook {
            epoch: 1,
            pause: Some(Pause { reason: PauseReason::Runs, since: ago(1) }),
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
            ..Notebook::default()
        };
        let mut d = Designated { client, store, person: person.into(), me, notebook, notebook_revision: 0, ledger: vec![], carried: vec![] };
        d.note("assistant_status", "read the person's machines", "ok");
        d.save_notebook(&keys, &chain);
        d
    }

    fn save_notebook(&mut self, keys: &gruntas_client::user_key::UserKeys, chain: &Chain) {
        let revision = self.notebook_revision + 1;
        let sealed = assistant::seal_record(&self.notebook, &self.person, revision, &self.me, &self.store.signing_key().unwrap(), keys, chain.generation()).unwrap();
        Registry(&self.client).put(RecordKind::Notebook, &sealed, revision, self.notebook_revision).unwrap();
        self.notebook_revision = revision;
    }

    fn note(&mut self, tool: &str, summary: &str, outcome: &str) {
        let prev = self.ledger.last().map(LedgerEntry::hash);
        let entry = LedgerEntry { seq: self.ledger.len() as u64, at: jiff::Timestamp::now().to_string(), run: "r1".into(), tool: tool.into(), summary: summary.into(), outcome: outcome.into(), why: None, prev };
        self.ledger.push(entry);
    }

    /// An assistant's command, answered as the designated daemon does.
    fn answer(&mut self, command: HostCommand, config: &std::path::Path, keys: &gruntas_client::user_key::UserKeys, chain: &Chain) -> HostAnswer {
        let now = jiff::Timestamp::now().to_string();
        match command {
            HostCommand::AssistantRequest(ask) if ask.text.to_lowercase().contains("brief") => {
                let brief = Brief { id: "b1".into(), at: now, text: "Your brief: 4 answered by your rules overnight, 2 waiting on you.".into(), ..Brief::default() };
                self.notebook.briefs.push(brief.clone());
                self.save_notebook(keys, chain);
                HostAnswer::Reply(Box::new(AssistantReply { text: brief.text, plan: None, brief: Some(brief.id) }))
            }
            HostCommand::AssistantRequest(ask) => {
                let id = format!("p{}", self.notebook.plans.len() + 1);
                let step = Step::Message { machine: self.me.to_string(), session: SESSION.into(), text: format!("Do as the person asked: {}", ask.text.trim()) };
                self.notebook.plans.push(Plan { id: id.clone(), steps: vec![step], proposed_at: now });
                self.save_notebook(keys, chain);
                self.note("assistant_propose_plan", &format!("proposed plan {id}"), "ok");
                HostAnswer::Reply(Box::new(AssistantReply { text: "I can do that: one message to the storefront session. Review the plan.".into(), plan: Some(id), brief: None }))
            }
            HostCommand::Ledger(q) => {
                let entries: Vec<LedgerEntry> = self.ledger.iter().rev().cloned().collect();
                let page = q.page.as_deref().and_then(|p| p.parse::<usize>().ok()).unwrap_or(0);
                let next = (entries.len() > page + 20).then(|| (page + 20).to_string());
                HostAnswer::Ledger(Box::new(LedgerPage { entries: entries.into_iter().skip(page).take(20).collect(), next }))
            }
            HostCommand::Lower { setting, value } => {
                let mut raw: serde_json::Map<String, serde_json::Value> = std::fs::read(config).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                let current = raw.get(setting.key()).and_then(|v| v.as_str()).unwrap_or("steer").to_string();
                if !setting.narrows(&value, &current) {
                    return HostAnswer::refused(host_command::refusal::WIDEN_ON_TERMINAL, format!("{value} is wider than {current}: only a terminal raises it"));
                }
                raw.insert(setting.key().into(), value.clone().into());
                std::fs::write(config, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();
                HostAnswer::Lowered { setting, value }
            }
            other => HostAnswer::refused(host_command::refusal::UNKNOWN_COMMAND, format!("the browser world's host does not run {other:?}")),
        }
    }

    /// The record as this machine follows it, under `pins`: each plan
    /// approved there whose steps hash as the notebook's proposal carried
    /// out once; what counts, for the test to read.
    fn follow(&mut self, keys: &gruntas_client::user_key::UserKeys, chain: &Chain, pins: &[Pin], remote: Remote) -> serde_json::Value {
        let floors = Floors::default();
        let at = OpenRecord { person: &self.person, keys, chain, seen: None, pins, epoch: 0, attributed: true, floors: &floors };
        let record = match attributed::follow(&Registry(&self.client), &at) {
            Ok(Some(f)) => f.opened.record,
            Ok(None) => AssistantRecord::default(),
            Err(e) => return serde_json::json!({ "error": format!("{e:?}") }),
        };
        let now = jiff::Timestamp::now();
        let due: Vec<Plan> = self.notebook.plans.iter().filter(|p| !self.carried.contains(&p.id) && assistant::plans::in_force(&record, &p.id, now).is_some_and(|a| a.steps == p.hashes())).cloned().collect();
        for p in due {
            self.note("assistant_plan_step", &format!("plan {} step 1: a message to session {SESSION}", p.id), "ok");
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
