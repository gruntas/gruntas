//! The assistant's two records on every device (the assistant's spec, D3,
//! R-AST-3): read from the registry only when their revision changed,
//! opened and checked (`gruntas_client::assistant`), and written so that
//! two devices writing at once never lose one another's change.
//!
//! **Reading** (`Keeper::refresh`, at every presence refresh): each record
//! is asked for with the revision this device holds (`known`), so an
//! unchanged one costs no download. The assistant record must be signed by
//! one of the person's devices; the notebook by the designated device under
//! the current epoch, or, by the designated device itself and only until it
//! has written one under its own epoch, by the designation before it (D3:
//! the new writer adopts the previous notebook once, with its history,
//! follow-ups and ledger hash). A record at a revision lower than the
//! highest this device has accepted is refused. Each refusal is returned,
//! for host.log, once per revision.
//!
//! **Writing** (`Keeper::update_assistant`, `Keeper::update_notebook`): the
//! change is applied to the latest record, sealed one revision higher and
//! written against the revision read. When the record moved on meanwhile
//! the write conflicts; it is read again and the change applied again, up
//! to `ATTEMPTS` times, then reported.
//!
//! The highest revision accepted of each kind, and the epoch of the latest
//! notebook, are kept in gruntas's home (`SEEN_FILE`), so a restart does not
//! forget them.

use crate::daemon::registry::write_private_synced;
use gruntas_client::assistant::{self, AssistantRecord, Body, Fetched, Notebook, OpenRecord, Opened, PutError, RecordKind, RecordRefusal, RecordStore, Stored, StoreRefusal};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The file under gruntas's home the highest revisions seen are kept in.
pub const SEEN_FILE: &str = "assistant-records-seen.json";
/// How many times a write is tried against a record that keeps moving on.
pub const ATTEMPTS: usize = 3;

/// The registry, as one of the person's devices reaches it: signed calls
/// through `api` (`gruntas_api::Client::person_record`).
pub struct Registry<'a>(pub &'a gruntas_api::Client);

fn refusal(e: &gruntas_api::Error) -> StoreRefusal {
    StoreRefusal { code: e.code(), message: super::announce::words(e) }
}

impl RecordStore for Registry<'_> {
    fn put(&self, kind: RecordKind, sealed: &[u8], revision: u64, replaces: u64) -> Result<Stored, PutError> {
        match self.0.put_person_record(kind.wire(), sealed, revision, replaces) {
            Ok(r) => Ok(Stored { revision: r.revision, device: Some(r.device).filter(|d| !d.is_empty()), sealed: sealed.to_vec() }),
            Err(e) if e.code() == assistant::wire::CONFLICT => {
                let stored = e.body.get("details").and_then(|d| d.get("revision")).and_then(|r| r.as_u64());
                match stored {
                    Some(stored) => Err(PutError::Conflict { stored }),
                    None => Err(PutError::Refused(refusal(&e))),
                }
            }
            Err(e) => Err(PutError::Refused(refusal(&e))),
        }
    }

    fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
        match self.0.person_record(kind.wire(), Some(known)) {
            Ok(None) => Ok(Fetched::Unchanged),
            Ok(Some(r)) => Ok(Fetched::Record(Stored { revision: r.revision, device: Some(r.device).filter(|d| !d.is_empty()), sealed: r.sealed })),
            Err(e) if e.code() == assistant::wire::NONE => Ok(Fetched::Absent),
            Err(e) => Err(refusal(&e)),
        }
    }
}

/// Whom the records are read for: the person, their keys and the verified
/// device list.
pub struct Reader<'a> {
    pub person: &'a str,
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
}

