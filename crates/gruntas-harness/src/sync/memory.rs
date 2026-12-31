//! The person's memory as this machine keeps it (the memory spec, D6, D7,
//! D10; R-MEM-2, R-MEM-12, R-MEM-13, R-MEM-15, R-MEM-16, R-MEM-19): the
//! shared piece the tool agents save with and session start read, and
//! `gruntas memory`. The record, its rules and its sync are
//! `gruntas_client::memory`; this keeps the last good copy and its pin in
//! gruntas's home (`memory.json`), refreshes it from the registry (the
//! daemon does, with the machine names, `announce::Rings`), saves changes
//! through it, and tells a directory's project list.
//!
//! **Saving** (`save`): the record refreshed, the change applied and
//! written with one retry on a conflict (R-MEM-13), then kept. A save that
//! cannot reach the registry, or meets a record that is refused, is
//! refused with why (`MemoryError::not_saved`), and this machine's copy is
//! left as it was: there is no offline queue (R-MEM-19).
//!
//! **Loading** (`kept_lists`) reads only this machine's copy: never the
//! network, and never an error (R-MEM-11).

use gruntas_client::assistant::RecordStore;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{self, DeviceId, SigningKey};
use gruntas_client::memory::{self as record, Applied, Change, Context, Held, Memory, MemoryError, Note, Scope};
use gruntas_client::project::{self, Resolution};
use gruntas_client::store::{Pin, Reader, Writer};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file in gruntas's home the last good copy is kept in.
pub const FILE: &str = "memory.json";

/// This device, as the memory record knows it.
pub struct Me<'a> {
    /// Where the record is kept: `records::Registry` over the person's
    /// signed client, or a fake in tests.
    pub store: &'a dyn RecordStore,
    /// The registry's user id for the person.
    pub user: &'a str,
    /// The person's verified device list.
    pub chain: &'a Chain,
    pub keys: &'a UserKeys,
    pub device: DeviceId,
    pub signing: &'a SigningKey,
    /// gruntas's home, where the last good copy is kept.
    pub home: &'a Path,
}

/// The memory as this machine holds it, and why the registry's newest was
/// not taken, if it was not.
#[derive(Debug, Clone, Default)]
pub struct Current {
    /// The last good copy, none before any was written.
    pub held: Option<Held>,
    /// Why the registry's record was not taken this time (refused, or the
    /// registry unreachable): the last good copy is kept.
    pub refused: Option<MemoryError>,
    /// Notes this machine had read that the record had no room for after a
    /// removal, kept aside here (`ASIDE_FILE`).
    pub aside: Memory,
}

impl Current {
    /// The notes to show: the last good copy's, else none.
    pub fn memory(&self) -> Memory {
        self.held.as_ref().map(|h| h.memory.clone()).unwrap_or_default()
    }
}

/// The file's shape. Kept by this device for itself; the registry never
/// sees it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    /// The person it was read for: a file of another is not used.
    person: String,
    memory: Memory,
    revision: u64,
    pin_hash: String,
    signer: String,
    generation: u32,
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The last good copy kept in `home` for `person`; none when none is, or
/// the file does not read, or is another person's.
pub fn kept(home: &Path, person: &str) -> Option<Held> {
    let k: Kept = serde_json::from_slice(&std::fs::read(path(home)).ok()?).ok()?;
    if k.person != person {
        return None;
    }
    let hash = e2e::unhex(&k.pin_hash).and_then(|b| <[u8; 32]>::try_from(b).ok())?;
    Some(Held { memory: k.memory, revision: k.revision, pin: Pin { version: k.revision, hash }, signer: DeviceId::parse(&k.signer)?, generation: k.generation })
}

/// The person whose copy `home` keeps: what a surface that cannot ask the
/// registry who the person is shows the copy by.
pub fn kept_person(home: &Path) -> Option<String> {
    serde_json::from_slice::<Kept>(&std::fs::read(path(home)).ok()?).ok().map(|k| k.person)
}

