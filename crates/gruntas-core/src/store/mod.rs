//! The central store's records (central state spec, D5–D9, D11, D12;
//! R-CST-3, R-CST-4, R-CST-8, R-CST-11): the contract every slice of the
//! store builds on, and the shared vectors the registry in `gruntas/cloud`
//! is held to (`tests/fixtures/store_vectors.json`).
//!
//! A **record** is one sealed, signed item: a session's status, a list
//! with its tasks, decisions and rulings, an answer intent or its
//! retraction, a daemon's head, a segment of a daemon's change log, a
//! project's record, a device's day in a project's ledger (`Kind`). It is sealed to the person's devices under the user key
//! (`e2e::seal_to_person`, label `gruntas/store-record/v1`, its kind and id
//! bound beside it), and signed inside the seal by the writing device's
//! Ed25519 key over its kind, id, version, the SHA-256 of the sealed
//! version it replaces, the signer and its body (`signed_message`). The
//! registry sees only what `Envelope` holds (D9).
//!
//! **Ids** are HMACs under the person's random id key (`IdKey`, D6), never
//! derived from a user key generation, so a rotation leaves every id as it
//! was. The id key itself is a person record (`id_key`), minted by the
//! first device that needs it with a write that expects none.
//!
//! **Opening** (`open`) holds a record to the verified device list: its
//! signer on the list and not the recovery kit, its seal under the list's
//! current generation, its signature good. Against the `Pin` the reader
//! kept for the id (the last version and the SHA-256 of its sealed bytes)
//! it refuses a lower version (a rollback), the same version with other
//! bytes (a fork), and the next version not chaining from the pinned one.
//! Each refusal names its reason (`Refusal::code`).
//!
//! **Padding** (R-CST-4): session, answer and head records seal to a
//! multiple of 1 KiB, lists and change-log segments to a power of two, at
//! least 1 KiB; nothing over 256 KiB sealed (`MAX_SEALED`).
//!
//! The answer intent and its retraction are `intent`'s, a machine's
//! announcement `joined`'s, the Project record `project`'s, the ledger
//! record `ledger`'s, the head
//! `head`'s, a session's status `session`'s, and what a decision's effective answer is, given its list
//! record and the intents for it, `fold`'s.
//!
//! **After a rotation** every writer reseals what it writes under the new
//! generation (a list's holder its list, each daemon its session records,
//! head and segments): a reader refuses a record sealed under an older
//! generation, since a removed device still holds it.

pub mod backlog;
pub mod changes;
pub mod fold;
pub mod head;
pub mod id_key;
pub mod intent;
pub mod joined;
pub mod ledger;
pub mod project;
pub mod session;

use crate::device_chain::{Chain, Kind as DeviceKind};
use crate::e2e::{self, DeviceId, Label, SigningKey, StoreSignature};
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use id_key::IdKey;

/// The most a record seals to (R-CST-4): a list write that would seal over
/// it is refused, naming the cap.
pub const MAX_SEALED: usize = 256 * 1024;
/// The unit session, answer and head records are padded to a multiple of,
/// and the least any record seals to.
pub const PAD_UNIT: usize = 1024;
/// The first version of every record. An answer record is never written
/// at another (it is write-once, R-CST-1).
pub const FIRST_VERSION: u64 = 1;

