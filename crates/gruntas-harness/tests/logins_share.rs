//! Login copy, the Claude half (the login copy spec, D3, R-LOGIN-1 to
//! R-LOGIN-4): `gruntas providers share` makes a Claude Code account's
//! login one another machine can be handed, and an account whose login was
//! received is launched with it.
//!
//! The acceptance tests for LC03, at the seam the spec's Testing decisions
//! name: the harness's share entry point and Claude backend, with a fake
//! `claude` on PATH that prints a fixed token and accepts it. The token is
//! a placeholder that matches no vendor prefix, and this file is one of
//! the few that may name Claude Code's token variable
//! (crates/gruntas/tests/claude_compliance.rs). So the fake is written out
//! here, at run time, from this file's own text: a fixture file naming the
//! variable would fail that test.

#![cfg(unix)]

use gruntas_client::logins::Login;
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::host::{Host, HostConfig};
use gruntas_harness::instances::Registry;
use gruntas_harness::logins::share::{Share, share};
use gruntas_harness::logins::{ShareError, ShareStep, ShareStopped, Shared};
use gruntas_harness::oauth::{LoginOrigin, Store};
use gruntas_harness::protocol::{Command, ModelRef, PermissionMode, TurnStatus};
use gruntas_harness::readiness::{self, Probe, Readiness};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[path = "common/terminal.rs"]
mod terminal;
use terminal::Terminal;

/// The token the fake `claude` prints: as long as one Claude Code prints.
const TOKEN: &str =
    "placeholder-shared-login-0001-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
