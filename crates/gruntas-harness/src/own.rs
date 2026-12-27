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
//! and the file changed since then. Otherwise it is left out, and the asker
//! told so (`Own::left`): a snapshot short of a file is seen at once, where
//! another session's half-made change is not.
//!
//! **A file two sessions changed** cannot be told apart by its content, so
//! the task is refused, naming it.
//!
//! A person at a terminal is no session: their checkout is theirs, and goes
//! whole.

use serde_json::Value;
use std::collections::BTreeSet;
use std::io::BufRead as _;
use std::path::{Component, Path, PathBuf};

/// A session that works, or worked, in the checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// Its transcript or log; none when it is not known.
    pub log: Option<PathBuf>,
    /// Where it started, which its relative paths are read from.
    pub cwd: Option<PathBuf>,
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
    pub files: BTreeSet<PathBuf>,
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

fn read_log(log: &Path, cwd: &Path, out: &mut BTreeSet<PathBuf>) -> std::io::Result<()> {
    let mut cwd = cwd.to_path_buf();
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
        walk(&v, &cwd, out);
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

/// The files changed and not committed in the repository whose top is
/// `top`, from it: modified, new and deleted.
fn changed(top: &Path) -> Result<Vec<String>, String> {
    let out = gruntas_api::git::query(top).and_then(|mut c| c.args(["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"]).output()).map_err(|e| format!("git status: {e}"))?;
    if !out.status.success() {
        return Err(format!("git status: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout.split(|b| *b == 0).filter(|e| e.len() > 3).map(|e| String::from_utf8_lossy(&e[3..]).into_owned()).collect())
}

/// `asker`'s own part of the uncommitted changes in the checkout `cwd` is
/// in, which `others` have worked in too (see the module's docs). `Err`
/// names a file both changed.
pub fn state(cwd: &Path, asker: &Asker, others: &[Session]) -> Result<Own, String> {
    if *asker == Asker::Person {
        return Ok(Own::default());
    }
    let top = crate::trust::root(cwd);
    if top.join(".git").symlink_metadata().is_err() {
        return Ok(Own::default());
    }
    let theirs: BTreeSet<PathBuf> = others.iter().filter_map(edits).flat_map(|e| e.files).collect();
    let mine = match asker {
        Asker::Session(s) => edits(s),
        _ => None,
    };
    let (mut only, mut left) = (Vec::new(), Vec::new());
    for rel in changed(&top)? {
        let path = resolved(top.join(&rel));
        let (my, their) = (mine.as_ref().is_some_and(|m| m.files.contains(&path)), theirs.contains(&path));
        if my && their {
            return Err(format!("{rel} has uncommitted changes of this session and of another that works in this checkout, and a task takes only this session's own. Commit yours, or work in a checkout of your own (gruntas worktrees add), then send the task again"));
        }
        let own = my
            || (!their
                && match (&mine, asker) {
                    // Nobody else's: no other session has been here since
                    // this one started, and it changed since then.
                    (Some(m), _) => others.is_empty() && since(&path, m.started_ms),
                    (None, Asker::Session(_)) => others.is_empty(),
                    // What no session is known to have changed: with no
                    // session to ask for it, the person's.
                    (None, _) => true,
                });
        if own { only.push(rel) } else { left.push(rel) }
    }
    Ok(Own { only: (!left.is_empty()).then_some(only), left })
}

/// Whether the file at `path` changed at `started_ms` or later. A deleted
/// one says nothing of when, and is taken as changed since.
fn since(path: &Path, started_ms: Option<i64>) -> bool {
    let Some(started) = started_ms else { return false };
    let Ok(m) = path.symlink_metadata() else { return true };
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_millis() as i64 >= started)
}

/// The sessions other than `me` (every id the asking session goes by) that
/// have worked in the checkout `cwd` is in since `since_ms`: those
/// registered with the daemon whose directory is `daemon` now, those its
/// status remembers, and those in gruntas's own logs under `sessions`.
#[cfg(unix)]
pub fn others(daemon: Option<&Path>, sessions: Option<&Path>, cwd: &Path, me: &[String], since_ms: Option<i64>) -> Vec<Session> {
    let top = crate::trust::root(cwd);
    let here = |dir: &str| crate::trust::root(Path::new(dir)) == top;
    let recent = |at_ms: Option<i64>| at_ms.zip(since_ms).is_none_or(|(at, since)| at >= since);
    let mut out: Vec<Session> = Vec::new();
    let mut add = |s: Session| {
        if !me.contains(&s.id) && !out.iter().any(|o| o.id == s.id) {
            out.push(s);
        }
    };
    if let Some(dir) = daemon {
        for r in crate::daemon::registry::Registry::read(dir).sessions() {
            if r.cwd.as_deref().is_some_and(here) {
                add(Session { id: r.session_id.clone(), log: r.transcript_path.clone().map(Into::into), cwd: r.cwd.clone().map(Into::into) });
            }
        }
        for t in crate::daemon::tasks::Tasks::read(dir).tasks() {
            let g = &t.metadata.gruntas;
            let last = g.last_activity.as_ref().and_then(|l| l.value.parse::<jiff::Timestamp>().ok()).map(|t| t.as_millisecond());
            if g.worktree.as_ref().is_some_and(|w| here(&w.value)) && recent(last) {
                add(Session { id: t.id.clone(), ..Session::default() });
            }
        }
    }
    for e in sessions.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let log = e.path().join(crate::log::EVENTS_FILE);
        let wrote = log.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
        if wrote.is_none() || !recent(wrote) {
            continue;
        }
        let Some(cwd) = started_in(&log).filter(|c| here(c)) else { continue };
        // One that ran on a backend is that backend's session too, which
        // registers by its own id: the asker's own is not another.
        if vendors(&log).iter().any(|v| me.contains(v)) {
            continue;
        }
        add(Session { id: e.file_name().to_string_lossy().into_owned(), log: Some(log), cwd: Some(cwd.into()) });
    }
    out
}

/// The directory a gruntas log's session started in.
fn started_in(log: &Path) -> Option<String> {
    let head = crate::transcript_head::head_bytes(log)?;
    let first: Value = serde_json::from_slice(head.split(|b| *b == b'\n').next()?).ok()?;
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

    fn repo(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-own-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("app/src")).unwrap();
        let top = d.canonicalize().unwrap().join("app");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&top).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap().status.success(), "git {args:?}");
        git(&["init", "--quiet"]);
        for f in ["src/a.rs", "src/b.rs", "src/c.rs", "old.txt"] {
            std::fs::write(top.join(f), "base\n").unwrap();
        }
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "base"]);
        top
    }

    /// A Claude Code session of `top` that started at `at` and edited `files`.
    fn claude(top: &Path, id: &str, at: &str, files: &[&str]) -> Session {
        let log = top.parent().unwrap().join(format!("{id}.jsonl"));
        let mut text = serde_json::json!({"type": "user", "sessionId": id, "cwd": top, "timestamp": at, "message": {"role": "user", "content": "go"}}).to_string();
        for f in files {
            text.push_str(&format!("\n{}", serde_json::json!({"type": "assistant", "cwd": top, "message": {"content": [{"type": "tool_use", "name": "Edit", "input": {"file_path": top.join(f), "old_string": "a", "new_string": "b"}}]}})));
        }
        std::fs::write(&log, text).unwrap();
        Session { id: id.into(), log: Some(log), cwd: Some(top.into()) }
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
        assert_eq!(own.only, Some(vec!["src/a.rs".to_string(), "new.rs".into()]));
        assert_eq!(own.left, ["src/b.rs", "by-a-command.txt", "their-new.rs"]);
        let note = own.note().unwrap();
        assert!(note.contains("src/b.rs, by-a-command.txt, their-new.rs"), "{note}");
        // The other's snapshot, the other way round.
        let own = state(&top, &Asker::Session(theirs.clone()), std::slice::from_ref(&mine)).unwrap();
        assert_eq!(own.only, Some(vec!["src/b.rs".to_string(), "their-new.rs".into()]));
        // An agent gruntas cannot name still never takes a known session's.
        let own = state(&top, &Asker::Unknown, &[mine.clone(), theirs]).unwrap();
        assert_eq!(own.only, Some(vec!["by-a-command.txt".to_string()]));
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
        assert!(why.starts_with("src/a.rs has uncommitted changes of this session and of another"), "{why}");
        let _ = std::fs::remove_dir_all(top.parent().unwrap());
    }

    /// OC07: alone in the checkout, what its commands changed since it
    /// started is a session's own; what was changed before it started, by
    /// whoever, is not.
    #[test]
    fn oc07_alone_a_sessions_commands_changes_are_its_own() {
        let top = repo("alone");
        std::fs::write(top.join("old.txt"), "someone's, from before\n").unwrap();
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(top.join("old.txt")).unwrap().set_modified(before).unwrap();
        std::fs::write(top.join("by-a-command.txt"), "x\n").unwrap();
        std::fs::remove_file(top.join("src/c.rs")).unwrap();
        let start = jiff::Timestamp::now().checked_sub(jiff::SignedDuration::from_secs(600)).unwrap().to_string();
        let own = state(&top, &Asker::Session(claude(&top, "mine", &start, &[])), &[]).unwrap();
        assert_eq!((own.only, own.left), (Some(vec!["src/c.rs".to_string(), "by-a-command.txt".into()]), vec!["old.txt".to_string()]));
        // Nothing left out: the whole state, as before.
        std::process::Command::new("git").current_dir(&top).args(["checkout", "--quiet", "old.txt"]).output().unwrap();
        assert_eq!(state(&top, &Asker::Session(claude(&top, "mine", &start, &[])), &[]).unwrap(), Own::default());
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
            let files = edits(&Session { id: "s".into(), log: Some(log), cwd: Some(d.clone()) }).unwrap().files;
            files.into_iter().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect::<Vec<_>>()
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
