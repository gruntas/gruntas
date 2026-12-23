//! The person's id key (central state D6): 32 random bytes every record id
//! is an HMAC under, never derived from a user key generation, so removing
//! a device does not re-key every id and duplicate every list.
//!
//! It is one person record (`assistant::RecordKind::StoreIdKey`, through
//! the person records' conditional write), minted by the first device that
//! needs it with a write that expects none (`establish`): of two devices
//! minting at once one write lands, and the other's is refused as a
//! conflict, so it reads and adopts the winner's. It is sealed to the
//! person's devices under the user key (`e2e::Label::StoreIdKey`, bound to
//! the person) and signed inside the seal by the device that wrote it. The
//! device that rotates the user key rewraps it (`rewrap`): the same key at
//! the next revision under the new generation, so every id stays as it
//! was.
//!
//! A record sealed under an older generation still opens, as the
//! assistant's records do: what vouches for it is the signature of a
//! device on the current list, which a removed device cannot make, and a
//! reader must not lose every id between a rotation and the rewrap.

use super::{Kind, RecordId, Refusal};
use crate::assistant::{Fetched, PutError, RecordKind, RecordStore, StoreRefusal};
use crate::device_chain::Kind as DeviceKind;
use crate::e2e::{self, DeviceId, Label, StoreSignature};
use crate::presence::normalise_origin;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// What an id's HMAC names besides a record kind: a project (D5).
const PROJECT_TAG: u8 = 0x10;
/// A retraction of an answer (D11), an answer record of its own.
const RETRACTION_TAG: u8 = 0x11;
/// The id key record's tag in its signature, apart from every `Kind`.
const ID_KEY_TAG: u8 = 0x20;

/// The person's id key. Wiped on drop.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct IdKey([u8; 32]);

impl std::fmt::Debug for IdKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdKey(..)")
    }
}

/// A project as the store names it (D5): an HMAC of the repository's
/// canonical origin remote, which reaches the store only so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectId(pub [u8; 32]);

