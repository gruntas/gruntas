//! The seeded machine of W1's intuition test (R-BRD-10): a fresh gruntas
//! home with 15 pieces of work on one machine, as its daemon and the
//! agents' own transcripts would leave them.
//!
//! - 2 need the person: an agent's question, and a permission prompt;
//! - 1 failed and 1 ready;
//! - 3 quiet, last active 2 to 5 days ago;
//! - 6 running across 5 projects;
//! - 2 discovered: a Claude Code session and a Codex one, running since
//!   before gruntas was installed.
//!
//! Built with the daemon's own types (`Tasks`, `Registry`), so the shapes
//! are the ones it writes. Live processes come through the liveness seam:
//! the registered sessions' daemon is a socket held open by whoever builds
//! this (`hold`), and the discovered sessions' processes a table
//! `GRUNTAS_TEST_PROCESSES` names (read by a debug build only).
//!
//! `cargo run -p gruntas --features harness --example board_fixture -- DIR`
//! builds it and holds it, printing the environment to run `gruntas
//! status` in: the weekly intuition test (T1) is that the first group names
//! exactly the two that need the person.

#![allow(dead_code)]

use gruntas_client::status::{Report, TaskState};
use gruntas_harness::daemon::registry::Registry;
use gruntas_harness::daemon::tasks::Tasks;
use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
use std::path::{Path, PathBuf};

/// The seeded machine: its home, runtime directory, binaries and process
/// table, and the environment to run gruntas in it.
pub struct Fixture {
    pub root: PathBuf,
    pub home: PathBuf,
    pub run: PathBuf,
    pub bin: PathBuf,
    pub processes: PathBuf,
    pub socket: PathBuf,
}

/// The two sessions that need the person: what T1 asks for.
pub const NEEDS_YOU: [&str; 2] = [
    "0a000000-0000-4000-8000-00000000a001",
    "0a000000-0000-4000-8000-00000000a002",
];
/// The discovered sessions: one Claude Code, one Codex.
pub const DISCOVERED: [&str; 2] = [
    "0d000000-0000-4000-8000-00000000d001",
    "0d000000-0000-4000-8000-00000000d002",
];

impl Fixture {
    /// The environment gruntas runs in, on this machine, with no account.
    pub fn env(&self) -> Vec<(String, String)> {
        vec![
            ("HOME".into(), self.home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), self.run.display().to_string()),
            (
                "PATH".into(),
                format!("{}:/usr/bin:/bin", self.bin.display()),
            ),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            ("GRUNTAS_DEVICE_NAME".into(), "seeded-machine".into()),
            (
                "GRUNTAS_TEST_PROCESSES".into(),
                self.processes.display().to_string(),
            ),
        ]
    }

    /// Its daemon, as far as `gruntas status` can tell: the socket held
    /// open. Dropped, the daemon is gone.
    pub fn hold(&self) -> std::os::unix::net::UnixListener {
        let _ = std::fs::remove_file(&self.socket);
        std::os::unix::net::UnixListener::bind(&self.socket).unwrap()
    }
}

