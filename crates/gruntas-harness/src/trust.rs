//! Which repositories a backend may run in (R-BACK-6). A vendor's agent
//! runs what a repository configures it to run — Claude Code its hooks
//! (`.claude/settings.json`) and MCP servers (`.mcp.json`) without its trust
//! dialog under `-p`; Codex what its project config layers (a `.codex/`
//! anywhere from the working directory up to the repository root) name — so
//! a repository someone else wrote can run code the moment a backend starts
//! in it. Before a backend is spawned, gruntas asks its own question, and
//! remembers the answer here.
//!
//! The unit of trust is the repository: the nearest ancestor of the working
//! directory holding a `.git`, else the working directory itself. Trust is
//! that exact directory: a repository cloned inside a trusted one — a
//! vendored checkout, a test fixture — is its own and is asked about on its
//! own, since its hooks are someone else's. The home directory and `/` are
//! never recorded: trusting either would trust every directory without a
//! `.git` of its own under it (a home kept in git for its dotfiles is the
//! usual way to get there). The list lives in gruntas's home as
//! `trusted.json`, `0600`, replaced by rename; it is a host's own record and
//! never syncs. A record carries a fingerprint of every file of the
//! repository that can run code (`FINGERPRINTED`): one added or changed
//! since — a `git pull` — puts the repository back to untrusted, and the
//! question names the file. Local-only files (`.claude/settings.local.json`,
//! which is not in git) are not fingerprinted. The host consults it for
//! what a repository would widen (`crate::permissions::settings`) and the
//! MCP servers its `.mcp.json` would start (`crate::mcp`).

use crate::engine::EngineError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const FILE: &str = "trusted.json";
/// Beside `FILE`: the worktrees trusted for one delegated task each (FL21).
pub const GRANTS: &str = "task-trusted.json";

/// Asked before a backend is spawned in a repository, with the
/// repository's root: `Ok` to go ahead, or the refusal to report. The
/// client decides how — a list, a flag, a prompt — so the host stays free
/// of terminals.
pub type Gate = Arc<dyn Fn(&Path) -> Result<(), EngineError> + Send + Sync>;

/// A gate for a host that never runs a backend, or a test that trusts
/// everything it made.
pub fn allow_all() -> Gate {
    Arc::new(|_| Ok(()))
}

/// The repository a working directory belongs to, canonical: what trust is
/// granted to.
pub fn root(cwd: &Path) -> PathBuf {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    cwd.ancestors().find(|d| d.join(".git").symlink_metadata().is_ok()).map(Path::to_path_buf).unwrap_or(cwd)
}

/// The paths of a repository that can run code as the person, fingerprinted
/// when it is trusted: what Claude Code reads from a project (settings and
/// their hooks, hook scripts kept under `.claude/hooks`, commands, agents,
/// skills), what Codex layers from `.codex` (config, rules, hooks), and
/// gruntas's own agent definitions and `.gruntas/config.json` (hooks, allow rules
/// and the worktree setup command). A directory is every file under it. The
/// project settings, hooks, `.codex` and `.gruntas/config.json` of every
/// directory below the root count too (`roots_of_prints`). Not covered: a
/// script a hook or server names from elsewhere in the repository.
/// `.mcp.json` is covered by its own servers digest (`Listed::mcp`).
/// `.claude/settings.local.json` is left out: it is not in git, so a pull
/// cannot change it, and the person edits it themselves.
pub const FINGERPRINTED: &[&str] = &[".claude/settings.json", ".claude/hooks", ".claude/commands", ".claude/agents", ".claude/skills", ".gruntas/agents", ".gruntas/config.json", ".codex"];

/// What a backend would run of the repository's own, found in it: the
/// reason the question is asked, shown with it.
pub fn what_runs(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for (file, what) in [
        (".claude/settings.json", "its hooks and settings"),
        (".claude/settings.local.json", "its local hooks and settings"),
        (".mcp.json", "its MCP servers"),
        (".claude/hooks", "its hook scripts"),
        (".claude/commands", "its commands"),
        (".claude/agents", "its agents"),
        (".claude/skills", "its skills"),
        (".gruntas/agents", "gruntas agent definitions"),
        (".codex", "Codex's project config, rules and hooks"),
    ] {
        if root.join(file).symlink_metadata().is_ok() {
            found.push(format!("{file} ({what})"));
        }
    }
    found
}

