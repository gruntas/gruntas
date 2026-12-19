//! The PR (the Direction spec's D15, U10): as a started session ends done
//! with changes, its branch is pushed to `origin` and a PR titled with the
//! session's title is opened with the person's own `gh` sign-in on this
//! machine. With no sign-in the branch is still pushed, and Done carries
//! the branch and the one command that opens the PR.
//!
//! What it never does:
//! - push anything but the session's own branch, to a branch of the same
//!   name on `origin`, never forced, and never the default branch;
//! - merge: no `gh pr merge`, no `--auto`;
//! - open a second PR for a branch that has one open (a reply to Done
//!   continued the session, D14): the new commits are pushed, and that PR
//!   is the answer.
//!
//! git runs through `gruntas_api::git` (no hooks, so nothing the session
//! wrote into the repository runs on push), and neither git nor `gh` may
//! prompt: the daemon has nobody to ask.

use gruntas_client::direction::failure::{Fix, Refusal};
use gruntas_client::direction::hooks::{HeldSession, Pr, PrOpener, SessionEnded};
use gruntas_client::lists::clean;
use gruntas_client::shell::quoted;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The codes of a `Pr::Failed` refusal: beside D18's catalog, as the PR is
/// not a start.
pub mod code {
    /// The branch was not pushed: the push failed, or the branch is the
    /// default branch, which is never pushed to.
    pub const NOT_PUSHED: &str = "not_pushed";
    /// The session left changes it did not commit, and nothing else.
    pub const UNCOMMITTED: &str = "uncommitted";
    /// Pushed, signed in, and `gh` did not open the PR.
    pub const PR_NOT_OPENED: &str = "pr_not_opened";
}

/// Opens the PR with the `gh` on this machine.
pub struct GhPrOpener {
    gh: PathBuf,
}

impl Default for GhPrOpener {
    fn default() -> Self {
        GhPrOpener::new()
    }
}

impl GhPrOpener {
    /// With the `gh` on `PATH`.
    pub fn new() -> GhPrOpener {
        GhPrOpener::with_gh("gh")
    }

    /// With the `gh` at `gh`: a test's fake.
    pub fn with_gh(gh: impl Into<PathBuf>) -> GhPrOpener {
        GhPrOpener { gh: gh.into() }
    }

    fn gh(&self, dir: &Path, args: &[&str]) -> Option<Output> {
        Command::new(&self.gh)
            .args(args)
            .current_dir(dir)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .ok()
    }

    /// Whether `gh` is signed in for `host` (any host when unknown). No
    /// `gh` at all is no sign-in.
    fn signed_in(&self, dir: &Path, host: Option<&str>) -> bool {
        let mut args = vec!["auth", "status"];
        if let Some(h) = host {
            args.extend(["--hostname", h]);
        }
        self.gh(dir, &args).is_some_and(|o| o.status.success())
    }

    /// The link of the PR open from `branch`, if one is.
    fn existing(&self, dir: &Path, target: &Target<'_>) -> Option<String> {
        let mut args = vec!["pr", "list"];
        target.repo_args(&mut args);
        args.extend([
            "--head",
            target.branch,
            "--state",
            "open",
            "--json",
            "url",
            "--jq",
            ".[0].url // \"\"",
        ]);
        let o = self.gh(dir, &args).filter(|o| o.status.success())?;
        link(&o.stdout)
    }

    fn create(&self, dir: &Path, target: &Target<'_>) -> Option<String> {
        let mut args = vec!["pr", "create"];
        target.create_args(&mut args);
        let o = self.gh(dir, &args).filter(|o| o.status.success())?;
        link(&o.stdout)
    }
}

