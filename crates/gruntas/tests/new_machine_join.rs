//! B04 (the onboarding-link spec, D7 steps 1, 2 and 7, D10, D14, D18;
//! R-ONB2-11, R-ONB2-21): `gruntas setup` on a machine that isn't signed in
//! prints the add link, asks nothing, and joins once one of the person's
//! machines adds it, against the stand-in registry. The adding machine (A)
//! is played here as B03's path will run it: the browser's claim, today's
//! pairing opened for the link's route with B's own code
//! (`PairA::with_code`), the chain posted and B's keyless sign-in approved.
//!
//! B01's pending stubs for these (`add_by_link.rs`, b04_* and
//! b11_hostile_withheld_request_order_or_chain) are these tests.

#![cfg(all(feature = "harness", unix))]

#[path = "common/device_list.rs"]
mod device_list;
#[path = "common/plugins.rs"]
mod plugins;
#[path = "common/pty.rs"]
mod pty;

use device_list::People;
use gruntas_api::Client;
use gruntas_api::sync::{ListPost, Pairing, PairingStep};
use gruntas_client::add_link::{self, Fragment};
use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::keystore::Keystore;
use gruntas_client::pairing::{Expected, PairA, PairingCode};
use gruntas_client::pairing_join::Field;
use gruntas_client::user_key::UserKeys;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_b04#laptop";
const WAIT: Duration = Duration::from_secs(60);

/// The stand-in, its clock `shift` ms ahead when a test moves it.
fn registry() -> (gruntas_devregistry::Running, String, Arc<AtomicI64>) {
    let shift = Arc::new(AtomicI64::new(0));
    let config = gruntas_devregistry::Config {
        clock: Some(gruntas_devregistry::shifted_clock(shift.clone())),
        ..Default::default()
    };
    let r = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), config).unwrap();
    let api = format!("{}/v1", r.url());
    (r, api, shift)
}

/// The person: a laptop on their list, and a browser of theirs that claims
/// links. `online` puts the laptop's presence up.
struct Person {
    people: People,
    laptop: Keystore,
    browser: (DeviceKey, SigningKey),
}

fn person(root: &Path, api: &str, online: bool) -> Person {
    let laptop = Keystore::new(&root.join("laptop"));
    laptop.device_key().unwrap();
    laptop.signing_key().unwrap();
    let mut people = People::default();
    people.enlist(&laptop, "laptop");
    people.publish(api, TOKEN);
    let browser = (DeviceKey::generate(), SigningKey::generate());
    people.enlist_browser("Firefox", browser.0.public(), browser.1.public());
    people.publish(api, TOKEN);
    if online {
        people
            .client(api, TOKEN, 0)
            .put_presence(b"laptop", 120)
            .unwrap();
    }
    Person {
        people,
        laptop,
        browser,
    }
}

impl Person {
    fn a(&self, api: &str) -> Client {
        self.people.client(api, TOKEN, 0)
    }