/// Why a read or a write did not land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The registry refused the call, or it failed.
    Store(StoreRefusal),
    /// A record came and was refused (D3), at the revision the registry
    /// gave it.
    Refused { kind: RecordKind, revision: u64, why: RecordRefusal },
    /// The record kept moving on: `stored` is its revision at the last try.
    Conflict { kind: RecordKind, stored: u64 },
    /// This device may not write the notebook: it is not the designated
    /// device under the current epoch.
    NotWriter(String),
    /// The record could not be sealed: over a cap, or a part out of bounds.
    Unsealed(RecordRefusal),
}

impl Problem {
    pub fn code(&self) -> String {
        match self {
            Problem::Store(s) => s.code.clone(),
            Problem::Refused { why, .. } | Problem::Unsealed(why) => why.code().into(),
            Problem::Conflict { .. } => assistant::wire::CONFLICT.into(),
            Problem::NotWriter(_) => "not_the_writer".into(),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::Store(s) => write!(f, "the registry answered: {} ({})", s.message, s.code),
            Problem::Refused { kind, revision, why } => write!(f, "the {} record at revision {revision} was refused: {why} ({})", kind.wire(), why.code()),
            Problem::Conflict { kind, stored } => write!(f, "the {} record kept changing on another device (now revision {stored}); run the command again", kind.wire()),
            Problem::NotWriter(why) => write!(f, "this device does not write the notebook: {why}"),
            Problem::Unsealed(why) => write!(f, "{why} ({})", why.code()),
        }
    }
}

/// What this device has seen of the records, kept across restarts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    #[serde(default)]
    assistant: u64,
    #[serde(default)]
    notebook: u64,
    /// The epoch of the latest notebook accepted: once it is the
    /// designation's own, the previous designation's is never adopted again.
    #[serde(default)]
    notebook_epoch: u64,
}

impl Seen {
    fn max(self, o: Seen) -> Seen {
        Seen { assistant: self.assistant.max(o.assistant), notebook: self.notebook.max(o.notebook), notebook_epoch: self.notebook_epoch.max(o.notebook_epoch) }
    }
}

/// One record as this device holds it.
struct Slot<T> {
    held: Option<Opened<T>>,
    /// The revision to ask past: the held one, or a later one refused, so a
    /// refused record is not downloaded and logged again every refresh.
    asked: u64,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot { held: None, asked: 0 }
    }
}

impl<T> Slot<T> {
    fn revision(&self) -> u64 {
        self.held.as_ref().map_or(0, |o| o.revision)
    }
}

/// The two records as one device keeps them.
pub struct Keeper {
    device: DeviceId,
    home: Option<PathBuf>,
    seen: Seen,
    assistant: Slot<AssistantRecord>,
    notebook: Slot<Notebook>,
}

impl Keeper {
    /// The records as `device` keeps them, what it has seen read from
    /// `home`'s `SEEN_FILE` (none without a home: a test's, or a terminal's
    /// that has none).
    pub fn new(device: DeviceId, home: Option<PathBuf>) -> Keeper {
        let seen = home.as_deref().map(read_seen).unwrap_or_default();
        Keeper { device, home, seen, assistant: Slot::default(), notebook: Slot::default() }
    }

    /// The device it keeps them for.
    pub fn device(&self) -> DeviceId {
        self.device
    }

    /// The assistant record this device accepted last.
    pub fn assistant(&self) -> Option<&Opened<AssistantRecord>> {
        self.assistant.held.as_ref()
    }

    /// The notebook this device accepted last.
    pub fn notebook(&self) -> Option<&Opened<Notebook>> {
        self.notebook.held.as_ref()
    }

    /// Both records asked for (the notebook only once the assistant was
    /// ever on), each downloaded only when its revision changed. Answers
    /// what was refused or failed, for host.log.
    pub fn refresh(&mut self, store: &dyn RecordStore, r: &Reader<'_>) -> Vec<Problem> {
        let mut problems = Vec::new();
        match self.fetch_assistant(store, r) {
            Ok(true) => {
                // Judged again against the new record: a move changes who
                // writes the notebook.
                self.notebook = Slot::default();
            }
            Ok(false) => {}
            Err(p) => problems.push(p),
        }
        if self.assistant.held.as_ref().is_some_and(|a| a.record.designation.is_some())
            && let Err(p) = self.fetch_notebook(store, r)
        {
            problems.push(p);
        }
        problems
    }

