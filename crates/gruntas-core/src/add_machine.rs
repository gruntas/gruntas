//! Adding a machine by link (Onboarding 2 spec, D7, D9, D11, D21;
//! R-ONB2-12, R-ONB2-19): the `AddMachine` act a pinned approval key signs,
//! the rule a machine judges it by, the pins that rule reads, the claim by
//! which the person's machines agree on one of them to act, the sealed
//! order that carries the act to them, and lock mode.
//!
//! **The act.** The new machine (B) opens a keyless pairing request and
//! prints `gruntas.com/add#<route>-<code>-<key>`. The key origin's `/add`
//! page shows the request, and one armed click plus a passkey or Face ID
//! makes the person's approval key sign `AddMachine`: the person, the
//! request, the kind (a machine), the hash of B's two public keys
//! (`key_hash`: the link's `<key>`, `add_link::key_hash`), B's proposed
//! name and OS, and an expiry at most `MAX_LIFETIME` ahead. It signs under
//! `LABEL_ACT`, never a step-up act's label, so neither stands for the
//! other.
//!
//! **The order** (`Order`): the act, its approval and B's code, sealed by
//! the approving browser to the person's user key, bound to one machine as
//! a host command is. `Order::seal` refuses any recipient but a machine on
//! the list and any sender but a browser on it, and `Order::open` the
//! same, so the registry never reads the code or an approved act. The seal
//! is to the user key: any of the person's devices could open it, and the
//! sender it names is its word, which the rule holds to the approver.
//!
//! **The rule** (`accept`, D9). Not the step-up acts' rule
//! (`approval::accept`, which wants `remote` full and a terminal pin on
//! this very machine): a machine takes an add when
//!
//! - lock mode is off;
//! - its `remote` is not `off` (one that is refuses, and another machine
//!   takes the request);
//! - the request is for a machine;
//! - the act names this person;
//! - the key is an approver's: published by a browser device on the
//!   verified list under that device's own signature
//!   (`approval::ApprovalKeys::listed`), pinned by at least one of the
//!   person's machines (`Pins::approvers`), and the browser the order says
//!   it is from;
//! - the signature verifies over this act;
//! - it has not expired, nor runs longer than `MAX_LIFETIME`, each with
//!   `SKEW` of clock allowance;
//! - its request is unseen here (`Seen`).
//!
//! `Opened::accept` judges an opened order by the rule (`accept`), records
//! its request as seen, and only then hands out its code with the
//! `pairing::Expected` built from the act it judged (`Taken`): the caller
//! writes `Seen` durably before it answers B's hello, so a replayed order
//! never gives a registry posing as B another guess at the code.
//!
//! **Pinning** (`pin`). A machine signs a pin for a browser device's
//! approval key with its own device key, only with a witness: its own
//! pairing of that browser (`pairing::Paired`), for the fingerprint that
//! pairing carried under B's MAC (`Paired::approval`), so a key the
//! browser publishes later is never pinned by it — the first browser when it pairs, a later one by the
//! machine that adds it — or a person at its terminal. A terminal pin of this machine's own (`approval::Pin`,
//! `approvalPins`) counts as its pin. A pin from a device that is not a
//! machine on the list counts for nothing, so a registry can withhold a
//! pin but never plant one. A pin lasts while its browser and its machine
//! are on the list; there is no unpin short of removing one of them.
//!
//! **The claim** (`Claim`). Every machine that opens an order signs a
//! claim on the act's hash, and the registry keeps one claim per request.
//! A machine acts only on a claim that is its own and verifies
//! (`Claim::is_mine`). A registry that hands two machines each their own
//! claim gets two pairings tried against one code: B answers one hello,
//! and the other machine's pairing fails at B's confirmation, so one add.
//!
//! **The pairing** (`pairing::PairA::with_code`). The claiming machine
//! runs today's SPAKE2 pairing as A with the code from the order, and
//! aborts unless the keys, name and OS B's MAC covers are the ones the act
//! approved.
//!
//! **Lock mode** (`LockMode`, `Locks`). A record a machine signs with its
//! device key, only from a person at a terminal (`AtTerminal`), that turns
//! link approvals and passkey restore off on every machine. Each machine
//! numbers its locks, and an unlock lifts the very locks it names, by
//! number and signature, so no clock decides it, a replayed record changes
//! nothing, and no unlock lifts a lock signed after it. A machine counts
//! a record signed by a machine on the list now, and keeps, for each
//! machine the list ever held, its highest lock taken and whether an
//! unlock naming that very lock was taken (`Locks::take`): bounded by the
//! list's history, a lock it saw outlives its signer's removal, and a
//! removed machine's later word never counts. An unlock lifts a lock only
//! where that same lock was taken: a stolen key that signs two locks at one
//! number can leave machines needing an unlock each, which fails closed. A
//! machine that removes another signs again its open locks (`Locks::carry`)
//! for the machines that never saw them. So a registry that withholds or
//! replays records cannot turn a lock off on a machine that has seen it; a
//! machine never handed it is not locked, which a withholding registry can
//! choose.
//!
//! **The record** (`Record`, `approver_pins`). The pins and lock-mode
//! records travel to every machine in a person record of their own,
//! sealed to the person and signed by its writer. Each entry is signed by
//! the machine whose word it is, so the record's writer vouches for
//! nothing: a reader takes from it only what verifies on its own list
//! (`Record::verified`), and keeps what it took, so a registry that rolls
//! the record back or withholds it takes away nothing a machine has seen.

pub use crate::add_link::key_hash;
use crate::approval::{self, Approval, ApprovalKey, ApprovalKeys, Listed, framed, hash32};
use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, Label, SigningKey, SigningPublic};
use crate::host_command;
use crate::pairing::{Expected, Paired, PairingCode, PeerKind};
use crate::remote::Remote;
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize as _, Zeroizing};