    /// The browser's armed click: the request claimed for the person; its
    /// sign-in's code, which the adding machine approves.
    fn claims(&self, api: &str, route: &str) -> String {
        let signer = DeviceSigner::new(
            self.browser.0.id(),
            SigningKey::from_secret(&*self.browser.1.secret_bytes()).unwrap(),
        )
        .shared();
        let browser = Client::new(api, &device_list::key(TOKEN, "browser")).signed_by(signer);
        let claimed = browser.claim_pairing_link(route).unwrap();
        claimed["pairing_link"]["sign_in"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The adding machine's open, as B03's registry allows it: the machine
    /// claim the request keeps (B03's, here unsigned: the stand-in keeps it
    /// as sent), then the pairing only that machine opens. Every test opens
    /// a link pairing through this, so none opens without a claim.
    fn claims_and_opens(&self, api: &str, route: &str) -> Pairing {
        let a = self.a(api);
        let me = self.laptop.device().unwrap().unwrap().id().to_string();
        a.claim_add_link(route, &serde_json::json!({ "machine": me, "act": "a".repeat(64), "signature": "c".repeat(128) })).unwrap();
        a.open_link_pairing(route).unwrap()
    }
}

/// How far the adding machine goes: all the way, or stopping short.
#[derive(PartialEq, Clone, Copy)]
enum A {
    Adds,
    /// Claimed, and no machine opens the pairing (the order withheld).
    NoPairing,
    /// Paired and replied, and the chain never posted nor the sign-in
    /// approved (the chain withheld).
    NoChain,
    /// A pairing opened by one that does not hold B's code: its answer is
    /// well formed, and nothing it says can be authenticated.
    WrongCode,
    /// Answers B's hello late in the code's life, then never replies.
    Stalls,
}

fn wait_for(a: &Client, id: &str, field: Field) -> Vec<u8> {
    let until = Instant::now() + WAIT;
    loop {
        let p: Pairing = a.show_pairing(id).unwrap();
        if let Some(b) = field.blob(&p) {
            return b;
        }
        assert!(Instant::now() < until, "no {field:?} came");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A's side of an approved add: the claim, the pairing for the route with
/// B's code, B signed on under its name, and B's sign-in approved.
fn adds(p: &Person, api: &str, link: &str, b_home: &Path, how: A) {
    let fragment =
        Fragment::parse(link.split_once('#').unwrap().1).expect("the link's fragment reads");
    let sign_in = p.claims(api, fragment.route.as_str());
    if how == A::NoPairing {
        return;
    }
    let a = p.a(api);
    let opened = p.claims_and_opens(api, fragment.route.as_str());
    // B's keys, name and OS, as the approved act names them.
    let b = Keystore::new(&b_home.join(".gruntas"));
    let (b_device, b_signing) = (b.device().unwrap().unwrap(), b.signing_key().unwrap());
    let expect = Expected {
        key_hash: add_link::key_hash(&b_device.public(), &b_signing.public())
            .as_str()
            .to_owned(),
        name: "studio".into(),
        os: os_name().into(),
    };
    let a_device = p.laptop.device().unwrap().unwrap();
    let a_signing = p.laptop.signing_key().unwrap();
    let user = a.verify_key().unwrap();
    let code = if how == A::WrongCode {
        PairingCode::generate()
    } else {
        fragment.code
    };
    let pair = PairA::with_code(user.user_id.clone(), a_device.id(), code, expect).unwrap();
    let hello = wait_for(&a, &opened.id, Field::JoinerMessage);
    let (await_confirm, spake) = pair.receive_hello(&hello).unwrap();
    if how == A::Stalls {
        std::thread::sleep(Duration::from_millis(2500));
    }
    a.pairing_step(PairingStep::Answer, &spake).unwrap();
    let confirmation = wait_for(&a, &opened.id, Field::JoinerConfirmation);
    if how == A::Stalls {
        return;
    }
    if how == A::WrongCode {
        assert!(
            await_confirm.receive_confirm(&confirmation).is_err(),
            "another code's MAC never checks"
        );
        return;
    }
    let confirmed = await_confirm
        .receive_confirm(&confirmation)
        .expect("B's MAC covers the approved keys, name and OS");
    let new = confirmed.device().clone();
    let chain: &Chain = p.people.chain();
    let keys = UserKeys::new(p.people.user().clone(), []).unwrap();
    let subject = Subject {
        kind: Kind::Device,
        name: new.name.clone(),
        os: new.os.clone(),
        device: new.device,
        signing: new.signing,
    };
    let (next, batch) = chain
        .batch(
            keys.newest(),
            vec![Change::Add(subject)],
            a_device.id(),
            &a_signing,
            jiff::Timestamp::now().as_second() as u64,
        )
        .unwrap();
    let wrapped = batch
        .wraps
        .iter()
        .find(|(d, _)| *d == new.id())
        .map(|(_, w)| w.clone())
        .unwrap();
    let mut all = p.people.entries().to_vec();
    all.extend(batch.entries.iter().cloned());
    let payload = gruntas_client::pairing_payload::seal(
        &all,
        &keys,
        next.generation(),
        &wrapped,
        &a_signing.public(),
        None,
        false,
        &[],
    );
    let (await_ack, reply) = confirmed.approve(&payload).unwrap();
    a.pairing_step(PairingStep::Reply, &reply).unwrap();
    let ack = wait_for(&a, &opened.id, Field::JoinerAck);
    await_ack.receive_ack(&ack).unwrap();
    if how == A::NoChain {
        return;
    }
    let post = ListPost {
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
    };
    a.append_device_list(&post).unwrap();
    let expires_at = jiff::Timestamp::now().as_second() as u64 + 300;
    let signature = gruntas_client::enrol::sign_approval(
        &a_signing,
        &sign_in,
        new.id(),
        &user.workspace,
        expires_at,
    )
    .unwrap();
    a.approve_cli_authorization(&sign_in, &new.id().to_string(), expires_at, &signature)
        .unwrap();
}

fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

/// B's home: the fake `claude`, signed in, `codex` and `pi`, with the gruntas plugin current
/// (so setup at a terminal asks nothing), the server declined (no service
/// manager of this machine's is touched), and a browser opener that only
/// notes the page.
struct Home {
    root: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("b04-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home/.gruntas", "bin", "laptop"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(
            root.join("home/.gruntas/config.json"),
            "{\"server\": {\"declined\": true}}\n",
        )
        .unwrap();
        // Every harness, so setup never runs this machine's own: a real
        // `codex` or `pi` goes to the network for the plugin.
        for (fake, to) in [
            (
                "../gruntas-harness/tests/fixtures/claude/fake-claude",
                "claude",
            ),
            (
                "../gruntas-harness/tests/fixtures/codex/fake-codex",
                "codex",
            ),
            ("tests/fixtures/setup/fake-pi", "pi"),
        ] {
            std::os::unix::fs::symlink(
                Path::new(env!("CARGO_MANIFEST_DIR")).join(fake),
                root.join("bin").join(to),
            )
            .unwrap();
        }
        std::fs::create_dir_all(root.join("home/.claude")).unwrap();
        std::fs::write(root.join("home/.claude/fake-login"), "").unwrap();
        plugins::install_current(&root.join("home"));
        for opener in ["open", "xdg-open"] {
            let stub = root.join("bin").join(opener);
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\necho \"$1\" >> {}\n",
                    root.join("opened.log").display()
                ),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Home {
            root: root.canonicalize().unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn setup(&self, api: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(["setup"])
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", self.home())
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            // A display (Linux's word for one): the laptop's screen.
            .env("DISPLAY", ":99")
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", api)
            .env("GRUNTAS_DEVICE_NAME", "studio")
            .env(
                "GRUNTAS_TAILSCALE_SOCKET",
                self.root.join("no-tailscale.sock"),
            )
            .env("GRUNTAS_TEST_ADD_LINK_POLL_MS", "100")
            .env("GRUNTAS_TEST_ROOT", "0")
            .env("GRUNTAS_TEST_CONTAINER", "0")
            .current_dir(&self.root);
        c
    }

    fn headless(&self, api: &str) -> Command {
        let mut c = self.setup(api);
        c.env("SSH_CONNECTION", "x 1 y 2");
        c
    }

    fn keys(&self) -> Keystore {
        Keystore::new(&self.home().join(".gruntas"))
    }

    fn signed_in(&self) -> bool {
        std::fs::read_to_string(self.home().join(".gruntas/credentials.json"))
            .is_ok_and(|c| c.contains("token"))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The link the screen shows.
fn link_on(t: &pty::Pty) -> String {
    t.wait_for("https://gruntas.com/add#", WAIT)
        .expect("the link is printed");
    // Read once the line is whole.
    std::thread::sleep(Duration::from_millis(300));
    let text = t.text();
    let at = text.find("https://gruntas.com/add#").unwrap();
    text[at..].split_whitespace().next().unwrap().to_owned()
}

/// A screen as a golden holds it: carriage returns gone, the link's random
/// parts and this machine's OS hidden.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for line in text.replace('\r', "").lines() {
        let line = match line.find("https://gruntas.com/add#") {
            Some(at) => format!(
                "{}https://gruntas.com/add#<route>-<code>-<key>",
                &line[..at]
            ),
            None => line.to_owned(),
        };
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Held to its golden screen, which `GRUNTAS_BLESS=1` rewrites; the screens
/// lint (`cli_screens.rs`) reads every file there.
fn golden(name: &str, typed: &str, said: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screens")
        .join(format!("{name}.txt"));
    let text = format!("$ {typed}\n{}", plain(said));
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
    let lint =
        gruntas::output::screen::lint_kind(&text, gruntas::output::screen::Kind::of_file(name));
    assert!(lint.is_empty(), "{name}: {lint:?}");
}

/// `text` with the QR of `link` in it as a golden holds it: the link's
/// random parts can't be hidden in its modules, so, once it is checked to
/// be that link's QR, it is drawn again for a link as long with each of
/// them an `x`, which a QR the same size holds.
fn qr_as_held(text: &str, link: &str) -> String {
    let (text, real) = (plain(text), gruntas::cli::qr(link) + "\n");
    assert!(text.contains(&real), "the QR is the link's:\n{text}");
    let (at, random) = link.split_once('#').unwrap();
    let held = format!(
        "{at}#{}",
        random
            .chars()
            .map(|c| if c == '-' { c } else { 'x' })
            .collect::<String>()
    );
    text.replace(&real, &(gruntas::cli::qr(&held) + "\n"))
}

/// What the link part of setup said: from the add line on.
fn link_part(text: &str) -> String {
    let text = plain(text);
    text[text.find("Add this machine").expect("the add line")..].to_owned()
}

#[test]
fn b04_b_prints_the_link_joins_and_names_the_account() {
    let (_r, api, _) = registry();
    let b = Home::new("joins");
    let p = person(&b.root, &api, true);
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let link = link_on(&t);
    // The opener is started, not waited on.
    let until = Instant::now() + WAIT;
    while !std::fs::read_to_string(b.root.join("opened.log"))
        .unwrap_or_default()
        .contains(&link)
    {
        assert!(Instant::now() < until, "the browser opens on the link");
        std::thread::sleep(Duration::from_millis(50));
    }
    adds(&p, &api, &link, &b.home(), A::Adds);
    t.wait_for("joined", WAIT)
        .unwrap_or_else(|| panic!("B never said it joined:\n{}", t.text()));
    let status = t.wait(WAIT).expect("setup ends once it joined");
    let text = t.text();
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("Approve in the browser that just opened:"),
        "{text}"
    );
    assert!(
        text.contains("Waiting… works once, for 10 minutes."),
        "{text}"
    );
    assert!(
        text.contains("✓ Approved. 'laptop' is adding this machine…"),
        "{text}"
    );
    let joined = text.lines().find(|l| l.contains("joined")).unwrap().trim();
    assert!(
        joined.starts_with("✓ 'studio' joined ") && joined.ends_with("'s machines."),
        "{joined}"
    );
    // Joined: the person's user key, a sign-in of its own, and the list
    // that adds exactly it.
    assert!(
        b.keys().user_keys().unwrap().is_some(),
        "B holds the user key"
    );
    assert!(b.signed_in(), "B collected its key");
    let list = p.a(&api).device_list_all().unwrap();
    assert_eq!(
        list.entries.len(),
        p.people.chain().head().seq as usize + 2,
        "one entry adds B"
    );
    golden("setup-link-laptop", "gruntas setup", &link_part(&text));
}

#[test]
fn b04_headless_nothing_online_and_expiry_screens() {
    // A registry each: one person's list a registry.
    let (_r, api, _) = registry();

    // Headless, on a terminal wide and tall enough: the link, then a QR.
    let b = Home::new("headless");
    let _p = person(&b.root, &api, true);
    let mut t = pty::Pty::spawn(b.headless(&api), 100, 60);
    let link = link_on(&t);
    t.wait_for("Waiting…", WAIT).unwrap();
    let text = t.text();
    assert!(
        text.contains("Open on a phone or browser you use gruntas on:"),
        "{text}"
    );
    assert!(
        text.contains('▀') || text.contains('▄'),
        "a QR follows the link:\n{text}"
    );
    assert!(
        !b.root.join("opened.log").exists(),
        "no browser is opened headless"
    );
    // The QR is not counted toward the 12 lines (decision 01a28525).
    golden(
        "setup-link-headless-qr",
        "gruntas setup",
        &link_part(&qr_as_held(&text, &link)),
    );
    t.hang_up();
    drop(t);
    assert!(link.starts_with("https://gruntas.com/add#"));
    // Where the QR doesn't fit, the link alone: the screen as held.
    let (_r, api, _) = registry();
    let b = Home::new("headless-small");
    let _p = person(&b.root, &api, true);
    let mut t = pty::Pty::spawn(b.headless(&api), 80, 24);
    link_on(&t);
    t.wait_for("Waiting…", WAIT).unwrap();
    let text = t.text();
    assert!(!text.contains('▀'), "{text}");
    golden("setup-link-headless", "gruntas setup", &link_part(&text));
    t.hang_up();
    drop(t);

    // Claimed with none of the person's machines online: B names them,
    // says where to look, and leaves the wait to its server.
    let (_r, api, _) = registry();
    let b = Home::new("offline");
    let p = person(&b.root, &api, false);
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let link = link_on(&t);
    adds(&p, &api, &link, &b.home(), A::NoPairing);
    let status = t
        .wait(WAIT)
        .expect("setup returns, the server holding the wait");
    let text = t.text();
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(
        text.contains("Waiting for 'laptop' to come online."),
        "{text}"
    );
    assert!(text.contains("    gruntas status"), "{text}");
    golden("setup-link-offline", "gruntas setup", &link_part(&text));

    // Nobody approves it in its ten minutes: the one line, and how to start
    // again. (The stand-in's clock is moved past them.)
    let (_r, api, shift) = registry();
    let b = Home::new("expired");
    let _p = person(&b.root, &api, true);
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    link_on(&t);
    shift.store(11 * 60 * 1000, Ordering::SeqCst);
    let status = t.wait(WAIT).expect("setup ends at expiry");
    shift.store(0, Ordering::SeqCst);
    let text = t.text();
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(
        text.contains("✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup")
            || plain(&text)
                .contains("✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup"),
        "{text}"
    );
    golden("setup-link-expired", "gruntas setup", &link_part(&text));
    assert!(
        !b.home().join(".gruntas/add-link.json").exists(),
        "the spent wait is gone"
    );
}

#[test]
fn b04_closed_stdin_is_never_read() {
    let (_r, api, _) = registry();
    let b = Home::new("stdin");
    let _p = person(&b.root, &api, true);
    // Closed: the link and the agent's line, and setup returns at once.
    let out = b.setup(&api).stdin(Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(3),
        "{said}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains("https://gruntas.com/add#")
            && said.contains("Agent: show the person the link as printed"),
        "{said}"
    );
    // Open and never written to: a read would block, and setup still
    // returns.
    let mut child = b
        .setup(&api)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let held = child.stdin.take();
    let until = Instant::now() + WAIT;
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < until, "setup waited on stdin");
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(held);
    assert_eq!(status.code(), Some(3));
}

/// R-ONB2-19 (B01's parked case): a withheld request, order or chain adds
/// nothing, and B says so at expiry.
#[test]
fn b11_hostile_withheld_request_order_or_chain() {
    for how in [
        None,
        Some(A::NoPairing),
        Some(A::NoChain),
        Some(A::WrongCode),
    ] {
        let (_r, api, shift) = registry();
        let b = Home::new(&format!("withheld-{}", how.map_or(0, |h| h as u8 + 1)));
        let p = person(&b.root, &api, true);
        let mut setup = b.setup(&api);
        setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "3");
        let mut t = pty::Pty::spawn(setup, 100, 40);
        let link = link_on(&t);
        let before = p.a(&api).device_list_all().unwrap().entries.len();
        match how {
            // The request withheld: never shown, never claimed.
            None => shift.store(11 * 60 * 1000, Ordering::SeqCst),
            Some(how) => adds(&p, &api, &link, &b.home(), how),
        }
        let status = t
            .wait(WAIT)
            .unwrap_or_else(|| panic!("B never gave up:\n{}", t.text()));
        shift.store(0, Ordering::SeqCst);
        let text = plain(&t.text());
        assert_eq!(status.code(), Some(3), "{text}");
        assert!(!text.contains("joined"), "{text}");
        // D18: ✓ only once true. Before A's reply is authenticated, B says
        // nobody approved anything; after it, that it was approved and not
        // added, never that nobody approved it.
        if how == Some(A::NoChain) {
            assert!(
                text.contains("✓ Approved. 'laptop' is adding this machine…"),
                "{text}"
            );
            assert!(
                text.contains(
                    "✗ Approved, but this machine was not added. Start again:\n    gruntas setup"
                ),
                "{text}"
            );
            assert!(!text.contains("Nobody approved"), "{text}");
        } else {
            assert!(
                text.contains(
                    "✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup"
                ),
                "{text}"
            );
            assert!(!text.contains("Approved"), "{text}");
        }
        assert!(b.keys().user_keys().unwrap().is_none(), "nothing kept");
        assert!(!b.signed_in(), "no key collected");
        assert_eq!(
            p.a(&api).device_list_all().unwrap().entries.len(),
            before,
            "no device added"
        );
    }
}

/// A registry that lies about the request's life: every `expires_at` it
/// says about a pairing link is `said` (empty, or years away), and the
/// request stays open as long as the stand-in keeps it.
fn lying_about_expiry(upstream: &str, said: &'static str) -> String {
    proxy(upstream, move |path, _, body| {
        if path.contains("/pairing_links")
            && let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(body)
        {
            lie(&mut v, said);
            *body = serde_json::to_vec(&v).unwrap();
        }
    })
}

/// A registry that hands over the sign-in A approved and never binds the
/// key to B: `PUT /key/device` is refused, as for a machine not listed.
fn never_binding_the_key(upstream: &str) -> String {
    proxy(upstream, |path, head, body| {
        if path.ends_with("/key/device") {
            *head = "HTTP/1.1 409 Conflict\r\nContent-Type: application/json".into();
            *body =
                br#"{"error": {"code": "device_not_listed", "message": "not listed"}}"#.to_vec();
        }
    })
}

/// A proxy in front of the stand-in, one request a connection, each answer
/// passed through `f` (the request's path, the answer's head without its
/// length, its body).
fn proxy(
    upstream: &str,
    f: impl Fn(&str, &mut String, &mut Vec<u8>) + Send + Sync + 'static,
) -> String {
    let f = Arc::new(f);
    use std::io::{Read, Write};
    let up = upstream
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let (up, f) = (up.clone(), f.clone());
            std::thread::spawn(move || {
                let mut client = client;
                let Some((head, body)) = read_message(&mut client) else {
                    return;
                };
                let path = head.split_whitespace().nth(1).unwrap_or("").to_owned();
                let head: String = head
                    .split("\r\n")
                    .filter(|l| !l.to_ascii_lowercase().starts_with("connection:"))
                    .map(|l| format!("{l}\r\n"))
                    .collect();
                let mut server = std::net::TcpStream::connect(&up).unwrap();
                server
                    .write_all(format!("{head}Connection: close\r\n\r\n").as_bytes())
                    .unwrap();
                server.write_all(&body).unwrap();
                let mut answer = Vec::new();
                server.read_to_end(&mut answer).unwrap();
                let at = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                let (mut head, mut body) = (
                    String::from_utf8_lossy(&answer[..at]).into_owned(),
                    answer[at + 4..].to_vec(),
                );
                f(&path, &mut head, &mut body);
                let kept: String = head
                    .split("\r\n")
                    .filter(|l| {
                        !l.to_ascii_lowercase().starts_with("content-length:")
                            && !l.to_ascii_lowercase().starts_with("connection:")
                    })
                    .map(|l| format!("{l}\r\n"))
                    .collect();
                let _ = client.write_all(
                    format!(
                        "{kept}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                );
                let _ = client.write_all(&body);
            });
        }
    });
    format!("http://{addr}/v1")
}

/// Every `expires_at` in `v` made `said`.
fn lie(v: &mut serde_json::Value, said: &str) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                if k == "expires_at" && v.is_string() {
                    *v = serde_json::Value::String(said.into());
                } else {
                    lie(v, said);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|v| lie(v, said)),
        _ => {}
    }
}

/// One HTTP message's head (without its blank line) and body.
fn read_message(s: &mut std::net::TcpStream) -> Option<(String, Vec<u8>)> {
    use std::io::Read;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&buf[..buf.len() - 4]).into_owned();
    let len = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|n| n.trim().parse::<usize>().unwrap_or(0))
        })
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).ok()?;
    Some((head, body))
}

