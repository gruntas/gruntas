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
//! A record refused because a device on the list that may not write it
//! signed it (the previous writer, writing on after a move) is written
//! over from the record held; any other refusal is reported.
//!
//! The highest revision accepted of each kind, and the epoch of the latest
//! notebook, are kept in gruntas's home (`SEEN_FILE`), so a restart does not
//! forget them; so is the last record accepted of each kind, sealed as it
//! came, and opened again at the first call after a start.

use crate::daemon::registry::write_private_synced;
use gruntas_client::approval::Pin;
use gruntas_client::assistant::attributed::{self, AttributedRecord, Floors, Followed, WriteError};
use gruntas_client::assistant::{
    self, AssistantRecord, Body, Fetched, Notebook, OpenRecord, Opened, PutError, RecordKind,
    RecordRefusal, RecordStore, StoreRefusal, Stored,
};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The file under gruntas's home the highest revisions seen are kept in.
pub const SEEN_FILE: &str = "assistant-records-seen.json";
/// How many times a write is tried against a record that keeps moving on.
pub const ATTEMPTS: usize = 3;
/// The highest revision the registry stores: whole numbers a JSON client
/// reads back exactly.
pub const MOST_REVISION: u64 = (1 << 53) - 1;
/// How far above what this device has seen a refused record's revision may
/// be for a write to go over it: the registry's word for that revision is
/// all there is, so a registry cannot push a record to the highest
/// revision, where no write would land again.
pub const OVER_WINDOW: u64 = 1 << 20;

/// The registry, as one of the person's devices reaches it: signed calls
/// through `api` (`gruntas_api::Client::person_record`).
pub struct Registry<'a>(pub &'a gruntas_api::Client);

fn refusal(e: &gruntas_api::Error) -> StoreRefusal {
    StoreRefusal {
        code: e.code(),
        message: super::announce::words(e),
    }
}

impl RecordStore for Registry<'_> {
    fn put(
        &self,
        kind: RecordKind,
        sealed: &[u8],
        revision: u64,
        replaces: u64,
    ) -> Result<Stored, PutError> {
        match self
            .0
            .put_person_record(kind.wire(), sealed, revision, replaces)
        {
            Ok(r) => Ok(Stored {
                revision: r.revision,
                device: Some(r.device).filter(|d| !d.is_empty()),
                sealed: sealed.to_vec(),
            }),
            Err(e) if e.code() == assistant::wire::CONFLICT => {
                let stored = e
                    .body
                    .get("details")
                    .and_then(|d| d.get("revision"))
                    .and_then(|r| r.as_u64());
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
            Ok(Some(r)) => Ok(Fetched::Record(Stored {
                revision: r.revision,
                device: Some(r.device).filter(|d| !d.is_empty()),
                sealed: r.sealed,
            })),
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
    Refused {
        kind: RecordKind,
        revision: u64,
        why: RecordRefusal,
    },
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
            Problem::Refused {
                kind,
                revision,
                why,
            } => write!(
                f,
                "the {} record at revision {revision} was refused: {why} ({})",
                kind.wire(),
                why.code()
            ),
            Problem::Conflict { kind, stored } => write!(
                f,
                "the {} record kept changing on another device (now revision {stored}); run the command again",
                kind.wire()
            ),
            Problem::NotWriter(why) => write!(f, "this device does not write the notebook: {why}"),
            Problem::Unsealed(why) => write!(f, "{why} ({})", why.code()),
        }
    }
}

/// What this device has seen of the person's records, kept across
/// restarts: for one person and device, so another account signed in here,
/// or the device set up again, starts afresh.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seen {
    #[serde(default)]
    person: String,
    #[serde(default)]
    device: String,
    #[serde(default)]
    assistant: u64,
    #[serde(default)]
    notebook: u64,
    /// The epoch of the latest notebook accepted: once it is the
    /// designation's own, the previous designation's is never adopted again.
    #[serde(default)]
    notebook_epoch: u64,
    /// The highest assistant record epoch accepted: a record below it is
    /// refused (an `off` undone, Telegram spec D14).
    #[serde(default)]
    assistant_epoch: u64,
    /// The highest attributed assistant record revision accepted (0:
    /// none): from the first, the old kind is never read again, and the
    /// attributed record is held to this floor, its own, since an old kind
    /// written past it by an older release must not hide it.
    #[serde(default)]
    assistant_v2: u64,
    /// The rule entries seen deleted and the designation accepted, against
    /// an entry a machine signed before being put back (Telegram spec D14).
    #[serde(default)]
    floors: Floors,
}