    /// The assistant record changed by `change`, from a terminal (D3), at
    /// one revision above the latest: on a conflict, read again and changed
    /// again. Answers the revision written.
    pub fn update_assistant(&mut self, store: &dyn RecordStore, r: &Reader<'_>, signing: &SigningKey, mut change: impl FnMut(&mut AssistantRecord)) -> Result<u64, Problem> {
        let mut stored = 0;
        for _ in 0..ATTEMPTS {
            // A later revision refused before is read again, so its
            // refusal is what the write reports.
            self.assistant.asked = self.assistant.revision();
            if self.fetch_assistant(store, r)? {
                self.notebook = Slot::default();
            }
            let mut next = self.assistant.held.as_ref().map(|o| o.record.clone()).unwrap_or_default();
            change(&mut next);
            match self.write(store, r, signing, &next, self.assistant.revision()) {
                Ok(revision) => {
                    self.assistant = Slot { held: Some(Opened { record: next, revision, signer: self.device }), asked: revision };
                    self.notebook = Slot::default();
                    self.saw(|s| s.assistant = revision);
                    return Ok(revision);
                }
                Err(Written::Conflict(s)) => stored = s,
                Err(Written::Problem(p)) => return Err(p),
            }
        }
        Err(Problem::Conflict { kind: RecordKind::Assistant, stored })
    }

    /// The notebook changed by `change`, by the designated device (D3),
    /// written under the current epoch: a notebook adopted from the
    /// previous designation becomes this one's with it.
    pub fn update_notebook(&mut self, store: &dyn RecordStore, r: &Reader<'_>, signing: &SigningKey, mut change: impl FnMut(&mut Notebook)) -> Result<u64, Problem> {
        let mut stored = 0;
        for _ in 0..ATTEMPTS {
            if self.fetch_assistant(store, r)? {
                self.notebook = Slot::default();
            }
            let epoch = self.writer()?;
            self.notebook.asked = self.notebook.revision();
            self.fetch_notebook(store, r)?;
            let mut next = self.notebook.held.as_ref().map(|o| o.record.clone()).unwrap_or_default();
            change(&mut next);
            next.epoch = epoch;
            match self.write(store, r, signing, &next, self.notebook.revision()) {
                Ok(revision) => {
                    self.notebook = Slot { held: Some(Opened { record: next, revision, signer: self.device }), asked: revision };
                    self.saw(|s| {
                        s.notebook = revision;
                        s.notebook_epoch = s.notebook_epoch.max(epoch);
                    });
                    return Ok(revision);
                }
                Err(Written::Conflict(s)) => stored = s,
                Err(Written::Problem(p)) => return Err(p),
            }
        }
        Err(Problem::Conflict { kind: RecordKind::Notebook, stored })
    }

    /// The current epoch, if this device is the designated one.
    fn writer(&self) -> Result<u64, Problem> {
        let record = self.assistant.held.as_ref().map(|o| &o.record);
        match record.and_then(AssistantRecord::current) {
            None => Err(Problem::NotWriter("the assistant is off".into())),
            Some(d) if d.device != self.device.to_string() => Err(Problem::NotWriter(format!("the designated device is {}", d.device))),
            Some(d) => Ok(d.epoch),
        }
    }

    /// `body` sealed by this device at `replaces + 1` and written against
    /// `replaces`.
    fn write<T: Body>(&self, store: &dyn RecordStore, r: &Reader<'_>, signing: &SigningKey, body: &T, replaces: u64) -> Result<u64, Written> {
        let revision = replaces + 1;
        let sealed = assistant::seal_record(body, r.person, revision, &self.device, signing, r.keys, r.chain.generation()).map_err(|e| Written::Problem(Problem::Unsealed(e)))?;
        match store.put(T::KIND, &sealed, revision, replaces) {
            Ok(_) => Ok(revision),
            Err(PutError::Conflict { stored }) => Err(Written::Conflict(stored)),
            Err(PutError::Refused(s)) => Err(Written::Problem(Problem::Store(s))),
        }
    }

