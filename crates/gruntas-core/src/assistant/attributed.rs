//! The assistant record with attribution (the Telegram spec, D11, D14,
//! R-TG-10): the record of kind `assistantV2`, in which every entry that
//! widens what the assistant may do carries the signature of the device
//! that added it, and, when that device is a browser, an approval (the
//! `approval` module's, D10).
//!
//! **Entries.** The widening ones are a rule, a plan approval, a lease
//! renewal and a resume. Each is a `Signed`: the entry, the device that
//! added it, the epoch it was added under, the device's signature over
//! `entry_message` (the entry's canonical form: its JSON as this build
//! writes it, after a kind tag, the epoch, the device and the person), and
//! for a browser the approval of the act (`Entry::act`) under that epoch.
//! The designation is an entry too, signed by a machine. The focus, the
//! brief's and wrap's times, the asked brief and the epoch are top-level
//! fields any device writes; a rule's deletion is the entry's absence, so
//! every machine honours it from any device.
//!
//! **Reading** (`AttributedRecord::counted`): the record as this machine
//! follows it, an `AssistantRecord`, so the basis check and everything
//! downstream read it unchanged. A machine's entry counts as its signature
//! verifies. A browser's counts only when its approval verifies under a key
//! this machine pinned (`approval::verify`); else it is left out here, and
//! kept for a machine that pinned it. An entry whose device is no longer on
//! the list counts nowhere. A designation a browser signed refuses the
//! record: a browser writes only `off`, which raises the epoch and leaves
//! the designation as it was. A reader refuses a record whose epoch is
//! below one it accepted (`OpenRecord::epoch`), so no writer undoes an
//! `off`; and one a browser wrote with its epoch raised more than its `off`
//! raises it (one above the designation's; with none, never above the
//! revision).
//!
//! **Replay.** Any device writes the whole record, so a writer holding
//! only a browser's daily key could put back an entry a machine signed
//! earlier. A reader keeps `Floors` against that: the signatures of the
//! rule entries it saw deleted, never counted again; and the designation it
//! accepted, its epoch and lease start, below which a designation of the
//! same epoch counts as none (the assistant off), so a narrowed reach is
//! never widened again. A machine signs each designation it changes with a
//! lease start a second above the one before it at least
//! (`attribute`), so every change of it is later than the last.
//!
//! **Writing.** A machine changes the record as it follows it and
//! `attribute` writes the change: every entry unchanged keeps its signer,
//! every one changed or added is signed by the writing machine, and the
//! entries it left out (a browser's it did not pin) are carried as they
//! were, so no machine drops what another counts. A browser writes with
//! `browser_write`: only its own entries, each step-up one with an
//! approval, and the top-level fields.
//!
//! **Migration.** A build of this release reads the old record (kind
//! `assistant`) only while no `assistantV2` record exists. Its first write
//! copies the old record's content into the new kind, signed by the writing
//! machine, and writes the old one off (`retired`), so a machine of an
//! older release finds the assistant off and refuses all of its actions
//! until it is upgraded.

use super::{
    ApprovedPlan, AssistantRecord, Body, Designation, Fetched, LEASE_SECONDS, OpenRecord, Opened,
    PutError, RecordKind, RecordRefusal, RecordStore, Rule, StoreRefusal, Stored, designation,
    open_stored, seal_record, stored,
};
use crate::approval::{self, Act, Approval, ApprovalKey, Pin};
use crate::device_chain::{Chain, Device, Kind};
use crate::e2e::{self, DeviceId, LABEL_RECORD_ENTRY_V1, SigningKey};
use crate::lists::Refusal;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The assistant record's format this build reads, as a host announces it
/// (`presence::Announcement::assistant_record`): 2, the attributed record.
pub const FORMAT: u32 = 2;

/// The highest epoch a record takes.
const MOST_EPOCH: u64 = 9_007_199_254_740_991;

/// An entry and who added it (D14).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Signed<T> {
    pub entry: T,
    /// The device that added it, in hex.
    pub device: String,
    /// The record's epoch it was added under: what its approval signs.
    pub epoch: u64,
    /// The device's signature over `entry_message`, in hex.
    pub signature: String,
    /// A browser's approval of the entry's act under `epoch` (D10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}

/// A lease renewed (D10): when it now lapses, RFC 3339 in UTC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    pub lapses: String,
}

/// `resume` (D14): when, RFC 3339, and the day its approval names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Resume {
    pub day: String,
    pub at: String,
}

/// An entry of the attributed record: its kind's tag in what its device
/// signs, and the act a browser's approval of it signs.
pub trait Entry: Serialize {
    const TAG: u8;
    /// None for an entry no browser adds.
    fn act(&self) -> Option<Act>;
}

impl Entry for Designation {
    const TAG: u8 = 1;
    fn act(&self) -> Option<Act> {
        None
    }
}