/// R-ONB2-19: the sign-in approved and B's entry never bound (never
/// listed, or the claim refused): the join adds nothing to B, and B is
/// not signed in, so the next setup still adds it by link.
#[test]
fn b11_hostile_sign_in_approved_entry_never_listed() {
    let (_r, honest, _) = registry();
    let api = never_binding_the_key(&honest);
    let b = Home::new("never-listed");
    let p = person(&b.root, &honest, true);
    let mut setup = b.setup(&api);
    setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "5");
    let mut t = pty::Pty::spawn(setup, 100, 40);
    let link = link_on(&t);
    adds(&p, &honest, &link, &b.home(), A::Adds);
    let status = t
        .wait(WAIT)
        .unwrap_or_else(|| panic!("B never gave up:\n{}", t.text()));
    let text = plain(&t.text());
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(
        text.contains(
            "✗ Approved, but this machine was not added. Start again:\n    gruntas setup"
        ),
        "{text}"
    );
    assert!(
        !text.contains("joined") && !text.contains("Nobody approved"),
        "{text}"
    );
    assert!(
        !b.signed_in(),
        "no credentials kept for a key never bound to B"
    );
    assert!(
        b.keys().user_keys().unwrap().is_none(),
        "the user key forgotten"
    );
}

/// D14, D21: the code's life holds A's two messages together. An A that
/// answers late and never replies is waited for until the code's life is
/// over, not ten minutes again for the second message.
#[test]
fn b04_a_stalling_join_ends_with_the_codes_life() {
    let (_r, api, _) = registry();
    let b = Home::new("stalls");
    let p = person(&b.root, &api, true);
    let mut setup = b.setup(&api);
    setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "4");
    let mut t = pty::Pty::spawn(setup, 100, 40);
    let link = link_on(&t);
    let claimed = Instant::now();
    adds(&p, &api, &link, &b.home(), A::Stalls);
    let status = t
        .wait(WAIT)
        .unwrap_or_else(|| panic!("B never gave up:\n{}", t.text()));
    let took = claimed.elapsed();
    let text = plain(&t.text());
    assert_eq!(status.code(), Some(3), "{text}");
    // Four seconds from the claim, and some to say so; a wait for each of
    // A's messages would have run past six.
    assert!(
        took < Duration::from_millis(5500),
        "B waited {took:?} past the code's life:\n{text}"
    );
    assert!(
        text.contains("✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup"),
        "{text}"
    );
    assert!(
        b.keys().user_keys().unwrap().is_none() && !b.signed_in(),
        "nothing kept"
    );
}