    /// The assistant record read past the one held: whether it changed.
    fn fetch_assistant(&mut self, store: &dyn RecordStore, r: &Reader<'_>) -> Result<bool, Problem> {
        let seen = self.seen.assistant;
        let Some(row) = fetch(&mut self.assistant, store, RecordKind::Assistant)? else { return Ok(false) };
        let opened = assistant::open_stored(&row, &reader(r, seen)).map_err(|why| Problem::Refused { kind: RecordKind::Assistant, revision: row.revision, why })?;
        let revision = opened.revision;
        self.assistant.held = Some(opened);
        self.saw(|s| s.assistant = s.assistant.max(revision));
        Ok(true)
    }

    /// The notebook read past the one held, judged against the assistant
    /// record held: written by its designated device, or adopted from the
    /// previous designation by that device until it writes its own.
    fn fetch_notebook(&mut self, store: &dyn RecordStore, r: &Reader<'_>) -> Result<(), Problem> {
        let seen = self.seen.notebook;
        let Some(record) = self.assistant.held.as_ref().map(|o| o.record.clone()) else { return Ok(()) };
        let adopting = record.current().is_some_and(|d| d.device == self.device.to_string() && self.seen.notebook_epoch < d.epoch);
        let Some(row) = fetch(&mut self.notebook, store, RecordKind::Notebook)? else { return Ok(()) };
        let opened = assistant::open_notebook(&row, &reader(r, seen), &record, adopting).map_err(|why| Problem::Refused { kind: RecordKind::Notebook, revision: row.revision, why })?;
        let (revision, epoch) = (opened.revision, opened.record.epoch);
        self.notebook.held = Some(opened);
        self.saw(|s| {
            s.notebook = s.notebook.max(revision);
            s.notebook_epoch = s.notebook_epoch.max(epoch);
        });
        Ok(())
    }

    /// `seen` changed by `f`, and kept: merged with the file's, which
    /// another process of this device (a terminal's command) may have
    /// raised meanwhile.
    fn saw(&mut self, f: impl FnOnce(&mut Seen)) {
        f(&mut self.seen);
        let Some(home) = &self.home else { return };
        self.seen = self.seen.max(read_seen(home));
        if let Ok(json) = serde_json::to_vec(&self.seen)
            && let Err(e) = write_private_synced(home, SEEN_FILE, &json)
        {
            eprintln!("gruntas: the assistant's records' revisions could not be kept in {}: {e}", home.display());
        }
    }
}

/// How a write ended other than stored.
enum Written {
    Conflict(u64),
    Problem(Problem),
}

/// The record of `slot`'s kind if the registry holds one past the revision
/// asked; `asked` moves past it either way, so a refused one is not fetched
/// again until it changes.
fn fetch<T>(slot: &mut Slot<T>, store: &dyn RecordStore, kind: RecordKind) -> Result<Option<Stored>, Problem> {
    match store.get(kind, slot.asked).map_err(Problem::Store)? {
        Fetched::Unchanged | Fetched::Absent => Ok(None),
        Fetched::Record(row) => {
            slot.asked = slot.asked.max(row.revision);
            Ok(Some(row))
        }
    }
}

fn reader<'a>(r: &Reader<'a>, seen: u64) -> OpenRecord<'a> {
    OpenRecord { person: r.person, keys: r.keys, chain: r.chain, seen: (seen > 0).then_some(seen) }
}

fn read_seen(home: &std::path::Path) -> Seen {
    std::fs::read(home.join(SEEN_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
