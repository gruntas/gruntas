//! KT01: `gruntas hook`'s normalisation, on the payloads Claude Code and
//! Codex send (`fixtures/hooks/`), and the activity frame it sends, against
//! a daemon and against one too old to know it.

#![cfg(unix)]

#[path = "common/scratch.rs"]
mod scratch;

use gruntas_harness::hook::{self, Context, HookEvent, Session};
use gruntas_harness::protocol::{Activity, Attendance, PluginHarness, Registration, UsageWindow};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::{Duration, Instant};

fn fixture(harness: &str, event: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hooks")
        .join(harness)
        .join(format!("{event}.json"));
    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
}

fn normalised(h: PluginHarness, event: &str) -> HookEvent {
    let word = match h {
        PluginHarness::Claude => "claude",
        PluginHarness::Codex => "codex",
        PluginHarness::Pi => "pi",
    };
    hook::normalise(h, event, &fixture(word, event))
        .unwrap()
        .unwrap_or_else(|| panic!("{word} {event} normalised to nothing"))
}

const CLAUDE: &str = "2965e294-a0d4-4f50-9a48-0c9b4d0aca11";
const CODEX: &str = "019a8f3e-6c1d-7b42-9e0a-3f5d2c7b8a91";
const PI: &str = "0198b2f4-3c6e-7a10-8d2e-5f4a9c1b7e63";

fn claude_session() -> Session {
    Session {
        id: CLAUDE.into(),
        cwd: Some("/home/user/repo".into()),
        transcript_path: Some(format!(
            "/home/user/.claude/projects/-home-user-repo/{CLAUDE}.jsonl"
        )),
    }
}

fn codex_session(transcript: bool) -> Session {
    let t =
        format!("/home/user/.codex/sessions/2026/11/23/rollout-2026-11-23T07-40-00-{CODEX}.jsonl");
    Session {
        id: CODEX.into(),
        cwd: Some("/home/user/repo".into()),
        transcript_path: transcript.then_some(t),
    }
}

#[test]
fn kt01_claude_codes_payloads_normalise_to_one_event_each() {
    let c = PluginHarness::Claude;
    assert_eq!(
        normalised(c, "SessionStart"),
        HookEvent::SessionStart {
            session: claude_session(),
            source: Some("startup".into())
        }
    );
    assert_eq!(
        normalised(c, "SessionEnd"),
        HookEvent::SessionEnd {
            session: claude_session()
        }
    );
    assert_eq!(
        normalised(c, "PreToolUse"),
        HookEvent::ToolStart {
            session: claude_session(),
            tool_call_id: "toolu_01HTh5vFPUMgCcLz8rj6s46g".into(),
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": "echo hi", "description": "Print hi via echo"})
        }
    );
    assert_eq!(
        normalised(c, "PostToolUse"),
        HookEvent::ToolEnd {
            session: claude_session(),
            tool_call_id: "toolu_01HTh5vFPUMgCcLz8rj6s46g".into(),
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": "echo hi", "description": "Print hi via echo"})
        }
    );
    assert_eq!(
        normalised(c, "Stop"),
        HookEvent::Stop {
            session: claude_session(),
            active: false
        }
    );
    assert_eq!(
        normalised(c, "usage"),
        HookEvent::Usage {
            config_home: "/home/user/.claude".into(),
            windows: vec![
                UsageWindow {
                    kind: "fiveHour".into(),
                    used_percent: 37.5,
                    resets_at_ms: Some(1_795_430_000_000)
                },
                UsageWindow {
                    kind: "sevenDay".into(),
                    used_percent: 12.0,
                    resets_at_ms: Some(1_795_900_000_000)
                }
            ]
        }
    );
}

#[test]
fn kt01_codexs_payloads_normalise_to_the_same_events() {
    let x = PluginHarness::Codex;
    assert_eq!(
        normalised(x, "SessionStart"),
        HookEvent::SessionStart {
            session: codex_session(true),
            source: Some("startup".into())
        }
    );
    // Codex may send a null transcript path.
    assert_eq!(
        normalised(x, "SessionEnd"),
        HookEvent::SessionEnd {
            session: codex_session(false)
        }
    );
    assert_eq!(
        normalised(x, "PreToolUse"),
        HookEvent::ToolStart {
            session: codex_session(true),
            tool_call_id: "call_Xq3mB7rT2kLp9vNw".into(),
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": "cargo test"})
        }
    );
    assert_eq!(
        normalised(x, "PostToolUse"),
        HookEvent::ToolEnd {
            session: codex_session(true),
            tool_call_id: "call_Xq3mB7rT2kLp9vNw".into(),
            tool_name: "Bash".into(),
            input: serde_json::json!({"command": "cargo test"})
        }
    );
    assert_eq!(
        normalised(x, "Stop"),
        HookEvent::Stop {
            session: codex_session(true),
            active: false
        }
    );
}

fn pi_session() -> Session {
    Session {
        id: PI.into(),
        cwd: Some("/home/user/repo".into()),
        transcript_path: Some(format!(
            "/home/user/.pi/agent/sessions/--home-user-repo--/2026-11-25T14-00-00-000Z_{PI}.jsonl"
        )),
    }
}