/// The key bound to B, and its sign-in not kept on B's disk (the
/// credentials file can't be written): B says so, not that nobody approved
/// it, and keeps no user key.
#[test]
fn b04_a_sign_in_that_cannot_be_kept_is_said() {
    let (_r, api, _) = registry();
    let b = Home::new("unkept");
    let p = person(&b.root, &api, true);
    let mut setup = b.setup(&api);
    setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "5");
    let mut t = pty::Pty::spawn(setup, 100, 40);
    let link = link_on(&t);
    // A directory where the credentials go: every write of them fails.
    std::fs::create_dir_all(b.home().join(".gruntas/credentials.json/x")).unwrap();
    adds(&p, &api, &link, &b.home(), A::Adds);
    let status = t
        .wait(WAIT)
        .unwrap_or_else(|| panic!("B never gave up:\n{}", t.text()));
    let text = plain(&t.text());
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(
        text.contains(
            "✗ Added, but this machine could not keep its sign-in. Start again:\n    gruntas setup"
        ),
        "{text}"
    );
    assert!(
        !text.contains("joined") && !text.contains("Nobody approved"),
        "{text}"
    );
    assert!(
        b.keys().user_keys().unwrap().is_none(),
        "the user key forgotten"
    );
    assert!(
        !b.home().join(".gruntas/add-link.json").exists(),
        "the spent wait is gone"
    );
}