/// The refusal a gate reports for a repository nobody trusted.
pub fn untrusted(root: &Path, how: &str) -> EngineError {
    let runs = what_runs(root);
    let found = if runs.is_empty() { String::new() } else { format!(" (it has {})", runs.join(", ")) };
    EngineError::new(
        "untrusted_directory",
        format!(
            "{} is not a repository you have trusted, and a backend (Claude Code, Codex) runs what a repository configures it to, such as hooks and MCP servers, once it starts there{found}. {how}",
            root.display()
        ),
    )
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Listed {
    #[serde(default)]
    directories: Vec<String>,
    /// For each trusted repository whose `.mcp.json` named servers when it
    /// was trusted, a digest of those servers. Trust covers the servers the
    /// person was shown: one added or changed since — a `git pull` — puts
    /// the repository back to untrusted until it is asked about again.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    mcp: std::collections::BTreeMap<String, String>,
    /// For each trusted repository, a digest of every fingerprinted file
    /// that was there when it was trusted (`FINGERPRINTED`), by path from
    /// the root. A repository listed without an entry here was trusted
    /// before files were fingerprinted: `Store::changes` holds it to the
    /// files' ages instead, and the next write upgrades it.
    #[serde(default)]
    files: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

/// What `Store::changes` reports for a file a legacy record cannot vouch
/// for, and what such a file is recorded as: a digest nothing matches.
const STALE: &str = "changed-before-upgrade";

const MAX_FILES: usize = 4000;
const MAX_FILE: u64 = 32 << 20;
const MAX_DEPTH: usize = 12;
const MAX_DIRS: usize = 20000;
const MAX_BYTES: u64 = 256 << 20;
const MAX_VISITS: usize = 20000;
const MAX_DEPTH_DIRS: usize = 6;

type Prints = std::collections::BTreeMap<String, (String, Option<std::time::SystemTime>)>;

/// What `fingerprints` records when a limit cut it short: a different digest
/// every time, so a repository too big to fingerprint is never remembered as
/// unchanged.
const TRUNCATED: &str = "(too many files to fingerprint)";

/// Folders that hold dependencies or caches, too big to look through for
/// nested settings. One is skipped only while git tracks nothing in it: a
/// committed `venv/.claude/settings.json` is the repository's like any other,
/// and a session started in that folder would read it.
const DEPENDENCY_DIRS: &[&str] = &["node_modules", "target", ".venv", "venv", "__pycache__", ".mypy_cache", ".pytest_cache", ".tox", ".next", ".gradle", ".terraform", ".cache"];

/// Every directory of `root` that holds a file git tracks, at any depth, from
/// one listing: no pathspec the repository's names could bend, and one git
/// however many folders there are. Run without the repository's hooks or
/// fsmonitor (`gruntas_api::git::query`), since it is not trusted yet. Without
/// git, nothing is tracked.
fn tracked_dirs(root: &Path) -> std::collections::HashSet<String> {
    let mut dirs = std::collections::HashSet::new();
    let Ok(out) = gruntas_api::git::query(root).and_then(|mut c| c.args(["ls-files", "-z", "--cached"]).stderr(std::process::Stdio::null()).output()) else {
        return dirs;
    };
    if !out.status.success() {
        return dirs;
    }
    for path in out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8_lossy(path);
        let mut end = path.len();
        // An ancestor already in the set has its own ancestors in it too.
        while let Some(i) = path[..end].rfind('/') {
            if !dirs.insert(path[..i].to_string()) {
                break;
            }
            end = i;
        }
    }
    dirs
}

/// The paths to fingerprint, from the root: `FINGERPRINTED`, and the same
/// project files of every directory below it that a session could start in
/// (a vendor reads `.claude/settings.json` and Codex a `.codex` from the
/// working directory up to the root). A directory with a `.git` of its own is
/// a repository asked about on its own. Bounded in directories and depth.
fn roots_of_prints(root: &Path) -> (Vec<String>, bool) {
    let mut paths: Vec<String> = FINGERPRINTED.iter().map(|p| p.to_string()).collect();
    let (mut seen, mut cut) = (0, false);
    // Listed on the first dependency folder met, at most once.
    let mut tracked: Option<std::collections::HashSet<String>> = None;
    // Shallow first and in name order, so the directories looked into are
    // the same every time and a limit leaves out the deepest, not a branch.
    let mut queue = std::collections::VecDeque::from([(String::new(), 0usize)]);
    while let Some((rel, depth)) = queue.pop_front() {
        let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(&rel) };
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<String> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for name in names {
            if matches!(name.as_str(), ".git" | ".claude" | ".codex" | ".gruntas") {
                continue;
            }
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if DEPENDENCY_DIRS.contains(&name.as_str()) && !tracked.get_or_insert_with(|| tracked_dirs(root)).contains(&sub) {
                continue;
            }
            if root.join(&sub).join(".git").symlink_metadata().is_ok() {
                continue;
            }
            // Deeper than a session would start is left alone, and is not a
            // change; a tree wider than the limit is, since which of its
            // directories hold a settings file is then unknown.
            if depth >= MAX_DEPTH_DIRS {
                continue;
            }
            seen += 1;
            if seen > MAX_DIRS {
                cut = true;
                continue;
            }
            for f in [".claude/settings.json", ".claude/hooks", ".codex", ".gruntas/config.json"] {
                paths.push(format!("{sub}/{f}"));
            }
            queue.push_back((sub, depth + 1));
        }
    }
    (paths, cut)
}

/// Each fingerprinted file of `root` with its digest and modification time:
/// regular files, and symlinks, which are followed when they point inside
/// the repository (their target's contents count) and are otherwise hashed
/// by their target's text, so a FIFO or a link out reads nothing. Bounded
/// in count, depth and size (every path looked at, links included); a limit hit is recorded as a change, and bytes read are bounded overall.
fn fingerprints(root: &Path) -> Prints {
    use sha2::Digest;
    fn walk(root: &Path, canon_root: &Path, rel: &str, depth: usize, budget: &mut (usize, u64), out: &mut Prints) {
        if out.len() >= MAX_FILES || budget.0 > MAX_VISITS {
            out.insert(TRUNCATED.into(), (nonce(), None));
            return;
        }
        let path = root.join(rel);
        let Ok(mut meta) = path.symlink_metadata() else { return };
        // Every path that exists counts, so a directory link back up the
        // tree ends in the limit rather than in a walk of every route.
        budget.0 += 1;
        let mut link = None;
        if meta.file_type().is_symlink() {
            let inside = path.canonicalize().ok().filter(|c| c.starts_with(canon_root));
            match inside.and_then(|_| path.metadata().ok()) {
                Some(m) => meta = m,
                None => link = Some(std::fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default()),
            }
        }
        let digest = if let Some(target) = link {
            sha2::Sha256::digest(format!("link:{target}").as_bytes())
        } else if meta.is_dir() {
            if depth >= MAX_DEPTH {
                out.insert(TRUNCATED.into(), (nonce(), None));
            } else if let Ok(entries) = std::fs::read_dir(&path) {
                let mut names: Vec<_> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                names.sort();
                for n in names {
                    walk(root, canon_root, &format!("{rel}/{n}"), depth + 1, budget, out);
                }
            }
            return;
        } else if meta.is_file() {
            let mut h = sha2::Sha256::new();
            // Streamed, so a large file costs no memory, and read no further
            // than the file or the whole walk may be: past either, it is
            // never taken as unchanged.
            let allowed = MAX_FILE.min(MAX_BYTES.saturating_sub(budget.1));
            if meta.len() > allowed {
                out.insert(TRUNCATED.into(), (nonce(), None));
            }
            budget.1 += meta.len().min(allowed);
            let mut f = std::fs::File::open(&path).ok().map(|f| std::io::BufReader::new(std::io::Read::take(f, allowed)));
            let mut buf = [0u8; 64 * 1024];
            while let Some(r) = f.as_mut() {
                match std::io::Read::read(r, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => h.update(&buf[..n]),
                }
            }
            #[cfg(unix)]
            h.update([std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) as u8 & 0o111]);
            h.finalize()
        } else {
            return;
        };
        out.insert(rel.to_string(), (digest.iter().map(|b| format!("{b:02x}")).collect(), meta.modified().ok()));
    }
    fn nonce() -> String {
        format!("{:?}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default())
    }
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut out = Prints::new();
    let mut budget = (0, 0);
    let (paths, cut) = roots_of_prints(root);
    for p in &paths {
        walk(root, &canon_root, p, 0, &mut budget, &mut out);
    }
    if cut {
        out.insert(TRUNCATED.into(), (nonce(), None));
    }
    out
}

