//! The approval key and step-up acts (Telegram spec, D10, R-TG-9).
//!
//! A browser device holds a second Ed25519 key, its **approval key**,
//! unwrapped only by an unlock of its own (a second Face ID in the Mini
//! App, a second passkey ceremony under another PRF salt on a desktop),
//! never by the daily one. It signs the acts that widen what agents may
//! do — approving a plan, accepting or deleting a rule, renewing the lease,
//! resume, allowing a permission prompt — over `LABEL_APPROVAL_V1`, the
//! act's kind, the current assistant epoch and the act's bytes (`message`).
//!
//! **Publishing.** The device signs its approval key's public half with
//! its own device key (`publish`, over `LABEL_APPROVAL_KEY_V1`, its id, the
//! key and the person) into the person-scoped record of kind
//! `approvalKeys` (`ApprovalKeys`), sealed to the person's devices like the
//! assistant's records. Chosen over the pairing transcript because every
//! machine reads that record, not only the one that paired the phone:
//! `gruntas remote full` on any other machine lists the keys from it. A
//! key there counts only when its device is a browser on the verified
//! device list and the device's own signature verifies (`ApprovalKeys::
//! listed`), so the registry can withhold a key but never put one there.
//!
//! **Pinning.** A machine accepts an approval only from a key it pinned on
//! a terminal: the global config's `approvalPins` (`PINS_KEY`), a list of
//! `Pin`s, each a key's fingerprint and the device it belongs to. A
//! re-paired phone is a new device with a new key, pinned again.
//!
//! **The check** (`accept`): a step-up act from a browser device passes
//! only at `remote` full, only from a device on the list whose key is
//! pinned for it, and only when the signature verifies over this act under
//! the current epoch. A delegate step approved from a browser counts
//! against `DELEGATED_STARTS_PER_DAY` on the target (`DelegatedStarts`).

use crate::assistant::{Body, MAX_STEPS, RecordKind, Rule};
use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, LABEL_APPROVAL_KEY_V1, LABEL_APPROVAL_V1, SigningKey};
use crate::lists::Refusal;
use crate::remote::Remote;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The global config's key for the pinned approval keys: a list of `Pin`.
pub const PINS_KEY: &str = "approvalPins";
/// The delegated starts a target takes from browser-approved plans in a
/// day (D10): the next is refused `cap_reached`.
pub const DELEGATED_STARTS_PER_DAY: u32 = 20;
/// The keys an `approvalKeys` record holds.
pub const MAX_KEYS: usize = 64;

/// The codes a refused step-up act carries; `remote_too_low` is
/// `host_command::refusal::REMOTE_TOO_LOW`.
pub mod refusal {
    pub const APPROVAL_NOT_PINNED: &str = "approval_not_pinned";
    pub const APPROVAL_INVALID: &str = "approval_invalid";
    pub const CAP_REACHED: &str = "cap_reached";
}

/// A step-up act (D10), as its approval signs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Act {
    /// A plan approved: its steps' hashes, in order, exactly as `gruntas
    /// ok` writes them (`assistant::Plan::hashes`), and when it was
    /// approved, RFC 3339 in UTC: the 30 minutes its steps may start in
    /// run from it (D11), so no writer moves them later.
    Plan {
        steps: Vec<String>,
        approved_at: String,
    },
    /// A rule accepted, in its canonical form (`rule_bytes`).
    RuleAccept { rule: Rule },
    /// A rule deleted, in its canonical form: a kind of its own, so a
    /// deletion's approval never passes for the rule's acceptance.
    RuleDelete { rule: Rule },
    /// The lease renewed: its new lapse time, RFC 3339 in UTC.
    Lease { lapses: String },
    /// `resume`: the day it lifts the pause for, `YYYY-MM-DD`.
    Resume { day: String },
    /// A permission prompt allowed (D12): SHA-256 of the session, the tool
    /// name and the canonical input, lowercase hex.
    Permission { input_hash: String },
}