/// D14, D21, R-ONB2-19: a claim first seen after B's own ten minutes (the
/// machine asleep as they passed) never starts the clock again. B, stopped
/// while its wait is open, wakes past them to a registry that says
/// `claimed` with a pairing open for its route: it expires, keeps nothing,
/// and never says hello with the lapsed code.
#[test]
fn b04_hostile_late_claim_never_restarts_the_clock() {
    let (_r, api, _) = registry();
    let b = Home::new("late-claim");
    let p = person(&b.root, &api, true);
    let mut setup = b.setup(&api);
    setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "2");
    let mut t = pty::Pty::spawn(setup, 100, 40);
    let link = link_on(&t);
    let pid = t.child.id() as i32;
    // SAFETY: signals to our own child.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    std::thread::sleep(Duration::from_secs(3));
    let fragment = Fragment::parse(link.split_once('#').unwrap().1).unwrap();
    p.claims(&api, fragment.route.as_str());
    let a = p.a(&api);
    let opened = p.claims_and_opens(&api, fragment.route.as_str());
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
    let status = t
        .wait(WAIT)
        .unwrap_or_else(|| panic!("B never gave up:\n{}", t.text()));
    let text = plain(&t.text());
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(
        text.contains("✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup"),
        "{text}"
    );
    assert!(
        !b.home().join(".gruntas/add-link.json").exists(),
        "the lapsed wait is gone"
    );
    // Joined, B would have said hello and, unanswered, ended the pairing.
    let pairing: Pairing = a
        .show_pairing(&opened.id)
        .unwrap_or_else(|e| panic!("B joined with a lapsed code and ended the pairing: {e:?}"));
    assert!(
        pairing.joiner_message.is_empty(),
        "B said hello with a lapsed code"
    );
    assert!(
        b.keys().user_keys().unwrap().is_none() && !b.signed_in(),
        "nothing kept"
    );
}

