//! The status layer's acceptance, slice by slice (the "Status layer" train).
//! SL01 landed the contract (`gruntas_client::status`, the registry calls
//! and the dev registry's stand-ins, tested in gruntas-client's and
//! gruntas-api's `status` tests); each later ticket un-ignores its own tests
//! here, fills in what is `todo!`, and goes green on top of them.

#![cfg(all(feature = "harness", unix))]

use gruntas_client::status::{
    Board, Field, Health, Message, Provenance, Task, TaskMetadata, TaskState, TaskStatus,
};

/// A Task as a daemon would publish it, for the views' fixtures.
fn task(
    id: &str,
    state: TaskState,
    project: &str,
    parent: Option<&str>,
    summary: &str,
    last_activity: &str,
) -> Task {
    let mut t = Task {
        id: id.into(),
        status: TaskStatus {
            state,
            message: Some(Message::text(format!("{id}-m"), summary)),
            timestamp: last_activity.into(),
        },
        history: Vec::new(),
        metadata: TaskMetadata::default(),
    };
    let g = &mut t.metadata.gruntas;
    g.health = Some(Field::harness(if state == TaskState::Canceled {
        Health::NotServing
    } else {
        Health::Serving
    }));
    g.project = Some(Field::harness(project.into()));
    g.parent_session_id = parent.map(|p| Field::harness(p.into()));
    g.last_activity = Some(Field::harness(last_activity.into()));
    t
}

/// Two machines' boards: the laptop runs a parent and its child on one
/// project and a session on another; the server one session, canceled.
fn two_machines() -> Vec<Board> {
    let laptop = Board {
        device: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        published_at: "2026-11-23T12:00:00Z".into(),
        sessions: vec!["p1".into(), "c1".into(), "o1".into()],
        tasks: vec![
            task(
                "p1",
                TaskState::Working,
                "github.com/acme/app",
                None,
                "splitting the train",
                "2026-11-23T11:59:00Z",
            ),
            task(
                "c1",
                TaskState::InputRequired,
                "github.com/acme/app",
                Some("p1"),
                "waiting on a permission",
                "2026-11-23T11:50:00Z",
            ),
            task(
                "o1",
                TaskState::Completed,
                "github.com/acme/site",
                None,
                "shipped",
                "2026-11-23T11:00:00Z",
            ),
        ],
        load_history: Vec::new(),
    };
    let server = Board {
        device: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        published_at: "2026-11-23T11:59:30Z".into(),
        sessions: vec!["s1".into()],
        tasks: vec![task(
            "s1",
            TaskState::Canceled,
            "github.com/acme/app",
            None,
            "fixing CI",
            "2026-11-23T11:30:00Z",
        )],
        load_history: Vec::new(),
    };
    vec![laptop, server]
}

// ---- SL03: report status from agents ----

/// A test's own home and runtime directory, under /tmp so the socket path
/// fits `sun_path`, with a daemon in this process (as KT03's), and
/// `gruntas hook` and `gruntas-mcp` run as a harness runs them: this test
/// process is the harness.
struct Machine(std::path::PathBuf);

