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
//! Where git runs (D13): `resolve` (the CLI's) and `cached` (the daemon's,
//! and any reader that asks again and again) run one `git config` for the
//! remote URLs and insteadOf rules, wherever they live (includeIf, global),
//! and read the ssh config; `resolve_files_only` (a hook's fallback, the
//! session store's) walks up for `.git`, follows `gitdir`/`commondir` and
//! reads the common config. `cached` keeps each common directory's answer,
//! stamped by the modification time and size of every file it came from,
//! and resolves again when one changes: a mid-session `git remote set-url`
//! is seen.
//!
//! The remote chosen (D4) and a local project's id (D6) are written once
//! into the common git directory, under `gruntas/`, so every worktree
//! shares them and moving the folder keeps them.

pub mod catalog;
pub mod package;

use crate::presence::normalise_origin;
use crate::store::IdKey;
use crate::store::id_key::ProjectId;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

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
            Unresolved::SeveralRemotes { .. } => "This repo has several remotes and none is origin. Pick one with gruntas project remote <name>".into(),
            Unresolved::OrphanedWorktree { worktree } => format!("{} is a worktree whose main checkout is gone. Run git worktree repair", worktree.display()),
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

    /// What a session's status line and its lists are filed under: the
    /// canonical origin, or `local:<id>` (D6), stable while the folder
    /// moves; `unresolved` for one whose remote can't be chosen; none
    /// outside git.
    pub fn key(&self) -> Option<String> {
        match self {
            Resolution::Project(p) => Some(p.origin.clone()),
            Resolution::Local(l) => Some(format!("{LOCAL_PREFIX}{}", l.id)),
            Resolution::Unresolved(_) => Some(UNRESOLVED.into()),
            Resolution::NotARepo => None,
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
            Resolution::NotARepo => {
                Some("Not in a git repository: run this in one, or name a project".into())
            }
            Resolution::Project(_) | Resolution::Local(_) => None,
        }
    }
}

/// The prefix of a local project's key (D6): `local:<id>`.
pub const LOCAL_PREFIX: &str = "local:";
/// What a session whose remote can't be chosen is filed under (D4).
pub const UNRESOLVED: &str = "unresolved";
/// What status shows for a session outside any git repository (D3).
pub const NOT_A_REPO: &str = "not a repo";

/// Whether `key` (a list's or a status line's project) is a local
/// project's, which never leaves this machine (D6).
pub fn is_local(key: &str) -> bool {
    key.starts_with(LOCAL_PREFIX)
}

/// Whether a list filed under `key` goes to the central store: a canonical
/// origin's does; a local project's (D6), and the `unresolved` and `not a
/// repo` a held prompt files under, never leave this machine. (A session's
/// status line goes to the person's other machines whatever its project:
/// D6 shows a local project's sessions there.)
pub fn syncs(key: &str) -> bool {
    !is_local(key) && key != UNRESOLVED && key != NOT_A_REPO
}

/// The key a repository's lists were filed under while it had no remote
/// (D6), when it had a local id: what its project adopts once it gains an
/// origin.
pub fn former_local(common_dir: &Path) -> Option<String> {
    read_own(&common_dir.join(OWN_DIR).join(LOCAL_ID_FILE))
        .and_then(an_id)
        .map(|id| format!("{LOCAL_PREFIX}{id}"))
}

/// The longest host name looked up in the ssh config: DNS's own bound.
const MOST_HOST: usize = 253;

/// The directory under a repository's common git directory the resolver
/// writes into: the remote chosen and a local project's id.
const OWN_DIR: &str = "gruntas";
const REMOTE_FILE: &str = "remote";
const LOCAL_ID_FILE: &str = "local-id";

/// The longest remote name or local id read back: anything longer was not
/// written by gruntas.
const MOST_OWN: usize = 256;
/// How long one `git config` read may take before the files-only reading
/// answers instead: a stalled mount never holds the daemon.
const GIT_DEADLINE: Duration = Duration::from_secs(2);

/// How a directory is resolved: with git (the daemon's and the CLI's
/// reading) or files only, and the home whose `~/.ssh/config` (and, for
/// git, global config) applies. `Resolver::default()` is the process's own.
#[derive(Debug, Clone, Default)]
pub struct Resolver {
    /// The home in place of `$HOME`: a test's.
    pub home: Option<PathBuf>,
    /// Files only (D13): no git process.
    pub files_only: bool,
    /// Writes nothing into the repository: for one another person's work
    /// could have written (a teammate's task's), whose `.git` is not
    /// followed into for a write. A local project's id is then derived
    /// from where its common directory is.
    pub read_only: bool,
}

/// The project of `dir`, with git (D13): the daemon's and the CLI's
/// reading.
pub fn resolve(dir: &Path) -> Resolution {
    Resolver::default().resolve(dir).0
}

/// The project of `dir`, reading files only (D13): what a hook falls back
/// to when no daemon runs, and what the session store reads.
pub fn resolve_files_only(dir: &Path) -> Resolution {
    Resolver {
        files_only: true,
        ..Resolver::default()
    }
    .resolve(dir)
    .0
}

/// The project of the repository whose common git directory is
/// `common_dir`, files only (`Resolver::resolve_common_dir`).
pub fn resolve_common_dir(common_dir: &Path) -> Resolution {
    Resolver::default().resolve_common_dir(common_dir)
}

