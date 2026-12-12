//! The resolver (projects spec D1–D6, D13; R-PRJ-1): the one function from
//! a directory to the project a session there works in. Every subsystem
//! asks it — hooks, the daemon, lists, status, rules, held prompts, the
//! session store, the CLI and MCP — and none reads or normalises an origin
//! on its own. Trust and remembered permission grants are the exception:
//! they stay keyed by directory path (D2).
//!
//! Its answer is one of four (`Resolution`):
//!
//! - **a project**: a git repository whose remote resolved to a canonical
//!   origin. It carries the canonical origin, the origin its stable id
//!   derives from (D7: the first canonical origin, which a Project record
//!   maps renames and old spellings to) and its alias (D11);
//! - **a local project** (`local:<id>`, D6): a repository with no usable
//!   remote, its random id written once into the common git directory;
//! - **unresolved**, with the reason (D4): several remotes and none named
//!   origin, or a linked worktree whose main checkout is gone (D3). Its
//!   sessions run; list writes and project commands are refused with the
//!   fix;
//! - **not a repo**: a directory outside any git repository.
//!
//! This is the contract PJ01 lands. `resolve` and `resolve_files_only`
//! keep today's reading (the origin remote, `presence::normalise_origin`)
//! until PJ02 fills in the rules — remote choice, insteadOf, ssh host
//! aliases, local ids, the daemon's cache.

use crate::presence::normalise_origin;
use crate::store::IdKey;
use crate::store::id_key::ProjectId;
use std::path::{Path, PathBuf};

/// Where a directory's work is tracked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Project(Project),
    Local(LocalProject),
    Unresolved(Unresolved),
    NotARepo,
}

/// A repository whose remote resolved to a canonical origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The canonical origin it has now (D5): `github.com/trip1/gruntas`.
    pub origin: String,
    /// The origin its stable id derives from (D7): the project's first
    /// canonical origin. The same as `origin` until a Project record maps
    /// a rename or an old spelling to it.
    pub id_origin: String,
    /// The name it is shown and named by (D11).
    pub alias: String,
    /// The remote the origin was read from: `origin`, or the one chosen
    /// (D4).
    pub remote: String,
    /// The repository's common git directory, which every linked worktree
    /// shares (D3).
    pub common_dir: PathBuf,
}

impl Project {
    /// The project's id in the store (D7): its id origin under the
    /// person's id key.
    pub fn id(&self, ids: &IdKey) -> ProjectId {
        ids.canonical_project(&self.id_origin)
    }
}

/// A repository with no usable remote (D6): `local:<id>`, this machine
/// only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalProject {
    /// The random id written once into the common git directory.
    pub id: String,
    /// The name it is shown and named by (D11): `local:<alias>`.
    pub alias: String,
    pub common_dir: PathBuf,
}

/// Why a repository's project could not be told (D3, D4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unresolved {
    /// Several remotes and none named origin, none chosen yet.
    SeveralRemotes { remotes: Vec<String> },
    /// A linked worktree whose main checkout is gone.
    OrphanedWorktree { worktree: PathBuf },
}

impl Unresolved {
    /// The line a refused list write or project command shows, with the
    /// fix (D4, the spec's Screens).
    pub fn line(&self) -> String {
        match self {
            Unresolved::SeveralRemotes { .. } => "This repo has several remotes and none is origin — pick one: gruntas project remote <name>".into(),
            Unresolved::OrphanedWorktree { worktree } => format!("{} is a worktree whose main checkout is gone — run git worktree repair", worktree.display()),
        }
    }
}

impl Resolution {
    /// What status files the session under (D6, D12): the canonical
    /// origin, `local:<alias>`, `unresolved` or `not a repo`.
    pub fn label(&self) -> String {
        match self {
            Resolution::Project(p) => p.origin.clone(),
            Resolution::Local(l) => format!("local:{}", l.alias),
            Resolution::Unresolved(_) => "unresolved".into(),
            Resolution::NotARepo => "not a repo".into(),
        }
    }

    /// The project, when there is one that syncs.
    pub fn project(&self) -> Option<&Project> {
        match self {
            Resolution::Project(p) => Some(p),
            _ => None,
        }
    }

    /// The refusal a list write or a project command gets here, if any
    /// (D4): unresolved and not a repo refuse; a project or a local
    /// project takes the write.
    pub fn refusal(&self) -> Option<String> {
        match self {
            Resolution::Unresolved(u) => Some(u.line()),
            Resolution::NotARepo => Some("Not in a git repository: run this in one, or name a project".into()),
            Resolution::Project(_) | Resolution::Local(_) => None,
        }
    }
}

