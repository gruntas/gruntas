//! Adding a device by a short code, end to end on two scratch homes against
//! the stand-in registry (R-E2E-3; canon, engineering/devices.md → Adding a
//! device): the laptop, already on the person's device list, runs `gruntas
//! devices add` and shows a code; the desktop runs `gruntas sync join`, types
//! it, and ends up holding the person's user key and a pin of the chain
//! that adds it. Nothing reaches the chain before the reply goes out; once
//! it has, the desktop is listed whether or not it acknowledges.
//!
//! The laptop's list is made here with gruntas-client, as `gruntas sync init`
//! will make it (D6), so this tests pairing alone.

#![cfg(all(feature = "harness", unix))]

use gruntas_client::device_chain::{Chain, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceSigner};
use gruntas_client::keystore::Keystore;
use gruntas_client::recovery::RecoveryKit;
use gruntas_client::user_key::{UserKey, UserKeys};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "common/pty.rs"]
mod pty;

/// One person's two machines: two keys, one workspace (`person_for`).
const LAPTOP: &str = "krowk_sk_pairing#laptop";
const DESKTOP: &str = "krowk_sk_pairing#desktop";

fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gruntas-pair-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["laptop", "desktop"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    root.canonicalize().unwrap()
}

fn now() -> u64 {
    jiff::Timestamp::now().as_second() as u64
}

/// gruntas with `home` as HOME and nothing else of this machine's, with the
/// debug build's stand-in for the person at the terminal on.
fn gruntas(home: &Path, api: &str, token: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_TOKEN", token)
        .env("GRUNTAS_DEVICE_NAME", home.file_name().unwrap())
        .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
        .env("GRUNTAS_TEST_NO_HOST_SECS", "3")
        // A machine joined copies its accounts from the one that added it
        // (the login copy spec, D7), which no test machine here answers.
        .env("GRUNTAS_TEST_COPY_WAIT", "1")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn keys(home: &Path) -> Keystore {
    Keystore::new(&home.join(".gruntas"))
}

/// The laptop set up as `sync init` sets a device up: its keys, the chain's
/// seq 0 with a recovery kit, generation 1 of the user key, and the pin.
fn set_up(home: &Path, api: &str) -> UserKey {
    let store = keys(home);
    let device = store.device_key().unwrap();
    let signing = store.signing_key().unwrap();
    let kit = RecoveryKit::generate().device();
    let me = Subject {
        kind: Kind::Device,
        name: "laptop".into(),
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
    let client = gruntas_api::Client::new(api, LAPTOP)
        .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared());
    client.init_device_list(&post).unwrap();
    store
        .save_user_keys(&UserKeys::new(batch.newest.clone(), []).unwrap())
        .unwrap();
    store.save_device_list(&batch.entries).unwrap();
    batch.newest
}

/// The registry's chain, verified from seq 0.
fn served(api: &str) -> Chain {
    let list = gruntas_api::Client::new(api, LAPTOP)
        .device_list_all()
        .unwrap();
    let entries: Vec<SignedEntry> = list
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(
                e2e::unhex(&e.entry).unwrap(),
                &e2e::unhex(&e.signatures).unwrap(),
            )
            .unwrap()
        })
        .collect();
    Chain::verify(&entries, None).unwrap()
}

/// Every stderr line of a child, as it comes.
fn lines(child: &mut Child) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    rx
}

/// The code `devices add` shows, `XXXX-XXXX`.
fn code_shown(rx: &std::sync::mpsc::Receiver<String>) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = String::new();
    while Instant::now() < deadline {
        if let Ok(line) = rx.recv_timeout(Duration::from_millis(200)) {
            if let Some(code) = line.trim().strip_prefix("Code: ") {
                return code.split_whitespace().next().unwrap().to_string();
            }
            seen.push_str(&line);
            seen.push('\n');
        }
    }
    panic!("`gruntas machines add` showed no code:\n{seen}");
}

fn rest(rx: &std::sync::mpsc::Receiver<String>) -> String {
    rx.try_iter().collect::<Vec<_>>().join("\n")
}

/// `sync join` with `typed` as what the person types.
fn join(home: &Path, api: &str, typed: &str) -> std::process::Output {
    join_as(home, api, DESKTOP, typed)
}

fn join_as(home: &Path, api: &str, token: &str, typed: &str) -> std::process::Output {
    let mut b = gruntas(home, api, token, &["sync", "join", "--json"])
        .spawn()
        .unwrap();
    b.stdin
        .take()
        .unwrap()
        .write_all(format!("{typed}\n").as_bytes())
        .unwrap();
    wait(b, Duration::from_secs(60))
}

fn wait(mut child: Child, within: Duration) -> std::process::Output {
    let deadline = Instant::now() + within;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!(
                "a gruntas did not finish in {within:?}:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output().unwrap()
}

/// R-E2E-3: the whole pairing. The desktop keeps the user key the laptop
/// holds and a pin of the chain that adds it, its key now speaks for it,
/// and the chain the registry serves is that chain.
#[test]
fn r_e2e_3_a_device_added_by_its_code_holds_the_user_key_and_a_pin_of_the_chain() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("add");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let key = set_up(&laptop, &api);

    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add", "--json"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    assert!(code.len() == 9 && code.as_bytes()[4] == b'-', "{code}");
    // Typed as a person might: lower case, no dash.
    let b = join(&desktop, &api, &code.replace('-', "").to_lowercase());
    assert!(
        b.status.success(),
        "{}{}",
        String::from_utf8_lossy(&b.stdout),
        String::from_utf8_lossy(&b.stderr)
    );
    let a = wait(a, Duration::from_secs(30));
    let said = rest(&a_err);
    assert!(
        a.status.success(),
        "{}\n{said}",
        String::from_utf8_lossy(&a.stdout)
    );
    // A machine is asked nothing: the code was the consent (D5).
    assert!(!said.contains("to your devices?"), "{said}");

    let store = keys(&desktop);
    assert_eq!(
        *store.user_keys().unwrap().unwrap().newest(),
        key,
        "the desktop holds the laptop's user key"
    );
    let chain = served(&api);
    assert_eq!(
        chain
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Device)
            .count(),
        2
    );
    let pinned = store.device_list().unwrap().unwrap();
    assert_eq!(
        pinned.head(),
        chain.head(),
        "pinned at the head that adds it"
    );
    let desktop_id = store.device().unwrap().unwrap().id();
    let signer = DeviceSigner::new(desktop_id, store.signing_key().unwrap()).shared();
    let wraps = gruntas_api::Client::new(&api, DESKTOP)
        .signed_by(signer)
        .user_key()
        .unwrap();
    assert_eq!(
        wraps.wraps.len(),
        1,
        "the user key is wrapped to the desktop"
    );
    assert_eq!(
        keys(&laptop).device_list().unwrap().unwrap().head().seq,
        1,
        "the laptop pinned the entry it posted"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// R-E2E-3: a wrong code ends the pairing on both sides. The laptop adds
/// nothing and never asks; the desktop keeps nothing and says to get a new
/// code — it does not try again.
#[test]
fn r_e2e_3_a_wrong_code_adds_nothing_and_the_new_device_asks_for_a_new_one() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("wrong");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    let wrong = if code.starts_with('2') { "3" } else { "2" }.to_string() + &code[1..];
    let b = join(&desktop, &api, &wrong);
    let err = String::from_utf8_lossy(&b.stderr);
    assert!(
        !b.status.success()
            && err.contains("pairing_failed")
            && err.contains("for a new one from 'laptop'")
            && err.contains("A code works once"),
        "{err}"
    );
    let a = wait(a, Duration::from_secs(30));
    let said = rest(&a_err);
    assert!(
        !a.status.success() && !said.contains("[Y/n]"),
        "the laptop asked nothing: {said}"
    );
    assert_eq!(served(&api).head().seq, 0, "nothing reached the chain");
    assert!(
        keys(&desktop).user_keys().unwrap().is_none()
            && keys(&desktop).device_list().unwrap().is_none()
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// A proxy to the registry that, once it has carried a request whose line
/// holds `after`, drops every connection after it: a network gone the
/// moment that step was sent. What crossed it is kept.
fn dropping_proxy(
    registry: SocketAddr,
    after: &'static str,
) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    proxy(registry, after, true, 0)
}

/// A proxy that carries everything but loses the answer to the one request
/// whose line holds `which`: the step landed, and its sender never heard.
fn losing_proxy(
    registry: SocketAddr,
    which: &'static str,
) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    proxy(registry, which, false, 0)
}

