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
use gruntas_harness::logins::share::{share, Share};
use gruntas_harness::logins::{ShareError, ShareStep, ShareStopped, Shared};
use gruntas_harness::oauth::{LoginOrigin, Store};
use gruntas_harness::protocol::{Command, ModelRef, PermissionMode, TurnStatus};
use gruntas_harness::readiness::{self, Probe, Readiness};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The token the fake `claude` prints.
const TOKEN: &str = "placeholder-shared-login-0001";
/// Claude Code's own token variable.
const VARIABLE: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// One test at a time in this binary: one borrows the process's stderr,
/// and one sets the token variable in the process's environment.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A fake `claude`. `setup-token` behaves as its config directory's
/// `share` file says: nothing there, and it prints a sign-in URL, then the
/// token under its heading, wrapped over two lines as Claude Code wraps it
/// on a narrow terminal, then the words after it; `fail` exits 3,
/// `interrupt` is stopped by a Ctrl-C, `no-token` prints the heading and
/// nothing under it. It writes where it ran to `setup-token-cwd`.
/// `auth status` reports signed in when the token variable is set, or when
/// the config directory holds the recorded fake's `fake-login` (Claude
/// Code's own login, never a credential). Anything else is a session,
/// handed to the recorded fake, signed in when the variable is set. Each run on an account's
/// own config directory writes its environment there first (`env-auth`,
/// `env-run`).
fn fake_claude(root: &Path) -> String {
    let (head, tail) = TOKEN.split_at(17);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/fake-claude");
    format!(
        r#"#!/bin/sh
dir="${{CLAUDE_CONFIG_DIR:-}}"
case "$dir" in '{root}'/*) ;; *) dir= ;; esac
if [ "$1" = setup-token ]; then
  [ -n "$dir" ] && pwd > "$dir/setup-token-cwd"
  how=$( [ -n "$dir" ] && cat "$dir/share" 2>/dev/null )
  printf '\033[?25lBrowser didn'"'"'t open? Use the url below to sign in (c to copy)\r\n\033]8;;https://example.invalid/sign-in\007https://example.invalid/sign-in\033]8;;\007\r\n\r\n'
  case "$how" in
    fail) printf 'OAuth error: the sign-in failed\r\n'; exit 3 ;;
    interrupt) kill -INT $$; sleep 5; exit 0 ;;
    no-token) printf '\033[1mYour OAuth token (valid for 1 year):\033[22m\r\n\r\nStore this token securely.\r\n'; exit 0 ;;
  esac
  printf '\033[32mYour OAuth token (valid for 1 year):\033[39m\r\n\r\n\033[33m{head}\033[39m\r\n\033[33m{tail}\033[39m\r\n\r\nStore this token securely. You won'"'"'t be able to see it again.\r\n\033[?25h'
  exit 0
fi
if [ "$1 $2" = "auth status" ]; then
  [ -n "$dir" ] && env > "$dir/env-auth"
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
        let root = std::env::temp_dir().join(format!("gruntas-logins-share-{}-{name}", std::process::id()));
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
            instances.insert(a.to_string(), json!({ "kind": "claude-code", "configDir": dir }));
        }
        std::fs::write(root.join("gruntas/config.json"), serde_json::to_vec(&json!({ "instances": instances })).unwrap()).unwrap();
        World { root, _serial: serial }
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
        self.store().login(account).unwrap().map(|k| (String::from_utf8(k.login.expose().to_vec()).unwrap(), k.origin))
    }

    fn keep(&self, account: &str, login: &str, origin: LoginOrigin) {
        self.store().save_login(account, &Login::new(login.as_bytes().to_vec()), origin).unwrap();
    }

    /// `share` at a terminal for `accounts`, with each step told as the CLI
    /// tells it, and what it showed on the terminal (stderr).
    fn share(&self, accounts: &[&str]) -> (Result<Shared, ShareError>, Vec<String>, String) {
        let env = self.env();
        let provider = ProviderAuth { config: self.root.join("gruntas/config.json"), credentials: self.credentials(), env: &env };
        let accounts: Vec<String> = accounts.iter().map(|a| a.to_string()).collect();
        let mut steps = Vec::new();
        let (got, shown) = stderr_of(|| {
            share(&Share { accounts: &accounts, provider: &provider, interactive: true }, &mut |s| {
                steps.push(match s {
                    ShareStep::SigningIn { account } => format!("signing in {account}"),
                    ShareStep::Shareable { account } => format!("shareable {account}"),
                })
            })
        });
        (got, steps, shown)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// What `f` wrote to the process's stderr, the terminal share relays
/// Claude Code's screen to, while it ran.
fn stderr_of<T>(f: impl FnOnce() -> T) -> (T, String) {
    let path = std::env::temp_dir().join(format!("gruntas-logins-share-stderr-{}", std::process::id()));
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
    let (head, tail) = TOKEN.split_at(17);
    [TOKEN, head, tail]
}

/// R-LOGIN-1: off a terminal, share fails at once, having changed nothing.
#[test]
fn lc03_share_off_a_terminal_fails_at_once_and_changes_nothing() {
    let w = World::new("no-terminal", &["claude:work"]);
    let env = w.env();
    let provider = ProviderAuth { config: w.root.join("gruntas/config.json"), credentials: w.credentials(), env: &env };
    let mut steps = 0;
    let got = share(&Share { accounts: &[], provider: &provider, interactive: false }, &mut |_: ShareStep<'_>| steps += 1);
    assert_eq!(got, Err(ShareError::NoTerminal));
    assert_eq!(steps, 0);
    assert!(!w.credentials().exists(), "nothing was written");
    assert!(!w.dir("claude:work").join("setup-token-cwd").exists(), "Claude's sign-in never ran");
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
    assert_eq!(got, Ok(Shared { shareable: vec!["claude".into(), "claude:a".into(), "claude:b".into()], not_shared: vec![] }), "{shown}");
    assert_eq!(steps, ["signing in claude", "shareable claude", "signing in claude:a", "shareable claude:a", "signing in claude:b", "shareable claude:b"]);
    for a in ["claude", "claude:a", "claude:b"] {
        assert_eq!(w.kept(a), Some((TOKEN.to_string(), LoginOrigin::Made)), "{a}");
    }
    assert_eq!(w.kept("claude:c"), Some(("placeholder-old-login-0000".into(), LoginOrigin::Made)), "an account with a token is left out");
    let neutral = w.root.join("gruntas").join(gruntas_api::home::READINESS);
    assert_eq!(std::fs::read_to_string(w.dir("claude:a").join("setup-token-cwd")).unwrap().trim(), neutral.display().to_string(), "run with the account's config directory, in gruntas's own directory");
    assert!(shown.contains("https://example.invalid/sign-in") && shown.contains("c to copy"), "the sign-in URL and key are relayed: {shown:?}");

    // Named: a new token replaces the one it had; nothing else is asked.
    w.keep("claude:c", "placeholder-old-login-0000", LoginOrigin::Received);
    let (got, steps, _) = w.share(&["claude:c"]);
    assert_eq!(got, Ok(Shared { shareable: vec!["claude:c".into()], not_shared: vec![] }));
    assert_eq!(steps, ["signing in claude:c", "shareable claude:c"]);
    assert_eq!(w.kept("claude:c"), Some((TOKEN.to_string(), LoginOrigin::Made)));

    // A name that is no Claude Code account here fails before anything runs.
    let (got, steps, _) = w.share(&["claude:c", "codex"]);
    let Err(ShareError::Other(e)) = got else { panic!("{got:?}") };
    assert_eq!(e.code, "no_instance");
    assert!(steps.is_empty());
}

/// R-LOGIN-2: an account whose sign-in fails or is cancelled keeps whatever
/// it had, and the summary names it with why.
#[test]
fn lc03_a_failed_or_cancelled_sign_in_keeps_what_the_account_had() {
    let w = World::new("stopped", &["claude:fails", "claude:interrupted", "claude:no-token"]);
    std::fs::write(w.dir("claude:fails").join("share"), "fail").unwrap();
    std::fs::write(w.dir("claude:interrupted").join("share"), "interrupt").unwrap();
    std::fs::write(w.dir("claude:no-token").join("share"), "no-token").unwrap();
    w.keep("claude:fails", "placeholder-old-login-0000", LoginOrigin::Made);
    let (got, steps, shown) = w.share(&["claude:fails", "claude:interrupted", "claude:no-token"]);
    let want = Shared { shareable: vec![], not_shared: vec![("claude:fails".into(), ShareStopped::Failed), ("claude:interrupted".into(), ShareStopped::Cancelled), ("claude:no-token".into(), ShareStopped::Failed)] };
    assert_eq!(got, Ok(want), "{shown}");
    assert_eq!(steps, ["signing in claude:fails", "signing in claude:interrupted", "signing in claude:no-token"]);
    assert_eq!(w.kept("claude:fails"), Some(("placeholder-old-login-0000".into(), LoginOrigin::Made)), "a failed sign-in keeps what it had");
    assert_eq!((w.kept("claude:interrupted"), w.kept("claude:no-token")), (None, None));
    assert!(shown.contains("the sign-in failed"), "a failure's own words are shown: {shown:?}");
}

fn prompt(model: &str) -> Command {
    let (instance, model) = model.split_once('/').unwrap();
    Command::Prompt {
        rollover: None,
        session_id: None,
        text: "hello".into(),
        images: Vec::new(),
        model: Some(ModelRef { instance: instance.into(), model: model.into() }),
        permission_mode: PermissionMode::Default,
        toolset: None,
        effort: None,
        budget: None,
        attendance: None,
        fenced: false,
        origin: None,
    }
}

/// The token variable's value in an environment dump: none when unset.
fn variable_in(dump: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dump).unwrap_or_else(|e| panic!("{}: {e}", dump.display()));
    text.lines().find_map(|l| l.strip_prefix(&format!("{VARIABLE}=")).map(String::from))
}

/// R-LOGIN-4: an account whose `logins` entry was received by copy is
/// launched, checked for readiness and asked its auth status with the
/// token in Claude Code's token variable; every other Claude Code launch
/// clears that variable, so one exported in a shell never applies.
#[test]
fn lc03_a_received_login_is_launched_with_the_token_and_every_other_launch_clears_it() {
    let w = World::new("launch", &["claude:received", "claude:made", "claude:none"]);
    w.keep("claude:received", TOKEN, LoginOrigin::Received);
    w.keep("claude:made", "placeholder-made-login-0002", LoginOrigin::Made);
    // The account that made its token, and the one with none, run on
    // Claude Code's own login.
    for a in ["claude:made", "claude:none"] {
        std::fs::write(w.dir(a).join("fake-login"), "").unwrap();
    }
    // SAFETY: this binary's tests run one at a time (`SERIAL`), and nothing
    // else here reads the environment while it is set.
    unsafe { std::env::set_var(VARIABLE, "placeholder-exported-login-0003") };
    let env = w.env();
    let provider = ProviderAuth { config: w.root.join("gruntas/config.json"), credentials: w.credentials(), env: &env };
    let registry = Registry::resolve(&provider.definitions().unwrap(), &env);
    let accounts = ["claude:received", "claude:made", "claude:none"];

    // Readiness, and so `claude auth status`.
    let resolved: Vec<_> = accounts.iter().map(|a| registry.get(a).unwrap()).collect();
    let probe = Probe::at(readiness::neutral_dir(&w.root.join("gruntas")).unwrap());
    let reports = readiness::check_all(&resolved, &w.credentials(), &probe);
    assert!(matches!(&reports[0].readiness, Readiness::Ready { .. }), "{:?}", reports[0]);
    for r in &reports {
        assert!(matches!(&r.readiness, Readiness::Ready { .. }), "{r:?}");
    }

    // A session on each.
    let sessions = w.root.join("gruntas/sessions");
    let host = Host::new(HostConfig {
        sessions_dir: sessions,
        cwd: w.root.join("repo"),
        registry,
        gruntas_version: "test".into(),
        pricer: Arc::new(|_, _, _| None),
        catalog: Arc::new(|_, _| None),
        credentials: w.credentials(),
        trust: gruntas_harness::trust::allow_all(),
        publisher: None,
        permissions: gruntas_harness::permissions::Config { home: Some(w.root.join("home")), ..Default::default() },
        agents: gruntas_harness::agents::AgentsConfig::none(),
        session: Default::default(),
    });
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        for a in accounts {
            let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
            let drain = async { while rx.recv().await.is_some() {} };
            let (r, ()) = tokio::join!(host.execute(prompt(&format!("{a}/sonnet")), tx), drain);
            let r = r.unwrap().unwrap();
            assert_eq!(r.status, TurnStatus::Completed, "{a}: {:?}", r.error);
        }
        host.shutdown().await;
    });
    unsafe { std::env::remove_var(VARIABLE) };

    for dump in ["env-auth", "env-run"] {
        assert_eq!(variable_in(&w.dir("claude:received").join(dump)).as_deref(), Some(TOKEN), "{dump}: a received login is passed");
        assert_eq!(variable_in(&w.dir("claude:made").join(dump)), None, "{dump}: a login made here is only served");
        assert_eq!(variable_in(&w.dir("claude:none").join(dump)), None, "{dump}: an exported token never applies");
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
    assert!(said.contains("Shareable") || said.contains("shareable"), "{said}");
    let (err, _, shown_too) = w.share(&["claude:a", "claude:nobody"]);
    let errors = format!("{err:?}");
    assert!(std::fs::read_to_string(w.credentials()).unwrap().contains(TOKEN), "the token was captured and kept");
    let mut everything = vec![("terminal", shown), ("terminal, again", shown_too), ("steps and summary", said), ("error", errors)];
    for dir in ["claude:a", "claude:fails"] {
        for e in std::fs::read_dir(w.dir(dir)).unwrap().flatten() {
            everything.push(("config directory", std::fs::read_to_string(e.path()).unwrap_or_default()));
        }
    }
    for (what, text) in everything {
        for piece in token_pieces() {
            assert!(!text.contains(piece), "{what} holds the token: {text:?}");
        }
    }
}