/// `resolve`, through this process's cache (D13): each common directory's
/// answer kept, stamped by every file it was read from, and resolved again
/// when one of them changed. What the daemon asks for every session.
pub fn cached(dir: &Path) -> Resolution {
    Resolver::default().cached(dir)
}

/// A file an answer was read from, and how it stood: its modification time
/// and size, or none when it was not there (so creating it counts too).
type Stamp = (PathBuf, Option<(SystemTime, u64)>);

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path)
        .ok()
        .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
    (path.to_path_buf(), meta)
}

fn fresh(stamps: &[Stamp]) -> bool {
    stamps.iter().all(|(p, was)| stamp(p).1 == *was)
}

static CACHE: Mutex<BTreeMap<PathBuf, (Resolution, Vec<Stamp>)>> = Mutex::new(BTreeMap::new());
/// The most common directories kept: past it the cache starts over.
const MOST_CACHED: usize = 4096;

/// Where `dir` is, in git's terms.
enum Located {
    /// In a repository whose common git directory is the first, found
    /// from the second: its work tree's top, or a bare one's own directory.
    Repo(PathBuf, PathBuf),
    /// In a linked worktree whose git directory is gone with its main
    /// checkout (D3).
    Orphaned(PathBuf),
    NotARepo,
}

/// Walks up from `dir` for `.git` (a directory, or a linked worktree's or
/// submodule's file naming its git directory, whose `commondir` names the
/// common one), or for a bare repository's own directory.
fn locate(dir: &Path) -> Located {
    let Ok(mut at) = dir.canonicalize() else {
        return Located::NotARepo;
    };
    loop {
        let dot = at.join(".git");
        if dot.is_dir() {
            // Canonical, as every other branch's: a `.git` that is a link
            // is read where it leads.
            return match dot.canonicalize() {
                Ok(c) => Located::Repo(c, at),
                Err(_) => Located::NotARepo,
            };
        }
        if dot.is_file() {
            let Some(gitdir) = std::fs::read_to_string(&dot).ok().and_then(|t| {
                t.lines()
                    .next()
                    .and_then(|l| l.trim().strip_prefix("gitdir:"))
                    .map(|g| at.join(g.trim()))
            }) else {
                return Located::NotARepo;
            };
            if !gitdir.is_dir() {
                return Located::Orphaned(at);
            }
            let common = match std::fs::read_to_string(gitdir.join("commondir")) {
                Ok(c) => gitdir.join(c.trim()),
                Err(_) => gitdir,
            };
            return match common.canonicalize() {
                Ok(c) if c.join("config").is_file() => Located::Repo(c, at),
                _ => Located::Orphaned(at),
            };
        }
        // A bare repository, or the inside of a git directory.
        if at.join("HEAD").is_file() && at.join("objects").is_dir() && at.join("refs").is_dir() {
            return Located::Repo(at.clone(), at);
        }
        if !at.pop() {
            return Located::NotARepo;
        }
    }
}

/// The common git directory of the repository `dir` is in, by walking up
/// for `.git` and following a linked worktree's `gitdir:` and its
/// `commondir` (D3, D13). None outside git, and for a worktree whose main
/// checkout is gone.
pub fn common_dir(dir: &Path) -> Option<PathBuf> {
    match locate(dir) {
        Located::Repo(c, _) => Some(c),
        Located::Orphaned(_) | Located::NotARepo => None,
    }
}

/// What a repository's config says of its project: its remotes' URLs in
/// the order they come, and its `url.<base>.insteadOf` rules.
#[derive(Debug, Default)]
struct Config {
    remotes: Vec<(String, String)>,
    instead_of: Vec<(String, String)>,
}

impl Config {
    fn take(&mut self, key: &str, value: &str) {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("remote.")
            && lower.ends_with(".url")
            && key.len() > ".url".len() + "remote.".len()
        {
            let name = &key["remote.".len()..key.len() - ".url".len()];
            // The first URL is the one fetched from.
            if !self.remotes.iter().any(|(n, _)| n == name) {
                self.remotes.push((name.to_string(), value.to_string()));
            }
        } else if lower.starts_with("url.")
            && lower.ends_with(".insteadof")
            && key.len() > ".insteadof".len() + "url.".len()
        {
            self.instead_of.push((
                key["url.".len()..key.len() - ".insteadof".len()].to_string(),
                value.to_string(),
            ));
        }
    }
}

impl Resolver {
    /// The answer for `dir`, and the files it was read from.
    pub fn resolve(&self, dir: &Path) -> (Resolution, Vec<PathBuf>) {
        match locate(dir) {
            Located::NotARepo => (Resolution::NotARepo, Vec::new()),
            Located::Orphaned(worktree) => (
                Resolution::Unresolved(Unresolved::OrphanedWorktree { worktree }),
                Vec::new(),
            ),
            Located::Repo(common, top) => self.resolve_repo(&top, common),
        }
    }

    /// The answer for the repository whose common git directory is
    /// `common`, told by the caller rather than by the repository's own
    /// `.git` file (a teammate's task's, whose `gitdir` and `commondir` it
    /// could have pointed anywhere): its config read as a file, nothing
    /// written, its local id derived from where it is.
    pub fn resolve_common(&self, common: &Path) -> Resolution {
        let r = Resolver {
            files_only: true,
            read_only: true,
            ..self.clone()
        };
        r.resolve_repo(common, common.to_path_buf()).0
    }

