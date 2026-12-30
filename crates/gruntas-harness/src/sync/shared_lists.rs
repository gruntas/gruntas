//! One list across machines (central state D4, D5, D16, D17; R-CST-4,
//! R-CST-8, R-CST-9, R-CST-10): lists live in the store as one signed,
//! sealed record per (project, key), with their decisions inside
//! (`store::fold::ListRecord`), and `lists.json` is the daemon's cache of
//! them.
//!
//! **A change** (`update`) is fetch → change → compare-and-swap. Each
//! round reads the feed up to now (`Shared`'s mirror of it), opens every
//! list record of the project against this reader's pins, puts them into
//! `lists.json` over what it held of them (`Store::adopt`), makes the
//! change there with today's write and claim rules, and writes each list
//! record the change moved at the version above the one it read. A write
//! the registry refuses as a conflict starts the round again: the winner's
//! list is read and the change made again on it. So two creates of one key
//! race on version 0, and the loser finds the winner's list and takes it
//! up under the claim rule, or, when the claim rule keeps it out (a live
//! holder), joins it (`Round::raced`): its tasks merged in by id, the
//! holder staying. A duplicate cannot exist.
//!
//! **Who holds a list** is a session (`Holder`), not a machine: a holder
//! is live while this daemon has it registered, or while a fresh head of
//! any device (one published within `LAPSE` by the reader's clock, D8)
//! names its session record (`Round::live`). A handoff keeps the session,
//! so it writes nothing; the daemon now hosting it writes the list as the
//! holder's (D16).
//!
//! **Caps** (R-CST-4): a write that would seal over `store::MAX_SEALED` is
//! refused before anything is kept, naming the cap; at most
//! `MAX_UNFINISHED_LISTS` unfinished lists a project, counted over the
//! store's; a list finished `FINISHED_KEPT_SECONDS` ago is removed from
//! the store (a tombstone) by the next daemon that writes in its project.
//!
//! **Offline**: with the registry unreachable the change is made in
//! `lists.json` alone, as before the store, and kept in the outbox
//! (`list_outbox`), which carries it to the store later (D17); the outbox
//! is sent before each change through the store.

use crate::daemon::lists::Store;
use gruntas_api::state::{self as wire, Hint, Put};
use gruntas_api::Client;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::lists::{self, DecisionState, Refusal};
use gruntas_client::store::{self, fold::ListRecord, head, IdKey, Kind, Pin, RecordId, Reader, Write, Writer};
use gruntas_client::user_key::UserKeys;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// How many rounds a change is tried against lists that keep moving on.
pub const ATTEMPTS: usize = 5;
/// The records the mirror keeps: lists and what answers them, projects, and
/// the heads and sessions that say who holds a list. A store's change log,
/// ledgers and backlog, about half its bytes, are not asked for.
const MIRRORED: [wire::Kind; 6] = [wire::Kind::List, wire::Kind::Answer, wire::Kind::Retraction, wire::Kind::Project, wire::Kind::Head, wire::Kind::Session];
/// How long a head stays fresh past its publish: the presence lapse.
pub const LAPSE: Duration = Duration::from_secs(super::announce::TTL);

/// What a device reads and writes the store with.
pub struct Keys {
    pub api: Arc<Client>,
    pub device: DeviceId,
    pub signing: SigningKey,
    pub keys: UserKeys,
    pub chain: Chain,
}

/// One device's handle on the store's lists: its keys, the person's id
/// key, and its mirror of the feed with the pin it keeps per record.
pub struct Shared {
    k: Keys,
    /// The person's user id, which every answer intent binds (D11).
    person: String,
    ids: IdKey,
    mirror: Mutex<Mirror>,
    /// For tests: called in each round once the store is read, before
    /// anything is written, so two writers can be made to race.
    pub pause: Option<Arc<dyn Fn() + Send + Sync>>,
    /// A shared project's store, when this handle is one (the projects
    /// spec, D28; `for_project`).
    scope: Option<Scope>,
}

/// What a shared project's handle reads beside its own store: the
/// person's handle, whose heads say which sessions are live and which
/// holds their answers, and the readers' device lists its lists are
/// signed under.
struct Scope {
    personal: Arc<Shared>,
    chains: Vec<Chain>,
}

#[derive(Default)]
struct Mirror {
    cursor: u64,
    live: BTreeMap<String, Entry>,
    /// Ids removed, with their tombstone's version: a create over one
    /// replaces it.
    gone: HashMap<String, u64>,
    pins: HashMap<String, Pin>,
}

struct Entry {
    kind: wire::Kind,
    version: u64,
    sealed: Vec<u8>,
    /// When this reader first saw this version, by its clock.
    received: jiff::Timestamp,
    /// When the registry stored it, by the registry's clock.
    updated: Option<jiff::Timestamp>,
}

/// The most pages one catch-up reads: a registry that keeps saying there
/// is more is a stall, not a feed.
const MOST_PAGES: usize = 1024;

/// The list records that did not open, said in at most one line (the
/// Direction spec, R-DIR-19): `gruntas status` once printed one per record,
/// 24 on one machine. How many, and why the first did not: never its id.
pub fn refused_line(refused: &[(String, String)]) -> Option<String> {
    let ((_, why), rest) = refused.split_first()?;
    Some(match rest.len() {
        0 => format!("gruntas: a list record in the store doesn't open ({why})"),
        n => format!("gruntas: {} list records in the store don't open (the first: {why})", n + 1),
    })
}

/// Whether this process said its refused list records already: one
/// command reads the lists several times (its project's catalog, its
/// suggestions, each shared project's store), and says them once.
static REFUSALS_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A list record as read from the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub id: RecordId,
    /// The device that wrote this version.
    pub signer: DeviceId,
    pub record: ListRecord,
    pub version: u64,
    pub sealed: Vec<u8>,
}

/// The Project records a read found (`Shared::project_records`).
#[derive(Default)]
pub struct ProjectRecords {
    /// Each opened: its id, the record, its version and sealed bytes.
    pub opened: Vec<(RecordId, store::project::ProjectRecord, u64, Vec<u8>)>,
    /// Each refused, with why.
    pub refused: Vec<(RecordId, String)>,
}

/// What one round read of a project.
struct Read {
    held: Vec<Held>,
    /// The project's list records that did not open, with why.
    refused: Vec<String>,
    gone: HashMap<String, u64>,
    /// The session record ids a fresh head names.
    live: HashSet<String>,
    /// Those a fresh head of another device names.
    elsewhere: HashSet<String>,
    /// Whether any head opened: without one, liveness is not known.
    heads: bool,
    /// In a shared project, the keys of lists another reader holds.
    foreign: HashSet<String>,
}

/// A change to a list another reader of a shared project holds under the
/// same name: it is made in the person's own store instead.
pub(crate) const FOREIGN: &str = "another reader of the shared project holds a list of that name";

/// A list record sealed, to be written.
struct Sealed {
    id: RecordId,
    version: u64,
    replaces: u64,
    hint: Hint,
    bytes: Vec<u8>,
    pin: Pin,
}

enum Fault {
    Conflict,
    Failed(String),
}