/// D14, D21: the code's ten minutes are B's own. A registry that keeps the
/// request open with no `expires_at`, or one years away, is not waited on
/// past them: B expires on its own clock and keeps nothing.
#[test]
fn b04_hostile_registry_never_expires_the_request() {
    for said in ["", "2999-01-01T00:00:00Z"] {
        let (_r, honest, _) = registry();
        let api = lying_about_expiry(&honest, said);
        let b = Home::new(&format!("never-expires-{}", said.len()));
        let _p = person(&b.root, &honest, true);
        let mut setup = b.setup(&api);
        setup.env("GRUNTAS_TEST_ADD_LINK_SECS", "3");
        let mut t = pty::Pty::spawn(setup, 100, 40);
        link_on(&t);
        let status = t
            .wait(WAIT)
            .unwrap_or_else(|| panic!("B waited on the registry's word:\n{}", t.text()));
        let text = plain(&t.text());
        assert_eq!(status.code(), Some(3), "{text}");
        assert!(
            text.contains("✗ Nobody approved it in 10 minutes. Start again:\n    gruntas setup"),
            "{text}"
        );
        assert!(
            !b.home().join(".gruntas/add-link.json").exists(),
            "the spent wait is gone"
        );
        assert!(
            b.keys().user_keys().unwrap().is_none() && !b.signed_in(),
            "nothing kept"
        );
    }
}

