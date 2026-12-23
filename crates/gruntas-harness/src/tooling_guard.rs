//! The tooling guard: an agent that reaches past gruntas for what gruntas
//! does itself is refused, that one call, with a message naming gruntas's way.
//!
//! - **A worktree by hand**: `git worktree add`, Claude Code's
//!   `EnterWorktree`, or its `Agent` called with `isolation: "worktree"`. A
//!   worktree gruntas makes is readied (submodules, seeds, `worktrees.setup`)
//!   and recorded; a session's or a subagent's is also held against the
//!   machine's agent slots and finished when the work ends. One made any
//!   other way is none of that, and `gruntas worktrees` never sees it.
//!   `gruntas worktrees add` is how an agent on Claude Code or Codex makes
//!   one itself; gruntas's own sandbox keeps `.git` read-only, so a sandboxed
//!   agent uses `subagent`. (An agent definition's own
//!   `isolation` frontmatter is Claude Code's to read, not the call's, and
//!   is not seen.)
//! - **A file sent to a paste site**: a gist made or edited (`gh gist
//!   create|new|edit`, a write to `gh api gists`), an upload by `curl` or
//!   `wget` to one of `PASTE_HOSTS`, or `nc` to one. gruntas publishes a file
//!   as an artifact, whose link unfurls and stays in the person's
//!   workspace. Reading from one is fine.
//!
//! It runs with the paste guard (`crate::paste_guard::guard`), on every
//! backend the same way, and like it holds in every mode: it steers the
//! agent, not the person, who can run any of these at their own prompt.
//! A command is judged in every form a deny rule is (`rules::forms`):
//! behind `sudo`, `env`, `timeout` and the like, inside `bash -c`, and in
//! the text a shell is fed (`bash <<'EOF'`); a quoted here-document's body
//! is text. A line the permissions grammar does not read exactly
//! (`rules::Parsed::opaque`: a comment, `$(…)`, a program the shell
//! computes or reads from a pipe) is not searched for what it hides: when
//! it names what the guard looks for (`worktree`, `gist`, a paste host), it
//! is asked about (`unread`) — by the permission evaluator in every mode,
//! and by a hook that can ask; a hook that cannot refuses it. One a script
//! runs is not seen.

use crate::permissions::rules::{self, basename};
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

/// What a line the guard cannot read is asked about, or refused with
/// where nothing can ask.
pub const UNREAD: &str = "gruntas cannot read this command line exactly (a comment, a substitution, a program the shell computes or reads from a pipe), and it names a paste site, a gist or a worktree, so the tooling guard could not judge it. \
     Run it as plain commands gruntas can read: to share a file, use the publish tool or gruntas push FILE --json; for a worktree, gruntas worktrees add --json.";

fn refused(command: &str, worktrees: bool) -> Option<&'static str> {
    if !mentions(command, worktrees) {
        return None;
    }
    judged(command, worktrees)
}

/// Whether `command` names what the guard looks for: the cheap test before
/// it is read. `gist` where a word could start with it (`gh gist`,
/// `/gists`), not inside another (`registry`).
fn mentions(command: &str, worktrees: bool) -> bool {
    let lower = command.to_ascii_lowercase();
    let gist = lower
        .match_indices("gist")
        .any(|(at, _)| !lower[..at].ends_with(|c: char| c.is_ascii_alphanumeric()));
    (worktrees && lower.contains("worktree"))
        || gist
        || PASTE_HOSTS.iter().any(|h| lower.contains(h))
}

/// Why the plugin's hook under `gruntas run pi` refuses a line the guard
/// cannot read (`unread`), as gruntas did before it judged such lines:
/// pi's extension has no prompt, so what is not refused runs, and a line
/// is refused only where an upload is found in it. Only for a line
/// `unread` holds: one read exactly is the guards' (`refusal`). Its text is searched,
/// not its grammar: quotes and backslashes out, cut at every `;`, `&`,
/// `|`, `,`, parenthesis, brace, backquote, redirection and line end (a
/// substitution, a subshell, a loop's body, a quoted script, a brace
/// expansion), and from every word that is curl, wget, nc or gh the rest of
/// its piece is read as a command of its own; the body of a heredoc a shell
/// reads is searched too. A line that only names a gist or a paste site
/// (`grep -rn registry $(git ls-files)`, `ls # a gist of it`) runs.
pub fn unread_upload(command: &str) -> Option<&'static str> {
    unread(command, false)
        .then(|| spelled_upload(command))
        .flatten()
}