impl Entry for Rule {
    const TAG: u8 = 2;
    fn act(&self) -> Option<Act> {
        Some(Act::RuleAccept { rule: self.clone() })
    }
}

impl Entry for ApprovedPlan {
    const TAG: u8 = 3;
    fn act(&self) -> Option<Act> {
        Some(Act::Plan {
            steps: self.steps.clone(),
            approved_at: self.approved_at.clone(),
        })
    }
}

impl Entry for Lease {
    const TAG: u8 = 4;
    fn act(&self) -> Option<Act> {
        Some(Act::Lease {
            lapses: self.lapses.clone(),
        })
    }
}

impl Entry for Resume {
    const TAG: u8 = 5;
    fn act(&self) -> Option<Act> {
        Some(Act::Resume {
            day: self.day.clone(),
        })
    }
}

/// What a device signs for an entry: `LABEL_RECORD_ENTRY_V1 ‖ kind (1) ‖
/// epoch (8) ‖ device (16) ‖ the person's length (4) and the person ‖ the
/// entry's JSON`, the JSON as this build writes it: an entry a later build
/// adds fields to does not verify here, and counts nowhere it is not read.
pub fn entry_message<T: Entry>(
    person: &str,
    device: &DeviceId,
    epoch: u64,
    entry: &T,
) -> Result<Vec<u8>, String> {
    let mut m = LABEL_RECORD_ENTRY_V1.to_vec();
    m.push(T::TAG);
    m.extend_from_slice(&epoch.to_be_bytes());
    m.extend_from_slice(&device.0);
    m.extend_from_slice(&(person.len() as u32).to_be_bytes());
    m.extend_from_slice(person.as_bytes());
    m.extend_from_slice(
        &serde_json::to_vec(entry).map_err(|e| format!("an entry does not encode: {e}"))?,
    );
    Ok(m)
}

/// `entry` added by `me` under `epoch`, signed, with `approval` when a
/// browser adds it.
pub fn sign<T: Entry>(
    entry: T,
    epoch: u64,
    person: &str,
    me: &DeviceId,
    signing: &SigningKey,
    approval: Option<Approval>,
) -> Result<Signed<T>, String> {
    let signature = signing
        .sign_record_entry(&entry_message(person, me, epoch, &entry)?)
        .map_err(|e| e.0)?;
    Ok(Signed {
        entry,
        device: me.to_string(),
        epoch,
        signature: e2e::hex(&signature),
        approval,
    })
}

/// Why an entry does not count here.
enum Uncounted {
    /// Its device is not on the list (removed since).
    Unlisted,
    /// Its signature or approval does not verify, or its device may not
    /// add it.
    Bad(String),
}

/// The listed device whose signature over `s` verifies.
fn signer<'c, T: Entry>(
    s: &Signed<T>,
    person: &str,
    chain: &'c Chain,
) -> Result<&'c Device, Uncounted> {
    let id = DeviceId::parse(&s.device)
        .filter(|d| d.to_string() == s.device)
        .ok_or_else(|| Uncounted::Bad("its device is not a device id".into()))?;
    let device = chain
        .devices()
        .iter()
        .find(|d| d.id() == id)
        .ok_or(Uncounted::Unlisted)?;
    if device.kind == Kind::Recovery {
        return Err(Uncounted::Bad(
            "it is your recovery kit's, which writes nothing".into(),
        ));
    }
    let signature = e2e::unhex(&s.signature)
        .ok_or_else(|| Uncounted::Bad("its signature is not hex".into()))?;
    let m = entry_message(person, &id, s.epoch, &s.entry).map_err(Uncounted::Bad)?;
    device
        .signing
        .verify_record_entry(&signature, &m)
        .map_err(|_| {
            Uncounted::Bad(format!(
                "its signature by device {} does not verify",
                id.grouped()
            ))
        })?;
    Ok(device)
}

/// The kind of device a widening entry counts from here, if it counts: a
/// machine on the list whose signature verifies, or a browser on it whose
/// approval verifies under a key pinned here too.
fn counts<T: Entry>(s: &Signed<T>, person: &str, chain: &Chain, pins: &[Pin]) -> Option<Kind> {
    let device = signer(s, person, chain).ok()?;
    match device.kind {
        Kind::Device => Some(Kind::Device),
        Kind::Browser => {
            let (act, approval) = (s.entry.act()?, s.approval.as_ref()?);
            approval::verify(&act, s.epoch, &device.id(), approval, pins)
                .ok()
                .map(|()| Kind::Browser)
        }
        Kind::Recovery => None,
    }
}

