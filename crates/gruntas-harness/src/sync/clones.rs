//! Clones on demand (FL21): a machine with no clone of a repository takes a
//! task delegated to it by cloning the repository itself, into gruntas's
//! own store, never the person's folders.
//!
//! **The store** is `<worktrees root>/clones/<16 hex>.git`, one bare
//! repository per normalised origin (the hex is the sha256 of the origin),
//! made without git's templates (no hook) and with `origin` the URL the
//! supervisor sent, its `gruntas-origin` file naming the origin it is for.
//! It is filled by `git fetch` as the person's own `git clone` would be,
//! their git credentials and all, and fetched again on each task after.
//! A repository with no origin another machine can reach gets its history
//! from the supervisor instead (FL22, `super::history`), or from the job's
//! own commits; either is held under `refs/krowk/jobs/<base>`, of which
//! the newest `KEEP_JOBS` are kept.
//!
//! **Its worktrees** are made and cleaned up as any task's are
//! (`crate::worktree`): `gruntas worktrees` lists them under the clone's
//! path, and `gruntas worktrees prune` clears them, then each clone none of
//! them uses that went unused for `UNUSED_DAYS` (`prune`).
//!
//! **Trust** is not the store's: a task in a worktree of it runs only when
//! the code-running files there are those the supervisor trusted
//! (`crate::trust::Print`), and the worktree is trusted for that task alone.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The store's directory under the worktrees root.
pub const DIR: &str = "clones";
/// The file in a clone naming the origin it is for.
const ORIGIN_FILE: &str = "gruntas-origin";
/// How many `refs/krowk/jobs/` refs a clone keeps, newest first.
const KEEP_JOBS: usize = 16;
/// A clone no worktree uses, unused for this many days, is pruned.
pub const UNUSED_DAYS: u64 = 30;

/// A clone the store holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cloned {
    pub origin: String,
    pub path: PathBuf,
    /// When a task last used it.
    pub used: Option<SystemTime>,
}

/// Where the store keeps the clone of `origin`.
pub fn path(root: &Path, origin: &str) -> PathBuf {
    let digest = Sha256::digest(origin.as_bytes());
    root.join(DIR).join(format!(
        "{}.git",
        digest
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}

/// Every clone the store holds, by origin.
pub fn list(root: &Path) -> Vec<Cloned> {
    let Ok(entries) = std::fs::read_dir(root.join(DIR)) else {
        return Vec::new();
    };
    let mut out: Vec<Cloned> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "git"))
        .filter_map(|p| {
            let origin = std::fs::read_to_string(p.join(ORIGIN_FILE))
                .ok()?
                .trim()
                .to_string();
            let used = std::fs::metadata(p.join(ORIGIN_FILE))
                .and_then(|m| m.modified())
                .ok();
            Some(Cloned {
                origin,
                path: p,
                used,
            })
        })
        .collect();
    out.sort_by(|a, b| a.origin.cmp(&b.origin));
    out
}

/// The origins the store holds a clone of, at most `max`, most recently
/// used first: what this machine announces (`Announcement::cloned`).
pub fn origins(root: &Path, max: usize) -> Vec<String> {
    let mut all = list(root);
    all.sort_by_key(|c| std::cmp::Reverse(c.used));
    all.into_iter().map(|c| c.origin).take(max).collect()
}

/// Whether `url` is one a clone may be made from (FL21): a network URL
/// git reaches with the person's credentials (`https`, `http`, `ssh`,
/// `git`, or scp-like `host:path`), never a local path, `file://`, git's
/// `ext::` transport or anything git could read as an option.
pub fn clonable(url: &str) -> bool {
    if url.is_empty()
        || url.starts_with('-')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.contains("::")
    {
        return false;
    }
    match url.split_once("://") {
        Some((scheme, _)) => matches!(
            scheme.to_ascii_lowercase().as_str(),
            "https" | "http" | "ssh" | "git" | "git+ssh" | "ssh+git"
        ),
        None => {
            gruntas_client::presence::normalise_origin(url).is_some()
                && !url.starts_with('/')
                && !url.starts_with('.')
        }
    }
}

/// The clone of `origin` in the store under `root`, made now when there is
/// none (fetched from `url` when there is one; empty, for the history to
/// come from the job or the supervisor, when there is none) and fetched
/// again when there is. One at a time for each origin. Fails with git's own
/// words when a new clone cannot be fetched (no access, no network); a
/// fetch of one already made that fails leaves it as it was.
pub fn ensure(root: &Path, origin: &str, url: Option<&str>) -> Result<PathBuf, String> {
    if let Some(u) = url
        && !clonable(u)
        && !local_for_test(u)
    {
        return Err(format!(
            "{u:?} is not a URL gruntas clones from: only a network remote is cloned on another machine"
        ));
    }
    ensure_from(root, origin, url)
}

