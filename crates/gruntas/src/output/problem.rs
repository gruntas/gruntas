//! What an error and a question are built from (CLI language D2, D4).
//!
//! A [`Problem`] is what happened, why, the one command that fixes it and
//! the code: a person reads the first three in four parts, and the JSON
//! envelope carries all four (`message`, `why`, `fix_command`, `error`). It
//! becomes the one failure shape everything already carries,
//! [`gruntas_api::Error`], so it travels through every `?` as before.
//!
//! A [`Question`] is an input as data: what is asked, how it is answered,
//! and the flag (and environment variable) that answers it with no person
//! at a terminal.

use super::ui::{Glyph, hint_lines};
use super::{DIM, paint};
use gruntas_api::Error;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What an input asks for (D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionKind {
    Text,
    Boolean,
    Select,
}

/// Who answers a question with no terminal (D4): a flag (or its environment
/// variable, or a safe default), or only a person at a terminal, for the
/// questions that change who can read the person's sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnsweredBy {
    Flag,
    Person,
}

/// An input as data (D4): what `needs_answer` carries, and what `--agents`
/// lists for a command.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Question {
    /// Stable within its command: `account`, `approve`.
    pub id: String,
    pub kind: QuestionKind,
    /// As a person reads it: `Which account should this run on?`
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Whether, with no terminal and no flag, the default answers it.
    pub safe_to_default: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// The flag that answers it: `--account`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
    /// That flag's environment variable, where the catalog has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    pub answered_by: AnsweredBy,
    /// A text answer that is not echoed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

impl Question {
    fn new(id: &str, kind: QuestionKind, message: impl Into<String>) -> Question {
        Question {
            id: id.into(),
            kind,
            message: message.into(),
            default: None,
            safe_to_default: false,
            choices: Vec::new(),
            flag: None,
            env: None,
            answered_by: AnsweredBy::Flag,
            secret: false,
        }
    }

    pub fn text(id: &str, message: impl Into<String>) -> Question {
        Question::new(id, QuestionKind::Text, message)
    }

    pub fn yes_no(id: &str, message: impl Into<String>) -> Question {
        Question::new(id, QuestionKind::Boolean, message)
    }

    pub fn select<S: Into<String>>(
        id: &str,
        message: impl Into<String>,
        choices: impl IntoIterator<Item = S>,
    ) -> Question {
        Question {
            choices: choices.into_iter().map(Into::into).collect(),
            ..Question::new(id, QuestionKind::Select, message)
        }
    }

    pub fn default(mut self, d: impl Into<String>) -> Question {
        self.default = Some(d.into());
        self
    }

    /// The default answers it when no one can be asked.
    pub fn safe_default(mut self, d: impl Into<String>) -> Question {
        self.default = Some(d.into());
        self.safe_to_default = true;
        self
    }

    pub fn flag(mut self, flag: &str) -> Question {
        self.flag = Some(flag.into());
        self
    }

    pub fn env(mut self, var: &str) -> Question {
        self.env = Some(var.into());
        self
    }

    /// A question about who can read the person's sessions: a terminal and
    /// a person only, never a flag (D4's exception).
    pub fn person_only(mut self) -> Question {
        self.answered_by = AnsweredBy::Person;
        self.flag = None;
        self.env = None;
        self.safe_to_default = false;
        self
    }

    pub fn secret(mut self) -> Question {
        self.secret = true;
        self
    }
}

/// An error as it is built (D2): what happened, why, the one command that
/// fixes it, and the code a script branches on.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub code: String,
    /// Line 1: what happened.
    pub what: String,
    /// One line: why.
    pub why: Option<String>,
    /// `(label, command)`: `→ label:` and the command alone under it.
    pub fix: Option<(String, String)>,
    /// Whether the fix runs here as it is: not on another machine.
    pub fix_here: bool,
    /// The question that would answer it, for `needs_answer`.
    pub question: Option<Question>,
    pub retryable: bool,
    /// More for a parser, never shown to a person.
    pub data: BTreeMap<String, Value>,
}

impl Problem {
    pub fn new(code: &str, what: impl Into<String>) -> Problem {
        Problem {
            code: code.into(),
            what: what.into(),
            why: None,
            fix: None,
            fix_here: true,
            question: None,
            retryable: false,
            data: BTreeMap::new(),
        }
    }

    pub fn why(mut self, why: impl Into<String>) -> Problem {
        self.why = Some(why.into());
        self
    }

    pub fn fix(mut self, label: impl Into<String>, command: impl Into<String>) -> Problem {
        self.fix = Some((label.into(), command.into()));
        self
    }