impl Seen {
    /// The assistant record's revision floor: the attributed record's once
    /// one was accepted, else the old kind's.
    fn floor(&self) -> u64 {
        if self.assistant_v2 > 0 {
            self.assistant_v2
        } else {
            self.assistant
        }
    }

    fn of(person: &str, device: &DeviceId) -> Seen {
        Seen {
            person: person.into(),
            device: device.to_string(),
            ..Seen::default()
        }
    }

    /// The highest of each, when `o` is the same person's and device's.
    fn merge(&mut self, o: &Seen) {
        if (&o.person, &o.device) == (&self.person, &self.device) {
            self.assistant = self.assistant.max(o.assistant);
            self.notebook = self.notebook.max(o.notebook);
            self.notebook_epoch = self.notebook_epoch.max(o.notebook_epoch);
            self.assistant_epoch = self.assistant_epoch.max(o.assistant_epoch);
            self.assistant_v2 = self.assistant_v2.max(o.assistant_v2);
            self.floors.merge(&o.floors);
        }
    }
}

/// One record as this device holds it.
struct Slot<T> {
    held: Option<Opened<T>>,
    /// The revision to ask past: the held one, or a later one refused, so a
    /// refused record is not downloaded and logged again every refresh. Put
    /// back to the held one when the device list moves, since a signer this
    /// device did not know yet may be on it now.
    asked: u64,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot {
            held: None,
            asked: 0,
        }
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
    /// The device list's head the records were last judged under.
    list: Option<[u8; 32]>,
    /// Whose records kept in `home` were read back, at the first call.
    loaded: bool,
    /// The assistant record as this device follows it: from the
    /// attributed record (`assistantV2`), else, while none was written,
    /// the old kind's. `asked` serves both kinds: their revisions run on
    /// from one to the other.
    assistant: Slot<AssistantRecord>,
    /// The attributed record held, as written: every entry, those this
    /// machine does not count too. None while the old kind's is held.
    written: Option<AttributedRecord>,
    /// The approval keys pinned in `home`'s config the records were last
    /// judged under (Telegram spec D14).
    pins: Vec<Pin>,
    notebook: Slot<Notebook>,
}

impl Keeper {
    /// The records as `device` keeps them, what it has seen read from
    /// `home`'s `SEEN_FILE` (none without a home: a test's, or a terminal's
    /// that has none).
    pub fn new(device: DeviceId, home: Option<PathBuf>) -> Keeper {
        Keeper {
            device,
            home,
            seen: Seen::default(),
            list: None,
            loaded: false,
            assistant: Slot::default(),
            written: None,
            pins: Vec::new(),
            notebook: Slot::default(),
        }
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
        self.judged_under(r);
        if let Err(p) = self.fetch_assistant(store, r) {
            problems.push(p);
        }
        if self
            .assistant
            .held
            .as_ref()
            .is_some_and(|a| a.record.designation.is_some())
            && let Err(p) = self.fetch_notebook(store, r)
        {
            problems.push(p);
        }
        problems
    }