impl Shared {
    /// The handle of the device `k`: the person's id key read, or minted
    /// when there is none yet (D6). Blocking.
    pub fn connect(k: Keys) -> Result<Shared, String> {
        let person = k.api.user_id().map_err(|e| super::announce::words(&e))?;
        let ids = {
            let writer = Writer { device: k.device, signing: &k.signing, keys: &k.keys, current_generation: k.chain.generation() };
            let reader = Reader { keys: &k.keys, chain: &k.chain };
            store::id_key::establish(&super::records::Registry(&k.api), &person, &writer, &reader).map_err(|e| e.to_string())?.0
        };
        Ok(Shared { k, person, ids, mirror: Mutex::default(), pause: None, scope: None })
    }

    /// The handle on a shared project's store (`project_share`): `k` its
    /// client and project key, `ids` its id key, so a list's id there is
    /// the project-scoped one; its lists opened against the readers'
    /// device lists `chains`; liveness and answers the person's own
    /// (`personal`).
    pub fn for_project(k: Keys, person: String, ids: IdKey, personal: Arc<Shared>, chains: Vec<Chain>) -> Shared {
        Shared { k, person, ids, mirror: Mutex::default(), pause: None, scope: Some(Scope { personal, chains }) }
    }

    /// The id key session records are named by: the person's, for a
    /// shared project's handle too, since heads are the person's.
    fn session_ids(&self) -> &IdKey {
        self.scope.as_ref().map_or(&self.ids, |s| s.personal.session_ids())
    }

    /// The record `id` removed at its live `version` (its tombstone).
    pub fn remove_at(&self, id: &RecordId, version: u64) -> Result<(), String> {
        let at = id.to_string();
        let r = self.k.api.remove_state_record(&at, version).map_err(|e| super::announce::words(&e))?;
        let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
        m.live.remove(&at);
        m.gone.insert(at, r.version);
        Ok(())
    }

    pub fn ids(&self) -> &IdKey {
        &self.ids
    }

    pub fn person(&self) -> &str {
        &self.person
    }

    /// The device's keys and client this handle reads and writes with: the
    /// machine names record's writer too (`renames::answered`).
    pub fn keys(&self) -> &Keys {
        &self.k
    }

    /// The verified device list this handle reads under.
    pub fn chain(&self) -> &Chain {
        &self.k.chain
    }