/// What an approval key signs for an add: `LABEL_ACT ‖ the act's bytes`.
pub const LABEL_ACT: &[u8] = b"gruntas/add-machine/v1";
/// What a machine signs to claim an act.
pub const LABEL_CLAIM: &[u8] = b"gruntas/add-machine-claim/v1";
/// What a machine signs to pin a browser's approval key.
pub const LABEL_PIN: &[u8] = b"gruntas/approver-pin/v1";
/// What a machine signs to set lock mode.
pub const LABEL_LOCK: &[u8] = b"gruntas/lock-mode/v1";
/// The longest an act is good for, from when it is judged: the pairing
/// request's ten minutes.
pub const MAX_LIFETIME: i64 = 10 * 60;
/// The clock allowance between the approving browser and the machine.
pub const SKEW: i64 = 2 * 60;
/// How long a machine remembers a request it took: well past any act's
/// life, so a second approval of one request never passes once the first
/// is forgotten.
pub const SEEN_FOR: i64 = 24 * 60 * 60;
/// The longest person id an act carries.
pub const MAX_ID: usize = 64;

/// The codes a refused add carries; the approval's two are the step-up
/// rule's own.
pub mod refusal {
    pub use crate::approval::refusal::{APPROVAL_INVALID, APPROVAL_NOT_PINNED};
    pub const REMOTE_OFF: &str = "remote_off";
    pub const LOCKED: &str = "locked";
    pub const NOT_A_MACHINE: &str = "not_a_machine";
    pub const EXPIRED: &str = "expired";
    pub const SEEN: &str = "seen";
}

/// What the request asks to add. Only `Machine` is ever signed or taken:
/// a browser pairs by a code from a machine, never by a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RequestKind {
    Machine,
    Browser,
}

impl RequestKind {
    fn byte(self) -> u8 {
        match self {
            RequestKind::Machine => Kind::Device as u8,
            RequestKind::Browser => Kind::Browser as u8,
        }
    }
}

/// The `AddMachine` act (D7 step 3), as an approval key signs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddMachine {
    /// The person's user id.
    pub person: String,
    /// The keyless pairing request's id, as the registry names it.
    pub request: String,
    pub kind: RequestKind,
    /// `key_hash` of B's keys: the link's 16 symbols (`add_link::KeyHash`).
    pub key_hash: String,
    /// B's proposed name, before the adding machine's suffix (D4).
    pub name: String,
    pub os: String,
    /// When it lapses: RFC 3339 in UTC, in its one spelling.
    pub expires: String,
}

fn text(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.is_empty() || s.len() > max || s.chars().any(crate::device_chain::refused_in_name) {
        return Err(format!("{what} is 1 to {max} bytes of printable text"));
    }
    Ok(())
}

fn timestamp(what: &str, t: &str) -> Result<jiff::Timestamp, String> {
    let at: jiff::Timestamp = t
        .parse()
        .map_err(|_| format!("{what} {t:?} is not an RFC 3339 time"))?;
    if at.to_string() != t {
        return Err(format!(
            "{what} {t:?} is not a time in its one UTC spelling ({at})"
        ));
    }
    Ok(at)
}

impl AddMachine {
    /// The message and the expiry, or why the act is not well formed.
    fn checked(&self) -> Result<(Vec<u8>, jiff::Timestamp), String> {
        text("the person", &self.person, MAX_ID)?;
        if !host_command::slug_shaped(&self.request) {
            return Err("the request is 1 to 64 letters, digits, _ and -".into());
        }
        let key = crate::add_link::KeyHash::parse(&self.key_hash)
            .ok_or("the key hash is the link's 16 symbols of lowercase base32")?;
        text("the name", &self.name, crate::pairing::MAX_NAME)?;
        // A name a command line would read as a flag, or that names
        // another machine once trimmed, is never signed on (B03's review).
        if self.name.starts_with('-') || self.name.trim() != self.name {
            return Err(
                "the name starts with a letter or digit, not - or a space, and ends with no space"
                    .into(),
            );
        }
        text("the OS", &self.os, crate::pairing::MAX_OS)?;
        let expires = timestamp("the expiry", &self.expires)?;
        let mut m = LABEL_ACT.to_vec();
        m.push(self.kind.byte());
        framed(&mut m, self.person.as_bytes());
        framed(&mut m, self.request.as_bytes());
        m.extend_from_slice(key.as_str().as_bytes());
        framed(&mut m, self.name.as_bytes());
        framed(&mut m, self.os.as_bytes());
        framed(&mut m, self.expires.as_bytes());
        Ok((m, expires))
    }

    /// What the approval key signs: `LABEL_ACT ‖ kind (1) ‖ person ‖
    /// request ‖ key hash (16) ‖ name ‖ OS ‖ expiry`, each other string
    /// length-prefixed (4). Refused for an act that is not well formed, so
    /// a signer and a verifier never read one two ways.
    pub fn message(&self) -> Result<Vec<u8>, String> {
        self.checked().map(|(m, _)| m)
    }

    /// SHA-256 of `message`, which a claim names.
    pub fn hash(&self) -> Result<[u8; 32], String> {
        Ok(e2e::labelled_hash(&[], &self.message()?))
    }

    /// The act approved by `key`: the key and its signature over `message`.
    /// Only a machine's request is signed.
    pub fn approve(&self, key: &ApprovalKey) -> Result<Approval, String> {
        if self.kind != RequestKind::Machine {
            return Err("only a machine is added by a link".into());
        }
        let signature = key.sign_add(&self.message()?)?;
        Ok(Approval {
            key: e2e::hex(&key.public()),
            signature: e2e::hex(&signature),
        })
    }
}

/// The machine on `chain` with this id, as its hex names it.
fn machine<'c>(chain: &'c Chain, hex: &str) -> Option<&'c crate::device_chain::Device> {
    let id = DeviceId::parse(hex).filter(|d| d.to_string() == hex)?;
    chain
        .devices()
        .iter()
        .find(|d| d.id() == id && d.kind == Kind::Device)
}

/// Whether the machine `hex` on `chain` signed `message` (`signature` in hex).
fn signed_by_machine(
    chain: &Chain,
    hex: &str,
    signature: &str,
    message: impl FnOnce(&DeviceId) -> Vec<u8>,
) -> bool {
    machine(chain, hex).is_some_and(|m| signed_by(&m.signing, &m.id(), signature, message))
}

