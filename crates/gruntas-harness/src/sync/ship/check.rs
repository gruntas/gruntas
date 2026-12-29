//! The check command's run (OC12): what makes a missing required check pass
//! before a ship merges (`crate::ship_checks` keeps whose command it is).
//!
//! **What it runs on** (`Checkout`). The approved commit, in a worktree of
//! its own, of a repository of gruntas's own under its home (`DIR`), fetched
//! from `origin` by that commit's name. Never the session's worktree, nor a
//! worktree of the clone: a session's commands can write the clone's objects,
//! and git does not check an object it reads against its name, so a checkout
//! of the clone could hold other code than what was approved. What a fetch
//! brings is named by what it holds.
//!
//! **How it runs** (`exec::run`): as the person, outside any sandbox, since
//! it is what the person would run themselves; holding one of the machine's
//! build slots, once its memory has room, for at most `exec::MAX_RUN`. It
//! posts the status itself, as it does when the person runs it.

use std::path::{Path, PathBuf};

/// The repositories and worktrees the checks run in, in gruntas's home.
pub const DIR: &str = "ships";

/// What to check out: the approved commit of a PR, and where from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The ship's id, which names its worktree.
    pub ship: String,
    /// The person's clone, whose `origin` it is fetched from.
    pub clone: PathBuf,
    /// The PR's repository, as `host/owner/name`.
    pub repo: String,
    pub oid: String,
    /// The PR's base, fetched beside it: a check may compare against it.
    pub base: String,
    pub command: String,
}

/// Why a check did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unpassed {
    /// The command never ran, and why: nothing is known of the code.
    NotRun(String),
    /// It ran and did not pass: how it ended, with its output's last lines.
    Failed(String),
}

/// The approved commit checked out: its worktree, gone when this is dropped.
pub struct Checkout {
    bare: PathBuf,
    pub at: PathBuf,
}

impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.at);
        let _ = git(&self.bare, &["worktree", "prune"]);
    }
}

/// git in `dir`, asking nobody: its output when it succeeded, else the first
/// thing it said was wrong: what follows that is advice.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = gruntas_api::git::command(dir).map_err(|e| e.to_string())?;
    crate::pr::quiet(&mut c);
    let o = c.args(args).output().map_err(|e| format!("git: {e}"))?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).trim().to_string());
    }
    let said = String::from_utf8_lossy(&o.stderr);
    let aside = |l: &str| l.is_empty() || ["warning:", "hint:", "**"].iter().any(|p| l.to_lowercase().starts_with(p));
    let why = said.lines().map(str::trim).find(|l| !aside(l)).unwrap_or("git failed");
    Err(gruntas_client::lists::clean(why.trim_start_matches("fatal: ")))
}

/// One fetch into gruntas's repositories at a time.
static FETCHING: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Job {
    /// The commit fetched and checked out, under `home`.
    pub fn checkout(&self, home: &Path) -> Result<Checkout, String> {
        let _one = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
        // Where `origin` leads as the person's git has it (`insteadOf`), and
        // the address as written, by which `gh` in the check knows it.
        let written = git(&self.clone, &["config", "--get", "remote.origin.url"])?;
        let from = git(&self.clone, &["remote", "get-url", "origin"])?;
        let same = crate::pr::merge::repo_of(&written).is_some_and(|r| r.eq_ignore_ascii_case(&self.repo));
        if from.is_empty() || from.starts_with('-') || !same {
            return Err("the clone on this machine is of another repository".into());
        }
        let dir = home.join(DIR).join(self.repo.replace('/', "_"));
        crate::log::private_dir(&dir).map_err(|e| e.to_string())?;
        let bare = dir.join("repo.git");
        if !bare.join("HEAD").exists() {
            git(&dir, &["init", "--quiet", "--bare", "repo.git"])?;
        }
        git(&bare, &["config", "remote.origin.url", &written])?;
        let mut fetch: Vec<String> = Vec::new();
        // How the person's git reaches it, when the clone's own config says.
        for key in ["core.sshCommand", "credential.helper"] {
            if let Ok(v) = git(&self.clone, &["config", "--get", key]) {
                fetch.extend(["-c".into(), format!("{key}={v}")]);
            }
        }
        fetch.extend(["-c", "protocol.ext.allow=never", "-c", "submodule.recurse=false", "fetch", "--quiet", "--no-write-fetch-head", "--"].map(String::from));
        fetch.extend([from, self.oid.clone(), format!("+refs/heads/{0}:refs/remotes/origin/{0}", self.base)]);
        // Its address may hold a sign-in, and this may be said in the chat.
        let from = &fetch[fetch.len() - 3];
        git(&bare, &fetch.iter().map(String::as_str).collect::<Vec<_>>()).map_err(|e| format!("the approved commit could not be fetched: {}", e.replace(from.as_str(), &self.repo)))?;
        let out = Checkout { at: dir.join(&self.ship), bare };
        // What a run cut short left.
        let _ = std::fs::remove_dir_all(&out.at);
        git(&out.bare, &["worktree", "prune"])?;
        git(&out.bare, &["worktree", "add", "--quiet", "--detach", &out.at.display().to_string(), &self.oid])?;
        if git(&out.at, &["rev-parse", "HEAD"])? != self.oid {
            return Err("the approved commit did not check out".into());
        }
        Ok(out)
    }

    /// The command run on the approved commit, in a build slot of `builds`.
    pub fn run(&self, home: &Path, builds: &crate::builds::Builds) -> Result<(), Unpassed> {
        let at = self.checkout(home).map_err(Unpassed::NotRun)?;
        let ran = crate::sync::exec::run(&self.command, &at.at, Some(builds), Some(home), &self.repo);
        match (ran.not_started, crate::sync::exec::exit_code(&ran.summary)) {
            (Some(why), _) => Err(Unpassed::NotRun(why)),
            (None, Some(0)) => Ok(()),
            // The shell's own word for a program it did not find, or could
            // not run, said on the last line.
            (None, Some(126 | 127)) => Err(Unpassed::NotRun(ran.summary.lines().last().unwrap_or_default().to_string())),
            (None, _) => Err(Unpassed::Failed(ran.summary)),
        }
    }
}
