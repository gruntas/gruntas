//! The PR (the Direction spec's D15, U10): as a started session ends done
//! with changes, its branch is pushed to `origin` and a PR titled with the
//! session's title is opened with the person's own `gh` sign-in on this
//! machine. With no sign-in the branch is still pushed, and Done carries
//! the branch and the one command that opens the PR.
//!
//! The PR's body says what was asked and what the agent said it did
//! ([`body`]). Neither it nor the title carries what is private to the
//! person's machines (`crate::private`), and neither notifies anyone.
//!
//! What it never does:
//! - push anything but the session's own branch, to a branch of the same
//!   name on `origin`, never forced, and never the default branch (nor
//!   anything while the default branch is unknown);
//! - commit for the person: changes left uncommitted are said, not pushed;
//! - merge: no `gh pr merge`, no `--auto`;
//! - open a second PR for a branch that has one open (a reply to Done
//!   continued the session, D14): the new commits are pushed, and that PR
//!   is the answer. Only a PR from this repository whose head is the commit
//!   just pushed, or one before it (GitHub moves a PR's head after the
//!   push, not with it), is that PR, never a fork's of the same branch name;
//! - offer the same work twice: a branch whose PR was merged, or closed by
//!   the person, with nothing committed since, is not pushed again;
//! - let `gh` find a repository itself: it runs from an empty directory of
//!   gruntas's, always with `--repo`, and not at all when `origin` is not a
//!   GitHub repository's address.
//!
//! git runs through `gruntas_api::git`: no hooks from the hooks directory
//! or `core.hooksPath`, no fsmonitor or signing. The push adds
//! `--no-verify`, which is what keeps a hook config names (`hook.<name>.*`,
//! git 2.54 and later) from running on it, and no `ext::` transport or
//! submodule recursed into. The rest of the repository's config still applies
//! to the push (`core.sshCommand`, `credential.helper`, `url.*.insteadOf`):
//! on a chat start the sandbox (D13) fences the repository's config from
//! the session. Neither git nor `gh` may prompt: the daemon has nobody to
//! ask.

use crate::private;
use gruntas_client::direction::failure::{Fix, Refusal};
use gruntas_client::direction::hooks::{HeldSession, Pr, PrOpener, SessionEnded, Stands};
use gruntas_client::direction::words;
use gruntas_client::lists::clean;
use gruntas_client::shell::quoted;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The codes of a `Pr::Failed` refusal: beside D18's catalog, as the PR is
/// not a start.
pub mod code {
    /// The branch was not pushed: the push failed, or the branch is the
    /// default branch (or that is unknown), which is never pushed to.
    pub const NOT_PUSHED: &str = "not_pushed";
    /// The session left changes it did not commit.
    pub const UNCOMMITTED: &str = "uncommitted";
    /// Pushed, signed in, and `gh` did not open the PR.
    pub const PR_NOT_OPENED: &str = "pr_not_opened";
    /// Pushed, and `origin` is no GitHub repository `gh` is asked about.
    pub const NOT_GITHUB: &str = "not_github";
}

/// Opens the PR with the `gh` on this machine.
pub struct GhPrOpener {
    gh: PathBuf,
    /// The names no PR says (`private`).
    names: private::Names,
}

impl Default for GhPrOpener {
    fn default() -> Self {
        GhPrOpener::new()
    }
}

