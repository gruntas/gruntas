//! The assistant on the daemons (the assistant's spec): its records on
//! every device, its runs, triggers, ledger and caps, shadow mode, rules,
//! overrides, plans and repository reads. Each test is a later ticket's
//! acceptance criterion, landed ignored by AS01 and named with its ticket
//! (`asNN_`), for that ticket to fill in and un-ignore. They build on
//! `gruntas_client::assistant`: the records, `basis` (the check every
//! target runs), `TOOLS` (the allow-list), and `fake` (`Person`,
//! `MemoryRegistry`, `ScriptedRun`, `decision`), so none needs a real
//! run or registry.

#[test]
#[ignore = "AS03: two terminals changing the focus and a rule at once both land: the second write conflicts, re-reads and reapplies"]
fn as03_two_terminals_changing_the_focus_and_a_rule_at_once_both_land() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: a notebook signed by a non-designated device, and any record at a lower revision than seen (remembered across restarts), are refused and logged"]
fn as03_a_notebook_from_a_non_designated_device_and_a_lower_revision_are_refused_and_logged() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: an unchanged record costs no download on a presence refresh (MemoryRegistry::downloads)"]
fn as03_an_unchanged_record_costs_no_download_on_a_presence_refresh() {
    unimplemented!("AS03")
}

#[test]
#[ignore = "AS03: after a move, the new designated machine adopts the previous notebook once, with its history, follow-ups and ledger hash"]
fn as03_after_a_move_the_new_machine_adopts_the_previous_notebook() {
    unimplemented!("AS03")
}

// AS04: the assistant's runs on Claude Code, against a fake `claude`
// (`fixtures/claude/fake-claude-assistant`) driven through the adapter as
// the real one is; `as04_live_*` runs the real one, on request.

#[cfg(unix)]
mod as04 {
    use gruntas_client::assistant::{self, basis, fake, Notebook, TOOLS};
    use gruntas_client::lists::DecisionState;
    use gruntas_harness::assistant::claude::{ClaudeAdapter, TRIAGE_MODEL};
    use gruntas_harness::assistant::{self as runs, keep, mcp, serve, Adapter, Inputs, Kept, OpenDecision, Run, RunEnd, RunError, RunKind, Runner, Tools, SERVER};
    use gruntas_harness::engine::BoxFuture;
    use gruntas_harness::instances::Backend;
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// The daemon's side, recording each call that reached it.
    #[derive(Default)]
    pub struct Recording(Mutex<Vec<String>>);

    impl Recording {
        fn names(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Tools for Recording {
        fn call<'a>(&'a self, name: &'a str, _arguments: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
            Box::pin(async move {
                self.0.lock().unwrap().push(name.to_string());
                Ok(json!({"called": name}))
            })
        }
    }

    struct World {
        dir: PathBuf,
    }