fn signed_by(
    key: &SigningPublic,
    id: &DeviceId,
    signature: &str,
    message: impl FnOnce(&DeviceId) -> Vec<u8>,
) -> bool {
    let Some(sig) = e2e::unhex(signature).filter(|s| e2e::hex(s) == signature) else {
        return false;
    };
    key.verify_add_machine(&sig, &message(id)).is_ok()
}

// ------------------------------------------------------------------ pins

/// A machine's pin of a browser device's approval key, signed by the
/// machine's device key. Each field lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    /// The pinning machine.
    pub machine: String,
    /// The browser device the key is pinned for.
    pub device: String,
    /// The key's fingerprint (`approval::fingerprint`).
    pub fingerprint: String,
    pub signature: String,
}

/// `LABEL_PIN ‖ machine (16) ‖ browser (16) ‖ fingerprint (16) ‖ person`.
fn pin_message(person: &str, machine: &DeviceId, device: &DeviceId, fingerprint: &[u8]) -> Vec<u8> {
    [
        LABEL_PIN,
        &machine.0,
        &device.0,
        fingerprint,
        person.as_bytes(),
    ]
    .concat()
}

/// Why a machine may pin a browser's approval key.
pub enum PinWitness<'a> {
    /// It paired that browser itself (the first browser, or a later one it
    /// adds), and the key is the one that pairing carried under B's MAC
    /// (`Paired::approval`), never one read off the record.
    Paired(&'a Paired),
    /// A person at its terminal pinned it.
    Terminal(AtTerminal),
}

/// Pins the approval key `listed` for its browser device, signed by
/// `machine` with its device key. With a pairing as its witness, only the
/// browser that pairing added by this machine, for this person, in a
/// pairing of the person's own devices (never a workspace invite, whose
/// binding names the inviting admin), and only the key that pairing
/// carried, so a key read off the record alone is never pinned unasked.
pub fn pin(
    person: &str,
    machine: &DeviceId,
    signing: &SigningKey,
    listed: &Listed,
    witness: PinWitness<'_>,
) -> Result<Pin, String> {
    if let PinWitness::Paired(p) = witness
        && (p.binding().kind != PeerKind::SamePersonDevice
            || p.member().is_some()
            || p.binding().a_device != *machine
            || p.binding().user_id != person
            || p.device().kind != Kind::Browser
            || p.device().id() != listed.device
            || p.approval().as_deref() != Some(listed.fingerprint.as_str()))
    {
        return Err("a machine pins only a browser it paired itself".into());
    }
    let fp = e2e::unhex(&listed.fingerprint)
        .filter(|f| f.len() == 16)
        .ok_or("the fingerprint is not 16 bytes of hex")?;
    let signature = signing
        .sign_add_machine(&pin_message(person, machine, &listed.device, &fp))
        .map_err(|e| e.0)?;
    Ok(Pin {
        machine: machine.to_string(),
        device: listed.device.to_string(),
        fingerprint: listed.fingerprint.clone(),
        signature: e2e::hex(&signature),
    })
}

/// Where a machine keeps the pins it signed at a browser's pairing, in its
/// global config. They count on that machine from there, and travel to the
/// person's other machines in the `approver_pins` record (`Record`),
/// published by `gruntas machines add` and again by the host's presence
/// refresh. Apart from `approval::PINS_KEY`: a pin from a pairing approves
/// adds only, never a step-up act.
pub const SIGNED_PINS_KEY: &str = "approverPins";

impl Pin {
    /// The pins a config's `approverPins` holds; none when it is absent or
    /// does not read. A pin read here still counts only where it verifies
    /// (`Pins::approvers`).
    pub fn read(value: Option<&serde_json::Value>) -> Vec<Pin> {
        value
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    /// The pins kept, for a writer to add one to: none when absent, and an
    /// error when the value is there and doesn't read, so a writer never
    /// writes one pin over pins it couldn't read.
    pub fn read_kept(value: Option<&serde_json::Value>) -> Result<Vec<Pin>, String> {
        match value {
            None => Ok(Vec::new()),
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|e| format!("the pins kept don't read: {e}")),
        }
    }
}

/// The pins a machine reads: the person's machines' signed pins, and its
/// own terminal pins (`approval::Pin`, `approvalPins`).
pub struct Pins<'a> {
    pub signed: &'a [Pin],
    pub terminal: &'a [approval::Pin],
}

impl Pins<'_> {
    /// The approvers: the keys in `keys` that their browser device on
    /// `chain` published, and that a machine on `chain` pinned for that
    /// device, by a signed pin or by this machine's terminal.
    pub fn approvers(&self, person: &str, chain: &Chain, keys: &ApprovalKeys) -> Vec<Listed> {
        keys.listed(person, chain)
            .into_iter()
            .filter(|l| {
                let device = l.device.to_string();
                let fp = e2e::unhex(&l.fingerprint).unwrap_or_default();
                self.terminal
                    .iter()
                    .any(|p| p.device == device && p.fingerprint == l.fingerprint)
                    || self.signed.iter().any(|p| {
                        p.device == device
                            && p.fingerprint == l.fingerprint
                            && signed_by_machine(chain, &p.machine, &p.signature, |m| {
                                pin_message(person, m, &l.device, &fp)
                            })
                    })
            })
            .collect()
    }
}

impl Pin {
    /// Whether a machine on `chain` now signed this pin, for a browser on it.
    pub fn verifies(&self, person: &str, chain: &Chain) -> bool {
        let (Some(device), Some(fp)) = (
            id(&self.device),
            e2e::unhex(&self.fingerprint)
                .filter(|f| f.len() == 16 && e2e::hex(f) == self.fingerprint),
        ) else {
            return false;
        };
        chain
            .devices()
            .iter()
            .any(|d| d.id() == device && d.kind == Kind::Browser)
            && signed_by_machine(chain, &self.machine, &self.signature, |m| {
                pin_message(person, m, &device, &fp)
            })
    }
}

// ------------------------------------------------------------- the record

/// The most pins, and the most lock-mode records, the record carries.
pub const MAX_RECORD_ENTRIES: usize = 256;

/// The approver pins and lock-mode records, as they travel to every
/// machine (`RecordKind::ApproverPins`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    #[serde(default)]
    pub pins: Vec<Pin>,
    #[serde(default)]
    pub locks: Vec<LockMode>,
}