/// What a reader keeps of the attributed records it accepted, past their
/// revision and epoch, so no writer replays an entry a machine signed
/// before (D14): kept with them, for one person and device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Floors {
    /// The signatures (hex) of the rule entries it saw deleted: in a record
    /// it accepted, and gone from the next one it accepted. Such an entry
    /// put back never counts again; a rule accepted again is a new entry
    /// (a new id, a new acceptance time).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted: Vec<String>,
    /// The designation it accepted last, as its machine signed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designation: Option<DesignationFloor>,
}

/// A designation accepted: one of the same epoch with an earlier lease
/// start is an older one put back, and counts as none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignationFloor {
    pub epoch: u64,
    /// RFC 3339.
    pub lease_start: String,
}

impl Floors {
    /// No floors: a reader that keeps none (a test's, a one-off read).
    pub const NONE: &'static Floors = &Floors {
        deleted: Vec::new(),
        designation: None,
    };

    /// Raised for `next`, accepted over `before` (the record held before
    /// it, as written): each rule entry of `before` that `next` dropped is
    /// deleted, and `next`'s designation, if it counted (`counted`), is the
    /// floor when it is later than the one kept.
    pub fn accepted(
        &mut self,
        before: Option<&AttributedRecord>,
        next: &AttributedRecord,
        counted: &AssistantRecord,
    ) {
        for r in before.map_or(&[][..], |b| &b.rules) {
            if !next.rules.iter().any(|n| n.signature == r.signature)
                && !self.deleted.contains(&r.signature)
            {
                self.deleted.push(r.signature.clone());
            }
        }
        if let Some(s) = next
            .designation
            .as_ref()
            .filter(|_| counted.designation.is_some())
            && self.designation.as_ref().is_none_or(|f| {
                (s.entry.epoch, start(&s.entry.lease_start)) > (f.epoch, start(&f.lease_start))
            })
        {
            self.designation = Some(DesignationFloor {
                epoch: s.entry.epoch,
                lease_start: s.entry.lease_start.clone(),
            });
        }
    }

    /// The highest of each, joined with `o`.
    pub fn merge(&mut self, o: &Floors) {
        for d in &o.deleted {
            if !self.deleted.contains(d) {
                self.deleted.push(d.clone());
            }
        }
        if let Some(f) = &o.designation
            && self
                .designation
                .as_ref()
                .is_none_or(|m| (f.epoch, start(&f.lease_start)) > (m.epoch, start(&m.lease_start)))
        {
            self.designation = Some(f.clone());
        }
    }

    /// Whether `d`, as its machine signed it, is older than the designation
    /// accepted: the same epoch, an earlier lease start.
    fn older(&self, d: &Designation) -> bool {
        self.designation
            .as_ref()
            .is_some_and(|f| f.epoch == d.epoch && start(&d.lease_start) < start(&f.lease_start))
    }
}

/// A lease start as it orders: none (the earliest) when it does not read.
fn start(s: &str) -> Option<jiff::Timestamp> {
    s.parse().ok()
}

/// The assistant record of kind `assistantV2` as written (D14): every
/// entry, whether or not it counts here. Unknown fields are ignored, as in
/// the record before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttributedRecord {
    /// As `AssistantRecord::epoch`: raised by `on`, `off` and `move`.
    #[serde(default)]
    pub epoch: u64,
    /// Signed by a machine; a browser never writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designation: Option<Signed<Designation>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Signed<Rule>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<Signed<ApprovedPlan>>,
    /// The latest renewal not folded into the designation: a browser's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<Signed<Lease>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Signed<Resume>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_asked: Option<String>,
    /// The brief's time, top-level, outside the designation (D14), as
    /// `AssistantRecord::brief_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief_at: Option<String>,
    /// The evening wrap's time, as `AssistantRecord::wrap_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_at: Option<String>,
}

impl AttributedRecord {
    /// Every entry, counted or not: what the caps and bounds are held to.
    fn every(&self) -> AssistantRecord {
        AssistantRecord {
            epoch: self.epoch,
            designation: self.designation.as_ref().map(|s| s.entry.clone()),
            rules: self.rules.iter().map(|s| s.entry.clone()).collect(),
            focus: self.focus.clone(),
            plans: self.plans.iter().map(|s| s.entry.clone()).collect(),
            resumed_at: self.resume.as_ref().map(|s| s.entry.at.clone()),
            brief_asked: self.brief_asked.clone(),
            brief_at: self.brief_at.clone(),
            wrap_at: self.wrap_at.clone(),
        }
    }

