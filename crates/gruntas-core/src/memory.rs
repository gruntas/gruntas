//! The person's memory (the memory spec, D1, D2, D6, D7, D11; R-MEM-1,
//! R-MEM-2, R-MEM-3, R-MEM-12, R-MEM-13, R-MEM-15 to R-MEM-17): one sealed,
//! signed person record holding every list of notes, the rules a note and
//! a list are held to, and its sync.
//!
//! A **note** is one line: what was decided and why, with an id and the
//! time it was saved (`Note`). Notes sit in one list per project, keyed by
//! the project's stable identity (its id origin, or `local:<id>`), and in
//! one list that applies everywhere (`Scope`). A list holds at most
//! `MAX_LIST` bytes as loaded (`Note::line`, one per line), and the record
//! seals within the `MAX_SEALED` bytes a person record takes; a change past
//! either is refused naming the ways to make room, and nothing already
//! saved is dropped (R-MEM-3). Notes do not expire (D11).
//!
//! **The record** (`Memory`) is a person record of kind `memory`
//! (`assistant::RecordKind::Memory`), built as the machine names record is
//! (`machine_names`): sealed to the person's devices under the user key
//! (`e2e::Label::Memory`, bound to the person), padded to a multiple of
//! `store::PAD_UNIT`, signed inside the seal by the device that wrote it
//! over its revision, the SHA-256 of the sealed revision it replaces, the
//! signer, the person and its body (`signed_message`). A write names the
//! revision it replaces; a conflict reads again and applies the change
//! again, once (`write`, R-MEM-13). A reader holds it to its pin
//! (`store::Pin`): a rollback, a fork or a broken chain is refused and the
//! last good copy kept (R-MEM-16). The registry sees only the person
//! record's envelope: kind, revision, writing device and sealed size
//! (R-MEM-17). It is never the assistant's record.
//!
//! **A removed device** (R-MEM-15). The next device on the list that
//! refreshes (`refresh`) seals the record again under the new generation:
//! the removed device holds no key to it. A record the removed device
//! wrote last, that this device never read, is written over with what
//! this device holds. And a device whose copy predates the removal (sealed
//! under an older generation) merges that copy into what it reads
//! (`Memory::merge`) before it writes: a note any remaining device had read
//! is never lost to another's rewrap, and one forgotten stays forgotten
//! (`Memory::forgotten`).

use crate::assistant::{Fetched, MAX_SEALED, PutError, RecordKind, RecordStore, StoreRefusal, Stored};
use crate::device_chain::{Kind as DeviceKind, refused_in_name};
use crate::e2e::{self, DeviceId, Label, StoreSignature};
use crate::store::{PAD_UNIT, Pin, Reader, Refusal, Writer, sealed_hash};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// A note's text, in characters (R-MEM-1).
pub const MAX_TEXT: usize = 300;
/// A list, in bytes as loaded (R-MEM-3): its notes' `Note::line`s, one per
/// line.
pub const MAX_LIST: usize = 8 * 1024;
/// The forgotten ids the record keeps, the oldest dropped past it.
pub const MAX_FORGOTTEN: usize = 512;
/// A note id's length: lowercase hex.
pub const ID_LEN: usize = 8;
/// The record format this build writes and reads.
pub const FORMAT: u32 = 1;
/// The memory record's tag in its signature, apart from every store `Kind`
/// (1–10), the id key record's (0x20) and the names record's (0x21).
const MEMORY_TAG: u8 = 0x22;

/// The whole record: the everywhere list, each project's by its key, and
/// the ids forgotten.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub everywhere: Vec<Note>,
    /// By the project's stable key (its id origin, or `local:<id>`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, Vec<Note>>,
    /// The ids of notes forgotten, oldest first, at most `MAX_FORGOTTEN`: a
    /// copy from before a removal merged in (`merge`) never brings one back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forgotten: Vec<String>,
}

/// One note (R-MEM-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// `ID_LEN` lowercase hex characters (`new_id`).
    pub id: String,
    /// One line, 1–`MAX_TEXT` characters.
    pub text: String,
    /// When it was saved, or last replaced: RFC 3339, UTC.
    pub saved: String,
}

impl Note {
    /// The day it was saved, `YYYY-MM-DD`.
    pub fn date(&self) -> &str {
        self.saved.get(..10).unwrap_or(&self.saved)
    }

    /// The note as a list is loaded and printed: `<id> <date> <text>`.
    pub fn line(&self) -> String {
        format!("{} {} {}", self.id, self.date(), self.text)
    }
}