    /// The assistant record changed by `change`, from a terminal (D3), at
    /// one revision above the latest, written as the attributed record
    /// (`attributed::write`, Telegram spec D14): on a conflict, read again
    /// and changed again. Answers the revision written.
    pub fn update_assistant(
        &mut self,
        store: &dyn RecordStore,
        r: &Reader<'_>,
        signing: &SigningKey,
        mut change: impl FnMut(&mut AssistantRecord),
    ) -> Result<u64, Problem> {
        let mut stored = 0;
        self.judged_under(r);
        for _ in 0..ATTEMPTS {
            // A later revision refused before is read again.
            self.assistant.asked = self.assistant.revision();
            let fetched = self.fetch_assistant(store, r);
            let replaces = over(
                fetched,
                self.assistant.held.as_ref().map(|o| o.revision),
                self.seen.floor(),
                r,
            )?;
            let before = self.assistant.held.as_ref().map(|o| Followed {
                opened: Opened {
                    revision: if self.written.is_some() {
                        replaces
                    } else {
                        o.revision
                    },
                    ..o.clone()
                },
                written: self.written.clone(),
            });
            let mut next = before
                .as_ref()
                .map(|f| f.opened.record.clone())
                .unwrap_or_default();
            change(&mut next);
            let seen = self.seen.clone();
            let at = reader(
                r,
                seen.floor(),
                seen.assistant_epoch,
                &self.pins,
                &seen.floors,
            );
            match attributed::write(
                store,
                &at,
                &self.device,
                signing,
                before.as_ref(),
                &next,
                seen.floor(),
            ) {
                Ok(wrote) => {
                    let revision = wrote.followed.opened.revision;
                    self.keep(r, RecordKind::AssistantV2, revision, &wrote.sealed);
                    self.hold(r, wrote.followed);
                    return Ok(revision);
                }
                Err(WriteError::Conflict { stored: s }) => stored = s,
                Err(WriteError::Store(s)) => return Err(Problem::Store(s)),
                Err(WriteError::Record(e)) => return Err(Problem::Unsealed(e)),
            }
        }
        Err(Problem::Conflict {
            kind: RecordKind::AssistantV2,
            stored,
        })
    }

    /// The notebook changed by `change`, by the designated device (D3),
    /// written under the current epoch: a notebook adopted from the
    /// previous designation becomes this one's with it.
    pub fn update_notebook(
        &mut self,
        store: &dyn RecordStore,
        r: &Reader<'_>,
        signing: &SigningKey,
        mut change: impl FnMut(&mut Notebook),
    ) -> Result<u64, Problem> {
        let mut stored = 0;
        self.judged_under(r);
        for _ in 0..ATTEMPTS {
            self.assistant.asked = self.assistant.revision();
            self.fetch_assistant(store, r)?;
            let epoch = self.writer()?;
            self.notebook.asked = self.notebook.revision();
            let fetched = self.fetch_notebook(store, r);
            let replaces = over(
                fetched,
                self.notebook.held.as_ref().map(|o| o.revision),
                self.seen.notebook,
                r,
            )?;
            let mut next = self
                .notebook
                .held
                .as_ref()
                .map(|o| o.record.clone())
                .unwrap_or_default();
            change(&mut next);
            next.epoch = epoch;
            match self.write(store, r, signing, &next, replaces, self.seen.notebook) {
                Ok((revision, sealed)) => {
                    self.keep(r, RecordKind::Notebook, revision, &sealed);
                    self.notebook = Slot {
                        held: Some(Opened {
                            record: next,
                            revision,
                            signer: self.device,
                        }),
                        asked: revision,
                    };
                    self.saw(r, |s| {
                        s.notebook = s.notebook.max(revision);
                        s.notebook_epoch = s.notebook_epoch.max(epoch);
                    });
                    return Ok(revision);
                }
                Err(Written::Conflict(s)) => stored = s,
                Err(Written::Problem(p)) => return Err(p),
            }
        }
        Err(Problem::Conflict {
            kind: RecordKind::Notebook,
            stored,
        })
    }

    /// The current epoch, if this device is the designated one.
    fn writer(&self) -> Result<u64, Problem> {
        let record = self.assistant.held.as_ref().map(|o| &o.record);
        match record.and_then(AssistantRecord::current) {
            None => Err(Problem::NotWriter("the assistant is off".into())),
            Some(d) if d.device != self.device.to_string() => Err(Problem::NotWriter(format!(
                "the designated device is {}",
                d.device
            ))),
            Some(d) => Ok(d.epoch),
        }
    }

