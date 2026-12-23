//! The base's tooling guard, as `origin/main` (5d6726f2) has it, unchanged but for its
//! paths: `gruntas run pi`'s upload guard runs it first (`super`).

#![allow(dead_code, clippy::all)]

use super::rules::{self, SHELLS, basename};
use serde_json::Value;

/// Hosts that take a file and hand back a public link.
const PASTE_HOSTS: &[&str] = &[
    "0x0.st",
    "bashupload.com",
    "catbox.moe",
    "dpaste.com",
    "file.io",
    "ix.io",
    "paste.rs",
    "pastebin.com",
    "sprunge.us",
    "temp.sh",
    "termbin.com",
    "transfer.sh",
    "uguu.se",
];

/// What a worktree made by hand is refused with.
pub const WORKTREE: &str = "gruntas did not run this: gruntas makes the worktrees agents work in, so each is readied and recorded, and gruntas worktrees lists it. \
     On Claude Code or Codex, run gruntas worktrees add --json, with --from origin/main to start from that ref rather than the files as they are and a long timeout if the repository has a setup command, and work in the path it answers, naming that path to any child agent. It is outside the session's working directory, so unless the session bypasses permissions its commands there may ask for approval. \
     Otherwise work where you are. A person can still make one by hand at their own prompt.";

/// What a paste-site upload is refused with.
pub const UPLOAD: &str = "gruntas did not run this: files are published as gruntas artifacts, not to a paste site. \
     Use the publish tool, or gruntas push FILE --json, and paste the link or the markdown form it returns.";

/// How a program's options read: the long ones and short letters that
/// send a file or data, whether a writing `--method` does, and the other
/// long ones and short letters that take a value (`sends` take one too).
struct Options {
    sends: &'static [&'static str],
    short_sends: &'static str,
    method: bool,
    valued: &'static [&'static str],
    valued_short: &'static str,
}

const CURL: Options = Options {
    sends: &[
        "--form",
        "--form-string",
        "--upload-file",
        "--data",
        "--data-ascii",
        "--data-binary",
        "--data-raw",
        "--data-urlencode",
        "--json",
    ],
    short_sends: "FTd",
    method: false,
    valued: &[
        "--header",
        "--output",
        "--user-agent",
        "--user",
        "--proxy",
        "--referer",
        "--cookie",
        "--cookie-jar",
        "--dump-header",
        "--config",
        "--request",
        "--write-out",
        "--max-time",
        "--connect-timeout",
        "--range",
        "--cert",
        "--key",
        "--cacert",
    ],
    valued_short: "AbcCdDeEFHKmoPQrTtuUwxXyYz",
};

const WGET: Options = Options {
    sends: &["--post-file", "--post-data", "--body-file", "--body-data"],
    short_sends: "",
    method: true,
    valued: &[
        "--method",
        "--header",
        "--output-document",
        "--output-file",
        "--append-output",
        "--user-agent",
        "--user",
        "--password",
        "--directory-prefix",
        "--execute",
        "--input-file",
        "--tries",
        "--timeout",
        "--base",
    ],
    valued_short: "aBDeilOoPQTtUwX",
};

const NC: Options = Options {
    sends: &[],
    short_sends: "",
    method: false,
    valued: &[],
    valued_short: "cepqsiwxX",
};

/// Why `command` is not run, when it makes a worktree by hand or sends a
/// file to a paste site.
pub fn refusal(command: &str) -> Option<&'static str> {
    refused(command, true)
}

/// Why `command` is not run, when it sends a file to a paste site: the
/// guard without its worktree half, for the plugin's `PreToolUse` hook,
/// where a worktree a session makes itself goes through `WorktreeCreate`
/// to `gruntas worktrees add` (`crate::hook`, KT05).
pub fn upload_refusal(command: &str) -> Option<&'static str> {
    refused(command, false)
}

fn refused(command: &str, worktrees: bool) -> Option<&'static str> {
    let lower = command.to_ascii_lowercase();
    if !((worktrees && lower.contains("worktree"))
        || lower.contains("gist")
        || PASTE_HOSTS.iter().any(|h| lower.contains(h)))
    {
        return None;
    }
    let (rest, heredocs) = super::paste::heredocs(command);
    judged(&rest, worktrees).or_else(|| {
        heredocs
            .iter()
            .filter(|h| read_by_shell(&h.opener))
            .find_map(|h| refused(&h.body, worktrees))
    })
}

/// Why Claude Code's own tool `tool` is not run with `input`: a worktree
/// it would make itself.
pub fn tool_refusal(tool: &str, input: &Value) -> Option<&'static str> {
    match tool {
        "EnterWorktree" => Some(WORKTREE),
        "Agent" | "Task" if input.get("isolation").and_then(Value::as_str) == Some("worktree") => {
            Some(WORKTREE)
        }
        _ => None,
    }
}

/// `refusal` of a command line with its heredoc bodies taken out.
fn judged(line: &str, worktrees: bool) -> Option<&'static str> {
    rules::split(line)
        .commands
        .iter()
        .flat_map(rules::forms)
        .find_map(|form| {
            let (program, args) = form.split_first()?;
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            match basename(program) {
                "git" => (worktrees && worktree_add(&args)).then_some(WORKTREE),
                "gh" => gist_written(&args).then_some(UPLOAD),
                "curl" => (sends(&args, &CURL) && to_paste_host(&args, &CURL)).then_some(UPLOAD),
                "wget" => (sends(&args, &WGET) && to_paste_host(&args, &WGET)).then_some(UPLOAD),
                // `nc -z` only asks whether the port is open.
                "nc" | "ncat" | "netcat" => (!args
                    .iter()
                    .any(|a| short_group(a).is_some_and(|g| g.contains('z')))
                    && to_paste_host(&args, &NC))
                .then_some(UPLOAD),
                _ => None,
            }
        })
}