    /// The answer for the repository whose common git directory is
    /// `common`, as this machine recorded it (the session store, R-PRJ-6),
    /// reading files only: what a session resolves to when read, the
    /// worktree it ran in gone or not. Unlike `resolve_common`, the
    /// repository's own remembered remote and local id are read, so the
    /// answer is the one its sessions resolved to.
    ///
    /// A directory that is no longer a repository's (moved, deleted) is
    /// `NotARepo`, never a local project made up from where it was.
    pub fn resolve_common_dir(&self, common: &Path) -> Resolution {
        // Canonical, as `locate` gives it: a `.git` that is a link is read,
        // and its local id kept, where it leads.
        let Some(common) = common
            .canonicalize()
            .ok()
            .filter(|c| c.join("config").is_file())
        else {
            return Resolution::NotARepo;
        };
        let r = Resolver {
            files_only: true,
            ..self.clone()
        };
        r.resolve_repo(&common, common.clone()).0
    }

    /// `resolve` through the process's cache (`cached`).
    pub fn cached(&self, dir: &Path) -> Resolution {
        let (common, top) = match locate(dir) {
            Located::Repo(c, top) => (c, top),
            Located::Orphaned(worktree) => {
                return Resolution::Unresolved(Unresolved::OrphanedWorktree { worktree });
            }
            Located::NotARepo => return Resolution::NotARepo,
        };
        if let Some((answer, stamps)) = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&common)
            && fresh(stamps)
        {
            return answer.clone();
        }
        // Stamped before the read: a file changed while it ran is read again
        // next time. What the resolver itself writes beside the common
        // directory is stamped after, as it left it.
        let own = [
            common.join(OWN_DIR).join(REMOTE_FILE),
            common.join(OWN_DIR).join(LOCAL_ID_FILE),
        ];
        let mut paths = self.always_read(&common);
        let before: Vec<Stamp> = paths
            .iter()
            .filter(|p| !own.contains(p))
            .map(|p| stamp(p))
            .collect();
        let (answer, read) = self.resolve_repo(&top, common.clone());
        paths.extend(read);
        paths.sort();
        paths.dedup();
        let stamps: Vec<Stamp> = paths
            .iter()
            .map(|p| {
                before
                    .iter()
                    .find(|(b, _)| b == p)
                    .cloned()
                    .unwrap_or_else(|| stamp(p))
            })
            .collect();
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.len() >= MOST_CACHED {
            cache.clear();
        }
        cache.insert(common, (answer.clone(), stamps));
        answer
    }

    fn home(&self) -> Option<PathBuf> {
        self.home.clone().or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(PathBuf::from)
        })
    }

    /// The files any answer for `common` depends on, there or not: its
    /// config, what gruntas wrote beside it, the global git config and the
    /// ssh config.
    fn always_read(&self, common: &Path) -> Vec<PathBuf> {
        let mut v = vec![
            common.join("config"),
            common.join(OWN_DIR).join(REMOTE_FILE),
            common.join(OWN_DIR).join(LOCAL_ID_FILE),
        ];
        if let Some(home) = self.home() {
            v.push(home.join(".gitconfig"));
            v.push(home.join(".ssh").join("config"));
            let xdg = std::env::var_os("XDG_CONFIG_HOME")
                .filter(|x| !x.is_empty() && self.home.is_none())
                .map_or_else(|| home.join(".config"), PathBuf::from);
            v.push(xdg.join("git").join("config"));
        }
        v
    }

    /// The answer for the repository whose common directory is `common`,
    /// git run at `top`.
    fn resolve_repo(&self, top: &Path, common: PathBuf) -> (Resolution, Vec<PathBuf>) {
        let mut read = vec![common.join("config")];
        let config = match (!self.files_only)
            .then(|| self.git_config(top, &common))
            .flatten()
        {
            Some((c, files)) => {
                read.extend(files);
                c
            }
            None => files_config(&common),
        };
        let own = common.join(OWN_DIR);
        let named = |name: &str| config.remotes.iter().find(|(n, _)| n == name);
        let remembered = read_own(&own.join(REMOTE_FILE));
        let default = named("origin").or(match config.remotes.as_slice() {
            [only] => Some(only),
            _ => None,
        });
        let alias = default_alias(&basename(&common));
        let Some(mut chosen) = remembered.as_deref().and_then(named).or(default) else {
            if config.remotes.len() > 1 {
                let remotes = config.remotes.iter().map(|(n, _)| n.clone()).collect();
                return (
                    Resolution::Unresolved(Unresolved::SeveralRemotes { remotes }),
                    read,
                );
            }
            return (self.local(&common, alias), read);
        };
        let (mut origin, ssh_files) = self.canonical(&chosen.1, &config.instead_of);
        read.extend(ssh_files);
        // A remembered remote that names no project (a local path) never
        // keeps the repository local once it has another to read: the
        // default takes over (D6: gaining an origin adopts it).
        if origin.is_none()
            && let Some(d) = default.filter(|d| d.0 != chosen.0)
        {
            let (o, ssh_files) = self.canonical(&d.1, &config.instead_of);
            read.extend(ssh_files);
            if o.is_some() {
                (chosen, origin) = (d, o);
            }
        }
        match origin {
            Some(origin) => {
                // Remembered once it names a project, so adding a remote
                // later never changes the choice (D4).
                if remembered.as_deref() != Some(chosen.0.as_str()) && !self.read_only {
                    write_own(&own, REMOTE_FILE, &chosen.0);
                }
                (
                    Resolution::Project(Project {
                        alias: default_alias(&origin),
                        id_origin: origin.clone(),
                        origin,
                        remote: chosen.0.clone(),
                        common_dir: common,
                    }),
                    read,
                )
            }
            None => (self.local(&common, alias), read),
        }
    }

    /// The repository's remotes and insteadOf rules as git reads them, from
    /// every file it reads (includeIf, global, system), and those files.
    /// None when git can't say: the files-only reading answers then.
    /// git is run at `top`, which the relative paths it names are against.
    fn git_config(&self, top: &Path, common: &Path) -> Option<(Config, Vec<PathBuf>)> {
        let mut c = gruntas_api::git::query(top).ok()?;
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                c.env_remove(k);
            }
        }
        if let Some(home) = &self.home {
            c.env("HOME", home)
                .env("XDG_CONFIG_HOME", home.join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1");
        }
        // Every key, so every file git read is named and stamped: an
        // included file that holds nothing of ours yet still counts.
        c.args(["config", "-z", "--show-origin", "--get-regexp", "."]);
        let out = bounded(c, GIT_DEADLINE)?;
        let mut config = Config::default();
        let mut files = Vec::new();
        // `file:<path>\0<key>\n<value>\0`, repeated.
        let text = String::from_utf8_lossy(&out);
        let mut fields = text.split('\0');
        while let (Some(origin), Some(entry)) = (fields.next(), fields.next()) {
            let from = origin.strip_prefix("file:").map(|path| top.join(path));
            if let Some(path) = &from
                && !files.contains(path)
            {
                files.push(path.clone());
            }
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            // An included file is stamped though it holds nothing yet (or
            // isn't there): what is added to it later counts. Its path is
            // relative to the file naming it.
            let lower = key.to_ascii_lowercase();
            if (lower == "include.path"
                || (lower.starts_with("includeif.") && lower.ends_with(".path")))
                && let Some(named) = from.as_deref().and_then(Path::parent)
            {
                let path = match value.strip_prefix("~/") {
                    Some(rest) => self
                        .home()
                        .map_or_else(|| PathBuf::from(value), |h| h.join(rest)),
                    None => named.join(value),
                };
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            config.take(key, value);
        }
        // A repository git won't read as the person (another owner's, without
        // safe.directory) still has its remotes in its own config.
        let own = common.join("config");
        if !files
            .iter()
            .any(|f| f.canonicalize().is_ok_and(|f| f == own))
        {
            config.remotes = files_config(common).remotes;
        }
        Some((config, files))
    }

    /// `url` canonicalised (D5), and the ssh config files read for it: the
    /// longest-prefix insteadOf rewrite, the ssh config's `HostName` for an
    /// undotted ssh host, the host equivalences, `normalise_origin`, and
    /// the path lower-cased on the hosts that fold case. None for a
    /// `file://` or plain-path URL: a local project.
    fn canonical(
        &self,
        url: &str,
        instead_of: &[(String, String)],
    ) -> (Option<String>, Vec<PathBuf>) {
        let url = rewrite(url, instead_of);
        let mut files = Vec::new();
        let url = match ssh_host(&url) {
            Some((start, end))
                if end - start <= MOST_HOST
                    && !url[start..end].contains('.')
                    && !url[start..end].starts_with('[') =>
            {
                let host = url[start..end].to_ascii_lowercase();
                let (name, read) = self
                    .home()
                    .map(|h| ssh_hostname(&h, &host))
                    .unwrap_or_default();
                files = read;
                match name {
                    Some(n) => format!("{}{n}{}", &url[..start], &url[end..]),
                    None => url,
                }
            }
            _ => url,
        };
        (canonicalise(&url), files)
    }
}