impl Record {
    /// What of it verifies on `chain` for `person`: pins by a machine on it
    /// for a browser on it, and lock-mode records by a machine on it.
    pub fn verified(&self, person: &str, chain: &Chain) -> Record {
        Record {
            pins: self
                .pins
                .iter()
                .filter(|p| p.verifies(person, chain))
                .cloned()
                .collect(),
            locks: self
                .locks
                .iter()
                .filter(|l| l.verifies(person, chain))
                .cloned()
                .collect(),
        }
    }

    /// The record as sealed to `person`, its writer's signature unread:
    /// each entry is its own machine's word, held to the reader's list by
    /// `verified`, so a record last written by a machine since removed
    /// still gives what verifies, and nothing else. It must be sealed at
    /// `revision`, the row's: an old record served under a higher number
    /// does not open, so a reader's floor is never raised by the
    /// registry's word alone.
    pub fn open(
        sealed: &[u8],
        person: &str,
        revision: u64,
        keys: &UserKeys,
    ) -> Result<Record, String> {
        use crate::assistant::{Body as _, MAX_SEALED, SignedRecord};
        if sealed.len() > MAX_SEALED {
            return Err(format!("the approver pins are over {MAX_SEALED} bytes"));
        }
        let plain = Zeroizing::new(
            e2e::open_from_person(sealed, Label::ApproverPins, person.as_bytes(), keys)
                .map_err(|e| e.0)?,
        );
        let signed: SignedRecord = serde_json::from_slice(&plain)
            .map_err(|_| "the approver pins do not read".to_string())?;
        if signed.kind != crate::assistant::RecordKind::ApproverPins || signed.person != person {
            return Err("it is another record than this person's approver pins".into());
        }
        if signed.revision != revision {
            return Err(format!(
                "the approver pins were sealed at revision {}, and are served as revision {revision}",
                signed.revision
            ));
        }
        let record: Record = serde_json::from_str(&signed.body)
            .map_err(|_| "the approver pins do not read".to_string())?;
        record.check().map_err(|e| e.to_string())?;
        Ok(record)
    }

    /// The record as a writer on `chain` publishes it (the security
    /// review): an entry is dropped only when `chain` settles that it no
    /// longer counts (its signer, or a pin's browser, removed; or both
    /// listed and its signature failing), so a writer whose list lags
    /// keeps what it can't verify yet for the readers who can. Lock
    /// records are compacted to what lock mode is read from: each
    /// machine's highest record and highest lock, the highest carry of
    /// each machine named, and the unlocks naming one of those locks, so
    /// their number is bounded by the machines, never by their history.
    pub fn published(&self, person: &str, chain: &Chain) -> Record {
        let state = |hex: &str| match DeviceId::parse(hex) {
            Some(d) if chain.removed(d) => Some(false),
            Some(d) if chain.devices().iter().any(|x| x.id() == d) => Some(true),
            _ => None,
        };
        let pins = self
            .pins
            .iter()
            .filter(|p| match (state(&p.machine), state(&p.device)) {
                (Some(false), _) | (_, Some(false)) => false,
                (Some(true), Some(true)) => p.verifies(person, chain),
                _ => true,
            });
        let sure: Vec<&LockMode> = self
            .locks
            .iter()
            .filter(|l| l.verifies(person, chain))
            .collect();
        let mut keep: Vec<&LockMode> = Vec::new();
        // The locks an unlock may lift: each machine's highest own lock,
        // and the highest carry of each machine named.
        let mut highest: Vec<(&str, u64, &str)> = Vec::new();
        let mut signers: Vec<&str> = sure.iter().map(|l| l.machine.as_str()).collect();
        signers.sort_unstable();
        signers.dedup();
        for m in &signers {
            keep.extend(
                sure.iter()
                    .copied()
                    .filter(|l| l.machine == *m)
                    .max_by_key(|l| l.seq),
            );
            if let Some(l) = sure
                .iter()
                .copied()
                .filter(|l| l.machine == *m && l.on)
                .max_by_key(|l| l.seq)
            {
                keep.push(l);
                highest.push((l.machine.as_str(), l.seq, l.signature.as_str()));
            }
        }
        let mut named: Vec<&str> = sure
            .iter()
            .filter(|l| l.on)
            .flat_map(|l| l.names.iter().map(|n| n.machine.as_str()))
            .collect();
        named.sort_unstable();
        named.dedup();
        for x in named {
            let carried = sure
                .iter()
                .copied()
                .filter(|l| l.on)
                .filter_map(|l| l.names.iter().find(|n| n.machine == x).map(|n| (l, n)))
                .max_by_key(|(_, n)| n.seq);
            if let Some((l, n)) = carried {
                keep.push(l);
                highest.push((x, n.seq, n.lock.as_str()));
            }
        }
        keep.extend(sure.iter().copied().filter(|l| {
            !l.on
                && l.names.iter().any(|n| {
                    highest
                        .iter()
                        .any(|h| h.0 == n.machine && h.1 == n.seq && h.2 == n.lock)
                })
        }));
        // Not verified: kept only while its signer is one this list never
        // held (it may be newer than the list).
        let kept = |l: &LockMode| {
            keep.iter().any(|k| std::ptr::eq(*k, l))
                || (!sure.iter().any(|k| std::ptr::eq(*k, l)) && state(&l.machine).is_none())
        };
        let mut locks: Vec<LockMode> = Vec::new();
        for l in self.locks.iter().filter(|l| kept(l)) {
            if !locks.contains(l) {
                locks.push(l.clone());
            }
        }
        Record {
            pins: pins.cloned().collect(),
            locks,
        }
    }

    /// `other`'s entries this lacks, added. Whether any was.
    pub fn merge(&mut self, other: &Record) -> bool {
        let before = (self.pins.len(), self.locks.len());
        for p in &other.pins {
            if !self.pins.contains(p) {
                self.pins.push(p.clone());
            }
        }
        for l in &other.locks {
            if !self.locks.contains(l) {
                self.locks.push(l.clone());
            }
        }
        (self.pins.len(), self.locks.len()) != before
    }
}

