//! The person's Project records, kept and synced (projects spec D7–D9,
//! D11; R-PRJ-7, R-PRJ-9, R-PRJ-10): read from the central store, opened
//! against the pins kept here, and written there by compare-and-swap as
//! lists are, lazily — only when there is something to record:
//!
//! - **a rename** (D8): a repository whose remote now names another origin
//!   than the one it was last seen under on this machine (`seen`, kept
//!   here, never in the repository, whose files are not the person's word)
//!   joins the new origin silently: the record takes it as current and the
//!   old one as former, and the next CLI output says so once (`notices`);
//! - **an old spelling** (D7): a list filed before this build under an
//!   origin this machine canonicalises to another (an ssh alias host, a
//!   mixed-case path) is mapped by the record, so it shows under the
//!   project and keeps its id;
//! - **a fallback alias** (D11): a project whose default alias another
//!   holds records the one it took, so the first holder is never renamed;
//! - **an alias or a name set** with `gruntas project alias|name`, and
//!   **a cluster attached or detached** with `gruntas project set cluster`
//!   (D22).
//!
//! `projects.json`, beside `lists.json`, keeps every record as last read
//! or written, with its version and sealed bytes: what a process reads
//! when the store is not reached, and the pins the next read is held to,
//! so a rolled-back record (one that would un-rename a project) is refused
//! in every process, the last good one kept and never written over. A
//! local project's record (D6) is kept here alone and never syncs; one
//! written while the store was not reached waits here (`pending`) and is
//! written at the next read that reaches it.

use super::shared_lists::{Shared, ATTEMPTS};
use crate::daemon::lists::Store;
use gruntas_client::e2e;
use gruntas_client::lists::clean;
use gruntas_client::project::catalog::{Catalog, Known};
use gruntas_client::project::{self, Resolution, Resolver};
use gruntas_client::store::project::{ProjectRecord, Repo, Scope};
use gruntas_client::store::Pin;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// The file the records are kept in, in the daemon's directory.
pub const CACHE: &str = "projects.json";
const LOCK: &str = "projects.lock";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Cache {
    #[serde(default)]
    records: Vec<Kept>,
    /// Lines the next CLI output says once (D8).
    #[serde(default)]
    notices: Vec<String>,
    /// Lines said already: never said again.
    #[serde(default)]
    said: Vec<String>,
    /// The canonical origin each repository (by its common git directory)
    /// was last seen under on this machine (D8).
    #[serde(default)]
    seen: std::collections::BTreeMap<String, String>,
    /// What git's reading says a repository is now, by the same name, while
    /// `seen` does not say it (`note_read`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    read: std::collections::BTreeMap<String, Read>,
}

/// The most repositories whose origin is remembered: past it the entry
/// for the name first in order goes (a forgotten one is seen afresh, never
/// renamed).
const MOST_SEEN: usize = 4096;

/// Where the repository at `common` is, and which one it is: its path with
/// its device, inode and birth, so a repository deleted and another cloned
/// at the same path is a new one, never a rename of the first.
fn identity(common: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(common).ok();
    let born = meta.as_ref().and_then(|m| m.created().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let (dev, ino) = meta.map_or((0, 0), |m| (m.dev(), m.ino()));
    format!("{}\0{dev}:{ino}:{born}", common.to_string_lossy())
}

/// The origin the repository whose common git directory is `common` was
/// last seen under on this machine.
pub fn seen(dir: &Path, common: &Path) -> Option<String> {
    load(dir).seen.get(&identity(common)).cloned()
}

/// What `note_read` noted: the key git's reading gives a repository, none
/// where it can't be told (several remotes, none chosen), and how the
/// repository's config stood then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Read {
    key: Option<String>,
    config: (u128, u64),
}

/// How the config of the repository at `common` stands: its modification
/// time and size.
fn config_stamp(common: &Path) -> (u128, u64) {
    std::fs::metadata(common.join("config")).map_or((0, 0), |m| (m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()), m.len()))
}

/// What this machine knows of the project of a repository (`known_key`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownKey {
    /// Not met yet, or changed since: its own files say.
    Unknown,
    /// None can be told.
    NoProject,
    Key(String),
}

/// Which project the repository at `common` is of, for a reader that runs no
/// git (a session's start hook, D13): none, or its local one, where git last
/// read it so, whatever origin it was seen under before; else the origin it
/// was last seen under, until a rename is reconciled; else the one git last
/// read (`note_read`). A reading from before its config changed is not used:
/// one that set `seen` aside then leaves it to the repository's files.
pub fn known_key(dir: &Path, common: &Path) -> KnownKey {
    let (mut c, id) = (load(dir), identity(common));
    let (now, read) = (config_stamp(common), c.read.remove(&id));
    if read.as_ref().is_some_and(|r| r.config != now && r.key.as_deref().is_none_or(project::is_local)) {
        return KnownKey::Unknown;
    }
    match (read.filter(|r| r.config == now).map(|r| r.key), c.seen.remove(&id)) {
        (Some(None), _) => KnownKey::NoProject,
        (Some(Some(k)), seen) if project::is_local(&k) || seen.is_none() => KnownKey::Key(k),
        (_, Some(seen)) => KnownKey::Key(seen),
        (Some(Some(k)), None) => KnownKey::Key(k),
        (None, None) => KnownKey::Unknown,
    }
}

