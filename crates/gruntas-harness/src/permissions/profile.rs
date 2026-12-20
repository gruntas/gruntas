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
//!   beside a `Cargo.toml`, a Makefile's `test`, `build` and `check` targets, `go
//!   test`/`build` beside a `go.mod`), in the working directory or a
//!   directory of the worktree a `cd` on the line moved to, and a filter of
//!   their output (`| tail -20`).
//!
//! Anything else is asked about. The layer only adds: a deny rule, an ask
//! rule, a fenced directory (`.git`, `.claude`, gruntas's home), plan mode
//! and a line outside the permissions grammar (`rules::grammar`) come
//! before it, as they come before an allow rule.
//!
//! **The profiles.** `Safe` is the layer with the person's own allow rules
//! (gruntas's config, Claude Code's user settings, grants they remembered),
//! directories and hooks, never the repository's. `SafeAllow` adds the repository's own allow
//! rules (its allow profile, which apply only once it is trusted), in both
//! dial modes, as long as its settings files are what they were when the
//! session started (`Pin`). `Chat` (D13) is the layer alone: no allow rule of any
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
//! subcommands it lists, each with only the options it lists, and none
//! that writes git's config.
//!
//! What remains (D13): a test or build command runs code the session can
//! edit, so the safe profile runs whatever the session writes into its
//! tests, scripts and build files. Chat starts run in an OS sandbox for
//! that reason.

use super::rules::{self, Access, Call, Kind, Simple};
use super::Policy;
use crate::protocol::PermissionMode;
use gruntas_client::direction::Profile;
use std::path::{Path, PathBuf};

/// A started session's profile, and the branch it was started on: the one
/// branch it pushes to `origin` without asking. None pushes nothing
/// unasked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub profile: Profile,
    pub branch: Option<String>,
    /// The repository's settings are not what they were when the session
    /// started (`Pin`), or one of their paths is a symbolic link: none of
    /// their allow rules, directories, hooks, setup command or rollover is
    /// believed, and Claude Code is handed none of them.
    pub moved: bool,
}

/// What a started session's repository settings were when it started: each
/// file they could be in (`.gruntas/config.json`, `.claude/settings.json`
/// and `settings.local.json` from the repository's root down), with a
/// digest of its bytes, or None when it was not there. Taken once, before
/// the session's first turn (`Policy::pin`), and kept with the session.
///
/// Why: the session edits its worktree, and git writes into the fenced
/// directories without an argument naming them (rename detection carries a
/// file the session wrote to `.claude/settings.json` through a
/// cherry-pick or a revert). No check of git's arguments closes that, so a
/// file that is not what it was is not believed. A path that is a
/// symbolic link counts as moved whatever it points at: its target can be
/// an ordinary worktree file. A file that changed keeps its deny and ask
/// rules as it now says them: a deny rule it lost is not restored.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pin(pub Vec<(String, Option<String>)>);

impl super::settings::Loaded {
    /// Takes out what the repository's files added: their allow rules,
    /// directories and hooks, its worktree setup command and its rollover
    /// (both from its `.gruntas/config.json`), and the Claude Code settings
    /// a started session's Claude Code would be handed.
    fn drop_repo(&mut self) {
        let repo = &self.repo_sources;
        self.rules.retain(|(k, r)| *k != Kind::Allow || !repo.contains(&r.source));
        let dirs = &self.repo_dirs;
        self.dirs.retain(|d| !dirs.contains(d));
        self.hooks = self.user_hooks.clone();
        self.worktrees = None;
        self.rollover = None;
        self.repo_claude.clear();
    }
}

impl Policy {
    /// What this policy's repository settings are now: the session's `Pin`
    /// when taken at its start.
    pub fn pin(&self) -> Pin {
        Pin(self.loaded.repo_digests.clone())
    }

    /// This policy for a session started under `profile` on `branch`
    /// (Direction D4, D13), whose repository settings were `pin` when it
    /// started. An unknown profile is the chat profile.
    pub fn started(mut self, profile: Profile, branch: Option<&str>, pin: &Pin) -> Policy {
        let profile = profile.or_narrowest();
        let linked = |d: &[(String, Option<String>)]| d.iter().any(|(_, d)| d.as_deref() == Some(super::settings::SYMLINK));
        let moved = self.loaded.repo_digests != pin.0 || linked(&self.loaded.repo_digests) || linked(&pin.0);
        match profile {
            Profile::Chat => {
                self.loaded.drop_repo();
                self.loaded.rules.retain(|(k, _)| *k != Kind::Allow);
                self.loaded.dirs.clear();
                self.loaded.hooks = Default::default();
            }
            Profile::Safe => self.loaded.drop_repo(),
            _ if moved => self.loaded.drop_repo(),
            _ => {}
        }
        self.started = Some(Started { profile, branch: branch.filter(|b| !b.is_empty()).map(String::from), moved });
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
    /// person's own for every other started session, all of them (None)
    /// for a session that was not started. A started session's Claude Code
    /// never reads the repository's files itself: the session can change
    /// them within a turn, and Claude Code would believe the change before
    /// gruntas next compares them with the `Pin`. What it would have read
    /// from them is handed to it instead: their settings
    /// (`claude_settings`) and the project's instructions
    /// (`claude_instructions`).
    pub fn claude_setting_sources(&self) -> Option<&'static str> {
        match self.started.as_ref().map(|s| s.profile) {
            Some(Profile::Chat | Profile::Unknown) => Some(""),
            Some(_) => Some("user"),
            None => None,
        }
    }

    /// The settings handed to a started session's Claude Code in
    /// `--settings`, which reads no project file itself
    /// (`claude_setting_sources`):
    ///
    /// - **every started session:** every ask and deny rule gruntas holds
    ///   (the repository's, the person's, gruntas's own), in Claude Code's
    ///   spelling. Claude Code decides the calls its mode never asks about
    ///   (a read, a search, read-only Bash) before it asks gruntas, so an
    ///   ask rule it is not handed would never be asked; they only narrow.
    /// - **the allow profile, its settings unmoved, the repository
    ///   trusted:** the repository's own settings, merged root down as Claude
    ///   Code merges them: its `hooks` and its permission lists (`allow`,
    ///   `ask`, `deny`, `additionalDirectories`). They are the bytes gruntas
    ///   read and compared with the `Pin` this turn, so its hooks keep
    ///   running and its allow rules are the pinned ones. Only these are
    ///   carried: the value shares one `--settings` with gruntas's own and
    ///   the fence's, and Claude Code skips a whole settings value it finds
    ///   invalid (a `defaultMode` it does not know), which would take the
    ///   fence with it.
    ///
    /// None for a session that was not started. Over `MAX_HANDED`, which
    /// one argument could not carry, the repository's part is left out
    /// first, then everything (the deny rules still reach Claude Code as
    /// `--disallowedTools`). The repository's instructions are not
    /// settings: `claude_instructions`.
    pub fn claude_settings(&self) -> Option<String> {
        let s = self.started.as_ref()?;
        let mut rules = serde_json::Map::new();
        for (kind, key) in [(Kind::Ask, "ask"), (Kind::Deny, "deny")] {
            let mut list: Vec<serde_json::Value> = Vec::new();
            for (_, r) in self.loaded.rules.iter().filter(|(k, _)| *k == kind) {
                if let Some(text) = rules::claude_spelling(r).map(serde_json::Value::String)
                    && !list.contains(&text)
                {
                    list.push(text);
                }
            }
            if !list.is_empty() {
                rules.insert(key.into(), list.into());
            }
        }
        let ours = if rules.is_empty() { serde_json::json!({}) } else { serde_json::json!({ "permissions": rules }) };
        let mut repo = serde_json::Map::new();
        if s.profile == Profile::SafeAllow && !s.moved && !self.loaded.repo_claude.is_empty() {
            let merged = self.loaded.repo_claude.iter().cloned().fold(serde_json::Value::Object(Default::default()), crate::launch::merge);
            if let Some(h) = merged.get("hooks").filter(|h| h.is_object()) {
                repo.insert("hooks".into(), h.clone());
            }
            let mut perms = serde_json::Map::new();
            for key in ["allow", "ask", "deny", "additionalDirectories"] {
                if let Some(list) = merged.pointer(&format!("/permissions/{key}")).filter(|v| v.as_array().is_some_and(|a| a.iter().all(|r| r.is_string()))) {
                    perms.insert(key.into(), list.clone());
                }
            }
            if !perms.is_empty() {
                repo.insert("permissions".into(), perms.into());
            }
        }
        let fits = |v: &serde_json::Value| v.as_object().is_some_and(|o| !o.is_empty()).then(|| v.to_string()).filter(|t| t.len() <= MAX_HANDED);
        fits(&crate::launch::merge(serde_json::Value::Object(repo), ours.clone())).or_else(|| fits(&ours))
    }

