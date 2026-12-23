//! The ledger record (projects spec D21; R-PRJ-19, R-PRJ-20): one sealed
//! record per (device, project, UTC day), kept 90 days, that says what one
//! machine did for one project on one day.
//!
//! Its **activity part** holds sessions, turns and active minutes (minutes
//! in which a turn ran); its **cost part** holds tokens and US dollars by
//! account and model, priced on the writing machine when it wrote the
//! record, from the price table `gruntas sessions` uses, with the tokens
//! kept so the history can be re-priced. A turn counts on the UTC day it
//! started, under its session's starting project; a session that cannot be
//! tied to a project counts under `Unattributed`.
//!
//! Only the activity part is ever shown to a shared project's other
//! readers (D21, D27): `LedgerRecord::activity_part` is what a later
//! build re-puts under a shared project's key, and the cost part stays
//! sealed to its person.
//!
//! **Its id** is `IdKey::ledger` of the writing device, the project (or
//! none, for unattributed) and the day, so each machine writes its own and
//! a reader sums them, each "as last reported". A reader holds the body to
//! that id and to its signer: a record whose device, project or day is not
//! the one its id names, or whose device is not the one that signed it, is
//! refused. Sealing and opening are the central store's, so a stale
//! record served again is refused as a rollback and never counted twice.
//!
//! **Retention**: each machine deletes its own records older than
//! `RETENTION_DAYS` (`expired`); no machine removes another's.

use super::id_key::ProjectId;
use super::{IdKey, Kind, Opened, Pin, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use crate::e2e::{self, DeviceId};
use serde::{Deserialize, Serialize};

/// How long a machine keeps its own ledger records, in days (D21).
pub const RETENTION_DAYS: i32 = 90;
/// The most cost lines one record holds.
pub const MAX_COSTS: usize = 64;
/// Minutes in a UTC day: the most active minutes a day holds.
pub const MINUTES_PER_DAY: u32 = 24 * 60;
/// The longest account or model name, in bytes.
pub const MAX_NAME: usize = 128;

/// What a ledger record counts under: a project, or the sessions that
/// could not be tied to one. On the wire, the project's id in hex, or
/// `"unattributed"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LedgerProject {
    Project(ProjectId),
    Unattributed,
}

impl LedgerProject {
    const UNATTRIBUTED: &'static str = "unattributed";

    fn wire(&self) -> String {
        match self {
            LedgerProject::Project(p) => e2e::hex(&p.0),
            LedgerProject::Unattributed => Self::UNATTRIBUTED.into(),
        }
    }

    fn parse(s: &str) -> Option<LedgerProject> {
        if s == Self::UNATTRIBUTED {
            return Some(LedgerProject::Unattributed);
        }
        (s.len() == 64 && !s.bytes().any(|b| b.is_ascii_uppercase()))
            .then(|| e2e::unhex(s))
            .flatten()
            .and_then(|b| b.try_into().ok())
            .map(|b| LedgerProject::Project(ProjectId(b)))
    }
}

impl Serialize for LedgerProject {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.wire())
    }
}

impl<'de> Deserialize<'de> for LedgerProject {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        LedgerProject::parse(&s).ok_or_else(|| {
            serde::de::Error::custom("a ledger project is 32 bytes of hex or \"unattributed\"")
        })
    }
}

/// The activity part (D21): the only part a shared project's readers see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    /// Sessions with a turn that started this day.
    pub sessions: u32,
    /// Turns that started this day.
    pub turns: u32,
    /// Minutes of this day in which a turn ran.
    pub active_minutes: u32,
}

/// One line of the cost part: what one account and model spent this day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub account: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// US dollars in millionths, priced on the writing machine when written.
    pub usd_micros: u64,
}

/// The ledger record's body, as signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerRecord {
    /// The writing device, hex: the record's signer.
    pub device: String,
    pub project: LedgerProject,
    /// The UTC day, `YYYY-MM-DD`.
    pub day: String,
    /// RFC 3339, the writing device's clock: what "as last reported" reads.
    pub written_at: String,
    pub activity: Activity,
    pub cost: Vec<Cost>,
}

/// The activity part alone, as a shared project's readers get it (D27).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPart {
    pub device: String,
    pub project: LedgerProject,
    pub day: String,
    pub written_at: String,
    pub activity: Activity,
}

impl LedgerRecord {
    /// The record without its cost part.
    pub fn activity_part(&self) -> ActivityPart {
        ActivityPart {
            device: self.device.clone(),
            project: self.project,
            day: self.day.clone(),
            written_at: self.written_at.clone(),
            activity: self.activity,
        }
    }