impl GhPrOpener {
    /// With the `gh` found now in `PATH`'s absolute directories: never one
    /// in the directory it runs from, which a session could have written.
    /// None found is no sign-in.
    pub fn new() -> GhPrOpener {
        let found = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.is_absolute())
            .map(|d| d.join(if cfg!(windows) { "gh.exe" } else { "gh" }))
            .find(|g| g.is_file());
        GhPrOpener::with_gh(found.unwrap_or_else(|| PathBuf::from("/nonexistent/gh")))
    }

    /// With the `gh` at `gh`: a test's fake.
    pub fn with_gh(gh: impl Into<PathBuf>) -> GhPrOpener {
        GhPrOpener {
            gh: gh.into(),
            names: std::sync::Arc::new(Vec::new),
        }
    }

    /// This opener, whose PRs say none of `names`: the person's machines and
    /// accounts.
    pub fn hiding(mut self, names: private::Names) -> GhPrOpener {
        self.names = names;
        self
    }

    /// `gh` from an empty directory of gruntas's, no repository, so it
    /// finds none and runs no git in the session's. None when it did not
    /// run, or there is no such directory.
    fn gh(&self, args: &[&str]) -> Option<Output> {
        let dir = gruntas_api::git::outside().ok()?;
        let mut c = Command::new(&self.gh);
        c.args(args).current_dir(&dir);
        if let Some(up) = dir.parent() {
            c.env("GIT_CEILING_DIRECTORIES", up);
        }
        for k in [
            "GH_HOST",
            "GH_REPO",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
        ] {
            c.env_remove(k);
        }
        c.env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .ok()
    }

    /// Whether `gh` is signed in for `host`. No `gh` at all is no sign-in.
    fn signed_in(&self, host: &str) -> bool {
        self.gh(&["auth", "status", "--hostname", host])
            .is_some_and(|o| o.status.success())
    }

    /// The PRs of `branch` in `repo` itself, whatever became of them: never a
    /// fork's of the same branch name. None when `gh` did not say.
    fn listed(&self, repo: &str, branch: &str) -> Option<Vec<Listed>> {
        let o = self
            .gh(&[
                "pr",
                "list",
                "--repo",
                repo,
                "--head",
                branch,
                "--state",
                "all",
                "--limit",
                "100",
                "--json",
                "url,isCrossRepository,headRefOid,state",
            ])
            .filter(|o| o.status.success())?;
        let mut all: Vec<Listed> = serde_json::from_slice(&o.stdout).ok()?;
        all.retain(|p| !p.is_cross_repository);
        Some(all)
    }

    /// Opened, titled `title`, saying `body`: its link.
    fn create(&self, target: &Target<'_>, title: &str, body: &str) -> Option<String> {
        let mut args = vec!["pr", "create"];
        for (flag, value) in target.saying(title, body) {
            args.extend([flag, value]);
        }
        let o = self.gh(&args).filter(|o| o.status.success())?;
        link(&o.stdout)
    }

    /// `target`'s PR opened over the branch just pushed at `oid`, for a
    /// session that had none listed.
    fn opened(
        &self,
        target: &Target<'_>,
        dir: &Path,
        oid: &str,
        ended: &SessionEnded,
        held: &HeldSession,
    ) -> Pr {
        let names = (self.names)();
        let public = |s: &str| private::without(s, held, &names);
        let title = public(&words::pr_title(target.title, ended.asked.as_deref()));
        let asked = ended.asked.as_deref().map(public);
        let said = ended.said.as_deref().map(public);
        // A create that failed may have lost to a PR GitHub had not listed
        // yet: one more look before saying it did not open.
        self.create(target, &title, &body(asked.as_deref(), said.as_deref()))
            .or_else(|| open_of(&self.listed(target.repo, target.branch)?, dir, oid))
            .map_or_else(
                || Pr::Failed(not_opened(target.title)),
                |url| Pr::Opened { url },
            )
    }
}

/// A PR `gh pr list --json` lists.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    url: String,
    is_cross_repository: bool,
    head_ref_oid: String,
    /// `OPEN`, `MERGED` or `CLOSED`.
    state: String,
}

/// The link of the PR among `prs` that is open, and whose head is `oid`, the
/// branch's commit in `dir`, or one before it: not one whose head is a
/// commit this branch never had.
fn open_of(prs: &[Listed], dir: &Path, oid: &str) -> Option<String> {
    prs.iter()
        .find(|p| p.state == "OPEN" && had(dir, &p.head_ref_oid, oid))
        .and_then(|p| link(p.url.as_bytes()))
}

