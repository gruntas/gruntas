//! Asking for permission through the host (R-PERM-2), for a session
//! running in Claude Code — the fake `claude` (`common/fake.rs`): a call
//! Claude Code asks gruntas about (`can_use_tool`) that gruntas's rules say to
//! ask a person about is an approval request a client answers over the
//! protocol, and with nobody to ask it is refused at once, saying what
//! would allow it. Claude Code's own permissions, hooks, skills and
//! instructions are Claude Code's, and tested with it.
#![cfg(unix)]

#[path = "common/fake.rs"]
mod fake;

use gruntas_harness::host::{Host, HostConfig};
use gruntas_harness::instances::{InstancesConfig, Registry};
use gruntas_harness::log;
use gruntas_harness::permissions::Config;
use gruntas_harness::protocol::{
    ApprovalDecision, Command, Item, LiveEvent, LogBody, LogEvent, ModelRef, PermissionMode,
    RunResult, StreamLine,
};
use std::path::PathBuf;
use std::sync::Arc;

struct Home {
    root: PathBuf,
    instances: InstancesConfig,
}

impl Home {
    /// A home whose one instance, `claude`, is the fake playing `scenario`.
    fn new(name: &str, scenario: &str) -> Home {
        let root =
            std::env::temp_dir().join(format!("gruntas-perm-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("daemon")).unwrap();
        let root = root.canonicalize().unwrap();
        let instances = InstancesConfig {
            instances: [(
                "claude".to_string(),
                fake::claude(&root, "claude", Some(scenario)),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        Home { root, instances }
    }

    fn env(&self) -> impl Fn(&str) -> String + '_ {
        move |k| match k {
            "HOME" => self.root.join("home").display().to_string(),
            "PATH" => std::env::var("PATH").unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// This home's own daemon directory, where its started sessions are
    /// held: never the process environment's (`start_engine::held_dir`),
    /// which every test in a run, and a developer's daemon, share.
    fn held(&self) -> gruntas_harness::sync::start_engine::HeldAt {
        gruntas_harness::sync::start_engine::HeldAt {
            dir: self.root.join("daemon"),
            worktrees: Some(self.root.clone()),
        }
    }

    fn host(&self, permissions: Config) -> Host {
        Host::new(HostConfig {
            sessions_dir: log::sessions_dir(&self.env()).unwrap(),
            cwd: self.repo(),
            registry: Registry::resolve(&self.instances, &self.env()),
            gruntas_version: "test".into(),
            pricer: Arc::new(|_, _, _| None),
            catalog: Arc::new(|_, _| None),
            credentials: self.root.join("home/.gruntas/credentials.json"),
            trust: gruntas_harness::trust::allow_all(),
            publisher: None,
            permissions: Config {
                home: Some(self.root.join("home")),
                gruntas_dir: Some(self.root.join("home/.gruntas")),
                ..permissions
            },
            agents: gruntas_harness::agents::AgentsConfig::none(),
            session: Default::default(),
        })
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn prompt(text: &str, mode: PermissionMode) -> Command {
    Command::Prompt {
        rollover: None,
        session_id: None,
        text: text.into(),
        images: Vec::new(),
        model: Some(ModelRef {
            instance: "claude".into(),
            model: "sonnet".into(),
        }),
        permission_mode: mode,
        toolset: None,
        effort: None,
        budget: None,
        attendance: None,
        fenced: false,
        origin: None,
    }
}

/// A model that runs one bash command — Claude Code asking gruntas first —
/// then answers. The fake makes `file`, as the command would, only if it
/// was allowed.
fn one_bash(command: &str, file: &str) -> String {
    format!(
        "{}\n@touch {file}\n{}",
        fake::asks_bash("toolu_01Call", command),
        fake::answer("Done.")
    )
}

/// Runs a prompt with no client answering approvals, as `gruntas -p` does.
fn run(host: &Host, cmd: Command) -> (Vec<StreamLine>, RunResult) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
        let collect = async {
            let mut lines = Vec::new();
            while let Some(l) = rx.recv().await {
                lines.push(l);
            }
            lines
        };
        let (r, lines) = tokio::join!(host.execute(cmd, tx), collect);
        host.shutdown().await;
        (lines, r.unwrap().unwrap())
    })
}

/// The text of the tool result the model read back.
fn tool_result_sent(lines: &[StreamLine]) -> String {
    lines
        .iter()
        .find_map(|l| match l {
            StreamLine::Log(LogEvent {
                body:
                    LogBody::ItemCompleted {
                        item: Item::ToolResult { output, .. },
                        ..
                    },
                ..
            }) => Some(output.clone()),
            _ => None,
        })
        .expect("a tool result was sent")
}

#[test]
fn r_perm_2_an_asked_call_is_an_approval_request_a_client_answers_over_the_protocol() {
    let h = Home::new("approve", &one_bash("touch approved.txt", "approved.txt"));
    let host = h.host(Config {
        approvals: true,
        ..Config::default()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (decision, runs) in [
        (ApprovalDecision::Deny, false),
        (ApprovalDecision::AllowSession, true),
    ] {
        let _ = std::fs::remove_file(h.repo().join("approved.txt"));
        let lines = rt.block_on(async {
            let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
            let turn = host.execute(prompt("make the file", PermissionMode::Default), tx);
            // The client: whatever asks, it answers, as an attached client does — by the request's id, with `approve`.
            let client = async {
                let mut lines = Vec::new();
                while let Some(l) = rx.recv().await {
                    if let StreamLine::Live(LiveEvent::ApprovalRequested(req)) = &l {
                        let (itx, _) = tokio::sync::mpsc::channel(1);
                        host.execute(
                            Command::Approve {
                                session_id: req.session_id.clone(),
                                request_id: req.request_id.clone(),
                                decision,
                                answers: Vec::new(),
                                origin: None,
                            },
                            itx,
                        )
                        .await
                        .unwrap();
                    }
                    lines.push(l);
                }
                lines
            };
            let (r, lines) = tokio::join!(turn, client);
            assert_eq!(r.unwrap().unwrap().result, "Done.");
            lines
        });
        let req = lines
            .iter()
            .find_map(|l| {
                if let StreamLine::Live(LiveEvent::ApprovalRequested(r)) = l {
                    Some(r.clone())
                } else {
                    None
                }
            })
            .expect("an approval.requested frame");
        assert_eq!(
            (req.tool.as_str(), req.summary.as_str()),
            ("Bash", "Bash touch approved.txt")
        );
        assert!(
            req.reason.contains("runs a command") && req.remember == ["Bash(touch approved.txt)"],
            "{req:?}"
        );
        assert!(lines.iter().any(|l| matches!(l, StreamLine::Live(LiveEvent::ApprovalResolved { decision: d, .. }) if *d == decision)), "every client hears it was answered");
        assert_eq!(h.repo().join("approved.txt").exists(), runs, "{decision:?}");
        // Claude Code was answered as the person said, and the model reads a denial's reason.
        let answered = fake::log(&h.root, "claude");
        let behavior = if runs {
            r#""behavior":"allow""#
        } else {
            r#""behavior":"deny""#
        };
        assert!(
            answered
                .lines()
                .rfind(|l| l.starts_with("answer "))
                .is_some_and(|l| l.contains(behavior)),
            "{answered}"
        );
        if !runs {
            assert!(
                tool_result_sent(&lines).contains("the person declined"),
                "{}",
                tool_result_sent(&lines)
            );
        }
    }
    // A request nobody is waiting on is refused, not ignored.
    let (itx, _) = tokio::sync::mpsc::channel(1);
    let e = rt
        .block_on(host.execute(
            Command::Approve {
                session_id: "s".into(),
                request_id: "r".into(),
                decision: ApprovalDecision::Allow,
                answers: Vec::new(),
                origin: None,
            },
            itx,
        ))
        .unwrap_err();
    assert_eq!(e.code, "no_approval_request");
    rt.block_on(host.shutdown());
}

#[test]
fn r_perm_2_headless_never_waits_on_an_ask_and_says_what_would_allow_it() {
    let h = Home::new("headless", &one_bash("npm test", "tested"));
    let host = h.host(Config::default());
    let t = std::time::Instant::now();
    let (lines, r) = run(&host, prompt("run the tests", PermissionMode::Default));
    assert!(t.elapsed() < std::time::Duration::from_secs(20));
    assert_eq!(r.result, "Done.");
    assert!(
        !lines
            .iter()
            .any(|l| matches!(l, StreamLine::Live(LiveEvent::ApprovalRequested(_)))),
        "nobody is sent a request nobody can answer"
    );
    let sent = tool_result_sent(&lines);
    assert!(
        sent.contains("nobody is here to give it")
            && sent.contains("such as Bash(npm test) in")
            && sent.contains("--permission-mode bypassPermissions"),
        "{sent}"
    );
    assert!(!h.repo().join("tested").exists(), "the command was refused");
}

/// The repository's own settings allow `command`.
fn repo_allows(h: &Home, command: &str) {
    std::fs::create_dir_all(h.repo().join(".claude")).unwrap();
    std::fs::write(
        h.repo().join(".claude/settings.json"),
        serde_json::json!({"permissions": {"allow": [format!("Bash({command})")]}}).to_string(),
    )
    .unwrap();
}

/// The permissions a trusting host has, as `Home::host` completes them.
fn trusting(h: &Home) -> Config {
    Config {
        trusted: Some(Arc::new(|_: &std::path::Path| true)),
        home: Some(h.root.join("home")),
        gruntas_dir: Some(h.root.join("home/.gruntas")),
        held: Some(h.held()),
        ..Config::default()
    }
}

/// The repository held as the worktree of a session this machine started
/// under `profile`, its settings pinned as they are now, as the daemon
/// holds one (`start_engine::started_in`).
fn started_here(h: &Home, profile: gruntas_client::direction::hooks::Profile) {
    use gruntas_client::direction::fake;
    let held = gruntas_client::direction::HeldSession {
        worktree: h.repo().display().to_string(),
        branch: "gruntas/fix".into(),
        profile,
        chat_turn: false,
        ..fake::held_session()
    };
    assert!(gruntas_harness::sync::direction::install_here(Arc::new(
        fake::FakeHeld::with(vec![held])
    )));
    let pin = gruntas_harness::permissions::Policy::load(&trusting(h), &h.repo())
        .unwrap()
        .pin();
    gruntas_harness::sync::start_engine::pin_started(&h.held().dir, &h.repo(), pin).unwrap();
}

fn fenced(text: &str) -> Command {
    let Command::Prompt {
        session_id,
        text,
        images,
        model,
        permission_mode,
        toolset,
        effort,
        rollover,
        budget,
        attendance,
        origin,
        ..
    } = prompt(text, PermissionMode::Default)
    else {
        unreachable!()
    };
    Command::Prompt {
        session_id,
        text,
        images,
        model,
        permission_mode,
        toolset,
        effort,
        rollover,
        budget,
        attendance,
        fenced: true,
        origin,
    }
}

/// Review round 1 (security 2, correctness 2; D13): a turn a chat holds of
/// a session started at the terminal on the allow profile runs under the
/// chat's limits: the repository's allow rule, which its own turn runs
/// under, does not hold, and with nobody to ask the call is refused.
#[test]
fn u11_a_chat_held_turn_of_a_terminal_started_session_gets_none_of_the_repos_allow_rules() {
    let h = Home::new("u11-chat-turn", &one_bash("touch made.txt", "made.txt"));
    repo_allows(&h, "touch made.txt");
    started_here(&h, gruntas_client::direction::hooks::Profile::SafeAllow);
    let made = h.repo().join("made.txt");
    let (_, r) = run(
        &h.host(trusting(&h)),
        prompt("make the file", PermissionMode::Default),
    );
    assert_eq!(r.result, "Done.");
    assert!(
        made.exists(),
        "its own turn: the repository's allow rule holds"
    );
    std::fs::remove_file(&made).unwrap();
    let (lines, r) = run(&h.host(trusting(&h)), fenced("make the file"));
    assert_eq!(r.result, "Done.");
    assert!(
        !made.exists(),
        "a chat's turn: no allow rule of the repository's"
    );
    assert!(
        tool_result_sent(&lines).contains("nobody is here to give it"),
        "{}",
        tool_result_sent(&lines)
    );
}

/// Review round 1 (correctness 1, security m6; D4, D10): a host with no
/// held-session store open (no action installed: sync off, before the
/// announcer's first tick, or a host outside the daemon) still finds a
/// started session by the daemon's record on disk, and holds its turn to
/// its profile: a mode that asks nobody runs as `default`, so with nobody
/// to ask a call no rule allows is refused. Elsewhere that mode runs it.
/// A record that does not read refuses the turn.
#[test]
fn u11_with_no_action_installed_a_started_sessions_turn_still_runs_under_its_profile() {
    use gruntas_client::direction::fake;
    let h = Home::new("u11-no-action", &one_bash("touch made.txt", "made.txt"));
    let made = h.repo().join("made.txt");
    let dir = h.held().dir;
    let held = gruntas_client::direction::HeldSession {
        worktree: h.repo().display().to_string(),
        profile: gruntas_client::direction::hooks::Profile::SafeAllow,
        ..fake::held_session()
    };
    let file = dir.join(gruntas_harness::sync::held_store::FILE);
    std::fs::write(&file, serde_json::to_vec(&vec![held]).unwrap()).unwrap();
    let (lines, r) = run(
        &h.host(trusting(&h)),
        prompt("make the file", PermissionMode::BypassPermissions),
    );
    assert_eq!(r.result, "Done.");
    assert!(
        !made.exists(),
        "held to its profile: asked, and nobody is here"
    );
    assert!(
        tool_result_sent(&lines).contains("nobody is here to give it"),
        "{}",
        tool_result_sent(&lines)
    );
    // Not held: the mode asked runs it.
    std::fs::write(&file, b"[]").unwrap();
    let (_, r) = run(
        &h.host(trusting(&h)),
        prompt("make the file", PermissionMode::BypassPermissions),
    );
    assert_eq!(r.result, "Done.");
    assert!(made.exists(), "elsewhere, the mode asked");
    // A record that does not read: no turn.
    std::fs::write(&file, b"not json").unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let host = h.host(trusting(&h));
    let e = rt
        .block_on(host.execute(
            prompt("make the file", PermissionMode::BypassPermissions),
            tokio::sync::mpsc::channel(4096).0,
        ))
        .unwrap_err();
    assert_eq!(e.code, "held_unread", "{e:?}");
    rt.block_on(host.shutdown());
    // Review round 2 (D4, D13): the daemon's store, opening on it, sets it
    // aside and starts over; while it is aside, no turn either.
    drop(gruntas_harness::sync::held_store::HeldStore::open(&dir));
    assert!(!file.exists(), "set aside");
    let host = h.host(trusting(&h));
    let e = rt
        .block_on(host.execute(
            prompt("make the file", PermissionMode::BypassPermissions),
            tokio::sync::mpsc::channel(4096).0,
        ))
        .unwrap_err();
    assert_eq!(e.code, "held_unread", "{e:?}");
    assert!(
        e.message.contains("held.json.unread."),
        "names the file: {}",
        e.message
    );
    rt.block_on(host.shutdown());
}

/// Review round 1 (security 5): the host holds a turn in a started
/// session's worktree to its profile, as the daemon finds the session (its
/// store open): a mode that asks nobody runs as `default` there, so a call
/// no rule allows is asked, and with nobody to ask refused. The same
/// prompt in a directory no session was started in runs in the mode asked.
#[test]
fn u11_the_host_holds_a_turn_in_a_started_sessions_worktree_to_its_profile() {
    let h = Home::new("u11-host-profile", &one_bash("touch made.txt", "made.txt"));
    let made = h.repo().join("made.txt");
    let (_, r) = run(
        &h.host(trusting(&h)),
        prompt("make the file", PermissionMode::BypassPermissions),
    );
    assert_eq!(r.result, "Done.");
    assert!(made.exists(), "no session started here: the mode asked");
    std::fs::remove_file(&made).unwrap();
    started_here(&h, gruntas_client::direction::hooks::Profile::SafeAllow);
    let (lines, r) = run(
        &h.host(trusting(&h)),
        prompt("make the file", PermissionMode::BypassPermissions),
    );
    assert_eq!(r.result, "Done.");
    assert!(
        !made.exists(),
        "held to its profile: default, and nobody is here to ask"
    );
    let sent = tool_result_sent(&lines);
    assert!(sent.contains("nobody is here to give it"), "{sent}");
}
