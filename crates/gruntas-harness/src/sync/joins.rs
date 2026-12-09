//! Every machine that joins is announced (onboarding R-ONB-32, D17 (4)).
//!
//! **Writing** (`announce`): the machine that signs a new machine's add
//! entry — `gruntas machines add <host>` (way A) or the host that answered
//! its code (way B) — writes a `machine_added` record to the central store
//! beside it, sealed and signed (`gruntas_client::store::joined`): how it was
//! added, and by whom. Written once; a re-run finding it written is done.
//!
//! **Reading** (`Watcher::look`): each of the person's machines running the
//! server looks at its verified device list with each presence refresh. A
//! machine on it that this one has not seen before is announced on the
//! desktop, once: `<name> joined (<how>). Not you? gruntas machines remove
//! <name>.` The how comes from its announcement, opened and held to the
//! verified list; one that is missing or does not check, after `GRACE` (the
//! adding machine writes it just after the entry), reads `how unknown`. The
//! line stays for `gruntas status` until it is seen there (`unseen`,
//! `seen`). The first look on a machine takes the list as it is, so a
//! machine announces only what joins after it started looking.

use super::records::Registry;
use gruntas_api::state::{Kind as Wire, Put, WRITTEN};
use gruntas_api::Client;
use gruntas_client::assistant::{Fetched, RecordKind, RecordStore};
use gruntas_client::device_chain::{Chain, Device, Kind};
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::store::joined::{open_machine_added, seal_machine_added, By, How, MachineAdded};
use gruntas_client::store::{id_key, IdKey, Reader, Stored, Writer};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The file under gruntas's home what was announced is kept in.
pub const FILE: &str = "machines-joined.json";
/// How long a new machine's announcement is waited for before the line
/// says `how unknown`.
pub const GRACE: Duration = Duration::from_secs(120);
/// The most lines kept unseen.
const UNSEEN: usize = 32;

/// `added` (the new device and its add entry's seq), announced by the
/// writer as added `how`, `by`. A record already written is done.
#[allow(clippy::too_many_arguments)]
pub fn announce(api: &Client, keys: &UserKeys, chain: &Chain, device: DeviceId, signing: &SigningKey, added: (DeviceId, u64), how: How, by: By) -> Result<(), String> {
    let person = api.user_id().map_err(|e| super::announce::words(&e))?;
    let writer = Writer { device, signing, keys, current_generation: chain.generation() };
    let reader = Reader { keys, chain };
    let (ids, _) = id_key::establish(&Registry(api), &person, &writer, &reader).map_err(|e| e.to_string())?;
    let body = MachineAdded { device: added.0.to_string(), added: added.1, how, by };
    let (id, sealed) = seal_machine_added(&body, &ids, &writer).map_err(|e| e.to_string())?;
    let put = Put { id: &id.to_string(), kind: Wire::MachineAdded, version: 1, replaces: 0, hint: gruntas_api::state::Hint::None, sealed: &sealed.bytes };
    match api.put_state_record(&put) {
        Ok(_) => Ok(()),
        Err(e) if e.code() == WRITTEN => Ok(()),
        Err(e) => Err(super::announce::words(&e)),
    }
}

/// The line for `name`, as its announcement says it was added.
pub fn line(name: &str, added: Option<&MachineAdded>) -> String {
    // A notifier must never read the line as an option.
    let name = if name.starts_with('-') { format!("'{name}'") } else { name.to_string() };
    let how = match added {
        None => "how unknown".to_string(),
        Some(a) => match &a.by {
            By::Agent { harness, session } => format!("{}, by {} in session {}", a.how.word(), harness_shown(harness), session_shown(session)),
            By::Person | By::Unknown => a.how.word().to_string(),
        },
    };
    format!("{name} joined ({how}). Not you? gruntas machines remove {name}")
}

fn harness_shown(h: &str) -> &'static str {
    match h {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "pi" => "pi",
        _ => "an agent",
    }
}

/// A session id as signed by one of the person's machines: shown short,
/// and only in characters a session id has.
fn session_shown(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(36).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// The devices already announced, or there at the first look, hex.
    known: Vec<String>,
    /// The lines `gruntas status` has yet to show.
    unseen: Vec<String>,
}