impl Machine {
    fn up(name: &str) -> Machine {
        use gruntas_harness::daemon::server;
        let root = std::path::PathBuf::from("/tmp")
            .join(format!("gruntas-sl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "run"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let m = Machine(root);
        let socket = m.socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let daemon = std::thread::spawn(move || {
            let factory: server::Factory = Box::new(|_, _| {
                Err(gruntas_harness::engine::EngineError::new(
                    "no_sessions",
                    "this test runs none",
                ))
            });
            server::run(
                server::Options {
                    socket,
                    idle: None,
                    gruntas_version: "test".into(),
                    ..Default::default()
                },
                factory,
            )
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(m.socket()).is_err() {
            assert!(
                !daemon.is_finished(),
                "the daemon did not start: {:?}",
                daemon.join()
            );
            assert!(
                std::time::Instant::now() < deadline,
                "the daemon never listened"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        m
    }

    fn env(&self) -> impl Fn(&str) -> String + '_ {
        move |k| match k {
            "HOME" => self.0.join("home").display().to_string(),
            "XDG_RUNTIME_DIR" => self.0.join("run").display().to_string(),
            _ => String::new(),
        }
    }

    fn socket(&self) -> std::path::PathBuf {
        gruntas_harness::daemon::socket(&self.env()).unwrap()
    }

    fn command(&self, exe: &str) -> std::process::Command {
        let mut cmd = std::process::Command::new(exe);
        cmd.env_clear()
            .env("GRUNTAS_TEST_POWER", "ac")
            .env("HOME", self.0.join("home"))
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .current_dir(&self.0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        cmd
    }

    /// `gruntas hook claude <event>` with `payload`: what it printed.
    fn hook(&self, event: &str, payload: &serde_json::Value) -> String {
        use std::io::Write;
        let mut child = self
            .command(env!("CARGO_BIN_EXE_gruntas"))
            .args(["hook", "claude", event])
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{event}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// `gruntas-mcp` called with each of `calls` (a tool and its arguments)
    /// after its initialize: each call's result.
    fn mcp(&self, calls: &[(&str, serde_json::Value)]) -> Vec<serde_json::Value> {
        use std::io::Write;
        let mut lines = vec![r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#.to_string()];
        for (n, (name, args)) in calls.iter().enumerate() {
            lines.push(serde_json::json!({ "jsonrpc": "2.0", "id": n + 1, "method": "tools/call", "params": { "name": name, "arguments": args } }).to_string());
        }
        let mut child = self
            .command(env!("CARGO_BIN_EXE_gruntas-mcp"))
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{}\n", lines.join("\n")).as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let answers: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            answers.len(),
            calls.len() + 1,
            "{answers:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        answers[1..].iter().map(|a| a["result"].clone()).collect()
    }

    /// Waits until the daemon has written `id`'s registration, which the
    /// MCP server reads.
    fn registered(&self, id: &str) {
        let dir = gruntas_harness::daemon::dir(&self.env()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while gruntas_harness::daemon::registry::Registry::load(&dir)
            .get(id)
            .is_none()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "{id} never registered"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(event: &str) -> serde_json::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../gruntas-harness/tests/fixtures/hooks/claude")
        .join(format!("{event}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// SL03: `gruntas_report` (state, summary, phase, blocked on, PR, next)
/// updates the calling session's Task with agent provenance, appends to its
/// history and answers the current status; the 11th report drops the
/// oldest (`status::MAX_HISTORY`).
#[test]
fn sl03_a_report_updates_the_task_and_its_history_keeps_ten() {
    use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
    let m = Machine::up("sl03-report");
    let reg = Registration {
        session_id: "mine".into(),
        harness: PluginHarness::Claude,
        harness_pid: Some(std::process::id()),
        config_home: None,
        cwd: Some("/r".into()),
        repository: None,
        transcript_path: None,
        attendance: None,
    };
    gruntas_harness::hook::send(&m.socket(), "/r", "test", Activity::Register(reg)).unwrap();
    m.registered("mine");
    let mut calls = vec![(
        "gruntas_report",
        serde_json::json!({ "state": "working", "summary": "report 1", "phase": "build", "blocked_on": "nothing", "pr": "https://github.com/o/r/pull/1", "next": "tests" }),
    )];
    for n in 2..=10 {
        calls.push((
            "gruntas_report",
            serde_json::json!({ "summary": format!("report {n}") }),
        ));
    }
    calls.push(("gruntas_report", serde_json::json!({ "state": "input-required", "summary": "report 11", "blocked_on": "your review" })));
    calls.push((
        "gruntas_report",
        serde_json::json!({ "state": "stalled", "summary": "x" }),
    ));
    calls.push(("gruntas_report", serde_json::json!({ "state": "working" })));
    calls.push((
        "gruntas_report",
        serde_json::json!({ "summary": "x", "pr": "javascript:alert(1)" }),
    ));
    let results = m.mcp(&calls);
    for r in &results[..11] {
        assert_eq!(r["isError"], false, "{r}");
    }
    let first: Task =
        serde_json::from_value(results[0]["structuredContent"]["task"].clone()).unwrap();
    assert_eq!(
        (first.id.as_str(), first.status.state, first.history.len()),
        ("mine", TaskState::Working, 1)
    );
    assert_eq!(
        first.metadata.gruntas.phase,
        Some(Field::agent("build".to_string()))
    );
    let report = &first.history[0].metadata.as_ref().unwrap().report;
    assert_eq!(
        (
            report.blocked_on.as_deref(),
            report.pr.as_deref(),
            report.next.as_deref()
        ),
        (
            Some("nothing"),
            Some("https://github.com/o/r/pull/1"),
            Some("tests")
        )
    );

    let last = &results[10];
    let task: Task = serde_json::from_value(last["structuredContent"]["task"].clone()).unwrap();
    assert_eq!(
        task.status.state,
        TaskState::InputRequired,
        "the last report's state"
    );
    assert_eq!(task.status.message.as_ref().unwrap().summary(), "report 11");
    assert_eq!(
        task.metadata.gruntas.state_source,
        Some(gruntas_client::status::Provenance::Agent)
    );
    assert_eq!(
        task.metadata.gruntas.phase,
        Some(Field::agent("build".to_string())),
        "a field a report leaves out stays"
    );
    assert_eq!(task.history.len(), gruntas_client::status::MAX_HISTORY);
    let summaries: Vec<String> = task.history.iter().map(Message::summary).collect();
    assert_eq!(
        summaries.first().map(String::as_str),
        Some("report 2"),
        "the 11th dropped the oldest: {summaries:?}"
    );
    assert_eq!(summaries.last().map(String::as_str), Some("report 11"));
    let text = last["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("input-required — report 11"), "{text}");
    // Neither a state A2A does not have, a missing summary nor a link that
    // is not a web one is taken.
    for r in &results[11..] {
        assert_eq!(r["isError"], true, "{r}");
    }

    // More sessions in this one process: which is reporting cannot be
    // told, so none is guessed.
    for id in ["x1", "x2"] {
        let reg = Registration {
            session_id: id.into(),
            harness: PluginHarness::Codex,
            harness_pid: Some(std::process::id()),
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: None,
        };
        gruntas_harness::hook::send(&m.socket(), "/r", "test", Activity::Register(reg)).unwrap();
    }
    m.registered("x2");
    let r = &m.mcp(&[("gruntas_report", serde_json::json!({ "summary": "which?" }))])[0];
    assert_eq!(
        (&r["isError"], &r["structuredContent"]["error"]),
        (
            &serde_json::json!(true),
            &serde_json::json!("ambiguous_session")
        ),
        "{r}"
    );
}

/// SL03: `Stop` after tool calls with no report since yields a one-line
/// reminder to report; after a report, or with no tool calls, nothing.
#[test]
fn sl03_stop_reminds_only_after_unreported_work() {
    let m = Machine::up("sl03-stop");
    let session = fixture("Stop")["session_id"].as_str().unwrap().to_string();
    assert_eq!(m.hook("SessionStart", &fixture("SessionStart")), "");
    m.registered(&session);
    assert_eq!(m.hook("Stop", &fixture("Stop")), "", "no tool calls yet");
    assert_eq!(m.hook("PostToolUse", &fixture("PostToolUse")), "");
    let reminder = m.hook("Stop", &fixture("Stop"));
    let answer: serde_json::Value =
        serde_json::from_str(reminder.trim()).unwrap_or_else(|e| panic!("{e}: {reminder:?}"));
    assert_eq!(answer["decision"], "block", "{answer}");
    let reason = answer["reason"].as_str().unwrap();
    assert!(
        reason.contains("gruntas_report") && !reason.contains('\n'),
        "one line: {reason}"
    );
    assert_eq!(
        m.hook("Stop", &fixture("Stop")),
        "",
        "reminded once, not every turn"
    );

    // Work, then a report: nothing to remind of, the report's own call
    // included.
    let mut failed = fixture("PostToolUse");
    failed["hook_event_name"] = "PostToolUseFailure".into();
    assert_eq!(m.hook("PostToolUseFailure", &failed), "");
    let reported = m.mcp(&[(
        "gruntas_report",
        serde_json::json!({ "state": "working", "summary": "halfway" }),
    )]);
    assert_eq!(reported[0]["isError"], false, "{}", reported[0]);
    assert_eq!(
        reported[0]["structuredContent"]["task"]["id"],
        session.as_str()
    );
    let mut own = fixture("PostToolUse");
    own["tool_name"] = "mcp__plugin_gruntas_gruntas__gruntas_report".into();
    assert_eq!(m.hook("PostToolUse", &own), "");
    assert_eq!(m.hook("Stop", &fixture("Stop")), "", "after a report, none");

    // A harness already carrying on from a Stop answer is never held twice.
    assert_eq!(m.hook("PostToolUse", &fixture("PostToolUse")), "");
    let mut active = fixture("Stop");
    active["stop_hook_active"] = true.into();
    assert_eq!(m.hook("Stop", &active), "");
}

// ---- SL04: observe states and git context from the harness ----

/// The most a hook may take, as the harness sees it.
const HOOK_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

/// A test's own home and runtime directory, under /tmp so the daemon's
/// socket path fits `sun_path`; the daemon a hook started is stopped as it
/// goes.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::path::PathBuf::from("/tmp")
            .join(format!("gruntas-sl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "run"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        Scratch(root)
    }

    fn env(&self) -> impl Fn(&str) -> String + '_ {
        move |k| match k {
            "HOME" => self.0.join("home").display().to_string(),
            "XDG_RUNTIME_DIR" => self.0.join("run").display().to_string(),
            _ => String::new(),
        }
    }

    fn command(&self, program: &std::path::Path) -> std::process::Command {
        let mut c = std::process::Command::new(program);
        c.env_clear()
            .env("GRUNTAS_TEST_POWER", "ac")
            .env("HOME", self.0.join("home"))
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        c
    }

    /// Runs `gruntas hook claude <event>` with `payload` on stdin, as the
    /// harness does: exit 0, nothing on stdout, inside the limit.
    fn hook(&self, event: &str, payload: &serde_json::Value) {
        use std::io::Write;
        use std::process::Stdio;
        let at = std::time::Instant::now();
        let mut child = self
            .command(std::path::Path::new(env!("CARGO_BIN_EXE_gruntas")))
            .args(["hook", "claude", event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let took = at.elapsed();
        assert!(
            out.status.success() && out.stdout.is_empty() && took < HOOK_LIMIT,
            "{event}: {out:?} in {took:?}"
        );
    }

    /// The session's Task once `want` holds of it, as the daemon writes it.
    fn task_once(&self, id: &str, what: &str, want: impl Fn(&Task) -> bool) -> Task {
        let dir = gruntas_harness::daemon::dir(&self.env()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let t = gruntas_harness::daemon::tasks::Tasks::load(&dir)
                .get(id)
                .cloned();
            if let Some(t) = t.as_ref().filter(|t| want(t)) {
                return t.clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never {what}: {t:#?}\n{}",
                std::fs::read_to_string(dir.join("hook.log")).unwrap_or_default()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        use std::process::Stdio;
        if gruntas_harness::daemon::socket(&self.env()).is_ok_and(|s| s.exists()) {
            let _ = self
                .command(std::path::Path::new(env!("CARGO_BIN_EXE_gruntas")))
                .args(["host", "stop", "--force"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hook_payload(event: &str, session: &str, cwd: &std::path::Path) -> serde_json::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../gruntas-harness/tests/fixtures/hooks/claude")
        .join(format!("{event}.json"));
    let mut p: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    p["session_id"] = session.into();
    p["cwd"] = cwd.display().to_string().into();
    p
}

fn state_of(t: &Task) -> (TaskState, Option<Provenance>) {
    (t.status.state, t.metadata.gruntas.state_source)
}

/// SL04: `PermissionRequest` makes the session input-required (harness
/// provenance); `PostToolUse`, `PermissionDenied` or the next activity
/// clears it to the agent's last state; `SessionEnd` with no terminal
/// report makes it completed. Before any report the agent's last state is
/// working as the harness sees it; after one, what it reported.
#[test]
fn sl04_hook_events_set_and_clear_observed_states() {
    let s = Scratch::new("sl04-states");
    let id = "5b0e6a52-0000-4000-8000-000000000001";
    let cwd = s.0.clone();
    s.hook("SessionStart", &hook_payload("SessionStart", id, &cwd));
    let t = s.task_once(id, "registered", |t| t.metadata.gruntas.health.is_some());
    assert_eq!(
        state_of(&t),
        (TaskState::Working, Some(Provenance::Harness))
    );
    assert_eq!(
        t.metadata.gruntas.health,
        Some(Field::harness(Health::Serving))
    );
    assert_eq!(
        t.metadata.gruntas.harness,
        Some(Field::harness("claude".into()))
    );
    // Cleared with nothing reported: working, as the harness sees it.
    s.hook(
        "PermissionRequest",
        &hook_payload("PermissionRequest", id, &cwd),
    );
    s.task_once(id, "input-required", |t| {
        t.status.state == TaskState::InputRequired
    });
    s.hook("PostToolUse", &hook_payload("PostToolUse", id, &cwd));
    let t = s.task_once(id, "cleared", |t| {
        t.status.state != TaskState::InputRequired
    });
    assert_eq!(
        state_of(&t),
        (TaskState::Working, Some(Provenance::Harness))
    );
    // The agent reports working, as gruntas_report sends it (SL03).
    let socket = gruntas_harness::daemon::socket(&s.env()).unwrap();
    let report = gruntas_harness::protocol::Activity::Report {
        session_id: id.into(),
        summary: "on it".into(),
        report: gruntas_client::status::Report {
            state: Some(TaskState::Working),
            ..Default::default()
        },
    };
    gruntas_harness::hook::send(&socket, &cwd.display().to_string(), "test", report).unwrap();
    s.task_once(id, "reported", |t| {
        t.metadata.gruntas.state_source == Some(Provenance::Agent)
    });
    for clearing in ["PostToolUse", "PermissionDenied", "PreToolUse"] {
        s.hook(
            "PermissionRequest",
            &hook_payload("PermissionRequest", id, &cwd),
        );
        let t = s.task_once(id, "input-required", |t| {
            t.status.state == TaskState::InputRequired
        });
        assert_eq!(
            state_of(&t),
            (TaskState::InputRequired, Some(Provenance::Harness))
        );
        assert!(
            t.metadata
                .gruntas
                .last_activity
                .as_ref()
                .is_some_and(|a| a.source == Provenance::Harness)
        );
        s.hook(clearing, &hook_payload(clearing, id, &cwd));
        let t = s.task_once(id, &format!("cleared by {clearing}"), |t| {
            t.status.state != TaskState::InputRequired
        });
        assert_eq!(
            state_of(&t),
            (TaskState::Working, Some(Provenance::Agent)),
            "back to the agent's last state after {clearing}"
        );
    }
    s.hook("SessionEnd", &hook_payload("SessionEnd", id, &cwd));
    let t = s.task_once(id, "completed", |t| t.status.state == TaskState::Completed);
    assert_eq!(
        state_of(&t),
        (TaskState::Completed, Some(Provenance::Harness))
    );
    assert_eq!(
        t.metadata.gruntas.health,
        Some(Field::harness(Health::NotServing))
    );
}

/// SL04: a harness process gone without `SessionEnd` makes its session
/// canceled and NOT_SERVING; branch, HEAD, worktree and dirty come from the
/// daemon's own git run, and the hooks stay within their 2 s limit.
#[test]
fn sl04_a_vanished_harness_is_canceled_and_not_serving_and_git_context_is_the_daemons() {
    use std::process::{Command, Stdio};
    let s = Scratch::new("sl04-vanished");
    let repo = s.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "sl04-branch"]);
    git(&["remote", "add", "origin", "git@github.com:acme/app.git"]);
    std::fs::write(repo.join("a"), "a").unwrap();
    git(&["add", "a"]);
    git(&["commit", "-q", "-m", "a"]);
    let head = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.join("b"), "untracked").unwrap();

    // The harness: a process that is not a shell (perl, on every unix CI
    // runs on), so the hook it runs names it, and that outlives the hook
    // until killed. It times the hook as a harness would, to its exit.
    let id = "5b0e6a52-0000-4000-8000-000000000002";
    let payload = s.0.join("start.json");
    std::fs::write(
        &payload,
        hook_payload("SessionStart", id, &repo).to_string(),
    )
    .unwrap();
    let took_file = s.0.join("took");
    let script = r#"open(STDIN, "<", $ARGV[1]) or die; my $t = time; system($ARGV[0], "hook", "claude", "SessionStart"); open(my $f, ">", "$ARGV[2].tmp") or die; printf $f "%d", (time - $t) * 1000; close $f; rename("$ARGV[2].tmp", $ARGV[2]); sleep 60"#;
    let mut child = s
        .command(std::path::Path::new("perl"))
        .args([
            "-MTime::HiRes=time",
            "-e",
            script,
            env!("CARGO_BIN_EXE_gruntas"),
        ])
        .arg(&payload)
        .arg(&took_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let t = s.task_once(id, "with its git context", |t| {
        t.metadata.gruntas.head.is_some()
    });
    let g = &t.metadata.gruntas;
    assert_eq!(g.branch, Some(Field::harness("sl04-branch".into())));
    assert_eq!(g.head, Some(Field::harness(head)));
    assert_eq!(
        g.worktree,
        Some(Field::harness(
            repo.canonicalize().unwrap().display().to_string()
        ))
    );
    assert_eq!(g.dirty, Some(Field::harness(true)));
    assert_eq!(
        g.project,
        Some(Field::harness("github.com/acme/app".into()))
    );
    assert_eq!(g.health, Some(Field::harness(Health::Serving)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let took: u64 = loop {
        match std::fs::read_to_string(&took_file) {
            Ok(t) => break t.trim().parse().unwrap(),
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(e) => panic!("the harness never timed its hook: {e}"),
        }
    };
    assert!(
        took < HOOK_LIMIT.as_millis() as u64,
        "SessionStart took {took} ms"
    );

    // A clean tree reads clean at the next read after activity.
    std::fs::remove_file(repo.join("b")).unwrap();
    s.hook("PostToolUse", &hook_payload("PostToolUse", id, &repo));
    s.task_once(id, "clean", |t| {
        t.metadata.gruntas.dirty == Some(Field::harness(false))
    });

    child.kill().unwrap();
    child.wait().unwrap();
    let t = s.task_once(id, "canceled", |t| t.status.state == TaskState::Canceled);
    assert_eq!(
        state_of(&t),
        (TaskState::Canceled, Some(Provenance::Harness))
    );
    assert_eq!(
        t.metadata.gruntas.health,
        Some(Field::harness(Health::NotServing))
    );
}

// ---- SL05: publish and read sealed status boards ----

#[path = "common/device_list.rs"]
mod device_list;

const TOKEN: &str = "krowk_sk_status_layer_00000000000000000";

/// One person's devices on the stand-in registry: each a home of its own,
/// on the person's device list with its own key, as `sync init` and `sync
/// join` leave a machine.
struct Person {
    /// In every path it makes: the tests run side by side in one process.
    name: String,
    root: std::path::PathBuf,
    api: String,
    people: device_list::People,
    account: gruntas_client::e2e::AccountKey,
    homes: Vec<Home>,
    _registry: gruntas_devregistry::Running,
}

/// A machine: its home, its runtime directory (short, for the socket), its
/// environment, and its `gruntas host serve` once started.
struct Home {
    home: std::path::PathBuf,
    run: std::path::PathBuf,
    env: Vec<(String, String)>,
    serve: Option<std::process::Child>,
}

impl Person {
    fn new(name: &str) -> Person {
        let root = std::env::temp_dir().join(format!("gruntas-sl05-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let registry = gruntas_devregistry::start(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            Default::default(),
        )
        .unwrap();
        Person {
            name: name.into(),
            root,
            api: format!("{}/v1", registry.url()),
            people: Default::default(),
            account: gruntas_client::e2e::AccountKey::generate(),
            homes: Vec::new(),
            _registry: registry,
        }
    }

    /// Machine `name` added to the person's list: its index.
    fn machine(&mut self, name: &str) -> usize {
        let home = self.root.join(name);
        std::fs::create_dir_all(home.join(".gruntas")).unwrap();
        std::fs::write(home.join(".gruntas/config.json"), "{}").unwrap();
        let run = std::path::PathBuf::from(format!(
            "/tmp/gruntas-sl05-{}-{name}-{}",
            self.name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&run);
        std::fs::create_dir_all(&run).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ks = gruntas_client::keystore::Keystore::new(&home.join(".gruntas"));
        ks.recover(gruntas_client::e2e::AccountKey::from_bytes(
            *self.account.as_bytes(),
        ))
        .unwrap();
        self.people.enlist(&ks, name);
        self.people.publish(&self.api, TOKEN);
        let env = vec![
            ("HOME".into(), home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), run.display().to_string()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            ("GRUNTAS_HOST_IDLE".into(), "0".into()),
            ("GRUNTAS_TEST_POWER".into(), "ac".into()),
            ("GRUNTAS_API_URL".into(), self.api.clone()),
            ("GRUNTAS_TOKEN".into(), device_list::key(TOKEN, name)),
            ("GRUNTAS_RELAY_URL".into(), "ws://127.0.0.1:9".into()),
            (
                "GRUNTAS_TAILSCALE_SOCKET".into(),
                run.join("no-tailscaled.sock").display().to_string(),
            ),
        ];
        self.homes.push(Home {
            home,
            run,
            env,
            serve: None,
        });
        self.homes.len() - 1
    }

    /// The registry as machine `i`.
    fn client(&self, i: usize) -> gruntas_api::Client {
        self.people.client(&self.api, TOKEN, i)
    }

    fn device(&self, i: usize) -> String {
        self.people.chain().devices()[i].id().to_string()
    }

    /// Every board machine `i` reads, by device.
    fn read(&self, i: usize) -> Vec<gruntas_harness::sync::boards::Read> {
        let keys = gruntas_client::user_key::UserKeys::new(self.people.user().clone(), []).unwrap();
        gruntas_harness::sync::boards::read(&self.client(i), &keys, self.people.chain()).unwrap()
    }

    /// What the stand-in holds of boards and counts.
    fn held(&self) -> serde_json::Value {
        let url = format!("{}/_status_layer", self.api.trim_end_matches("/v1"));
        serde_json::from_str(
            &ureq::get(&url)
                .call()
                .unwrap()
                .body_mut()
                .read_to_string()
                .unwrap(),
        )
        .unwrap()
    }

    /// Machine `i`'s board as machine `reader` opens it, once `want` holds.
    fn board_of(&self, reader: usize, i: usize, want: impl Fn(&Board) -> bool) -> Board {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let read = self.read(reader);
            if let Some(Ok(b)) = read
                .iter()
                .find(|r| r.device == self.device(i))
                .map(|r| r.board.clone())
                && want(&b)
            {
                return b;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "machine {reader} never read machine {i}'s board as wanted: {read:?}\n{}",
                self.homes[i].logs()
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

impl Home {
    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.home);
        c
    }

    /// What its daemon wrote, for a failure's message.
    fn logs(&self) -> String {
        let mut out = String::new();
        for f in walk(&self.run)
            .into_iter()
            .chain([self.home.join(".gruntas/host.log")])
        {
            if f.extension().is_some_and(|e| e == "log" || e == "json") {
                out += &format!(
                    "{}:\n{}\n",
                    f.display(),
                    std::fs::read_to_string(&f).unwrap_or_default()
                );
            }
        }
        out
    }

    /// Its host daemon kept up, announcing it and publishing its board.
    fn serve(&mut self) {
        let log = std::fs::File::create(self.run.join("serve.log")).unwrap();
        let c = self
            .command(&["host", "serve"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.serve = Some(c);
    }

    /// A Claude Code session registered through the plugin's hook, this
    /// test its harness process.
    fn register(&self, session: &str) {
        let mut payload: serde_json::Value = serde_json::from_slice(
            &std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../gruntas-harness/tests/fixtures/hooks/claude/SessionStart.json"),
            )
            .unwrap(),
        )
        .unwrap();
        payload["session_id"] = session.into();
        payload["cwd"] = self.home.display().to_string().into();
        let mut child = self
            .command(&["hook", "claude", "SessionStart"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self
            .command(&["host", "stop", "--force"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if let Some(mut c) = self.serve.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        self.homes.clear();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Every file under `dir`.
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .flat_map(|e| {
            if e.path().is_dir() {
                walk(&e.path())
            } else {
                vec![e.path()]
            }
        })
        .collect()
}

/// When the stand-in last took machine `device`'s board, if it has one.
fn board_updated_at(held: &serde_json::Value, device: &str) -> Option<String> {
    held["status_boards"]
        .as_array()?
        .iter()
        .find(|b| b["device"] == device)
        .and_then(|b| b["updated_at"].as_str())
        .map(String::from)
}

/// SL05: two devices on the dev registry each read the other's board
/// (listed through presences, fetched and opened per device); a burst of
/// changes publishes at most once per 5 s; "quiet for" is computed from
/// the board's publish time and its receipt, never across clocks.
#[test]
fn sl05_two_devices_read_each_others_boards_and_publishes_coalesce() {
    let mut p = Person::new("two");
    let (a, b) = (p.machine("a"), p.machine("b"));
    p.homes[a].serve();
    p.homes[b].serve();
    // Both daemons up and publishing before any session registers, so no
    // hook starts a daemon of its own.
    p.board_of(b, a, |_| true);
    p.board_of(a, b, |_| true);
    p.homes[a].register("a-session-0");
    p.homes[b].register("b-session-0");
    let on_a = p.board_of(b, a, |x| x.sessions == ["a-session-0"]);
    let on_b = p.board_of(a, b, |x| x.sessions == ["b-session-0"]);
    for (board, device) in [(&on_a, p.device(a)), (&on_b, p.device(b))] {
        let t = &board.tasks[0];
        assert_eq!(
            (t.status.state, board.device.as_str()),
            (TaskState::Working, device.as_str())
        );
        assert_eq!(
            t.metadata
                .gruntas
                .machine
                .as_ref()
                .map(|m| m.value.as_str()),
            Some(device.as_str())
        );
        let quiet = gruntas_client::status::quiet_for(
            board,
            t,
            jiff::Timestamp::now(),
            jiff::Timestamp::now(),
        )
        .expect("a last activity");
        assert!(quiet < jiff::SignedDuration::from_secs(60), "{quiet:?}");
    }

    // A burst: twenty sessions registered as fast as the hook goes, the
    // stand-in's record watched meanwhile and for 12 s after.
    let device = p.device(a);
    let mut seen: Vec<String> = board_updated_at(&p.held(), &device).into_iter().collect();
    let watch = |seen: &mut Vec<String>| {
        if let Some(at) = board_updated_at(&p.held(), &device)
            && seen.last() != Some(&at)
        {
            seen.push(at);
        }
    };
    for i in 1..=20 {
        p.homes[a].register(&format!("a-session-{i}"));
        watch(&mut seen);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
    while std::time::Instant::now() < until {
        watch(&mut seen);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let times: Vec<jiff::Timestamp> = seen.iter().map(|s| s.parse().unwrap()).collect();
    assert!(times.len() >= 2, "the burst was published: {seen:?}");
    for w in times.windows(2) {
        // The registry's arrival times: slack for a put held up in flight.
        assert!(
            w[1].duration_since(w[0]) >= jiff::SignedDuration::from_secs(4),
            "two publishes within 5 s: {seen:?}"
        );
    }
    let after = p.board_of(b, a, |x| x.sessions.len() == 21);
    assert_eq!(
        after.tasks.len(),
        21,
        "every session of the burst is on the board"
    );
}

/// SL05: each publish sends the counts under the device's random
/// statistics id, and the registry holds nothing else of the board.
#[test]
fn sl05_the_counts_carry_only_the_allowed_fields() {
    let mut p = Person::new("counts");
    let a = p.machine("a");
    p.machine("b");
    p.homes[a].serve();
    p.board_of(1, a, |_| true);
    p.homes[a].register("counted-1");
    p.homes[a].register("counted-2");
    p.board_of(1, a, |x| x.sessions.len() == 2);
    let id = std::fs::read_to_string(
        p.homes[a]
            .home
            .join(".gruntas")
            .join(gruntas_harness::sync::boards::STATISTICS_ID_FILE),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let row = loop {
        let held = p.held();
        let row = held["statistics"]
            .as_array()
            .and_then(|s| s.iter().find(|r| r["id"] == id.as_str()).cloned());
        if let Some(r) = row.filter(|r| r["states"]["TASK_STATE_WORKING"] == 2) {
            break r;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no counts of two working sessions under {id}: {held}"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let mut keys: Vec<&str> = row
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["health", "health_counts", "id", "states", "updated_at"],
        "{row}"
    );
    assert_eq!(
        (row["health"].as_str(), &row["health_counts"]),
        (Some("SERVING"), &serde_json::json!({"SERVING": 2})),
        "{row}"
    );
    assert_eq!(
        row["states"],
        serde_json::json!({"TASK_STATE_WORKING": 2}),
        "{row}"
    );
    assert!(
        gruntas_client::status::is_statistics_id(&id) && id != p.device(a),
        "a random id, not the device's"
    );
    let held = p.held();
    let board = held["status_boards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["device"] == p.device(a).as_str())
        .unwrap();
    let mut keys: Vec<&str> = board
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["device", "sealed", "updated_at"],
        "only the sealed bytes of the board"
    );
    let sealed = String::from_utf8_lossy(
        &gruntas_client::e2e::unhex(board["sealed"].as_str().unwrap()).unwrap(),
    )
    .into_owned();
    assert!(!sealed.contains("counted-1"), "the board is sealed");
}

/// SL05 (D8): a board over budget, published through the same path the
/// daemon takes, is trimmed in order (old finished Tasks, then history
/// beyond three reports, then summaries) and still opens on another device.
#[test]
fn sl05_an_over_budget_board_is_trimmed_in_order_and_read_elsewhere() {
    use gruntas_client::status::{
        MAX_HISTORY, MAX_SEALED, MessageMetadata, Report, SHORT_SUMMARY, TRIMMED_HISTORY,
    };
    let mut p = Person::new("budget");
    let (a, b) = (p.machine("a"), p.machine("b"));
    let device = gruntas_client::e2e::DeviceId::parse(&p.device(a)).unwrap();
    let keys = gruntas_client::user_key::UserKeys::new(p.people.user().clone(), []).unwrap();
    let announcer = gruntas_harness::sync::announce::Announcer {
        api: std::sync::Arc::new(p.client(a)),
        keys,
        chain: p.people.chain().clone(),
        device,
    };
    p.client(a).put_presence(b"a", 30).unwrap();
    let long = "x".repeat(2000);
    let report = |i: usize| {
        let mut m = Message::text(format!("r{i}"), long.clone());
        m.metadata = Some(MessageMetadata {
            report: Report {
                timestamp: "2026-11-23T11:59:00Z".into(),
                ..Default::default()
            },
        });
        m
    };
    let mut tasks: Vec<Task> = (0..30)
        .map(|i| {
            task(
                &format!("old-{i}"),
                TaskState::Completed,
                "github.com/acme/app",
                None,
                &long,
                "2026-11-23T09:00:00Z",
            )
        })
        .collect();
    tasks.extend((0..40).map(|i| {
        let mut t = task(
            &format!("live-{i}"),
            TaskState::Working,
            "github.com/acme/app",
            None,
            &long,
            "2026-11-23T11:59:00Z",
        );
        t.history = (0..MAX_HISTORY).map(report).collect();
        t
    }));
    let board = Board {
        device: p.device(a),
        published_at: "2026-11-23T12:00:00Z".into(),
        sessions: tasks.iter().map(|t| t.id.clone()).collect(),
        tasks,
        load_history: Vec::new(),
    };
    assert!(board.sealed_len() > MAX_SEALED);
    gruntas_harness::sync::boards::publish(
        &board,
        &announcer,
        &gruntas_client::status::statistics_id(),
    )
    .unwrap();
    let read = p.board_of(b, a, |_| true);
    assert!(
        read.tasks.iter().all(|t| t.id.starts_with("live-")) && read.tasks.len() == 40,
        "old finished Tasks went first"
    );
    assert!(
        read.tasks
            .iter()
            .all(|t| t.history.len() == TRIMMED_HISTORY),
        "then history beyond three reports"
    );
    assert!(
        read.tasks
            .iter()
            .all(|t| t.status.message.as_ref().unwrap().summary().chars().count() == SHORT_SUMMARY),
        "then summaries"
    );
    assert_eq!(read.sessions.len(), 70, "every session still listed");
}

// ---- SL06: show status and ping machines and sessions ----

/// Machine `i`'s presence put for `ttl` seconds and `board`, about it,
/// published as its daemon would (`boards::publish`).
fn put_board(p: &Person, i: usize, mut board: Board, ttl: u64) {
    board.device = p.device(i);
    let device = gruntas_client::e2e::DeviceId::parse(&board.device).unwrap();
    let keys = gruntas_client::user_key::UserKeys::new(p.people.user().clone(), []).unwrap();
    let announcer = gruntas_harness::sync::announce::Announcer {
        api: std::sync::Arc::new(p.client(i)),
        keys,
        chain: p.people.chain().clone(),
        device,
    };
    p.client(i).put_presence(b"presence", ttl).unwrap();
    gruntas_harness::sync::boards::publish(
        &board,
        &announcer,
        &gruntas_client::status::statistics_id(),
    )
    .unwrap();
}

/// `gruntas <args>` on machine `i`: its exit code, stdout and stderr.
fn run(p: &Person, i: usize, args: &[&str]) -> (i32, String, String) {
    let o = p.homes[i]
        .command(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// SL06, SL08: `gruntas status` (D10's tree; `gruntas agents`, its name
/// for a release, still answers the same) is the tree by project, machine
/// and parent session, each with state, health, quiet for and summary;
/// `gruntas status github.com/acme/site` only that project; `--json` the
/// same tree.
#[test]
fn sl06_status_shows_the_tree_across_machines() {
    let mut p = Person::new("tree");
    let (laptop, server, desk) = (p.machine("laptop"), p.machine("server"), p.machine("desk"));
    let mut boards = two_machines().into_iter();
    put_board(&p, laptop, boards.next().unwrap(), 60);
    put_board(&p, server, boards.next().unwrap(), 60);

    let (code, out, err) = run(&p, desk, &["status", "--format", "human"]);
    assert_eq!(code, 0, "{out}{err}");
    // The board (W1-05): p1 raised to Needs you by its child c1, o1
    // completed and Ready, s1 canceled and Quiet; desk's own daemon is not
    // running, said under it.
    let want = "\
3 sessions · 2 machines
! the gruntas daemon is not running here, so this machine's agents can't
  be read. Start it with gruntas server start

Needs you 1
  ? 1m    app         waiting on a permission

Ready 1
  ✓ 1h    site        \"github.com/acme/site\" · shipped

Quiet 1

→ Show every row:
    gruntas status --detail
laptop needs updating to show here live
server needs updating to show here live
";
    assert_eq!(out, want, "{err}");
    let (code, alias, _) = run(&p, desk, &["agents", "--format", "human"]);
    assert_eq!(
        (code, alias.as_str()),
        (0, want),
        "`agents`, the tree's name for a release, still answers"
    );

    let (code, out, _) = run(
        &p,
        desk,
        &["status", "github.com/acme/site", "--format", "human"],
    );
    // Machines with only a board (no `state` capability) are said to need
    // updating (central state D22).
    let site = "\
1 session · 2 machines · showing site (github.com/acme/site)
gruntas status --all for every project
! the gruntas daemon is not running here, so this machine's agents can't
  be read. Start it with gruntas server start

Ready 1
  ✓ 1h    site        \"github.com/acme/site\" · shipped
laptop needs updating to show here live
server needs updating to show here live
";
    assert_eq!((code, out.as_str()), (0, site));
    let (_, out, _) = run(
        &p,
        desk,
        &[
            "status",
            "https://github.com/acme/site.git",
            "--format",
            "human",
        ],
    );
    assert_eq!(out, site, "a project named as a remote is normalised");

    let (code, out, err) = run(&p, desk, &["status", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let projects = &v["data"]["projects"];
    assert_eq!(projects.as_array().unwrap().len(), 2, "{v}");
    let app = &projects[0];
    assert_eq!(app["project"], "github.com/acme/app");
    let (on_laptop, on_server) = (&app["machines"][0], &app["machines"][1]);
    assert_eq!(
        (
            on_laptop["name"].as_str(),
            on_laptop["device"].as_str(),
            on_laptop["health"].as_str()
        ),
        (
            Some("laptop"),
            Some(p.device(laptop).as_str()),
            Some("SERVING")
        )
    );
    assert_eq!(on_laptop["publishedAt"], "2026-11-23T12:00:00Z");
    let p1 = &on_laptop["sessions"][0];
    assert_eq!(
        (
            p1["id"].as_str(),
            p1["state"].as_str(),
            p1["health"].as_str(),
            p1["summary"].as_str()
        ),
        (
            Some("p1"),
            Some("TASK_STATE_WORKING"),
            Some("SERVING"),
            Some("splitting the train")
        )
    );
    assert!(
        (60..65).contains(&p1["quietForSeconds"].as_i64().unwrap()),
        "from the board's publish time and its receipt: {p1}"
    );
    assert_eq!(p1["lastActivity"], "2026-11-23T11:59:00Z");
    let c1 = &p1["children"][0];
    assert_eq!(
        (
            c1["id"].as_str(),
            c1["state"].as_str(),
            c1["children"].as_array().map(Vec::len)
        ),
        (Some("c1"), Some("TASK_STATE_INPUT_REQUIRED"), Some(0))
    );
    let s1 = &on_server["sessions"][0];
    assert_eq!(
        (
            on_server["name"].as_str(),
            s1["id"].as_str(),
            s1["state"].as_str(),
            s1["health"].as_str()
        ),
        (
            Some("server"),
            Some("s1"),
            Some("TASK_STATE_CANCELED"),
            Some("NOT_SERVING")
        )
    );
    assert_eq!(projects[1]["machines"][0]["sessions"][0]["id"], "o1");
    assert_eq!(v["data"]["unopened"], serde_json::json!([]));
    assert_eq!(
        (
            on_laptop["live"].as_bool(),
            on_laptop["needsUpdate"].as_bool()
        ),
        (Some(false), Some(true)),
        "read through its board"
    );
}

/// R-ONB2-5 (D15): the board says `not running · on X, run: gruntas` only
/// of a machine that isn't seen. One whose presence says it is asleep has
/// no board and no line (`gruntas machines` says it is asleep); one with
/// nothing at all gets the line.
#[test]
fn r_onb2_5_the_board_calls_no_asleep_machine_silent() {
    let mut p = Person::new("asleep");
    let (desk, mac, _box) = (p.machine("desk"), p.machine("mac"), p.machine("box"));
    let device = gruntas_client::e2e::DeviceId::parse(&p.device(mac)).unwrap();
    let a = gruntas_client::presence::Announcement {
        device: device.to_string(),
        name: "mac".into(),
        asleep: true,
        ..Default::default()
    };
    let keys = gruntas_client::user_key::UserKeys::new(p.people.user().clone(), []).unwrap();
    let sealed =
        gruntas_client::presence::seal(&a, &keys, p.people.chain().generation(), &device).unwrap();
    p.client(mac).put_presence(&sealed, 120).unwrap();

    let (code, out, err) = run(&p, desk, &["status", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let attention: Vec<&str> = v["data"]["attention"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l.as_str())
        .collect();
    assert!(
        !attention.iter().any(|l| l.contains("not running · on mac")),
        "asleep, and it said so: {attention:?}"
    );
    assert!(
        attention.contains(&"box  not running · on box, run: gruntas"),
        "nothing of box's is seen: {attention:?}"
    );
}

/// CS03 (central state D3, D8, D22): two `host serve` daemons on one
/// stand-in each publish their sessions as store records with a head, and
/// `gruntas status` on either shows both machines' sessions read from the
/// store, live, with nothing said to need updating; once one stops, the
/// other shows its session as last known, never working.
#[test]
fn cs03_two_daemons_show_each_others_sessions_from_the_store() {
    let mut p = Person::new("store");
    let (a, b) = (p.machine("a"), p.machine("b"));
    p.homes[a].serve();
    p.homes[b].serve();
    p.board_of(b, a, |_| true);
    p.board_of(a, b, |_| true);
    p.homes[a].register("a-store-0");
    p.homes[b].register("b-store-0");
    let live = |v: &serde_json::Value, device: &str, session: &str| {
        v["data"]["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|p| p["machines"].as_array().into_iter().flatten())
            .any(|m| {
                m["device"] == device
                    && m["live"] == true
                    && m["needsUpdate"] == false
                    && m["sessions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|s| s["id"] == session)
            })
    };
    for (reader, other, session) in [(a, b, "b-store-0"), (b, a, "a-store-0")] {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let (code, out, err) = run(&p, reader, &["status", "--json"]);
            let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
            if code == 0 && live(&v, &p.device(other), session) {
                assert_eq!(v["data"]["said"], serde_json::json!([]), "{v}");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "machine {reader} never read {session} from the store: {out}{err}\n{}",
                p.homes[other].logs()
            );
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    // a stops: its presence withdrawn, its records left.
    let _ = p.homes[a].command(&["host", "stop", "--force"]).output();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (_, out, err) = run(&p, b, &["status", "--json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
        let row = v["data"]["board"]["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|g| g["rows"].as_array().into_iter().flatten())
            .find(|r| r["sessionId"] == "a-store-0")
            .cloned();
        if let Some(r) = row.filter(|r| r["lastKnownSeconds"].is_i64() && r["machineName"] == "a") {
            assert!(
                r["group"] != "running" && r["group"] != "needs-you",
                "never working: {r}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "a's session never showed as last known: {out}{err}"
        );
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}

/// SL06: `gruntas ping <machine>` answers "answered in N s"; `gruntas ping
/// <session>` finds its machine from the boards and adds health and last
/// activity; an UNKNOWN machine says so without waiting.
#[test]
fn sl06_ping_answers_for_a_machine_and_a_session_and_not_for_an_unknown_one() {
    let mut p = Person::new("ping");
    let (a, b, c) = (p.machine("a"), p.machine("b"), p.machine("gone"));
    // Machine `gone` announced itself for 10 s, the least, with one session
    // on its board, and nothing keeps it up: its presence lapses meanwhile.
    let lapses = std::time::Instant::now() + std::time::Duration::from_secs(11);
    let mut board = two_machines().pop().unwrap();
    board.published_at = jiff::Timestamp::now().to_string();
    put_board(&p, c, board, 10);

    p.homes[a].serve();
    p.board_of(b, a, |_| true);
    p.homes[a].register("a-session-0");
    p.board_of(b, a, |x| x.sessions == ["a-session-0"]);

    let (code, out, err) = run(&p, b, &["ping", "a", "--format", "human"]);
    assert_eq!(code, 0, "{out}{err}");
    let secs: f64 = out
        .strip_prefix("a: answered in ")
        .and_then(|r| r.strip_suffix(" s\n"))
        .unwrap_or_else(|| panic!("{out}"))
        .parse()
        .unwrap();
    assert!(secs < 15.0, "within a presence refresh: {out}");

    let (code, out, err) = run(&p, b, &["ping", "a-session-0", "--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let d = &v["data"];
    assert_eq!(
        (
            d["machine"].as_str(),
            d["device"].as_str(),
            d["health"].as_str()
        ),
        (Some("a"), Some(p.device(a).as_str()), Some("SERVING")),
        "{v}"
    );
    assert!(
        d["answeredInSeconds"].as_f64().is_some_and(|s| s < 15.0),
        "{v}"
    );
    let s = &d["session"];
    assert_eq!(
        (s["id"].as_str(), s["health"].as_str()),
        (Some("a-session-0"), Some("SERVING")),
        "{v}"
    );
    assert!(
        s["lastActivity"]
            .as_str()
            .is_some_and(|t| t.parse::<jiff::Timestamp>().is_ok())
            && s["quietForSeconds"]
                .as_i64()
                .is_some_and(|q| (0..120).contains(&q)),
        "{v}"
    );
    let (code, out, _) = run(&p, b, &["ping", "a-session-0", "--format", "human"]);
    assert!(
        code == 0
            && out.starts_with("a-session-0 on a: answered in ")
            && out.contains("  SERVING  last activity "),
        "{out}"
    );

    // An UNKNOWN machine, by name or by a session on its board: said at
    // once, nothing sent.
    while std::time::Instant::now() < lapses {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    for target in ["gone", "s1"] {
        let at = std::time::Instant::now();
        let (code, out, err) = run(&p, b, &["ping", target, "--format", "human"]);
        assert!(
            at.elapsed() < std::time::Duration::from_secs(5),
            "without waiting"
        );
        assert_eq!(code, 6, "{out}{err}");
        assert!(
            err.contains("is not answering")
                && err.contains("Its server stopped announcing")
                && err.contains("gruntas server install"),
            "{err}"
        );
    }
    let (_, out, _) = run(&p, b, &["status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    // Its session, three weeks quiet, is past the board's week (D2); the
    // tree still lists the machine as UNKNOWN.
    assert!(
        !v["data"]["board"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["rows"].as_array().unwrap())
            .any(|r| r["sessionId"] == "s1"),
        "{v}"
    );
    let gone = v["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["machines"].as_array().unwrap())
        .find(|m| m["name"] == "gone")
        .unwrap();
    assert_eq!(gone["health"], "UNKNOWN", "the tree says so too: {v}");
    let held: serde_json::Value = serde_json::from_str(
        &ureq::get(format!("{}/_host_commands", p.api.trim_end_matches("/v1")))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap(),
    )
    .unwrap();
    assert!(
        !held.to_string().contains(&p.device(c)),
        "nothing was sent to the lapsed machine: {held}"
    );

    let (code, _, err) = run(&p, b, &["ping", "nothing-by-this-name"]);
    assert_eq!(code, 2, "{err}");
    // D8 (machine names, MN03): refused listing what the machines answer to.
    assert!(
        err.contains("No machine answers to") && err.contains("It names no session either."),
        "{err}"
    );
}

// ---- LD04 (lists and decisions): `gruntas decide` on a terminal ----

#[path = "common/pty.rs"]
mod pty;

/// LD04 (R-DEC-8, D9, D10): on a terminal `gruntas decide <id> <option>`
/// answers this machine's decision as a person, recorded with the person's
/// user id and this device; off a terminal it is an agent with no session,
/// refused; a decision not here says where to answer it; and run within an
/// agent's session, terminal or not, it is that agent's answer, held to the
/// setting as one.
#[test]
fn ld04_gruntas_decide_on_a_terminal_answers_as_a_person() {
    use gruntas_client::lists::{Choice, NewDecision};
    use gruntas_client::protocol::OriginKind;
    use gruntas_harness::daemon::lists::{Claim, Store};
    let (d1, d2) = (
        "0190f3c2-0000-4000-8000-0000000000d1",
        "0190f3c2-0000-4000-8000-0000000000d2",
    );
    let mut p = Person::new("decide");
    let desk = p.machine("desk");
    let env: std::collections::HashMap<String, String> =
        p.homes[desk].env.iter().cloned().collect();
    let dir = gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap();
    let now = jiff::Timestamp::now();
    Store::update(&dir, now, |s| {
        s.put(
            "github.com/acme/app",
            "train",
            Claim {
                title: "Train".into(),
                holder: "01a0ec7b-0000-7000-8000-0000000000a1".into(),
                ..Claim::default()
            },
            now,
        )?;
        for (id, key) in [(d1, "store"), (d2, "name")] {
            let ask = NewDecision {
                key: key.into(),
                question: "Which?".into(),
                options: vec!["json".into(), "sqlite".into()],
                ..NewDecision::default()
            };
            s.ask(
                "github.com/acme/app",
                "train",
                ask,
                "01a0ec7b-0000-7000-8000-0000000000a1",
                now,
                || id.into(),
            )?;
        }
        Ok(())
    })
    .unwrap()
    .unwrap();

    let mut t = pty::Pty::spawn(
        p.homes[desk].command(&["decide", d1, "b", "--format", "human"]),
        120,
        40,
    );
    let status = t.wait(std::time::Duration::from_secs(30));
    assert!(status.is_some_and(|s| s.success()), "{:?}", t.text());
    assert!(
        t.text()
            .contains(&format!("Decision {d1} is answered: option b (sqlite)")),
        "{:?}",
        t.text()
    );
    let a = Store::load(&dir, jiff::Timestamp::now())
        .unwrap()
        .decision(d1)
        .unwrap()
        .answer
        .clone()
        .unwrap();
    assert_eq!(a.choice, Choice::Option("b".into()));
    assert_eq!(
        (
            a.by.kind,
            a.by.session.as_deref(),
            a.by.device.as_str(),
            a.by.user.as_str()
        ),
        (
            OriginKind::Person,
            None,
            p.device(desk).as_str(),
            p.client(desk).user_id().unwrap().as_str()
        )
    );

    // Off a terminal, and in no session gruntas knows: an agent that names
    // no session, which could be the asker's own.
    let (code, _, err) = run(&p, desk, &["decide", d2, "sqlite", "for", "now"]);
    assert_ne!(code, 0);
    assert!(
        err.contains("not_permitted") && err.contains("names its session"),
        "{err}"
    );
    let (code, _, err) = run(
        &p,
        desk,
        &["decide", "0190f3c2-0000-4000-8000-0000000000ff", "a"],
    );
    assert_ne!(code, 0);
    assert!(
        err.contains("unknown_decision") && err.contains("gruntas_decide"),
        "{err}"
    );

    // From within an agent's session (this test, its harness, registered
    // unattended), a terminal is no person's: the answer is that agent's,
    // held to the setting as one.
    const AGENT: &str = "01a0ec7b-0000-7000-8000-0000000000c7";
    p.homes[desk].register(AGENT);
    let mut t = pty::Pty::spawn(
        p.homes[desk].command(&["decide", d2, "a", "--format", "human"]),
        120,
        40,
    );
    assert!(
        t.wait(std::time::Duration::from_secs(30))
            .is_some_and(|s| !s.success()),
        "{:?}",
        t.text()
    );
    assert!(
        t.text()
            .contains(&format!("session {AGENT}, which runs unattended"))
            && t.text().contains("decide setting is attended"),
        "{:?}",
        t.text()
    );
    assert!(
        Store::load(&dir, jiff::Timestamp::now())
            .unwrap()
            .decision(d2)
            .unwrap()
            .answer
            .is_none()
    );
}

// ---- Lists and decisions, LD02: `gruntas lists` on a terminal ----

/// R-DEC-8, R-LIST-4: a list created through gruntas-mcp's gruntas_list,
/// its task reported through gruntas_list_task, then `gruntas lists` shows
/// it with its counts and open decisions, as gruntas_lists does; its
/// holder gone once its session ended.
#[test]
fn ld02_gruntas_lists_shows_counts_and_open_decisions() {
    use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
    let m = Machine::up("ld02-lists");
    let reg = Registration {
        session_id: "holder".into(),
        harness: PluginHarness::Claude,
        harness_pid: Some(std::process::id()),
        config_home: None,
        cwd: Some("/r".into()),
        repository: Some("git@github.com:acme/app.git".into()),
        transcript_path: None,
        attendance: None,
    };
    gruntas_harness::hook::send(&m.socket(), "/r", "test", Activity::Register(reg)).unwrap();
    m.registered("holder");
    let tasks = serde_json::json!([{ "id": "a", "title": "first" }, { "id": "b", "title": "second", "depends_on": ["a"] }, { "id": "c", "title": "third", "depends_on": ["b"] }]);
    let r = m.mcp(&[
        (
            "gruntas_list",
            serde_json::json!({ "key": "train/x", "title": "Train X", "tasks": tasks }),
        ),
        (
            "gruntas_list_task",
            serde_json::json!({ "list": "train/x", "task": "a", "state": "done" }),
        ),
    ]);
    assert!(r.iter().all(|r| r["isError"] == false), "{r:?}");
    // A decision open on it, as LD03 opens one.
    let dir = gruntas_harness::daemon::dir(&m.env()).unwrap();
    let now = jiff::Timestamp::now();
    let ask = gruntas_client::lists::NewDecision {
        key: "q".into(),
        question: "Which store?".into(),
        options: vec!["json".into(), "sqlite".into()],
        blocks: vec!["c".into()],
        ..Default::default()
    };
    gruntas_harness::daemon::lists::Store::update(&dir, now, |s| {
        s.ask("github.com/acme/app", "train/x", ask, "holder", now, || {
            "0190f3c2-0000-4000-8000-0000000000d1".into()
        })
        .map(|_| ())
    })
    .unwrap()
    .unwrap();

    let lists = |args: &[&str]| {
        // As on a terminal, where a person reads it.
        let human = if args.contains(&"--json") {
            &[][..]
        } else {
            &["--format", "human"][..]
        };
        let out = m
            .command(env!("CARGO_BIN_EXE_gruntas"))
            .arg("lists")
            .args(args)
            .args(human)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let shown = lists(&[]);
    assert!(shown.contains("github.com/acme/app  train/x  waiting  1 of 3 done, 1 blocked, 0 failed  holder holder SERVING  1 open decision(s)  — Train X"), "{shown}");
    assert!(
        shown.contains("Which store?  a) json  b) sqlite"),
        "{shown}"
    );
    assert!(
        !shown.contains("<agent-text"),
        "a terminal reads it unframed: {shown}"
    );
    let one = lists(&["github.com/acme/app", "train/x"]);
    assert!(
        one.contains("tasks 1–3 of 3:") && one.contains("c  [blocked]  third  after b"),
        "{one}"
    );

    gruntas_harness::hook::send(
        &m.socket(),
        "/r",
        "test",
        Activity::Deregister {
            session_id: "holder".into(),
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while gruntas_harness::daemon::registry::Registry::load(&dir)
        .get("holder")
        .is_some()
    {
        assert!(std::time::Instant::now() < deadline, "never deregistered");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        lists(&[]).contains("holder holder gone"),
        "the holder ended: gone"
    );
    let json: serde_json::Value = serde_json::from_str(&lists(&["--json"])).unwrap();
    assert_eq!(
        json["data"]["machines"][0]["lists"][0]["counts"],
        serde_json::json!({ "done": 1, "total": 3, "blocked": 1, "failed": 0 })
    );
}

// ---- Lists and decisions, LD08: across two machines ----

impl Home {
    /// Its daemon's directory, where its lists and registry are kept.
    fn dir(&self) -> std::path::PathBuf {
        let env: std::collections::HashMap<String, String> = self.env.iter().cloned().collect();
        gruntas_harness::daemon::dir(&|k| env.get(k).cloned().unwrap_or_default()).unwrap()
    }

    /// A Claude Code session started (`true`, attended when `attended`) or
    /// ended in `cwd` through the plugin's hook, this test its harness;
    /// once the daemon has (de)registered it.
    fn session(&self, session: &str, cwd: &std::path::Path, start: bool, attended: bool) {
        use std::io::Write;
        let event = if start { "SessionStart" } else { "SessionEnd" };
        let payload = serde_json::json!({ "session_id": session, "cwd": cwd.display().to_string(), "hook_event_name": event, "source": "startup", "reason": "exit" });
        let mut c = self.command(&["hook", "claude", event]);
        if attended {
            c.env(
                gruntas_harness::hook::ATTENDED_PID,
                std::process::id().to_string(),
            );
        }
        let mut child = c
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success(), "{event} {session}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while gruntas_harness::daemon::registry::Registry::load(&self.dir())
            .get(session)
            .is_some()
            != start
        {
            assert!(
                std::time::Instant::now() < deadline,
                "{session} never {event}: {}",
                self.logs()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// `gruntas-mcp` on this machine, as the session this test registered
    /// runs it: `tool` called with `args` after its initialize, its result.
    fn tool(&self, tool: &str, args: serde_json::Value) -> serde_json::Value {
        use std::io::Write;
        let lines = [
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#.to_string(),
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } }).to_string(),
        ];
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas-mcp"));
        c.env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.home);
        let mut child = c
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{}\n", lines.join("\n")).as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let answers: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            answers.len(),
            2,
            "{tool}: {answers:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let r = answers[1]["result"].clone();
        let text = r["content"][0]["text"].as_str().unwrap_or_default();
        eprintln!(
            "[{}] {tool} {args}\n  -> {} {}",
            self.home.file_name().unwrap().to_string_lossy(),
            if r["isError"] == true {
                "refused:"
            } else {
                "ok:"
            },
            text.lines().take(8).collect::<Vec<_>>().join("\n     ")
        );
        r
    }
}

/// R-E2E-1: lists and decisions across two machines, each its own home and
/// `gruntas host serve`, paired through the stand-in registry, driven by
/// the real `gruntas-mcp` and `gruntas` binaries. Machine a creates a list
/// with dependent tasks and asks a decision; from b an agent reads its
/// progress and sees the decision; a's holder session ends; b answers; a
/// new session on a claims the list, receives the answer and applies it; a
/// second, different answer is refused as already answered; and under
/// `decide: children` an unrelated agent's answer is refused. Run with
/// `--nocapture` for the step-by-step transcript.
#[test]
fn ld08_lists_and_decisions_across_two_machines() {
    let (p, repo) = two_machines_on_one_project();
    let decision = ld08_created_and_read_from_b(&p, &repo);
    ld08_answered_from_b_and_claimed_on_a(&p, &repo, &decision);
    ld08_refused_under_children(&p, &decision);
}

const KEY: &str = "integration/lists-and-decisions";
const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000008a1";
const CLAIMER: &str = "01a0ec7b-0000-7000-8000-0000000008a2";
const READER: &str = "01a0ec7b-0000-7000-8000-0000000008b1";
const A: usize = 0;
const B: usize = 1;

/// A tool's result that succeeded: its structured content.
fn ok(r: &serde_json::Value) -> serde_json::Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}

/// A tool's result that was refused: its code and text.
fn refused(r: &serde_json::Value) -> (String, String) {
    assert_eq!(r["isError"], true, "{r}");
    (
        r["structuredContent"]["error"]
            .as_str()
            .unwrap_or_default()
            .into(),
        r["content"][0]["text"].as_str().unwrap_or_default().into(),
    )
}

/// Machines a and b, each serving and reading the other's board, and a's
/// checkout of the project the list belongs to.
fn two_machines_on_one_project() -> (Person, std::path::PathBuf) {
    let mut p = Person::new("ld08");
    let (a, b) = (p.machine("a"), p.machine("b"));
    assert_eq!((a, b), (A, B));
    for i in [a, b] {
        p.homes[i].serve();
    }
    p.board_of(b, a, |_| true);
    p.board_of(a, b, |_| true);
    // a's checkout of the project the list belongs to.
    let repo = p.homes[a].home.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://github.com/acme/app.git"],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("HOME", &p.homes[a].home)
                .status()
                .unwrap()
                .success()
        );
    }
    (p, repo)
}

/// Steps 1–3: the list made on a with a decision asked, read from b, and
/// its holder gone. The decision's id.
fn ld08_created_and_read_from_b(p: &Person, repo: &std::path::Path) -> String {
    let (a, b) = (A, B);

    eprintln!("== 1. on a, a session creates a list with dependent tasks and asks a decision");
    p.homes[a].session(HOLDER, repo, true, false);
    let tasks = serde_json::json!([{ "id": "LD01", "title": "records", "estimate_minutes": 37 }, { "id": "LD02", "title": "lists", "depends_on": ["LD01"], "estimate_minutes": 32 }, { "id": "LD08", "title": "two machines", "depends_on": ["LD02"], "estimate_minutes": 30 }]);
    let list = ok(&p.homes[a].tool(
        "gruntas_list",
        serde_json::json!({ "key": KEY, "title": "Lists and decisions", "tasks": tasks }),
    ));
    assert_eq!(list["list"]["holder"]["session"], HOLDER, "{list}");
    ok(&p.homes[a].tool(
        "gruntas_list_task",
        serde_json::json!({ "list": KEY, "task": "LD01", "state": "done" }),
    ));
    ok(&p.homes[a].tool(
        "gruntas_list_task",
        serde_json::json!({ "list": KEY, "task": "LD02", "state": "working" }),
    ));
    let asked = ok(&p.homes[a].tool("gruntas_ask", serde_json::json!({ "list": KEY, "key": "store", "question": "Which store for lists?", "options": ["json", "sqlite"], "recommendation": { "option": "a", "why": "no new dependency" }, "blocks": ["LD08"] })));
    let decision = asked["decision"]["id"].as_str().unwrap().to_string();
    ld08_read_from_b(p, &decision);

    eprintln!("== 3. the holder session on a ends");
    p.homes[a].session(HOLDER, repo, false, false);
    let r = p.homes[b].tool("gruntas_lists", serde_json::json!({}));
    let read = ok(&r);
    // From the store (central state R-CST-17): a holder is live while its
    // machine's head names it, and is last known, never gone, once that
    // lapses (D8), so only the list's state is b's to say here.
    let on_a = read["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["device"] == "store")
        .unwrap_or_else(|| panic!("the store's lists: {read}"));
    assert_eq!(
        on_a["lists"][0]["state"].as_str(),
        Some("working"),
        "b sees the list's state unchanged: {read}"
    );
    decision
}

/// Step 2: from b, an agent reads the list's progress and sees `decision`.
fn ld08_read_from_b(p: &Person, decision: &str) {
    let b = B;
    eprintln!("== 2. from b, an agent reads the list's progress and sees the decision");
    p.homes[b].session(READER, &p.homes[b].home, true, true);
    let read = ok(&p.homes[b].tool("gruntas_lists", serde_json::json!({})));
    // Read from the store, no machine asked (central state R-CST-17).
    let on_a = read["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["device"] == "store")
        .unwrap_or_else(|| panic!("the store's lists: {read}"));
    let l = &on_a["lists"][0];
    assert_eq!(
        (l["key"].as_str(), l["project"].as_str()),
        (Some(KEY), Some("github.com/acme/app")),
        "{read}"
    );
    assert_eq!(
        l["counts"],
        serde_json::json!({ "done": 1, "total": 3, "blocked": 1, "failed": 0 }),
        "{read}"
    );
    // Live while a's head names it (D8), last known otherwise: never gone.
    assert!(
        matches!(l["holder"]["health"].as_str(), Some("SERVING" | "UNKNOWN")),
        "{read}"
    );
    assert!(
        read.to_string().contains(decision),
        "the open decision is shown: {read}"
    );
    let one = ok(&p.homes[b].tool(
        "gruntas_lists",
        serde_json::json!({ "project": "github.com/acme/app", "list": KEY }),
    ));
    assert!(
        one.to_string().contains("\"LD08\"") && one.to_string().contains("blocked"),
        "its tasks: {one}"
    );
    let (code, out, err) = run(p, b, &["lists", "--format", "human"]);
    eprintln!("[b] $ gruntas lists --format human\n{out}{err}");
    assert!(
        code == 0
            && out.contains("1 of 3 done, 1 blocked, 0 failed")
            && out.contains("Which store for lists?"),
        "{out}{err}"
    );
}

/// Steps 4–6: b answers while a's holder is gone; a new session on a
/// claims the list, receives the answer and applies it; a second,
/// different answer is refused.
fn ld08_answered_from_b_and_claimed_on_a(p: &Person, repo: &std::path::Path, decision: &str) {
    let (a, b) = (A, B);
    eprintln!("== 4. b answers while a's holder is gone");
    let answered = ok(&p.homes[b].tool(
        "gruntas_decide",
        serde_json::json!({ "decision": decision, "option": "b" }),
    ));
    assert_eq!(
        (answered["machine"].as_str(), answered["state"].as_str()),
        (Some("a"), Some("answered")),
        "{answered}"
    );
    let by = &answered["answer"]["by"];
    assert_eq!(
        (
            by["device"].as_str(),
            by["kind"].as_str(),
            by["session"].as_str()
        ),
        (Some(p.device(b).as_str()), Some("agent"), Some(READER)),
        "who answered, as a saw it: {answered}"
    );
    assert_eq!(
        by["user"].as_str(),
        Some(p.client(a).user_id().unwrap().as_str())
    );

    eprintln!("== 5. a new session on a claims the list, receives the answer and applies it");
    p.homes[a].session(CLAIMER, repo, true, false);
    let claimed = p.homes[a].tool(
        "gruntas_list",
        serde_json::json!({ "key": KEY, "title": "Lists and decisions" }),
    );
    let c = ok(&claimed);
    assert_eq!(c["list"]["holder"]["session"], CLAIMER, "{c}");
    assert_eq!(
        c["list"]["tasks"].as_array().map(Vec::len),
        Some(3),
        "everything on it kept: {c}"
    );
    let handed = c["answered"]
        .as_array()
        .unwrap_or_else(|| panic!("the answer comes with the claim: {c}"));
    assert_eq!(
        (
            handed.len(),
            handed[0]["id"].as_str(),
            handed[0]["answer"]["choice"]["option"].as_str()
        ),
        (1, Some(decision), Some("b")),
        "{c}"
    );
    let applied = ok(&p.homes[a].tool(
        "gruntas_resolve",
        serde_json::json!({ "decision": decision, "outcome": "applied" }),
    ));
    assert_eq!(applied["decision"]["state"], "applied");
    ok(&p.homes[a].tool(
        "gruntas_list_task",
        serde_json::json!({ "list": KEY, "task": "LD08", "state": "working" }),
    ));

    eprintln!("== 6. a second, different answer from b is refused as already answered");
    let (code, why) = refused(&p.homes[b].tool(
        "gruntas_decide",
        serde_json::json!({ "decision": decision, "option": "a" }),
    ));
    assert_eq!(code, "already_answered", "{why}");
    assert!(why.contains("\"b\""), "it names the answer that won: {why}");
}

/// Step 7: under `decide: children` on a, set on a terminal, an unrelated
/// agent's answer from b is refused and nothing is recorded.
fn ld08_refused_under_children(p: &Person, decision: &str) {
    let (a, b) = (A, B);
    eprintln!("== 7. under decide: children on a, an unrelated agent's answer is refused");
    let mut t = pty::Pty::spawn(
        p.homes[a].command(&["config", "set", "decide", "children"]),
        120,
        40,
    );
    assert!(
        t.wait_for(
            "Set decide to children? [y/N]",
            std::time::Duration::from_secs(20)
        )
        .is_some(),
        "{:?}",
        t.text()
    );
    t.write(b"y\r");
    assert!(
        t.wait(std::time::Duration::from_secs(20))
            .is_some_and(|s| s.success()),
        "{:?}",
        t.text()
    );
    eprintln!(
        "[a] $ gruntas config set decide children   (on a terminal, answered y)\n{}",
        t.text().trim()
    );
    let (_, out, _) = run(p, a, &["config", "get", "decide", "--format", "human"]);
    eprintln!("[a] $ gruntas config get decide --format human\n{out}");
    assert!(out.contains("children"), "{out}");
    let second = ok(&p.homes[a].tool("gruntas_ask", serde_json::json!({ "list": KEY, "key": "name", "question": "Name the setting?", "options": ["decide", "answer"] })));
    let second = second["decision"]["id"].as_str().unwrap().to_string();
    let (code, why) = refused(&p.homes[b].tool(
        "gruntas_decide",
        serde_json::json!({ "decision": second, "option": "a" }),
    ));
    assert_eq!(code, "not_permitted", "{why}");
    assert!(why.contains("decide setting is children"), "{why}");
    let s = gruntas_harness::daemon::lists::Store::load(&p.homes[a].dir(), jiff::Timestamp::now())
        .unwrap();
    assert!(
        s.decision(&second).unwrap().answer.is_none(),
        "nothing was recorded"
    );
    assert_eq!(
        s.decision(decision).unwrap().state,
        gruntas_client::lists::DecisionState::Applied
    );
}

/// R-SRV-1, R-SRV-2: `gruntas server status --json` reads a live daemon
/// started on demand without starting one of its own: its mode, and how
/// long ago it announced this machine, which makes it reachable. With no
/// service installed it is limited, and `--check` exits 4 with the record
/// on the failure.
#[test]
fn r_srv_1_server_status_reads_a_live_daemons_mode_and_announcement() {
    let mut p = Person::new("srv01");
    let a = p.machine("a");
    // On demand: with an idle window, as the first gruntas that needs it
    // starts one.
    for (k, v) in p.homes[a].env.iter_mut() {
        if k == "GRUNTAS_HOST_IDLE" {
            *v = "600".into();
        }
    }
    let read = |h: &Home, args: &[&str]| {
        let out = h.command(args).output().unwrap();
        // A failure's envelope is on stderr.
        let body = if out.stdout.is_empty() {
            &out.stderr
        } else {
            &out.stdout
        };
        let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_else(|e| {
            panic!(
                "{e}: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        });
        (out.status.code(), v)
    };
    // Nothing runs, and asking starts nothing.
    let (code, v) = read(&p.homes[a], &["server", "status", "--json"]);
    assert_eq!(
        (
            code,
            v["data"]["state"].as_str(),
            v["data"]["running"].as_bool()
        ),
        (Some(0), Some("off"), Some(false)),
        "{v}"
    );
    let (code, _) = read(&p.homes[a], &["server", "--json"]);
    assert_eq!(code, Some(0));
    let (code, v) = read(&p.homes[a], &["server", "status", "--check", "--json"]);
    assert_eq!(
        (
            code,
            v["error"]["error"].as_str(),
            v["error"]["details"]["state"].as_str()
        ),
        (Some(6), Some("server_down"), Some("off")),
        "{v}"
    );
    assert!(
        !walk(&p.homes[a].run)
            .iter()
            .any(|f| f.ends_with("host.sock")),
        "server status started a daemon"
    );
    // A config.json that is not JSON: the record is still printed, by both
    // names (`host status` never read it), as not accepting.
    let config = p.homes[a].home.join(".gruntas/config.json");
    std::fs::write(&config, "{not json").unwrap();
    for args in [
        &["server", "status", "--json"][..],
        &["host", "status", "--json"],
    ] {
        let (code, v) = read(&p.homes[a], args);
        assert_eq!(
            (
                code,
                v["data"]["state"].as_str(),
                v["data"]["acceptSetting"].as_bool()
            ),
            (Some(0), Some("off"), Some(false)),
            "{args:?}: {v}"
        );
    }
    std::fs::write(&config, "{}").unwrap();
    p.homes[a].serve();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let data = loop {
        let (_, v) = read(&p.homes[a], &["server", "status", "--json"]);
        if v["data"]["daemon"]["lastAnnouncedMs"].is_u64() {
            break v["data"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never announced: {v}\n{}",
            p.homes[a].logs()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert_eq!(
        (
            data["daemon"]["mode"].as_str(),
            data["daemon"]["idleWindow"].as_u64()
        ),
        (Some("on_demand"), Some(600_000)),
        "{data}"
    );
    assert!(
        data["daemon"]["lastAnnouncedMs"].as_u64().unwrap() < 30_000,
        "{data}"
    );
    assert_eq!(
        (
            data["running"].as_bool(),
            data["reachable"].as_bool(),
            data["installed"].as_bool()
        ),
        (Some(true), Some(true), Some(false)),
        "{data}"
    );
    assert_eq!(data["state"], "limited", "{data}");
    assert!(
        data["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "not_installed" && b["fix"] == "gruntas server install"),
        "{data}"
    );
    // `host status`, its older name, prints the same record.
    let (_, v) = read(&p.homes[a], &["host", "status", "--json"]);
    assert_eq!(v["data"]["daemon"]["mode"], "on_demand", "{v}");
    // And what it printed before, where it printed it (R-SRV-13).
    assert_eq!(
        (v["data"]["pid"].as_u64(), v["data"]["idleExitMs"].as_u64()),
        (data["daemon"]["pid"].as_u64(), Some(600_000)),
        "{v}"
    );
    // `service` as it was, the file's path (null: not installed), until
    // 2026-12-11; `server status` has it as {platform, file, unit}.
    let unit = if cfg!(target_os = "macos") {
        "com.gruntas.host"
    } else {
        "gruntas-host.service"
    };
    assert_eq!(
        (&v["data"]["service"], data["service"]["unit"].as_str()),
        (&serde_json::Value::Null, Some(unit)),
        "{v}"
    );
    let (code, v) = read(&p.homes[a], &["server", "status", "--check", "--json"]);
    assert_eq!(
        (
            code,
            v["error"]["error"].as_str(),
            v["error"]["details"]["state"].as_str()
        ),
        (Some(4), Some("server_limited"), Some("limited")),
        "{v}"
    );
}

// ---- PJ05 (projects D18, R-PRJ-16, R-PRJ-17): the project you're in ----
//
// Three of PJ05's acceptance tests, moved here from
// crates/gruntas-harness/tests/projects.rs: `gruntas status`, `gruntas
// project activity` and the god tools need a synced home and every
// machine's boards, which `Person` sets up. The goldens (lists, the page)
// are tests/golden/cases-full/projects-defaults.

/// The line a view defaulted to its project starts with.
const APP_HEADER: &str = "app (github.com/acme/app) · --all for every project";

/// A git repository at `dir` with `origin` its origin.
fn repo_at(dir: &std::path::Path, origin: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    for args in [&["init", "-q"][..], &["remote", "add", "origin", origin]] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("HOME", dir)
                .status()
                .unwrap()
                .success()
        );
    }
    dir.to_path_buf()
}

/// `gruntas <args>` on machine `i`, run in `cwd`: its exit code, stdout
/// and stderr.
fn run_in(p: &Person, i: usize, args: &[&str], cwd: &std::path::Path) -> (i32, String, String) {
    let o = p.homes[i]
        .command(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn pj05_inside_a_repo_status_and_lists_show_only_that_project_with_the_hint_and_all_or_outside_a_repo_show_everything()
 {
    let mut p = Person::new("pj05-views");
    let (laptop, server, desk) = (p.machine("laptop"), p.machine("server"), p.machine("desk"));
    let mut boards = two_machines().into_iter();
    put_board(&p, laptop, boards.next().unwrap(), 60);
    put_board(&p, server, boards.next().unwrap(), 60);
    let app = repo_at(
        &p.homes[desk].home.join("code/app"),
        "git@github.com:acme/app.git",
    );
    // desk's own lists, one on each project.
    let at = "2026-12-01T00:00:00Z";
    let list = |project: &str, key: &str| serde_json::json!({"project": project, "key": key, "title": key, "state": "working", "holder": {"session": "s1", "since": at}, "tasks": [{"id": "t1", "title": "one", "state": "done"}], "createdAt": at, "updatedAt": at});
    let lists = serde_json::json!({"lists": [list("github.com/acme/app", "app-train"), list("github.com/acme/site", "site-train")], "decisions": []});
    std::fs::write(p.homes[desk].dir().join("lists.json"), lists.to_string()).unwrap();

    // The board (W1-05): the app's rows, the site's, and what is said
    // under them, desk's own daemon not running among it.
    let daemon = "! the gruntas daemon is not running here, so this machine's agents can't\n  be read. Start it with gruntas server start\n";
    let app_rows = "Needs you 1\n  ? 1m    app         waiting on a permission\n\nQuiet 1\n\n→ Show every row:\n    gruntas status --detail\n";
    let site_rows = "Ready 1\n  ✓ 1h    site        \"github.com/acme/site\" · shipped\n";
    let said = "laptop needs updating to show here live\nserver needs updating to show here live\n";
    // Inside the repository: its project alone, said on the first line,
    // with how to see every one.
    let (code, out, err) = run_in(&p, desk, &["status", "--format", "human"], &app);
    let want = format!(
        "2 sessions · 2 machines · showing app (github.com/acme/app)\ngruntas status --all for every project\n{daemon}\n{app_rows}{said}"
    );
    assert_eq!((code, out.as_str()), (0, want.as_str()), "{err}");
    // In a directory under it too, and its JSON names the project.
    std::fs::create_dir_all(app.join("src")).unwrap();
    let (code, out, err) = run_in(&p, desk, &["status", "--json"], &app.join("src"));
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        v["data"]["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["project"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["github.com/acme/app"]
    );
    assert_eq!(
        (
            v["data"]["defaulted"]["alias"].as_str(),
            v["data"]["defaulted"]["origin"].as_str(),
            v["data"]["defaulted"]["hint"].as_str()
        ),
        (
            Some("app"),
            Some("github.com/acme/app"),
            Some("--all for every project")
        ),
        "{v}"
    );
    assert_eq!(
        v["data"]["board"]["scope"]["project"], "app (github.com/acme/app)",
        "{v}"
    );
    // --all, and outside any repository: every project, no project line.
    let everything = format!(
        "3 sessions · 2 machines\n{daemon}\nNeeds you 1\n  ? 1m    app         waiting on a permission\n\n{site_rows}\nQuiet 1\n\n→ Show every row:\n    gruntas status --detail\n{said}"
    );
    let (code, out, err) = run_in(&p, desk, &["status", "--all", "--format", "human"], &app);
    assert_eq!((code, out.as_str()), (0, everything.as_str()), "{err}");
    let (code, out, err) = run(&p, desk, &["status", "--format", "human"]);
    assert_eq!((code, out.as_str()), (0, everything.as_str()), "{err}");
    let (_, out, _) = run(&p, desk, &["status", "--json"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&out).unwrap()["data"].get("defaulted"),
        None,
        "{out}"
    );
    // Another project named inside the repository is that one's, with no
    // project line.
    let (code, out, err) = run_in(&p, desk, &["status", "site", "--format", "human"], &app);
    assert_eq!((code, out.as_str()), (0, format!("1 session · 2 machines · showing site (github.com/acme/site)\ngruntas status --all for every project\n{daemon}\n{site_rows}{said}").as_str()), "{err}");
    let (code, _, err) = run_in(&p, desk, &["status", "site", "--all"], &app);
    assert!(
        code != 0 && err.contains("a project or --all, not both"),
        "{err}"
    );

    // `gruntas lists` the same way.
    let (code, out, err) = run_in(&p, desk, &["lists", "--format", "human"], &app);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().next(), Some(APP_HEADER), "{out}");
    assert!(
        out.contains("app-train") && !out.contains("site-train"),
        "only the repo's project: {out}"
    );
    let (code, out, err) = run_in(
        &p,
        desk,
        &["lists", "-", "app-train", "--format", "human"],
        &app,
    );
    assert!(
        code == 0 && out.starts_with(APP_HEADER) && out.contains("tasks 1–1 of 1:"),
        "- is no project named, so the repo's: {out}{err}"
    );
    for (args, cwd) in [
        (&["lists", "--all", "--format", "human"][..], app.as_path()),
        (
            &["lists", "--format", "human"][..],
            p.homes[desk].home.as_path(),
        ),
    ] {
        let (code, out, err) = run_in(&p, desk, args, cwd);
        assert_eq!(code, 0, "{err}");
        assert!(
            !out.contains("--all for every project")
                && out.contains("app-train")
                && out.contains("site-train"),
            "{args:?}: every project: {out}"
        );
    }
}

/// Machines a and b serving on one stand-in, each reading the other: a
/// works in two projects (app and site, a session in each, a list on
/// site), b in app alone (one session, the only one registered there, and
/// a list). Once b reads every session's change from a's change log: the
/// person, b's checkout of app, and the three sessions' ids (a's app, a's
/// site, b's app).
fn pj05_two_projects(name: &str) -> (Person, std::path::PathBuf) {
    let mut p = Person::new(name);
    let (a, b) = (p.machine("a"), p.machine("b"));
    for i in [a, b] {
        p.homes[i].serve();
    }
    p.board_of(b, a, |_| true);
    p.board_of(a, b, |_| true);
    let a_app = repo_at(
        &p.homes[a].home.join("app"),
        "https://github.com/acme/app.git",
    );
    let a_site = repo_at(
        &p.homes[a].home.join("site"),
        "https://github.com/acme/site.git",
    );
    let b_app = repo_at(
        &p.homes[b].home.join("code/app"),
        "git@github.com:acme/app.git",
    );
    // a's site session alone, as it makes its list; then its app session.
    p.homes[a].session(A_SITE, &a_site, true, false);
    ok(&p.homes[a].tool(
        "gruntas_list",
        serde_json::json!({ "key": "site-train", "title": "Site" }),
    ));
    p.homes[a].session(A_APP, &a_app, true, false);
    p.homes[b].session(B_APP, &b_app, true, false);
    ok(&p.homes[b].tool(
        "gruntas_list",
        serde_json::json!({ "key": "app-train", "title": "App" }),
    ));
    // Until b reads all three sessions' changes and both lists.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (_, out, err) = run_in(&p, b, &["project", "activity", "--all", "--json"], &b_app);
        let lists = p.homes[b]
            .tool("gruntas_lists", serde_json::json!({ "all": true }))
            .to_string();
        if [A_APP, A_SITE, B_APP].iter().all(|s| out.contains(s))
            && lists.contains("site-train")
            && lists.contains("app-train")
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "b never read every change and list: {out}{err}\n{lists}\n{}",
            p.homes[a].logs()
        );
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    (p, b_app)
}

const A_APP: &str = "01a0ec7b-0000-7000-8000-0000000005a1";
const A_SITE: &str = "01a0ec7b-0000-7000-8000-0000000005a2";
const B_APP: &str = "01a0ec7b-0000-7000-8000-0000000005b1";

/// The sessions whose changes `v` (gruntas_changes' or `project activity
/// --json`'s data) holds, sorted, each once.
fn changed(v: &serde_json::Value) -> Vec<String> {
    let mut s: Vec<String> = v["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| {
            m["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["session"].as_str().map(String::from))
        })
        .collect();
    s.sort();
    s.dedup();
    s
}

#[test]
fn pj05_gruntas_lists_from_a_session_in_a_repo_defaults_to_its_project_and_gruntas_status_and_gruntas_changes_do_not()
 {
    let (p, _) = pj05_two_projects("pj05-tools");
    let b = &p.homes[B];
    // gruntas_lists: the calling session's project, headed by it.
    let r = b.tool("gruntas_lists", serde_json::json!({}));
    let text = r["content"][0]["text"].as_str().unwrap();
    assert_eq!(text.lines().next(), Some(APP_HEADER), "{text}");
    let read = ok(&r);
    assert_eq!(read["defaulted"]["origin"], "github.com/acme/app", "{read}");
    assert!(
        read.to_string().contains("app-train") && !read.to_string().contains("site-train"),
        "{read}"
    );
    let every = ok(&b.tool("gruntas_lists", serde_json::json!({ "all": true })));
    assert!(
        every.to_string().contains("site-train") && every["defaulted"].is_null(),
        "all: every project's: {every}"
    );
    let named = ok(&b.tool("gruntas_lists", serde_json::json!({ "project": "site" })));
    assert!(
        named.to_string().contains("site-train")
            && !named.to_string().contains("app-train")
            && named["defaulted"].is_null(),
        "{named}"
    );
    // gruntas_projects too: the project's page.
    let page = ok(&b.tool("gruntas_projects", serde_json::json!({})));
    assert_eq!(
        (page["alias"].as_str(), page["defaulted"]["alias"].as_str()),
        (Some("app"), Some("app")),
        "{page}"
    );
    let overview = ok(&b.tool("gruntas_projects", serde_json::json!({ "all": true })));
    assert!(
        overview["projects"]
            .as_array()
            .is_some_and(|p| p.len() >= 2),
        "{overview}"
    );
    // The god tools keep every project.
    let status = ok(&b.tool("gruntas_status", serde_json::json!({})));
    let projects: std::collections::BTreeSet<&str> = status["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["project"].as_str())
        .collect();
    assert!(
        projects.contains("github.com/acme/app") && projects.contains("github.com/acme/site"),
        "{status}"
    );
    let since = (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1)).to_string();
    let changes = ok(&b.tool("gruntas_changes", serde_json::json!({ "since": since })));
    assert_eq!(changed(&changes), [A_APP, A_SITE, B_APP], "{changes}");
}

#[test]
fn pj05_project_activity_since_1d_prints_that_projects_changes_only_and_gruntas_changes_project_filters_alike()
 {
    let (p, b_app) = pj05_two_projects("pj05-activity");
    // In b's checkout of app: app's changes, on both machines, not site's.
    let (code, out, err) = run_in(
        &p,
        B,
        &["project", "activity", "--since", "1d", "--format", "human"],
        &b_app,
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.lines().next(), Some(APP_HEADER), "{out}");
    assert!(
        out.contains(A_APP) && out.contains(B_APP) && !out.contains(A_SITE),
        "{out}"
    );
    assert!(
        out.lines().any(|l| l.starts_with("a: since "))
            && out.lines().any(|l| l.starts_with("b: since ")),
        "each machine's: {out}"
    );
    assert!(
        !out.contains("since: "),
        "the agents' next since is not a person's: {out}"
    );
    let (code, out, err) = run_in(
        &p,
        B,
        &["project", "activity", "--since", "1d", "--json"],
        &b_app,
    );
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    assert_eq!(code, 0);
    assert_eq!(changed(&v["data"]), [A_APP, B_APP], "{v}");
    assert_eq!(v["data"]["project"]["origin"], "github.com/acme/app", "{v}");
    // Named, from anywhere: that project's.
    let (_, out, _) = run(
        &p,
        B,
        &["project", "activity", "site", "--since", "1d", "--json"],
    );
    assert_eq!(
        changed(&serde_json::from_str::<serde_json::Value>(&out).unwrap()["data"]),
        [A_SITE],
        "{out}"
    );
    // Since later than every change: none.
    let (_, out, _) = run_in(
        &p,
        B,
        &[
            "project",
            "activity",
            "--since",
            &jiff::Timestamp::now().to_string(),
            "--json",
        ],
        &b_app,
    );
    assert_eq!(
        changed(&serde_json::from_str::<serde_json::Value>(&out).unwrap()["data"]),
        Vec::<String>::new(),
        "{out}"
    );
    let (code, _, err) = run_in(
        &p,
        B,
        &["project", "activity", "--since", "yesterday"],
        &b_app,
    );
    assert!(code != 0 && err.contains("bad_since"), "{err}");
    // gruntas_changes {project} filters the same way.
    let since = (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24)).to_string();
    for (project, want) in [
        ("app", &[A_APP, B_APP][..]),
        ("github.com/acme/site", &[A_SITE][..]),
    ] {
        let c = ok(&p.homes[B].tool(
            "gruntas_changes",
            serde_json::json!({ "since": since, "project": project }),
        ));
        assert_eq!(changed(&c), want, "{project}: {c}");
    }
    let r = p.homes[B].tool(
        "gruntas_changes",
        serde_json::json!({ "since": since, "project": "nothing-like-it" }),
    );
    assert!(
        refused(&r).1.contains("No project called nothing-like-it"),
        "{r}"
    );
}

// ---- W1-04, W1-05: the board, read from this machine's daemon ----

/// A stand-in registry that only counts the connections made to it: what
/// a read before sign-in must leave at zero.
struct Counter {
    url: String,
    seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Counter {
    fn start() -> Counter {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(c);
            }
        });
        Counter { url, seen }
    }

    fn seen(&self) -> usize {
        self.seen.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Person {
    /// Machine `name` with no sync keys and no account: as gruntas is
    /// before sign-in.
    fn unsigned(&mut self, name: &str) -> usize {
        let i = self.machine(name);
        let h = &mut self.homes[i];
        let _ = std::fs::remove_dir_all(h.home.join(".gruntas/keys"));
        for f in std::fs::read_dir(h.home.join(".gruntas"))
            .unwrap()
            .flatten()
        {
            if f.file_name() != "config.json" {
                let _ = if f.path().is_dir() {
                    std::fs::remove_dir_all(f.path())
                } else {
                    std::fs::remove_file(f.path())
                };
            }
        }
        h.env.retain(|(k, _)| k != "GRUNTAS_TOKEN");
        h.env
            .push(("GRUNTAS_DEVICE_NAME".into(), "primevise-arch".into()));
        i
    }
}

/// W1-04 (D4, R-BRD-3), W1-05: before sign-in `gruntas status` reads this
/// machine's sessions from its daemon, names it by its host name, makes no
/// request to the registry, and prints the board with the sign-in footer.
#[test]
fn w1_04_status_before_sign_in_reads_this_machine_from_its_daemon() {
    let mut p = Person::new("w104");
    let here = p.unsigned("here");
    p.homes[here].serve();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !walk(&p.homes[here].run)
        .iter()
        .any(|f| f.ends_with("host.sock"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the daemon never served: {}",
            p.homes[here].logs()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    p.homes[here].register("0123abcd-0123-4567-89ab-0123456789ab");
    let registry = Counter::start();
    let status = |args: &[&str]| {
        let o = p.homes[here]
            .command(args)
            .env("GRUNTAS_API_URL", &registry.url)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let v = loop {
        let (code, out, err) = status(&["status", "--json"]);
        assert_eq!(code, 0, "{out}{err}");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        // Its Task, once the daemon has written it (within a second).
        if v["data"]["board"]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["group"] == "ready" && g["count"] != 0)
        {
            break v;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the registered session never showed: {v}\n{}",
            p.homes[here].logs()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    let board = &v["data"]["board"];
    assert_eq!(board["scope"]["thisMachineOnly"], true, "{v}");
    let row = board["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap())
        .next()
        .unwrap();
    assert_eq!(
        (
            row["sessionId"].as_str(),
            row["thisMachine"].as_bool(),
            row["steerable"].as_bool(),
            row["machineName"].as_str()
        ),
        (
            Some("0123abcd-0123-4567-89ab-0123456789ab"),
            Some(true),
            Some(true),
            Some("primevise-arch")
        ),
        "{v}"
    );
    // Registered and not yet prompted: it waits at its prompt.
    assert_eq!(row["group"], "ready", "{v}");
    let (code, out, err) = status(&["status", "--format", "human"]);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "1 session · 1 machine", "{out}");
    assert_eq!(lines[2], "Ready 1", "{out}");
    assert!(lines[3].contains("turn ended"), "{out}");
    assert_eq!(
        lines.last(),
        Some(&"Only this machine. See your others: gruntas login"),
        "{out}"
    );
    // The board's JSON has the schema checked in (R-BRD-7).
    let _: gruntas_client::board::View = serde_json::from_value(board.clone()).unwrap();
    assert_eq!(
        registry.seen(),
        0,
        "no request to the registry before sign-in"
    );
}

/// W1-04: a daemon that is not running gives an empty board and one line
/// naming `gruntas server start`, not an error.
#[test]
fn w1_04_no_daemon_is_an_empty_board_and_a_line_not_an_error() {
    let mut p = Person::new("w104b");
    let here = p.unsigned("here");
    let registry = Counter::start();
    let o = p.homes[here]
        .command(&["status", "--format", "human"])
        .env("GRUNTAS_API_URL", &registry.url)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let want = "\
0 sessions · 1 machine
! the gruntas daemon is not running here, so this machine's agents can't
  be read. Start it with gruntas server start

No sessions on this machine yet. Start Claude Code or Codex.

Only this machine. See your others: gruntas login
";
    assert_eq!(out, want);
    assert_eq!(registry.seen(), 0);
}

/// W1-04 (D4): signed in, this machine's sessions come from its daemon and
/// the others' from the store, merged; this machine's stored copy is the
/// daemon's to replace.
#[test]
fn w1_04_signed_in_merges_this_machine_from_its_daemon_with_the_store() {
    let mut p = Person::new("w104c");
    let (desk, laptop) = (p.machine("desk"), p.machine("laptop"));
    put_board(&p, laptop, two_machines().remove(0), 60);
    p.homes[desk].serve();
    p.board_of(laptop, desk, |_| true);
    p.homes[desk].register("ffffffff-0123-4567-89ab-0123456789ab");
    p.board_of(laptop, desk, |b| {
        b.sessions.iter().any(|s| s.starts_with("ffffffff"))
    });
    let (code, out, err) = run(&p, desk, &["status", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let rows: Vec<&serde_json::Value> = v["data"]["board"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["rows"].as_array().unwrap())
        .collect();
    let mine: Vec<&&serde_json::Value> = rows
        .iter()
        .filter(|r| {
            r["sessionId"]
                .as_str()
                .is_some_and(|s| s.starts_with("ffffffff"))
        })
        .collect();
    assert_eq!(mine.len(), 1, "once, from the daemon: {v}");
    assert_eq!(
        (
            mine[0]["thisMachine"].as_bool(),
            mine[0]["machineId"].as_str()
        ),
        (Some(true), Some(p.device(desk).as_str())),
        "{v}"
    );
    let p1 = rows.iter().find(|r| r["sessionId"] == "p1").unwrap();
    assert_eq!(
        (
            p1["thisMachine"].as_bool(),
            p1["machineName"].as_str(),
            p1["group"].as_str()
        ),
        (Some(false), Some("laptop"), Some("needs-you")),
        "c1 needs the person: {v}"
    );
    assert_eq!(v["data"]["board"]["scope"]["thisMachineOnly"], false);
    let (_, out, _) = run(&p, desk, &["status", "--format", "human"]);
    assert!(
        out.lines()
            .next()
            .is_some_and(|l| l.ends_with(" sessions · 2 machines")),
        "{out}"
    );
}