impl crate::assistant::Body for Record {
    const KIND: crate::assistant::RecordKind = crate::assistant::RecordKind::ApproverPins;
    fn check(&self) -> Result<(), crate::lists::Refusal> {
        use crate::lists::Refusal;
        if self.pins.len() > MAX_RECORD_ENTRIES || self.locks.len() > MAX_RECORD_ENTRIES {
            return Err(Refusal::Cap {
                what: format!(
                    "the approver pins ({}) or lock records ({})",
                    self.pins.len(),
                    self.locks.len()
                ),
                most: MAX_RECORD_ENTRIES,
            });
        }
        Ok(())
    }
}

// -------------------------------------------------------------- the rule

/// Requests this machine has taken, each with when it was taken, in
/// seconds, kept `SEEN_FOR`, so one approval adds once here. Written
/// durably before the order's pairing answers B.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub requests: Vec<(String, i64)>,
}

impl Seen {
    pub fn contains(&self, request: &str) -> bool {
        self.requests.iter().any(|(r, _)| r == request)
    }

    fn record(&mut self, request: &str, now: i64) {
        self.requests
            .retain(|(r, at)| r != request && now - at <= SEEN_FOR);
        self.requests.push((request.to_owned(), now));
    }
}

/// A machine as it judges an add (D9).
pub struct Machine<'a> {
    /// This person's user id.
    pub person: &'a str,
    /// The verified device list.
    pub chain: &'a Chain,
    /// The person's published approval keys.
    pub keys: &'a ApprovalKeys,
    pub pins: Pins<'a>,
    pub remote: Remote,
    /// Whether lock mode is on, as this machine holds it (`Locks::on`).
    pub locked: bool,
    pub now: jiff::Timestamp,
}

/// Why an add was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Lock mode is on: only a code or ssh adds a machine.
    Locked,
    /// This machine's `remote` is off: another machine takes it.
    RemoteOff,
    /// The request is not for a machine.
    NotAMachine,
    /// The key is no approver's: not published by a browser on the list,
    /// pinned by none of the person's machines, or not the sender's.
    NotPinned,
    /// The act is not well formed, names another person, or its signature
    /// does not verify.
    Invalid { why: String },
    /// It lapsed, or was made to last longer than an add may.
    Expired,
    /// Its request was taken here before.
    Seen,
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::Locked => refusal::LOCKED,
            Refusal::RemoteOff => refusal::REMOTE_OFF,
            Refusal::NotAMachine => refusal::NOT_A_MACHINE,
            Refusal::NotPinned => refusal::APPROVAL_NOT_PINNED,
            Refusal::Invalid { .. } => refusal::APPROVAL_INVALID,
            Refusal::Expired => refusal::EXPIRED,
            Refusal::Seen => refusal::SEEN,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Locked => {
                f.write_str("lock mode is on: add a machine with a code or over ssh")
            }
            Refusal::RemoteOff => {
                f.write_str("this machine's remote is off, so another machine adds it")
            }
            Refusal::NotAMachine => f.write_str("the request is not for a machine"),
            Refusal::NotPinned => {
                f.write_str("the approval is from no browser your machines trust")
            }
            Refusal::Invalid { why } => write!(f, "the approval does not verify: {why}"),
            Refusal::Expired => f.write_str("the approval has expired"),
            Refusal::Seen => f.write_str("this request was already taken"),
        }
    }
}

/// `act`, approved by `approval` and sent by the browser `from`, judged by
/// D9's rule; on success its request is recorded in `seen`, and the
/// approving browser, which the toast names, returned. An opened order is
/// judged by `Opened::accept`, which is the way to its code.
pub fn accept(
    m: &Machine<'_>,
    seen: &mut Seen,
    from: &DeviceId,
    act: &AddMachine,
    approval: &Approval,
) -> Result<Listed, Refusal> {
    if m.locked {
        return Err(Refusal::Locked);
    }
    if m.remote == Remote::Off {
        return Err(Refusal::RemoteOff);
    }
    if act.kind != RequestKind::Machine {
        return Err(Refusal::NotAMachine);
    }
    let (message, expires) = act.checked().map_err(|why| Refusal::Invalid { why })?;
    if act.person != m.person {
        return Err(Refusal::Invalid {
            why: "it is for another person".into(),
        });
    }
    let key = hash32("the approval key", &approval.key).map_err(|why| Refusal::Invalid { why })?;
    let fp = approval::fingerprint(&key);
    let approver = m
        .pins
        .approvers(m.person, m.chain, m.keys)
        .into_iter()
        .find(|l| l.fingerprint == fp && l.device == *from)
        .ok_or(Refusal::NotPinned)?;
    if !approval::signed(&key, &message, &approval.signature) {
        return Err(Refusal::Invalid {
            why: "it signs another act, or nothing".into(),
        });
    }
    let (now, expires) = (m.now.as_second(), expires.as_second());
    if now > expires + SKEW || expires > now + MAX_LIFETIME + SKEW {
        return Err(Refusal::Expired);
    }
    if seen.contains(&act.request) {
        return Err(Refusal::Seen);
    }
    seen.record(&act.request, now);
    Ok(approver)
}

// ------------------------------------------------------------- the order

/// The act, its approval and B's code: what the approving browser seals
/// to each of the person's machines. Never serialized but by `seal`, and
/// the code is wiped when it is dropped.
pub struct Order {
    pub act: AddMachine,
    pub approval: Approval,
    code: PairingCode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOut<'a> {
    act: &'a AddMachine,
    approval: &'a Approval,
    code: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireIn {
    act: AddMachine,
    approval: Approval,
    code: String,
}

impl Order {
    pub fn new(act: AddMachine, approval: Approval, code: PairingCode) -> Order {
        Order {
            act,
            approval,
            code,
        }
    }

