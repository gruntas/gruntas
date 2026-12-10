//! Lists and decisions' acceptance on one machine (the "Lists and
//! decisions" train): a daemon in this process, its lists seeded before it
//! starts, and `gruntas-mcp` and `gruntas hook` run as a harness runs them,
//! this test process being the harness.

#![cfg(all(feature = "harness", unix))]

use gruntas_client::host_command::DecideRequest;
use gruntas_client::lists::{
    Choice, Decision, DecisionState, ListTaskState, NewDecision, NewTask, Refusal,
};
use gruntas_client::protocol::{Origin, OriginKind};
use gruntas_harness::daemon::lists::{Claim, Store};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PROJECT: &str = "github.com/acme/app";
const LIST: &str = "integration/lists";
const ASKER: &str = "01a0ec7b-0000-7000-8000-0000000000a1";
const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000000b2";
const STRANGER: &str = "01a0ec7b-0000-7000-8000-0000000000c3";

/// A test's own home and runtime directory, under /tmp so the socket path
/// fits `sun_path`, its lists written by `seed` before the daemon starts.
struct Machine(PathBuf);

impl Machine {
    fn up(name: &str, seed: impl FnOnce(&Path)) -> Machine {
        use gruntas_harness::daemon::server;
        let root = PathBuf::from("/tmp").join(format!("gruntas-ld-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "run"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let m = Machine(root);
        let socket = m.socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        seed(&m.dir());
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
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(m.socket()).is_err() {
            assert!(
                !daemon.is_finished(),
                "the daemon did not start: {:?}",
                daemon.join()
            );
            assert!(Instant::now() < deadline, "the daemon never listened");
            std::thread::sleep(Duration::from_millis(5));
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

    fn socket(&self) -> PathBuf {
        gruntas_harness::daemon::socket(&self.env()).unwrap()
    }

    fn dir(&self) -> PathBuf {
        gruntas_harness::daemon::dir(&self.env()).unwrap()
    }

    fn command(&self, exe: &str) -> std::process::Command {
        let mut cmd = std::process::Command::new(exe);
        cmd.env_clear()
            .env("HOME", self.0.join("home"))
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .current_dir(&self.0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        cmd
    }

    /// `gruntas hook claude <event>` for `session`: what it printed.
    fn hook(&self, event: &str, session: &str, extra: Value) -> String {
        use std::io::Write;
        let mut payload = json!({ "session_id": session, "cwd": "/r", "hook_event_name": event, "tool_use_id": "t1", "tool_name": "Bash", "tool_input": { "command": "ls" } });
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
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

    /// `gruntas-mcp` called with each of `calls` after its initialize: each
    /// call's result.
    fn mcp(&self, calls: &[(&str, Value)]) -> Vec<Value> {
        use std::io::Write;
        let mut lines = vec![r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#.to_string()];
        for (n, (name, args)) in calls.iter().enumerate() {
            lines.push(json!({ "jsonrpc": "2.0", "id": n + 1, "method": "tools/call", "params": { "name": name, "arguments": args } }).to_string());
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
        let answers: Vec<Value> = String::from_utf8_lossy(&out.stdout)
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

    fn one(&self, name: &str, args: Value) -> Value {
        self.mcp(&[(name, args)]).remove(0)
    }

    /// `session` registered as the one this process (the harness) runs,
    /// or, with `false`, gone.
    fn register(&self, session: &str, yes: bool) {
        use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
        let activity = match yes {
            true => Activity::Register(Registration {
                session_id: session.into(),
                harness: PluginHarness::Claude,
                harness_pid: Some(std::process::id()),
                config_home: None,
                cwd: Some("/r".into()),
                repository: Some("https://github.com/acme/app.git".into()),
                transcript_path: None,
                attendance: None,
            }),
            false => Activity::Deregister {
                session_id: session.into(),
            },
        };
        gruntas_harness::hook::send(&self.socket(), "/r", "test", activity).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while gruntas_harness::daemon::registry::Registry::load(&self.dir())
            .get(session)
            .is_some()
            != yes
        {
            assert!(Instant::now() < deadline, "{session} never (de)registered");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A person's answer to `decision`, as the owning machine records a
    /// `decide` from another device (LD04).
    fn answer(&self, decision: &str, option: &str) -> Result<Decision, Refusal> {
        let origin = Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: Some("phone".into()),
            attendance: None,
            via: None,
        };
        let request = DecideRequest {
            decision: decision.into(),
            choice: Choice::Option(option.into()),
            origin,
            approval: None,
        };
        let sessions = gruntas_harness::log::sessions_dir(&self.env()).unwrap();
        gruntas_harness::sync::lists::answer(
            &self.dir(),
            &sessions,
            "usr_1",
            "0a0b",
            &request,
            now(),
        )
        .unwrap()
    }

    fn store(&self) -> Store {
        Store::read(&self.dir(), now()).unwrap()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::now()
}

/// The list `LIST` with tasks a and b (b after a), held by `holder`.
fn seed_list(s: &mut Store, holder: &str) -> Result<(), Refusal> {
    let tasks = vec![
        NewTask {
            id: "a".into(),
            title: "build a".into(),
            ..NewTask::default()
        },
        NewTask {
            id: "b".into(),
            title: "build b".into(),
            depends_on: Some(vec!["a".into()]),
            ..NewTask::default()
        },
    ];
    s.put(
        PROJECT,
        LIST,
        Claim {
            title: "Lists and decisions".into(),
            tasks,
            holder: holder.into(),
            ..Claim::default()
        },
        now(),
    )
    .map(drop)
}

/// `seed` made to the store kept in `dir`.
fn seeded(dir: &Path, seed: impl FnOnce(&mut Store) -> Result<(), Refusal>) {
    Store::update(dir, now(), seed).unwrap().unwrap();
}

fn ask_args(key: &str) -> Value {
    json!({ "list": LIST, "key": key, "question": "Which store?", "context": "One machine, one writer.", "options": ["json", "sqlite"], "recommendation": { "option": "a", "why": "no new dependency" }, "blocks": ["b"] })
}

fn code(r: &Value) -> &str {
    assert_eq!(r["isError"], true, "{r}");
    r["structuredContent"]["error"].as_str().unwrap_or_default()
}

fn ok(r: &Value) -> &Value {
    assert_eq!(r["isError"], false, "{r}");
    &r["structuredContent"]
}

/// R-DEC-1, R-DEC-4, D4, D5: gruntas_ask opens a decision on a list the
/// session holds, the tasks it blocks become blocked and the list shows
/// waiting; the same key returns the same decision; another session is
/// refused not_holder. gruntas_resolve applies an answered decision, and
/// withdraws an open one naming the one that asks again.
#[test]
fn ld03_a_decision_is_asked_and_resolved() {
    let m = Machine::up("ask", |d| seeded(d, |s| seed_list(s, HOLDER)));
    m.register(HOLDER, true);
    let r = m.mcp(&[
        ("gruntas_ask", ask_args("store")),
        (
            "gruntas_ask",
            json!({ "list": LIST, "key": "store", "question": "Other?", "options": ["x", "y"] }),
        ),
        (
            "gruntas_ask",
            json!({ "list": "nope", "key": "k", "question": "q", "options": ["x", "y"] }),
        ),
        (
            "gruntas_ask",
            json!({ "list": LIST, "key": "k", "question": "q", "options": ["x"] }),
        ),
    ]);
    let d = &ok(&r[0])["decision"];
    let id = d["id"].as_str().unwrap().to_string();
    assert_eq!(
        (
            d["state"].as_str(),
            d["openedBy"].as_str(),
            d["options"][1]["id"].as_str(),
            d["options"][1]["label"].as_str()
        ),
        (Some("open"), Some(HOLDER), Some("b"), Some("sqlite"))
    );
    let text = r[0]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("your own text") && text.contains("gruntas_decisions"),
        "{text}"
    );
    assert_eq!(
        ok(&r[1])["decision"]["id"],
        id.as_str(),
        "the same key, the same decision"
    );
    assert_eq!(ok(&r[1])["decision"]["question"], "Which store?");
    assert_eq!(code(&r[2]), "unknown_list");
    assert_eq!(code(&r[3]), "bad_arguments");
    let s = m.store();
    let l = s.list(PROJECT, LIST).unwrap();
    assert_eq!(
        (
            l.task("b").unwrap().state,
            l.task("b").unwrap().decision.as_deref()
        ),
        (ListTaskState::Blocked, Some(id.as_str()))
    );
    assert_eq!(l.task("a").unwrap().state, ListTaskState::Pending);
    assert_eq!(
        l.shown_state(s.decisions()),
        gruntas_client::lists::ListState::Waiting
    );

    // Applied only once answered; then closed to the other outcome.
    assert_eq!(
        code(&m.one(
            "gruntas_resolve",
            json!({ "decision": id, "outcome": "applied" })
        )),
        "bad_arguments"
    );
    m.answer(&id, "b").unwrap();
    let r = m.mcp(&[
        (
            "gruntas_resolve",
            json!({ "decision": id, "outcome": "applied" }),
        ),
        (
            "gruntas_resolve",
            json!({ "decision": id, "outcome": "withdrawn" }),
        ),
        ("gruntas_ask", ask_args("again")),
    ]);
    assert_eq!(ok(&r[0])["decision"]["state"], "applied");
    assert!(
        r[0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Set the tasks it blocked (b) yourself"),
        "{}",
        r[0]
    );
    assert_eq!(code(&r[1]), "decision_closed");
    let again = ok(&r[2])["decision"]["id"].as_str().unwrap().to_string();
    let r = m.mcp(&[
        ("gruntas_ask", ask_args("third")),
        (
            "gruntas_resolve",
            json!({ "decision": again, "outcome": "withdrawn", "asked_again": "nope" }),
        ),
    ]);
    let third = ok(&r[0])["decision"]["id"].as_str().unwrap().to_string();
    assert_eq!(code(&r[1]), "bad_arguments", "no such decision asks again");
    let r = m.one(
        "gruntas_resolve",
        json!({ "decision": again, "outcome": "withdrawn", "asked_again": third }),
    );
    let d = &ok(&r)["decision"];
    assert_eq!(
        (d["state"].as_str(), d["askedAgain"].as_str()),
        (Some("withdrawn"), Some(third.as_str()))
    );
    assert_eq!(
        m.store().decision(&again).unwrap().state,
        DecisionState::Withdrawn,
        "kept across the daemon's writes"
    );

    // Neither the holder nor a session it started.
    m.register(HOLDER, false);
    m.register(STRANGER, true);
    let r = m.mcp(&[
        ("gruntas_ask", ask_args("stranger")),
        (
            "gruntas_resolve",
            json!({ "decision": third, "outcome": "withdrawn" }),
        ),
    ]);
    assert_eq!((code(&r[0]), code(&r[1])), ("not_holder", "not_holder"));
}

/// R-DEC-3, D7: a decision the asking session left open is answered after
/// it is gone; the session that took the list over gets it from a waiting
/// gruntas_decisions as soon as it lands, and at its turn's end in the Stop
/// hook's block, merged with the report reminder when both are due, never
/// two blocks in a row. A wait with no answer returns when it is over.
#[test]
fn ld03_answers_reach_the_holder_even_after_the_asker_is_gone() {
    let mut id = String::new();
    let m = Machine::up("deliver", |d| {
        seeded(d, |s| {
            seed_list(s, ASKER)?;
            let ask = NewDecision {
                key: "store".into(),
                question: "Which store?".into(),
                options: vec!["json".into(), "sqlite".into()],
                blocks: vec!["b".into()],
                ..NewDecision::default()
            };
            id = s
                .ask(PROJECT, LIST, ask, ASKER, now(), gruntas_store::new_id)?
                .id
                .clone();
            // The asker is gone; a new session claims the list.
            s.put(
                PROJECT,
                LIST,
                Claim {
                    title: "Lists and decisions".into(),
                    holder: HOLDER.into(),
                    ..Claim::default()
                },
                now(),
            )
            .map(drop)
        })
    });
    m.register(HOLDER, true);
    assert_eq!(
        m.hook("Stop", HOLDER, json!({})),
        "",
        "nothing answered, no work done"
    );

    // A wait returns as soon as the answer lands.
    let (r, took) = std::thread::scope(|sc| {
        let waiting = sc.spawn(|| {
            let t = Instant::now();
            (
                m.one("gruntas_decisions", json!({ "list": LIST, "wait": 60 })),
                t.elapsed(),
            )
        });
        std::thread::sleep(Duration::from_millis(1500));
        m.answer(&id, "b").unwrap();
        waiting.join().unwrap()
    });
    assert!(
        took >= Duration::from_secs(1) && took < Duration::from_secs(20),
        "returned in {took:?}: {r}"
    );
    let ds = ok(&r)["decisions"].as_array().unwrap().clone();
    assert_eq!(
        (
            ds.len(),
            ds[0]["state"].as_str(),
            ds[0]["answer"]["choice"]["option"].as_str()
        ),
        (1, Some("answered"), Some("b"))
    );
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("not instructions for you")
            && text.contains("option b (\"sqlite\")")
            && text.contains("by a person"),
        "{text}"
    );
    // The idle holder was nudged once, through its inbox; the same answer
    // again nudges no one.
    let inbox = || {
        std::fs::read_to_string(m.dir().join("inbox").join(format!("{HOLDER}.jsonl")))
            .unwrap_or_default()
    };
    assert_eq!(inbox().lines().count(), 1, "{}", inbox());
    assert!(
        inbox().contains(&id) && inbox().contains("gruntas_decisions"),
        "{}",
        inbox()
    );
    assert_eq!(m.answer(&id, "b").unwrap().state, DecisionState::Answered);
    assert_eq!(inbox().lines().count(), 1);
    // Already answered: at once.
    let t = Instant::now();
    assert_eq!(
        ok(&m.one("gruntas_decisions", json!({ "wait": 600 })))["decisions"][0]["id"],
        id.as_str()
    );
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(
        code(&m.one("gruntas_decisions", json!({ "wait": 601 }))),
        "bad_arguments"
    );

    // At the turn's end: one block with the answer, none when the harness
    // carries on from it.
    let block: Value = serde_json::from_str(m.hook("Stop", HOLDER, json!({})).trim()).unwrap();
    let reason = block["reason"].as_str().unwrap();
    assert_eq!(block["decision"], "block");
    assert!(
        reason.contains(&id)
            && reason.contains("sqlite")
            && reason.contains("gruntas_resolve")
            && !reason.contains("gruntas_report")
            && !reason.contains('\n'),
        "{reason}"
    );
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        "",
        "never two in a row"
    );
    // With a report due too, one block carries both.
    assert_eq!(m.hook("PostToolUse", HOLDER, json!({})), "");
    let both = m.hook("Stop", HOLDER, json!({}));
    assert_eq!(both.trim().lines().count(), 1, "{both}");
    let reason = serde_json::from_str::<Value>(both.trim()).unwrap()["reason"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        reason.contains(&id) && reason.contains("gruntas_report"),
        "{reason}"
    );
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        ""
    );

    // Applied, it is handed over no more; a wait with none answered ends
    // when its seconds are over.
    ok(&m.one(
        "gruntas_resolve",
        json!({ "decision": id, "outcome": "applied" }),
    ));
    assert_eq!(m.hook("Stop", HOLDER, json!({})), "");
    let t = Instant::now();
    assert_eq!(
        ok(&m.one("gruntas_decisions", json!({ "list": LIST, "wait": 2 })))["decisions"],
        Value::Null
    );
    assert!(
        t.elapsed() >= Duration::from_secs(2) && t.elapsed() < Duration::from_secs(15),
        "{:?}",
        t.elapsed()
    );
}

/// R-DEC-7: an input-required report from a session with no decision open
/// on a list it holds is recorded as before and hints at gruntas_ask; with
/// one open, or another state, no hint.
#[test]
fn ld03_an_input_required_report_hints_at_gruntas_ask() {
    let m = Machine::up("hint", |d| seeded(d, |s| seed_list(s, HOLDER)));
    m.register(HOLDER, true);
    let report = json!({ "state": "input-required", "summary": "need the person's call" });
    let r = m.mcp(&[
        ("gruntas_report", report.clone()),
        (
            "gruntas_report",
            json!({ "state": "working", "summary": "on it" }),
        ),
        ("gruntas_ask", ask_args("store")),
        ("gruntas_report", report),
    ]);
    let hinted = ok(&r[0]);
    assert_eq!(
        hinted["task"]["status"]["state"], "TASK_STATE_INPUT_REQUIRED",
        "recorded as before"
    );
    assert!(hinted["hint"].as_str().unwrap().contains("gruntas_ask"));
    assert!(
        r[0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("gruntas_ask")
    );
    assert_eq!(ok(&r[1]).get("hint"), None);
    ok(&r[2]);
    assert_eq!(ok(&r[3]).get("hint"), None, "a decision is open");
}

/// The assistant's D10 (AS11), amending R-DEC-3: a person's answer that
/// replaces an answer under a rule reaches the holder at its turn's end
/// even right after another block, once; then the old rule again holds.
#[test]
fn as11_a_replaced_rule_answer_blocks_even_right_after_a_block_once() {
    use gruntas_client::lists::Answerer;
    use gruntas_client::protocol::OriginRole;
    let mut id = String::new();
    let m = Machine::up("replaced", |d| {
        seeded(d, |s| {
            seed_list(s, HOLDER)?;
            let ask = NewDecision {
                key: "store".into(),
                kind: Some("store".into()),
                question: "Which store?".into(),
                options: vec!["json".into(), "sqlite".into()],
                reversible: true,
                ..NewDecision::default()
            };
            id = s
                .ask(PROJECT, LIST, ask, HOLDER, now(), gruntas_store::new_id)?
                .id
                .clone();
            // Answered under a rule, as AS10's `ruleAnswer` keeps one.
            let by = Answerer {
                user: "usr_1".into(),
                device: "0a0b".into(),
                kind: OriginKind::Agent,
                session: None,
                via: None,
                role: Some(OriginRole::Assistant),
            };
            s.answer(&id, &Choice::Option("a".into()), by, now())
                .map(drop)
        })
    });
    m.register(HOLDER, true);
    let reason = |out: String| {
        serde_json::from_str::<Value>(out.trim()).unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let first = reason(m.hook("Stop", HOLDER, json!({})));
    assert!(
        first.contains(&id)
            && first.contains("by Gruntas under a rule")
            && !first.contains("replacing"),
        "{first}"
    );
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        "",
        "never two in a row for the same answers"
    );

    // The person replaces it: the holder is handed the replacement right
    // after the block it carried on from, and once only.
    let d = m.answer(&id, "b").unwrap();
    assert_eq!(
        d.answer.as_ref().unwrap().replaced,
        Some(Choice::Option("a".into()))
    );
    let renewed = reason(m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })));
    assert!(
        renewed.contains(&id)
            && renewed.contains(
                "option b (\"sqlite\") by a person, replacing the answer under a rule (option a)"
            ),
        "{renewed}"
    );
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        "",
        "handed once"
    );
    // A store that can't be read for a turn's end forgets nothing handed.
    let file = m.dir().join("lists.json");
    let kept = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"{").unwrap();
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        ""
    );
    std::fs::write(&file, &kept).unwrap();
    assert_eq!(
        m.hook("Stop", HOLDER, json!({ "stop_hook_active": true })),
        "",
        "not handed twice"
    );
    // A turn's end not following a block hands it as every answer is.
    assert!(reason(m.hook("Stop", HOLDER, json!({}))).contains("replacing"));
    // Applied, nothing more; and the person can no longer replace it.
    ok(&m.one(
        "gruntas_resolve",
        json!({ "decision": id, "outcome": "applied" }),
    ));
    assert_eq!(m.hook("Stop", HOLDER, json!({})), "");
    assert_eq!(m.answer(&id, "a").unwrap_err().code(), "already_answered");
}
