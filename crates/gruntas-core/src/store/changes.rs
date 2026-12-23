//! A daemon's change log in the store (central state D21, R-CST-19): its
//! sessions' transitions and reports and its lists' events (`Change`), the
//! last 24 hours of them, as sealed segments of at most `SEGMENT_MOST`
//! bytes, each padded to a power of two (R-CST-4).
//!
//! A segment holds the changes of one hour of the daemon's clock, in the
//! order logged, split into parts when one hour's would not fit: its
//! number is `hour << 8 | part` (`segments`). Changes are only ever added
//! at the end of the log and cut from its start, so a segment once full
//! does not change again; the hour being logged is rewritten as it grows,
//! and a segment past the day is removed. The daemon's head names every
//! segment it writes (D8), so a reader catches one withheld, behind or
//! resurrected, as it does session records.
//!
//! Its id is `IdKey::changes` of the device and the segment's number: a
//! reader holds the record to both, and to its signer.

use super::{IdKey, Kind, Opened, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use crate::host_command::Change;
use serde::{Deserialize, Serialize};

/// The most a segment takes sealed (R-CST-19).
pub const SEGMENT_MOST: usize = 64 * 1024;
/// What the changes of one segment may take, as each is signed inside
/// the seal (its JSON, escaped once more as the body's string): within
/// `SEGMENT_MOST` with room for the signature's framing and the seal.
pub const SEGMENT_BODY: usize = 60 * 1024;
/// The most parts one hour's changes are split into.
const PARTS: u64 = 256;

/// A segment's body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    /// The writing device, hex: the record's signer.
    pub device: String,
    /// RFC 3339, the writing device's clock.
    pub published_at: String,
    /// Its number (`segments`), which its id names.
    pub segment: u64,
    /// Oldest first.
    pub changes: Vec<Change>,
}

/// What `change` takes in a segment's signed body.
fn size(change: &Change) -> usize {
    serde_json::to_string(change)
        .ok()
        .and_then(|j| serde_json::to_string(&j).ok())
        .map_or(usize::MAX, |s| s.len() + 1)
}

/// `log` (oldest first) as its segments, by number: each hour's changes
/// (by `at`, the daemon's clock) in parts of at most `SEGMENT_BODY`. A
/// change whose time does not read, or that alone would not fit, is left
/// out; so are the parts of one hour past the 256th.
pub fn segments(log: &[Change]) -> Vec<(u64, Vec<Change>)> {
    let mut out: Vec<(u64, Vec<Change>)> = Vec::new();
    let mut taken = 0usize;
    for c in log {
        let Some(hour) =
            c.at.parse::<jiff::Timestamp>()
                .ok()
                .and_then(|t| u64::try_from(t.as_second()).ok())
                .map(|s| s / 3600)
        else {
            continue;
        };
        let need = size(c);
        if need > SEGMENT_BODY {
            continue;
        }
        match out.last_mut() {
            Some((n, part)) if *n / PARTS == hour && taken + need <= SEGMENT_BODY => {
                part.push(c.clone());
                taken += need;
            }
            // The hour's parts are spent.
            Some((n, _)) if *n / PARTS == hour && (*n + 1) % PARTS == 0 => {}
            Some((n, _)) if *n / PARTS == hour => {
                let next = *n + 1;
                out.push((next, vec![c.clone()]));
                taken = need;
            }
            _ => {
                out.push((hour * PARTS, vec![c.clone()]));
                taken = need;
            }
        }
    }
    out
}

