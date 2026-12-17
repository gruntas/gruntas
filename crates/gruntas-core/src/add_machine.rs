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
//! **The order** (`Order`): the act, its approval and B's code, sealed by
//! the approving browser to the person's user key, bound to one machine as
//! a host command is. `Order::seal` refuses any recipient but a machine on
//! the list and any sender but a browser on it, and `Order::open` the
//! same, so the registry never reads the code or an approved act. The seal
//! is to the user key: any of the person's devices could open it, and the
//! sender it names is its word, which `accept` holds to the approver.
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
//! `accept` records the request as seen as it takes it, and its `Accepted`
//! is the only way to the order's code (`Order::into_code`): the caller
//! writes `Seen` durably before it answers B's hello, so a replayed order
//! never gives a registry posing as B another guess at the code.
//!
//! **Pinning** (`pin`). A machine signs a pin for a browser device's
//! approval key with its own device key, only with a witness: its own
//! pairing of that browser (`pairing::Paired`) — the first browser when it
//! pairs, a later one by the machine that adds it — or a person at its
//! terminal. A terminal pin of this machine's own (`approval::Pin`,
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
//! **Lock mode** (`LockMode`). A record a machine signs with its device
//! key, only from a person at a terminal (`AtTerminal`), that turns link
//! approvals and passkey restore off on every machine. Each machine keeps
//! the newest it has taken (`LockMode::newest`): a record it kept stands
//! until a later one verifies, even once its signer leaves the list, and
//! one dated beyond this machine's clock is refused. So a registry that
//! withholds or rolls the record back cannot turn it off on a machine that
//! has seen it; a machine that has never been handed it is not locked,
//! which a withholding registry can choose.

use crate::approval::{self, framed, hash32, Approval, ApprovalKey, ApprovalKeys, Listed};
use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, DevicePublic, Label, SigningKey, SigningPublic};
use crate::host_command;
use crate::pairing::{Paired, PairingCode};
use crate::remote::Remote;
use crate::user_key::UserKeys;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize as _, Zeroizing};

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
    /// `key_hash` of B's keys, 64 lowercase hex characters.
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
    /// The message and the expiry, or why the act is not well formed.
    fn checked(&self) -> Result<(Vec<u8>, jiff::Timestamp), String> {
        text("the person", &self.person, MAX_ID)?;
        if !host_command::slug_shaped(&self.request) {
            return Err("the request is 1 to 64 letters, digits, _ and -".into());
        }
        let key = hash32("the key hash", &self.key_hash)?;
        text("the name", &self.name, crate::pairing::MAX_NAME)?;
        text("the OS", &self.os, crate::pairing::MAX_OS)?;
        let expires = timestamp("the expiry", &self.expires)?;
        let mut m = LABEL_ACT.to_vec();
        m.push(self.kind.byte());
        framed(&mut m, self.person.as_bytes());
        framed(&mut m, self.request.as_bytes());
        m.extend_from_slice(&key);
        framed(&mut m, self.name.as_bytes());
        framed(&mut m, self.os.as_bytes());
        framed(&mut m, self.expires.as_bytes());
        Ok((m, expires))
    }

    /// What the approval key signs: `LABEL_ACT ‖ kind (1) ‖ person ‖
    /// request ‖ key hash (32) ‖ name ‖ OS ‖ expiry`, each string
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
        Ok(Approval { key: e2e::hex(&key.public()), signature: e2e::hex(&signature) })
    }
}

/// The machine on `chain` with this id, as its hex names it.
fn machine<'c>(chain: &'c Chain, hex: &str) -> Option<&'c crate::device_chain::Device> {
    let id = DeviceId::parse(hex).filter(|d| d.to_string() == hex)?;
    chain.devices().iter().find(|d| d.id() == id && d.kind == Kind::Device)
}

/// Whether the machine `hex` on `chain` signed `message` (`signature` in hex).
fn signed_by_machine(chain: &Chain, hex: &str, signature: &str, message: impl FnOnce(&DeviceId) -> Vec<u8>) -> bool {
    let Some(m) = machine(chain, hex) else { return false };
    let Some(sig) = e2e::unhex(signature).filter(|s| e2e::hex(s) == signature) else { return false };
    m.signing.verify_add_machine(&sig, &message(&m.id())).is_ok()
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

/// Why a machine may pin a browser's approval key.
pub enum PinWitness<'a> {
    /// It paired that browser itself, and the key came within that
    /// pairing (the first browser, or a later one it adds).
    Paired(&'a Paired),
    /// A person at its terminal pinned it.
    Terminal(AtTerminal),
}

/// Pins the approval key `listed` for its browser device, signed by
/// `machine` with its device key. With a pairing as its witness, only the
/// browser that pairing added by this machine, so a key read off the
/// record alone is never pinned unasked.
pub fn pin(person: &str, machine: &DeviceId, signing: &SigningKey, listed: &Listed, witness: PinWitness<'_>) -> Result<Pin, String> {
    if let PinWitness::Paired(p) = witness
        && (p.binding().a_device != *machine || p.device().kind != Kind::Browser || p.device().id() != listed.device)
    {
        return Err("a machine pins only a browser it paired itself".into());
    }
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
                let fp = e2e::unhex(&l.fingerprint).unwrap_or_default();
                self.terminal.iter().any(|p| p.device == device && p.fingerprint == l.fingerprint)
                    || self.signed.iter().any(|p| {
                        p.device == device && p.fingerprint == l.fingerprint && signed_by_machine(chain, &p.machine, &p.signature, |m| pin_message(person, m, &l.device, &fp))
                    })
            })
            .collect()
    }
}

