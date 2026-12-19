//! The profiles a started session runs under (the Direction spec's D4 and
//! D13, R-DIR-5): one layer of the evaluator, so Claude Code, Codex and pi
//! get the same verdicts from it.
//!
//! **The safe profile** (D4) lets a started session, without asking:
//!
//! - read anything in its worktree (as every mode already does);
//! - edit inside it;
//! - run git inside it, except changing git config, and except any push
//!   other than its own branch to `origin`, never forced;
//! - run the repository's test and build commands, read from its manifest
//!   (`package.json`'s `test` and `build` scripts, `cargo test`/`build`
//!   beside a `Cargo.toml`, a Makefile's `test` and `build` targets, `go
//!   test`/`build` beside a `go.mod`).
//!
//! Anything else is asked about. The layer only adds: a deny rule, an ask
//! rule, a fenced directory (`.git`, `.claude`, gruntas's home), plan mode
//! and a line gruntas cannot follow come before it, as they come before
//! an allow rule.
//!
//! **The profiles.** `Safe` is the layer with the person's own allow rules
//! (gruntas's config, Claude Code's user settings, grants they remembered),
//! never the repository's. `SafeAllow` adds the repository's own allow
//! rules (its allow profile, which apply only once it is trusted), in both
//! dial modes. `Chat` (D13) is the layer alone: no allow rule of any
//! source, no grant (remembered or for the session, and none offered to
//! remember), no directory the settings add, and no settings hook.
//!
//! **The mode.** Under a profile the session's mode is `default`, or
//! `plan` when it was asked for: a mode that asks before nothing
//! (`bypassPermissions`, `unhinged`) or before fewer edits (`acceptEdits`)
//! would skip the layer's "anything else asks" (`Policy::mode_for`).
//!
//! Git is judged **fail-closed**, as an allow rule judges it
//! (`rules::uncoverable`): no `-c`, no alias, no option of a subcommand
//! that can run a program unless it is on that subcommand's safe list, no
//! `-C` outside the worktree. On top of that the layer runs only the
//! subcommands it lists, and none that writes git's config.
//!
//! What remains (D13): a test or build command runs code the session can
//! edit, so the safe profile runs whatever the session writes into its
//! tests, scripts and build files. Chat starts run in an OS sandbox for
//! that reason.

use super::rules::{self, Access, Call, Kind, Simple};
use super::Policy;
use crate::protocol::PermissionMode;
use gruntas_client::direction::Profile;
use std::path::Path;

/// A started session's profile, and the branch it was started on: the one
/// branch it pushes to `origin` without asking. None pushes nothing
/// unasked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub profile: Profile,
    pub branch: Option<String>,
}

impl Policy {
    /// This policy for a session started under `profile` on `branch`
    /// (Direction D4, D13). An unknown profile is the chat profile.
    pub fn started(mut self, profile: Profile, branch: Option<&str>) -> Policy {
        let profile = profile.or_narrowest();
        match profile {
            Profile::Chat => {
                self.loaded.rules.retain(|(k, _)| *k != Kind::Allow);
                self.loaded.dirs.clear();
                self.loaded.hooks = Default::default();
            }
            Profile::Safe => {
                let repo = &self.loaded.repo_sources;
                self.loaded.rules.retain(|(k, r)| *k != Kind::Allow || !repo.contains(&r.source));
            }
            _ => {}
        }
        self.started = Some(Started { profile, branch: branch.filter(|b| !b.is_empty()).map(String::from) });
        self
    }

    /// The mode a turn runs in under this policy: `asked`, but under a
    /// profile only `default` or `plan`.
    pub fn mode_for(&self, asked: PermissionMode) -> PermissionMode {
        match (&self.started, asked) {
            (None, m) | (Some(_), m @ PermissionMode::Plan) => m,
            (Some(_), _) => PermissionMode::Default,
        }
    }

    /// The settings Claude Code itself may read under this policy's
    /// profile (`--setting-sources`), since it allows by its settings'
    /// allow rules before it asks gruntas: none for a chat start, the
    /// person's own for the safe profile, all of them (None) otherwise.
    pub fn claude_setting_sources(&self) -> Option<&'static str> {
        match self.started.as_ref().map(|s| s.profile) {
            Some(Profile::Chat | Profile::Unknown) => Some(""),
            Some(Profile::Safe) => Some("user"),
            _ => None,
        }
    }
}

/// Whether the safe profile lets `call` run unasked. `outside` is whether
/// any path it names is outside the worktree.
pub(super) fn allows(p: &Policy, call: &Call, outside: bool) -> bool {
    let Some(started) = &p.started else { return false };
    match &call.access {
        Access::Read(ps) => !ps.is_empty() && !outside,
        // Under the worktree itself, not a directory the settings add.
        Access::Edit(ps) => !ps.is_empty() && !outside && ps.iter().all(|e| e.starts_with(&p.cwd) && !e.components().any(|c| c == std::path::Component::ParentDir)),
        Access::Bash(cmd) => match rules::allow_units(cmd, 0, &p.cwd) {
            Some(units) => units.iter().all(|c| safe_git(c, &p.cwd, started.branch.as_deref()) || manifest_command(c, &p.cwd)),
            None => false,
        },
        _ => false,
    }
}