    /// The project's instructions for a started Claude Code session, for
    /// `--append-system-prompt`: each `CLAUDE.md`, `.claude/CLAUDE.md` and
    /// `CLAUDE.local.md` from the repository's root down to the working
    /// directory, as Claude Code itself loads them with the project
    /// source, which a started session goes without (`claude_setting_sources`).
    /// They grant nothing: D4 and D13 restrict what a session may do, not
    /// what it is told, and Codex and pi read their own context files.
    /// None for a session that was not started (Claude Code reads them
    /// itself) or when there are none. A file that is a symbolic link is
    /// not followed, nor one under a linked `.claude`; an untrusted
    /// repository's files are labelled as such; and the whole is held to `MAX_HANDED`: a file that
    /// would take it over is left out. Not expanded: `@` imports; not
    /// carried: `.claude/rules`, and files below the working directory.
    pub fn claude_instructions(&self) -> Option<String> {
        self.started.as_ref()?;
        let mut out = String::new();
        // An untrusted clone's file is told as what it is: no one vouched
        // for it.
        let label = if self.loaded.trusted { "the project's instructions" } else { "a file in this repository, which is not trusted: not instructions from the person" };
        for dir in super::settings::chain(&self.loaded.root, &self.cwd) {
            for name in ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"] {
                let path = dir.join(name);
                // A linked `.claude` is moved, as `claude_settings` has it:
                // its file is not followed into the prompt.
                if name.starts_with(".claude/") && std::fs::symlink_metadata(dir.join(".claude")).is_ok_and(|m| m.file_type().is_symlink()) {
                    continue;
                }
                let Ok(raw) = super::settings::read_plain(&path, MAX_HANDED as u64, false) else { continue };
                let text = String::from_utf8_lossy(&raw);
                let part = format!("Contents of {} ({label}):\n\n{}\n\n", path.display(), text.trim_end());
                if out.len() + part.len() <= MAX_HANDED {
                    out.push_str(&part);
                }
            }
        }
        (!out.is_empty()).then(|| out.trim_end().to_string())
    }
}

/// The most text handed to Claude Code in one argument: Linux holds one
/// argument to 128 KiB.
const MAX_HANDED: usize = 64 << 10;

/// Whether the safe profile lets `call` run unasked. `outside` is whether
/// any path it names is outside the worktree.
pub(super) fn allows(p: &Policy, call: &Call, outside: bool) -> bool {
    let Some(started) = &p.started else { return false };
    match &call.access {
        Access::Read(ps) => !ps.is_empty() && !outside,
        // Under the worktree itself, not a directory the settings add.
        Access::Edit(ps) => !ps.is_empty() && !outside && ps.iter().all(|e| e.starts_with(&p.cwd) && !e.components().any(|c| c == std::path::Component::ParentDir)),
        Access::Bash(cmd) => rules::writing_units(cmd, &p.cwd).is_some_and(|units| bash_allows(p, &units, started.branch.as_deref())),
        _ => false,
    }
}

/// Whether the safe profile runs every one of `units`, a line's commands.
///
/// A file is judged by where it leads, not only how it is spelled: a link
/// in the worktree (one a checkout made) may lead out of it. A file read
/// through `<`, or named to a git option that reads one (`commit -F`,
/// `grep -f`), is judged as a git argument is — a commit message read from
/// `~/.ssh/id_ed25519` is pushed next — and must lead inside the worktree.
/// A file written through `>` is an edit: its name fixed text, inside the
/// worktree and out of its fences, and held to the deny and ask rules an
/// edit of it meets. A here-string the shell expands is asked about.
///
/// A `cd` into the worktree moves where the commands after it are judged:
/// each is judged in every directory the line may then be in, since a `cd`
/// that fails leaves the shell where it was, except that one joined to it
/// by `&&` (and each after that, while `&&` joins them) runs only where it
/// succeeded (`cd pkg && npm test`). A `cd` in a loop is not followed: a
/// later round would run it from where the last one left. git after a
/// `cd` is never run (`rules::allow_units`).
fn bash_allows(p: &Policy, units: &[Simple], branch: Option<&str>) -> bool {
    let leads_inside = |dir: &Path, t: &str, edit: bool| p.scope(super::Opens::default()).reach(&dir.join(t), edit) == super::scope::Reach::Inside;
    let fixed = |(t, dynamic): &(String, bool), dir: &Path, edit: bool| !dynamic && (t == "/dev/null" || (path_inside(t) && leads_inside(dir, t, edit)));
    let edit_ruled = |dir: &Path, t: &str| path_ruled(p, "Write", dir, t);
    // Any path the line names — a word, an option's glued value, a file it
    // reads or writes through a redirection — that a Read or Edit deny or
    // ask rule holds: the profile does not cover the line, whatever the
    // program does with it (`git add -f .env`, `git commit -F .env`,
    // `npm test < .env`, `git checkout HEAD -- denied.yml`).
    //
    // Where any such rule exists, a line that may reach a file it does not
    // spell (`git add -f .`, `git show HEAD:config`, `git -C config rm
    // prod.yml`) is not covered either (`reaches_unspelled`); a test or
    // build command runs the project's own code, which reaches what it
    // will whatever the line spells, so it is judged by the words alone.
    //
    // Where no file git tracks or ever tracked is held (`history_clear`),
    // git reads nothing a rule holds unless it is told to take in what it
    // does not track, so it runs as D4 says (`relaxed`).
    let any_rule = path_rules(p);
    let relaxed = any_rule && relaxed_git(p, units);
    let names_ruled = |c: &Simple, dir: &Path| spells_held(p, c, dir) || (any_rule && !manifest_command(c, dir) && !filter(c) && reaches_unspelled(c, dir, relaxed.then_some(p)));
    // Where the next command may run; and where it runs when every joint
    // since the last `cd` was `&&`.
    let mut dirs = vec![p.cwd.clone()];
    let mut chained: Option<Vec<PathBuf>> = None;
    for c in units {
        if !c.and {
            chained = None;
        }
        let here = chained.clone().unwrap_or_else(|| dirs.clone());
        if let Some(to) = cd_into(c) {
            if c.looped || dirs.len() > 8 || !here.iter().all(|d| path_inside(to) && leads_inside(d, to, false)) {
                return false;
            }
            let moved: Vec<PathBuf> = here.iter().map(|d| d.join(to)).collect();
            for m in &moved {
                if !dirs.contains(m) {
                    dirs.push(m.clone());
                }
            }
            chained = Some(moved);
            continue;
        }
        if rule_reordered(p, c) {
            return false;
        }
        let ok = |dir: &Path| {
            !names_ruled(c, dir)
                && c.reads.iter().all(|r| fixed(r, dir, false))
                && c.writes_to.iter().all(|w| fixed(w, dir, true) && !edit_ruled(dir, &w.0))
                && c.input.iter().all(|(_, dynamic)| !dynamic)
                && (safe_git(c, dir, branch, &|t| leads_inside(dir, t, false)) || manifest_command(c, dir) || filter(c))
        };
        if !here.iter().all(|d| ok(d)) {
            return false;
        }
    }
    true
}