    /// `body` sealed by this device one revision above both `replaces` and
    /// `seen` (so every device, this one included, takes it) and written
    /// against `replaces`.
    fn write<T: Body>(
        &self,
        store: &dyn RecordStore,
        r: &Reader<'_>,
        signing: &SigningKey,
        body: &T,
        replaces: u64,
        seen: u64,
    ) -> Result<(u64, Vec<u8>), Written> {
        let revision = replaces.max(seen) + 1;
        if revision > MOST_REVISION {
            return Err(Written::Problem(Problem::Store(StoreRefusal {
                code: assistant::wire::INVALID.into(),
                message: format!(
                    "the {} record is at the highest revision the registry stores",
                    T::KIND.wire()
                ),
            })));
        }
        let sealed = assistant::seal_record(
            body,
            r.person,
            revision,
            &self.device,
            signing,
            r.keys,
            r.chain.generation(),
        )
        .map_err(|e| Written::Problem(Problem::Unsealed(e)))?;
        match store.put(T::KIND, &sealed, revision, replaces) {
            Ok(_) => Ok((revision, sealed)),
            Err(PutError::Conflict { stored }) => Err(Written::Conflict(stored)),
            Err(PutError::Refused(s)) => Err(Written::Problem(Problem::Store(s))),
        }
    }

    /// The assistant record read past the one held: the attributed one,
    /// else, while none was ever written, the old kind's (Telegram spec
    /// D14), held to the revision and the epoch this device accepted.
    fn fetch_assistant(&mut self, store: &dyn RecordStore, r: &Reader<'_>) -> Result<(), Problem> {
        let asked = self.assistant.asked;
        let v2 = self.seen_now(r).assistant_v2 > 0;
        // Until one is accepted, the attributed record is asked for
        // whatever its revision and taken above none: the two kinds'
        // revisions run on from one to the other, and an old kind written
        // past it (a race with an older release's write) must not hide it.
        let asked_v2 = if self.written.is_some() { asked } else { 0 };
        let (kind, row) = match store
            .get(RecordKind::AssistantV2, asked_v2)
            .map_err(Problem::Store)?
        {
            Fetched::Record(row) => (RecordKind::AssistantV2, row),
            Fetched::Unchanged => return Ok(()),
            // Once one was accepted, never back to the old kind.
            Fetched::Absent if v2 || self.written.is_some() => return Ok(()),
            Fetched::Absent => match store
                .get(RecordKind::Assistant, asked)
                .map_err(Problem::Store)?
            {
                Fetched::Record(row) => (RecordKind::Assistant, row),
                Fetched::Unchanged | Fetched::Absent => return Ok(()),
            },
        };
        // Past what the registry stores, and past where `+ 1` is safe.
        if row.revision > MOST_REVISION {
            self.assistant.asked = MOST_REVISION;
            return Err(Problem::Refused {
                kind,
                revision: row.revision,
                why: RecordRefusal::Unreadable(format!("its revision is past {MOST_REVISION}")),
            });
        }
        self.assistant.asked = asked.max(row.revision);
        let seen = self.seen_now(r).clone();
        let floor = if kind == RecordKind::AssistantV2 {
            seen.assistant_v2
        } else {
            seen.assistant
        };
        let at = reader(r, floor, seen.assistant_epoch, &self.pins, &seen.floors);
        let opened = match kind {
            RecordKind::AssistantV2 => attributed::open_attributed(&row, &at),
            _ => attributed::open_old(&row, &at),
        };
        let followed = opened.map_err(|why| Problem::Refused {
            kind,
            revision: row.revision,
            why,
        })?;
        self.keep(r, kind, followed.opened.revision, &row.sealed);
        self.hold(r, followed);
        Ok(())
    }

    /// `f` held as the assistant record this device follows, and seen.
    fn hold(&mut self, r: &Reader<'_>, f: Followed) {
        let (revision, epoch) = (f.opened.revision, f.opened.record.epoch);
        let was_old = self.written.is_none();
        // The rule entries the record held dropped, and its designation:
        // never counted again if put back (D14).
        let mut floors = Floors::default();
        if let Some(next) = &f.written {
            floors.accepted(self.written.as_ref(), next, &f.opened.record);
        }
        self.written = f.written;
        let was = self.assistant.held.replace(f.opened);
        self.assistant.asked = self.assistant.asked.max(revision);
        self.moved(was.as_ref());
        let v2 = self.written.is_some();
        // From the old kind to the attributed one: asked from its own
        // revision, below the old kind's when an older release wrote on.
        if v2 && was_old {
            self.assistant.asked = revision;
        }
        self.saw(r, |s| {
            s.assistant = s.assistant.max(revision);
            s.assistant_epoch = s.assistant_epoch.max(epoch);
            if v2 {
                s.assistant_v2 = s.assistant_v2.max(revision);
            }
            s.floors.merge(&floors);
        });
    }

