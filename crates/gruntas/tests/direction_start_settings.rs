//! Direction's start settings (D3, D13) through the built binary, against
//! a temp home: `gruntas config set start ask|go` (Go ahead at a terminal
//! only, Ask first from anywhere) and `gruntas trust --chat` (the chat
//! opt-in, set at a terminal, kept on the machine, never in the repo, and
//! not carried by a clone). And the start policy's own refusals as the
//! terminal says them, which pass the CLI language's lint.

#![cfg(feature = "harness")]

use gruntas::output::problem::Problem;
use gruntas::output::screen;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

#[path = "common/pty.rs"]
mod pty;

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("gruntas-start-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        Sandbox { root: root.canonicalize().unwrap() }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn command_in(&self, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
        // The test's own programs first, where it puts some in `bin`.
        let path = format!("{}:{}", self.root.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        c.args(args).env_clear().env("PATH", path).env("HOME", self.root.join("home")).env("GRUNTAS_NO_UPDATE_CHECK", "1").current_dir(dir);
        c
    }

    fn command(&self, args: &[&str]) -> Command {
        self.command_in(&self.repo(), args)
    }

    /// Run off a terminal: a script, or an agent with `agent`.
    fn piped(&self, args: &[&str], agent: bool) -> Output {
        let mut c = self.command(args);
        if agent {
            c.env("CLAUDECODE", "1");
        }
        c.stdin(Stdio::null()).output().unwrap()
    }

    /// Run at a terminal, a pty, as the person (or an agent with `agent`):
    /// whether it succeeded, and the screen.
    fn at_terminal(&self, dir: &Path, args: &[&str], agent: bool) -> (bool, String) {
        let mut c = self.command_in(dir, args);
        if agent {
            c.env("CLAUDECODE", "1");
        }
        let mut t = pty::Pty::spawn(c, 120, 40);
        let status = t.wait(Duration::from_secs(30)).unwrap_or_else(|| panic!("gruntas {args:?} never ended:\n{}", t.text()));
        (status.success(), t.text().replace("\r\n", "\n"))
    }

    fn global(&self) -> PathBuf {
        self.root.join("home/.gruntas/config.json")
    }

    fn get_start(&self) -> (String, String) {
        let out = self.piped(&["config", "get", "start", "--json"], false);
        assert!(out.status.success(), "{}", said(&out));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        (v["data"]["value"].as_str().unwrap().into(), v["data"]["source"].as_str().unwrap().into())
    }

    fn chat_listed(&self) -> Vec<String> {
        let out = self.piped(&["trust", "--list", "--json"], false);
        assert!(out.status.success(), "{}", said(&out));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["data"]["chat"].as_array().unwrap().iter().map(|d| d.as_str().unwrap().to_string()).collect()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// D3: `config set start go` is refused off a terminal, from a script and
/// from an agent's shell (even one with a terminal), writing nothing; at a
/// person's terminal it is set. `ask` is set from anywhere, an agent
/// included. The repo's own config never sets it.
#[test]
fn d3_go_is_refused_off_a_terminal_and_ask_is_set_from_anywhere() {
    let b = Sandbox::new("dial");
    assert_eq!(b.get_start(), ("ask".into(), "default".into()));
    for agent in [false, true] {
        let out = b.piped(&["config", "set", "start", "go"], agent);
        assert!(!out.status.success() && said(&out).contains("Go ahead is set at a terminal only") && said(&out).contains("gruntas config set start go"), "agent={agent}: {}", said(&out));
    }
    let (ok, screen) = b.at_terminal(&b.repo(), &["config", "set", "start", "go"], true);
    assert!(!ok && screen.contains("at a terminal only"), "an agent at a pty: {screen}");
    assert!(!b.global().exists(), "nothing was written");
    println!("$ gruntas config set start go   # from an agent's shell\n{}", said(&b.piped(&["config", "set", "start", "go"], true)));

    let (ok, screen) = b.at_terminal(&b.repo(), &["config", "set", "start", "go"], false);
    assert!(ok, "{screen}");
    println!("$ gruntas config set start go   # at a terminal\n{screen}");
    assert_eq!(b.get_start(), ("go".into(), "global".into()));

    // Ask first: from an agent's shell, with no terminal.
    let out = b.piped(&["config", "set", "start", "ask"], true);
    assert!(out.status.success(), "{}", said(&out));
    println!("$ gruntas config set start ask   # from an agent's shell\n{}", said(&out));
    assert_eq!(b.get_start(), ("ask".into(), "global".into()));

    // A value that is no setting; and it is set, never removed.
    let out = b.piped(&["config", "set", "start", "always"], false);
    assert!(!out.status.success() && said(&out).contains("ask or go"), "{}", said(&out));
    assert!(!b.piped(&["config", "unset", "start"], false).status.success());

    // The repo's config saying go is never read.
    std::fs::create_dir_all(b.repo().join(".gruntas")).unwrap();
    std::fs::write(b.repo().join(".gruntas/config.json"), json!({"start": "go"}).to_string()).unwrap();
    assert_eq!(b.get_start(), ("ask".into(), "global".into()));
}

/// D13 as amended on 2026-12-27: `gruntas trust --list` says when each
/// authorization ends; one an older gruntas kept, with no date, is over,
/// and only a person at a terminal running the same command renews it.
#[test]
fn oc01_the_list_says_when_an_authorization_ends_and_an_undated_one_is_renewed_at_a_terminal() {
    let b = Sandbox::new("renew");
    let repo = b.repo().display().to_string();
    assert!(b.at_terminal(&b.repo(), &["trust", "--chat"], false).0);
    // The list says when it ends, in words and in JSON.
    let listed = said(&b.piped(&["trust", "--list", "--format", "human"], false));
    assert!(listed.contains("takes sessions from a chat until "), "{listed}");
    let ends = |b: &Sandbox| -> Value { serde_json::from_slice::<Value>(&b.piped(&["trust", "--list", "--json"], false).stdout).unwrap()["data"]["chat_authorizations"].clone() };
    assert_eq!((&ends(&b)[0]["directory"], &ends(&b)[0]["expired"], ends(&b)[0]["expires"].is_string()), (&json!(repo), &json!(false), true));
    // As an older gruntas kept it, with no date: over, and renewed only by
    // a person at a terminal running the same command.
    let file = b.root.join("home/.gruntas/chat-opt-in.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    kept["repositories"][0].as_object_mut().unwrap().remove("given_ms").expect("it is dated");
    std::fs::write(&file, kept.to_string()).unwrap();
    assert!(b.chat_listed().is_empty(), "undated is over");
    assert_eq!((&ends(&b)[0]["expired"], &ends(&b)[0]["expires"]), (&json!(true), &Value::Null));
    let listed = said(&b.piped(&["trust", "--list", "--format", "human"], false));
    assert!(listed.contains("have expired") && listed.contains("gruntas trust --chat"), "{listed}");
    assert!(!b.piped(&["trust", "--chat"], false).status.success() && !b.at_terminal(&b.repo(), &["trust", "--chat"], true).0);
    assert!(b.chat_listed().is_empty(), "neither a script nor an agent renews it");
    assert!(b.at_terminal(&b.repo(), &["trust", "--chat"], false).0);
    assert_eq!(b.chat_listed(), std::slice::from_ref(&repo), "renewed");
}

/// `gruntas trust --chat` promises no unasked command where every one will
/// ask: it says so, why, and what to do. A machine with no sandbox starts
/// none, and says that instead.
#[test]
fn oc01_trusting_a_chat_says_when_every_command_will_ask_and_why() {
    if !gruntas_harness::start_settings::sandboxed() {
        eprintln!("no sandbox here: skipped");
        return;
    }
    let b = Sandbox::new("asks");
    let flat = |screen: String| screen.split_whitespace().collect::<Vec<_>>().join(" ");
    let path = std::env::var("PATH").unwrap_or_default();
    if gruntas_harness::confine::asks_because(&b.repo(), &path).is_none() {
        let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--chat"], false);
        assert!(ok && !flat(screen.clone()).contains("ask you about every command:"), "{screen}");
    }
    let config = b.repo().join(".git/config");
    std::fs::write(&config, "[remote \"origin\"]\n\turl = https://ada@github.com/a/b.git\n").unwrap();
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--chat"], false);
    println!("{screen}");
    let said = flat(screen);
    assert!(ok && said.contains("As things are, they ask you about every command: ") && said.contains("Once that is put right"), "{said}");
    if gruntas_harness::instances::find_binary("socat", &path).is_some() {
        assert!(said.contains("git config carries a login") && said.contains("remote's address"), "{said}");
    }
    let asks = gruntas_harness::confine::asks_because(&b.repo(), "/nonexistent").unwrap();
    assert!(!asks.claude_only && asks.why.contains("socat") && asks.why.contains("Install it"), "{asks:?}");
}

/// Where bubblewrap runs but not inside itself, only Claude Code's commands
/// ask: it says so of Claude Code, and that pi's run. With a login in the
/// clone's config too, which stops both, it says that of both.
#[test]
fn oc01_trusting_a_chat_names_claude_code_where_only_its_commands_will_ask() {
    let path = std::env::var("PATH").unwrap_or_default();
    let real = gruntas_harness::instances::find_binary("bwrap", &path);
    let (Some(real), true, true) = (real, gruntas_harness::start_settings::sandboxed(), gruntas_harness::instances::find_binary("socat", &path).is_some()) else {
        eprintln!("no sandbox here: skipped");
        return;
    };
    let b = Sandbox::new("nests");
    let bwrap = b.root.join("bin/bwrap");
    std::fs::create_dir_all(b.root.join("bin")).unwrap();
    std::fs::write(&bwrap, format!("#!/bin/sh\ncase \"$*\" in *\" {} \"*) echo 'no nesting here' >&2; exit 1;; esac\nexec {} \"$@\"\n", bwrap.display(), real.display())).unwrap();
    std::fs::set_permissions(&bwrap, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let trust = |more: &[&str]| {
        let (ok, screen) = b.at_terminal(&b.repo(), &[&["trust", "--chat"], more].concat(), false);
        println!("{screen}");
        assert!(ok, "{screen}");
        screen.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let said = trust(&[]);
    assert!(said.contains("On pi they run any command without asking, in a sandbox") && said.contains("On Claude Code, as things are, they ask you about every command: bubblewrap cannot make a sandbox inside a sandbox here: no nesting here"), "{said}");
    assert!(!said.contains("As things are, they ask") && !said.contains("On Claude Code and pi"), "{said}");
    let on = |said: String| said.split_whitespace().collect::<String>();
    assert!(on(trust(&["--json"])).contains(r#""chat_asks_on":["claude"]"#));
    std::fs::write(b.repo().join(".git/config"), "[remote \"origin\"]\n\turl = https://ada@github.com/a/b.git\n").unwrap();
    let said = trust(&[]);
    assert!(said.contains("As things are, they ask you about every command: the project's git config carries a login"), "{said}");
    assert!(on(trust(&["--json"])).contains(r#""chat_asks_on":["claude","pi"]"#));
}

/// D13: `gruntas trust --chat` opts the repo in only at a person's
/// terminal, keeps it in gruntas's home and never in the repo, and a clone
/// does not carry it. `--chat --revoke` takes it back from anywhere,
/// leaving the trust.
#[test]
fn d13_the_chat_opt_in_is_set_at_a_terminal_and_kept_on_the_machine() {
    let b = Sandbox::new("opt-in");
    let repo = b.repo().display().to_string();
    for agent in [false, true] {
        let out = b.piped(&["trust", "--chat"], agent);
        assert!(!out.status.success() && said(&out).contains("at a terminal only") && said(&out).contains("gruntas trust --chat"), "agent={agent}: {}", said(&out));
    }
    println!("$ gruntas trust --chat   # from an agent's shell\n{}", said(&b.piped(&["trust", "--chat"], true)));
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--chat"], true);
    assert!(!ok, "an agent at a pty: {screen}");
    assert!(b.chat_listed().is_empty(), "none");

    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--chat"], false);
    assert!(ok && screen.contains("takes sessions from a chat now"), "{screen}");
    // It says what it allows, for how long, and how to renew and end it.
    let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    for said in ["for 30 days, until ", "run any command without asking, in a sandbox", "not your keys, logins or other projects", "Merges, deploys and anything outside the sandbox still ask you", "not signed", "run gruntas trust --chat here again", "gruntas trust --chat --revoke"] {
        assert!(flat.contains(said), "{said:?}: {screen}");
    }
    assert!(flat.contains("On Codex they") && flat.contains(".env"), "{screen}");
    println!("$ gruntas trust --chat   # at a terminal\n{screen}");
    assert_eq!(b.chat_listed(), std::slice::from_ref(&repo));
    // Kept in gruntas's home: nothing in the repo changed.
    assert!(b.root.join("home/.gruntas/chat-opt-in.json").exists());
    assert_eq!(std::fs::read_dir(b.repo()).unwrap().count(), 1, "only .git");

    // A clone does not carry it, even made again at the same path, so
    // the path matches and only the .git's identity tells them apart.
    let old = b.root.join("repo-before");
    std::fs::rename(b.repo(), &old).unwrap();
    let cp = Command::new("cp").args(["-a"]).arg(&old).arg(b.repo()).status().unwrap();
    assert!(cp.success());
    assert!(b.chat_listed().is_empty(), "the clone at the same path is trusted, not opted in");
    std::fs::remove_dir_all(b.repo()).unwrap();
    std::fs::rename(&old, b.repo()).unwrap();
    assert_eq!(b.chat_listed(), std::slice::from_ref(&repo), "the opted-in .git, back");

    // Out from anywhere, the trust kept.
    let out = b.piped(&["trust", "--chat", "--revoke"], true);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"]["chat"], false, "{}", said(&out));
    println!("$ gruntas trust --chat --revoke   # from an agent's shell\n{}", said(&out));
    assert!(b.chat_listed().is_empty());
    let listed = said(&b.piped(&["trust", "--list"], false));
    assert!(listed.contains(&repo), "{listed}");
}

/// OC12: the check command is set by a person at a terminal alone, which is
/// told that it runs the approved code as them, outside the sandbox; it is
/// kept in gruntas's home, and taken back from anywhere.
#[test]
fn oc12_the_check_command_is_set_at_a_terminal_which_says_what_it_runs_as() {
    let b = Sandbox::new("ship-check");
    let kept = b.root.join("home/.gruntas/ship-checks.json");
    for agent in [false, true] {
        let out = b.piped(&["trust", "--ship-check", "make signoff"], agent);
        assert!(!out.status.success() && said(&out).contains("at a terminal only"), "agent={agent}: {}", said(&out));
    }
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-check", "make signoff"], true);
    assert!(!ok && !kept.exists(), "an agent at a pty: {screen}");
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-check", "make signoff"], false);
    let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(ok, "{screen}");
    for said in ["make signoff", "the approved commit's code as you, outside the chat's sandbox", "your keys, logins and files", "gruntas trust --ship-check off"] {
        assert!(flat.contains(said), "{said:?}: {screen}");
    }
    assert!(std::fs::read_to_string(&kept).unwrap().contains("make signoff"));
    assert_eq!(std::fs::read_dir(b.repo()).unwrap().count(), 1, "nothing in the repository");
    for args in [&["trust", "--ship-check", "x", "--chat"][..], &["trust", "--ship-check", "x", "--list"], &["status", "--ship-check", "x"]] {
        assert!(!b.piped(args, false).status.success(), "{args:?}");
    }
    let out = b.piped(&["trust", "--ship-check", "off"], true);
    assert!(out.status.success() && !std::fs::read_to_string(&kept).unwrap().contains("make signoff"), "{}", said(&out));
}

/// OC13: a person at a terminal names a repository's steps, lists them and
/// takes them back; an agent, a script or a chat does none of it but read
/// them. They are kept in gruntas's home, and the repository names none.
#[test]
fn oc13_the_steps_after_a_merge_are_set_listed_and_removed_at_a_terminal() {
    let b = Sandbox::new("ship-step");
    let kept = b.root.join("home/.gruntas/ship-checks.json");
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let steps = || {
        let out = b.piped(&["trust", "--list", "--json"], false);
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["data"]["ship_steps"].clone()
    };
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-step", "deploy=make deploy"], false);
    assert!(ok && flat(&screen).contains("This repository is not trusted here yet"), "{screen}");
    for say in ["the chat offers deploy", "make deploy", "as you, outside any sandbox", "your keys, logins and files", "stopped after 2 hours", "leaves running as it ends, like a server it restarted, goes on", "gruntas trust --ship-step deploy=off"] {
        assert!(flat(&screen).contains(say), "{say:?}: {screen}");
    }
    assert!(b.piped(&["trust"], false).status.success());
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-step", "release=A=b make release"], false);
    assert!(ok && !flat(&screen).contains("not trusted"), "{screen}");
    let both = json!([{ "directory": b.repo().display().to_string(), "steps": [{ "name": "deploy", "command": "make deploy" }, { "name": "release", "command": "A=b make release" }] }]);
    assert_eq!(steps(), both);
    let (_, listed) = b.at_terminal(&b.repo(), &["trust", "--list"], false);
    assert!(listed.contains("after a merge, deploy runs make deploy") && listed.contains("after a merge, release runs A=b make release"), "{listed}");
    // Neither set, changed nor taken back by anyone else.
    for step in ["deploy=evil", "deploy=off", "more=evil"] {
        for agent in [false, true] {
            let out = b.piped(&["trust", "--ship-step", step], agent);
            assert!(!out.status.success() && said(&out).contains("at a terminal only"), "agent={agent}: {}", said(&out));
        }
        let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-step", step], true);
        assert!(!ok, "an agent at a pty: {screen}");
    }
    for args in [&["trust", "--ship-step", "ship=x"][..], &["trust", "--ship-step", "deploy"], &["trust", "--ship-step", "deploy="], &["trust", "--ship-step", "x=y", "--chat"], &["trust", "--ship-step", "x=y", "--ship-check", "z"], &["status", "--ship-step", "x=y"]] {
        assert!(!b.at_terminal(&b.repo(), args, false).0, "{args:?}");
    }
    assert_eq!(steps(), both);
    assert_eq!(std::fs::read_dir(b.repo()).unwrap().count(), 1, "nothing in the repository");
    let (ok, screen) = b.at_terminal(&b.repo(), &["trust", "--ship-step", "deploy=off"], false);
    assert!(ok && !std::fs::read_to_string(&kept).unwrap().contains("make deploy"), "{screen}");
    assert_eq!(steps()[0]["steps"].as_array().unwrap().len(), 1);
}

/// D13, D18: the start policy's own refusals are one line and one fix, and
/// pass the CLI language's lint for an error screen.
#[test]
fn d13_the_policy_s_refusals_pass_the_lint() {
    use gruntas_client::direction::policy;
    for r in [policy::no_sandbox(), policy::nested_start(), policy::uncounted()] {
        let p = Problem::new(&r.code, &r.line).fix(&r.fix.label, &r.fix.command);
        let human = p.human(false).join("\n");
        assert_eq!(screen::lint_kind(&human, screen::Kind::Error), [], "{}:\n{human}", r.code);
        assert_eq!(human.matches('→').count(), 1, "{}: one fix", r.code);
        println!("{human}\n");
    }
}