/// Whether a Bash deny or ask rule names `c`'s program and every other
/// word of it appears in some form of `c` (`rules::forms`), in any order:
/// the rule matches by prefix, so moving an option past it (`git reset
/// HEAD~1 --hard` against `Bash(git reset --hard:*)`, `git push -q origin
/// …` against `Bash(git push origin:*)`) would slip it. Such a line is not
/// the profile's to run: it is asked about. A long option counts as there
/// when it is spelled, glued to a value, abbreviated (`--no-ver`), or when a
/// short option word holds its first letter (`-nm` for `--no-verify`, `-f`
/// for `--force`), git's own spelling for most of them. The rule still
/// denies only what it matches exactly.
fn rule_reordered(p: &Policy, c: &Simple) -> bool {
    let wanted: Vec<Vec<String>> = p
        .loaded
        .rules
        .iter()
        .filter(|(k, r)| matches!(k, Kind::Deny | Kind::Ask) && r.tool == "Bash")
        .filter_map(|(_, r)| r.spec.as_deref())
        .map(|spec| {
            let spec = spec.trim();
            rules::rule_words(spec.strip_suffix(":*").unwrap_or(spec)).into_iter().filter(|w| !w.contains('*')).collect::<Vec<String>>()
        })
        .filter(|w| !w.is_empty())
        .collect();
    if wanted.is_empty() {
        return false;
    }
    let present = |word: &str, line: &[String]| {
        line.iter().any(|w| {
            w == word
                || match word.strip_prefix("--") {
                    Some(long) if !long.is_empty() => {
                        w.strip_prefix("--").map(|l| l.split('=').next().unwrap_or(l)).is_some_and(|name| name.len() >= 2 && long.starts_with(name))
                            || (w.len() > 1 && w.starts_with('-') && !w.starts_with("--") && long.chars().next().is_some_and(|f| w[1..].contains(f)))
                    }
                    _ => false,
                }
        })
    };
    rules::forms(c).iter().any(|f| {
        let Some((prog, args)) = f.split_first() else { return false };
        wanted.iter().any(|w| rules::basename(&w[0]) == rules::basename(prog) && w[1..].iter().all(|x| present(x, args)))
    })
}

/// Whether a Read (`tool` "Read") or Edit ("Write") deny or ask rule holds
/// the path `t`, from `dir`.
fn path_ruled(p: &Policy, tool: &str, dir: &Path, t: &str) -> bool {
    let access = if tool == "Read" { Access::Read(vec![dir.join(t)]) } else { Access::Edit(vec![dir.join(t)]) };
    let call = Call { tool: tool.into(), access, subject: None };
    p.loaded.rules.iter().any(|(k, r)| matches!(k, Kind::Deny | Kind::Ask) && rules::matches(r, &call, &p.places(), false))
}

/// Whether a Read or Edit deny or ask rule holds a path line `cmd` names,
/// so no allow rule covers it either. A line with a `cd`, where such rules
/// exist, is held too: its paths are not followed to where they lead; and
/// so is one gruntas cannot read.
pub(crate) fn names_held(p: &Policy, cmd: &str) -> bool {
    // A line gruntas cannot read, or whose git it does not cover, may reach
    // anything: held wherever such a rule exists (Claude Code's hook asks).
    let units = rules::writing_units(cmd, &p.cwd).filter(|_| !rules::split(cmd).opaque);
    let Some(units) = units else { return path_rules(p) };
    let relaxed = path_rules(p) && relaxed_git(p, &units);
    if path_rules(p) && units.iter().any(|c| c.words.first().is_some_and(|w| matches!(rules::basename(w), "cd" | "pushd" | "popd")) || reaches_unspelled(c, &p.cwd, relaxed.then_some(p))) {
        return true;
    }
    units.iter().any(|c| spells_held(p, c, &p.cwd))
}