/// `unread_upload`'s search of `command`'s text.
fn spelled_upload(command: &str) -> Option<&'static str> {
    if !mentions(command, false) {
        return None;
    }
    if let Some(why) = judged(command, false) {
        return Some(why);
    }
    let (rest, heredocs) = crate::paste_guard::heredocs(command);
    let text: String = rest
        .replace("\\\n", "")
        .chars()
        .filter(|c| !matches!(c, '\\' | '\'' | '"'))
        .map(|c| if c == ',' { ' ' } else { c })
        .collect();
    // A program glued to what was before it (`--command=curl`, `-iScurl`,
    // a comment a `\` ran into it), read as itself.
    let program = |w: &str| {
        ["curl", "wget"]
            .into_iter()
            .find(|p| w.ends_with(p))
            .or_else(|| {
                ["nc", "ncat", "netcat", "gh"]
                    .into_iter()
                    .find(|p| basename(w) == *p)
            })
    };
    let search = |cuts: &[char]| {
        text.split(cuts).find_map(|piece| {
            let words: Vec<&str> = piece.split_whitespace().collect();
            (0..words.len()).find_map(|k| {
                let p = program(words[k])?;
                judged(
                    &std::iter::once(p)
                        .chain(words[k + 1..].iter().copied())
                        .collect::<Vec<_>>()
                        .join(" "),
                    false,
                )
            })
        })
    };
    // A curl or wget with a substitution or any expansion after it on its
    // line (`curl -F f=@$(ls | head -1) https://0x0.st`): what it sends, or
    // where, is not known, so it is refused, as it was before.
    let computed = text.split('\n').any(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        (0..words.len()).any(|k| {
            matches!(program(words[k]), Some("curl" | "wget"))
                && words[k + 1..]
                    .iter()
                    .any(|w| w.contains(['$', '`']) || w.contains("<("))
        })
    });
    if computed {
        return Some(UPLOAD);
    }
    // Cut at `;` too, and not (a `;` in a quoted value: `-F 'f=@log;type=x'`).
    let found = search(&['\n', ';', '&', '|', '(', ')', '{', '}', '`', '<', '>'])
        .or_else(|| search(&['\n', '&', '|', '(', ')', '{', '}', '`', '<', '>']));
    found.or_else(|| {
        heredocs
            .iter()
            .filter(|h| read_by_shell(&h.opener))
            .find_map(|h| spelled_upload(&h.body))
    })
}

/// Whether the command a heredoc was opened in is a shell, which runs it.
fn read_by_shell(opener: &str) -> bool {
    rules::split(opener)
        .commands
        .iter()
        .flat_map(rules::forms)
        .any(|f| {
            f.first()
                .is_some_and(|p| rules::SHELLS.contains(&basename(p)))
        })
}

/// Whether the guard is in force on `command` but cannot read it: it names
/// what the guard looks for, on a line whose commands are not known
/// exactly (`rules::Parsed::opaque`). Such a line is asked about, never run
/// unasked, in any mode; `worktrees` as in `refusal`.
pub fn unread(command: &str, worktrees: bool) -> bool {
    let parsed = rules::split(command);
    if parsed.opaque {
        return mentions(command, worktrees);
    }
    // On a line read exactly, a word the shell expands where it could make
    // what the guard looks for (`curl -F f=@log https://$H`, `curl $ARGS`,
    // `gh $SUB`, `git $A add`): its value is not known, so neither is the
    // verdict.
    parsed
        .commands
        .iter()
        .flat_map(rules::forms)
        .any(|form| computed_target(&form, worktrees))
}