    /// Sealed by the browser device `me` to the person's devices, bound to
    /// `id` and the machine `to`: refused unless `me` is a browser and `to`
    /// a machine on `chain`. The order travels sealed, or not at all.
    pub fn seal(
        &self,
        id: &str,
        me: &DeviceId,
        to: &DeviceId,
        chain: &Chain,
        keys: &UserKeys,
    ) -> Result<Vec<u8>, String> {
        ends(chain, me, to)?;
        let code = std::str::from_utf8(self.code.as_bytes()).map_err(|_| "the code is not text")?;
        let mut json = Zeroizing::new(Vec::with_capacity(4096));
        serde_json::to_writer(
            &mut *json,
            &WireOut {
                act: &self.act,
                approval: &self.approval,
                code,
            },
        )
        .map_err(|e| e.to_string())?;
        e2e::seal_to_person(
            keys,
            chain.generation(),
            Label::AddMachineOrder,
            &host_command::binding(id, me, to),
            &json,
        )
        .map_err(|e| e.0)
    }

    /// An order sealed to the machine `me` under `id`, said to be from
    /// `from`, opened: refused unless `from` is a browser on `chain` and
    /// `me` a machine on it. It is still to be judged (`Opened::accept`).
    pub fn open(
        sealed: &[u8],
        id: &str,
        from: &DeviceId,
        me: &DeviceId,
        keys: &UserKeys,
        chain: &Chain,
    ) -> Result<Opened, String> {
        ends(chain, from, me)?;
        let json = Zeroizing::new(host_command::open(
            sealed,
            host_command::MAX_SEALED,
            Label::AddMachineOrder,
            &host_command::binding(id, from, me),
            from,
            keys,
            chain,
            "add",
        )?);
        let WireIn {
            act,
            approval,
            code: mut typed,
        } = serde_json::from_slice(&json).map_err(|_| "the add does not read".to_string())?;
        let code = PairingCode::parse(&typed).ok_or("the add's code does not read");
        typed.zeroize();
        Ok(Opened {
            from: *from,
            order: Order {
                act,
                approval,
                code: code?,
            },
        })
    }
}

/// An order a machine opened, and the browser it says it is from. Made
/// only by `Order::open`.
#[derive(Debug)]
pub struct Opened {
    from: DeviceId,
    order: Order,
}

/// An add this machine took: the approving browser, which the toast
/// names; B's code; and what B's MAC must cover (`PairA::with_code`).
#[derive(Debug)]
pub struct Taken {
    pub approver: Listed,
    pub code: PairingCode,
    pub expect: Expected,
    /// The rule again, before the user key goes out.
    pub recheck: Recheck,
}

impl Opened {
    pub fn from(&self) -> DeviceId {
        self.from
    }

    pub fn act(&self) -> &AddMachine {
        &self.order.act
    }

    /// The order judged by D9's rule (`accept`) as from its sender: on
    /// success its request is recorded in `seen`, which the caller writes
    /// durably before it pairs, and the code is handed out with the
    /// `Expected` built from the act judged. The only way to the code.
    pub fn accept(self, m: &Machine<'_>, seen: &mut Seen) -> Result<Taken, Refusal> {
        let Order {
            act,
            approval,
            code,
        } = self.order;
        let approver = accept(m, seen, &self.from, &act, &approval)?;
        let recheck = Recheck {
            from: self.from,
            act: act.clone(),
            approval,
        };
        Ok(Taken {
            approver,
            code,
            expect: Expected {
                key_hash: act.key_hash,
                name: act.name,
                os: act.os,
            },
            recheck,
        })
    }
}

/// A taken order, to be judged again by D9's rule just before B is sent
/// the user key: the pairing's waits can outlast the act, the approving
/// browser's place on the list, or remote control and lock mode as the
/// person left them.
#[derive(Debug, Clone)]
pub struct Recheck {
    from: DeviceId,
    act: AddMachine,
    approval: Approval,
}

impl Recheck {
    /// The rule again, against `m` as it is now. The request is already in
    /// this machine's `Seen`, which is not asked again.
    pub fn again(&self, m: &Machine<'_>) -> Result<(), Refusal> {
        accept(
            m,
            &mut Seen::default(),
            &self.from,
            &self.act,
            &self.approval,
        )
        .map(|_| ())
    }
}

/// An order goes from a browser on `chain` to a machine on it.
fn ends(chain: &Chain, browser: &DeviceId, machine: &DeviceId) -> Result<(), String> {
    let devices = chain.devices();
    if !devices
        .iter()
        .any(|d| d.id() == *browser && d.kind == Kind::Browser)
    {
        return Err("an add comes only from one of your browsers".into());
    }
    if !devices
        .iter()
        .any(|d| d.id() == *machine && d.kind == Kind::Device)
    {
        return Err("an add goes only to one of your machines".into());
    }
    Ok(())
}

impl std::fmt::Debug for Order {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Order")
            .field("act", &self.act)
            .field("approval", &self.approval)
            .finish_non_exhaustive()
    }
}

// ------------------------------------------------------------- the claim

/// A machine's claim to act on an add, signed by its device key. The
/// registry keeps one per request. Each field lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub machine: String,
    /// The act's hash (`AddMachine::hash`).
    pub act: String,
    pub signature: String,
}

/// `LABEL_CLAIM ‖ machine (16) ‖ act hash (32)`.
fn claim_message(machine: &DeviceId, act: &[u8; 32]) -> Vec<u8> {
    [LABEL_CLAIM, &machine.0, act].concat()
}

impl Claim {
    /// `machine`'s claim on `act`.
    pub fn new(
        act: &AddMachine,
        machine: &DeviceId,
        signing: &SigningKey,
    ) -> Result<Claim, String> {
        let hash = act.hash()?;
        let signature = signing
            .sign_add_machine(&claim_message(machine, &hash))
            .map_err(|e| e.0)?;
        Ok(Claim {
            machine: machine.to_string(),
            act: e2e::hex(&hash),
            signature: e2e::hex(&signature),
        })
    }

    /// Whether `me` acts on `act` under this claim: it is `me`'s own, for
    /// this act, and signed by `me`'s key on `chain`. Any other claim,
    /// valid or not, means another machine acts, or none.
    pub fn is_mine(&self, act: &AddMachine, me: &DeviceId, chain: &Chain) -> bool {
        let Ok(hash) = act.hash() else { return false };
        self.machine == me.to_string()
            && self.act == e2e::hex(&hash)
            && signed_by_machine(chain, &self.machine, &self.signature, |m| {
                claim_message(m, &hash)
            })
    }
}