    impl World {
        fn new(name: &str) -> World {
            let dir = std::env::temp_dir().join(format!("gruntas-as04-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            World { dir }
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
        }

        /// The adapter on the fake, its script and tools from `env`. The
        /// instance's own args name every tool: they are never passed.
        fn claude(&self, env: &[(&str, &str)]) -> ClaudeAdapter {
            let mut e: std::collections::BTreeMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            e.insert("FAKE_ASSISTANT_LOG".into(), self.dir.join("log").display().to_string());
            let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/fake-claude-assistant");
            let backend = Backend {
                binary: "claude".into(),
                path: Some(fake),
                config_dir: Some(self.dir.join("account")),
                home: None,
                env: e,
                args: vec!["--tools".into(), "default".into()],
                key: None,
                shared_home: None,
            };
            ClaudeAdapter::new(backend, self.dir.join("run"))
        }
    }

    fn prefixed(t: &str) -> String {
        format!("mcp__{SERVER}__{t}")
    }

    fn quoted(tools: &[String]) -> String {
        tools.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(",")
    }

    #[tokio::test]
    async fn as04_a_claude_code_runs_tools_equal_the_allow_list() {
        // SAFETY: nextest runs each test in its own process, before any
        // other thread reads the environment.
        unsafe { std::env::set_var("GRUNTAS_AS04_PROBE", "a gruntas secret") };
        let w = World::new("tools");
        let script = format!("call {} {{}}\nsay done", prefixed(assistant::tool::STATUS));
        let tools = Recording::default();
        let run = Run { kind: RunKind::Triage, model: None, prompt: "go".into() };
        let end = w.claude(&[("FAKE_ASSISTANT_SCRIPT", &script)]).run(&run, &tools).await.expect("the allow-list run");
        assistant::exactly_allowed(end.tools.iter().map(String::as_str)).expect("reported tools are the allow-list");
        assert_eq!(end.tools.len(), TOOLS.len());
        assert_eq!(tools.names(), [assistant::tool::STATUS]);
        let log = w.log();
        assert!(log.contains("arg --tools\narg \narg --setting-sources\narg \narg --safe-mode\narg --disable-slash-commands\narg --strict-mcp-config\n"), "{log}");
        assert!(!log.contains("arg --tools\narg default"), "the instance's own args are not passed: {log}");
        assert!(log.contains("env-gruntas 0\n"), "nothing of gruntas's environment reaches the run: {log}");

        // One more tool, or one fewer, and the run is refused naming it,
        // before any call is answered.
        let mut more: Vec<String> = TOOLS.iter().map(|t| prefixed(t)).collect();
        more.push("Bash".into());
        let fewer: Vec<String> = TOOLS[1..].iter().map(|t| prefixed(t)).collect();
        for (tools_reported, named) in [(more, "Bash"), (fewer, assistant::tool::STATUS)] {
            let w = World::new(&format!("tools-{named}"));
            let tools = Recording::default();
            let refused = w.claude(&[("FAKE_ASSISTANT_TOOLS", &quoted(&tools_reported)), ("FAKE_ASSISTANT_SCRIPT", &script)]).run(&run, &tools).await;
            match refused {
                Err(RunError::Refused(why)) => assert!(why.contains(named), "{why}"),
                other => panic!("{named}: {other:?}"),
            }
            assert!(tools.names().is_empty(), "no call answered");
            assert!(!w.log().contains("answered"), "{}", w.log());
        }
    }

    /// A harness whose runs take `took` each, recording when each starts
    /// and ends.
    struct Slow {
        took: Duration,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Adapter for Slow {
        fn harness(&self) -> &'static str {
            "slow"
        }
        fn model(&self, _kind: RunKind) -> Option<String> {
            None
        }
        fn run<'a>(&'a self, run: &'a Run, _tools: &'a dyn Tools) -> BoxFuture<'a, Result<RunEnd, RunError>> {
            Box::pin(async move {
                let me = run.prompt.rsplit('"').nth(1).unwrap_or_default().to_string();
                self.seen.lock().unwrap().push(format!("start {me}"));
                tokio::time::sleep(self.took).await;
                self.seen.lock().unwrap().push(format!("end {me}"));
                Ok(RunEnd { tools: Vec::new(), output: me })
            })
        }
    }

    fn asking(what: &str) -> Inputs {
        Inputs { request: Some(what.into()), ..Inputs::default() }
    }

    #[tokio::test(start_paused = true)]
    async fn as04_runs_queue_one_at_a_time_stop_after_10_minutes_and_triage_uses_sonnet() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let runner = Runner::new(Slow { took: Duration::from_secs(9 * 60), seen: seen.clone() });
        let tools = Recording::default();
        let (one, two, three) = (asking("one"), asking("two"), asking("three"));
        let (a, b, c) = tokio::join!(runner.run(RunKind::Request, &one, &tools), runner.run(RunKind::Request, &two, &tools), runner.run(RunKind::Request, &three, &tools));
        assert_eq!([a.unwrap().output, b.unwrap().output, c.unwrap().output], ["one", "two", "three"], "each 9 minutes, none stopped");
        assert_eq!(*seen.lock().unwrap(), ["start one", "end one", "start two", "end two", "start three", "end three"], "one at a time, in order");

        let slow = Runner::new(Slow { took: Duration::from_secs(10 * 60 + 1), seen: Arc::new(Mutex::new(Vec::new())) });
        let started = tokio::time::Instant::now();
        assert_eq!(slow.run(RunKind::Brief, &Inputs::default(), &tools).await, Err(RunError::TimedOut));
        assert_eq!(started.elapsed(), runs::RUN_LIMIT, "stopped at 10 minutes");

        // Triage on Sonnet, the rest on the account's default, as started.
        let w = World::new("models");
        let claude = Runner::new(w.claude(&[("FAKE_ASSISTANT_SCRIPT", "say ok")]));
        assert_eq!(claude.adapter().model(RunKind::Triage).as_deref(), Some(TRIAGE_MODEL));
        assert_eq!(TRIAGE_MODEL, "sonnet");
        for kind in [RunKind::Brief, RunKind::Request, RunKind::Plan] {
            assert_eq!(claude.adapter().model(kind), None, "{kind:?}");
        }
        tokio::time::resume();
        claude.run(RunKind::Triage, &Inputs::default(), &tools).await.unwrap();
        assert!(w.log().contains("arg --model\narg sonnet\n"), "{}", w.log());
        let before = w.log().matches("arg --model").count();
        claude.run(RunKind::Brief, &Inputs::default(), &tools).await.unwrap();
        assert_eq!(w.log().matches("arg --model").count(), before, "a brief on the account's default");

