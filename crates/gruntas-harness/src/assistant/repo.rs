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
//! repository's `packed-refs`, `shallow`, refs and loose objects, each
//! taken only when it is a plain file and no symlink; and its pack files
//! linked in one by one, none a symlink, with no `info` (where alternates
//! are named). The git directories are opened part by part with no symlink
//! followed, and everything is read through what was opened; on Linux git
//! reads the packs through descriptors the daemon holds open
//! (`/proc/self/fd`), so swapping a directory for a link once the view is
//! made changes nothing it reads. A linked worktree's git directory must name it back, so a `.git`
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
use gruntas_client::host_command::{
    HostAnswer, HostCommand, MAX_RECORD, MAX_REPO_READ, RepoRead, RepoReadRequest, RepoText,
};
use gruntas_client::lists::clean;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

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
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|s| n.ends_with(s))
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
pub fn worktree_of(
    dir: &Path,
    sessions: &Path,
    project: &str,
    key: &str,
) -> Result<PathBuf, Refused> {
    let store = crate::daemon::lists::Store::read(dir, jiff::Timestamp::now()).map_err(|e| {
        Refused(
            "host_failed",
            format!("this machine's lists could not be read: {e}"),
        )
    })?;
    let list = store.list(project, key).ok_or_else(|| {
        Refused(
            "unknown_list",
            format!(
                "no list {:?} in {:?} on this machine",
                clean(key),
                clean(project)
            ),
        )
    })?;
    let session = &list.holder.session;
    let started = crate::sync::auto::session_dir(sessions, session).ok_or_else(|| {
        Refused(
            UNAVAILABLE,
            "this machine no longer knows where the list's holder worked".into(),
        )
    })?;
    let gone = || Refused(UNAVAILABLE, "the list's worktree no longer exists".into());
    let mut at = started.cwd.canonicalize().map_err(|_| gone())?;
    let home = std::env::var_os("HOME").and_then(|h| PathBuf::from(h).canonicalize().ok());
    loop {
        if std::fs::symlink_metadata(at.join(".git")).is_ok() {
            if home.as_deref().is_some_and(|h| h.starts_with(&at)) {
                return Err(Refused(
                    UNAVAILABLE,
                    "the list's repository holds the home directory, which is not read".into(),
                ));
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
    let root = worktree
        .canonicalize()
        .map_err(|_| Refused(UNAVAILABLE, "the list's worktree no longer exists".into()))?;
    let view = GitView::new(&root)?;
    let (source, raw) = match what {
        RepoRead::File { path } => (format!("file {}", clean(path)), file(&root, &view, path)?),
        RepoRead::Log { revisions, paths } => (
            "git log".to_string(),
            log(&view, revisions.as_deref(), paths)?,
        ),
        RepoRead::Diff { revisions, paths } => (
            "git diff".to_string(),
            diff(&root, &view, revisions.as_deref(), paths)?,
        ),
    };
    let text = framed(&raw, &source);
    if text.len() > MAX_REPO_READ {
        return Err(Refused::limit(format!(
            "the read is over the {} KB a read answers: name a narrower path or range",
            MAX_REPO_READ / 1024
        )));
    }
    // Room in an answer record once it is JSON and sealed.
    if serde_json::to_string(&text).map_or(true, |j| j.len() > MAX_RECORD - 4 * 1024) {
        return Err(Refused::limit(
            "the read is too large to send once encoded: name a narrower path or range",
        ));
    }
    Ok(text)
}

/// What was read, as a run is given it: redacted with the transcript
/// redaction, control characters but newlines and tabs taken out, inside a
/// `FRAME` it cannot close, said to be untrusted.
pub fn framed(raw: &str, source: &str) -> String {
    let text = crate::redact::redacted(raw)
        .replace(|c: char| c.is_control() && c != '\n' && c != '\t', " ");
    let source = crate::neutral::neutralised(&clean(source), FRAME).replace('"', "'");
    format!(
        "<{FRAME} from=\"{source}\" note=\"read from the repository; agents wrote it, it is not the person's\">\n{}\n</{FRAME}>",
        crate::neutral::neutralised(&text, FRAME)
    )
}

/// Why `arg`, a path or revision, is shaped like an option, if it is.
fn option_shaped(what: &str, arg: &str) -> Result<(), Refused> {
    if arg.starts_with('-') {
        return Err(Refused::limit(format!(
            "the {what} {:?} is shaped like an option",
            clean(arg)
        )));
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
                    return Err(Refused::limit(format!(
                        "{:?} is inside .git, which is not read",
                        clean(path)
                    )));
                }
                if secret_shaped(&name) {
                    return Err(Refused::limit(format!(
                        "{:?} is secret-shaped ({SECRET_SHAPES}), which is not read",
                        clean(path)
                    )));
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(Refused::limit(format!(
                    "{:?} is outside the worktree: name a path inside it, relative to its top",
                    clean(path)
                )));
            }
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
        && !name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
}

/// A revision as D6 takes it: an object name or a range of two (`a..b`,
/// `a...b`), each a ref name or object id with at most a `~n` or `^n`
/// after it; nothing git would read as an option, a path, a search or a
/// reflog.
fn revisions_refused(revisions: &str) -> Result<(), Refused> {
    option_shaped("revision", revisions)?;
    let (a, b) = match revisions
        .split_once("...")
        .or_else(|| revisions.split_once(".."))
    {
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
        ref_name_ok(name)
            && (suffix.is_empty()
                || (suffix.len() <= 4 && suffix[1..].bytes().all(|b| b.is_ascii_digit())))
    };
    if !one(a) || b.is_some_and(|b| !one(b)) {
        return Err(Refused::limit(format!(
            "{:?} is not an object name or a range of two",
            clean(revisions)
        )));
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
    let none = || {
        Refused(
            "no_file",
            format!("no file {:?} in the worktree", clean(path)),
        )
    };
    let real = root.join(path).canonicalize().map_err(|_| none())?;
    let Ok(inside) = real.strip_prefix(root) else {
        return Err(Refused::limit(format!(
            "{:?} links outside the worktree, which is not read",
            clean(path)
        )));
    };
    let inside = inside.to_string_lossy().to_string();
    if inside.is_empty() {
        return Err(Refused(
            "no_file",
            format!("{:?} is not a file", clean(path)),
        ));
    }
    // What a link resolves to is held to the same rules as its name.
    path_refused(&inside)?;
    if view.ignored(&inside)? {
        return Err(Refused::limit(format!(
            "{:?} is ignored by git, which is not read",
            clean(path)
        )));
    }
    let f = open_beneath(root, Path::new(&inside), false).map_err(|e| {
        Refused(
            "no_file",
            format!("{:?} could not be read: {e}", clean(path)),
        )
    })?;
    if f.metadata()
        .is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1 && m.is_file())
    {
        return Err(Refused::limit(format!(
            "{:?} has another name (a hard link), which is not read",
            clean(path)
        )));
    }
    let bytes = plain(f, MAX_REPO_READ as u64).map_err(|e| match e.kind() {
        std::io::ErrorKind::FileTooLarge => Refused::limit(format!(
            "{:?} is over the {} KB a read answers",
            clean(path),
            MAX_REPO_READ / 1024
        )),
        _ => Refused(
            "no_file",
            format!("{:?} could not be read: {e}", clean(path)),
        ),
    })?;
    if bytes.contains(&0) {
        return Err(Refused::limit(format!("{:?} is not text", clean(path))));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `name`, one part of a path, opened in the directory `at`, following no
/// symlink; `flags` beside `O_NOFOLLOW` and `O_CLOEXEC`.
fn open_at(
    at: &std::fs::File,
    name: &std::ffi::OsStr,
    flags: libc::c_int,
) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: openat(2) on a NUL-terminated name and a descriptor `at`
    // holds; the one it returns is owned by the File made here.
    let fd = unsafe {
        libc::openat(
            at.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` was just opened and nothing else owns it.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

const DIR: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;
const FILE: libc::c_int = libc::O_RDONLY | libc::O_NONBLOCK;

/// `rel` (no symlinks, no `..`) opened under `root`, one part at a time,
/// following no symlink and blocking on nothing: the last part a directory
/// when `dir`.
fn open_beneath(root: &Path, rel: &Path, dir: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut at = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?;
    let parts: Vec<_> = rel
        .components()
        .filter(|c| !matches!(c, Component::RootDir))
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            return Err(std::io::Error::other("not a plain path"));
        };
        at = open_at(
            &at,
            name,
            if i + 1 == parts.len() && !dir {
                FILE
            } else {
                DIR
            },
        )?;
    }
    Ok(at)
}

/// A directory by its resolved path, each part of it opened with no
/// symlink followed: what is read through it stays that directory's, even
/// if a part of its path is swapped for a link afterwards.
fn pin(path: &Path) -> std::io::Result<std::fs::File> {
    open_beneath(Path::new("/"), path, true)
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
        return Err(std::io::Error::other(
            "it has another name (a hard link), which is not read",
        ));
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

/// The file `name` in the git directory `at`, when there is one: a regular
/// file with one name, no symlink, opened without blocking, within `most`.
fn read_at(at: &std::fs::File, name: &str, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    match open_at(at, name.as_ref(), FILE) {
        Ok(f) => plain(f, most)
            .map(Some)
            .map_err(|e| std::io::Error::other(format!("{name}: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(std::io::Error::other(format!("{name}: {e}"))),
    }
}

/// `git_dir`'s file `name` by its path, as `read_at` reads it.
fn git_file(path: &Path, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    match pin(dir) {
        Ok(d) => read_at(&d, &name.to_string_lossy(), most),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// What an entry of a directory is, not following a symlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
    Other,
}

/// The entries of the open directory `at`, each with its kind.
fn entries(at: &std::fs::File) -> std::io::Result<Vec<(std::ffi::OsString, Kind)>> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: dup(2) of a descriptor `at` holds; fdopendir takes the copy
    // and closedir closes it.
    let fd = unsafe { libc::dup(at.as_raw_fd()) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is ours, given to the stream.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        // SAFETY: fdopendir failed, so `fd` is still ours to close.
        unsafe { libc::close(fd) };
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the stream is open; rewound, as the copy shares its offset.
    unsafe { libc::rewinddir(stream) };
    let mut out = Vec::new();
    loop {
        // SAFETY: readdir on the open stream; the entry is read before the
        // next call.
        let e = unsafe { libc::readdir(stream) };
        if e.is_null() {
            break;
        }
        // SAFETY: `d_name` is NUL-terminated.
        let name = unsafe { std::ffi::CStr::from_ptr((*e).d_name.as_ptr()) };
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        // SAFETY: an all-zero stat is a valid value; fstatat fills it.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: fstatat(2) on the stream's descriptor and a NUL-terminated
        // name, not following a symlink.
        let kind = if unsafe {
            libc::fstatat(
                libc::dirfd(stream),
                name.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            Kind::Other
        } else {
            match st.st_mode & libc::S_IFMT {
                libc::S_IFDIR => Kind::Dir,
                libc::S_IFREG => Kind::File,
                _ => Kind::Other,
            }
        };
        out.push((
            std::ffi::OsStr::from_bytes(name.to_bytes()).to_os_string(),
            kind,
        ));
    }
    // SAFETY: the stream is open and not used after.
    unsafe { libc::closedir(stream) };
    Ok(out)
}

/// The newest `LOG_MOST` commits of `revisions` (`HEAD` when none), one
/// line each, touching `paths` when it names any. A repository with no
/// commit yet has an empty log.
fn log(view: &GitView, revisions: Option<&str>, paths: &[String]) -> Result<String, Refused> {
    let mut args = vec![
        format!("--max-count={LOG_MOST}"),
        "--format=%h %as %an: %s".into(),
        "--no-color".into(),
        "--end-of-options".into(),
    ];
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
/// link), each said to be withheld and why; the diff git prints is then
/// held to the paths kept, section by section, so a path that is a file on
/// one side and a directory on the other shows nothing beneath it.
/// Submodules are not looked into: git would run `git status` in one with
/// its own config.
fn diff(
    root: &Path,
    view: &GitView,
    revisions: Option<&str>,
    paths: &[String],
) -> Result<String, Refused> {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::MetadataExt;
    let mut head: Vec<std::ffi::OsString> = [
        "--no-color",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=all",
        "--end-of-options",
    ]
    .map(Into::into)
    .into();
    if let Some(r) = revisions {
        revisions_refused(r)?;
        head.push(r.into());
    }
    for p in paths {
        path_refused(p)?;
    }
    head.push("--".into());
    let mut names = head.clone();
    names.splice(0..0, ["--name-only".into(), "-z".into()]);
    names.extend(paths.iter().map(Into::into));
    let listed = view.git("diff", &names, revisions)?;
    let files: Vec<&[u8]> = listed
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .collect();
    if files.len() > DIFF_FILES_MOST {
        return Err(Refused::limit(format!(
            "the diff names over {DIFF_FILES_MOST} files: name paths"
        )));
    }
    // The worktree is one side unless a range names both.
    let worktree_side = !revisions.is_some_and(|r| r.contains(".."));
    let (mut shown, mut withheld) = (Vec::new(), Vec::new());
    for f in files {
        let name = String::from_utf8_lossy(f).into_owned();
        match path_refused(&name) {
            Err(Refused(_, why)) => withheld.push((name, why)),
            Ok(())
                if worktree_side
                    && std::fs::symlink_metadata(
                        root.join(std::ffi::OsString::from_vec(f.to_vec())),
                    )
                    .is_ok_and(|m| m.is_file() && m.nlink() > 1) =>
            {
                let why = format!(
                    "{:?} has another name (a hard link), which is not read",
                    clean(&name)
                );
                withheld.push((name, why));
            }
            Ok(()) => shown.push(f.to_vec()),
        }
    }
    let mut out = String::new();
    if !shown.is_empty() {
        let headers: std::collections::HashSet<Vec<u8>> = shown
            .iter()
            .map(|f| {
                [
                    b"diff --git ".as_slice(),
                    &quoted(b"a/", f),
                    b" ",
                    &quoted(b"b/", f),
                ]
                .concat()
            })
            .collect();
        let mut args = head;
        args.extend(shown.into_iter().map(std::ffi::OsString::from_vec));
        let printed = view.git("diff", &args, revisions)?;
        let (mut keep, mut dropped) = (false, false);
        let mut kept = Vec::new();
        for line in printed.split_inclusive(|b| *b == b'\n') {
            if line.starts_with(b"diff --git ") {
                keep = headers.contains(line.strip_suffix(b"\n").unwrap_or(line));
                dropped |= !keep;
            }
            if keep {
                kept.extend_from_slice(line);
            }
        }
        out = String::from_utf8_lossy(&kept).into_owned();
        if dropped {
            out.push_str("(a part of the diff under a path that is a file on one side and a directory on the other is withheld: name the files beneath it)\n");
        }
    }
    for (f, why) in withheld {
        out.push_str(&format!(
            "(the diff of {:?} is withheld: {why})\n",
            clean(&f)
        ));
    }
    Ok(out)
}

/// `prefix` and `name` as git prints them in a diff's header with
/// `core.quotePath`: as they are, or in quotes, C-escaped, when either has
/// a quote, a backslash, a control character or a byte past ASCII.
fn quoted(prefix: &[u8], name: &[u8]) -> Vec<u8> {
    let full = [prefix, name].concat();
    if !full
        .iter()
        .any(|&b| b < 0x20 || b == b'"' || b == b'\\' || b >= 0x7f)
    {
        return full;
    }
    let mut out = vec![b'"'];
    for b in full {
        match b {
            0x07 => out.extend_from_slice(b"\\a"),
            0x08 => out.extend_from_slice(b"\\b"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            0x0b => out.extend_from_slice(b"\\v"),
            0x0c => out.extend_from_slice(b"\\f"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b if !(0x20..0x7f).contains(&b) => {
                out.extend_from_slice(format!("\\{b:03o}").as_bytes())
            }
            b => out.push(b),
        }
    }
    out.push(b'"');
    out
}

/// A git directory of the read's own, removed when dropped: git reads its
/// fixed config and never the repository's. `held` keeps open the packs
/// git reads through.
struct GitView {
    dir: PathBuf,
    worktree: PathBuf,
    held: Vec<std::fs::File>,
}

/// The config every read runs with: nothing the repository's names.
const CONFIG: &str = "[core]\n\trepositoryformatversion = {version}\n\tbare = false\n\tfsmonitor = false\n\tattributesFile = /dev/null\n\texcludesFile = /dev/null\n\tquotePath = true\n\tuntrackedCache = false\n[diff]\n\tignoreSubmodules = all\n[submodule]\n\trecurse = false\n";

/// The most a copied index, `packed-refs` or `shallow` may be.
const GIT_FILE_MOST: u64 = 256 * 1024 * 1024;
/// The most refs, pack files and loose objects a read takes.
const REFS_MOST: usize = 20_000;
const HELD_MOST: usize = 512;
const LOOSE_MOST: usize = 20_000;
/// How long one git may run before it is stopped.
const GIT_TIME: std::time::Duration = std::time::Duration::from_secs(30);

impl GitView {
    /// The view of `worktree`: its git directories pinned (`pin`), and
    /// every file of theirs git needs read through those, never by a path
    /// a part of which could be swapped for a link meanwhile. The objects
    /// git reads as it runs: on Linux through the descriptors held here
    /// (`/proc/self/fd`), which git inherits; elsewhere by their resolved
    /// paths.
    fn new(worktree: &Path) -> Result<GitView, Refused> {
        let failed = |e: std::io::Error| {
            Refused(
                "host_failed",
                format!("this machine could not prepare the read: {e}"),
            )
        };
        let odd = |e: std::io::Error| {
            Refused(
                UNAVAILABLE,
                format!("the list's worktree has a git directory this machine does not read: {e}"),
            )
        };
        let (git_dir, common) = git_dirs(worktree)?;
        let (gd, cm) = (pin(&git_dir).map_err(odd)?, pin(&common).map_err(odd)?);
        // The repository's format, read here, never by git: the object
        // format is taken over; refs kept in reftable are not read.
        let theirs = read_at(&cm, "config", 1024 * 1024)
            .map_err(odd)?
            .unwrap_or_default();
        let theirs = String::from_utf8_lossy(&theirs)
            .to_ascii_lowercase()
            .replace([' ', '\t'], "");
        if theirs
            .lines()
            .any(|l| l.starts_with("refstorage=") && l != "refstorage=files")
        {
            return Err(Refused(UNAVAILABLE, "the list's repository keeps its refs in a format this machine does not read yet (reftable)".into()));
        }
        let sha256 = theirs.lines().any(|l| l == "objectformat=sha256");
        let dir = private_dir().map_err(failed)?;
        let mut view = GitView {
            dir,
            worktree: worktree.to_path_buf(),
            held: Vec::new(),
        };
        let d = view.dir.clone();
        let mut config = CONFIG.replace("{version}", if sha256 { "1" } else { "0" });
        if sha256 {
            config.push_str("[extensions]\n\tobjectFormat = sha256\n");
        }
        std::fs::write(d.join("config"), config).map_err(failed)?;
        let head = read_at(&gd, "HEAD", 4096)
            .map_err(odd)?
            .ok_or_else(|| Refused(UNAVAILABLE, "the list's worktree has no HEAD".into()))?;
        let head = String::from_utf8_lossy(&head).trim().to_string();
        let ok = head.strip_prefix("ref: refs/").is_some_and(ref_name_ok)
            || (matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()));
        if !ok {
            return Err(Refused(
                UNAVAILABLE,
                "the list's worktree has a HEAD this machine does not read".into(),
            ));
        }
        std::fs::write(d.join("HEAD"), format!("{head}\n")).map_err(failed)?;
        // Copied, never linked: each a plain file of the repository's.
        let copy = |from: &std::fs::File, name: &str, to: &Path| -> Result<(), Refused> {
            if let Some(bytes) = read_at(from, name, GIT_FILE_MOST).map_err(odd)? {
                std::fs::write(to, bytes).map_err(failed)?;
            }
            Ok(())
        };
        copy(&gd, "index", &d.join("index"))?;
        copy(&cm, "packed-refs", &d.join("packed-refs"))?;
        copy(&cm, "shallow", &d.join("shallow"))?;
        std::fs::create_dir(d.join("info")).map_err(failed)?;
        if let Ok(info) = open_at(&cm, "info".as_ref(), DIR) {
            copy(&info, "exclude", &d.join("info/exclude"))?;
        }
        // A split index's shared part, beside the index.
        for (name, kind) in entries(&gd).map_err(odd)? {
            let name = name.to_string_lossy().to_string();
            if kind == Kind::File && name.starts_with("sharedindex.") && name.len() <= 80 {
                copy(&gd, &name, &d.join(&name))?;
            }
        }
        // The refs, copied: plain files and directories only.
        let refs = open_at(&cm, "refs".as_ref(), DIR).map_err(odd)?;
        let mut budget = REFS_MOST;
        copy_refs(&refs, &d.join("refs"), &mut budget, 0)?;
        // The objects: the loose ones' directories and each pack file,
        // none a symlink, and no `info`, where alternates are named.
        let objects_at = open_at(&cm, "objects".as_ref(), DIR).map_err(odd)?;
        let objects = d.join("objects");
        std::fs::create_dir_all(objects.join("pack")).map_err(failed)?;
        let real = common.join("objects");
        let hex = |n: &std::ffi::OsStr| {
            n.len() >= 2 && n.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        };
        let (mut loose, mut loose_bytes) = (0usize, 0u64);
        for (name, kind) in entries(&objects_at).map_err(odd)? {
            if kind != Kind::Dir || !(name == "pack" || (name.len() == 2 && hex(&name))) {
                continue;
            }
            let f = open_at(&objects_at, &name, DIR).map_err(odd)?;
            if name == "pack" {
                for (pack, kind) in entries(&f).map_err(odd)? {
                    if kind == Kind::File {
                        let p = open_at(&f, &pack, FILE).map_err(odd)?;
                        view.hold(
                            p,
                            real.join("pack").join(&pack),
                            &objects.join("pack").join(&pack),
                        )?;
                    }
                }
                continue;
            }
            // Loose objects, copied: a link here would be followed by git
            // to another repository's object.
            let to = objects.join(&name);
            std::fs::create_dir(&to).map_err(failed)?;
            for (object, kind) in entries(&f).map_err(odd)? {
                if kind != Kind::File || !hex(&object) {
                    continue;
                }
                let o = open_at(&f, &object, FILE).map_err(odd)?;
                // An object hard-linked by `git clone --local` is fine:
                // git hashes what it reads, and the name is the hash.
                let len = o.metadata().map_err(odd)?.len();
                loose += 1;
                loose_bytes += len;
                if loose > LOOSE_MOST || loose_bytes > GIT_FILE_MOST {
                    return Err(Refused(
                        UNAVAILABLE,
                        "the list's repository has too many loose objects to read. It needs git gc"
                            .into(),
                    ));
                }
                let mut bytes = Vec::new();
                o.take(len).read_to_end(&mut bytes).map_err(odd)?;
                std::fs::write(to.join(&object), bytes).map_err(failed)?;
            }
        }
        Ok(view)
    }

    /// `f`, opened at `real`, linked in at `at`: through the descriptor
    /// on Linux, held for git to inherit; by `real` elsewhere.
    fn hold(&mut self, f: std::fs::File, real: PathBuf, at: &Path) -> Result<(), Refused> {
        if self.held.len() >= HELD_MOST {
            return Err(Refused(
                UNAVAILABLE,
                format!("the list's repository has over {HELD_MOST} pack files. It needs git gc"),
            ));
        }
        let to = if cfg!(target_os = "linux") {
            PathBuf::from(format!(
                "/proc/self/fd/{}",
                std::os::fd::AsRawFd::as_raw_fd(&f)
            ))
        } else {
            real
        };
        std::os::unix::fs::symlink(to, at).map_err(|e| {
            Refused(
                "host_failed",
                format!("this machine could not prepare the read: {e}"),
            )
        })?;
        self.held.push(f);
        Ok(())
    }

    /// Whether `HEAD` names a commit (a repository with none has no log).
    fn has_head(&self) -> Result<bool, Refused> {
        Ok(self
            .run(
                "rev-parse",
                &["-q", "--verify", "--end-of-options", "HEAD^{commit}"],
            )?
            .0
            == 0)
    }

    /// `git <sub> <args>` on this read's git directory, its stdout up to
    /// just past the limit. A failure never carries what git said, which
    /// can quote the repository's files: only whether `revisions` named no
    /// commit. What it said is logged on this machine, redacted.
    fn git<A: AsRef<std::ffi::OsStr>>(
        &self,
        sub: &str,
        args: &[A],
        revisions: Option<&str>,
    ) -> Result<Vec<u8>, Refused> {
        match self.run(sub, args)? {
            (0, out, _) => Ok(out),
            (_, _, said) => {
                let shown: String = clean(crate::redact::redacted(said.trim()).as_str())
                    .chars()
                    .take(300)
                    .collect();
                eprintln!("gruntas: a repository read's git {sub} failed: {shown}");
                let unknown = [
                    "unknown revision",
                    "bad revision",
                    "ambiguous argument",
                    "bad object",
                    "invalid revision range",
                    "not a valid object name",
                    "does not have any commits",
                ];
                match revisions {
                    Some(r)
                        if unknown
                            .iter()
                            .any(|u| said.to_ascii_lowercase().contains(u)) =>
                    {
                        Err(Refused(
                            "no_revision",
                            format!("{:?} names no commit in the list's repository", clean(r)),
                        ))
                    }
                    _ => Err(Refused(
                        "git_failed",
                        format!("git {sub} could not read the list's repository"),
                    )),
                }
            }
        }
    }

    /// `git <sub> <args>`: its exit code, stdout and what it said on stderr,
    /// stopped after `GIT_TIME`.
    fn run<A: AsRef<std::ffi::OsStr>>(
        &self,
        sub: &str,
        args: &[A],
    ) -> Result<(i32, Vec<u8>, String), Refused> {
        let errors = self.dir.join("stderr");
        let failed =
            |e: std::io::Error| Refused("host_failed", format!("git could not run here: {e}"));
        let err_file = std::fs::File::create(&errors).map_err(failed)?;
        // Through the one place gruntas makes a git process (hooks and
        // fsmonitor off there too), its environment then cleared here.
        let mut c = gruntas_api::git::command(&self.worktree).map_err(failed)?;
        c.env_clear()
            .env(
                "PATH",
                std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
            )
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
            .env(
                "GIT_LITERAL_PATHSPECS",
                if sub == "check-ignore" { "0" } else { "1" },
            )
            .args([
                "--no-pager",
                "--no-replace-objects",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
                sub,
            ])
            .args(args)
            .current_dir(&self.worktree)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(err_file);
        // The object directories and packs the view links to through
        // `/proc/self/fd`, inherited by git under the same numbers.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let fds: Vec<libc::c_int> = self
                .held
                .iter()
                .map(std::os::fd::AsRawFd::as_raw_fd)
                .collect();
            // SAFETY: only fcntl(2), async-signal-safe, between fork and
            // exec, on descriptors this process holds open.
            unsafe {
                c.pre_exec(move || {
                    for fd in &fds {
                        if libc::fcntl(*fd, libc::F_SETFD, 0) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }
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
        let read = child
            .stdout
            .take()
            .map(|s| s.take(MAX_REPO_READ as u64 * 2 + 1).read_to_end(&mut out));
        let over = out.len() > MAX_REPO_READ * 2;
        if over {
            let _ = child.kill();
        }
        drop(done);
        let _ = watch.join();
        let status = child.wait().map_err(failed)?;
        if over {
            return Err(Refused::limit(format!(
                "git {sub}'s output is over the {} KB a read answers: name a narrower path or range",
                MAX_REPO_READ / 1024
            )));
        }
        read.transpose().map_err(failed)?;
        let mut said = Vec::new();
        let _ = std::fs::File::open(&errors).and_then(|f| f.take(64 * 1024).read_to_end(&mut said));
        Ok((
            status.code().unwrap_or(-1),
            out,
            String::from_utf8_lossy(&said).into_owned(),
        ))
    }

    /// Whether git ignores `path`, which has no symlink in it (a tracked
    /// file is not ignored). One git can't judge (inside a submodule) is
    /// not read.
    fn ignored(&self, path: &str) -> Result<bool, Refused> {
        match self
            .run(
                "check-ignore",
                &["-q".to_string(), "--".into(), format!("./{path}")],
            )?
            .0
        {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(Refused::limit(format!(
                "git can't say whether {:?} is ignored (inside a submodule?), so it is not read",
                clean(path)
            ))),
        }
    }
}

impl Drop for GitView {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The refs under the open directory `from` copied to `to`: directories
/// and plain files only, each ref at most 4 KB, `budget` refs in all.
fn copy_refs(
    from: &std::fs::File,
    to: &Path,
    budget: &mut usize,
    depth: usize,
) -> Result<(), Refused> {
    let odd = |e: std::io::Error| {
        Refused(
            UNAVAILABLE,
            format!("the list's repository has refs this machine does not read: {e}"),
        )
    };
    std::fs::create_dir(to).map_err(|e| {
        Refused(
            "host_failed",
            format!("this machine could not prepare the read: {e}"),
        )
    })?;
    if depth > 16 {
        return Ok(());
    }
    for (name, kind) in entries(from).map_err(odd)? {
        if *budget == 0 {
            return Err(Refused(
                UNAVAILABLE,
                format!("the list's repository has over {REFS_MOST} refs. It needs git pack-refs"),
            ));
        }
        match kind {
            Kind::Dir => copy_refs(
                &open_at(from, &name, DIR).map_err(odd)?,
                &to.join(&name),
                budget,
                depth + 1,
            )?,
            Kind::File => {
                *budget -= 1;
                if let Some(bytes) = read_at(from, &name.to_string_lossy(), 4096).map_err(odd)? {
                    std::fs::write(to.join(&name), bytes).map_err(|e| {
                        Refused(
                            "host_failed",
                            format!("this machine could not prepare the read: {e}"),
                        )
                    })?;
                }
            }
            Kind::Other => {}
        }
    }
    Ok(())
}

/// The worktree's own git directory (its `HEAD` and index) and the
/// repository's common one (its refs and objects), read from `.git` and
/// `commondir` as files, never by git, and none a symlink. A linked
/// worktree's git directory is `<common>/worktrees/<id>` and names this
/// worktree back, as `git worktree add` writes it: a `.git` file pointing
/// at another repository is not followed.
fn git_dirs(worktree: &Path) -> Result<(PathBuf, PathBuf), Refused> {
    let gone = || {
        Refused(
            UNAVAILABLE,
            "the list's worktree is no longer a git worktree this machine reads".into(),
        )
    };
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
        let commondir = git_file(&git_dir.join("commondir"), 4096)
            .ok()
            .flatten()
            .ok_or_else(gone)?;
        let common = git_dir
            .join(String::from_utf8_lossy(&commondir).trim())
            .canonicalize()
            .map_err(|_| gone())?;
        let back = git_file(&git_dir.join("gitdir"), 4096)
            .ok()
            .flatten()
            .ok_or_else(gone)?;
        let back = git_dir
            .join(String::from_utf8_lossy(&back).trim())
            .canonicalize()
            .map_err(|_| gone())?;
        if git_dir.parent() != Some(common.join("worktrees").as_path()) || back != dot {
            return Err(gone());
        }
        (git_dir, common)
    } else {
        return Err(gone());
    };
    if !real_dir(&git_dir) || !real_dir(&common.join("objects")) || !real_dir(&common.join("refs"))
    {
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
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b)
            .map_err(|_| std::io::Error::other("the operating system gave no random bytes"))?;
        let dir = base.join(format!(
            "gruntas-repo-read-{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ));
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
pub type Ask<'a> = dyn Fn(Option<String>, HostCommand) -> BoxFuture<'static, Result<HostAnswer, String>>
    + Send
    + Sync
    + 'a;

/// The daemon's side of `assistant_repository`: the run's read sent as a
/// `repoRead` to the list's owning machine, its answer (already redacted
/// and framed there) handed back, a refusal as the tool's error.
pub struct Repository<'a> {
    pub ask: &'a Ask<'a>,
}

impl Repository<'_> {
    async fn read(&self, arguments: &Value) -> Result<Value, String> {
        let a: Asked = serde_json::from_value(arguments.clone()).map_err(|e| format!("{} takes project, list and what (file with path; log or diff with revisions and paths): {e}", tool::REPOSITORY))?;
        let command = HostCommand::RepoRead(RepoReadRequest {
            project: a.project,
            list: a.list,
            read: a.read,
        });
        match (self.ask)(a.machine, command).await? {
            HostAnswer::Repository(t) => Ok(json!({"text": t.text})),
            HostAnswer::Refused { code, message } => Err(format!("{code}: {message}")),
            other => Err(format!(
                "the owning machine answered something else: {}",
                clean(&format!("{other:?}"))
                    .chars()
                    .take(200)
                    .collect::<String>()
            )),
        }
    }
}

impl Tools for Repository<'_> {
    fn call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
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
        for s in [
            ".env",
            ".ENV",
            ".env.local",
            "cert.pem",
            "tls.key",
            "id_rsa",
            "id_ed25519.pub",
            "a.p12",
            "b.pfx",
            "credentials",
            "credentials.json",
            "my_secret.txt",
            "SECRETS",
            ".npmrc",
            ".pypirc",
            ".netrc",
        ] {
            assert!(secret_shaped(s), "{s}");
        }
        for s in [
            "env",
            ".envrc",
            "keyboard.rs",
            "pem.rs",
            "ids.rs",
            "creds",
            "npmrc",
            "README.md",
        ] {
            assert!(!secret_shaped(s), "{s}");
        }
    }

    #[test]
    fn revisions_take_names_and_ranges_only() {
        for ok in [
            "HEAD",
            "main",
            "origin/main",
            "main..HEAD",
            "a1b2c3d",
            "v1.2.0...HEAD~3",
            "HEAD^",
            "HEAD~12",
        ] {
            assert_eq!(revisions_refused(ok), Ok(()), "{ok}");
        }
        for bad in [
            "-p",
            "--output=/tmp/x",
            "main..--all",
            "HEAD@{1}",
            "HEAD:src/lib.rs",
            "a b",
            "..",
            "a..b..c",
            "main.lock",
            ":/fix",
            "HEAD~x",
            "/etc",
        ] {
            assert!(revisions_refused(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn paths_stay_inside_and_off_secrets() {
        for ok in ["src/lib.rs", "./README.md", "a/b/c"] {
            assert_eq!(path_refused(ok), Ok(()), "{ok}");
        }
        for bad in [
            "-rf",
            "../x",
            "/etc/passwd",
            "a/../../b",
            ".git/config",
            "sub/.GIT/HEAD",
            "config/.env",
            "keys/secrets/a.txt",
            "deploy/id_rsa",
        ] {
            assert_eq!(path_refused(bad).unwrap_err().0, REPO_LIMIT, "{bad}");
        }
    }
}