    /// The record as a machine holding `pins` follows it (D14, R-TG-10):
    /// the designation a machine signed; each rule, plan approval, lease
    /// renewal and resume a machine on the list signed, or a browser on it
    /// with an approval under one of `pins`; the top-level fields as
    /// written. A designation a browser signed refuses the record, as does
    /// one whose signature does not verify; one whose machine left the list,
    /// or older than the one `floors` holds, counts as none, the assistant
    /// off. A rule entry `floors` saw deleted never counts.
    pub fn counted(
        &self,
        person: &str,
        chain: &Chain,
        pins: &[Pin],
        floors: &Floors,
    ) -> Result<AssistantRecord, RecordRefusal> {
        let mut r = AssistantRecord {
            epoch: self.epoch,
            focus: self.focus.clone(),
            brief_asked: self.brief_asked.clone(),
            brief_at: self.brief_at.clone(),
            wrap_at: self.wrap_at.clone(),
            ..AssistantRecord::default()
        };
        if let Some(s) = &self.designation {
            match signer(s, person, chain) {
                Ok(d) if d.kind != Kind::Device => {
                    return Err(RecordRefusal::WrongSigner {
                        signer: s.device.clone(),
                        why: "a browser device writes no designation, only off".into(),
                    });
                }
                Ok(_) if s.epoch != s.entry.epoch => {
                    return Err(RecordRefusal::Unreadable(format!(
                        "its designation is signed under epoch {}, not its own {}",
                        s.epoch, s.entry.epoch
                    )));
                }
                // An older one of the same epoch, put back: a reach, an
                // account or a harness narrowed since, widened again.
                Ok(_) if floors.older(&s.entry) => {}
                Ok(_) => r.designation = Some(s.entry.clone()),
                Err(Uncounted::Unlisted) => {}
                Err(Uncounted::Bad(why)) => {
                    return Err(RecordRefusal::Unreadable(format!(
                        "its designation does not verify: {why}"
                    )));
                }
            }
        }
        r.rules = self
            .rules
            .iter()
            .filter(|s| {
                !floors.deleted.contains(&s.signature) && counts(*s, person, chain, pins).is_some()
            })
            .map(|s| s.entry.clone())
            .collect();
        // A browser's approval names the browser as the approving device: a
        // target counts the delegated starts of those (D10). A machine's may
        // name another machine, the terminal that approved it before the
        // record moved to this kind.
        r.plans = self
            .plans
            .iter()
            .filter(|s| {
                s.entry.epoch == s.epoch
                    && counts(*s, person, chain, pins)
                        .is_some_and(|k| k == Kind::Device || s.entry.device == s.device)
            })
            .map(|s| s.entry.clone())
            .collect();
        if let (Some(s), Some(d)) = (&self.lease, r.designation.as_mut())
            && s.epoch == d.epoch
            && counts(s, person, chain, pins).is_some()
            && let Some(start) = lease_start(&s.entry.lapses)
            && d.lease_start
                .parse::<jiff::Timestamp>()
                .is_ok_and(|was| start > was)
        {
            d.lease_start = start.to_string();
        }
        if let Some(s) = &self.resume
            && s.epoch == self.epoch
            && resume_on_day(&s.entry)
            && counts(s, person, chain, pins).is_some()
        {
            r.resumed_at = Some(s.entry.at.clone());
        }
        Ok(r)
    }
}

impl Body for AttributedRecord {
    const KIND: RecordKind = RecordKind::AssistantV2;
    fn check(&self) -> Result<(), Refusal> {
        // Whole numbers a JSON reader keeps exactly, and room to raise.
        if self.epoch > MOST_EPOCH {
            return Err(Refusal::Invalid(format!(
                "the epoch {} is past {MOST_EPOCH}",
                self.epoch
            )));
        }
        self.every().check()
    }
}

/// The lease start a renewal lapsing at `lapses` means.
fn lease_start(lapses: &str) -> Option<jiff::Timestamp> {
    lapses
        .parse::<jiff::Timestamp>()
        .ok()?
        .checked_sub(jiff::SignedDuration::from_secs(LEASE_SECONDS))
        .ok()
}

/// Whether a resume's time falls on the day (UTC) its approval names: one
/// approval lifts the pauses of that day, never of a later one.
fn resume_on_day(r: &Resume) -> bool {
    let (Ok(at), Ok(day)) = (
        r.at.parse::<jiff::Timestamp>(),
        r.day.parse::<jiff::civil::Date>(),
    ) else {
        return false;
    };
    at.to_zoned(jiff::tz::TimeZone::UTC).date() == day
}

