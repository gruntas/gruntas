//! The central state store's wire contract (central state spec, D1, D9,
//! D20; R-CST-1, R-CST-2, R-CST-5): what gruntas/cloud's registry and the
//! stand-in (`gruntas-devregistry`, `state.rs`) both serve.
//!
//! A person's store holds sealed records — a session's status, a list, an
//! answer, a retraction, a daemon's head, a change-log segment — keyed by
//! an HMAC id under the person's id key. The bytes are opaque here and to
//! the registry: what they are, how they are sealed and signed and how a
//! reader checks them is `gruntas_core`'s. Beside them the registry keeps
//! D9's envelope and nothing else: the id, the kind, the device that signed
//! the write, the version, its own sequence and time, and a push hint.
//!
//! - **Write**: `PUT /v1/users/{user_id}/state/records/{id}`, signed,
//!   `{"record": {"kind", "version", "replaces", "hint", "sealed"}}`:
//!   `200 {"record": Envelope}` when the stored version is `replaces` (0:
//!   none; a tombstone's is one above the version it removed, so a write
//!   that has not seen the removal conflicts, and one that has is written
//!   over it), `409 record_conflict` with the stored one in
//!   `details.version` when it is not. An id keeps its kind (`409 kind_mismatch`); an answer,
//!   retraction or machine_added is written once, even after its tombstone
//!   (`409 record_written`), and a machine_added is never removed (`409
//!   record_written`). Over `MAX_SEALED` is `413 record_too_large`.
//! - **Remove**: `DELETE /v1/users/{user_id}/state/records/{id}`, signed,
//!   `{"record": {"version"}}`, the live version: a tombstone one version
//!   above it, which the feed carries; `409 record_conflict` as a write,
//!   `404 no_record` for none or one already removed.
//! - **Feed**: `GET /v1/users/{user_id}/state/feed?since=N&wait=S`, signed:
//!   `{"records": [Envelope + sealed], "removed": [Envelope], "commands":
//!   [DeliveredCommand], "next", "more"}`. `since=0` is every live record; a
//!   cursor is what changed (`records`) and was removed (`removed`) after
//!   it, in sequence order. `commands` are the host commands sent the
//!   signing device after the cursor (from 0, every one waiting),
//!   unanswered and live, in the same sequence, as a presence refresh
//!   delivers them: a send wakes a held poll, so a daemon holding the feed
//!   is delivered one at once (D20, R-CST-18). A registry without them
//!   sends none, and the presence refresh still delivers them. With nothing
//!   after the cursor the registry may hold the call up to `wait` seconds
//!   (at most `LONGEST_WAIT`, the default) and answers at once on a write;
//!   one that only short-polls answers empty at once. `more` says a page
//!   was cut at its size: ask again with `next` at once. A page holds at
//!   least one record and stops before `PAGE_BYTES` of hex and envelopes,
//!   so it is read whole under the client's 1 MiB answer. A cursor past the
//!   feed's end is `422`: start again from 0. A snapshot's `next` is never
//!   0, an empty store's included, so the poll after it is held. A held
//!   poll whose device is revoked or removed meanwhile is refused `403
//!   device_revoked`.
//!
//! The id key itself (D6) is a person record (`sync::Client::
//! put_person_record`) of kind `ID_KEY`, minted with a write that replaces
//! revision 0, so the loser of two first mints conflicts and adopts the
//! winner's.
//!
//! Every call is signed by a device of the person that is not revoked or
//! removed; any other is refused as the person records are.

use crate::client::{slug_path, Client};
use crate::error::Error;
use crate::sync::{hex_bytes, nullable};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// The most sealed bytes a record takes (R-CST-4).
pub const MAX_SEALED: usize = 256 * 1024;
/// What a feed page's records take as sent, past its first: hex, and 512
/// bytes an envelope.
pub const PAGE_BYTES: usize = 768 * 1024;
/// A record id is an HMAC-SHA256: 32 bytes, 64 hex characters.
pub const ID_BYTES: usize = 32;
/// The longest a registry holds an empty poll (R-CST-5). The client's
/// quiet limit (30 seconds) is above it, so a held poll is never taken for
/// a stall.
pub const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// The person record kind the id key is kept under (D6).
pub const ID_KEY: &str = "id_key";
/// A write that names a version other than the stored one.
pub const CONFLICT: &str = "record_conflict";
/// A second write of a write-once id.
pub const WRITTEN: &str = "record_written";
/// A write of an id that holds another kind.
pub const KIND_MISMATCH: &str = "kind_mismatch";

/// What a record is (R-CST-1), the one thing beside its id the registry
/// knows of its content. `Unknown` is a kind this client does not know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Session,
    List,
    Answer,
    Retraction,
    Head,
    Changes,
    /// A machine joined the person's device chain (onboarding R-ONB-32):
    /// written once per added device, and never removed.
    MachineAdded,
    /// A project's record (projects D9).
    Project,
    /// One device's day for one project (projects D21).
    Ledger,
    /// One delegated task in the backlog (FL19).
    Backlog,
    #[default]
    #[serde(other)]
    Unknown,
}

impl Kind {
    /// Its name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Session => "session",
            Kind::List => "list",
            Kind::Answer => "answer",
            Kind::Retraction => "retraction",
            Kind::Head => "head",
            Kind::Changes => "changes",
            Kind::MachineAdded => "machine_added",
            Kind::Project => "project",
            Kind::Ledger => "ledger",
            Kind::Backlog => "backlog",
            Kind::Unknown => "unknown",
        }
    }

    /// An answer intent, its retraction and a machine's announcement are
    /// written once (D11, R-ONB-32).
    pub fn write_once(self) -> bool {
        matches!(self, Kind::Answer | Kind::Retraction | Kind::MachineAdded)
    }
}