    /// This device's writer: what its records are signed and sealed with.
    pub fn writer(&self) -> Writer<'_> {
        Writer { device: self.k.device, signing: &self.k.signing, keys: &self.k.keys, current_generation: self.generation() }
    }

    /// The generation this handle seals under: the person's device list's,
    /// or for a shared project's the project key's newest (PJ10).
    fn generation(&self) -> u32 {
        if self.scope.is_some() { self.k.keys.newest().generation() } else { self.k.chain.generation() }
    }

    /// Every answer intent for the list `list` in the store, and every
    /// retraction, opened (D11): those that do not open are left out, each
    /// said once a catch-up. Read up to the feed's end first.
    pub fn answers(&self, list: &RecordId) -> Result<Vec<store::intent::Answered>, String> {
        if let Some(s) = &self.scope {
            return s.personal.answers(list);
        }
        let m = self.catch_up()?;
        let want = list.to_string();
        let mut out = Vec::new();
        for (id, e) in m.live.iter().filter(|(_, e)| matches!(e.kind, wire::Kind::Answer | wire::Kind::Retraction)) {
            let (Some(rid), kind) = (RecordId::parse(id), if e.kind == wire::Kind::Answer { Kind::Answer } else { Kind::Retraction }) else { continue };
            let stored = store::Stored { id: rid, kind, version: e.version, sealed: e.sealed.clone() };
            match store::intent::open_answer(&stored, &self.person, &self.ids, &self.reader()) {
                Ok(a) if matches!(&a.what, store::intent::Answer::Intent { intent, .. } if intent.list != want) => {}
                Ok(a) => out.push(a),
                Err(why) => eprintln!("gruntas: answer record {id} in the store is refused: {why}"),
            }
        }
        Ok(out)
    }

    /// A write-once record (an answer intent or its retraction) put in the
    /// store, and in this handle's mirror.
    pub fn put_once(&self, kind: Kind, id: &RecordId, sealed: &[u8]) -> Result<(), String> {
        if let Some(s) = &self.scope {
            return s.personal.put_once(kind, id, sealed);
        }
        let wire = match kind {
            Kind::Answer => wire::Kind::Answer,
            Kind::Retraction => wire::Kind::Retraction,
            _ => return Err(format!("a {} record is not written once", kind.wire())),
        };
        let at = id.to_string();
        self.k.api.put_state_record(&Put { id: &at, kind: wire, version: store::FIRST_VERSION, replaces: 0, hint: Hint::None, sealed }).map_err(|e| super::announce::words(&e))?;
        let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
        m.live.insert(at, Entry { kind: wire, version: store::FIRST_VERSION, sealed: sealed.to_vec(), received: jiff::Timestamp::now(), updated: None });
        Ok(())
    }

    /// A write-once record removed from the store (its tombstone), and
    /// from this handle's mirror.
    pub fn remove_once(&self, id: &RecordId) -> Result<(), String> {
        if let Some(s) = &self.scope {
            return s.personal.remove_once(id);
        }
        let at = id.to_string();
        let r = self.k.api.remove_state_record(&at, store::FIRST_VERSION).map_err(|e| super::announce::words(&e))?;
        let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
        m.live.remove(&at);
        m.gone.insert(at, r.version);
        Ok(())
    }

    /// The device hosting `session` as the heads say (D8): the one whose
    /// newest head names it, and whether that head is fresh `now`: whether
    /// the machine is there, ended though the session may be; none when no
    /// head names it.
    pub fn host_of(&self, session: &str, now: jiff::Timestamp) -> Result<Option<(DeviceId, bool)>, String> {
        if let Some(s) = &self.scope {
            return s.personal.host_of(session, now);
        }
        let mut m = self.catch_up()?;
        let want = self.ids.session(session).to_string();
        let fresh = self.live(&mut m, now).3;
        let heads: Vec<String> = m.live.iter().filter(|(_, e)| e.kind == wire::Kind::Head).map(|(id, _)| id.clone()).collect();
        let mut best: Option<(jiff::Timestamp, DeviceId)> = None;
        for id in heads {
            let (Some(rid), Some(e)) = (RecordId::parse(&id), m.live.get(&id)) else { continue };
            let stored = store::Stored { id: rid, kind: Kind::Head, version: e.version, sealed: e.sealed.clone() };
            let Ok((h, opened)) = head::open_head(&stored, m.pins.get(&id), &self.ids, &self.reader()) else { continue };
            m.pins.insert(id, opened.pin);
            let at = h.published_at.parse().unwrap_or(jiff::Timestamp::UNIX_EPOCH);
            if h.records.iter().any(|r| r.kind == Kind::Session && r.id == want) && best.is_none_or(|(b, _)| at > b) {
                best = Some((at, opened.signer));
            }
        }
        Ok(best.map(|(_, d)| (d, fresh.contains(&d))))
    }

    /// Whose each of `lists` is to tell the person about (`Standing`), given
    /// as its project, key and holder session, read up to the feed's end
    /// once; none for a list this store does not hold.
    ///
    /// The machine that wrote the holder's session record last runs, or ran,
    /// it: exactly one, whichever machine asks, its head fresh or not, so a
    /// machine asleep keeps its lists. With no such record (it left its
    /// machine's board, or that machine restarted), the one the list itself
    /// names (`ListRecord::host`), whoever wrote it since; on a list that
    /// names none, its last writer.
    pub fn standings(&self, lists: &[(&str, &str, &str)]) -> Result<Vec<Option<Standing>>, String> {
        let hosts = self.session_hosts(&lists.iter().map(|(_, _, holder)| *holder).collect::<Vec<_>>())?;
        let mut m = self.catch_up()?;
        let mut out = Vec::new();
        for ((project, key, _), host) in lists.iter().zip(hosts) {
            let id = self.ids.list(&self.ids.canonical_project(project), key).to_string();
            out.push(match self.open_list(&mut m, &id) {
                Ok(None) => None,
                Ok(Some(h)) => Some(self.standing(host, Some(&h))),
                // One that does not open is not known to be this machine's.
                Err(_) => Some(self.standing(host, None)),
            });
        }
        Ok(out)
    }

    /// `standings` of the lists `held`, as read already.
    pub fn standings_of(&self, held: &[&Held]) -> Result<Vec<Standing>, String> {
        let hosts = self.session_hosts(&held.iter().map(|h| h.record.list.holder.session.as_str()).collect::<Vec<_>>())?;
        Ok(held.iter().zip(hosts).map(|(h, host)| self.standing(host, Some(h))).collect())
    }

    fn standing(&self, host: Option<(DeviceId, bool)>, held: Option<&Held>) -> Standing {
        let me = self.k.device;
        let mine = match (host, held) {
            (Some((device, ended)), _) if device != me => return Standing::Theirs { ended },
            (Some(_), _) => true,
            (None, Some(h)) => h.record.host.as_ref().map_or(h.signer == me, |d| d.eq_ignore_ascii_case(&me.to_string())),
            (None, None) => false,
        };
        if mine { Standing::Mine } else { Standing::Theirs { ended: false } }
    }

    /// The device to name as the one running `holder` in a list record
    /// written over `over` (`ListRecord::host`): this one while its daemon
    /// (in `dir`) has the session, else the one that wrote the session's
    /// record last, else the one `over` names for the same holder.
    fn hosting(&self, dir: &Path, holder: &str, over: Option<&Held>) -> Option<String> {
        if super::lists::here(dir, holder) {
            return Some(self.k.device.to_string());
        }
        let recorded = self.session_hosts(&[holder]).ok().and_then(|h| h.into_iter().next().flatten());
        recorded.map(|(d, _)| d.to_string()).or_else(|| over.filter(|h| h.record.list.holder.session == holder).and_then(|h| h.record.host.clone()))
    }

    /// For each session, the device that wrote its record last and whether
    /// the record says it ended; none without a record that opens.
    fn session_hosts(&self, sessions: &[&str]) -> Result<Vec<Option<(DeviceId, bool)>>, String> {
        if let Some(s) = &self.scope {
            return s.personal.session_hosts(sessions);
        }
        let mut m = self.catch_up()?;
        let host = |m: &mut Mirror, session: &str| {
            let rid = self.ids.session(session);
            let id = rid.to_string();
            let e = m.live.get(&id).filter(|e| e.kind == wire::Kind::Session)?;
            let stored = store::Stored { id: rid, kind: Kind::Session, version: e.version, sealed: e.sealed.clone() };
            let (record, opened) = store::session::open_session(&stored, m.pins.get(&id), &self.ids, &self.reader()).ok()?;
            m.pins.insert(id, opened.pin);
            Some((opened.signer, record.task.status.state.is_terminal()))
        };
        Ok(sessions.iter().map(|s| host(&mut m, s)).collect())
    }

    pub fn device(&self) -> DeviceId {
        self.k.device
    }

    fn reader(&self) -> Reader<'_> {
        Reader { keys: &self.k.keys, chain: &self.k.chain }
    }

    /// The mirror, brought up to the feed's end.
    fn catch_up(&self) -> Result<MutexGuard<'_, Mirror>, String> {
        let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..MOST_PAGES {
            let feed = match self.k.api.state_feed_of(m.cursor, Duration::ZERO, &MIRRORED) {
                Ok(f) => f,
                // A cursor past the feed's end: start again from the
                // snapshot, the pins kept.
                Err(e) if e.status == 422 && m.cursor != 0 => {
                    let pins = std::mem::take(&mut m.pins);
                    *m = Mirror { pins, ..Mirror::default() };
                    continue;
                }
                Err(e) => return Err(super::announce::words(&e)),
            };
            let now = jiff::Timestamp::now();
            for r in feed.records {
                m.gone.remove(&r.id);
                if m.live.get(&r.id).is_none_or(|e| e.version != r.version || e.sealed != r.sealed) {
                    let updated = r.updated_at.parse().ok();
                    m.live.insert(r.id, Entry { kind: r.kind, version: r.version, sealed: r.sealed, received: now, updated });
                }
            }
            for r in feed.removed {
                m.live.remove(&r.id);
                m.gone.insert(r.id, r.version);
            }
            let stalled = feed.more && feed.next <= m.cursor;
            m.cursor = feed.next;
            if !feed.more {
                return Ok(m);
            }
            if stalled {
                return Err("the registry's feed says there is more but its cursor does not move on".into());
            }
        }
        Err(format!("the registry's feed was still not read through after {MOST_PAGES} pages"))
    }

    /// `e`, the list record `id`, opened against the pin kept for it, held
    /// to its own id: its (project, key) is the one the id names, and its
    /// decisions are its own.
    fn open_list(&self, m: &mut Mirror, id: &str) -> Result<Option<Held>, String> {
        let Some(e) = m.live.get(id).filter(|e| e.kind == wire::Kind::List) else { return Ok(None) };
        let rid = RecordId::parse(id).ok_or("its id is not a record id")?;
        let stored = store::Stored { id: rid, kind: Kind::List, version: e.version, sealed: e.sealed.clone() };
        let opened = match &self.scope {
            Some(s) => store::open_shared(&stored, m.pins.get(id), &store::SharedReader { keys: &self.k.keys, chains: &s.chains }),
            None => store::open(&stored, m.pins.get(id), &self.reader()),
        }
        .map_err(|r| r.to_string())?;
        let record: ListRecord = opened.body().map_err(|r| r.to_string())?;
        if self.ids.list(&self.ids.canonical_project(&record.list.project), &record.list.key) != rid {
            return Err("it holds another list than its id names".into());
        }
        if record.decisions.iter().any(|d| d.project != record.list.project || d.list != record.list.key) {
            return Err("it holds a decision of another list".into());
        }
        m.pins.insert(id.to_string(), opened.pin);
        Ok(Some(Held { id: rid, signer: opened.signer, record, version: stored.version, sealed: stored.sealed }))
    }

    /// Every list record in the store, of `project` (canonical) when
    /// given, opened; those that do not open are left out, said in one line
    /// once a process (`refused_line`).
    pub fn lists(&self, project: Option<&str>) -> Result<Vec<Held>, String> {
        let mut m = self.catch_up()?;
        let ids: Vec<String> = m.live.iter().filter(|(_, e)| e.kind == wire::Kind::List).map(|(id, _)| id.clone()).collect();
        let (mut out, mut refused) = (Vec::new(), Vec::new());
        for id in ids {
            match self.open_list(&mut m, &id) {
                Ok(Some(h)) if project.is_none_or(|p| h.record.list.project == p) => out.push(h),
                Ok(_) => {}
                Err(why) => refused.push((id, why)),
            }
        }
        if let Some(line) = refused_line(&refused)
            && !REFUSALS_SAID.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            eprintln!("{line}");
        }
        Ok(out)
    }

    /// The list `key` of `project` (canonical), if the store holds it.
    pub fn list(&self, project: &str, key: &str) -> Result<Option<Held>, String> {
        let id = self.ids.list(&self.ids.canonical_project(project), key).to_string();
        let mut m = self.catch_up()?;
        self.open_list(&mut m, &id)
    }

    /// Every Project record of the person's store (projects D9), each
    /// opened against the pin this handle keeps for it, or `pins`' when
    /// that is newer (what the caller kept from before): the opened ones
    /// with their version and sealed bytes, and those refused (a rollback,
    /// a fork, one that does not open), each with why.
    pub fn project_records(&self, pins: &HashMap<String, Pin>) -> Result<ProjectRecords, String> {
        let mut m = self.catch_up()?;
        let ids: Vec<String> = m.live.iter().filter(|(_, e)| e.kind == wire::Kind::Project).map(|(id, _)| id.clone()).collect();
        let mut out = ProjectRecords::default();
        for id in ids {
            let (Some(rid), Some(e)) = (RecordId::parse(&id), m.live.get(&id)) else { continue };
            let stored = store::Stored { id: rid, kind: Kind::Project, version: e.version, sealed: e.sealed.clone() };
            let pin = match (m.pins.get(&id), pins.get(&id)) {
                (Some(a), Some(b)) => Some(if b.version > a.version { *b } else { *a }),
                (a, b) => a.or(b).copied(),
            };
            match store::project::open_project(&stored, pin.as_ref(), &self.ids, &self.reader()) {
                Ok((record, opened)) => {
                    m.pins.insert(id.clone(), opened.pin);
                    out.opened.push((rid, record, stored.version, stored.sealed));
                }
                Err(why) => out.refused.push((rid, why.to_string())),
            }
        }
        Ok(out)
    }

    /// A Project record written at `version` over the sealed bytes
    /// `previous` (none for its first write), compare-and-swap: false when
    /// another writer moved it on first. Its sealed bytes when written.
    pub fn put_project(&self, record: &store::project::ProjectRecord, version: u64, previous: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
        let (id, sealed) = store::project::seal_project(record, version, previous, &self.ids, &self.writer()).map_err(|r| r.to_string())?;
        let at = id.to_string();
        match self.k.api.put_state_record(&Put { id: &at, kind: wire::Kind::Project, version, replaces: version - 1, hint: Hint::None, sealed: &sealed.bytes }) {
            Ok(_) => {
                let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
                m.live.insert(at.clone(), Entry { kind: wire::Kind::Project, version, sealed: sealed.bytes.clone(), received: jiff::Timestamp::now(), updated: None });
                m.pins.insert(at, sealed.pin);
                Ok(Some(sealed.bytes))
            }
            Err(e) if e.code() == wire::CONFLICT => Ok(None),
            Err(e) => Err(super::announce::words(&e)),
        }
    }

    /// The session record ids a head names that is fresh `now` (D8), less
    /// those whose own record says the session ended, and
    /// whether any head opened at all. Fresh: it opens; this reader first
    /// saw it, and the registry stored it (taken no earlier than a clock's
    /// skew before that), within `LAPSE` of now by the reader's clock; and
    /// its signed publish time is within `LAPSE` and
    /// `fold::CLOCK_SKEW_SECONDS` of now, so a head a fresh reader meets
    /// for the first time is not taken as new when its writer says it is
    /// old.
    /// The session record ids fresh heads name, those another device's
    /// head names, whether any head opened, and the devices whose head is
    /// fresh.
    fn live(&self, m: &mut Mirror, now: jiff::Timestamp) -> (HashSet<String>, HashSet<String>, bool, Vec<DeviceId>) {
        let heads: Vec<String> = m.live.iter().filter(|(_, e)| e.kind == wire::Kind::Head).map(|(id, _)| id.clone()).collect();
        let (mut out, mut elsewhere, mut any, mut fresh) = (HashSet::new(), HashSet::new(), false, Vec::new());
        // What each machine's heartbeat says of its head; none when they
        // can't be read, and a head is then fresh as it was just written.
        let beats = self.k.api.list_presences().map(|p| super::status_store::beats(&p, &self.k.keys, &self.k.chain)).unwrap_or_default();
        let within = |at: jiff::Timestamp, most: i64| now.duration_since(at).as_secs() < most;
        for id in heads {
            let (Some(rid), Some(e)) = (RecordId::parse(&id), m.live.get(&id)) else { continue };
            let stored = store::Stored { id: rid, kind: Kind::Head, version: e.version, sealed: e.sealed.clone() };
            // The registry's time counts only within a clock's skew of
            // this reader's: its clock is not the reader's.
            let skew = jiff::SignedDuration::from_secs(store::fold::CLOCK_SKEW_SECONDS);
            let (received, updated) = (e.received, e.updated.map_or(e.received, |u| u.max(e.received - skew)));
            let Ok((h, opened)) = head::open_head(&stored, m.pins.get(&id), &self.ids, &self.reader()) else { continue };
            m.pins.insert(id, opened.pin);
            any = true;
            let Ok(published) = h.published_at.parse::<jiff::Timestamp>() else { continue };
            let lapse = LAPSE.as_secs() as i64;
            let vouched = beats.get(&opened.signer.to_string().to_ascii_lowercase()).is_some_and(|b| super::status_store::vouches(b, opened.version, now));
            if vouched || (within(received.min(updated), lapse) && within(published, lapse + store::fold::CLOCK_SKEW_SECONDS)) {
                fresh.push(opened.signer);
                let named = h.records.into_iter().filter(|r| r.kind == Kind::Session).map(|r| r.id);
                if opened.signer == self.k.device {
                    out.extend(named);
                } else {
                    let named: Vec<String> = named.collect();
                    elsewhere.extend(named.iter().cloned());
                    out.extend(named);
                }
            }
        }
        // A head names every session record its device still writes, an
        // ended session's too: one whose record says it ended is not live.
        out.retain(|id| !self.ended(m, id));
        elsewhere.retain(|id| out.contains(id));
        (out, elsewhere, any, fresh)
    }

    /// `live` of the person's own store, read up to the feed's end: a
    /// shared project's handle asks the person's.
    fn live_now(&self, now: jiff::Timestamp) -> Result<(HashSet<String>, HashSet<String>, bool), String> {
        if let Some(s) = &self.scope {
            return s.personal.live_now(now);
        }
        let mut m = self.catch_up()?;
        let (live, elsewhere, any, _) = self.live(&mut m, now);
        Ok((live, elsewhere, any))
    }

    /// Whether the session record `id` opens and says its session ended.
    fn ended(&self, m: &mut Mirror, id: &str) -> bool {
        let (Some(rid), Some(e)) = (RecordId::parse(id), m.live.get(id).filter(|e| e.kind == wire::Kind::Session)) else { return false };
        let stored = store::Stored { id: rid, kind: Kind::Session, version: e.version, sealed: e.sealed.clone() };
        match store::session::open_session(&stored, m.pins.get(id), &self.ids, &self.reader()) {
            Ok((record, opened)) => {
                m.pins.insert(id.to_string(), opened.pin);
                record.task.status.state.is_terminal()
            }
            Err(_) => false,
        }
    }

    /// Whether `h` was written by this person: always in their own store.
    pub fn own(&self, h: &Held) -> bool {
        self.scope.is_none() || self.k.chain.devices().iter().any(|d| d.id() == h.signer)
    }

    fn read(&self, project: &str, now: jiff::Timestamp) -> Result<Read, String> {
        let mut m = self.catch_up()?;
        let ids: Vec<String> = m.live.iter().filter(|(_, e)| e.kind == wire::Kind::List).map(|(id, _)| id.clone()).collect();
        let (mut held, mut refused, mut foreign) = (Vec::new(), Vec::new(), HashSet::new());
        for id in ids {
            match self.open_list(&mut m, &id) {
                Ok(Some(h)) if h.record.list.project == project && !self.own(&h) => {
                    foreign.insert(h.record.list.key);
                }
                // In a shared project, only this person's own lists are
                // taken into this machine's and written over: another
                // reader's is theirs to change, read in `page` alone.
                Ok(Some(h)) if h.record.list.project == project && self.own(&h) => held.push(h),
                Ok(_) => {}
                Err(why) => refused.push(format!("list record {id}: {why}")),
            }
        }
        let gone = m.gone.clone();
        drop(m);
        let (live, elsewhere, heads) = self.live_now(now)?;
        Ok(Read { held, refused, gone, live, elsewhere, heads, foreign })
    }

    /// `record` sealed at the version above `over` (the version read), or
    /// as a first write: version 1, or one above a tombstone `gone`.
    fn seal(&self, record: &ListRecord, over: Option<&Held>, gone: Option<u64>) -> Result<Sealed, store::Refusal> {
        let id = self.ids.list(&self.ids.canonical_project(&record.list.project), &record.list.key);
        let replaces = over.map(|h| h.version).or(gone).unwrap_or(0);
        let version = replaces.checked_add(1).ok_or(store::Refusal::BrokenChain { version: replaces })?;
        // Over a tombstone there are no bytes to chain from: the chain
        // starts again from the empty ones.
        let previous = match over {
            Some(h) => Some(&h.sealed[..]),
            None if version > store::FIRST_VERSION => Some(&[][..]),
            None => None,
        };
        let body = serde_json::to_vec(record).expect("a list record encodes");
        let writer = Writer { device: self.k.device, signing: &self.k.signing, keys: &self.k.keys, current_generation: self.generation() };
        let s = store::seal(&Write { kind: Kind::List, id, version, previous, body: &body }, &writer)?;
        let hint = if record.decisions.iter().any(|d| d.state == DecisionState::Open) { Hint::NeedsYou } else { Hint::None };
        Ok(Sealed { id, version, replaces, hint, bytes: s.bytes, pin: s.pin })
    }

    /// `record` put in this handle's store where no list of its key is live,
    /// over a tombstone if one is there: whether it was; false when one is
    /// live, or another write won.
    pub(crate) fn create(&self, record: &ListRecord) -> Result<bool, String> {
        if self.list(&record.list.project, &record.list.key)?.is_some() {
            return Ok(false);
        }
        let id = self.ids.list(&self.ids.canonical_project(&record.list.project), &record.list.key).to_string();
        let gone = self.mirror.lock().unwrap_or_else(|e| e.into_inner()).gone.get(&id).copied();
        let s = self.seal(record, None, gone).map_err(|e| e.to_string())?;
        match self.put(&s) {
            Ok(()) => Ok(true),
            Err(Fault::Conflict) => Ok(false),
            Err(Fault::Failed(why)) => Err(why),
        }
    }

    fn put(&self, s: &Sealed) -> Result<(), Fault> {
        let id = s.id.to_string();
        match self.k.api.put_state_record(&Put { id: &id, kind: wire::Kind::List, version: s.version, replaces: s.replaces, hint: s.hint, sealed: &s.bytes }) {
            Ok(_) => {
                let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
                m.gone.remove(&id);
                m.live.insert(id.clone(), Entry { kind: wire::Kind::List, version: s.version, sealed: s.bytes.clone(), received: jiff::Timestamp::now(), updated: None });
                m.pins.insert(id, s.pin);
                Ok(())
            }
            Err(e) if e.code() == wire::CONFLICT => {
                // Not in the feed yet, or a tombstone the snapshot leaves
                // out: the registry's version is the one to replace.
                if let Some(v) = wire::conflict_version(&e) {
                    let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
                    if !m.live.contains_key(&id) {
                        m.gone.insert(id, v);
                    }
                }
                Err(Fault::Conflict)
            }
            Err(e) => Err(Fault::Failed(super::announce::words(&e))),
        }
    }

    /// The project's lists finished `FINISHED_KEPT_SECONDS` ago or more,
    /// removed from the store: best effort, the next writer tries again.
    fn prune(&self, held: &[Held], now: jiff::Timestamp) {
        for h in held {
            let l = &h.record.list;
            let expired = l.state.is_finished() && l.finished_at.as_deref().and_then(|f| f.parse::<jiff::Timestamp>().ok()).is_some_and(|f| now.duration_since(f).as_secs() >= lists::FINISHED_KEPT_SECONDS);
            if !expired {
                continue;
            }
            match self.k.api.remove_state_record(&h.id.to_string(), h.version) {
                Ok(r) => {
                    let mut m = self.mirror.lock().unwrap_or_else(|e| e.into_inner());
                    m.live.remove(&h.id.to_string());
                    m.gone.insert(h.id.to_string(), r.version);
                }
                Err(e) => eprintln!("gruntas: finished list {:?} could not be removed from the store: {}", l.key, super::announce::words(&e)),
            }
        }
    }
}