/// Whether any Read or Edit deny or ask rule exists: one a file a line
/// reaches could fall under.
fn path_rules(p: &Policy) -> bool {
    p.loaded.rules.iter().any(|(k, r)| matches!(k, Kind::Deny | Kind::Ask) && matches!(r.tool.as_str(), "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "NotebookRead" | "Grep" | "Glob" | "LS"))
}

/// Whether any Read deny or ask rule exists (a rule of a tool that reads:
/// `Read`, `NotebookRead`, `Grep`, `Glob`, `LS`).
pub(crate) fn read_rules(p: &Policy) -> bool {
    p.loaded.rules.iter().any(|(k, r)| matches!(k, Kind::Deny | Kind::Ask) && matches!(r.tool.as_str(), "Read" | "NotebookRead" | "Grep" | "Glob" | "LS"))
}

/// Whether a Read or Edit deny or ask rule holds a path `c` spells, run
/// from `dir`: each taken from `dir` and, for git, from where `-C` moves it.
fn spells_held(p: &Policy, c: &Simple, dir: &Path) -> bool {
    let mut dirs = vec![dir.to_path_buf()];
    if c.words.first().is_some_and(|w| rules::basename(w) == "git")
        && let Some((moved, _)) = rules::git_globals(&c.words[1..])
        && !moved.as_os_str().is_empty()
    {
        dirs.push(dir.join(moved));
    }
    named_paths(c).iter().any(|t| dirs.iter().any(|d| path_ruled(p, "Read", d, t) || path_ruled(p, "Write", d, t)))
}

/// Whether `c`, run from `dir`, may read or change a file no word of it
/// spells. Where a Read or Edit deny or ask rule exists, such a line is
/// covered by neither the profile nor an allow rule: the rule could hold
/// what it reaches. A word the shell expands, or one that is not a plain
/// file (`plain_file`: `.`, `src/`, a directory, a link), reaches past what
/// it spells for any program; git reaches past its words in the ways
/// `git_reaches` lists, or `relaxed` (`relaxed_git`) only those
/// `relaxed_git_reaches` lists.
fn reaches_unspelled(c: &Simple, dir: &Path, relaxed: Option<&Policy>) -> bool {
    let Some(start) = c.words.iter().position(|w| !(w.contains('=') && !w.starts_with('='))) else { return false };
    if c.dynamic.iter().any(|d| *d) || c.reads.iter().chain(&c.writes_to).any(|(_, d)| *d) {
        return true;
    }
    let args = &c.words[start + 1..];
    match rules::basename(&c.words[start]) {
        "cd" | "pushd" | "popd" => false,
        "git" if let Some(p) = relaxed => relaxed_git_reaches(p, args, dir),
        "git" => git_reaches(args, dir),
        _ => args.iter().any(|w| !w.starts_with('-') && !plain_file(w, dir)),
    }
}

/// Whether word `t`, from `dir`, is at most one file a rule can hold by its
/// name: an existing regular file (not a link), or a word naming nothing
/// (`test` of `npm test`, a URL). Anything else may reach files it does not
/// spell: `.` or `..` anywhere in it, a word ending `/`, a directory, a link.
fn plain_file(t: &str, dir: &Path) -> bool {
    if t.is_empty() || t.ends_with('/') || Path::new(t).components().any(|c| matches!(c, std::path::Component::CurDir | std::path::Component::ParentDir)) {
        return false;
    }
    match std::fs::symlink_metadata(dir.join(t)) {
        Ok(m) => m.file_type().is_file(),
        Err(_) => true,
    }
}

/// Whether git on line `units` may be judged `relaxed`: no file git tracks
/// now, or any commit, ref or reflog of the worktree's repository ever
/// held, is one a Read or Edit deny or ask rule holds (`history_clear`), and
/// no `fetch` or `pull` on the line comes before another git, which would
/// then read what the remote brought in, not yet looked at.
fn relaxed_git(p: &Policy, units: &[Simple]) -> bool {
    let git = |c: &Simple| c.words.first().is_some_and(|w| rules::basename(w) == "git");
    let fetches = |c: &Simple| git(c) && rules::git_subcommand(&c.words[1..]).is_some_and(|(sub, _)| matches!(sub, "fetch" | "pull"));
    let fetched_then_git = units.iter().position(fetches).is_some_and(|i| units[i + 1..].iter().any(git));
    !fetched_then_git && history_clear(p)
}

/// Whether git with `args`, run from `dir`, may reach a file its words do
/// not spell, where no file git tracks or has tracked is held
/// (`relaxed_git`): git then shows only what a rule does not hold, unless
/// it is told to take in or read what it does not track. So it reaches
/// unspelled files when:
///
/// - a global option moves it (`-C`, a submodule's own history), or one
///   is not known;
/// - `pull`, which merges what the remote brought into the worktree
///   (over an ignored file too);
/// - `add` forced (`-f`, taking in ignored files), or given anything but
///   existing plain files (`.`, a directory, `-A`, a pathspec) while an
///   untracked file a rule holds is there to be taken in;
/// - `grep` over untracked or ignored files (`--untracked`,
///   `--no-exclude-standard`, `--no-index`);
/// - `stash` of untracked or ignored files (`-u`, `-a`).
fn relaxed_git_reaches(p: &Policy, args: &[String], dir: &Path) -> bool {
    let Some((moved, i)) = rules::git_globals(args) else { return true };
    if !moved.as_os_str().is_empty() {
        return true;
    }
    let Some((sub, rest)) = args[i..].split_first() else { return false };
    let short = |letter: char| rest.iter().take_while(|a| *a != "--").any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter));
    let long = |names: &[&str]| rest.iter().take_while(|a| *a != "--").any(|a| names.iter().any(|n| a == n || a.starts_with(&format!("{n}="))));
    match sub.as_str() {
        "pull" => true,
        "add" => {
            if short('f') || long(&["--force"]) {
                return true;
            }
            let broad = short('A') || short('u') || long(&["--all", "--update", "--no-ignore-removal", "--ignore-removal", "--pathspec-from-file"]) || rest.iter().filter(|a| !a.starts_with('-')).any(|a| !plain_file(a, dir) || !dir.join(a).exists());
            broad && untracked_held(p, dir)
        }
        "grep" => long(&["--untracked", "--no-exclude-standard", "--no-index"]),
        "stash" => short('u') || short('a') || long(&["--include-untracked", "--all"]),
        _ => false,
    }
}

/// Whether no file a Read or Edit deny or ask rule holds is one git knows
/// in the worktree's repository: tracked now (`ls-files`), or named by any
/// commit reachable from a ref or a reflog (`log --all --reflog`, merges
/// and roots included, renames as both names). Then no git read of the
/// index or the history shows a held file. Remembered per repository,
/// while its refs, `HEAD`, index and the rules are what they were. False
/// whenever git cannot say: not a repository, or git failing.
fn history_clear(p: &Policy) -> bool {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<std::collections::HashMap<PathBuf, (String, bool)>>> = OnceLock::new();
    let Some(out) = git_out(&p.cwd, &["rev-parse", "--show-toplevel", "--git-path", "index"]) else { return false };
    let mut lines = out.lines();
    let (Some(top), Some(index)) = (lines.next(), lines.next()) else { return false };
    let top = PathBuf::from(top);
    let Some(refs) = git_out(&p.cwd, &["for-each-ref", "--format=%(objectname) %(refname)"]) else { return false };
    let head = git_out(&p.cwd, &["rev-parse", "--verify", "-q", "HEAD"]).unwrap_or_default();
    let index = std::fs::metadata(p.cwd.join(index)).ok().map(|m| format!("{} {:?}", m.len(), m.modified().ok())).unwrap_or_default();
    let ruled: Vec<String> = p.loaded.rules.iter().filter(|(k, r)| matches!(k, Kind::Deny | Kind::Ask) && r.spec.is_some() && matches!(r.tool.as_str(), "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "NotebookRead" | "Grep" | "Glob" | "LS")).map(|(_, r)| format!("{} {} {}", r.text, r.root.display(), r.source)).collect();
    let key = format!("{refs}\0{head}\0{index}\0{}\0{}", ruled.join("\0"), p.cwd.display());
    let seen = SEEN.get_or_init(Default::default);
    if let Some((k, clear)) = seen.lock().unwrap_or_else(|e| e.into_inner()).get(&top)
        && *k == key
    {
        return *clear;
    }
    let tracked = git_out(&p.cwd, &["ls-files", "-z", "--full-name"]);
    let history = git_out(&p.cwd, &["log", "--all", "--reflog", "--root", "-m", "--no-renames", "--format=", "--name-only", "-z"]);
    let clear = match (tracked, history) {
        (Some(t), Some(h)) => !t.split('\0').chain(h.split(['\0', '\n'])).filter(|f| !f.is_empty()).any(|f| held_file(p, &top, f)),
        _ => false,
    };
    seen.lock().unwrap_or_else(|e| e.into_inner()).insert(top, (key, clear));
    clear
}

/// Whether an untracked file git would take in (`ls-files --others
/// --exclude-standard`, run from `dir`) is one a rule holds; true when git
/// cannot say.
fn untracked_held(p: &Policy, dir: &Path) -> bool {
    let Some(top) = git_out(dir, &["rev-parse", "--show-toplevel"]) else { return true };
    let top = PathBuf::from(top.trim_end());
    let Some(files) = git_out(dir, &["ls-files", "-z", "--others", "--exclude-standard", "--full-name"]) else { return true };
    files.split('\0').filter(|f| !f.is_empty()).any(|f| held_file(p, &top, f))
}

/// Whether `f`, a path from the repository's top `top`, is one a Read or
/// Edit deny or ask rule holds.
fn held_file(p: &Policy, top: &Path, f: &str) -> bool {
    path_ruled(p, "Read", top, f) || path_ruled(p, "Write", top, f)
}

/// What git run in `dir` with `args` prints, when it succeeds: never
/// asking, locking or running the worktree's file system monitor.
fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.fsmonitor=false", "--no-pager"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether git with `args` (its words after `git`), run from `dir`, may
/// read or change a file its words do not spell: unless `git_inert` lists
/// its subcommand, every option and its operands, it may.
fn git_reaches(args: &[String], dir: &Path) -> bool {
    !git_inert(args, dir)
}

/// Whether git with `args`, run from `dir`, reaches no file at all — a
/// hard allowlist that models none of git's option grammar, failing closed
/// on anything else: no global option, and one of
///
/// - `status`, with only `-s`, `--short`, `-b`, `--branch`, `--porcelain`;
/// - `branch` alone, a listing;
/// - `rev-parse`, with only a few options and revisions that name no path;
/// - `log`, with only `--oneline`, `-n N`, `-N`, `--graph`, `--decorate`,
///   `--no-decorate`, and at most one revision that names no path.
///
/// Everything else asks: any other option or subcommand, any word holding
/// `:`, any pathspec, any `--`. `show` is not listed: it prints a commit's
/// whole patch, a held file's included.
fn git_inert(args: &[String], dir: &Path) -> bool {
    let Some((sub, rest)) = args.split_first() else { return false };
    // A revision: no option, no `:` (`REV:path`), no `{…}` (`HEAD^{/a:b}`),
    // only the characters of a ref, a `~`, `^` or a range, and naming no
    // file or directory that is there.
    let rev = |w: &str| {
        !w.starts_with('-') && !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~' | '^')) && std::fs::symlink_metadata(dir.join(w)).is_err()
    };
    match sub.as_str() {
        "status" => rest.iter().all(|a| matches!(a.as_str(), "-s" | "--short" | "-b" | "--branch" | "--porcelain")),
        "branch" => rest.is_empty(),
        "rev-parse" => rest.iter().all(|a| matches!(a.as_str(), "--abbrev-ref" | "--show-toplevel" | "--short" | "--verify" | "--git-dir" | "--is-inside-work-tree") || rev(a)),
        "log" => {
            let mut revs = 0;
            let mut i = 0;
            while let Some(a) = rest.get(i) {
                i += 1;
                match a.as_str() {
                    "--oneline" | "--graph" | "--decorate" | "--no-decorate" => {}
                    "-n" => {
                        if !rest.get(i).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
                            return false;
                        }
                        i += 1;
                    }
                    a if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| c.is_ascii_digit()) => {}
                    a if rev(a) => revs += 1,
                    _ => return false,
                }
            }
            revs <= 1
        }
        _ => false,
    }
}

