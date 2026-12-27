//! pi's tool calls, as the evaluator judges them: what the daemon's
//! permission check (`direction::pi_gate`, D10) answers the gate in a pi
//! session gruntas started, so pi gets the verdicts Claude Code and Codex
//! get (R-DIR-5).
//!
//! pi's own tools take a `path` it resolves as `resolve` does here: a
//! leading `@` dropped, `~` the home, anything relative from the working
//! directory. A `file:` URL is `Other`, so asked about: pi hands it to
//! node's `fileURLToPath`, which takes a host, decodes `%` escapes (`%2e%2e`
//! is `..`), reads `\` as `/` and drops `?…` and `#…`, so it opens a file
//! other than the one the URL spells, and no allow rule or grant covers
//! it (`judge`). A search's glob that climbs out
//! (`..`) or is absolute is judged by where it reaches too. The engine's
//! own shell in a sandboxed pi (`pi::SANDBOX_TOOL`) is judged as `bash`;
//! pi's own `bash`, which no sandbox holds, never runs unasked where only a
//! confined command does (`Commands::Any`). Any other tool
//! (an extension's, an MCP server's) is `Other`: asked about unless a rule
//! says otherwise.

use super::profile::Commands;
use super::{Access, Call, Gate, Verdict};
use gruntas_client::direction::pi_gate::CallAsk;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// The tool of the engine's sandbox extension (`crate::pi`): a name of its own, since `--tools bash`
/// would turn pi's own `bash` back on (pi 1.10, seen live) where the
/// extension did not load. Allowed alone, a name nothing else gives leaves
/// no shell at all then.
pub const SANDBOX_TOOL: &str = "gruntas_bash";

/// `ask`, judged by `gate`. An `Ask` is the engine's to put to the
/// person; the gate runs only on an allow.
///
/// A bash call meets the tooling and paste guards first, as Claude Code's
/// does in its `PreToolUse` (`claude::shell_guard`): what they refuse is
/// denied, and a line they cannot read is asked about, whatever the allow
/// rules say. pi's extension has an older hook for `gruntas run pi`, but it
/// lets a call run when `gruntas` is slow or missing, so the gate does not
/// rest on it.
pub fn judge(gate: &Gate, ask: &CallAsk) -> Verdict {
    let p = gate.policy();
    let tool = plain(&ask.tool);
    if tool == "bash"
        && let Some(command) = ask.input.get("command").and_then(Value::as_str)
        && let Some(answer) = crate::paste_guard::bash_answer(command, &p.cwd, p.chats_own(), true, true)
    {
        let out = &answer["hookSpecificOutput"];
        let reason = out["permissionDecisionReason"].as_str().unwrap_or("gruntas refused this command").to_string();
        return if out["permissionDecision"] == "ask" { Verdict::Ask { reason, remember: Vec::new() } } else { Verdict::Deny(reason) };
    }
    let call = call_of(&ask.tool, &ask.input, &p.cwd, p.home.as_deref());
    // A built-in tool's call gruntas cannot place (a `file:` URL, an input
    // of a shape it doesn't know) is `Other`: no path rule, deny or fence
    // can meet it, but a bare `Read`, `Edit` or `Write` allow rule or grant
    // would. So no allow covers it, and nothing is offered to remember: a
    // deny stands, anything else is asked, every time.
    if matches!(call.access, Access::Other) && matches!(tool, "bash" | "read" | "write" | "edit" | "grep" | "find" | "ls") {
        return match gate.verdict(&call) {
            Verdict::Deny(reason) => Verdict::Deny(reason),
            Verdict::Ask { reason, .. } => Verdict::Ask { reason, remember: Vec::new() },
            Verdict::Allow(_) => Verdict::Ask { reason: format!("pi's {} was given a path gruntas cannot place (a file: URL opens a file other than the one it spells); give the plain path instead", ask.tool), remember: Vec::new() },
        };
    }
    // pi's searches read a whole directory, and nothing but this gate holds
    // them to a Read rule (Claude Code applies its own inside its Grep):
    // where any Read deny or ask rule exists, they are asked about, after
    // a deny rule has had its say.
    if matches!(ask.tool.as_str(), "grep" | "find" | "ls")
        && super::profile::read_rules(p)
        && !matches!(gate.verdict(&call), Verdict::Deny(_))
    {
        return Verdict::Ask { reason: format!("pi's {} reads a whole directory, and a Read deny or ask rule could hold a file under it", ask.tool), remember: Vec::new() };
    }
    match gate.verdict(&call) {
        Verdict::Allow(_) if ask.tool == "bash" && p.started.as_ref().is_some_and(|s| s.commands == Commands::Any) => Verdict::Ask { reason: "pi's own bash runs outside this session's sandbox".into(), remember: Vec::new() },
        v => v,
    }
}