/// `next`, the record as `me` changed it from `before` (as it followed
/// `written`, none for a first write), as the attributed record: each entry
/// unchanged keeps the signer it had, each changed or new one is signed by
/// `me`, and the entries `before` left out are carried as written. A
/// designation changed is signed with the lease `written` gave it, so a
/// browser's renewal this machine counts is never signed as a machine's;
/// and, under the epoch `written`'s was signed under, with a lease start a
/// second above that one's at least, whatever this machine's clock says, so
/// a reader holds it later than the one before (`Floors`).
pub fn attribute(
    written: Option<&AttributedRecord>,
    before: &AssistantRecord,
    next: &AssistantRecord,
    person: &str,
    me: &DeviceId,
    signing: &SigningKey,
) -> Result<AttributedRecord, String> {
    let empty = AttributedRecord::default();
    let w = written.unwrap_or(&empty);
    let designation = match (&next.designation, &w.designation) {
        (None, _) => None,
        (Some(d), Some(s)) if before.designation.as_ref() == Some(d) => Some(s.clone()),
        (Some(d), kept) => {
            let mut d = d.clone();
            // The lease as written, unless this change renewed it.
            if let Some(k) = kept.as_ref().filter(|k| k.entry.epoch == d.epoch)
                && before
                    .designation
                    .as_ref()
                    .is_some_and(|b| b.lease_start == d.lease_start)
            {
                d.lease_start = k.entry.lease_start.clone();
            }
            if let Some(k) = kept.as_ref().filter(|k| k.entry.epoch == d.epoch)
                && let Some(least) = start(&k.entry.lease_start)
                    .and_then(|t| t.checked_add(jiff::SignedDuration::from_secs(1)).ok())
                && start(&d.lease_start).is_none_or(|t| t < least)
            {
                d.lease_start = least.to_string();
            }
            Some(sign(d.clone(), d.epoch, person, me, signing, None)?)
        }
    };
    let rules = carried(
        &w.rules,
        &before.rules,
        &next.rules,
        |r| &r.id,
        |r| sign(r.clone(), next.epoch, person, me, signing, None),
    )?;
    let plans = carried(
        &w.plans,
        &before.plans,
        &next.plans,
        |p| &p.plan,
        |p| sign(p.clone(), p.epoch, person, me, signing, None),
    )?;
    let resume = match &next.resumed_at {
        // One this machine does not count (a browser's it did not pin) is
        // carried as written; one it cleared is gone.
        None if before.resumed_at.is_none() => w.resume.clone(),
        None => None,
        Some(at) if before.resumed_at.as_ref() == Some(at) => w.resume.clone(),
        Some(at) => {
            let day = at
                .parse::<jiff::Timestamp>()
                .map_err(|_| format!("{at:?} is not an RFC 3339 time"))?
                .to_zoned(jiff::tz::TimeZone::UTC)
                .date()
                .to_string();
            Some(sign(
                Resume {
                    day,
                    at: at.clone(),
                },
                next.epoch,
                person,
                me,
                signing,
                None,
            )?)
        }
    };
    Ok(AttributedRecord {
        epoch: next.epoch,
        designation,
        rules,
        plans,
        lease: w
            .lease
            .clone()
            .filter(|l| next.current().is_some_and(|d| d.epoch == l.epoch)),
        resume,
        focus: next.focus.clone(),
        brief_asked: next.brief_asked.clone(),
        brief_at: next.brief_at.clone(),
        wrap_at: next.wrap_at.clone(),
    })
}

/// `next`'s entries, each as `written` signed it while `before` holds it
/// unchanged, else signed anew; then those `written` holds that `before`
/// left out (no change touched them), unless `next` has their id.
fn carried<T: Entry + Clone + PartialEq>(
    written: &[Signed<T>],
    before: &[T],
    next: &[T],
    id: impl Fn(&T) -> &String,
    mut sign: impl FnMut(&T) -> Result<Signed<T>, String>,
) -> Result<Vec<Signed<T>>, String> {
    let mut out = Vec::new();
    for e in next {
        match written
            .iter()
            .find(|s| s.entry == *e)
            .filter(|_| before.contains(e))
        {
            Some(s) => out.push(s.clone()),
            None => out.push(sign(e)?),
        }
    }
    let seen = |s: &Signed<T>| before.iter().chain(next).any(|e| id(e) == id(&s.entry));
    out.extend(written.iter().filter(|s| !seen(s)).cloned());
    Ok(out)
}

/// The assistant record as a device of this release follows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    /// What counts here (`AttributedRecord::counted`), its revision, and
    /// who wrote it last.
    pub opened: Opened<AssistantRecord>,
    /// The record as written, every entry; none when it was read from the
    /// old kind, before any device of this release wrote one.
    pub written: Option<AttributedRecord>,
}