/// Notes which project git says the repository around `cwd` is
/// (`known_key`), without reconciling it: no record is changed, and `seen`
/// stays, so a rename is still told from it. Nothing is noted when git does
/// not answer, and written only when it says something new.
pub fn note_read(dir: &Path, resolver: &Resolver, cwd: &Path) {
    let Some(common) = project::common_dir(cwd) else { return };
    // Stamped first: a config changed meanwhile is not this reading's.
    let config = config_stamp(&common);
    let Some(resolution) = resolver.resolve_by_git(cwd) else { return };
    let key = match &resolution {
        Resolution::Project(p) => Some(p.origin.clone()),
        Resolution::Local(l) if !l.id.is_empty() => Some(format!("{}{}", project::LOCAL_PREFIX, l.id)),
        _ => None,
    };
    let (c, id) = (load(dir), identity(&common));
    let now = Read { key, config };
    let noted = c.read.get(&id);
    // Nothing noted and nothing to correct: seen under this very origin, or
    // never seen and no origin of its own.
    let said = match &now.key {
        Some(k) if !project::is_local(k) => c.seen.get(&id) == Some(k),
        _ => !c.seen.contains_key(&id),
    };
    if noted == Some(&now) || (noted.is_none() && said) {
        return;
    }
    let path = format!("{}\0", common.to_string_lossy());
    let _ = locked(dir, |c| {
        c.read.retain(|k, _| !k.starts_with(&path));
        if said {
            return;
        }
        if c.read.len() >= MOST_SEEN {
            c.read.pop_first();
        }
        c.read.insert(id, now);
    });
}

/// Remembers `origin` as the one the repository at `common` is seen under
/// now: `gruntas project remote` (a choice, not a rename) and `reconcile`.
pub fn remember(dir: &Path, common: &Path, origin: &str) {
    let id = identity(common);
    let path = format!("{}\0", common.to_string_lossy());
    let _ = locked(dir, |c| {
        // Another repository once at this path is forgotten.
        c.seen.retain(|k, _| !k.starts_with(&path));
        c.read.retain(|k, _| !k.starts_with(&path));
        if c.seen.len() >= MOST_SEEN {
            let first = c.seen.keys().next().cloned();
            if let Some(k) = first {
                c.seen.remove(&k);
            }
        }
        c.seen.insert(id, origin.to_string());
    });
}

/// A Project record as kept here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub record: ProjectRecord,
    /// The origin its id derives from (D7).
    pub id_origin: String,
    /// The version the store holds it at; 0 for one never written there.
    #[serde(default)]
    pub version: u64,
    /// Its sealed bytes at `version`, hex: what the pin is of.
    #[serde(default)]
    pub sealed: String,
    /// Changed here and not yet written to the store.
    #[serde(default)]
    pub pending: bool,
    /// Why the store's copy is refused (a rollback, a fork), while it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// While `pending`: the store's version it was changed over, so what
    /// changed here is told from what another machine changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<ProjectRecord>,
}

impl Kept {
    pub fn known(&self) -> Known {
        let mut k = Known::of_record(&self.record, &self.id_origin);
        if self.version == 0 {
            k.id = None;
        }
        k
    }
}

fn load(dir: &Path) -> Cache {
    std::fs::read(dir.join(CACHE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// `f` made to the cache under its lock, and the cache saved.
fn locked<T>(dir: &Path, f: impl FnOnce(&mut Cache) -> T) -> std::io::Result<T> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(LOCK))?;
    lock.lock()?;
    let mut c = load(dir);
    let t = f(&mut c);
    let tmp = dir.join(format!(".{CACHE}.{}", e2e::hex(&e2e::random::<6>())));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(&c).expect("the cache encodes"))?;
    std::fs::rename(&tmp, dir.join(CACHE))?;
    Ok(t)
}

/// The records as kept here, the store not read.
pub fn kept(dir: &Path) -> Vec<Kept> {
    load(dir).records
}

/// The person's records: the store's, when `shared` reaches it (each
/// opened against the pin kept here; a refused one's last good version
/// kept and said), else as kept here.
pub fn records(dir: &Path, shared: Option<&Shared>) -> Vec<Kept> {
    let Some(sh) = shared else { return kept(dir) };
    locked(dir, |c| {
        refresh(c, sh);
        c.records.clone()
    })
    .unwrap_or_else(|_| kept(dir))
}

/// A record's id where `ids` keeps it.
fn record_id(sh: &Shared, r: &ProjectRecord) -> Option<String> {
    r.project().map(|p| sh.ids().project_record(&p).to_string())
}