impl IdKey {
    /// A new key, from the operating system's random source.
    pub fn mint() -> IdKey {
        IdKey(e2e::random())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> IdKey {
        IdKey(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// `HMAC(id key, LABEL_STORE_ID_V1 ‖ tag ‖ each part, u32 length then
    /// bytes)`.
    fn mac(&self, tag: u8, parts: &[&[u8]]) -> [u8; 32] {
        let mut m = e2e::LABEL_STORE_ID_V1.to_vec();
        m.push(tag);
        for p in parts {
            m.extend_from_slice(&(p.len() as u32).to_be_bytes());
            m.extend_from_slice(p);
        }
        e2e::hmac_sha256(&self.0, &m)
    }

    /// The project of a repository whose origin remote is `remote` (D5,
    /// R-CST-8): `presence::normalise_origin`'s canonical form (host lower
    /// case, path case kept; scheme, credentials, port and `.git` dropped;
    /// ssh and https alike), under the key. None for a remote with no
    /// canonical form: a repository with no origin holds no list.
    pub fn project(&self, remote: &str) -> Option<ProjectId> {
        normalise_origin(remote).map(|o| self.canonical_project(&o))
    }

    /// The project of a repository whose origin remote, already in
    /// `normalise_origin`'s canonical form, is `origin`: what a list's
    /// `project` holds. `project(remote)` is this of its canonical form.
    pub fn canonical_project(&self, origin: &str) -> ProjectId {
        ProjectId(self.mac(PROJECT_TAG, &[origin.as_bytes()]))
    }

    /// A session's status record (D3), by the session's id.
    pub fn session(&self, session: &str) -> RecordId {
        RecordId(self.mac(Kind::Session.byte(), &[session.as_bytes()]))
    }

    /// The list `key` of `project` (D4): one record per (project, key).
    pub fn list(&self, project: &ProjectId, key: &str) -> RecordId {
        RecordId(self.mac(Kind::List.byte(), &[&project.0, key.as_bytes()]))
    }

    /// An answer intent (D11), by its random answer id.
    pub fn answer(&self, answer: &[u8; 16]) -> RecordId {
        RecordId(self.mac(Kind::Answer.byte(), &[answer]))
    }

    /// The retraction of the answer intent `answer` by the device `by`
    /// (D11): a record of its own, so the intent stays write-once, and one
    /// per device, so another device writing first cannot take the
    /// sender's id.
    pub fn retraction(&self, answer: &[u8; 16], by: &DeviceId) -> RecordId {
        RecordId(self.mac(RETRACTION_TAG, &[answer, &by.0]))
    }

    /// The announcement that `device` joined the person's chain
    /// (onboarding R-ONB-32): one per device, from the device alone, so
    /// the registry, which cannot check it, holds it write-once.
    pub fn machine_added(&self, device: &DeviceId) -> RecordId {
        RecordId(self.mac(Kind::MachineAdded.byte(), &[&device.0]))
    }

    /// A project's record (projects D9), by the project: one per project,
    /// so a rename edits it in place.
    pub fn project_record(&self, project: &ProjectId) -> RecordId {
        RecordId(self.mac(Kind::Project.byte(), &[&project.0]))
    }

    /// One device's ledger record for one project and UTC day (projects
    /// D21), the day as `YYYY-MM-DD`. Unattributed sessions take an empty
    /// project part, which no project's 32 bytes can be.
    pub fn ledger(
        &self,
        device: &DeviceId,
        project: &super::ledger::LedgerProject,
        day: &str,
    ) -> RecordId {
        let p: &[u8] = match project {
            super::ledger::LedgerProject::Project(p) => &p.0,
            super::ledger::LedgerProject::Unattributed => &[],
        };
        RecordId(self.mac(Kind::Ledger.byte(), &[&device.0, p, day.as_bytes()]))
    }

    /// A backlog task (FL19), by its task id: one record per task.
    pub fn backlog(&self, task: &str) -> RecordId {
        RecordId(self.mac(Kind::Backlog.byte(), &[task.as_bytes()]))
    }

    /// A daemon's head (D8), by its device.
    pub fn head(&self, device: &DeviceId) -> RecordId {
        RecordId(self.mac(Kind::Head.byte(), &[&device.0]))
    }

    /// Segment `segment` of a daemon's change log (D21).
    pub fn changes(&self, device: &DeviceId, segment: u64) -> RecordId {
        RecordId(self.mac(Kind::Changes.byte(), &[&device.0, &segment.to_be_bytes()]))
    }
}

/// The id key record's plaintext, before sealing.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    revision: u64,
    key: String,
    signer: String,
    signature: String,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// What the id key record's writer signs: `LABEL_STORE_SIGNATURE_V1 ‖ 0x20
/// ‖ revision (8) ‖ signer (16) ‖ SHA-256(person) ‖ SHA-256(key)`.
fn signed_message(person: &str, revision: u64, signer: &DeviceId, key: &IdKey) -> Vec<u8> {
    let mut m = e2e::LABEL_STORE_SIGNATURE_V1.to_vec();
    m.push(ID_KEY_TAG);
    m.extend_from_slice(&revision.to_be_bytes());
    m.extend_from_slice(&signer.0);
    m.extend_from_slice(&super::sealed_hash(person.as_bytes()));
    m.extend_from_slice(&super::sealed_hash(&key.0));
    m
}

/// `key` at `revision`, signed by the writer and sealed to `person`'s
/// devices under the current generation.
pub fn seal(
    key: &IdKey,
    person: &str,
    revision: u64,
    by: &super::Writer<'_>,
) -> Result<Vec<u8>, Refusal> {
    let signature = by
        .signing
        .sign_labelled(
            StoreSignature::Record,
            &signed_message(person, revision, &by.device, key),
        )
        .map_err(|e| Refusal::Unreadable(e.0))?;
    let record = Record {
        revision,
        key: e2e::hex(&key.0),
        signer: by.device.to_string(),
        signature: e2e::hex(&signature),
    };
    let plain =
        zeroize::Zeroizing::new(serde_json::to_vec(&record).expect("the id key record encodes"));
    e2e::seal_to_person(
        by.keys,
        by.current_generation,
        Label::StoreIdKey,
        person.as_bytes(),
        &plain,
    )
    .map_err(|e| Refusal::Unreadable(e.0))
}

/// The id key record `sealed`, stored at `revision`, opened and checked:
/// `person`'s, at the revision the registry holds it at, signed by a
/// device on the list that is not the recovery kit.
pub fn open(
    sealed: &[u8],
    revision: u64,
    person: &str,
    r: &super::Reader<'_>,
) -> Result<IdKey, Refusal> {
    let plain = zeroize::Zeroizing::new(
        e2e::open_from_person(sealed, Label::StoreIdKey, person.as_bytes(), r.keys)
            .map_err(|e| Refusal::Unreadable(e.0))?,
    );
    let record: Record = serde_json::from_slice(&plain)
        .map_err(|_| Refusal::Unreadable("the id key record does not decode".into()))?;
    if record.revision != revision {
        return Err(Refusal::Unreadable(format!(
            "the id key is signed at revision {} but the registry holds it at {revision}",
            record.revision
        )));
    }
    let key = zeroize::Zeroizing::new(
        e2e::unhex(&record.key)
            .ok_or_else(|| Refusal::Unreadable("the id key is not hex".into()))?,
    );
    let key = IdKey(
        <[u8; 32]>::try_from(&key[..])
            .map_err(|_| Refusal::Unreadable("the id key is not 32 bytes".into()))?,
    );
    let signer = DeviceId::parse(&record.signer)
        .filter(|d| d.to_string() == record.signer)
        .ok_or_else(|| Refusal::Unreadable("its signer is not a device id".into()))?;
    let listed = r
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == signer && d.kind != DeviceKind::Recovery)
        .ok_or(Refusal::UnlistedSigner {
            signer: signer.to_string(),
        })?;
    let signature = e2e::unhex(&record.signature)
        .ok_or_else(|| Refusal::Unreadable("its signature is not hex".into()))?;
    listed
        .signing
        .verify_labelled(
            StoreSignature::Record,
            &signature,
            &signed_message(person, revision, &signer, &key),
        )
        .map_err(|_| Refusal::BadSignature {
            signer: signer.to_string(),
        })?;
    Ok(key)
}

/// Why the id key could not be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdKeyError {
    /// The registry refused, or the call failed.
    Store(StoreRefusal),
    /// The record it holds does not open or verify.
    Refused(Refusal),
}

impl std::fmt::Display for IdKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IdKeyError::Store(s) => write!(
                f,
                "the registry did not give the store's id key: {}",
                s.message
            ),
            IdKeyError::Refused(r) => write!(f, "the store's id key is refused: {r}"),
        }
    }
}