/// What a repository's code-running files are (FL21): each fingerprinted
/// file's digest by path from the root (`FINGERPRINTED`), and the digest of
/// the MCP servers its `.mcp.json` names. The same as a trust record keeps,
/// so a supervisor's trust can travel with a delegated task, pinned to it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Print {
    pub files: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<String>,
}

/// The print of the repository at `root`, read now.
pub fn print(root: &Path) -> Print {
    Print { files: fingerprints(root).into_iter().map(|(p, (d, _))| (p, d)).collect(), mcp: crate::mcp::project_digest(root) }
}

impl Print {
    /// The files `now` has that are not as they are in `self`: added,
    /// changed or removed, by path from the root, `.mcp.json` for its
    /// servers, in order; nothing in a name a terminal would act on kept. A
    /// print a limit cut short always differs. Empty when they match.
    pub fn differs(&self, now: &Print) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.mcp != now.mcp {
            out.push(".mcp.json".into());
        }
        let paths: std::collections::BTreeSet<&String> = self.files.keys().chain(now.files.keys()).collect();
        out.extend(paths.into_iter().filter(|p| self.files.get(*p) != now.files.get(*p)).map(|p| p.chars().map(|c| if c.is_control() { '?' } else { c }).collect()));
        out
    }
}

/// Why `root` may not be remembered as trusted, if it may not: it is `/`,
/// or the home directory.
pub fn unrecordable(root: &Path, home: Option<&Path>) -> Option<String> {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let root = canon(root);
    if root.parent().is_none() {
        return Some("/ is every directory on the machine".into());
    }
    if home.filter(|h| !h.as_os_str().is_empty()).is_some_and(|h| canon(h) == root) {
        return Some(format!("{} is your home directory, and trusting it would trust every directory under it that is not a repository of its own", root.display()));
    }
    None
}

/// How long a trusted directory's check may take before it is left out
/// (`Store::directories_answering`): under the time a machine is listed
/// online past its last announcement, which waits for it.
const ANSWERS_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// The directories whose check has not returned past its time: each has one
/// thread still in it, so none is given another.
static HELD_UP: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Those of `all` that `holds` says yes to, in order, each given `within` to
/// answer. They are checked on a thread of their own, one after another; one
/// that takes longer keeps that thread, and a new one goes on with the rest.
fn answering(all: Vec<PathBuf>, within: std::time::Duration, holds: Arc<dyn Fn(&Path) -> bool + Send + Sync>) -> Vec<PathBuf> {
    use std::sync::mpsc::RecvTimeoutError;
    let held_up = || HELD_UP.lock().unwrap_or_else(|e| e.into_inner());
    let mut left: std::collections::VecDeque<PathBuf> = {
        let held = held_up();
        all.into_iter().filter(|d| !held.contains(d)).collect()
    };
    let mut out = Vec::new();
    while !left.is_empty() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (batch, check) = (left.clone(), holds.clone());
        let started = std::thread::Builder::new().name("gruntas-trusted".into()).spawn(move || {
            for d in batch {
                let ok = check(&d);
                // Under the lock the one waiting marks it under, so it is
                // either answered in time or unmarked here, never neither.
                let mut held = HELD_UP.lock().unwrap_or_else(|e| e.into_inner());
                held.remove(&d);
                if tx.send(ok).is_err() {
                    return;
                }
            }
        });
        if started.is_err() {
            return out;
        }
        while let Some(d) = left.pop_front() {
            let mut answer = rx.recv_timeout(within);
            if answer == Err(RecvTimeoutError::Timeout) {
                let mut held = held_up();
                answer = rx.try_recv().map_err(|_| RecvTimeoutError::Timeout);
                if answer.is_err() && held.insert(d.clone()) {
                    eprintln!("gruntas: {} does not answer, so this machine offers no work in it until it does. If macOS asks whether gruntas may access that folder, answer it on this machine's screen", d.display());
                }
            }
            match answer {
                Ok(true) => out.push(d),
                Ok(false) => {}
                // Held up, or its check failed outright: the rest go on
                // without it, on a thread of their own.
                Err(_) => break,
            }
        }
    }
    out
}

