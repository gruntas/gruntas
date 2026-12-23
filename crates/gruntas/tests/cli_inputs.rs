//! The three inputs (CLI language D3, D4; R-CLI-3, R-CLI-4), driven through
//! the debug build's `gruntas __input <kind>`, which asks one input as a
//! command would and prints `answer: …`. At a pseudo-terminal: the default,
//! an answer, a cancel, the collapse, and typed-ahead input discarded. With
//! none: the flag, its variable, a safe default, then `needs_answer`; and a
//! question about who can read the person's sessions refused as today.

#[path = "common/pty.rs"]
mod pty;

use serde_json::Value;
use std::process::{Command, Stdio};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

fn gruntas(args: &[&str]) -> Command {
    let home = std::env::temp_dir().join(format!(
        "gruntas-inputs-{}-{}",
        std::process::id(),
        args.join("-")
    ));
    std::fs::create_dir_all(&home).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.arg("__input")
        .args(args)
        .env("HOME", &home)
        .env("GRUNTAS_HOME", home.join(".gruntas"))
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .env_remove("CI")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL");
    c
}

/// At a terminal: started, asked, and the prompt on screen.
fn asked(kind: &str, prompt: &str) -> pty::Pty {
    let t = pty::Pty::spawn(gruntas(&[kind]), 100, 30);
    assert!(
        t.wait_for(prompt, WAIT).is_some(),
        "{prompt:?} not asked: {:?}",
        t.text()
    );
    t
}

fn ends(t: &mut pty::Pty) -> Option<i32> {
    t.wait(WAIT).and_then(|s| s.code())
}

#[test]
fn r_cli_3_text_takes_its_default_on_enter_and_an_answer_typed() {
    let mut t = asked("text", "? Name this machine [elvinas-mbp]:");
    t.write(b"\r");
    assert_eq!(ends(&mut t), Some(0), "{:?}", t.text());
    assert!(t.text().contains("answer: elvinas-mbp"), "{:?}", t.text());

    let mut t = asked("text", "? Name this machine [elvinas-mbp]:");
    t.write(b"studio\r");
    assert_eq!(ends(&mut t), Some(0));
    // The prompt collapses to one line with the answer on it.
    let screen = t.screen();
    assert!(
        screen.contains("? Name this machine [elvinas-mbp]: studio"),
        "{screen}"
    );
    assert_eq!(screen.matches("Name this machine").count(), 1, "{screen}");
    assert!(t.text().contains("answer: studio"));
}

#[test]
fn r_cli_3_a_secret_is_not_echoed() {
    let mut t = asked("secret", "? Token:");
    t.write(b"s3cret");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!t.screen().contains("s3cret"), "{}", t.screen());
    t.write(b"\r");
    assert_eq!(ends(&mut t), Some(0));
}