/// `held` kept in `home` as `person`'s last good copy: written whole,
/// `0600`, through a file of this process's own, synced, then renamed over
/// it, as `machine_names::keep` keeps the names.
pub fn keep(home: &Path, person: &str, held: &Held) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let k = Kept { person: person.to_owned(), memory: held.memory.clone(), revision: held.revision, pin_hash: e2e::hex(&held.pin.hash), signer: held.signer.to_string(), generation: held.generation };
    std::fs::create_dir_all(home)?;
    let tmp = path(home).with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = (|| {
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(&k).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path(home))
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn writer<'a>(me: &'a Me<'_>) -> Writer<'a> {
    Writer { device: me.device, signing: me.signing, keys: me.keys, current_generation: me.chain.generation() }
}

/// The record as the registry serves it now, held to the pin of the copy
/// kept, sealed again by this device when a device was removed
/// (`memory::refresh`, R-MEM-15), and kept when good; else the copy kept,
/// with why (R-MEM-16). What the daemon runs every minute.
pub fn refresh(me: &Me<'_>) -> Current {
    let held = kept(me.home, me.user);
    let reader = Reader { keys: me.keys, chain: me.chain };
    match record::refresh(me.store, me.user, held.as_ref(), Some(&writer(me)), &reader) {
        Ok(r) => {
            // Set aside first: a copy kept without them would lose them.
            if r.aside != Memory::default() && keep_aside(me.home, me.user, &r.aside).is_err() {
                return Current { held, refused: Some(MemoryError::Unsealed(gruntas_client::store::Refusal::Unreadable("the notes your memory has no room for could not be kept aside on this machine".into()))), aside: kept_aside(me.home, me.user) };
            }
            if let Some(f) = r.held.as_ref().filter(|f| held.as_ref().is_none_or(|h| h.pin != f.pin)) {
                // Not kept: fetched again next time, held to the same pin.
                let _ = keep(me.home, me.user, f);
            }
            Current { held: r.held, refused: None, aside: kept_aside(me.home, me.user) }
        }
        Err(e) => Current { held, refused: Some(e), aside: kept_aside(me.home, me.user) },
    }
}

/// The file in gruntas's home the notes kept aside are in: those this
/// machine had read before a removal that the record had no room for
/// (`memory::Refreshed::aside`). Never sent; shown by `gruntas memory`.
pub const ASIDE_FILE: &str = "memory-aside.json";

/// The notes kept aside in `home` for `person`; none when none are.
pub fn kept_aside(home: &Path, person: &str) -> Memory {
    std::fs::read(home.join(ASIDE_FILE)).ok().and_then(|b| serde_json::from_slice::<(String, Memory)>(&b).ok()).filter(|(p, _)| p == person).map(|(_, m)| m).unwrap_or_default()
}

/// `more` added to the notes kept aside in `home`.
fn keep_aside(home: &Path, person: &str, more: &Memory) -> std::io::Result<()> {
    let all = kept_aside(home, person).merge(more);
    std::fs::create_dir_all(home)?;
    let tmp = home.join(ASIDE_FILE).with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&(person, &all)).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, home.join(ASIDE_FILE))
}

/// `change` made on top of the record refreshed now, written (one retry
/// on a conflict, R-MEM-13) and kept as the last good copy. Refused, with
/// this machine's copy as it was, when the registry cannot be reached or
/// serves a record that is refused (R-MEM-19): `MemoryError::not_saved`
/// says it.
pub fn save(me: &Me<'_>, change: &Change) -> Result<Applied, MemoryError> {
    let current = refresh(me);
    if let Some(e) = current.refused {
        return Err(e);
    }
    let writer = writer(me);
    let reader = Reader { keys: me.keys, chain: me.chain };
    let cx = Context { person: me.user, writer: &writer, reader: &reader, now: jiff::Timestamp::now() };
    let (held, applied) = record::write(me.store, current.held.as_ref(), change, &cx)?;
    let _ = keep(me.home, me.user, &held);
    Ok(applied)
}