fn read(home: &std::path::Path) -> Option<Kept> {
    std::fs::read(home.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn write(home: &std::path::Path, kept: &Kept) {
    let bytes = serde_json::to_vec(kept).expect("the announced machines encode");
    if let Err(e) = crate::daemon::registry::write_private_synced(home, FILE, &bytes) {
        eprintln!("gruntas: the machines that joined could not be kept: {e}");
    }
}

/// The lines `gruntas status` has yet to show.
pub fn unseen(home: &std::path::Path) -> Vec<String> {
    read(home).map(|k| k.unseen).unwrap_or_default()
}

/// The lines shown: seen.
pub fn seen(home: &std::path::Path) {
    if let Some(mut k) = read(home).filter(|k| !k.unseen.is_empty()) {
        k.unseen.clear();
        write(home, &k);
    }
}

/// Shows a line.
pub type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// A machine's look-out for machines joining its list.
pub struct Watcher {
    home: Option<PathBuf>,
    notify: Notify,
    grace: Duration,
    kept: Option<Kept>,
    /// New machines whose announcement is still awaited, since when.
    waiting: HashMap<String, Instant>,
}

impl Watcher {
    /// Keeping what it announced under `home` (none: in memory only).
    pub fn new(home: Option<PathBuf>, notify: Notify) -> Watcher {
        Watcher { home, notify, grace: GRACE, kept: None, waiting: HashMap::new() }
    }

    /// With `grace` in place of `GRACE` (a test's).
    pub fn with_grace(mut self, grace: Duration) -> Watcher {
        self.grace = grace;
        self
    }

    /// One look at `chain`, verified and current, as `me` reads it with
    /// `api` and `keys`. Calls the registry only when a machine is new.
    pub fn look(&mut self, api: &Client, keys: &UserKeys, chain: &Chain, me: DeviceId) {
        let machines = || chain.devices().iter().filter(|d| d.kind == Kind::Device && d.id() != me);
        let kept = match self.kept.take().or_else(|| self.home.as_deref().and_then(read)) {
            Some(k) => k,
            // The first look: the list as it is is known.
            None => {
                let k = Kept { known: chain.devices().iter().map(|d| d.id().to_string()).collect(), unseen: Vec::new() };
                if let Some(home) = &self.home {
                    write(home, &k);
                }
                self.kept = Some(k);
                return;
            }
        };
        let mut kept = kept;
        let new: Vec<&Device> = machines().filter(|d| !kept.known.contains(&d.id().to_string())).collect();
        self.waiting.retain(|id, _| new.iter().any(|d| d.id().to_string() == *id));
        if !new.is_empty() {
            let found = announcements(api, keys, chain, &new);
            let mut changed = false;
            for d in new {
                let id = d.id().to_string();
                let since = *self.waiting.entry(id.clone()).or_insert_with(Instant::now);
                let added = found.get(&id);
                if added.is_none() && since.elapsed() < self.grace {
                    continue;
                }
                let line = line(&super::introduce::printable(&d.name), added);
                (self.notify)(&line);
                self.waiting.remove(&id);
                kept.known.push(id);
                kept.unseen.push(line);
                changed = true;
            }
            if changed {
                let over = kept.unseen.len().saturating_sub(UNSEEN);
                kept.unseen.drain(..over);
                if let Some(home) = &self.home {
                    write(home, &kept);
                }
            }
        }
        self.kept = Some(kept);
    }
}

/// The announcements of `new` the store holds that check, by device.
fn announcements(api: &Client, keys: &UserKeys, chain: &Chain, new: &[&Device]) -> HashMap<String, MachineAdded> {
    let mut found = HashMap::new();
    let reader = Reader { keys, chain };
    let Some(ids) = api.user_id().ok().and_then(|person| id_key(api, &person, &reader)) else { return found };
    let wanted: HashMap<String, &Device> = new.iter().map(|d| (ids.machine_added(&d.id()).to_string(), *d)).collect();
    let mut since = 0;
    for _ in 0..64 {
        let Ok(page) = api.state_feed(since, Duration::ZERO) else { break };
        for r in page.records.iter().filter(|r| r.kind == Wire::MachineAdded) {
            let (Some(d), Some(id)) = (wanted.get(&r.id), gruntas_client::store::RecordId::parse(&r.id)) else { continue };
            let stored = Stored { id, kind: gruntas_client::store::Kind::MachineAdded, version: r.version, sealed: r.sealed.clone() };
            if let Ok(added) = open_machine_added(&stored, &ids, &reader, d) {
                found.insert(d.id().to_string(), added);
            }
        }
        if !page.more {
            break;
        }
        since = page.next;
    }
    found
}

/// The store's id key, if there is one and it opens.
fn id_key(api: &Client, person: &str, reader: &Reader<'_>) -> Option<IdKey> {
    match Registry(api).get(RecordKind::StoreIdKey, 0) {
        Ok(Fetched::Record(row)) => id_key::open(&row.sealed, row.revision, person, reader).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_how_and_by_whom_or_that_it_is_unknown() {
        let a = |how, by| MachineAdded { device: String::new(), added: 3, how, by };
        assert_eq!(line("studio", None), "studio joined (how unknown). Not you? gruntas machines remove studio");
        assert_eq!(line("studio", Some(&a(How::Code, By::Unknown))), "studio joined (code). Not you? gruntas machines remove studio");
        assert_eq!(line("studio", Some(&a(How::Ssh, By::Person))), "studio joined (ssh). Not you? gruntas machines remove studio");
        let agent = By::Agent { harness: "claude".into(), session: "ab-1\u{202e}; rm".into() };
        assert_eq!(line("studio", Some(&a(How::Ssh, agent))), "studio joined (ssh, by Claude Code in session ab-1rm). Not you? gruntas machines remove studio");
        assert!(line("-x", None).starts_with("'-x' joined"));
    }
}
