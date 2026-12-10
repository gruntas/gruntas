//! Designation (the assistant's D13, D14): which machine the assistant
//! acts from, on which account, reaching which machines, under which
//! epoch, on a lease the person renews.
//!
//! Every change here is the person's, made on a terminal: `on` designates
//! a machine under a new epoch (or, run on the designated machine while it
//! is on, renews the lease and keeps the epoch); `off` raises the epoch,
//! so every target refuses what was sent under the old one; `move`
//! re-designates under a new epoch, naming the designation before it, and
//! cancels the approved plans; `renew` restarts the lease and keeps the
//! epoch; `resume` lifts a cap pause and keeps the epoch.
//!
//! The reach is chosen here too (`reach`): every machine of the person's
//! that would let an agent steer more than its own children, and every
//! machine the person names. A machine set to `steer: children`, or one
//! that has not said its setting, is left out unless named.
//!
//! Pure code: `update` reads, changes and writes the assistant record
//! through any `RecordStore`, re-reading and reapplying the change when
//! another write landed first.

use super::attributed::{self, AttributedRecord, ReadError, WriteError};
use super::{
    AssistantRecord, Designation, Fetched, LEASE_SECONDS, MAX_REACH, OpenRecord, Opened, Pause,
    PreviousDesignation, PutError, RecordKind, RecordRefusal, RecordStore, open_stored,
    seal_record,
};
use crate::e2e::{DeviceId, SigningKey};
use crate::presence::Steer;

/// The lease's last days, in which `gruntas brief` asks to renew it (D13).
pub const RENEWAL_WINDOW_SECONDS: i64 = 3 * 24 * 60 * 60;

/// How many times `update` re-reads and reapplies after a conflict before
/// it reports one.
const ATTEMPTS: usize = 3;

/// One of the person's machines as `on` and `move` weigh it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// Its device id, in hex.
    pub device: String,
    /// Its name on the device list.
    pub name: String,
    /// Its `steer` setting as it last announced it; none when it never
    /// said (never announced, or a gruntas from before the assistant).
    pub steer: Option<Steer>,
}

/// Why a machine is left out of the reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// Its `steer` setting is `children`.
    Children,
    /// It has not said its `steer` setting.
    Unknown,
}

impl std::fmt::Display for Skipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Skipped::Children => "its steer setting is children",
            Skipped::Unknown => "it has not said its steer setting (offline since before this gruntas, or never online)",
        })
    }
}

/// The machines the assistant would reach, and those left out with why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    pub reach: Vec<Machine>,
    pub skipped: Vec<(Machine, Skipped)>,
}

impl Reach {
    /// The reach's device ids, as the designation keeps them.
    pub fn devices(&self) -> Vec<String> {
        self.reach.iter().map(|m| m.device.clone()).collect()
    }
}

/// The reach among `machines` (D13): each one set to `steer: attended` or
/// `any`, and each one `named` (device ids) whatever its setting; a
/// machine set to `children`, or that never said, is skipped unless named.
pub fn reach(machines: &[Machine], named: &[String]) -> Reach {
    let mut out = Reach::default();
    for m in machines {
        match m.steer {
            _ if named.contains(&m.device) => out.reach.push(m.clone()),
            Some(Steer::Attended | Steer::Any) => out.reach.push(m.clone()),
            Some(Steer::Children) => out.skipped.push((m.clone(), Skipped::Children)),
            Some(Steer::Other) | None => out.skipped.push((m.clone(), Skipped::Unknown)),
        }
    }
    out
}

/// What `on` and `move` designate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Designate {
    /// The machine, in hex.
    pub device: String,
    pub account: String,
    /// The harness the person named (`--harness`), as `gruntas run` names
    /// it; none for the account's own.
    pub harness: Option<String>,
    /// The reach, device ids in hex.
    pub reach: Vec<String>,
    /// `HH:MM`, the designated machine's local time.
    pub brief: String,
}

/// What a change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turned {
    /// Designated under a new epoch.
    On,
    /// The lease restarted, the epoch kept.
    Renewed,
    Off,
    Moved,
    Resumed,
}

/// Why a change was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesignationRefusal {
    /// `on` from another machine than the designated one, or naming
    /// another, while the assistant is on.
    AlreadyOn { device: String },
    /// The change needs the assistant on.
    Off,
    /// `move` to the machine it is on.
    AlreadyThere,
    /// More machines than a designation reaches.
    TooMany { machines: usize },
    /// A brief time that is not `HH:MM`.
    BadBrief(String),
    /// The record moved to another epoch since the person was shown it:
    /// what they said yes to no longer stands.
    Changed { shown: u64, now: u64 },
}