/// The cache brought up to the store's records, and what waits here
/// written there.
fn refresh(c: &mut Cache, sh: &Shared) {
    let ids = sh.ids();
    let pins: HashMap<String, Pin> = c.records.iter().filter(|k| k.version > 0).filter_map(|k| Some((record_id(sh, &k.record)?, Pin::of(k.version, &e2e::unhex(&k.sealed)?)))).collect();
    let read = match sh.project_records(&pins) {
        Ok(r) => r,
        Err(why) => {
            eprintln!("gruntas: the store's project records could not be read ({}); the ones kept on this machine stand", clean(&why));
            return;
        }
    };
    for (rid, record, version, sealed) in read.opened {
        // A shared project's record is its own store's (PJ09), not this.
        if !record.scope.is_personal() {
            continue;
        }
        let Some(p) = record.project() else { continue };
        let Some(id_origin) = record.origins().find(|o| ids.canonical_project(o) == p).map(str::to_string) else { continue };
        let at = c.records.iter().position(|k| record_id(sh, &k.record).as_deref() == Some(&rid.to_string()[..]) || (k.version == 0 && k.id_origin == id_origin));
        let fresh = Kept { record, id_origin, version, sealed: e2e::hex(&sealed), pending: false, refused: None, over: None };
        match at {
            // What waits here goes over the store's version it changed.
            Some(i) if c.records[i].pending && c.records[i].version == version => c.records[i].refused = None,
            // The store moved on under what waits here: what waits is made
            // again over the store's version, never dropped.
            Some(i) if c.records[i].pending && c.records[i].version < version => {
                let (mine, over) = (c.records[i].record.clone(), c.records[i].over.clone());
                // A first write's base is the defaults it was made from.
                let over = over.or_else(|| {
                    let d = Known::implicit(&fresh.id_origin, project::default_alias(&fresh.id_origin));
                    Some(ProjectRecord { alias: d.alias, name: d.name, ..mine.clone() })
                });
                c.records[i] = Kept { record: merged(&fresh.record, &mine, over.as_ref()), pending: true, over: Some(fresh.record.clone()), ..fresh };
            }
            Some(i) if c.records[i].version <= version => c.records[i] = fresh,
            Some(_) => {}
            None => c.records.push(fresh),
        }
    }
    for (rid, why) in read.refused {
        match c.records.iter_mut().find(|k| record_id(sh, &k.record).as_deref() == Some(&rid.to_string()[..])) {
            Some(k) => {
                if k.refused.is_none() {
                    eprintln!("gruntas: the store's copy of project {}'s record is refused ({}); the last good one is kept, and not written over", k.record.alias, clean(&why));
                }
                k.refused = Some(why);
            }
            None => eprintln!("gruntas: project record {rid} in the store is refused: {}", clean(&why)),
        }
    }
    // Written while the store was not reached: written now, over the
    // version it changed (none for a first write), its id the one the id
    // key gives.
    for k in c.records.iter_mut().filter(|k| k.pending && k.refused.is_none() && !project::is_local(&k.id_origin)) {
        k.record.id = e2e::hex(&ids.canonical_project(&k.id_origin).0);
        let previous = e2e::unhex(&k.sealed);
        match sh.put_project(&k.record, k.version + 1, (k.version > 0).then(|| previous.as_deref().unwrap_or_default())) {
            Ok(Some(sealed)) => {
                k.version += 1;
                k.sealed = e2e::hex(&sealed);
                k.pending = false;
                k.over = None;
            }
            // Moved on by another writer: made again over it at the next read.
            Ok(None) => {}
            Err(why) => eprintln!("gruntas: project {}'s record could not be written to the store ({}); it is kept on this machine, to send later", k.record.alias, clean(&why)),
        }
    }
}

/// `mine` (a change made here while the store was not reached) made again
/// over `theirs` (the store's newer version): each repository's origins
/// joined, the current one taken from `mine` where it differs (a rename
/// made here), the alias, name and cluster `mine`'s where it changed them
/// from the version `over` it was changed over.
fn merged(theirs: &ProjectRecord, mine: &ProjectRecord, over: Option<&ProjectRecord>) -> ProjectRecord {
    let mut r = theirs.clone();
    for repo in &mine.repos {
        let Some(current) = repo.origins.first() else { continue };
        let i = match r.repos.iter().position(|x| x.origins.iter().any(|o| repo.origins.contains(o))) {
            Some(i) => i,
            None => {
                r.repos.push(repo.clone());
                continue;
            }
        };
        let theirs_current = r.repos[i].current().to_string();
        if *current != theirs_current && !theirs.origins().any(|o| o == current) {
            r.repos[i].origins.insert(0, current.clone());
        }
        for o in &repo.origins {
            if !r.origins().any(|x| x == o) {
                r.repos[i].origins.push(o.clone());
            }
        }
    }
    if over.is_none_or(|o| o.alias != mine.alias) {
        r.alias.clone_from(&mine.alias);
    }
    if over.is_none_or(|o| o.name != mine.name) {
        r.name.clone_from(&mine.name);
    }
    if over.is_none_or(|o| o.cluster != mine.cluster) {
        r.cluster.clone_from(&mine.cluster);
    }
    r
}

/// A new record for `base`: its alias and name, its origins as one
/// repository, personal; its id the id key's (a stand-in until the store
/// is reached, and for a local project, which never syncs).
fn new_record(base: &Known, shared: Option<&Shared>) -> ProjectRecord {
    let id = match shared.filter(|_| !project::is_local(&base.id_origin)) {
        Some(sh) => sh.ids().canonical_project(&base.id_origin).0,
        None => e2e::labelled_hash(b"gruntas project record kept here", base.id_origin.as_bytes()),
    };
    let mut origins = base.origins.clone();
    if !origins.contains(&base.id_origin) {
        origins.push(base.id_origin.clone());
    }
    ProjectRecord { id: e2e::hex(&id), name: base.name.clone(), alias: base.alias.clone(), cluster: None, scope: Scope::personal(), repos: vec![Repo { origins, path: None, extra: Default::default() }], extra: Default::default() }
}

