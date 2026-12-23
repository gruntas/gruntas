//! git as gruntas runs it, the one place a git process is made. A repository
//! is a directory the person may not trust, and git runs some commands on
//! its own. Three are turned off for every call gruntas makes: hooks (looked
//! for in an empty directory of gruntas's instead, `<home>/no-hooks`, which
//! works on Windows as `/dev/null` does not), `core.fsmonitor`, and commit
//! and tag signing (gruntas's own commits need none, and with stdin closed a
//! pinentry could only hang). Filters a checkout maps files to — git-lfs's
//! smudge, say — still run, deliberately: a checkout without them is wrong,
//! and their commands come from config, not from the repository's files.
//! An agent's own `git` through the bash tool is the sandbox's business,
//! not this.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// git in `dir`, with hooks, fsmonitor and signing off. For a call that
/// writes (a commit, a checkout, `worktree add`). An error when gruntas has
/// no empty directory to offer git as hooks: then nothing is run.
pub fn command(dir: &Path) -> std::io::Result<Command> {
    let mut hooks = OsString::from("core.hooksPath=");
    hooks.push(no_hooks()?);
    let mut c = Command::new("git");
    c.arg("-c").arg(hooks);
    // Hooks a config names (`hook.<name>.command`), which git runs besides
    // the hooks directory's: each event's switched off.
    for event in HOOK_EVENTS {
        c.arg("-c").arg(format!("hook.{event}.enabled=false"));
    }
    c.args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "tag.gpgSign=false",
    ]);
    c.current_dir(dir).stdin(Stdio::null());
    Ok(c)
}

/// Every event git runs hooks on (githooks(5)).
const HOOK_EVENTS: [&str; 28] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "fsmonitor-watchman",
    "p4-changelist",
    "p4-prepare-changelist",
    "p4-post-changelist",
    "p4-pre-submit",
    "post-index-change",
];

/// `command` for a call that only reads: no optional locks either, so a
/// lookup never rewrites the index under a git the person is running.
pub fn query(dir: &Path) -> std::io::Result<Command> {
    let mut c = command(dir)?;
    c.arg("--no-optional-locks");
    Ok(c)
}

/// git in a repository another person's work could have written — a
/// teammate's task's repository of its own, whose config, hooks, `.git`
/// file and `commondir` the task could have set (the clusters spec's
/// sandbox decision) — for a call that reads or changes refs and objects
/// only, never a working tree's files (those through `Sealed`): its git
/// directory `gitdir` (a worktree's own, or `common`) and `common` named,
/// never found through a file the task could have written, and nothing its
/// config could name run (`seal`). Run in `common`, bare whatever its
/// config says, with a working tree that is never there (in the empty
/// hooks directory): a call that would read one fails rather than read
/// files with the repository's filters.
pub fn foreign(gitdir: &Path, common: &Path) -> std::io::Result<Command> {
    let nowhere = no_hooks()?.join("no-working-tree");
    let mut c = command(common)?;
    seal(&mut c);
    c.args(["-c", "core.bare=true"]);
    c.env("GIT_DIR", gitdir)
        .env("GIT_COMMON_DIR", common)
        .env("GIT_WORK_TREE", nowhere);
    Ok(c)
}

/// What `foreign` and `Sealed` hold every call to: none of this process's
/// `GIT_*` variables (an outer git's `GIT_CONFIG_PARAMETERS`,
/// `GIT_EXTERNAL_DIFF`), no system or global config, nothing fetched — no
/// transport at all, so no `core.sshCommand`, `remote.*.uploadpack` or
/// `ext::` command — and no command a repository's config could name for
/// what such a call does besides the hooks, fsmonitor and signing `command`
/// switches off: an external diff, a pager or editor, a signature check, an
/// automatic gc, a submodule recursed into. Filters and diff drivers, named
/// freely, are not reachable by name: a call reading a working tree's
/// files is `Sealed`'s, whose config has none.
fn seal(c: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            c.env_remove(k);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    c.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    c.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    c.env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", ":")
        .env("GIT_SEQUENCE_EDITOR", ":");
    // Nor the person's own ignore file, which git reads by default without
    // any config: a file it names would be missing from what is read.
    c.arg("-c")
        .arg(format!("core.attributesFile={null}"))
        .arg("-c")
        .arg(format!("core.excludesFile={null}"));
    c.args([
        "-c",
        "diff.external=",
        "-c",
        "log.showSignature=false",
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "-c",
        "submodule.recurse=false",
        "-c",
        "core.splitIndex=false",
        "-c",
        "core.untrackedCache=false",
    ]);
}