impl DesignationRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            DesignationRefusal::AlreadyOn { .. } => "assistant_on",
            DesignationRefusal::Off => "assistant_off",
            DesignationRefusal::AlreadyThere => "assistant_there",
            DesignationRefusal::TooMany { .. } => "too_many_machines",
            DesignationRefusal::BadBrief(_) => "bad_brief_time",
            DesignationRefusal::Changed { .. } => "record_changed",
        }
    }
}

impl std::fmt::Display for DesignationRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DesignationRefusal::AlreadyOn { device } => write!(
                f,
                "the assistant is on device {device}: renew it with `gruntas assistant on --host <that machine>`, or move it with `gruntas assistant move <machine>`"
            ),
            DesignationRefusal::Off => {
                f.write_str("the assistant is off: `gruntas assistant on` turns it on")
            }
            DesignationRefusal::AlreadyThere => {
                f.write_str("the assistant is on that machine already")
            }
            DesignationRefusal::TooMany { machines } => write!(
                f,
                "the assistant reaches at most {MAX_REACH} machines, not {machines}"
            ),
            DesignationRefusal::BadBrief(t) => write!(
                f,
                "{:?} is not a brief time: give it as HH:MM, 24-hour",
                t.escape_debug().to_string()
            ),
            DesignationRefusal::Changed { shown, now } => write!(
                f,
                "the assistant record moved from epoch {shown} to epoch {now} while you were asked (another device turned it off, on or moved it), so nothing was changed; run it again"
            ),
        }
    }
}

/// Whether `t` is a brief time: `HH:MM`, 00:00 to 23:59.
pub fn brief_time(t: &str) -> Result<(), DesignationRefusal> {
    let ok = matches!(t.as_bytes(), [h1, h2, b':', m1, m2] if [h1, h2, m1, m2].iter().all(|b| b.is_ascii_digit()) && (h1 - b'0') * 10 + (h2 - b'0') < 24 && (m1 - b'0') < 6);
    if ok {
        Ok(())
    } else {
        Err(DesignationRefusal::BadBrief(t.to_string()))
    }
}

/// The record still at the epoch the person was shown: a yes is to what
/// they saw, never to what another device made of it since.
fn shown(record: &AssistantRecord, seen: u64) -> Result<(), DesignationRefusal> {
    if record.epoch != seen {
        return Err(DesignationRefusal::Changed {
            shown: seen,
            now: record.epoch,
        });
    }
    Ok(())
}

fn checked(want: &Designate) -> Result<(), DesignationRefusal> {
    brief_time(&want.brief)?;
    if want.reach.len() > MAX_REACH {
        return Err(DesignationRefusal::TooMany {
            machines: want.reach.len(),
        });
    }
    Ok(())
}

/// `gruntas assistant on` (D13), the person having been shown the record
/// at epoch `seen`. With the assistant off: `want` designated under a new
/// epoch, naming the designation before it, its lease starting `now`. With
/// it on and `want` naming the designated machine: the lease renewed (the
/// epoch kept) with `want`'s account, harness, reach and brief time, which
/// the person saw listed. Anything else while it is on is refused: a move is
/// `move_to`'s. A record at another epoch than `seen` is refused, so a yes
/// to a renewal never turns the assistant back on after an `off`.
pub fn turn_on(
    record: &AssistantRecord,
    want: &Designate,
    seen: u64,
    now: jiff::Timestamp,
) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    checked(want)?;
    shown(record, seen)?;
    let mut next = record.clone();
    if let Some(d) = record.current() {
        if want.device != d.device {
            return Err(DesignationRefusal::AlreadyOn {
                device: d.device.clone(),
            });
        }
        next.designation = Some(Designation {
            account: want.account.clone(),
            harness: want.harness.clone(),
            reach: want.reach.clone(),
            brief: want.brief.clone(),
            lease_start: now.to_string(),
            ..d.clone()
        });
        return Ok((next, Turned::Renewed));
    }
    next.epoch = record.epoch + 1;
    next.designation = Some(designation(
        want,
        next.epoch,
        record.designation.as_ref(),
        now,
    ));
    Ok((next, Turned::On))
}

/// `gruntas brief`'s renewal, a yes on a terminal to the record shown at
/// epoch `seen` (D13): the lease restarted `now`, the epoch and everything
/// else kept.
pub fn renew(
    record: &AssistantRecord,
    seen: u64,
    now: jiff::Timestamp,
) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    shown(record, seen)?;
    let d = record.current().ok_or(DesignationRefusal::Off)?;
    let mut next = record.clone();
    next.designation = Some(Designation {
        lease_start: now.to_string(),
        ..d.clone()
    });
    Ok((next, Turned::Renewed))
}