/// Where the PR of the branch at `oid` in `dir` stands among `prs`. One open
/// at a commit this branch never had may be someone's push to it: that is
/// not known, rather than none.
fn standing(prs: &[Listed], dir: &Path, oid: &str) -> Stands {
    if let Some(url) = open_of(prs, dir, oid) {
        return Stands::Open { url };
    }
    if prs.iter().any(|p| p.state == "OPEN") {
        return Stands::Unknown;
    }
    prs.iter()
        .find(|p| p.state == "MERGED" && p.head_ref_oid == oid)
        .and_then(|p| link(p.url.as_bytes()))
        .map_or(Stands::None, |url| Stands::Merged { url })
}

/// The most characters of what was asked, and of what the agent said, a
/// PR's body has.
const MAX_BODY_PART: usize = 6000;

/// What the PR says: what was asked, quoted, and what the agent said it did,
/// each already without what is private. Empty when neither is known.
fn body(asked: Option<&str>, said: Option<&str>) -> String {
    let part = |s: Option<&str>| s.map(public_text).filter(|s| !s.is_empty());
    let quoted = |s: String| s.lines().map(|l| format!("> {l}").trim_end().to_string()).collect::<Vec<_>>().join("\n");
    let asked = part(asked).map(|a| format!("**Asked**\n\n{}", quoted(a)));
    let said = part(said).map(|s| format!("**What the agent says it did**\n\n{s}"));
    asked.into_iter().chain(said).collect::<Vec<_>>().join("\n\n")
}

/// `s` as a PR may say it: its lines, without control or invisible
/// characters, held to [`MAX_BODY_PART`]; and outside code, no `@name` that
/// would notify someone, and no comment a reader would not see.
fn public_text(s: &str) -> String {
    let refused = |c: char| c != '\n' && (c.is_control() || gruntas_client::device_chain::refused_in_name(c));
    let kept: String = s.replace("\r\n", "\n").replace('\t', "    ").chars().filter(|c| !refused(*c)).collect();
    let kept = kept.trim();
    let kept = if kept.chars().count() > MAX_BODY_PART { kept.chars().take(MAX_BODY_PART - 1).chain(['…']).collect() } else { kept.to_string() };
    let mut fenced = false;
    let line = |l: &str| {
        let fence = l.trim_start().starts_with("```");
        fenced ^= fence;
        if fence || fenced { l.to_string() } else { quiet_line(l) }
    };
    kept.lines().map(line).collect::<Vec<_>>().join("\n")
}

/// One line outside a code block, for `public_text`: an invisible space
/// after an `@` that starts a name, and a comment's opening shown.
fn quiet_line(l: &str) -> String {
    let mut out = String::with_capacity(l.len());
    // Every other part is a code span; the last one is not when its
    // backtick has no other.
    let parts: Vec<&str> = l.split('`').collect();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('`');
        }
        if i % 2 == 1 && i + 1 < parts.len() {
            out.push_str(part);
        } else {
            out.push_str(&part.replace('@', "@\u{200b}").replace("<!--", "&lt;!--"));
        }
    }
    out
}

/// The commit `dir`'s worktree was made at, when gruntas made it.
fn made_at(dir: &Path) -> Option<String> {
    crate::worktree::manage::read_record(dir.parent()?, dir.file_name()?.to_str()?).map(|r| r.base)
}

/// Whether `head` is `oid`, or a commit before it, by `dir`'s own objects:
/// a PR's head GitHub has not yet moved to the commit pushed.
fn had(dir: &Path, head: &str, oid: &str) -> bool {
    let hex = head.len() >= 40 && head.chars().all(|c| c.is_ascii_hexdigit());
    hex && (head == oid || git_ok(dir, &["merge-base", "--is-ancestor", head, oid]))
}