/// A remote URL in canonical form by the steps that need no repository
/// (D5 steps 3–5): `normalise_origin`, the host equivalences, the path
/// lower-cased on github.com, gitlab.com, bitbucket.org and codeberg.org.
/// None for a `file://` or plain-path URL (`mirrors/app.git` too, which
/// git reads as a path).
pub fn canonicalise(url: &str) -> Option<String> {
    canonical_form(url, false)
}

/// A project named in an argument by its origin, as a person types it
/// (`github.com/Acme/App`, or any remote URL), in canonical form: what it
/// is compared with a key as.
pub fn canonicalise_typed(name: &str) -> Option<String> {
    canonical_form(name, true)
}

fn canonical_form(url: &str, typed: bool) -> Option<String> {
    let url = url.trim();
    // No control character in a project's name: it is shown on terminals.
    if url.chars().any(char::is_control) {
        return None;
    }
    if is_local(url)
        || url.starts_with('/')
        || url.starts_with("./")
        || url.starts_with("../")
        || url.starts_with('~')
    {
        return None;
    }
    // Typed in canonical form (`github.com/Acme/App`): read as the https URL
    // it names. Never for a remote's URL, where git reads it as a path.
    let bare = typed
        && !url.contains("://")
        && url
            .find(':')
            .is_none_or(|c| url.find('/').is_some_and(|s| s < c));
    let origin = if bare {
        normalise_origin(&format!("https://{url}"))?
    } else {
        normalise_origin(url)?
    };
    let (host, path) = origin.split_once('/')?;
    let host = match host {
        "ssh.github.com" => "github.com",
        "altssh.gitlab.com" => "gitlab.com",
        "altssh.bitbucket.org" => "bitbucket.org",
        h => h,
    };
    let path = if matches!(
        host,
        "github.com" | "gitlab.com" | "bitbucket.org" | "codeberg.org"
    ) {
        path.to_lowercase()
    } else {
        path.to_string()
    };
    Some(format!("{host}/{path}"))
}