    /// Held to the record's bounds: a device id, a real UTC day, an RFC
    /// 3339 time, no more active minutes than a day has, at most
    /// `MAX_COSTS` cost lines, one per account and model, each named
    /// within `MAX_NAME` bytes, with no control character.
    pub fn check(&self) -> Result<(), String> {
        DeviceId::parse(&self.device)
            .filter(|d| d.to_string() == self.device)
            .ok_or("the ledger record's device is not a device id")?;
        day(&self.day)?;
        self.written_at
            .parse::<jiff::Timestamp>()
            .map_err(|_| "the ledger record's time is not RFC 3339")?;
        if self.activity.active_minutes > MINUTES_PER_DAY {
            return Err(format!(
                "a day has {MINUTES_PER_DAY} minutes, not {}",
                self.activity.active_minutes
            ));
        }
        if self.cost.len() > MAX_COSTS {
            return Err(format!(
                "a ledger record holds at most {MAX_COSTS} cost lines"
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for c in &self.cost {
            if !seen.insert((c.account.as_str(), c.model.as_str())) {
                return Err(format!(
                    "the ledger record holds two cost lines for {} on {}",
                    c.model.escape_debug(),
                    c.account.escape_debug()
                ));
            }
            for (what, s) in [("account", &c.account), ("model", &c.model)] {
                if s.is_empty() || s.len() > MAX_NAME || s.chars().any(char::is_control) {
                    return Err(format!(
                        "a cost line's {what} is empty, over {MAX_NAME} bytes or holds a control character"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// `s` as a UTC day, `YYYY-MM-DD` exactly.
fn day(s: &str) -> Result<jiff::civil::Date, String> {
    s.parse::<jiff::civil::Date>()
        .ok()
        .filter(|d| d.to_string() == s)
        .ok_or_else(|| format!("{} is not a day, YYYY-MM-DD", s.escape_debug()))
}

/// Whether the record of `day` is past retention on `today` (both
/// `YYYY-MM-DD`, UTC): older than `RETENTION_DAYS`, so its writer deletes
/// it. A day that does not read is expired: nothing keeps it.
pub fn expired(day_: &str, today: &str) -> bool {
    match (day(day_), day(today)) {
        (Ok(d), Ok(t)) => t
            .since(d)
            .map_or(true, |span| span.get_days() > RETENTION_DAYS),
        _ => true,
    }
}

/// The UTC day of `t`, `YYYY-MM-DD`: the day a turn started counts on.
pub fn day_of(t: jiff::Timestamp) -> String {
    t.to_zoned(jiff::tz::TimeZone::UTC).date().to_string()
}

/// `record` sealed at its id (`IdKey::ledger` of its device, project and
/// day), at `version`, replacing the sealed bytes `previous` (none at the
/// first). Written only by its own device, within its bounds.
pub fn seal_ledger(
    record: &LedgerRecord,
    version: u64,
    previous: Option<&[u8]>,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    if record.device != by.device.to_string() {
        return Err(Refusal::Unreadable(
            "a ledger record is written only by its own device".into(),
        ));
    }
    record.check().map_err(Refusal::Unreadable)?;
    let body = serde_json::to_vec(record).expect("a ledger record encodes");
    let id = ids.ledger(&by.device, &record.project, &record.day);
    super::seal(
        &Write {
            kind: Kind::Ledger,
            id,
            version,
            previous,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

/// The ledger record `stored`, opened against the reader's pin for it
/// (a stale one served again refused as a rollback) and held to its id
/// and signer: the device, project and day its id names, signed by that
/// device, within bounds.
pub fn open_ledger(
    stored: &Stored,
    pin: Option<&Pin>,
    ids: &IdKey,
    r: &Reader<'_>,
) -> Result<(LedgerRecord, Opened), Refusal> {
    open_ledger_checked(super::open(stored, pin, r)?, ids)
}

/// `open_ledger`'s, of a shared project's store: opened against its readers'
/// device lists, held to the project's id key (the projects spec, D28).
pub fn open_ledger_shared(
    stored: &Stored,
    pin: Option<&Pin>,
    ids: &IdKey,
    r: &super::SharedReader<'_>,
) -> Result<(LedgerRecord, Opened), Refusal> {
    open_ledger_checked(super::open_shared(stored, pin, r)?, ids)
}

fn open_ledger_checked(opened: Opened, ids: &IdKey) -> Result<(LedgerRecord, Opened), Refusal> {
    if opened.kind != Kind::Ledger {
        return Err(Refusal::Unreadable("it is not a ledger record".into()));
    }
    let record: LedgerRecord = opened.body()?;
    record.check().map_err(Refusal::Unreadable)?;
    if record.device != opened.signer.to_string() {
        return Err(Refusal::Unreadable(
            "the ledger record is about another device than its signer".into(),
        ));
    }
    if ids.ledger(&opened.signer, &record.project, &record.day) != opened.id {
        return Err(Refusal::Unreadable(
            "the ledger record holds another device, project or day than its id names".into(),
        ));
    }
    Ok((record, opened))
}