/// Which list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    /// The list that applies to every project.
    Everywhere,
    /// A project's, by its stable key.
    Project { key: String },
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::Everywhere => f.write_str("the everywhere list"),
            Scope::Project { key } => write!(f, "the list of {key}"),
        }
    }
}

/// A change to the memory (the memory spec, D4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Change {
    /// A new note in `scope`, under `id` (`new_id`): kept across a retry.
    Add { scope: Scope, id: String, text: String },
    /// The note `id`'s text replaced, in its list.
    Replace { id: String, text: String },
    /// The note `id` removed.
    Forget { id: String },
}

/// A change made: the note it added, replaced or forgot, and the one it
/// replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub change: Change,
    pub scope: Scope,
    pub note: Note,
    pub before: Option<Note>,
}

/// A fresh note id: `ID_LEN` lowercase hex characters, at random.
pub fn new_id() -> String {
    let mut b = [0u8; ID_LEN / 2];
    getrandom::fill(&mut b).expect("the operating system's random number generator failed");
    e2e::hex(&b)
}

/// Why a change was refused, each with its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryRefusal {
    /// Not 1–`MAX_TEXT` characters.
    Length { chars: usize },
    /// A line break, a control, bidirectional or invisible character.
    Character,
    /// The list would pass `MAX_LIST` bytes as loaded.
    ListFull { scope: Scope, bytes: usize },
    /// The record would seal past `MAX_SEALED` bytes.
    RecordFull { bytes: usize },
    /// No note has that id.
    UnknownNote { id: String },
    /// A note has that id already, or it is no note id.
    BadId { id: String },
    /// A project list with no key.
    NoProject,
}

/// What every refusal for room says after its reason (R-MEM-3).
const MAKE_ROOM: &str = "Make room first: replace a note with a shorter one, merge two notes into one, or forget one no longer needed; then save again.";

impl MemoryRefusal {
    /// A stable code, for JSON.
    pub fn code(&self) -> &'static str {
        match self {
            MemoryRefusal::Length { .. } => "note_length",
            MemoryRefusal::Character => "note_character",
            MemoryRefusal::ListFull { .. } => "list_full",
            MemoryRefusal::RecordFull { .. } => "memory_full",
            MemoryRefusal::UnknownNote { .. } => "unknown_note",
            MemoryRefusal::BadId { .. } => "bad_note_id",
            MemoryRefusal::NoProject => "no_project",
        }
    }
}

impl fmt::Display for MemoryRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemoryRefusal::Length { chars } => write!(f, "A note is 1–{MAX_TEXT} characters; this one is {chars}."),
            MemoryRefusal::Character => f.write_str("A note is one line: no line break, control, bidirectional or invisible character."),
            MemoryRefusal::ListFull { scope, bytes } => write!(f, "{} would hold {bytes} bytes, over the {} KB a list holds. {MAKE_ROOM}", capital(&scope.to_string()), MAX_LIST / 1024),
            MemoryRefusal::RecordFull { bytes } => write!(f, "Your memory would seal to {bytes} bytes, over the {} KB it holds. {MAKE_ROOM}", MAX_SEALED / 1024),
            MemoryRefusal::UnknownNote { id } => write!(f, "No note has id {}.", id.escape_debug()),
            MemoryRefusal::BadId { id } => write!(f, "{} is not a free note id.", id.escape_debug()),
            MemoryRefusal::NoProject => f.write_str("A project's list needs the project: none was found here."),
        }
    }
}

impl std::error::Error for MemoryRefusal {}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// `text` held to R-MEM-1: one line of 1–`MAX_TEXT` characters.
pub fn check_text(text: &str) -> Result<(), MemoryRefusal> {
    let chars = text.chars().count();
    if chars == 0 || chars > MAX_TEXT || text.trim().is_empty() {
        return Err(MemoryRefusal::Length { chars });
    }
    if text.chars().any(|c| c.is_control() || refused_in_name(c)) {
        return Err(MemoryRefusal::Character);
    }
    Ok(())
}