/// `f` made to the record of `base`'s project (the one holding one of its
/// origins, or a new one), written to the store by compare-and-swap and
/// kept here: the record as it stands after. A local project's is kept
/// here alone; one whose store copy is refused is never written over.
pub fn change(dir: &Path, shared: Option<&Shared>, base: &Known, mut f: impl FnMut(&mut ProjectRecord)) -> Result<ProjectRecord, String> {
    for _ in 0..ATTEMPTS {
        let done = locked(dir, |c| -> Result<Option<ProjectRecord>, String> {
            if let Some(sh) = shared {
                refresh(c, sh);
            }
            let at = c.records.iter().position(|k| !joined_elsewhere(k, &c.records) && base.origins.iter().any(|o| k.record.origins().any(|x| x == o)));
            let (mut record, id_origin, version, sealed) = match at {
                Some(i) => {
                    let k = &c.records[i];
                    if let Some(why) = &k.refused {
                        return Err(format!("{}'s record in the store is refused ({why}), so it is not written over: the last good one stands until the registry serves it again", k.record.alias));
                    }
                    (k.record.clone(), k.id_origin.clone(), k.version, k.sealed.clone())
                }
                None => (new_record(base, shared), base.id_origin.clone(), 0, String::new()),
            };
            let before = at.map(|_| record.clone());
            // What a pending change was made over stays its base.
            let over = match at {
                Some(i) if c.records[i].pending => c.records[i].over.clone(),
                _ => Some(record.clone()),
            };
            f(&mut record);
            if before.as_ref() == Some(&record) {
                return Ok(Some(record));
            }
            record.check()?;
            let kept = |version, sealed, pending: bool| Kept { record: record.clone(), id_origin: id_origin.clone(), version, sealed, pending, refused: None, over: over.clone().filter(|_| pending) };
            let k = match shared.filter(|_| !project::is_local(&id_origin)) {
                Some(sh) => {
                    let previous = e2e::unhex(&sealed);
                    match sh.put_project(&record, version + 1, (version > 0).then(|| previous.as_deref().unwrap_or_default())) {
                        Ok(Some(s)) => kept(version + 1, e2e::hex(&s), false),
                        // Another writer moved it on: read it and change again.
                        Ok(None) => return Ok(None),
                        Err(why) => {
                            eprintln!("gruntas: project {}'s record could not be written to the store ({}); it is kept on this machine, to send later", record.alias, clean(&why));
                            kept(version, sealed, true)
                        }
                    }
                }
                None => kept(version, sealed, !project::is_local(&id_origin)),
            };
            match at {
                Some(i) => c.records[i] = k,
                None => c.records.push(k),
            }
            Ok(Some(record))
        })
        .map_err(|e| format!("{} could not be written: {e}", dir.join(CACHE).display()))??;
        if let Some(r) = done {
            return Ok(r);
        }
    }
    Err(format!("the project's record kept changing in the store over {ATTEMPTS} tries; try again"))
}

/// The keys work is filed under that this machine sees: its lists', and
/// the store's lists' when `shared` reaches it.
pub fn keys(dir: &Path, shared: Option<&Shared>) -> Vec<String> {
    let mut keys: Vec<String> = Store::read(dir, jiff::Timestamp::now()).map(|s| s.lists().iter().map(|l| l.project.clone()).collect()).unwrap_or_default();
    if let Some(sh) = shared
        && let Ok(held) = sh.lists(None)
    {
        keys.extend(held.into_iter().map(|h| h.record.list.project));
    }
    keys.sort();
    keys.dedup();
    keys
}

/// The person's projects (D10, D11): the records, then every key work is
/// filed under here and in the store and `more` (status lines'), each
/// old spelling among the lists' first mapped by a record (D7).
pub fn catalog(dir: &Path, shared: Option<&Shared>, resolver: &Resolver, more: impl IntoIterator<Item = String>) -> Catalog {
    let mut keys = keys(dir, shared);
    map_spellings(dir, shared, resolver, &keys);
    keys.extend(more);
    keys.sort();
    keys.dedup();
    built(dir, shared, keys)
}

fn built(dir: &Path, shared: Option<&Shared>, keys: Vec<String>) -> Catalog {
    let recs = standing(records(dir, shared));
    let mut c = Catalog::new(recs.iter().map(Kept::known), keys);
    if let Some(sh) = shared {
        for p in c.projects.iter_mut().filter(|p| !p.is_local()) {
            p.id = Some(e2e::hex(&sh.ids().canonical_project(&p.id_origin).0));
        }
    }
    c
}

/// Each of `keys` (what lists were filed under) that this machine
/// canonicalises to another origin — a pre-canonical spelling, such as an
/// ssh alias host or a mixed-case path — mapped to that origin's project
/// by its record (D7), so the list shows under it and keeps its id.
pub fn map_spellings(dir: &Path, shared: Option<&Shared>, resolver: &Resolver, keys: &[String]) {
    let recs = records(dir, shared);
    for key in keys.iter().filter(|k| project::syncs(k)) {
        let Some(canonical) = resolver.canonical_name(key).filter(|c| c != key) else { continue };
        if recs.iter().any(|k| k.record.origins().any(|o| o == key)) {
            continue;
        }
        let catalog = built(dir, shared, keys.iter().filter(|k| *k != key).cloned().collect());
        let base = catalog.of(&canonical).cloned().unwrap_or_else(|| Known::implicit(&canonical, catalog.free_alias(&canonical)));
        let spelling = key.clone();
        if let Err(why) = change(dir, shared, &base, |r| {
            if r.origins().any(|o| o == spelling) {
                return;
            }
            let i = r.repos.iter().position(|repo| repo.origins.contains(&canonical)).unwrap_or(0);
            // A repository keeps at most MAX_ORIGINS: a spelling past them
            // stays unmapped rather than the record refused.
            if r.repos[i].origins.len() < gruntas_client::store::project::MAX_ORIGINS {
                r.repos[i].origins.push(spelling.clone());
            }
        }) {
            eprintln!("gruntas: the lists filed under {} could not be mapped to {canonical}'s project: {}", clean(key), clean(&why));
        }
    }
}