/// `segment` sealed as its device's change-log segment at `version`,
/// replacing the sealed bytes `previous` (none at the first). Refused
/// over `SEGMENT_MOST`, naming it.
pub fn seal_segment(
    segment: &Segment,
    version: u64,
    previous: Option<&[u8]>,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    if segment.device != by.device.to_string() {
        return Err(Refusal::Unreadable(
            "a change-log segment is written only by its own device".into(),
        ));
    }
    let body = serde_json::to_vec(segment).expect("a segment encodes");
    let id = ids.changes(&by.device, segment.segment);
    let sealed = super::seal(
        &Write {
            kind: Kind::Changes,
            id,
            version,
            previous,
            body: &body,
        },
        by,
    )?;
    if sealed.bytes.len() > SEGMENT_MOST {
        return Err(Refusal::TooLarge {
            kind: Kind::Changes,
            size: sealed.bytes.len(),
            most: SEGMENT_MOST,
        });
    }
    Ok((id, sealed))
}

/// The change-log segment `stored`, opened against the reader's pin for it
/// and held to its id, its signer and `SEGMENT_MOST`.
pub fn open_segment(
    stored: &Stored,
    pin: Option<&super::Pin>,
    ids: &IdKey,
    r: &Reader<'_>,
) -> Result<(Segment, Opened), Refusal> {
    if stored.sealed.len() > SEGMENT_MOST {
        return Err(Refusal::TooLarge {
            kind: Kind::Changes,
            size: stored.sealed.len(),
            most: SEGMENT_MOST,
        });
    }
    let opened = super::open(stored, pin, r)?;
    if opened.kind != Kind::Changes {
        return Err(Refusal::Unreadable("it is not a change-log segment".into()));
    }
    let segment: Segment = opened.body()?;
    if segment.device != opened.signer.to_string() {
        return Err(Refusal::Unreadable(
            "the change-log segment is about another device than its signer".into(),
        ));
    }
    if opened.id != ids.changes(&opened.signer, segment.segment) {
        return Err(Refusal::Unreadable(
            "the change-log segment holds another segment than its id names".into(),
        ));
    }
    Ok((segment, opened))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::TaskState;

    fn change(at: &str, summary: &str) -> Change {
        Change {
            session: "s1".into(),
            at: at.into(),
            state: Some(TaskState::Working),
            summary: (!summary.is_empty()).then(|| summary.to_string()),
            list: None,
            project: None,
            upgrade: None,
        }
    }

    /// D21: a segment per hour, in order; an hour too full for one split
    /// into parts, each within the body's room; the same log gives the
    /// same segments, and one change more changes only the last.
    #[test]
    fn cs07_segments_are_hours_split_into_parts_within_the_cap() {
        let log = vec![
            change("2026-12-04T10:00:00Z", ""),
            change("2026-12-04T10:59:59Z", ""),
            change("2026-12-04T11:00:00Z", ""),
            change("not a time", ""),
        ];
        let s = segments(&log);
        let hour =
            |t: &str| t.parse::<jiff::Timestamp>().unwrap().as_second() as u64 / 3600 * PARTS;
        assert_eq!(
            s.iter().map(|(n, c)| (*n, c.len())).collect::<Vec<_>>(),
            [
                (hour("2026-12-04T10:00:00Z"), 2),
                (hour("2026-12-04T11:00:00Z"), 1)
            ]
        );
        let long = "x".repeat(2000);
        let busy: Vec<Change> = (0..100)
            .map(|i| change(&format!("2026-12-04T10:{:02}:00Z", i % 60), &long))
            .collect();
        let parts = segments(&busy);
        assert!(
            parts.len() > 1
                && parts
                    .iter()
                    .all(|(n, _)| n / PARTS * PARTS == hour("2026-12-04T10:00:00Z"))
        );
        assert!(
            parts
                .iter()
                .all(|(_, c)| c.iter().map(size).sum::<usize>() <= SEGMENT_BODY)
        );
        assert_eq!(parts.iter().map(|(_, c)| c.len()).sum::<usize>(), 100);
        let mut more = busy.clone();
        more.push(change("2026-12-04T10:59:00Z", ""));
        let again = segments(&more);
        assert_eq!(again[..parts.len() - 1], parts[..parts.len() - 1]);
    }
}