impl Act {
    fn tag(&self) -> u8 {
        match self {
            Act::Plan { .. } => 1,
            Act::RuleAccept { .. } => 2,
            Act::Lease { .. } => 3,
            Act::Resume { .. } => 4,
            Act::Permission { .. } => 5,
            Act::RuleDelete { .. } => 6,
        }
    }
}

pub(crate) fn framed(m: &mut Vec<u8>, b: &[u8]) {
    m.extend_from_slice(&(b.len() as u32).to_be_bytes());
    m.extend_from_slice(b);
}

/// 32 bytes from 64 lowercase hex characters, the one spelling taken.
pub(crate) fn hash32(what: &str, s: &str) -> Result<[u8; 32], String> {
    e2e::unhex(s)
        .filter(|b| e2e::hex(b) == s)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("{what} is not 64 lowercase hex characters"))
}

/// A rule's canonical form: every field, in its order, each
/// length-prefixed; the list key after a byte saying whether there is one,
/// the labels after their count.
fn rule_bytes(r: &Rule) -> Vec<u8> {
    let mut m = Vec::new();
    for f in [&r.id, &r.project, &r.kind] {
        framed(&mut m, f.as_bytes());
    }
    match &r.list {
        Some(l) => {
            m.push(1);
            framed(&mut m, l.as_bytes());
        }
        None => m.push(0),
    }
    m.extend_from_slice(&(r.labels.len() as u32).to_be_bytes());
    for l in &r.labels {
        framed(&mut m, l.as_bytes());
    }
    for f in [&r.answer, &r.statement, &r.accepted_at] {
        framed(&mut m, f.as_bytes());
    }
    m
}

/// What an approval key signs for `act` under `epoch`: `LABEL_APPROVAL_V1
/// ‖ kind (1) ‖ epoch (8) ‖ the act's bytes` — a plan's step count (4),
/// hashes (32 each) and approval time length-prefixed, a rule's canonical form, a lapse time or a day
/// length-prefixed, a permission's input hash (32). Refused for an act
/// that is not well formed, so a signer and a verifier never read one
/// differently.
pub fn message(act: &Act, epoch: u64) -> Result<Vec<u8>, String> {
    let mut m = LABEL_APPROVAL_V1.to_vec();
    m.push(act.tag());
    m.extend_from_slice(&epoch.to_be_bytes());
    match act {
        Act::Plan { steps, approved_at } => {
            if steps.is_empty() || steps.len() > MAX_STEPS {
                return Err(format!(
                    "a plan has 1 to {MAX_STEPS} steps, not {}",
                    steps.len()
                ));
            }
            m.extend_from_slice(&(steps.len() as u32).to_be_bytes());
            for s in steps {
                m.extend_from_slice(&hash32("a step's hash", s)?);
            }
            framed(
                &mut m,
                utc("a plan's approval time", approved_at)?.as_bytes(),
            );
        }
        Act::RuleAccept { rule } | Act::RuleDelete { rule } => {
            rule.check().map_err(|e| e.to_string())?;
            m.extend_from_slice(&rule_bytes(rule));
        }
        Act::Lease { lapses } => framed(&mut m, utc("a lapse time", lapses)?.as_bytes()),
        Act::Resume { day } => {
            let d: jiff::civil::Date = day
                .parse()
                .map_err(|_| format!("{day:?} is not a day (YYYY-MM-DD)"))?;
            if d.to_string() != *day {
                return Err(format!("{day:?} is not a day (YYYY-MM-DD)"));
            }
            framed(&mut m, day.as_bytes());
        }
        Act::Permission { input_hash } => {
            m.extend_from_slice(&hash32("a permission's input hash", input_hash)?)
        }
    }
    Ok(m)
}

/// `t`, an RFC 3339 time in its one UTC spelling (`jiff::Timestamp`'s).
fn utc<'t>(what: &str, t: &'t str) -> Result<&'t str, String> {
    let at: jiff::Timestamp = t
        .parse()
        .map_err(|_| format!("{what} {t:?} is not an RFC 3339 time"))?;
    if at.to_string() != t {
        return Err(format!(
            "{what} {t:?} is not a time in its one UTC spelling ({at})"
        ));
    }
    Ok(t)
}