#[test]
fn r_cli_3_yes_no_with_a_default_and_with_none() {
    let mut t = asked("no", "? Start the gruntas server here? [y/N]");
    t.write(b"\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(t.text().contains("answer: false"));

    let mut t = asked("no", "[y/N]");
    t.write(b"Y\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(
        t.screen()
            .contains("? Start the gruntas server here? [y/N] yes"),
        "{}",
        t.screen()
    );

    // Destructive: no default, so Enter alone asks again.
    let mut t = asked(
        "destructive",
        "? Remove elvinas-mbp and rotate your key? [y/n]",
    );
    t.write(b"\r");
    assert!(t.wait_for("No default", WAIT).is_some(), "{:?}", t.text());
    assert!(t.alive());
    t.write(b"y\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(t.text().contains("answer: true"));
}

#[test]
fn r_cli_3_typed_ahead_input_does_not_answer_a_yes_no() {
    let mut c = gruntas(&["destructive"]);
    c.env("GRUNTAS_TEST_INPUT_DELAY_MS", "800");
    let mut t = pty::Pty::spawn(c, 100, 30);
    // Typed before the question: discarded, not its answer.
    t.write(b"y\r");
    assert!(t.wait_for("[y/n]", WAIT).is_some(), "{:?}", t.text());
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        t.alive(),
        "answered by what was typed ahead: {:?}",
        t.text()
    );
    t.write(b"n\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(t.text().contains("answer: false"), "{:?}", t.text());
}

/// Every input drains what was typed ahead, crossterm's queue as well as
/// the terminal's: a text answer typed early does not answer it.
#[test]
fn r_cli_3_typed_ahead_input_does_not_answer_a_text_or_a_pick() {
    for (kind, prompt, ahead, answer, want) in [
        (
            "text",
            "? Name this machine",
            &b"x\r"[..],
            &b"studio\r"[..],
            "answer: studio",
        ),
        (
            "pick",
            "Type to filter",
            &b"\x1b[B\r"[..],
            &b"\r"[..],
            "answer: claude:herder",
        ),
    ] {
        let mut c = gruntas(&[kind]);
        c.env("GRUNTAS_TEST_INPUT_DELAY_MS", "800");
        let mut t = pty::Pty::spawn(c, 100, 30);
        t.write(ahead);
        assert!(t.wait_for(prompt, WAIT).is_some(), "{:?}", t.text());
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            t.alive(),
            "{kind} answered by what was typed ahead: {:?}",
            t.text()
        );
        t.write(answer);
        assert_eq!(ends(&mut t), Some(0));
        assert!(t.text().contains(want), "{kind}: {:?}", t.text());
    }
}

#[test]
fn r_cli_3_pick_one_moves_filters_and_picks() {
    let mut t = asked("pick", "? Which account should this run on?");
    assert!(t.wait_for("Type to filter", WAIT).is_some());
    t.write(b"\x1b[B");
    std::thread::sleep(Duration::from_millis(200));
    t.write(b"\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(
        t.text().contains("answer: claude:herder-2"),
        "{:?}",
        t.text()
    );

    let mut t = asked("pick", "? Which account should this run on?");
    t.write(b"trip");
    std::thread::sleep(Duration::from_millis(200));
    t.write(b"\r");
    assert_eq!(ends(&mut t), Some(0));
    assert!(t.text().contains("answer: claude:trip1"), "{:?}", t.text());
}

#[test]
fn r_cli_3_esc_and_ctrl_c_cancel_and_change_nothing() {
    let mut t = asked("no", "[y/N]");
    t.write(b"\x1b");
    assert_eq!(ends(&mut t), Some(1), "{:?}", t.text());
    assert!(
        t.text().contains("✗ Cancelled, nothing changed") && !t.text().contains("answer:"),
        "{:?}",
        t.text()
    );

    let mut t = asked("text", "? Name this machine");
    t.write(b"\x03");
    assert_eq!(ends(&mut t), Some(130), "{:?}", t.text());
    assert!(
        t.text().contains("✗ Cancelled, nothing changed"),
        "{:?}",
        t.text()
    );
}

/// With no terminal: `(answered?, stdout, the error's JSON)`. A word after
/// the kind stands for the value of the flag that answers it.
fn off_terminal(args: &[&str], env: &[(&str, &str)]) -> (bool, String, Value) {
    let mut c = gruntas(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.stdin(Stdio::null()).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let err: Value = serde_json::from_slice(&out.stderr).unwrap_or(Value::Null);
    (out.status.success(), stdout, err)
}

#[test]
fn r_cli_4_no_terminal_answers_from_the_flag_its_variable_and_a_safe_default() {
    let (ok, out, _) = off_terminal(&["pick", "claude:trip1"], &[]);
    assert!(ok && out.contains("claude:trip1"), "{out}");
    let (ok, out, _) = off_terminal(&["text"], &[("GRUNTAS_TEST_NAME", "studio")]);
    assert!(ok && out.contains("studio"), "{out}");
    let (ok, out, _) = off_terminal(&["yes"], &[]);
    assert!(ok && out.contains("false"), "the safe default: {out}");
    let (ok, out, _) = off_terminal(&["destructive", "yes"], &[]);
    assert!(ok && out.contains("true"), "{out}");
}

#[test]
fn r_cli_4_no_terminal_and_no_answer_is_needs_answer_with_the_question() {
    let (ok, out, err) = off_terminal(&["pick"], &[]);
    assert!(!ok && out.is_empty());
    let e = &err["error"];
    assert_eq!(e["error"], "needs_answer", "{err}");
    assert_eq!(e["message"], "Which account should this run on?");
    assert_eq!(e["question"]["kind"], "select");
    assert_eq!(e["question"]["flag"], "--account");
    assert_eq!(e["question"]["default"], "claude:herder");
    assert_eq!(e["question"]["choices"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        e["fix_command"],
        "gruntas __input pick --account claude:herder"
    );
    let (ok, _, err) = off_terminal(&["destructive"], &[]);
    assert!(!ok);
    assert_eq!(
        (
            err["error"]["error"].as_str(),
            err["error"]["fix_command"].as_str()
        ),
        (
            Some("needs_answer"),
            Some("gruntas __input destructive --yes")
        )
    );
}

/// A question about who can read the person's sessions takes no flag,
/// variable or default, and with no terminal is refused as need_person
/// refuses: `confirmation_required`, exit 1. The test suite still answers
/// it, as before.
#[test]
fn r_cli_4_a_session_access_question_is_refused_off_a_terminal_as_today() {
    let (ok, out, err) = off_terminal(&["person", "yes"], &[]);
    assert!(!ok && out.is_empty());
    assert_eq!(err["error"]["error"], "confirmation_required", "{err}");
    let (ok, out, _) = off_terminal(
        &["person"],
        &[
            ("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1"),
            ("GRUNTAS_TEST_ANSWERS", "y"),
        ],
    );
    assert!(ok && out.contains("true"), "{out}");
}

/// The screen as a person sees it, trailing spaces trimmed, without the
/// debug command's own `answer:` line.
fn shown(t: &pty::Pty) -> String {
    let lines: Vec<String> = t
        .screen()
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("answer:"))
        .collect();
    lines.join("\n") + "\n"
}

/// Held to its golden screen, which `GRUNTAS_BLESS=1` rewrites.
fn golden(name: &str, text: &str) {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screens")
        .join(format!("{name}.txt"));
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, text).unwrap();
    }
    assert_eq!(
        text,
        std::fs::read_to_string(&file).unwrap_or_default(),
        "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
    );
}

/// R-CLI-3, L16: the mockup's inputs, asked, answered and cancelled, and
/// with no terminal, as goldens the lint holds.
#[test]
fn r_cli_3_the_three_inputs_as_goldens() {
    let mut t = asked("text", "? Name this machine [elvinas-mbp]:");
    golden("input-text-asked", &shown(&t));
    t.write(b"studio\r");
    assert_eq!(ends(&mut t), Some(0));
    golden("input-text-answered", &shown(&t));

    let mut t = asked("no", "[y/N]");
    golden("input-yes-no-asked", &shown(&t));
    t.write(b"\x03");
    let _ = ends(&mut t);
    golden("error-input-cancelled", &shown(&t));

    let mut t = asked("pick", "Type to filter");
    std::thread::sleep(Duration::from_millis(200));
    golden("input-pick-asked", &shown(&t));
    t.write(b"\r");
    let _ = ends(&mut t);

    // No terminal, as a person would read it.
    let out = gruntas(&["pick", "--format", "human"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    golden(
        "error-input-no-terminal",
        &format!(
            "$ gruntas __input pick\n{}",
            String::from_utf8_lossy(&out.stderr).replace(" --format human", "")
        ),
    );
}
