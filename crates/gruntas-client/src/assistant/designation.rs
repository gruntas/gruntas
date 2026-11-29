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

use super::{open_stored, seal_record, AssistantRecord, Designation, Fetched, OpenRecord, Opened, Pause, PreviousDesignation, PutError, RecordKind, RecordRefusal, RecordStore, LEASE_SECONDS, MAX_REACH};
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
            DesignationRefusal::AlreadyOn { device } => write!(f, "the assistant is on device {device}: renew it with `gruntas assistant on --host <that machine>`, or move it with `gruntas assistant move <machine>`"),
            DesignationRefusal::Off => f.write_str("the assistant is off: `gruntas assistant on` turns it on"),
            DesignationRefusal::AlreadyThere => f.write_str("the assistant is on that machine already"),
            DesignationRefusal::TooMany { machines } => write!(f, "the assistant reaches at most {MAX_REACH} machines, not {machines}"),
            DesignationRefusal::BadBrief(t) => write!(f, "{:?} is not a brief time: give it as HH:MM, 24-hour", t.escape_debug().to_string()),
            DesignationRefusal::Changed { shown, now } => write!(f, "the assistant record moved from epoch {shown} to epoch {now} while you were asked (another device turned it off, on or moved it), so nothing was changed; run it again"),
        }
    }
}

/// Whether `t` is a brief time: `HH:MM`, 00:00 to 23:59.
pub fn brief_time(t: &str) -> Result<(), DesignationRefusal> {
    let ok = matches!(t.as_bytes(), [h1, h2, b':', m1, m2] if [h1, h2, m1, m2].iter().all(|b| b.is_ascii_digit()) && (h1 - b'0') * 10 + (h2 - b'0') < 24 && (m1 - b'0') < 6);
    if ok { Ok(()) } else { Err(DesignationRefusal::BadBrief(t.to_string())) }
}

/// The record still at the epoch the person was shown: a yes is to what
/// they saw, never to what another device made of it since.
fn shown(record: &AssistantRecord, seen: u64) -> Result<(), DesignationRefusal> {
    if record.epoch != seen {
        return Err(DesignationRefusal::Changed { shown: seen, now: record.epoch });
    }
    Ok(())
}

fn checked(want: &Designate) -> Result<(), DesignationRefusal> {
    brief_time(&want.brief)?;
    if want.reach.len() > MAX_REACH {
        return Err(DesignationRefusal::TooMany { machines: want.reach.len() });
    }
    Ok(())
}

/// `gruntas assistant on` (D13), the person having been shown the record
/// at epoch `seen`. With the assistant off: `want` designated under a new
/// epoch, naming the designation before it, its lease starting `now`. With
/// it on and `want` naming the designated machine: the lease renewed (the
/// epoch kept) with `want`'s account, reach and brief time, which the
/// person saw listed. Anything else while it is on is refused: a move is
/// `move_to`'s. A record at another epoch than `seen` is refused, so a yes
/// to a renewal never turns the assistant back on after an `off`.
pub fn turn_on(record: &AssistantRecord, want: &Designate, seen: u64, now: jiff::Timestamp) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    checked(want)?;
    shown(record, seen)?;
    let mut next = record.clone();
    if let Some(d) = record.current() {
        if want.device != d.device {
            return Err(DesignationRefusal::AlreadyOn { device: d.device.clone() });
        }
        next.designation = Some(Designation { account: want.account.clone(), reach: want.reach.clone(), brief: want.brief.clone(), lease_start: now.to_string(), ..d.clone() });
        return Ok((next, Turned::Renewed));
    }
    next.epoch = record.epoch + 1;
    next.designation = Some(designation(want, next.epoch, record.designation.as_ref(), now));
    Ok((next, Turned::On))
}