// -------------------------------------------------------------- lock mode

/// Proof that a person is at a terminal: stdin and stderr are terminals,
/// and this is not CI. The core does no I/O, so its caller (the CLI's
/// `gruntas config set join`, B10) probes them; a lock is signed only
/// with one.
#[derive(Debug, Clone, Copy)]
pub struct AtTerminal(());

impl AtTerminal {
    pub fn confirm(stdin_tty: bool, stderr_tty: bool, in_ci: bool) -> Option<AtTerminal> {
        (stdin_tty && stderr_tty && !in_ci).then_some(AtTerminal(()))
    }
}

/// Lock mode as a machine set it, signed by its device key. A lock (`on`)
/// is the machine's `seq`th, and names the lock it carries for a machine
/// being removed; an unlock lifts exactly the locks it names, by number and
/// signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LockMode {
    pub on: bool,
    pub machine: String,
    /// The signing machine's own count of the records it signed.
    pub seq: u64,
    /// When it was set, for people to read: RFC 3339 in UTC. Nothing is
    /// ordered by it.
    pub at: String,
    /// A lock's: the locks it carries; an unlock's: the locks it lifts.
    #[serde(default)]
    pub names: Vec<Named>,
    pub signature: String,
}

/// A machine's lock: its number, and its signature (lowercase hex), which
/// no one can know before the machine signs it, so an unlock names only a
/// lock that existed when it was signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub machine: String,
    pub seq: u64,
    pub lock: String,
}

/// The most machines one record names.
pub const MAX_NAMED: usize = 256;

fn id(hex: &str) -> Option<DeviceId> {
    DeviceId::parse(hex).filter(|d| d.to_string() == hex)
}

impl LockMode {
    /// `LABEL_LOCK ‖ on (1) ‖ machine (16) ‖ seq (8) ‖ at ‖ count (4) ‖
    /// (machine (16) ‖ seq (8) ‖ lock's signature (64))… ‖ person`, `at` length-prefixed. None for
    /// a record that is not well formed.
    fn message(&self, person: &str, machine: &DeviceId) -> Option<Vec<u8>> {
        if self.names.len() > MAX_NAMED || self.seq == 0 {
            return None;
        }
        let mut m = LABEL_LOCK.to_vec();
        m.push(u8::from(self.on));
        m.extend_from_slice(&machine.0);
        m.extend_from_slice(&self.seq.to_be_bytes());
        framed(&mut m, self.at.as_bytes());
        m.extend_from_slice(&(self.names.len() as u32).to_be_bytes());
        for n in &self.names {
            m.extend_from_slice(&id(&n.machine)?.0);
            m.extend_from_slice(&n.seq.to_be_bytes());
            let lock: [u8; 64] = e2e::unhex(&n.lock)
                .filter(|b| e2e::hex(b) == n.lock)?
                .try_into()
                .ok()?;
            m.extend_from_slice(&lock);
        }
        m.extend_from_slice(person.as_bytes());
        Some(m)
    }

    fn sign(
        person: &str,
        on: bool,
        seq: u64,
        at: jiff::Timestamp,
        names: Vec<Named>,
        machine: &DeviceId,
        signing: &SigningKey,
    ) -> Result<LockMode, String> {
        let mut l = LockMode {
            on,
            machine: machine.to_string(),
            seq,
            at: at.to_string(),
            names,
            signature: String::new(),
        };
        let m = l.message(person, machine).ok_or_else(|| format!("a lock record is numbered from 1 and names at most {MAX_NAMED} locks, each with its signature"))?;
        l.signature = e2e::hex(&signing.sign_add_machine(&m).map_err(|e| e.0)?);
        Ok(l)
    }

    /// Whether a machine on `chain` now signed it for `person`.
    pub fn verifies(&self, person: &str, chain: &Chain) -> bool {
        signed_by_machine(chain, &self.machine, &self.signature, |m| {
            self.message(person, m).unwrap_or_default()
        })
    }
}

/// What a machine took of lock mode, kept across restarts: per machine,
/// its highest lock taken (`locked`, with its signature `lock`), the
/// number of the highest lock an unlock naming it lifted (`lifted`), and
/// the highest record it signed itself. Lock mode is on while some
/// machine's highest lock is not lifted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locks {
    pub machines: Vec<Held>,
}

/// A machine's locks as another holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub machine: String,
    pub locked: u64,
    pub lifted: u64,
    /// The highest `seq` of a record it signed: the next is one more.
    pub signed: u64,
    /// The signature of its lock numbered `locked`, which an unlock names.
    pub lock: String,
}

impl Locks {
    /// `machine`'s entry, made only for a machine `chain` has ever held,
    /// so the entries are bounded by the list's history.
    fn held(&mut self, chain: &Chain, machine: &str) -> Option<&mut Held> {
        if let Some(i) = self.machines.iter().position(|h| h.machine == machine) {
            return Some(&mut self.machines[i]);
        }
        chain.signer(id(machine)?)?;
        self.machines.push(Held {
            machine: machine.into(),
            ..Held::default()
        });
        self.machines.last_mut()
    }

    /// Takes every record in `read` that a machine on `chain` now signed
    /// for `person`: locks first, then unlocks, an unlock lifting only the
    /// very lock it names, by number and signature, so no record lifts a
    /// lock signed after it. Pass every record read each time, not only new
    /// ones: an unlock read before its lock lifts it only when both come
    /// together. What it took before stays,
    /// whoever is listed now.
    pub fn take(&mut self, person: &str, chain: &Chain, read: &[LockMode]) {
        let read: Vec<&LockMode> = read.iter().filter(|l| l.verifies(person, chain)).collect();
        for l in read.iter().filter(|l| l.on) {
            if let Some(own) = self.held(chain, &l.machine) {
                own.signed = own.signed.max(l.seq);
                if l.seq > own.locked {
                    (own.locked, own.lock) = (l.seq, l.signature.clone());
                }
            }
            // A carry counts only for a machine removed from the list: it
            // never signs again, so no listed key can set the number a
            // listed machine's next lock must pass.
            for n in l
                .names
                .iter()
                .filter(|n| n.machine != l.machine && machine(chain, &n.machine).is_none())
            {
                if let Some(h) = self.held(chain, &n.machine)
                    && n.seq > h.locked
                {
                    (h.locked, h.lock) = (n.seq, n.lock.clone());
                }
            }
        }
        for l in read.iter().filter(|l| !l.on) {
            if let Some(own) = self.held(chain, &l.machine) {
                own.signed = own.signed.max(l.seq);
            }
            for n in &l.names {
                if let Some(h) = self
                    .machines
                    .iter_mut()
                    .find(|h| h.machine == n.machine && h.locked == n.seq && h.lock == n.lock)
                {
                    h.lifted = h.lifted.max(n.seq);
                }
            }
        }
    }

