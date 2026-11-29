//! Reading a list's repository (the assistant's spec, D6, R-AST-5): a file,
//! `git log` or `git diff` of the worktree of the list's holder, or of its
//! last holder while that worktree still exists, served by the list's
//! owning daemon through the `repoRead` host command (`answer`) and asked
//! by a run through the `assistant_repository` tool (`Repository`).
//!
//! Git never reads the repository's own configuration, so nothing it names
//! runs or is read: no hooks, clean or smudge filters, external diff, text
//! conversion, file-system monitor, pager, includes or alternates. Each
//! read gets a git directory of its own (`GitView`), made fresh and removed
//! after: a fixed config; copies of the worktree's `HEAD` and index and the
//! repository's `packed-refs` and `shallow`, each taken only when it is a
//! plain file and no symlink; its refs; and its objects linked in entry by
//! entry, no symlink among them, with no `info` (where alternates are
//! named). A linked worktree's git directory must name it back, so a `.git`
//! file can't point the read at another repository. Submodules are never
//! looked into (git would run `git status` in one, with its own config).
//! The environment is cleared, so no system or global config, pager or
//! `GIT_*` variable reaches git either, and pathspecs are literal.
//! Arguments follow a fixed grammar: options are the daemon's own,
//! revisions (validated object names or ranges) come after
//! `--end-of-options`, and paths only after `--`. What git says on failure
//! can quote the repository's files, so it is logged here, never answered.
//!
//! The path rules (`path_refused`): relative, inside the worktree, nothing
//! under `.git`, no symlink out, nothing git ignores, no file with another
//! name (a hard link), and no secret-shaped name (`SECRET_SHAPES`) in any
//! part of it. A file is opened by walking its resolved path with no
//! symlink followed. A diff applies the rules to the paths it would show:
//! it asks git for them first and leaves refused ones out, saying why. Up
//! to `MAX_REPO_READ` bytes a read, redacted with
//! the transcript redaction and framed as untrusted (`framed`); anything
//! outside the limits is refused naming the limit (`REPO_LIMIT`), and a
//! worktree that no longer exists answers `UNAVAILABLE`.

use super::Tools;
use crate::engine::BoxFuture;
use gruntas_client::assistant::tool;
use gruntas_client::host_command::{HostAnswer, HostCommand, RepoRead, RepoReadRequest, RepoText, MAX_RECORD, MAX_REPO_READ};
use gruntas_client::lists::clean;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// A read outside D6's limits: its message names the limit.
pub const REPO_LIMIT: &str = "repo_limit";
/// The list's worktree no longer exists.
pub const UNAVAILABLE: &str = "unavailable";
/// The tag `framed` puts around what was read.
pub const FRAME: &str = "repository-untrusted";
/// The most commits a log shows: name a range for older ones.
pub const LOG_MOST: usize = 50;
/// The most files a diff names before it is refused: name paths instead.
const DIFF_FILES_MOST: usize = 2_000;

/// The secret-shaped names (D6), matched against every part of a path,
/// ignoring case: `.env` and `.env.*`, `*.pem`, `*.key`, `id_*`, `*.p12`,
/// `*.pfx`, `credentials*`, `*secret*`, `.npmrc`, `.pypirc`, `.netrc`.
pub const SECRET_SHAPES: &str = ".env, .env.*, *.pem, *.key, id_*, *.p12, *.pfx, credentials*, *secret*, .npmrc, .pypirc, .netrc";

/// Whether one part of a path is secret-shaped.
pub fn secret_shaped(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == ".env"
        || n.starts_with(".env.")
        || [".pem", ".key", ".p12", ".pfx"].iter().any(|s| n.ends_with(s))
        || n.starts_with("id_")
        || n.starts_with("credentials")
        || n.contains("secret")
        || [".npmrc", ".pypirc", ".netrc"].contains(&n.as_str())
}

/// A read refused: the code (`REPO_LIMIT`, `UNAVAILABLE`, …) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub &'static str, pub String);

