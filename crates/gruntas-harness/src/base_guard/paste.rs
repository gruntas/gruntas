//! The base's paste guard, as `origin/main` (5d6726f2) has it, unchanged but for its
//! paths: `gruntas run pi`'s upload guard runs it first (`super`).

#![allow(dead_code, clippy::all)]

use super::rules;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

/// The argument Codex's hook runs gruntas with: `gruntas __paste-guard`, the
/// hook's input on stdin, its answer on stdout.
pub const HOOK_ARG: &str = "__paste-guard";

/// The most of a `--body-file` read: a body is a comment, not a log.
const MAX_BODY_FILE: u64 = 1 << 20;

const ARTIFACT_PATH: &str = "/a/art_";
const SLUG_LENGTH: usize = 24;

/// Why `command` is not run, when it posts a bare card link to GitHub.
/// `cwd` is where a `--body-file` is read from, moved by a `cd` before it.
pub fn refusal(command: &str, cwd: &Path) -> Option<String> {
    if !command.contains("gh") {
        return None;
    }
    let (rest, heredocs) = heredocs(command);
    let mut dir = cwd.to_path_buf();
    let mut bodies = Vec::new();
    for c in rules::split(&rest).commands {
        match c.words.as_slice() {
            [cd, to] if cd == "cd" && !c.dynamic[1] => dir = dir.join(to),
            _ => bodies.extend(
                gh_post(&c)
                    .map(|args| bodies_of(&args, &heredocs, &dir))
                    .unwrap_or_default(),
            ),
        }
    }
    let bare = bodies.iter().find_map(|b| bare_link(b))?;
    Some(message(&bare))
}

/// The refusal the model reads.
fn message(link: &str) -> String {
    format!(
        "gruntas did not run this: the body carries a bare gruntas card link ({link}), and GitHub shows a bare card link as a plain link that tells the reader nothing. \
         Put the artifact's gruntas block there instead: paste.markdown from gruntas uploads show <link> --json, the markdown form on a publish result, or what gruntas push FILE --destination github prints. Then run the command again with it. \
         A card link inside a gruntas block is fine."
    )
}

/// Why a bash call `command` is not run, by the tooling guard or this one:
/// what every backend asks before one runs.
pub fn guard(command: &str, cwd: &Path) -> Option<String> {
    super::tooling::refusal(command)
        .map(String::from)
        .or_else(|| refusal(command, cwd))
}

/// A `PreToolUse` hook's answer, Claude Code's shape, which Codex also
/// reads: a deny with the refusal, `guard`'s or the tooling guard's for
/// Claude Code's own tools, or nothing to say.
pub fn pre_tool_use(input: &Value) -> Value {
    let cwd = input.get("cwd").and_then(Value::as_str).unwrap_or(".");
    let why = match input.get("tool_name").and_then(Value::as_str) {
        Some("Bash") => input
            .pointer("/tool_input/command")
            .and_then(Value::as_str)
            .and_then(|c| guard(c, Path::new(cwd))),
        Some(tool) => {
            super::tooling::tool_refusal(tool, input.get("tool_input").unwrap_or(&Value::Null))
                .map(String::from)
        }
        None => None,
    };
    why.map_or_else(|| json!({}), |why| deny(&why))
}

/// The deny a `PreToolUse` hook answers with: Claude Code's shape, which
/// Codex also reads.
pub fn deny(why: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why}})
}

/// Why a bash call `command` is not run in a session of gruntas's plugin
/// (`gruntas hook <harness> PreToolUse`): a paste-site upload or a bare
/// card link. Its worktrees are not refused: there, `WorktreeCreate` makes
/// them through `gruntas worktrees add` (D6).
pub fn plugin_guard(command: &str, cwd: &Path) -> Option<String> {
    super::tooling::upload_refusal(command)
        .map(String::from)
        .or_else(|| refusal(command, cwd))
}