/// The project of `dir`, with git (D13): the daemon's and the CLI's
/// reading.
///
/// PJ01's stub: the origin remote as `git remote get-url origin` gives it,
/// normalised; a repository without one is a local project of no id yet.
/// PJ02 replaces it with the full rules.
pub fn resolve(dir: &Path) -> Resolution {
    let Some(common_dir) = common_dir(dir) else { return Resolution::NotARepo };
    let url = gruntas_api::git::query(dir).ok().and_then(|mut c| c.env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").args(["remote", "get-url", "origin"]).output().ok()).filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    from_url(url.as_deref(), common_dir)
}

/// The project of `dir`, reading files only (D13): what a hook falls back
/// to when no daemon runs, and what the session store reads. PJ01's stub
/// reads the common config's `remote.origin.url`.
pub fn resolve_files_only(dir: &Path) -> Resolution {
    let Some(common_dir) = common_dir(dir) else { return Resolution::NotARepo };
    let config = std::fs::read_to_string(common_dir.join("config")).unwrap_or_default();
    from_url(origin_url(&config).as_deref(), common_dir)
}

fn from_url(url: Option<&str>, common_dir: PathBuf) -> Resolution {
    let alias = basename(&common_dir);
    match url.and_then(normalise_origin) {
        Some(origin) => Resolution::Project(Project { alias: default_alias(&origin), id_origin: origin.clone(), origin, remote: "origin".into(), common_dir }),
        None => Resolution::Local(LocalProject { id: String::new(), alias, common_dir }),
    }
}

/// The default alias of a canonical origin (D11): its last path segment,
/// lower-cased, with anything outside `[a-z0-9._-]` as `-`, within the
/// alias's length, and never the reserved `local` (`local-repo` then).
/// PJ03 adds the fallbacks for a colliding one.
pub fn default_alias(origin: &str) -> String {
    let seg = origin.rsplit('/').next().unwrap_or(origin).to_lowercase();
    let mut alias: String = seg.chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c) { c } else { '-' }).collect();
    alias.truncate(crate::store::project::MAX_ALIAS);
    match alias.as_str() {
        "" => "repo".into(),
        "local" => "local-repo".into(),
        _ => alias,
    }
}

fn basename(common_dir: &Path) -> String {
    let top = if common_dir.file_name().is_some_and(|n| n == ".git") { common_dir.parent().unwrap_or(common_dir) } else { common_dir };
    top.file_name().map(|n| n.to_string_lossy().trim_end_matches(".git").to_ascii_lowercase()).unwrap_or_default()
}

/// The common git directory of the repository `dir` is in, by walking up
/// for `.git` and following a linked worktree's `gitdir:` and its
/// `commondir` (D3, D13). None outside git.
pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    let mut at = dir.canonicalize().ok()?;
    loop {
        let dot = at.join(".git");
        if dot.is_dir() {
            return Some(dot);
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let gitdir = at.join(text.trim().strip_prefix("gitdir:")?.trim());
            return Some(match std::fs::read_to_string(gitdir.join("commondir")) {
                Ok(c) => gitdir.join(c.trim()),
                Err(_) => gitdir,
            });
        }
        if !at.pop() {
            return None;
        }
    }
}

/// `remote.origin.url` in a git config file's text.
fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line.replace(['"', ' '], "").eq_ignore_ascii_case("[remoteorigin]");
        } else if in_origin
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PJ01: the four outcomes exist and a caller can match on them; the
    /// stub reads the origin remote as today.
    #[test]
    fn pj01_the_resolver_answers_one_of_four_outcomes() {
        let dir = std::env::temp_dir().join(format!("gruntas-pj01-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        std::fs::write(dir.join("repo/.git/config"), "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:Trip1/Gruntas.git\n").unwrap();
        match resolve_files_only(&dir.join("repo")) {
            Resolution::Project(p) => {
                assert_eq!(p.origin, "github.com/Trip1/Gruntas");
                assert_eq!(p.id_origin, p.origin);
                assert_eq!(p.alias, "gruntas");
            }
            other => panic!("{other:?}"),
        }
        std::fs::write(dir.join("repo/.git/config"), "[core]\n\tbare = false\n").unwrap();
        assert!(matches!(resolve_files_only(&dir.join("repo")), Resolution::Local(_)));
        // `plain` sits under the temp dir, which may itself be in a repo on a
        // developer's machine; only a directory with no `.git` above it is
        // not a repo.
        if common_dir(&dir.join("plain")).is_none() {
            assert_eq!(resolve_files_only(&dir.join("plain")), Resolution::NotARepo);
        }
        // The id lists are filed under today (D7): unchanged.
        let ids = IdKey::mint();
        for spelling in ["git@github.com:Trip1/Gruntas.git", "https://github.com/Trip1/Gruntas"] {
            std::fs::write(dir.join("repo/.git/config"), format!("[remote \"origin\"]\n\turl = {spelling}\n")).unwrap();
            let Resolution::Project(p) = resolve_files_only(&dir.join("repo")) else { panic!("{spelling} resolves to a project") };
            assert_eq!(Some(p.id(&ids)), ids.project(spelling), "the resolver's id is the one lists are filed under: {spelling}");
        }
        for (origin, alias) in [("github.com/x/local", "local-repo"), ("github.com/x/A+B~c", "a-b-c"), ("github.com/x/Grüntas", "gr-ntas")] {
            assert_eq!(default_alias(origin), alias);
            assert_eq!(crate::store::project::check_alias(&default_alias(origin)), Ok(()), "{origin}");
        }
        let u = Resolution::Unresolved(Unresolved::SeveralRemotes { remotes: vec!["a".into(), "b".into()] });
        assert_eq!(u.label(), "unresolved");
        assert_eq!(u.refusal().as_deref(), Some("This repo has several remotes and none is origin — pick one: gruntas project remote <name>"));
        assert_eq!(Resolution::NotARepo.label(), "not a repo");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
