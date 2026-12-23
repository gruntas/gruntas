//! Login copy between two hosts (the login copy spec, D7, D8, R-LOGIN-5 to
//! R-LOGIN-11, R-LOGIN-13): a holder and a target on one person's device
//! list, the target fetching what it lacks.
//!
//! The devregistry-backed host tests the spec's Testing decisions name:
//! the target runs `copy` as `gruntas providers copy` does, and the holder
//! answers each `logins` command delivered to it as its daemon does
//! (`holder::answer`, after `host_command::open_command`), with fake
//! `claude` and `codex` binaries on PATH. The logins are placeholders that
//! match no vendor prefix, and this file is one of the few that may name
//! Codex's login file (crates/gruntas/tests/codex_compliance.rs).

#![cfg(unix)]

use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
use gruntas_client::e2e::{DeviceId, DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::host_command::{self, HostAnswer, HostCommand, admit, refusal};
use gruntas_client::logins::{self as format, Answer, Entry, Kind, Login};
use gruntas_client::user_key::{UserKey, UserKeys};
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::copy::{Copy, TEST_WAIT, copy, not_holding};
use gruntas_harness::logins::holder;
use gruntas_harness::logins::{Copied, CopiedAccount, CopyError, NotCopied};
use gruntas_harness::sync::announce::Announcer;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The Claude token the holder shares.
const CLAUDE_LOGIN: &str = "placeholder-shared-login-0001";
/// The same account's token, shared again.
const CLAUDE_LOGIN_AGAIN: &str = "placeholder-shared-login-0002";
/// The bytes of the holder's Codex login.
const CODEX_LOGIN: &str = "{\"placeholder\":\"codex-login-0001\"}";
/// Codex's login file.
const LOGIN_FILE: &str = "auth.json";

const T0: u64 = 1_790_000_000;

/// A fake `claude`: signed in when its config directory holds
/// `fake-login`, or when it runs on a directory outside the test (an
/// account with none of its own, the person's).
fn fake_claude(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'auth status' ]; then\n  case \"$CLAUDE_CONFIG_DIR\" in\n    '{root}'/*) [ -f \"$CLAUDE_CONFIG_DIR/fake-login\" ] || {{ echo '{{\"loggedIn\":false,\"authMethod\":\"none\"}}'; exit 1; }};;\n  esac\n  echo '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}}'; exit 0\nfi\nexit 2\n",
        root = root.display()
    )
}

/// A fake `codex`: no app-server, so `login status` is asked; signed in
/// when its home holds a login file, or `fake-store` (a login kept in the
/// system credential store), or when it is not one of the test's.
fn fake_codex(root: &Path) -> String {
    format!(
        "#!/bin/bash\nif [ \"$1 $2\" = 'login status' ]; then\n  case \"$CODEX_HOME\" in\n    '{root}'/*) [ -f \"$CODEX_HOME/{LOGIN_FILE}\" ] || [ -f \"$CODEX_HOME/fake-store\" ] || {{ echo 'Not logged in'; exit 1; }};;\n  esac\n  echo 'Logged in using ChatGPT'; exit 0\nfi\nexit 1\n",
        root = root.display()
    )
}