impl PrOpener for GhPrOpener {
    fn open(&self, ended: &SessionEnded, held: &HeldSession) -> Pr {
        if !ended.wants_pr() {
            return ended.no_pr();
        }
        let dir = Path::new(&held.worktree);
        let title = clean(&held.title);
        let branch = held.branch.as_str();
        if ended.branch != held.branch {
            return Pr::Failed(not_pushed(&title));
        }
        let origin = OriginRepo::read(dir);
        if is_default(branch, origin.default.as_deref()) {
            return Pr::Failed(on_default_branch(&title));
        }
        let (Some(default), Some(url)) = (origin.default.as_deref(), origin.url.as_deref()) else {
            return Pr::Failed(not_pushed(&title));
        };
        let Some(oid) = local_branch(dir, branch) else {
            return Pr::Failed(not_pushed(&title));
        };
        let Some(ahead) = ahead(dir, &oid, default) else {
            return Pr::Failed(not_pushed(&title));
        };
        if dirty(dir) {
            return Pr::Failed(uncommitted(&title));
        }
        if ahead == 0 {
            return Pr::NoChanges;
        }
        let github = origin.repo.as_deref().zip(origin.host.as_deref());
        let signed_in = github.is_some_and(|(_, host)| self.signed_in(host));
        // Looked at before the push, which moves an open one's head.
        let prs = github
            .filter(|_| signed_in)
            .and_then(|(repo, _)| self.listed(repo, branch))
            .unwrap_or_default();
        let open = open_of(&prs, dir, &oid);
        if open.is_none() && prs.iter().any(|p| p.state != "OPEN" && p.head_ref_oid == oid) {
            return Pr::NoChanges;
        }
        let Some(moved) = push(dir, url, &oid, branch) else {
            return Pr::Failed(not_pushed(&title));
        };
        let Some((repo, _)) = github else {
            return Pr::Failed(not_github(&title));
        };
        let target = Target {
            repo,
            branch,
            base: default,
            title: &title,
        };
        match open {
            _ if !signed_in => Pr::NoSignIn {
                branch: branch.into(),
                command: target.command(),
            },
            Some(url) if moved => Pr::Updated { url },
            Some(_) => Pr::NoChanges,
            None => self.opened(&target, dir, &oid, ended, held),
        }
    }

    fn stands(&self, held: &HeldSession) -> Stands {
        let dir = Path::new(&held.worktree);
        if held.worktree.is_empty() || !dir.is_dir() {
            return Stands::Unknown;
        }
        let Some(oid) = local_branch(dir, &held.branch) else {
            return Stands::Unknown;
        };
        // Nothing was ever committed there, so there is no PR to ask about.
        if made_at(dir).as_ref() == Some(&oid) {
            return Stands::None;
        }
        let origin = OriginRepo::read(dir);
        let (Some(repo), Some(host)) = (origin.repo, origin.host) else {
            return Stands::None;
        };
        if !self.signed_in(&host) {
            return Stands::Unknown;
        }
        self.listed(&repo, &held.branch)
            .map_or(Stands::Unknown, |prs| standing(&prs, dir, &oid))
    }
}

/// The PR to open: from `branch` into `base` of `repo`, titled `title`.
struct Target<'a> {
    repo: &'a str,
    branch: &'a str,
    base: &'a str,
    title: &'a str,
}

impl Target<'_> {
    /// `gh pr create`'s flags, each with its value: a value is a value by
    /// its place, whatever it starts with.
    fn saying<'b>(&'b self, title: &'b str, body: &'b str) -> [(&'static str, &'b str); 5] {
        [
            ("--repo", self.repo),
            ("--head", self.branch),
            ("--base", self.base),
            ("--title", title),
            ("--body", body),
        ]
    }

    /// The same for a person to run: the session's own title, and no body, as
    /// it is one line of a message.
    fn pairs(&self) -> [(&'static str, &str); 5] {
        self.saying(self.title, "")
    }

    /// The one command a person runs to open it: `gh pr create`, each value
    /// one shell word (`shell::quoted`), as the title is a person's
    /// sentence, and on a chat start an unsigned one.
    fn command(&self) -> String {
        let words: Vec<String> = self
            .pairs()
            .iter()
            .map(|(flag, value)| format!("{flag} {}", quoted(value)))
            .collect();
        format!("gh pr create {}", words.join(" "))
    }
}