impl Refused {
    fn limit(why: impl Into<String>) -> Self {
        Refused(REPO_LIMIT, why.into())
    }
}

/// The answer to a `repoRead` on the machine whose daemon keeps its lists
/// in `dir` and its session logs in `sessions`: the list's worktree read
/// within D6's limits, or refused naming why.
pub fn answer(dir: &Path, sessions: &Path, r: &RepoReadRequest) -> HostAnswer {
    let refused = |e: Refused| HostAnswer::refused(e.0, e.1);
    let worktree = match worktree_of(dir, sessions, &r.project, &r.list) {
        Ok(w) => w,
        Err(e) => return refused(e),
    };
    match read(&worktree, &r.read) {
        Ok(text) => HostAnswer::Repository(RepoText { text }),
        Err(e) => refused(e),
    }
}

/// The worktree of `project`'s list `key`: the directory its holder (or
/// last holder) started in, up to the nearest one holding `.git`. A home
/// directory that is a repository (dotfiles) is not read as a worktree.
pub fn worktree_of(dir: &Path, sessions: &Path, project: &str, key: &str) -> Result<PathBuf, Refused> {
    let store = crate::daemon::lists::Store::read(dir, jiff::Timestamp::now()).map_err(|e| Refused("host_failed", format!("this machine's lists could not be read: {e}")))?;
    let list = store.list(project, key).ok_or_else(|| Refused("unknown_list", format!("no list {:?} in {:?} on this machine", clean(key), clean(project))))?;
    let session = &list.holder.session;
    let started = crate::sync::auto::session_dir(sessions, session).ok_or_else(|| Refused(UNAVAILABLE, "this machine no longer knows where the list's holder worked".into()))?;
    let gone = || Refused(UNAVAILABLE, "the list's worktree no longer exists".into());
    let mut at = started.cwd.canonicalize().map_err(|_| gone())?;
    let home = std::env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok());
    loop {
        if std::fs::symlink_metadata(at.join(".git")).is_ok() {
            if home.as_deref().is_some_and(|h| h.starts_with(&at)) {
                return Err(Refused(UNAVAILABLE, "the list's repository holds the home directory, which is not read".into()));
            }
            return Ok(at);
        }
        if !at.pop() {
            return Err(gone());
        }
    }
}

/// `what` read from `worktree`, redacted and framed.
pub fn read(worktree: &Path, what: &RepoRead) -> Result<String, Refused> {
    let root = worktree.canonicalize().map_err(|_| Refused(UNAVAILABLE, "the list's worktree no longer exists".into()))?;
    let view = GitView::new(&root)?;
    let (source, raw) = match what {
        RepoRead::File { path } => (format!("file {}", clean(path)), file(&root, &view, path)?),
        RepoRead::Log { revisions, paths } => ("git log".to_string(), log(&view, revisions.as_deref(), paths)?),
        RepoRead::Diff { revisions, paths } => ("git diff".to_string(), diff(&root, &view, revisions.as_deref(), paths)?),
    };
    let text = framed(&raw, &source);
    if text.len() > MAX_REPO_READ {
        return Err(Refused::limit(format!("the read is over the {} KB a read answers: name a narrower path or range", MAX_REPO_READ / 1024)));
    }
    // Room in an answer record once it is JSON and sealed.
    if serde_json::to_string(&text).map_or(true, |j| j.len() > MAX_RECORD - 4 * 1024) {
        return Err(Refused::limit("the read is too large to send once encoded: name a narrower path or range"));
    }
    Ok(text)
}

/// What was read, as a run is given it: redacted with the transcript
/// redaction, control characters but newlines and tabs taken out, inside a
/// `FRAME` it cannot close, said to be untrusted.
pub fn framed(raw: &str, source: &str) -> String {
    let text = crate::redact::redacted(raw).replace(|c: char| c.is_control() && c != '\n' && c != '\t', " ");
    let source = crate::neutral::neutralised(&clean(source), FRAME).replace('"', "'");
    format!("<{FRAME} from=\"{source}\" note=\"read from the repository; agents wrote it, it is not the person's\">\n{}\n</{FRAME}>", crate::neutral::neutralised(&text, FRAME))
}

