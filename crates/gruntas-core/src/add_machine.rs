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
//! (`key_hash`; the link's `<key>` is a prefix of its hex), B's proposed
//! name and OS, and an expiry at most `MAX_LIFETIME` ahead. It signs under
//! `LABEL_ACT`, never a step-up act's label, so neither stands for the
//! other.
//!
//! **The order** (`Order`): the act, its approval and B's code, sealed to
//! the person's user key for one machine, from the browser device that
//! approved it. The act and the code travel only so (`Order::seal` refuses
//! any recipient but a machine on the list, and `Order::open` any sender
//! but a browser on it), so the registry never reads the code and never
//! holds an act it could hand a machine in the clear.
//!
//! **The rule** (`accept`, D9). Not the step-up acts' rule
//! (`approval::accept`, which wants `remote` full and a terminal pin on
//! this very machine): a machine takes an add when
//!
//! - its `remote` is not `off` (one that is refuses, and another machine
//!   takes the request);
//! - lock mode is off;
//! - the request is for a machine;
//! - the act names this person;
//! - the key is an approver's: published by a browser device on the
//!   verified list under that device's own signature
//!   (`approval::ApprovalKeys::listed`), and pinned by at least one of the
//!   person's machines (`Pins::approvers`);
//! - the signature verifies over this act;
//! - it has not expired, nor runs longer than `MAX_LIFETIME`, each with
//!   `SKEW` of clock allowance;
//! - its request is unseen here (`Seen`).
//!
//! **Pinning** (`Pin`). A machine signs a pin for a browser device's
//! approval key with its own device key. The first browser is pinned when
//! it pairs, by the machine that pairs it; a later browser by the machine
//! that adds it. A terminal pin of this machine's own (`approval::Pin`,
//! `approvalPins`) counts as this machine's pin. A pin from a device that
//! is not a machine on the list counts for nothing, so a registry can
//! withhold a pin but never plant one.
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
//! **Lock mode** (`LockMode`). A record a machine signs with its device
//! key, only from a person at a terminal (`AtTerminal`), that turns link
//! approvals and passkey restore off on every machine. Each machine keeps
//! the newest it has seen (`LockMode::newest`), so a registry that
//! withholds or rolls back the record cannot turn it off again.

use crate::approval::{self, Approval, ApprovalKey, ApprovalKeys, Listed};
use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, DevicePublic, Label, SigningKey, SigningPublic};
use crate::host_command;
use crate::remote::Remote;
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// What an approval key signs for an add: `LABEL_ACT ‖ the act's bytes`.
pub const LABEL_ACT: &[u8] = b"gruntas/add-machine/v1";
/// The hash of B's keys: `SHA-256(LABEL_KEYS ‖ X25519 key ‖ Ed25519 key)`.
pub const LABEL_KEYS: &[u8] = b"gruntas/add-machine-keys/v1";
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
/// The longest request id, person id or time an act carries.
pub const MAX_ID: usize = 64;

/// The codes a refused add carries.
pub mod refusal {
    pub const REMOTE_OFF: &str = "remote_off";
    pub const LOCKED: &str = "locked";
    pub const NOT_A_MACHINE: &str = "not_a_machine";
    pub const NOT_PINNED: &str = "approval_not_pinned";
    pub const INVALID: &str = "approval_invalid";
    pub const EXPIRED: &str = "expired";
    pub const SEEN: &str = "seen";
}

/// What the request asks to add. Only `Machine` is ever taken: a browser
/// pairs by a code from a machine, never by a link.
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
    /// `key_hash` of B's keys, 64 lowercase hex characters.
    pub key_hash: String,
    /// B's proposed name, before the adding machine's suffix (D4).
    pub name: String,
    pub os: String,
    /// When it lapses: RFC 3339 in UTC, in its one spelling.
    pub expires: String,
}

fn framed(m: &mut Vec<u8>, b: &[u8]) {
    m.extend_from_slice(&(b.len() as u32).to_be_bytes());
    m.extend_from_slice(b);
}