fn is_id(id: &str) -> bool {
    id.len() == ID_LEN && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `notes`' size as loaded (R-MEM-3): each `Note::line` and its newline.
pub fn loaded_size(notes: &[Note]) -> usize {
    notes.iter().map(|n| n.line().len() + 1).sum()
}

impl Memory {
    /// The list `scope` names, as stored; none for a project with no notes.
    pub fn notes(&self, scope: &Scope) -> &[Note] {
        match scope {
            Scope::Everywhere => &self.everywhere,
            Scope::Project { key } => self.projects.get(key).map_or(&[], Vec::as_slice),
        }
    }

    /// The list `scope` names, newest first: how it is printed and loaded.
    pub fn newest_first(&self, scope: &Scope) -> Vec<Note> {
        let mut v = self.notes(scope).to_vec();
        v.sort_by(|a, b| b.saved.cmp(&a.saved).then_with(|| a.id.cmp(&b.id)));
        v
    }

    fn list_mut(&mut self, scope: &Scope) -> &mut Vec<Note> {
        match scope {
            Scope::Everywhere => &mut self.everywhere,
            Scope::Project { key } => self.projects.entry(key.clone()).or_default(),
        }
    }

    /// Where the note `id` is: its list and its place in it.
    fn find(&self, id: &str) -> Option<(Scope, usize)> {
        if let Some(i) = self.everywhere.iter().position(|n| n.id == id) {
            return Some((Scope::Everywhere, i));
        }
        self.projects.iter().find_map(|(k, v)| v.iter().position(|n| n.id == id).map(|i| (Scope::Project { key: k.clone() }, i)))
    }

    /// `change` made at `now`: what it did, or why not, and the record
    /// left as it was. A list it takes past `MAX_LIST`, or a record past
    /// what a person record seals to, is refused (R-MEM-3).
    pub fn apply(&mut self, change: &Change, now: Timestamp) -> Result<Applied, MemoryRefusal> {
        let mut next = self.clone();
        let saved = now.to_string();
        let applied = match change {
            Change::Add { scope, id, text } => {
                check_text(text)?;
                if matches!(scope, Scope::Project { key } if key.trim().is_empty()) {
                    return Err(MemoryRefusal::NoProject);
                }
                if !is_id(id) || next.find(id).is_some() || next.forgotten.contains(id) {
                    return Err(MemoryRefusal::BadId { id: id.clone() });
                }
                let note = Note { id: id.clone(), text: text.clone(), saved };
                next.list_mut(scope).push(note.clone());
                Applied { change: change.clone(), scope: scope.clone(), note, before: None }
            }
            Change::Replace { id, text } => {
                check_text(text)?;
                let (scope, i) = next.find(id).ok_or_else(|| MemoryRefusal::UnknownNote { id: id.clone() })?;
                let list = next.list_mut(&scope);
                let before = list[i].clone();
                list[i] = Note { id: id.clone(), text: text.clone(), saved };
                Applied { change: change.clone(), note: list[i].clone(), scope, before: Some(before) }
            }
            Change::Forget { id } => {
                let (scope, i) = next.find(id).ok_or_else(|| MemoryRefusal::UnknownNote { id: id.clone() })?;
                let list = next.list_mut(&scope);
                let note = list.remove(i);
                if let Scope::Project { key } = &scope
                    && list.is_empty()
                {
                    next.projects.remove(key);
                }
                next.forget(id);
                Applied { change: change.clone(), scope, note, before: None }
            }
        };
        // Refused only when it grows a list or the record past its limit: a
        // list a merge left over 8 KB (`merge`) still takes a forget, or a
        // replace with a shorter note, which make the room. A record over
        // `MAX_SEALED` is never written (`seal` refuses it, and a refresh
        // sets aside what would take it there, `Refreshed::aside`): a change
        // here that leaves it over is accepted, and its write refused.
        let (list_before, list) = (loaded_size(self.notes(&applied.scope)), loaded_size(next.notes(&applied.scope)));
        if list > MAX_LIST && list > list_before {
            return Err(MemoryRefusal::ListFull { scope: applied.scope, bytes: list });
        }
        let bytes = next.sealed_size();
        // Grown is told by its plaintext: padding hides a small change.
        let len = |m: &Memory| serde_json::to_string(m).map_or(0, |b| b.len());
        if bytes > MAX_SEALED && len(&next) > len(self) {
            return Err(MemoryRefusal::RecordFull { bytes });
        }
        *self = next;
        Ok(applied)
    }

    fn forget(&mut self, id: &str) {
        if !self.forgotten.iter().any(|f| f == id) {
            self.forgotten.push(id.to_owned());
        }
        let over = self.forgotten.len().saturating_sub(MAX_FORGOTTEN);
        self.forgotten.drain(..over);
    }

    /// The bytes this record seals to at most: its plaintext at the largest
    /// revision, with a signature, padded (`seal`).
    pub fn sealed_size(&self) -> usize {
        let body = serde_json::to_string(self).expect("the memory record encodes");
        let signed = Signed { format: FORMAT, revision: u64::MAX, previous: "0".repeat(64), signer: "0".repeat(32), body, signature: "0".repeat(128) };
        let plain = serde_json::to_vec(&signed).expect("the memory record encodes").len();
        (plain + e2e::PERSON_OVERHEAD).div_ceil(PAD_UNIT) * PAD_UNIT
    }

    /// `older`, a copy this device accepted before a removal, merged into
    /// this one (R-MEM-15): a note it holds that this one lacks comes back
    /// to its list, unless it was forgotten; of a note both hold, the one
    /// saved later stays; the forgotten are both's. No limit is applied:
    /// nothing a device had read is dropped.
    pub fn merge(&self, older: &Memory) -> Memory {
        let mut out = self.clone();
        for id in &older.forgotten {
            if let Some((scope, i)) = out.find(id) {
                out.list_mut(&scope).remove(i);
            }
            out.forget(id);
        }
        out.projects.retain(|_, v| !v.is_empty());
        let theirs = older.everywhere.iter().map(|n| (Scope::Everywhere, n)).chain(older.projects.iter().flat_map(|(k, v)| v.iter().map(move |n| (Scope::Project { key: k.clone() }, n))));
        for (scope, note) in theirs {
            if out.forgotten.contains(&note.id) {
                continue;
            }
            match out.find(&note.id) {
                Some((at, i)) => {
                    let mine = &mut out.list_mut(&at)[i];
                    if later(&note.saved, &mine.saved) {
                        *mine = note.clone();
                    }
                }
                None => out.list_mut(&scope).push(note.clone()),
            }
        }
        out
    }

    /// Whether every note holds to the rules a reader holds a record to:
    /// ids unique, texts within R-MEM-1, times that read, project keys not
    /// empty. List sizes are not: a merge may pass them, and nothing read
    /// is dropped.
    fn check(&self) -> Result<(), String> {
        let mut ids = std::collections::BTreeSet::new();
        let all = self.everywhere.iter().chain(self.projects.values().flatten());
        for n in all {
            if !is_id(&n.id) || !ids.insert(n.id.as_str()) {
                return Err(format!("{} is not a note id, or is two notes'", n.id.escape_debug()));
            }
            check_text(&n.text).map_err(|r| r.to_string())?;
            n.saved.parse::<Timestamp>().map_err(|_| format!("note {} has no time it was saved", n.id))?;
        }
        if self.projects.keys().any(|k| k.trim().is_empty()) {
            return Err("a project list has no key".into());
        }
        Ok(())
    }
}

/// Whether the time `a` is after `b`.
fn later(a: &str, b: &str) -> bool {
    match (a.parse::<Timestamp>(), b.parse::<Timestamp>()) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

/// The record's plaintext, before sealing and padding.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signed {
    format: u32,
    revision: u64,
    /// The SHA-256 of the sealed revision it replaces, hex; 64 zeros at
    /// the first.
    previous: String,
    signer: String,
    /// `Memory` as JSON, exactly as signed.
    body: String,
    signature: String,
}

/// What the writer signs: `LABEL_STORE_SIGNATURE_V1 ‖ 0x22 ‖ revision (8,
/// big-endian) ‖ previous (32) ‖ signer (16) ‖ SHA-256(person) ‖
/// SHA-256(body)`.
pub fn signed_message(person: &str, revision: u64, previous: &[u8; 32], signer: &DeviceId, body: &[u8]) -> Vec<u8> {
    let mut m = e2e::LABEL_STORE_SIGNATURE_V1.to_vec();
    m.push(MEMORY_TAG);
    m.extend_from_slice(&revision.to_be_bytes());
    m.extend_from_slice(previous);
    m.extend_from_slice(&signer.0);
    m.extend_from_slice(&sealed_hash(person.as_bytes()));
    m.extend_from_slice(&sealed_hash(body));
    m
}

/// `memory` at `revision`, replacing the revision pinned as `previous`
/// (none at the first), signed by the writer, sealed to `person`'s devices
/// under the current generation and padded to a multiple of `PAD_UNIT`.
pub fn seal(memory: &Memory, person: &str, revision: u64, previous: Option<&Pin>, by: &Writer<'_>) -> Result<Vec<u8>, Refusal> {
    if revision < 1 || (revision == 1) != previous.is_none() {
        return Err(Refusal::BrokenChain { version: revision });
    }
    memory.check().map_err(Refusal::Unreadable)?;
    let body = serde_json::to_string(memory).expect("the memory record encodes");
    let prev = previous.map_or([0u8; 32], |p| p.hash);
    let signature = by.signing.sign_labelled(StoreSignature::Record, &signed_message(person, revision, &prev, &by.device, body.as_bytes())).map_err(|e| Refusal::Unreadable(e.0))?;
    let signed = Signed { format: FORMAT, revision, previous: e2e::hex(&prev), signer: by.device.to_string(), body, signature: e2e::hex(&signature) };
    let mut plain = zeroize::Zeroizing::new(serde_json::to_vec(&signed).expect("the memory record encodes"));
    let size = (plain.len() + e2e::PERSON_OVERHEAD).div_ceil(PAD_UNIT) * PAD_UNIT;
    if size > MAX_SEALED {
        return Err(Refusal::Unreadable(format!("the memory record seals to {size} bytes, over the {MAX_SEALED} a person record takes")));
    }
    plain.resize(size - e2e::PERSON_OVERHEAD, b' ');
    e2e::seal_to_person(by.keys, by.current_generation, Label::Memory, person.as_bytes(), &plain).map_err(|e| Refusal::Unreadable(e.0))
}

/// The memory record a reader holds: what it says, its revision, the pin
/// the reader keeps from now on, who signed it and under which generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub memory: Memory,
    pub revision: u64,
    pub pin: Pin,
    pub signer: DeviceId,
    pub generation: u32,
}