/// Whether the command a heredoc was opened in is a shell, which runs it.
fn read_by_shell(opener: &str) -> bool {
    rules::split(opener)
        .commands
        .iter()
        .flat_map(rules::forms)
        .any(|f| f.first().is_some_and(|p| SHELLS.contains(&basename(p))))
}

/// Whether git's arguments `args` are `[global options] worktree add`.
fn worktree_add(args: &[&str]) -> bool {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        match *w {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
            | "--super-prefix" => i += 2,
            w if w.starts_with('-') => i += 1,
            _ => break,
        }
    }
    args.get(i) == Some(&"worktree") && args.get(i + 1) == Some(&"add")
}

/// Whether gh's arguments `args` make or change a gist: `gist create`,
/// `new` or `edit`, or `api gists…` with fields (a POST) or a writing
/// method. Deleting one is fine.
fn gist_written(args: &[&str]) -> bool {
    let mut i = 0;
    while let Some(w) = args.get(i) {
        match *w {
            "-R" | "--repo" => i += 2,
            w if w.starts_with('-') => i += 1,
            _ => break,
        }
    }
    match (args.get(i), args.get(i + 1)) {
        (Some(&"gist"), Some(&("create" | "new" | "edit"))) => true,
        (Some(&"api"), _) => {
            let rest = &args[i + 1..];
            let gists = rest.iter().any(|a| {
                a.trim_start_matches('/') == "gists"
                    || a.trim_start_matches('/').starts_with("gists/")
            });
            // Fields, or a method, as a word, with `=`, or a short flag
            // with its value attached (`-XPOST`, `-ffiles[a]=x`).
            let fields = rest.iter().any(|a| {
                a.starts_with("-f")
                    || a.starts_with("-F")
                    || ["--field", "--raw-field", "--input"]
                        .iter()
                        .any(|f| a == f || a.starts_with(&format!("{f}=")))
            });
            let methods = rest.iter().enumerate().filter_map(|(i, a)| match *a {
                "-X" | "--method" => rest.get(i + 1).copied(),
                a => a
                    .strip_prefix("--method=")
                    .or_else(|| a.strip_prefix("-X"))
                    .filter(|m| !m.is_empty()),
            });
            let mut methods = methods.peekable();
            let writes = (methods.peek().is_none() && fields)
                || methods.any(|m| {
                    ["POST", "PATCH", "PUT"]
                        .iter()
                        .any(|w| m.eq_ignore_ascii_case(w))
                });
            gists && writes
        }
        _ => false,
    }
}

/// The letters of a short option group, `-sF` → `sF`; none for a long
/// option, a lone `-`, or a word that is not an option.
fn short_group(word: &str) -> Option<&str> {
    word.strip_prefix('-')
        .filter(|g| !g.is_empty() && !g.starts_with('-'))
}

/// Whether `args` send a file or data: one of `o.sends`, as a word or
/// with `=value`; a letter of `o.short_sends` in a short group, before any
/// letter that takes the rest as its value; or, where `o.method`, a
/// `--method` other than GET or HEAD.
fn sends(args: &[&str], o: &Options) -> bool {
    args.iter().enumerate().any(|(i, a)| {
        let method = match a.strip_prefix("--method") {
            Some("") => args.get(i + 1).copied(),
            Some(v) => v.strip_prefix('='),
            None => None,
        };
        o.sends
            .iter()
            .any(|f| a == f || a.strip_prefix(f).is_some_and(|v| v.starts_with('=')))
            || (o.method
                && method.is_some_and(|m| {
                    !m.eq_ignore_ascii_case("GET") && !m.eq_ignore_ascii_case("HEAD")
                }))
            || short_group(a)
                .and_then(|g| {
                    g.chars()
                        .find(|c| o.short_sends.contains(*c) || o.valued_short.contains(*c))
                })
                .is_some_and(|c| o.short_sends.contains(c))
    })
}

/// Whether an operand that says where the request goes — not an option's
/// value, which may be a local file or a payload — is a URL or host on
/// `PASTE_HOSTS`. `--url`'s value is one.
fn to_paste_host(args: &[&str], o: &Options) -> bool {
    let mut i = 0;
    while let Some(a) = args.get(i) {
        i += 1;
        if let Some(url) = a.strip_prefix("--url=") {
            if on_paste_host(url) {
                return true;
            }
        } else if *a == "--url" {
            if args.get(i).is_some_and(|u| on_paste_host(u)) {
                return true;
            }
            i += 1;
        } else if a.starts_with("--") {
            if !a.contains('=') && (o.sends.contains(a) || o.valued.contains(a)) {
                i += 1;
            }
        } else if let Some(g) = short_group(a) {
            // The first letter taking a value takes the rest of the group,
            // or else the next word.
            if g.char_indices()
                .find(|(_, c)| o.valued_short.contains(*c))
                .is_some_and(|(at, _)| at + 1 == g.len())
            {
                i += 1;
            }
        } else if on_paste_host(a) {
            return true;
        }
    }
    false
}

/// Whether `word` is a URL or host on one of `PASTE_HOSTS`.
fn on_paste_host(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let rest = word.split_once("://").map_or(word.as_str(), |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    PASTE_HOSTS
        .iter()
        .any(|h| host == *h || host.ends_with(&format!(".{h}")))
}