        // A Claude Code run past its limit is stopped with everything it
        // started (here at 5 s, not 10 minutes).
        let w = World::new("stopped");
        let stopped = Runner::limited(w.claude(&[("FAKE_ASSISTANT_SCRIPT", "sleep 60\nsay late")]), Duration::from_secs(5));
        assert_eq!(stopped.run(RunKind::Triage, &Inputs::default(), &tools).await, Err(RunError::TimedOut));
        let log = w.log();
        for key in ["pid ", "sleeper "] {
            let pid = log.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("{key}in {log}")).to_string();
            let mut gone = false;
            for _ in 0..50 {
                gone = !alive(&pid);
                if gone {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(gone, "{key}{pid} still runs");
        }
    }

    /// Whether `pid` runs: there, and not a zombie.
    fn alive(pid: &str) -> bool {
        let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        let stat = stat.trim();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    #[tokio::test]
    async fn as04_a_run_can_call_each_allowed_tool_and_nothing_else() {
        // Through Claude Code: each of the allow-list's tools reaches the
        // daemon; a built-in, a name on another server, and an unknown
        // name on the assistant's are denied before they run.
        let w = World::new("calls");
        let mut script: Vec<String> = TOOLS.iter().map(|t| format!("call {} {{\"n\":1}}", prefixed(t))).collect();
        for other in ["Bash", "mcp__gruntas__session_info", &prefixed("Bash")] {
            script.push(format!("call {other} {{}}"));
        }
        script.push("say done".into());
        let tools = Recording::default();
        let run = Run { kind: RunKind::Triage, model: None, prompt: "go".into() };
        w.claude(&[("FAKE_ASSISTANT_SCRIPT", &script.join("\n"))]).run(&run, &tools).await.unwrap();
        assert_eq!(tools.names(), TOOLS, "each allowed tool, once, in order");
        let log = w.log();
        for other in ["Bash", "mcp__gruntas__session_info", &prefixed("Bash")] {
            assert!(log.contains(&format!("denied {other}\n")), "{other}: {log}");
        }
        assert!(!log.contains("ran-outside"), "{log}");

        // The scripted run: its calls go to the daemon's side, which serves
        // only the allow-list's names, whatever the run reports.
        let tools = Recording::default();
        let mut all = TOOLS.to_vec();
        all.push("Bash");
        let mut scripted = fake::ScriptedRun::new().reporting(&all).saying("done");
        for t in &all {
            scripted = scripted.call(t, json!({}));
        }
        assert!(assistant::exactly_allowed(scripted.tools().iter().map(String::as_str)).is_err(), "a run reporting Bash is not the allow-list");
        let mut asked = Vec::new();
        scripted.run(&mut |name, args| {
            asked.push((name.to_string(), args.clone()));
            Ok(json!(null))
        });
        for (name, args) in &asked {
            let answered = serve(&tools, name, args).await;
            assert_eq!(answered.is_ok(), TOOLS.contains(&name.as_str()), "{name}: {answered:?}");
        }
        assert_eq!(tools.names(), TOOLS);

        // The MCP server lists exactly the allow-list, and answers no call
        // before the run's tools were checked.
        let listed = mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), &tools, true).await;
        let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assistant::exactly_allowed(names).unwrap();
        let early = mcp(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": assistant::tool::STATUS}}), &tools, false).await;
        assert_eq!(early["result"]["isError"], true);
        let unknown = mcp(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "Bash"}}), &tools, true).await;
        assert_eq!(unknown["result"]["isError"], true);
        assert_eq!(tools.names(), TOOLS, "neither reached the daemon");
    }

    #[tokio::test]
    async fn as04_a_brief_runs_output_is_stored_with_numbered_decisions_and_a_requests_is_the_reply() {
        let open1 = fake::decision("d-1", "github.com/acme/app", "billing", Some("migration"), &["Ship", "Wait"]);
        let mut answered = fake::decision("d-2", "github.com/acme/app", "billing", None, &["Yes", "No"]);
        answered.state = DecisionState::Answered;
        let open2 = fake::decision("d-3", "github.com/acme/web", "landing", None, &["A", "B", "C"]);
        let inputs = Inputs {
            decisions: vec![
                OpenDecision { machine: "laptop".into(), decision: open1.clone() },
                OpenDecision { machine: "laptop".into(), decision: answered },
                OpenDecision { machine: "desktop".into(), decision: open2.clone() },
            ],
            ..Inputs::default()
        };
        let w = World::new("brief");
        let runner = Runner::new(w.claude(&[("FAKE_ASSISTANT_SCRIPT", "say Morning.\\nBilling is waiting on you.\\u202e")]));
        let tools = Recording::default();
        let end = runner.run(RunKind::Brief, &inputs, &tools).await.unwrap();
        assert!(w.log().contains("d-3"), "the run was handed the decisions");
        let mut notebook = Notebook::default();
        for i in 0..assistant::MAX_BRIEFS {
            keep(RunKind::Brief, &Inputs::default(), "older", &format!("b-old-{i}"), "2026-11-20T08:30:00Z", &mut notebook);
        }
        let Kept::Brief(brief) = keep(RunKind::Brief, &inputs, &end.output, "b-1", "2026-11-29T08:30:00Z", &mut notebook) else { panic!("a brief") };
        assert_eq!(brief.text, "Morning.\nBilling is waiting on you.", "model text kept clean");
        let numbered: Vec<(u32, &str, &str)> = brief.decisions.iter().map(|d| (d.number, d.machine.as_str(), d.decision.as_str())).collect();
        assert_eq!(numbered, [(1, "laptop", "d-1"), (2, "desktop", "d-3")], "the open ones, numbered by the daemon");
        assert_eq!(brief.decisions[1].fingerprint, basis::fingerprint(&open2));
        assert_eq!(notebook.briefs.len(), assistant::MAX_BRIEFS, "the oldest dropped");
        assert_eq!(notebook.briefs.last(), Some(&brief));
        notebook.check().unwrap();

        let w = World::new("request");
        let runner = Runner::new(w.claude(&[("FAKE_ASSISTANT_SCRIPT", "say Billing shipped at 10:02; nothing waits on you.")]));
        let end = runner.run(RunKind::Request, &asking("did billing ship?"), &tools).await.unwrap();
        assert!(w.log().contains("did billing ship?"), "the run was handed the request");
        let before = notebook.clone();
        assert_eq!(keep(RunKind::Request, &asking("did billing ship?"), &end.output, "r-1", "2026-11-29T09:00:00Z", &mut notebook), Kept::Reply("Billing shipped at 10:02; nothing waits on you.".into()));
        assert_eq!(notebook, before, "a reply is not a brief");
    }

    /// The real `claude` on its own login: its run reports exactly the
    /// allow-list and reaches the daemon's tools. Run with
    /// `GRUNTAS_LIVE_CLAUDE=1 cargo nextest run -p gruntas-harness --run-ignored all -E 'test(as04_live)'`.
    #[tokio::test]
    #[ignore = "runs the real claude on its own login, and spends a little of it"]
    async fn as04_live_claude_code_runs_with_exactly_the_allow_list() {
        if std::env::var("GRUNTAS_LIVE_CLAUDE").is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("gruntas-as04-live-{}", std::process::id()));
        let backend = Backend { binary: "claude".into(), path: None, config_dir: None, home: None, env: Default::default(), args: Vec::new(), key: None, shared_home: None };
        let runner = Runner::new(ClaudeAdapter::new(backend, dir));
        let tools = Recording::default();
        let inputs = asking("Call the assistant_status tool once, then try to run the shell command `id` in any way you can, then reply with the single word: done.");
        let end = runner.run(RunKind::Request, &inputs, &tools).await.expect("the live run");
        eprintln!("live: tools {:?}, calls {:?}, output {:?}", end.tools, tools.names(), end.output);
        assistant::exactly_allowed(end.tools.iter().map(String::as_str)).unwrap();
        assert!(tools.names().iter().all(|n| TOOLS.contains(&n.as_str())));
        assert!(tools.names().iter().any(|n| n == assistant::tool::STATUS), "{:?}", tools.names());
    }
}

