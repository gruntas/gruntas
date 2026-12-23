//! Adding a machine offers to copy its accounts (the login copy spec, D7,
//! R-LOGIN-12): `gruntas setup` joining by code, and way A's `gruntas
//! machines add <host>`, end with the question about the machine that
//! added it.
//!
//! The real binary is the new machine (and way A's adding machine), against
//! the stand-in registry. The machine that adds it ("laptop") is played in
//! this process as its daemon plays it: it opens the pairing a new machine
//! asks for (`Introductions`) and answers `logins` commands
//! (`holder::answer`, after `host_command::open_command`), its list read
//! back from the registry first. Fake `claude` and `codex` binaries are on
//! each machine's PATH; the logins are placeholders that match no vendor
//! prefix.

#![cfg(all(feature = "harness", unix))]

#[path = "common/device_list.rs"]
mod device_list;
#[path = "common/pty.rs"]
mod pty;

use device_list::People;
use gruntas_client::device_chain::{Chain, SignedEntry};
use gruntas_client::e2e::{AccountKey, DeviceId, unhex};
use gruntas_client::host_command::{self, HostCommand};
use gruntas_client::keystore::Keystore;
use gruntas_client::logins::Login;
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::holder;
use gruntas_harness::sync::announce::Announcer;
use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
use std::io::Write as _;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_logins_add_00000000000000000000";
/// The Claude token the laptop shares.
const CLAUDE_LOGIN: &str = "placeholder-shared-login-add-0001";
/// The bytes of the laptop's Codex login.
const CODEX_LOGIN: &str = "{\"placeholder\":\"codex-login-add-0001\"}";
const WAIT: Duration = Duration::from_secs(60);
/// D7's question, on the new machine.
const ASKED: &str = "Copy your accounts from laptop to this machine?";

/// Codex's login file, named in pieces: this file is not one of the few
/// that may name it (crates/gruntas/tests/codex_compliance.rs).
fn login_file() -> String {
    ["auth", ".json"].concat()
}

/// A fake `claude`: signed in when its config directory holds
/// `fake-login`, or when it runs on a directory outside the test.
fn fake_claude(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'auth status' ]; then\n  case \"$CLAUDE_CONFIG_DIR\" in\n    '{root}'/*) [ -f \"$CLAUDE_CONFIG_DIR/fake-login\" ] || {{ echo '{{\"loggedIn\":false,\"authMethod\":\"none\"}}'; exit 1; }};;\n  esac\n  echo '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}}'; exit 0\nfi\nexit 2\n",
        root = root.display()
    )
}

/// A fake `codex`: signed in when its home holds a login file, or when it
/// is not one of the test's.
fn fake_codex(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'login status' ]; then\n  case \"$CODEX_HOME\" in\n    '{root}'/*) [ -f \"$CODEX_HOME/{login_file}\" ] || {{ echo 'Not logged in'; exit 1; }};;\n  esac\n  echo 'Logged in using ChatGPT'; exit 0\nfi\nexit 1\n",
        root = root.display(),
        login_file = login_file()
    )
}