impl PrOpener for GhPrOpener {
    fn open(&self, ended: &SessionEnded, held: &HeldSession) -> Pr {
        if !ended.wants_pr() {
            return ended.no_pr();
        }
        let dir = Path::new(&held.worktree);
        let title = clean(&held.title);
        let branch = held.branch.as_str();
        let origin = OriginRepo::read(dir);
        if is_default(branch, origin.default.as_deref()) {
            return Pr::Failed(on_default_branch(&title));
        }
        if !local_branch(dir, branch) {
            return Pr::Failed(not_pushed(&title));
        }
        if ahead(dir, branch, origin.default.as_deref()) == Some(0) {
            return if dirty(dir) {
                Pr::Failed(uncommitted(&title))
            } else {
                Pr::NoChanges
            };
        }
        if !push(dir, branch) {
            return Pr::Failed(not_pushed(&title));
        }
        let target = Target {
            repo: origin.repo.as_deref(),
            branch,
            base: origin.default.as_deref(),
            title: &title,
        };
        if !self.signed_in(dir, origin.host.as_deref()) {
            return Pr::NoSignIn {
                branch: branch.into(),
                command: target.command(),
            };
        }
        if let Some(url) = self.existing(dir, &target) {
            return Pr::Opened { url };
        }
        match self.create(dir, &target) {
            Some(url) => Pr::Opened { url },
            None => Pr::Failed(not_opened(&title)),
        }
    }
}

/// The PR to open: from `branch` into `base` of `repo`, titled `title`.
/// `repo` and `base` are left to `gh` when unknown.
struct Target<'a> {
    repo: Option<&'a str>,
    branch: &'a str,
    base: Option<&'a str>,
    title: &'a str,
}

impl<'a> Target<'a> {
    fn repo_args(&self, args: &mut Vec<&'a str>) {
        if let Some(r) = self.repo {
            args.extend(["--repo", r]);
        }
    }

    fn create_args(&self, args: &mut Vec<&'a str>) {
        self.repo_args(args);
        args.extend(["--head", self.branch]);
        if let Some(b) = self.base {
            args.extend(["--base", b]);
        }
        args.extend(["--title", self.title, "--body", ""]);
    }

    /// The one command a person runs to open it: `gh pr create`, each value
    /// one shell word (`shell::quoted`), as the title is a person's
    /// sentence, and on a chat start an unsigned one.
    fn command(&self) -> String {
        let mut args = Vec::new();
        self.create_args(&mut args);
        let flag = |a: &str| a.starts_with("--");
        let words: Vec<String> = args
            .iter()
            .map(|a| if flag(a) { a.to_string() } else { quoted(a) })
            .collect();
        format!("gh pr create {}", words.join(" "))
    }
}

/// The repository `origin` names: its `gh` `--repo` and host, read from
/// `remote.origin.url` as written, and its default branch.
#[derive(Debug, Default, PartialEq, Eq)]
struct OriginRepo {
    /// `owner/repo` on github.com, else `host/owner/repo`.
    repo: Option<String>,
    host: Option<String>,
    default: Option<String>,
}

impl OriginRepo {
    fn read(dir: &Path) -> OriginRepo {
        let url = git_read(dir, &["config", "--get", "remote.origin.url"]);
        let (host, repo) = url
            .as_deref()
            .and_then(slug)
            .map(|(h, r)| (Some(h), Some(r)))
            .unwrap_or_default();
        OriginRepo {
            repo,
            host,
            default: default_branch(dir),
        }
    }
}

/// `url`'s host and its `gh` `--repo`, for the forms a GitHub remote takes:
/// `git@host:owner/repo.git`, `ssh://git@host/owner/repo.git` and
/// `https://host/owner/repo.git`. None for anything else, a local path
/// among them, so nothing unexpected becomes a flag's value.
fn slug(url: &str) -> Option<(String, String)> {
    let rest = if let Some(r) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://"))
    {
        let r = r.split_once('@').map_or(r, |(_, h)| h);
        let (host, path) = r.split_once('/')?;
        (host.split(':').next()?.to_string(), path.to_string())
    } else {
        let (user_host, path) = url.split_once(':')?;
        let host = user_host.split_once('@').map_or(user_host, |(_, h)| h);
        (host.to_string(), path.to_string())
    };
    let (host, path) = rest;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let parts: Vec<&str> = path.split('/').collect();
    let plain = |s: &str| {
        !s.is_empty()
            && !s.starts_with(['-', '.'])
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if parts.len() != 2 || !parts.iter().all(|p| plain(p)) || !plain(&host) {
        return None;
    }
    let repo = if host == "github.com" {
        path.to_string()
    } else {
        format!("{host}/{path}")
    };
    Some((host, repo))
}

/// The default branch's name on `origin`: what `origin/HEAD` points at,
/// else `main` or `master` when `origin` has it.
fn default_branch(dir: &Path) -> Option<String> {
    if let Some(head) = git_read(dir, &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
        && let Some(name) = head.strip_prefix("refs/remotes/origin/")
    {
        return Some(name.to_string());
    }
    ["main", "master"]
        .into_iter()
        .find(|b| {
            git_read(
                dir,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/remotes/origin/{b}^{{commit}}"),
                ],
            )
            .is_some()
        })
        .map(str::to_string)
}

/// Whether `branch` is the default branch, or `main` or `master` whatever
/// `origin` says: never pushed to.
fn is_default(branch: &str, default: Option<&str>) -> bool {
    ["main", "master", "HEAD"].contains(&branch) || Some(branch) == default
}

/// Whether `branch` is a valid name of a local branch.
fn local_branch(dir: &Path, branch: &str) -> bool {
    !branch.starts_with('-')
        && git_ok(dir, &["check-ref-format", "--branch", branch])
        && git_read(
            dir,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}^{{commit}}"),
            ],
        )
        .is_some()
}