/// What a record is (R-CST-1). The registry keeps it in the clear (D9).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// One session's status (D3), written only by the daemon hosting it.
    Session,
    /// One list per (project, key), with its tasks, decisions and rulings
    /// (D4, `fold::ListRecord`).
    List,
    /// An answer intent (D11, `intent`): write-once.
    Answer,
    /// The retraction of an answer intent (D11, R-CST-15): write-once, a
    /// kind of its own as the registry's wire has it.
    Retraction,
    /// A daemon's head (D8, `head::Head`).
    Head,
    /// A segment of a daemon's session change log (D21).
    Changes,
    /// A machine joined the person's device chain (onboarding R-ONB-32,
    /// `joined`): written once, by the device that signed its add entry.
    MachineAdded,
    /// A project's record (projects D9, `project::ProjectRecord`).
    Project,
    /// One device's day for one project (projects D21,
    /// `ledger::LedgerRecord`).
    Ledger,
    /// One delegated task in the backlog (FL19, `backlog::BacklogTask`).
    Backlog,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Session,
        Kind::List,
        Kind::Answer,
        Kind::Retraction,
        Kind::Head,
        Kind::Changes,
        Kind::MachineAdded,
        Kind::Project,
        Kind::Ledger,
        Kind::Backlog,
    ];

    /// The byte the signature and the seal's binding carry.
    pub fn byte(self) -> u8 {
        match self {
            Kind::Session => 1,
            Kind::List => 2,
            Kind::Answer => 3,
            Kind::Head => 4,
            Kind::Changes => 5,
            Kind::Retraction => 6,
            Kind::MachineAdded => 7,
            Kind::Project => 8,
            Kind::Ledger => 9,
            Kind::Backlog => 10,
        }
    }

    /// The kind as the registry's wire names it.
    pub fn wire(self) -> &'static str {
        match self {
            Kind::Session => "session",
            Kind::List => "list",
            Kind::Answer => "answer",
            Kind::Head => "head",
            Kind::Changes => "changes",
            Kind::Retraction => "retraction",
            Kind::MachineAdded => "machine_added",
            Kind::Project => "project",
            Kind::Ledger => "ledger",
            Kind::Backlog => "backlog",
        }
    }

    /// An answer intent, its retraction and a machine's announcement are
    /// written once (D11, R-ONB-32): at the first version only, and
    /// readable under an older generation.
    pub fn write_once(self) -> bool {
        matches!(self, Kind::Answer | Kind::Retraction | Kind::MachineAdded)
    }

    /// The size the record of `sealed` bytes is padded to (R-CST-4): a
    /// multiple of `PAD_UNIT` for a session, an answer, a head, a project
    /// or a ledger record, a power of two from `PAD_UNIT` up for a list or
    /// a change-log segment.
    pub fn padded(self, sealed: usize) -> usize {
        match self {
            Kind::Session
            | Kind::Answer
            | Kind::Retraction
            | Kind::Head
            | Kind::MachineAdded
            | Kind::Project
            | Kind::Ledger => sealed.max(1).div_ceil(PAD_UNIT) * PAD_UNIT,
            // A backlog task carries its job: a power of two, as a list.
            Kind::Backlog => sealed.max(PAD_UNIT).next_power_of_two(),
            Kind::List | Kind::Changes => sealed.max(PAD_UNIT).next_power_of_two(),
        }
    }
}

/// The push hint a record carries in the clear (D9, D10): what a push for
/// it may say, with fixed text and nothing from the record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Hint {
    #[default]
    None,
    /// A decision needs the person.
    NeedsYou,
    /// An agent finished.
    Finished,
}

/// A record's id: an HMAC under the person's id key (`IdKey`), 32 bytes,
/// lowercase hex on the wire.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordId(pub [u8; 32]);

impl RecordId {
    /// 64 hex characters, lowercase, nothing else.
    pub fn parse(hex: &str) -> Option<RecordId> {
        if hex.len() != 64 || hex.bytes().any(|b| b.is_ascii_uppercase()) {
            return None;
        }
        e2e::unhex(hex)
            .and_then(|b| b.try_into().ok())
            .map(RecordId)
    }
}

impl std::fmt::Display for RecordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&e2e::hex(&self.0))
    }
}

impl std::fmt::Debug for RecordId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecordId({self})")
    }
}

/// Everything the registry keeps in the clear beside a record's sealed
/// bytes, as the writer sends it (D9, R-CST-2): its id, its kind, the
/// writing device (which the signed request proves), its version and the
/// push hint. The registry adds its own sequence and time. Nothing else is
/// in the clear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    /// `RecordId`, hex.
    pub id: String,
    pub kind: Kind,
    /// The writing device, hex.
    pub device: String,
    pub version: u64,
    #[serde(default)]
    pub hint: Hint,
}

/// A record as the registry serves it: what its clear fields say, and the
/// sealed bytes, unopened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub id: RecordId,
    pub kind: Kind,
    pub version: u64,
    pub sealed: Vec<u8>,
}

/// What a reader keeps per id (D7): the last version it accepted and the
/// SHA-256 of that version's sealed bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub version: u64,
    pub hash: [u8; 32],
}

impl Pin {
    /// The pin of `sealed` at `version`.
    pub fn of(version: u64, sealed: &[u8]) -> Pin {
        Pin {
            version,
            hash: sealed_hash(sealed),
        }
    }
}

/// The SHA-256 of a record's sealed bytes: what the next version chains
/// from and what a pin holds.
pub fn sealed_hash(sealed: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(sealed).into()
}