/// An approval key's fingerprint: the first 16 bytes of SHA-256 over
/// `LABEL_APPROVAL_KEY_V1` and the key, lowercase hex. What a pin holds and
/// a person compares.
pub fn fingerprint(key: &[u8; 32]) -> String {
    e2e::hex(&e2e::labelled_hash(LABEL_APPROVAL_KEY_V1, key)[..16])
}

/// A fingerprint grouped in fours, to read off one screen against another.
pub fn grouped(fingerprint: &str) -> String {
    e2e::grouped(fingerprint)
}

/// A browser device's approval key, from the 32-byte seed its unlock of
/// its own derives. Wiped when dropped.
pub struct ApprovalKey(ed25519_dalek::SigningKey);

impl ApprovalKey {
    pub fn from_seed(seed: &[u8]) -> Result<ApprovalKey, String> {
        let seed = zeroize::Zeroizing::new(
            <[u8; 32]>::try_from(seed)
                .map_err(|_| "an approval key's seed is 32 bytes".to_string())?,
        );
        Ok(ApprovalKey(ed25519_dalek::SigningKey::from_bytes(&seed)))
    }

    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.public())
    }

    /// The key's signature over an add's message
    /// (`add_machine::AddMachine::approve`), refused for any message not
    /// under the add's label, so it is never a step-up act's.
    pub(crate) fn sign_add(&self, m: &[u8]) -> Result<[u8; 64], String> {
        use ed25519_dalek::Signer as _;
        if !m.starts_with(crate::add_machine::LABEL_ACT) {
            return Err("an add's approval signs an add's message".into());
        }
        Ok(self.0.sign(m).to_bytes())
    }

    /// `act` approved under `epoch`: the key and its signature over
    /// `message`.
    pub fn approve(&self, act: &Act, epoch: u64) -> Result<Approval, String> {
        use ed25519_dalek::Signer as _;
        let m = message(act, epoch)?;
        Ok(Approval {
            key: e2e::hex(&self.public()),
            signature: e2e::hex(&self.0.sign(&m).to_bytes()),
        })
    }
}

impl std::fmt::Debug for ApprovalKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ApprovalKey({})", self.fingerprint())
    }
}

/// An approval: the approval key, and its signature over the act's
/// `message`, each lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub key: String,
    pub signature: String,
}

/// An approval key a machine pinned on a terminal: its fingerprint, and
/// the device it belongs to, in hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    pub device: String,
    pub fingerprint: String,
}

impl Pin {
    /// The pins a config's `approvalPins` holds; none when it is absent or
    /// does not read, so a broken value never pins anything.
    pub fn read(value: Option<&serde_json::Value>) -> Vec<Pin> {
        value
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }
}

/// Why a step-up act was refused (D10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepUpRefusal {
    /// This machine's `remote` is below full.
    RemoteTooLow { machine: String, remote: Remote },
    /// The key is not pinned here for the device, or the device is no
    /// browser on the list.
    NotPinned { why: String },
    /// The signature does not verify over this act under the current
    /// epoch: another act, an old epoch, or not a signature at all.
    Invalid { why: String },
    /// The day's delegated starts are used up.
    CapReached,
}

impl StepUpRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            StepUpRefusal::RemoteTooLow { .. } => crate::host_command::refusal::REMOTE_TOO_LOW,
            StepUpRefusal::NotPinned { .. } => refusal::APPROVAL_NOT_PINNED,
            StepUpRefusal::Invalid { .. } => refusal::APPROVAL_INVALID,
            StepUpRefusal::CapReached => refusal::CAP_REACHED,
        }
    }
}

impl std::fmt::Display for StepUpRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StepUpRefusal::RemoteTooLow { machine, remote } => write!(
                f,
                "{machine} doesn't take this from a phone: its remote is {}. On {machine}, run gruntas remote full.",
                remote.name()
            ),
            StepUpRefusal::NotPinned { why } => write!(
                f,
                "the approval key is not pinned here: {why}. On this machine, run gruntas remote full to pin it."
            ),
            StepUpRefusal::Invalid { why } => write!(f, "the approval does not verify: {why}"),
            StepUpRefusal::CapReached => write!(
                f,
                "this machine took {DELEGATED_STARTS_PER_DAY} delegated starts approved from a phone today; the next waits for tomorrow or a terminal"
            ),
        }
    }
}