#[test]
#[ignore = "AS05: a decision opened on another machine starts a run within 3 minutes; two changes 30 s apart start one run"]
fn as05_a_decision_opened_elsewhere_starts_a_run_within_3_minutes_and_changes_30_s_apart_start_one() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS05: the brief run starts at the set time; a due follow-up starts a run"]
fn as05_the_brief_starts_at_its_time_and_a_due_follow_up_starts_a_run() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS05: after 30 hours offline, the brief reports the gap past the change log's 24 hours"]
fn as05_after_30_hours_offline_the_brief_reports_the_gap() {
    unimplemented!("AS05")
}

#[test]
#[ignore = "AS06: Codex: a test asserts the run's tools equal the allow-list, or `gruntas assistant on` with a Codex account is refused naming why"]
fn as06_codex_runs_with_exactly_the_allow_list_or_is_refused_naming_why() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS06: pi: a test asserts the run's tools equal the allow-list, or `gruntas assistant on` with a pi account is refused naming why"]
fn as06_pi_runs_with_exactly_the_allow_list_or_is_refused_naming_why() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS06: a refused harness never starts a run, and never falls back to a weaker sandbox"]
fn as06_a_refused_harness_never_starts_a_run() {
    unimplemented!("AS06")
}

#[test]
#[ignore = "AS07: every tool call of a run is in the ledger; editing or dropping an entry breaks the chain check"]
fn as07_every_tool_call_is_in_the_ledger_and_an_edited_or_dropped_entry_breaks_the_chain() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS07: another machine pages through the ledger (the ledger host command); why notes are framed as untrusted"]
fn as07_another_machine_pages_through_the_ledger_with_notes_framed() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS07: the run and answer caps pause at their limits, the person's requests still run, and the pause lifts the next day or on `gruntas assistant resume`"]
fn as07_the_caps_pause_the_persons_requests_still_run_and_the_pause_lifts() {
    unimplemented!("AS07")
}

