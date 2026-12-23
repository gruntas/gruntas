//! What the head of a session's transcript says (W1 D6, R-BRD-6): its
//! session id, working directory, first time and the person's first
//! prompt, for the board's title and for discovering sessions that never
//! registered.
//!
//! Bounded: at most `HEAD_BYTES` of a file and `HEAD_LINES` lines are read,
//! a line longer than `LONGEST_LINE` is passed over, the file is opened
//! without following a symlink, and a line that is not JSON, or not of a
//! known shape, is skipped. Nothing read is executed or expanded.
//!
//! Three shapes are known, one JSON object a line:
//!
//! - Claude Code: `{"type":"user","message":{"role":"user","content":…},
//!   "sessionId","cwd","timestamp"}`, content a string or text parts;
//!   `isMeta` and `isSidechain` lines are not the person's.
//! - Codex rollouts: a `session_meta` line (`payload.id`, `payload.cwd`,
//!   `payload.timestamp`), then `event_msg` lines, the person's typed as
//!   `user_message`; its `response_item` messages, AGENTS.md among them,
//!   are not taken.
//! - pi: `{"type":"message","message":{"role":"user","content":[…]}}`.
//!
//! A user message that opens with `<` is the harness's own context (Codex's
//! `<environment_context>`, Claude Code's `<command-name>`), not a prompt.

use serde_json::Value;
use std::io::Read;
use std::path::Path;

/// The most bytes of a transcript read.
pub const HEAD_BYTES: u64 = 256 << 10;
/// The most lines of it looked at.
pub const HEAD_LINES: usize = 400;
/// A line longer than this is passed over whole.
pub const LONGEST_LINE: usize = 64 << 10;

/// What a transcript's head says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    /// Its first entry's time.
    pub started: Option<jiff::Timestamp>,
    /// The person's first prompt, whole.
    pub first_prompt: Option<String>,
}

/// The head of the file at `path`, read as the module says. None when it
/// cannot be opened (missing, a symlink, not a file).
pub fn read(path: &Path) -> Option<Head> {
    let bytes = head_bytes(path)?;
    Some(parse(&bytes))
}

/// At most `HEAD_BYTES` of the regular file at `path`, never through a
/// symlink.
pub fn head_bytes(path: &Path) -> Option<Vec<u8>> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let f = o.open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(HEAD_BYTES).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// `bytes`, the head of a transcript, read.
pub fn parse(bytes: &[u8]) -> Head {
    let mut h = Head::default();
    for line in bytes.split(|b| *b == b'\n').take(HEAD_LINES) {
        if line.len() > LONGEST_LINE || line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        take(&mut h, &v);
        if h.first_prompt.is_some() && h.session_id.is_some() && h.cwd.is_some() {
            break;
        }
    }
    h
}

fn take(h: &mut Head, v: &Value) {
    let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let payload = &v["payload"];
    if h.started.is_none() {
        h.started = [&v["timestamp"], &payload["timestamp"]]
            .into_iter()
            .find_map(|t| t.as_str()?.parse().ok());
    }
    if h.session_id.is_none() {
        h.session_id = s(&v["sessionId"]).or_else(|| {
            (v["type"] == "session_meta")
                .then(|| s(&payload["id"]))
                .flatten()
        });
    }
    if h.cwd.is_none() {
        h.cwd = s(&v["cwd"]).or_else(|| s(&payload["cwd"]));
    }
    if h.first_prompt.is_none() {
        h.first_prompt = prompt(v).filter(|p| !p.starts_with('<'));
    }
}

/// The person's prompt on line `v`, trimmed, when it is one.
fn prompt(v: &Value) -> Option<String> {
    let text = match v["type"].as_str()? {
        // Claude Code.
        "user"
            if v["isMeta"] != true
                && v["isSidechain"] != true
                && v["message"]["role"] == "user" =>
        {
            content(&v["message"]["content"])
        }
        // pi.
        "message" if v["message"]["role"] == "user" => content(&v["message"]["content"]),
        // Codex: what the person typed. Its `response_item` user messages
        // carry its own context too (AGENTS.md, the environment), so only
        // the typed one is taken.
        "event_msg" if v["payload"]["type"] == "user_message" => {
            v["payload"]["message"].as_str().map(str::to_string)
        }
        _ => None,
    }?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

/// A message's text: a string, or its text parts joined (`text`,
/// `input_text`), tool results and images left out.
fn content(c: &Value) -> Option<String> {
    match c {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| matches!(p["type"].as_str(), Some("text" | "input_text")))
                .filter_map(|p| p["text"].as_str())
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claude_code_transcript_gives_its_first_prompt_id_and_directory() {
        let t = concat!(
            r#"{"type":"summary","summary":"x"}"#,
            "\n",
            "not json at all\n",
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"Caveat: meta"},"sessionId":"s1","cwd":"/w","timestamp":"2026-12-14T10:00:00Z"}"#,
            "\n",
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"},"sessionId":"s1"}"#,
            "\n",
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"fix the flaky checkout test\nplease"}]},"sessionId":"s1"}"#,
            "\n",
            r#"{"type":"user","message":{"role":"user","content":"a later prompt"},"sessionId":"s1"}"#,
            "\n",
        );
        let h = parse(t.as_bytes());
        assert_eq!(
            h.first_prompt.as_deref(),
            Some("fix the flaky checkout test\nplease")
        );
        assert_eq!(
            (h.session_id.as_deref(), h.cwd.as_deref()),
            (Some("s1"), Some("/w"))
        );
        assert_eq!(h.started, Some("2026-12-14T10:00:00Z".parse().unwrap()));
    }

    #[test]
    fn a_codex_rollout_gives_the_typed_prompt_not_its_context() {
        let t = concat!(
            r#"{"timestamp":"2026-12-14T09:00:00Z","type":"session_meta","payload":{"id":"0199-codex","timestamp":"2026-12-14T09:00:00Z","cwd":"/repo"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}"#,
            "\n",
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /repo"}]}}"##,
            "\n",
            r#"{"type":"event_msg","payload":{"type":"user_message","message":"bump rails to 8.1"}}"#,
            "\n",
        );
        let h = parse(t.as_bytes());
        assert_eq!(
            (
                h.session_id.as_deref(),
                h.cwd.as_deref(),
                h.first_prompt.as_deref()
            ),
            (Some("0199-codex"), Some("/repo"), Some("bump rails to 8.1"))
        );
    }

    #[test]
    fn no_prompt_gives_no_title_and_garbage_gives_nothing() {
        assert_eq!(parse(b"{\"type\":\"summary\"}\n").first_prompt, None);
        assert_eq!(parse(b"\x00\xff garbage\n{{{\n"), Head::default());
    }

    #[test]
    fn a_line_past_the_longest_is_passed_over() {
        let long = format!(
            r#"{{"type":"user","message":{{"role":"user","content":"{}"}}}}"#,
            "x".repeat(LONGEST_LINE)
        );
        let t = format!(
            "{long}\n{}\n",
            r#"{"type":"user","message":{"role":"user","content":"short"}}"#
        );
        assert_eq!(parse(t.as_bytes()).first_prompt.as_deref(), Some("short"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_followed() {
        let d =
            std::env::temp_dir().join(format!("gruntas-transcript-head-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let real = d.join("real.jsonl");
        std::fs::write(
            &real,
            r#"{"type":"user","message":{"role":"user","content":"secret"}}"#,
        )
        .unwrap();
        let link = d.join("link.jsonl");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(read(&link).is_none());
        assert_eq!(read(&real).unwrap().first_prompt.as_deref(), Some("secret"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