fn text(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.is_empty() || s.len() > max || s.chars().any(crate::device_chain::refused_in_name) {
        return Err(format!("{what} is 1 to {max} bytes of printable text"));
    }
    Ok(())
}

fn hash32(what: &str, s: &str) -> Result<[u8; 32], String> {
    e2e::unhex(s).filter(|b| e2e::hex(b) == s).and_then(|b| b.try_into().ok()).ok_or_else(|| format!("{what} is not 64 lowercase hex characters"))
}

fn timestamp(what: &str, t: &str) -> Result<jiff::Timestamp, String> {
    let at: jiff::Timestamp = t.parse().map_err(|_| format!("{what} {t:?} is not an RFC 3339 time"))?;
    if at.to_string() != t {
        return Err(format!("{what} {t:?} is not a time in its one UTC spelling ({at})"));
    }
    Ok(at)
}

/// The hash of B's keys an act names, lowercase hex.
pub fn key_hash(device: &DevicePublic, signing: &SigningPublic) -> String {
    e2e::hex(&e2e::labelled_hash(LABEL_KEYS, &[device.0, signing.0].concat()))
}

impl AddMachine {
    /// What the approval key signs: `LABEL_ACT ‖ kind (1) ‖ person ‖
    /// request ‖ key hash (32) ‖ name ‖ OS ‖ expiry`, each string
    /// length-prefixed (4). Refused for an act that is not well formed, so
    /// a signer and a verifier never read one two ways.
    pub fn message(&self) -> Result<Vec<u8>, String> {
        text("the person", &self.person, MAX_ID)?;
        if !host_command::slug_shaped(&self.request) {
            return Err("the request is 1 to 64 letters, digits, _ and -".into());
        }
        let key = hash32("the key hash", &self.key_hash)?;
        text("the name", &self.name, crate::pairing::MAX_NAME)?;
        text("the OS", &self.os, crate::pairing::MAX_OS)?;
        timestamp("the expiry", &self.expires)?;
        let mut m = LABEL_ACT.to_vec();
        m.push(self.kind.byte());
        framed(&mut m, self.person.as_bytes());
        framed(&mut m, self.request.as_bytes());
        m.extend_from_slice(&key);
        framed(&mut m, self.name.as_bytes());
        framed(&mut m, self.os.as_bytes());
        framed(&mut m, self.expires.as_bytes());
        Ok(m)
    }

    /// SHA-256 of `message`, which a claim names.
    pub fn hash(&self) -> Result<[u8; 32], String> {
        Ok(e2e::labelled_hash(&[], &self.message()?))
    }

    /// The act approved by `key`: the key and its signature over `message`.
    pub fn approve(&self, key: &ApprovalKey) -> Result<Approval, String> {
        let m = self.message()?;
        Ok(Approval { key: e2e::hex(&key.public()), signature: e2e::hex(&key.sign(&m)) })
    }
}

/// Strictly, as every other signature here.
fn verify(key: &[u8; 32], signature: &str, message: &[u8]) -> bool {
    let Some(sig) = e2e::unhex(signature).filter(|s| e2e::hex(s) == signature).and_then(|s| <[u8; 64]>::try_from(s).ok()) else { return false };
    ed25519_dalek::VerifyingKey::from_bytes(key).is_ok_and(|k| k.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&sig)).is_ok())
}

/// The machine on `chain` with this id, as its hex names it.
fn machine<'c>(chain: &'c Chain, hex: &str) -> Option<&'c crate::device_chain::Device> {
    let id = DeviceId::parse(hex).filter(|d| d.to_string() == hex)?;
    chain.devices().iter().find(|d| d.id() == id && d.kind == Kind::Device)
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
    [LABEL_PIN, &machine.0, &device.0, fingerprint, person.as_bytes()].concat()
}