/// The memory record `sealed`, served at `revision`, opened and checked
/// (R-MEM-16): `person`'s; signed by a device on the reader's list that is
/// not the recovery kit, at the revision the registry serves it at; its
/// notes within the rules; and against the reader's `pin`.
pub fn open(sealed: &[u8], revision: u64, person: &str, pin: Option<&Pin>, r: &Reader<'_>) -> Result<Held, Refusal> {
    let plain = zeroize::Zeroizing::new(e2e::open_from_person(sealed, Label::Memory, person.as_bytes(), r.keys).map_err(|e| Refusal::Unreadable(e.0))?);
    let signed: Signed = serde_json::from_slice(&plain).map_err(|_| Refusal::Unreadable("the memory record does not decode".into()))?;
    if signed.format != FORMAT {
        return Err(Refusal::Unreadable(format!("the memory record is format {}, which this build does not read; upgrade gruntas", signed.format)));
    }
    let signer = DeviceId::parse(&signed.signer).filter(|d| d.to_string() == signed.signer).ok_or_else(|| Refusal::Unreadable("its signer is not a device id".into()))?;
    let listed = r.chain.devices().iter().find(|d| d.id() == signer && d.kind != DeviceKind::Recovery).ok_or(Refusal::UnlistedSigner { signer: signer.to_string() })?;
    let previous: [u8; 32] = e2e::unhex(&signed.previous).filter(|_| signed.previous.len() == 64).and_then(|b| b.try_into().ok()).ok_or_else(|| Refusal::Unreadable("its previous hash is not 32 bytes of hex".into()))?;
    let signature = e2e::unhex(&signed.signature).ok_or_else(|| Refusal::Unreadable("its signature is not hex".into()))?;
    listed.signing.verify_labelled(StoreSignature::Record, &signature, &signed_message(person, signed.revision, &previous, &signer, signed.body.as_bytes())).map_err(|_| Refusal::BadSignature { signer: signer.to_string() })?;
    let mine = Pin::of(signed.revision, sealed);
    pinned(signed.revision, &previous, &mine, pin)?;
    if signed.revision != revision {
        return Err(Refusal::Unreadable(format!("the memory record is signed at revision {} but the registry serves it at {revision}", signed.revision)));
    }
    let memory: Memory = serde_json::from_str(&signed.body).map_err(|_| Refusal::Unreadable("the memory record's body does not decode".into()))?;
    memory.check().map_err(Refusal::Unreadable)?;
    let generation = e2e::person_generation(sealed).map_err(|e| Refusal::Unreadable(e.0))?;
    Ok(Held { memory, revision, pin: mine, signer, generation })
}

