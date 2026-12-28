//! Which of a checkout's uncommitted changes are one session's own (OC07).
//! A delegated task starts from a snapshot of the checkout its asker works
//! in, and several sessions often work in one checkout: the snapshot
//! carries what the asking session changed, never what another did.
//!
//! **What a session changed** (`edits`) is read from its own log: every file
//! its edit tools named, its subagents' included. Claude Code's transcript,
//! a Codex rollout (its patches), pi's and gruntas's own log are read alike:
//! the calls of tools that edit, wherever a line holds one.
//!
//! **What its commands changed** no log says. A changed file no session's
//! edit tools named is the asker's when it could be nobody else's: no other
//! session has worked in this checkout since the asker started (`others`),
//! and the file changed since then. So is one of an agent gruntas cannot
//! tell, where no session has worked at all. A deleted file says nothing of
//! when it went, so one no edit tool named is nobody's. What is not the
//! asker's is left out, and the asker told so (`Own::left`): a snapshot
//! short of a file is seen at once, where another session's half-made change
//! is not.
//!
//! **A submodule** at another commit than HEAD's is a change no edit tool
//! names, so it goes by that rule, dated by when it was moved there
//! (`moved_ms`). A session at work in the submodule may have moved it, so it
//! is one of this checkout's (`others`).
//!
//! **A file two sessions changed** cannot be told apart by its content, so
//! the task is refused, naming it. The other may be long over: a session
//! that ended before the asker started (`Session::before`) and left its edit
//! uncommitted is in the file still. An edit is taken for committed once the
//! file has a commit later than it made in this checkout, on any branch
//! (`committed`). One stashed or discarded nothing says, so it refuses the
//! task until the asker commits.
//!
//! **A file the asker edited and committed** is its own no more: what changed
//! it since may be another session's command, so it goes by the rule for a
//! file no edit tool named.
//!
//! What a session's commands did to a file the asker then edited no log
//! says, nor what one with no log to read edited: neither refuses the task.
//!
//! A person at a terminal is no session: their checkout is theirs, and goes
//! whole.

use crate::worktree::frozen::{Change, Frozen};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, Read as _};
use std::path::{Component, Path, PathBuf};

/// A session that works, or worked, in the checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// Its transcript or log; none when it is not known.
    pub log: Option<PathBuf>,
    /// Where it started, which its relative paths are read from.
    pub cwd: Option<PathBuf>,
    /// It was last active before the asker started: only what it left
    /// uncommitted counts.
    pub before: bool,
}

/// Who asks for a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asker {
    /// An agent's session.
    Session(Session),
    /// An agent whose session gruntas cannot tell.
    Unknown,
    /// A person, or a script of theirs.
    Person,
}

/// The asker's own part of the checkout's uncommitted changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Own {
    /// The changed files a snapshot carries, from the repository's top;
    /// none: every one of them.
    pub only: Option<Vec<String>>,
    /// Those left out of it.
    pub left: Vec<String>,
}

impl Own {
    /// What the asker is told of the changes left out; none when none was.
    pub fn note(&self) -> Option<String> {
        const NAMED: usize = 10;
        if self.left.is_empty() {
            return None;
        }
        let more = self.left.len().saturating_sub(NAMED);
        let mut named = self.left.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
        if more > 0 {
            named.push_str(&format!(" and {more} more"));
        }
        Some(format!("The task starts without these uncommitted changes, which are not known to be this session's own: {named}. Commit them if it needs them."))
    }
}

/// What a session changed, as its log says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    /// Each file its edit tools named, and when one last did, in
    /// milliseconds since the Unix epoch.
    pub files: BTreeMap<PathBuf, i64>,
    /// When it started, in milliseconds since the Unix epoch.
    pub started_ms: Option<i64>,
}

/// The tools that edit a file they name, in lower case.
const EDITORS: [&str; 12] = ["edit", "write", "multiedit", "notebookedit", "edit_file", "write_file", "create_file", "str_replace", "search_replace", "str_replace_editor", "apply_patch", "patch"];
/// What a line holds for it to be worth reading as JSON.
const MARKS: [&str; 6] = ["file_path", "filePath", "notebook_path", "\"path\"", "*** Begin Patch", "patch_apply"];
const PATCH: &str = "*** Begin Patch";

/// What the session at `s` changed: nothing where its log is not known or
/// does not open.
pub fn edits(s: &Session) -> Option<Edits> {
    let log = s.log.as_deref()?;
    let mut out = Edits { started_ms: started(log), ..Edits::default() };
    let cwd = s.cwd.clone().unwrap_or_default();
    read_log(log, &cwd, &mut out.files).ok()?;
    // Claude Code keeps each subagent's transcript beside its session's.
    let mut dirs = vec![log.with_extension("")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() && path.extension().is_some_and(|x| x == "jsonl") => {
                    let _ = read_log(&path, &cwd, &mut out.files);
                }
                _ => {}
            }
        }
    }
    Some(out)
}

/// When the session with this log started: its first line's time.
fn started(log: &Path) -> Option<i64> {
    let head = crate::transcript_head::head_bytes(log)?;
    // gruntas's own log says it in milliseconds.
    let own = head.split(|b| *b == b'\n').next().and_then(|l| serde_json::from_slice::<Value>(l).ok()).and_then(|v| v["timeMs"].as_i64());
    own.or_else(|| crate::transcript_head::parse(&head).started.map(|t| t.as_millisecond()))
}

fn read_log(log: &Path, cwd: &Path, out: &mut BTreeMap<PathBuf, i64>) -> std::io::Result<()> {
    let mut cwd = cwd.to_path_buf();
    // A line that says no time is no later than its log's last write.
    let wrote = written_ms(log).unwrap_or(i64::MAX);
    for line in std::io::BufReader::new(std::fs::File::open(log)?).split(b'\n') {
        let line = line?;
        let text = String::from_utf8_lossy(&line);
        if !MARKS.iter().any(|m| text.contains(m)) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        if let Some(c) = v["cwd"].as_str().filter(|c| Path::new(c).is_absolute()) {
            cwd = c.into();
        }
        let mut named = BTreeSet::new();
        walk(&v, &cwd, &mut named);
        let at = v["timeMs"].as_i64().or_else(|| v["timestamp"].as_str()?.parse::<jiff::Timestamp>().ok().map(|t| t.as_millisecond())).unwrap_or(wrote);
        for file in named {
            let last = out.entry(file).or_insert(at);
            *last = at.max(*last);
        }
    }
    Ok(())
}