/// As `losing_proxy`, and then drops the next `then` connections unanswered:
/// the read-back of what was lost fails too.
fn losing_then_dropping_proxy(
    registry: SocketAddr,
    which: &'static str,
    then: usize,
) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    proxy(registry, which, false, then)
}

fn proxy(
    registry: SocketAddr,
    after: &'static str,
    cut_after: bool,
    then_drop: usize,
) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, cut) = (seen.clone(), Arc::new(AtomicBool::new(false)));
    let dropping = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            if cut.load(Ordering::SeqCst) {
                drop(client);
                continue;
            }
            if dropping.load(Ordering::SeqCst) > 0 {
                dropping.fetch_sub(1, Ordering::SeqCst);
                drop(client);
                continue;
            }
            let (log, cut, dropping) = (log.clone(), cut.clone(), dropping.clone());
            std::thread::spawn(move || {
                // One request a connection: gruntas-api sends one and reads the
                // answer to the end.
                let mut buf = vec![0u8; 1 << 20];
                let mut got = Vec::new();
                let head_end = loop {
                    let n = client.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&buf[..n]);
                    if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&got[..head_end]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0))
                    })
                    .unwrap_or(0);
                while got.len() < head_end + len {
                    let n = client.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&buf[..n]);
                }
                let line = head.lines().next().unwrap_or_default().to_string();
                log.lock().unwrap().push(line.clone());
                // Closed after the answer, both ways, so the answer ends.
                let first = got.windows(2).position(|w| w == b"\r\n").unwrap() + 2;
                got.splice(first..first, b"Connection: close\r\n".iter().copied());
                let mut upstream = TcpStream::connect(registry).unwrap();
                upstream.write_all(&got).unwrap();
                let mut answer = Vec::new();
                let _ = upstream.read_to_end(&mut answer);
                if line.contains(after) {
                    if !cut_after {
                        dropping.store(then_drop, Ordering::SeqCst);
                        return;
                    }
                    cut.store(true, Ordering::SeqCst);
                }
                let _ = client.write_all(&answer);
            });
        }
    });
    (addr, seen)
}

/// R-E2E-3, and the MUST from PR #198's review: a connection dropped after
/// the new device confirmed is a failure like any other. The desktop ends
/// it, says to get a new code from the laptop, keeps nothing, and never
/// starts again with the code it was given.
#[test]
fn r_e2e_3_a_connection_dropped_after_confirming_asks_for_a_new_code() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("dropped");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let (proxy, seen) = dropping_proxy(registry.addr(), "/confirmation");
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    let b = join(&desktop, &format!("http://{proxy}/v1"), &code);
    let err = String::from_utf8_lossy(&b.stderr);
    assert!(
        !b.status.success()
            && err.contains("pairing_failed")
            && err.contains("A code works once")
            && err.contains("for a new one from 'laptop'"),
        "{err}"
    );
    let calls = seen.lock().unwrap().clone();
    assert_eq!(
        calls.iter().filter(|l| l.contains("/join")).count(),
        1,
        "one start with the code, never a second: {calls:?}"
    );
    assert!(calls.last().unwrap().contains("/confirmation"), "{calls:?}");
    assert!(
        keys(&desktop).user_keys().unwrap().is_none(),
        "nothing was kept"
    );
    // The laptop is left waiting for an ack that will not come, and adds
    // nothing while it waits.
    let _ = a.kill();
    let _ = a.wait();
    assert_eq!(served(&api).head().seq, 0, "nothing reached the chain");
    let _ = std::fs::remove_dir_all(&r);
}

/// R-E2E-3: an ack whose answer is lost may have landed, and it did. The
/// desktop sends nothing again, sees the laptop's entry on the list, claims
/// its device and keeps its keys — not a machine on the list that holds
/// nothing.
#[test]
fn r_e2e_3_an_ack_whose_answer_was_lost_still_joins() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("lost-ack");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let key = set_up(&laptop, &api);
    let (proxy, seen) = losing_proxy(registry.addr(), "/acknowledgement");
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    let b = join(&desktop, &format!("http://{proxy}/v1"), &code);
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert!(
        wait(a, Duration::from_secs(30)).status.success(),
        "{}",
        rest(&a_err)
    );
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("/acknowledgement"))
            .count(),
        1,
        "the ack was not sent again"
    );
    assert_eq!(*keys(&desktop).user_keys().unwrap().unwrap().newest(), key);
    assert_eq!(served(&api).head().seq, 1);
    let _ = std::fs::remove_dir_all(&r);
}

/// D5 mA: the laptop's reply is lost on the way back and so is its
/// read-back: it may have landed, so the laptop goes on to the ack and the
/// post rather than saying nothing was added — and it had landed.
#[test]
fn d5_a_reply_whose_answer_and_read_back_were_lost_still_adds_the_device() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("lost-reply");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let key = set_up(&laptop, &api);
    let (proxy, seen) = losing_then_dropping_proxy(registry.addr(), "/reply", 3);
    let mut a = gruntas(
        &laptop,
        &format!("http://{proxy}/v1"),
        LAPTOP,
        &["devices", "add"],
    )
    .spawn()
    .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    let b = join(&desktop, &api, &code);
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert!(
        wait(a, Duration::from_secs(30)).status.success(),
        "{}",
        rest(&a_err)
    );
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("/reply"))
            .count(),
        1,
        "the reply was not sent again"
    );
    assert_eq!(*keys(&desktop).user_keys().unwrap().unwrap().newest(), key);
    assert_eq!(served(&api).head().seq, 1, "the desktop is on the list");
    let _ = std::fs::remove_dir_all(&r);
}