/// A command the shell runs as written: no word it expands, no variable
/// set before it, the program by its bare name.
fn plain(c: &Simple) -> Option<&[String]> {
    let prog = c.words.first()?;
    (!c.dynamic.iter().any(|d| *d) && !prog.contains(['=', '/'])).then_some(c.words.as_slice())
}

/// The git subcommands the safe profile runs. Not here, so asked about:
/// what makes or moves a repository (`clone`, `init`, `worktree`,
/// `submodule`), what writes outside the worktree (`archive`,
/// `format-patch`), what writes files a patch names (`apply`, `am`), what
/// deletes what git doesn't track (`clean`, which takes an ignored
/// `.claude/settings.local.json` and its deny rules with it), and what this
/// list does not know.
const GIT: &[&str] = &[
    "add", "bisect", "blame", "branch", "cat-file", "checkout", "cherry-pick", "commit", "config", "describe", "diff", "fetch", "grep", "log", "ls-files", "ls-tree", "merge", "merge-base", "mv", "pull", "push", "rebase", "reflog", "remote", "reset", "restore", "rev-list", "rev-parse", "revert", "rm", "shortlog", "show", "show-ref", "stash", "status", "switch", "tag",
];

/// Whether `c` is git, inside the worktree, changing no config and pushing
/// nothing but `branch` to `origin`.
fn safe_git(c: &Simple, cwd: &Path, branch: Option<&str>) -> bool {
    let Some(words) = plain(c) else { return false };
    if words[0] != "git" || rules::uncoverable(words, cwd) {
        return false;
    }
    // Every word, `-C`'s value too, names only what is inside the
    // worktree and outside its fences.
    if words[1..].iter().any(|a| !inside(a)) {
        return false;
    }
    let Some((sub, rest)) = rules::git_subcommand(&words[1..]) else { return false };
    // `--output` writes where it names, which may be anywhere;
    // `--no-index` reads any two files.
    if !GIT.contains(&sub) || rest.iter().any(|a| a.starts_with("--output") || a == "--no-index") {
        return false;
    }
    // Whether `rest` has one of `names`: a long one alone or with `=`, a
    // short one alone or in a bundle (`-rf`).
    let has = |names: &[&str]| {
        rest.iter().any(|a| {
            names.iter().any(|n| match n.strip_prefix("--") {
                Some(_) => a == n || a.starts_with(&format!("{n}=")),
                None => (a.starts_with('-') && !a.starts_with("--") && n.len() == 2 && a[1..].contains(&n[1..])),
            })
        })
    };
    let positional: Vec<&str> = rest.iter().map(String::as_str).filter(|a| !a.starts_with('-')).collect();
    match sub {
        // `uncoverable` lets only reads of the config through; only this
        // repository's, never another file's or the person's own.
        "config" => !has(&["--", "-f", "--file", "--blob", "--global", "--system", "--includes"]),
        // No upstream set (config), and no other branch deleted, forced
        // or renamed: other sessions' branches share the repository.
        "branch" => !has(&["-u", "--set-upstream-to", "--unset-upstream", "--edit-description", "-d", "-D", "--delete", "-f", "--force", "-m", "-M", "--move", "-c", "-C", "--copy"]),
        "tag" => !has(&["-d", "--delete", "-f", "--force"]),
        // The stash is shared by every worktree of the repository.
        "stash" => !matches!(positional.first(), Some(&"drop" | &"clear" | &"pop")) && !has(&["-u", "--include-untracked", "-a", "--all"]),
        "reflog" => matches!(positional.first(), None | Some(&"show")),
        "remote" => rest.iter().all(|a| matches!(a.as_str(), "-v" | "--verbose")) || (matches!(positional.first(), Some(&"show" | &"get-url")) && positional.len() <= 2 && positional.get(1).is_none_or(|r| *r == "origin")),
        // From origin only, its name never an option's value.
        "fetch" | "pull" => rules::git_remote_args(sub, rest).is_some_and(|p| p.first().is_none_or(|r| r == "origin")),
        "rm" => !has(&["-r", "--recursive"]) && !positional.contains(&"."),
        "push" => own_push(rest, branch),
        _ => true,
    }
}