/// Every file `v`, a line of a log, says an edit tool was called on.
fn walk(v: &Value, cwd: &Path, out: &mut BTreeSet<PathBuf>) {
    match v {
        Value::Object(o) => {
            let name = ["name", "tool", "toolName", "tool_name"].iter().find_map(|k| o.get(*k)?.as_str());
            if name.is_some_and(|n| EDITORS.contains(&n.to_ascii_lowercase().as_str())) {
                ["input", "arguments", "args", "parameters", "tool_input"].iter().filter_map(|k| o.get(*k)).for_each(|a| called(a, cwd, out));
            }
            // Codex says what a patch it applied changed, by path.
            if o.get("type").and_then(Value::as_str).is_some_and(|t| t.starts_with("patch_apply"))
                && let Some(Value::Object(changes)) = o.get("changes")
            {
                out.extend(changes.keys().map(|p| at(cwd, p)));
            }
            o.values().for_each(|v| walk(v, cwd, out));
        }
        Value::Array(a) => a.iter().for_each(|v| walk(v, cwd, out)),
        Value::String(s) if s.contains(PATCH) => patched(s, cwd, out),
        _ => {}
    }
}

/// The file an edit tool's arguments name: an object, or one as text.
fn called(args: &Value, cwd: &Path, out: &mut BTreeSet<PathBuf>) {
    match args {
        Value::Object(o) => out.extend(["file_path", "filePath", "notebook_path", "path"].iter().filter_map(|k| o.get(*k)?.as_str()).map(|p| at(cwd, p))),
        Value::String(s) if !s.contains(PATCH) => {
            if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(s) {
                called(&v, cwd, out);
            }
        }
        _ => {}
    }
}

/// The files a patch in Codex's own format names. It may be JSON within
/// text still, its newlines escaped.
fn patched(text: &str, cwd: &Path, out: &mut BTreeSet<PathBuf>) {
    for line in text.split('\n').flat_map(|l| l.split("\\n")) {
        let named = ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "].iter().find_map(|p| line.trim_start().strip_prefix(p));
        out.extend(named.map(|p| at(cwd, p.trim())));
    }
}

/// `path` as a tool named it from `cwd`, comparable with another: its
/// directory resolved where it exists.
fn at(cwd: &Path, path: &str) -> PathBuf {
    let mut flat = PathBuf::new();
    for c in cwd.join(path.strip_prefix("file://").unwrap_or(path)).components() {
        match c {
            Component::ParentDir => {
                flat.pop();
            }
            Component::CurDir => {}
            c => flat.push(c),
        }
    }
    resolved(flat)
}

/// `p` with its deepest directory that exists resolved.
fn resolved(p: PathBuf) -> PathBuf {
    let Some(dir) = p.ancestors().skip(1).find(|d| d.is_dir()) else { return p };
    match (dir.canonicalize(), p.strip_prefix(dir)) {
        (Ok(real), Ok(rest)) => real.join(rest),
        _ => p,
    }
}

/// When a file was last committed, in milliseconds since the Unix epoch.
struct Committed {
    /// By when the commit was authored: an amend makes one anew, and need not
    /// hold what was uncommitted then.
    authored: i64,
    /// By when it was made, an amend's included: it may hold it.
    made: i64,
}