    /// A fix the person runs on another machine: said, never a
    /// `fix_command` a script would run here.
    pub fn fix_elsewhere(
        mut self,
        label: impl Into<String>,
        command: impl Into<String>,
    ) -> Problem {
        self.fix = Some((label.into(), command.into()));
        self.fix_here = false;
        self
    }

    pub fn retryable(mut self) -> Problem {
        self.retryable = true;
        self
    }

    /// A key only a parser reads.
    pub fn data(mut self, key: &str, value: impl Into<Value>) -> Problem {
        self.data.insert(key.into(), value.into());
        self
    }

    /// No terminal, and nothing answered `q` (D4): `needs_answer`, naming
    /// the flag that would have, with the question as data. `command` is the
    /// command as it was run (`gruntas run claude`), which the fix repeats
    /// with the flag.
    pub fn needs_answer(q: Question, command: &str) -> Problem {
        let why = match (&q.answered_by, &q.flag) {
            (AnsweredBy::Person, _) => "Only a person at a terminal can answer this",
            _ => "No terminal to ask in",
        };
        let fix = q
            .flag
            .as_ref()
            .filter(|_| q.answered_by == AnsweredBy::Flag)
            .map(|flag| {
                let value = q
                    .default
                    .clone()
                    .or_else(|| q.choices.first().cloned())
                    .unwrap_or_else(|| format!("<{}>", q.id));
                (
                    "Name it".to_string(),
                    format!("{command} {}", flag_with(flag, q.kind, &value))
                        .trim()
                        .to_string(),
                )
            });
        Problem {
            code: "needs_answer".into(),
            what: q.message.clone(),
            why: Some(why.into()),
            fix: None,
            fix_here: true,
            question: Some(q),
            retryable: false,
            data: BTreeMap::new(),
        }
        .with_fix(fix)
    }

    fn with_fix(mut self, fix: Option<(String, String)>) -> Problem {
        self.fix = fix;
        self
    }

    /// The command a script can run here as it is, or none: not one for
    /// another machine, and not one with a placeholder (`<id>`, `...`).
    pub fn fix_command(&self) -> Option<&str> {
        let placeholder = |c: &str| c.contains('<') || c.contains("...") || c.contains('…');
        self.fix
            .as_ref()
            .map(|(_, c)| c.as_str())
            .filter(|c| self.fix_here && !placeholder(c))
    }

    /// The four parts, for a person: `✗ what`, `  why`, a blank line, and
    /// `→ label:` over the command. No code, no id.
    pub fn human(&self, colour: bool) -> Vec<String> {
        // What was typed rides in these: no control character reaches the
        // terminal.
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
        let mut lines = vec![format!(
            "{} {}",
            Glyph::Fail.paint(colour),
            clean(&self.what)
        )];
        if let Some(why) = &self.why {
            lines.push(paint(colour, DIM, &format!("  {}", clean(why))));
        }
        if let Some((label, cmd)) = &self.fix {
            lines.push(String::new());
            lines.extend(hint_lines(colour, &clean(label), &clean(cmd)));
        }
        lines
    }

    /// The JSON envelope's `error` (D2): its existing keys (`error`, `fix`,
    /// `retryable`) and `message`, `fix_command` and `question`.
    pub fn body(&self) -> BTreeMap<String, Value> {
        let mut b = self.data.clone();
        b.insert("error".into(), json!(self.code));
        b.insert("message".into(), json!(self.what));
        if let Some(why) = &self.why {
            b.insert("why".into(), json!(why));
        }
        // `fix` is kept, filled from the fix command: the remedy a reader of
        // the old envelope took from it.
        let fix = self
            .fix
            .as_ref()
            .map(|(_, c)| c.clone())
            .or_else(|| self.why.clone())
            .unwrap_or_default();
        b.insert("fix".into(), json!(fix));
        b.insert("fix_command".into(), json!(self.fix_command()));
        if let Some((label, _)) = &self.fix {
            b.insert("hint".into(), json!(label));
        }
        b.insert(
            "question".into(),
            serde_json::to_value(&self.question).expect("a question serializes"),
        );
        b.insert("retryable".into(), json!(self.retryable));
        b
    }

