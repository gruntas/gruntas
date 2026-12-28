//! A checkout's working state as it was at one moment (OC07): a delegated
//! task may wait for a machine as long as it takes, and starts from what its
//! asker had when it asked, never from what another session has changed or
//! committed there since. It is taken at the call (`freeze`), as objects of
//! the repository's own: HEAD, and the tree `super::working_state` makes. No
//! ref holds them: git keeps an object no ref reaches for two weeks, and one
//! that is gone fails the task, saying so.

use super::{git, query, random_hex, read, working_state, Error, Scratch};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// See the module's docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frozen {
    /// HEAD's commit.
    pub head: String,
    /// The state's tree; none when it is HEAD's.
    pub tree: Option<String>,
    /// The files git did not track, from the repository's top.
    pub untracked: Vec<String>,
}

/// One path a state has otherwise than its HEAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Change {
    /// As git names it: its bytes need not be UTF-8.
    pub path: Vec<u8>,
    /// The mode and object it has in the state: zeros for one deleted.
    pub mode: String,
    pub object: String,
    /// HEAD has no such path.
    pub added: bool,
    /// A submodule, before or after.
    pub gitlink: bool,
}

impl Change {
    /// Its path, any byte that is no UTF-8 replaced, as `git status` is read
    /// (`crate::own`).
    pub fn name(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.path)
    }

    /// Whether it is a submodule in the state.
    pub fn is_submodule(&self) -> bool {
        self.mode == "160000"
    }

    /// As `git update-index -z --index-info` takes it.
    fn index_info(&self) -> Vec<u8> {
        [format!("{} {}\t", self.mode, self.object).as_bytes(), &self.path, b"\0"].concat()
    }
}

/// The working state of the checkout `cwd` is in, now: none outside a
/// checkout, or before its first commit, where no task can start.
pub fn freeze(cwd: &Path) -> Result<Option<Frozen>, Error> {
    let line = |args: &[&str]| -> Result<Option<String>, Error> { Ok(read(query(cwd)?.args(args), "rev-parse").ok().filter(|l| !l.is_empty())) };
    let Some(top) = line(&["rev-parse", "--show-toplevel"])? else { return Ok(None) };
    let Some(head) = line(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])? else { return Ok(None) };
    let top = PathBuf::from(top);
    let listed = piped(query(&top)?.args(["ls-files", "--others", "--exclude-standard", "-z"]), &[], "ls-files")?;
    let untracked = listed.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect();
    let tree = working_state(&top, &head, &git_dir(&top)?)?;
    Ok(Some(Frozen { head, tree, untracked }))
}

impl Frozen {
    /// This state with the changes to the files `only` names, from the
    /// repository's top, and no others.
    pub fn keep(&mut self, cwd: &Path, only: &[String]) -> Result<(), Error> {
        let only: HashSet<&str> = only.iter().map(String::as_str).collect();
        let changes = self.changes(cwd)?;
        let kept: Vec<&Change> = changes.iter().filter(|c| only.contains(c.name().as_ref())).collect();
        self.tree = if kept.is_empty() { None } else { Some(self.tree_with(cwd, &kept)?) };
        Ok(())
    }