// -------------------------------------------------------------- the rule

/// Requests this machine has taken, each with when it was taken, in
/// seconds, kept `SEEN_FOR`, so one approval adds once here. Written
/// durably before the order's pairing answers B.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    #[serde(default)]
    pub requests: Vec<(String, i64)>,
}

impl Seen {
    pub fn contains(&self, request: &str) -> bool {
        self.requests.iter().any(|(r, _)| r == request)
    }

    fn record(&mut self, request: &str, now: i64) {
        self.requests.retain(|(r, at)| r != request && now - at <= SEEN_FOR);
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
    /// Lock mode as this machine holds it (`LockMode::newest`).
    pub lock: Option<&'a LockMode>,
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
            Refusal::Locked => f.write_str("lock mode is on: add a machine with a code or over ssh"),
            Refusal::RemoteOff => f.write_str("this machine's remote is off, so another machine adds it"),
            Refusal::NotAMachine => f.write_str("the request is not for a machine"),
            Refusal::NotPinned => f.write_str("the approval is from no browser your machines trust"),
            Refusal::Invalid { why } => write!(f, "the approval does not verify: {why}"),
            Refusal::Expired => f.write_str("the approval has expired"),
            Refusal::Seen => f.write_str("this request was already taken"),
        }
    }
}

/// An add this machine took: the approving browser, which the toast
/// names. Only `accept` makes one.
#[derive(Debug)]
pub struct Accepted {
    pub approver: Listed,
    request: String,
}

/// `act`, approved by `approval` and sent by the browser `from`, judged by
/// D9's rule; on success its request is recorded in `seen`, which the
/// caller writes durably before it pairs.
pub fn accept(m: &Machine<'_>, seen: &mut Seen, from: &DeviceId, act: &AddMachine, approval: &Approval) -> Result<Accepted, Refusal> {
    if m.lock.is_some_and(|l| l.on) {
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
        return Err(Refusal::Invalid { why: "it is for another person".into() });
    }
    let key = hash32("the approval key", &approval.key).map_err(|why| Refusal::Invalid { why })?;
    let fp = approval::fingerprint(&key);
    let approver = m.pins.approvers(m.person, m.chain, m.keys).into_iter().find(|l| l.fingerprint == fp && l.device == *from).ok_or(Refusal::NotPinned)?;
    let sig = e2e::unhex(&approval.signature).filter(|s| e2e::hex(s) == approval.signature).and_then(|s| <[u8; 64]>::try_from(s).ok());
    let verified = sig.is_some_and(|sig| ed25519_dalek::VerifyingKey::from_bytes(&key).is_ok_and(|k| k.verify_strict(&message, &ed25519_dalek::Signature::from_bytes(&sig)).is_ok()));
    if !verified {
        return Err(Refusal::Invalid { why: "it signs another act, or nothing".into() });
    }
    let (now, expires) = (m.now.as_second(), expires.as_second());
    if now > expires + SKEW || expires > now + MAX_LIFETIME + SKEW {
        return Err(Refusal::Expired);
    }
    if seen.contains(&act.request) {
        return Err(Refusal::Seen);
    }
    seen.record(&act.request, now);
    Ok(Accepted { approver, request: act.request.clone() })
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

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire<'a> {
    act: std::borrow::Cow<'a, AddMachine>,
    approval: std::borrow::Cow<'a, Approval>,
    code: std::borrow::Cow<'a, str>,
}

impl Order {
    pub fn new(act: AddMachine, approval: Approval, code: PairingCode) -> Order {
        Order { act, approval, code }
    }

    /// The code, for `PairA::with_code`, once `accept` took this order's
    /// request: the order is used up.
    pub fn into_code(self, accepted: &Accepted) -> Result<PairingCode, String> {
        if accepted.request != self.act.request {
            return Err("the add taken is another request".into());
        }
        Ok(self.code)
    }