/// The seeded machine built under `root`, as of now.
pub fn build(root: &Path) -> Fixture {
    let (home, run, bin) = (root.join("home"), root.join("run"), root.join("bin"));
    for d in [&home, &run, &bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Claude Code and Codex are on the PATH, so their homes are read.
        for name in ["claude", "codex"] {
            std::fs::write(bin.join(name), "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
    }
    std::fs::create_dir_all(home.join(".gruntas")).unwrap();
    let env = {
        let (home, run) = (home.clone(), run.clone());
        move |k: &str| match k {
            "HOME" => home.display().to_string(),
            "XDG_RUNTIME_DIR" => run.display().to_string(),
            _ => String::new(),
        }
    };
    let dir = gruntas_harness::daemon::dir(&env).unwrap();
    let socket = gruntas_harness::daemon::socket(&env).unwrap();
    let now = jiff::Timestamp::now();
    let at = |secs_ago: i64| (now - jiff::SignedDuration::from_secs(secs_ago)).to_string();
    let (mut tasks, mut registry) = (Tasks::default(), Registry::default());
    let mut apply = |a: Activity, when: &str| {
        registry.apply(&a);
        tasks.apply(&a, when);
        if let Activity::TurnEnd { session_id } = &a {
            tasks.turn_end(session_id, false, when);
        }
        if let Activity::Report { session_id, .. } = &a
            && let Some(t) = registry.task(session_id)
        {
            let t = t.clone();
            tasks.take_reported(&t);
        }
    };
    let session = |id: &str, project: &str, harness: PluginHarness| Registration {
        session_id: id.into(),
        harness,
        harness_pid: None,
        config_home: None,
        cwd: None,
        repository: Some(format!("git@github.com:acme/{project}.git")),
        transcript_path: None,
        attendance: None,
    };
    let report =
        |id: &str, state: TaskState, summary: &str, blocked: Option<&str>| Activity::Report {
            session_id: id.into(),
            summary: summary.into(),
            report: Report {
                state: Some(state),
                blocked_on: blocked.map(str::to_string),
                timestamp: String::new(),
                ..Report::default()
            },
        };
    let active = |id: &str| Activity::Active {
        session_id: id.into(),
    };
    // Needs you: a question, and a permission prompt.
    let [q, p] = NEEDS_YOU;
    apply(
        Activity::Register(session(q, "storefront", PluginHarness::Claude)),
        &at(900),
    );
    apply(active(q), &at(600));
    apply(
        report(
            q,
            TaskState::InputRequired,
            "the migration is ready",
            Some("run the migration on staging?"),
        ),
        &at(120),
    );
    apply(
        Activity::Register(session(p, "gruntas", PluginHarness::Claude)),
        &at(900),
    );
    apply(active(p), &at(400));
    apply(
        Activity::PermissionRequest {
            session_id: p.into(),
            tool_name: Some("Bash".into()),
            tool_input: Some(serde_json::json!({"command": "cargo test --workspace"})),
        },
        &at(300),
    );
    // Failed, and Ready.
    let (f, r) = (
        "0f000000-0000-4000-8000-00000000f001",
        "0e000000-0000-4000-8000-00000000e001",
    );
    apply(
        Activity::Register(session(f, "docs", PluginHarness::Codex)),
        &at(7200),
    );
    apply(active(f), &at(5000));
    apply(
        report(f, TaskState::Failed, "the build broke", None),
        &at(3600),
    );
    apply(
        Activity::Register(session(r, "api", PluginHarness::Claude)),
        &at(3600),
    );
    apply(active(r), &at(2000));
    apply(
        Activity::TurnEnd {
            session_id: r.into(),
        },
        &at(840),
    );
    // Quiet: exited two to five days ago.
    for (i, days) in [2, 3, 5].into_iter().enumerate() {
        let id = format!("09000000-0000-4000-8000-00000000900{i}");
        apply(
            Activity::Register(session(&id, "api", PluginHarness::Claude)),
            &at(days * 86400 + 600),
        );
        apply(active(&id), &at(days * 86400 + 300));
        apply(
            Activity::Deregister {
                session_id: id.clone(),
            },
            &at(days * 86400),
        );
    }
    // Running: six, across five projects.
    for (i, project) in ["storefront", "storefront", "gruntas", "api", "web", "infra"]
        .into_iter()
        .enumerate()
    {
        let id = format!("0b000000-0000-4000-8000-00000000b00{i}");
        apply(
            Activity::Register(session(&id, project, PluginHarness::Claude)),
            &at(1800),
        );
        apply(active(&id), &at(30 + 20 * i as i64));
    }
    for (id, title) in [
        (q, "fix the flaky checkout test"),
        (p, "implement the placement list"),
        (f, "rewrite the install page"),
        (r, "bump rails to 8.1"),
    ] {
        tasks.set_title(id, Some(title));
    }
    tasks.save(&dir).unwrap();
    registry.save(&dir).unwrap();
    // Discovered: a Claude Code session and a Codex one, started before
    // gruntas, each with its process.
    let (cc, cx) = (home.join("code/trip1"), home.join("code/infra"));
    for d in [&cc, &cx] {
        std::fs::create_dir_all(d).unwrap();
    }
    let started = now - jiff::SignedDuration::from_secs(3600);
    let projects = home.join(".claude/projects/-code-trip1");
    std::fs::create_dir_all(&projects).unwrap();
    let line = serde_json::json!({"type": "user", "sessionId": DISCOVERED[0], "cwd": cc, "timestamp": (started + jiff::SignedDuration::from_secs(5)).to_string(), "message": {"role": "user", "content": "add points to checkout"}});
    std::fs::write(
        projects.join(format!("{}.jsonl", DISCOVERED[0])),
        format!("{line}\n"),
    )
    .unwrap();
    let sessions = home.join(".codex/sessions/2026/12/14");
    std::fs::create_dir_all(&sessions).unwrap();
    let rollout = [
        serde_json::json!({"timestamp": (started + jiff::SignedDuration::from_secs(5)).to_string(), "type": "session_meta", "payload": {"id": DISCOVERED[1], "timestamp": (started + jiff::SignedDuration::from_secs(5)).to_string(), "cwd": cx}}),
        serde_json::json!({"type": "event_msg", "payload": {"type": "user_message", "message": "tighten the terraform plan"}}),
    ];
    std::fs::write(
        sessions.join(format!(
            "rollout-2026-12-14T10-00-00-{}.jsonl",
            DISCOVERED[1]
        )),
        rollout.iter().map(|l| format!("{l}\n")).collect::<String>(),
    )
    .unwrap();
    let processes = root.join("processes.json");
    let table = serde_json::json!([
        {"pid": 4101, "name": "claude", "cwd": cc, "startedSecondsAgo": 3600},
        {"pid": 4102, "name": "codex", "cwd": cx, "startedSecondsAgo": 3600},
    ]);
    std::fs::write(&processes, table.to_string()).unwrap();
    Fixture {
        root: root.to_path_buf(),
        home,
        run,
        bin,
        processes,
        socket,
    }
}