/// `add-link.lock` held by another process, as the server holds it while
/// it runs a wait.
fn hold_the_lock(home: &Path) -> std::fs::File {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(".gruntas/add-link.lock"))
        .unwrap();
    // SAFETY: flock on a descriptor this function owns.
    assert_eq!(
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    file
}

/// What setup said from the wait's line on.
fn from_warning(text: &str) -> String {
    let text = plain(text);
    text[text.find("! ").expect("a warning line")..].to_owned()
}

/// D14: another process holds the wait (its lock taken). Setup neither
/// reads, opens nor reprints it: it says another setup is adding this
/// machine (nothing kept yet), that this machine is waiting to be added
/// (a wait kept), or, once a pairing is under way, that it is being added.
#[test]
fn b04_setup_leaves_the_servers_wait_to_it() {
    let (_r, api, _) = registry();

    // Nothing kept yet: setup opens nothing of its own.
    let b = Home::new("server-holds");
    let _p = person(&b.root, &api, true);
    let lock = hold_the_lock(&b.home());
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let status = t.wait(WAIT).expect("setup returns");
    let text = t.text();
    assert_eq!(status.code(), Some(3), "{text}");
    assert!(!text.contains("https://gruntas.com/add#"), "{text}");
    assert!(
        !b.home().join(".gruntas/add-link.json").exists(),
        "setup opened no wait of its own"
    );
    golden(
        "setup-link-another-setup",
        "gruntas setup",
        &from_warning(&text),
    );

    // A wait the server holds, not yet started: setup leaves it as it is.
    let kept = b.home().join(".gruntas/add-link.json");
    std::fs::write(&kept, "{\"route\": \"r\", \"mailbox\": \"m\", \"code\": \"C\", \"opened_at\": 1, \"started\": false}\n").unwrap();
    let before = std::fs::read(&kept).unwrap();
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let status = t.wait(WAIT).expect("setup returns");
    let text = t.text();
    assert_eq!(status.code(), Some(3), "{text}");
    golden(
        "setup-link-server-waiting",
        "gruntas setup",
        &from_warning(&text),
    );
    assert_eq!(
        std::fs::read(&kept).unwrap(),
        before,
        "the server's wait is left as it was"
    );

    // Its pairing under way: the link is spent, this machine is being added.
    std::fs::write(&kept, "{\"route\": \"r\", \"started\": true}\n").unwrap();
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let status = t.wait(WAIT).expect("setup returns");
    let text = t.text();
    assert_eq!(status.code(), Some(3), "{text}");
    golden(
        "setup-link-being-added",
        "gruntas setup",
        &from_warning(&text),
    );
    assert!(kept.exists(), "the server's wait is left to it");
    drop(lock);
}