/// `resolution` (a session's directory, or the CLI's) reconciled with the
/// records (D7, D8, D11), and its alias and id origin taken from them: a
/// repository whose remote now names another origin than the one it was
/// last seen under joins it (a rename, said once by the next CLI output),
/// and a project whose default alias another holds records the fallback
/// it took. Not for a teammate's task's repository, whose files are not
/// the person's word.
pub fn reconcile(dir: &Path, shared: Option<&Shared>, resolution: Resolution) -> Resolution {
    let mut p = match resolution {
        Resolution::Project(p) => p,
        Resolution::Local(mut l) => {
            let key = format!("{}{}", project::LOCAL_PREFIX, l.id);
            if let Some(k) = standing(kept(dir)).iter().find(|k| k.record.origins().any(|o| o == key)) {
                l.alias = k.record.alias.clone();
            }
            return Resolution::Local(l);
        }
        other => return other,
    };
    let was = (!p.common_dir.as_os_str().is_empty()).then(|| seen(dir, &p.common_dir)).flatten();
    // Seen under this origin before, its rename and alias settled then:
    // the records kept here say the rest, the store not read.
    if was.as_deref() == Some(p.origin.as_str()) {
        if p.remote != "upstream"
            && let Some(up) = project::upstream(&p.common_dir).filter(|u| *u != p.origin)
        {
            join_upstream(dir, shared, &p.origin, &up);
        }
        if let Some(k) = standing(kept(dir)).iter().find(|k| k.record.origins().any(|o| o == p.origin)) {
            p.alias = k.record.alias.clone();
            p.id_origin = k.id_origin.clone();
        }
        return Resolution::Project(p);
    }
    let all = keys(dir, shared);
    let keys: Vec<String> = all.iter().filter(|k| **k != p.origin).cloned().collect();
    let catalog = built(dir, shared, keys.clone());
    let with_new = built(dir, shared, all);
    let mut settled = true;
    if let Some(was) = was.as_deref() {
        let from = catalog.of(was).cloned().unwrap_or_else(|| Known::implicit(was, catalog.free_alias(was)));
        // The new origin another project's record holds stays that one's
        // (D14): the repository is that project's now, nothing joined.
        // (Picking another remote is no rename: `project remote` remembers
        // its choice.)
        let taken = with_new.of(&p.origin).is_some_and(|k| k.recorded && k.id_origin != from.id_origin);
        if !taken && from.origin != p.origin {
            let new = p.origin.clone();
            // A shared project's rename is its admin's to answer (D8, D33):
            // renamed meanwhile, its work here going to the project.
            let shared_project = super::project_share::renamed(was, &new);
            match change(dir, shared, &from, |r| join(r, was, &new)) {
                Ok(_) if shared_project => {}
                Ok(_) => notice(dir, format!("{} now follows {new} (was {was}). Lists and rules stay with it.", clean(&from.alias))),
                Err(why) => {
                    eprintln!("gruntas: {was} moved to {new}, but its project's record could not be written: {}", clean(&why));
                    settled = false;
                }
            }
        }
    }
    let mut catalog = built(dir, shared, keys.clone());
    // A default alias another project holds: the fallback taken is
    // recorded, so the holder keeps it (D11). Told against the projects
    // there were before this one, never by the order of their names.
    if catalog.of(&p.origin).is_none_or(|k| !k.recorded) {
        let alias = catalog.free_alias(&p.origin);
        if alias != project::default_alias(&p.origin) {
            let base = Known::implicit(&p.origin, alias);
            match change(dir, shared, &base, |_| {}) {
                Ok(_) => catalog = built(dir, shared, keys.clone()),
                Err(why) => eprintln!("gruntas: {}'s alias could not be recorded: {}", p.origin, clean(&why)),
            }
        }
    }
    // Remembered once what there was to record reached the store (or
    // there is no store): a change still waiting is made again next time.
    let waiting = kept(dir).iter().any(|k| k.pending && k.record.origins().any(|o| o == p.origin) && shared.is_some());
    if settled && !waiting && !p.common_dir.as_os_str().is_empty() {
        remember(dir, &p.common_dir, &p.origin);
    }
    // A fork's upstream joins its project silently (D15), as a rename does:
    // once the rename and the alias are settled, so it joins the project
    // the fork is part of now.
    if p.remote != "upstream"
        && !p.common_dir.as_os_str().is_empty()
        && let Some(up) = project::upstream(&p.common_dir).filter(|u| *u != p.origin)
        && join_upstream(dir, shared, &p.origin, &up)
    {
        catalog = built(dir, shared, keys);
    }
    if let Some(k) = catalog.of(&p.origin) {
        p.alias = k.alias.clone();
        p.id_origin = k.id_origin.clone();
    }
    Resolution::Project(p)
}