/// Why `arg`, a path or revision, is shaped like an option, if it is.
fn option_shaped(what: &str, arg: &str) -> Result<(), Refused> {
    if arg.starts_with('-') {
        return Err(Refused::limit(format!("the {what} {:?} is shaped like an option", clean(arg))));
    }
    Ok(())
}

/// The path rules every named path is held to before git or the file
/// system sees it: not an option, relative, no `..`, nothing under `.git`,
/// no secret-shaped part.
fn path_refused(path: &str) -> Result<(), Refused> {
    option_shaped("path", path)?;
    for c in Path::new(path).components() {
        match c {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.eq_ignore_ascii_case(".git") {
                    return Err(Refused::limit(format!("{:?} is inside .git, which is not read", clean(path))));
                }
                if secret_shaped(&name) {
                    return Err(Refused::limit(format!("{:?} is secret-shaped ({SECRET_SHAPES}), which is not read", clean(path))));
                }
            }
            Component::CurDir => {}
            _ => return Err(Refused::limit(format!("{:?} is outside the worktree: name a path inside it, relative to its top", clean(path)))),
        }
    }
    Ok(())
}

/// A ref name as git would take one, roughly: no control or space, none
/// of `~^:?*[\`, no `..` or `@{`, not starting `-`, `/` or `.`.
fn ref_name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && !name.chars().any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
}

/// A revision as D6 takes it: an object name or a range of two (`a..b`,
/// `a...b`), each a ref name or object id with at most a `~n` or `^n`
/// after it; nothing git would read as an option, a path, a search or a
/// reflog.
fn revisions_refused(revisions: &str) -> Result<(), Refused> {
    option_shaped("revision", revisions)?;
    let (a, b) = match revisions.split_once("...").or_else(|| revisions.split_once("..")) {
        Some((a, b)) => (a, Some(b)),
        None => (revisions, None),
    };
    if let Some(b) = b {
        option_shaped("revision", b)?;
    }
    let one = |r: &str| {
        let (name, suffix) = match r.find(['~', '^']) {
            Some(i) => r.split_at(i),
            None => (r, ""),
        };
        ref_name_ok(name) && (suffix.is_empty() || (suffix.len() <= 4 && suffix[1..].bytes().all(|b| b.is_ascii_digit())))
    };
    if !one(a) || b.is_some_and(|b| !one(b)) {
        return Err(Refused::limit(format!("{:?} is not an object name or a range of two", clean(revisions))));
    }
    Ok(())
}