/// The trusted-directories file.
#[derive(Debug, Clone)]
pub struct Store {
    /// None without a home: nothing is trusted, and nothing remembered.
    path: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl Store {
    /// The file, and the home directory it will never record.
    pub fn new(path: Option<PathBuf>, home: Option<PathBuf>) -> Store {
        Store { path, home }
    }

    fn read(&self) -> Result<Listed, String> {
        let Some(path) = &self.path else { return Ok(Listed::default()) };
        match std::fs::read(path) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{} is not valid JSON: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Listed::default()),
            Err(e) => Err(format!("reading {}: {e}", path.display())),
        }
    }

    /// Whether `root` itself was trusted — not a directory above it — on the
    /// list, or for one delegated task (`grant`). A file that cannot be
    /// read trusts nothing, and neither does an entry for the home
    /// directory or `/`, however it got there.
    pub fn trusts(&self, root: &Path) -> bool {
        self.listed_trusts(root) || self.granted(root)
    }

    fn listed_trusts(&self, root: &Path) -> bool {
        let Ok(listed) = self.read() else { return false };
        unrecordable(root, self.home.as_deref()).is_none()
            && listed.directories.iter().any(|d| Path::new(d) == root)
            && self.changes_in(&listed, root).is_empty()
    }

    /// The print of `root` when the list trusts it (FL21): what a
    /// supervisor sends with a task delegated from it. None when it is not
    /// trusted, or is trusted only for a task.
    pub fn print_of(&self, root: &Path) -> Option<Print> {
        self.listed_trusts(root).then(|| print(root))
    }

    /// Where the trust given to single tasks is kept (FL21): beside the
    /// list, never in it, so the list stays the person's own.
    fn grants_path(&self) -> Option<PathBuf> {
        self.path.as_ref().map(|p| p.with_file_name(GRANTS))
    }

    fn read_grants(&self) -> Listed {
        self.grants_path().and_then(|p| std::fs::read(p).ok()).and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }

    fn granted(&self, root: &Path) -> bool {
        let listed = self.read_grants();
        unrecordable(root, self.home.as_deref()).is_none() && listed.directories.iter().any(|d| Path::new(d) == root) && listed.files.contains_key(&root.display().to_string()) && self.changes_in(&listed, root).is_empty()
    }

    /// Trusts `root`, a worktree gruntas made for one delegated task, for
    /// that task alone (FL21): pinned to its files as they are now, as the
    /// list pins a repository, and kept apart from the list, which it never
    /// changes. Never announced or offered; gone with its worktree (each
    /// write drops the grants whose directory is gone).
    pub fn grant(&self, root: &Path) -> Result<(), String> {
        if let Some(why) = self.refuses(root) {
            return Err(format!("{} is not trusted for the task: {why}", root.display()));
        }
        let path = self.grants_path().ok_or("there is no home directory to keep the task's trust in")?;
        // Tasks run on threads of their own: one read-and-write at a time.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut listed = self.read_grants();
        listed.directories.retain(|d| Path::new(d).exists());
        listed.files.retain(|d, _| Path::new(d).exists());
        listed.mcp.retain(|d, _| Path::new(d).exists());
        let key = root.display().to_string();
        let Print { files, mcp } = print(root);
        listed.files.insert(key.clone(), files);
        match mcp {
            Some(d) => listed.mcp.insert(key.clone(), d),
            None => listed.mcp.remove(&key),
        };
        if !listed.directories.contains(&key) {
            listed.directories.push(key);
        }
        write_listed(&path, &listed)
    }

    /// The listed repositories `trusts` still holds for, in the list's
    /// order: what the host daemon announces it will start a session in
    /// (R-HOST-3). Never the home directory or `/`; none when the file does
    /// not read.
    pub fn directories(&self) -> Vec<PathBuf> {
        // One read of the file for all of them, as `trusts` reads it.
        let Ok(listed) = self.read() else { return Vec::new() };
        listed
            .directories
            .iter()
            .map(PathBuf::from)
            .filter(|d| unrecordable(d, self.home.as_deref()).is_none() && self.changes_in(&listed, d).is_empty())
            .collect()
    }

    /// `directories`, one that does not answer within `ANSWERS_WITHIN` left
    /// out: macOS holds a read in Downloads, Documents or on the Desktop
    /// until the person answers its prompt, which a locked screen never
    /// shows, and a network disk that went away holds one for good. What
    /// could not be checked is not trusted. It is asked about once in
    /// host.log, and looked at again once that read returns.
    pub fn directories_answering(&self) -> Vec<PathBuf> {
        let Ok(listed) = self.read() else { return Vec::new() };
        let all = listed.directories.iter().map(PathBuf::from).collect();
        let store = self.clone();
        answering(all, ANSWERS_WITHIN, Arc::new(move |d: &Path| unrecordable(d, store.home.as_deref()).is_none() && store.changes_in(&listed, d).is_empty()))
    }

    /// The files of `root` that can run code and are not as they were when it
    /// was trusted — added or changed since, by path from the root, `.mcp.json`
    /// for its servers: why a trusted repository is asked about again. Empty
    /// when `root` is not listed (nothing was trusted to change) or nothing
    /// changed. Local-only files are never among them.
    pub fn changes(&self, root: &Path) -> Vec<String> {
        let Ok(listed) = self.read() else { return Vec::new() };
        if !listed.directories.iter().any(|d| Path::new(d) == root) {
            return Vec::new();
        }
        self.changes_in(&listed, root)
    }

    fn changes_in(&self, listed: &Listed, root: &Path) -> Vec<String> {
        let key = root.display().to_string();
        let mut changed = Vec::new();
        if listed.mcp.get(&key).cloned() != crate::mcp::project_digest(root) {
            changed.push(".mcp.json".to_string());
        }
        let now = fingerprints(root);
        match listed.files.get(&key) {
            Some(was) => changed.extend(now.into_iter().filter(|(p, (d, _))| was.get(p) != Some(d)).map(|(p, _)| p)),
            None => {
                // Trusted before files were fingerprinted: a file counts as
                // unchanged when it is older than the record, which is
                // as old as the list was last written.
                let since = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
                changed.extend(now.into_iter().filter(|(_, (_, m))| !matches!((m, since), (Some(m), Some(s)) if *m < s)).map(|(p, _)| p));
            }
        }
        changed
    }

    /// The refusal for a repository nobody trusted, naming the files that
    /// changed since it was, if it was. The names are the repository's, so
    /// nothing in them a terminal would act on is kept.
    pub fn untrusted(&self, root: &Path, how: &str) -> EngineError {
        let changed = self.changes(root);
        if changed.is_empty() {
            return untrusted(root, how);
        }
        let named: Vec<String> = changed.iter().map(|p| p.chars().map(|c| if c.is_control() { '?' } else { c }).collect()).collect();
        untrusted(root, &format!("It was trusted before, but {} changed since. {how}", named.join(", ")))
    }

    /// What the list says of `root`'s MCP servers: `None` when `root` is not
    /// listed at all (trusted, if at all, by `--trust` or for this run), else
    /// the digest its `.mcp.json` servers were trusted with, if any.
    pub fn recorded_mcp(&self, root: &Path) -> Option<Option<String>> {
        let key = root.display().to_string();
        let held = |listed: Listed| listed.directories.contains(&key).then(|| listed.mcp.get(&key).cloned());
        // A worktree trusted for one task (FL21) is held to its servers as
        // they were granted, as a listed repository is.
        self.read().ok().and_then(held).or_else(|| held(self.read_grants()))
    }

    /// Why `root` cannot be remembered, if it cannot.
    pub fn refuses(&self, root: &Path) -> Option<String> {
        unrecordable(root, self.home.as_deref())
    }

    /// Gives every listed repository but `except` that predates fingerprints
    /// the ones it holds for: a file older than the list stays as it is
    /// now, any other is recorded as changed. Done before the list is
    /// written, since writing moves the age the others are held to. True when
    /// it changed anything.
    fn upgrade(&self, listed: &mut Listed, except: &str) -> bool {
        let legacy: Vec<String> = listed.directories.iter().filter(|d| d.as_str() != except && !listed.files.contains_key(*d)).cloned().collect();
        let mut any = false;
        for d in legacy {
            let was = self.changes_in(listed, Path::new(&d));
            let held: std::collections::BTreeMap<String, String> = fingerprints(Path::new(&d)).into_iter().map(|(p, (dg, _))| { let dg = if was.contains(&p) { STALE.to_string() } else { dg }; (p, dg) }).collect();
            listed.files.insert(d, held);
            any = true;
        }
        any
    }

    /// Remembers `root` as trusted.
    pub fn trust(&self, root: &Path) -> Result<(), String> {
        if let Some(why) = self.refuses(root) {
            return Err(format!("{} is not remembered as trusted: {why}", root.display()));
        }
        let mut listed = self.read()?;
        let digest = crate::mcp::project_digest(root);
        let current: std::collections::BTreeMap<String, String> = fingerprints(root).into_iter().map(|(p, (d, _))| (p, d)).collect();
        let key = root.display().to_string();
        let others = self.upgrade(&mut listed, &key);
        let root = key;
        if !others && listed.directories.contains(&root) && listed.mcp.get(&root) == digest.as_ref() && listed.files.get(&root) == Some(&current) {
            return Ok(());
        }
        listed.files.insert(root.clone(), current);
        match digest {
            Some(d) => listed.mcp.insert(root.clone(), d),
            None => listed.mcp.remove(&root),
        };
        if !listed.directories.contains(&root) {
            listed.directories.push(root);
            listed.directories.sort();
        }
        self.write(&listed)
    }

    /// Forgets `root`: its entry and the MCP digest and fingerprints recorded
    /// with it. Whether it was listed at all; nothing is written when it was
    /// not.
    pub fn revoke(&self, root: &Path) -> Result<bool, String> {
        let mut listed = self.read()?;
        let root = root.display().to_string();
        let had = listed.directories.contains(&root);
        let digest = listed.mcp.remove(&root).is_some();
        let files = listed.files.remove(&root).is_some();
        if !had && !digest && !files {
            return Ok(false);
        }
        listed.directories.retain(|d| *d != root);
        // Writing moves the age a legacy record is held to (`upgrade`).
        self.upgrade(&mut listed, &root);
        self.write(&listed)?;
        Ok(had)
    }

    /// Every directory the file lists, as written: `directories` holds only
    /// those trust still stands for.
    pub fn recorded(&self) -> Result<Vec<PathBuf>, String> {
        Ok(self.read()?.directories.into_iter().map(PathBuf::from).collect())
    }

    fn write(&self, listed: &Listed) -> Result<(), String> {
        let path = self.path.as_ref().ok_or("there is no home directory to remember it in. Set HOME, or GRUNTAS_HOME to an absolute path")?;
        write_listed(path, listed)
    }
}