/// A device a rotation left behind catches up before it adds one: the
/// laptop holds generation 1, a phone is added and removed behind its back
/// (generation 2), and `devices add` takes up generation 2 from its wrap —
/// held to the chain's id — then hands the desktop generation 2 and the
/// link that opens generation 1.
#[test]
fn a_device_behind_a_rotation_catches_up_before_it_adds_one() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("behind");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let first = set_up(&laptop, &api);
    // The rotation, made with the laptop's own keys, as another of its
    // runs would have; its keystore is left at generation 1.
    let store = keys(&laptop);
    let (device, signing) = (
        store.device().unwrap().unwrap(),
        store.signing_key().unwrap(),
    );
    let client = gruntas_api::Client::new(&api, LAPTOP)
        .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared());
    let phone = Subject {
        kind: Kind::Device,
        name: "phone".into(),
        os: "iOS".into(),
        device: e2e::DeviceKey::generate().public(),
        signing: e2e::SigningKey::generate().public(),
    };
    let chain = served(&api);
    let pinned = Chain::verify(&chain_entries(&api), Some(chain.head())).unwrap();
    let (added, add) = pinned
        .batch(
            &first,
            vec![gruntas_client::device_chain::Change::Add(phone.clone())],
            device.id(),
            &signing,
            now(),
        )
        .unwrap();
    client.append_device_list(&post(&add)).unwrap();
    let (_, remove) = added
        .batch(
            &first,
            vec![gruntas_client::device_chain::Change::Remove(phone)],
            device.id(),
            &signing,
            now(),
        )
        .unwrap();
    client.append_device_list(&post(&remove)).unwrap();
    assert_eq!(store.user_keys().unwrap().unwrap().newest().generation(), 1);

    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    let b = join(&desktop, &api, &code);
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert!(
        wait(a, Duration::from_secs(30)).status.success(),
        "{}",
        rest(&a_err)
    );
    let laptop_keys = store.user_keys().unwrap().unwrap();
    assert_eq!(laptop_keys.newest().generation(), 2, "the laptop caught up");
    let desktop_keys = keys(&desktop).user_keys().unwrap().unwrap();
    assert_eq!(desktop_keys.newest(), laptop_keys.newest());
    assert_eq!(
        desktop_keys.open(1).unwrap(),
        first,
        "the desktop opens what was sealed before it joined"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// ^C on the laptop while it waits ends the pairing on the registry at
/// once, rather than leaving it open for its ten minutes.
#[test]
fn an_interrupted_add_ends_its_pairing() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("interrupted");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    code_shown(&a_err);
    let b = gruntas_api::Client::new(&api, DESKTOP);
    let open = b.find_open_pairing().unwrap();
    // SAFETY: signalling a child this test spawned.
    unsafe { libc::kill(a.id() as i32, libc::SIGINT) };
    assert!(!wait(a, Duration::from_secs(10)).status.success());
    assert_eq!(
        b.find_open_pairing().unwrap_err().code(),
        "no_pairing",
        "{}",
        open.id
    );
    let store = keys(&laptop);
    let signer = DeviceSigner::new(
        store.device().unwrap().unwrap().id(),
        store.signing_key().unwrap(),
    )
    .shared();
    let gone = gruntas_api::Client::new(&api, LAPTOP)
        .signed_by(signer)
        .show_pairing(&open.id)
        .unwrap_err();
    assert_eq!(gone.code(), "pairing_gone");
    let _ = std::fs::remove_dir_all(&r);
}

fn chain_entries(api: &str) -> Vec<SignedEntry> {
    let list = gruntas_api::Client::new(api, DESKTOP)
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

fn post(batch: &gruntas_client::device_chain::Batch) -> gruntas_api::sync::ListPost {
    gruntas_api::sync::ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: batch.links.iter().map(|l| e2e::hex(l)).collect(),
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    }
}