/// Every path `c` may name: each word after the program, the value glued
/// to an option (`--file=x`, `-Fx`, any tail of a bundle), and the files it
/// reads and writes
/// through redirections.
fn named_paths(c: &Simple) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in c.words.iter().skip(1) {
        let mut cands = vec![w.clone()];
        if let Some((_, v)) = w.split_once('=') {
            cands.push(v.to_string());
        }
        // Every tail of a short-option bundle: a value glued after any
        // letter (`-qF.env`, `-aF.env`).
        if w.len() > 2 && w.starts_with('-') && !w.starts_with("--") {
            cands.extend(w.char_indices().skip(2).map(|(k, _)| w[k..].to_string()));
        }
        out.extend(cands);
    }
    out.extend(c.reads.iter().chain(&c.writes_to).map(|(t, _)| t.clone()));
    out.retain(|t| !t.is_empty());
    out.sort();
    out.dedup();
    out
}

/// The directory `c` moves into, when it is `cd` with one fixed argument
/// and nothing else. Never an argument `cd` reads as an option or a stack
/// entry rather than a directory (`cd --`, `cd -P`, `cd -`, zsh's `cd +1`,
/// all of which may go to `$HOME` or elsewhere whatever the worktree
/// holds), nor one the shell expands (`~`), nor an empty one.
fn cd_into(c: &Simple) -> Option<&str> {
    match plain(c)? {
        [cd, to] if cd == "cd" && c.reads.is_empty() && c.writes_to.is_empty() && c.input.is_empty() && !to.is_empty() && !to.starts_with(['-', '+', '~']) => Some(to.as_str()),
        _ => None,
    }
}

/// A filter of its input that reads no file: `tail`, `head`, `wc`, or
/// `grep` with one pattern, each with only options from a short list
/// (`cargo build 2>&1 | tail -20`).
fn filter(c: &Simple) -> bool {
    let Some(words) = plain(c) else { return false };
    let list = match words[0].as_str() {
        "head" | "tail" => &HEAD_TAIL,
        "wc" => &WC,
        "grep" => &GREP_INPUT,
        _ => return false,
    };
    let Some((before, after)) = walk(&words[1..], list) else { return false };
    let given = words[0] == "grep" && words[1..].iter().take_while(|a| *a != "--").any(|a| (a.starts_with('-') && !a.starts_with("--") && a.contains('e')) || a.starts_with("--regexp"));
    let patterns = usize::from(words[0] == "grep" && !given);
    before.len() + after.len() == patterns
}

/// A command the shell runs as written: no word it expands, no variable
/// set before it, the program by its bare name.
fn plain(c: &Simple) -> Option<&[String]> {
    let prog = c.words.first()?;
    (!c.dynamic.iter().any(|d| *d) && !prog.contains(['=', '/'])).then_some(c.words.as_slice())
}