/// A new note `text` in `scope` (`save`), under a fresh id.
pub fn add(me: &Me<'_>, scope: Scope, text: &str) -> Result<Applied, MemoryError> {
    save(me, &Change::Add { scope, id: record::new_id(), text: text.to_owned() })
}

/// The note `id`'s text replaced (`save`).
pub fn replace(me: &Me<'_>, id: &str, text: &str) -> Result<Applied, MemoryError> {
    save(me, &Change::Replace { id: id.to_owned(), text: text.to_owned() })
}

/// The note `id` forgotten on every machine (`save`).
pub fn forget(me: &Me<'_>, id: &str) -> Result<Applied, MemoryError> {
    save(me, &Change::Forget { id: id.to_owned() })
}

/// The key a project's list is kept under (R-MEM-2): the project's id
/// origin (its first canonical origin, which a rename keeps), or
/// `local:<id>` for a repository with no remote, its own; none outside a
/// project or where it can't be told.
pub fn key_of(resolution: &Resolution) -> Option<String> {
    match resolution {
        Resolution::Project(p) => Some(p.id_origin.clone()),
        Resolution::Local(l) if !l.id.is_empty() => Some(format!("{}{}", project::LOCAL_PREFIX, l.id)),
        _ => None,
    }
}

/// The project list of the repository `cwd` is in, as the projects spec
/// resolves it and reconciles it with the records this machine keeps
/// (`projects::reconcile`, in the daemon's directory `dir`): every clone
/// and worktree of a repository has the same key, and a renamed one keeps
/// its first. No network.
///
/// The key told is noted for the repository's common git directory in the
/// daemon's directory (`KEYS_FILE`), so a session's start, which reads files
/// only and never runs git, loads the list notes were saved to
/// (`noted_key`).
pub fn project_key(dir: &Path, cwd: &Path) -> Option<String> {
    let key = key_of(&super::projects::reconcile(dir, None, project::resolve(cwd)));
    if let (Some(k), Some(common)) = (&key, project::common_dir(cwd))
        && noted_key(dir, &common).as_ref() != Some(k)
    {
        let _ = note_key(dir, &common, k);
    }
    key
}

/// The file in the daemon's directory that notes, by a repository's common
/// git directory, the project key `project_key` last told for it.
pub const KEYS_FILE: &str = "memory-keys.json";

/// The most repositories `KEYS_FILE` notes: past it, the first in order goes.
const MOST_KEYS: usize = 4096;

fn noted(dir: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read(dir.join(KEYS_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The project key `project_key` last told for the repository whose common
/// git directory is `common`: files only, none when none was.
pub fn noted_key(dir: &Path, common: &Path) -> Option<String> {
    noted(dir).remove(&*common.to_string_lossy())
}

fn note_key(dir: &Path, common: &Path, key: &str) -> std::io::Result<()> {
    let mut all = noted(dir);
    let name = common.to_string_lossy().into_owned();
    if !all.contains_key(&name) && all.len() >= MOST_KEYS
        && let Some(first) = all.keys().next().cloned()
    {
        all.remove(&first);
    }
    all.insert(name, key.to_owned());
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{KEYS_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(&all).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, dir.join(KEYS_FILE))
}

/// The everywhere list and the project `key`'s, newest first, as this
/// machine's copy in `home` holds them: what a session starts with. Reads
/// no network and never fails: no copy is no notes (R-MEM-11).
pub fn kept_lists(home: &Path, person: &str, key: Option<&str>) -> (Vec<Note>, Vec<Note>) {
    let memory = kept(home, person).map(|h| h.memory).unwrap_or_default();
    lists(&memory, key)
}

/// `memory`'s everywhere list and the project `key`'s, newest first.
pub fn lists(memory: &Memory, key: Option<&str>) -> (Vec<Note>, Vec<Note>) {
    let project = key.map(|k| memory.newest_first(&Scope::Project { key: k.to_owned() })).unwrap_or_default();
    (memory.newest_first(&Scope::Everywhere), project)
}