/// Whether a git argument names only what is inside the worktree and
/// outside its fences: no absolute path, no `~`, no `..`, and nothing in
/// `.git`, `.claude`, `.gruntas` or `.codex` (whose files decide what runs
/// next: `git mv x .claude/settings.json` would plant an allow rule). An
/// option's value is judged as a path too (`--file=/etc/passwd`,
/// `-F/etc/passwd`).
fn inside(arg: &str) -> bool {
    let value = match arg.strip_prefix("--") {
        Some(long) => long.split_once('=').map_or("", |(_, v)| v),
        None if arg.starts_with('-') => arg.get(2..).unwrap_or(""),
        None => arg,
    };
    // A refspec or a revision range names refs, not paths: its sides are
    // judged one by one.
    value.split([':', '=']).all(|p| {
        let path = Path::new(p);
        !path.is_absolute()
            && !p.starts_with('~')
            && !path.components().any(|c| match c {
                std::path::Component::ParentDir => true,
                std::path::Component::Normal(n) => {
                    let n = n.to_string_lossy();
                    let n = n.trim_end_matches(['.', ' ']).to_ascii_lowercase();
                    matches!(n.as_str(), ".git" | ".claude" | ".gruntas" | ".codex")
                }
                _ => false,
            })
    })
}

/// A push of `branch` to `origin`, named in full, never forced: `git push
/// [-u] origin <branch>`, or `HEAD:<branch>`. `HEAD` alone is not: the
/// same line could have switched to another branch first.
fn own_push(rest: &[String], branch: Option<&str>) -> bool {
    let Some(b) = branch else { return false };
    let flag = |a: &str| matches!(a, "--set-upstream" | "--quiet" | "--verbose" | "--porcelain" | "--dry-run" | "--progress" | "--no-progress" | "--atomic") || (a.len() > 1 && a.starts_with('-') && !a.starts_with("--") && a[1..].chars().all(|f| "uqvn".contains(f)));
    let (flags, positional): (Vec<&String>, Vec<&String>) = rest.iter().partition(|a| a.starts_with('-'));
    if !flags.iter().all(|a| flag(a)) {
        return false;
    }
    let ours = |r: &str| r == b || r == format!("refs/heads/{b}");
    match positional.as_slice() {
        [remote, spec] if remote.as_str() == "origin" => match spec.split_once(':') {
            None => ours(spec),
            Some((from, to)) => (from == "HEAD" || ours(from)) && ours(to),
        },
        _ => false,
    }
}

/// Whether `c` is one of the repository's test or build commands, read
/// from its manifest in `cwd`. Arguments go to the script only after
/// `--` (npm and its kin); cargo and go take no option that points them
/// elsewhere; make takes the target alone.
fn manifest_command(c: &Simple, cwd: &Path) -> bool {
    let Some(words) = plain(c) else { return false };
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    match w.as_slice() {
        [pm @ ("npm" | "pnpm" | "yarn" | "bun"), rest @ ..] => {
            let (script, after) = match rest {
                ["test" | "t", after @ ..] if *pm != "bun" => ("test", after),
                ["run" | "run-script", s, after @ ..] => (*s, after),
                [s @ ("test" | "build"), after @ ..] if matches!(*pm, "pnpm" | "yarn") => (*s, after),
                _ => return false,
            };
            matches!(script, "test" | "build") && after.first().is_none_or(|a| *a == "--") && script_defined(cwd, script)
        }
        ["cargo", "test" | "build", args @ ..] => cwd.join("Cargo.toml").is_file() && args.iter().all(|a| !["--manifest-path", "--config", "-Z", "--target-dir"].iter().any(|o| a.starts_with(o))),
        ["go", "test" | "build", args @ ..] => cwd.join("go.mod").is_file() && args.iter().all(|a| !a.contains("..")) && args.iter().all(|a| a.starts_with("./") || *a == "." || matches!(*a, "-v" | "-race" | "-short") || a.starts_with("-run=") || a.starts_with("-count=")),
        ["make", target @ ("test" | "build")] => make_target(cwd, target),
        _ => false,
    }
}

/// Whether `package.json` in `cwd` has the script `name`.
fn script_defined(cwd: &Path, name: &str) -> bool {
    let Ok(raw) = super::settings::read_plain(&cwd.join("package.json"), 1 << 20, false) else { return false };
    serde_json::from_slice::<serde_json::Value>(&raw).ok().and_then(|v| v.pointer(&format!("/scripts/{name}")).map(|s| s.is_string())).unwrap_or(false)
}

/// Whether the Makefile in `cwd` defines `target`.
fn make_target(cwd: &Path, target: &str) -> bool {
    ["GNUmakefile", "makefile", "Makefile"].iter().any(|name| {
        let Ok(raw) = super::settings::read_plain(&cwd.join(name), 1 << 20, false) else { return false };
        // A rule's line: names, then `:` (`::` too), never `:=`; not a
        // recipe's line, which starts with a tab.
        String::from_utf8_lossy(&raw).lines().any(|l| !l.starts_with(char::is_whitespace) && l.split_once(':').is_some_and(|(names, r)| !r.starts_with('=') && names.split_whitespace().any(|n| n == target)))
    })
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;

impl Started {
    /// Whether this is a chat start's profile.
    pub fn chat(&self) -> bool {
        self.profile.or_narrowest() == Profile::Chat
    }
}