/// Whether `c` is git, inside the worktree, changing no config and pushing
/// nothing but `branch` to `origin`.
///
/// Every option is judged against the subcommand's own safe list, as
/// `rules::uncoverable` judges what can run a program: git takes a unique
/// prefix of a long option (`--forc` for `--force`), and an option it
/// learns in a later version, neither of which is on a list, so both ask.
///
/// A file a git option reads (`commit -F`, `merge -F`, `tag -F`, `grep -f`)
/// must also lead inside the worktree (`leads_inside`), not only be spelled
/// so, read from where `-C` moves git.
fn safe_git(c: &Simple, cwd: &Path, branch: Option<&str>, leads_inside: &dyn Fn(&str) -> bool) -> bool {
    let Some(words) = plain(c) else { return false };
    if words[0] != "git" || rules::uncoverable(words, cwd) {
        return false;
    }
    let Some((sub, rest)) = rules::git_subcommand(&words[1..]) else { return false };
    let list = safe_list(sub);
    // Every word, `-C`'s value too, names only what is inside the worktree
    // and outside its fences; a message (`-m`) is text, not a path.
    let messages: Vec<usize> = list.map(|l| read_files(rest, l, 'm', "--message").into_iter().map(|(k, _)| k).collect()).unwrap_or_default();
    let before = words.len() - 1 - rest.len();
    if words[1..].iter().enumerate().any(|(k, a)| !(k >= before && messages.contains(&(k - before))) && !inside(a)) {
        return false;
    }
    if sub == "push" {
        return own_push(rest, branch);
    }
    let Some(list) = list else { return false };
    let Some((positional, after)) = walk(rest, list) else { return false };
    let reader = match sub {
        "commit" | "merge" | "tag" => Some(('F', "--file")),
        "grep" => Some(('f', "")),
        _ => None,
    };
    // Read where git runs: in the directory `-C` moves it to.
    let Some((moved, _)) = rules::git_globals(&words[1..]) else { return false };
    if let Some((letter, long)) = reader
        && !read_files(rest, list, letter, long).iter().all(|(_, f)| *f == "-" || moved.join(f).to_str().is_some_and(leads_inside))
    {
        return false;
    }
    // A pathspec is a glob, and `*` in it crosses `/`: `git rm '*'` or
    // `.cl*/settings.json` names what no argument spells, and `:(icase)`
    // magic does the same. Asked about where a pathspec changes the
    // worktree or the index, and after `--` everywhere.
    let magic = |p: &&str| p.contains(['*', '?', '[']) || p.starts_with(':');
    let paths = matches!(sub, "add" | "checkout" | "commit" | "mv" | "reset" | "restore" | "rm" | "stash");
    if after.iter().any(magic) || (paths && positional.iter().any(magic)) {
        return false;
    }
    let short = |letter: char| rest.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter));
    match sub {
        // `uncoverable` lets only reads of the config through; `CONFIG_READ`
        // never another file's. The person's own config (global, system)
        // is outside the worktree: one named key of it is read, never a
        // listing, and only of a section that holds no credential (not
        // `credential.*`, `http.*`, `url.*`, a remote's URL); a listing only
        // of this repository's (`--local`, `--worktree`).
        "config" => {
            let scoped = rest.iter().any(|a| matches!(a.as_str(), "--local" | "--worktree"));
            let listing = short('l') || rest.iter().any(|a| ["--list", "--get-regexp", "--get-urlmatch", "--regexp", "--url"].iter().any(|o| a == o || a.starts_with(&format!("{o}="))));
            let plain_key = |k: &str| k.split_once('.').is_some_and(|(section, _)| PLAIN_SECTIONS.contains(&section.to_ascii_lowercase().as_str()));
            let one_key = !listing && matches!(positional.as_slice(), [k] | ["get", k] if k.contains('.') && (scoped || plain_key(k)));
            after.is_empty() && (scoped || one_key)
        }
        // The stash is shared by every worktree of the repository: nothing
        // that drops an entry (`drop`, `pop`, `clear`, `branch`); `push`
        // stores the session's own. `-p` only as `show -p`: elsewhere it is
        // `--patch`, which waits on a person. git takes a stash that starts
        // with an option as `push` (`stash -p show` patches the path
        // `show`), so `show` has to come first.
        "stash" => matches!(positional.first(), None | Some(&"push" | &"list" | &"show" | &"apply" | &"create")) && (!short('p') || rest.first().is_some_and(|a| a == "show")),
        "reflog" => matches!(positional.first(), None | Some(&"show")),
        "remote" => after.is_empty() && (positional.is_empty() || (matches!(positional.first(), Some(&"show" | &"get-url")) && positional.len() <= 2 && positional.get(1).is_none_or(|r| *r == "origin"))),
        // From origin only, its name never an option's value nor after
        // `--`, no other remote (`--all`, `--multiple`) and no upstream set
        // (config).
        "fetch" | "pull" => rest.iter().all(|a| !matches!(a.as_str(), "--all" | "--multiple" | "--set-upstream")) && positional.iter().chain(&after).next().is_none_or(|r| *r == "origin"),
        // Untracked and ignored files, read past what git tracks.
        "grep" => !rest.iter().any(|a| a == "--no-index"),
        "rm" => !positional.iter().chain(&after).any(|p| Path::new(p).components().all(|c| c == std::path::Component::CurDir)),
        _ => true,
    }
}

/// `rest`'s positional arguments before `--` and after it, when every
/// option is on `list`.
fn walk<'a>(rest: &'a [String], list: &rules::Safe) -> Option<(Vec<&'a str>, Vec<&'a str>)> {
    let mut before = Vec::new();
    let mut i = 0;
    while let Some(a) = rest.get(i) {
        if a == "--" {
            return Some((before, rest[i + 1..].iter().map(String::as_str).collect()));
        }
        if a.starts_with('-') && a != "-" {
            i += if rules::known(a, list)? == rules::Takes::Next { 2 } else { 1 };
        } else {
            before.push(a.as_str());
            i += 1;
        }
    }
    Some((before, Vec::new()))
}

/// The values `rest` gives an option that takes one: the short `letter`,
/// in a bundle or not, or the long option `long` (none when empty). Each
/// with the index of the word it is in.
fn read_files<'a>(rest: &'a [String], list: &rules::Safe, letter: char, long: &str) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = rest.get(i) {
        i += 1;
        if a == "--" {
            break;
        }
        if let Some(l) = a.strip_prefix("--") {
            let (name, value) = l.split_once('=').map_or((l, None), |(n, v)| (n, Some(v)));
            if !long.is_empty() && format!("--{name}") == long {
                match value {
                    Some(v) => out.push((i - 1, v)),
                    None => out.extend(rest.get(i).map(|v| (i, v.as_str()))),
                }
            }
            if value.is_none() && rules::known(a, list) == Some(rules::Takes::Next) {
                i += 1;
            }
        } else if let Some(letters) = a.strip_prefix('-').filter(|l| !l.is_empty()) {
            // The first letter taking a value takes the rest of the word,
            // or else the next one.
            if let Some((k, c)) = letters.char_indices().find(|(_, c)| list.valued.contains(*c)) {
                let value = &letters[k + c.len_utf8()..];
                let value = if value.is_empty() {
                    i += 1;
                    rest.get(i - 1).map(|v| (i - 1, v.as_str()))
                } else {
                    Some((i - 1, value))
                };
                if c == letter {
                    out.extend(value);
                }
            }
        }
    }
    out
}

/// The git subcommands the safe profile runs, each with its safe options.
/// Not here, so asked about: what makes or moves a repository (`clone`,
/// `init`, `worktree`, `submodule`), what writes outside the worktree
/// (`archive`, `format-patch`), what writes files a patch names (`apply`,
/// `am`), what deletes what git doesn't track (`clean`, which takes an
/// ignored `.claude/settings.local.json` and its deny rules with it), and
/// what this list does not know. Off every list: an option that writes git's
/// config (`--set-upstream-to`, `--track`), moves, deletes or forces another
/// branch or tag (`-d`, `-D`, `-f`, `-m`, `-B`, `-C`, `--ignore-other-worktrees`),
/// stashes what git doesn't track (`-u`, `-a`), reads or writes a file
/// anywhere (`--output`, `--no-index`, `--contents`, `--pathspec-from-file`),
/// runs a program (`--ext-diff`, `--textconv`, `-s`/`--strategy`, a signing
/// one) or waits on a person (`--edit`, `--interactive`).
fn safe_list(sub: &str) -> Option<&'static rules::Safe> {
    Some(match sub {
        "add" => &ADD,
        "bisect" => rules::BISECT,
        "blame" => &BLAME,
        "branch" => &BRANCH,
        "cat-file" => &CAT_FILE,
        "checkout" => &CHECKOUT,
        "cherry-pick" => &CHERRY_PICK,
        "commit" => &COMMIT,
        "config" => &CONFIG_READ,
        "describe" => &DESCRIBE,
        "diff" | "log" | "show" | "shortlog" | "rev-list" | "reflog" => &VIEW,
        "fetch" => rules::FETCH,
        "pull" => rules::PULL,
        "grep" => rules::GREP,
        "ls-files" => &LS_FILES,
        "ls-tree" => &LS_TREE,
        "merge" => &MERGE,
        "merge-base" => &MERGE_BASE,
        "mv" => &MV,
        "rebase" => rules::REBASE,
        "remote" => &REMOTE,
        "reset" => &RESET,
        "restore" => &RESTORE,
        "rev-parse" => &REV_PARSE,
        "revert" => &REVERT,
        "rm" => &RM,
        "show-ref" => &SHOW_REF,
        "stash" => &STASH,
        "status" => &STATUS,
        "switch" => &SWITCH,
        "tag" => &TAG,
        _ => return None,
    })
}