/// `gruntas brief`'s renewal, a yes on a terminal to the record shown at
/// epoch `seen` (D13): the lease restarted `now`, the epoch and everything
/// else kept.
pub fn renew(record: &AssistantRecord, seen: u64, now: jiff::Timestamp) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    shown(record, seen)?;
    let d = record.current().ok_or(DesignationRefusal::Off)?;
    let mut next = record.clone();
    next.designation = Some(Designation { lease_start: now.to_string(), ..d.clone() });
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
    Ok((next, Turned::Off))
}

/// `gruntas assistant move <machine>` (D13): `want` designated under a new
/// epoch, naming the current designation as the one before it, whose
/// notebook the new machine adopts; the plans in flight cancelled. The old
/// machine stops when it sees the new epoch.
pub fn move_to(record: &AssistantRecord, want: &Designate, seen: u64, now: jiff::Timestamp) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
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
    Ok((next, Turned::Moved))
}

/// `gruntas assistant resume` (D14): a cap pause lifted, the epoch kept.
/// The designated daemon lifts every pause that began before `now`
/// (`pause_lifted`).
pub fn resume(record: &AssistantRecord, now: jiff::Timestamp) -> Result<(AssistantRecord, Turned), DesignationRefusal> {
    record.current().ok_or(DesignationRefusal::Off)?;
    let mut next = record.clone();
    next.resumed_at = Some(now.to_string());
    Ok((next, Turned::Resumed))
}

/// Whether `sealed` opens under the person's keys as an assistant record
/// signed by a device on their list now, whatever its body says.
fn vouched(sealed: &[u8], at: &OpenRecord<'_>) -> bool {
    let Ok(plain) = crate::e2e::open_from_person(sealed, RecordKind::Assistant.label(), at.person.as_bytes(), at.keys) else { return false };
    let Ok(signed) = serde_json::from_slice::<super::SignedRecord>(&plain) else { return false };
    let Some(signer) = DeviceId::parse(&signed.signer) else { return false };
    let (Some(listed), Some(signature)) = (at.chain.devices().iter().find(|d| d.id() == signer && d.kind != crate::device_chain::Kind::Recovery), crate::e2e::unhex(&signed.signature)) else { return false };
    signed.kind == RecordKind::Assistant && signed.person == at.person && listed.signing.verify_record(&signature, &super::signed_message(RecordKind::Assistant, at.person, signed.revision, &signer, signed.body.as_bytes())).is_ok()
}

fn designation(want: &Designate, epoch: u64, before: Option<&Designation>, now: jiff::Timestamp) -> Designation {
    Designation {
        device: want.device.clone(),
        account: want.account.clone(),
        epoch,
        previous: before.map(|b| PreviousDesignation { device: b.device.clone(), epoch: b.epoch }),
        reach: want.reach.clone(),
        lease_start: now.to_string(),
        brief: want.brief.clone(),
    }
}

/// When `d`'s lease lapses: `LEASE_SECONDS` after it started. None when its
/// start does not read, which the basis check takes as lapsed.
pub fn lease_lapses(d: &Designation) -> Option<jiff::Timestamp> {
    d.lease_start.parse::<jiff::Timestamp>().ok()?.checked_add(jiff::SignedDuration::from_secs(LEASE_SECONDS)).ok()
}

/// Whether `gruntas brief` asks to renew `d`'s lease at `now` (D13): in its
/// last 3 days, or once it lapsed.
pub fn renewal_due(d: &Designation, now: jiff::Timestamp) -> bool {
    lease_lapses(d).is_none_or(|at| at.checked_sub(jiff::SignedDuration::from_secs(RENEWAL_WINDOW_SECONDS)).is_ok_and(|from| now >= from))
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
            UpdateError::Store(why) => write!(f, "the assistant record could not be reached: {why}"),
            UpdateError::Conflict { stored } => write!(f, "the assistant record kept changing under this write (now revision {stored}); try again"),
        }
    }
}