/// The chain and pin rules (`machine_names`' and the central store's).
fn pinned(revision: u64, previous: &[u8; 32], mine: &Pin, pin: Option<&Pin>) -> Result<(), Refusal> {
    if revision < 1 || (revision == 1) != (*previous == [0u8; 32]) {
        return Err(Refusal::BrokenChain { version: revision });
    }
    let Some(p) = pin else { return Ok(()) };
    if revision < p.version {
        return Err(Refusal::Rollback { pinned: p.version, got: revision });
    }
    if revision == p.version && mine.hash != p.hash {
        return Err(Refusal::Fork { version: revision });
    }
    if p.version.checked_add(1) == Some(revision) && *previous != p.hash {
        return Err(Refusal::BrokenChain { version: revision });
    }
    Ok(())
}

/// Why the memory could not be read or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    /// The registry refused, or could not be reached.
    Store(StoreRefusal),
    /// The record it serves does not open, verify or hold to the pins:
    /// the last good copy is kept.
    Refused(Refusal),
    /// The change itself is refused.
    Memory(MemoryRefusal),
    /// This device could not seal the record (its keys behind the device
    /// list's generation).
    Unsealed(Refusal),
    /// Another write landed first twice running (R-MEM-13).
    Conflict { stored: u64 },
}

impl MemoryError {
    /// A stable code, for JSON.
    pub fn code(&self) -> &'static str {
        match self {
            MemoryError::Store(_) => "registry_unreachable",
            MemoryError::Refused(r) => r.code(),
            MemoryError::Memory(m) => m.code(),
            MemoryError::Unsealed(_) => "unsealed",
            MemoryError::Conflict { .. } => "conflict",
        }
    }

    /// What a save refused says (R-MEM-19): `Not saved: <why>`.
    pub fn not_saved(&self) -> String {
        format!("Not saved: {self}")
    }
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemoryError::Store(s) => write!(f, "the registry could not be reached or refused: {}", s.message),
            MemoryError::Refused(r) => write!(f, "the memory the registry serves is refused, and this machine's last good copy kept: {r}"),
            MemoryError::Memory(m) => m.fmt(f),
            MemoryError::Unsealed(r) => write!(f, "this machine could not seal your memory: {r}"),
            MemoryError::Conflict { stored } => write!(f, "another change to your memory landed while this one was written (now revision {stored}); save it again"),
        }
    }
}