/// What a change's round knows beside `lists.json`.
#[derive(Default)]
pub struct Round<'a> {
    ids: Option<&'a IdKey>,
    live: HashSet<String>,
    /// Those of `live` another device's head names.
    elsewhere: HashSet<String>,
    heads: bool,
    /// The keys whose create by this change lost the race in the round
    /// before, to the list it now meets: the winner's, to join (D4).
    raced: HashSet<String>,
    /// The project's list records the round read, by key.
    stored: HashMap<String, &'a ListRecord>,
    /// The keys the change sends whether or not it moved them in
    /// `lists.json` (`send`).
    send: std::cell::RefCell<HashSet<String>>,
    /// The project's list records as this round read them.
    held: &'a [Held],
    /// Rulings this change adds, by list key (D13): written into the list
    /// record with the change.
    rulings: std::cell::RefCell<Vec<(String, store::fold::Ruling)>>,
    /// That a write the store does not take keeps nothing here either.
    strict: std::cell::Cell<bool>,
}

impl Round<'_> {
    /// A round with no store: the registry unreachable, or sync not set
    /// up here.
    pub fn offline() -> Round<'static> {
        Round::default()
    }

    /// Whether a fresh head of any device names `session` (D8, D16).
    pub fn live(&self, session: &str) -> bool {
        self.ids.is_some_and(|ids| self.live.contains(&ids.session(session).to_string()))
    }

    /// Whether `session`, a holder this daemon does not have, is live
    /// elsewhere: a fresh head of another device names it (D16). While no device publishes a
    /// head yet, a holder this daemon never hosted (`hosted`: its tasks
    /// know it) is taken as live on the machine that does, never claimable
    /// from here; one it hosted and no longer has is gone, as before the
    /// store.
    pub fn holds(&self, session: &str, hosted: bool) -> bool {
        match self.heads {
            // This device's own head only lags what the daemon knows: a
            // session ended here is gone before its record says so.
            true => self.ids.is_some_and(|ids| self.elsewhere.contains(&ids.session(session).to_string())),
            false => !hosted,
        }
    }

    /// Whether this change's create of `key` lost the race in the round
    /// before to the list it meets now (D4).
    pub fn raced(&self, key: &str) -> bool {
        self.raced.contains(key)
    }

    /// The store's copy of the list `key`, as this round read it.
    pub fn stored(&self, key: &str) -> Option<&ListRecord> {
        self.stored.get(key).copied()
    }

    /// The list `key` written to the store by this change even when
    /// `lists.json` held it so already: one kept here, not in the store
    /// yet (the outbox's, D17, D22).
    pub(crate) fn send(&self, key: &str) {
        self.send.borrow_mut().insert(key.to_string());
    }

    /// The list record `key` of the change's project as this round read
    /// it from the store, if it holds one.
    pub fn held(&self, key: &str) -> Option<&Held> {
        self.held.iter().find(|h| h.record.list.key == key)
    }

    /// `ruling` written into the list record `key` with this change (D13).
    pub fn rule(&self, key: &str, ruling: store::fold::Ruling) {
        self.rulings.borrow_mut().push((key.to_string(), ruling));
    }

    /// That this change is kept only once the store takes it: a write that
    /// fails keeps nothing in `lists.json` (a holder's ruling or apply,
    /// which the next pass makes again).
    pub fn require_store(&self) {
        self.strict.set(true);
    }

    /// Whether this round read the store: false offline.
    pub fn reached(&self) -> bool {
        self.ids.is_some()
    }

    /// The rulings this change wrote so far.
    pub fn ruled(&self) -> Vec<store::fold::Ruling> {
        self.rulings.borrow().iter().map(|(_, r)| r.clone()).collect()
    }
}