    /// The notebook judged again, from the registry, when the assistant
    /// record that held it is no longer `was` in who writes it: a move, an
    /// `off`, an `on`.
    fn moved(&mut self, was: Option<&Opened<AssistantRecord>>) {
        // Who writes it, and whose it may adopt: not the lease, the reach
        // or the brief's time.
        let writer = |o: &Opened<AssistantRecord>| {
            (
                o.record.epoch,
                o.record
                    .designation
                    .as_ref()
                    .map(|d| (d.device.clone(), d.epoch, d.previous.clone())),
            )
        };
        if was.map(writer) != self.assistant.held.as_ref().map(writer) {
            self.notebook = Slot::default();
        }
    }

    /// The records judged under `r`'s device list: when it moved since,
    /// a record refused may be signed by a device it now lists, so it is
    /// asked for again.
    fn judged_under(&mut self, r: &Reader<'_>) {
        let pins = self
            .home
            .as_deref()
            .map_or_else(Vec::new, super::remote::pins_in);
        let pinned = pins != self.pins;
        self.pins = pins;
        self.load(r);
        let head = r.chain.head().hash;
        if self.list != Some(head) || pinned {
            self.list = Some(head);
            // The record held is counted again under the new list and pins
            // (an entry of a device removed, or of a key unpinned, stops
            // counting): asked for from the start.
            self.assistant.asked = 0;
            self.notebook.asked = self.notebook.revision();
        }
    }

    /// The notebook read past the one held, judged against the assistant
    /// record held: written by its designated device, or adopted from the
    /// previous designation by that device until it writes its own.
    fn fetch_notebook(&mut self, store: &dyn RecordStore, r: &Reader<'_>) -> Result<(), Problem> {
        let Some(record) = self.assistant.held.as_ref().map(|o| o.record.clone()) else {
            return Ok(());
        };
        let Some(row) = fetch(&mut self.notebook, store, RecordKind::Notebook)? else {
            return Ok(());
        };
        let Seen {
            notebook: seen,
            notebook_epoch,
            ..
        } = *self.seen_now(r);
        let adopting = record
            .current()
            .is_some_and(|d| d.device == self.device.to_string() && notebook_epoch < d.epoch);
        let opened = assistant::open_notebook(
            &row,
            &reader(r, seen, 0, &[], Floors::NONE),
            &record,
            adopting,
        )
        .map_err(|why| Problem::Refused {
            kind: RecordKind::Notebook,
            revision: row.revision,
            why,
        })?;
        let (revision, epoch) = (opened.revision, opened.record.epoch);
        self.keep(r, RecordKind::Notebook, revision, &row.sealed);
        self.notebook.held = Some(opened);
        self.saw(r, |s| {
            s.notebook = s.notebook.max(revision);
            s.notebook_epoch = s.notebook_epoch.max(epoch);
        });
        Ok(())
    }