/// The working tree `top` of a repository another person's work could have
/// written (`foreign`), seen through a git directory of gruntas's own:
/// made under gruntas's home — out of a teammate's task's reach — with a
/// config of gruntas's, holding only what git needs to read it (its format,
/// and how the file system treats names and modes) from the repository's,
/// and links to the repository's objects, refs and shallow boundary. So no
/// filter, diff driver, hook, include or `core.worktree` of the
/// repository's, nor its `info/attributes`, is read, whatever the task
/// wrote, and while it writes; and no `.git` file or `commondir` leads git
/// elsewhere. Its own git directory `gitdir` is read for HEAD and index
/// alone; none (one git no longer knows) reads neither: name the revisions.
/// Removed when dropped. For reading a working tree's files (`status`,
/// `add` into a scratch index) and writing objects; refs are changed
/// through `foreign`.
#[derive(Debug)]
pub struct Sealed {
    view: PathBuf,
    gitdir: Option<PathBuf>,
    top: PathBuf,
}

impl Sealed {
    /// The view of `common`'s working tree `top`, its own git directory
    /// `gitdir`. An error when gruntas has no home to make it in.
    pub fn new(common: &Path, gitdir: Option<&Path>, top: &Path) -> std::io::Result<Sealed> {
        let home = crate::home::get().map_err(|e| std::io::Error::other(e.to_string()))?;
        let dir = home.join(SEALED);
        crate::home::make(&dir).map_err(std::io::Error::other)?;
        let view = made(&dir, "view")?;
        let sealed = Sealed {
            view,
            gitdir: gitdir.map(Path::to_path_buf),
            top: top.to_path_buf(),
        };
        sealed.fill(common)?;
        Ok(sealed)
    }