/// Why a record was refused, each naming its cause (R-CST-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It did not open or decode, or what it says inside is not what the
    /// registry served it as.
    Unreadable(String),
    /// Its signer is not on the verified device list, or is the recovery
    /// kit, which writes nothing.
    UnlistedSigner { signer: String },
    /// Sealed under a user key generation older than the device list's
    /// current one, which a removed device still holds.
    OlderGeneration { got: u32, current: u32 },
    /// Its signature does not verify under the listed signer's key.
    BadSignature { signer: String },
    /// A version below the one the reader pinned.
    Rollback { pinned: u64, got: u64 },
    /// The pinned version, with other bytes: the registry served two.
    Fork { version: u64 },
    /// The version after the pinned one, not chaining from it; or a first
    /// version that names one before it.
    BrokenChain { version: u64 },
    /// Over `MAX_SEALED`, or a write that would seal over it.
    TooLarge {
        kind: Kind,
        size: usize,
        most: usize,
    },
    /// Not padded to its kind's size (R-CST-4).
    Unpadded { kind: Kind, size: usize },
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::Unreadable(_) => "record_unreadable",
            Refusal::UnlistedSigner { .. } => "unlisted_signer",
            Refusal::OlderGeneration { .. } => "older_generation",
            Refusal::BadSignature { .. } => "bad_signature",
            Refusal::Rollback { .. } => "rollback",
            Refusal::Fork { .. } => "fork",
            Refusal::BrokenChain { .. } => "broken_chain",
            Refusal::TooLarge { .. } => "too_large",
            Refusal::Unpadded { .. } => "unpadded",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Unreadable(why) => write!(f, "the record does not read: {why}"),
            Refusal::UnlistedSigner { signer } => write!(
                f,
                "the record is signed by device {signer}, which is not one of your devices"
            ),
            Refusal::OlderGeneration { got, current } => write!(
                f,
                "the record is sealed under user key generation {got}, older than the current {current}"
            ),
            Refusal::BadSignature { signer } => write!(
                f,
                "the record's signature by device {signer} does not verify"
            ),
            Refusal::Rollback { pinned, got } => write!(
                f,
                "the registry served version {got} of a record this device has seen at version {pinned}"
            ),
            Refusal::Fork { version } => write!(
                f,
                "the registry served a conflicting version {version} of this record; showing the last good one"
            ),
            Refusal::BrokenChain { version } => write!(
                f,
                "version {version} of the record does not follow from the version this device holds"
            ),
            Refusal::TooLarge { kind, size, most } => write!(
                f,
                "the {} record seals to {size} bytes, over the store's {most}",
                kind.wire()
            ),
            Refusal::Unpadded { kind, size } => write!(
                f,
                "the {} record is {size} bytes, not padded to its size",
                kind.wire()
            ),
        }
    }
}

impl std::error::Error for Refusal {}

/// What the writing device signs (D7): `LABEL_STORE_SIGNATURE_V1 ‖ kind (1)
/// ‖ id (32) ‖ version (8, big-endian) ‖ previous (32: the SHA-256 of the
/// sealed version it replaces, zeros at the first) ‖ signer (16) ‖ SHA-256
/// of the body (32)`. Every field is fixed-size, so it reads one way only.
pub fn signed_message(
    kind: Kind,
    id: &RecordId,
    version: u64,
    previous: &[u8; 32],
    signer: &DeviceId,
    body: &[u8],
) -> Vec<u8> {
    let mut m = e2e::LABEL_STORE_SIGNATURE_V1.to_vec();
    m.push(kind.byte());
    m.extend_from_slice(&id.0);
    m.extend_from_slice(&version.to_be_bytes());
    m.extend_from_slice(previous);
    m.extend_from_slice(&signer.0);
    m.extend_from_slice(&sealed_hash(body));
    m
}

/// What a record's seal binds beside the label: its kind and id, so a
/// record moved to another id or kind does not open.
fn binding(kind: Kind, id: &RecordId) -> [u8; 33] {
    let mut b = [0u8; 33];
    b[0] = kind.byte();
    b[1..].copy_from_slice(&id.0);
    b
}

/// The plaintext a record is sealed as, before padding: the body as
/// signed and what the signature covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signed {
    kind: Kind,
    id: String,
    version: u64,
    /// Hex, 64 zeros at the first version.
    previous: String,
    signer: String,
    /// The body's JSON, exactly as signed.
    body: String,
    signature: String,
}

/// A write: the record of `kind` at `id`, at `version`, replacing the
/// sealed bytes `previous` (none at `FIRST_VERSION`), its body `body`
/// (JSON).
pub struct Write<'a> {
    pub kind: Kind,
    pub id: RecordId,
    pub version: u64,
    pub previous: Option<&'a [u8]>,
    pub body: &'a [u8],
}