impl std::error::Error for MemoryError {}

/// The memory record as the registry serves it now, opened against
/// `held`, the copy this reader holds: `held` again when nothing is newer;
/// none when there never was one. A registry that says it has none after
/// this reader pinned one is withholding it: a rollback.
pub fn read(store: &dyn RecordStore, person: &str, held: Option<&Held>, r: &Reader<'_>) -> Result<Option<Held>, MemoryError> {
    match store.get(RecordKind::Memory, held.map_or(0, |h| h.revision)).map_err(MemoryError::Store)? {
        Fetched::Unchanged => Ok(held.cloned()),
        Fetched::Absent => match held {
            Some(h) => Err(MemoryError::Refused(Refusal::Rollback { pinned: h.revision, got: 0 })),
            None => Ok(None),
        },
        Fetched::Record(row) => open(&row.sealed, row.revision, person, held.map(|h| &h.pin), r).map(Some).map_err(MemoryError::Refused),
    }
}

/// What one write needs besides the change.
pub struct Context<'a> {
    pub person: &'a str,
    pub writer: &'a Writer<'a>,
    pub reader: &'a Reader<'a>,
    pub now: Timestamp,
}

/// `change` applied to `held` (none when there is no record yet) and
/// written naming the revision it replaces (R-MEM-13). When another write
/// landed first it reads the record again, applies the change to it and
/// writes once more; a second conflict is reported. Nothing is kept on
/// failure: the caller's copy stays as it was (R-MEM-19).
pub fn write(store: &dyn RecordStore, held: Option<&Held>, change: &Change, cx: &Context<'_>) -> Result<(Held, Applied), MemoryError> {
    match attempt(store, held, change, cx)? {
        Ok(done) => Ok(done),
        Err(_) => {
            let fresh = read(store, cx.person, held, cx.reader)?;
            attempt(store, fresh.as_ref(), change, cx)?.map_err(|stored| MemoryError::Conflict { stored })
        }
    }
}

fn attempt(store: &dyn RecordStore, base: Option<&Held>, change: &Change, cx: &Context<'_>) -> Result<Result<(Held, Applied), u64>, MemoryError> {
    let mut memory = base.map(|h| h.memory.clone()).unwrap_or_default();
    let applied = memory.apply(change, cx.now).map_err(MemoryError::Memory)?;
    let replaces = base.map_or(0, |h| h.revision);
    Ok(put(store, memory, base.map(|h| &h.pin), replaces, cx.person, cx.writer)?.map(|held| (held, applied)))
}

/// `memory` written at the revision after `replaces`, chaining from the
/// sealed revision `previous` pins: the record held now, or the stored
/// revision on a conflict.
fn put(store: &dyn RecordStore, memory: Memory, previous: Option<&Pin>, replaces: u64, person: &str, by: &Writer<'_>) -> Result<Result<Held, u64>, MemoryError> {
    let revision = replaces.checked_add(1).ok_or(MemoryError::Refused(Refusal::BrokenChain { version: replaces }))?;
    let sealed = seal(&memory, person, revision, previous, by).map_err(MemoryError::Unsealed)?;
    match store.put(RecordKind::Memory, &sealed, revision, replaces) {
        Ok(_) => Ok(Ok(Held { memory, revision, pin: Pin::of(revision, &sealed), signer: by.device, generation: by.keys.newest().generation() })),
        Err(PutError::Conflict { stored }) => Ok(Err(stored)),
        Err(PutError::Refused(s)) => Err(MemoryError::Store(s)),
    }
}