/// Pins the approval key `listed` for its browser device, signed by
/// `machine` with its device key: done by the machine that pairs the
/// person's first browser, and by the machine that adds any later one.
pub fn pin(person: &str, machine: &DeviceId, signing: &SigningKey, listed: &Listed) -> Result<Pin, String> {
    let fp = e2e::unhex(&listed.fingerprint).filter(|f| f.len() == 16).ok_or("the fingerprint is not 16 bytes of hex")?;
    let signature = signing.sign_add_machine(&pin_message(person, machine, &listed.device, &fp)).map_err(|e| e.0)?;
    Ok(Pin { machine: machine.to_string(), device: listed.device.to_string(), fingerprint: listed.fingerprint.clone(), signature: e2e::hex(&signature) })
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
                self.terminal.iter().any(|p| p.device == device && p.fingerprint == l.fingerprint)
                    || self.signed.iter().any(|p| {
                        p.device == device
                            && p.fingerprint == l.fingerprint
                            && machine(chain, &p.machine).is_some_and(|m| {
                                let fp = e2e::unhex(&l.fingerprint).unwrap_or_default();
                                verify(&m.signing.0, &p.signature, &pin_message(person, &m.id(), &l.device, &fp))
                            })
                    })
            })
            .collect()
    }
}

// -------------------------------------------------------------- the rule

/// Requests this machine has acted on, kept until they could not pass
/// again, so one approval adds once here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// Each request and its act's expiry, in seconds.
    #[serde(default)]
    pub requests: Vec<(String, i64)>,
}

impl Seen {
    pub fn contains(&self, request: &str) -> bool {
        self.requests.iter().any(|(r, _)| r == request)
    }

    /// `act`'s request as seen, and those that expired before `now`
    /// (with the allowance) forgotten: they are refused as expired anyway.
    pub fn record(&mut self, act: &AddMachine, now: jiff::Timestamp) {
        let at = now.as_second();
        self.requests.retain(|(_, expires)| expires + SKEW >= at);
        if !self.contains(&act.request) {
            let expires = act.expires.parse::<jiff::Timestamp>().map_or(at + MAX_LIFETIME, |t| t.as_second());
            self.requests.push((act.request.clone(), expires));
        }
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
    /// The newest lock mode this machine has seen, checked.
    pub lock: Option<&'a LockMode>,
    pub seen: &'a Seen,
    pub now: jiff::Timestamp,
}

/// Why an add was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// This machine's `remote` is off: another machine takes it.
    RemoteOff,
    /// Lock mode is on: only a code or ssh adds a machine.
    Locked,
    /// The request is not for a machine.
    NotAMachine,
    /// The key is no approver's: not published by a browser on the list,
    /// or pinned by none of the person's machines.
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
            Refusal::RemoteOff => refusal::REMOTE_OFF,
            Refusal::Locked => refusal::LOCKED,
            Refusal::NotAMachine => refusal::NOT_A_MACHINE,
            Refusal::NotPinned => refusal::NOT_PINNED,
            Refusal::Invalid { .. } => refusal::INVALID,
            Refusal::Expired => refusal::EXPIRED,
            Refusal::Seen => refusal::SEEN,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::RemoteOff => f.write_str("this machine's remote is off, so another machine adds it"),
            Refusal::Locked => f.write_str("lock mode is on: add a machine with a code or over ssh"),
            Refusal::NotAMachine => f.write_str("the request is not for a machine"),
            Refusal::NotPinned => f.write_str("the approval is from no browser your machines trust"),
            Refusal::Invalid { why } => write!(f, "the approval does not verify: {why}"),
            Refusal::Expired => f.write_str("the approval has expired"),
            Refusal::Seen => f.write_str("this request was already taken"),
        }
    }
}