/// Who writes: the device, its signing key, the user keys it holds and the
/// generation its verified device list names current.
pub struct Writer<'a> {
    pub device: DeviceId,
    pub signing: &'a SigningKey,
    pub keys: &'a UserKeys,
    pub current_generation: u32,
}

/// A record sealed for the registry, and the pin a reader who wrote it
/// keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sealed {
    pub bytes: Vec<u8>,
    pub pin: Pin,
}

/// `w` signed by the writer inside the seal, sealed to the person's
/// devices, padded to its kind's size (D7, R-CST-4). Refused when the body
/// is not JSON, when the version and `previous` disagree (a first version
/// names none; every later one names the sealed bytes it replaces), when
/// an answer is at any version but the first, or when it would seal over
/// `MAX_SEALED`, naming the cap.
pub fn seal(w: &Write<'_>, by: &Writer<'_>) -> Result<Sealed, Refusal> {
    let body = std::str::from_utf8(w.body)
        .ok()
        .filter(|b| serde_json::from_str::<serde_json::Value>(b).is_ok())
        .ok_or_else(|| Refusal::Unreadable("its body is not JSON".into()))?;
    if (w.version == FIRST_VERSION) != w.previous.is_none() || w.version < FIRST_VERSION {
        return Err(Refusal::BrokenChain { version: w.version });
    }
    if w.kind.write_once() && w.version != FIRST_VERSION {
        return Err(Refusal::BrokenChain { version: w.version });
    }
    let previous = w.previous.map_or([0u8; 32], sealed_hash);
    let message = signed_message(w.kind, &w.id, w.version, &previous, &by.device, w.body);
    let signature = by
        .signing
        .sign_labelled(StoreSignature::Record, &message)
        .map_err(|e| Refusal::Unreadable(e.0))?;
    let signed = Signed {
        kind: w.kind,
        id: w.id.to_string(),
        version: w.version,
        previous: e2e::hex(&previous),
        signer: by.device.to_string(),
        body: body.to_string(),
        signature: e2e::hex(&signature),
    };
    let mut plain = serde_json::to_vec(&signed).expect("a signed record encodes");
    let size = w.kind.padded(plain.len() + e2e::PERSON_OVERHEAD);
    if size > MAX_SEALED {
        return Err(Refusal::TooLarge {
            kind: w.kind,
            size,
            most: MAX_SEALED,
        });
    }
    plain.resize(size - e2e::PERSON_OVERHEAD, b' ');
    let bytes = e2e::seal_to_person(
        by.keys,
        by.current_generation,
        Label::StoreRecord,
        &binding(w.kind, &w.id),
        &plain,
    )
    .map_err(|e| Refusal::Unreadable(e.0))?;
    Ok(Sealed {
        pin: Pin::of(w.version, &bytes),
        bytes,
    })
}

/// What a reader holds every record to: its user keys and its verified
/// device list.
pub struct Reader<'a> {
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
}

/// A record opened and checked: its body as signed, its signer, and the
/// pin the reader keeps for its id from now on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub kind: Kind,
    pub id: RecordId,
    pub version: u64,
    pub signer: DeviceId,
    /// The user key generation it was sealed under.
    pub generation: u32,
    /// The body's JSON, exactly as signed.
    pub body: String,
    pub pin: Pin,
}

impl Opened {
    /// The body read as `T`.
    pub fn body<T: for<'de> Deserialize<'de>>(&self) -> Result<T, Refusal> {
        serde_json::from_str(&self.body).map_err(|e| {
            Refusal::Unreadable(format!(
                "its body does not decode: {}",
                e.to_string().escape_debug()
            ))
        })
    }
}

/// `stored`, opened and checked against the reader's device list and the
/// pin it kept for the id, if any (D7, R-CST-3). Refused, each with its
/// own reason: over `MAX_SEALED` or not padded; sealed under a generation
/// older than the list's current one, but for an answer, which is written
/// once and so cannot be resealed (it still needs a signer on the current
/// list, and an intent its `notAfter`); not opening, or saying inside
/// another kind or id than the registry served it as; signed by a device
/// not on the list, or the recovery kit; a signature that does not
/// verify; below the pinned version; the pinned version with other bytes;
/// the next version not chaining from the pinned one; a signed version
/// other than the one the registry served it as. A version
/// more than one past the pin is taken: the store keeps only the latest,
/// so the versions between are gone (`docs/security/crypto.md` names what
/// that leaves).
pub fn open(stored: &Stored, pin: Option<&Pin>, r: &Reader<'_>) -> Result<Opened, Refusal> {
    open_by(
        stored,
        pin,
        r.keys,
        r.chain.generation(),
        std::slice::from_ref(r.chain),
    )
}