/// Where an ssh URL's host is in it: `ssh://[user@]host[:port]/path`
/// (and `git+ssh://`, `ssh+git://`) or scp-like `[user@]host:path`. None
/// for any other URL.
fn ssh_host(url: &str) -> Option<(usize, usize)> {
    let (start, authority_end) = match url.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(
                scheme.to_ascii_lowercase().as_str(),
                "ssh" | "git+ssh" | "ssh+git"
            ) {
                return None;
            }
            let start = scheme.len() + 3;
            (start, start + rest.find('/').unwrap_or(rest.len()))
        }
        None => {
            let colon = url.find(':')?;
            if url[..colon].contains('/') {
                return None;
            }
            (0, colon)
        }
    };
    let host_start = url[start..authority_end]
        .rfind('@')
        .map_or(start, |i| start + i + 1);
    let host_end = match url[host_start..authority_end].find(':') {
        Some(i) if !url[host_start..].starts_with('[') => host_start + i,
        _ => authority_end,
    };
    (host_end > host_start).then_some((host_start, host_end))
}

/// The `HostName` `~/.ssh/config` gives `host` (D5 step 2), and the files
/// read: `Host` blocks and `Include` (globs, relative to `~/.ssh`)
/// followed, `Match` blocks ignored, the first value winning as ssh's
/// does.
fn ssh_hostname(home: &Path, host: &str) -> (Option<String>, Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut found = None;
    let mut applies = true;
    ssh_file(
        home,
        &home.join(".ssh").join("config"),
        host,
        &mut applies,
        &mut found,
        &mut files,
        0,
    );
    (found, files)
}

fn ssh_file(
    home: &Path,
    path: &Path,
    host: &str,
    applies: &mut bool,
    found: &mut Option<String>,
    files: &mut Vec<PathBuf>,
    depth: u8,
) {
    if depth > 8 || files.len() > 64 {
        return;
    }
    files.push(path.to_path_buf());
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k,
                v.trim_start_matches(|c: char| c.is_whitespace() || c == '=')
                    .trim(),
            ),
            None => (line, ""),
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => *applies = host_matches(value, host),
            "match" => *applies = false,
            "hostname" if *applies && found.is_none() => {
                let name = value
                    .trim_matches('"')
                    .replace("%h", host)
                    .to_ascii_lowercase();
                if !name.is_empty() {
                    *found = Some(name);
                }
            }
            "include" if *applies => {
                let outer = *applies;
                for pattern in value.split_whitespace().map(|p| p.trim_matches('"')) {
                    let p = match pattern.strip_prefix("~/") {
                        Some(rest) => home.join(rest),
                        None if Path::new(pattern).is_absolute() => PathBuf::from(pattern),
                        None => home.join(".ssh").join(pattern),
                    };
                    // A file added under a glob's directory changes it.
                    if p.file_name()
                        .is_some_and(|n| n.to_string_lossy().contains(['*', '?']))
                        && let Some(parent) = p.parent()
                    {
                        files.push(parent.to_path_buf());
                    }
                    for f in glob(&p) {
                        ssh_file(home, &f, host, applies, found, files, depth + 1);
                    }
                }
                *applies = outer;
            }
            _ => {}
        }
    }
}

/// Whether a `Host` line's patterns take `host`: one matching, none
/// negated matching.
fn host_matches(patterns: &str, host: &str) -> bool {
    let mut any = false;
    for p in patterns
        .split_whitespace()
        .map(|p| p.trim_matches('"').to_ascii_lowercase())
    {
        match p.strip_prefix('!') {
            Some(neg) if wild(neg.as_bytes(), host.as_bytes()) => return false,
            Some(_) => {}
            None => any |= wild(p.as_bytes(), host.as_bytes()),
        }
    }
    any
}

/// ssh's patterns: `*` any run, `?` any one character.
fn wild(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => wild(&p[1..], s) || (!s.is_empty() && wild(p, &s[1..])),
        (Some(b'?'), Some(_)) => wild(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => wild(&p[1..], &s[1..]),
        _ => false,
    }
}

/// The files `p` names, its last component a pattern, in order.
fn glob(p: &Path) -> Vec<PathBuf> {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![p.to_path_buf()];
    }
    let Some(parent) = p.parent() else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| wild(name.as_bytes(), e.file_name().to_string_lossy().as_bytes()))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// The common config's remotes and insteadOf rules, read as a file (D13).
fn files_config(common: &Path) -> Config {
    let mut config = Config::default();
    let text = std::fs::read_to_string(common.join("config")).unwrap_or_default();
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[') {
            let head = head.split(']').next().unwrap_or("");
            section = match head.split_once(char::is_whitespace) {
                Some((name, sub)) => format!(
                    "{}.{}",
                    name.to_ascii_lowercase(),
                    sub.trim().trim_matches('"')
                ),
                None => head.to_ascii_lowercase(),
            };
        } else if let Some((k, v)) = line.split_once('=')
            && !line.starts_with(['#', ';'])
        {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            config.take(&format!("{section}.{}", k.trim()), v);
        }
    }
    config
}