/// `approval` checked for `act` under `epoch`, from the device `from`: its
/// key pinned for that device in `pins`, and its signature verifying over
/// `message`, strictly. It does not read the device list: a host judges a
/// step-up act with `accept`, which also refuses a device no longer on it
/// and any `remote` below full.
///
/// An approval is good for its act under its epoch, again and again: what
/// may happen once (a permission's Allow, a plan's steps) is held to once by
/// its caller, as `basis::plan_step` claims a step.
pub fn verify(
    act: &Act,
    epoch: u64,
    from: &DeviceId,
    approval: &Approval,
    pins: &[Pin],
) -> Result<(), StepUpRefusal> {
    let invalid = |why: &str| StepUpRefusal::Invalid { why: why.into() };
    let key = hash32("the approval key", &approval.key).map_err(|e| invalid(&e))?;
    let fp = fingerprint(&key);
    if !pins
        .iter()
        .any(|p| p.device == from.to_string() && p.fingerprint == fp)
    {
        return Err(StepUpRefusal::NotPinned {
            why: format!(
                "no pin of key {} for device {}",
                grouped(&fp),
                from.grouped()
            ),
        });
    }
    let m = message(act, epoch).map_err(|e| invalid(&e))?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key)
        .map_err(|_| invalid("the key is no Ed25519 key"))?;
    let sig: [u8; 64] = e2e::unhex(&approval.signature)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| invalid("the signature is not 64 bytes of hex"))?;
    key.verify_strict(&m, &ed25519_dalek::Signature::from_bytes(&sig))
        .map_err(|_| invalid("it signs another act, or the same under another epoch"))
}

/// Whether `signature`, 64 bytes in lowercase hex, is `key`'s over `m`,
/// strictly.
pub(crate) fn signed(key: &[u8; 32], m: &[u8], signature: &str) -> bool {
    let Some(sig) = e2e::unhex(signature)
        .filter(|s| e2e::hex(s) == signature)
        .and_then(|s| <[u8; 64]>::try_from(s).ok())
    else {
        return false;
    };
    ed25519_dalek::VerifyingKey::from_bytes(key).is_ok_and(|k| {
        k.verify_strict(m, &ed25519_dalek::Signature::from_bytes(&sig))
            .is_ok()
    })
}

/// The target as it judges a step-up act.
pub struct Target<'a> {
    /// This machine's name, which a refusal names.
    pub machine: &'a str,
    pub remote: Remote,
    pub pins: &'a [Pin],
    /// The assistant record's current epoch.
    pub epoch: u64,
    /// The verified device list.
    pub chain: &'a Chain,
}

/// A step-up act from the browser device `from` (D10, R-TG-9): taken only
/// at `remote` full, from a browser on the list, with an approval under a
/// key pinned for it that verifies over this act and the current epoch.
pub fn accept(
    t: &Target<'_>,
    from: &DeviceId,
    act: &Act,
    approval: &Approval,
) -> Result<(), StepUpRefusal> {
    if t.remote < Remote::Full {
        return Err(StepUpRefusal::RemoteTooLow {
            machine: t.machine.into(),
            remote: t.remote,
        });
    }
    if !t
        .chain
        .devices()
        .iter()
        .any(|d| d.id() == *from && d.kind == Kind::Browser)
    {
        return Err(StepUpRefusal::NotPinned {
            why: format!(
                "device {} is no browser on your device list",
                from.grouped()
            ),
        });
    }
    verify(act, t.epoch, from, approval, t.pins)
}

/// A target's count of delegated starts from browser-approved plans, by
/// its own local day; kept by the target across restarts, by its daemon
/// alone (`sync::remote::claim_delegated_start`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegatedStarts {
    /// `YYYY-MM-DD`, the target's local day.
    pub day: String,
    pub count: u32,
}