/// The attributed record `row`, as the registry answered it, opened and
/// counted (`AttributedRecord::counted`) under `at`'s pins, and held to
/// `at`'s revision and epoch.
pub fn open_attributed(row: &Stored, at: &OpenRecord<'_>) -> Result<Followed, RecordRefusal> {
    let o = stored::<AttributedRecord>(row, at)?;
    // A browser raises the epoch only with `off`, by one above the
    // designation's (`browser_write`): one raised further (to the highest,
    // so no `on` ever passes again) is refused. With no designation, it
    // raises none: the epoch stays within the revision it was written at,
    // as every writer's does.
    if at
        .chain
        .devices()
        .iter()
        .any(|d| d.id() == o.signer && d.kind == Kind::Browser)
    {
        let most = o
            .record
            .designation
            .as_ref()
            .map_or(o.revision, |d| d.entry.epoch.saturating_add(1));
        if o.record.epoch > most {
            return Err(RecordRefusal::WrongSigner {
                signer: o.signer.to_string(),
                why: format!(
                    "a browser device raises the epoch only by one, with off: not to {} (at most {most})",
                    o.record.epoch
                ),
            });
        }
    }
    let record = o.record.counted(at.person, at.chain, at.pins, at.floors)?;
    let followed = Followed {
        opened: Opened {
            record,
            revision: o.revision,
            signer: o.signer,
        },
        written: Some(o.record),
    };
    epoch_floor(followed, at)
}

/// The old kind's record `row`, as a reader of this release takes it while
/// no attributed one exists: held to `at`'s epoch too.
pub fn open_old(row: &Stored, at: &OpenRecord<'_>) -> Result<Followed, RecordRefusal> {
    let opened = open_stored(row, at)?;
    // The old kind was written only from a terminal: a browser's is a
    // forgery of what only a machine says.
    if at
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == opened.signer)
        .is_none_or(|d| d.kind != Kind::Device)
    {
        return Err(RecordRefusal::WrongSigner {
            signer: opened.signer.to_string(),
            why: "only a machine writes the assistant record of the old kind".into(),
        });
    }
    epoch_floor(
        Followed {
            opened,
            written: None,
        },
        at,
    )
}

fn epoch_floor(f: Followed, at: &OpenRecord<'_>) -> Result<Followed, RecordRefusal> {
    if f.opened.record.epoch < at.epoch {
        return Err(RecordRefusal::LowerEpoch {
            seen: at.epoch,
            got: f.opened.record.epoch,
        });
    }
    Ok(f)
}

/// Why the record was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    Store(StoreRefusal),
    Record(RecordRefusal),
}

/// The assistant record in `store` as this release follows it: the
/// attributed one, else, while none was written, the old kind's. None when
/// neither was ever written.
pub fn follow(store: &dyn RecordStore, at: &OpenRecord<'_>) -> Result<Option<Followed>, ReadError> {
    let unchanged = || {
        ReadError::Store(StoreRefusal {
            code: "unchanged".into(),
            message: "the registry answered unchanged to a device holding no record".into(),
        })
    };
    match store
        .get(RecordKind::AssistantV2, 0)
        .map_err(ReadError::Store)?
    {
        // Until one was accepted here, `at.seen` is the old kind's floor,
        // which an older release's write may have raised past the first
        // attributed revision: the attributed record is taken above none,
        // as the Keeper takes it.
        Fetched::Record(row) => open_attributed(
            &row,
            &OpenRecord {
                seen: at.seen.filter(|_| at.attributed),
                ..*at
            },
        )
        .map(Some)
        .map_err(ReadError::Record),
        Fetched::Unchanged => Err(unchanged()),
        // Withheld, once one was accepted here: never the old kind instead.
        Fetched::Absent if at.attributed => Err(ReadError::Record(RecordRefusal::Unreadable(
            WITHHELD.into(),
        ))),
        Fetched::Absent => match store
            .get(RecordKind::Assistant, 0)
            .map_err(ReadError::Store)?
        {
            Fetched::Record(row) => open_old(&row, at).map(Some).map_err(ReadError::Record),
            Fetched::Unchanged => Err(unchanged()),
            Fetched::Absent => Ok(None),
        },
    }
}

/// Why a device that accepted an attributed record reads none.
pub const WITHHELD: &str =
    "the registry holds no attributed assistant record, though this device accepted one";

/// Why a write did not land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// Another write landed first: `stored` is the revision now.
    Conflict {
        stored: u64,
    },
    Store(StoreRefusal),
    /// Over a cap, a part out of bounds, or not sealed.
    Record(RecordRefusal),
}

/// What a write left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrote {
    pub followed: Followed,
    /// The sealed bytes written, as a reader keeps them.
    pub sealed: Vec<u8>,
}