/// One request to the stand-in on the person's session: the stand-in's is
/// a key that speaks for no device. Its status and body.
fn on_session(
    r: &gruntas_devregistry::Running,
    method: &str,
    path: &str,
    session: &str,
) -> (u16, serde_json::Value) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(r.addr()).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {session}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    s.read_to_string(&mut answer).unwrap();
    let status = answer.get(9..12).and_then(|c| c.parse().ok()).unwrap_or(0);
    (
        status,
        answer
            .split_once("\r\n\r\n")
            .and_then(|(_, b)| serde_json::from_str(b).ok())
            .unwrap_or_default(),
    )
}

/// B08 (D12, R-ONB2-16): a person with no machine yet opens the link in
/// the browser it opened, signs in there (the stand-in's session, as the
/// identity provider leaves them) and claims it; B is told it is their
/// first and says to sign in, then, once its own sign-in is approved on
/// that session, registers as the first machine of that account and names
/// it. Its screen is held to the golden the screens lint reads.
#[test]
fn b08_a_first_ever_machine_signs_in_through_the_link_and_names_its_account() {
    let (r, api, _) = registry();
    let b = Home::new("first-ever");
    let mut t = pty::Pty::spawn(b.setup(&api), 100, 40);
    let link = link_on(&t);
    let route: String = link[link.find('#').unwrap() + 1..]
        .chars()
        .take(13)
        .collect();
    let session = "krowk_sk_b08first#browser";
    let (status, claimed) = on_session(
        &r,
        "POST",
        &format!("/v1/pairing_links/{route}/claim"),
        session,
    );
    assert_eq!(
        (status, claimed["pairing_link"]["first_machine"].as_bool()),
        (200, Some(true)),
        "{claimed}"
    );
    t.wait_for("Sign in or create your account", WAIT)
        .unwrap_or_else(|| panic!("B never said to sign in:\n{}", t.text()));
    let code = claimed["pairing_link"]["sign_in"].as_str().unwrap();
    assert_eq!(
        on_session(
            &r,
            "POST",
            &format!("/_approve/cli/authorizations/{code}/approval"),
            session
        )
        .0,
        200
    );
    let email = on_session(&r, "GET", "/v1/key", session).1["email"]
        .as_str()
        .unwrap()
        .to_owned();
    t.wait_for(&format!("✓ Signed in as {email}."), WAIT)
        .unwrap_or_else(|| panic!("B never said it signed in:\n{}", t.text()));
    let status = t.wait(WAIT).expect("setup ends once signed in");
    let text = t.text();
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("Sign in or create your account in that browser to finish."),
        "{text}"
    );
    assert_eq!(
        text.matches("https://gruntas.com/add#").count(),
        1,
        "the link once, one instruction: {text}"
    );
    let list = Keystore::new(&b.home().join(".gruntas"))
        .device_list()
        .unwrap()
        .expect("registered");
    assert_eq!(list.devices().len(), 1, "the first machine on a new list");
    // B's screen: the link, through the account it signed in as; setup's
    // end screen follows as it does after any sign-in.
    let part = link_part(&text);
    let end = part
        .find("Signed in as")
        .map(|at| at + part[at..].find('\n').unwrap() + 1)
        .unwrap();
    golden("setup-link-first-machine", "gruntas setup", &part[..end]);
}