/// `url` with its longest-prefix `url.<base>.insteadOf` rewrite applied, as
/// git applies it (D5 step 1).
fn rewrite(url: &str, instead_of: &[(String, String)]) -> String {
    let url = url.trim();
    match instead_of
        .iter()
        .filter(|(_, prefix)| !prefix.is_empty() && url.starts_with(prefix.as_str()))
        .max_by_key(|(_, prefix)| prefix.len())
    {
        Some((base, prefix)) => format!("{base}{}", &url[prefix.len()..]),
        None => url.to_string(),
    }
}

/// A local project's id as gruntas writes it: letters and digits.
fn an_id(id: String) -> Option<String> {
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(id)
}

impl Resolver {
    /// The local project of `common` (D6): its id read, or written once.
    fn local(&self, common: &Path, alias: String) -> Resolution {
        let own = common.join(OWN_DIR);
        let id = (!self.read_only)
            .then(|| read_own(&own.join(LOCAL_ID_FILE)).and_then(an_id))
            .flatten()
            .or_else(|| {
                if self.read_only {
                    return None;
                }
                write_once(
                    &own,
                    LOCAL_ID_FILE,
                    &crate::e2e::hex(&crate::e2e::random::<8>()),
                )
                .and_then(an_id)
            });
        // Nowhere to write it (a read-only checkout, another's repository):
        // an id from where it is, the same every time it is read there.
        let id = id.unwrap_or_else(|| {
            crate::e2e::hex(
                &crate::e2e::labelled_hash(
                    b"gruntas local project",
                    common.as_os_str().as_encoded_bytes(),
                )[..8],
            )
        });
        Resolution::Local(LocalProject {
            id,
            alias,
            common_dir: common.to_path_buf(),
        })
    }
}

/// Whether `path` is what gruntas writes there, a plain file or directory,
/// never a link: a repository's files are not trusted, and a `.git/gruntas`
/// linked elsewhere must neither be written through nor read from.
fn plain(path: &Path, dir: bool) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| if dir { m.is_dir() } else { m.is_file() })
}

/// `own` there as a plain directory, made when it is not: false when it
/// can't be, or is a link.
fn own_dir(own: &Path) -> bool {
    // Written only into a git directory: a `.git` linked at anything else
    // has nothing written into it.
    if !own
        .parent()
        .is_some_and(|c| plain(c, true) && c.join("HEAD").is_file() && c.join("objects").is_dir())
    {
        return false;
    }
    if !plain(own, true) {
        let _ = std::fs::create_dir(own);
    }
    plain(own, true)
}