/// PI01: the pi extension's payloads (Claude-shaped, `fixtures/hooks/pi/`)
/// normalise to the events Claude Code's do, and register as harness pi.
#[test]
fn pi01_the_pi_extensions_payloads_normalise_to_the_same_events() {
    let p = PluginHarness::Pi;
    assert_eq!(hook::harness("pi"), Some(p));
    assert_eq!(
        normalised(p, "SessionStart"),
        HookEvent::SessionStart {
            session: pi_session(),
            source: Some("startup".into())
        }
    );
    assert_eq!(
        normalised(p, "SessionEnd"),
        HookEvent::SessionEnd {
            session: pi_session()
        }
    );
    let (call, input) = (
        "toolu_01PiBashCall7Hq2".to_string(),
        serde_json::json!({"command": "cargo test"}),
    );
    assert_eq!(
        normalised(p, "PreToolUse"),
        HookEvent::ToolStart {
            session: pi_session(),
            tool_call_id: call.clone(),
            tool_name: "Bash".into(),
            input: input.clone()
        }
    );
    for end in ["PostToolUse", "PostToolUseFailure"] {
        assert_eq!(
            normalised(p, end),
            HookEvent::ToolEnd {
                session: pi_session(),
                tool_call_id: call.clone(),
                tool_name: "Bash".into(),
                input: input.clone()
            },
            "{end}"
        );
    }
    assert_eq!(
        normalised(p, "Stop"),
        HookEvent::Stop {
            session: pi_session(),
            active: false
        }
    );
    assert!(
        matches!(normalised(p, "usage"), HookEvent::Usage { ref config_home, ref windows } if config_home == "/home/user/.claude" && windows.len() == 2)
    );
    let ctx = Context {
        harness_pid: Some(7),
        config_home: Some("/home/user/.pi/agent".into()),
        heavy: gruntas_harness::builds::BuildsConfig::default().heavy_list(),
        ..Context::default()
    };
    assert_eq!(
        hook::to_activity(p, &normalised(p, "SessionStart"), &ctx),
        Some(Activity::Register(Registration {
            session_id: PI.into(),
            harness: p,
            harness_pid: Some(7),
            config_home: Some("/home/user/.pi/agent".into()),
            cwd: Some("/home/user/repo".into()),
            repository: None,
            transcript_path: pi_session().transcript_path,
            attendance: None
        }))
    );
    assert_eq!(
        hook::to_activity(p, &normalised(p, "PreToolUse"), &ctx),
        Some(Activity::HeavyStart {
            session_id: PI.into(),
            tool_call_id: call.clone()
        })
    );
    assert_eq!(
        hook::to_activity(p, &normalised(p, "PostToolUseFailure"), &ctx),
        Some(Activity::HeavyEnd {
            session_id: PI.into(),
            tool_call_id: call,
            prompt: None
        })
    );
    // pi names an MCP server's tool `mcp__<server>__<tool>`: the report.
    let report = HookEvent::ToolEnd {
        session: pi_session(),
        tool_call_id: "t".into(),
        tool_name: "mcp__gruntas__gruntas_report".into(),
        input: serde_json::json!({}),
    };
    assert_eq!(hook::to_activity(p, &report, &ctx), None);
}

#[test]
fn kt01_a_payload_missing_its_session_or_tool_call_is_an_error_not_a_guess() {
    assert!(
        hook::normalise(
            PluginHarness::Claude,
            "SessionStart",
            &serde_json::json!({"cwd": "/r"})
        )
        .is_err()
    );
    assert!(
        hook::normalise(
            PluginHarness::Codex,
            "PreToolUse",
            &serde_json::json!({"session_id": "s", "cwd": "/r"})
        )
        .is_err()
    );
}

#[test]
fn kt01_session_start_registers_and_session_end_deregisters() {
    let ctx = Context {
        harness_pid: Some(7),
        config_home: Some("/home/user/.claude".into()),
        attendance: Some(Attendance::Attended),
        heavy: gruntas_harness::builds::BuildsConfig::default().heavy_list(),
    };
    let c = PluginHarness::Claude;
    assert_eq!(
        hook::to_activity(c, &normalised(c, "SessionStart"), &ctx),
        Some(Activity::Register(Registration {
            session_id: CLAUDE.into(),
            harness: c,
            harness_pid: Some(7),
            config_home: Some("/home/user/.claude".into()),
            cwd: Some("/home/user/repo".into()),
            repository: None,
            transcript_path: claude_session().transcript_path,
            attendance: Some(Attendance::Attended)
        }))
    );
    assert_eq!(
        hook::to_activity(
            PluginHarness::Codex,
            &normalised(PluginHarness::Codex, "SessionEnd"),
            &ctx
        ),
        Some(Activity::Deregister {
            session_id: CODEX.into()
        })
    );
    // A tool call off the heavy list (`echo hi`) is plain activity as it
    // starts (SL04); its end is work the agent has not reported (SL03).
    assert_eq!(
        hook::to_activity(c, &normalised(c, "PreToolUse"), &ctx),
        Some(Activity::Active {
            session_id: CLAUDE.into()
        })
    );
    // TG05 (D12): Claude Code's call's end names the prompt it may have
    // had (`permission::call_key`); Codex's names none.
    let ended = normalised(c, "PostToolUse");
    let HookEvent::ToolEnd {
        tool_name, input, ..
    } = &ended
    else {
        panic!("{ended:?}")
    };
    let prompt = gruntas_client::permission::call_key(CLAUDE, tool_name, input);
    assert_eq!(
        hook::to_activity(c, &ended, &ctx),
        Some(Activity::ToolEnd {
            session_id: CLAUDE.into(),
            prompt: Some(prompt),
            dir: Some("/home/user/repo".into())
        })
    );
    assert_eq!(
        hook::to_activity(PluginHarness::Codex, &ended, &ctx),
        Some(Activity::ToolEnd {
            session_id: CLAUDE.into(),
            prompt: None,
            dir: Some("/home/user/repo".into())
        })
    );
}