impl DelegatedStarts {
    /// One more start on `day`: refused `cap_reached` past
    /// `DELEGATED_STARTS_PER_DAY`, counting afresh on a new day.
    pub fn claim(&mut self, day: &str) -> Result<u32, StepUpRefusal> {
        if self.day != day {
            *self = DelegatedStarts {
                day: day.into(),
                count: 0,
            };
        }
        if self.count >= DELEGATED_STARTS_PER_DAY {
            return Err(StepUpRefusal::CapReached);
        }
        self.count += 1;
        Ok(self.count)
    }
}

/// What a browser device signs to publish its approval key:
/// `LABEL_APPROVAL_KEY_V1 ‖ device (16) ‖ key (32) ‖ person`.
pub fn publication_message(person: &str, device: &DeviceId, key: &[u8; 32]) -> Vec<u8> {
    [LABEL_APPROVAL_KEY_V1, &device.0, key, person.as_bytes()].concat()
}

/// An approval key as its device published it, each field lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishedKey {
    pub device: String,
    pub key: String,
    /// The device's signature over `publication_message`.
    pub signature: String,
}

/// `key`'s public half, signed by the device `device` with its signing key.
pub fn publish(
    person: &str,
    device: &DeviceId,
    signing: &SigningKey,
    key: &ApprovalKey,
) -> Result<PublishedKey, String> {
    let public = key.public();
    let signature = signing
        .sign_approval_key(&publication_message(person, device, &public))
        .map_err(|e| e.0)?;
    Ok(PublishedKey {
        device: device.to_string(),
        key: e2e::hex(&public),
        signature: e2e::hex(&signature),
    })
}

/// An approval key a reader takes: its device on the list, a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub device: DeviceId,
    pub name: String,
    pub fingerprint: String,
}

/// The person's published approval keys: the `approvalKeys` record's body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalKeys {
    #[serde(default)]
    pub keys: Vec<PublishedKey>,
}

impl ApprovalKeys {
    /// The keys whose device is a browser on `chain` and whose device's
    /// signature verifies, in the record's order; every other is ignored.
    pub fn listed(&self, person: &str, chain: &Chain) -> Vec<Listed> {
        self.keys
            .iter()
            .filter_map(|p| {
                let device = DeviceId::parse(&p.device).filter(|d| d.to_string() == p.device)?;
                let d = chain
                    .devices()
                    .iter()
                    .find(|d| d.id() == device && d.kind == Kind::Browser)?;
                let key = hash32("", &p.key).ok()?;
                let signature = e2e::unhex(&p.signature)?;
                d.signing
                    .verify_approval_key(&signature, &publication_message(person, &device, &key))
                    .ok()?;
                Some(Listed {
                    device,
                    name: d.name.clone(),
                    fingerprint: fingerprint(&key),
                })
            })
            .collect()
    }

    /// The record with `published` as its device's one key, and without the
    /// keys of devices no longer on `chain`.
    pub fn with(&self, published: PublishedKey, chain: &Chain) -> ApprovalKeys {
        let mut keys: Vec<PublishedKey> = self
            .keys
            .iter()
            .filter(|k| {
                k.device != published.device
                    && chain
                        .devices()
                        .iter()
                        .any(|d| d.id().to_string() == k.device)
            })
            .cloned()
            .collect();
        keys.push(published);
        ApprovalKeys { keys }
    }
}

impl Body for ApprovalKeys {
    const KIND: RecordKind = RecordKind::ApprovalKeys;
    fn check(&self) -> Result<(), Refusal> {
        if self.keys.len() > MAX_KEYS {
            return Err(Refusal::Cap {
                what: format!("the approval keys ({})", self.keys.len()),
                most: MAX_KEYS,
            });
        }
        let hex = |s: &str, n: usize| {
            s.len() == n * 2 && e2e::unhex(s).is_some_and(|b| e2e::hex(&b) == s)
        };
        match self
            .keys
            .iter()
            .find(|k| !hex(&k.device, 16) || !hex(&k.key, 32) || !hex(&k.signature, 64))
        {
            Some(_) => Err(Refusal::Invalid(
                "an approval key's device, key or signature is not lowercase hex of its length"
                    .into(),
            )),
            None => Ok(()),
        }
    }
}