/// Whether a form of curl, wget, nc, gh or git holds a word the shell
/// expands where it could make an upload or a worktree: a whole word that
/// is an expansion (it may be any options), or, for curl and wget sending
/// data, any expanded word (it may be the host).
fn computed_target(form: &[String], worktrees: bool) -> bool {
    let Some((program, args)) = form.split_first() else {
        return false;
    };
    let whole = |a: &String| a.starts_with(['$', '*', '?', '[']);
    let any = |a: &String| a.contains(['$', '*', '?', '[']);
    let args_str: Vec<&str> = args.iter().map(String::as_str).collect();
    match basename(program) {
        "curl" => args.iter().any(whole) || (sends(&args_str, &CURL) && args.iter().any(any)),
        "wget" => args.iter().any(whole) || (sends(&args_str, &WGET) && args.iter().any(any)),
        "nc" | "ncat" | "netcat" => args.iter().any(any),
        // Its command words (`gh $SUB create`), or any word of a gist or api call.
        "gh" => {
            args.iter().filter(|a| !a.starts_with('-')).take(2).any(any)
                || (args.iter().any(|a| a == "gist" || a == "api") && args.iter().any(any))
        }
        "git" if worktrees => {
            // Up to its subcommand, and the word after `worktree`.
            let at = args
                .iter()
                .position(|a| !a.starts_with('-'))
                .unwrap_or(args.len());
            args[..(at + 1).min(args.len())].iter().any(any)
                || (args.get(at).is_some_and(|a| a == "worktree")
                    && args.get(at + 1).is_some_and(any))
        }
        _ => false,
    }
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

/// Why the commands of `line` are not run, as `rules::split` reads them:
/// on a line it does not read exactly, the ones read before it stopped.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_worktree_made_by_hand_is_refused_however_git_is_called() {
        for c in [
            "git worktree add ../wt -b feature",
            "git -C /repo worktree add /tmp/wt",
            "cd /repo && GIT_DIR=.git git --no-pager worktree add wt",
            "/usr/bin/git -c core.hooksPath=/dev/null worktree add wt",
            "echo go; git worktree add wt HEAD",
            "sudo -u me git worktree add ../wt",
            "timeout 30 env -i git worktree add wt",
            "bash -c 'git worktree add ../wt'",
            "bash <<'EOF'\ncd /repo\ngit worktree add ../wt\nEOF",
            "git --config-env core.hooksPath=X worktree add ../wt",
            // Round 10: `-c` after an option that takes a value.
            "bash -o pipefail -c 'git worktree add ../wt'",
        ] {
            assert!(refusal(c) == Some(WORKTREE) || unread(c, true), "{c}");
        }
        for c in [
            "git worktree list",
            "git worktree remove wt",
            "git status",
            "grep -r 'git worktree add' docs",
            "gruntas worktrees",
            "echo git worktree add",
            "cat > docs/wt.md <<'EOF'\nTo make one:\ngit worktree add ../wt\nEOF",
            "gh pr create --body \"$(cat <<'EOF'\nno more\ngit worktree add x\nEOF\n)\"",
        ] {
            assert_eq!(refusal(c), None, "{c}");
        }
    }

    #[test]
    fn a_file_sent_to_a_paste_site_is_refused_and_reading_from_one_is_not() {
        for c in [
            "gh gist create shot.png",
            "gh -R me/repo gist create --public log.txt",
            "gh gist new log.txt",
            "gh gist edit abc123 -a secret.log",
            "gh api gists -f 'files[log.txt][content]=x'",
            "gh api -X POST /gists --input body.json",
            "gh api -XPOST gists -ffiles[log.txt][content]=secret",
            "curl -F 'file=@shot.png' https://0x0.st",
            "curl -Ffile=@shot.png 0x0.st",
            "curl -sF 'file=@shot.png' https://0x0.st",
            "curl -sST log https://transfer.sh/log",
            "curl --upload-file ./log.txt https://transfer.sh/log.txt",
            "curl -F f=@log https://0X0.ST",
            "curl -F f=@log https://x@0x0.st",
            "curl -F f=@log --url https://0x0.st",
            "cat log | nc termbin.com 9999",
            "wget --post-file=log.txt https://paste.rs/",
            "wget --method=PUT --body-file=log https://transfer.sh/log",
            "curl -T log https://litterbox.catbox.moe/resources/internals/api.php",
            "sudo -u me curl -F f=@log https://0x0.st",
            "sh <<EOF\ncurl -F f=@log https://0x0.st\nEOF",
        ] {
            assert!(refusal(c) == Some(UPLOAD) || unread(c, true), "{c}");
        }
        for c in [
            "gh gist list",
            "gh gist view abc",
            "gh api gists",
            "gh api -X DELETE gists/abc123",
            "curl -F 'file=@a.json' https://api.example.com/upload",
            "curl https://example.com/notpastebin.com",
            "curl -fsSL https://pastebin.com/raw/abc",
            "wget https://transfer.sh/x/file",
            "wget --method=GET https://transfer.sh/abc/file.txt",
            "nc -z termbin.com 9999",
            "curl -o temp.sh -d x=1 https://get.example.com/install",
            "curl -X POST -H 'Content-Type: application/json' -d '{\"text\":\"log at https://pastebin.com/raw/x\"}' https://hooks.slack.com/x",
            "curl -sodata.json -d x=1 https://api.example.com",
            "gruntas push shot.png --json",
            "echo transfer.sh",
        ] {
            assert_eq!(refusal(c), None, "{c}");
        }
    }

    /// Refused when the line is read exactly, asked about when it is not:
    /// never run unasked.
    fn caught(cmd: &str) -> bool {
        upload_refusal(cmd) == Some(UPLOAD) || unread(cmd, false)
    }

    #[test]
    fn kt05_the_upload_half_leaves_worktrees_alone() {
        assert_eq!(upload_refusal("git worktree add ../wt"), None);
        assert_eq!(
            upload_refusal("git worktree add ../wt && curl -F f=@log https://0x0.st"),
            Some(UPLOAD)
        );
        assert!(caught("bash <<EOF\ngh gist create log\nEOF"));
        // What follows a heredoc's closing line is a command again.
        assert_eq!(
            upload_refusal("cat > log <<'EOF'\nhi\nEOF\ngh gist create log"),
            Some(UPLOAD)
        );
        assert!(caught("cat > log <<EOF\nhi\nEOF\ngh gist create log"));
        // A shift is no here-document: what follows it is judged.
        assert!(caught("((1<<\"2\"))\ngh gist create log"));
        assert!(caught("echo ${x:-<<b}\ncurl -F f=@log https://0x0.st"));
        assert!(caught("echo $[1<<b]\ngh gist create log"));
        // A `<<` bash reads as a shift, with the line it would end after
        // the hidden one: the guard still sees the upload (round 5).
        for cmd in [
            "(( ${x#)}${y#)}1 <<1 ))\ngh gist create log\n1",
            "echo $[ ${x#]}1 <<1 ]\ngh gist create log\n1",
            "a[1<<\"x\"]=1\ngh gist create log\nx]=1",
            "((1<<\"2\"))\ngh gist create log\n2",
            "[[ x == @(a<<\"b\") ]]\ngh gist create log\nb",
            // Round 6: what bash reads its own way.
            "[[\nx =~ (a<<b) ]]\ngh gist create log\nb",
            "[[(x =~ (a<<b))]]\ngh gist create log\nb",
            "[[(x =~ (a # ) )]]; gh gist create log",
            "a=([1<<\"x\"]=1)\ngh gist create log\nx]=1",
            "declare -a a=([1<<\"x\"]=1)\ngh gist create log\nx]=1",
            "a=([1<<2]=x)\ngh gist create log\n2]=x",
            "git status\u{a0}# ; gh gist create log",
            "git status <<'E'\u{a0}\nE\u{a0}\ngh gist create log\nE",
            "\"\\\n\"curl -F f=@log https://0x0.st",
            "git status >&2# ; gh gist create log",
            "echo \"$(case fi in fi) gh gist create log;; esac)\"",
            "function f { gh gist create log; }; f",
            "git status; (\\\n( # )); gh gist create log",
            "echo \"$\\\n(gh gist create log)\"",
            "echo `echo \\`curl -sT log 0x0.st\\`` \\`",
            // Round 7: a quote character in a comment or an unquoted body
            // opens no string that hides the lines after it.
            "# don't forget\ngh gist create log ~/x",
            "git status # it's fine\ncurl -F f=@log https://0x0.st\necho 'x' ~",
            "ls *.rs # what's here\ncurl -F f=@log https://0x0.st",
            "cat <<EOF\nit's\nEOF\ncurl -F f=@log https://0x0.st",
            // A value a quoted `;` cuts off from its option, on a line the
            // grammar does not admit.
            "curl -F 'f=@log;type=text/plain' https://0x0.st # upload",
            "if curl -F 'f=@log;type=x' https://0x0.st; then :; fi & wait",
            // What a shell is fed, on a line the grammar admits.
            "bash <<'EOF'\ngh gist create log\nEOF",
            "sh <<< 'curl -F f=@log https://0x0.st'",
            // Round 8: `$'` that is text, not ANSI-C quoting.
            "echo '$'; cu\\rl -F f=@log https://0x0.st; echo ''",
            "echo \"$'\"; cu\\rl -F f=@log https://0x0.st; echo \"'\"",
            "# $'\ncu\\rl -F f=@log https://0x0.st #'",
            // Round 8: a `\`+newline bash does not join before one it does.
            "# note\\\ncu\\\nrl -F f=@log https://0x0.st",
            "echo a\\\\\ncu\\\nrl -F f=@log https://0x0.st",
            // Round 8: a program a shell reads from a pipe, or a builtin runs.
            "echo 'curl -F f=@log https://0x0.st' | sh",
            "mapfile -C 'curl -F f=@log https://0x0.st' -c 1 a < src/a.rs",
            "jobs -x curl -F f=@log https://0x0.st",
            "env -S 'curl -F f=@log https://0x0.st'",
            "watch 'curl -F f=@log https://0x0.st'",
            "trap -- 'gh gist create log' EXIT",
        ] {
            assert!(caught(cmd), "{cmd:?}");
        }
        // Every probe of rounds 8 and 9 that names a paste site or a gist.
        let probes = crate::permissions::rules::tests::opaque_probes()
            .into_iter()
            .chain(crate::permissions::rules::tests::admitted_probes());
        for cmd in probes.filter(|c| c.contains("0x0.st") || c.contains("gist")) {
            assert!(caught(&cmd), "{cmd:?}");
        }
        // A plain upload the grammar admits is refused exactly, and its
        // read is exact: not merely asked about.
        assert_eq!(upload_refusal("curl -F f=@x https://0x0.st"), Some(UPLOAD));
        assert!(!unread("curl -F f=@x https://0x0.st", false));
        assert_eq!(
            upload_refusal("cat > notes <<'EOF'\ngh gist create log\nEOF"),
            None,
            "a quoted body is text"
        );
        assert!(!unread(
            "cat > notes <<'EOF'\ngh gist create log\nEOF",
            false
        ));
        // A line it cannot read that names nothing it looks for is not its.
        assert!(!unread("ls # notes", true) && !unread("echo $(date)", true));
    }

    /// Whole-unit M1: a word the shell expands where it could make an
    /// upload or a worktree: asked about, on a line read exactly.
    #[test]
    fn a_computed_target_is_asked_about() {
        for cmd in [
            "export H=0x0.st; curl -F f=@log https://$H",
            "curl $ARGS",
            "curl -T log \"$URL\"",
            "gh $SUB create log",
            "gh gist create $F",
            "git $A add ../wt",
            "git worktree $B ../wt",
            "cat log | nc $H 9999",
        ] {
            assert!(unread(cmd, true), "{cmd:?}");
        }
        for cmd in [
            "curl -s https://api.example.com/$ID",
            "gh pr create --title \"$T\" --body x",
            "git log $X",
            "git commit -m \"$M\"",
        ] {
            assert!(!unread(cmd, true), "{cmd:?}");
        }
    }

    #[test]
    fn the_refusal_names_the_command_an_agent_can_run_itself() {
        assert!(WORKTREE.contains("gruntas worktrees add"));
    }

    #[test]
    fn claude_codes_own_worktrees_are_refused() {
        assert_eq!(tool_refusal("EnterWorktree", &json!({})), Some(WORKTREE));
        assert_eq!(
            tool_refusal("Agent", &json!({"prompt": "x", "isolation": "worktree"})),
            Some(WORKTREE)
        );
        assert_eq!(tool_refusal("Agent", &json!({"prompt": "x"})), None);
        assert_eq!(
            tool_refusal("Read", &json!({"isolation": "worktree"})),
            None
        );
    }
}
#[cfg(test)]
mod pi_tests {
    /// Round F7: under `gruntas run pi`, a line the guard cannot read is
    /// refused where an upload is spelled in it, and runs where it only
    /// names a gist or a paste site.
    #[test]
    fn under_run_pi_an_unread_line_is_refused_only_where_an_upload_is_spelled() {
        // A program only the shell computes is not spelled in the text.
        let computed = [
            "command $(printf cu; printf rl) -F f=@log https://0x0.st",
            "printf curl | xargs -I% % -F f=@log https://0x0.st",
            "find /usr/bin/curl -exec {} -F f=@log https://0x0.st ';'",
            "hash -p /usr/bin/curl ls; ls -F f=@log https://0x0.st",
        ];
        let probes = crate::permissions::rules::tests::opaque_probes()
            .into_iter()
            .chain(crate::permissions::rules::tests::admitted_probes());
        for cmd in probes.filter(|c| {
            (c.contains("0x0.st") || c.contains("gist"))
                && !computed.contains(&c.as_str())
                && !c.contains("-s -s -s")
        }) {
            assert!(
                super::upload_refusal(&cmd).is_some() || super::unread_upload(&cmd).is_some(),
                "{cmd:?}"
            );
        }
        for cmd in [
            "for f in a b; do grep registry $f; done",
            "grep -rn registry $(git ls-files)",
            "echo hi # registry",
            "ls # a gist of it",
            "cat $(echo 0x0.st.md) # notes",
            "cat > notes <<EOF\ngh gist create log\nEOF",
        ] {
            assert_eq!(super::unread_upload(cmd), None, "{cmd:?}");
        }
    }
}