    /// Sealed by the browser device `me` to the person's devices, bound to
    /// `id` and the machine `to`: refused unless `me` is a browser and `to`
    /// a machine on `chain`. The order travels sealed, or not at all.
    pub fn seal(&self, id: &str, me: &DeviceId, to: &DeviceId, chain: &Chain, keys: &UserKeys) -> Result<Vec<u8>, String> {
        ends(chain, me, to)?;
        let code = std::str::from_utf8(self.code.as_bytes()).map_err(|_| "the code is not text")?;
        let wire = Wire { act: std::borrow::Cow::Borrowed(&self.act), approval: std::borrow::Cow::Borrowed(&self.approval), code: std::borrow::Cow::Borrowed(code) };
        let mut json = Zeroizing::new(Vec::with_capacity(4096));
        serde_json::to_writer(&mut *json, &wire).map_err(|e| e.to_string())?;
        e2e::seal_to_person(keys, chain.generation(), Label::AddMachineOrder, &host_command::binding(id, me, to), &json).map_err(|e| e.0)
    }

    /// An order sealed to the machine `me` under `id`, said to be from
    /// `from`, opened: refused unless `from` is a browser on `chain` and
    /// `me` a machine on it. The act is still to be judged (`accept`, with
    /// `from`).
    pub fn open(sealed: &[u8], id: &str, from: &DeviceId, me: &DeviceId, keys: &UserKeys, chain: &Chain) -> Result<Order, String> {
        ends(chain, from, me)?;
        let json = Zeroizing::new(host_command::open(sealed, host_command::MAX_SEALED, Label::AddMachineOrder, &host_command::binding(id, from, me), from, keys, chain, "add")?);
        let wire: Wire<'_> = serde_json::from_slice(&json).map_err(|_| "the add does not read".to_string())?;
        let mut typed = Zeroizing::new(wire.code.into_owned());
        let code = PairingCode::parse(&typed).ok_or("the add's code does not read");
        typed.zeroize();
        Ok(Order { act: wire.act.into_owned(), approval: wire.approval.into_owned(), code: code? })
    }
}

/// An order goes from a browser on `chain` to a machine on it.
fn ends(chain: &Chain, browser: &DeviceId, machine: &DeviceId) -> Result<(), String> {
    let devices = chain.devices();
    if !devices.iter().any(|d| d.id() == *browser && d.kind == Kind::Browser) {
        return Err("an add comes only from one of your browsers".into());
    }
    if !devices.iter().any(|d| d.id() == *machine && d.kind == Kind::Device) {
        return Err("an add goes only to one of your machines".into());
    }
    Ok(())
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
        self.machine == me.to_string() && self.act == e2e::hex(&hash) && signed_by_machine(chain, &self.machine, &self.signature, |m| claim_message(m, &hash))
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

fn seconds(l: &LockMode) -> Option<i64> {
    timestamp("", &l.at).ok().map(|t| t.as_second())
}

impl LockMode {
    /// Lock mode set `on` or off by `machine` at `now`, from a terminal:
    /// dated after `kept`, the lock this machine holds, so it supersedes it
    /// whatever the clocks say.
    pub fn set(person: &str, on: bool, now: jiff::Timestamp, kept: Option<&LockMode>, machine: &DeviceId, signing: &SigningKey, _person_at: AtTerminal) -> Result<LockMode, String> {
        let at = kept.and_then(seconds).map_or(now.as_second(), |k| now.as_second().max(k + 1));
        let at = jiff::Timestamp::from_second(at).map_err(|e| e.to_string())?.to_string();
        let signature = signing.sign_add_machine(&lock_message(person, on, machine, &at)).map_err(|e| e.0)?;
        Ok(LockMode { on, at, machine: machine.to_string(), signature: e2e::hex(&signature) })
    }

    /// Whether a machine on `chain` signed this for `person`.
    pub fn verifies(&self, person: &str, chain: &Chain) -> bool {
        seconds(self).is_some() && signed_by_machine(chain, &self.machine, &self.signature, |m| lock_message(person, self.on, m, &self.at))
    }

    /// The lock this machine holds next: what it `kept` — taken before, so
    /// it stands even once its signer leaves the list — or a record `read`
    /// that verifies now, is dated no later than `now` allows, and is later
    /// than the kept one (at the same time, `on` wins). A registry that
    /// withholds or rolls the record back turns nothing off.
    pub fn newest<'a>(person: &str, chain: &Chain, now: jiff::Timestamp, kept: Option<&'a LockMode>, read: &'a [LockMode]) -> Option<&'a LockMode> {
        let rank = |l: &LockMode| seconds(l).map(|s| (s, l.on));
        let mut best = kept.filter(|k| rank(k).is_some());
        for l in read.iter().filter(|l| l.verifies(person, chain) && seconds(l).is_some_and(|s| s <= now.as_second() + SKEW)) {
            if best.is_none_or(|b| rank(l) > rank(b)) {
                best = Some(l);
            }
        }
        best
    }
}