/// The id key, and the revision its record is at: the one the registry
/// holds, or, when there is none, one minted here and written expecting
/// none (D6). A write that loses a race reads the winner's and adopts it,
/// so two devices minting at once end with one key.
pub fn establish(
    store: &impl RecordStore,
    person: &str,
    by: &super::Writer<'_>,
    r: &super::Reader<'_>,
) -> Result<(IdKey, u64), IdKeyError> {
    let read = |store: &dyn RecordStore| -> Result<Option<(IdKey, u64)>, IdKeyError> {
        match store
            .get(RecordKind::StoreIdKey, 0)
            .map_err(IdKeyError::Store)?
        {
            Fetched::Record(row) => open(&row.sealed, row.revision, person, r)
                .map(|k| Some((k, row.revision)))
                .map_err(IdKeyError::Refused),
            Fetched::Absent | Fetched::Unchanged => Ok(None),
        }
    };
    if let Some(held) = read(store)? {
        return Ok(held);
    }
    let key = IdKey::mint();
    let sealed = seal(&key, person, 1, by).map_err(IdKeyError::Refused)?;
    match store.put(RecordKind::StoreIdKey, &sealed, 1, 0) {
        Ok(_) => Ok((key, 1)),
        Err(PutError::Conflict { .. }) => read(store)?.ok_or_else(|| {
            IdKeyError::Store(StoreRefusal {
                code: "record_conflict".into(),
                message: "another device wrote the id key, and the registry does not show it"
                    .into(),
            })
        }),
        Err(PutError::Refused(s)) => Err(IdKeyError::Store(s)),
    }
}

/// `key`, held at `revision`, rewrapped under the writer's current
/// generation at the next revision (D6): what the device that rotates the
/// user key writes. The key, and so every id, is unchanged.
pub fn rewrap(
    store: &impl RecordStore,
    key: &IdKey,
    revision: u64,
    person: &str,
    by: &super::Writer<'_>,
) -> Result<u64, IdKeyError> {
    let next = revision.checked_add(1).ok_or_else(|| {
        IdKeyError::Refused(Refusal::Unreadable(
            "the id key's revision has no next".into(),
        ))
    })?;
    let sealed = seal(key, person, next, by).map_err(IdKeyError::Refused)?;
    match store.put(RecordKind::StoreIdKey, &sealed, next, revision) {
        Ok(row) => Ok(row.revision),
        Err(PutError::Conflict { stored }) => Err(IdKeyError::Store(StoreRefusal {
            code: "record_conflict".into(),
            message: format!("the id key moved on to revision {stored}; read it again"),
        })),
        Err(PutError::Refused(s)) => Err(IdKeyError::Store(s)),
    }
}