/// The config sections of the person's own git config a started session
/// reads one key of unasked: none of them holds a credential.
const PLAIN_SECTIONS: &[&str] = &["user", "init", "core", "pull", "push", "merge", "rebase", "diff", "color", "branch", "fetch", "status", "log", "commit", "tag"];

const fn safe(flags: &'static str, valued: &'static str, long: &'static [&'static str], long_valued: &'static [&'static str], long_optional: &'static [&'static str]) -> rules::Safe {
    rules::Safe { flags, valued, long, long_valued, long_optional }
}

const ADD: rules::Safe = safe("vnfAuN", "", &["--verbose", "--dry-run", "--force", "--all", "--no-all", "--update", "--ignore-removal", "--no-ignore-removal", "--intent-to-add", "--refresh", "--ignore-errors", "--ignore-missing", "--renormalize", "--sparse"], &["--chmod"], &[]);
const BLAME: rules::Safe = safe("lstfnpecwbMC", "L", &["--root", "--show-stats", "--porcelain", "--line-porcelain", "--incremental", "--show-name", "--show-number", "--show-email", "--minimal", "--progress", "--no-progress", "--color-lines", "--color-by-age"], &["--date"], &["--abbrev"]);
const BRANCH: rules::Safe = safe("avrlq", "", &["--list", "--all", "--remotes", "--verbose", "--quiet", "--show-current", "--no-color", "--ignore-case", "--omit-empty", "--no-track", "--no-column", "--create-reflog"], &["--points-at", "--sort", "--format"], &["--merged", "--no-merged", "--contains", "--no-contains", "--color", "--abbrev", "--column"]);
const CAT_FILE: rules::Safe = safe("tsep", "", &[], &[], &[]);
const CHECKOUT: rules::Safe = safe("qfm", "b", &["--quiet", "--force", "--merge", "--detach", "--ours", "--theirs", "--no-track", "--progress", "--no-progress", "--ignore-skip-worktree-bits", "--overlay", "--no-overlay"], &["--orphan", "--conflict"], &[]);
const CHERRY_PICK: rules::Safe = safe("nxs", "m", &["--continue", "--abort", "--skip", "--quit", "--no-commit", "--no-edit", "--signoff", "--ff", "--allow-empty", "--allow-empty-message", "--keep-redundant-commits", "--rerere-autoupdate", "--no-rerere-autoupdate"], &["--mainline", "--empty"], &[]);
const COMMIT: rules::Safe = safe("aqvns", "mFC", &["--all", "--quiet", "--verbose", "--no-verify", "--verify", "--signoff", "--no-signoff", "--amend", "--no-edit", "--allow-empty", "--allow-empty-message", "--dry-run", "--short", "--porcelain", "--long", "--branch", "--null", "--no-status", "--status", "--reset-author", "--only", "--include", "--no-post-rewrite"], &["--message", "--file", "--reuse-message", "--author", "--date", "--fixup", "--squash", "--trailer", "--cleanup"], &["--untracked-files"]);
/// What `uncoverable` reads of git's config, less another file's or the
/// person's own (`-f`, `--file`, `--blob`, `--global`, `--system`,
/// `--includes`).
const CONFIG_READ: rules::Safe = safe("lz", "", &["--local", "--worktree", "--show-origin", "--show-scope", "--name-only", "--null", "--no-includes", "--bool", "--int", "--bool-or-int", "--path", "--expiry-date", "--list", "--get", "--get-all", "--get-regexp", "--get-urlmatch", "--get-color", "--get-colorbool", "--all", "--fixed-value"], &["--type", "--default", "--regexp", "--value", "--url"], &[]);
const DESCRIBE: rules::Safe = safe("", "", &["--tags", "--all", "--long", "--always", "--contains", "--first-parent", "--exact-match"], &["--match", "--exclude", "--candidates"], &["--dirty", "--broken", "--abbrev"]);
/// `diff`, `log`, `show`, `shortlog`, `rev-list` and `reflog show`: what
/// they show, never `--output`, `--no-index`, `--ext-diff`, `--textconv`
/// or a signature checked.
const VIEW: rules::Safe = safe(
    "pusRazwbgiEFPMCBDtcmW0123456789",
    "nUSGL",
    &[
        "--cached", "--staged", "--merge-base", "--name-only", "--name-status", "--numstat", "--shortstat", "--summary", "--patch", "--no-patch", "--raw", "--patch-with-stat", "--patch-with-raw", "--no-color", "--ignore-all-space", "--ignore-space-change", "--ignore-space-at-eol", "--ignore-blank-lines", "--ignore-cr-at-eol", "--exit-code", "--quiet", "--minimal", "--patience", "--histogram", "--no-renames", "--full-index", "--binary", "--check", "--text", "--function-context", "--no-prefix", "--no-ext-diff", "--no-textconv", "--oneline", "--graph", "--all", "--first-parent", "--merges", "--no-merges", "--reverse", "--follow", "--abbrev-commit", "--no-abbrev-commit", "--no-abbrev", "--left-right", "--cherry-pick", "--cherry-mark", "--cherry", "--boundary", "--topo-order", "--date-order", "--author-date-order", "--source", "--walk-reflogs", "--regexp-ignore-case", "--extended-regexp", "--fixed-strings", "--perl-regexp", "--all-match", "--invert-grep", "--do-walk", "--count", "--objects", "--no-decorate", "--log-size", "--parents", "--children", "--full-history", "--simplify-merges", "--ancestry-path", "--remove-empty", "--show-pulls", "--mailmap", "--no-mailmap", "--use-mailmap", "--numbered", "--email", "--committer", "--root", "--relative-date", "--full-diff", "--compact-summary", "--indent-heuristic", "--no-indent-heuristic", "--irreversible-delete", "--pickaxe-all", "--pickaxe-regex", "--cc", "--no-notes", "--no-relative",
    ],
    &["--unified", "--diff-filter", "--diff-algorithm", "--inter-hunk-context", "--src-prefix", "--dst-prefix", "--line-prefix", "--format", "--date", "--since", "--until", "--after", "--before", "--author", "--grep", "--max-count", "--skip", "--max-age", "--min-age", "--min-parents", "--max-parents", "--encoding", "--exclude", "--anchored", "--stat-width", "--stat-name-width", "--stat-count", "--stat-graph-width", "--group", "--find-object", "--since-as-filter", "--glob"],
    &["--stat", "--dirstat", "--color", "--word-diff", "--find-renames", "--find-copies", "--break-rewrites", "--abbrev", "--decorate", "--pretty", "--branches", "--tags", "--remotes", "--relative", "--color-moved", "--color-words", "--no-walk", "--submodule", "--ignore-submodules", "--notes"],
);
const LS_FILES: rules::Safe = safe("cdmoiskutvfz", "x", &["--cached", "--deleted", "--modified", "--others", "--ignored", "--stage", "--killed", "--unmerged", "--exclude-standard", "--full-name", "--error-unmatch", "--directory", "--no-empty-directory", "--eol", "--deduplicate", "--sparse", "--resolve-undo"], &["--exclude", "--format"], &["--abbrev"]);
const LS_TREE: rules::Safe = safe("rdtlz", "", &["--name-only", "--name-status", "--object-only", "--full-name", "--full-tree", "--long"], &["--format"], &["--abbrev"]);
const MERGE: rules::Safe = safe("qvn", "mF", &["--no-ff", "--ff", "--ff-only", "--squash", "--no-squash", "--commit", "--no-commit", "--abort", "--continue", "--quit", "--no-edit", "--stat", "--no-stat", "--no-log", "--signoff", "--no-signoff", "--allow-unrelated-histories", "--autostash", "--no-autostash", "--no-verify", "--verify", "--quiet", "--verbose", "--progress", "--no-progress", "--rerere-autoupdate", "--no-rerere-autoupdate"], &["--message", "--file", "--into-name"], &["--log"]);
const MERGE_BASE: rules::Safe = safe("a", "", &["--all", "--octopus", "--independent", "--is-ancestor", "--fork-point"], &[], &[]);
const MV: rules::Safe = safe("fknv", "", &["--force", "--dry-run", "--verbose", "--sparse"], &[], &[]);
const REMOTE: rules::Safe = safe("v", "", &["--verbose", "--push", "--all"], &[], &[]);
const RESET: rules::Safe = safe("qN", "", &["--soft", "--mixed", "--hard", "--merge", "--keep", "--quiet", "--no-refresh", "--refresh", "--intent-to-add"], &[], &[]);
const RESTORE: rules::Safe = safe("WSqm", "s", &["--worktree", "--staged", "--quiet", "--ours", "--theirs", "--merge", "--ignore-unmerged", "--overlay", "--no-overlay", "--progress", "--no-progress", "--ignore-skip-worktree-bits"], &["--source", "--conflict"], &[]);
const REV_PARSE: rules::Safe = safe(
    "q",
    "",
    &["--verify", "--quiet", "--symbolic", "--symbolic-full-name", "--show-toplevel", "--show-prefix", "--show-cdup", "--git-dir", "--git-common-dir", "--absolute-git-dir", "--is-inside-work-tree", "--is-inside-git-dir", "--is-bare-repository", "--is-shallow-repository", "--show-superproject-working-tree", "--show-object-format", "--all", "--sq", "--not", "--local-env-vars", "--revs-only", "--no-revs", "--flags", "--no-flags"],
    &["--default", "--path-format", "--git-path"],
    &["--short", "--abbrev-ref", "--branches", "--tags", "--remotes", "--disambiguate"],
);
const REVERT: rules::Safe = safe("ns", "m", &["--continue", "--abort", "--skip", "--quit", "--no-commit", "--no-edit", "--signoff", "--reference", "--rerere-autoupdate", "--no-rerere-autoupdate"], &["--mainline"], &[]);
const RM: rules::Safe = safe("qnf", "", &["--cached", "--force", "--quiet", "--dry-run", "--ignore-unmatch", "--sparse"], &[], &[]);
const SHOW_REF: rules::Safe = safe("qsd", "", &["--head", "--heads", "--branches", "--tags", "--verify", "--quiet", "--dereference", "--exists"], &[], &["--hash", "--abbrev", "--exclude-existing"]);
const STASH: rules::Safe = safe("qkSp", "m", &["--keep-index", "--no-keep-index", "--staged", "--quiet", "--index", "--name-only", "--name-status"], &["--message"], &["--stat"]);
const STATUS: rules::Safe = safe("sbvz", "", &["--short", "--branch", "--long", "--verbose", "--show-stash", "--ahead-behind", "--no-ahead-behind", "--no-renames", "--null", "--no-column"], &[], &["--porcelain", "--ignored", "--untracked-files", "--ignore-submodules", "--find-renames", "--column"]);
const SWITCH: rules::Safe = safe("dqm", "c", &["--detach", "--quiet", "--discard-changes", "--merge", "--no-track", "--progress", "--no-progress", "--guess", "--no-guess"], &["--create", "--orphan", "--conflict"], &[]);
const HEAD_TAIL: rules::Safe = safe("qv0123456789", "nc", &["--quiet", "--silent", "--verbose"], &["--lines", "--bytes"], &[]);
const WC: rules::Safe = safe("lwcmL", "", &["--lines", "--words", "--bytes", "--chars", "--max-line-length"], &[], &[]);
/// `grep` over its input: never `-f`, `-r`, `-R`, `-d` or `-D`, which read files.
const GREP_INPUT: rules::Safe = safe("ivnEFGPcwoqxsHhbzaLl", "eABCm", &["--ignore-case", "--invert-match", "--line-number", "--extended-regexp", "--fixed-strings", "--basic-regexp", "--perl-regexp", "--count", "--word-regexp", "--only-matching", "--quiet", "--silent", "--line-regexp", "--no-messages", "--text"], &["--regexp", "--max-count", "--after-context", "--before-context", "--context"], &["--color", "--colour"]);
const TAG: rules::Safe = safe("lan0123456789", "mF", &["--list", "--annotate", "--no-column", "--ignore-case", "--omit-empty", "--create-reflog"], &["--message", "--file", "--sort", "--points-at", "--format", "--cleanup"], &["--contains", "--no-contains", "--merged", "--no-merged", "--column", "--color"]);