    /// The records last accepted, read back from `home` (sealed, as they
    /// came) and opened again, once: so a restart holds what it held, and
    /// the designated device can still write over a stale writer's
    /// notebook. One that no longer opens is left.
    fn load(&mut self, r: &Reader<'_>) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let Some(home) = self.home.clone() else {
            return;
        };
        let seen = self.seen_now(r).clone();
        let kept = |kind: RecordKind| -> Option<Stored> {
            let k: Kept =
                serde_json::from_slice(&std::fs::read(home.join(kept_file(kind))).ok()?).ok()?;
            ((k.person.as_str(), k.device.as_str()) == (r.person, self.device.to_string().as_str()))
                .then_some(Stored {
                    revision: k.revision,
                    device: None,
                    sealed: gruntas_client::e2e::unhex(&k.sealed)?,
                })
        };
        let followed = match kept(RecordKind::AssistantV2) {
            Some(row) => attributed::open_attributed(
                &row,
                &reader(
                    r,
                    seen.assistant_v2,
                    seen.assistant_epoch,
                    &self.pins,
                    &seen.floors,
                ),
            )
            .ok(),
            None => kept(RecordKind::Assistant).and_then(|row| {
                attributed::open_old(
                    &row,
                    &reader(
                        r,
                        seen.assistant,
                        seen.assistant_epoch,
                        &self.pins,
                        &seen.floors,
                    ),
                )
                .ok()
            }),
        };
        if let Some(f) = followed {
            self.assistant = Slot {
                asked: f.opened.revision,
                held: Some(f.opened),
            };
            self.written = f.written;
        }
        let Some(record) = self.assistant.held.as_ref().map(|o| o.record.clone()) else {
            return;
        };
        let adopting = record
            .current()
            .is_some_and(|d| d.device == self.device.to_string() && seen.notebook_epoch < d.epoch);
        if let Some(row) = kept(RecordKind::Notebook)
            && let Ok(opened) = assistant::open_notebook(
                &row,
                &reader(r, seen.notebook, 0, &[], Floors::NONE),
                &record,
                adopting,
            )
        {
            self.notebook = Slot {
                asked: opened.revision,
                held: Some(opened),
            };
        }
    }

    /// `sealed`, the record of `kind` at `revision` just accepted, kept in
    /// `home` for `load`.
    fn keep(&self, r: &Reader<'_>, kind: RecordKind, revision: u64, sealed: &[u8]) {
        let Some(home) = &self.home else { return };
        let k = Kept {
            person: r.person.into(),
            device: self.device.to_string(),
            revision,
            sealed: gruntas_client::e2e::hex(sealed),
        };
        if let Ok(json) = serde_json::to_vec(&k)
            && let Err(e) = write_private_synced(home, &kept_file(kind), &json)
        {
            eprintln!(
                "gruntas: the assistant's {} record could not be kept in {}: {e}",
                kind.wire(),
                home.display()
            );
        }
    }

    /// What this device has seen of `r`'s person, the file's included,
    /// which another process of this device (a terminal's command) may have
    /// raised since.
    fn seen_now(&mut self, r: &Reader<'_>) -> &Seen {
        if (self.seen.person.as_str(), self.seen.device.as_str())
            != (r.person, self.device.to_string().as_str())
        {
            self.seen = Seen::of(r.person, &self.device);
        }
        if let Some(home) = &self.home {
            self.seen.merge(&read_seen(home));
        }
        &self.seen
    }

    /// `seen` changed by `f`, and kept, merged with the file's.
    fn saw(&mut self, r: &Reader<'_>, f: impl FnOnce(&mut Seen)) {
        self.seen_now(r);
        f(&mut self.seen);
        let Some(home) = &self.home else { return };
        if let Ok(json) = serde_json::to_vec(&self.seen)
            && let Err(e) = write_private_synced(home, SEEN_FILE, &json)
        {
            eprintln!(
                "gruntas: the assistant's records' revisions could not be kept in {}: {e}",
                home.display()
            );
        }
    }
}

/// What a write replaces, from the read before it: the record held, or a
/// later one signed by a device on this device's list that may not write
/// it (the previous writer, after a move, writing on under its old epoch)
/// or whose signature does not verify, written over from the one held.
/// Any other refusal may be this device's to mend (a list or keys behind,
/// an older build) and is reported, as is one with nothing held to write
/// over it from.
/// The refused revision is taken only within `OVER_WINDOW` of what this
/// device has held or seen.
fn over(
    fetched: Result<(), Problem>,
    held: Option<u64>,
    seen: u64,
    r: &Reader<'_>,
) -> Result<u64, Problem> {
    let Some(held) = held else {
        return fetched.map(|()| 0);
    };
    match fetched {
        Ok(()) => Ok(held),
        Err(Problem::Refused {
            revision,
            why: RecordRefusal::WrongSigner { signer, .. },
            ..
        }) if revision <= held.max(seen).saturating_add(OVER_WINDOW)
            && r.chain
                .devices()
                .iter()
                .any(|d| d.id().to_string() == signer) =>
        {
            Ok(revision)
        }
        Err(p) => Err(p),
    }
}