/// `next`, the record as `me` changed it from `before` (none: no record
/// yet), written as the attributed record one revision above both
/// `before`'s and `seen` (the highest this device accepted), against the
/// attributed revision read (0 for the first). The first write after the
/// old kind's record (`before.written` none) copies it, then writes the old
/// kind off (`retire`); that second write is best effort, since the new
/// record already stands for every reader of this release.
pub fn write(
    store: &dyn RecordStore,
    at: &OpenRecord<'_>,
    me: &DeviceId,
    signing: &SigningKey,
    before: Option<&Followed>,
    next: &AssistantRecord,
    seen: u64,
) -> Result<Wrote, WriteError> {
    let empty = AssistantRecord::default();
    let (written, was, read) = match before {
        Some(f) => (f.written.as_ref(), &f.opened.record, f.opened.revision),
        None => (None, &empty, 0),
    };
    let replaces = if written.is_some() { read } else { 0 };
    let revision = read.max(seen) + 1;
    let body = attribute(written, was, next, at.person, me, signing)
        .map_err(|e| WriteError::Record(RecordRefusal::Unreadable(e)))?;
    let sealed = seal_record(
        &body,
        at.person,
        revision,
        me,
        signing,
        at.keys,
        at.chain.generation(),
    )
    .map_err(WriteError::Record)?;
    match store.put(RecordKind::AssistantV2, &sealed, revision, replaces) {
        Ok(_) => {}
        Err(PutError::Conflict { stored }) => return Err(WriteError::Conflict { stored }),
        Err(PutError::Refused(r)) => return Err(WriteError::Store(r)),
    }
    if let Some(old) = before.filter(|f| f.written.is_none()) {
        let _ = retire(store, at, me, signing, &old.opened);
    }
    let record = body
        .counted(at.person, at.chain, at.pins, at.floors)
        .map_err(WriteError::Record)?;
    Ok(Wrote {
        followed: Followed {
            opened: Opened {
                record,
                revision,
                signer: *me,
            },
            written: Some(body),
        },
        sealed,
    })
}

/// The old kind's record `old` written off one revision up: its epoch kept,
/// nothing else, so a machine of an older release finds the assistant off
/// and refuses every action of its (D14), and no reader of this release
/// takes a floor from it above the attributed record's epoch.
pub fn retire(
    store: &dyn RecordStore,
    at: &OpenRecord<'_>,
    me: &DeviceId,
    signing: &SigningKey,
    old: &Opened<AssistantRecord>,
) -> Result<(), WriteError> {
    let off = AssistantRecord {
        epoch: old.record.epoch,
        ..AssistantRecord::default()
    };
    let sealed = seal_record(
        &off,
        at.person,
        old.revision + 1,
        me,
        signing,
        at.keys,
        at.chain.generation(),
    )
    .map_err(WriteError::Record)?;
    match store.put(
        RecordKind::Assistant,
        &sealed,
        old.revision + 1,
        old.revision,
    ) {
        Ok(_) => Ok(()),
        Err(PutError::Conflict { stored }) => Err(WriteError::Conflict { stored }),
        Err(PutError::Refused(r)) => Err(WriteError::Store(r)),
    }
}

/// What a browser device writes into the attributed record (D11, D14):
/// the step-up acts with an approval, the rest with the daily unlock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BrowserWrite {
    /// A plan approved (step-up): its id and its steps' hashes, in order,
    /// as the notebook proposed them (`Plan::hashes`).
    ApprovePlan { plan: String, steps: Vec<String> },
    /// A rule accepted (step-up).
    AcceptRule { rule: Rule },
    /// A rule deleted, by its id (step-up, D10). Readers honour it from any
    /// device, since it only narrows.
    DeleteRule { rule: String },
    /// The lease renewed for `LEASE_SECONDS` from now (step-up).
    RenewLease,
    /// A cap pause lifted, now (step-up).
    Resume,
    /// The assistant off: the epoch raised.
    Off,
    /// The focus set, or cleared with none.
    Focus { focus: Option<String> },
    /// The brief's and the wrap's times, `HH:MM`; none clears the record's
    /// own (the brief falls back to the designation's, the wrap is off).
    Times {
        brief_at: Option<String>,
        wrap_at: Option<String>,
    },
}