/// `act`, approved by `approval`, judged by D9's rule. On success, the
/// approving browser, which the toast names.
pub fn accept(m: &Machine<'_>, act: &AddMachine, approval: &Approval) -> Result<Listed, Refusal> {
    if m.remote == Remote::Off {
        return Err(Refusal::RemoteOff);
    }
    if m.lock.is_some_and(|l| l.on) {
        return Err(Refusal::Locked);
    }
    if act.kind != RequestKind::Machine {
        return Err(Refusal::NotAMachine);
    }
    let message = act.message().map_err(|why| Refusal::Invalid { why })?;
    if act.person != m.person {
        return Err(Refusal::Invalid { why: "it is for another person".into() });
    }
    let key = hash32("the approval key", &approval.key).map_err(|why| Refusal::Invalid { why })?;
    let fp = approval::fingerprint(&key);
    let approver = m.pins.approvers(m.person, m.chain, m.keys).into_iter().find(|l| l.fingerprint == fp).ok_or(Refusal::NotPinned)?;
    if !verify(&key, &approval.signature, &message) {
        return Err(Refusal::Invalid { why: "it signs another act, or nothing".into() });
    }
    let expires = timestamp("the expiry", &act.expires).map_err(|why| Refusal::Invalid { why })?.as_second();
    let now = m.now.as_second();
    if now > expires + SKEW || expires > now + MAX_LIFETIME + SKEW {
        return Err(Refusal::Expired);
    }
    if m.seen.contains(&act.request) {
        return Err(Refusal::Seen);
    }
    Ok(approver)
}

// ------------------------------------------------------------- the order

/// The act, its approval and B's code: what the approving browser seals
/// to each of the person's machines. Neither serialized nor cloned outside
/// this module: `seal` is the one way it leaves, and the code is wiped
/// when it is dropped.
pub struct Order {
    pub act: AddMachine,
    pub approval: Approval,
    code: crate::pairing::PairingCode,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    act: AddMachine,
    approval: Approval,
    code: String,
}

impl Order {
    pub fn new(act: AddMachine, approval: Approval, code: crate::pairing::PairingCode) -> Order {
        Order { act, approval, code }
    }

    /// The code, for `PairA::with_code`: the order is used up.
    pub fn into_code(self) -> crate::pairing::PairingCode {
        self.code
    }

    /// Sealed by the browser device `me` to the person's devices, bound to
    /// `id` and the machine `to`: refused unless `to` is a machine on
    /// `chain`. The order travels sealed, or not at all.
    pub fn seal(&self, id: &str, me: &DeviceId, to: &DeviceId, chain: &Chain, keys: &UserKeys) -> Result<Vec<u8>, String> {
        if !chain.devices().iter().any(|d| d.id() == *to && d.kind == Kind::Device) {
            return Err("an add is sealed only to one of your machines".into());
        }
        let code = std::str::from_utf8(self.code.as_bytes()).map_err(|_| "the code is not text")?;
        let wire = Wire { act: self.act.clone(), approval: self.approval.clone(), code: code.to_owned() };
        let json = Zeroizing::new(serde_json::to_vec(&wire).map_err(|e| e.to_string())?);
        let mut wire = wire;
        zeroize::Zeroize::zeroize(&mut wire.code);
        e2e::seal_to_person(keys, chain.generation(), Label::AddMachine, &host_command::binding(id, me, to), &json).map_err(|e| e.0)
    }

    /// An order sealed to the machine `me` under `id`, from `from`, opened:
    /// refused unless `from` is a browser on `chain` and `me` a machine on
    /// it. The act is still to be judged (`accept`).
    pub fn open(sealed: &[u8], id: &str, from: &DeviceId, me: &DeviceId, keys: &UserKeys, chain: &Chain) -> Result<Order, String> {
        let devices = chain.devices();
        if !devices.iter().any(|d| d.id() == *from && d.kind == Kind::Browser) {
            return Err("an add comes only from one of your browsers".into());
        }
        if !devices.iter().any(|d| d.id() == *me && d.kind == Kind::Device) {
            return Err("an add is opened only by one of your machines".into());
        }
        let json = Zeroizing::new(host_command::open(sealed, host_command::MAX_SEALED, Label::AddMachine, &host_command::binding(id, from, me), from, keys, chain, "add")?);
        let mut wire: Wire = serde_json::from_slice(&json).map_err(|_| "the add does not read".to_string())?;
        let code = crate::pairing::PairingCode::parse(&wire.code).ok_or("the add's code does not read");
        zeroize::Zeroize::zeroize(&mut wire.code);
        Ok(Order { act: wire.act, approval: wire.approval, code: code? })
    }
}