/// When the file `rel` of the repository whose top is `top` was last
/// committed by a commit made in this checkout, on any branch (its HEAD's
/// reflog, which no other worktree writes): none when it never was. What else
/// moved HEAD, a checkout or a pull, committed nothing that was uncommitted
/// here: a pull puts it back (`--autostash`). A conflict resolved and
/// committed by `git rebase --continue` is one made here, as an amend is:
/// what it was authored says nothing of what was uncommitted.
fn committed(top: &Path, rel: &str) -> Option<Committed> {
    let out = gruntas_api::git::query(top).ok()?.args(["--literal-pathspecs", "log", "-g", "--format=%at %ct %gs", "HEAD", "--", rel]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let times = text.lines().filter_map(|l| {
        let mut l = l.splitn(3, ' ');
        let (authored, made, how) = (l.next()?.parse::<i64>().ok()?, l.next()?.parse::<i64>().ok()?, l.next()?);
        let continued = how.starts_with("rebase") && how.contains("(continue)");
        (continued || how.starts_with("commit")).then_some(Committed { authored: if continued { i64::MIN } else { authored * 1000 }, made: made * 1000 })
    });
    times.reduce(|a, b| Committed { authored: a.authored.max(b.authored), made: a.made.max(b.made) })
}

/// `asker`'s own part of the uncommitted changes `frozen` holds of the
/// checkout `cwd` is in, which `others` have worked in too (see the module's
/// docs). They are read from what a task would carry, not from the checkout
/// again: one undone there since is still in it. `Err` names a file both
/// changed.
pub fn state(cwd: &Path, asker: &Asker, others: &[Session], frozen: &Frozen) -> Result<Own, String> {
    if *asker == Asker::Person {
        return Ok(Own::default());
    }
    let top = crate::trust::root(cwd);
    let changed = frozen.changes(cwd).map_err(|e| format!("the checkout's changes could not be read: {e}"))?;
    // Nothing to tell apart: no session's log is read.
    if changed.is_empty() {
        return Ok(Own::default());
    }
    let mut theirs: BTreeMap<PathBuf, i64> = BTreeMap::new();
    for (file, at) in others.iter().filter_map(edits).flat_map(|e| e.files) {
        let last = theirs.entry(file).or_insert(at);
        *last = at.max(*last);
    }
    // None of them at work since the asker started.
    let alone = others.iter().all(|s| s.before);
    let mine = match asker {
        Asker::Session(s) => edits(s),
        _ => None,
    };
    let (mut only, mut left) = (Vec::new(), Vec::new());
    for change in changed {
        let rel = change.name().into_owned();
        let path = resolved(top.join(&rel));
        let my = mine.as_ref().and_then(|m| m.files.get(&path));
        let committed = std::cell::LazyCell::new(|| committed(&top, &rel));
        let uncommitted = |at: &i64| committed.as_ref().is_none_or(|c| c.authored < *at);
        let their = theirs.get(&path).is_some_and(uncommitted);
        // The asker's own edit committed, what is left is the other's.
        if their && my.is_some_and(uncommitted) {
            return Err(format!("{rel} has uncommitted changes of this session, and may have some of another that edited it in this checkout too: nothing shows that one's were committed, and a task takes only this session's own. Commit yours, or work in a checkout of your own (gruntas worktrees add), then send the task again"));
        }
        let own = !their
            // Its own edit committed, by an amend too, what is left may be
            // another's command's.
            && (my.is_some_and(|at| committed.as_ref().is_none_or(|c| c.made < *at))
                || match &mine {
                    // Nobody else's: no other session has been here since
                    // this one started, and it changed since then.
                    Some(m) => alone && since(&path, &change, m.started_ms),
                    // An agent whose log is not known started no one knows
                    // when, so any session that worked here may have.
                    None => others.is_empty(),
                });
        if own { only.push(rel) } else { left.push(rel) }
    }
    Ok(Own { only: (!left.is_empty()).then_some(only), left })
}

/// Whether what is at `path`, changed as `change` says, is there and changed
/// at `started_ms` or later. One deleted says nothing of when: another
/// session may have, before.
fn since(path: &Path, change: &Change, started_ms: Option<i64>) -> bool {
    let at = if change.is_submodule() { moved_ms(path, &change.object) } else { written_ms(path) };
    started_ms.zip(at).is_some_and(|(started, at)| at >= started)
}

/// When the submodule at `path` last came to be at `commit`, in milliseconds
/// since the Unix epoch, by its HEAD's reflog: its directory's own time says
/// nothing of a file changed deeper in it. None when nothing says.
fn moved_ms(path: &Path, commit: &str) -> Option<i64> {
    // One not checked out has no repository: git would read the outer one's.
    path.join(".git").symlink_metadata().ok()?;
    let out = gruntas_api::git::query(path).ok()?.args(["log", "-g", "--date=unix", "--format=%H %gd", "HEAD"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Newest first; a checkout of the commit it is at already moves nothing.
    let there = text.lines().filter_map(|l| l.split_once(' ')).skip_while(|(at, _)| *at != commit).take_while(|(at, _)| *at == commit).last()?;
    there.1.split_once("@{")?.1.strip_suffix('}')?.parse::<i64>().ok().map(|s| s * 1000)
}

/// When the file at `path` was last written, in milliseconds since the Unix
/// epoch.
fn written_ms(path: &Path) -> Option<i64> {
    let at = path.symlink_metadata().and_then(|m| m.modified()).ok()?;
    at.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// The sessions other than `me` (every id the asking session goes by) that
/// have worked in the checkout `cwd` is in, or in a submodule of it,
/// `Session::before` those last active before `since_ms`: those registered
/// with the daemon whose directory is `daemon` now, those its status
/// remembers, and those in gruntas's own logs under `sessions`. One the asker
/// continues, from another account or harness, is no other.
#[cfg(unix)]
pub fn others(daemon: Option<&Path>, sessions: Option<&Path>, cwd: &Path, me: &[String], since_ms: Option<i64>) -> Vec<Session> {
    let top = crate::trust::root(cwd);
    let submodules = std::cell::LazyCell::new(|| crate::worktree::submodules_of(&top));
    let here = |dir: &str| {
        let root = crate::trust::root(Path::new(dir));
        root == top || root.strip_prefix(&top).is_ok_and(|r| submodules.iter().any(|s| r.starts_with(s)))
    };
    let before = |at_ms: Option<i64>| at_ms.zip(since_ms).is_some_and(|(at, since)| at < since);
    let tasks = daemon.map(crate::daemon::tasks::Tasks::read).unwrap_or_default();
    let mut me = me.to_vec();
    let mut n = 0;
    while n < me.len() {
        let from = tasks.get(&me[n]).and_then(|t| t.metadata.gruntas.continued_from.as_ref()).map(|f| f.value.clone());
        me.extend(from.filter(|f| !me.contains(f)));
        n += 1;
    }
    let mut out: Vec<Session> = Vec::new();
    let mut add = |s: Session| {
        if !me.contains(&s.id) && !out.iter().any(|o| o.id == s.id) {
            out.push(s);
        }
    };
    if let Some(dir) = daemon {
        for r in crate::daemon::registry::Registry::read(dir).sessions() {
            if r.cwd.as_deref().is_some_and(here) {
                add(Session { id: r.session_id.clone(), log: r.transcript_path.clone().map(Into::into), cwd: r.cwd.clone().map(Into::into), before: false });
            }
        }
    }
    for t in tasks.tasks() {
        let g = &t.metadata.gruntas;
        let last = g.last_activity.as_ref().and_then(|l| l.value.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond());
        if let Some(w) = g.worktree.as_ref().filter(|w| here(&w.value)) {
            // One that ended is no longer registered, and its log says still
            // what it left here.
            let (log, cwd) = tasks.log_of(&t.id).unzip();
            add(Session { id: t.id.clone(), log: log.map(Into::into), cwd: cwd.or(Some(&w.value)).map(Into::into), before: before(last) });
        }
    }
    for e in sessions.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let log = e.path().join(crate::log::EVENTS_FILE);
        let Some(wrote) = written_ms(&log) else { continue };
        let Some(cwd) = started_in(&log).filter(|c| here(c)) else { continue };
        // One that ran on a backend is that backend's session too, which
        // registers by its own id: the asker's own is not another.
        if vendors(&log).iter().any(|v| me.contains(v)) {
            continue;
        }
        add(Session { id: e.file_name().to_string_lossy().into_owned(), log: Some(log), cwd: Some(cwd.into()), before: before(Some(wrote)) });
    }
    out
}

/// The directory a gruntas log's session started in.
fn started_in(log: &Path) -> Option<String> {
    let mut line = Vec::new();
    std::io::BufReader::new(std::fs::File::open(log).ok()?).take(crate::transcript_head::HEAD_BYTES).read_until(b'\n', &mut line).ok()?;
    let first: Value = serde_json::from_slice(&line).ok()?;
    (first["type"] == "session.started").then(|| first["cwd"].as_str().map(str::to_string))?
}

/// The backends' own ids of a gruntas session, from its log.
pub fn vendors(log: &Path) -> Vec<String> {
    let Ok(f) = std::fs::File::open(log) else { return Vec::new() };
    std::io::BufReader::new(f).lines().map_while(Result::ok).filter(|l| l.contains("\"backend.session\"")).filter_map(|l| serde_json::from_str::<Value>(&l).ok()?["vendorSessionId"].as_str().map(str::to_string)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `super::state` of the checkout as it is now.
    fn state(cwd: &Path, asker: &Asker, others: &[Session]) -> Result<Own, String> {
        super::state(cwd, asker, others, &crate::worktree::frozen::freeze(cwd).unwrap().unwrap())
    }

    fn repo(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-own-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app/src")).unwrap();
        let top = d.canonicalize().unwrap().join("app");
        git(&top, &["init", "--quiet"]);
        for f in ["src/a.rs", "src/b.rs", "src/c.rs", "old.txt"] {
            std::fs::write(top.join(f), "base\n").unwrap();
        }
        git(&top, &["add", "."]);
        git(&top, &["commit", "--quiet", "-m", "base"]);
        top
    }

    fn git(top: &Path, args: &[&str]) {
        assert!(std::process::Command::new("git").current_dir(top).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap().status.success(), "git {args:?}");
    }

    /// The file at `path` last written an hour ago.
    fn an_hour_old(path: &Path) {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(then).unwrap();
    }

    /// A Claude Code session of `top` that started at `at` and edited `files`.
    fn claude(top: &Path, id: &str, at: &str, files: &[&str]) -> Session {
        let log = top.parent().unwrap().join(format!("{id}.jsonl"));
        let mut text = serde_json::json!({"type": "user", "sessionId": id, "cwd": top, "timestamp": at, "message": {"role": "user", "content": "go"}}).to_string();
        for f in files {
            text.push_str(&format!("\n{}", serde_json::json!({"type": "assistant", "cwd": top, "message": {"content": [{"type": "tool_use", "name": "Edit", "input": {"file_path": top.join(f), "old_string": "a", "new_string": "b"}}]}})));
        }
        std::fs::write(&log, text).unwrap();
        Session { id: id.into(), log: Some(log), cwd: Some(top.into()), before: false }
    }

    const LONG_AGO: &str = "2020-01-01T00:00:00Z";

    /// OC07: with another session at work in the checkout, a task's snapshot
    /// carries the files the asking session edited and none of the other's,
    /// nor one neither is known to have changed, and says which it left.
    #[test]
    fn oc07_a_snapshot_never_carries_another_sessions_changes() {
        let top = repo("two");
        let (mine, theirs) = (claude(&top, "mine", LONG_AGO, &["src/a.rs", "new.rs"]), claude(&top, "theirs", LONG_AGO, &["src/b.rs", "their-new.rs"]));
        for f in ["src/a.rs", "new.rs", "src/b.rs", "their-new.rs", "by-a-command.txt"] {
            std::fs::write(top.join(f), "changed\n").unwrap();
        }
        let own = state(&top.join("src"), &Asker::Session(mine.clone()), std::slice::from_ref(&theirs)).unwrap();
        assert_eq!(own.only, Some(vec!["new.rs".to_string(), "src/a.rs".into()]));
        assert_eq!(own.left, ["by-a-command.txt", "src/b.rs", "their-new.rs"]);
        let note = own.note().unwrap();
        assert!(note.contains("by-a-command.txt, src/b.rs, their-new.rs"), "{note}");
        // The other's snapshot, the other way round.
        let own = state(&top, &Asker::Session(theirs.clone()), std::slice::from_ref(&mine)).unwrap();
        assert_eq!(own.only, Some(vec!["src/b.rs".to_string(), "their-new.rs".into()]));
        // An agent gruntas cannot name takes nothing where another worked,
        // with a log or without: what no log names may be a command of that
        // one's. Alone, it takes it all.
        for there in [vec![mine.clone(), theirs], vec![Session { id: "no log".into(), ..Session::default() }]] {
            let own = state(&top, &Asker::Unknown, &there).unwrap();
            assert_eq!((own.only.as_deref(), own.left.len()), (Some(&[][..]), 5));
            assert!(own.note().unwrap().contains("by-a-command.txt"));
        }
        assert_eq!(state(&top, &Asker::Unknown, &[]).unwrap(), Own::default());
        // A person's checkout is theirs.
        assert_eq!(state(&top, &Asker::Person, &[mine]).unwrap(), Own::default());
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a file two sessions changed refuses the task, naming it.
    #[test]
    fn oc07_a_file_two_sessions_changed_refuses_the_task() {
        let top = repo("both");
        let (mine, theirs) = (claude(&top, "mine", LONG_AGO, &["src/a.rs"]), claude(&top, "theirs", LONG_AGO, &["src/a.rs"]));
        std::fs::write(top.join("src/a.rs"), "changed\n").unwrap();
        let why = state(&top, &Asker::Session(mine), &[theirs]).unwrap_err();
        assert!(why.starts_with("src/a.rs has uncommitted changes of this session, and may have some of another"), "{why}");
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a session that ended before the asker started and left its edit
    /// uncommitted is in the file the asker then edited: refused. A file it
    /// edited and a command of the asker's then changed is left out. Once
    /// committed, what it did is no one's.
    #[test]
    fn oc07_an_earlier_sessions_uncommitted_edit_never_travels() {
        let top = repo("earlier");
        for f in ["src/a.rs", "src/b.rs"] {
            std::fs::write(top.join(f), "changed\n").unwrap();
        }
        let ended = |files: &[&str]| Session { before: true, ..claude(&top, "ended", LONG_AGO, files) };
        let mine = || Asker::Session(claude(&top, "mine", "2020-01-02T00:00:00Z", &["src/a.rs"]));
        let why = state(&top, &mine(), &[ended(&["src/a.rs"])]).unwrap_err();
        assert!(why.starts_with("src/a.rs has uncommitted changes of this session, and may have some of another"), "{why}");
        let own = state(&top, &mine(), &[ended(&["src/b.rs"])]).unwrap();
        assert_eq!((own.only, own.left), (Some(vec!["src/a.rs".to_string()]), vec!["src/b.rs".to_string()]));
        assert_eq!(state(&top, &mine(), &[ended(&["src/c.rs"])]).unwrap(), Own::default(), "it left nothing here");
        // Edited, then committed: what is uncommitted now came after.
        let ended = ended(&["src/a.rs", "src/b.rs"]);
        an_hour_old(ended.log.as_ref().unwrap());
        git(&top, &["commit", "--quiet", "-am", "the ended session's"]);
        std::fs::write(top.join("src/a.rs"), "changed again\n").unwrap();
        assert_eq!(state(&top, &mine(), &[ended]).unwrap(), Own::default());
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: another session's edit committed since refuses nothing, whether
    /// that session is over or open, and the commit on this branch or made
    /// here on another. One it stashed, or committed in another worktree, is
    /// not known to be gone: refused, saying no more than that it may be there.
    #[test]
    fn oc07_an_edit_committed_since_refuses_nothing() {
        let top = repo("since");
        let mine = || Asker::Session(claude(&top, "mine", LONG_AGO, &["src/a.rs", "src/b.rs"]));
        let theirs = |file: &str, before: bool| {
            let s = Session { before, ..claude(&top, "theirs", LONG_AGO, &[file]) };
            an_hour_old(s.log.as_ref().unwrap());
            s
        };
        let write = |file: &str, text: &str| std::fs::write(top.join(file), text).unwrap();
        // The base commit is older than any edit here.
        git(&top, &["commit", "--quiet", "--amend", "--no-edit", "--date", "2020-01-01T00:00:00Z"]);
        git(&top, &["reflog", "expire", "--expire=all", "--all"]);
        let main = || git(&top, &["checkout", "--quiet", "-"]);

        // Stashed: nothing says so.
        write("src/a.rs", "theirs\n");
        git(&top, &["stash", "--quiet"]);
        write("src/a.rs", "mine\n");
        for before in [true, false] {
            let why = state(&top, &mine(), &[theirs("src/a.rs", before)]).unwrap_err();
            assert!(why.contains("may have some of another"), "{why}");
        }
        git(&top, &["checkout", "--quiet", "src/a.rs"]);
        // Committed by another worktree, on a branch of its own.
        let other = top.parent().unwrap().join("other");
        git(&top, &["worktree", "add", "--quiet", "-b", "elsewhere", other.to_str().unwrap()]);
        std::fs::write(other.join("src/a.rs"), "elsewhere\n").unwrap();
        git(&other, &["commit", "--quiet", "-am", "elsewhere"]);
        write("src/a.rs", "mine\n");
        assert!(state(&top, &mine(), &[theirs("src/a.rs", true)]).is_err(), "that commit says nothing of this checkout");
        git(&top, &["checkout", "--quiet", "src/a.rs"]);
        // Committed here, on another branch.
        git(&top, &["checkout", "--quiet", "-b", "theirs"]);
        write("src/a.rs", "theirs\n");
        git(&top, &["commit", "--quiet", "-am", "theirs"]);
        main();
        write("src/a.rs", "mine\n");
        for before in [true, false] {
            assert_eq!(state(&top, &mine(), &[theirs("src/a.rs", before)]).unwrap(), Own::default(), "before: {before}");
        }
        // Committed here, on this one, by a session still open.
        write("src/b.rs", "theirs\n");
        git(&top, &["commit", "--quiet", "-m", "theirs", "src/b.rs"]);
        write("src/b.rs", "mine\n");
        assert_eq!(state(&top, &mine(), &[theirs("src/b.rs", false)]).unwrap(), Own::default());
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a commit only made anew since another session's edit, its
    /// message amended, does not hold that edit: still refused, on this
    /// branch and by an amend made here on another.
    #[test]
    fn oc07_an_amend_since_commits_no_ones_edit() {
        let top = repo("amend");
        let mine = || Asker::Session(claude(&top, "mine", LONG_AGO, &["src/a.rs"]));
        let theirs = || {
            let s = claude(&top, "theirs", LONG_AGO, &["src/a.rs"]);
            an_hour_old(s.log.as_ref().unwrap());
            s
        };
        git(&top, &["commit", "--quiet", "--amend", "--no-edit", "--date", "2020-01-01T00:00:00Z"]);
        git(&top, &["reflog", "expire", "--expire=all", "--all"]);
        std::fs::write(top.join("src/a.rs"), "theirs and mine\n").unwrap();
        let refused = || state(&top, &mine(), &[theirs()]).unwrap_err().contains("may have some of another");
        assert!(refused());
        git(&top, &["checkout", "--quiet", "-b", "amended"]);
        git(&top, &["commit", "--quiet", "--amend", "-m", "said better"]);
        assert!(refused(), "amended on this branch");
        git(&top, &["checkout", "--quiet", "-"]);
        assert!(refused(), "amended on another");
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: the asker's own edit committed, as a refusal tells it to, what
    /// is uncommitted is the other's: left out, and the task goes.
    #[test]
    fn oc07_once_the_asker_commits_the_others_edit_is_left_out() {
        let top = repo("mine-committed");
        std::fs::write(top.join("src/a.rs"), "mine\n").unwrap();
        let mine = claude(&top, "mine", LONG_AGO, &["src/a.rs"]);
        an_hour_old(mine.log.as_ref().unwrap());
        git(&top, &["commit", "--quiet", "-am", "mine"]);
        std::fs::write(top.join("src/a.rs"), "theirs\n").unwrap();
        // Edited after that commit, whose time is to the second.
        let theirs = claude(&top, "theirs", LONG_AGO, &["src/a.rs"]);
        std::fs::File::options().write(true).open(theirs.log.as_ref().unwrap()).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
        let own = state(&top, &Asker::Session(mine), &[theirs]).unwrap();
        assert_eq!((own.only, own.left), (Some(Vec::new()), vec!["src/a.rs".to_string()]));
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: the asker's own edit committed, by a commit or an amend, what
    /// changed the file since may be a command of another session at work
    /// here, whose log names no file: left out, and said. Alone here, it is
    /// the asker's own command's.
    #[test]
    fn oc07_once_the_asker_commits_another_sessions_commands_change_is_left_out() {
        let top = repo("mine-then-sed");
        let theirs = claude(&top, "theirs", LONG_AGO, &[]);
        for commit in [&["commit", "--quiet", "-am", "mine", "--date", "2020-01-01T00:00:00Z"][..], &["commit", "--quiet", "-a", "--amend", "--no-edit"], &["commit", "--quiet", "-am", "mine"]] {
            std::fs::write(top.join("src/a.rs"), format!("mine {commit:?}\n")).unwrap();
            let mine = claude(&top, "mine", LONG_AGO, &["src/a.rs"]);
            an_hour_old(mine.log.as_ref().unwrap());
            let mine = Asker::Session(mine);
            // Not committed, it is the asker's own. (Commits before this
            // edit, which the hour taken off it would put after, forgotten.)
            git(&top, &["reflog", "expire", "--expire=all", "--all"]);
            assert_eq!(state(&top, &mine, std::slice::from_ref(&theirs)).unwrap(), Own::default(), "{commit:?}");
            git(&top, commit);
            std::fs::write(top.join("src/a.rs"), "a command of theirs\n").unwrap();
            let own = state(&top, &mine, std::slice::from_ref(&theirs)).unwrap();
            assert_eq!((&own.only, &own.left), (&Some(Vec::new()), &vec!["src/a.rs".to_string()]), "{commit:?}");
            assert!(own.note().unwrap().contains("src/a.rs"));
            assert_eq!(state(&top, &mine, &[]).unwrap(), Own::default(), "alone: {commit:?}");
        }
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a conflict the asker resolved and committed with `git rebase
    /// --continue` is its own no more: what a command of another session at
    /// work here changes in that file since is left out, and said. An edit of
    /// another's to that file is not known to be in that commit: refused.
    #[test]
    fn oc07_a_resolved_conflict_committed_by_a_rebase_is_committed() {
        let top = repo("rebased");
        let run = |args: &[&str]| std::process::Command::new("git").current_dir(&top).env("GIT_EDITOR", "true").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap().status.success();
        git(&top, &["checkout", "--quiet", "-b", "mine"]);
        for text in ["one\n", "two\n"] {
            std::fs::write(top.join("src/a.rs"), text).unwrap();
            git(&top, &["commit", "--quiet", "-am", text.trim()]);
            git(&top, &["checkout", "--quiet", "-"]);
        }
        git(&top, &["branch", "onto", "@{-1}"]);
        // Only what the rebase does is in the reflog.
        git(&top, &["reflog", "expire", "--expire=all", "--all"]);
        assert!(!run(&["rebase", "onto"]), "it conflicts");
        std::fs::write(top.join("src/a.rs"), "one and two\n").unwrap();
        let mine = claude(&top, "mine", LONG_AGO, &["src/a.rs"]);
        an_hour_old(mine.log.as_ref().unwrap());
        let mine = Asker::Session(mine);
        git(&top, &["add", "src/a.rs"]);
        assert!(run(&["rebase", "--continue"]));
        std::fs::write(top.join("src/a.rs"), "a command of theirs\n").unwrap();
        let own = state(&top, &mine, &[claude(&top, "theirs", LONG_AGO, &[])]).unwrap();
        assert_eq!((own.only, own.left), (Some(Vec::new()), vec!["src/a.rs".to_string()]));
        let theirs = claude(&top, "theirs", LONG_AGO, &["src/a.rs"]);
        an_hour_old(theirs.log.as_ref().unwrap());
        assert!(state(&top, &mine, &[theirs]).unwrap_err().contains("may have some of another"));
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a pull that puts another session's uncommitted edit back
    /// (`--autostash`) commits it no more than before, though it brought a
    /// later commit to the same file: still refused.
    #[test]
    fn oc07_a_pulled_commit_commits_no_ones_edit() {
        let top = repo("pulled");
        let lines = |first: &str, last: &str| format!("{first}\n{}{last}\n", "same\n".repeat(20));
        std::fs::write(top.join("src/a.rs"), lines("base", "base")).unwrap();
        git(&top, &["commit", "--quiet", "-am", "long", "--date", "2020-01-01T00:00:00Z"]);
        git(&top, &["reflog", "expire", "--expire=all", "--all"]);
        let from = top.parent().unwrap().join("from");
        git(&top, &["clone", "--quiet", ".", from.to_str().unwrap()]);
        std::fs::write(from.join("src/a.rs"), lines("base", "pulled")).unwrap();
        git(&from, &["commit", "--quiet", "-am", "pulled"]);
        std::fs::write(top.join("src/a.rs"), lines("theirs and mine", "base")).unwrap();
        let (mine, theirs) = (claude(&top, "mine", LONG_AGO, &["src/a.rs"]), claude(&top, "theirs", LONG_AGO, &["src/a.rs"]));
        for s in [&mine, &theirs] {
            an_hour_old(s.log.as_ref().unwrap());
        }
        git(&top, &["pull", "--quiet", "--rebase", "--autostash", from.to_str().unwrap(), "HEAD"]);
        assert_eq!(std::fs::read_to_string(top.join("src/a.rs")).unwrap(), lines("theirs and mine", "pulled"));
        assert!(state(&top, &Asker::Session(mine), &[theirs]).unwrap_err().contains("may have some of another"));
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: the sessions that worked here and ended before the asker
    /// started are found, in the daemon's status and in gruntas's own logs,
    /// each with its log; the one the asker continues is no other.
    #[cfg(unix)]
    #[test]
    fn oc07_an_ended_session_is_found_with_its_log() {
        use crate::daemon::tasks::{Git, Tasks};
        use crate::protocol::Activity;
        let top = repo("ended");
        let dir = top.parent().unwrap().join("daemon");
        let sessions = top.parent().unwrap().join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(sessions.join("own")).unwrap();
        let mut tasks = Tasks::default();
        for id in ["ended", "carried-on"] {
            let log = claude(&top, id, LONG_AGO, &["src/a.rs"]).log.unwrap();
            let r = serde_json::from_value(serde_json::json!({"sessionId": id, "harness": "claude", "cwd": top, "transcriptPath": log})).unwrap();
            tasks.apply(&Activity::Register(r), LONG_AGO);
            tasks.set_git(id, Some(Git { branch: None, head: None, worktree: top.display().to_string(), dirty: true }));
        }
        tasks.apply(&Activity::Continued { from: "carried-on".into(), to: "mine".into() }, LONG_AGO);
        tasks.apply(&Activity::Register(serde_json::from_value(serde_json::json!({"sessionId": "mine", "harness": "claude", "cwd": top})).unwrap()), LONG_AGO);
        for id in ["ended", "carried-on"] {
            tasks.apply(&Activity::Deregister { session_id: id.into() }, LONG_AGO);
        }
        tasks.save(&dir).unwrap();
        let log = sessions.join("own").join(crate::log::EVENTS_FILE);
        std::fs::write(&log, format!("{}\n", serde_json::json!({"type": "session.started", "cwd": top, "timeMs": 1}))).unwrap();
        an_hour_old(&log);
        let found = |since: i64| others(Some(&dir), Some(&sessions), &top, &["mine".into()], Some(since));
        let there = found(jiff::Timestamp::now().as_millisecond());
        assert_eq!(there.iter().map(|s| (s.id.as_str(), s.before, s.log.is_some())).collect::<Vec<_>>(), [("ended", true, true), ("own", true, true)]);
        std::fs::write(top.join("src/a.rs"), "changed\n").unwrap();
        assert!(state(&top, &Asker::Session(claude(&top, "mine", "2020-01-02T00:00:00Z", &["src/a.rs"])), &there).is_err());
        assert!(found(1).iter().all(|s| !s.before), "at work since it started");
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: alone in the checkout, what its commands changed since it
    /// started is a session's own; what was changed before it started, by
    /// whoever, is not, nor a file deleted, which nothing dates.
    #[test]
    fn oc07_alone_a_sessions_commands_changes_are_its_own() {
        let top = repo("alone");
        std::fs::write(top.join("old.txt"), "someone's, from before\n").unwrap();
        an_hour_old(&top.join("old.txt"));
        std::fs::write(top.join("by-a-command.txt"), "x\n").unwrap();
        std::fs::remove_file(top.join("src/c.rs")).unwrap();
        let start = jiff::Timestamp::now().checked_sub(jiff::SignedDuration::from_secs(600)).unwrap().to_string();
        let own = state(&top, &Asker::Session(claude(&top, "mine", &start, &[])), &[]).unwrap();
        assert_eq!((own.only, own.left), (Some(vec!["by-a-command.txt".to_string()]), vec!["old.txt".to_string(), "src/c.rs".into()]));
        // Nothing left out: the whole state, as before.
        git(&top, &["checkout", "--quiet", "old.txt", "src/c.rs"]);
        assert_eq!(state(&top, &Asker::Session(claude(&top, "mine", &start, &[])), &[]).unwrap(), Own::default());
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// `repo` with the submodule `lib`, whose source has a later commit in
    /// which only a file deep in it differs.
    fn with_submodule(name: &str) -> (PathBuf, String) {
        let top = repo(name);
        let from = top.parent().unwrap().join("lib-from");
        std::fs::create_dir_all(from.join("deep")).unwrap();
        git(&from, &["init", "--quiet"]);
        for text in ["one\n", "two\n"] {
            std::fs::write(from.join("deep/l.txt"), text).unwrap();
            git(&from, &["add", "."]);
            git(&from, &["commit", "--quiet", "-m", text.trim()]);
        }
        git(&top, &["-c", "protocol.file.allow=always", "submodule", "add", "--quiet", from.to_str().unwrap(), "lib"]);
        let head = std::process::Command::new("git").current_dir(&from).args(["rev-parse", "HEAD"]).output().unwrap();
        git(&top.join("lib"), &["checkout", "--quiet", "HEAD~1"]);
        git(&top, &["add", "."]);
        git(&top, &["commit", "--quiet", "-m", "lib"]);
        (top, String::from_utf8(head.stdout).unwrap().trim().to_string())
    }

    /// OC07: a submodule another session's command moved is left out, and
    /// said, though nothing else is; alone in the checkout, one moved since
    /// the session started is its own, whatever its directory's time says,
    /// and one moved before is not. A new file inside one moves nothing.
    #[test]
    fn oc07_a_submodule_another_session_moved_is_left_out() {
        let (top, newer) = with_submodule("submodule");
        std::fs::write(top.join("src/a.rs"), "mine\n").unwrap();
        std::fs::write(top.join("lib/new.txt"), "x\n").unwrap();
        let theirs = claude(&top, "theirs", LONG_AGO, &[]);
        let start = |ago: i64| jiff::Timestamp::now().checked_sub(jiff::SignedDuration::from_secs(ago)).unwrap().to_string();
        let mine = |start: &str| Asker::Session(claude(&top, "mine", start, &["src/a.rs"]));
        assert_eq!(state(&top, &mine(LONG_AGO), std::slice::from_ref(&theirs)).unwrap(), Own::default(), "nobody moved it");
        git(&top.join("lib"), &["checkout", "--quiet", &newer]);
        let own = state(&top, &mine(LONG_AGO), std::slice::from_ref(&theirs)).unwrap();
        assert_eq!((&own.only, &own.left), (&Some(vec!["src/a.rs".to_string()]), &vec!["lib".to_string()]));
        assert!(own.note().unwrap().contains(": lib."));
        // Its directory last changed before the session started, as when only
        // a file deeper in it did.
        std::fs::File::open(top.join("lib")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
        assert_eq!(state(&top, &mine(&start(600)), &[]).unwrap(), Own::default(), "alone, its own command's");
        // Moved an hour ago, by whoever; checked out again since, it is no
        // more moved than it was.
        git(&top.join("lib"), &["reflog", "expire", "--expire=all", "--all"]);
        for (commit, ago) in [("HEAD~1", 7200), (newer.as_str(), 3600), (newer.as_str(), 0)] {
            assert!(std::process::Command::new("git").current_dir(top.join("lib")).args(["-c", "user.name=t", "-c", "user.email=t@t", "checkout", "--quiet", commit]).env("GIT_COMMITTER_DATE", start(ago)).status().unwrap().success());
        }
        std::fs::File::open(top.join("lib")).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
        assert_eq!(state(&top, &mine(&start(600)), &[]).unwrap().left, ["lib"], "moved before it started");
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: a session at work inside a submodule may have moved it, so it
    /// works in the checkout too; one in a worktree kept under the checkout
    /// does not.
    #[cfg(unix)]
    #[test]
    fn oc07_a_session_in_a_submodule_works_in_the_checkout() {
        let (top, _) = with_submodule("in-submodule");
        let sessions = top.parent().unwrap().join("sessions");
        git(&top, &["worktree", "add", "--quiet", "-b", "elsewhere", ".claude/worktrees/w"]);
        for (id, cwd) in [("in-lib", "lib/deep"), ("in-worktree", ".claude/worktrees/w/src")] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            std::fs::write(sessions.join(id).join(crate::log::EVENTS_FILE), format!("{}\n", serde_json::json!({"type": "session.started", "cwd": top.join(cwd), "timeMs": 1}))).unwrap();
        }
        let there = others(None, Some(&sessions), &top, &["mine".into()], Some(1));
        assert_eq!(there.iter().map(|s| (s.id.as_str(), s.before)).collect::<Vec<_>>(), [("in-lib", false)]);
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: another session's change undone in the checkout once it was
    /// taken is in what was taken still: left out, and said.
    #[test]
    fn oc07_a_change_undone_while_the_snapshot_is_made_is_left_out() {
        let top = repo("undone");
        for f in ["src/a.rs", "src/b.rs"] {
            std::fs::write(top.join(f), "changed\n").unwrap();
        }
        let mut frozen = crate::worktree::frozen::freeze(&top).unwrap().unwrap();
        git(&top, &["checkout", "--quiet", "src/b.rs"]);
        let own = super::state(&top, &Asker::Session(claude(&top, "mine", LONG_AGO, &["src/a.rs"])), &[claude(&top, "theirs", LONG_AGO, &["src/b.rs"])], &frozen).unwrap();
        assert_eq!((own.only.as_deref(), own.left), (Some(&["src/a.rs".to_string()][..]), vec!["src/b.rs".to_string()]));
        frozen.keep(&top, &own.only.unwrap()).unwrap();
        assert_eq!(frozen.changes(&top).unwrap().iter().map(|c| c.name().into_owned()).collect::<Vec<_>>(), ["src/a.rs"]);
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: what a session edited is read from each harness's own log, and
    /// from its subagents'.
    #[test]
    fn oc07_edits_are_read_from_each_harness_log() {
        let d = std::env::temp_dir().join(format!("gruntas-own-logs-{}", std::process::id()));
        std::fs::create_dir_all(d.join("s/subagents")).unwrap();
        let d = d.canonicalize().unwrap();
        let read = |name: &str, lines: &[Value]| {
            let log = d.join(name);
            std::fs::write(&log, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            let files = edits(&Session { id: "s".into(), log: Some(log), cwd: Some(d.clone()), before: false }).unwrap().files;
            files.into_keys().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect::<Vec<_>>()
        };
        let sub = serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Write", "input": {"file_path": d.join("sub.rs")}}]}});
        std::fs::write(d.join("s/subagents/agent-1.jsonl"), sub.to_string()).unwrap();
        let bash = serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": "Read", "input": {"file_path": d.join("only-read.rs")}}]}});
        assert_eq!(read("s.jsonl", &[bash]), ["sub.rs"], "a read is no edit, a subagent's edit is the session's");
        let codex = [
            serde_json::json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "apply_patch", "input": "*** Begin Patch\n*** Update File: x.rs\n@@\n*** Add File: y/z.rs\n+a\n*** End Patch"}}),
            serde_json::json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"apply_patch\",\"*** Begin Patch\\n*** Delete File: gone.rs\\n*** End Patch\"]}"}}),
            serde_json::json!({"type": "event_msg", "payload": {"type": "patch_apply_end", "changes": {d.join("w.rs").display().to_string(): {"add": {}}}}}),
        ];
        assert_eq!(read("codex.jsonl", &codex), ["gone.rs", "w.rs", "x.rs", "y/z.rs"]);
        let gruntas = serde_json::json!({"type": "item.completed", "item": {"kind": "toolCall", "callId": "c", "name": "edit", "input": {"path": "./k/../k.rs"}}});
        assert_eq!(read("events.jsonl", &[gruntas]), ["k.rs"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