/// `gruntas assistant off` (D13): the epoch raised, so every target
/// refuses what the designated machine sends under the old one. The
/// designation is kept, under its old epoch, for the next `on` to name;
/// the approved plans, void under the new epoch, are dropped.
pub fn turn_off(record: &AssistantRecord) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    record.current().ok_or(DesignationRefusal::Off)?;
    let mut next = record.clone();
    next.epoch += 1;
    next.plans.clear();
    next.brief_asked = None;
    Ok((next, Turned::Off))
}

/// `gruntas assistant move <machine>` (D13): `want` designated under a new
/// epoch, naming the current designation as the one before it, whose
/// notebook the new machine adopts; the plans in flight cancelled. The old
/// machine stops when it sees the new epoch.
pub fn move_to(
    record: &AssistantRecord,
    want: &Designate,
    seen: u64,
    now: jiff::Timestamp,
) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    checked(want)?;
    shown(record, seen)?;
    let d = record.current().ok_or(DesignationRefusal::Off)?;
    if d.device == want.device {
        return Err(DesignationRefusal::AlreadyThere);
    }
    let mut next = record.clone();
    next.epoch = record.epoch + 1;
    next.designation = Some(designation(want, next.epoch, Some(d), now));
    next.plans.clear();
    // An ask the old machine took is not the new one's to start again.
    next.brief_asked = None;
    Ok((next, Turned::Moved))
}

/// `gruntas assistant resume` (D14): a cap pause lifted, the epoch kept.
/// The designated daemon lifts every pause that began before `now`
/// (`pause_lifted`).
pub fn resume(
    record: &AssistantRecord,
    now: jiff::Timestamp,
) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    record.current().ok_or(DesignationRefusal::Off)?;
    let mut next = record.clone();
    next.resumed_at = Some(now.to_string());
    Ok((next, Turned::Resumed))
}

/// Whether `sealed` must be kept: a device on the person's list now
/// vouches for it (`super::authenticate`,
/// `open_record`'s own check), or it is sealed in a format newer than this
/// build reads, which a newer gruntas wrote.
fn kept(sealed: &[u8], kind: RecordKind, at: &OpenRecord<'_>) -> bool {
    sealed.first().is_some_and(|&v| v > crate::e2e::PERSON_V1)
        || super::authenticate(sealed, kind, at).is_ok()
}

fn designation(
    want: &Designate,
    epoch: u64,
    before: Option<&Designation>,
    now: jiff::Timestamp,
) -> Designation {
    Designation {
        device: want.device.clone(),
        account: want.account.clone(),
        harness: want.harness.clone(),
        epoch,
        previous: before.map(|b| PreviousDesignation {
            device: b.device.clone(),
            epoch: b.epoch,
        }),
        reach: want.reach.clone(),
        lease_start: now.to_string(),
        brief: want.brief.clone(),
    }
}

/// When `d`'s lease lapses: `LEASE_SECONDS` after it started. None when its
/// start does not read, which the basis check takes as lapsed.
pub fn lease_lapses(d: &Designation) -> Option<jiff::Timestamp> {
    d.lease_start
        .parse::<jiff::Timestamp>()
        .ok()?
        .checked_add(jiff::SignedDuration::from_secs(LEASE_SECONDS))
        .ok()
}

/// Whether `gruntas brief` asks to renew `d`'s lease at `now` (D13): in its
/// last 3 days, or once it lapsed.
pub fn renewal_due(d: &Designation, now: jiff::Timestamp) -> bool {
    lease_lapses(d).is_none_or(|at| {
        at.checked_sub(jiff::SignedDuration::from_secs(RENEWAL_WINDOW_SECONDS))
            .is_ok_and(|from| now >= from)
    })
}

/// Whether `gruntas assistant resume` lifted `pause` (D14): the record
/// was resumed at or after the pause began.
pub fn pause_lifted(pause: &Pause, record: &AssistantRecord) -> bool {
    let at = |s: &str| s.parse::<jiff::Timestamp>().ok();
    matches!((record.resumed_at.as_deref().and_then(at), at(&pause.since)), (Some(resumed), Some(since)) if resumed >= since)
}

/// Who writes the assistant record, and where.
pub struct Writer<'a> {
    pub store: &'a dyn RecordStore,
    /// How the record read back is opened and held.
    pub at: &'a OpenRecord<'a>,
    pub me: &'a DeviceId,
    pub signing: &'a SigningKey,
}