/// A machine's environment: the fake vendors on its PATH, its own HOME and
/// gruntas home, and the wait a test names.
fn env_of(root: PathBuf, wait: Option<u64>) -> impl Fn(&str) -> String {
    move |k: &str| match k {
        "PATH" => root.join("bin").display().to_string(),
        "HOME" => root.join("home").display().to_string(),
        "GRUNTAS_HOME" => root.join("gruntas").display().to_string(),
        k if k == TEST_WAIT => wait.map(|w| w.to_string()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// One of the person's machines: its keys, and its gruntas home, its
/// config and credentials file and the fake vendors on its PATH, all under
/// `root`.
struct Machine {
    device: DeviceKey,
    signing: [u8; 32],
    key: String,
    root: PathBuf,
}

impl Machine {
    fn new(world: &Path, name: &str) -> Machine {
        let root = world.join(name);
        for d in ["bin", "home", "gruntas"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (bin, text) in [("claude", fake_claude(world)), ("codex", fake_codex(world))] {
            std::fs::write(root.join("bin").join(bin), text).unwrap();
            std::fs::set_permissions(
                root.join("bin").join(bin),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        Machine {
            device: DeviceKey::generate(),
            signing: *SigningKey::generate().secret_bytes(),
            key: format!("krowk_sk_logins#{name}"),
            root,
        }
    }

    fn signing(&self) -> SigningKey {
        SigningKey::from_secret(&self.signing).unwrap()
    }

    fn subject(&self, name: &str, kind: DeviceKind) -> Subject {
        Subject {
            kind,
            name: name.into(),
            os: if kind == DeviceKind::Device {
                "linux".into()
            } else {
                String::new()
            },
            device: self.device.public(),
            signing: self.signing().public(),
        }
    }

    fn client(&self, url: &str) -> Client {
        Client::new(url, &self.key)
            .signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
    }

    fn announcer(&self, url: &str, chain: &Chain, user: &UserKey) -> Announcer {
        Announcer {
            api: Arc::new(self.client(url)),
            keys: UserKeys::new(user.clone(), []).unwrap(),
            chain: chain.clone(),
            device: self.device.id(),
        }
    }

    fn gruntas(&self) -> PathBuf {
        self.root.join("gruntas")
    }

    fn config(&self) -> PathBuf {
        self.gruntas().join("config.json")
    }

    fn credentials(&self) -> PathBuf {
        self.gruntas().join("credentials.json")
    }

    fn env(&self, wait: Option<u64>) -> impl Fn(&str) -> String + use<> {
        env_of(self.root.clone(), wait)
    }

    /// An account's own directory, made by the test.
    fn dir(&self, name: &str) -> PathBuf {
        let d = self.root.join("dirs").join(name.replace(':', "-"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Defines `accounts` in config.json: `(name, claude?, directory)`.
    fn define(&self, accounts: &[(&str, bool, &Path)]) {
        let defs: serde_json::Map<String, Value> = accounts
            .iter()
            .map(|(name, claude, dir)| {
                let def = if *claude {
                    json!({ "kind": "claude-code", "configDir": dir })
                } else {
                    json!({ "kind": "codex-app-server", "codexHome": dir })
                };
                (name.to_string(), def)
            })
            .collect();
        std::fs::write(
            self.config(),
            serde_json::to_string_pretty(&json!({ "instances": defs })).unwrap(),
        )
        .unwrap();
    }

    /// Keeps `token` as `account`'s shared Claude token, as share keeps it.
    fn share(&self, account: &str, token: &str) {
        gruntas_harness::oauth::Store::new(self.credentials())
            .save_login(
                account,
                &Login::new(token.into()),
                gruntas_harness::oauth::LoginOrigin::Made,
            )
            .unwrap();
    }

    fn kept(&self) -> BTreeMap<String, (String, gruntas_harness::oauth::LoginOrigin)> {
        gruntas_harness::oauth::Store::new(self.credentials())
            .logins()
            .unwrap()
            .into_iter()
            .map(|(a, k)| {
                (
                    a,
                    (
                        String::from_utf8(k.login.expose().to_vec()).unwrap(),
                        k.origin,
                    ),
                )
            })
            .collect()
    }

    fn definitions(&self) -> Value {
        std::fs::read_to_string(self.config())
            .ok()
            .map_or(Value::Null, |t| {
                serde_json::from_str::<Value>(&t).unwrap()["instances"].clone()
            })
    }

    fn accounts_dir(&self) -> PathBuf {
        self.gruntas().join(gruntas_api::home::ACCOUNTS)
    }
}

/// The stand-in registry, and the person's list: the holder, the target,
/// a browser and a machine the browser test removes.
struct World {
    _registry: gruntas_devregistry::Running,
    url: String,
    dir: PathBuf,
    holder: Machine,
    target: Machine,
    browser: Machine,
    removed: Machine,
    chain: Chain,
    user: UserKey,
}

impl World {
    fn new(name: &str) -> World {
        let dir =
            std::env::temp_dir().join(format!("gruntas-logins-copy-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (holder, target, browser, removed) = (
            Machine::new(&dir, "arch"),
            Machine::new(&dir, "x86"),
            Machine::new(&dir, "browser"),
            Machine::new(&dir, "old-mini"),
        );
        let (chain, start) = Chain::start(
            holder.subject("arch", DeviceKind::Device),
            &holder.signing(),
            None,
            T0,
        )
        .unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
            b.iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect()
        };
        let init = ListPost {
            entries: entries(&start.entries),
            links: Vec::new(),
            wraps: vec![(
                holder.device.id().to_string(),
                hex(&start.newest.wrap_to(&holder.device.public()).unwrap()),
            )],
            start_over: false,
        };
        holder.client(&url).init_device_list(&init).unwrap();
        let adds = vec![
            Change::Add(target.subject("x86", DeviceKind::Device)),
            Change::Add(browser.subject("Chrome on macOS", DeviceKind::Browser)),
            Change::Add(removed.subject("old-mini", DeviceKind::Device)),
        ];
        let (chain, added) = chain
            .batch(
                &start.newest,
                adds,
                holder.device.id(),
                &holder.signing(),
                T0 + 1,
            )
            .unwrap();
        let wraps = [&target, &browser, &removed]
            .iter()
            .map(|m| {
                (
                    m.device.id().to_string(),
                    hex(&added.newest.wrap_to(&m.device.public()).unwrap()),
                )
            })
            .collect();
        holder
            .client(&url)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps,
                start_over: false,
            })
            .unwrap();
        for m in [&target, &browser] {
            m.client(&url).claim_key_device().unwrap();
        }
        World {
            _registry: registry,
            url,
            dir,
            holder,
            target,
            browser,
            removed,
            chain,
            user: added.newest,
        }
    }

    fn announcer(&self, m: &Machine) -> Announcer {
        m.announcer(&self.url, &self.chain, &self.user)
    }

    /// The holder answering `n` commands, each as `reply` says, given the
    /// command opened and the holder's own answer to it.
    fn serve(&self, n: usize, reply: Reply) -> std::thread::JoinHandle<()> {
        self.serve_as(n, reply, false)
    }

    /// `serve`, by a holder that hands over every login it has when
    /// `everything`, whatever the request leaves out.
    fn serve_as(&self, n: usize, reply: Reply, everything: bool) -> std::thread::JoinHandle<()> {
        let a = self.announcer(&self.holder);
        let (signing, root, config, credentials) = (
            self.holder.signing(),
            self.holder.root.clone(),
            self.holder.config(),
            self.holder.credentials(),
        );
        std::thread::spawn(move || {
            let env = env_of(root, None);
            let provider = ProviderAuth {
                config,
                credentials,
                env: &env,
            };
            let mut answered = 0;
            for _ in 0..600 {
                for c in a.api.put_presence(b"announcement", 30).unwrap().commands {
                    let from = DeviceId::parse(&c.from).unwrap();
                    let opened = host_command::open_command(
                        &c.sealed,
                        &c.id,
                        &from,
                        &a.device,
                        &a.keys,
                        &a.chain,
                        gruntas_client::remote::Remote::Steer,
                    )
                    .unwrap();
                    let own = match &opened {
                        Ok(HostCommand::Logins { have }) => holder::answer(
                            &provider,
                            &a,
                            &signing,
                            &c.id,
                            &from,
                            if everything { &[] } else { have },
                        ),
                        Ok(other) => panic!("not a logins command: {other:?}"),
                        Err(refused) => refused.clone(),
                    };
                    let answer = reply(&c.id, opened, own);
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
                    answered += 1;
                }
                if answered == n {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("only {answered} of {n} commands came");
        })
    }

    /// `gruntas providers copy --from arch` on the target, waiting `wait`
    /// seconds at most when given.
    fn copy(&self, wait: Option<u64>) -> Result<Copied, CopyError> {
        let env = self.target.env(wait);
        let provider = ProviderAuth {
            config: self.target.config(),
            credentials: self.target.credentials(),
            env: &env,
        };
        let asker = self.announcer(&self.target);
        copy(&Copy {
            asker: &asker,
            key: &self.target.device,
            holder: self.holder.device.id(),
            holder_name: "arch",
            provider: &provider,
        })
    }

    /// Every file on either host, but the two a login rests in.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(d: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if !matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some("credentials.json" | LOGIN_FILE)
                ) {
                    out.push((p.clone(), std::fs::read(&p).unwrap_or_default()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir, &mut out);
        out
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the holder answers, given the command's id, the command as it
/// opened and the holder's own answer to it.
type Reply = fn(&str, Result<HostCommand, HostAnswer>, HostAnswer) -> HostAnswer;

/// The holder's own answer, as given.
fn as_is(_: &str, _: Result<HostCommand, HostAnswer>, own: HostAnswer) -> HostAnswer {
    own
}

fn copied(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn names(c: &[CopiedAccount]) -> Vec<String> {
    c.iter().map(|c| c.account.clone()).collect()
}

/// The person's two machines as the spec's Summary has them: the holder
/// with Claude and Codex accounts, some shared and some not, and the
/// target with one it lacks a login for and one signed in.
fn spec_world(name: &str) -> World {
    let w = World::new(name);
    let h = &w.holder;
    let (herder, primevise, trip1, signed) = (
        h.dir("claude:herder"),
        h.dir("claude:primevise"),
        h.dir("claude:trip1"),
        h.dir("claude:signed"),
    );
    let (work, store, odd) = (h.dir("codex:work"), h.dir("codex:store"), h.dir("odd"));
    std::fs::write(work.join(LOGIN_FILE), CODEX_LOGIN).unwrap();
    // Signed in, with its login in the system credential store.
    std::fs::write(store.join("fake-store"), "").unwrap();
    // Names the answer format takes and `providers add` never gives: no
    // name after the colon, two colons, and a Codex name on a Claude account.
    h.define(&[
        ("claude:herder", true, &herder),
        ("claude:primevise", true, &primevise),
        ("claude:trip1", true, &trip1),
        ("claude:signed", true, &signed),
        ("codex:work", false, &work),
        ("codex:store", false, &store),
        ("claude:", true, &odd),
        ("claude:a:b", true, &odd),
        ("codex:mixed", true, &odd),
    ]);
    for a in [
        "claude:herder",
        "claude:primevise",
        "claude:signed",
        "claude:",
        "claude:a:b",
        "codex:mixed",
    ] {
        h.share(a, CLAUDE_LOGIN);
    }
    let t = &w.target;
    let (primevise, signed) = (t.dir("claude:primevise"), t.dir("claude:signed"));
    std::fs::write(signed.join("fake-login"), "").unwrap();
    t.define(&[
        ("claude:primevise", true, &primevise),
        ("claude:signed", true, &signed),
    ]);
    w
}

/// Until LC04 built the holder, a `logins` command was refused as a holder
/// older than login copy refuses it: `unknown_command`, in that holder's
/// own words. A release cut before LC04 is said to need updating, like any
/// older holder (R-LOGIN-13), and the refusal is kept for what it says.
#[test]
fn lc04_until_it_is_built_a_holder_refuses_as_an_older_one_does() {
    let answer = not_holding();
    assert!(answer.needs_updating(), "{answer:?}");
    let HostAnswer::Refused { code, message } = answer else {
        panic!("not a refusal")
    };
    assert_eq!(code, refusal::UNKNOWN_COMMAND);
    // What a holder that has never heard of the command answers.
    let from = DeviceId([7; 16]);
    let Err(HostAnswer::Refused {
        code: older,
        message: said,
    }) = admit(
        serde_json::json!({ "type": "a-command-from-later" }),
        &from,
        None,
    )
    else {
        panic!("an unknown command was taken")
    };
    assert_eq!(
        (code.as_str(), message),
        (
            older.as_str(),
            said.replace("a-command-from-later", "logins")
        )
    );
}

/// R-LOGIN-5, R-LOGIN-7, R-LOGIN-10, D8: copy creates an account the
/// target lacks, fills one that is not signed in, refreshes one an earlier
/// copy installed, and never touches one the vendor CLI signed in. A
/// Claude login lands in `logins` marked received; a Codex login as the
/// account's login file, 0600. A name `providers add` never gives, or a
/// kind its name does not say, is refused before anything is made, and
/// named; so is an account whose definition cannot be written, with
/// nothing of it left behind.
#[test]
fn lc04_copy_creates_fills_refreshes_and_skips() {
    use gruntas_harness::oauth::LoginOrigin::{Made, Received};
    let w = spec_world("creates");
    let served = w.serve(2, as_is);
    let signed_login = w.target.root.join("dirs/claude-signed/fake-login");
    let done = w.copy(None).unwrap();
    println!("first copy: {done:#?}");
    assert_eq!(
        names(&done.copied),
        copied(&["claude:herder", "claude:primevise", "codex:work"])
    );
    // The vendor signed `claude`, `codex` and claude:signed in here: the
    // holder was told to leave them out, and the summary names them kept
    // (the Screens' "Kept (already signed in here)").
    assert_eq!(done.kept, copied(&["claude", "claude:signed", "codex"]));
    let refused = |why: &str| NotCopied::NotInstalled(why.into());
    assert_eq!(
        done.not_copied,
        [
            (
                "claude:".to_string(),
                refused("its name is not one a claude account takes here")
            ),
            (
                "claude:a:b".to_string(),
                refused("its name is not one a claude account takes here")
            ),
            ("claude:trip1".to_string(), NotCopied::NotShared),
            (
                "codex:mixed".to_string(),
                refused("its name is not one a claude account takes here")
            ),
            ("codex:store".to_string(), NotCopied::NotFile),
        ]
    );
    assert_eq!(
        done.copied
            .iter()
            .find(|c| c.account == "codex:work")
            .unwrap()
            .fix,
        None,
        "ready at once"
    );
    // A copied Claude account runs on its received token. This machine's
    // fake Claude Code takes no token, so its check says it is not signed
    // in: Claude refused the token, and the line says to share it again on
    // the holder, never to sign in with Claude's own login here, which
    // would put a vendor login in place of the copy.
    assert_eq!(
        done.copied
            .iter()
            .find(|c| c.account == "claude:herder")
            .unwrap()
            .fix
            .as_deref(),
        Some(
            "its copied token was refused: run gruntas providers share claude:herder on arch, then gruntas providers copy --from arch"
        )
    );

    // On disk: the Claude logins received, the new accounts made as
    // providers add makes them, the Codex login 0600 in its own home.
    let t = &w.target;
    assert_eq!(
        t.kept(),
        BTreeMap::from([
            (
                "claude:herder".to_string(),
                (CLAUDE_LOGIN.to_string(), Received)
            ),
            (
                "claude:primevise".to_string(),
                (CLAUDE_LOGIN.to_string(), Received)
            )
        ])
    );
    let defs = t.definitions();
    let accounts = t.accounts_dir();
    assert_eq!(
        defs["claude:herder"],
        json!({ "kind": "claude-code", "configDir": accounts.join("claude-herder") })
    );
    assert_eq!(
        defs["codex:work"],
        json!({ "kind": "codex-app-server", "codexHome": accounts.join("codex-work") })
    );
    assert_eq!(
        defs["claude:primevise"]["configDir"],
        json!(t.root.join("dirs/claude-primevise")),
        "a filled account keeps its definition"
    );
    let login = accounts.join("codex-work").join(LOGIN_FILE);
    assert_eq!(std::fs::read_to_string(&login).unwrap(), CODEX_LOGIN);
    assert_eq!(
        std::fs::metadata(&login).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // A refused name made nothing.
    let made: Vec<String> = std::fs::read_dir(&accounts)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        {
            let mut m = made;
            m.sort();
            m
        },
        ["claude-herder", "codex-work"]
    );
    for gone in ["claude:", "claude:a:b", "codex:mixed"] {
        assert!(defs.get(gone).is_none(), "{gone} was defined");
    }

    // Shared again on the holder: a second copy refreshes the accounts a
    // copy installed, and keeps the Codex one, signed in now.
    w.holder.share("claude:herder", CLAUDE_LOGIN_AGAIN);
    let again = w.copy(None).unwrap();
    served.join().unwrap();
    println!("second copy: {again:#?}");
    assert_eq!(
        names(&again.copied),
        copied(&["claude:herder", "claude:primevise"])
    );
    // codex:work reads as signed in now, so it was left out of the request
    // too: not refreshed, and kept as signed in here.
    assert_eq!(
        again.kept,
        copied(&["claude", "claude:signed", "codex", "codex:work"])
    );
    assert_eq!(
        t.kept()["claude:herder"],
        (CLAUDE_LOGIN_AGAIN.to_string(), Received)
    );
    assert_eq!(
        w.holder.kept()["claude:herder"],
        (CLAUDE_LOGIN_AGAIN.to_string(), Made),
        "the holder's own is as it was"
    );

    // A holder that sends what it was told to leave out: the accounts it
    // sent that the vendor signed in here are kept as they are.
    let everything = w.serve_as(1, as_is, true);
    let third = w.copy(None).unwrap();
    everything.join().unwrap();
    println!("third copy: {third:#?}");
    assert_eq!(
        third.kept,
        copied(&["claude", "claude:signed", "codex", "codex:work"])
    );
    assert_eq!(
        std::fs::read(&signed_login).unwrap(),
        b"",
        "the vendor's own login is as it was"
    );
    assert_eq!(
        std::fs::read_to_string(accounts.join("codex-work").join(LOGIN_FILE)).unwrap(),
        CODEX_LOGIN
    );
}

/// D8: an account whose vendor CLI is not found here says nothing about
/// whether it is signed in, so a copy leaves it as it is, and never
/// replaces the login file in it.
#[test]
fn lc04_an_account_whose_vendor_cli_is_missing_is_left_as_it_is() {
    let w = World::new("not-installed");
    let h = &w.holder;
    let work = h.dir("codex:work");
    std::fs::write(work.join(LOGIN_FILE), CODEX_LOGIN).unwrap();
    h.define(&[("codex:work", false, &work)]);
    // The target has codex:work, signed in by Codex itself, and no codex.
    let t = &w.target;
    let own = t.dir("codex:work");
    let vendor = "{\"placeholder\":\"the-targets-own-0001\"}";
    std::fs::write(own.join(LOGIN_FILE), vendor).unwrap();
    t.define(&[("codex:work", false, &own)]);
    std::fs::remove_file(t.root.join("bin/codex")).unwrap();
    let served = w.serve(1, as_is);
    let done = w.copy(None).unwrap();
    served.join().unwrap();
    println!("{done:#?}");
    assert!(done.copied.is_empty(), "{done:?}");
    // (The holder's own `codex` keeps its login in its credential store.)
    assert_eq!(
        done.not_copied
            .iter()
            .find(|(a, _)| a == "codex:work")
            .map(|(_, why)| why.clone()),
        Some(NotCopied::NotInstalled(
            "its vendor CLI wasn't found here, so it is left as it is".into()
        ))
    );
    assert_eq!(
        std::fs::read_to_string(own.join(LOGIN_FILE)).unwrap(),
        vendor,
        "the bytes are as they were"
    );
}

/// R-LOGIN-10: an account that fails to install leaves nothing behind (no
/// login kept, no directory, no definition) and is named, and the others
/// are installed all the same.
#[test]
fn lc04_an_account_that_fails_to_install_leaves_nothing_behind() {
    let w = World::new("fails");
    let h = &w.holder;
    let (claude, codex) = (h.dir("claude:new"), h.dir("codex:new"));
    std::fs::write(codex.join(LOGIN_FILE), CODEX_LOGIN).unwrap();
    h.define(&[("claude:new", true, &claude), ("codex:new", false, &codex)]);
    h.share("claude:new", CLAUDE_LOGIN);
    // The target's config.json cannot be replaced: its directory is
    // read-only, and the credentials file is not in it.
    let t = &w.target;
    let config = t.root.join("locked");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.json"), "{}").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(config.join("probe"), "").is_ok() {
        // Root writes anywhere: nothing to fail here.
        return;
    }
    let served = w.serve(1, as_is);
    let env = t.env(None);
    let provider = ProviderAuth {
        config: config.join("config.json"),
        credentials: t.credentials(),
        env: &env,
    };
    let asker = w.announcer(t);
    let done = copy(&Copy {
        asker: &asker,
        key: &t.device,
        holder: h.device.id(),
        holder_name: "arch",
        provider: &provider,
    })
    .unwrap();
    served.join().unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();
    println!("{done:#?}");
    assert!(done.copied.is_empty());
    assert_eq!(
        done.not_copied
            .iter()
            .map(|(a, _)| a.as_str())
            .collect::<Vec<_>>(),
        ["claude:new", "codex:new"]
    );
    for (account, why) in &done.not_copied {
        assert!(
            matches!(why, NotCopied::NotInstalled(w) if w.starts_with("its definition could not be written")),
            "{account}: {why:?}"
        );
    }
    assert!(
        t.kept().is_empty(),
        "no login is kept for an account that is not there"
    );
    assert_eq!(
        std::fs::read_dir(t.accounts_dir())
            .map(|d| d.count())
            .unwrap_or(0),
        0,
        "no directory is left"
    );
    assert_eq!(
        std::fs::read_to_string(config.join("config.json")).unwrap(),
        "{}"
    );
}

/// R-LOGIN-6: the holder answers only an active machine on its own
/// verified list: a browser device is refused `not_for_browser` (its
/// command does not even open as one a browser may send), and a removed
/// device's command does not open, and is refused if it did.
#[test]
fn lc04_a_browser_and_a_removed_device_are_refused() {
    let w = spec_world("refused");
    let a = w.announcer(&w.holder);
    let env = w.holder.env(None);
    let provider = ProviderAuth {
        config: w.holder.config(),
        credentials: w.holder.credentials(),
        env: &env,
    };
    let command = HostCommand::Logins { have: Vec::new() };
    // The browser holds the person's user key, so it can seal the command.
    let id = "cmd_browser_logins";
    let sealed = host_command::seal_command(
        &command,
        id,
        &w.browser.device.id(),
        &w.holder.device.id(),
        &a.keys,
        w.chain.generation(),
    )
    .unwrap();
    let opened = host_command::open_command(
        &sealed,
        id,
        &w.browser.device.id(),
        &a.device,
        &a.keys,
        &a.chain,
        gruntas_client::remote::Remote::Steer,
    )
    .unwrap();
    assert!(
        matches!(&opened, Err(HostAnswer::Refused { code, .. }) if code == refusal::NOT_FOR_BROWSER),
        "{opened:?}"
    );
    let refused = holder::answer(
        &provider,
        &a,
        &w.holder.signing(),
        id,
        &w.browser.device.id(),
        &[],
    );
    assert!(
        matches!(&refused, HostAnswer::Refused { code, .. } if code == refusal::NOT_FOR_BROWSER),
        "{refused:?}"
    );
    // The holder's list once the machine is removed from it: its command
    // is from a device not on the list.
    let (chain, _) = w
        .chain
        .batch(
            &w.user,
            vec![Change::Remove(
                w.removed.subject("old-mini", DeviceKind::Device),
            )],
            w.holder.device.id(),
            &w.holder.signing(),
            T0 + 2,
        )
        .unwrap();
    assert!(
        w.chain
            .devices()
            .iter()
            .any(|d| d.id() == w.removed.device.id())
            && !chain
                .devices()
                .iter()
                .any(|d| d.id() == w.removed.device.id())
    );
    let a = Announcer { chain, ..a };
    let id = "cmd_removed_logins";
    let sealed = host_command::seal_command(
        &command,
        id,
        &w.removed.device.id(),
        &w.holder.device.id(),
        &a.keys,
        w.chain.generation(),
    )
    .unwrap();
    assert!(
        host_command::open_command(
            &sealed,
            id,
            &w.removed.device.id(),
            &a.device,
            &a.keys,
            &a.chain,
            gruntas_client::remote::Remote::Steer
        )
        .is_err()
    );
    for (who, from) in [
        ("the removed machine", w.removed.device.id()),
        ("the holder itself", w.holder.device.id()),
        ("a device nobody listed", DeviceId([9; 16])),
    ] {
        let refused = holder::answer(&provider, &a, &w.holder.signing(), id, &from, &[]);
        assert!(
            matches!(&refused, HostAnswer::Refused { code, .. } if code == "not_your_machine"),
            "{who}: {refused:?}"
        );
        assert!(!format!("{refused:?}").contains(CLAUDE_LOGIN), "{who}");
    }
}

/// R-LOGIN-9: an answer that does not check out (bound to another command,
/// changed on the way) is refused with nothing written.
#[test]
fn lc04_an_answer_that_does_not_check_out_writes_nothing() {
    fn misbound(_: &str, _: Result<HostCommand, HostAnswer>, own: HostAnswer) -> HostAnswer {
        // The holder's answer to another command, moved to this one.
        let HostAnswer::Logins { .. } = own else {
            panic!("{own:?}")
        };
        let w = WORLD_KEYS.lock().unwrap();
        let (signing, me, to, chain) = w.as_ref().unwrap();
        let answer = Answer {
            entries: vec![Entry::Login {
                account: "claude:moved".into(),
                kind: Kind::Claude,
                login: Login::new(CLAUDE_LOGIN.into()),
            }],
        };
        HostAnswer::Logins {
            sealed: hex(&format::seal(
                &answer,
                "cmd_another",
                (*me, &SigningKey::from_secret(signing).unwrap()),
                to,
                chain,
            )
            .unwrap()),
        }
    }
    fn tampered(_: &str, _: Result<HostCommand, HostAnswer>, own: HostAnswer) -> HostAnswer {
        let HostAnswer::Logins { sealed } = own else {
            panic!("{own:?}")
        };
        let mut b = gruntas_client::e2e::unhex(&sealed).unwrap();
        let last = b.len() - 1;
        b[last] ^= 1;
        HostAnswer::Logins { sealed: hex(&b) }
    }
    let w = spec_world("bad-answer");
    *WORLD_KEYS.lock().unwrap() = Some((
        w.holder.signing,
        w.holder.device.id(),
        w.target.device.id(),
        w.chain.clone(),
    ));
    let before = (w.target.definitions(), w.target.kept());
    for reply in [misbound as Reply, tampered] {
        let served = w.serve(1, reply);
        assert_eq!(w.copy(None), Err(CopyError::BadAnswer));
        served.join().unwrap();
        assert_eq!(
            (w.target.definitions(), w.target.kept()),
            before,
            "nothing was written"
        );
        assert!(!w.target.accounts_dir().exists());
    }
}

/// The holder's signing key and id, the target's id and the list.
type Keys = ([u8; 32], DeviceId, DeviceId, Chain);

/// The holder's keys and the list, for a reply that seals an answer of its own.
static WORLD_KEYS: std::sync::Mutex<Option<Keys>> = std::sync::Mutex::new(None);

/// R-LOGIN-5: an answer after the wait is dropped with nothing written,
/// and a second copy on a machine is refused while one runs.
#[test]
fn lc04_a_late_answer_is_dropped_and_one_copy_runs_at_a_time() {
    let w = spec_world("late");
    let before = (w.target.definitions(), w.target.kept());
    std::thread::scope(|s| {
        let first = s.spawn(|| w.copy(Some(3)));
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            w.copy(Some(3)),
            Err(CopyError::Busy),
            "a second copy while one runs"
        );
        assert_eq!(
            first.join().unwrap(),
            Err(CopyError::Silent),
            "nobody answered"
        );
    });
    // The holder answers now, after the target stopped waiting.
    w.serve(1, as_is).join().unwrap();
    assert_eq!(
        (w.target.definitions(), w.target.kept()),
        before,
        "nothing was written"
    );
    assert!(!w.target.accounts_dir().exists());
}

/// R-LOGIN-8: logins that do not fit one answer are named and fetched by
/// the next copy, since installed accounts are then left out: Codex ones,
/// which read as signed in once installed, and Claude ones, which a copy
/// would otherwise refresh and so send again.
#[test]
fn lc04_logins_over_one_answer_are_fetched_by_a_second_copy() {
    for claude in [false, true] {
        let w = World::new(if claude {
            "too-large-claude"
        } else {
            "too-large-codex"
        });
        let h = &w.holder;
        // Five logins of 8 KB: four do not fit in one answer with the first.
        let vendor = if claude { "claude" } else { "codex" };
        let accounts: Vec<String> = (1..=5).map(|i| format!("{vendor}:big{i}")).collect();
        let dirs: Vec<PathBuf> = accounts.iter().map(|a| h.dir(a)).collect();
        let login = |i: usize| {
            format!(
                "{{\"placeholder\":\"{}\"}}",
                char::from(b'a' + i as u8).to_string().repeat(8 * 1024)
            )
        };
        for (i, (a, d)) in accounts.iter().zip(&dirs).enumerate() {
            if claude {
                h.share(a, &login(i));
            } else {
                std::fs::write(d.join(LOGIN_FILE), login(i)).unwrap();
            }
        }
        h.define(
            &accounts
                .iter()
                .zip(&dirs)
                .map(|(a, d)| (a.as_str(), claude, d.as_path()))
                .collect::<Vec<_>>(),
        );
        let served = w.serve(2, as_is);
        let first = w.copy(None).unwrap();
        println!("{vendor}, first copy: {first:#?}");
        let later: Vec<&str> = first
            .not_copied
            .iter()
            .filter(|(_, why)| *why == NotCopied::TooLarge)
            .map(|(a, _)| a.as_str())
            .collect();
        assert!(!first.copied.is_empty() && !later.is_empty(), "{first:?}");
        assert_eq!(first.copied.len() + later.len(), 5);
        let second = w.copy(None).unwrap();
        served.join().unwrap();
        println!("{vendor}, second copy: {second:#?}");
        assert_eq!(names(&second.copied), later, "{vendor}: the rest, fetched");
        assert!(second.not_copied.is_empty(), "{second:?}");
        for (i, a) in accounts.iter().enumerate() {
            let here = if claude {
                w.target.kept()[a].0.clone()
            } else {
                std::fs::read_to_string(
                    w.target
                        .accounts_dir()
                        .join(a.replace(':', "-"))
                        .join(LOGIN_FILE),
                )
                .unwrap()
            };
            assert!(here == login(i), "{a}");
        }
    }
}

/// A login that can never fit one answer (a Codex login file over the
/// answer's room) is named too large on every copy. The mark that leaves
/// received Claude accounts out of the next request is dropped by the first
/// copy that installs no Claude login, so a re-shared token still reaches
/// them on the copy after (D8).
#[test]
fn followup_a_login_that_never_fits_does_not_hold_back_a_refresh() {
    let w = World::new("never-fits");
    let h = &w.holder;
    let (herder, huge) = (h.dir("claude:herder"), h.dir("codex:huge"));
    std::fs::write(huge.join(LOGIN_FILE), "x".repeat(format::MAX_SEALED + 1)).unwrap();
    h.define(&[
        ("claude:herder", true, &herder),
        ("codex:huge", false, &huge),
    ]);
    h.share("claude:herder", CLAUDE_LOGIN);
    let too_large = |c: &Copied| {
        c.not_copied
            .iter()
            .any(|(a, why)| a == "codex:huge" && *why == NotCopied::TooLarge)
    };
    let served = w.serve(3, as_is);
    // Installs the Claude login: the mark is set.
    let first = w.copy(None).unwrap();
    assert_eq!(
        names(&first.copied),
        copied(&["claude:herder"]),
        "{first:?}"
    );
    assert!(too_large(&first), "{first:?}");
    // Leaves claude:herder out and installs nothing: the mark is dropped.
    let second = w.copy(None).unwrap();
    assert!(second.copied.is_empty(), "{second:?}");
    assert!(too_large(&second), "{second:?}");
    // Shared again: the next copy refreshes it.
    w.holder.share("claude:herder", CLAUDE_LOGIN_AGAIN);
    let third = w.copy(None).unwrap();
    served.join().unwrap();
    assert_eq!(
        names(&third.copied),
        copied(&["claude:herder"]),
        "{third:?}"
    );
    assert_eq!(w.target.kept()["claude:herder"].0, CLAUDE_LOGIN_AGAIN);
}

/// A Codex account that never reads as signed in here is filled again on
/// every copy. That is no Claude login installed, so it does not keep the
/// mark: a re-shared Claude token still arrives (D8).
#[test]
fn followup_a_codex_account_filled_on_every_copy_does_not_hold_back_a_refresh() {
    let w = World::new("never-signed-in");
    let h = &w.holder;
    let (herder, work, huge) = (
        h.dir("claude:herder"),
        h.dir("codex:work"),
        h.dir("codex:huge"),
    );
    std::fs::write(work.join(LOGIN_FILE), CODEX_LOGIN).unwrap();
    std::fs::write(huge.join(LOGIN_FILE), "x".repeat(format::MAX_SEALED + 1)).unwrap();
    h.define(&[
        ("claude:herder", true, &herder),
        ("codex:work", false, &work),
        ("codex:huge", false, &huge),
    ]);
    h.share("claude:herder", CLAUDE_LOGIN);
    // On the target, Codex never says it is signed in.
    let never = w.target.root.join("bin").join("codex");
    std::fs::write(&never, "#!/bin/bash\nif [ \"$1 $2\" = 'login status' ]; then echo 'Not logged in'; exit 1; fi\nexit 1\n").unwrap();
    std::fs::set_permissions(&never, std::fs::Permissions::from_mode(0o755)).unwrap();
    let served = w.serve(3, as_is);
    let first = w.copy(None).unwrap();
    assert_eq!(
        names(&first.copied),
        copied(&["claude:herder", "codex:work"]),
        "{first:?}"
    );
    // The mark leaves claude:herder out; codex:work is filled again.
    let second = w.copy(None).unwrap();
    assert_eq!(names(&second.copied), copied(&["codex:work"]), "{second:?}");
    w.holder.share("claude:herder", CLAUDE_LOGIN_AGAIN);
    let third = w.copy(None).unwrap();
    served.join().unwrap();
    assert!(
        names(&third.copied).contains(&"claude:herder".to_string()),
        "{third:?}"
    );
    assert_eq!(w.target.kept()["claude:herder"].0, CLAUDE_LOGIN_AGAIN);
}

/// R-LOGIN-13: a holder older than login copy refuses `unknown_command`,
/// said as needing an update. So does a holder of a release between LC02
/// and LC04 (`not_holding`), which knows the command and refuses it the
/// same way: the target maps `unknown_command` to `CopyError::Outdated`
/// and nothing else to it, and never shows the holder's own words.
#[test]
fn lc04_an_older_holder_needs_updating() {
    fn older(_: &str, _: Result<HostCommand, HostAnswer>, _: HostAnswer) -> HostAnswer {
        admit(
            json!({ "type": "a-command-from-later" }),
            &DeviceId([7; 16]),
            None,
        )
        .unwrap_err()
    }
    fn between(_: &str, _: Result<HostCommand, HostAnswer>, _: HostAnswer) -> HostAnswer {
        not_holding()
    }
    fn other(_: &str, _: Result<HostCommand, HostAnswer>, _: HostAnswer) -> HostAnswer {
        HostAnswer::refused(
            "host_failed",
            "this machine could not read its accounts: \u{1b}[2Jbroken",
        )
    }
    let w = spec_world("older");
    for reply in [older as Reply, between] {
        let served = w.serve(1, reply);
        assert_eq!(w.copy(None), Err(CopyError::Outdated));
        served.join().unwrap();
    }
    // Any other refusal is said as itself, with nothing that moves a cursor.
    let served = w.serve(1, other);
    let Err(CopyError::Other(e)) = w.copy(None) else {
        panic!("not said as itself")
    };
    served.join().unwrap();
    assert_eq!(e.code, "host_failed");
    assert!(
        e.message.starts_with("arch refused: ") && !e.message.chars().any(char::is_control),
        "{}",
        e.message
    );
}

/// R-LOGIN-11: no login byte reaches what either machine returns or says,
/// a file either writes but the two a login rests in, or the registry in
/// the clear.
#[test]
fn lc04_the_bytes_are_never_logged_on_either_machine() {
    fn seen(id: &str, _: Result<HostCommand, HostAnswer>, own: HostAnswer) -> HostAnswer {
        SEEN.lock().unwrap().push(format!("{id} {own:?}"));
        own
    }
    let w = spec_world("never-shown");
    let served = w.serve(1, seen);
    let done = w.copy(None);
    served.join().unwrap();
    let said = [
        format!("{done:?}"),
        format!("{done:#?}"),
        SEEN.lock().unwrap().join("\n"),
    ];
    // What the registry carried: the command's answer as sealed, read back.
    let secrets = [CLAUDE_LOGIN, CODEX_LOGIN, "codex-login-0001"];
    for s in secrets {
        for text in &said {
            assert!(!text.contains(s), "a login in what was said: {text}");
        }
        for (path, bytes) in w.files() {
            assert!(
                !String::from_utf8_lossy(&bytes).contains(s),
                "a login in {}",
                path.display()
            );
        }
    }
    let answer = &SEEN.lock().unwrap()[0];
    assert!(answer.contains("Logins { sealed: "), "{answer}");
    for s in secrets {
        assert!(
            !answer.contains(&hex(s.as_bytes())),
            "the answer carries a login in the clear"
        );
    }
    assert!(done.is_ok(), "{done:?}");
}

static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