/// `pre_tool_use` over the hook's stdin, for `gruntas __paste-guard`: an
/// input it cannot read is let through, as a hook with nothing to say.
pub fn hook_main(stdin: &str) -> String {
    serde_json::from_str::<Value>(stdin)
        .map(|v| pre_tool_use(&v))
        .unwrap_or_else(|_| json!({}))
        .to_string()
}

/// The arguments after `gh [--repo R] pr|issue create|edit|comment`, each
/// with whether the shell computes it, when `c` is such a call.
fn gh_post(c: &rules::Simple) -> Option<Vec<(String, bool)>> {
    let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
    let at = words.iter().position(|w| {
        !is_assignment(w) && !matches!(*w, "env" | "command" | "exec" | "nohup" | "time")
    })?;
    let args = post_args(&words, at)?;
    Some(
        c.words
            .iter()
            .cloned()
            .zip(c.dynamic.iter().copied())
            .skip(args)
            .collect(),
    )
}

/// Where the arguments start when `words[at]` begins a gh post.
fn post_args(words: &[&str], at: usize) -> Option<usize> {
    if words[at].rsplit('/').next() != Some("gh") {
        return None;
    }
    let mut noun = at + 1;
    while let Some(w) = words.get(noun) {
        match *w {
            "-R" | "--repo" => noun += 2,
            w if w.starts_with("--repo=") => noun += 1,
            _ => break,
        }
    }
    let posts = matches!(*words.get(noun)?, "pr" | "issue")
        && matches!(*words.get(noun + 1)?, "create" | "edit" | "comment");
    posts.then_some(noun + 2)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// The texts a gh call posts. A `--body` as given; one the shell computes
/// is judged by the heredocs opened on the gh call's lines, which is where
/// an agent writes it, and so is a `--body-file` read from stdin. Any
/// other `--body-file` is the heredoc the command writes it from, else the
/// file, when it can be read.
fn bodies_of(args: &[(String, bool)], heredocs: &[Heredoc], cwd: &Path) -> Vec<String> {
    let feeding = || {
        heredocs
            .iter()
            .filter(|h| h.feeds_gh_post())
            .map(|h| h.body.clone())
    };
    let mut out = Vec::new();
    for (flag, value, computed) in body_flags(args) {
        match flag {
            "--body" if computed => out.extend(feeding().chain([value])),
            "--body" => out.push(value),
            _ if matches!(value.as_str(), "-" | "/dev/stdin") => out.extend(feeding()),
            _ => {
                let written: Vec<String> = heredocs
                    .iter()
                    .filter(|h| h.writes(&value, cwd))
                    .map(|h| h.body.clone())
                    .collect();
                if written.is_empty() {
                    out.extend(read_body(&cwd.join(&value)));
                }
                out.extend(written);
            }
        }
    }
    out
}

/// Each body flag a gh call has, as `--body` or `--body-file`, with its
/// value and whether the shell computes that.
fn body_flags(args: &[(String, bool)]) -> Vec<(&'static str, String, bool)> {
    let canonical = |f: &str| {
        if matches!(f, "--body" | "-b") {
            "--body"
        } else {
            "--body-file"
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let (word, computed) = (args[i].0.as_str(), args[i].1);
        match word.split_once('=') {
            Some((f @ ("--body" | "--body-file"), v)) => {
                out.push((canonical(f), v.to_string(), computed))
            }
            _ => match word {
                "--body" | "-b" | "--body-file" | "-F" => {
                    if let Some((v, d)) = args.get(i + 1) {
                        out.push((canonical(word), v.clone(), *d));
                    }
                    i += 1;
                }
                w if w.len() > 2
                    && (w.starts_with("-b") || w.starts_with("-F"))
                    && !w.starts_with("--") =>
                {
                    out.push((canonical(&w[..2]), w[2..].to_string(), computed))
                }
                _ => {}
            },
        }
        i += 1;
    }
    out
}

fn read_body(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BODY_FILE {
        return None;
    }
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// One heredoc: the command it was opened in — the part of its command
/// line, continuation lines joined, between the `;`, `&&`, `||` or `&` on
/// either side of its `<<` — and its body.
pub(crate) struct Heredoc {
    pub(crate) opener: String,
    pub(crate) body: String,
}

impl Heredoc {
    /// Opened in a gh post: the `$(cat <<'EOF'` of a `--body`, or the
    /// `<<EOF` of a `--body-file -`, piped to it or not.
    fn feeds_gh_post(&self) -> bool {
        let words: Vec<&str> = self
            .opener
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '{' | '}' | '|'))
            .filter(|w| !w.is_empty())
            .collect();
        (0..words.len()).any(|at| post_args(&words, at).is_some())
    }

    /// Opened by a redirection into `path`, or a `tee` of it, however
    /// either is spelled: quoted, or by `./`.
    fn writes(&self, path: &str, cwd: &Path) -> bool {
        let wanted = normal(&cwd.join(path));
        let names = |rest: &str| {
            let mut words = rest
                .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '<' | '>'))
                .filter(|w| !w.is_empty());
            let target = words.find(|w| !w.starts_with('-')).unwrap_or_default();
            let target = target.trim_matches(|c| c == '\'' || c == '"');
            !target.is_empty() && normal(&cwd.join(target)) == wanted
        };
        self.opener.split('>').skip(1).any(names) || self.opener.split("tee ").skip(1).any(names)
    }
}