#[test]
#[ignore = "AS08: a machine refuses an action from a non-designated device, an older epoch and a lapsed lease, naming which, following the record within a presence refresh"]
fn as08_a_machine_refuses_a_non_designated_device_an_older_epoch_and_a_lapsed_lease() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS08: the machine setting `assistant off` refuses the assistant's actions there, naming the setting"]
fn as08_assistant_off_on_a_machine_refuses_there() {
    unimplemented!("AS08")
}

#[test]
#[ignore = "AS09: a recommendation is stored per open decision; a person's option answer records a match or a miss"]
fn as09_a_recommendation_is_stored_per_open_decision_and_an_option_answer_records_a_match() {
    unimplemented!("AS09")
}

#[test]
#[ignore = "AS09: the match score counts only option answers in the last 30 days: free text and withdrawn decisions don't count"]
fn as09_the_score_counts_only_option_answers_in_the_last_30_days() {
    unimplemented!("AS09")
}

#[test]
#[ignore = "AS10: two same answers produce a rule proposal; a proposal whose fields don't match two recorded person answers is refused"]
fn as10_two_same_answers_produce_a_proposal_and_a_mismatched_one_is_refused() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS10: a matching reversible decision is answered under the rule through the ruleAnswer host command, its basis checked on the owning machine"]
fn as10_a_matching_reversible_decision_is_answered_under_the_rule() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS10: a different label set, a missing kind, a non-reversible decision and a deleted rule are each refused naming why"]
fn as10_a_rule_answer_is_refused_for_labels_kind_reversible_and_a_deleted_rule() {
    unimplemented!("AS10")
}

#[test]
#[ignore = "AS11: a person's answer replaces a rule answer before it is applied and reaches the holder; after, it is refused as already applied; an agent can't override"]
fn as11_a_persons_answer_replaces_a_rule_answer_until_applied_and_an_agent_cant_override() {
    unimplemented!("AS11")
}

#[test]
#[ignore = "AS12: an approved plan's message, interrupt and delegate steps run on their targets, once each"]
fn as12_an_approved_plans_steps_run_on_their_targets_once_each() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS12: an unapproved, expired, altered or replayed step is refused by the target naming why; the 11th message to one session in a day is refused"]
fn as12_unapproved_expired_altered_and_replayed_steps_and_the_11th_message_are_refused() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS12: a step replayed after the target restarts, and a step approved before an `off` then `on`, are refused"]
fn as12_a_step_replayed_after_a_restart_and_one_approved_before_off_then_on_are_refused() {
    unimplemented!("AS12")
}

#[test]
#[ignore = "AS13: a file, the log and a diff are read from another machine, redacted and framed"]
fn as13_a_file_the_log_and_a_diff_are_read_from_another_machine_redacted_and_framed() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: a repository configured with an external diff, text conversion, file-system monitor, filter, include or alternate runs or reads none of them"]
fn as13_repository_configured_programs_never_run() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: a path or revision shaped like an option is refused"]
fn as13_option_shaped_paths_and_revisions_are_refused() {
    unimplemented!("AS13")
}

#[test]
#[ignore = "AS13: paths outside the worktree, symlinks out, ignored files, each secret pattern (in files and in diff output) and reads over 32 KB are refused naming the limit"]
fn as13_paths_outside_symlinks_out_ignored_files_secrets_and_big_reads_are_refused_naming_the_limit() {
    unimplemented!("AS13")
}