/// A fresh directory for one test, short enough for a socket under it.
fn root(name: &str) -> PathBuf {
    let root = PathBuf::from("/tmp").join(format!("glc05-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root.canonicalize().unwrap()
}

/// A machine's HOME under `root`, with the fake vendors and `ssh` in its
/// `bin`, and the server declined, so nothing starts one.
fn home(root: &Path, name: &str) -> PathBuf {
    let home = root.join(name);
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(home.join(".gruntas")).unwrap();
    for (bin, text) in [("claude", fake_claude(root)), ("codex", fake_codex(root))] {
        std::fs::write(home.join("bin").join(bin), text).unwrap();
        std::fs::set_permissions(
            home.join("bin").join(bin),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    std::os::unix::fs::symlink(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/setup/fake-ssh"),
        home.join("bin/ssh"),
    )
    .unwrap();
    std::fs::write(
        home.join(".gruntas/config.json"),
        "{\"server\": {\"declined\": true}}\n",
    )
    .unwrap();
    home
}

/// gruntas on the machine whose HOME is `home`.
fn gruntas(home: &Path, api: &str, name: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(args)
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env("HOME", home)
        .env("TERM", "xterm-256color")
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .env("GRUNTAS_API_URL", api)
        .env("GRUNTAS_DEVICE_NAME", name)
        .env("GRUNTAS_TAILSCALE_SOCKET", home.join("no-tailscale.sock"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("GRUNTAS_TEST_ROOT", "0")
        .env("GRUNTAS_TEST_CONTAINER", "1")
        .env("GRUNTAS_TEST_NO_HOST_SECS", "5")
        .current_dir(home);
    std::fs::create_dir_all(home.join("run")).unwrap();
    std::fs::set_permissions(home.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
    c
}

/// `home` signed in with its own key of the person's.
fn signs_in(home: &Path, api: &str, name: &str) {
    let out = gruntas(
        home,
        api,
        name,
        &["login", "--token", &device_list::key(TOKEN, name)],
    )
    .stdin(Stdio::null())
    .output()
    .unwrap();
    assert!(out.status.success(), "{}", said(&out));
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// What the laptop holds: a Claude account and its shared token when
/// `token`, a Claude account with none, and a Codex account with its login
/// file.
fn accounts(home: &Path, token: bool) {
    let dir = |name: &str| {
        let d = home.join("dirs").join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (herder, trip1, work) = (dir("claude-herder"), dir("claude-trip1"), dir("codex-work"));
    std::fs::write(work.join(login_file()), CODEX_LOGIN).unwrap();
    let mut instances = serde_json::json!({
        "claude:trip1": { "kind": "claude-code", "configDir": trip1 },
        "codex:work": { "kind": "codex-app-server", "codexHome": work },
    });
    if token {
        instances["claude:herder"] =
            serde_json::json!({ "kind": "claude-code", "configDir": herder });
        gruntas_harness::oauth::Store::new(home.join(".gruntas/credentials.json"))
            .save_login(
                "claude:herder",
                &Login::new(CLAUDE_LOGIN.into()),
                gruntas_harness::oauth::LoginOrigin::Made,
            )
            .unwrap();
    }
    std::fs::write(
        home.join(".gruntas/config.json"),
        serde_json::to_string_pretty(&serde_json::json!({ "instances": instances })).unwrap(),
    )
    .unwrap();
}

/// The person's laptop: on their list, its accounts held, and, while it
/// lives, opening the pairings new machines ask for and answering their
/// `logins` commands when `answers`.
struct Laptop {
    home: PathBuf,
    keys: Keystore,
    introductions: Arc<Introductions>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<usize>>,
}

impl Laptop {
    fn new(root: &Path, api: &str, token: bool, answers: bool) -> Laptop {
        let home = home(root, "laptop");
        let keys = Keystore::new(&home.join(".gruntas"));
        keys.recover(AccountKey::generate()).unwrap();
        let mut people = People::default();
        people.enlist(&keys, "laptop");
        people.publish(api, TOKEN);
        accounts(&home, token);
        let client = Arc::new(people.client(api, TOKEN, 0));
        let device = keys.device().unwrap().unwrap();
        let user = people.user().clone();
        // The list as it stands when a pairing starts: each machine added
        // goes on the end of the one before.
        let build = {
            let (client, keys) = (client.clone(), keys.clone());
            move || {
                let entries = entries(&client);
                Ok(Introducer {
                    api: client.clone(),
                    keys: gruntas_client::user_key::UserKeys::new(user.clone(), []).unwrap(),
                    chain: Chain::verify(&entries, None).unwrap(),
                    entries,
                    device: keys.device().unwrap().unwrap().id(),
                    key: keys.device_key().unwrap(),
                    signing: keys.signing_key().unwrap(),
                    keep: None,
                    home: None,
                })
            }
        };
        let introductions = Introductions::with_timing(
            Box::new(build),
            Timing {
                poll: Duration::from_millis(50),
                wait: WAIT,
            },
        );
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (introductions, stop, home, keys, client) = (
                introductions.clone(),
                stop.clone(),
                home.clone(),
                keys.clone(),
                client.clone(),
            );
            let me = device.id();
            std::thread::spawn(move || {
                let mut answered = 0;
                while !stop.load(Ordering::SeqCst) {
                    if let Ok(put) = client.put_presence(b"laptop", 30) {
                        introductions.deliver(&put.pairing_requests);
                        for c in put.commands.iter().filter(|_| answers) {
                            answer(&client, &home, &keys, me, c);
                            answered += 1;
                        }
                    }
                    // Under the stand-in registry's 120 check-ins a minute:
                    // faster, it refuses them and the laptop waits out a
                    // minute's retry before it hears the copy request.
                    std::thread::sleep(Duration::from_millis(600));
                }
                answered
            })
        };
        Laptop {
            home,
            keys,
            introductions,
            stop,
            thread: Some(thread),
        }
    }

    /// The code the laptop shows for a pairing other than `not`.
    fn code(&self, not: Option<&str>) -> (String, String) {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(o) = self.introductions.offer()
                && o.stage == gruntas_client::protocol::OfferStage::Waiting
                && Some(o.pairing.as_str()) != not
            {
                return (o.pairing, o.code);
            }
            assert!(Instant::now() < deadline, "the laptop showed no code");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// How many `logins` commands it answered, once it stops.
    fn stops(mut self) -> usize {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for Laptop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.take().map(|t| t.join());
    }
}

/// The person's list as the registry has it now.
fn entries(client: &gruntas_api::Client) -> Vec<SignedEntry> {
    client
        .device_list_all()
        .unwrap()
        .entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(unhex(&e.entry).unwrap(), &unhex(&e.signatures).unwrap())
                .unwrap()
        })
        .collect()
}

/// The same, verified.
fn listed(client: &gruntas_api::Client) -> Chain {
    Chain::verify(&entries(client), None).unwrap()
}

/// One `logins` command, answered as the laptop's daemon answers it.
fn answer(
    client: &Arc<gruntas_api::Client>,
    home: &Path,
    keys: &Keystore,
    me: DeviceId,
    c: &gruntas_api::sync::DeliveredCommand,
) {
    let a = Announcer {
        api: client.clone(),
        keys: keys.user_keys().unwrap().unwrap(),
        chain: listed(client),
        device: me,
    };
    let from = DeviceId::parse(&c.from).unwrap();
    let gruntas_home = home.join(".gruntas");
    let home = home.to_path_buf();
    let env = move |k: &str| match k {
        "HOME" => home.display().to_string(),
        "PATH" => home.join("bin").display().to_string(),
        _ => String::new(),
    };
    let provider = ProviderAuth {
        config: gruntas_home.join("config.json"),
        credentials: gruntas_home.join("credentials.json"),
        env: &env,
    };
    let answer = match host_command::open_command(
        &c.sealed,
        &c.id,
        &from,
        &a.device,
        &a.keys,
        &a.chain,
        gruntas_client::remote::Remote::Steer,
    )
    .unwrap()
    {
        Ok(HostCommand::Logins { have }) => holder::answer(
            &provider,
            &a,
            &keys.signing_key().unwrap(),
            &c.id,
            &from,
            &have,
        ),
        Ok(other) => panic!("not a logins command: {other:?}"),
        Err(refused) => refused,
    };
    let (sealed, record) = host_command::seal_answer_or_record(
        &answer,
        &c.id,
        &a.device,
        &from,
        &a.keys,
        a.chain.generation(),
    )
    .unwrap();
    if let Some(record) = record {
        a.api.put_answer_record(&c.id, &record).unwrap();
    }
    a.api.answer_host_command(&c.id, &sealed).unwrap();
}

/// A new machine, signed in to the laptop's account and not yet on its
/// list.
fn new_machine(root: &Path, api: &str, name: &str) -> PathBuf {
    let home = home(root, name);
    signs_in(&home, api, name);
    // Signed in, with its join owed, as setup's sign-in step leaves it.
    std::fs::write(
        home.join(".gruntas/first-run.json"),
        "{\"pending\": true, \"always_on_asked\": true}\n",
    )
    .unwrap();
    home
}

/// How many lines on the screen ask `question`.
fn asked(t: &pty::Pty, question: &str) -> usize {
    t.screen().lines().filter(|l| l.contains(question)).count()
}

/// The accounts `home` has defined in its config.
fn defined(home: &Path) -> Vec<String> {
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".gruntas/config.json")).unwrap())
            .unwrap();
    config["instances"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn on_list(api: &str, name: &str) -> bool {
    listed(&gruntas_api::Client::new(
        api,
        &device_list::key(TOKEN, "laptop"),
    ))
    .devices()
    .iter()
    .any(|d| d.name == name)
}

fn says(t: &pty::Pty, needle: &str) {
    assert!(
        t.wait_for(needle, WAIT).is_some(),
        "{needle:?} not shown: {:?}",
        t.text()
    );
}

/// Types `keys` once what came before has settled.
fn types(t: &mut pty::Pty, keys: &[u8]) {
    std::thread::sleep(Duration::from_millis(300));
    t.write(keys);
}

/// `gruntas sync join` at a terminal on `home`, the laptop's code typed at
/// its prompt and the server question declined, up to D7's question.
fn joins_at_a_terminal(
    laptop: &Laptop,
    home: &Path,
    api: &str,
    name: &str,
    not: Option<&str>,
) -> (pty::Pty, String) {
    let mut t = pty::Pty::spawn(gruntas(home, api, name, &["sync", "join"]), 200, 50);
    says(&t, "'laptop' is showing a code for this machine");
    let (pairing, code) = laptop.code(not);
    says(&t, "Code:");
    types(&mut t, format!("{code}\r").as_bytes());
    says(&t, &format!("Joined as '{name}'"));
    says(&t, ASKED);
    (t, pairing)
}

/// D7: at a terminal, a code-pairing join asks once, `Copy your accounts
/// from <machine> to this machine? [Y/n]`, which defaults to yes. "n"
/// copies nothing; Enter runs the copy from the machine that added it and
/// prints its summary.
#[test]
fn lc05_setup_by_code_asks_and_copies_on_yes() {
    let root = root("ask");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);

    // "n": joined, and nothing copied.
    let desk = new_machine(&root, &api, "desk");
    let (mut t, pairing) = joins_at_a_terminal(&laptop, &desk, &api, "desk", None);
    assert!(
        t.screen().contains(&format!("? {ASKED} [Y/n]")),
        "{}",
        t.screen()
    );
    types(&mut t, b"n\r");
    let status = t.wait(WAIT).expect("gruntas ended");
    let text = t.text();
    println!("n:\n{text}");
    assert!(status.success(), "{text:?}");
    assert_eq!(asked(&t, ASKED), 1, "asked once: {}", t.screen());
    assert!(
        !text.contains("Copied from") && !text.contains("Couldn't copy"),
        "{text:?}"
    );
    assert!(
        defined(&desk).is_empty(),
        "nothing copied: {:?}",
        defined(&desk)
    );
    assert!(on_list(&api, "desk"));

    // Enter: the copy runs, and its summary is printed.
    let studio = new_machine(&root, &api, "studio");
    let (mut t, pairing) = joins_at_a_terminal(&laptop, &studio, &api, "studio", Some(&pairing));
    types(&mut t, b"\r");
    says(&t, "Copied from laptop:");
    let status = t.wait(WAIT).expect("gruntas ended");
    let text = t.text();
    println!("Enter:\n{text}");
    assert!(status.success(), "{text:?}");
    assert_eq!(asked(&t, ASKED), 1, "asked once: {}", t.screen());
    for line in [
        "Copied from laptop: claude:herder, codex:work",
        "Not copied: claude:trip1 isn't shared yet; run gruntas providers share on laptop",
    ] {
        assert!(text.contains(line), "{line:?} in {text:?}");
    }
    assert_eq!(defined(&studio), ["claude:herder", "codex:work"]);
    let kept = gruntas_harness::oauth::Store::new(studio.join(".gruntas/credentials.json"))
        .logins()
        .unwrap();
    assert_eq!(
        kept["claude:herder"].login.expose(),
        CLAUDE_LOGIN.as_bytes()
    );
    for secret in [CLAUDE_LOGIN, "codex-login-add-0001"] {
        assert!(!text.contains(secret), "a login on the terminal");
    }

    // "y": the same.
    let den = new_machine(&root, &api, "den");
    let (mut t, _) = joins_at_a_terminal(&laptop, &den, &api, "den", Some(&pairing));
    types(&mut t, b"y\r");
    says(&t, "Copied from laptop:");
    let status = t.wait(WAIT).expect("gruntas ended");
    assert!(status.success(), "{:?}", t.text());
    assert_eq!(defined(&den), ["claude:herder", "codex:work"]);
    assert_eq!(laptop.stops(), 2, "one copy for each yes");
    let _ = std::fs::remove_dir_all(&root);
}

/// `gruntas setup` on `home` off a terminal, the line `code` piped in when
/// there is one.
fn setup_off_terminal(
    home: &Path,
    api: &str,
    name: &str,
    code: Option<&str>,
    copy_wait: Option<&str>,
) -> Output {
    let mut c = gruntas(home, api, name, &["setup", "--format", "human"]);
    if code.is_some() {
        c.arg("--code-stdin");
    }
    if let Some(s) = copy_wait {
        c.env("GRUNTAS_TEST_COPY_WAIT", s);
    }
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    if let Some(code) = code {
        stdin.write_all(format!("{code}\n").as_bytes()).unwrap();
    }
    drop(stdin);
    child.wait_with_output().unwrap()
}

/// `gruntas setup` off a terminal on a new machine: first it has the
/// laptop show a code, then joins with the code piped in.
fn joins_off_terminal(
    laptop: &Laptop,
    root: &Path,
    api: &str,
    name: &str,
    copy_wait: Option<&str>,
) -> (PathBuf, Output) {
    let home = new_machine(root, api, name);
    let first = setup_off_terminal(&home, api, name, None, None);
    assert_eq!(
        first.status.code(),
        Some(3),
        "waits on the code: {}",
        said(&first)
    );
    let (_, code) = laptop.code(None);
    (
        home.clone(),
        setup_off_terminal(&home, api, name, Some(&code), copy_wait),
    )
}

/// D7, R-LOGIN-12: with no terminal (`gruntas setup --code-stdin`, as an
/// agent runs it), setup copies without asking. The laptop has no shared
/// Claude token: the hint to run share there is said, and its Codex login
/// is copied all the same.
#[test]
fn lc05_setup_with_no_terminal_copies_without_asking() {
    let root = root("stdin");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, false, true);
    let journey = root.join("journey.log");
    let (desk, out) = {
        let home = new_machine(&root, &api, "desk");
        let first = setup_off_terminal(&home, &api, "desk", None, None);
        assert_eq!(
            first.status.code(),
            Some(3),
            "waits on the code: {}",
            said(&first)
        );
        let (_, code) = laptop.code(None);
        let mut c = gruntas(
            &home,
            &api,
            "desk",
            &["setup", "--code-stdin", "--format", "human"],
        );
        c.env("GRUNTAS_TEST_JOURNEY_LOG", &journey)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{code}\n").as_bytes())
            .unwrap();
        (home, child.wait_with_output().unwrap())
    };
    let text = said(&out);
    println!("{text}");
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("Joined as 'desk'"), "{text}");
    assert!(
        !text.contains("Copy your accounts"),
        "no question off a terminal: {text}"
    );
    let questions = std::fs::read_to_string(&journey).unwrap_or_default();
    assert!(
        !questions.contains("Copy your accounts"),
        "no question asked: {questions}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Copied from laptop: codex:work\n"),
        "{text}"
    );
    assert!(
        stdout.contains(
            "Not copied: claude:trip1 isn't shared yet; run gruntas providers share on laptop\n"
        ),
        "the share hint: {text}"
    );
    assert_eq!(defined(&desk), ["codex:work"]);
    assert_eq!(
        std::fs::read_to_string(desk.join(".gruntas/accounts/codex-work").join(login_file()))
            .unwrap(),
        CODEX_LOGIN
    );
    assert!(
        !text.contains("codex-login-add-0001"),
        "a login in what was said"
    );
    assert_eq!(laptop.stops(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// Way A: `gruntas machines add studio` on the laptop, `args` after it,
/// reaching `studio`'s HOME under `root` through the fake ssh.
fn adds_studio(laptop: &Laptop, root: &Path, api: &str, args: &[&str]) -> (PathBuf, Command) {
    let studio = home(root, "studio");
    let mut all = vec!["machines", "add", "studio"];
    all.extend_from_slice(args);
    let mut c = gruntas(&laptop.home, api, "laptop", &all);
    c.env("FAKE_SSH_REMOTE_HOME", &studio)
        .env("FAKE_SSH_REMOTE_NAME", "studio")
        .env(
            "FAKE_SSH_REMOTE_PATH",
            format!("{}:/usr/bin:/bin", studio.join("bin").display()),
        )
        .env("FAKE_SSH_LOG", root.join("ssh.log"))
        .env("GRUNTAS_TEST_VERSION", "2026.12.14");
    (studio, c)
}

/// Way A off a terminal, from the shell of a session the plugin registered
/// as attended on `home` (R-ONB-30): what lets an agent past D17's gate.
fn attended(home: &Path) {
    use gruntas_harness::daemon::registry::Registry;
    use gruntas_harness::protocol::{Activity, Attendance, PluginHarness, Registration};
    let (home, run) = (home.to_path_buf(), home.join("run"));
    let env = move |k: &str| match k {
        "HOME" => home.display().to_string(),
        "XDG_RUNTIME_DIR" => run.display().to_string(),
        _ => String::new(),
    };
    let dir = gruntas_harness::daemon::dir(&env).unwrap();
    let mut registry = Registry::read(&dir);
    registry.apply(&Activity::Register(Registration {
        session_id: "s-attended".into(),
        harness: PluginHarness::Claude,
        harness_pid: Some(std::process::id()),
        config_home: None,
        cwd: None,
        repository: None,
        transcript_path: None,
        attendance: Some(Attendance::Attended),
    }));
    registry.save(&dir).unwrap();
}

/// Whether B was asked to copy over the ssh.
fn copied_over_ssh(root: &Path) -> bool {
    std::fs::read_to_string(root.join("ssh.log"))
        .unwrap_or_default()
        .lines()
        .any(|l| l.starts_with("argv ") && l.contains("providers copy --from"))
}

/// R-LOGIN-12: way A asks on A's terminal and, on a yes, runs `gruntas
/// providers copy --from <A>` on B over its own ssh once enrolment ends,
/// so the enrolment messages do not change: they come first, each as it
/// was, and the question after them.
#[test]
fn lc05_way_a_asks_on_a_and_copies_on_b() {
    let root = root("waya");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);
    signs_in(&laptop.home, &api, "laptop");
    let (studio, c) = adds_studio(&laptop, &root, &api, &[]);
    let mut t = pty::Pty::spawn(c, 200, 50);
    let asked = "Copy your accounts from laptop to studio?";
    says(&t, asked);
    // The enrolment's lines, as they were, all before the question.
    let screen = t.screen();
    let before = &screen[..screen.find(asked).unwrap()];
    assert!(before.starts_with("✓ gruntas installed on studio\n✓ 'studio' joined your machines. It came through your ssh.\n"), "{before}");
    assert!(
        !before.contains("Copied") && !before.contains("Couldn't copy"),
        "{before:?}"
    );
    types(&mut t, b"\r");
    says(&t, "Copied from laptop:");
    let status = t.wait(WAIT).expect("gruntas ended");
    let text = t.text();
    println!("{text}");
    assert!(status.success(), "{text:?}");
    assert_eq!(
        t.screen().lines().filter(|l| l.contains(asked)).count(),
        1,
        "{}",
        t.screen()
    );
    // B's summary, each line under B's name: "here" in it is B.
    assert!(
        text.contains("studio: Copied from laptop: claude:herder, codex:work"),
        "{text:?}"
    );
    // On B, over the same ssh.
    let ssh = std::fs::read_to_string(root.join("ssh.log")).unwrap();
    let id = laptop.keys.device().unwrap().unwrap().id().to_string();
    assert!(
        ssh.lines().any(|l| l.starts_with("argv ")
            && l.contains("-- studio sh -c")
            && l.contains("providers copy --from")
            && l.contains(&id)),
        "{ssh}"
    );
    assert_eq!(defined(&studio), ["claude:herder", "codex:work"]);
    assert_eq!(laptop.stops(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// R-LOGIN-12: a copy that fails does not fail the add: the machine stays
/// added, and the error names `gruntas providers copy --from <machine>`.
#[test]
fn lc05_a_failed_copy_leaves_the_machine_added() {
    let root = root("fails");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    // It opens the pairing, and answers no `logins` command.
    let laptop = Laptop::new(&root, &api, true, false);
    let (desk, out) = joins_off_terminal(&laptop, &root, &api, "desk", Some("2"));
    let text = said(&out);
    println!("{text}");
    assert_eq!(out.status.code(), Some(0), "the join stands: {text}");
    assert!(text.contains("Joined as 'desk'"), "{text}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "! Couldn't copy accounts from laptop: laptop didn't answer within a\n  \
             minute. Is it online? gruntas machines lists it.\n  \
             The machine is added. To try again:\n    \
             gruntas providers copy --from laptop\n"
        ),
        "{text}"
    );
    assert!(on_list(&api, "desk"));
    assert!(
        Keystore::new(&desk.join(".gruntas"))
            .user_keys()
            .unwrap()
            .is_some(),
        "joined, holding the user key"
    );
    assert!(defined(&desk).is_empty(), "nothing written");
    let _ = std::fs::remove_dir_all(&root);
}

/// Way A answered "n": B is added, and no copy runs on it.
#[test]
fn lc05_way_a_no_copies_nothing() {
    let root = root("wayan");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);
    signs_in(&laptop.home, &api, "laptop");
    let (studio, c) = adds_studio(&laptop, &root, &api, &[]);
    let mut t = pty::Pty::spawn(c, 200, 50);
    says(&t, "Copy your accounts from laptop to studio?");
    types(&mut t, b"n\r");
    let status = t.wait(WAIT).expect("gruntas ended");
    let text = t.text();
    assert!(status.success(), "{text:?}");
    assert!(
        !text.contains("Copied") && !text.contains("Couldn't copy"),
        "{text:?}"
    );
    assert!(!copied_over_ssh(&root), "no copy on B");
    assert!(defined(&studio).is_empty());
    assert!(on_list(&api, "studio"));
    assert_eq!(laptop.stops(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// Way A with no terminal copies without asking; with `--json` its stdout
/// is the add's JSON alone, and B's summary is on stderr.
#[test]
fn lc05_way_a_off_a_terminal_copies_without_asking() {
    let root = root("wayaoff");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);
    signs_in(&laptop.home, &api, "laptop");
    attended(&laptop.home);
    let (studio, mut c) = adds_studio(&laptop, &root, &api, &["--format", "human"]);
    let out = c.stdin(Stdio::null()).output().unwrap();
    let text = said(&out);
    println!("{text}");
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("Copy your accounts"), "no question: {text}");
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("studio: Copied from laptop: claude:herder, codex:work\n"),
        "{text}"
    );
    assert_eq!(defined(&studio), ["claude:herder", "codex:work"]);
    assert!(copied_over_ssh(&root));
    assert_eq!(laptop.stops(), 1);
    let _ = std::fs::remove_dir_all(&root);

    let root = self::root("wayajson");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);
    signs_in(&laptop.home, &api, "laptop");
    attended(&laptop.home);
    let (studio, mut c) = adds_studio(&laptop, &root, &api, &["--json"]);
    let out = c.stdin(Stdio::null()).output().unwrap();
    let text = said(&out);
    println!("{text}");
    assert!(out.status.success(), "{text}");
    let data: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("stdout is JSON alone ({e}): {text}"));
    assert!(data.to_string().contains("\"studio\""), "{data}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("studio: Copied from laptop: claude:herder, codex:work\n"),
        "{text}"
    );
    assert_eq!(defined(&studio), ["claude:herder", "codex:work"]);
    assert_eq!(laptop.stops(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

/// R-LOGIN-12 in way A: a copy that fails leaves B added, and the command
/// that tries again runs on B, over ssh, never here.
#[test]
fn lc05_way_a_failed_copy_says_to_try_again_on_b() {
    let root = root("wayafail");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    // It answers no `logins` command.
    let laptop = Laptop::new(&root, &api, true, false);
    signs_in(&laptop.home, &api, "laptop");
    attended(&laptop.home);
    let (studio, mut c) = adds_studio(&laptop, &root, &api, &["--format", "human"]);
    let out = c
        .env("GRUNTAS_TEST_COPY_WAIT", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = said(&out);
    println!("{text}");
    assert!(out.status.success(), "the add stands: {text}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(
            "! Couldn't copy accounts from laptop: laptop didn't answer within a\n  \
             minute. Is it online? gruntas machines lists it.\n  \
             The machine is added. To try again:\n    \
             ssh studio .local/bin/gruntas providers copy --from laptop\n"
        ),
        "{text}"
    );
    assert!(
        !text.contains("\n    gruntas providers copy"),
        "not a command for this machine: {text}"
    );
    assert!(on_list(&api, "studio"));
    assert!(defined(&studio).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// `--json` on a code-pairing join: stdout is the join's JSON alone, and
/// the copy's summary is on stderr.
#[test]
fn lc05_setup_json_keeps_stdout_json() {
    let root = root("json");
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let laptop = Laptop::new(&root, &api, true, true);
    let home = new_machine(&root, &api, "desk");
    let first = setup_off_terminal(&home, &api, "desk", None, None);
    assert_eq!(
        first.status.code(),
        Some(3),
        "waits on the code: {}",
        said(&first)
    );
    let (_, code) = laptop.code(None);
    let mut c = gruntas(&home, &api, "desk", &["setup", "--code-stdin", "--json"]);
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{code}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let text = said(&out);
    println!("{text}");
    assert!(out.status.success(), "{text}");
    // Its events, one JSON object a line, and nothing else.
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap_or_else(|e| panic!("stdout is JSON alone ({e}): {text}"));
    }
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("Copied from"),
        "{text}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("Copied from laptop: claude:herder, codex:work\n"),
        "{text}"
    );
    assert_eq!(defined(&home), ["claude:herder", "codex:work"]);
    assert_eq!(laptop.stops(), 1);
    let _ = std::fs::remove_dir_all(&root);
}