/// `change` made to the lists of `project` (canonical): through the store
/// when `shared` is given (the module's rounds), else in `lists.json`
/// alone, as before the store. `lists.json` keeps the change only once
/// the store took it, or the store could not be reached (the outbox's to
/// carry later): a change refused, one that would seal a list over the
/// store's cap, and a round lost to another writer keep nothing.
pub fn update<T>(dir: &Path, now: jiff::Timestamp, shared: Option<&Shared>, project: Option<&str>, change: impl FnMut(&mut Store, &Round<'_>) -> Result<T, Refusal>) -> std::io::Result<Result<T, Refusal>> {
    update_in(dir, now, shared, project, |p| super::project_share::scope_for(p).map(|s| s.lists.clone()), change)
}

/// `update`, a shared project's handle found by `scope` (the process's,
/// `project_share::scope_for`, in `update`) from the project.
pub fn update_in<T>(dir: &Path, now: jiff::Timestamp, shared: Option<&Shared>, project: Option<&str>, scope: impl FnOnce(&str) -> Option<Arc<Shared>>, mut change: impl FnMut(&mut Store, &Round<'_>) -> Result<T, Refusal>) -> std::io::Result<Result<T, Refusal>> {
    // A local project's lists (and a held prompt's outside any project)
    // never leave this machine: changed in `lists.json` alone, nothing kept
    // to send (projects D6).
    let (shared, project) = match project {
        Some(p) if !gruntas_client::project::syncs(p) => (None, None),
        _ => (shared, project),
    };
    let (Some(sh), Some(project)) = (shared, project) else {
        return offline(dir, now, project, change);
    };
    // A shared project's lists are written to its own store (D28).
    // What waits in the outbox goes first, each project's to its own
    // store, so the store's copies this change reads over this machine's
    // hold it (D17); while it can't, the change is kept here with it.
    if !super::list_outbox::flush(dir, now, sh) {
        return offline(dir, now, Some(project), change);
    }
    let personal = sh;
    let scoped = scope(project);
    let sh = scoped.as_deref().unwrap_or(sh);
    match rounds(dir, now, sh, project, &mut change)? {
        // The person's list of a name another reader holds stays theirs.
        Some(Err(Refusal::Invalid(why))) if scoped.is_some() && why == FOREIGN => match rounds(dir, now, personal, project, &mut change)? {
            Some(done) => Ok(done),
            None => offline(dir, now, Some(project), change),
        },
        Some(done) => Ok(done),
        None => offline(dir, now, Some(project), change),
    }
}

/// `change` made in `lists.json` alone, the lists of `project` it moved
/// kept in the outbox to send later (D17).
fn offline<T>(dir: &Path, now: jiff::Timestamp, project: Option<&str>, mut change: impl FnMut(&mut Store, &Round<'_>) -> Result<T, Refusal>) -> std::io::Result<Result<T, Refusal>> {
    Store::update(dir, now, |s| {
        let before = project.map(|p| s.records(p)).unwrap_or_default();
        let t = change(s, &Round::offline())?;
        if let Some(project) = project {
            for (key, record) in s.records(project) {
                if before.get(&key) != Some(&record) {
                    super::list_outbox::queue(dir, project, &key, before.get(&key), &record).map_err(|e| Refusal::Invalid(format!("the change could not be kept to send to the store later: {e}")))?;
                }
            }
        }
        Ok(t)
    })
}

/// `change`'s rounds through the store (the module's), a write that fails
/// to reach the registry kept in the outbox; none when the store is not
/// read, nothing changed.
pub(crate) fn rounds<T>(dir: &Path, now: jiff::Timestamp, sh: &Shared, project: &str, change: &mut impl FnMut(&mut Store, &Round<'_>) -> Result<T, Refusal>) -> std::io::Result<Option<Result<T, Refusal>>> {
    // The keys whose create lost, with the version it tried.
    let mut lost: HashMap<String, u64> = HashMap::new();
    let mut refused = Vec::new();
    for _ in 0..ATTEMPTS {
        let (mut conflicted, mut unread) = (false, false);
        let mut read_held: Option<Vec<Held>> = None;
        // The store is read under `lists.json`'s lock, so a read taken
        // before another process's write (a holder's apply, a claim) is
        // never adopted over what that write kept here.
        let done = Store::update(dir, now, |s| {
            let read = match sh.read(project, now) {
                Ok(r) => r,
                Err(why) => {
                    eprintln!("gruntas: the store's lists could not be read ({why}); this change is kept on this machine, to send when the registry is reached");
                    unread = true;
                    return Err(Refusal::Invalid("the store was not read".into()));
                }
            };
            if let Some(pause) = &sh.pause {
                pause();
            }
            refused.clone_from(&read.refused);
            read_held = Some(read.held.clone());
            // A lost create joins only a list written at the version it tried
            // or later: the winner's, not one a registry hid and then showed.
            let raced = read.held.iter().filter(|h| lost.get(&h.record.list.key).is_some_and(|v| h.version >= *v)).map(|h| h.record.list.key.clone()).collect();
            let stored = read.held.iter().map(|h| (h.record.list.key.clone(), &h.record)).collect();
            let round = Round { ids: Some(sh.session_ids()), live: read.live.clone(), elsewhere: read.elsewhere.clone(), heads: read.heads, raced, stored, send: Default::default(), held: &read.held, rulings: Default::default(), strict: Default::default() };
            s.adopt(read.held.iter().map(|h| &h.record), now);
            let before = s.records(project);
            let t = change(s, &round)?;
            // Kept to send later only once the whole change stands.
            let mut unsent = Vec::new();
            let ruled = round.rulings.take();
            // A change to a list another reader holds is refused before
            // anything is written, so none of it lands in two stores.
            if !read.foreign.is_empty() && s.records(project).iter().any(|(key, record)| read.foreign.contains(key) && before.get(key) != Some(record)) {
                return Err(Refusal::Invalid(FOREIGN.into()));
            }
            for (key, record) in s.records(project) {
                let new: Vec<_> = ruled.iter().filter(|(k, _)| *k == key).map(|(_, r)| r.clone()).collect();
                if before.get(&key) == Some(&record) && !round.send.borrow().contains(&key) && new.is_empty() {
                    continue;
                }
                if read.foreign.contains(&key) {
                    continue;
                }
                let over = read.held.iter().find(|h| h.record.list.key == key);
                let kept = record.clone();
                // Rulings of decisions no longer on the list go with them.
                let rulings = over.map(|h| h.record.rulings.clone()).unwrap_or_default().into_iter().chain(new).filter(|r| record.decisions.iter().any(|d| d.id == r.decision)).collect();
                let host = sh.hosting(dir, &record.list.holder.session, over);
                let record = ListRecord { rulings, host, ..record };
                let id = sh.ids.list(&sh.ids.canonical_project(project), &key).to_string();
                let sealed = sh.seal(&record, over, read.gone.get(&id).copied()).map_err(|r| match r {
                    store::Refusal::TooLarge { size, most, .. } => Refusal::Cap { what: format!("list {key:?} sealed for the store ({size} bytes)"), most },
                    r => Refusal::Invalid(format!("list {key:?} could not be sealed for the store: {r}")),
                })?;
                match sh.put(&sealed) {
                    Ok(()) => {}
                    // Nothing kept: the next round reads the winner's.
                    Err(Fault::Conflict) => {
                        if over.is_none() {
                            lost.insert(key, sealed.version);
                        }
                        conflicted = true;
                        return Err(Refusal::Invalid("lost the race".into()));
                    }
                    Err(Fault::Failed(why)) if round.strict.get() => return Err(Refusal::Invalid(format!("list {key:?} could not be written to the store: {why}"))),
                    Err(Fault::Failed(why)) => {
                        eprintln!("gruntas: list {key:?} could not be written to the store ({why}); the change is kept on this machine, to send when the registry is reached");
                        unsent.push((key, kept));
                    }
                }
            }
            for (key, kept) in unsent {
                super::list_outbox::queue(dir, project, &key, before.get(&key), &kept).map_err(|e| Refusal::Invalid(format!("the change could not be kept to send to the store later: {e}")))?;
            }
            Ok(t)
        })?;
        match done {
            Err(_) if unread => return Ok(None),
            Err(_) if conflicted => continue,
            Err(r) => return Ok(Some(Err(r))),
            Ok(t) => {
                if let Some(held) = &read_held {
                    sh.prune(held, now);
                }
                return Ok(Some(Ok(t)));
            }
        }
    }
    let why = match refused.first() {
        Some(r) => format!("the store's copy of a list in this project is refused ({r}), so the change was not made"),
        None => format!("the list kept changing in the store over {ATTEMPTS} tries; call again"),
    };
    Ok(Some(Err(Refusal::Invalid(why))))
}

/// Whether this machine is the one to judge an answer to `decision`, a
/// decision its `lists.json` holds (`decide`, on a terminal or as a host
/// command, and the rule answer): every daemon that writes in a project
/// holds a copy of its lists, and only the holder's judges (central state
/// D12, D13). That is the daemon that has the holder (`here`); else, the
/// store read, one that hosted it (`hosted`) while no fresh head names it
/// live elsewhere, or that wrote the list last; or one whose list the
/// store does not hold (its own, not a copy). True without the store, as before it; false when the
/// store is not read, but for the holder's own daemon.
pub fn judges(dir: &Path, decision: &str, here: impl Fn(&str) -> bool, hosted: impl Fn(&str) -> bool, now: jiff::Timestamp) -> bool {
    let Some(shared) = installed() else { return true };
    judges_with(&shared, |p| super::project_share::scope_for(p).map(|s| s.lists.clone()), dir, decision, here, hosted, now)
}

/// `judges`, through the person's handle `shared` and the handle `scope`
/// finds for the decision's project when it is shared: a list in a shared
/// project's store is read there (projects D28), so only its holder's
/// machine judges an answer to it, as for one in the person's own store.
pub fn judges_with(shared: &Shared, scope: impl FnOnce(&str) -> Option<Arc<Shared>>, dir: &Path, decision: &str, here: impl Fn(&str) -> bool, hosted: impl Fn(&str) -> bool, now: jiff::Timestamp) -> bool {
    let Ok(local) = Store::read(dir, now) else { return true };
    let Some(d) = local.decision(decision) else { return true };
    let (project, key) = (d.project.clone(), d.list.clone());
    // A local project's list is never in the store: this machine's own.
    if !gruntas_client::project::syncs(&project) {
        return true;
    }
    let Some(l) = local.list(&project, &key).filter(|_| !key.starts_with(gruntas_client::permission::LIST_PREFIX)) else { return true };
    if here(&l.holder.session) {
        return true;
    }
    // The store that holds it: the person's, or its shared project's.
    let scoped = scope(&project);
    let mut found = None;
    for sh in std::iter::once(shared).chain(scoped.as_deref()) {
        let Ok(read) = sh.read(&project, now) else { return false };
        if let Some(held) = read.held.iter().find(|h| h.record.list.key == key).cloned() {
            found = Some((sh, read, held));
            break;
        }
    }
    // A list no store holds is this machine's own, not a copy.
    let Some((shared, read, held)) = found else { return true };
    let holder = held.record.list.holder.session.clone();
    if here(&holder) {
        return true;
    }
    let live = shared.session_ids().session(&holder).to_string();
    // Before heads, a list this device wrote last, its holder hosted
    // nowhere this daemon knows, is taken as its own too, as before the
    // store. This device's own head only lags what the daemon knows
    // (`Round::holds`): naming a session just ended here, it does not make
    // the list another machine's.
    !read.elsewhere.contains(&live) && (hosted(&holder) || held.signer == shared.device())
}

/// Whose a list is to tell the person about: every machine that writes in
/// a project holds a copy of its lists, and one of them says what happened
/// on each (`god::changes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// This machine's: it runs, or last ran, the list's holder.
    Mine,
    /// Another machine's, `ended` once that machine says the holder's
    /// session ended.
    Theirs { ended: bool },
    /// In no store read now, nor does one say who ran its holder: this
    /// machine's if it did, else a copy of one in a shared project's store
    /// that isn't open here now. Who asks tells them apart.
    Unheld,
    /// Not known now: the store is not read.
    Unread,
}

/// `lists`' standings (`standings_with`), through the process's stores.
/// Every one is this machine's in a process with no store (`shares`).
/// Blocking.
pub fn standings(lists: &[(&str, &str, &str)]) -> Vec<Standing> {
    if !shares() || !lists.iter().any(|(p, k, _)| synced(p, k)) {
        return vec![Standing::Mine; lists.len()];
    }
    let Some(shared) = installed() else {
        return lists.iter().map(|(p, k, _)| if synced(p, k) { Standing::Unread } else { Standing::Mine }).collect();
    };
    standings_with(&shared, |p| super::project_share::scope_for(p).map(|s| s.lists.clone()), lists)
}

/// Whether `project`'s list `key` goes to a store: not a local project's,
/// nor a session's permissions list.
fn synced(project: &str, key: &str) -> bool {
    gruntas_client::project::syncs(project) && !key.starts_with(gruntas_client::permission::LIST_PREFIX)
}

/// `lists`' standings (`Shared::standings`), each in the store that holds
/// it: the person's, `shared`, or its shared project's, as `scope` finds
/// it. One that goes to no store is this machine's own. No `scope` for a
/// project isn't proof it has none: its workspace may not read now, or its
/// people list be stale. So one no store read holds is this machine's only
/// when the person's store says it ran the holder; where that says another
/// did, it waits for the store that holds it; else it is `Unheld`.
pub fn standings_with(shared: &Shared, scope: impl Fn(&str) -> Option<Arc<Shared>>, lists: &[(&str, &str, &str)]) -> Vec<Standing> {
    let personal = shared.standings(lists).ok();
    let mut out: Vec<Standing> = lists
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if !synced(l.0, l.1) {
                return Standing::Mine;
            }
            match personal.as_ref().map(|p| p[i]) {
                None => Standing::Unread,
                Some(Some(s)) => s,
                Some(None) => scope(l.0).map_or(Standing::Unheld, |s| s.standings(&[*l]).map_or(Standing::Unread, |s| s[0].unwrap_or(Standing::Unheld))),
            }
        })
        .collect();
    let unheld: Vec<usize> = (0..out.len()).filter(|i| out[*i] == Standing::Unheld).collect();
    if !unheld.is_empty() {
        let hosts = shared.session_hosts(&unheld.iter().map(|i| lists[*i].2).collect::<Vec<_>>());
        for (n, i) in unheld.into_iter().enumerate() {
            out[i] = match hosts.as_ref().map(|h| h[n]) {
                Ok(None) => Standing::Unheld,
                Ok(Some((device, _))) if device == shared.device() => Standing::Mine,
                Ok(Some(_)) | Err(_) => Standing::Unread,
            };
        }
    }
    out
}

/// Whether this process's lists are shared through a store (`install`).
pub fn shares() -> bool {
    SLOT.get().is_some()
}

/// What a `lists` answers (`daemon::lists::page`), read from the store,
/// over this machine's `local` lists: every machine's lists from one
/// snapshot, no machine asked (R-CST-17). A holder a fresh head names is `SERVING`, any other
/// `UNKNOWN`: last known, never not serving. Err when the store is not
/// read.
pub fn page(shared: &Shared, q: &gruntas_client::host_command::ListsQuery, now: jiff::Timestamp, local: Option<Store>) -> Result<Result<lists::ListsPage, Refusal>, String> {
    use gruntas_client::status::Health;
    let mut held = shared.lists(None)?;
    // A shared project's lists, this person's and its other readers' (D27).
    for s in super::project_share::scopes() {
        match s.lists.lists(None) {
            Ok(more) => held.extend(more),
            Err(why) => eprintln!("gruntas: a shared project's lists could not be read ({why})"),
        }
    }
    let (live, _, _) = shared.live_now(now)?;
    let round = Round { ids: Some(shared.session_ids()), live, ..Round::default() };
    // This machine's own lists not in the store yet (made before it, or
    // while it was not reached), under the store's.
    let mut s = local.unwrap_or_default();
    s.adopt(held.iter().map(|h| &h.record), now);
    Ok(crate::daemon::lists::page(&s, q, now, &|session: &str| Some((if round.live(session) { Health::Serving } else { Health::Unknown }, None))))
}

/// The store handle a daemon process uses, set once at its start
/// (`install`): connected at the first change that needs it, and again
/// after a failed connect.
pub struct Slot {
    connect: Box<dyn Fn() -> Result<Shared, String> + Send + Sync>,
    held: Mutex<(Option<Arc<Shared>>, Option<std::time::Instant>)>,
}

/// How long after a failed connect the next change tries again.
const RECONNECT: Duration = Duration::from_secs(60);

static SLOT: std::sync::OnceLock<Slot> = std::sync::OnceLock::new();

/// Sets the process's store handle: `connect` builds it (blocking).
pub fn install(connect: Box<dyn Fn() -> Result<Shared, String> + Send + Sync>) {
    let _ = SLOT.set(Slot { connect, held: Mutex::new((None, None)) });
}

/// The process's store handle, connected; none when none was installed or
/// it does not connect (said; tried again `RECONNECT` later). Blocking.
pub fn installed() -> Option<Arc<Shared>> {
    let slot = SLOT.get()?;
    let mut held = slot.held.lock().unwrap_or_else(|e| e.into_inner());
    if held.0.is_none() && held.1.is_none_or(|at| at.elapsed() >= RECONNECT) {
        match (slot.connect)() {
            Ok(s) => *held = (Some(Arc::new(s)), None),
            Err(why) => {
                // Said once: a machine without sync says it at every change.
                if held.1.is_none() {
                    eprintln!("gruntas: lists stay on this machine for now: the store is not reached ({why})");
                }
                held.1 = Some(std::time::Instant::now());
            }
        }
    }
    held.0.clone()
}

#[cfg(test)]
mod refused_tests {
    use super::refused_line;

    /// R-DIR-19: 24 list records refused print one line, naming the count
    /// and the first; one is said as it was; none says nothing.
    #[test]
    fn r_dir_19_refused_list_records_fold_into_one_line() {
        let refused: Vec<(String, String)> = (0..24).map(|i| (format!("r{i:02}"), "its signature does not verify".to_string())).collect();
        let line = refused_line(&refused).unwrap();
        assert!(!line.contains('\n'), "{line}");
        assert_eq!(line, "gruntas: 24 list records in the store don't open (the first: its signature does not verify)");
        assert!(!line.contains(';') && !line.contains("r00"), "no semicolon, no id");
        assert_eq!(refused_line(&refused[..1]).unwrap(), "gruntas: a list record in the store doesn't open (its signature does not verify)");
        assert_eq!(refused_line(&[]), None);
    }
}