/// Whether `held` needs sealing again by a device on `r`'s list: its signer
/// is no longer on it, or it is sealed under an older generation than the
/// list's, which a removed device still holds.
pub fn stale(held: &Held, r: &Reader<'_>) -> bool {
    let listed = r.chain.devices().iter().any(|d| d.id() == held.signer && d.kind != DeviceKind::Recovery);
    !listed || held.generation < r.chain.generation()
}

/// The tries a refresh makes when other devices' writes keep landing.
const TRIES: usize = 3;

/// What a refresh leaves: the record held now, and the notes of this
/// device's copy from before a removal that the record could not take
/// without sealing past `MAX_SEALED` (`refresh`): kept aside, never
/// dropped silently.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refreshed {
    pub held: Option<Held>,
    pub aside: Memory,
}

/// `base` with `carry` merged into it (`Memory::merge`), when that seals
/// within `MAX_SEALED`; else `base`, and what the merge would have added or
/// changed put in `aside`.
fn fitted(base: &Memory, carry: Option<&Memory>, aside: &mut Memory) -> Memory {
    let Some(c) = carry else { return base.clone() };
    let merged = base.merge(c);
    if merged.sealed_size() <= MAX_SEALED {
        return merged;
    }
    let lists = std::iter::once(Scope::Everywhere).chain(merged.projects.keys().map(|k| Scope::Project { key: k.clone() }));
    for scope in lists {
        for n in merged.notes(&scope) {
            if !base.notes(&scope).contains(n) && !aside.notes(&scope).contains(n) {
                aside.list_mut(&scope).push(n.clone());
            }
        }
    }
    base.clone()
}

/// Whether the record `row`, refused for its signer, is the last write of a
/// device since removed, which a device on the list may write over
/// (R-MEM-15): sealed under an older generation than the list's (so
/// before the removal: a device added since, which seals under the
/// current one, never is), opening under the older keys this device holds,
/// of this format, signed by a machine the list removed under the key it
/// held for it, at the revision it is served at, and holding to `pin`. Its
/// notes are dropped with it, as the spec says. Anything else is refused.
fn removed_last(row: &Stored, person: &str, pin: Option<&Pin>, r: &Reader<'_>) -> Result<(), Refusal> {
    let generation = e2e::person_generation(&row.sealed).map_err(|e| Refusal::Unreadable(e.0))?;
    if generation >= r.chain.generation() {
        return Err(Refusal::Unreadable(format!("the memory record is signed by a device not on this machine's list, under the current key (generation {generation}): this machine's list may be behind")));
    }
    let plain = zeroize::Zeroizing::new(e2e::open_from_person(&row.sealed, Label::Memory, person.as_bytes(), r.keys).map_err(|e| Refusal::Unreadable(e.0))?);
    let signed: Signed = serde_json::from_slice(&plain).map_err(|_| Refusal::Unreadable("the memory record does not decode".into()))?;
    if signed.format != FORMAT {
        return Err(Refusal::Unreadable(format!("the memory record is format {}, which this build does not read; upgrade gruntas", signed.format)));
    }
    // Its signer: a machine (never a browser or the recovery device) this
    // list once held and has removed, under the key the list held for it.
    let signer = DeviceId::parse(&signed.signer).filter(|d| d.to_string() == signed.signer).ok_or_else(|| Refusal::Unreadable("its signer is not a device id".into()))?;
    let unlisted = || Refusal::UnlistedSigner { signer: signer.to_string() };
    let was_machine = (0..=r.chain.head().seq).any(|seq| r.chain.signer_at(signer, seq).is_some());
    if !r.chain.removed(signer) || !was_machine {
        return Err(unlisted());
    }
    let key = r.chain.signer(signer).ok_or_else(unlisted)?;
    let signature = e2e::unhex(&signed.signature).ok_or_else(|| Refusal::Unreadable("its signature is not hex".into()))?;
    let previous_bytes: [u8; 32] = e2e::unhex(&signed.previous).filter(|_| signed.previous.len() == 64).and_then(|b| b.try_into().ok()).ok_or_else(|| Refusal::Unreadable("its previous hash is not 32 bytes of hex".into()))?;
    key.verify_labelled(StoreSignature::Record, &signature, &signed_message(person, signed.revision, &previous_bytes, &signer, signed.body.as_bytes())).map_err(|_| Refusal::BadSignature { signer: signer.to_string() })?;
    if signed.revision != row.revision {
        return Err(Refusal::Unreadable(format!("the memory record is signed at revision {} but the registry serves it at {}", signed.revision, row.revision)));
    }
    let previous: [u8; 32] = e2e::unhex(&signed.previous).filter(|_| signed.previous.len() == 64).and_then(|b| b.try_into().ok()).ok_or_else(|| Refusal::Unreadable("its previous hash is not 32 bytes of hex".into()))?;
    pinned(signed.revision, &previous, &Pin::of(row.revision, &row.sealed), pin)
}

