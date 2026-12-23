//! One failure shape for everything: the registry's, object storage's, and
//! this client's own, flattened into the same map so every reader downstream
//! reads them the same way.

use serde_json::Value;
use std::collections::BTreeMap;

/// A failure as the wire carries it: an HTTP status (0 when nothing answered)
/// and the flattened body. The body is ordered by key because the Go client
/// kept it in a map, and every rendering of it is sorted.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub status: u16,
    pub body: BTreeMap<String, Value>,
}

impl Error {
    /// The stable error identifier, e.g. checksum_mismatch; `http_<status>` when
    /// the body named none.
    pub fn code(&self) -> String {
        match self.body.get("error") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => format!("http_{}", self.status),
        }
    }

    /// The human- and agent-readable remedy, when there is one. An error
    /// built from a Problem (CLI language D2) carries its command alone in
    /// the body's `fix`; said here, where it is read inside a sentence, it
    /// is what happened, why, and the command.
    pub fn fix(&self) -> String {
        if self.status == 0
            && let Some(said) = problem_sentence(&|k| self.body.get(k))
        {
            return said;
        }
        match self.body.get("fix") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }

    /// An explicit verdict wins; absent one, 429 and 5xx are worth another
    /// attempt and nothing else is.
    pub fn retryable(&self) -> bool {
        match self.body.get("retryable") {
            Some(Value::Bool(b)) => *b,
            _ => self.status == 429 || self.status >= 500,
        }
    }
}

/// An error built from a Problem (CLI language D2), said as one sentence:
/// what happened, why, and the hint with its command. `None` for any other
/// error. `get` reads the error's keys.
fn problem_sentence<'a>(get: &dyn Fn(&str) -> Option<&'a Value>) -> Option<String> {
    let said = |k: &str| get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    // A Problem says a why, a hint or a command; an error that is none (an
    // unconverted one, a registry's) carries `fix_command: null` in JSON.
    let problem = get("status").and_then(Value::as_u64).unwrap_or(0) == 0
        && (said("why").is_some() || said("hint").is_some() || said("fix_command").is_some());
    let what = said("message").filter(|_| problem)?;
    // Sentences joined with a full stop, unless one ends a question.
    let join = |a: String, b: &str| {
        if a.ends_with(['?', '!']) {
            format!("{a} {b}")
        } else {
            format!("{a}. {b}")
        }
    };
    let mut out = what.trim_end_matches('.').to_string();
    if let Some(why) = said("why") {
        out = join(out, why.trim_end_matches('.'));
    }
    let cmd = said("fix_command").or_else(|| said("fix").filter(|_| said("hint").is_some()));
    if let Some(cmd) = cmd {
        out = join(out, &format!("{}: {cmd}", said("hint").unwrap_or("Run")));
    }
    Some(out)
}

/// The sentence a JSON error tells (its `error` object, as another gruntas
/// wrote it): a Problem's whole sentence, else its `fix`, else its
/// `message`. What a reader of another process's failure says.
pub fn reason(error: &Value) -> Option<String> {
    problem_sentence(&|k| error.get(k)).or_else(|| {
        error
            .get("fix")
            .or_else(|| error.get("message"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code())
    }
}

impl std::error::Error for Error {}

/// A client-side failure in the same shape as a server-side one.
pub fn fail(code: &str, fix: impl Into<String>) -> Error {
    let mut body = BTreeMap::new();
    body.insert("error".into(), Value::String(code.into()));
    body.insert("fix".into(), Value::String(fix.into()));
    body.insert("retryable".into(), Value::Bool(false));
    Error { status: 0, body }
}

/// The refusal a private upload with no key gets, raised before anything is
/// sent: a keyless upload lands in the one shared anonymous workspace, so there
/// is nothing for it to be private to. Shared by the CLI and the MCP server so
/// both refuse in the same words.
pub fn private_needs_key() -> Error {
    fail(
        "private_needs_key",
        "a private upload needs an API key: a keyless upload lands in the shared anonymous \
         workspace, which nobody is a member of, so there is nothing for it to be private to. \
         Run gruntas login, or push it public",
    )
}