/// The repository `origin` names: its `gh` `--repo` (`host/owner/repo`,
/// so no `GH_HOST` moves it) and host, read from
/// `remote.origin.url` as written, and its default branch.
#[derive(Debug, Default, PartialEq, Eq)]
struct OriginRepo {
    /// `remote.origin.url`, what is pushed to.
    url: Option<String>,
    /// `host/owner/repo`.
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
            url: url.filter(|u| !u.is_empty() && !u.starts_with('-')),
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
    let repo = format!("{host}/{path}");
    Some((host, repo))
}

/// The default branch's name on `origin`: what `origin/HEAD` points at,
/// else `main` or `master` when `origin` has it.
fn default_branch(dir: &Path) -> Option<String> {
    if let Some(head) = git_read(
        dir,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    ) && let Some(name) = head.strip_prefix("refs/remotes/origin/")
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

/// The commit of local branch `branch`, when that is a valid branch name.
fn local_branch(dir: &Path, branch: &str) -> Option<String> {
    if branch.starts_with('-') || !git_ok(dir, &["check-ref-format", "--branch", branch]) {
        return None;
    }
    git_read(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
    .filter(|oid| oid.len() >= 40 && oid.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The commits `oid` has that `origin`'s default branch has not.
fn ahead(dir: &Path, oid: &str, default: &str) -> Option<usize> {
    git_read(
        dir,
        &[
            "rev-list",
            "--count",
            oid,
            &format!("^refs/remotes/origin/{default}"),
        ],
    )?
    .parse()
    .ok()
}

/// Whether anything there is uncommitted. No nested repository is looked
/// into: git would run a filter named by the config of one that a session's
/// command made.
fn dirty(dir: &Path) -> bool {
    git_read(dir, &["status", "--porcelain", "--ignore-submodules=dirty"]).is_some_and(|s| !s.is_empty())
}

/// Commit `oid`, `branch`'s, pushed to the branch of its name at `url`,
/// `origin`'s: an explicit refspec without `+`, so never forced and never
/// another branch, and the commit `gh`'s PR is matched against. To the URL
/// read, not to `origin`, so no `pushurl` or `receivepack` of the
/// remote's applies; no `ext::` transport, signed push or submodule. Whether
/// it moved that branch, which one already there does not; none when it
/// failed.
fn push(dir: &Path, url: &str, oid: &str, branch: &str) -> Option<bool> {
    let spec = format!("{oid}:refs/heads/{branch}");
    let mut c = gruntas_api::git::command(dir).ok()?;
    quiet(&mut c);
    c.args([
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "push.gpgSign=false",
        "-c",
        "push.recurseSubmodules=no",
        "-c",
        "submodule.recurse=false",
        "push",
        "--porcelain",
        "--no-verify",
        "--",
        url,
        &spec,
    ])
    .stderr(Stdio::null());
    let o = c.output().ok().filter(|o| o.status.success())?;
    // `<flag>\t<from>:<to>\t<what>`: a space for one moved on, `*` for a new
    // one, `=` for one that was there already.
    let to = format!(":refs/heads/{branch}");
    Some(String::from_utf8_lossy(&o.stdout).lines().any(|l| {
        let mut f = l.split('\t');
        matches!(f.next(), Some(" " | "*")) && f.next().is_some_and(|r| r.ends_with(&to))
    }))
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
        format!("{title} finished, and its branch did not push"),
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

/// `title`'s branch is pushed, and `origin` is not a GitHub repository's
/// address `gh` is asked about, so no PR.
pub fn not_github(title: &str) -> Refusal {
    refusal(
        code::NOT_GITHUB,
        format!("{title} is pushed, and not to GitHub, so no PR"),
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