/// Where the fake wraps it.
const WRAP: usize = 46;
/// What share puts the terminal back with after each sign-in.
const RESET: &str = "\x1b[?2026l\x1b[0m\x1b[?2004l\x1b[?1004l\x1b[<u\x1b[>4;0m\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25h";
/// Claude Code's own token variable.
const VARIABLE: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// One test at a time in this binary: one borrows the process's stderr,
/// and one sets the token variable in the process's environment.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A fake `claude`. `setup-token` behaves as its config directory's
/// `share` file says: nothing there, and it prints a sign-in URL with
/// bracketed paste turned on, then the token under its heading, wrapped
/// over two lines as Claude Code wraps it on a narrow terminal, then the
/// words after it and bracketed paste turned off; `apart` prints the
/// heading and the token in reads of their own, `together` the URL, the
/// heading and the token in one write; `fail` exits 3, `interrupt` is
/// stopped by a Ctrl-C, `stubborn` ignores Ctrl-C and hang-ups and never
/// ends, `leaves` exits 0 at the first key typed, `waits` runs until it is
/// ended, `no-token` prints the heading and nothing under it, `short` a
/// token too short to be one whole, `reworded` the token under a heading
/// gruntas does not know, `reworded-fail` the same, wrapped, and exits 3.
/// It writes where it ran to `setup-token-cwd`, and
/// its environment to `env-setup`.
/// `auth status` reports not signed in when the config directory holds a
/// `refuse` file, signed in when the token variable is set, or when
/// the config directory holds the recorded fake's `fake-login` (Claude
/// Code's own login, never a credential). Anything else is a session,
/// handed to the recorded fake, signed in when the variable is set. Each run on an account's
/// own config directory writes its environment there first (`env-auth`,
/// `env-run`).
fn fake_claude(root: &Path) -> String {
    let (head, tail) = TOKEN.split_at(WRAP);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/fake-claude");
    format!(
        r#"#!/bin/sh
dir="${{CLAUDE_CONFIG_DIR:-}}"
case "$dir" in '{root}'/*) ;; *) dir= ;; esac
if [ "$1" = setup-token ]; then
  [ -n "$dir" ] && pwd > "$dir/setup-token-cwd"
  [ -n "$dir" ] && env > "$dir/env-setup"
  how=$( [ -n "$dir" ] && cat "$dir/share" 2>/dev/null )
  url='\033[?25l\033[?2004hBrowser didn'"'"'t open? Use the url below to sign in (c to copy)\r\n\033]8;;https://example.invalid/sign-in\007https://example.invalid/sign-in\033]8;;\007\r\n\r\n'
  heading='\033[32mYour OAuth token (valid for 1 year):\033[39m\r\n\r\n'
  token='\033[33m{head}\033[39m\r\n\033[33m{tail}\033[39m\r\n\r\nStore this token securely. You won'"'"'t be able to see it again.\r\n\033[?2004l\033[?25h'
  case "$how" in
    together) printf "$url$heading$token"; exit 0 ;;
    apart) printf "$url$heading"; sleep 0.3; printf "$token"; exit 0 ;;
  esac
  # Before the URL, which the test types at.
  case "$how" in
    stubborn) trap '' INT HUP ;;
    leaves) stty raw -echo ;;
  esac
  printf "$url"
  case "$how" in
    fail) printf 'OAuth error: the sign-in failed\r\n'; exit 3 ;;
    interrupt) kill -INT $$; sleep 5; exit 0 ;;
    stubborn|waits) sleep 30; exit 0 ;;
    leaves) head -c 1 >/dev/null; exit 0 ;;
    no-token) printf '\033[1mYour OAuth token (valid for 1 year):\033[22m\r\n\r\nStore this token securely.\r\n'; exit 0 ;;
    short) printf "$heading"'placeholder-short-0002\r\n\r\nStore this token securely.\r\n'; exit 0 ;;
    reworded) printf 'Your token:\r\n\r\n{TOKEN}\r\n'; exit 0 ;;
    reworded-fail) printf 'Your token:\r\n\r\n{head}\r\n{tail}\r\n'; exit 3 ;;
  esac
  printf "$heading"
  printf "$token"
  exit 0
fi
if [ "$1 $2" = "auth status" ]; then
  [ -n "$dir" ] && env > "$dir/env-auth"
  if [ -n "$dir" ] && [ -f "$dir/refuse" ]; then echo '{{"loggedIn":false,"authMethod":"none"}}'; exit 1; fi
  if [ -n "${{{VARIABLE}:-}}" ]; then echo '{{"loggedIn":true,"authMethod":"oauth_token"}}'; exit 0; fi
  if [ -n "$dir" ] && [ -f "$dir/fake-login" ]; then echo '{{"loggedIn":true,"authMethod":"claude.ai"}}'; exit 0; fi
  echo '{{"loggedIn":false,"authMethod":"none"}}'; exit 1
fi
[ -n "$dir" ] && env > "$dir/env-run"
[ -n "$dir" ] && [ -n "${{{VARIABLE}:-}}" ] && touch "$dir/fake-login"
exec '{fixture}' "$@"
"#,
        root = root.display(),
        fixture = fixture.display(),
    )
}

struct World {
    root: PathBuf,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl World {
    /// A machine with the fake on PATH and the Claude Code accounts
    /// `accounts`, each with its own config directory under `dirs`.
    fn new(name: &str, accounts: &[&str]) -> World {
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!(
            "gruntas-logins-share-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["bin", "home", "gruntas", "repo/.git"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        let bin = root.join("bin/claude");
        std::fs::write(&bin, fake_claude(&root)).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut instances = serde_json::Map::new();
        for a in accounts {
            let dir = root.join("dirs").join(a.replace(':', "-"));
            std::fs::create_dir_all(&dir).unwrap();
            instances.insert(
                a.to_string(),
                json!({ "kind": "claude-code", "configDir": dir }),
            );
        }
        std::fs::write(
            root.join("gruntas/config.json"),
            serde_json::to_vec(&json!({ "instances": instances })).unwrap(),
        )
        .unwrap();
        World {
            root,
            _serial: serial,
        }
    }

    /// The machine another process made at `root`, which removes it.
    fn at(root: &str) -> std::mem::ManuallyDrop<World> {
        std::mem::ManuallyDrop::new(World {
            root: root.into(),
            _serial: SERIAL.lock().unwrap_or_else(|e| e.into_inner()),
        })
    }

    /// What the account's fake `setup-token` does.
    fn behaves(&self, account: &str, how: &str) {
        std::fs::write(self.dir(account).join("share"), how).unwrap();
    }

    fn env(&self) -> impl Fn(&str) -> String + '_ {
        move |k| match k {
            "PATH" => self.root.join("bin").display().to_string(),
            "HOME" => self.root.join("home").display().to_string(),
            "GRUNTAS_HOME" => self.root.join("gruntas").display().to_string(),
            _ => String::new(),
        }
    }

    fn credentials(&self) -> PathBuf {
        self.root.join("gruntas/credentials.json")
    }

    fn dir(&self, account: &str) -> PathBuf {
        self.root.join("dirs").join(account.replace(':', "-"))
    }

    fn store(&self) -> Store {
        Store::new(self.credentials())
    }

    /// `account`'s `logins` entry, as `(login, origin)`.
    fn kept(&self, account: &str) -> Option<(String, LoginOrigin)> {
        self.store().login(account).unwrap().map(|k| {
            (
                String::from_utf8(k.login.expose().to_vec()).unwrap(),
                k.origin,
            )
        })
    }

    fn keep(&self, account: &str, login: &str, origin: LoginOrigin) {
        self.store()
            .save_login(account, &Login::new(login.as_bytes().to_vec()), origin)
            .unwrap();
    }

    /// `share` at a terminal for `accounts`, with each step told as the CLI
    /// tells it, and what it showed on the terminal (stderr).
    fn share(&self, accounts: &[&str]) -> (Result<Shared, ShareError>, Vec<String>, String) {
        let ((got, steps), shown) = stderr_of(|| self.share_here(accounts));
        (got, steps, shown)
    }

    /// `share` on the process's own terminal.
    fn share_here(&self, accounts: &[&str]) -> (Result<Shared, ShareError>, Vec<String>) {
        let env = self.env();
        let provider = ProviderAuth {
            config: self.root.join("gruntas/config.json"),
            credentials: self.credentials(),
            env: &env,
        };
        let accounts: Vec<String> = accounts.iter().map(|a| a.to_string()).collect();
        let mut steps = Vec::new();
        let got = share(
            &Share {
                accounts: &accounts,
                provider: &provider,
                interactive: true,
            },
            &mut |s| {
                steps.push(match s {
                    ShareStep::SigningIn { account } => format!("signing in {account}"),
                    ShareStep::Shareable { account } => format!("shareable {account}"),
                })
            },
        );
        (got, steps)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Where `stderr_of` keeps what is written, as it is.
fn stderr_file() -> PathBuf {
    std::env::temp_dir().join(format!(
        "gruntas-logins-share-stderr-{}",
        std::process::id()
    ))
}

/// What `f` wrote to the process's stderr, the terminal share relays
/// Claude Code's screen to, while it ran.
fn stderr_of<T>(f: impl FnOnce() -> T) -> (T, String) {
    let path = stderr_file();
    let file = std::fs::File::create(&path).unwrap();
    // SAFETY: duplicating and restoring the process's own stderr, around `f`.
    let saved = unsafe { libc::dup(2) };
    assert!(saved >= 0);
    unsafe { libc::dup2(file.as_raw_fd(), 2) };
    let got = f();
    unsafe {
        libc::dup2(saved, 2);
        libc::close(saved);
    }
    let shown = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    (got, shown)
}

/// Each piece of the token as the fake prints it, and the whole.
fn token_pieces() -> [&'static str; 3] {
    let (head, tail) = TOKEN.split_at(WRAP);
    [TOKEN, head, tail]
}

/// `f`, a share, run with the process's stdin a pipe that `keys` are
/// written to once the sign-in URL is shown: what the person types.
fn typing<T>(keys: &'static [u8], f: impl FnOnce() -> T) -> T {
    let mut fds = [-1; 2];
    // SAFETY: pipe fills two descriptors; stdin is duplicated, replaced and
    // restored around `f`.
    unsafe { assert_eq!(libc::pipe(fds.as_mut_ptr()), 0) };
    let saved = unsafe { libc::dup(0) };
    unsafe { libc::dup2(fds[0], 0) };
    let w = fds[1];
    let typist = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        while !std::fs::read_to_string(stderr_file())
            .unwrap_or_default()
            .contains("https://example.invalid/sign-in")
        {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(20),
                "the URL is never shown"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: the pipe's write end, open until `f` is done.
        unsafe { libc::write(w, keys.as_ptr().cast(), keys.len()) };
    });
    let got = f();
    typist.join().unwrap();
    unsafe {
        libc::dup2(saved, 0);
        libc::close(saved);
        libc::close(fds[0]);
        libc::close(fds[1]);
    }
    got
}

/// R-LOGIN-1: off a terminal, share fails at once, having changed nothing.
#[test]
fn lc03_share_off_a_terminal_fails_at_once_and_changes_nothing() {
    let w = World::new("no-terminal", &["claude:work"]);
    let env = w.env();
    let provider = ProviderAuth {
        config: w.root.join("gruntas/config.json"),
        credentials: w.credentials(),
        env: &env,
    };
    let mut steps = 0;
    let got = share(
        &Share {
            accounts: &[],
            provider: &provider,
            interactive: false,
        },
        &mut |_: ShareStep<'_>| steps += 1,
    );
    assert_eq!(got, Err(ShareError::NoTerminal));
    assert_eq!(steps, 0);
    assert!(!w.credentials().exists(), "nothing was written");
    assert!(
        !w.dir("claude:work").join("setup-token-cwd").exists(),
        "Claude's sign-in never ran"
    );
}

/// R-LOGIN-2, R-LOGIN-3: with no names, every Claude Code account with no
/// shared token gets one: the guidance step, the vendor's sign-in command
/// run with that account's config directory in gruntas's own directory, the
/// token kept in the credentials file's `logins`, marked made here. With
/// names, those accounts, a new token replacing the one a named account had.
#[test]
fn lc03_share_makes_and_keeps_a_token_for_each_claude_account() {
    let w = World::new("makes", &["claude:a", "claude:b", "claude:c"]);
    w.keep("claude:c", "placeholder-old-login-0000", LoginOrigin::Made);
    let (got, steps, shown) = w.share(&[]);
    // The default account `claude` too: it runs the fake on PATH.
    assert_eq!(
        got,
        Ok(Shared {
            shareable: vec!["claude".into(), "claude:a".into(), "claude:b".into()],
            ..Shared::default()
        }),
        "{shown}"
    );
    assert_eq!(
        steps,
        [
            "signing in claude",
            "shareable claude",
            "signing in claude:a",
            "shareable claude:a",
            "signing in claude:b",
            "shareable claude:b"
        ]
    );
    for a in ["claude", "claude:a", "claude:b"] {
        assert_eq!(
            w.kept(a),
            Some((TOKEN.to_string(), LoginOrigin::Made)),
            "{a}"
        );
    }
    assert_eq!(
        w.kept("claude:c"),
        Some(("placeholder-old-login-0000".into(), LoginOrigin::Made)),
        "an account with a token is left out"
    );
    let neutral = w.root.join("gruntas").join(gruntas_api::home::READINESS);
    assert_eq!(
        std::fs::read_to_string(w.dir("claude:a").join("setup-token-cwd"))
            .unwrap()
            .trim(),
        neutral.display().to_string(),
        "run with the account's config directory, in gruntas's own directory"
    );
    assert!(
        shown.contains("https://example.invalid/sign-in") && shown.contains("c to copy"),
        "the sign-in URL and key are relayed: {shown:?}"
    );
    // Bracketed paste, turned on before the heading and off after it, is
    // put back after each sign-in by the reset.
    assert!(shown.contains("\x1b[?2004h"), "{shown:?}");
    assert_eq!(shown.matches(RESET).count(), 3, "{shown:?}");
    assert!(shown.ends_with(&format!("{RESET}\n")), "{shown:?}");

    // With none named and every account shareable, nothing is asked.
    let (got, steps, _) = w.share(&[]);
    assert_eq!(
        got,
        Ok(Shared {
            already_shareable: true,
            ..Shared::default()
        })
    );
    assert!(steps.is_empty());

    // Named: a new token replaces the one it had; nothing else is asked.
    let (got, steps, _) = w.share(&["claude:c"]);
    assert_eq!(
        got,
        Ok(Shared {
            shareable: vec!["claude:c".into()],
            ..Shared::default()
        })
    );
    assert_eq!(steps, ["signing in claude:c", "shareable claude:c"]);
    assert_eq!(
        w.kept("claude:c"),
        Some((TOKEN.to_string(), LoginOrigin::Made))
    );

    // An account on a token another machine handed it keeps running on a
    // token: the new one, still received. Claude's sign-in ran without
    // the old one.
    w.keep(
        "claude:c",
        "placeholder-old-login-0000",
        LoginOrigin::Received,
    );
    let (got, _, _) = w.share(&["claude:c"]);
    assert_eq!(
        got,
        Ok(Shared {
            shareable: vec!["claude:c".into()],
            ..Shared::default()
        })
    );
    assert_eq!(
        w.kept("claude:c"),
        Some((TOKEN.to_string(), LoginOrigin::Received))
    );
    assert_eq!(
        variable_in(&w.dir("claude:c").join("env-setup")),
        None,
        "the sign-in never sees a token"
    );

    // A name that is no Claude Code account here fails before anything runs.
    let (got, steps, _) = w.share(&["claude:c", "codex"]);
    let Err(ShareError::Other(e)) = got else {
        panic!("{got:?}")
    };
    assert_eq!(e.code, "no_instance");
    assert!(steps.is_empty());
}

/// R-LOGIN-2: an account whose sign-in fails or is cancelled keeps whatever
/// it had, and the summary names it with why.
#[test]
fn lc03_a_failed_or_cancelled_sign_in_keeps_what_the_account_had() {
    let w = World::new(
        "stopped",
        &["claude:fails", "claude:interrupted", "claude:no-token"],
    );
    std::fs::write(w.dir("claude:fails").join("share"), "fail").unwrap();
    std::fs::write(w.dir("claude:interrupted").join("share"), "interrupt").unwrap();
    std::fs::write(w.dir("claude:no-token").join("share"), "no-token").unwrap();
    w.keep(
        "claude:fails",
        "placeholder-old-login-0000",
        LoginOrigin::Made,
    );
    let (got, steps, shown) = w.share(&["claude:fails", "claude:interrupted", "claude:no-token"]);
    let want = Shared {
        not_shared: vec![
            ("claude:fails".into(), ShareStopped::Failed),
            ("claude:interrupted".into(), ShareStopped::Cancelled),
            ("claude:no-token".into(), ShareStopped::Failed),
        ],
        ..Shared::default()
    };
    assert_eq!(got, Ok(want), "{shown}");
    assert_eq!(
        steps,
        [
            "signing in claude:fails",
            "signing in claude:interrupted",
            "signing in claude:no-token"
        ]
    );
    assert_eq!(
        w.kept("claude:fails"),
        Some(("placeholder-old-login-0000".into(), LoginOrigin::Made)),
        "a failed sign-in keeps what it had"
    );
    assert_eq!(
        (w.kept("claude:interrupted"), w.kept("claude:no-token")),
        (None, None)
    );
    assert!(
        shown.contains("the sign-in failed"),
        "a failure's own words are shown: {shown:?}"
    );
}

fn prompt(model: &str) -> Command {
    let (instance, model) = model.split_once('/').unwrap();
    Command::Prompt {
        rollover: None,
        session_id: None,
        text: "hello".into(),
        images: Vec::new(),
        model: Some(ModelRef {
            instance: instance.into(),
            model: model.into(),
        }),
        permission_mode: PermissionMode::Default,
        toolset: None,
        effort: None,
        budget: None,
        attendance: None,
        fenced: false,
        origin: None,
    }
}

/// How a turn ended, and its error as `(code, status, message)`.
type Ended = (TurnStatus, Option<(String, Option<u16>, String)>);

/// One turn of a session on each account.
fn turns(w: &World, registry: Registry, accounts: &[&str]) -> Vec<Ended> {
    let host = Host::new(HostConfig {
        sessions_dir: w.root.join("gruntas/sessions"),
        cwd: w.root.join("repo"),
        registry,
        gruntas_version: "test".into(),
        pricer: Arc::new(|_, _, _| None),
        catalog: Arc::new(|_, _| None),
        credentials: w.credentials(),
        trust: gruntas_harness::trust::allow_all(),
        publisher: None,
        permissions: gruntas_harness::permissions::Config {
            home: Some(w.root.join("home")),
            ..Default::default()
        },
        agents: gruntas_harness::agents::AgentsConfig::none(),
        session: Default::default(),
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut ended = Vec::new();
        for a in accounts {
            let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
            let drain = async { while rx.recv().await.is_some() {} };
            let (r, ()) = tokio::join!(host.execute(prompt(&format!("{a}/sonnet")), tx), drain);
            let r = r.unwrap().unwrap();
            ended.push((
                r.status,
                r.error.map(|e| (e.code, e.http_status, e.message)),
            ));
        }
        host.shutdown().await;
        ended
    })
}

/// A session on a received token that Claude refuses says to share the
/// account again where the token came from, never to sign in here.
#[test]
fn lc03_a_received_token_refused_during_a_session_says_where_to_share_it_again() {
    let w = World::new("refused-turn", &["claude:received", "claude:own"]);
    w.keep("claude:received", TOKEN, LoginOrigin::Received);
    std::fs::write(w.dir("claude:own").join("fake-login"), "").unwrap();
    let scenario = w.root.join("refused.jsonl");
    std::fs::write(&scenario, "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"api_error_status\":401,\"result\":\"API Error: 401\",\"session_id\":\"{{SESSION}}\"}\n").unwrap();
    let path = w.root.join("gruntas/config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for a in ["claude:received", "claude:own"] {
        config["instances"][a]["env"] = json!({ "FAKE_CLAUDE_SCENARIO": scenario });
    }
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    let env = w.env();
    let provider = ProviderAuth {
        config: path,
        credentials: w.credentials(),
        env: &env,
    };
    let registry = Registry::resolve(&provider.definitions().unwrap(), &env);
    let ended = turns(&w, registry, &["claude:received", "claude:own"]);
    let error = |at: usize| ended[at].1.clone().unwrap_or_else(|| panic!("{ended:?}"));
    let (code, status, message) = error(0);
    assert_eq!((code.as_str(), status), ("not_authenticated", Some(401)));
    assert!(message.contains("its copied token was refused: run gruntas providers share claude:received on the machine it came from") && !message.contains("Claude's own login"), "{message}");
    let (code, status, message) = error(1);
    assert_eq!((code.as_str(), status), ("not_authenticated", Some(401)));
    assert!(
        message.contains("Claude's own login") && !message.contains("copied token"),
        "{message}"
    );
}

/// The token variable's value in an environment dump: none when unset.
fn variable_in(dump: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dump).unwrap_or_else(|e| panic!("{}: {e}", dump.display()));
    text.lines()
        .find_map(|l| l.strip_prefix(&format!("{VARIABLE}=")).map(String::from))
}

/// R-LOGIN-4: an account whose `logins` entry was received by copy is
/// launched, checked for readiness and asked its auth status with the
/// token in Claude Code's token variable; every other Claude Code launch
/// clears that variable, so one exported in a shell never applies.
#[test]
fn lc03_a_received_login_is_launched_with_the_token_and_every_other_launch_clears_it() {
    let w = World::new(
        "launch",
        &[
            "claude:received",
            "claude:made",
            "claude:none",
            "claude:refused",
        ],
    );
    w.keep("claude:received", TOKEN, LoginOrigin::Received);
    w.keep("claude:refused", TOKEN, LoginOrigin::Received);
    std::fs::write(w.dir("claude:refused").join("refuse"), "").unwrap();
    w.keep(
        "claude:made",
        "placeholder-made-login-0002",
        LoginOrigin::Made,
    );
    // The account that made its token, and the one with none, run on
    // Claude Code's own login.
    for a in ["claude:made", "claude:none"] {
        std::fs::write(w.dir(a).join("fake-login"), "").unwrap();
    }
    // SAFETY: this binary's tests run one at a time (`SERIAL`), and nothing
    // else here reads the environment while it is set.
    unsafe { std::env::set_var(VARIABLE, "placeholder-exported-login-0003") };
    let env = w.env();
    let provider = ProviderAuth {
        config: w.root.join("gruntas/config.json"),
        credentials: w.credentials(),
        env: &env,
    };
    let registry = Registry::resolve(&provider.definitions().unwrap(), &env);
    let accounts = ["claude:received", "claude:made", "claude:none"];

    // Readiness, and so `claude auth status`.
    let resolved: Vec<_> = accounts.iter().map(|a| registry.get(a).unwrap()).collect();
    let probe = Probe::at(readiness::neutral_dir(&w.root.join("gruntas")).unwrap());
    let reports = readiness::check_all(&resolved, &w.credentials(), &probe);
    assert!(
        matches!(&reports[0].readiness, Readiness::Ready { .. }),
        "{:?}",
        reports[0]
    );
    for r in &reports {
        assert!(matches!(&r.readiness, Readiness::Ready { .. }), "{r:?}");
    }

    // A session on each.
    for (a, (status, error)) in accounts.iter().zip(turns(&w, registry, &accounts)) {
        assert_eq!(status, TurnStatus::Completed, "{a}: {error:?}");
    }
    unsafe { std::env::remove_var(VARIABLE) };

    // A received token Claude refuses: a new one comes from the machine it
    // came from, never from Claude's own login here.
    let registry = Registry::resolve(&provider.definitions().unwrap(), &env);
    let refused = readiness::check_all(
        &[registry.get("claude:refused").unwrap()],
        &w.credentials(),
        &probe,
    );
    assert!(
        matches!(refused[0].readiness, Readiness::NotSignedIn),
        "{:?}",
        refused[0]
    );
    assert_eq!(
        refused[0].fix.as_deref(),
        Some(
            "its copied token was refused: run gruntas providers share claude:refused on the machine it came from, then gruntas providers copy --from that machine"
        )
    );

    for dump in ["env-auth", "env-run"] {
        assert_eq!(
            variable_in(&w.dir("claude:received").join(dump)).as_deref(),
            Some(TOKEN),
            "{dump}: a received login is passed"
        );
        assert_eq!(
            variable_in(&w.dir("claude:made").join(dump)),
            None,
            "{dump}: a login made here is only served"
        );
        assert_eq!(
            variable_in(&w.dir("claude:none").join(dump)),
            None,
            "{dump}: an exported token never applies"
        );
    }
}

/// R-LOGIN-11: the token reaches no output: not the terminal when share
/// captures it, nor a step, the summary, an error or the account's config
/// directory. Only the credentials file keeps it.
#[test]
fn lc03_the_token_is_never_shown_or_logged() {
    let w = World::new("never-shown", &["claude:a", "claude:fails"]);
    std::fs::write(w.dir("claude:fails").join("share"), "fail").unwrap();
    let (got, steps, shown) = w.share(&[]);
    let said = format!("{got:?} {steps:?}");
    assert!(
        said.contains("Shareable") || said.contains("shareable"),
        "{said}"
    );
    let (err, _, shown_too) = w.share(&["claude:a", "claude:nobody"]);
    let errors = format!("{err:?}");
    assert!(
        std::fs::read_to_string(w.credentials())
            .unwrap()
            .contains(TOKEN),
        "the token was captured and kept"
    );
    let mut everything = vec![
        ("terminal", shown),
        ("terminal, again", shown_too),
        ("steps and summary", said),
        ("error", errors),
    ];
    for dir in ["claude:a", "claude:fails"] {
        for e in std::fs::read_dir(w.dir(dir)).unwrap().flatten() {
            everything.push((
                "config directory",
                std::fs::read_to_string(e.path()).unwrap_or_default(),
            ));
        }
    }
    for (what, text) in everything {
        for piece in token_pieces() {
            assert!(!text.contains(piece), "{what} holds the token: {text:?}");
        }
    }
}

/// What share relays is cut where the heading starts, however Claude Code's
/// writes are split: the URL in the same write as the heading is shown, the
/// token is not, and a token that comes in a read after its heading is still
/// taken.
#[test]
fn lc03_the_screen_is_shown_up_to_the_heading_however_it_is_read() {
    let w = World::new("reads", &["claude:together", "claude:apart"]);
    std::fs::write(w.dir("claude:together").join("share"), "together").unwrap();
    std::fs::write(w.dir("claude:apart").join("share"), "apart").unwrap();
    for a in ["claude:together", "claude:apart"] {
        let (got, _, shown) = w.share(&[a]);
        assert_eq!(
            got,
            Ok(Shared {
                shareable: vec![a.into()],
                ..Shared::default()
            }),
            "{a}: {shown:?}"
        );
        assert_eq!(
            w.kept(a),
            Some((TOKEN.to_string(), LoginOrigin::Made)),
            "{a}"
        );
        assert!(
            shown.contains("https://example.invalid/sign-in"),
            "{a}: the URL is relayed: {shown:?}"
        );
        assert!(
            !shown.contains("OAuth"),
            "{a}: the heading is not: {shown:?}"
        );
        for piece in token_pieces() {
            assert!(!shown.contains(piece), "{a}: the token is not: {shown:?}");
        }
        assert!(shown.ends_with(&format!("{RESET}\n")), "{a}: {shown:?}");
    }
}

/// R-LOGIN-2: a token too short to be whole is never kept, a Claude Code
/// whose screen has no heading gruntas knows is never a success (and, when
/// it failed after showing what may be a token, says so), and an
/// account whose Claude Code is not here is named so, with no sign-in said
/// to open.
#[test]
fn lc03_a_token_not_taken_whole_or_not_recognised_is_never_kept() {
    let w = World::new(
        "unsure",
        &["claude:short", "claude:reworded", "claude:reworded-fail"],
    );
    std::fs::write(w.dir("claude:short").join("share"), "short").unwrap();
    std::fs::write(w.dir("claude:reworded").join("share"), "reworded").unwrap();
    w.behaves("claude:reworded-fail", "reworded-fail");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.root.join("gruntas/config.json")).unwrap())
            .unwrap();
    config["instances"]["claude:missing"] = json!({ "kind": "claude-code", "binary": w.root.join("bin/no-such-claude"), "configDir": w.dir("claude:missing") });
    std::fs::write(
        w.root.join("gruntas/config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let (got, steps, shown) = w.share(&[
        "claude:short",
        "claude:reworded",
        "claude:reworded-fail",
        "claude:missing",
    ]);
    let want = Shared {
        not_shared: vec![
            ("claude:short".into(), ShareStopped::Failed),
            ("claude:reworded".into(), ShareStopped::MayBeShown),
            ("claude:reworded-fail".into(), ShareStopped::MayBeShown),
            ("claude:missing".into(), ShareStopped::NotInstalled),
        ],
        ..Shared::default()
    };
    assert_eq!(got, Ok(want), "{shown:?}");
    assert_eq!(
        steps,
        [
            "signing in claude:short",
            "signing in claude:reworded",
            "signing in claude:reworded-fail"
        ]
    );
    assert_eq!(
        (
            w.kept("claude:short"),
            w.kept("claude:reworded"),
            w.kept("claude:missing")
        ),
        (None, None, None)
    );
}

/// A Claude Code that ignores Ctrl-C does not hold the person: a second
/// Ctrl-C hangs up its session, then kills it. However the terminal sends
/// it: Claude Code may have turned the kitty keyboard protocol or
/// modifyOtherKeys on.
#[test]
fn lc03_a_second_ctrl_c_ends_a_claude_code_that_ignores_the_first() {
    let w = World::new("stubborn", &["claude:stubborn"]);
    w.behaves("claude:stubborn", "stubborn");
    for keys in [
        b"\x03\x03".as_slice(),
        b"\x1b[99;5u\x1b[99;5u",
        b"\x1b[99;5:1u\x1b[99;5:3u\x1b[99;5:1u",
        b"\x1b[27;5;99~\x1b[27;5;99~",
    ] {
        let started = std::time::Instant::now();
        let (got, _, shown) = typing(keys, || w.share(&["claude:stubborn"]));
        assert_eq!(
            got,
            Ok(Shared {
                not_shared: vec![("claude:stubborn".into(), ShareStopped::Cancelled)],
                ..Shared::default()
            }),
            "{keys:?}: {shown:?}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "ended at once, not when it chose to: {:?}",
            started.elapsed()
        );
        assert!(shown.ends_with(&format!("{RESET}\n")), "{shown:?}");
    }
}

/// One Ctrl-C Claude Code does nothing about ends it too, 3 seconds later.
#[test]
fn lc03_a_ctrl_c_claude_code_ignores_ends_it_after_three_seconds() {
    let w = World::new("ignored", &["claude:stubborn"]);
    w.behaves("claude:stubborn", "stubborn");
    let started = std::time::Instant::now();
    // Pressed and released: one Ctrl-C.
    let (got, _, shown) = typing(b"\x1b[99;5:1u\x1b[99;5:3u", || {
        w.share(&["claude:stubborn"])
    });
    assert_eq!(
        got,
        Ok(Shared {
            not_shared: vec![("claude:stubborn".into(), ShareStopped::Cancelled)],
            ..Shared::default()
        }),
        "{shown:?}"
    );
    assert!(
        (3..15).contains(&started.elapsed().as_secs()),
        "{:?}",
        started.elapsed()
    );
    assert!(shown.ends_with(&format!("{RESET}\n")), "{shown:?}");
}

/// A Claude Code that exits as done on a Ctrl-C was cancelled: it is not
/// one that may have shown a token.
#[test]
fn lc03_a_claude_code_that_exits_cleanly_on_ctrl_c_was_cancelled() {
    let w = World::new("leaves", &["claude:leaves"]);
    w.behaves("claude:leaves", "leaves");
    for keys in [
        b"\x03".as_slice(),
        b"\x1b[99;5u",
        b"\x1b[99;5:1u",
        b"\x1b[27;5;99~",
    ] {
        let (got, _, shown) = typing(keys, || w.share(&["claude:leaves"]));
        assert_eq!(
            got,
            Ok(Shared {
                not_shared: vec![("claude:leaves".into(), ShareStopped::Cancelled)],
                ..Shared::default()
            }),
            "{keys:?}: {shown:?}"
        );
    }
}

/// Where a test's second process finds the machine the first made.
const ROOT: &str = "GRUNTAS_LC03_ROOT";

/// A SIGTERM ends Claude Code, puts the terminal back and then ends
/// gruntas as it would have.
#[test]
fn lc03_a_sigterm_restores_the_terminal_and_ends_gruntas() {
    use std::os::unix::process::ExitStatusExt;
    if let Ok(root) = std::env::var(ROOT) {
        let _ = World::at(&root).share_here(&["claude:waits"]);
        println!("gruntas went on");
        std::process::exit(0);
    }
    let w = World::new("sigterm", &["claude:waits"]);
    w.behaves("claude:waits", "waits");
    let root = w.root.display().to_string();
    let mut t = Terminal::run(Terminal::this_test(
        "lc03_a_sigterm_restores_the_terminal_and_ends_gruntas",
        &[(ROOT, &root)],
    ));
    t.wait_for("https://example.invalid/sign-in");
    assert_eq!(
        t.echo_and_lines(),
        (false, false),
        "raw while Claude Code runs"
    );
    t.signal(libc::SIGTERM);
    assert_eq!(t.ended().signal(), Some(libc::SIGTERM), "{:?}", t.shown());
    assert_eq!(t.echo_and_lines(), (true, true));
    assert!(
        t.shown().contains(RESET) && !t.shown().contains("gruntas went on"),
        "{:?}",
        t.shown()
    );
}

/// Started with SIGCHLD ignored, gruntas may never learn how Claude Code
/// exited: that is an exit all the same, and never a success. Linux drops
/// the status, so the run failed; macOS can still hand it over, and then an
/// exit of 0 with no token seen is one that may have shown it.
#[test]
fn lc03_an_exit_status_that_cannot_be_had_ends_the_run() {
    use std::os::unix::process::CommandExt;
    if let Ok(root) = std::env::var(ROOT) {
        let got = World::at(&root).share_here(&["claude:quick"]);
        println!("got {got:?}");
        std::process::exit(0);
    }
    let w = World::new("sigchld", &["claude:quick"]);
    // Builtins alone: a shell that inherits SIGCHLD ignored may lose its own children's exits.
    std::fs::write(
        w.root.join("bin/claude"),
        "#!/bin/sh\nprintf 'opening a browser\\r\\n'\nexit 0\n",
    )
    .unwrap();
    let root = w.root.display().to_string();
    let mut cmd = Terminal::this_test(
        "lc03_an_exit_status_that_cannot_be_had_ends_the_run",
        &[(ROOT, &root)],
    );
    // SAFETY: signal is async-signal-safe, and an ignored signal stays ignored over exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        })
    };
    let mut t = Terminal::run(cmd);
    assert!(t.ended().success(), "{:?}", t.shown());
    let stopped = |why: &str| {
        t.shown().contains(&format!(
            r#"shareable: [], not_shared: [("claude:quick", {why})]"#
        ))
    };
    assert!(t.shown().contains("opening a browser"), "{:?}", t.shown());
    assert!(
        stopped("Failed") || (!cfg!(target_os = "linux") && stopped("MayBeShown")),
        "{:?}",
        t.shown()
    );
    assert_eq!(t.echo_and_lines(), (true, true));
}

/// R-LOGIN-4: the designated assistant's runs on an account whose token was
/// received carry it, as every other launch of that account does.
#[test]
fn lc03_the_assistant_runs_a_received_account_on_its_token() {
    use gruntas_harness::assistant::{Adapter, Run, RunKind, Tools};
    use gruntas_harness::engine::BoxFuture;
    struct NoTools;
    impl Tools for NoTools {
        fn call<'a>(
            &'a self,
            _: &'a str,
            _: &'a serde_json::Value,
        ) -> BoxFuture<'a, Result<serde_json::Value, String>> {
            Box::pin(async { Ok(json!({})) })
        }
    }
    let w = World::new("assistant", &[]);
    w.keep("claude:received", TOKEN, LoginOrigin::Received);
    let dir = w.dir("claude:received");
    std::fs::create_dir_all(&dir).unwrap();
    // A Claude Code that writes its environment down, then runs as the
    // assistant's fake does.
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/fake-claude-assistant");
    let bin = w.root.join("bin/claude-assistant");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nenv > \"$CLAUDE_CONFIG_DIR/env-assistant\"\nexec '{}' \"$@\"\n",
            fake.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = json!({ "instances": { "claude:received": { "kind": "claude-code", "binary": bin, "configDir": dir, "env": { "FAKE_ASSISTANT_SCRIPT": "say done" } } } });
    std::fs::write(
        w.root.join("gruntas/config.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let designation: gruntas_client::assistant::Designation = serde_json::from_value(json!({ "device": "00", "account": "claude:received", "epoch": 1, "reach": [], "leaseStart": "2026-01-01T00:00:00Z", "brief": "" })).unwrap();
    let adapter = gruntas_harness::sync::designated::account_adapter(
        &w.root.join("gruntas"),
        &w.root.join("daemon"),
        &designation,
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _ = rt.block_on(adapter.run(
        &Run {
            kind: RunKind::Triage,
            model: None,
            prompt: "go".into(),
        },
        &NoTools,
    ));
    assert_eq!(
        variable_in(&dir.join("env-assistant")).as_deref(),
        Some(TOKEN),
        "a received login is passed to the assistant's runs"
    );
}