/// What a reader of a shared project's store holds its records to (the
/// projects spec, D28): the project's key, as a ring of its generations
/// (`workspace_key::ProjectKeys::sealing`), and the verified device lists
/// of the people who read it — any of whose devices may write there.
pub struct SharedReader<'a> {
    pub keys: &'a UserKeys,
    pub chains: &'a [Chain],
}

/// `stored`, from a shared project's store, opened and checked as `open`
/// does a person's: sealed under the project key's newest generation (an
/// answer under any), signed by a device on one of `r.chains`. The
/// caller tells whose by the signer.
pub fn open_shared(
    stored: &Stored,
    pin: Option<&Pin>,
    r: &SharedReader<'_>,
) -> Result<Opened, Refusal> {
    open_by(stored, pin, r.keys, r.keys.newest().generation(), r.chains)
}

fn open_by(
    stored: &Stored,
    pin: Option<&Pin>,
    keys: &UserKeys,
    current: u32,
    chains: &[Chain],
) -> Result<Opened, Refusal> {
    let (kind, size) = (stored.kind, stored.sealed.len());
    if size > MAX_SEALED {
        return Err(Refusal::TooLarge {
            kind,
            size,
            most: MAX_SEALED,
        });
    }
    if kind.padded(size) != size {
        return Err(Refusal::Unpadded { kind, size });
    }
    let generation =
        e2e::person_generation(&stored.sealed).map_err(|e| Refusal::Unreadable(e.0))?;
    if generation < current && !kind.write_once() {
        return Err(Refusal::OlderGeneration {
            got: generation,
            current,
        });
    }
    let plain = e2e::open_from_person(
        &stored.sealed,
        Label::StoreRecord,
        &binding(kind, &stored.id),
        keys,
    )
    .map_err(|e| Refusal::Unreadable(e.0))?;
    let signed: Signed = serde_json::from_slice(&plain).map_err(|e| {
        Refusal::Unreadable(format!(
            "it does not decode: {}",
            e.to_string().escape_debug()
        ))
    })?;
    if signed.kind != kind || signed.id != stored.id.to_string() {
        return Err(Refusal::Unreadable(format!(
            "it is signed as {} {}, but the registry served it as {} {}",
            signed.kind.wire(),
            signed.id.escape_debug(),
            kind.wire(),
            stored.id
        )));
    }
    let signer = DeviceId::parse(&signed.signer)
        .filter(|d| d.to_string() == signed.signer)
        .ok_or_else(|| Refusal::Unreadable("its signer is not a device id".into()))?;
    let listed = chains
        .iter()
        .flat_map(|c| c.devices())
        .find(|d| d.id() == signer && d.kind != DeviceKind::Recovery)
        .ok_or(Refusal::UnlistedSigner {
            signer: signer.to_string(),
        })?;
    let previous: [u8; 32] = e2e::unhex(&signed.previous)
        .filter(|_| signed.previous.len() == 64)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Refusal::Unreadable("its previous hash is not 32 bytes of hex".into()))?;
    let signature = e2e::unhex(&signed.signature)
        .ok_or_else(|| Refusal::Unreadable("its signature is not hex".into()))?;
    let message = signed_message(
        kind,
        &stored.id,
        signed.version,
        &previous,
        &signer,
        signed.body.as_bytes(),
    );
    listed
        .signing
        .verify_labelled(StoreSignature::Record, &signature, &message)
        .map_err(|_| Refusal::BadSignature {
            signer: signer.to_string(),
        })?;
    let version = signed.version;
    if version < FIRST_VERSION
        || (version == FIRST_VERSION) != (previous == [0u8; 32])
        || (kind.write_once() && version != FIRST_VERSION)
    {
        return Err(Refusal::BrokenChain { version });
    }
    let mine = Pin::of(version, &stored.sealed);
    if let Some(p) = pin {
        if version < p.version {
            return Err(Refusal::Rollback {
                pinned: p.version,
                got: version,
            });
        }
        if version == p.version && mine.hash != p.hash {
            return Err(Refusal::Fork { version });
        }
        if p.version.checked_add(1) == Some(version) && previous != p.hash {
            return Err(Refusal::BrokenChain { version });
        }
    }
    // After the pin, so bytes older than the pin served as a later version
    // read as the rollback they are.
    if version != stored.version {
        return Err(Refusal::Unreadable(format!(
            "it is signed as version {version}, but the registry served it as version {}",
            stored.version
        )));
    }
    Ok(Opened {
        kind,
        id: stored.id,
        version,
        signer,
        generation,
        body: signed.body,
        pin: mine,
    })
}