    /// Read back from an error that carries one.
    pub fn from_error(err: &Error) -> Option<Problem> {
        let b = &err.body;
        let said = |k: &str| {
            b.get(k)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        };
        // Built from a Problem: it has a message and a fix_command key, and a
        // why, a hint or a command; an unconverted error's JSON has nulls.
        // (An unconverted error always has its text in `fix`.)
        let problem = b.contains_key("fix_command")
            && said("message")
            && (said("why") || said("hint") || said("fix_command") || !said("fix"));
        if err.status != 0 || !problem {
            return None;
        }
        let s = |k: &str| b.get(k).and_then(Value::as_str).map(str::to_string);
        let fix = match (s("hint"), s("fix_command")) {
            (Some(label), Some(cmd)) => Some((label, cmd)),
            (Some(label), None) => s("fix").map(|cmd| (label, cmd)),
            (None, Some(cmd)) => Some(("Run".to_string(), cmd)),
            _ => None,
        };
        let fix_here = fix.is_none()
            || s("fix_command").is_some()
            || s("fix").is_some_and(|c| c.contains('<') || c.contains("...") || c.contains('…'));
        let question = b
            .get("question")
            .filter(|q| !q.is_null())
            .and_then(question_from);
        let known = [
            "error",
            "message",
            "why",
            "fix",
            "fix_command",
            "hint",
            "question",
            "retryable",
        ];
        let data = b
            .iter()
            .filter(|(k, _)| !known.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Some(Problem {
            code: err.code(),
            what: s("message").unwrap_or_default(),
            why: s("why"),
            fix,
            fix_here,
            question,
            retryable: err.retryable(),
            data,
        })
    }
}

fn question_from(v: &Value) -> Option<Question> {
    let kind = match v.get("kind")?.as_str()? {
        "text" => QuestionKind::Text,
        "boolean" => QuestionKind::Boolean,
        "select" => QuestionKind::Select,
        _ => return None,
    };
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Question {
        id: s("id").unwrap_or_default(),
        kind,
        message: s("message").unwrap_or_default(),
        default: s("default"),
        safe_to_default: v
            .get("safe_to_default")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        choices: v
            .get("choices")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        flag: s("flag"),
        env: s("env"),
        answered_by: if s("answered_by").as_deref() == Some("person") {
            AnsweredBy::Person
        } else {
            AnsweredBy::Flag
        },
        secret: v.get("secret").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// The command line that answers with a flag: `--account claude:herder`,
/// `--yes` for a yes.
fn flag_with(flag: &str, kind: QuestionKind, value: &str) -> String {
    // A positional (`<host>`): the value in its place, or the token itself.
    if flag.starts_with('<') {
        return match value {
            v if v.starts_with('<') => flag.to_string(),
            v if v.contains(' ') => format!("\"{v}\""),
            v => v.to_string(),
        };
    }
    match kind {
        QuestionKind::Boolean => flag.to_string(),
        _ if value.contains(' ') => format!("{flag} \"{value}\""),
        _ => format!("{flag} {value}"),
    }
}

impl From<Problem> for Error {
    fn from(p: Problem) -> Error {
        Error {
            status: 0,
            body: p.body(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_cli_2_a_problem_renders_in_four_parts() {
        let p = Problem::new("no_account", "No account called work")
            .why("Accounts here: claude, claude:herder, claude:trip1")
            .fix("Connect it", "gruntas connect anthropic --name work");
        assert_eq!(
            p.human(false).join("\n"),
            "✗ No account called work\n  Accounts here: claude, claude:herder, claude:trip1\n\n→ Connect it:\n    gruntas connect anthropic --name work"
        );
        let painted = p.human(true).join("\n");
        assert!(painted.starts_with("\x1b[31m✗\x1b[0m No account called work"));
        assert!(!painted.contains("no_account"), "no code in human output");
        // What happened alone, with no why and no fix, is one line, and reads
        // back as a Problem.
        assert_eq!(
            Problem::new("x", "Nothing to do").human(false),
            ["✗ Nothing to do"]
        );
        let alone: Error = Problem::new("selection_cancelled", "Cancelled, nothing changed").into();
        assert_eq!(
            Problem::from_error(&alone).map(|p| p.what),
            Some("Cancelled, nothing changed".to_string())
        );
    }

    #[test]
    fn r_cli_2_a_problem_serializes_with_message_fix_command_and_question() {
        let p = Problem::new("not_announced", "Not visible to your other machines")
            .why("The server is running but hasn't announced")
            .fix("Fix it", "gruntas doctor --fix");
        let b = serde_json::to_value(p.body()).unwrap();
        assert_eq!(
            b,
            json!({
                "error": "not_announced",
                "message": "Not visible to your other machines",
                "why": "The server is running but hasn't announced",
                "fix": "gruntas doctor --fix",
                "fix_command": "gruntas doctor --fix",
                "hint": "Fix it",
                "question": null,
                "retryable": false,
            })
        );
        // No command: `fix` keeps the why, `fix_command` is null.
        let none = serde_json::to_value(Problem::new("x", "What").why("Why").body()).unwrap();
        assert_eq!(
            (none["fix"].as_str(), none["fix_command"].is_null()),
            (Some("Why"), true)
        );
        // Through Error and back.
        let e: Error = p.clone().into();
        assert_eq!(e.code(), "not_announced");
        assert_eq!(e.body["fix"], "gruntas doctor --fix");
        // Read inside a sentence, it is said whole.
        assert_eq!(
            e.fix(),
            "Not visible to your other machines. The server is running but hasn't announced. Fix it: gruntas doctor --fix"
        );
        assert_eq!(Problem::from_error(&e), Some(p));
    }

    #[test]
    fn r_cli_4_a_question_serializes_as_the_spec_says() {
        let q = Question::select(
            "account",
            "Which account should this run on?",
            ["claude:herder", "claude:herder-2", "claude:trip1"],
        )
        .default("claude:herder")
        .flag("--account");
        assert_eq!(
            serde_json::to_value(&q).unwrap(),
            json!({
                "id": "account",
                "kind": "select",
                "message": "Which account should this run on?",
                "default": "claude:herder",
                "safe_to_default": false,
                "choices": ["claude:herder", "claude:herder-2", "claude:trip1"],
                "flag": "--account",
                "answered_by": "flag",
            })
        );
        let person = Question::yes_no("approve", "Approve elvinas-mbp?")
            .flag("--yes")
            .env("GRUNTAS_YES")
            .safe_default("n")
            .person_only();
        let v = serde_json::to_value(&person).unwrap();
        assert_eq!(v["answered_by"], "person");
        assert!(v.get("flag").is_none() && v.get("env").is_none());
        assert_eq!(v["safe_to_default"], false);
        let secret = serde_json::to_value(
            Question::text("token", "Token")
                .secret()
                .env("GRUNTAS_TOKEN"),
        )
        .unwrap();
        assert_eq!(
            (secret["secret"].as_bool(), secret["env"].as_str()),
            (Some(true), Some("GRUNTAS_TOKEN"))
        );
    }

    #[test]
    fn r_cli_4_needs_answer_names_the_flag_and_carries_the_question() {
        let q = Question::select(
            "account",
            "Which account should this run on?",
            ["claude:herder", "claude:trip1"],
        )
        .default("claude:herder")
        .flag("--account");
        let p = Problem::needs_answer(q.clone(), "gruntas run claude");
        assert_eq!(p.code, "needs_answer");
        assert_eq!(
            p.human(false).join("\n"),
            "✗ Which account should this run on?\n  No terminal to ask in\n\n→ Name it:\n    gruntas run claude --account claude:herder"
        );
        let b = p.body();
        assert_eq!(b["question"], serde_json::to_value(&q).unwrap());
        assert_eq!(
            b["fix_command"],
            "gruntas run claude --account claude:herder"
        );
        // A yes/no is answered by the flag alone.
        assert_eq!(
            Problem::needs_answer(
                Question::yes_no("go", "Go?").flag("--yes"),
                "gruntas server install"
            )
            .fix_command(),
            Some("gruntas server install --yes")
        );
        // A positional: the value in its place, quoted with a space, or the
        // usage token when there is none.
        assert_eq!(
            Problem::needs_answer(
                Question::text("host", "Which?").flag("<host>"),
                "gruntas machines add"
            )
            .fix
            .map(|f| f.1),
            Some("gruntas machines add <host>".to_string())
        );
        assert_eq!(
            Problem::needs_answer(
                Question::text("host", "Which?")
                    .default("box")
                    .flag("<host>"),
                "gruntas machines add"
            )
            .fix_command(),
            Some("gruntas machines add box")
        );
        assert_eq!(
            Problem::needs_answer(
                Question::text("n", "Which?")
                    .default("my box")
                    .flag("<name>"),
                "gruntas x"
            )
            .fix_command(),
            Some("gruntas x \"my box\"")
        );
        // A person-only question names no flag.
        let person = Problem::needs_answer(
            Question::yes_no("kit", "Saved the 12 words?").person_only(),
            "gruntas setup",
        );
        assert_eq!(person.fix_command(), None);
        assert_eq!(
            person.why.as_deref(),
            Some("Only a person at a terminal can answer this")
        );
    }
}
