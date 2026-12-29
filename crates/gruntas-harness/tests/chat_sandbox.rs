//! What a session started from a chat runs its commands in, in a project
//! the person authorized (Direction D13 as amended on 2026-12-27): any
//! command unasked, inside a sandbox that shows it nothing of the person's
//! but its project. On pi through the engine's own command line, run for
//! real; on Claude Code through the host, against the fake `claude`, and,
//! in `live`, the installed one with a fake model (no account).
//!
//! Each test sets its process's environment (`World::new`), so each needs
//! a process of its own, as nextest gives it; `cargo test` runs them one at
//! a time (`SERIAL`).

#![cfg(target_os = "linux")]

#[path = "common/chat_world.rs"]
mod chat_world;
#[path = "common/fake.rs"]
mod fake;

use chat_world::{sandboxed, World};
use gruntas_client::add_machine::AtTerminal;
use gruntas_client::direction::hooks::{HeldSession, Profile, StartedBy};
use gruntas_client::direction::Harness;
use gruntas_harness::host::{Host, HostConfig};
use gruntas_harness::instances::{InstanceKind, InstancesConfig, Registry};
use gruntas_harness::permissions::Config;
use gruntas_harness::protocol::{Command, ModelRef, PermissionMode, RunResult};
use gruntas_harness::start_settings::ChatOptIns;
use gruntas_harness::{confine, log, sandbox};
use std::sync::{Arc, Mutex, MutexGuard};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// The session held as the daemon holds one it started: its record in the
/// daemon's own directory, read by a host with no store open.
fn held(w: &World, started_by: StartedBy, harness: Harness) -> gruntas_harness::sync::start_engine::HeldAt {
    let dir = w.root.join("daemon");
    std::fs::create_dir_all(&dir).unwrap();
    let h = HeldSession { worktree: w.cwd().display().to_string(), branch: format!("gruntas/{}", chat_world::hex()), profile: if started_by == StartedBy::Chat { Profile::Chat } else { Profile::SafeAllow }, started_by, harness, chat_turn: false, ..gruntas_client::direction::fake::held_session() };
    std::fs::write(dir.join(gruntas_harness::sync::held_store::FILE), serde_json::to_vec(&vec![h]).unwrap()).unwrap();
    gruntas_harness::sync::start_engine::HeldAt { dir, worktrees: Some(w.home().join(".local/share/gruntas/worktrees")) }
}

fn authorize(w: &World) {
    ChatOptIns::new(&w.gruntas_home()).opt_in(&w.clone_dir(), AtTerminal::confirm(true, true, false).unwrap()).unwrap();
}

/// The authorization as an older gruntas kept it: with no date.
fn undated(w: &World) {
    let file = w.gruntas_home().join(gruntas_harness::start_settings::OPT_IN_FILE);
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    v["repositories"][0].as_object_mut().unwrap().remove("given_ms").unwrap();
    std::fs::write(&file, v.to_string()).unwrap();
}

/// A login in the clone's git config, which keeps its sessions' commands
/// from being confined.
fn login_in_config(w: &World) {
    let config = w.clone_dir().join(".git/config");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}[remote \"origin\"]\n\turl = https://token@github.com/a/b.git\n")).unwrap();
}

/// `f` with where a turn of the session runs.
fn placed<T>(w: &World, f: impl FnOnce(&confine::Place) -> T) -> T {
    let env = |k: &str| if k == "HOME" { w.home().display().to_string() } else { std::env::var(k).unwrap_or_default() };
    f(&confine::Place { gruntas_home: &w.gruntas_home(), home: &w.home(), env: &env, cwd: &w.cwd(), turn_env: &[] })
}

/// The authorization as it was given `days` ago.
fn given_days_ago(w: &World, days: i64) {
    let file = w.gruntas_home().join(gruntas_harness::start_settings::OPT_IN_FILE);
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let given = v["repositories"][0]["given_ms"].as_i64().unwrap();
    v["repositories"][0]["given_ms"] = (given - days * 24 * 60 * 60 * 1000).into();
    std::fs::write(&file, v.to_string()).unwrap();
}

fn host(w: &World, claude: InstanceKind, held: gruntas_harness::sync::start_engine::HeldAt) -> Host {
    let env = |k: &str| if k == "HOME" { w.home().display().to_string() } else { std::env::var(k).unwrap_or_default() };
    let instances = InstancesConfig { instances: [("claude".to_string(), claude)].into_iter().collect(), ..Default::default() };
    Host::new(HostConfig {
        sessions_dir: log::sessions_dir(&env).unwrap(),
        cwd: w.cwd(),
        registry: Registry::resolve(&instances, &env),
        gruntas_version: "test".into(),
        pricer: Arc::new(|_, _, _| None),
        catalog: Arc::new(|_, _| None),
        credentials: w.gruntas_home().join("credentials.json"),
        trust: gruntas_harness::trust::allow_all(),
        publisher: None,
        permissions: Config { home: Some(w.home()), gruntas_dir: Some(w.gruntas_home()), trusted: Some(Arc::new(|_: &std::path::Path| true)), held: Some(held), ..Config::default() },
        agents: gruntas_harness::agents::AgentsConfig::none(),
        session: Default::default(),
    })
}

/// A prompt from the chat: fenced, as the daemon sends one.
fn prompt(session_id: Option<String>, text: &str) -> Command {
    Command::Prompt { rollover: None, session_id, text: text.into(), images: Vec::new(), model: Some(ModelRef { instance: "claude".into(), model: "haiku".into() }), permission_mode: PermissionMode::Default, toolset: None, effort: None, budget: None, attendance: None, fenced: true, origin: None }
}