/// SL03: the report tool's own call is the report, not work to report.
#[test]
fn sl03_the_report_tools_own_call_is_not_unreported_work() {
    let c = PluginHarness::Claude;
    for name in [
        "mcp__plugin_gruntas_gruntas__gruntas_report",
        "gruntas_report",
        "gruntas.gruntas_report",
        "gruntas/gruntas_report",
    ] {
        let ev = HookEvent::ToolEnd {
            session: claude_session(),
            tool_call_id: "t".into(),
            tool_name: name.into(),
            input: serde_json::json!({ "summary": "s" }),
        };
        assert_eq!(
            hook::to_activity(c, &ev, &Context::default()),
            None,
            "{name}"
        );
    }
    for name in [
        "mcp__other__not_gruntas_report_x",
        "mcp__other__my_gruntas_report",
    ] {
        let ev = HookEvent::ToolEnd {
            session: claude_session(),
            tool_call_id: "t".into(),
            tool_name: name.into(),
            input: serde_json::json!({}),
        };
        assert!(
            matches!(hook::to_activity(c, &ev, &Context::default()), Some(Activity::ToolEnd { session_id, prompt: Some(_), .. }) if session_id == CLAUDE),
            "{name}"
        );
    }
    let mut active: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/hooks/claude/Stop.json"),
        )
        .unwrap(),
    )
    .unwrap();
    active["stop_hook_active"] = true.into();
    assert_eq!(
        hook::normalise(c, "Stop", &active).unwrap(),
        Some(HookEvent::Stop {
            session: claude_session(),
            active: true
        })
    );
}

/// SL04: a permission prompt is told as one, a refused permission as plain
/// activity.
#[test]
fn sl04_a_permission_request_and_a_denial_are_told() {
    let c = PluginHarness::Claude;
    let ctx = Context::default();
    let input = serde_json::json!({ "command": "rm -rf build", "description": "Remove the build directory" });
    assert_eq!(
        normalised(c, "PermissionRequest"),
        HookEvent::PermissionRequest {
            session: claude_session(),
            tool_name: Some("Bash".into()),
            input: Some(input.clone())
        }
    );
    assert_eq!(
        hook::to_activity(c, &normalised(c, "PermissionRequest"), &ctx),
        Some(Activity::PermissionRequest {
            session_id: CLAUDE.into(),
            tool_name: Some("Bash".into()),
            tool_input: Some(input)
        })
    );
    // TG05 (D12): Claude Code's prompts only are held, so only its hook
    // tells the tool.
    let pi = hook::to_activity(PluginHarness::Pi, &normalised(c, "PermissionRequest"), &ctx);
    assert_eq!(
        pi,
        Some(Activity::PermissionRequest {
            session_id: CLAUDE.into(),
            tool_name: None,
            tool_input: None
        })
    );
    assert_eq!(
        hook::to_activity(c, &normalised(c, "PermissionDenied"), &ctx),
        Some(Activity::Active {
            session_id: CLAUDE.into()
        })
    );
}

/// KT03: a heavy command's start and end, and the turn's end, as the
/// daemon is told them; the list is config.json's when it sets one.
#[test]
fn kt03_heavy_tool_calls_and_the_turns_end_are_told() {
    let x = PluginHarness::Codex;
    let ctx = Context {
        heavy: gruntas_harness::builds::BuildsConfig::default().heavy_list(),
        ..Context::default()
    };
    let call = "call_Xq3mB7rT2kLp9vNw".to_string();
    assert_eq!(
        hook::to_activity(x, &normalised(x, "PreToolUse"), &ctx),
        Some(Activity::HeavyStart {
            session_id: CODEX.into(),
            tool_call_id: call.clone()
        })
    );
    assert_eq!(
        hook::to_activity(x, &normalised(x, "PostToolUse"), &ctx),
        Some(Activity::HeavyEnd {
            session_id: CODEX.into(),
            tool_call_id: call,
            prompt: None
        })
    );
    assert_eq!(
        hook::to_activity(x, &normalised(x, "Stop"), &ctx),
        Some(Activity::TurnEnd {
            session_id: CODEX.into()
        })
    );
    // `cargo test` is not on a list that names only `make`.
    let make_only = Context {
        heavy: vec!["make".into()],
        ..Context::default()
    };
    let active = Some(Activity::Active {
        session_id: CODEX.into(),
    });
    assert_eq!(
        hook::to_activity(x, &normalised(x, "PreToolUse"), &make_only),
        active
    );
    // A tool without a command is never heavy.
    let read = HookEvent::ToolStart {
        session: codex_session(true),
        tool_call_id: "t".into(),
        tool_name: "Read".into(),
        input: serde_json::json!({"file_path": "cargo test"}),
    };
    assert_eq!(hook::to_activity(x, &read, &ctx), active);

    let root = scratch::root("hook-heavy-list");
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".gruntas")).unwrap();
    let env = |k: &str| {
        if k == "HOME" {
            home.display().to_string()
        } else {
            String::new()
        }
    };
    assert!(
        hook::heavy_list(&env).contains(&"cargo test".to_string()),
        "the default with no config"
    );
    std::fs::write(
        home.join(".gruntas/config.json"),
        r#"{"builds": {"heavy": ["just ci"]}}"#,
    )
    .unwrap();
    assert_eq!(hook::heavy_list(&env), ["just ci"]);
    std::fs::write(
        home.join(".gruntas/config.json"),
        r#"{"builds": {"heavy": "make"}}"#,
    )
    .unwrap();
    assert!(
        hook::heavy_list(&env).contains(&"make".to_string()),
        "a list that is not one is the default"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A daemon too old to know `activity`: it welcomes, skips the line it
/// cannot read, and closes once the client has.
fn old_daemon(socket: &Path) -> std::thread::JoinHandle<()> {
    let l = std::os::unix::net::UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut w = s.try_clone().unwrap();
        w.write_all(b"{\"type\":\"welcome\",\"protocolVersion\":3,\"krowkVersion\":\"old\",\"pid\":1,\"epoch\":1}\n").unwrap();
        for _ in BufReader::new(s).lines() {}
    })
}

