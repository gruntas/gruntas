//! A daemon's head (central state D8): its signed statement, published
//! with each presence refresh, of the session and change-log records it
//! writes, each at its version, and its signed publish time. A reader
//! holds what the registry served of that device to it (`Head::compare`):
//! a record the head names and the registry withheld, one served at an
//! older version than the head's, and one the head no longer names (a
//! record resurrected) are each reported. Lists have no single writer, so
//! no head names them: their chain and the readers' pins guard them (D7).
//!
//! A head is fresh while its receive time is within the presence lapse by
//! the reader's clock, as boards are read today (D8): that is the
//! reader's, given the time it received the head.
//!
//! The spec's "hash over the ids and versions" is the signature over the
//! head's body, which lists them: listing them lets a reader name the
//! record withheld, not only that one was.

use crate::device_chain::Chain;
use crate::e2e::{self, DeviceId, SigningKey};
use super::{IdKey, Kind, Opened, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One record a head names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeadEntry {
    /// `RecordId`, hex.
    pub id: String,
    pub kind: Kind,
    pub version: u64,
}

/// A head's body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    /// The writing device, hex: the record's signer.
    pub device: String,
    /// RFC 3339, the device's clock.
    pub published_at: String,
    /// Every session and change-log record the device writes, sorted by id.
    pub records: Vec<HeadEntry>,
}

/// What a machine's heartbeat says of its head (`Announcement::head_beat`):
/// the version its head record is at, as of `at_ms` by the machine's clock,
/// signed by the machine. A head nothing changed in need not be written
/// again to be fresh: the heartbeat vouches for the one served. A registry
/// that serves an older head than the beat names is caught, as is an old
/// beat replayed, by its signed time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Beat {
    pub version: u64,
    pub at_ms: i64,
    /// Ed25519 over the label, the device's id, `version` and `at_ms`, hex.
    pub signature: String,
}

/// A beat's signature is never another record's.
const LABEL_BEAT: &[u8] = b"gruntas/head-beat/v1";

fn beat_message(device: &DeviceId, version: u64, at_ms: i64) -> Vec<u8> {
    [LABEL_BEAT, &device.0, &version.to_be_bytes(), &at_ms.to_be_bytes()].concat()
}

impl Beat {
    /// `device`'s word at `at_ms` that its head is at `version`.
    pub fn sign(device: &DeviceId, version: u64, at_ms: i64, key: &SigningKey) -> Beat {
        Beat { version, at_ms, signature: e2e::hex(&key.sign(&beat_message(device, version, at_ms))) }
    }

    /// Whether `device`, on the reader's verified list, signed it.
    pub fn verified(&self, device: &DeviceId, chain: &Chain) -> bool {
        let signature = e2e::unhex(&self.signature).and_then(|s| <[u8; 64]>::try_from(s).ok());
        let signer = chain.devices().iter().find(|d| d.id() == *device).map(|d| d.signing);
        signature.zip(signer).is_some_and(|(s, key)| key.verify(&beat_message(device, self.version, self.at_ms), &s).is_ok())
    }

    /// Whether it makes a head served at `version` fresh at `now_ms`, by the
    /// reader's clock: that head is the one it names or a later one, and it
    /// was said within `lapse_ms`, give or take the two clocks' `skew_ms`.
    /// That the registry had it just now is the caller's to know.
    pub fn vouches(&self, version: u64, now_ms: i64, lapse_ms: i64, skew_ms: i64) -> bool {
        let age = now_ms.saturating_sub(self.at_ms);
        version >= self.version && age <= lapse_ms.saturating_add(skew_ms) && age >= -skew_ms
    }
}

/// What a reader found holding what it was served of a device to that
/// device's head.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadCheck {
    /// Named by the head, not served.
    pub withheld: Vec<RecordId>,
    /// Served at a lower version than the head names: (id, served, head's).
    pub behind: Vec<(RecordId, u64, u64)>,
    /// Served, signed by the device, but not named by its head: a record
    /// it no longer writes, resurrected.
    pub unlisted: Vec<RecordId>,
}

impl HeadCheck {
    pub fn is_clean(&self) -> bool {
        self.withheld.is_empty() && self.behind.is_empty() && self.unlisted.is_empty()
    }
}

impl Head {
    /// The registry's service of this device held to the head: `served`
    /// is every session and change-log record signed by the head's device
    /// that the reader holds, with its version. A version above the head's
    /// is newer than the head and fine.
    pub fn compare(&self, served: &[(RecordId, u64)]) -> HeadCheck {
        let named: BTreeMap<String, u64> = self.records.iter().map(|e| (e.id.clone(), e.version)).collect();
        let held: BTreeMap<String, (RecordId, u64)> = served.iter().map(|(id, v)| (id.to_string(), (*id, *v))).collect();
        let mut check = HeadCheck::default();
        for (id, &want) in &named {
            match held.get(id) {
                None => check.withheld.extend(RecordId::parse(id)),
                Some(&(rid, got)) if got < want => check.behind.push((rid, got, want)),
                Some(_) => {}
            }
        }
        check.unlisted = held.iter().filter(|(id, _)| !named.contains_key(*id)).map(|(_, (rid, _))| *rid).collect();
        check
    }
}

/// `head` sealed as the device's head record at `version`, replacing the
/// sealed bytes `previous` (none at the first). Its records are sorted
/// and its device is the writer.
pub fn seal_head(head: &Head, version: u64, previous: Option<&[u8]>, ids: &IdKey, by: &Writer<'_>) -> Result<(RecordId, Sealed), Refusal> {
    if head.device != by.device.to_string() {
        return Err(Refusal::Unreadable("a head is written only by its own device".into()));
    }
    let mut head = head.clone();
    head.records.sort_by(|a, b| a.id.cmp(&b.id));
    let body = serde_json::to_vec(&head).expect("a head encodes");
    let id = ids.head(&by.device);
    super::seal(&Write { kind: Kind::Head, id, version, previous, body: &body }, by).map(|s| (id, s))
}

/// The head record `stored`, opened against the reader's pin for it and
/// held to its own device: signed by the device it is about, at the id
/// the id key gives that device, naming only session and change-log
/// records.
pub fn open_head(stored: &Stored, pin: Option<&super::Pin>, ids: &IdKey, r: &Reader<'_>) -> Result<(Head, Opened), Refusal> {
    let opened = super::open(stored, pin, r)?;
    if opened.kind != Kind::Head || opened.id != ids.head(&opened.signer) {
        return Err(Refusal::Unreadable("it is not this device's head".into()));
    }
    let head: Head = opened.body()?;
    if head.device != opened.signer.to_string() {
        return Err(Refusal::Unreadable("the head is about another device than its signer".into()));
    }
    if head.records.iter().any(|e| !matches!(e.kind, Kind::Session | Kind::Changes) || RecordId::parse(&e.id).is_none()) {
        return Err(Refusal::Unreadable("the head names a record that is not a session or a change-log segment".into()));
    }
    head.published_at.parse::<jiff::Timestamp>().map_err(|_| Refusal::Unreadable("the head's publish time is not an RFC 3339 time".into()))?;
    Ok((head, opened))
}