    /// Whether HEAD is still the commit it was.
    pub fn at_head(&self, cwd: &Path) -> bool {
        query(cwd).and_then(|mut c| read(c.args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]), "rev-parse")).is_ok_and(|h| h == self.head)
    }

    /// What it has otherwise than its HEAD.
    pub(crate) fn changes(&self, cwd: &Path) -> Result<Vec<Change>, Error> {
        let Some(tree) = &self.tree else { return Ok(Vec::new()) };
        let raw = piped(query(cwd)?.args(["diff-tree", "-r", "-z", "--raw", "--no-abbrev", "--no-renames", "--ignore-submodules=none", &self.head, tree]), &[], "diff-tree")?;
        let mut fields = raw.split(|b| *b == 0);
        let mut out = Vec::new();
        while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
            // `:<mode before> <mode> <object before> <object> <how>`.
            let meta = String::from_utf8_lossy(meta);
            let mut meta = meta.trim_start_matches(':').split(' ');
            let (Some(before), Some(mode), _, Some(object)) = (meta.next(), meta.next(), meta.next(), meta.next()) else { break };
            out.push(Change { path: path.to_vec(), mode: mode.into(), object: object.into(), added: before == "000000", gitlink: before == "160000" || mode == "160000" });
        }
        Ok(out)
    }

    /// HEAD's tree with `changes` alone.
    pub(crate) fn tree_with(&self, cwd: &Path, changes: &[&Change]) -> Result<String, Error> {
        let index = Scratch(git_dir(cwd)?.join(format!("gruntas-index-{}", random_hex())));
        read(on(cwd, &index.0)?.args(["read-tree", &self.head]), "read-tree")?;
        stage(cwd, &index.0, changes)?;
        read(on(cwd, &index.0)?.arg("write-tree"), "write-tree")
    }

    /// The bytes of each of `changes`, which are files, as a checkout writes
    /// them (its filters run, git-lfs's say); none when they come to more
    /// than `limit` together.
    pub(crate) fn files(&self, cwd: &Path, changes: &[&Change], limit: u64) -> Result<Option<Vec<Vec<u8>>>, Error> {
        if changes.is_empty() {
            return Ok(Some(Vec::new()));
        }
        // Before any is written out.
        let objects: String = changes.iter().map(|c| format!("{}\n", c.object)).collect();
        let sizes = piped(query(cwd)?.args(["cat-file", "--batch-check=%(objectsize)"]), objects.as_bytes(), "cat-file")?;
        if String::from_utf8_lossy(&sizes).lines().filter_map(|l| l.parse::<u64>().ok()).sum::<u64>() > limit {
            return Ok(None);
        }
        let dir = Dir(git_dir(cwd)?.join(format!("gruntas-files-{}", random_hex())));
        let failed = |what: &Path, e: std::io::Error| Error::Failed(format!("{}: {e}", what.display()));
        std::fs::create_dir(&dir.0).map_err(|e| failed(&dir.0, e))?;
        let (index, files) = (dir.0.join("index"), dir.0.join("files"));
        stage(cwd, &index, changes)?;
        read(on(cwd, &index)?.args(["checkout-index", "--all"]).arg(format!("--prefix={}/", files.display())), "checkout-index")?;
        let (mut out, mut total) = (Vec::new(), 0);
        for c in changes {
            let path = files.join(c.name().as_ref());
            total += path.symlink_metadata().map_err(|e| failed(&path, e))?.len();
            if total > limit {
                return Ok(None);
            }
            out.push(std::fs::read(&path).map_err(|e| failed(&path, e))?);
        }
        Ok(Some(out))
    }
}

/// `changes` made to the scratch index at `index`.
fn stage(cwd: &Path, index: &Path, changes: &[&Change]) -> Result<(), Error> {
    let info: Vec<u8> = changes.iter().flat_map(|c| c.index_info()).collect();
    piped(on(cwd, index)?.args(["update-index", "-z", "--index-info"]), &info, "update-index").map(drop)
}

/// git at the top of `cwd`'s checkout, on the scratch index at `index`.
fn on(cwd: &Path, index: &Path) -> Result<Command, Error> {
    let top = read(query(cwd)?.args(["rev-parse", "--show-toplevel"]), "rev-parse")?;
    let mut c = git(Path::new(&top))?;
    c.env("GIT_INDEX_FILE", index).args(["-c", "core.splitIndex=false"]);
    Ok(c)
}

/// The checkout's own git directory, where a scratch file is no part of it.
fn git_dir(cwd: &Path) -> Result<PathBuf, Error> {
    read(query(cwd)?.args(["rev-parse", "--absolute-git-dir"]), "rev-parse").map(PathBuf::from)
}

/// `c`'s output as git wrote it, `input` fed on its stdin.
fn piped(c: &mut Command, input: &[u8], what: &str) -> Result<Vec<u8>, Error> {
    use std::io::Write as _;
    let failed = |e: std::io::Error| Error::Failed(format!("git {what}: {e}"));
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    let mut stdin = child.stdin.take().expect("piped");
    let out = std::thread::scope(|s| {
        // One that stops reading says why itself.
        s.spawn(move || drop(stdin.write_all(input)));
        child.wait_with_output()
    });
    let out = out.map_err(failed)?;
    if !out.status.success() {
        return Err(Error::Failed(format!("git {what}: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(out.stdout)
}

/// A scratch directory, gone when dropped.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