/// A path without its `.` components.
fn normal(path: &Path) -> PathBuf {
    path.components()
        .filter(|c| *c != Component::CurDir)
        .collect()
}

/// The command with every heredoc's body taken out, and the heredocs.
/// `<<`, `<<-`, and the delimiter quoted or not; `<<<` is a here-string
/// and has no body. A `<<` whose delimiter never closes a line is text — a
/// shift in a quoted body — and is left where it is.
pub(crate) fn heredocs(command: &str) -> (String, Vec<Heredoc>) {
    let lines: Vec<&str> = command.split('\n').collect();
    // Where each line stands, as it is and with `<<-`'s leading tabs off,
    // so finding a delimiter's line is a lookup, not a scan.
    let mut exact: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut tabbed: HashMap<&str, Vec<usize>> = HashMap::new();
    for (n, l) in lines.iter().enumerate() {
        exact.entry(l).or_default().push(n);
        tabbed
            .entry(l.trim_start_matches('\t'))
            .or_default()
            .push(n);
    }
    let (mut rest, mut docs, mut logical) = (Vec::new(), Vec::new(), String::new());
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if !rest.last().is_some_and(|l: &&str| l.ends_with('\\')) {
            logical.clear();
        }
        let offset = logical.len();
        logical.push_str(line);
        logical.push(' ');
        rest.push(line);
        i += 1;
        for (delimiter, tabs, at) in markers(line) {
            let found = (if tabs { &tabbed } else { &exact })
                .get(delimiter.as_str())
                .and_then(|ns| ns.get(ns.partition_point(|&n| n < i)));
            let Some(&close) = found else { continue };
            docs.push(Heredoc {
                opener: command_around(&logical, offset + at).to_string(),
                body: lines[i..close].join("\n"),
            });
            i = close + 1;
        }
    }
    (rest.join("\n"), docs)
}

/// The heredoc delimiters a line opens, in order: each with whether it is
/// `<<-` (its closing line may be indented with tabs), and where its `<<`
/// is.
fn markers(line: &str) -> Vec<(String, bool, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = line[from..].find("<<") {
        let at = from + found;
        let mut after = &line[at + 2..];
        if after.starts_with('<') {
            from = line.len() - after.trim_start_matches('<').len();
            continue;
        }
        let tabs = after.starts_with('-');
        after = after.trim_start_matches('-').trim_start();
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '<' | '>'))
            .unwrap_or(after.len());
        let delimiter: String = after[..end]
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | '\\'))
            .collect();
        if !delimiter.is_empty() {
            out.push((delimiter, tabs, at));
        }
        from = line.len() - after[end..].len();
    }
    out
}