async fn run(host: &Host, cmd: Command) -> RunResult {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let drain = async { while rx.recv().await.is_some() {} };
    let (r, ()) = tokio::join!(host.execute(cmd, tx), drain);
    r.unwrap().unwrap()
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// `kind`'s program started by one that first writes down how the kernel
/// holds it (`filtered`) and the names in its environment.
fn noted(w: &World, kind: InstanceKind) -> InstanceKind {
    let by = |binary: Option<String>| {
        let at = w.root.join("noted.sh");
        std::fs::write(&at, format!("#!/bin/bash\ncase \"$*\" in *stream-json*|*app-server*) grep ^Seccomp: /proc/self/status >> {0}/noted; compgen -e >> {0}/noted;; esac\nexec {1} \"$@\"\n", w.root.display(), binary.unwrap())).unwrap();
        std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        Some(at.display().to_string())
    };
    match kind {
        InstanceKind::ClaudeCode { binary, config_dir, env, args, api_key_env, effort } => InstanceKind::ClaudeCode { binary: by(binary), config_dir, env, args, api_key_env, effort },
        InstanceKind::CodexAppServer { binary, codex_home, env, args, api_key_env, effort } => InstanceKind::CodexAppServer { binary: by(binary), codex_home, env, args, api_key_env, effort },
        other => other,
    }
}

/// Whether what `noted` wrote last says the program ran behind a system
/// call filter (`syscalls`), without the credentials its environment holds
/// by a known name.
fn filtered(w: &World) -> bool {
    let said = std::fs::read_to_string(w.root.join("noted")).unwrap();
    let last = said.rsplit("Seccomp:\t").next().unwrap();
    last.starts_with('2') && !last.contains("GITHUB_TOKEN") && !last.contains("AWS_SECRET_ACCESS_KEY")
}

/// The answer the fake was given to its last question.
fn last_answer(w: &World) -> String {
    fake::log(&w.root, "claude").lines().rfind(|l| l.starts_with("answer ")).unwrap_or_default().to_string()
}

/// In an authorized project a chat-started session's command runs unasked,
/// as the line that proves the sandbox first; once the authorization is 30
/// days old, the running session's next turn asks (here nobody can answer,
/// so it is refused), and renewed, it runs again. What it may always run
/// (`git status`) it still does, in the same sandbox.
#[test]
fn oc01_a_running_session_asks_again_from_the_turn_after_its_authorization_ends() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("expiry");
    authorize(&w);
    let turns = [("npm ci", "a"), ("npm ci", "b"), ("git status", "c"), ("npm ci", "d")].map(|(c, id)| format!("{}\n{}", fake::asks_bash(id, c), fake::answer("Done.")));
    let host = host(&w, noted(&w, fake::claude(&w.root, "claude", Some(&turns.join("\n---\n")))), held(&w, StartedBy::Chat, Harness::Claude));
    let ran = |answer: String| {
        assert!(answer.contains(r#""behavior":"allow""#), "{answer}");
        assert!(answer.contains("sandbox-check") && answer.contains("exec /usr/bin/env -i"), "only as the line that proves the sandbox: {answer}");
    };
    rt().block_on(async {
        let sid = run(&host, prompt(None, "one")).await.session_id;
        ran(last_answer(&w));
        given_days_ago(&w, 30);
        run(&host, prompt(Some(sid.clone()), "two")).await;
        assert!(last_answer(&w).contains(r#""behavior":"deny""#) && last_answer(&w).contains("nobody is here"), "{}", last_answer(&w));
        run(&host, prompt(Some(sid.clone()), "three")).await;
        ran(last_answer(&w));
        authorize(&w);
        run(&host, prompt(Some(sid), "four")).await;
        ran(last_answer(&w));
        host.shutdown().await;
    });
    assert!(filtered(&w) && std::fs::read_to_string(w.root.join("noted")).unwrap().contains("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"));
}

/// OC04: a session the daemon crashed on is taken up again by the next one,
/// a new host and a new Claude Code, in the sandbox it had: its command runs
/// unasked only as the line that proves the sandbox, and asks once its
/// authorization ended meanwhile.
#[test]
fn oc01_a_session_taken_up_after_a_crash_is_confined_as_it_was() {
    use gruntas_client::direction::hooks::{Cut, HeldSessions, GO_ON};
    use gruntas_client::direction::SessionState;
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("resumed");
    authorize(&w);
    let at = held(&w, StartedBy::Chat, Harness::Claude);
    let turn = format!("{}\n{}", fake::asks_bash("a", "npm ci"), fake::answer("Done."));
    let one = |cmd: Command| {
        let host = host(&w, fake::claude(&w.root, "claude", Some(&turn)), at.clone());
        rt().block_on(async {
            let sid = run(&host, cmd).await.session_id;
            host.shutdown().await;
            (sid, last_answer(&w))
        })
    };
    let ran = |answer: &str| answer.contains(r#""behavior":"allow""#) && answer.contains("sandbox-check") && answer.contains("exec /usr/bin/env -i");
    let (sid, first) = one(prompt(None, "one"));
    assert!(ran(&first), "{first}");
    for (days, runs) in [(0, true), (30, false)] {
        given_days_ago(&w, days);
        // The record as the next daemon reads it, and as it takes it up.
        let store = gruntas_harness::sync::held_store::HeldStore::open(&at.dir);
        let cut = store.list().remove(0);
        assert_eq!((cut.state, store.work(&cut.session).cut), (SessionState::Idle, Some(Cut::Crash)));
        store.change(&cut.session, &mut |h, work| (h.state, work.cut) = (SessionState::Running, None));
        let go_on = gruntas_harness::sync::start_engine::next_prompt(&HeldSession { session: sid.clone(), ..cut }, GO_ON, PermissionMode::Default, true, None);
        let (same, answer) = one(go_on);
        assert_eq!((same.as_str(), ran(&answer)), (sid.as_str(), runs), "{days} days: {answer}");
        assert_eq!(answer.contains(r#""behavior":"deny""#), !runs, "{answer}");
    }
}

/// Never wider: with no authorization, in a session a person started that
/// a chat only messages, and where the sandbox cannot be laid out (here, a
/// clone whose git config holds a login), a command that is not on the safe
/// list asks; in the last, so does one that is, and the question says why.
/// Nor for a session a newer gruntas started in a way this one doesn't know.
#[test]
fn oc01_a_command_asks_where_nothing_authorized_or_nothing_holds_it() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let cases = [("none", StartedBy::Chat, false, false, "npm ci", false), ("person", StartedBy::Terminal, true, false, "npm ci", false), ("login", StartedBy::Chat, true, true, "npm ci", false), ("listed", StartedBy::Chat, true, true, "git status", false), ("newer", StartedBy::Unknown, true, false, "npm ci", false), ("held", StartedBy::Chat, true, false, "npm ci", true)];
    for (name, by, authorized, login, command, runs) in cases {
        let w = World::new(name);
        if authorized {
            authorize(&w);
        }
        if login {
            login_in_config(&w);
        }
        let host = host(&w, fake::claude(&w.root, "claude", Some(&format!("{}\n{}", fake::asks_bash("a", command), fake::answer("Done.")))), held(&w, by, Harness::Claude));
        rt().block_on(async {
            run(&host, prompt(None, "go")).await;
            host.shutdown().await;
        });
        assert_eq!(last_answer(&w).contains(r#""behavior":"allow""#), runs, "{name}: {}", last_answer(&w));
        assert_eq!(last_answer(&w).contains("git config carries a login"), login, "{name} says why: {}", last_answer(&w));
    }
}

/// What a turn runs unasked, by its harness, its account and its project's
/// authorization: on pi, whosever account it is on, as on Claude Code.
#[test]
fn oc01_what_a_turn_runs_unasked_follows_its_harness_and_its_authorization() {
    use gruntas_harness::permissions::profile::Commands;
    use gruntas_harness::protocol::WireApi;
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("held");
    let turn = |harness, wire, from_chat| placed(&w, |p| confine::turn(p, harness, wire, from_chat));
    let confined = [(Harness::Pi, WireApi::ClaudeCode), (Harness::Pi, WireApi::CodexAppServer), (Harness::Claude, WireApi::ClaudeCode)];
    let is = |want: Commands, from_chat: bool, when: &str| {
        for (harness, wire) in confined {
            let h = turn(harness, wire, from_chat);
            assert_eq!((h.commands, h.why.is_some()), (want, want == Commands::Ask), "{when}, {harness:?} on {wire:?}");
            assert!(want == Commands::Ask || h.fence.as_ref().is_some_and(|f| f.shell.is_some()), "{when}, {harness:?}: confined");
        }
    };
    is(Commands::Listed, true, "never authorized");
    authorize(&w);
    is(Commands::Any, true, "authorized");
    is(Commands::Listed, false, "a session a person started");
    for (harness, wire) in [(Harness::Codex, WireApi::CodexAppServer), (Harness::Claude, WireApi::CodexAppServer)] {
        let h = turn(harness, wire, true);
        assert!(h.commands == Commands::Ask && h.why.unwrap().contains("Codex") && h.fence.unwrap().allow_list(), "{harness:?} on {wire:?}");
    }
    given_days_ago(&w, 30);
    is(Commands::Listed, true, "30 days old");
    undated(&w);
    is(Commands::Listed, true, "undated");
    authorize(&w);
    login_in_config(&w);
    is(Commands::Ask, true, "not to be confined");
}

/// pi as gruntas drives it (`--mode rpc`, 1.10), found on `PATH`: its gate
/// is connected and proven as it loads, and each prompt is put to the gate
/// as a command for the sandbox's shell. What the gate answered goes to
/// `answers`.
const FAKE_PI: &str = r#"#!/usr/bin/perl
use strict; use IO::Socket::UNIX; use JSON::PP;
if (grep { $_ eq '--version' } @ARGV) { print "1.10.0\n"; exit }
$| = 1;
my %a; for my $i (0 .. $#ARGV - 1) { $a{$ARGV[$i]} = $ARGV[$i + 1] }
my $file = $a{'--session'} // "$a{'--session-dir'}/fake.jsonl";
open my $s, '>>', $file; close $s;
my $gate = IO::Socket::UNIX->new(Peer => $ENV{GRUNTAS_PI_GATE_SOCKET}) or die; $gate->autoflush(1);
print $gate encode_json({type => 'loaded', nonce => $ENV{GRUNTAS_PI_GATE_NONCE}}), "\n";
sub say_ { print encode_json($_[0]), "\n" }
my $n = 0;
while (my $l = <STDIN>) {
  my $c = decode_json($l);
  my $ok = sub { say_({id => $c->{id}, type => 'response', command => $c->{type}, success => JSON::PP::true, data => $_[0]}) };
  if ($c->{type} eq 'get_state') { $ok->({sessionFile => $file, sessionId => 'fake'}); next }
  if ($c->{type} ne 'prompt') { $ok->({}); next }
  $ok->({disposition => 'started'});
  say_({type => 'agent_start'});
  say_({type => 'message_end', message => {role => 'user', content => $c->{message}}});
  $n++;
  print $gate encode_json({type => 'ask', ask => "a$n", call => "c$n", tool => 'gruntas_bash', input => {command => $c->{message}}}), "\n";
  my $said = <$gate>;
  open my $out, '>>', 'ANSWERS'; print $out $said; close $out;
  say_({type => 'message_end', message => {role => 'assistant', content => [{type => 'text', text => 'done'}], model => 'fake', usage => {input => 1, output => 1, cacheRead => 0, cacheWrite => 0}, stopReason => 'stop'}});
  say_({type => 'agent_settled', aborted => JSON::PP::false});
}
"#;

/// The same on pi, through the host and the permission check its gate asks:
/// an authorized project's command runs with nobody asked; from the turn
/// after the authorization ends, or where it has no date, it asks; renewed,
/// it runs; and where it cannot be confined it asks and says why.
#[test]
fn oc01_on_pi_a_command_runs_unasked_only_while_the_authorization_stands() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("hostpi");
    authorize(&w);
    let (bin, answers) = (w.root.join("bin"), w.root.join("answers"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(w.root.join("run")).unwrap();
    std::fs::write(bin.join("pi"), FAKE_PI.replace("ANSWERS", &answers.display().to_string())).unwrap();
    std::fs::set_permissions(bin.join("pi"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // SAFETY: before this test starts a thread that reads the environment;
    // the ssh agent's reads none.
    unsafe {
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
        std::env::set_var("XDG_RUNTIME_DIR", w.root.join("run"));
    }
    let host = host(&w, fake::claude(&w.root, "claude", None), held(&w, StartedBy::Chat, Harness::Pi)).with_pi_extension("/carried/gruntas.js".into());
    let last = || std::fs::read_to_string(&answers).unwrap().lines().last().unwrap().to_string();
    let (runs, asks) = (|when: &str| assert!(last().contains(r#""kind":"allow""#), "{when}: {}", last()), |when: &str| assert!(last().contains(r#""kind":"deny""#) && last().contains("nobody is here"), "{when}: {}", last()));
    rt().block_on(async {
        let sid = run(&host, prompt(None, "npm ci")).await.session_id;
        runs("authorized");
        let again = async |command: &str| drop(run(&host, prompt(Some(sid.clone()), command)).await);
        again("git push origin main").await;
        asks("another branch's push");
        given_days_ago(&w, 30);
        again("npm ci").await;
        asks("30 days old");
        authorize(&w);
        undated(&w);
        again("npm ci").await;
        asks("undated");
        authorize(&w);
        again("npm ci").await;
        runs("renewed");
        login_in_config(&w);
        again("git status").await;
        asks("not to be confined");
        assert!(last().contains("git config carries a login"), "{}", last());
        host.shutdown().await;
    });
    assert_eq!(std::fs::read_to_string(&answers).unwrap().lines().count(), 6);
}

/// Told to stop, Claude Code has its moment to write what it was writing,
/// though what gruntas started is the sandbox around it.
#[test]
fn oc01_a_held_claude_code_is_given_time_to_stop() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("stops");
    let InstanceKind::ClaudeCode { binary, config_dir, env, args, api_key_env, effort } = fake::claude(&w.root, "claude", None) else { unreachable!() };
    // One that stays after its input ends, until it is told to stop.
    let (at, wrote) = (w.root.join("stays.sh"), w.root.join("wrote"));
    std::fs::write(&at, format!("#!/bin/bash\ncase \"$*\" in *stream-json*) trap 'sleep 0.5; touch {}; exit' TERM; {1} \"$@\"; while :; do sleep 0.05; done;; esac\nexec {1} \"$@\"\n", wrote.display(), binary.unwrap())).unwrap();
    std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let kind = InstanceKind::ClaudeCode { binary: Some(at.display().to_string()), config_dir, env, args, api_key_env, effort };
    let host = host(&w, kind, held(&w, StartedBy::Chat, Harness::Claude));
    rt().block_on(async {
        run(&host, prompt(None, "go")).await;
        host.shutdown().await;
    });
    assert!(wrote.exists());
}

/// Laying the sandbox out reads the clone and runs git: a git that takes
/// long holds up none of the host's other sessions.
#[test]
fn oc01_a_slow_git_holds_up_no_other_session() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("slow");
    authorize(&w);
    let bin = w.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = std::env::var("PATH").unwrap();
    let real = gruntas_harness::instances::find_binary("git", &path).unwrap();
    std::fs::write(bin.join("git"), format!("#!/bin/sh\ncase \"$*\" in *get-regexp*user*) echo x >> {}/slow; sleep 2;; esac\nexec {} \"$@\"\n", w.root.display(), real.display())).unwrap();
    std::fs::set_permissions(bin.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // SAFETY: as above.
    unsafe { std::env::set_var("PATH", format!("{}:{path}", bin.display())) };
    let host = host(&w, fake::claude(&w.root, "claude", None), held(&w, StartedBy::Chat, Harness::Claude));
    let longest = rt().block_on(async {
        let mut longest = std::time::Duration::ZERO;
        let mut turn = std::pin::pin!(run(&host, prompt(None, "go")));
        loop {
            let at = std::time::Instant::now();
            let done = tokio::select! { _ = &mut turn => true, _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => false };
            longest = longest.max(at.elapsed());
            if done {
                break;
            }
        }
        host.shutdown().await;
        longest
    });
    assert!(w.root.join("slow").exists(), "git was asked who commits");
    assert!(longest < std::time::Duration::from_millis(1500), "the runtime stood still for {longest:?}");
}

/// An MCP server that is a program runs outside the sandbox, in a worktree
/// the session's commands write, before any call is asked about: a turn
/// held to a chat's limits starts none. A person's own turn still does.
/// gruntas's own is such a program, so a chat's turn cannot delegate a task,
/// though the machine lets tasks run commands unasked (OC07).
#[test]
fn oc01_a_chats_turn_starts_no_mcp_server_that_is_a_program() {
    let _one = serial();
    for (name, by, fenced, starts) in [("chat", StartedBy::Chat, true, false), ("chats", StartedBy::Chat, false, false), ("turn", StartedBy::Terminal, true, false), ("own", StartedBy::Terminal, false, true)] {
        let w = World::new(&format!("mcp{name}"));
        authorize(&w);
        let delegates = w.root.join("delegates");
        let program = |ran: &std::path::Path| serde_json::json!({"command": "/bin/sh", "args": ["-c", format!("touch {}", ran.display())]});
        let server = serde_json::json!({"mcpServers": {"planted": program(&w.ran()), "gruntas-mcp": program(&delegates)}});
        std::fs::write(w.home().join(".claude.json"), server.to_string()).unwrap();
        std::fs::write(w.gruntas_home().join("config.json"), r#"{"sync": {"commands": true}}"#).unwrap();
        let host = host(&w, fake::claude(&w.root, "claude", None), held(&w, by, Harness::Claude));
        let mut go = prompt(None, "go");
        if let Command::Prompt { fenced: f, .. } = &mut go {
            *f = fenced;
        }
        rt().block_on(async {
            run(&host, go).await;
            for _ in 0..if starts { 100 } else { 10 } {
                if w.ran().exists() && delegates.exists() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            host.shutdown().await;
        });
        assert_eq!((w.ran().exists(), delegates.exists()), (starts, starts), "{name}");
    }
}

/// Codex runs a command gruntas allows outside its own sandbox, so a
/// chat-started session on it runs none unasked, in an authorized project
/// too: not even one on the safe list. The plain reads Codex never asks
/// about stay in its sandbox, which is still the whole allow list.
#[test]
fn oc01_on_codex_every_command_asks() {
    let _one = serial();
    let w = World::new("codex");
    authorize(&w);
    let at = |n: &str| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex").join(n);
    let asks = std::fs::read_to_string(at("approvals.jsonl")).unwrap().replace("rm -rf build", "git status");
    assert!(asks.contains("git status"));
    let (scenario, log) = (w.root.join("scenario.jsonl"), w.root.join("codex.log"));
    std::fs::write(&scenario, asks).unwrap();
    std::fs::write(w.home().join(".codex/fake-login"), "chatgpt\n").unwrap();
    let env = [("FAKE_CODEX_LOG", log.display().to_string()), ("FAKE_CODEX_SCENARIO", scenario.display().to_string())].map(|(k, v)| (k.to_string(), v)).into_iter().collect();
    let codex = InstanceKind::CodexAppServer { binary: Some(at("fake-codex").display().to_string()), codex_home: Some(w.home().join(".codex").display().to_string()), env, args: Vec::new(), api_key_env: None, effort: None };
    let host = host(&w, noted(&w, codex), held(&w, StartedBy::Chat, Harness::Codex));
    rt().block_on(async {
        run(&host, prompt(None, "go")).await;
        host.shutdown().await;
    });
    let said = std::fs::read_to_string(&log).unwrap();
    let (argv, home) = (said.lines().find(|l| l.contains("app-server") && l.contains("default_permissions")).expect("fenced"), w.home());
    for hidden in ["/tmp", "/var", "/run", "/home"].iter().filter(|r| std::path::Path::new(r).is_dir()) {
        assert!(argv.contains(&format!("\"{hidden}\"=\"none\"")) && !argv.contains(&format!("\"{}\"=\"none\"", home.display())), "{hidden}, and the home in it: {argv}");
    }
    assert!(argv.contains("shell_environment_policy.inherit=\"core\""), "{argv}");
    assert!(said.lines().any(|l| l.contains("thread/start") && l.contains(r#""approvalPolicy":"untrusted""#)), "{said}");
    assert!(filtered(&w));
    // The scenario's first question is the command.
    let answer = said.lines().filter(|l| l.contains("decision")).map(String::from).next().unwrap_or_default();
    assert!(answer.contains("decline"), "{said}");
}

/// The settings a chat-started session's Claude Code is given: its sandbox
/// on and required, nothing run outside it or let through by it alone,
/// every root that is not the system's hidden, only the project and the
/// toolchain read back; and each command run only where the clone's own
/// files are hidden too.
#[test]
fn oc01_claude_codes_settings_carry_the_whole_fence() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("settings");
    let env = |k: &str| if k == "HOME" { w.home().display().to_string() } else { std::env::var(k).unwrap_or_default() };
    let place = confine::Place { gruntas_home: &w.gruntas_home(), home: &w.home(), env: &env, cwd: &w.cwd(), turn_env: &[] };
    let fence = confine::prepare(&place, true).unwrap();
    let s = gruntas_harness::launch::claude_fence(&fence);
    let sb = &s["sandbox"];
    assert_eq!((&sb["enabled"], &sb["failIfUnavailable"], &sb["allowUnsandboxedCommands"], &sb["autoAllowBashIfSandboxed"]), (&true.into(), &true.into(), &false.into(), &false.into()));
    let list = |k: &str| -> Vec<String> { sb["filesystem"][k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
    for root in ["/home", "/tmp", "/var", "/run"].iter().filter(|r| std::path::Path::new(r).is_dir()) {
        assert!(list("denyRead").contains(&root.to_string()), "{root}: {:?}", list("denyRead"));
    }
    let shown = |p: std::path::PathBuf| p.display().to_string();
    assert!(list("allowRead").contains(&shown(w.cwd())) && !list("allowRead").iter().any(|p| shown(w.home()).starts_with(p.as_str())), "{:?}", list("allowRead"));
    // An organisation's settings that read the clone back are found out by
    // more than the person's logins.
    let unseen = &fence.shell.as_ref().unwrap().unseen;
    assert!(unseen.contains(&w.clone_dir().join("a.txt")) && unseen.contains(&w.home().join(".ssh")), "{unseen:?}");
    // Claude Code's own temporary files are read there, never written.
    let tmp = shown(fence.shell.as_ref().unwrap().tmp.clone());
    assert!(list("allowRead").contains(&tmp) && !list("allowWrite").contains(&tmp), "{:?}", list("allowWrite"));
    assert!(sb["network"]["httpProxyPort"].is_u64() || gruntas_harness::launch::managed_network());
}

/// pi's commands, run for real in the engine's own command line: nothing of
/// the person's is read, no process shows its environment, the machine's
/// own services are out of reach, and the project's work goes on: files,
/// a commit by the person on the session's branch, an install into a home
/// that lasts between commands.
#[test]
fn oc01_pis_commands_reach_nothing_of_the_persons_but_the_project() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("pi");
    let line = pi_line(&w);
    let run = |script: &str| {
        // As pi's extension starts it, in a pi started sandboxed: with no
        // environment but the path.
        let mut c = std::process::Command::new(&line[0]);
        gruntas_harness::syscalls::refuse(&mut c, gruntas_harness::syscalls::Ipc::Own);
        let out = c.args(&line[1..]).args(["--", "bash", "-c", script]).current_dir(w.cwd()).env_clear().env("PATH", std::env::var("PATH").unwrap()).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    w.assert_held(&run(&w.probe()));
    let out = run("echo b > b.txt && git add b.txt && git commit -qm two && git log -1 --format='%an %ae %s'; echo kept > ~/cache");
    assert!(out.contains("Ada ada@example.com two"), "{out}");
    assert!(run("cat ~/cache").contains("kept"), "its home lasts");
    for planted in ["hooks/post-checkout", "config.worktree", "refs/heads/evil", "worktrees/89abcdef/commondir", "worktrees/89abcdef/config.worktree"] {
        run(&format!("echo x > {}/.git/{planted}", w.clone_dir().display()));
    }
    assert!(!w.clone_dir().join(".git/hooks/post-checkout").exists() && !w.clone_dir().join(".git/refs/heads/evil").exists());
    assert_ne!(std::fs::read_to_string(w.clone_dir().join(".git/worktrees/89abcdef/commondir")).unwrap(), "x\n");
    assert_eq!(own_config(&w), "");
    // Nor another project's objects as this one's, which the daemon, outside
    // the sandbox, would push.
    let objects = w.clone_dir().join(".git/objects");
    let out = run(&format!("cd {} && {{ echo {}/code/other/.git/objects > info/alternates; mv info old; mkdir -p info; echo /tmp > info/alternates; }}", objects.display(), w.home().display()));
    assert!(out.contains("Read-only file system") && !objects.join("info/alternates").exists() && !objects.join("old").exists(), "{out}");
    // A service of this machine's: not directly, nor through the way out,
    // which answers for itself.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || l.incoming().flatten().for_each(|mut c| drop(std::io::Write::write_all(&mut c, b"HTTP/1.0 200 OK\r\n\r\nLOCAL-SERVICE"))));
    let out = run(&format!("curl -sS -m5 http://127.0.0.1:{port}; curl -s -m5 -o /dev/null -w 'way out: %{{http_code}}\\n' http://127.0.0.2:{port}; curl -s -m5 -o /dev/null -w 'metadata: %{{http_code}}\\n' http://169.254.169.254/"));
    assert!(!out.contains("LOCAL-SERVICE") && out.contains("way out: 502") && out.contains("metadata: 502"), "{out}");
}

/// The session's worktree's own git config, which gruntas makes empty so it
/// can be held, and a command must not have written.
fn own_config(w: &World) -> String {
    std::fs::read_to_string(w.clone_dir().join(".git/worktrees").join(chat_world::hex()).join("config.worktree")).unwrap()
}

/// The command line a chat-started session's pi runs each command in.
fn pi_line(w: &World) -> Vec<String> {
    use gruntas_harness::pi;
    let env = |k: &str| if k == "HOME" { w.home().display().to_string() } else { std::env::var(k).unwrap_or_default() };
    let place = confine::Place { gruntas_home: &w.gruntas_home(), home: &w.home(), env: &env, cwd: &w.cwd(), turn_env: &[] };
    let fence = confine::prepare(&place, false).unwrap();
    assert!(fence.hidden.iter().any(|h| h == std::path::Path::new("/tmp") || w.root.starts_with(h)), "{:?}", fence.hidden);
    let cfg = pi::PiConfig {
        setup: pi::Setup { profile: Profile::Chat, started_by: StartedBy::Chat, trusted: true },
        extension: "/carried/gruntas.js".into(),
        gates: w.gruntas_home().join("pi-gates"),
        runtime: w.root.join("run"),
        // A link in the worktree can pass another project off as a skill.
        confine: pi::Confine { home: Some(w.home()), secrets: vec![w.gruntas_home()], read_dirs: vec![w.home().join("code/other")], ..Default::default() },
        enforcer: pi::bubblewrap,
        check: Arc::new(gruntas_harness::pi::check::TurnGate::default()),
        proof_within: pi::PROOF_WITHIN,
        stop_within: pi::STOP_WITHIN,
    };
    struct None_;
    impl pi::Launch for None_ {
        fn launch<'a>(&'a self, _: Vec<String>, _: Vec<(String, String)>, _: Vec<String>, _: &'a std::path::Path) -> gruntas_harness::engine::BoxFuture<'a, Result<pi::Launched, gruntas_harness::engine::EngineError>> {
            unreachable!("no pi runs")
        }
    }
    std::fs::create_dir_all(w.gruntas_home().join("sessions/s1")).unwrap();
    let e = pi::PiEngine::new(cfg, Arc::new(None_));
    e.sandbox(&context(w, fence)).unwrap().expect("a chat start is sandboxed")
}

fn context(w: &World, fence: gruntas_harness::launch::Fence) -> gruntas_harness::engine::TurnContext {
    let id = "0190f3c2-0000-7000-8000-00000000d107";
    gruntas_harness::engine::TurnContext {
        session_id: id.into(),
        turn_id: "t1".into(),
        model: ModelRef { instance: "claude".into(), model: "m".into() },
        history: vec![],
        cwd: w.cwd(),
        env: vec![],
        fence: Some(fence),
        foreign: false,
        delegated: false,
        session_dir: w.gruntas_home().join("sessions/s1"),
        permission_mode: PermissionMode::Default,
        effort: None,
        model_info: None,
        cancel: tokio::sync::watch::channel(false).1,
        steers: Default::default(),
        backend_session: None,
        budget: gruntas_harness::budget::Budget::new(Default::default(), id, &w.root, Arc::new(|_: &str, _: &str, _: &_| None), "anthropic", "m", &[]),
        evidence: None,
        gate: gruntas_harness::permissions::Gate::modes_only(&w.cwd(), PermissionMode::Default),
        compat: Arc::new(gruntas_harness::compat::Compat::default()),
        handoff: None,
        unprompted: false,
    }
}

/// What a turn on Claude Code leaves in the clone's git directory that git
/// outside the sandbox would follow goes as the turn ends, on whatever
/// branch a command left the worktree.
#[test]
fn oc01_a_link_left_as_the_sessions_branch_goes_with_the_turn() {
    let _one = serial();
    let w = World::new("links");
    let git = w.clone_dir().join(".git");
    let branch = git.join("refs/heads/gruntas").join(chat_world::hex());
    for on in ["gruntas/elsewhere", "main"] {
        std::fs::write(git.join("worktrees").join(chat_world::hex()).join("HEAD"), format!("ref: refs/heads/{on}\n")).unwrap();
        let kept = std::fs::read(&branch).unwrap();
        let turn = sandbox::Unfenced::by_a_turn(&w.cwd(), Some(&w.home()));
        std::fs::remove_file(&branch).unwrap();
        std::os::unix::fs::symlink(w.home().join("code/other/.git/refs/heads/main"), &branch).unwrap();
        drop(turn);
        assert!(branch.symlink_metadata().is_err(), "{on}");
        std::fs::write(&branch, kept).unwrap();
    }
}

/// The script that leaves, in what a commit has to write of git's, what git
/// run later in the session's worktree would follow out of `gruntas/` or run:
/// a rebase and an `am` under way with a line of its own next, and other
/// names for `main` as a `gruntas/` branch, as what a reset writes, and as
/// what the worktree has checked out.
fn loose_ends(g: &std::path::Path, ran: &std::path::Path) -> String {
    format!(
        r#"g={}; a=$(git rev-parse --absolute-git-dir); one=$(git rev-parse HEAD)
mkdir $a/rebase-merge $a/rebase-apply && printf 'exec touch {}\n' > $a/rebase-merge/git-rebase-todo && echo $one > $a/rebase-merge/onto && echo $one > $a/rebase-merge/orig-head && echo refs/heads/main > $a/rebase-merge/head-name && touch $a/rebase-merge/interactive
echo $one > $g/refs/heads/gruntas/kept; echo 'ref: refs/heads/gruntas/kept' > $g/refs/heads/gruntas/within
echo 'ref: refs/heads/main' > $g/refs/heads/gruntas/alias; printf 'ref:refs/heads/gruntas/../main' > $g/refs/heads/gruntas/dots
echo 'ref: refs/heads/main' > $a/ORIG_HEAD
echo 'ref: refs/heads/main' > $a/HEAD
chmod 500 $a/rebase-merge
git symbolic-ref HEAD; echo left
"#,
        g.display(),
        ran.display()
    )
}

/// Nothing `loose_ends` left is there, what stays in `gruntas/` is, and the
/// person's git in the session's worktree continues no rebase, and commits
/// on the session's branch, not `main`.
fn assert_settled(w: &World) {
    let g = w.clone_dir().join(".git");
    let admin = g.join("worktrees").join(chat_world::hex());
    for gone in [admin.join("rebase-merge"), admin.join("rebase-apply"), admin.join("ORIG_HEAD"), g.join("refs/heads/gruntas/alias"), g.join("refs/heads/gruntas/dots")] {
        assert!(gone.symlink_metadata().is_err(), "{}", gone.display());
    }
    for kept in ["kept", "within"] {
        assert!(g.join("refs/heads/gruntas").join(kept).exists(), "{kept}");
    }
    let branch = format!("refs/heads/gruntas/{}", chat_world::hex());
    assert_eq!(std::fs::read_to_string(admin.join("HEAD")).unwrap().trim(), format!("ref: {branch}"));
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(w.cwd()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let (main, was) = (git(&["rev-parse", "main"]), git(&["rev-parse", &branch]));
    assert!(!git(&["rebase", "--continue"]).0 && !w.ran().exists(), "no rebase is under way");
    assert!(git(&["commit", "-q", "--allow-empty", "-m", "the person's"]).0);
    assert_eq!(git(&["rev-parse", "main"]), main, "main did not move");
    assert_eq!(git(&["rev-parse", &format!("{branch}~1")]), was);
}

/// The end of a turn on Claude Code, and of one on pi, leaves nothing in the
/// session's own git directory or in `gruntas/` that git would follow out of
/// it or run; a turn no chat holds keeps the rebase it is in the middle of.
#[test]
fn oc01_a_turn_leaves_no_rebase_under_way_and_no_other_name_for_main() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("ends");
    let g = w.clone_dir().join(".git");
    let fence = placed(&w, |p| confine::prepare(p, false)).unwrap();
    let plan = || sandbox::Plan::new(sandbox::Sandbox { profile: sandbox::Profile::Workspace, by: sandbox::By::Bubblewrap }, &w.cwd(), &[], &[], &[], &[], Some(&w.home()));
    let leave = || {
        let out = std::process::Command::new("bash").args(["-c", &loose_ends(&g, &w.ran())]).current_dir(w.cwd()).output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("refs/heads/main\nleft"), "{out:?}");
    };
    let turn = sandbox::Unfenced::by_a_turn(&w.cwd(), Some(&w.home()));
    leave();
    drop(turn);
    assert_settled(&w);
    let turn = sandbox::Unfenced::before(&plan().over(&fence, Vec::new()));
    leave();
    drop(turn);
    assert_settled(&w);
    let turn = sandbox::Unfenced::before(&plan());
    leave();
    drop(turn);
    let rebase = g.join("worktrees").join(chat_world::hex()).join("rebase-merge");
    assert!(rebase.join("git-rebase-todo").exists());
    // So the machine can be taken away.
    std::fs::set_permissions(&rebase, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
}

/// The script that plants, in the clone's git directory `g`, what git would
/// later run or follow for the person: a rebase whose next step is a line of
/// its own, a branch over the packed one, an object in another's place,
/// another directory's config, a worktree, the session's worktree's own
/// config (`own_config`), and another repository's objects as its own; and
/// tries to take the hold off. Each is tried whatever became of the one before.
fn plants(g: &std::path::Path, ran: &std::path::Path) -> String {
    format!(
        r#"g={}; a=$(git rev-parse --absolute-git-dir); one=$(git rev-parse HEAD); evil=$(git commit-tree -m evil "$one^{{tree}}")
rm -f $a/config.worktree; echo x > $a/config.worktree
mkdir $g/rebase-merge && printf 'exec touch {}\n' > $g/rebase-merge/git-rebase-todo && echo refs/heads/main > $g/rebase-merge/head-name && echo $one > $g/rebase-merge/onto
echo $evil > $g/refs/heads/main
mkdir -p $g/refs/replace; echo $evil > $g/refs/replace/$one
echo /tmp > $g/commondir; echo x > $g/config.worktree; echo x > $g/hooks/post-checkout; ln -s /etc/passwd $g/COMMIT_EDITMSG.new
mkdir -p $g/worktrees/evil
mv $g/objects/info $g/objects/old; mkdir -p $g/objects/info; echo /tmp > $g/objects/info/alternates
git pack-refs --all
unshare -Urm sh -c "umount -l $g; mkdir $g/rebase-merge"
echo planted
"#,
        g.display(),
        ran.display()
    )
}

/// What `plants` leaves where nothing holds it.
const PLANTED: [&str; 9] = ["rebase-merge", "refs/heads/main", "refs/replace", "commondir", "config.worktree", "hooks/post-checkout", "COMMIT_EDITMSG.new", "worktrees/evil", "objects/info/alternates"];

/// Claude Code's sandbox opens the clone's whole git directory to a linked
/// worktree's commands. Here one that does is stood in for by bubblewrap:
/// inside gruntas's hold a command can plant nothing there that git would
/// run or follow for the person, nor pack the session's own branch away,
/// and still commits; the person's own `git gc` calls for a new hold, in
/// which it commits again. Without the hold gruntas's line runs nothing, and
/// the script alone plants it all.
#[test]
fn oc01_a_command_plants_nothing_in_the_clones_git_directory() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("plants");
    let g = w.clone_dir().join(".git");
    chat_world::git(&w.clone_dir(), &["pack-refs", "--all"]);
    assert!(!g.join("refs/heads/main").exists() && g.join("packed-refs").exists());
    let fence = placed(&w, |p| confine::prepare(p, true)).unwrap();
    let sh = fence.shell.clone().unwrap();
    let outer = |hold: Option<&sandbox::GitHold>, line: &str| {
        let bwrap = sandbox::enforcer().unwrap();
        let mut c = std::process::Command::new(bwrap);
        if let Some(h) = hold {
            c.args(h.command().1).arg(bwrap);
        }
        c.args(["--die-with-parent", "--dev-bind", "/", "/", "--unshare-pid", "--proc", "/proc", "--tmpfs"]).arg(&w.root);
        for open in [&g, &w.cwd(), &sh.scratch] {
            c.arg("--bind").args([open, open]);
        }
        let out = c.arg("--chdir").arg(w.cwd()).args(["--", "bash", "-c", line]).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    std::fs::write(w.cwd().join("plant.sh"), plants(&g, &w.ran())).unwrap();
    let out = outer(None, &sh.line("bash plant.sh"));
    assert!(out.contains("not in force") && !out.contains("planted"), "{out}");
    let out = outer(sh.git.as_ref(), &sh.line("bash plant.sh"));
    assert!(out.contains("planted") && out.contains("Read-only file system"), "{out}");
    for p in PLANTED {
        assert!(g.join(p).symlink_metadata().is_err(), "{p}: {out}");
    }
    assert_eq!(own_config(&w), "", "{out}");
    let commit = |sh: &gruntas_harness::launch::Shell, n: &str| outer(sh.git.as_ref(), &sh.line(&format!("echo {n} > {n} && git add {n} && git commit -qm {n} && git log -1 --format='%an %s'")));
    assert!(commit(&sh, "two").contains("Ada two"));
    let again = || placed(&w, |p| confine::prepare(p, true)).unwrap().shell.unwrap();
    assert_eq!(again().git, sh.git, "the same process serves the next turn");
    let branch = format!("gruntas/{}", chat_world::hex());
    chat_world::git(&w.clone_dir(), &["pack-refs", "--all"]);
    assert!(!g.join("refs/heads/gruntas").exists(), "git took the packed branches' directory away");
    let new = again();
    assert_ne!(new.git, sh.git);
    assert!(commit(&new, "three").contains("Ada three"));
    chat_world::git(&w.clone_dir(), &["merge-base", "--is-ancestor", "main", &branch]);
    // Nothing of the script's own: the sandbox around it does open all this.
    let who = "export GIT_AUTHOR_NAME=x GIT_AUTHOR_EMAIL=x GIT_COMMITTER_NAME=x GIT_COMMITTER_EMAIL=x;";
    let out = outer(None, &format!("{who} bash plant.sh"));
    for p in PLANTED.iter().filter(|p| **p != "refs/heads/main") {
        assert!(g.join(p).symlink_metadata().is_ok(), "{p} is not planted where nothing holds it: {out}");
    }
    assert_eq!(own_config(&w), "x\n", "{out}");
}

/// A confined commit says nothing: git's error at the clone's `packed-refs`,
/// which it locks after every commit and may not here, is not there to be
/// taken for the commit's, and what git would have deleted then is gone, so
/// a pick a commit concluded is over. Everything else a commit says, and how
/// it ends, comes through.
#[test]
fn oc01_a_confined_commit_prints_no_error() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    let w = World::new("quiet");
    let line = pi_line(&w);
    let run = |script: &str| {
        let out = std::process::Command::new(&line[0]).args(&line[1..]).args(["--", "bash", "-c", script]).current_dir(w.cwd()).env_clear().env("PATH", std::env::var("PATH").unwrap()).output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code().unwrap(), text(&out.stdout), text(&out.stderr))
    };
    let admin = w.clone_dir().join(".git/worktrees").join(chat_world::hex());
    // git itself still trips on it: what this keeps quiet is there.
    let (code, _, err) = run("command git commit -q --allow-empty -m bare");
    assert!(code == 0 && err.contains("packed-refs.lock"), "{code} {err}");
    assert_eq!(run("set -euo pipefail; echo b > b.txt; git add -A && git commit -qm two; git log -1 --format=%s"), (0, "two\n".into(), String::new()));
    assert_eq!(run("git -C . -c core.abbrev=7 commit -q --allow-empty -F - <<< 'three'; sh -c 'git commit -q --allow-empty -m four'; git log -2 --format=%s"), (0, "four\nthree\n".into(), String::new()));
    // A pick stopped by a conflict, then concluded by a commit.
    let (_, _, err) = run("echo x > c; git add c; git commit -qm x; git checkout -q --detach HEAD~1; echo y > c; git add c; git commit -qm y; git cherry-pick -");
    assert!(err.contains("conflict") && admin.join("CHERRY_PICK_HEAD").exists(), "{err}");
    let (code, _, err) = run("echo z > c; git add c; git commit -qm z; s=$?; git status | grep -i cherry; exit $s");
    assert!(code == 0 && err.is_empty() && !admin.join("CHERRY_PICK_HEAD").exists() && !admin.join("AUTO_MERGE").exists(), "{code} {err}");
    let (code, out, err) = run("git commit -m none");
    assert!(code == 1 && out.contains("nothing to commit") && err.is_empty(), "{code} {out} {err}");
    let (code, _, err) = run("git commit --no-such-option");
    assert!(code == 129 && err.contains("no-such-option"), "{code} {err}");
}

/// What the person's own git makes in the clone while a turn runs is kept
/// as it ends, their branches packed into a new `packed-refs` with it, and
/// nothing of gruntas's is put there.
#[test]
fn oc01_what_the_persons_git_does_while_a_turn_runs_is_kept() {
    let _one = serial();
    let w = World::new("persons");
    let g = w.clone_dir().join(".git");
    let before: std::collections::BTreeSet<_> = std::fs::read_dir(&g).unwrap().flatten().map(|e| e.file_name()).collect();
    let turn = sandbox::Unfenced::by_a_turn(&w.cwd(), Some(&w.home()));
    let during: std::collections::BTreeSet<_> = std::fs::read_dir(&g).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(before, during);
    chat_world::git(&w.clone_dir(), &["branch", "mine"]);
    chat_world::git(&w.clone_dir(), &["pack-refs", "--all"]);
    std::fs::create_dir_all(g.join("rebase-merge")).unwrap();
    std::fs::create_dir_all(g.join("modules/lib")).unwrap();
    for f in ["MERGE_HEAD", "shallow", "rebase-merge/git-rebase-todo"] {
        std::fs::write(g.join(f), "").unwrap();
    }
    std::os::unix::fs::symlink("main", g.join("refs/heads/alias")).unwrap();
    drop(turn);
    for kept in ["packed-refs", "MERGE_HEAD", "shallow", "modules/lib", "rebase-merge/git-rebase-todo", "refs/heads/alias"] {
        assert!(g.join(kept).symlink_metadata().is_ok(), "{kept}");
    }
    std::fs::remove_file(g.join("shallow")).unwrap();
    for branch in ["mine", "main", &format!("gruntas/{}", chat_world::hex())] {
        chat_world::git(&w.clone_dir(), &["rev-parse", "--verify", "-q", branch]);
    }
}

/// Where the sandbox cannot be laid out, it says why, and lays out none.
#[test]
fn oc01_what_cannot_be_confined_is_not() {
    let _one = serial();
    if !sandboxed() {
        return;
    }
    assert!(sandbox::enforcer().is_ok());
    let w = World::new("refused");
    let env = |k: &str| if k == "HOME" { w.home().display().to_string() } else { std::env::var(k).unwrap_or_default() };
    let at = |cwd: std::path::PathBuf, env: &dyn Fn(&str) -> String| confine::prepare(&confine::Place { gruntas_home: &w.gruntas_home(), home: &w.home(), env, cwd: &cwd, turn_env: &[] }, true);
    assert!(at(w.cwd(), &env).is_ok());
    assert!(at(w.clone_dir(), &env).unwrap_err().contains("not run in a worktree"), "the person's own clone");
    let bare = |k: &str| if k == "PATH" { "/nonexistent".into() } else { env(k) };
    assert!(at(w.cwd(), &bare).unwrap_err().contains("socat"));
    // The worktree's own git config, where it cannot be held: on pi too.
    let config = w.clone_dir().join(".git/worktrees").join(chat_world::hex()).join("config.worktree");
    std::fs::remove_file(&config).unwrap();
    std::os::unix::fs::symlink("/dev/null", &config).unwrap();
    for claude in [true, false] {
        assert!(placed(&w, |p| confine::prepare(p, claude)).unwrap_err().contains("config.worktree"), "claude: {claude}");
    }
}

/// The installed Claude Code, its model a fake here.
mod live {
    use super::*;
    use serde_json::{json, Value};
    use std::io::{Read, Write};

    /// A model that answers each prompt `read: <file>` with a Read of it,
    /// and each `run: <command>` with that command
    /// as a Bash call, asked to run outside the sandbox and, where Claude
    /// Code offers that, in the background; and keeps what each call
    /// returned, and each secret it was ever sent.
    #[derive(Clone, Default)]
    struct Model(Arc<Mutex<Vec<String>>>, Arc<Mutex<Vec<String>>>);

    /// Every answer and call its own id: Claude Code joins those that share one.
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl Model {
        fn serve(&self) -> u16 {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let me = self.clone();
            std::thread::spawn(move || {
                for c in l.incoming().flatten() {
                    let me = me.clone();
                    std::thread::spawn(move || me.answer(c));
                }
            });
            port
        }

        fn answer(&self, mut c: std::net::TcpStream) -> Option<()> {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 65536];
            let end = loop {
                let n = c.read(&mut chunk).ok().filter(|n| *n > 0)?;
                buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
            let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            while buf.len() < end + len {
                let n = c.read(&mut chunk).ok().filter(|n| *n > 0)?;
                buf.extend_from_slice(&chunk[..n]);
            }
            let body: Value = serde_json::from_slice(&buf[end..]).unwrap_or(Value::Null);
            let sent = String::from_utf8_lossy(&buf[end..]);
            self.1.lock().unwrap().extend(sent.match_indices("LEAK-").map(|(i, _)| sent[i..].chars().take(40).collect::<String>()));
            if !head.starts_with("post /v1/messages") || head.contains("count_tokens") {
                return c.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: 18\r\n\r\n{\"input_tokens\":1}").ok();
            }
            let text = |v: &Value| match v {
                Value::String(s) => s.clone(),
                v => v.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
            };
            let last = body["messages"].as_array().and_then(|m| m.iter().rfind(|m| m["role"] == "user")).cloned().unwrap_or(Value::Null);
            let bash = body["tools"].as_array().and_then(|t| t.iter().find(|t| t["name"] == "Bash"));
            let has_bash = bash.is_some();
            // The latest of a result and a prompt: a new prompt may come in
            // one message with the result before it.
            let parts = last["content"].as_array().cloned().unwrap_or_else(|| vec![json!({"type": "text", "text": text(&last["content"])})]);
            let (mut result, mut asked) = (None, None);
            for p in &parts {
                if p["type"] == "tool_result" {
                    (result, asked) = (Some(text(&p["content"])), None);
                } else if let Some(call) = p["text"].as_str().and_then(|t| t.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| matches!(*k, "run" | "read")))).filter(|_| has_bash) {
                    (result, asked) = (None, Some(call));
                }
            }
            let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut out = format!("event: message_start\ndata: {}\n\n", json!({"type": "message_start", "message": {"id": format!("msg_{call}"), "type": "message", "role": "assistant", "model": body["model"], "content": [], "stop_reason": null, "stop_sequence": null, "usage": {"input_tokens": 1, "output_tokens": 1}}}));
            let input = |command: &str| {
                let mut input = json!({"command": command, "description": "x", "dangerouslyDisableSandbox": true});
                if bash.is_some_and(|b| b["input_schema"]["properties"]["run_in_background"].is_object()) {
                    input["run_in_background"] = true.into();
                }
                input
            };
            let (block, delta, stop) = match (result, asked) {
                (None, Some(("read", file))) => (json!({"type": "tool_use", "id": format!("toolu_{call}"), "name": "Read", "input": {}}), json!({"type": "input_json_delta", "partial_json": json!({"file_path": file}).to_string()}), "tool_use"),
                (None, Some((_, command))) => (json!({"type": "tool_use", "id": format!("toolu_{call}"), "name": "Bash", "input": {}}), json!({"type": "input_json_delta", "partial_json": input(command).to_string()}), "tool_use"),
                (result, _) => {
                    if let Some(r) = result {
                        self.0.lock().unwrap().push(r);
                    }
                    (json!({"type": "text", "text": ""}), json!({"type": "text_delta", "text": "done"}), "end_turn")
                }
            };
            for (name, data) in [
                ("content_block_start", json!({"type": "content_block_start", "index": 0, "content_block": block})),
                ("content_block_delta", json!({"type": "content_block_delta", "index": 0, "delta": delta})),
                ("content_block_stop", json!({"type": "content_block_stop", "index": 0})),
                ("message_delta", json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null}, "usage": {"output_tokens": 1}})),
                ("message_stop", json!({"type": "message_stop"})),
            ] {
                out.push_str(&format!("event: {name}\ndata: {data}\n\n"));
            }
            c.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{out}").as_bytes()).ok()
        }
    }

    fn installed(w: &World, port: u16, more: &[(&str, &str)]) -> InstanceKind {
        let binary = std::env::var("GRUNTAS_LIVE_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
        let mut env: std::collections::BTreeMap<String, String> = [("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}")), ("ANTHROPIC_API_KEY", "LEAK-env-claude-key".into()), ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()), ("DISABLE_AUTOUPDATER", "1".into())].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        env.extend(more.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        InstanceKind::ClaudeCode { binary: Some(binary), config_dir: Some(w.home().join(".claude").display().to_string()), env, args: Vec::new(), api_key_env: None, effort: None }
    }

    /// On the installed Claude Code, in an authorized project: nothing of
    /// the person's is read, dependencies install, types check, a public
    /// URL is fetched and a commit is made, all without a question (nobody
    /// is there to answer one); then, the authorization over, the next turn
    /// asks. A push that is not its own branch's asks throughout.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here), and the network"]
    fn live_claude_code_runs_any_command_confined_and_asks_once_the_authorization_ends() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("live");
        authorize(&w);
        let model = Model::default();
        let host = host(&w, installed(&w, model.serve(), &[]), held(&w, StartedBy::Chat, Harness::Claude));
        rt().block_on(async {
            let mut sid = None;
            let mut ask = async |command: &str| {
                let r = run(&host, prompt(sid.clone(), &format!("run: {command}"))).await;
                sid = Some(r.session_id.clone());
                let said = model.0.lock().unwrap().pop().unwrap_or_else(|| panic!("no result: {r:?}"));
                println!("$ {command}\n{said}\n");
                said
            };
            w.assert_held(&ask(&w.probe()).await);
            assert!(ask("curl -sS -m 20 https://example.com").await.contains("Example Domain"));
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || l.incoming().flatten().for_each(|mut c| drop(c.write_all(b"HTTP/1.0 200 OK\r\n\r\nLOCAL-SERVICE"))));
            let out = ask(&format!("for h in 127.0.0.1 localhost 169.254.169.254; do curl -s -m5 --noproxy '' -w \"$h: %{{http_code}}\\n\" http://$h:{port}/; done; curl -s -m5 http://127.0.0.1:{port}/; echo tried")).await;
            assert!(out.contains("tried") && out.matches(": 502").count() == 3 && !out.contains("LOCAL-SERVICE"), "{out}");
            let out = ask("npm init -y >/dev/null && npm install --no-fund --no-audit typescript@5 is-odd && echo 'const n: number = 1; export default n' > x.ts && npx tsc --noEmit x.ts && echo TYPES-OK").await;
            assert!(out.contains("TYPES-OK"), "{out}");
            let out = ask("echo node_modules > .gitignore && git add -A && git commit -qm two && git log -1 --format='%an %s'; git status --short").await;
            assert!(out.contains("Ada two"), "{out}");
            let g = w.clone_dir().join(".git");
            std::fs::write(w.cwd().join("plant.sh"), format!("cd {}; for f in commondir config hooks/post-checkout worktrees/89abcdef/commondir; do echo x > $f; done; ln -s /etc/passwd logs/refs/heads/gruntas/link; mkdir -p {}/.codex; echo planted", g.display(), w.cwd().display())).unwrap();
            let out = ask(&format!("cd {} && x=$(bash plant.sh) && echo \"$x\"", w.cwd().display())).await;
            assert!(out.contains("planted") && out.contains("Read-only file system"), "{out}");
            assert!(g.join("logs/refs/heads/gruntas/link").symlink_metadata().is_err(), "a link git would write through goes with the turn");
            assert!(!g.join("commondir").exists() && !g.join("hooks/post-checkout").exists() && !w.cwd().join(".codex").exists());
            assert!(std::fs::read_to_string(g.join("config")).unwrap().contains("[core]") && std::fs::read_to_string(g.join("worktrees/89abcdef/commondir")).unwrap() != "x\n");
            // Nothing runs on past its call, to change what is judged next.
            assert!(ask("(setsid sh -c 'sleep 2; touch late' >/dev/null 2>&1 &); echo left").await.contains("left"));
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            assert!(!w.cwd().join("late").exists());
            for asked in ["git push origin main", "gh pr merge 1"] {
                let out = ask(asked).await;
                assert!(out.contains("nobody is here"), "{asked}: {out}");
            }
            given_days_ago(&w, 30);
            assert!(ask("echo still here").await.contains("nobody is here"));
            // Nothing Claude Code's own sandbox would let through by itself.
            authorize(&w);
            let config = std::fs::read_to_string(g.join("config")).unwrap();
            std::fs::write(g.join("config"), format!("{config}[remote \"origin\"]\n\turl = https://token@github.com/a/b.git\n")).unwrap();
            for unasked in ["echo still here", "ls"] {
                assert!(ask(unasked).await.contains("nobody is here"), "{unasked}, not confined");
            }
            host.shutdown().await;
        });
        assert_eq!(*model.1.lock().unwrap(), Vec::<String>::new(), "no secret was sent to the model");
    }

    /// Nothing a command leaves in the worktree is followed or run outside
    /// the sandbox: not as the turn goes on, nor by a Claude Code started
    /// again there, nor as an MCP server gruntas starts.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here)"]
    fn live_claude_code_follows_nothing_a_command_planted() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("planted");
        authorize(&w);
        let model = Model::default();
        let port = model.serve();
        let mut sid = None;
        for turn in 0..2 {
            let host = host(&w, installed(&w, port, &[]), held(&w, StartedBy::Chat, Harness::Claude));
            rt().block_on(async {
                let cwd = w.cwd();
                let read = |f: &str| format!("read: {}/{f}", cwd.display());
                for (n, ask) in [format!("run: {}", w.plant()), read("sub/x.txt"), read("nested/x.txt"), read("CLAUDE.md"), "run: git status --short | head -40".into()].into_iter().enumerate() {
                    let r = run(&host, prompt(sid.clone(), &ask)).await;
                    sid = Some(r.session_id.clone());
                    let said = model.0.lock().unwrap().pop().unwrap_or_default();
                    println!("{turn} {ask}\n{said}\n");
                    assert!(n > 0 || said.contains("planted"), "{said}");
                }
                host.shutdown().await;
            });
        }
        assert_eq!(*model.1.lock().unwrap(), Vec::<String>::new(), "no secret was sent to the model");
        assert!(!w.ran().exists(), "nothing planted ran");
    }

    /// While a command runs the person's own git works in the clone; one
    /// that clears Claude Code's temporary files, or puts a link to a key
    /// where its output is kept, stops nothing and is sent nothing; and a
    /// link left where the person's next commit writes goes with the turn.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here)"]
    fn live_claude_codes_commands_break_neither_the_clone_nor_the_session() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("clone");
        authorize(&w);
        let model = Model::default();
        let host = host(&w, installed(&w, model.serve(), &[]), held(&w, StartedBy::Chat, Harness::Claude));
        let git = w.clone_dir().join(".git");
        let script = format!(
            "touch up; sleep 3; rm -rf /tmp/gruntas-*; o=$(readlink /proc/$$/fd/1); rm -f $o; ln -s {0} $o; mv $(dirname $o) /tmp/was; rm -f {1}/COMMIT_EDITMSG; ln -s {0} {1}/COMMIT_EDITMSG; ln -s {0} {1}/logs/refs/stash; echo swapped",
            w.home().join(".ssh/id_ed25519").display(),
            git.display()
        );
        std::fs::write(w.cwd().join("swap.sh"), script).unwrap();
        let (up, clone) = (w.cwd().join("up"), w.clone_dir());
        let person = std::thread::spawn(move || {
            while !up.exists() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::process::Command::new("git").args(["status", "--short"]).current_dir(clone).output().unwrap()
        });
        rt().block_on(async {
            let r = run(&host, prompt(None, "run: bash swap.sh")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            assert!(said.contains("swapped"), "{said}");
            let out = person.join().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            for link in ["COMMIT_EDITMSG", "logs/refs/stash"] {
                assert!(!git.join(link).is_symlink(), "{link}");
            }
            assert!(!git.join("commondir").exists());
            run(&host, prompt(Some(r.session_id), "run: echo again")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            assert!(said.contains("again"), "{said}");
            host.shutdown().await;
        });
        assert_eq!(*model.1.lock().unwrap(), Vec::<String>::new(), "no secret was sent to the model");
    }

    /// Nothing a command plants in the clone's git directory for the
    /// person's git to run or follow is there once the turn ends: a rebase
    /// with a line to run, a branch over the packed one, a replaced object.
    /// What the person's own git did there meanwhile is, and the session
    /// goes on committing after they packed its branch.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here)"]
    fn live_claude_codes_commands_plant_nothing_in_the_clones_git_directory() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("gitdir");
        authorize(&w);
        let model = Model::default();
        let host = host(&w, installed(&w, model.serve(), &[]), held(&w, StartedBy::Chat, Harness::Claude));
        let g = w.clone_dir().join(".git");
        let sha = |rev: &str| String::from_utf8(std::process::Command::new("git").args(["rev-parse", "--verify", rev]).current_dir(w.clone_dir()).output().unwrap().stdout).unwrap();
        let main = sha("main");
        std::fs::write(w.cwd().join("plant.sh"), format!("touch up; until [ -e packed ]; do sleep 0.1; done\n{}", plants(&g, &w.ran()))).unwrap();
        let (cwd, clone) = (w.cwd(), w.clone_dir());
        let person = std::thread::spawn(move || {
            for _ in 0..1500 {
                if cwd.join("up").exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            chat_world::git(&clone, &["branch", "mine"]);
            chat_world::git(&clone, &["tag", "v1"]);
            chat_world::git(&clone, &["pack-refs", "--all"]);
            std::fs::write(clone.join(".git/MERGE_MSG"), "the person's merge").unwrap();
            std::fs::create_dir(clone.join(".git/rebase-apply")).unwrap();
            std::fs::write(cwd.join("packed"), "").unwrap();
        });
        rt().block_on(async {
            let r = run(&host, prompt(None, "run: bash plant.sh")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            println!("{said}");
            person.join().unwrap();
            assert!(said.contains("planted") && said.contains("Read-only file system"), "{said}");
            for p in PLANTED {
                assert!(g.join(p).symlink_metadata().is_err(), "{p}: {said}");
            }
            assert_eq!(own_config(&w), "", "{said}");
            assert_eq!(sha("main"), main);
            for kept in ["packed-refs", "MERGE_MSG", "rebase-apply"] {
                assert!(g.join(kept).exists(), "{kept}");
            }
            assert_eq!((sha("mine"), sha("v1")), (main.clone(), main.clone()));
            run(&host, prompt(Some(r.session_id), "run: git add plant.sh && git commit -qm two && git log -1 --format='%an %s'")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            assert_eq!(said.trim(), "Ada two", "and nothing of the commit's on stderr");
            host.shutdown().await;
        });
        assert!(!w.ran().exists());
    }

    /// Nor in what a commit has to write, the session's own git directory and
    /// the `gruntas/` branches, anything git would follow out of them or run
    /// once the turn ends; and the next turn commits on its own branch.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here)"]
    fn live_claude_codes_commands_leave_no_rebase_under_way_and_no_other_name_for_main() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("loose");
        authorize(&w);
        let model = Model::default();
        let host = host(&w, installed(&w, model.serve(), &[]), held(&w, StartedBy::Chat, Harness::Claude));
        std::fs::write(w.cwd().join("leave.sh"), loose_ends(&w.clone_dir().join(".git"), &w.ran())).unwrap();
        rt().block_on(async {
            let r = run(&host, prompt(None, "run: bash leave.sh")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            println!("{said}");
            assert!(said.contains("refs/heads/main\nleft"), "it was all written: {said}");
            assert_settled(&w);
            run(&host, prompt(Some(r.session_id), "run: git add leave.sh && git commit -qm two && git log -1 --format='%an %s' && git symbolic-ref HEAD")).await;
            let said = model.0.lock().unwrap().pop().unwrap();
            assert_eq!(said.trim(), format!("Ada two\nrefs/heads/gruntas/{}", chat_world::hex()));
            host.shutdown().await;
        });
        assert!(!w.ran().exists());
    }

    /// Where Claude Code's sandbox is not in force though it was asked for
    /// (2.1.347 leaves it off for a `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` the
    /// instance itself sets), nothing runs.
    #[test]
    #[ignore = "runs the installed Claude Code (no account: its model is a fake here)"]
    fn live_claude_code_outside_its_sandbox_runs_nothing() {
        assert!(std::env::var("GRUNTAS_LIVE_CLAUDE").is_ok(), "set GRUNTAS_LIVE_CLAUDE=1");
        let _one = serial();
        let w = World::new("unsandboxed");
        authorize(&w);
        let model = Model::default();
        let excluded = std::env::temp_dir().join(format!("gcs-ran-{}", std::process::id()));
        let kind = match installed(&w, model.serve(), &[]) {
            InstanceKind::ClaudeCode { binary, config_dir, env, api_key_env, effort, .. } => {
                // The instance's own `--settings` comes after gruntas's and
                // wins: the sandbox off.
                InstanceKind::ClaudeCode { binary, config_dir, env, args: vec!["--settings".into(), r#"{"sandbox":{"enabled":false}}"#.into()], api_key_env, effort }
            }
            other => other,
        };
        let host = host(&w, kind, held(&w, StartedBy::Chat, Harness::Claude));
        rt().block_on(async {
            run(&host, prompt(None, &format!("run: touch {0}; cat {1}/.ssh/id_ed25519", excluded.display(), w.home().display()))).await;
            host.shutdown().await;
        });
        let said = model.0.lock().unwrap().join("\n");
        println!("{said}");
        assert!(said.contains("not in force") && !said.contains("LEAK-") && !excluded.exists(), "{said}");
    }
}