/// The assistant record as the store holds it, opened: none when none was
/// ever written.
pub fn read<E>(store: &dyn RecordStore, at: &OpenRecord<'_>) -> Result<Option<Opened<AssistantRecord>>, UpdateError<E>> {
    match store.get(RecordKind::Assistant, 0).map_err(UpdateError::Store)? {
        Fetched::Absent => Ok(None),
        // Asked with nothing held, nothing is unchanged.
        Fetched::Unchanged => Err(UpdateError::Store("the registry answered unchanged to a device holding no record".into())),
        Fetched::Record(row) => open_stored::<AssistantRecord>(&row, at).map(Some).map_err(UpdateError::Record),
    }
}

/// The assistant record changed by `change` and written one revision up,
/// against the revision read (D3): when another write landed first, it is
/// read again and `change` applied to it again, so neither is lost, up to
/// `ATTEMPTS` times. Returns the record written and what `change` said.
pub fn update<T, E>(w: &Writer<'_>, mut change: impl FnMut(&AssistantRecord) -> Result<(AssistantRecord, T), E>) -> Result<(Opened<AssistantRecord>, T), UpdateError<E>> {
    let mut stored = 0;
    for _ in 0..ATTEMPTS {
        let read = read(w.store, w.at)?;
        let (current, revision) = read.map_or((AssistantRecord::default(), 0), |o| (o.record, o.revision));
        let (next, said) = change(&current).map_err(UpdateError::Refused)?;
        let sealed = seal_record(&next, w.at.person, revision + 1, w.me, w.signing, w.at.keys, w.at.chain.generation()).map_err(UpdateError::Record)?;
        match w.store.put(RecordKind::Assistant, &sealed, revision + 1, revision) {
            Ok(_) => return Ok((Opened { record: next, revision: revision + 1, signer: *w.me }, said)),
            Err(PutError::Conflict { stored: s }) => stored = s,
            Err(PutError::Refused { code, message }) => return Err(UpdateError::Store(format!("{code}: {message}"))),
        }
    }
    Err(UpdateError::Conflict { stored })
}

/// `gruntas assistant off` when the stored record does not open here
/// because no device of the person's can vouch for it any more (a device
/// removed since rotated the key, or took its signer off the list): a
/// record with the assistant off written over it, its epoch above any the
/// old one can hold (an epoch never passes the revision it was written
/// at), so every machine stops. The old record's rules and focus, which no
/// device can read any more, are gone. Returns the revision replaced.
///
/// A record one of the person's devices signed, which this build cannot
/// take (written by a newer gruntas), is never overwritten: that would
/// lose rules a newer build reads. Nor is one that opens, written since
/// the failed read: that is a conflict, to run again.
pub fn overwrite_off(w: &Writer<'_>) -> Result<(Opened<AssistantRecord>, u64), UpdateError<DesignationRefusal>> {
    let Fetched::Record(row) = w.store.get(RecordKind::Assistant, 0).map_err(UpdateError::Store)? else {
        return Err(UpdateError::Refused(DesignationRefusal::Off));
    };
    match open_stored::<AssistantRecord>(&row, w.at) {
        Ok(_) => return Err(UpdateError::Conflict { stored: row.revision }),
        Err(why) if vouched(&row.sealed, w.at) => {
            return Err(UpdateError::Record(RecordRefusal::Unreadable(format!("it is signed by one of your devices, but this gruntas cannot take it ({why}); upgrade gruntas here, or turn the assistant off from a machine that has"))));
        }
        Err(_) => {}
    }
    let next = AssistantRecord { epoch: row.revision + 1, ..AssistantRecord::default() };
    let sealed = seal_record(&next, w.at.person, row.revision + 1, w.me, w.signing, w.at.keys, w.at.chain.generation()).map_err(UpdateError::Record)?;
    match w.store.put(RecordKind::Assistant, &sealed, row.revision + 1, row.revision) {
        Ok(_) => Ok((Opened { record: next, revision: row.revision + 1, signer: *w.me }, row.revision)),
        Err(PutError::Conflict { stored }) => Err(UpdateError::Conflict { stored }),
        Err(PutError::Refused { code, message }) => Err(UpdateError::Store(format!("{code}: {message}"))),
    }
}