/// `written`, the attributed record, changed by the browser device `me` as
/// `w` says at `now`: each entry it adds signed by `me` and approved with
/// `key` under the record's epoch. Refused for a step-up write without
/// `key`, for a plan, a renewal or a resume while the assistant is off, and
/// for an `off` while it is off already. A browser never writes the
/// designation.
pub fn browser_write(
    written: &AttributedRecord,
    w: &BrowserWrite,
    person: &str,
    me: &DeviceId,
    signing: &SigningKey,
    key: Option<&ApprovalKey>,
    now: jiff::Timestamp,
) -> Result<AttributedRecord, String> {
    let mut next = written.clone();
    let epoch = written.epoch;
    let on = written
        .designation
        .as_ref()
        .is_some_and(|d| d.entry.epoch == epoch);
    let off = || "the assistant is off".to_string();
    let approved = |act: Act| -> Result<Approval, String> {
        key.ok_or_else(|| "this needs the approval key: a step-up".to_string())?
            .approve(&act, epoch)
    };
    match w {
        BrowserWrite::ApprovePlan { plan, steps } => {
            if !on {
                return Err(off());
            }
            let entry = ApprovedPlan {
                plan: plan.clone(),
                steps: steps.clone(),
                approved_at: now.to_string(),
                epoch,
                device: me.to_string(),
            };
            let approval = approved(entry.act().expect("a plan has an act"))?;
            next.plans.retain(|p| p.entry.plan != *plan);
            next.plans
                .push(sign(entry, epoch, person, me, signing, Some(approval))?);
        }
        BrowserWrite::AcceptRule { rule } => {
            if next.rules.iter().any(|r| r.entry.id == rule.id) {
                return Err(format!(
                    "rule {:?} is accepted already",
                    crate::lists::clean(&rule.id)
                ));
            }
            let approval = approved(rule.act().expect("a rule has an act"))?;
            next.rules.push(sign(
                rule.clone(),
                epoch,
                person,
                me,
                signing,
                Some(approval),
            )?);
        }
        BrowserWrite::DeleteRule { rule } => {
            // The Face ID is asked (D10), though readers honour a deletion
            // from any device and no approval of it is kept.
            key.ok_or_else(|| "this needs the approval key: a step-up".to_string())?;
            let before = next.rules.len();
            next.rules.retain(|r| r.entry.id != *rule);
            if next.rules.len() == before {
                return Err(format!(
                    "no rule {:?} is in the record",
                    crate::lists::clean(rule)
                ));
            }
        }
        BrowserWrite::RenewLease => {
            if !on {
                return Err(off());
            }
            let lapses = now
                .checked_add(jiff::SignedDuration::from_secs(LEASE_SECONDS))
                .map_err(|e| e.to_string())?
                .to_string();
            let entry = Lease { lapses };
            let approval = approved(entry.act().expect("a lease has an act"))?;
            next.lease = Some(sign(entry, epoch, person, me, signing, Some(approval))?);
        }
        BrowserWrite::Resume => {
            if !on {
                return Err(off());
            }
            let entry = Resume {
                day: now.to_zoned(jiff::tz::TimeZone::UTC).date().to_string(),
                at: now.to_string(),
            };
            let approval = approved(entry.act().expect("a resume has an act"))?;
            next.resume = Some(sign(entry, epoch, person, me, signing, Some(approval))?);
        }
        BrowserWrite::Off => {
            if !on {
                return Err(off());
            }
            // As `designation::turn_off`: the designation kept, under its
            // old epoch; the plans, void under the new one, dropped.
            next.epoch = epoch + 1;
            next.plans.clear();
            next.brief_asked = None;
        }
        BrowserWrite::Focus { focus } => next.focus = focus.clone(),
        BrowserWrite::Times { brief_at, wrap_at } => {
            if let Some(t) = brief_at
                .iter()
                .chain(wrap_at)
                .find(|t| designation::brief_time(t).is_err())
            {
                return Err(format!(
                    "{:?} is not a time of day: give it as HH:MM, 24-hour",
                    crate::lists::clean(t)
                ));
            }
            next.brief_at = brief_at.clone();
            next.wrap_at = wrap_at.clone();
        }
    }
    next.check().map_err(|e| e.to_string())?;
    Ok(next)
}

/// A browser's write, ready to put: the record sealed and the revision it
/// replaces, so it lands only if no other write landed since (a conditional
/// write, as every device's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPut {
    pub sealed: Vec<u8>,
    pub revision: u64,
    pub replaces: u64,
}

/// The attributed record `row`, as the registry answered it, opened under
/// `at` and changed by the browser device `me` as `w` says
/// (`browser_write`), sealed one revision up. No attributed record yet is
/// refused: a machine of this release writes the first, copying the old
/// kind's with its own signatures. `now_ms` is a Unix time in milliseconds.
pub fn browser_put(
    row: Option<&Stored>,
    at: &OpenRecord<'_>,
    w: &BrowserWrite,
    me: &DeviceId,
    signing: &SigningKey,
    key: Option<&ApprovalKey>,
    now_ms: i64,
) -> Result<BrowserPut, String> {
    let now = jiff::Timestamp::from_millisecond(now_ms)
        .map_err(|_| "the time is not a Unix time in milliseconds".to_string())?;
    let row = row.ok_or("the assistant record is not in this release's format yet: turn the assistant on, or change it, on a machine of this release first")?;
    let opened = stored::<AttributedRecord>(row, at).map_err(|e| e.to_string())?;
    let next = browser_write(&opened.record, w, at.person, me, signing, key, now)?;
    let revision = opened
        .revision
        .checked_add(1)
        .ok_or("the record's revision is at its end")?;
    let sealed = seal_record(
        &next,
        at.person,
        revision,
        me,
        signing,
        at.keys,
        at.chain.generation(),
    )
    .map_err(|e| e.to_string())?;
    Ok(BrowserPut {
        sealed,
        revision,
        replaces: opened.revision,
    })
}