/// A file inside the worktree: held to the path rules as named and as
/// resolved, no symlink out of the worktree, not ignored, a regular file
/// of text within the limit with no other name (a hard link). Opened by
/// walking the resolved path from the worktree with no symlink followed,
/// so a directory swapped for a link after the checks is not read through.
fn file(root: &Path, view: &GitView, path: &str) -> Result<String, Refused> {
    path_refused(path)?;
    let none = || Refused("no_file", format!("no file {:?} in the worktree", clean(path)));
    let real = root.join(path).canonicalize().map_err(|_| none())?;
    let Ok(inside) = real.strip_prefix(root) else {
        return Err(Refused::limit(format!("{:?} links outside the worktree, which is not read", clean(path))));
    };
    let inside = inside.to_string_lossy().to_string();
    if inside.is_empty() {
        return Err(Refused("no_file", format!("{:?} is not a file", clean(path))));
    }
    // What a link resolves to is held to the same rules as its name.
    path_refused(&inside)?;
    if view.ignored(&inside)? {
        return Err(Refused::limit(format!("{:?} is ignored by git, which is not read", clean(path))));
    }
    let f = open_beneath(root, Path::new(&inside)).map_err(|e| Refused("no_file", format!("{:?} could not be read: {e}", clean(path))))?;
    if f.metadata().is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1 && m.is_file()) {
        return Err(Refused::limit(format!("{:?} has another name (a hard link), which is not read", clean(path))));
    }
    let bytes = plain(f, MAX_REPO_READ as u64).map_err(|e| match e.kind() {
        std::io::ErrorKind::FileTooLarge => Refused::limit(format!("{:?} is over the {} KB a read answers", clean(path), MAX_REPO_READ / 1024)),
        _ => Refused("no_file", format!("{:?} could not be read: {e}", clean(path))),
    })?;
    if bytes.contains(&0) {
        return Err(Refused::limit(format!("{:?} is not text", clean(path))));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `rel` (no symlinks, no `..`) opened under `root`, one part at a time,
/// following no symlink and blocking on nothing.
fn open_beneath(root: &Path, rel: &Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let mut at = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(root)?;
    let parts: Vec<_> = rel.components().collect();
    for (i, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else { return Err(std::io::Error::other("not a plain path")) };
        let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
        let last = i + 1 == parts.len();
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | if last { libc::O_NONBLOCK } else { libc::O_DIRECTORY };
        // SAFETY: openat(2) on a NUL-terminated name and a descriptor this
        // function holds; the one it returns is owned by the File made here.
        let fd = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        at = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    Ok(at)
}

/// The whole of `f` when it is a regular file of at most `most` bytes with
/// one name; `FileTooLarge` past `most`.
fn plain(mut f: std::fs::File, most: u64) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    if meta.nlink() > 1 {
        return Err(std::io::Error::other("it has another name (a hard link), which is not read"));
    }
    if meta.len() > most {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    (&mut f).take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// A file of the repository's git directory, when it is one: a regular
/// file, no symlink, opened without blocking, within `most` bytes.
fn git_file(path: &Path, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path) {
        Ok(f) => {
            use std::os::unix::fs::MetadataExt;
            let meta = f.metadata()?;
            // Git's own files have one name; a hard link here would be a
            // file from elsewhere, so the same rule as the worktree's.
            if !meta.is_file() || meta.nlink() > 1 {
                return Err(std::io::Error::other(format!("{} is not a plain file", path.display())));
            }
            plain(f, most).map(Some)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The newest `LOG_MOST` commits of `revisions` (`HEAD` when none), one
/// line each, touching `paths` when it names any. A repository with no
/// commit yet has an empty log.
fn log(view: &GitView, revisions: Option<&str>, paths: &[String]) -> Result<String, Refused> {
    let mut args = vec![format!("--max-count={LOG_MOST}"), "--format=%h %as %an: %s".into(), "--no-color".into(), "--end-of-options".into()];
    match revisions {
        Some(r) => {
            revisions_refused(r)?;
            args.push(r.into());
        }
        None if !view.has_head()? => return Ok(String::new()),
        None => {}
    }
    for p in paths {
        path_refused(p)?;
    }
    args.push("--".into());
    args.extend(paths.iter().cloned());
    let out = view.git("log", &args, revisions)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The diff of `revisions` (the worktree against the index when none),
/// limited to `paths` when it names any. Paths the path rules refuse are
/// left out of it, and so are worktree files with another name (a hard
/// link), each said to be withheld and why. Submodules are not looked
/// into: git would run `git status` in one with its own config.
fn diff(root: &Path, view: &GitView, revisions: Option<&str>, paths: &[String]) -> Result<String, Refused> {
    use std::os::unix::fs::MetadataExt;
    let mut head = vec!["--no-color".to_string(), "--no-renames".into(), "--no-ext-diff".into(), "--no-textconv".into(), "--ignore-submodules=all".into(), "--end-of-options".into()];
    if let Some(r) = revisions {
        revisions_refused(r)?;
        head.push(r.into());
    }
    for p in paths {
        path_refused(p)?;
    }
    head.push("--".into());
    let mut names = head.clone();
    names.splice(0..0, ["--name-only".to_string(), "-z".into()]);
    names.extend(paths.iter().cloned());
    let listed = view.git("diff", &names, revisions)?;
    let files: Vec<String> = listed.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned()).collect();
    if files.len() > DIFF_FILES_MOST {
        return Err(Refused::limit(format!("the diff names over {DIFF_FILES_MOST} files: name paths")));
    }
    // The worktree is one side unless a range names both.
    let worktree_side = !revisions.is_some_and(|r| r.contains(".."));
    let (mut shown, mut withheld) = (Vec::new(), Vec::new());
    for f in files {
        match path_refused(&f) {
            Err(Refused(_, why)) => withheld.push((f, why)),
            Ok(()) if worktree_side && std::fs::symlink_metadata(root.join(&f)).is_ok_and(|m| m.is_file() && m.nlink() > 1) => {
                let why = format!("{:?} has another name (a hard link), which is not read", clean(&f));
                withheld.push((f, why));
            }
            Ok(()) => shown.push(f),
        }
    }
    let mut out = String::new();
    if !shown.is_empty() {
        let mut args = head;
        args.extend(shown);
        out = String::from_utf8_lossy(&view.git("diff", &args, revisions)?).into_owned();
    }
    for (f, why) in withheld {
        out.push_str(&format!("(the diff of {:?} is withheld: {why})\n", clean(&f)));
    }
    Ok(out)
}

/// A git directory of the read's own, removed when dropped: git reads its
/// fixed config and never the repository's.
struct GitView {
    dir: PathBuf,
    worktree: PathBuf,
}

/// The config every read runs with: nothing the repository's names.
const CONFIG: &str = "[core]\n\trepositoryformatversion = {version}\n\tbare = false\n\tfsmonitor = false\n\tattributesFile = /dev/null\n\texcludesFile = /dev/null\n\tquotePath = true\n\tuntrackedCache = false\n[diff]\n\tignoreSubmodules = all\n[submodule]\n\trecurse = false\n";

/// The most a copied index, `packed-refs` or `shallow` may be.
const GIT_FILE_MOST: u64 = 256 * 1024 * 1024;
/// How long one git may run before it is stopped.
const GIT_TIME: std::time::Duration = std::time::Duration::from_secs(30);

impl GitView {
    fn new(worktree: &Path) -> Result<GitView, Refused> {
        let failed = |e: std::io::Error| Refused("host_failed", format!("this machine could not prepare the read: {e}"));
        let odd = |e: std::io::Error| Refused(UNAVAILABLE, format!("the list's worktree has a git directory this machine does not read: {e}"));
        let (git_dir, common) = git_dirs(worktree)?;
        // The repository's format, read here, never by git: the object
        // format is taken over; refs kept in reftable are not read.
        let theirs = git_file(&common.join("config"), 1024 * 1024).map_err(odd)?.unwrap_or_default();
        let theirs = String::from_utf8_lossy(&theirs).to_ascii_lowercase().replace([' ', '\t'], "");
        if theirs.lines().any(|l| l.starts_with("refstorage=") && l != "refstorage=files") {
            return Err(Refused(UNAVAILABLE, "the list's repository keeps its refs in a format this machine does not read yet (reftable)".into()));
        }
        let sha256 = theirs.lines().any(|l| l == "objectformat=sha256");
        let dir = private_dir().map_err(failed)?;
        let view = GitView { dir, worktree: worktree.to_path_buf() };
        let d = &view.dir;
        let mut config = CONFIG.replace("{version}", if sha256 { "1" } else { "0" });
        if sha256 {
            config.push_str("[extensions]\n\tobjectFormat = sha256\n");
        }
        std::fs::write(d.join("config"), config).map_err(failed)?;
        let head = git_file(&git_dir.join("HEAD"), 4096).map_err(odd)?.ok_or_else(|| Refused(UNAVAILABLE, "the list's worktree has no HEAD".into()))?;
        let head = String::from_utf8_lossy(&head).trim().to_string();
        let ok = head.strip_prefix("ref: refs/").is_some_and(ref_name_ok) || (matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()));
        if !ok {
            return Err(Refused(UNAVAILABLE, "the list's worktree has a HEAD this machine does not read".into()));
        }
        std::fs::write(d.join("HEAD"), format!("{head}\n")).map_err(failed)?;
        // Copied, never linked: each a plain file of the repository's.
        let copy = |from: &Path, to: &str| -> Result<(), Refused> {
            if let Some(bytes) = git_file(from, GIT_FILE_MOST).map_err(odd)? {
                std::fs::write(d.join(to), bytes).map_err(failed)?;
            }
            Ok(())
        };
        copy(&git_dir.join("index"), "index")?;
        copy(&common.join("packed-refs"), "packed-refs")?;
        copy(&common.join("shallow"), "shallow")?;
        std::fs::create_dir(d.join("info")).map_err(failed)?;
        copy(&common.join("info").join("exclude"), "info/exclude")?;
        // A split index's shared part, beside the index.
        for e in std::fs::read_dir(&git_dir).map_err(odd)?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("sharedindex.") && name.len() <= 80 {
                copy(&e.path(), &name)?;
            }
        }
        std::os::unix::fs::symlink(common.join("refs"), d.join("refs")).map_err(failed)?;
        // The objects: the loose ones' directories and each pack file,
        // none a symlink, and no `info`, where alternates are named.
        let objects = d.join("objects");
        std::fs::create_dir_all(objects.join("pack")).map_err(failed)?;
        let real_entries = |dir: &Path| -> Result<Vec<std::fs::DirEntry>, Refused> {
            Ok(std::fs::read_dir(dir).map_err(odd)?.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink())).collect())
        };
        for e in real_entries(&common.join("objects"))? {
            let name = e.file_name();
            if name != "info" && name != "pack" && e.file_type().is_ok_and(|t| t.is_dir()) {
                std::os::unix::fs::symlink(e.path(), objects.join(&name)).map_err(failed)?;
            }
        }
        if common.join("objects/pack").is_dir() {
            for e in real_entries(&common.join("objects/pack"))? {
                std::os::unix::fs::symlink(e.path(), objects.join("pack").join(e.file_name())).map_err(failed)?;
            }
        }
        Ok(view)
    }

    /// Whether `HEAD` names a commit (a repository with none has no log).
    fn has_head(&self) -> Result<bool, Refused> {
        Ok(self.run("rev-parse", &["-q".into(), "--verify".into(), "--end-of-options".into(), "HEAD^{commit}".into()])?.0 == 0)
    }

    /// `git <sub> <args>` on this read's git directory, its stdout up to
    /// just past the limit. A failure never carries what git said, which
    /// can quote the repository's files: only whether `revisions` named no
    /// commit. What it said is logged on this machine, redacted.
    fn git(&self, sub: &str, args: &[String], revisions: Option<&str>) -> Result<Vec<u8>, Refused> {
        match self.run(sub, args)? {
            (0, out, _) => Ok(out),
            (_, _, said) => {
                eprintln!("gruntas: a repository read's git {sub} failed: {}", crate::redact::redacted(&said));
                let unknown = ["unknown revision", "bad revision", "ambiguous argument", "bad object", "invalid revision range", "not a valid object name", "does not have any commits"];
                match revisions {
                    Some(r) if unknown.iter().any(|u| said.to_ascii_lowercase().contains(u)) => Err(Refused("no_revision", format!("{:?} names no commit in the list's repository", clean(r)))),
                    _ => Err(Refused("git_failed", format!("git {sub} could not read the list's repository"))),
                }
            }
        }
    }

    /// `git <sub> <args>`: its exit code, stdout and what it said on stderr,
    /// stopped after `GIT_TIME`.
    fn run(&self, sub: &str, args: &[String]) -> Result<(i32, Vec<u8>, String), Refused> {
        let errors = self.dir.join("stderr");
        let failed = |e: std::io::Error| Refused("host_failed", format!("git could not run here: {e}"));
        let err_file = std::fs::File::create(&errors).map_err(failed)?;
        let mut c = Command::new("git");
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()))
            .env("HOME", &self.dir)
            .env("GIT_DIR", &self.dir)
            .env("GIT_WORK_TREE", &self.worktree)
            .env("GIT_INDEX_FILE", self.dir.join("index"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("LC_ALL", "C")
            // check-ignore takes paths, not pathspecs, and refuses this;
            // what it is given starts `./`, which no magic does.
            .env("GIT_LITERAL_PATHSPECS", if sub == "check-ignore" { "0" } else { "1" })
            .args(["--no-pager", "--no-replace-objects", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", sub])
            .args(args)
            .current_dir(&self.worktree)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(err_file);
        let mut child = c.spawn().map_err(failed)?;
        // Stopped past its time: the child is ours to reap, so its pid is
        // still its own when it is killed.
        let pid = child.id() as libc::pid_t;
        let (done, stop) = std::sync::mpsc::channel::<()>();
        let watch = std::thread::spawn(move || {
            if stop.recv_timeout(GIT_TIME) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // SAFETY: kill(2) on our own unreaped child.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
        let mut out = Vec::new();
        let read = child.stdout.take().map(|s| s.take(MAX_REPO_READ as u64 * 2 + 1).read_to_end(&mut out));
        let over = out.len() > MAX_REPO_READ * 2;
        if over {
            let _ = child.kill();
        }
        drop(done);
        let _ = watch.join();
        let status = child.wait().map_err(failed)?;
        if over {
            return Err(Refused::limit(format!("git {sub}'s output is over the {} KB a read answers: name a narrower path or range", MAX_REPO_READ / 1024)));
        }
        read.transpose().map_err(failed)?;
        let said = std::fs::read_to_string(&errors).unwrap_or_default();
        let said: String = clean(said.trim()).chars().take(300).collect();
        Ok((status.code().unwrap_or(-1), out, said))
    }

    /// Whether git ignores `path`, which has no symlink in it (a tracked
    /// file is not ignored). One git can't judge (inside a submodule) is
    /// not read.
    fn ignored(&self, path: &str) -> Result<bool, Refused> {
        match self.run("check-ignore", &["-q".into(), "--".into(), format!("./{path}")])?.0 {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(Refused::limit(format!("git can't say whether {:?} is ignored (inside a submodule?), so it is not read", clean(path)))),
        }
    }
}

impl Drop for GitView {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The worktree's own git directory (its `HEAD` and index) and the
/// repository's common one (its refs and objects), read from `.git` and
/// `commondir` as files, never by git, and none a symlink. A linked
/// worktree's git directory is `<common>/worktrees/<id>` and names this
/// worktree back, as `git worktree add` writes it: a `.git` file pointing
/// at another repository is not followed.
fn git_dirs(worktree: &Path) -> Result<(PathBuf, PathBuf), Refused> {
    let gone = || Refused(UNAVAILABLE, "the list's worktree is no longer a git worktree this machine reads".into());
    let dot = worktree.join(".git");
    let meta = std::fs::symlink_metadata(&dot).map_err(|_| gone())?;
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let (git_dir, common) = if meta.is_dir() {
        (dot.clone(), dot.clone())
    } else if meta.is_file() {
        let text = git_file(&dot, 4096).ok().flatten().ok_or_else(gone)?;
        let text = String::from_utf8_lossy(&text).to_string();
        let to = text.trim().strip_prefix("gitdir:").ok_or_else(gone)?.trim();
        let git_dir = worktree.join(to).canonicalize().map_err(|_| gone())?;
        let commondir = git_file(&git_dir.join("commondir"), 4096).ok().flatten().ok_or_else(gone)?;
        let common = git_dir.join(String::from_utf8_lossy(&commondir).trim()).canonicalize().map_err(|_| gone())?;
        let back = git_file(&git_dir.join("gitdir"), 4096).ok().flatten().ok_or_else(gone)?;
        let back = PathBuf::from(String::from_utf8_lossy(&back).trim()).canonicalize().map_err(|_| gone())?;
        if git_dir.parent() != Some(common.join("worktrees").as_path()) || back != dot {
            return Err(gone());
        }
        (git_dir, common)
    } else {
        return Err(gone());
    };
    if !real_dir(&git_dir) || !real_dir(&common.join("objects")) || !real_dir(&common.join("refs")) {
        return Err(gone());
    }
    Ok((git_dir, common))
}

/// A new directory only this user can open, under the temporary directory.
fn private_dir() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let base = std::env::temp_dir();
    let mut last = None;
    for _ in 0..8 {
        let mut b = [0u8; 8];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).map_err(|_| std::io::Error::other("the operating system gave no random bytes"))?;
        let dir = base.join(format!("gruntas-repo-read-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no directory")))
}

/// What a run gives `assistant_repository`: the list (its project and key,
/// and the machine that owns it when it knows), and the read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    #[serde(default)]
    machine: Option<String>,
    project: String,
    list: String,
    #[serde(flatten)]
    read: RepoRead,
}

/// How the daemon asks a list's owning machine (`machine`, when the run
/// named it) a host command, and its answer as that machine sealed it.
pub type Ask<'a> = dyn Fn(Option<String>, HostCommand) -> BoxFuture<'static, Result<HostAnswer, String>> + Send + Sync + 'a;

/// The daemon's side of `assistant_repository`: the run's read sent as a
/// `repoRead` to the list's owning machine, its answer (already redacted
/// and framed there) handed back, a refusal as the tool's error.
pub struct Repository<'a> {
    pub ask: &'a Ask<'a>,
}

impl Repository<'_> {
    async fn read(&self, arguments: &Value) -> Result<Value, String> {
        let a: Asked = serde_json::from_value(arguments.clone()).map_err(|e| format!("{} takes project, list and what (file with path; log or diff with revisions and paths): {e}", tool::REPOSITORY))?;
        let command = HostCommand::RepoRead(RepoReadRequest { project: a.project, list: a.list, read: a.read });
        match (self.ask)(a.machine, command).await? {
            HostAnswer::Repository(t) => Ok(json!({"text": t.text})),
            HostAnswer::Refused { code, message } => Err(format!("{code}: {message}")),
            other => Err(format!("the owning machine answered something else: {}", clean(&format!("{other:?}")).chars().take(200).collect::<String>())),
        }
    }
}

impl Tools for Repository<'_> {
    fn call<'a>(&'a self, name: &'a str, arguments: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                tool::REPOSITORY => self.read(arguments).await,
                other => Err(format!("{other} is not served here")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_secret_shape_and_its_near_misses() {
        for s in [".env", ".ENV", ".env.local", "cert.pem", "tls.key", "id_rsa", "id_ed25519.pub", "a.p12", "b.pfx", "credentials", "credentials.json", "my_secret.txt", "SECRETS", ".npmrc", ".pypirc", ".netrc"] {
            assert!(secret_shaped(s), "{s}");
        }
        for s in ["env", ".envrc", "keyboard.rs", "pem.rs", "ids.rs", "creds", "npmrc", "README.md"] {
            assert!(!secret_shaped(s), "{s}");
        }
    }

    #[test]
    fn revisions_take_names_and_ranges_only() {
        for ok in ["HEAD", "main", "origin/main", "main..HEAD", "a1b2c3d", "v1.2.0...HEAD~3", "HEAD^", "HEAD~12"] {
            assert_eq!(revisions_refused(ok), Ok(()), "{ok}");
        }
        for bad in ["-p", "--output=/tmp/x", "main..--all", "HEAD@{1}", "HEAD:src/lib.rs", "a b", "..", "a..b..c", "main.lock", ":/fix", "HEAD~x", "/etc"] {
            assert!(revisions_refused(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn paths_stay_inside_and_off_secrets() {
        for ok in ["src/lib.rs", "./README.md", "a/b/c"] {
            assert_eq!(path_refused(ok), Ok(()), "{ok}");
        }
        for bad in ["-rf", "../x", "/etc/passwd", "a/../../b", ".git/config", "sub/.GIT/HEAD", "config/.env", "keys/secrets/a.txt", "deploy/id_rsa"] {
            assert_eq!(path_refused(bad).unwrap_err().0, REPO_LIMIT, "{bad}");
        }
    }
}