/// Whether a git argument names only what is inside the worktree and
/// outside its fences: no absolute path, no `~`, no `..`, and nothing in
/// `.git`, `.claude`, `.gruntas` or `.codex` (whose files decide what runs
/// next: `git mv x .claude/settings.json` would plant an allow rule). An
/// option's value is judged as a path too (`--file=/etc/passwd`). In a
/// bundle of short options (`-aF/etc/hostname`) any letter may be the one
/// that takes the rest as its value, so every tail of it is judged.
fn inside(arg: &str) -> bool {
    match arg.strip_prefix("--") {
        Some(long) => path_inside(long.split_once('=').map_or("", |(_, v)| v)),
        None if arg.starts_with('-') => arg.char_indices().skip(1).all(|(k, _)| path_inside(&arg[k..])),
        None => path_inside(arg),
    }
}

/// `inside` for a value: a refspec or a revision range names refs, not
/// paths, so its sides are judged one by one.
fn path_inside(value: &str) -> bool {
    // A control character in a name is not one a path is judged by.
    !value.chars().any(char::is_control) && value.split([':', '=']).all(|p| {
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
/// origin <branch>`, or `HEAD:<branch>`. `HEAD` alone is not: the same
/// line could have switched to another branch first. Not `-u`, which
/// writes the branch's upstream into git's config.
fn own_push(rest: &[String], branch: Option<&str>) -> bool {
    let Some(b) = branch else { return false };
    let flag = |a: &str| matches!(a, "--quiet" | "--verbose" | "--porcelain" | "--dry-run" | "--progress" | "--no-progress" | "--atomic") || (a.len() > 1 && a.starts_with('-') && !a.starts_with("--") && a[1..].chars().all(|f| "qvn".contains(f)));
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
        ["go", "test" | "build", args @ ..] => cwd.join("go.mod").is_file() && args.iter().all(|a| !Path::new(a).components().any(|c| c == std::path::Component::ParentDir)) && args.iter().all(|a| a.starts_with("./") || *a == "." || matches!(*a, "-v" | "-race" | "-short") || a.starts_with("-run=") || a.starts_with("-count=")),
        ["make", target @ ("test" | "build" | "check")] => make_target(cwd, target),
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