/// A record as `Keeper::keep` keeps it: sealed, for one person and device.
#[derive(Serialize, Deserialize)]
struct Kept {
    person: String,
    device: String,
    revision: u64,
    /// The sealed bytes, hex.
    sealed: String,
}

fn kept_file(kind: RecordKind) -> String {
    format!("assistant-{}-record.json", kind.wire())
}

/// How a write ended other than stored.
enum Written {
    Conflict(u64),
    Problem(Problem),
}

/// The record of `slot`'s kind if the registry holds one past the revision
/// asked; `asked` moves past it either way, so a refused one is not fetched
/// again until it changes.
fn fetch<T>(
    slot: &mut Slot<T>,
    store: &dyn RecordStore,
    kind: RecordKind,
) -> Result<Option<Stored>, Problem> {
    match store.get(kind, slot.asked).map_err(Problem::Store)? {
        Fetched::Unchanged | Fetched::Absent => Ok(None),
        // Past what the registry stores, and past where `+ 1` is safe.
        Fetched::Record(row) if row.revision > MOST_REVISION => {
            // Not asked past again: no record is above it.
            slot.asked = MOST_REVISION;
            Err(Problem::Refused {
                kind,
                revision: row.revision,
                why: RecordRefusal::Unreadable(format!("its revision is past {MOST_REVISION}")),
            })
        }
        Fetched::Record(row) => {
            slot.asked = slot.asked.max(row.revision);
            Ok(Some(row))
        }
    }
}

fn reader<'a>(
    r: &Reader<'a>,
    seen: u64,
    epoch: u64,
    pins: &'a [Pin],
    floors: &'a Floors,
) -> OpenRecord<'a> {
    OpenRecord {
        person: r.person,
        keys: r.keys,
        chain: r.chain,
        seen: (seen > 0).then_some(seen),
        pins,
        epoch,
        attributed: false,
        floors,
    }
}

/// The highest assistant record revision `device` accepted for `person`,
/// as kept in `home`'s `SEEN_FILE`: the floor a terminal holds a record it
/// reads to, so it never builds on one the registry rolled back.
pub fn seen_assistant(home: &std::path::Path, person: &str, device: &DeviceId) -> u64 {
    let mut seen = Seen::of(person, device);
    seen.merge(&read_seen(home));
    seen.floor()
}

/// Whether `device` accepted an attributed assistant record for `person`
/// (`OpenRecord::attributed`): from then on the old kind is never read.
pub fn seen_attributed(home: &std::path::Path, person: &str, device: &DeviceId) -> bool {
    let mut seen = Seen::of(person, device);
    seen.merge(&read_seen(home));
    seen.assistant_v2 > 0
}

/// What `device` keeps for `person` against an entry a machine signed
/// before being put back (`attributed::Floors`), kept as
/// `seen_assistant`'s: the floors a record read here is held to.
pub fn seen_floors(home: &std::path::Path, person: &str, device: &DeviceId) -> Floors {
    let mut seen = Seen::of(person, device);
    seen.merge(&read_seen(home));
    seen.floors
}

/// The highest assistant record epoch `device` accepted for `person`, kept
/// as `seen_assistant`'s: the floor a record read here is held to, so no
/// writer undoes an `off` (Telegram spec D14).
pub fn seen_assistant_epoch(home: &std::path::Path, person: &str, device: &DeviceId) -> u64 {
    let mut seen = Seen::of(person, device);
    seen.merge(&read_seen(home));
    seen.assistant_epoch
}

/// The highest notebook revision `device` accepted for `person`, kept as
/// `seen_assistant`'s: the floor a terminal reads the notebook to.
pub fn seen_notebook(home: &std::path::Path, person: &str, device: &DeviceId) -> u64 {
    let mut seen = Seen::of(person, device);
    seen.merge(&read_seen(home));
    seen.notebook
}

fn read_seen(home: &std::path::Path) -> Seen {
    std::fs::read(home.join(SEEN_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