/// Why `update` wrote nothing.
#[derive(Debug)]
pub enum UpdateError<E> {
    /// The change itself refused, as the record now stands.
    Refused(E),
    /// The stored record does not open or check.
    Record(RecordRefusal),
    /// The store refused or could not be reached.
    Store(String),
    /// Other writes kept landing first.
    Conflict { stored: u64 },
}

impl<E: std::fmt::Display> std::fmt::Display for UpdateError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Refused(e) => e.fmt(f),
            UpdateError::Record(r) => r.fmt(f),
            UpdateError::Store(why) => {
                write!(f, "the assistant record could not be reached: {why}")
            }
            UpdateError::Conflict { stored } => write!(
                f,
                "the assistant record kept changing under this write (now revision {stored}); try again"
            ),
        }
    }
}

fn refused<E>(r: super::StoreRefusal) -> UpdateError<E> {
    UpdateError::Store(format!("{}: {}", r.code, r.message))
}

/// The assistant record as the store holds it, opened as this machine
/// follows it (`attributed::follow`): none when none was ever written.
pub fn read<E>(
    store: &dyn RecordStore,
    at: &OpenRecord<'_>,
) -> Result<Option<Opened<AssistantRecord>>, UpdateError<E>> {
    attributed::follow(store, at)
        .map(|f| f.map(|f| f.opened))
        .map_err(read_error)
}

fn read_error<E>(e: ReadError) -> UpdateError<E> {
    match e {
        ReadError::Store(r) => refused(r),
        ReadError::Record(r) => UpdateError::Record(r),
    }
}

/// The assistant record changed by `change` and written one revision up,
/// against the revision read (D3): when another write landed first, it is
/// read again and `change` applied to it again, so neither is lost, up to
/// `ATTEMPTS` times. Returns the record written and what `change` said.
pub fn update<T, E>(
    w: &Writer<'_>,
    mut change: impl FnMut(&AssistantRecord) -> Result<(AssistantRecord, T), E>,
) -> Result<(Opened<AssistantRecord>, T), UpdateError<E>> {
    let mut stored = 0;
    for _ in 0..ATTEMPTS {
        let before = attributed::follow(w.store, w.at).map_err(read_error)?;
        let current = before
            .as_ref()
            .map_or_else(AssistantRecord::default, |f| f.opened.record.clone());
        let (next, said) = change(&current).map_err(UpdateError::Refused)?;
        match attributed::write(
            w.store,
            w.at,
            w.me,
            w.signing,
            before.as_ref(),
            &next,
            w.at.seen.unwrap_or(0),
        ) {
            Ok(wrote) => return Ok((wrote.followed.opened, said)),
            Err(WriteError::Conflict { stored: s }) => stored = s,
            Err(WriteError::Store(r)) => return Err(refused(r)),
            Err(WriteError::Record(r)) => return Err(UpdateError::Record(r)),
        }
    }
    Err(UpdateError::Conflict { stored })
}