fn read_own(path: &Path) -> Option<String> {
    let own = path.parent()?;
    if !plain(own.parent()?, true) || !plain(own, true) || !plain(path, false) {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let v = text.trim();
    (!v.is_empty() && v.len() <= MOST_OWN && !v.contains(char::is_control)).then(|| v.to_string())
}

/// `value` written to `own/<file>`, in place of what was there. A write
/// that fails is no error: the choice is made again next time.
fn write_own(own: &Path, file: &str, value: &str) {
    if read_own(&own.join(file)).as_deref() == Some(value) {
        return;
    }
    if !own_dir(own) {
        return;
    }
    let tmp = own.join(format!(
        ".{file}.{}",
        crate::e2e::hex(&crate::e2e::random::<6>())
    ));
    let _ = write_new(&tmp, value).and_then(|()| std::fs::rename(&tmp, own.join(file)));
    let _ = std::fs::remove_file(&tmp);
}

/// `value` written to `own/<file>` unless one is there: what is there
/// after, the first writer's. None when nothing could be written or read.
fn write_once(own: &Path, file: &str, value: &str) -> Option<String> {
    if !own_dir(own) {
        return None;
    }
    let path = own.join(file);
    let tmp = own.join(format!(
        ".{file}.{}",
        crate::e2e::hex(&crate::e2e::random::<6>())
    ));
    write_new(&tmp, value).ok()?;
    // A hard link fails when the file is there: the first writer wins.
    let _ = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    read_own(&path)
}

/// `value` and a newline in a file made new at `path`: never through a
/// link left there.
fn write_new(path: &Path, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(format!("{value}\n").as_bytes())
}

/// Remembers `remote` as the one `dir`'s repository's project is read from
/// (D4: `gruntas project remote <name>`). Refused outside a repository and
/// for a remote it does not have, naming the ones it has.
pub fn choose_remote(dir: &Path, remote: &str) -> Result<Resolution, String> {
    let (common, top) = match locate(dir) {
        Located::Repo(c, top) => (c, top),
        Located::Orphaned(worktree) => return Err(Unresolved::OrphanedWorktree { worktree }.line()),
        Located::NotARepo => {
            return Err("Not in a git repository: run gruntas project remote in one".into());
        }
    };
    let r = Resolver::default();
    let config = r
        .git_config(&top, &common)
        .map(|(c, _)| c)
        .unwrap_or_else(|| files_config(&common));
    let Some((_, url)) = config.remotes.iter().find(|(n, _)| n == remote) else {
        let names: Vec<&str> = config.remotes.iter().map(|(n, _)| n.as_str()).collect();
        return Err(match names.as_slice() {
            [] => format!(
                "This repo has no remote {remote:?}, and no remotes at all: add one with git remote add"
            ),
            _ => format!(
                "This repo has no remote {remote:?}. Its remotes: {}",
                names
                    .iter()
                    .map(|n| n.escape_debug().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    };
    if r.canonical(url, &config.instead_of).0.is_none() {
        return Err(format!(
            "Remote {remote:?} names no project (a local path, or a URL with no repository in it): pick a remote with a URL (git remote -v lists them)"
        ));
    }
    let own = common.join(OWN_DIR);
    write_own(&own, REMOTE_FILE, remote);
    if read_own(&own.join(REMOTE_FILE)).as_deref() != Some(remote) {
        return Err(format!(
            "{} could not be written",
            own.join(REMOTE_FILE).display()
        ));
    }
    Ok(r.cached(dir))
}

impl Resolver {
    /// A project's origin as a person types it or as a list was filed under
    /// it before this build (`github-work/trip1/gruntas`, any remote URL),
    /// canonicalised by D5 as far as needs no repository: an undotted
    /// host's ssh config `HostName`, the host equivalences, the path's
    /// case folded where the host folds it. None for what names no origin.
    pub fn canonical_name(&self, name: &str) -> Option<String> {
        let name = name.trim();
        let bare = !name.contains("://")
            && name
                .find(':')
                .is_none_or(|c| name.find('/').is_some_and(|s| s < c));
        if !bare {
            return self.canonical(name, &[]).0;
        }
        let (host, path) = name.split_once('/')?;
        let host = match self.home() {
            Some(home)
                if !host.is_empty()
                    && host.len() <= MOST_HOST
                    && !host.contains(['.', '[', ':']) =>
            {
                ssh_hostname(&home, &host.to_ascii_lowercase())
                    .0
                    .unwrap_or_else(|| host.to_string())
            }
            _ => host.to_string(),
        };
        canonicalise_typed(&format!("{host}/{path}"))
    }
}

/// `dir`'s project's canonical origin, and the URL a clone elsewhere is
/// made from: its remote's, insteadOf applied as git applies it. None
/// without a project.
pub fn remote_url(dir: &Path) -> Option<(String, String)> {
    let Resolution::Project(p) = cached(dir) else {
        return None;
    };
    let Located::Repo(_, top) = locate(dir) else {
        return None;
    };
    let config = Resolver::default()
        .git_config(&top, &p.common_dir)
        .map(|(c, _)| c)
        .unwrap_or_else(|| files_config(&p.common_dir));
    let url = config
        .remotes
        .iter()
        .find(|(n, _)| *n == p.remote)?
        .1
        .clone();
    Some((p.origin, rewrite(&url, &config.instead_of)))
}

/// A fork's upstream (projects D15): the canonical origin of the remote
/// named `upstream` in the repository whose common git directory is
/// `common`, read from its files alone; none without one, or one that
/// names no project (a local path).
pub fn upstream(common: &Path) -> Option<String> {
    let config = files_config(common);
    let url = config
        .remotes
        .iter()
        .find(|(n, _)| n == "upstream")?
        .1
        .clone();
    Resolver::default().canonical(&url, &config.instead_of).0
}

/// What `cmd` prints, when it ends well before `deadline` passes; killed
/// past it.
fn bounded(mut cmd: std::process::Command, deadline: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.by_ref().take(1 << 20).read_to_end(&mut out);
        out
    });
    let until = std::time::Instant::now() + deadline;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(2))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().ok()?;
    // 1: no key matched, which is no remote and no rule.
    match status?.code() {
        Some(0) => Some(out),
        Some(1) => Some(Vec::new()),
        _ => None,
    }
}

/// The default alias of a canonical origin (D11): its last path segment,
/// lower-cased, with anything outside `[a-z0-9._-]` as `-`, within the
/// alias's length, and never the reserved `local` (`local-repo` then).
/// PJ03 adds the fallbacks for a colliding one.
pub fn default_alias(origin: &str) -> String {
    let seg = origin.rsplit('/').next().unwrap_or(origin).to_lowercase();
    let mut alias: String = seg
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    alias.truncate(crate::store::project::MAX_ALIAS);
    match alias.as_str() {
        "" => "repo".into(),
        "local" => "local-repo".into(),
        _ => alias,
    }
}

fn basename(common_dir: &Path) -> String {
    let top = if common_dir.file_name().is_some_and(|n| n == ".git") {
        common_dir.parent().unwrap_or(common_dir)
    } else {
        common_dir
    };
    top.file_name()
        .map(|n| {
            n.to_string_lossy()
                .trim_end_matches(".git")
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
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
                assert_eq!(
                    p.origin, "github.com/trip1/gruntas",
                    "github.com folds the path's case (D5)"
                );
                assert_eq!(p.id_origin, p.origin);
                assert_eq!(p.alias, "gruntas");
            }
            other => panic!("{other:?}"),
        }
        std::fs::write(dir.join("repo/.git/config"), "[core]\n\tbare = false\n").unwrap();
        assert!(matches!(
            resolve_files_only(&dir.join("repo")),
            Resolution::Local(_)
        ));
        // `plain` sits under the temp dir, which may itself be in a repo on a
        // developer's machine; only a directory with no `.git` above it is
        // not a repo.
        if common_dir(&dir.join("plain")).is_none() {
            assert_eq!(resolve_files_only(&dir.join("plain")), Resolution::NotARepo);
        }
        // The id lists are filed under today (D7): unchanged.
        let ids = IdKey::mint();
        for spelling in [
            "git@github.com:trip1/gruntas.git",
            "https://github.com/trip1/gruntas",
            "https://gitlab.example/Trip1/Gruntas",
        ] {
            std::fs::write(
                dir.join("repo/.git/config"),
                format!("[remote \"origin\"]\n\turl = {spelling}\n"),
            )
            .unwrap();
            let Resolution::Project(p) = resolve_files_only(&dir.join("repo")) else {
                panic!("{spelling} resolves to a project")
            };
            assert_eq!(
                Some(p.id(&ids)),
                ids.project(spelling),
                "the resolver's id is the one lists are filed under: {spelling}"
            );
        }
        for (origin, alias) in [
            ("github.com/x/local", "local-repo"),
            ("github.com/x/A+B~c", "a-b-c"),
            ("github.com/x/Grüntas", "gr-ntas"),
        ] {
            assert_eq!(default_alias(origin), alias);
            assert_eq!(
                crate::store::project::check_alias(&default_alias(origin)),
                Ok(()),
                "{origin}"
            );
        }
        let u = Resolution::Unresolved(Unresolved::SeveralRemotes {
            remotes: vec!["a".into(), "b".into()],
        });
        assert_eq!(u.label(), "unresolved");
        assert_eq!(
            u.refusal().as_deref(),
            Some(
                "This repo has several remotes and none is origin. Pick one with gruntas project remote <name>"
            )
        );
        assert_eq!(Resolution::NotARepo.label(), "not a repo");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// PJ02 (D5): a project typed in canonical form reads as itself.
    #[test]
    fn pj02_canonicalise_is_idempotent_and_folds_case_where_the_host_does() {
        // A project typed in canonical form reads as itself, case folded
        // where the host folds it; a key that is no origin is none.
        for (typed, want) in [
            ("github.com/Acme/App", Some("github.com/acme/app")),
            ("git.example.com/Acme/App", Some("git.example.com/Acme/App")),
            ("ssh://git@ssh.github.com:443/A/B", Some("github.com/a/b")),
            ("local:0123abcd", None),
            ("unresolved", None),
            ("/srv/x.git", None),
            ("file:///srv/x.git", None),
        ] {
            assert_eq!(canonicalise_typed(typed).as_deref(), want, "{typed}");
            if let Some(w) = want {
                assert_eq!(canonicalise_typed(w).as_deref(), Some(w), "idempotent: {w}");
            }
        }
        // A remote's URL with no scheme or colon is a path to git: local.
        for path in ["mirrors/app.git", "git.example.com/repo"] {
            assert_eq!(canonicalise(path), None, "{path}");
        }
    }

    /// PJ06 (R-PRJ-6): a stored common directory resolves as the worktree
    /// does — through a linked `.git`, to the same local id — and one that
    /// is gone is no repository's, never a local project made up from it.
    #[cfg(unix)]
    #[test]
    fn pj06_a_stored_common_dir_resolves_as_its_worktree_and_a_gone_one_to_none() {
        let dir = std::env::temp_dir().join(format!("gruntas-pj06-common-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let real = dir.join("real.git");
        std::fs::create_dir_all(real.join("objects")).unwrap();
        std::fs::create_dir_all(real.join("refs")).unwrap();
        std::fs::write(real.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(real.join("config"), "[core]\n").unwrap();
        let top = dir.join("notes");
        std::fs::create_dir_all(&top).unwrap();
        std::os::unix::fs::symlink(&real, top.join(".git")).unwrap();
        let Resolution::Local(live) = resolve_files_only(&top) else {
            panic!("no remote: local")
        };
        let Resolution::Local(stored) = resolve_common_dir(&top.join(".git")) else {
            panic!("no remote: local")
        };
        assert_eq!(stored.id, live.id, "the same id through the link");
        assert_eq!(
            resolve_common_dir(&dir.join("moved/.git")),
            Resolution::NotARepo
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// PJ02 (D6, D13): told its common directory, the resolver reads that
    /// one's config, never a planted local id; nothing goes through a link.
    #[cfg(unix)]
    #[test]
    fn pj02_a_planted_id_and_a_linked_git_dir_are_not_trusted() {
        let dir = std::env::temp_dir().join(format!("gruntas-pj02-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Told its common directory, the resolver reads that one's config,
        // never a planted local id, and writes nothing there.
        let planted = dir.join("planted/.git");
        std::fs::create_dir_all(planted.join(OWN_DIR)).unwrap();
        std::fs::write(planted.join("config"), "[core]\n").unwrap();
        std::fs::write(
            planted.join(OWN_DIR).join(LOCAL_ID_FILE),
            "0123456789abcdef\n",
        )
        .unwrap();
        let Resolution::Local(l) = Resolver::default().resolve_common(&planted) else {
            panic!("no remote: local")
        };
        assert_ne!(
            l.id, "0123456789abcdef",
            "a planted id is not taken in another's repository"
        );
        assert_eq!(
            former_local(&planted).as_deref(),
            Some("local:0123456789abcdef")
        );
        std::fs::write(planted.join(OWN_DIR).join(LOCAL_ID_FILE), "../../etc\n").unwrap();
        assert_eq!(
            former_local(&planted),
            None,
            "only an id gruntas could have written is adopted"
        );
        // A `.git` linked at something that is no git directory is never
        // written into.
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("config"), "[core]\n").unwrap();
        std::fs::create_dir_all(dir.join("linked")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("linked/.git")).unwrap();
        assert!(matches!(
            resolve_files_only(&dir.join("linked")),
            Resolution::Local(_)
        ));
        assert!(
            !elsewhere.join(OWN_DIR).exists(),
            "nothing written into what isn't a git directory"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