    fn fill(&self, common: &Path) -> std::io::Result<()> {
        let out = command(common)
            .map(|mut c| {
                seal(&mut c);
                c.args(["config", "--no-includes", "-z", "--file"])
                    .arg(common.join("config"))
                    .args(["--get-regexp", KEPT]);
                c
            })?
            .output()?;
        // 1 is no such key.
        if !matches!(out.status.code(), Some(0 | 1)) {
            return Err(std::io::Error::other(format!(
                "git config: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let mut config = String::from("[core]\n\tbare = false\n");
        let mut extensions = String::new();
        let mut version = "0";
        for entry in out.stdout.split(|b| *b == 0) {
            let entry = String::from_utf8_lossy(entry);
            let Some((key, value)) = entry.split_once('\n') else {
                continue;
            };
            let key = key.to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            match key.strip_prefix("extensions.") {
                Some(name)
                    if matches!(
                        (name, value.as_str()),
                        ("objectformat", "sha1" | "sha256") | ("refstorage", "files" | "reftable")
                    ) =>
                {
                    extensions.push_str(&format!("\t{name} = {value}\n"));
                    version = "1";
                }
                Some(_) => {}
                None if matches!(value.as_str(), "true" | "false") => {
                    if let Some(name) = key.strip_prefix("core.") {
                        config.push_str(&format!("\t{name} = {value}\n"));
                    }
                }
                None => {}
            }
        }
        config.push_str(&format!("\trepositoryformatversion = {version}\n"));
        if !extensions.is_empty() {
            config.push_str("[extensions]\n");
            config.push_str(&extensions);
        }
        std::fs::write(self.view.join("config"), config)?;
        // HEAD only for git to take this for a git directory: an unborn
        // branch, as a worktree's own HEAD is read instead.
        std::fs::write(self.view.join("HEAD"), "ref: refs/heads/gruntas-sealed\n")?;
        for name in ["objects", "refs", "packed-refs", "shallow", "reftable"] {
            link(&common.join(name), &self.view.join(name))?;
        }
        Ok(())
    }

    /// git in the working tree, sealed: for a call that writes objects or a
    /// scratch index (`GIT_INDEX_FILE`), never a ref.
    pub fn command(&self) -> std::io::Result<Command> {
        let mut c = command(&self.top)?;
        seal(&mut c);
        c.env("GIT_DIR", self.gitdir.as_deref().unwrap_or(&self.view))
            .env("GIT_COMMON_DIR", &self.view)
            .env("GIT_WORK_TREE", &self.top);
        Ok(c)
    }

    /// `command` for a call that only reads.
    pub fn query(&self) -> std::io::Result<Command> {
        let mut c = self.command()?;
        c.arg("--no-optional-locks");
        Ok(c)
    }
}

impl Drop for Sealed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.view);
    }
}

/// Where in gruntas's home `Sealed` makes its views.
pub const SEALED: &str = "sealed";

/// The keys of a repository's config `Sealed` keeps, when they hold a
/// value it knows: booleans of `core`'s, and the two extensions that say
/// how its objects and refs are stored.
const KEPT: &str = r"^(core\.(filemode|symlinks|ignorecase|precomposeunicode)|extensions\.(objectformat|refstorage))$";

/// A symlink at `at` to `to`, whether `to` is there yet or not.
#[cfg(unix)]
fn link(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

/// Off unix a teammate's task is never hosted, so nothing is sealed.
#[cfg(not(unix))]
fn link(_to: &Path, _at: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other(
        "a sealed repository is made only on unix",
    ))
}

/// An empty directory of gruntas's that is no repository, for a program
/// that would otherwise find one from where it runs (`gh`): the one hooks
/// are looked for in, judged again on every call.
pub fn outside() -> std::io::Result<PathBuf> {
    no_hooks()
}

/// A fallback made by this process, for when the home's will not do.
static FRESH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The empty directory hooks are looked for in, judged again on every call:
/// a file put there since would run as a hook.
fn no_hooks() -> std::io::Result<PathBuf> {
    let home = crate::home::get().ok();
    let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
    pick(home.as_deref(), &std::env::temp_dir(), &mut fresh)
}

/// `<home>/no-hooks` when it is gruntas's own and empty. Else — no home, a
/// home on a read-only disk, one with something in its `no-hooks` — the
/// same held to `tmp/gruntas-no-hooks-<uid>`, one name per user so processes
/// without a home share it rather than leave one each. When that is
/// refused too (another user's, something in it), a directory this
/// process made itself under a new name, so nothing can be waiting in it;
/// another when that one has filled. Never a path gruntas did not make:
/// `/dev/null` is a directory anyone may create on a Windows drive.
fn pick(home: Option<&Path>, tmp: &Path, fresh: &mut Option<PathBuf>) -> std::io::Result<PathBuf> {
    let shared = shared(tmp);
    if let Some(d) = home
        .map(|h| h.join(crate::home::NO_HOOKS))
        .into_iter()
        .chain(shared)
        .find(|d| empty(d))
    {
        return Ok(d);
    }
    if let Some(d) = fresh.as_ref().filter(|d| empty(d)) {
        return Ok(d.clone());
    }
    let d = made(tmp, "gruntas-no-hooks")?;
    *fresh = Some(d.clone());
    Ok(d)
}

/// The shared fallback, named for the uid. Only on Unix, where `make`
/// checks the owner: on Windows it does not, and a `TEMP` other users can
/// write to would let one of them plant the directory, so each process
/// makes its own there.
#[cfg(unix)]
fn shared(tmp: &Path) -> Option<PathBuf> {
    // SAFETY: getuid has no preconditions and cannot fail.
    Some(tmp.join(format!("gruntas-no-hooks-{}", unsafe { libc::getuid() })))
}

#[cfg(not(unix))]
fn shared(_tmp: &Path) -> Option<PathBuf> {
    None
}

/// Whether `d` is a directory of gruntas's own (made when missing) with
/// nothing in it.
fn empty(d: &Path) -> bool {
    crate::home::make(d).is_ok() && std::fs::read_dir(d).is_ok_and(|mut e| e.next().is_none())
}

/// A new `0700` directory in `tmp`, named from `prefix`, made by this call
/// and no one else's: creating one that exists fails, and a new name is
/// tried.
fn made(tmp: &Path, prefix: &str) -> std::io::Result<PathBuf> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    for attempt in 0..100u32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let d = tmp.join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            nanos.wrapping_add(attempt.wrapping_mul(7919))
        ));
        match b.create(&d) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other(format!(
        "could not make a directory in {}",
        tmp.display()
    )))
}