/// `gruntas assistant off` when the stored record does not open here
/// because no device of the person's can vouch for it any more (its
/// signer was removed from the list, or its seal does not open): a
/// record with the assistant off written over it, its epoch above any the
/// old one can hold (an epoch never passes the revision it was written
/// at), so every machine stops. The old record's rules and focus, which no
/// device can read any more, are gone. Returns the revision replaced.
///
/// An attributed record a device of the person's signed whose content this
/// machine refuses (a designation a browser wrote, an epoch lowered under
/// an `off`: Telegram spec D14) is written over with the assistant off too,
/// its entries kept, the designation dropped and the epoch above both its
/// own and the highest this device accepted.
///
/// A record one of the person's devices signed, which this build cannot
/// take (written by a newer gruntas), is never overwritten: that would
/// lose rules a newer build reads. Nor is one that opens, written since
/// the failed read: that is a conflict, to run again.
pub fn overwrite_off(
    w: &Writer<'_>,
) -> Result<(Opened<AssistantRecord>, u64), UpdateError<DesignationRefusal>> {
    // The attributed record once one was written, else the old kind's.
    let (kind, row) = match w.store.get(RecordKind::AssistantV2, 0).map_err(refused)? {
        Fetched::Record(row) => (RecordKind::AssistantV2, row),
        // Once one was accepted here, never the old kind instead.
        Fetched::Absent if w.at.attributed => return off_in_place(w),
        _ => match w.store.get(RecordKind::Assistant, 0).map_err(refused)? {
            Fetched::Record(row) => (RecordKind::Assistant, row),
            _ => return Err(UpdateError::Refused(DesignationRefusal::Off)),
        },
    };
    let opens = match kind {
        RecordKind::AssistantV2 => attributed::open_attributed(&row, w.at).map(|_| ()),
        _ => open_stored(&row, w.at).map(|_| ()),
    };
    // Signed by a device on the list, and refused for what it says.
    let refused_content = match (&opens, kind) {
        (
            Err(
                RecordRefusal::WrongSigner { .. }
                | RecordRefusal::LowerEpoch { .. }
                | RecordRefusal::Unreadable(_),
            ),
            RecordKind::AssistantV2,
        ) => super::stored::<AttributedRecord>(&row, w.at).ok(),
        _ => None,
    };
    match opens {
        Ok(()) => {
            return Err(UpdateError::Conflict {
                stored: row.revision,
            });
        }
        Err(_) if refused_content.is_some() => {}
        Err(why) if kept(&row.sealed, kind, w.at) => {
            return Err(UpdateError::Record(RecordRefusal::Unreadable(format!(
                "one of your devices vouches for it, so it was not overwritten ({why}); if a newer gruntas wrote it, upgrade here or turn the assistant off from a machine that has"
            ))));
        }
        Err(_) => {}
    }
    let written = refused_content.map(|o| o.record).unwrap_or_default();
    // Its own epoch only within the revision it was written at, as every
    // writer's: one past it (a browser's raised to the highest, refused
    // for it) would leave no epoch above it for the next `on`.
    let own = if written.epoch <= row.revision {
        written.epoch
    } else {
        0
    };
    let epoch = row.revision.max(w.at.epoch).max(own).saturating_add(1);
    let off = AttributedRecord {
        epoch,
        designation: None,
        plans: Vec::new(),
        lease: None,
        resume: None,
        brief_asked: None,
        ..written
    };
    let sealed = match kind {
        RecordKind::AssistantV2 => seal_record(
            &off,
            w.at.person,
            row.revision + 1,
            w.me,
            w.signing,
            w.at.keys,
            w.at.chain.generation(),
        ),
        _ => seal_record(
            &AssistantRecord {
                epoch,
                ..AssistantRecord::default()
            },
            w.at.person,
            row.revision + 1,
            w.me,
            w.signing,
            w.at.keys,
            w.at.chain.generation(),
        ),
    }
    .map_err(UpdateError::Record)?;
    let record = match kind {
        RecordKind::AssistantV2 => off
            .counted(w.at.person, w.at.chain, w.at.pins, w.at.floors)
            .map_err(UpdateError::Record)?,
        _ => AssistantRecord {
            epoch,
            ..AssistantRecord::default()
        },
    };
    match w.store.put(kind, &sealed, row.revision + 1, row.revision) {
        Ok(_) => Ok((
            Opened {
                record,
                revision: row.revision + 1,
                signer: *w.me,
            },
            row.revision,
        )),
        Err(PutError::Conflict { stored }) => Err(UpdateError::Conflict { stored }),
        Err(PutError::Refused(r)) => Err(refused(r)),
    }
}

/// `overwrite_off` when the registry holds no attributed record though this
/// device accepted one (`attributed::WITHHELD`): one with the assistant off
/// written in its place, as the first of its kind, above the revision and
/// the epoch this device accepted. A registry that withholds the record
/// refuses it as a conflict, said as the withholding it is; the old kind is
/// never read or written instead. Returns the revision replaced: 0.
fn off_in_place(
    w: &Writer<'_>,
) -> Result<(Opened<AssistantRecord>, u64), UpdateError<DesignationRefusal>> {
    let revision = w.at.seen.unwrap_or(0).max(w.at.epoch).saturating_add(1);
    let off = AttributedRecord {
        epoch: revision,
        ..AttributedRecord::default()
    };
    let sealed = seal_record(
        &off,
        w.at.person,
        revision,
        w.me,
        w.signing,
        w.at.keys,
        w.at.chain.generation(),
    )
    .map_err(UpdateError::Record)?;
    let record = off
        .counted(w.at.person, w.at.chain, w.at.pins, w.at.floors)
        .map_err(UpdateError::Record)?;
    match w.store.put(RecordKind::AssistantV2, &sealed, revision, 0) {
        Ok(_) => Ok((
            Opened {
                record,
                revision,
                signer: *w.me,
            },
            0,
        )),
        Err(PutError::Conflict { stored }) => {
            Err(UpdateError::Record(RecordRefusal::Unreadable(format!(
                "{}, and it refused one with the assistant off in its place as it holds revision {stored}: it is withholding the record, so nothing was changed; turn the assistant off from another machine, or once the registry answers it",
                attributed::WITHHELD
            ))))
        }
        Err(PutError::Refused(r)) => Err(refused(r)),
    }
}