    /// Whether lock mode is on.
    pub fn on(&self) -> bool {
        self.machines.iter().any(|h| h.locked > h.lifted)
    }

    fn open(&self) -> Vec<Named> {
        self.machines
            .iter()
            .filter(|h| h.locked > h.lifted)
            .map(|h| Named {
                machine: h.machine.clone(),
                seq: h.locked,
                lock: h.lock.clone(),
            })
            .collect()
    }

    /// The number this machine's next record takes: one past the highest
    /// it signed that this machine took.
    fn next(&self, machine: &DeviceId) -> Result<u64, String> {
        let signed = self
            .machines
            .iter()
            .find(|h| h.machine == machine.to_string())
            .map_or(0, |h| h.signed);
        signed
            .checked_add(1)
            .ok_or_else(|| "this machine's lock records are numbered out".to_string())
    }

    /// Lock mode turned on by `machine`, from a terminal. The caller takes
    /// it (`take`) and publishes it.
    pub fn lock(
        &self,
        person: &str,
        now: jiff::Timestamp,
        machine: &DeviceId,
        signing: &SigningKey,
        _person_at: AtTerminal,
    ) -> Result<LockMode, String> {
        LockMode::sign(
            person,
            true,
            self.next(machine)?,
            now,
            Vec::new(),
            machine,
            signing,
        )
    }

    /// Lock mode turned off by `machine`, from a terminal: unlocks of
    /// every lock this machine holds open, `MAX_NAMED` machines to each.
    pub fn unlock(
        &self,
        person: &str,
        now: jiff::Timestamp,
        machine: &DeviceId,
        signing: &SigningKey,
        _person_at: AtTerminal,
    ) -> Result<Vec<LockMode>, String> {
        let open = self.open();
        let mut seq = self.next(machine)?;
        let mut out = Vec::new();
        for names in open.chunks(MAX_NAMED) {
            out.push(LockMode::sign(
                person,
                false,
                seq,
                now,
                names.to_vec(),
                machine,
                signing,
            )?);
            seq = seq
                .checked_add(1)
                .ok_or("this machine's lock records are numbered out")?;
        }
        if out.is_empty() {
            out.push(LockMode::sign(
                person,
                false,
                seq,
                now,
                Vec::new(),
                machine,
                signing,
            )?);
        }
        Ok(out)
    }

    /// The open locks of `removed`, a machine being removed, signed again
    /// by `machine`, which removes it: a machine that never saw them reads
    /// them from a machine still listed, and an unlock of the removed
    /// machine's locks lifts them there too.
    pub fn carry(
        &self,
        person: &str,
        removed: &DeviceId,
        now: jiff::Timestamp,
        machine: &DeviceId,
        signing: &SigningKey,
    ) -> Result<Option<LockMode>, String> {
        let removed = removed.to_string();
        let carried: Vec<Named> = self
            .open()
            .into_iter()
            .filter(|n| n.machine == removed)
            .collect();
        if carried.is_empty() {
            return Ok(None);
        }
        LockMode::sign(
            person,
            true,
            self.next(machine)?,
            now,
            carried,
            machine,
            signing,
        )
        .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::DeviceKey;
    use crate::pairing::{Binding, Member, NewDevice};

    /// B06 hardening: a pairing witnesses a pin only when it paired the
    /// person's own browser. A workspace invite's pairing (kind 2, whose
    /// binding names the inviting admin, with a member) never does, even
    /// were it a browser carrying a key, which no exchange makes today.
    #[test]
    fn b06_only_a_same_person_pairing_witnesses_a_pin() {
        let (machine, signing) = (DeviceKey::generate().id(), SigningKey::generate());
        let browser = NewDevice {
            kind: Kind::Browser,
            device: DeviceKey::generate().public(),
            signing: SigningKey::generate().public(),
            name: "Chrome on Linux".into(),
            os: "Linux".into(),
        };
        let fp = [0x5A; 16];
        let listed = Listed {
            device: browser.id(),
            name: browser.name.clone(),
            fingerprint: e2e::hex(&fp),
        };
        let binding = |kind| Binding {
            kind,
            user_id: "usr_1".into(),
            a_device: machine,
            b_device: browser.id(),
            b_kind: Kind::Browser,
        };
        let member = Member {
            workspace: "ws_1".into(),
            invitee: "usr_2".into(),
            root: [7; 32],
        };
        let own = Paired::forged(
            binding(PeerKind::SamePersonDevice),
            None,
            browser.clone(),
            Some(fp),
        );
        assert!(
            pin(
                "usr_1",
                &machine,
                &signing,
                &listed,
                PinWitness::Paired(&own)
            )
            .is_ok()
        );
        for (what, p) in [
            (
                "a workspace invite",
                Paired::forged(
                    binding(PeerKind::WorkspaceMember),
                    Some(member.clone()),
                    browser.clone(),
                    Some(fp),
                ),
            ),
            (
                "an invite's kind alone",
                Paired::forged(
                    binding(PeerKind::WorkspaceMember),
                    None,
                    browser.clone(),
                    Some(fp),
                ),
            ),
            (
                "a member alone",
                Paired::forged(
                    binding(PeerKind::SamePersonDevice),
                    Some(member.clone()),
                    browser.clone(),
                    Some(fp),
                ),
            ),
        ] {
            assert!(
                pin("usr_1", &machine, &signing, &listed, PinWitness::Paired(&p)).is_err(),
                "{what}"
            );
        }
    }
}