/// What a push may say of a record (D9, D10): nothing, a decision needs
/// the person, an agent finished.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hint {
    #[default]
    None,
    NeedsYou,
    Finished,
    /// A hint this client does not know; never sent.
    #[serde(other)]
    Unknown,
}

/// A write: `sealed` at `version` under `id` (hex), only if the stored
/// version is `replaces` (0: none stored), `version` above it.
#[derive(Debug, Clone, Copy)]
pub struct Put<'a> {
    pub id: &'a str,
    pub kind: Kind,
    pub version: u64,
    pub replaces: u64,
    pub hint: Hint,
    pub sealed: &'a [u8],
}

/// A record as the registry holds it: D9's envelope, and the bytes in a
/// feed's `records` (empty in a write's or removal's answer, and in a
/// tombstone). `device` is the one that signed the write, or the removal
/// for a tombstone; `seq` and `updated_at` are the registry's.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Stored {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub kind: Kind,
    #[serde(default, deserialize_with = "nullable")]
    pub version: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub device: String,
    #[serde(default, deserialize_with = "nullable")]
    pub seq: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_at: String,
    #[serde(default, deserialize_with = "nullable")]
    pub hint: Hint,
    #[serde(default, deserialize_with = "hex_bytes")]
    pub sealed: Vec<u8>,
}

/// One answer of the feed: the live records changed after the cursor, the
/// tombstones, the host commands sent this device, the cursor to ask with
/// next, and whether more is there at once.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Feed {
    #[serde(default, deserialize_with = "nullable")]
    pub records: Vec<Stored>,
    #[serde(default, deserialize_with = "nullable")]
    pub removed: Vec<Stored>,
    #[serde(default, deserialize_with = "nullable")]
    pub commands: Vec<crate::sync::DeliveredCommand>,
    #[serde(default, deserialize_with = "nullable")]
    pub next: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub more: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct StoredAnswer {
    #[serde(default, deserialize_with = "nullable")]
    record: Stored,
}

/// Where a push's link opens its item: the inbox, which the Mini App opens
/// too, at `?item=` the record's id.
pub const PUSH_INBOX: &str = "https://keys.gruntas.com/inbox?item=";

/// A push for a record (D10, R-CST-20): fixed text, and a link to the
/// item that names only the record's id, which the registry holds in the
/// clear anyway. Nothing from the record reaches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Push {
    pub text: &'static str,
    pub link: String,
}

/// The push a write of record `id` with `hint` sends, when `before`, the
/// hint of the version it replaced, did not ask for the same: a list
/// rewritten while its decision waits pushes once. What gruntas/cloud's
/// registry sends, and the stand-in keeps for its tests (`GET /_pushes`).
pub fn push(hint: Hint, before: Option<Hint>, id: &str) -> Option<Push> {
    let text = match hint {
        Hint::NeedsYou => "A decision needs you",
        Hint::Finished => "An agent finished",
        Hint::None | Hint::Unknown => return None,
    };
    (before != Some(hint)).then(|| Push { text, link: format!("{PUSH_INBOX}{id}") })
}

/// The stored version a `record_conflict` names.
pub fn conflict_version(e: &Error) -> Option<u64> {
    (e.code() == CONFLICT).then(|| e.body.get("details").and_then(|d| d.get("version")).and_then(Value::as_u64)).flatten()
}

impl Client {
    /// Writes a record (`Put`), signed by this device. Sent once: a retry
    /// after a lost answer would conflict with its own write, so the
    /// caller reads the feed instead.
    pub fn put_state_record(&self, put: &Put) -> Result<Stored, Error> {
        let body = json!({ "record": {
            "kind": put.kind, "version": put.version, "replaces": put.replaces, "hint": put.hint,
            "sealed": crate::client::hex(put.sealed),
        } });
        let path = format!("{}/state/records/{}", self.state_path()?, slug_path(put.id));
        let (answer, _): (StoredAnswer, u16) = self.call_as_device("PUT", &path, Some(body), 1, None)?;
        Ok(answer.record)
    }

    /// Removes the record `id` at its live `version`, leaving a tombstone
    /// one version above it, which the feed carries. Signed by this device; sent once.
    pub fn remove_state_record(&self, id: &str, version: u64) -> Result<Stored, Error> {
        let body = json!({ "record": { "version": version } });
        let path = format!("{}/state/records/{}", self.state_path()?, slug_path(id));
        let (answer, _): (StoredAnswer, u16) = self.call_as_device("DELETE", &path, Some(body), 1, None)?;
        Ok(answer.record)
    }

    /// The feed after `since` (0: every live record), held up to `wait`
    /// (whole seconds, rounded up, at most `LONGEST_WAIT`) while there is
    /// nothing.
    /// Signed by this device.
    pub fn state_feed(&self, since: u64, wait: Duration) -> Result<Feed, Error> {
        self.state_feed_of(since, wait, &[])
    }

    /// `state_feed`, giving only records of `kinds` (every kind when
    /// empty), host commands always: the poll is held while only records
    /// of other kinds come, and an empty answer's `next` passes them. A
    /// registry that does not know the filter gives every kind, as before.
    /// Signed by this device.
    pub fn state_feed_of(&self, since: u64, wait: Duration, kinds: &[Kind]) -> Result<Feed, Error> {
        let wait = wait.min(LONGEST_WAIT).as_millis().div_ceil(1000);
        let mut path = format!("{}/state/feed?since={since}&wait={wait}", self.state_path()?);
        if !kinds.is_empty() {
            let named: Vec<&str> = kinds.iter().map(|k| k.name()).collect();
            path.push_str(&format!("&kinds={}", named.join(",")));
        }
        Ok(self.call_as_device("GET", &path, None, 3, None)?.0)
    }
}