/// The command of `line` that `at` is in: cut at the `;`, `&&`, `||` and
/// `&` outside quotes on either side of it. A pipe does not cut: what is
/// piped into a command feeds it.
fn command_around(line: &str, at: usize) -> &str {
    let (mut start, mut end) = (0, line.len());
    let (mut quote, mut escaped) = (None, false);
    let bytes = line.as_bytes();
    for (i, c) in line.char_indices() {
        let separator = match (quote, c) {
            _ if escaped => false,
            (None, ';') => true,
            (None, '&') => {
                !matches!(bytes.get(i.wrapping_sub(1)), Some(b'>' | b'<'))
                    && bytes.get(i + 1) != Some(&b'>')
            }
            (None, '|') => bytes.get(i + 1) == Some(&b'|') || (i > 0 && bytes[i - 1] == b'|'),
            _ => false,
        };
        match (quote, c) {
            _ if escaped => escaped = false,
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (q, '\\') if q != Some('\'') => escaped = true,
            _ => {}
        }
        if separator && i < at {
            start = i + 1;
        } else if separator && i >= at {
            end = i;
            break;
        }
    }
    &line[start..end]
}

/// The first card link in `text` that is not the target of a gruntas block
/// line. Code — a fenced block, or a backtick span — quotes a link rather
/// than pastes it, and is passed over.
fn bare_link(text: &str) -> Option<String> {
    let mut fenced = false;
    for line in text.lines() {
        let t = line.trim_start();
        // A markdown code fence, read from the pasted text.
        if t.as_bytes().starts_with(&[b'`'; 3]) || t.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced
            && line.contains(ARTIFACT_PATH)
            && let Some(link) = bare_in(line)
        {
            return Some(link);
        }
    }
    None
}

/// A line's first bare card link, in one pass over its words.
fn bare_in(line: &str) -> Option<String> {
    let stop = |c: char| {
        c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '[' | ']' | '"' | '\'' | '`')
    };
    let image = line.find("[![");
    let (mut start, mut ticks) = (0, 0);
    for (i, c) in line
        .char_indices()
        .filter(|&(_, c)| stop(c))
        .chain([(line.len(), ' ')])
    {
        if ticks % 2 == 0
            && let Some(link) = card_link(&line[start..i])
            && !in_block(&line[..start], image)
        {
            return Some(link);
        }
        ticks += usize::from(c == '`');
        start = i + c.len_utf8();
    }
    None
}

/// The card link a word is, trimmed of the punctuation around it: a link
/// whose path is `/a/art_<slug>`, with a scheme'd host before it, or bare
/// gruntas.com (or krowk.com, which redirects there).
fn card_link(word: &str) -> Option<String> {
    let word =
        word.trim_matches(|c: char| matches!(c, '*' | '_' | '.' | ',' | ';' | ':' | '!' | '?'));
    let at = word.find(ARTIFACT_PATH)?;
    let slug = word[at + ARTIFACT_PATH.len()..]
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .count();
    let host = &word[..at];
    let site = host.trim_start_matches("www.");
    (slug >= SLUG_LENGTH
        && (host.contains("://")
            || site.starts_with("gruntas.com")
            || site.starts_with("krowk.com")))
    .then(|| word.to_string())
}

/// Whether what precedes a link makes it a gruntas block line's target:
/// `[View preview ↗](` on the caption line, `[![caption](file_url)](` on
/// an image's (`image`, where the line's first `[![` is).
fn in_block(before: &str, image: Option<usize>) -> bool {
    before.ends_with("[View preview ↗](")
        || (before.ends_with(")](") && image.is_some_and(|at| at < before.len()))
}