/// The commits `branch` has that `origin`'s default branch has not, when
/// both are known.
fn ahead(dir: &Path, branch: &str, default: Option<&str>) -> Option<usize> {
    let default = default?;
    git_read(
        dir,
        &[
            "rev-list",
            "--count",
            &format!("refs/heads/{branch}"),
            &format!("^refs/remotes/origin/{default}"),
        ],
    )?
    .parse()
    .ok()
}

fn dirty(dir: &Path) -> bool {
    git_read(dir, &["status", "--porcelain"]).is_some_and(|s| !s.is_empty())
}

/// `branch` pushed to the branch of its name on `origin`: an explicit
/// refspec without `+`, so never forced and never another branch.
fn push(dir: &Path, branch: &str) -> bool {
    let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let Ok(mut c) = gruntas_api::git::command(dir) else {
        return false;
    };
    quiet(&mut c);
    c.args(["push", "--quiet", "origin", &spec])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c.status().is_ok_and(|s| s.success())
}

/// git and its credential helpers asking nobody.
fn quiet(c: &mut Command) {
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GCM_INTERACTIVE", "never");
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    gruntas_api::git::query(dir).is_ok_and(|mut c| {
        c.args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

fn git_read(dir: &Path, args: &[&str]) -> Option<String> {
    let o = gruntas_api::git::query(dir)
        .ok()?
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The last line of `gh`'s output, when it is a link.
fn link(stdout: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stdout);
    let last = text.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    (last.starts_with("https://") && !last.contains(char::is_whitespace)).then(|| last.to_string())
}

fn refusal(code: &str, line: String, label: &str, command: String) -> Refusal {
    Refusal {
        code: code.into(),
        line,
        fix: Fix {
            label: label.into(),
            command,
        },
    }
}

fn attach(title: &str) -> String {
    format!(
        "gruntas sessions attach {}",
        gruntas_client::shell::operand(title)
    )
}

/// `title`'s branch was not pushed.
pub fn not_pushed(title: &str) -> Refusal {
    refusal(
        code::NOT_PUSHED,
        format!("{title} is done, and its branch did not push"),
        "Pick it up again",
        attach(title),
    )
}

/// `title` is on the default branch, which the PR never pushes to.
pub fn on_default_branch(title: &str) -> Refusal {
    refusal(
        code::NOT_PUSHED,
        format!("{title} is on the default branch, so no PR"),
        "Pick it up again",
        attach(title),
    )
}

/// `title` left changes and no commit.
pub fn uncommitted(title: &str) -> Refusal {
    refusal(
        code::UNCOMMITTED,
        format!("{title} left changes it did not commit"),
        "Pick it up again",
        attach(title),
    )
}

/// `title`'s branch is pushed, and `gh` did not open its PR. The fix is
/// the session, not `gh pr create`: that command is wider than an error
/// screen's line (`Pr::NoSignIn` carries it, for a screen that shows it on
/// a line of its own).
pub fn not_opened(title: &str) -> Refusal {
    refusal(
        code::PR_NOT_OPENED,
        format!("{title} is pushed, and its PR did not open"),
        "Pick it up again",
        attach(title),
    )
}

#[cfg(all(test, unix))]
mod tests;