/// The fork at `origin` and its upstream `up` grouped (D15): the upstream
/// joins the fork's project, said once, unless a record holds it already
/// (grouped, or a project of its own with something recorded) or the
/// project ignores it (split out once: never again).
fn join_upstream(dir: &Path, shared: Option<&Shared>, origin: &str, up: &str) -> bool {
    let recs = standing(kept(dir));
    // A shared project's repos are its admins' (D17): never joined here,
    // nor where this process can't tell.
    if recs.iter().any(|k| k.record.origins().any(|o| o == up)) || !super::project_share::judged() || shared_either(up, origin) {
        return false;
    }
    let all = keys(dir, None);
    let catalog = built(dir, None, all);
    let target = catalog.of(origin).cloned().unwrap_or_else(|| Known::implicit(origin, catalog.free_alias(origin)));
    if recs.iter().find(|k| k.id_origin == target.id_origin).is_some_and(|k| ignored(&k.record).iter().any(|o| o == up)) {
        return false;
    }
    match add_repo(dir, shared, &target, &catalog, up) {
        Ok(r) => {
            notice(dir, format!("{up}, this fork's upstream, is part of {} now: their lists show together. To split it out: gruntas project remove-repo {up}", r.alias));
            true
        }
        Err(why) => {
            eprintln!("gruntas: this fork's upstream {up} could not join its project: {}", clean(&why));
            false
        }
    }
}

/// The repository of `r` holding `was` takes `new` as its current origin,
/// `was` and the rest as former ones (D8); `new` held nowhere else in it.
pub(crate) fn join(r: &mut ProjectRecord, was: &str, new: &str) {
    for repo in &mut r.repos {
        repo.origins.retain(|o| o != new);
    }
    r.repos.retain(|repo| !repo.origins.is_empty());
    if r.repos.is_empty() {
        return;
    }
    let i = r.repos.iter().position(|repo| repo.origins.iter().any(|o| o == was)).unwrap_or(0);
    r.repos[i].origins.insert(0, new.to_string());
}

/// A rename answered "a different project" (D8): `new` taken out of the
/// record holding `was`, so it is a project of its own. Best effort.
pub fn split(dir: &Path, shared: Option<&Shared>, was: &str, new: &str) {
    let Some(base) = kept(dir).iter().find(|k| k.record.origins().any(|o| o == was) && k.record.origins().any(|o| o == new)).map(Kept::known) else { return };
    let apart = |r: &mut ProjectRecord| {
        for repo in &mut r.repos {
            repo.origins.retain(|o| o != new);
        }
    };
    if let Err(why) = change(dir, shared, &base, apart) {
        eprintln!("gruntas: {new} could not be made a project of its own: {}", clean(&why));
    }
}

/// `line` kept for the next CLI output to say once.
fn notice(dir: &Path, line: String) {
    let _ = locked(dir, |c| {
        if !c.notices.contains(&line) && !c.said.contains(&line) {
            c.notices.push(line);
        }
    });
}

/// The lines waiting to be said once (D8), taken: said by whoever takes
/// them.
pub fn take_notices(dir: &Path) -> Vec<String> {
    if !dir.join(CACHE).exists() {
        return Vec::new();
    }
    locked(dir, |c| {
        let taken = std::mem::take(&mut c.notices);
        c.said.extend(taken.iter().cloned());
        // The newest kept: a rename back and forth is said each time apart.
        let over = c.said.len().saturating_sub(64);
        c.said.drain(..over);
        taken
    })
    .unwrap_or_default()
}

/// The origin a list `key` of the repository now at `origin` is written
/// under: `origin`, unless the list is filed under another origin of the
/// same repository (a former one, an old spelling) and not under `origin`,
/// where it stays, keeping its id (D7). Another repository of the project
/// (D14) never takes it: a list's storage identity is its own repository's
/// (origin, key).
pub fn filing(dir: &Path, shared: Option<&Shared>, origin: &str, key: &str) -> String {
    let others: Vec<String> = standing(kept(dir)).iter().find_map(|k| k.record.repo_of(origin)).map(|r| r.origins.iter().filter(|o| *o != origin).cloned().collect()).unwrap_or_default();
    if others.is_empty() {
        return origin.to_string();
    }
    let local = Store::read(dir, jiff::Timestamp::now()).ok();
    let filed = |o: &str| local.as_ref().is_some_and(|s| s.list(o, key).is_some()) || shared.is_some_and(|sh| sh.list(o, key).ok().flatten().is_some());
    if filed(origin) {
        return origin.to_string();
    }
    others.into_iter().find(|o| filed(o)).unwrap_or_else(|| origin.to_string())
}

/// Whether `a` and `b` (two keys work is filed under) are one
/// repository's by the records kept here: a former origin or an old
/// spelling of it (D7, D8). Two repositories grouped into one project
/// (D14) are not: each keeps its own rules.
pub fn same_project(dir: &Path, a: &str, b: &str) -> bool {
    a == b || standing(kept(dir)).iter().any(|k| k.record.repos.iter().any(|r| r.origins.iter().any(|o| o == a) && r.origins.iter().any(|o| o == b)))
}

/// On a clone still on a former origin of its project (D8): what it says,
/// and the `git remote set-url` line that points it at the current one;
/// none when the repository at `repo` is on its project's current origin.
pub fn moved(dir: &Path, shared: Option<&Shared>, repo: &Path) -> Option<(String, String)> {
    let Resolution::Project(p) = project::cached(repo) else { return None };
    let k = standing(records(dir, shared)).into_iter().find(|k| k.record.origins().any(|o| o == p.origin))?;
    let now = k.record.repo_of(&p.origin)?.current().to_string();
    if now == p.origin {
        return None;
    }
    let (_, url) = project::remote_url(repo)?;
    let line = clean(&gruntas_client::project::catalog::set_url_line(&p.remote, &url, &p.origin, &now));
    Some((format!("This repo's remote names {}, a former origin of project {}, which follows {now} now", p.origin, k.record.alias), line))
}