/// The memory as the registry serves it now, held to `held`'s pin, and,
/// when `by` is a device on `r`'s list with the signing key the list names
/// for it, sealed again under the list's generation (R-MEM-15):
///
/// - a record that is `stale` is written again at the next revision by
///   `by`, so the removed device cannot open it;
/// - a removed device's last write, that this device never read
///   (`removed_last`), is written over with `held`, chaining from the
///   bytes stored; any other record whose signer is off the list is
///   refused;
/// - when `held` itself is stale (this device's copy from before the
///   removal), it is merged into what is read before writing
///   (`Memory::merge`), so a note this device had read survives another
///   device's rewrap; what would not seal within `MAX_SEALED` is set
///   aside (`Refreshed::aside`).
///
/// A conflict reads again, up to `TRIES` times. Any other refusal is
/// returned, and the caller keeps `held` (R-MEM-16). With no `by`, or a
/// `by` whose key the list does not name, it only reads.
pub fn refresh(store: &dyn RecordStore, person: &str, held: Option<&Held>, by: Option<&Writer<'_>>, r: &Reader<'_>) -> Result<Refreshed, MemoryError> {
    let by = by.filter(|w| r.chain.devices().iter().any(|d| d.id() == w.device && d.kind == DeviceKind::Device && d.signing == w.signing.public()));
    let carry = held.filter(|h| stale(h, r)).map(|h| h.memory.clone());
    let mut aside = Memory::default();
    let mut pinned_to = held.cloned();
    let mut stored = 0;
    for _ in 0..TRIES {
        let fresh = match store.get(RecordKind::Memory, pinned_to.as_ref().map_or(0, |h| h.revision)).map_err(MemoryError::Store)? {
            Fetched::Unchanged => match &pinned_to {
                Some(h) => h.clone(),
                None => return Ok(Refreshed::default()),
            },
            Fetched::Absent => match &pinned_to {
                Some(h) => return Err(MemoryError::Refused(Refusal::Rollback { pinned: h.revision, got: 0 })),
                None => return Ok(Refreshed::default()),
            },
            Fetched::Record(row) => match open(&row.sealed, row.revision, person, pinned_to.as_ref().map(|h| &h.pin), r) {
                Ok(h) => h,
                Err(Refusal::UnlistedSigner { .. }) if let (Some(w), Some(h)) = (by, pinned_to.as_ref()) => {
                    removed_last(&row, person, Some(&h.pin), r).map_err(MemoryError::Refused)?;
                    let mine = fitted(&h.memory, carry.as_ref(), &mut aside);
                    match put(store, mine, Some(&Pin::of(row.revision, &row.sealed)), row.revision, person, w)? {
                        Ok(done) => return Ok(Refreshed { held: Some(done), aside }),
                        Err(s) => {
                            stored = s;
                            continue;
                        }
                    }
                }
                Err(e) => return Err(MemoryError::Refused(e)),
            },
        };
        let Some(w) = by else { return Ok(Refreshed { held: Some(fresh), aside }) };
        let merged = fitted(&fresh.memory, carry.as_ref(), &mut aside);
        if merged == fresh.memory && !stale(&fresh, r) {
            return Ok(Refreshed { held: Some(fresh), aside });
        }
        match put(store, merged, Some(&fresh.pin), fresh.revision, person, w)? {
            Ok(done) => return Ok(Refreshed { held: Some(done), aside }),
            Err(s) => {
                stored = s;
                pinned_to = Some(fresh);
            }
        }
    }
    Err(MemoryError::Conflict { stored })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_line_says_id_date_and_text() {
        let n = Note { id: "0a1b2c3d".into(), text: "Use pnpm: the lockfile is pnpm's".into(), saved: "2026-12-31T10:00:00Z".into() };
        assert_eq!(n.line(), "0a1b2c3d 2026-12-31 Use pnpm: the lockfile is pnpm's");
        assert_eq!(new_id().len(), ID_LEN);
        assert!(is_id(&new_id()));
    }
}