/// The common git directory of the repository `dir` is in, by walking up
/// for `.git` and following a linked worktree's `gitdir:` and its
/// `commondir` (projects D3, D13), reading files only: no git runs. None
/// outside git. The resolver's (`gruntas_client::project::common_dir`),
/// here so the session store, which links no resolver, records it too.
pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    // As gruntas-client's `project::locate` finds it, so a stored directory
    // and a live resolution name the same one.
    let mut at = dir.canonicalize().ok()?;
    loop {
        let dot = at.join(".git");
        if dot.is_dir() {
            // A `.git` that is a link is read where it leads.
            return dot.canonicalize().ok();
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let gitdir = at.join(text.lines().next()?.trim().strip_prefix("gitdir:")?.trim());
            // Canonical: `<repo>/.git/worktrees/<name>/../..` stops resolving
            // once `git worktree remove` deletes `<name>`, and a session
            // store keeps what it read after the worktree is gone. None when
            // its main checkout is gone, so what was stored is kept.
            let common = match std::fs::read_to_string(gitdir.join("commondir")) {
                Ok(c) => gitdir.join(c.trim()),
                Err(_) => gitdir,
            };
            return common
                .canonicalize()
                .ok()
                .filter(|c| c.join("config").is_file());
        }
        // A bare repository, or the inside of a git directory.
        if at.join("HEAD").is_file() && at.join("objects").is_dir() && at.join("refs").is_dir() {
            return Some(at);
        }
        if !at.pop() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A repository's hooks touch a marker: a plain git commit runs them,
    /// gruntas's commit and checkout run neither, and do what they were
    /// asked.
    #[test]
    #[cfg(unix)]
    fn a_repositorys_hooks_never_run_from_gruntas_git() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("hooks");
        if !Command::new("git")
            .args(["init", "-q"])
            .current_dir(&d)
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!("git is not installed: skipping");
            return;
        }
        let marker = d.join("hook-ran");
        for hook in ["post-checkout", "pre-commit"] {
            let p = d.join(".git/hooks").join(hook);
            std::fs::write(&p, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
        // The person's own config could move the hooks or want a signature.
        let plain = Command::new("git")
            .args(id)
            .args([
                "-c",
                "core.hooksPath=.git/hooks",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "plain",
            ])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&d)
            .status()
            .unwrap();
        assert!(plain.success() && marker.exists(), "the hooks would run");
        std::fs::remove_file(&marker).unwrap();

        let run = |args: &[&str]| command(&d).unwrap().args(id).args(args).output().unwrap();
        let out = run(&["commit", "-q", "--allow-empty", "-m", "x"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = run(&["checkout", "-q", "-b", "other"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!marker.exists(), "a hook ran");
        let head = query(&d)
            .unwrap()
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "other");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The home's directory while it is empty and gruntas's own; else one
    /// this process made, and a new one once that has something in it.
    #[test]
    #[cfg(unix)]
    fn hooks_are_looked_for_only_where_nothing_can_be_waiting() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("pick");
        let (home, tmp) = (d.join("home"), d.join("tmp"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&tmp).unwrap();
        let mut fresh = None;
        let own = pick(Some(&home), &tmp, &mut fresh).unwrap();
        assert_eq!(own, home.join("no-hooks"));
        assert_eq!(
            std::fs::metadata(&own).unwrap().permissions().mode() & 0o777,
            0o700
        );

        std::fs::write(own.join("post-checkout"), "#!/bin/sh\n").unwrap();
        let shared = pick(Some(&home), &tmp, &mut fresh).unwrap();
        assert_eq!(Some(&shared), super::shared(&tmp).as_ref());
        assert_eq!(
            std::fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            pick(None, &tmp, &mut fresh).unwrap(),
            shared,
            "the same one, while empty"
        );
        std::fs::write(shared.join("pre-commit"), "#!/bin/sh\n").unwrap();
        let first = pick(None, &tmp, &mut fresh).unwrap();
        assert!(
            first != shared && first.starts_with(&tmp),
            "{}",
            first.display()
        );
        assert_eq!(
            pick(None, &tmp, &mut fresh).unwrap(),
            first,
            "the same one, while empty"
        );
        std::fs::write(first.join("pre-commit"), "#!/bin/sh\n").unwrap();
        let second = pick(None, &tmp, &mut fresh).unwrap();
        assert!(second != first && second.starts_with(&tmp));

        // A symlink in the home's place leads somewhere else: not used.
        std::fs::remove_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(&tmp, &own).unwrap();
        assert_eq!(pick(Some(&home), &tmp, &mut fresh).unwrap(), second);
        // Nowhere to make one: an error, not a path gruntas did not make.
        std::fs::write(second.join("x"), "").unwrap();
        assert!(pick(None, &d.join("gone"), &mut fresh).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Every git process the workspace makes is made by `command`: a new
    /// `Command::new("git")` anywhere else, tests apart, fails here.
    #[test]
    fn no_git_is_run_but_through_this_module() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap();
        let needles = [
            concat!("Command::new(", "\"git\")"),
            concat!("Command::new(", "\"git.exe\")"),
        ];
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    // A crate's integration tests are tests; dot-directories
                    // (.git, an agent's worktrees) are not this checkout's.
                    let tests = name == "tests"
                        && std::fs::read_to_string(dir.join("Cargo.toml"))
                            .is_ok_and(|t| t.contains("[package]"));
                    if !tests
                        && name != "target"
                        && name != "node_modules"
                        && !name.to_string_lossy().starts_with('.')
                    {
                        stack.push(p);
                    }
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let src = outside_tests(&std::fs::read_to_string(&p).unwrap());
                    let n: usize = needles.iter().map(|n| src.matches(n).count()).sum();
                    if n > usize::from(p.ends_with("gruntas-api/src/git.rs")) {
                        found.push(p.display().to_string());
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "git run other than through gruntas_api::git: {found:?}"
        );
    }

    /// A source file with its `#[cfg(test)] mod … { … }` blocks taken out.
    /// PJ06: the common directory as the project resolver locates it —
    /// through a linked `.git`, a bare repository's own, and none for a
    /// worktree whose main checkout is gone, so the store keeps what it had.
    #[cfg(unix)]
    #[test]
    fn common_dir_as_the_resolver_locates_it() {
        let d = scratch("common").canonicalize().unwrap();
        let real = d.join("real");
        std::fs::create_dir_all(real.join("worktrees/wt")).unwrap();
        std::fs::write(real.join("config"), "[core]\n").unwrap();
        std::fs::write(real.join("worktrees/wt/commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(d.join("main")).unwrap();
        std::os::unix::fs::symlink(&real, d.join("main/.git")).unwrap();
        assert_eq!(
            common_dir(&d.join("main")),
            Some(real.clone()),
            "a linked .git, where it leads"
        );
        std::fs::create_dir_all(d.join("wt")).unwrap();
        std::fs::write(
            d.join("wt/.git"),
            format!("gitdir: {}\n", real.join("worktrees/wt").display()),
        )
        .unwrap();
        assert_eq!(common_dir(&d.join("wt")), Some(real.clone()));
        std::fs::remove_dir_all(&real).unwrap();
        assert_eq!(common_dir(&d.join("wt")), None, "its main checkout gone");
        let bare = d.join("outer/x.git");
        std::fs::create_dir_all(bare.join("objects")).unwrap();
        std::fs::create_dir_all(bare.join("refs")).unwrap();
        std::fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(d.join("outer/.git")).unwrap();
        assert_eq!(
            common_dir(&bare),
            Some(bare.clone()),
            "a bare repository's own, not the one around it"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    fn outside_tests(src: &str) -> String {
        let mut out = String::new();
        let mut lines = src.lines().peekable();
        while let Some(l) = lines.next() {
            if l == "#[cfg(test)]"
                && lines
                    .peek()
                    .is_some_and(|n| n.split_whitespace().any(|w| w == "mod") && n.ends_with('{'))
            {
                lines.by_ref().find(|n| *n == "}");
                continue;
            }
            out.push_str(l);
            out.push('\n');
        }
        out
    }
}