/// `alias` set on `known`'s project (D11), as typed already held to the
/// alias's rules (`catalog::alias_typed`): refused when another project
/// in `catalog` holds it, naming the holder.
pub fn set_alias(dir: &Path, shared: Option<&Shared>, known: &Known, catalog: &Catalog, alias: &str) -> Result<ProjectRecord, String> {
    if let Some(holder) = catalog.holder(alias).filter(|h| h.id_origin != known.id_origin && !h.origins.iter().any(|o| known.holds(o))) {
        return Err(format!("The alias {alias} is taken by {}. Pick another: gruntas project alias <name>", holder.shown()));
    }
    change(dir, shared, known, |r| r.alias = alias.to_string())
}

/// The project of `dir` when it is in a teammate's task's worktree, read
/// as the daemon reads one: where its repository is, never through its own
/// `.git`, nothing written there. None for any other directory.
pub fn of_apart(dir: &Path) -> Option<Resolution> {
    crate::worktree::in_apart(dir).then(|| match crate::worktree::apart_of(dir) {
        Some(a) => Resolver::default().resolve_common(&a.common),
        None => Resolution::NotARepo,
    })
}

/// The project `name` names by D10 among the records and lists this
/// machine keeps (steps 2–6: an agent of the daemon's has no directory of
/// its own to resolve): its current origin and its other origins, for a
/// `lists` query.
pub fn named_here(dir: &Path, name: &str) -> Result<(String, Vec<String>), String> {
    let resolver = Resolver::default();
    let catalog = catalog(dir, None, &resolver, Vec::new());
    let canonical = resolver.canonical_name(name);
    match catalog.name(name, canonical.as_deref()) {
        Ok(k) => Ok((k.origin.clone(), k.also())),
        // An origin this machine has nothing of yet: another's may.
        Err(line) => typed_origin(name, canonical.as_deref(), &line).map(|o| (o, Vec::new())).ok_or(line),
    }
}

/// A project named by an origin no project here holds (D10 step 6's
/// error `line` otherwise): its canonical form, when `name` is one — a
/// URL, or a host with a dot and a path — and the name matched nothing,
/// nor came close to any project (a typo stays D10's error).
pub fn typed_origin(name: &str, canonical: Option<&str>, line: &str) -> Option<String> {
    let c = canonical?;
    let dotted = c.split_once('/').is_some_and(|(host, path)| host.contains('.') && !path.is_empty());
    (line.starts_with("No project") && !line.contains("Did you mean") && dotted && (name.contains("://") || name.contains(':') || name.trim().split_once('/').is_some_and(|(h, _)| h.contains('.')))).then(|| c.to_string())
}

// ------------------------------------------------------- grouping (D14, D15)

/// Whether `k` is a record of a repository since joined to another project
/// (D14): another record holds the origin `k`'s id derives from. Kept as
/// it was, and standing again once that repository is split back out, so
/// grouping rewrites nothing and is reversible.
/// Whether either origin is part of a shared project (D17), whose repos
/// only an admin's share sets, or might be: this machine can't tell yet.
pub(crate) fn shared_either(a: &str, b: &str) -> bool {
    super::project_share::shared(a) != Some(false) || super::project_share::shared(b) != Some(false)
}

fn joined_elsewhere(k: &Kept, all: &[Kept]) -> bool {
    // Two records holding each other's (two machines grouped each into the
    // other at once): the one whose id origin sorts first stands.
    let mutual = |o: &Kept| k.record.origins().any(|x| x == o.id_origin) && k.id_origin < o.id_origin;
    all.iter().any(|o| o.id_origin != k.id_origin && o.record.origins().any(|x| x == k.id_origin) && !mutual(o))
}

/// The records that stand for a project: every one but those of a
/// repository joined to another project (`joined_elsewhere`).
pub fn standing(all: Vec<Kept>) -> Vec<Kept> {
    let keep: Vec<bool> = all.iter().map(|k| !joined_elsewhere(k, &all)).collect();
    all.into_iter().zip(keep).filter_map(|(k, keep)| keep.then_some(k)).collect()
}

/// The key under a record's `extra` of the origins its project is never
/// again suggested to group with (D15: `gruntas project ignore`).
pub const IGNORED: &str = "ignored";
/// The most origins one project ignores: past it the oldest goes.
pub const MOST_IGNORED: usize = 64;

/// The origins `r`'s project never groups with by suggestion (D15).
pub fn ignored(r: &ProjectRecord) -> Vec<String> {
    r.extra.get(IGNORED).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|o| o.as_str()).map(str::to_string).collect()).unwrap_or_default()
}