impl std::fmt::Debug for Order {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Order").field("act", &self.act).field("approval", &self.approval).finish_non_exhaustive()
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
    pub fn new(act: &AddMachine, machine: &DeviceId, signing: &SigningKey) -> Result<Claim, String> {
        let hash = act.hash()?;
        let signature = signing.sign_add_machine(&claim_message(machine, &hash)).map_err(|e| e.0)?;
        Ok(Claim { machine: machine.to_string(), act: e2e::hex(&hash), signature: e2e::hex(&signature) })
    }

    /// Whether `me` acts on `act` under this claim: it is `me`'s own, for
    /// this act, and signed by `me`'s key on `chain`. Any other claim,
    /// valid or not, means another machine acts, or none.
    pub fn is_mine(&self, act: &AddMachine, me: &DeviceId, chain: &Chain) -> bool {
        let Ok(hash) = act.hash() else { return false };
        self.machine == me.to_string()
            && self.act == e2e::hex(&hash)
            && machine(chain, &self.machine).is_some_and(|m| verify(&m.signing.0, &self.signature, &claim_message(me, &hash)))
    }
}

// -------------------------------------------------------------- lock mode

/// Proof that a person is at a terminal: stdin and stderr are terminals,
/// and this is not CI. Lock mode is set only with one.
#[derive(Debug, Clone, Copy)]
pub struct AtTerminal(());

impl AtTerminal {
    pub fn confirm(stdin_tty: bool, stderr_tty: bool, in_ci: bool) -> Option<AtTerminal> {
        (stdin_tty && stderr_tty && !in_ci).then_some(AtTerminal(()))
    }
}

/// Lock mode as a machine set it, signed by its device key: `on` turns link
/// approvals and passkey restore off on every machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LockMode {
    pub on: bool,
    /// When it was set: RFC 3339 in UTC, in its one spelling.
    pub at: String,
    pub machine: String,
    pub signature: String,
}

/// `LABEL_LOCK ‖ on (1) ‖ machine (16) ‖ at ‖ person`, `at` length-prefixed.
fn lock_message(person: &str, on: bool, machine: &DeviceId, at: &str) -> Vec<u8> {
    let mut m = LABEL_LOCK.to_vec();
    m.push(u8::from(on));
    m.extend_from_slice(&machine.0);
    framed(&mut m, at.as_bytes());
    m.extend_from_slice(person.as_bytes());
    m
}

impl LockMode {
    /// Lock mode set `on` or off by `machine`, at `at`, from a terminal.
    pub fn set(person: &str, on: bool, at: jiff::Timestamp, machine: &DeviceId, signing: &SigningKey, _person_at: AtTerminal) -> Result<LockMode, String> {
        let at = at.to_string();
        let signature = signing.sign_add_machine(&lock_message(person, on, machine, &at)).map_err(|e| e.0)?;
        Ok(LockMode { on, at, machine: machine.to_string(), signature: e2e::hex(&signature) })
    }

    /// Whether a machine on `chain` signed this for `person`.
    pub fn verifies(&self, person: &str, chain: &Chain) -> bool {
        timestamp("", &self.at).is_ok()
            && machine(chain, &self.machine).is_some_and(|m| verify(&m.signing.0, &self.signature, &lock_message(person, self.on, &m.id(), &self.at)))
    }

    /// The newest of what this machine kept and what it read that
    /// verifies: a later time wins, and at the same time `on` does, so a
    /// registry that withholds or rolls the record back turns nothing off.
    pub fn newest<'a>(person: &str, chain: &Chain, kept: Option<&'a LockMode>, read: &'a [LockMode]) -> Option<&'a LockMode> {
        kept.into_iter()
            .chain(read)
            .filter(|l| l.verifies(person, chain))
            .max_by_key(|l| (l.at.parse::<jiff::Timestamp>().map(|t| t.as_second()).unwrap_or(i64::MIN), l.on))
    }
}