/// A machine that got the reply — and with it the user key — but never
/// acknowledged it is put on the list anyway, so the person can see it and
/// remove it: a machine that may hold the key is never left unlisted.
#[test]
fn a_new_device_that_never_acknowledges_is_listed_so_it_can_be_removed() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("unacked");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = gruntas_client::pairing::PairingCode::parse(&code_shown(&a_err)).unwrap();
    // B by hand: it runs the pairing to the reply, then ends it unacked.
    let b = gruntas_api::Client::new(&api, DESKTOP);
    let user = b.verify_key().unwrap().user_id;
    let open = b.find_open_pairing().unwrap();
    let (key, signing) = (e2e::DeviceKey::generate(), e2e::SigningKey::generate());
    let me = gruntas_client::pairing::NewDevice {
        kind: Kind::Device,
        device: key.public(),
        signing: signing.public(),
        name: "stranger".into(),
        os: "Linux".into(),
    };
    let a_id = e2e::DeviceId::parse(&open.initiator_device.id).unwrap();
    let binding = gruntas_client::pairing::Binding {
        kind: gruntas_client::pairing::PeerKind::SamePersonDevice,
        user_id: user,
        a_device: a_id,
        b_device: key.id(),
        b_kind: Kind::Device,
    };
    let (pb, hello) = gruntas_client::pairing::PairB::start(binding, code, me).unwrap();
    b.pairing_step(gruntas_api::sync::PairingStep::Join, &hello)
        .unwrap();
    let field = |f: fn(&gruntas_api::sync::Pairing) -> &String| loop {
        let p = b.show_pairing(&open.id).unwrap();
        if !f(&p).is_empty() {
            break e2e::unhex(f(&p)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (await_reply, confirm) = pb.receive_spake(&field(|p| &p.initiator_message)).unwrap();
    b.pairing_step(gruntas_api::sync::PairingStep::Confirmation, &confirm)
        .unwrap();
    await_reply
        .receive_reply(&field(|p| &p.sealed_reply))
        .unwrap();
    b.end_pairing().unwrap();

    let a = wait(a, Duration::from_secs(30));
    let said = rest(&a_err);
    assert!(
        !a.status.success()
            && said.contains("pairing_unconfirmed")
            && said.contains("gruntas machines remove 'stranger'"),
        "{said}"
    );
    let chain = served(&api);
    assert!(
        chain.devices().iter().any(|d| d.name == "stranger"),
        "listed, so it can be removed"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// A browser calling itself `name`, paired by the code of a `devices add`
/// on `laptop`: the name it is listed under, and what the laptop said.
fn pair_browser(laptop: &Path, api: &str, name: &str, os: &str) -> (String, String) {
    let (listed, said, _, _) = pair_browser_carrying(laptop, api, name, os, None);
    (listed, said)
}

/// `pair_browser`, the browser carrying the approval key fingerprint
/// `approval` in its pairing when given; also its device id.
fn pair_browser_carrying(
    laptop: &Path,
    api: &str,
    name: &str,
    os: &str,
    approval: Option<[u8; 16]>,
) -> (String, String, e2e::DeviceId, Option<String>) {
    // The person's yes, typed (CLI language D4: only a person answers it).
    let mut a = gruntas(laptop, api, LAPTOP, &["devices", "add"])
        .env("GRUNTAS_TEST_ANSWERS", "y")
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = gruntas_client::pairing::PairingCode::parse(&code_shown(&a_err)).unwrap();
    let b = gruntas_api::Client::new(api, DESKTOP);
    let user = b.verify_key().unwrap().user_id;
    let open = b.find_open_pairing().unwrap();
    let (key, signing) = (e2e::DeviceKey::generate(), e2e::SigningKey::generate());
    let me = gruntas_client::pairing::NewDevice {
        kind: Kind::Browser,
        device: key.public(),
        signing: signing.public(),
        name: name.into(),
        os: os.into(),
    };
    let a_id = e2e::DeviceId::parse(&open.initiator_device.id).unwrap();
    let binding = gruntas_client::pairing::Binding {
        kind: gruntas_client::pairing::PeerKind::SamePersonDevice,
        user_id: user,
        a_device: a_id,
        b_device: key.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) = match approval {
        Some(fp) => {
            gruntas_client::pairing::PairB::start_with_approval(binding, code, me.clone(), fp)
                .unwrap()
        }
        None => gruntas_client::pairing::PairB::start(binding, code, me.clone()).unwrap(),
    };
    b.pairing_step(gruntas_api::sync::PairingStep::Join, &hello)
        .unwrap();
    let field = |f: fn(&gruntas_api::sync::Pairing) -> &String| loop {
        let p = b.show_pairing(&open.id).unwrap();
        if !f(&p).is_empty() {
            break e2e::unhex(f(&p)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let (await_reply, confirm) = pb.receive_spake(&field(|p| &p.initiator_message)).unwrap();
    b.pairing_step(gruntas_api::sync::PairingStep::Confirmation, &confirm)
        .unwrap();
    let received = await_reply
        .receive_reply(&field(|p| &p.sealed_reply))
        .unwrap();
    // The browser's own check: it takes the name it is listed under.
    let checked = gruntas_client::pairing_payload::check(received.payload(), a_id, &me, &key)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let (_, ack) = received.acknowledge();
    b.pairing_step(gruntas_api::sync::PairingStep::Acknowledgement, &ack)
        .unwrap();

    let a = wait(a, Duration::from_secs(30));
    let said = rest(&a_err);
    assert!(a.status.success(), "{said}");
    let listed = checked
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == key.id())
        .unwrap()
        .name
        .clone();
    (listed, said, key.id(), checked.account)
}

/// The signed approver pins `home`'s global config keeps.
fn approver_pins(home: &Path) -> Vec<gruntas_client::add_machine::Pin> {
    let raw: serde_json::Value = std::fs::read(home.join(".gruntas").join("config.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    gruntas_client::add_machine::Pin::read(raw.get(gruntas_client::add_machine::SIGNED_PINS_KEY))
}

/// B06 (onboarding spec D9): the machine pairing a browser pins the approval
/// key that browser's pairing carried, signed with its device key, and keeps
/// the pin apart from the terminal's step-up pins; a browser that carried
/// none is pinned by nothing.
#[test]
fn b06_the_machine_pairing_a_browser_pins_the_approval_key_its_pairing_carried() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("approver-pin");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    let (_, said, bare, account) =
        pair_browser_carrying(&laptop, &api, "Firefox on Linux", "Linux", None);
    assert!(
        approver_pins(&laptop).is_empty(),
        "a pairing that carried no key pins none: {said}"
    );
    // B11 (advisor M1): the yes witnesses the pin, so the question says
    // what it grants: nothing more for a browser that carried no key.
    let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        !flat.contains("approve new machines") && !flat.contains("never adds"),
        "{said}"
    );
    // R-ONB2-13: the reply names the account the laptop is signed in as, for /add's title.
    let email = gruntas_api::Client::new(&api, LAPTOP)
        .verify_key()
        .unwrap()
        .email;
    assert!(!email.is_empty());
    assert_eq!(account.as_deref(), Some(email.as_str()));
    let fp = [0x5Au8; 16];
    let (_, said, browser, _) =
        pair_browser_carrying(&laptop, &api, "Chrome on Linux", "Linux", Some(fp));
    assert!(!said.contains("can't approve"), "{said}");
    let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("This one can also approve new machines you add by a link."),
        "the question says what the yes grants: {said}"
    );
    let pins = approver_pins(&laptop);
    assert_eq!(pins.len(), 1, "{pins:?}");
    let me = keys(&laptop).device().unwrap().unwrap().id().to_string();
    assert_eq!(
        (
            pins[0].machine.as_str(),
            pins[0].device.as_str(),
            pins[0].fingerprint.as_str()
        ),
        (
            me.as_str(),
            browser.to_string().as_str(),
            "5a".repeat(16).as_str()
        )
    );
    assert!(pins.iter().all(|p| p.device != bare.to_string()));
    let raw: serde_json::Value = serde_json::from_slice(
        &std::fs::read(laptop.join(".gruntas").join("config.json")).unwrap(),
    )
    .unwrap();
    assert!(
        raw.get(gruntas_client::approval::PINS_KEY).is_none(),
        "no step-up pin: {raw}"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// B06: a pin this machine can't keep is said in the CLI language (`!`,
/// the client's name, why, one next action), and the pairing stands; pins
/// kept that don't read are never written over.
#[test]
fn b06_a_pin_that_cant_be_kept_is_said_and_the_pairing_stands() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("approver-pin-unkept");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    let config = laptop.join(".gruntas").join("config.json");
    let fp = [0x5Au8; 16];
    // Unwritable: the config is a directory holding a file, which neither
    // reads as a config nor is replaced by one.
    let _ = std::fs::remove_file(&config);
    std::fs::create_dir_all(config.join("held")).unwrap();
    let (_, said, browser, _) =
        pair_browser_carrying(&laptop, &api, "Chrome on Linux", "Linux", Some(fp));
    let warned = "! 'Chrome on Linux' can't approve new machines yet\n  This machine couldn't save its approval key.\n→ To add it again, remove it first:\n    gruntas machines remove 'Chrome on Linux'";
    assert!(said.contains(warned), "{said}");
    assert!(
        served(&api)
            .devices()
            .iter()
            .any(|d| d.id() == browser && d.kind == Kind::Browser),
        "the pairing stands: {said}"
    );
    std::fs::remove_dir_all(&config).unwrap();
    // Pins kept that don't read: said the same, and left as they are.
    std::fs::write(&config, r#"{"approverPins": "not pins"}"#).unwrap();
    let (_, said, _, _) =
        pair_browser_carrying(&laptop, &api, "Firefox on Linux", "Linux", Some(fp));
    assert!(
        said.contains("! 'Firefox on Linux' can't approve new machines yet"),
        "{said}"
    );
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(raw["approverPins"], "not pins", "not written over: {raw}");
    let _ = std::fs::remove_dir_all(&r);
}

/// BC02: a browser pairs by v2 against `devices add`, which asks about "the
/// browser", records it as kind `browser` signed by this machine, and
/// `devices list` shows it so.
#[test]
fn bc02_a_browser_is_added_as_a_browser_and_listed_as_one() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("browser");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    let (_, said) = pair_browser(&laptop, &api, "Firefox on Linux", "Linux");
    assert!(
        said.contains("? Add the client 'Firefox on Linux' (Linux)? [y/n] yes"),
        "{said}"
    );
    let chain = served(&api);
    let listed = chain
        .devices()
        .iter()
        .find(|d| d.name == "Firefox on Linux")
        .expect("the browser is on the list");
    assert_eq!(listed.kind, Kind::Browser);
    let list = wait(
        gruntas(&laptop, &api, LAPTOP, &["devices", "list", "--json"])
            .spawn()
            .unwrap(),
        Duration::from_secs(30),
    );
    let json: serde_json::Value = serde_json::from_slice(&list.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&list.stderr)));
    let kinds: Vec<_> = json["data"]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["name"].as_str().unwrap().to_string(),
                d["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        kinds.contains(&("Firefox on Linux".into(), "browser".into())),
        "{kinds:?}"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// R-ONB2-22 (D22): a second browser of a listed family and OS pairs with a
/// number, which the question shows; Brave pairs as Brave. Nothing tells a
/// browser to rename itself.
#[test]
fn r_onb2_22_a_second_browser_of_the_same_kind_pairs_numbered() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("browser-clash");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    for (name, want) in [
        ("Chrome on macOS", "Chrome on macOS"),
        ("Chrome on macOS", "Chrome on macOS (2)"),
        ("Brave on macOS", "Brave on macOS"),
        ("Chrome on macOS", "Chrome on macOS (3)"),
    ] {
        let (listed, said) = pair_browser(&laptop, &api, name, "macOS");
        assert_eq!(listed, want);
        assert!(
            said.contains(&format!("? Add the client '{want}' (macOS)? [y/n] yes")),
            "{said}"
        );
        assert!(!said.to_lowercase().contains("rename"), "{said}");
        assert!(
            served(&api)
                .devices()
                .iter()
                .any(|d| d.name == want && d.kind == Kind::Browser),
            "{want}"
        );
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// The code is never an argument: `sync join CODE` is refused, saying the
/// code is in the shell's history now, and `devices add` takes none.
#[test]
fn a_code_given_as_an_argument_is_refused() {
    let r = root("argv");
    let out = gruntas(
        &r.join("desktop"),
        "http://127.0.0.1:9/v1",
        DESKTOP,
        &["sync", "join", "K7QF-9M3X"],
    )
    .output()
    .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && err.contains("bad_argument")
            && err.contains("never as an argument"),
        "{err}"
    );
    let out = gruntas(
        &r.join("laptop"),
        "http://127.0.0.1:9/v1",
        LAPTOP,
        &["devices", "add", "desktop"],
    )
    .output()
    .unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("bad_argument"));
    let _ = std::fs::remove_dir_all(&r);
}

/// R-EASE-5: a machine removed from the list cannot bring its old keys
/// back, so `sync join` offers to start it over as a new machine, before any
/// code is typed: yes moves the old device and signing keys aside, never
/// deletes them, and the join goes on with new ones.
#[test]
fn r_ease_5_a_removed_machine_is_offered_a_start_over_and_its_old_keys_move_aside() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("removed");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let key = set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let a_err = lines(&mut a);
    let code = code_shown(&a_err);
    assert!(join(&desktop, &api, &code).status.success());
    assert!(wait(a, Duration::from_secs(30)).status.success());
    let store = keys(&laptop);
    let (device, signing) = (
        store.device().unwrap().unwrap(),
        store.signing_key().unwrap(),
    );
    let chain = served(&api);
    let gone = chain
        .devices()
        .iter()
        .find(|d| d.name == "desktop")
        .unwrap();
    let subject = Subject {
        kind: Kind::Device,
        name: gone.name.clone(),
        os: gone.os.clone(),
        device: gone.device,
        signing: gone.signing,
    };
    let pinned = Chain::verify(&chain_entries(&api), Some(chain.head())).unwrap();
    let (_, remove) = pinned
        .batch(
            &key,
            vec![gruntas_client::device_chain::Change::Remove(subject)],
            device.id(),
            &signing,
            now(),
        )
        .unwrap();
    gruntas_api::Client::new(&api, LAPTOP)
        .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared())
        .append_device_list(&post(&remove))
        .unwrap();
    let old = keys(&desktop).device().unwrap().unwrap().id();

    // Nothing online and nothing open: the start over is still offered and
    // done, and the person is told to run `gruntas machines add` on a machine.
    let nobody = join_as(&desktop, &api, "krowk_sk_pairing#desktop-again", "");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&nobody.stdout),
        String::from_utf8_lossy(&nobody.stderr)
    );
    assert!(
        !nobody.status.success()
            && said
                .contains("? This machine was removed. Start it over as a new machine? [Y/n] yes"),
        "{said}"
    );
    assert!(said.contains("None of your machines is online to show a code. Wake one, or run gruntas on it. Then: gruntas setup") && said.contains("gruntas machines add "), "{said}");
    let aside: Vec<_> = std::fs::read_dir(desktop.join(".gruntas"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".removed-"))
        .collect();
    assert_eq!(
        aside.len(),
        2,
        "the device and signing keys, renamed: {aside:?}"
    );
    let fresh = keys(&desktop).device().unwrap().unwrap().id();
    assert_ne!(fresh, old, "a new device key");

    // With a pairing open it joins as the new machine it started over as.
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add"])
        .spawn()
        .unwrap();
    let code = code_shown(&lines(&mut a));
    let again = join_as(&desktop, &api, "krowk_sk_pairing#desktop-again", &code);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    assert!(wait(a, Duration::from_secs(30)).status.success());
    let names: Vec<_> = served(&api)
        .devices()
        .iter()
        .map(|d| d.name.clone())
        .collect();
    assert!(
        names.iter().filter(|n| *n == "desktop").count() == 1,
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// R-EASE-5, D6: the new machine signs in and asks; the laptop's host reads
/// the request in its presence refresh, opens the pairing and shows its code
/// (here, the daemon's offer); the code is typed on the new machine, which
/// then waits on the laptop's yes. No `devices add`, no code before the
/// pairing exists.
#[test]
fn r_ease_5_a_new_machine_asks_and_the_hosts_code_joins_it() {
    use gruntas_client::protocol::OfferStage;
    use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("asks");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    // The laptop's host: its keys and list as the daemon reads them, its
    // presence refreshed, each request handed to its introductions.
    let store = keys(&laptop);
    let device_key = store.device().unwrap().unwrap();
    let (device, signing_secret) = (
        device_key.id(),
        store.signing_key().unwrap().secret_bytes().to_vec(),
    );
    let signing = move || gruntas_client::e2e::SigningKey::from_secret(&signing_secret).unwrap();
    let (entries, user, chain) = (
        chain_entries(&api),
        store.user_keys().unwrap().unwrap().newest().clone(),
        served(&api),
    );
    let host_api = api.clone();
    let make_signing = signing.clone();
    let host = Introductions::with_timing(
        Box::new(move || {
            Ok(Introducer {
                api: Arc::new(
                    gruntas_api::Client::new(&host_api, LAPTOP)
                        .signed_by(DeviceSigner::new(device, make_signing()).shared()),
                ),
                keys: UserKeys::new(user.clone(), []).unwrap(),
                chain: chain.clone(),
                entries: entries.clone(),
                device,
                key: gruntas_client::e2e::DeviceKey::from_secret(&*device_key.secret_bytes())
                    .unwrap(),
                signing: make_signing(),
                keep: None,
                home: None,
            })
        }),
        Timing {
            poll: Duration::from_millis(50),
            wait: Duration::from_secs(60),
        },
    );
    let stop = Arc::new(AtomicBool::new(false));
    let refresher = {
        let (host, stop, api) = (host.clone(), stop.clone(), api.clone());
        let host_signing = signing.clone();
        std::thread::spawn(move || {
            let c = gruntas_api::Client::new(&api, LAPTOP)
                .signed_by(DeviceSigner::new(device, host_signing()).shared());
            while !stop.load(Ordering::SeqCst) {
                if let Ok(put) = c.put_presence(b"laptop", 30) {
                    host.deliver(&put.pairing_requests);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };

    let mut b = gruntas(&desktop, &api, DESKTOP, &["sync", "join"])
        .spawn()
        .unwrap();
    let b_err = lines(&mut b);
    let code = {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(o) = host.offer().filter(|o| o.stage == OfferStage::Waiting) {
                break o.code;
            }
            assert!(
                Instant::now() < deadline,
                "the host showed no code: {}",
                rest(&b_err)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    b.stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\nn\n").as_bytes())
        .unwrap();
    // The code was the consent: the host adds the desktop asking nothing.
    let b = wait(b, Duration::from_secs(60));
    stop.store(true, Ordering::SeqCst);
    let _ = refresher.join();
    let said = format!("{}{}", String::from_utf8_lossy(&b.stdout), rest(&b_err));
    assert!(b.status.success(), "{said}");
    assert!(said.contains("Asking your other machines to show a code") && said.contains("'laptop' is showing a code for this machine\n→ Type it below. It is in its notification, or run there:\n    gruntas machines") && said.contains("Waiting for laptop…"), "{said}");
    assert!(said.contains("Joined as 'desktop'"), "{said}");
    assert!(served(&api).devices().iter().any(|d| d.name == "desktop"));
    let _ = std::fs::remove_dir_all(&r);
}

/// Slice 09 (R-ALLOC-13, D17): a join ends offering the server, yes by
/// default, and saying the machine takes work from the person's other
/// machines; declined here, so nothing is installed and the decline is
/// recorded (R-SRV-11), and still said.
#[test]
fn alloc_09_a_join_ends_offering_the_host_service_and_saying_it_takes_work() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("offer");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["devices", "add", "--json"])
        .spawn()
        .unwrap();
    let code = code_shown(&lines(&mut a));
    let mut b = gruntas(&desktop, &api, DESKTOP, &["sync", "join"])
        .spawn()
        .unwrap();
    b.stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\nn\n").as_bytes())
        .unwrap();
    let b = wait(b, Duration::from_secs(60));
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&b.stdout),
        String::from_utf8_lossy(&b.stderr)
    );
    assert!(b.status.success(), "{said}");
    assert!(
        said.contains("? Start the server here, so it takes work while you're away? [Y/n] no"),
        "the offer, yes by default: {said}"
    );
    assert!(said.contains("  It takes work from your other machines in trusted repositories.\n  To turn that off:\n    gruntas server accept off"), "{said}");
    assert!(
        said.contains("  Not started. To start it later:\n    gruntas server install"),
        "{said}"
    );
    let config = std::fs::read_to_string(desktop.join(".gruntas/config.json")).unwrap_or_default();
    assert!(config.contains("\"declined\": true"), "{config}");
    let _ = wait(a, Duration::from_secs(30));
    let _ = std::fs::remove_dir_all(&r);
}

/// A browser calling itself `name` on `os`, pairing by `code` with the
/// `devices add` open now: whether the laptop's reply, which carries the
/// person's key, reached it. A pairing the laptop ends is no reply.
fn browser_tries(api: &str, code: &str, name: &str, os: &str) -> bool {
    browser_tries_carrying(api, code, name, os, None)
}

/// `browser_tries`, its pairing carrying `approval`'s fingerprint when given.
fn browser_tries_carrying(
    api: &str,
    code: &str,
    name: &str,
    os: &str,
    approval: Option<[u8; 16]>,
) -> bool {
    use gruntas_api::sync::{Pairing, PairingStep};
    let code = gruntas_client::pairing::PairingCode::parse(code).unwrap();
    let b = gruntas_api::Client::new(api, DESKTOP);
    let user = b.verify_key().unwrap().user_id;
    let open = b.find_open_pairing().unwrap();
    let (key, signing) = (e2e::DeviceKey::generate(), e2e::SigningKey::generate());
    let me = gruntas_client::pairing::NewDevice {
        kind: Kind::Browser,
        device: key.public(),
        signing: signing.public(),
        name: name.into(),
        os: os.into(),
    };
    let a_id = e2e::DeviceId::parse(&open.initiator_device.id).unwrap();
    let binding = gruntas_client::pairing::Binding {
        kind: gruntas_client::pairing::PeerKind::SamePersonDevice,
        user_id: user,
        a_device: a_id,
        b_device: key.id(),
        b_kind: Kind::Browser,
    };
    let (pb, hello) = match approval {
        Some(fp) => {
            gruntas_client::pairing::PairB::start_with_approval(binding, code, me, fp).unwrap()
        }
        None => gruntas_client::pairing::PairB::start(binding, code, me).unwrap(),
    };
    b.pairing_step(PairingStep::Join, &hello).unwrap();
    let field = |f: fn(&Pairing) -> &String| -> Option<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let p = b.show_pairing(&open.id).ok()?;
            if !f(&p).is_empty() {
                return e2e::unhex(f(&p));
            }
            if p.state == "dead" || Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let Some(spake) = field(|p| &p.initiator_message) else {
        return false;
    };
    let (await_reply, confirm) = pb.receive_spake(&spake).unwrap();
    b.pairing_step(PairingStep::Confirmation, &confirm).unwrap();
    let Some(reply) = field(|p| &p.sealed_reply) else {
        return false;
    };
    let (_, ack) = await_reply.receive_reply(&reply).unwrap().acknowledge();
    let _ = b.pairing_step(PairingStep::Acknowledgement, &ack);
    true
}

/// `gruntas machines add` on the laptop at a terminal, with a person at it
/// and no stand-in, and no colour: the terminal and the code it shows.
fn add_at_a_terminal(laptop: &Path, api: &str) -> (pty::Pty, String) {
    let mut c = gruntas(laptop, api, LAPTOP, &["machines", "add"]);
    c.env_remove("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL")
        .env("NO_COLOR", "1");
    let t = pty::Pty::spawn(c, 120, 40);
    assert!(
        t.wait_on_screen("Ctrl-C to stop", Duration::from_secs(30))
            .is_some(),
        "{}",
        t.screen()
    );
    let screen = t.screen();
    let code = screen
        .lines()
        .find_map(|l| l.trim().strip_prefix("Code: "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("no code: {screen}"))
        .to_string();
    (t, code)
}

/// The terminal as it stands: its lines, trimmed, without the blank ones
/// at its end, the code shown as K7QF-9M3X.
fn shown(t: &pty::Pty, code: &str) -> String {
    let screen = t.screen().replace(code, "K7QF-9M3X");
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let end = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    lines[..end].iter().map(|l| format!("{l}\n")).collect()
}

/// One of the code pairing's screens in the CLI language (B13, R-CLI-14),
/// opened by the line typed and held to its golden file in
/// tests/fixtures/screens, where the screen lint holds it
/// (tests/cli_screens.rs). `GRUNTAS_BLESS=1` rewrites it.
fn golden(name: &str, typed: &str, screen: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screens")
        .join(format!("{name}.txt"));
    let text = format!("$ {typed}\n{screen}");
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, &text).unwrap();
    }
    let want = std::fs::read_to_string(&file).unwrap_or_else(|_| {
        panic!(
            "no golden screen {}: run with GRUNTAS_BLESS=1",
            file.display()
        )
    });
    assert_eq!(
        text, want,
        "the {name} screen changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// B13 (the join confirmation is a consent gate): a client gets the
/// person's key only on a typed yes. Enter alone and an answer that is no
/// yes or no ask again; no and Esc add nothing, and the client hears so.
/// The waiting, confirm and refused screens are golden.
#[test]
fn b13_the_confirmation_adds_a_client_only_on_a_yes() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("b13-consent");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    const ASKED: &str = "Add the client 'Firefox on Linux' (Linux)? [y/n]";
    // What is typed, in turns, each after the last was taken; and whether
    // the client is added.
    let cases: [(&[&[u8]], bool); 4] = [
        (&[b"\r", b"n\r"], false),
        (&[b"maybe\r", b"\x1b"], false),
        (&[b"no\r"], false),
        (&[b"y\r"], true),
    ];
    for (i, (typed, added)) in cases.into_iter().enumerate() {
        let (mut t, code) = add_at_a_terminal(&laptop, &api);
        if i == 0 {
            golden(
                "machines-add-waiting",
                "gruntas machines add",
                &shown(&t, &code),
            );
        }
        let tried = std::thread::scope(|s| {
            let browser = s.spawn(|| browser_tries(&api, &code, "Firefox on Linux", "Linux"));
            assert!(
                t.wait_on_screen(ASKED, Duration::from_secs(30)).is_some(),
                "{}",
                t.screen()
            );
            if added {
                golden(
                    "machines-add-confirm",
                    "gruntas machines add",
                    &shown(&t, &code),
                );
            }
            for (n, keys) in typed.iter().enumerate() {
                t.write(keys);
                // Not a yes or a no: asked again, and nothing sent.
                if n + 1 < typed.len() {
                    let again = if *keys == b"\r" {
                        "No default: type y or n"
                    } else {
                        "Type y or n"
                    };
                    assert!(
                        t.wait_on_screen(again, Duration::from_secs(10)).is_some(),
                        "{}",
                        t.screen()
                    );
                    assert!(t.alive(), "{}", t.screen());
                }
            }
            browser.join().unwrap()
        });
        let status = t.wait(Duration::from_secs(30)).expect("machines add ends");
        assert_eq!(tried, added, "case {i}: {}", t.screen());
        assert_eq!(status.success(), added, "case {i}: {}", t.screen());
        let listed = served(&api)
            .devices()
            .iter()
            .any(|d| d.kind == Kind::Browser);
        assert_eq!(listed, added, "case {i}: {}", t.screen());
        if i == 0 {
            golden(
                "machines-add-refused",
                "gruntas machines add",
                &shown(&t, &code),
            );
        }
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// B11 (advisor M1): a browser whose pairing carries an approval key is
/// asked about with what the yes grants, before the question; the screen
/// is golden, where the screen lint holds it.
#[test]
fn b11_the_approver_question_screen_is_golden() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("b11-approver-screen");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    const ASKED: &str = "Add the client 'Chrome on Linux' (Linux)? [y/n]";
    let (mut t, code) = add_at_a_terminal(&laptop, &api);
    let tried = std::thread::scope(|s| {
        let browser = s.spawn(|| {
            browser_tries_carrying(&api, &code, "Chrome on Linux", "Linux", Some([0x5A; 16]))
        });
        assert!(
            t.wait_on_screen(ASKED, Duration::from_secs(30)).is_some(),
            "{}",
            t.screen()
        );
        golden(
            "machines-add-confirm-approver",
            "gruntas machines add",
            &shown(&t, &code),
        );
        t.write(b"y\r");
        browser.join().unwrap()
    });
    assert!(
        tried && t.wait(Duration::from_secs(30)).is_some_and(|s| s.success()),
        "{}",
        t.screen()
    );
    assert_eq!(approver_pins(&laptop).len(), 1);
    let _ = std::fs::remove_dir_all(&r);
}

/// B13: the confirmation's stand-in answers as a person types: only y or
/// yes, in any case, adds the client. Nothing, no, and what a variable
/// may say (1, true) add nothing.
#[test]
fn b13_only_a_typed_yes_adds_a_client() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("b13-yes");
    let laptop = r.join("laptop");
    set_up(&laptop, &api);
    for (answer, added) in [
        ("", false),
        ("n", false),
        ("no", false),
        ("maybe", false),
        ("1", false),
        ("true", false),
        ("yes please", false),
        ("Yes", true),
    ] {
        let before = served(&api).devices().len();
        let mut a = gruntas(&laptop, &api, LAPTOP, &["machines", "add"])
            .env("GRUNTAS_TEST_ANSWERS", answer)
            .spawn()
            .unwrap();
        let a_err = lines(&mut a);
        let code = code_shown(&a_err);
        let tried = browser_tries(&api, &code, &format!("Firefox {}", answer.len()), "Linux");
        let a = wait(a, Duration::from_secs(30));
        let said = rest(&a_err);
        assert_eq!(
            (tried, a.status.success()),
            (added, added),
            "{answer:?}: {said}"
        );
        assert_eq!(
            served(&api).devices().len(),
            before + usize::from(added),
            "{answer:?}: {said}"
        );
    }
    let _ = std::fs::remove_dir_all(&r);
}

/// B13: the new machine's side at a terminal, typed by a person: the code
/// at its prompt, then the server offer, declined. The joined screen is
/// golden, from its ✓.
#[test]
fn b13_the_joined_screen() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("b13-joined");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let mut a = gruntas(&laptop, &api, LAPTOP, &["machines", "add"])
        .spawn()
        .unwrap();
    let code = code_shown(&lines(&mut a));
    let mut c = gruntas(&desktop, &api, DESKTOP, &["sync", "join"]);
    c.env_remove("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL")
        .env("NO_COLOR", "1");
    let mut t = pty::Pty::spawn(c, 120, 40);
    assert!(
        t.wait_on_screen("? Code:", Duration::from_secs(30))
            .is_some(),
        "{}",
        t.screen()
    );
    t.write(format!("{code}\r").as_bytes());
    assert!(
        t.wait_on_screen("Start the server", Duration::from_secs(60))
            .is_some(),
        "{}",
        t.screen()
    );
    t.write(b"n\r");
    // The offer to copy the laptop's accounts (the login copy spec, D7): no.
    assert!(
        t.wait_on_screen("Copy your accounts from laptop", Duration::from_secs(60))
            .is_some(),
        "{}",
        t.screen()
    );
    t.write(b"n\r");
    assert!(
        t.wait(Duration::from_secs(30)).is_some_and(|s| s.success()),
        "{}",
        t.screen()
    );
    assert!(wait(a, Duration::from_secs(30)).status.success());
    let screen = shown(&t, &code);
    let joined = &screen[screen
        .find("✓ Joined")
        .unwrap_or_else(|| panic!("{screen}"))..];
    golden("machines-join-joined", "gruntas sync join", joined);
    let _ = std::fs::remove_dir_all(&r);
}

/// The code `sync join --show-code` shows: `XXXX-XXXX`, in the command
/// that types it on one of the person's machines.
fn own_code_shown(rx: &std::sync::mpsc::Receiver<String>) -> (String, String) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = String::new();
    while Instant::now() < deadline {
        if let Ok(line) = rx.recv_timeout(Duration::from_millis(200)) {
            seen.push_str(&line);
            seen.push('\n');
            if let Some(code) = line.trim().strip_prefix("gruntas machines add ") {
                return (code.to_string(), seen);
            }
        }
    }
    panic!("`gruntas sync join` showed no code of its own:\n{seen}");
}

/// B10 (D13, D21): asked to (`--show-code`), the new machine shows its own
/// code, and `gruntas machines add <code>` typed on one of the person's
/// runs A's side with it: B joins, holding the user key, and A asks
/// nothing, the code being the consent.
#[test]
fn b10_a_typed_code_joins_b() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("typed");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    let key = set_up(&laptop, &api);

    let mut b = gruntas(&desktop, &api, DESKTOP, &["sync", "join", "--show-code"])
        .spawn()
        .unwrap();
    let b_err = lines(&mut b);
    let (code, screen) = own_code_shown(&b_err);
    assert!(code.len() == 9 && code.as_bytes()[4] == b'-', "{code}");
    assert!(
        screen.contains(&format!(
            "Code: {code}\n→ On one of your machines, run:\n    gruntas machines add {code}"
        )),
        "{screen}"
    );
    let a = gruntas(&laptop, &api, LAPTOP, &["machines", "add", &code, "--json"])
        .spawn()
        .unwrap();
    let a = wait(a, Duration::from_secs(60));
    let a_said = format!(
        "{}{}",
        String::from_utf8_lossy(&a.stdout),
        String::from_utf8_lossy(&a.stderr)
    );
    assert!(a.status.success(), "{a_said}");
    assert!(
        a_said.contains("Waiting for the machine showing that code") && !a_said.contains("Code: "),
        "A shows no code of its own: {a_said}"
    );
    let added: serde_json::Value = serde_json::from_slice(&a.stdout).unwrap();
    assert_eq!(added["data"]["name"], "desktop", "{a_said}");
    b.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let b = wait(b, Duration::from_secs(60));
    let b_said = format!("{}{}", String::from_utf8_lossy(&b.stdout), rest(&b_err));
    assert!(
        b.status.success() && b_said.contains("Joined as 'desktop'"),
        "{b_said}"
    );
    assert_eq!(
        *keys(&desktop).user_keys().unwrap().unwrap().newest(),
        key,
        "the desktop holds the laptop's user key"
    );
    assert!(
        served(&api)
            .devices()
            .iter()
            .any(|d| d.name == "desktop" && d.kind == Kind::Device)
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// B10: a code typed on A that is not the one B shows adds nothing, and B,
/// its code spent, keeps nothing.
#[test]
fn b10_a_wrong_typed_code_adds_nothing() {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let r = root("typedwrong");
    let (laptop, desktop) = (r.join("laptop"), r.join("desktop"));
    set_up(&laptop, &api);
    let mut b = gruntas(&desktop, &api, DESKTOP, &["sync", "join", "--show-code"])
        .spawn()
        .unwrap();
    let b_err = lines(&mut b);
    let (code, _) = own_code_shown(&b_err);
    let wrong = if code.starts_with('A') { "B" } else { "A" }.to_string() + &code[1..];
    let a = wait(
        gruntas(&laptop, &api, LAPTOP, &["machines", "add", &wrong])
            .spawn()
            .unwrap(),
        Duration::from_secs(60),
    );
    let a_said = String::from_utf8_lossy(&a.stderr);
    assert!(
        !a.status.success() && a_said.contains("The code did not check, nothing was added"),
        "{a_said}"
    );
    let b = wait(b, Duration::from_secs(60));
    assert!(!b.status.success(), "{}", rest(&b_err));
    assert!(
        keys(&desktop).user_keys().unwrap().is_none(),
        "the desktop keeps nothing"
    );
    assert_eq!(
        served(&api)
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Device)
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&r);
}

/// B10 (D21): the code is typed by the person at a terminal; a script is
/// refused before anything is read.
#[test]
fn b10_a_code_typed_off_a_terminal_is_refused() {
    let r = root("typedagent");
    let out = gruntas(
        &r.join("laptop"),
        "http://127.0.0.1:9/v1",
        LAPTOP,
        &["machines", "add", "K7QF-9M3X"],
    )
    .env_remove("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL")
    .output()
    .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("A code is typed by you, at a terminal"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&r);
}