#[test]
fn kt01_a_daemon_that_does_not_know_the_frame_is_given_up_on_at_once() {
    let root = scratch::root("hook-old");
    let socket = root.join("s.sock");
    let t = old_daemon(&socket);
    let at = Instant::now();
    let e = hook::send(
        &socket,
        "/r",
        "t",
        Activity::Deregister {
            session_id: "s".into(),
        },
    )
    .unwrap_err();
    assert!(
        at.elapsed() < Duration::from_millis(500),
        "{:?}",
        at.elapsed()
    );
    assert!(e.contains("closed without answering"), "{e}");
    t.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn kt01_no_daemon_is_an_error_at_once() {
    let root = scratch::root("hook-none");
    let at = Instant::now();
    assert!(
        hook::send(
            &root.join("s.sock"),
            "/r",
            "t",
            Activity::Deregister {
                session_id: "s".into()
            }
        )
        .is_err()
    );
    assert!(at.elapsed() < Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(&root);
}

/// TG05 (the Telegram spec, D12, R-TG-11): a Claude Code permission prompt
/// held for the phone.
mod held {
    use super::*;
    use gruntas_client::approval::{Act, ApprovalKey};
    use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
    use gruntas_client::e2e::{DeviceKey, SigningKey};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::lists::{Choice, DecisionState, Refusal};
    use gruntas_client::permission::{self, input_hash};
    use gruntas_client::protocol::{Origin, OriginKind, ServerFrame};
    use gruntas_harness::daemon::held::{self, Held};
    use gruntas_harness::daemon::lists::Store;
    use gruntas_harness::sync::lists::{StepUp, answer_with};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    const SESSION: &str = "2965e294-a0d4-4f50-9a48-0c9b4d0aca11";
    const EPOCH: u64 = 4;

    /// A machine whose daemon keeps its lists in `dir`, its config beside
    /// `sessions` naming `permissions`, at remote full with the phone's
    /// approval key pinned; the phone on its device list.
    struct World {
        root: PathBuf,
        dir: PathBuf,
        sessions: PathBuf,
        key: ApprovalKey,
        up: StepUp,
    }

    fn world(name: &str, permissions: &str) -> World {
        let root = scratch::root(&format!("held-{name}"));
        std::fs::create_dir_all(root.join("run")).unwrap();
        let dir = gruntas_harness::daemon::dir(&env(&root)).unwrap();
        let sessions = root.join("home/sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let (machine, machine_signing, phone) = (
            DeviceKey::generate(),
            SigningKey::generate(),
            DeviceKey::generate(),
        );
        let subject = |kind, name: &str, d: &DeviceKey, s: &SigningKey| Subject {
            kind,
            name: name.into(),
            os: "iOS".into(),
            device: d.public(),
            signing: s.public(),
        };
        let (chain, first) = Chain::start(
            subject(Kind::Device, "box", &machine, &machine_signing),
            &machine_signing,
            None,
            1,
        )
        .unwrap();
        let (chain, _) = chain
            .batch(
                &first.newest,
                vec![Change::Add(subject(
                    Kind::Browser,
                    "Telegram on iPhone",
                    &phone,
                    &SigningKey::generate(),
                ))],
                machine.id(),
                &machine_signing,
                1,
            )
            .unwrap();
        let key = ApprovalKey::from_seed(&[3; 32]).unwrap();
        let config = serde_json::json!({ "remote": "full", "permissionPrompts": permissions, "approvalPins": [{ "device": phone.id().to_string(), "fingerprint": key.fingerprint() }] });
        std::fs::write(root.join("home/config.json"), config.to_string()).unwrap();
        World {
            root,
            dir,
            sessions,
            key,
            up: StepUp {
                machine: "box".into(),
                epoch: EPOCH,
                chain,
                from: phone.id(),
            },
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// The hook's environment: its daemon's directory under `root/run`,
    /// its home `root/home`.
    fn env(root: &Path) -> impl Fn(&str) -> String + '_ {
        move |k: &str| match k {
            "XDG_RUNTIME_DIR" => root.join("run").display().to_string(),
            "GRUNTAS_HOME" => root.join("home").display().to_string(),
            _ => String::new(),
        }
    }

    fn input() -> Value {
        fixture("claude", "PermissionRequest")["tool_input"].clone()
    }

    impl World {
        fn hold(&self, tool: &str, input: &Value) -> Option<String> {
            held::open(
                &self.dir,
                &self.sessions,
                SESSION,
                tool,
                input,
                Some(Attendance::Unattended),
                Some("https://github.com/acme/app.git"),
                jiff::Timestamp::now(),
            )
            .unwrap()
        }

        fn answer(
            &self,
            id: &str,
            choice: &str,
            origin: Origin,
            approve: Option<&Value>,
        ) -> Result<(), Refusal> {
            let approval = approve.map(|i| {
                self.key
                    .approve(
                        &Act::Permission {
                            input_hash: input_hash(SESSION, "Bash", i).unwrap(),
                        },
                        EPOCH,
                    )
                    .unwrap()
            });
            let request = DecideRequest {
                decision: id.into(),
                choice: Choice::Option(choice.into()),
                origin,
                approval,
            };
            answer_with(
                &self.dir,
                &self.sessions,
                "usr_person",
                "phone",
                &request,
                jiff::Timestamp::now(),
                Some(&self.up),
                |_| Ok(()),
            )
            .unwrap()
            .map(|_| ())
        }

        fn wait(&self, id: &str, for_: Duration) -> Held {
            held::wait(
                &self.dir,
                id,
                Instant::now() + for_,
                Duration::from_millis(20),
                &AtomicBool::new(false),
            )
        }

        fn state(&self, id: &str) -> DecisionState {
            Store::read(&self.dir, jiff::Timestamp::now())
                .unwrap()
                .decision(id)
                .unwrap()
                .state
        }
    }

    fn person() -> Origin {
        Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: Some("phone".into()),
            attendance: None,
            via: Some("telegram".into()),
        }
    }

    /// The hook's stdout: the decision alone, never an updated input,
    /// updated permissions or an "always" rule.
    fn behavior(out: &str) -> String {
        let v: Value = serde_json::from_str(out).unwrap();
        let o = &v["hookSpecificOutput"];
        assert_eq!(o["hookEventName"], "PermissionRequest");
        let keys: Vec<&String> = o["decision"].as_object().unwrap().keys().collect();
        assert!(
            keys.iter().all(|k| *k == "behavior" || *k == "message"),
            "{out}"
        );
        assert!(!out.contains("updated") && !out.contains("always"), "{out}");
        o["decision"]["behavior"].as_str().unwrap().into()
    }

    /// A daemon that holds a `PermissionRequest` as the real one does
    /// (`held::open`) and answers the hook with the decision to wait on.
    fn daemon(w: &World, socket: &Path) -> std::thread::JoinHandle<()> {
        let l = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let (dir, sessions) = (w.dir.clone(), w.sessions.clone());
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut out = s.try_clone().unwrap();
            for line in BufReader::new(s).lines() {
                let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
                if v["type"] != "activity" {
                    continue;
                }
                let a: Activity = serde_json::from_value(v["activity"].clone()).unwrap();
                let Activity::PermissionRequest {
                    session_id,
                    tool_name: Some(tool),
                    tool_input,
                } = a
                else {
                    panic!("{a:?}")
                };
                let hold = held::open(
                    &dir,
                    &sessions,
                    &session_id,
                    &tool,
                    &tool_input.unwrap(),
                    None,
                    None,
                    jiff::Timestamp::now(),
                )
                .unwrap();
                let frame = ServerFrame::Activity {
                    id: 1,
                    error: None,
                    task: None,
                    report_due: false,
                    list: None,
                    answered: Vec::new(),
                    renewed: false,
                    hold,
                };
                writeln!(out, "{}", serde_json::to_string(&frame).unwrap()).unwrap();
                break;
            }
        })
    }

    /// The hook run on Claude Code's payload against `daemon`, holding up
    /// to `hold`, a person answering `answer` (`choice`, approved or not)
    /// once the decision is open: its stdout, whether it held, how long.
    fn hook_run(
        w: &World,
        hold: Duration,
        answer: Option<(&'static str, bool)>,
    ) -> (Option<String>, bool, Duration) {
        let env = env(&w.root);
        let socket = gruntas_harness::daemon::socket(&env).unwrap();
        let t = daemon(w, &socket);
        let held = std::cell::Cell::new(false);
        let payload = serde_json::to_vec(&fixture("claude", "PermissionRequest")).unwrap();
        let args = ["claude".to_string(), "PermissionRequest".to_string()];
        let (out, took) = std::thread::scope(|s| {
            if let Some((choice, approved)) = answer {
                s.spawn(move || {
                    let id = loop {
                        if let Some(d) =
                            Store::read(&w.dir, jiff::Timestamp::now())
                                .ok()
                                .and_then(|s| {
                                    s.decisions()
                                        .iter()
                                        .find(|d| d.permission.is_some())
                                        .cloned()
                                })
                        {
                            break d.id;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    };
                    w.answer(&id, choice, person(), approved.then(input).as_ref())
                        .unwrap();
                });
            }
            let at = Instant::now();
            let (out, why) = hook::run_holding(
                &args,
                payload.as_slice(),
                &env,
                "t",
                &|| held.set(true),
                &AtomicBool::new(false),
                hold,
            );
            assert_eq!(why, None);
            (out, at.elapsed())
        });
        t.join().unwrap();
        (out, held.get(), took)
    }

    /// D12: held, a person's Deny on the phone is the hook's deny, and the
    /// decision is applied.
    #[test]
    fn tg05_a_held_prompt_answered_deny_returns_deny() {
        let w = world("deny", "deny");
        let (out, held, _) = hook_run(&w, Duration::from_secs(20), Some((permission::DENY, false)));
        assert!(held);
        assert_eq!(behavior(&out.unwrap()), "deny");
        let s = Store::read(&w.dir, jiff::Timestamp::now()).unwrap();
        let d = s
            .decisions()
            .iter()
            .find(|d| d.permission.is_some())
            .unwrap();
        assert_eq!(
            (d.state, d.kind.as_deref(), d.reversible),
            (DecisionState::Applied, Some("permission"), false)
        );
        assert_eq!(
            d.options
                .iter()
                .map(|o| (o.id.as_str(), o.label.as_str()))
                .collect::<Vec<_>>(),
            [
                (permission::ALLOW, "Allow once"),
                (permission::DENY, "Deny")
            ]
        );
        assert_eq!(
            d.list,
            format!("{}{SESSION}", permission::LIST_PREFIX),
            "the session's own permissions list"
        );
        assert_eq!(
            d.permission.as_ref().unwrap().input.as_ref(),
            Some(&input()),
            "the whole input, in its sealed field"
        );
    }

    /// D12: held under `allow`, a person's Allow with an approval over the
    /// prompt's input hash is the hook's allow; the same approval is spent,
    /// so it allows no second prompt.
    #[test]
    fn tg05_a_held_prompt_allowed_with_a_valid_approval_returns_allow_once() {
        let w = world("allow", "allow");
        let (out, held, _) = hook_run(&w, Duration::from_secs(20), Some((permission::ALLOW, true)));
        assert!(held);
        assert_eq!(behavior(&out.unwrap()), "allow");
        // The same prompt again, the same approval: refused.
        let id = w.hold("Bash", &input()).unwrap();
        let again = w
            .answer(&id, permission::ALLOW, person(), Some(&input()))
            .unwrap_err();
        assert!(again.to_string().contains("used already"), "{again}");
        // However its hex is cased.
        let mut upper = w
            .key
            .approve(
                &Act::Permission {
                    input_hash: input_hash(SESSION, "Bash", &input()).unwrap(),
                },
                EPOCH,
            )
            .unwrap();
        upper.signature = upper.signature.to_ascii_uppercase();
        let request = DecideRequest {
            decision: id.clone(),
            choice: Choice::Option(permission::ALLOW.into()),
            origin: person(),
            approval: Some(upper),
        };
        let again = answer_with(
            &w.dir,
            &w.sessions,
            "usr_person",
            "phone",
            &request,
            jiff::Timestamp::now(),
            Some(&w.up),
            |_| Ok(()),
        )
        .unwrap()
        .unwrap_err();
        assert!(again.to_string().contains("used already"), "{again}");
        assert_eq!(
            w.state(&id),
            DecisionState::Open,
            "a refused Allow saves nothing"
        );
    }

    /// D12: an Allow approved over another input, an Allow with no
    /// approval, and any Allow under `deny`, are refused; the decision
    /// stays open, and a Deny still lands.
    #[test]
    fn tg05_an_allow_over_another_input_or_under_deny_is_refused() {
        let w = world("refused", "allow");
        let id = w.hold("Bash", &input()).unwrap();
        let mut other = input();
        other["command"] = "rm -rf ~".into();
        assert_eq!(
            w.answer(&id, permission::ALLOW, person(), Some(&other))
                .unwrap_err()
                .code(),
            "approval_invalid"
        );
        assert_eq!(
            w.answer(&id, permission::ALLOW, person(), None)
                .unwrap_err()
                .code(),
            "not_permitted"
        );
        assert_eq!(w.state(&id), DecisionState::Open);
        // Only a person: an agent, or the assistant, is refused `person_only`.
        let agent = Origin {
            kind: OriginKind::Agent,
            session_id: Some(SESSION.into()),
            ..person()
        };
        let assistant = Origin {
            role: Some(gruntas_client::protocol::OriginRole::Assistant),
            ..agent.clone()
        };
        for (origin, approve) in [
            (agent.clone(), None),
            (agent, Some(&input())),
            (assistant, None),
        ] {
            assert_eq!(
                w.answer(&id, permission::DENY, origin.clone(), approve)
                    .unwrap_err()
                    .code(),
                "person_only"
            );
            assert_eq!(
                w.answer(&id, permission::ALLOW, origin, approve)
                    .unwrap_err()
                    .code(),
                "person_only"
            );
        }
        let w = world("under-deny", "deny");
        let id = w.hold("Bash", &input()).unwrap();
        let e = w
            .answer(&id, permission::ALLOW, person(), Some(&input()))
            .unwrap_err();
        assert!(
            e.code() == "not_permitted"
                && e.to_string()
                    .contains("permissions on this machine is deny"),
            "{e}"
        );
        assert_eq!(w.state(&id), DecisionState::Open);
        w.answer(&id, permission::DENY, person(), None).unwrap();
        assert_eq!(w.wait(&id, Duration::from_secs(5)), Held::Deny);
    }

    /// D12: unanswered, the hold ends at its time (540 s in the plugin)
    /// with nothing returned, and the decision is withdrawn; a prompt the
    /// session's own dialog answered first is withdrawn as its next
    /// activity arrives, and the hook returns nothing.
    #[test]
    fn tg05_unanswered_the_hook_falls_through_with_nothing_and_withdraws() {
        assert_eq!(held::HOLD, Duration::from_secs(540));
        let w = world("fall-through", "allow");
        let (out, held, took) = hook_run(&w, Duration::from_millis(400), None);
        assert!(held);
        assert_eq!(out, None, "Claude Code's own handling stands");
        assert!(took >= Duration::from_millis(400), "{took:?}");
        let s = Store::read(&w.dir, jiff::Timestamp::now()).unwrap();
        assert_eq!(s.decisions()[0].state, DecisionState::Withdrawn);
        // The session's own dialog answered: the end of that call (as the
        // hook names it) withdraws it; another call's end does not. So for
        // an input over 16 KB, and for AskUserQuestion, whose dialog writes
        // its answers into the input.
        let ended = |tool: &str, input: &Value| match hook::to_activity(
            PluginHarness::Claude,
            &HookEvent::ToolEnd {
                session: claude_session(),
                tool_call_id: "t".into(),
                tool_name: tool.into(),
                input: input.clone(),
            },
            &Context::default(),
        ) {
            Some(Activity::ToolEnd {
                prompt: Some(p), ..
            }) => p,
            other => panic!("{other:?}"),
        };
        let big = serde_json::json!({ "file_path": "/r/a", "content": "x".repeat(permission::MAX_INPUT) });
        let question = serde_json::json!({ "questions": [{ "question": "Which?" }] });
        let answered = serde_json::json!({ "questions": [{ "question": "Which?" }], "answers": { "Which?": "A" } });
        for (tool, held_with, ran_with) in [
            ("Bash", input(), input()),
            ("Write", big.clone(), big),
            ("AskUserQuestion", question, answered),
            (
                "ExitPlanMode",
                serde_json::json!({ "plan": "a" }),
                serde_json::json!({ "plan": "a" }),
            ),
            (
                "Bash",
                serde_json::json!({ "b": 1, "a": 2 }),
                serde_json::json!({ "a": 2, "b": 1 }),
            ),
        ] {
            let id = w.hold(tool, &held_with).unwrap();
            assert!(
                held::withdraw(
                    &w.dir,
                    SESSION,
                    Some(&ended("Bash", &serde_json::json!({ "command": "ls" }))),
                    jiff::Timestamp::now()
                )
                .is_empty(),
                "{tool}"
            );
            assert_eq!(w.state(&id), DecisionState::Open);
            assert_eq!(
                held::withdraw(
                    &w.dir,
                    SESSION,
                    Some(&ended(tool, &ran_with)),
                    jiff::Timestamp::now()
                ),
                std::slice::from_ref(&id),
                "{tool}"
            );
        }
        let id = w.hold("Bash", &input()).unwrap();
        assert_eq!(
            held::withdraw(&w.dir, SESSION, None, jiff::Timestamp::now()),
            std::slice::from_ref(&id),
            "the turn's end"
        );
        assert_eq!(w.wait(&id, Duration::from_secs(5)), Held::Nothing);
        assert_eq!(
            w.answer(&id, permission::DENY, person(), None)
                .unwrap_err()
                .code(),
            "decision_closed"
        );
    }

    /// D12: ExitPlanMode, AskUserQuestion and an input over 16 KB can only
    /// be denied, whatever approval comes with an Allow.
    #[test]
    fn tg05_the_excluded_tools_and_large_inputs_are_deny_only() {
        let w = world("excluded", "allow");
        let big = serde_json::json!({ "file_path": "/r/a", "content": "x".repeat(permission::MAX_INPUT) });
        for (tool, input) in [
            ("ExitPlanMode", serde_json::json!({ "plan": "do it" })),
            ("AskUserQuestion", serde_json::json!({ "questions": [] })),
            ("Write", big),
        ] {
            let id = w.hold(tool, &input).unwrap();
            let e = w
                .answer(&id, permission::ALLOW, person(), Some(&input))
                .unwrap_err();
            assert!(e.to_string().contains("can only be denied"), "{tool}: {e}");
            w.answer(&id, permission::DENY, person(), None).unwrap();
            assert_eq!(w.wait(&id, Duration::from_secs(5)), Held::Deny, "{tool}");
        }
    }

    /// D12: with `permissions` off (the default) the daemon holds nothing
    /// and the hook returns at once, as before.
    #[test]
    fn tg05_with_the_setting_off_the_hook_returns_at_once() {
        let w = world("off", "off");
        let (out, held, took) = hook_run(&w, Duration::from_secs(20), None);
        assert!(!held && out.is_none());
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert!(
            Store::read(&w.dir, jiff::Timestamp::now())
                .unwrap()
                .decisions()
                .is_empty()
        );
        std::fs::write(w.root.join("home/config.json"), "{}").unwrap();
        assert_eq!(w.hold("Bash", &input()), None, "off by default");
    }
}

/// FL07: a session's start context tells the agent of the other machines,
/// from the view the daemon keeps beside its socket, in the shape Claude
/// Code and Codex both read; nothing when the daemon does not answer.
mod fleet {
    use super::*;
    use gruntas_harness::sync::fleet_view::{self, Machine, View};
    use std::path::PathBuf;

    fn env(root: &Path) -> impl Fn(&str) -> String + '_ {
        move |k: &str| match k {
            "XDG_RUNTIME_DIR" => root.join("run").display().to_string(),
            "GRUNTAS_HOME" => root.join("home").display().to_string(),
            _ => String::new(),
        }
    }

    /// A daemon that answers one registration.
    fn daemon(socket: &Path) -> std::thread::JoinHandle<()> {
        let l = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut out = s.try_clone().unwrap();
            for line in BufReader::new(s).lines() {
                let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
                if v["type"] == "activity" {
                    assert_eq!(v["activity"]["type"], "register", "{v}");
                    writeln!(out, "{}", serde_json::json!({"type": "activity", "id": 1})).unwrap();
                    break;
                }
            }
        })
    }

    /// A repository of origin `github.com/acme/app` in `root/repo`, and the
    /// daemon's view of `machines` in its directory.
    fn world(name: &str, machines: Vec<Machine>) -> (PathBuf, PathBuf) {
        let root = scratch::root(&format!("fl07-{name}"));
        std::fs::create_dir_all(root.join("run")).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q"][..],
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let dir = gruntas_harness::daemon::dir(&env(&root)).unwrap();
        fleet_view::write(
            &dir,
            &View {
                at_ms: jiff::Timestamp::now().as_millisecond(),
                machines,
            },
        )
        .unwrap();
        (root, repo)
    }

    fn start(root: &Path, repo: &Path, harness: &str, answer: bool) -> Option<Value> {
        let env = env(root);
        let socket = gruntas_harness::daemon::socket(&env).unwrap();
        let _ = std::fs::remove_file(&socket);
        let t = if answer {
            daemon(&socket)
        } else {
            old_daemon(&socket)
        };
        let mut payload = fixture(harness, "SessionStart");
        payload["cwd"] = Value::String(repo.display().to_string());
        let (out, _) = hook::run(
            &[harness.to_string(), "SessionStart".to_string()],
            serde_json::to_vec(&payload).unwrap().as_slice(),
            &env,
            "t",
        );
        t.join().unwrap();
        out.map(|o| serde_json::from_str(&o).unwrap())
    }

    fn context(out: &Value) -> &str {
        assert_eq!(
            out["hookSpecificOutput"]["hookEventName"], "SessionStart",
            "{out}"
        );
        out["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
    }

    fn machine(name: &str, ready: bool, origin: &str) -> Machine {
        Machine {
            name: name.into(),
            ready,
            origins: vec![origin.into()],
        }
    }

    #[test]
    fn fl07_claude_and_codex_are_told_how_many_machines_can_take_work() {
        let (root, repo) = world(
            "ready",
            vec![
                machine("mac-mini", true, "github.com/acme/app"),
                machine("build-box", true, "github.com/acme/other"),
                machine("vps-1", false, "github.com/acme/app"),
            ],
        );
        let line = "gruntas: 2 of your 3 other machines can take work now (mac-mini, build-box); delegate long builds, tests or side tasks with gruntas_delegate.";
        for harness in ["claude", "codex"] {
            let out =
                start(&root, &repo, harness, true).unwrap_or_else(|| panic!("{harness}: nothing"));
            assert_eq!(context(&out), line, "{harness}");
            assert!(out.get("systemMessage").is_none(), "{harness}: {out}");
        }
        // pi reads no start context: it is told nothing.
        assert_eq!(start(&root, &repo, "pi", true), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fl07_no_other_clone_says_delegated_tasks_run_here() {
        let (root, repo) = world(
            "clone",
            vec![machine("mac-mini", false, "github.com/acme/other")],
        );
        for harness in ["claude", "codex"] {
            let out = start(&root, &repo, harness, true).unwrap();
            assert_eq!(
                context(&out),
                "gruntas: no other machine has a clone of this repository, so delegated tasks run here.",
                "{harness}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fl07_no_other_machine_or_no_answer_adds_nothing() {
        let (root, repo) = world("none", Vec::new());
        assert_eq!(start(&root, &repo, "claude", true), None);
        assert_eq!(start(&root, &repo, "codex", true), None);
        let _ = std::fs::remove_dir_all(&root);
        // A daemon that does not answer the registration: nothing, at once.
        let (root, repo) = world(
            "silent",
            vec![machine("mac-mini", true, "github.com/acme/app")],
        );
        let at = Instant::now();
        assert_eq!(start(&root, &repo, "claude", false), None);
        assert_eq!(start(&root, &repo, "codex", false), None);
        assert!(at.elapsed() < hook::GIVE_UP, "{:?}", at.elapsed());
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A21: the turn's end reminds a session to report only when it has the
/// report tool. A `claude -p` child gruntas starts (a delegated task's)
/// has none, so its answer, which a person reads as the task's result,
/// carries no line about one; an interactive session is reminded as before.
mod report_tool {
    use super::*;
    use gruntas_harness::protocol::ServerFrame;

    /// A daemon that answers one turn's end: work went unreported.
    fn daemon(socket: &Path) -> std::thread::JoinHandle<()> {
        let l = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut out = s.try_clone().unwrap();
            for line in BufReader::new(s).lines() {
                let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
                if v["type"] == "activity" {
                    assert_eq!(v["activity"]["type"], "turnEnd", "{v}");
                    let frame = ServerFrame::Activity {
                        id: 1,
                        error: None,
                        task: None,
                        report_due: true,
                        list: None,
                        answered: Vec::new(),
                        renewed: false,
                        hold: None,
                    };
                    writeln!(out, "{}", serde_json::to_string(&frame).unwrap()).unwrap();
                    break;
                }
            }
        })
    }

    /// Claude Code's Stop hook against `daemon`, `marked` in the session's
    /// environment or not: its stdout.
    fn stop(name: &str, marked: bool) -> Option<String> {
        let root = scratch::root(&format!("a21-{name}"));
        std::fs::create_dir_all(root.join("run")).unwrap();
        let env = |k: &str| match k {
            "XDG_RUNTIME_DIR" => root.join("run").display().to_string(),
            "GRUNTAS_HOME" => root.join("home").display().to_string(),
            k if k == hook::NO_REPORT_TOOL && marked => "1".into(),
            _ => String::new(),
        };
        let socket = gruntas_harness::daemon::socket(&env).unwrap();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let t = daemon(&socket);
        let mut payload = fixture("claude", "Stop");
        payload["cwd"] = Value::String(root.display().to_string());
        let (out, why) = hook::run(
            &["claude".into(), "Stop".into()],
            serde_json::to_vec(&payload).unwrap().as_slice(),
            &env,
            "t",
        );
        t.join().unwrap();
        assert_eq!(why, None);
        let _ = std::fs::remove_dir_all(&root);
        out
    }

    #[test]
    fn a21_a_delegated_child_without_the_report_tool_gets_no_nudge() {
        assert_eq!(stop("child", true), None);
    }

    #[test]
    fn a21_an_interactive_session_with_the_tool_is_nudged_as_before() {
        assert_eq!(stop("person", false), Some(hook::reminder()));
    }
}