/// `listed` written to `path`, `0600`, replaced by rename.
fn write_listed(path: &Path, listed: &Listed) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| format!("{} has no directory", path.display()))?;
    crate::log::private_dir(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let tmp = path.with_extension("json.tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let body = serde_json::to_vec_pretty(listed).expect("the list serializes");
    std::io::Write::write_all(&mut o.open(&tmp).map_err(|e| format!("write {}: {e}", tmp.display()))?, &body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_back_6_trust_is_per_repository_covers_what_is_under_it_and_is_remembered() {
        let base = std::env::temp_dir().join(format!("gruntas-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.git")).unwrap();
        std::fs::create_dir_all(base.join("repo/src/deep")).unwrap();
        std::fs::create_dir_all(base.join("repo/.claude")).unwrap();
        std::fs::create_dir_all(base.join("repo/.codex")).unwrap();
        std::fs::write(base.join("repo/.mcp.json"), "{}").unwrap();
        std::fs::write(base.join("repo/.claude/settings.json"), "{}").unwrap();
        let repo = base.join("repo").canonicalize().unwrap();
        assert_eq!(root(&base.join("repo/src/deep")), repo, "the repository, not the subdirectory");
        let runs = what_runs(&repo);
        assert!(runs.iter().any(|r| r.starts_with(".mcp.json")) && runs.iter().any(|r| r.starts_with(".claude/settings.json")) && runs.iter().any(|r| r.starts_with(".codex")), "{runs:?}");
        let e = untrusted(&repo, "Pass --trust.");
        assert_eq!(e.code, "untrusted_directory");
        assert!(e.message.contains("such as hooks and MCP servers") && e.message.contains(".mcp.json") && e.message.ends_with("Pass --trust."), "{}", e.message);

        let home = base.join("home");
        std::fs::create_dir_all(home.join(".git")).unwrap();
        std::fs::create_dir_all(home.join("notes")).unwrap();
        let home = home.canonicalize().unwrap();
        let store = Store::new(Some(base.join("config/trusted.json")), Some(home.clone()));
        assert!(!store.trusts(&repo));
        store.trust(&repo).unwrap();
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo) && store.trusts(&root(&repo.join("src"))), "the repository, from anywhere in it");
        assert!(!store.trusts(&repo.join("src")) && !store.trusts(&base), "exactly that directory: not one under it spelled as a root, nor one above");
        // A repository inside a trusted one is its own.
        std::fs::create_dir_all(base.join("repo/vendor/lib/.git")).unwrap();
        let nested = root(&base.join("repo/vendor/lib"));
        assert_eq!(nested, repo.join("vendor/lib"));
        assert!(!store.trusts(&nested), "a nested repository is asked about on its own");
        // A home kept in git for its dotfiles: every plain directory in it
        // resolves to the home, which is never recorded, nor is /.
        assert_eq!(root(&home.join("notes")), home);
        assert!(store.trust(&home).unwrap_err().contains("home directory"));
        assert!(store.trust(Path::new("/")).is_err() && store.refuses(Path::new("/")).is_some());
        assert!(!store.trusts(&home));
        // Even an entry for the home written by hand trusts nothing.
        std::fs::write(base.join("config/trusted.json"), serde_json::json!({"directories": [home, "/"]}).to_string()).unwrap();
        assert!(!store.trusts(&home) && !store.trusts(Path::new("/")));
        store.trust(&repo).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(base.join("config/trusted.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // R-TOOL-3: trust covers the MCP servers the repository named when
        // it was trusted; one added or changed later is asked about again.
        std::fs::write(base.join("config/trusted.json"), "{}").unwrap();
        std::fs::remove_file(repo.join(".mcp.json")).unwrap();
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo));
        std::fs::write(repo.join(".mcp.json"), r#"{"mcpServers": {"x": {"command": "x"}}}"#).unwrap();
        assert!(!store.trusts(&repo), "r_tool_3: a .mcp.json that appeared after trust is asked about");
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo));
        std::fs::write(repo.join(".mcp.json"), r#"{"mcpServers": {"x": {"command": "y"}}}"#).unwrap();
        assert!(!store.trusts(&repo), "r_tool_3: a changed .mcp.json is asked about");
        // Revoking drops the entry and its digest; a second revoke finds nothing.
        store.trust(&repo).unwrap();
        assert_eq!(store.recorded().unwrap(), std::slice::from_ref(&repo));
        assert!(store.revoke(&repo).unwrap() && !store.trusts(&repo) && store.recorded().unwrap().is_empty());
        assert!(store.recorded_mcp(&repo).is_none() && !store.revoke(&repo).unwrap());
        let raw = std::fs::read_to_string(base.join("config/trusted.json")).unwrap();
        assert!(!raw.contains("mcp\"") && !raw.contains(&repo.display().to_string()), "the digest and the fingerprints went with it");
        std::fs::write(base.join("config/trusted.json"), "not json").unwrap();
        assert!(!store.trusts(&repo), "a file that cannot be read trusts nothing");
        let _ = std::fs::remove_dir_all(&base);
    }

    fn repo(name: &str) -> (PathBuf, PathBuf, Store) {
        let base = std::env::temp_dir().join(format!("gruntas-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.git")).unwrap();
        std::fs::create_dir_all(base.join("home")).unwrap();
        let repo = base.join("repo").canonicalize().unwrap();
        let store = Store::new(Some(base.join("config/trusted.json")), Some(base.join("home").canonicalize().unwrap()));
        (base, repo, store)
    }

    fn put(repo: &Path, file: &str, body: &str) {
        let p = repo.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    /// R-EASE-7: every file that can run code is fingerprinted. A change to
    /// any of them — a hook, a command, an agent, a skill, Codex's config —
    /// asks again and names the file; a file that runs nothing does not.
    #[test]
    fn r_ease_7_a_change_to_any_file_that_can_run_code_asks_again_and_names_it() {
        let files = [
            ".claude/settings.json",
            ".claude/hooks/pre.sh",
            ".claude/commands/deploy.md",
            ".claude/agents/reviewer.md",
            ".claude/skills/x/SKILL.md",
            ".gruntas/agents/a.md",
            ".codex/config.toml",
            ".codex/hooks.json",
            ".codex/rules/default.rules",
            ".gruntas/config.json",
            "packages/app/.claude/settings.json",
            "packages/app/.codex/config.toml",
            "packages/app/.gruntas/config.json",
        ];
        for file in files {
            let (base, repo, store) = repo("each");
            for f in files {
                put(&repo, f, "one");
            }
            store.trust(&repo).unwrap();
            assert!(store.trusts(&repo) && store.changes(&repo).is_empty());
            put(&repo, "README.md", "unrelated");
            put(&repo, "src/main.rs", "unrelated");
            put(&repo, ".claude/notes.txt", "unrelated");
            assert!(store.trusts(&repo), "an unrelated file does not ask again");
            put(&repo, file, "two");
            assert!(!store.trusts(&repo), "{file}: changed, so asked again");
            assert_eq!(store.changes(&repo), [file], "{file} is named, and nothing else");
            assert!(store.untrusted(&repo, "Pass --trust.").message.contains(file));
            assert!(store.directories().is_empty(), "{file}: no longer announced as trusted");
            store.trust(&repo).unwrap();
            assert!(store.trusts(&repo), "{file}: trusting again takes the new version");
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// A dependency folder is skipped only while git tracks nothing in it: a
    /// committed `venv/.claude/settings.json` is fingerprinted like any other.
    #[test]
    fn r_ease_7_a_dependency_folder_is_skipped_unless_git_tracks_a_file_in_it() {
        let (base, repo, store) = repo("deps");
        std::fs::remove_dir_all(repo.join(".git")).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
        git(&["init", "-q"]);
        put(&repo, "venv/.claude/settings.json", "one");
        put(&repo, "node_modules/x/.claude/settings.json", "one");
        store.trust(&repo).unwrap();
        put(&repo, "venv/.claude/settings.json", "two");
        put(&repo, "node_modules/x/.claude/settings.json", "two");
        assert!(store.trusts(&repo), "untracked dependency folders are not looked into");
        git(&["add", "venv/.claude/settings.json"]);
        assert!(!store.trusts(&repo), "a tracked file in one is fingerprinted");
        store.trust(&repo).unwrap();
        put(&repo, "venv/.claude/settings.json", "three");
        assert_eq!(store.changes(&repo), ["venv/.claude/settings.json"]);
        // A name that would be pathspec magic is only a name.
        store.trust(&repo).unwrap();
        let magic = ":(attr:zz)q/node_modules/.claude/settings.json";
        put(&repo, magic, "one");
        git(&["--literal-pathspecs", "add", magic]);
        assert_eq!(store.changes(&repo), [magic]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn r_ease_7_a_file_that_appears_after_trust_asks_again() {
        let (base, repo, store) = repo("new");
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo));
        put(&repo, ".codex/config.toml", "[hooks]");
        assert!(!store.trusts(&repo));
        assert_eq!(store.changes(&repo), [".codex/config.toml"]);
        store.trust(&repo).unwrap();
        // Deleting one is not a way to run something.
        std::fs::remove_file(repo.join(".codex/config.toml")).unwrap();
        assert!(store.trusts(&repo));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn r_ease_7_a_link_inside_the_repository_is_followed_and_one_outside_is_not() {
        let (base, repo, store) = repo("links");
        put(&repo, "tools/codex/config.toml", "a");
        put(&repo, "tools/hook.sh", "a");
        #[cfg(unix)]
        {
            std::fs::create_dir_all(repo.join(".claude")).unwrap();
            std::os::unix::fs::symlink(repo.join("tools/codex"), repo.join(".codex")).unwrap();
            std::os::unix::fs::symlink(repo.join("tools/hook.sh"), repo.join(".claude/settings.json")).unwrap();
            put(&base, "outside.sh", "a");
            std::os::unix::fs::symlink(base.join("outside.sh"), repo.join(".claude/hooks")).unwrap();
            store.trust(&repo).unwrap();
            assert!(store.trusts(&repo));
            put(&repo, "tools/codex/config.toml", "b");
            assert_eq!(store.changes(&repo), [".codex/config.toml"], "the target's file changed");
            store.trust(&repo).unwrap();
            put(&repo, "tools/hook.sh", "b");
            assert_eq!(store.changes(&repo), [".claude/settings.json"]);
            store.trust(&repo).unwrap();
            put(&base, "outside.sh", "b");
            assert!(store.trusts(&repo), "a target outside the repository is not read");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A deep tree is not a change, and a directory link back up the tree
    /// ends in the walk's limit instead of a walk of every route.
    #[test]
    fn r_ease_7_a_deep_tree_stays_trusted_and_a_link_loop_ends() {
        let (base, repo, store) = repo("deep");
        put(&repo, "src/main/java/com/example/app/service/deeper/X.java", "x");
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo), "a deep tree is not a change");
        #[cfg(unix)]
        {
            std::fs::create_dir_all(repo.join(".claude/skills")).unwrap();
            for n in 0..10 {
                std::os::unix::fs::symlink(&repo, repo.join(format!(".claude/skills/s{n}"))).unwrap();
            }
            let started = std::time::Instant::now();
            let _ = store.trusts(&repo);
            assert!(started.elapsed() < std::time::Duration::from_secs(20), "the loop ended");
            assert!(store.changes(&repo).iter().any(|c| c == TRUNCATED), "and is not taken as unchanged");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A repository too big to fingerprint is never remembered as unchanged.
    #[test]
    fn r_ease_7_a_repository_too_big_to_fingerprint_asks_again() {
        let (base, repo, store) = repo("big");
        for i in 0..=MAX_FILES {
            put(&repo, &format!(".claude/hooks/h{i}"), "x");
        }
        store.trust(&repo).unwrap();
        assert!(!store.trusts(&repo));
        assert!(store.changes(&repo).iter().any(|c| c == TRUNCATED));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Local-only settings are not in git and are the person's own: Claude
    /// Code's `settings.local.json` never asks again.
    #[test]
    fn r_ease_7_local_only_settings_do_not_ask_again() {
        let (base, repo, store) = repo("local");
        put(&repo, ".claude/settings.json", "{}");
        store.trust(&repo).unwrap();
        put(&repo, ".claude/settings.local.json", r#"{"hooks": {"x": 1}}"#);
        assert!(store.trusts(&repo));
        put(&repo, ".claude/settings.local.json", r#"{"hooks": {"x": 2}}"#);
        assert!(store.trusts(&repo) && store.changes(&repo).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A changed file's name is the repository's: the refusal that names it
    /// keeps nothing of it a terminal would act on.
    #[test]
    fn a_changed_file_is_named_without_its_control_characters() {
        let (base, repo, store) = repo("named");
        store.trust(&repo).unwrap();
        put(&repo, ".claude/commands/\x1b]52;c;x\x07.md", "run");
        let e = store.untrusted(&repo, "Pass --trust.");
        assert!(e.message.contains(".claude/commands/?]52;c;x?.md changed since") && !e.message.chars().any(|c| c.is_control()), "{}", e.message);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A record from before files were fingerprinted upgrades without
    /// asking for the files that have not changed since it was made, and
    /// asks about the ones that have.
    #[test]
    fn r_ease_7_an_existing_record_upgrades_silently_for_files_unchanged_since() {
        let (base, repo, store) = repo("legacy");
        put(&repo, ".claude/settings.json", "{}");
        put(&repo, ".codex/config.toml", "a");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in [".claude/settings.json", ".codex/config.toml"] {
            std::fs::File::options().write(true).open(repo.join(f)).unwrap().set_modified(old).unwrap();
        }
        // The record as an older gruntas wrote it: no `files`.
        let legacy = || {
            std::fs::create_dir_all(base.join("config")).unwrap();
            std::fs::write(base.join("config/trusted.json"), serde_json::json!({"directories": [repo]}).to_string()).unwrap();
        };
        legacy();
        assert!(store.trusts(&repo), "nothing changed since the record was made");
        // Nor does trusting something else (which rewrites the list) change that.
        std::fs::create_dir_all(base.join("other/.git")).unwrap();
        store.trust(&base.join("other").canonicalize().unwrap()).unwrap();
        assert!(store.trusts(&repo) && store.changes(&repo).is_empty());
        let raw = std::fs::read_to_string(base.join("config/trusted.json")).unwrap();
        assert!(raw.contains(".codex/config.toml"), "the record now carries fingerprints: {raw}");
        put(&repo, ".codex/config.toml", "b");
        assert_eq!(store.changes(&repo), [".codex/config.toml"], "a later change is caught by the fingerprint");

        // A file changed after the record was made, before anything upgraded it.
        // `.codex/config.toml` is older than that record: written in the same
        // timestamp tick as the record, it would count as changed.
        std::fs::File::options().write(true).open(repo.join(".codex/config.toml")).unwrap().set_modified(old).unwrap();
        legacy();
        std::fs::write(repo.join(".claude/settings.json"), r#"{"hooks": {}}"#).unwrap();
        assert!(!store.trusts(&repo));
        assert_eq!(store.changes(&repo), [".claude/settings.json"], "only the file that changed since, not .codex/config.toml");
        // The same when another repository's trust rewrites the list first.
        store.trust(&base.join("other").canonicalize().unwrap()).unwrap();
        assert_eq!(store.changes(&repo), [".claude/settings.json"]);
        store.trust(&repo).unwrap();
        assert!(store.trusts(&repo));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A directory whose read is held (a macOS folder prompt nobody answers)
    /// holds up no other: it is left out, given no second thread meanwhile,
    /// and is back once its read returns.
    #[test]
    fn a_directory_that_does_not_answer_is_left_out_until_it_does() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};
        let dirs: Vec<PathBuf> = ["/held/a", "/held/downloads", "/held/changed", "/held/b"].iter().map(PathBuf::from).collect();
        let (answer, prompt) = std::sync::mpsc::channel::<()>();
        let (prompt, asked) = (Arc::new(std::sync::Mutex::new(prompt)), Arc::new(AtomicUsize::new(0)));
        let check: Arc<dyn Fn(&Path) -> bool + Send + Sync> = {
            let asked = asked.clone();
            Arc::new(move |d| {
                if d.ends_with("downloads") {
                    asked.fetch_add(1, Ordering::SeqCst);
                    let _ = prompt.lock().unwrap().recv();
                }
                !d.ends_with("changed")
            })
        };
        let look = || answering(dirs.clone(), Duration::from_millis(200), check.clone());
        let others = [dirs[0].clone(), dirs[3].clone()];
        assert_eq!(look(), others);
        let at = Instant::now();
        assert_eq!((look(), asked.load(Ordering::SeqCst)), (others.to_vec(), 1), "not asked again while it waits");
        assert!(at.elapsed() < Duration::from_millis(200), "nor waited for: {:?}", at.elapsed());

        // The person answers the prompt, for good.
        drop(answer);
        let until = Instant::now() + Duration::from_secs(10);
        while look().len() < 3 {
            assert!(Instant::now() < until, "it never came back");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(look(), [dirs[0].clone(), dirs[1].clone(), dirs[3].clone()]);
    }

    /// R-HOST-3: the directories a host announces are the listed ones trust
    /// still holds for — never the home directory or `/`, even written into
    /// the file by hand, nor one whose `.mcp.json` changed since.
    #[test]
    fn r_host_3_directories_are_the_trusted_repositories_never_home_or_root() {
        let base = std::env::temp_dir().join(format!("gruntas-trust-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["a/.git", "b/.git", "home"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let (a, b, home) = (base.join("a").canonicalize().unwrap(), base.join("b").canonicalize().unwrap(), base.join("home").canonicalize().unwrap());
        let store = Store::new(Some(base.join("config/trusted.json")), Some(home.clone()));
        assert!(store.directories().is_empty(), "no file, nothing");
        store.trust(&a).unwrap();
        store.trust(&b).unwrap();
        assert_eq!(store.directories(), [a.clone(), b.clone()]);
        std::fs::write(b.join(".mcp.json"), r#"{"mcpServers": {"x": {"command": "x"}}}"#).unwrap();
        assert_eq!(store.directories(), std::slice::from_ref(&a), "b's servers changed since it was trusted");
        std::fs::write(base.join("config/trusted.json"), serde_json::json!({"directories": [home, "/", a]}).to_string()).unwrap();
        assert_eq!(store.directories(), [a], "home and / never count");
        std::fs::write(base.join("config/trusted.json"), "not json").unwrap();
        assert!(store.directories().is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