#[cfg(test)]
thread_local! {
    /// A test's local origin, cloned as a network one would be.
    pub(crate) static LOCAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a test on this thread clones `url`, a local origin, all the same.
fn local_for_test(url: &str) -> bool {
    #[cfg(test)]
    return url.starts_with("file://") && LOCAL.with(|l| l.get());
    #[cfg(not(test))]
    {
        let _ = url;
        false
    }
}

/// `ensure`, any URL git takes: for a test to clone a local repository.
fn ensure_from(root: &Path, origin: &str, url: Option<&str>) -> Result<PathBuf, String> {
    let at = path(root, origin);
    let dir = at.parent().expect("under the store");
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(at.with_extension("lock"))
        .map_err(|e| format!("lock the clone of {origin}: {e}"))?;
    lock.lock()
        .map_err(|e| format!("lock the clone of {origin}: {e}"))?;
    if at.join(ORIGIN_FILE).is_file() {
        if let Some(u) = url {
            // One made from the supervisor's history alone (FL22) gets its
            // origin once it is known.
            if git(&at, &["remote", "get-url", "origin"], None).is_err() {
                let _ = git(&at, &["remote", "add", "origin", "--", u], None);
            }
            // What it has stays when origin cannot be reached now.
            let _ = fetch(&at);
        }
        touch(&at);
        keep_jobs(&at);
        return Ok(at);
    }
    let _ = std::fs::remove_dir_all(&at);
    let tmp = at.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let made = (|| {
        git(
            dir,
            &["init", "--quiet", "--bare", "--template="],
            Some(&tmp),
        )?;
        if let Some(u) = url {
            git(&tmp, &["remote", "add", "origin", "--", u], None)?;
            fetch(&tmp).map_err(|e| format!("git could not clone {u}: {e}"))?;
        }
        std::fs::write(tmp.join(ORIGIN_FILE), format!("{origin}\n"))
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &at).map_err(|e| format!("move the clone into place: {e}"))
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(at)
}

/// `git fetch origin`, never asking for a password at a terminal nobody is
/// at; git's own words when it fails.
fn fetch(repo: &Path) -> Result<(), String> {
    let out = gruntas_api::git::command(repo)
        .and_then(|mut c| {
            c.env("GIT_TERMINAL_PROMPT", "0")
                .args([
                    "-c",
                    if local_for_test("file://") {
                        "protocol.file.allow=always"
                    } else {
                        "protocol.file.allow=never"
                    },
                    "-c",
                    "protocol.ext.allow=never",
                    "fetch",
                    "--quiet",
                    "--tags",
                    "origin",
                ])
                .output()
        })
        .map_err(|e| format!("git fetch: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said: Vec<&str> = said
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    Err(if said.is_empty() {
        format!("git fetch exited with {}", out.status)
    } else {
        said.join(" ")
    })
}

fn git(dir: &Path, args: &[&str], at: Option<&Path>) -> Result<(), String> {
    let mut c = gruntas_api::git::command(dir).map_err(|e| format!("git: {e}"))?;
    c.args(args);
    if let Some(p) = at {
        c.arg(p);
    }
    let out = c.output().map_err(|e| format!("git {}: {e}", args[0]))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {}: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn touch(at: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(at.join(ORIGIN_FILE))
        .and_then(|f| f.set_modified(SystemTime::now()));
}

/// The newest `KEEP_JOBS` job refs kept, the rest let go.
fn keep_jobs(at: &Path) {
    let Ok(out) = gruntas_api::git::query(at).and_then(|mut c| {
        c.args([
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname)",
            super::handoff::JOB_REFS,
        ])
        .output()
    }) else {
        return;
    };
    for name in String::from_utf8_lossy(&out.stdout).lines().skip(KEEP_JOBS) {
        let _ = git(at, &["update-ref", "-d", name], None);
    }
}

/// The commits a clone has (FL22): the tips of its refs, newest first, at
/// most `max`. What the supervisor leaves out of the history it sends.
pub fn haves(repo: &Path, max: usize) -> Vec<String> {
    let Ok(out) = gruntas_api::git::query(repo).and_then(|mut c| {
        c.args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(objectname) %(objecttype)",
            "refs/remotes/",
            super::handoff::JOB_REFS,
        ])
        .output()
    }) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix(" commit"))
        .filter(|h| seen.insert(h.to_string()))
        .take(max)
        .map(str::to_string)
        .collect()
}

/// Whether `repo` is a clone in the store under `root`.
pub fn is_clone(root: &Path, repo: &Path) -> bool {
    let (Ok(r), Ok(dir)) = (repo.canonicalize(), root.join(DIR).canonicalize()) else {
        return false;
    };
    r.parent() == Some(&dir)
}

/// The clones no worktree uses that went unused for `UNUSED_DAYS` before
/// `now`, deleted: what `gruntas worktrees prune` adds (FL21). Each one
/// deleted, or why not.
pub fn prune(root: &Path, now: SystemTime) -> (Vec<PathBuf>, Vec<String>) {
    let (mut gone, mut failed) = (Vec::new(), Vec::new());
    for c in list(root) {
        let old = c
            .used
            .and_then(|u| now.duration_since(u).ok())
            .is_some_and(|d| d >= Duration::from_secs(UNUSED_DAYS * 24 * 60 * 60));
        let in_use =
            std::fs::read_dir(c.path.join("worktrees")).is_ok_and(|mut w| w.next().is_some());
        if !old || in_use {
            continue;
        }
        match std::fs::remove_dir_all(&c.path) {
            Ok(()) => gone.push(c.path),
            Err(e) => failed.push(format!("{}: {e}", c.path.display())),
        }
    }
    (gone, failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-clones-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn fl21_only_a_network_remote_is_cloned() {
        for ok in [
            "https://github.com/acme/app.git",
            "ssh://git@github.com/acme/app",
            "git@github.com:acme/app.git",
            "git://example.com/app",
        ] {
            assert!(clonable(ok), "{ok}");
        }
        for bad in [
            "",
            "/home/ann/app",
            "./app",
            "file:///home/ann/app",
            "ext::sh -c touch% /tmp/x",
            "-uhack",
            "https://x/a b",
            "C:\\repo",
            "fd::1",
        ] {
            assert!(!clonable(bad), "{bad}");
        }
        assert!(
            ensure(&scratch("bad"), "x", Some("file:///etc"))
                .unwrap_err()
                .contains("not a URL gruntas clones from")
        );
    }

    /// FL21: a machine without the repository clones it once, into the
    /// store; the next task reuses that clone and fetches what is new.
    #[test]
    fn fl21_cloned_once_then_reused_and_fetched() {
        LOCAL.with(|l| l.set(true));
        let d = scratch("once");
        let upstream = d.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        run(&upstream, &["init", "-q", "-b", "main"]);
        run(&upstream, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let first = run(&upstream, &["rev-parse", "HEAD"]);
        let root = d.join("worktrees");
        let url = format!("file://{}", upstream.display());
        let clone = ensure_from(&root, "github.com/acme/app", Some(&url)).unwrap();
        assert_eq!(clone, path(&root, "github.com/acme/app"));
        assert!(
            clone.starts_with(root.join(DIR)) && is_clone(&root, &clone),
            "in gruntas's store, never the person's folders"
        );
        assert!(!clone.join("hooks").exists(), "no template, so no hook");
        assert_eq!(
            run(&clone, &["rev-parse", "refs/remotes/origin/main"]),
            first
        );
        std::fs::write(clone.join("kept"), "").unwrap();
        run(&upstream, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let second = run(&upstream, &["rev-parse", "HEAD"]);
        let again = ensure_from(&root, "github.com/acme/app", Some(&url)).unwrap();
        assert_eq!(again, clone, "the same clone");
        assert!(clone.join("kept").exists(), "not made again");
        assert_eq!(
            run(&clone, &["rev-parse", "refs/remotes/origin/main"]),
            second,
            "fetched"
        );
        assert_eq!(
            list(&root),
            [Cloned {
                origin: "github.com/acme/app".into(),
                path: clone.clone(),
                used: list(&root)[0].used
            }]
        );
        assert_eq!(origins(&root, 64), ["github.com/acme/app"]);
        assert_eq!(haves(&clone, 64), std::slice::from_ref(&second));
        // Unused for long, with no worktree: pruned.
        let later = SystemTime::now() + Duration::from_secs((UNUSED_DAYS + 1) * 24 * 60 * 60);
        assert_eq!(
            prune(&root, SystemTime::now()),
            (Vec::new(), Vec::new()),
            "used today"
        );
        assert_eq!(prune(&root, later).0, std::slice::from_ref(&clone));
        assert!(list(&root).is_empty());
    }

    /// FL21: a clone that cannot be fetched fails with git's own reason, and
    /// leaves nothing behind.
    #[test]
    fn fl21_a_clone_that_fails_says_gits_reason() {
        LOCAL.with(|l| l.set(true));
        let d = scratch("fails");
        let root = d.join("worktrees");
        let url = format!("file://{}", d.join("nowhere").display());
        let e = ensure_from(&root, "github.com/acme/gone", Some(&url)).unwrap_err();
        assert!(
            e.starts_with(&format!("git could not clone {url}: "))
                && e.to_lowercase()
                    .contains("does not appear to be a git repository"),
            "{e}"
        );
        assert!(list(&root).is_empty() && !path(&root, "github.com/acme/gone").exists());
        // With no origin: an empty clone, for the history to come later.
        let empty = ensure_from(&root, "local:abc", None).unwrap();
        assert!(haves(&empty, 64).is_empty());
    }
}