/// `origin` (the repository the command runs in, canonical) joined to the
/// project `target` names (D14, R-PRJ-11): the repository with every
/// origin it has had, so its older lists come along. Refused when it is
/// part of `target` already, part of another project (naming it), or the
/// first of a project that holds others; a local project neither joins
/// nor is joined (its work never leaves this machine). No list is
/// rewritten: each stays filed under its own (origin, key), and is told to
/// be the project's when read.
pub fn add_repo(dir: &Path, shared: Option<&Shared>, target: &Known, catalog: &Catalog, origin: &str) -> Result<ProjectRecord, String> {
    if project::is_local(origin) {
        return Err("This repo has no remote, so its work stays on this machine and joins no project. Add an origin first: git remote add origin <url>".into());
    }
    if target.is_local() {
        return Err(format!("{} has no remote, so no other repo joins it. Add an origin there first: git remote add origin <url>", target.shown()));
    }
    if target.holds(origin) {
        return Err(format!("This repo is part of {} already", target.shown()));
    }
    // A shared project's repos are set when it is shared, by an admin (D17).
    if shared_either(&target.origin, origin) {
        return Err(format!("{} or this repo is shared with your workspace: its repos are set when an admin shares it (gruntas project share offers them). Or your workspace could not be read just now: try again once online", target.shown()));
    }
    let recs = standing(records(dir, shared));
    let own = recs.iter().find(|k| k.record.origins().any(|o| o == origin));
    let origins: Vec<String> = match own {
        Some(k) if k.id_origin != origin && !k.record.repo_of(origin).is_some_and(|r| r.origins.contains(&k.id_origin)) => {
            return Err(format!("This repo is part of {}. Split it out first, in this repo: gruntas project remove-repo", k.known().shown()));
        }
        Some(k) if k.record.repos.len() > 1 => {
            return Err(format!("This repo is the first of {}, which holds other repos too. Join that project's others instead, or split them out first: gruntas project remove-repo, in each", k.known().shown()));
        }
        Some(k) => k.record.repo_of(origin).map(|r| r.origins.clone()).unwrap_or_else(|| vec![origin.to_string()]),
        None => catalog.of(origin).map_or_else(|| vec![origin.to_string()], |k| k.origins.clone()),
    };
    // Any of them another project holds: that one's, never taken.
    if let Some(holder) = recs.iter().find(|k| k.id_origin != target.id_origin && Some(&k.id_origin) != own.map(|o| &o.id_origin) && origins.iter().any(|o| k.record.origins().any(|x| x == o))) {
        return Err(format!("This repo is part of {}. Split it out first, in this repo: gruntas project remove-repo", holder.known().shown()));
    }
    let mut full = false;
    let record = change(dir, shared, target, |r| {
        full = r.repos.len() >= gruntas_client::store::project::MAX_REPOS;
        if full || origins.iter().any(|o| r.origins().any(|x| x == o)) {
            return;
        }
        r.repos.push(Repo { origins: origins.clone(), path: None, extra: Default::default() });
        // Joined by hand: no longer ignored.
        let mut list = ignored(r);
        if list.iter().any(|o| origins.contains(o)) {
            list.retain(|o| !origins.contains(o));
            r.extra.insert(IGNORED.into(), serde_json::json!(list));
        }
    })?;
    if full {
        return Err(format!("{} holds {} repos, the most one project holds", target.shown(), gruntas_client::store::project::MAX_REPOS));
    }
    Ok(record)
}

/// The repository at `origin` split back out of the project holding it
/// (D14): its lists, filed under its own origins all along, are its own
/// project's again, and a record it had before joining stands again.
/// Refused when it is the only repo of its project, or the one the
/// project's id derives from (the others split out instead).
pub fn remove_repo(dir: &Path, shared: Option<&Shared>, origin: &str) -> Result<(ProjectRecord, Known), String> {
    let recs = standing(records(dir, shared));
    let Some(k) = recs.iter().find(|k| k.record.origins().any(|o| o == origin)).filter(|k| k.record.repos.len() > 1) else {
        return Err(format!("{origin} is a project of its own, so there is nothing to split out. To join it to another: gruntas project add-repo <project>"));
    };
    let known = k.known();
    let repo = k.record.repo_of(origin).cloned().expect("found by it");
    if repo.origins.contains(&k.id_origin) {
        let others: Vec<&str> = k.record.repos.iter().filter(|r| !r.origins.contains(&k.id_origin)).map(Repo::current).collect();
        return Err(format!("{origin} is the first repo of {}, so it stays. Split the others out instead: gruntas project remove-repo <origin> ({})", known.shown(), others.join(", ")));
    }
    // A shared project's repos are set by an admin's share (D17).
    if shared_either(&k.id_origin, origin) {
        return Err(format!("{} is shared with your workspace: its repos are set when an admin shares it. Or your workspace could not be read just now: try again once online", known.shown()));
    }
    // Split out by hand: never suggested, nor joined as an upstream, again.
    let record = change(dir, shared, &known, |r| {
        r.repos.retain(|x| x.origins != repo.origins);
        add_ignored(r, repo.current());
    })?;
    Ok((record, known))
}

/// `origin` never again suggested to group with `known`'s project (D15:
/// `gruntas project ignore`), kept in its record so every machine of the
/// person's holds to it.
pub fn ignore(dir: &Path, shared: Option<&Shared>, known: &Known, origin: &str) -> Result<ProjectRecord, String> {
    change(dir, shared, known, |r| add_ignored(r, origin))
}

fn add_ignored(r: &mut ProjectRecord, origin: &str) {
    let mut list = ignored(r);
    if list.iter().any(|o| o == origin) {
        return;
    }
    list.push(origin.to_string());
    let over = list.len().saturating_sub(MOST_IGNORED);
    list.drain(..over);
    r.extra.insert(IGNORED.into(), serde_json::json!(list));
}

/// What tells two keys work is filed under apart by project, as the
/// records kept here group them (D14): the origin a record's id derives
/// from for one it holds, the key itself for any other. Views merge the
/// lists of one key whose keys give the same answer into one row.
pub fn grouping(dir: &Path) -> impl Fn(&str) -> String + use<> {
    let recs = standing(kept(dir));
    move |key: &str| recs.iter().find(|k| k.record.origins().any(|o| o == key)).map_or_else(|| key.to_string(), |k| k.id_origin.clone())
}