/// `tool`, the sandbox's shell under the name of the one it stands for.
fn plain(tool: &str) -> &str {
    if tool == SANDBOX_TOOL { "bash" } else { tool }
}

/// pi's call of `tool` with `input`, in `cwd`.
pub fn call_of(tool: &str, input: &Value, cwd: &Path, home: Option<&Path>) -> Call {
    let field = |k: &str| input.get(k).and_then(Value::as_str);
    // A field there but not a string, or one a tool needs missing, is an
    // input gruntas can't say what it reaches: `Other`, so asked about.
    let odd = |k: &str| input.get(k).is_some_and(|v| !v.is_string());
    let tool = plain(tool);
    let path = field("path").map(|p| resolve(p, cwd, home));
    let access = match tool {
        "bash" | "read" | "write" | "edit" | "grep" | "find" | "ls" if !input.is_object() || ["path", "command", "pattern", "glob"].iter().any(|k| odd(k)) => Access::Other,
        "read" | "write" | "edit" | "grep" | "find" | "ls" if ["path", "pattern", "glob"].iter().any(|k| field(k).is_some_and(url)) => Access::Other,
        "bash" => field("command").map_or(Access::Other, |c| Access::Bash(c.to_string())),
        "read" => path.map_or(Access::Other, |p| Access::Read(vec![p])),
        "write" | "edit" => path.map_or(Access::Other, |p| Access::Edit(vec![p])),
        "grep" | "find" | "ls" => {
            let base = path.unwrap_or_else(|| cwd.to_path_buf());
            let glob = field(if tool == "find" { "pattern" } else { "glob" }).filter(|g| climbs(g)).map(|g| fixed(&resolve(g, &base, home)));
            Access::Read([base].into_iter().chain(glob).collect())
        }
        _ => Access::Other,
    };
    let tool = match tool {
        "bash" => "Bash",
        "read" => "Read",
        "write" => "Write",
        "edit" => "Edit",
        "grep" => "Grep",
        "find" => "Glob",
        "ls" => "LS",
        other => other,
    };
    Call { tool: tool.into(), access, subject: None }
}

/// `p` with pi's own normalisation: its odd spaces made plain, a leading
/// `@` dropped.
fn normalised(p: &str) -> String {
    let p: String = p.chars().map(|c| if matches!(c, '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}') { ' ' } else { c }).collect();
    p.strip_prefix('@').map(str::to_string).unwrap_or(p)
}

/// Whether pi reads `p` as a `file:` URL (in any case, with any spaces
/// before it): where it leads is node's to say, not the text's.
fn url(p: &str) -> bool {
    normalised(p).trim_start().get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:"))
}

/// A path as pi's tools resolve it. (A `file:` URL never gets here.)
fn resolve(p: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    let p = normalised(p);
    let p = p.as_str();
    let p = match (p, home) {
        ("~", Some(h)) => h.to_path_buf(),
        (p, Some(h)) if p.starts_with("~/") => h.join(&p[2..]),
        // pi expands `~` to a home gruntas doesn't know: somewhere outside.
        (p, None) if p == "~" || p.starts_with("~/") => PathBuf::from("/"),
        (p, _) => PathBuf::from(p),
    };
    let joined = if p.is_absolute() { p } else { cwd.join(p) };
    // Lexically, as node's `path.resolve` does.
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Whether a glob reaches past where it is searched from.
fn climbs(g: &str) -> bool {
    Path::new(g).is_absolute() || g.starts_with('~') || Path::new(g).components().any(|c| c == Component::ParentDir)
}

/// A glob's fixed part: the directories before its first wildcard.
fn fixed(g: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    for c in g.components() {
        if c.as_os_str().to_string_lossy().contains(['*', '?', '[', '{']) {
            break;
        }
        root.push(c);
    }
    root
}
