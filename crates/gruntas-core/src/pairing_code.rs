//! The pairing code relayed to the person's other machines (the onboarding
//! spec, D6, R-ONB-14; docs/security/crypto.md → The relayed pairing code).
//!
//! The machine that opens a pairing for a new machine shows the code itself;
//! each of the person's other machines gets it as a record of its own:
//!
//! ```text
//! body    = 0x01 | signer id (16) | recipient id (16) | expires (u64 BE, unix seconds)
//!         | u8 len | pairing id | u8 len | name | u8 len | os | u8 len | code
//! body    = 0x02 | signer id (16) | recipient id (16) | expires (u64 BE, unix seconds)
//!         | u8 len | invite pairing id | u8 len | name | u8 len | email
//!         | u8 len | workspace | u8 len | code
//! signed  = "gruntas/pairing-code-signature/v1" | body
//! record  = 0x01 | suite | enc (32) | HPKE(body | Ed25519(signed) (64))
//!           info = "gruntas/pairing-code/v1" | recipient id, aad = 0x01 | suite
//! ```
//!
//! Sealed by HPKE to one machine-kind device's X25519 key, so only that
//! device reads it; HPKE alone is anonymous, so the body is signed by the
//! opening device's Ed25519 key, and a receiver shows it only when the
//! signer is a machine-kind device on its own verified chain. The registry
//! that relays it can neither read a code nor plant one. A receiver also
//! refuses it past its expiry, and remembers what it has shown (`open`
//! checks the record; the replay set is the caller's).
//!
//! Body 0x01 is a new machine's code (`Notice`); body 0x02 a teammate's,
//! the code of the invite pairing an admin's machine opened when they asked
//! to join a workspace (`TeammateNotice`; R-ONB-34). The type byte is under
//! the signature, so neither is ever shown as the other.
//!
//! Recipients come only from the verified chain (`recipients`): never a
//! browser, the recovery device or a removed device, never the opener, and
//! never a presence or machines listing, which will hold teammates' machines.

use crate::device_chain::{Chain, Kind, refused_in_name};
use crate::e2e::{
    self, BLOB_V1, DeviceId, DeviceKey, DevicePublic, Error,
    SUITE_HPKE_X25519_SHA256_CHACHA20POLY1305, SigningKey,
};
use crate::pairing::{MAX_NAME, MAX_OS};

/// The HPKE `info` label, followed by the recipient's device id.
pub const LABEL_PAIRING_CODE_V1: &[u8] = b"gruntas/pairing-code/v1";
/// The label the opening device's signature signs under.
pub const LABEL_PAIRING_CODE_SIGNATURE_V1: &[u8] = b"gruntas/pairing-code-signature/v1";

const BODY_V1: u8 = 1;
const BODY_TEAMMATE_V1: u8 = 2;
/// The longest email a teammate's record carries.
pub const MAX_EMAIL: usize = 254;
/// A pairing lives ten minutes; an expiry further off than this is refused
/// (five minutes' room for the receiver's clock to run behind).
pub const MAX_LIFETIME_SECS: u64 = 15 * 60;
const MAX_PAIRING_ID: usize = 64;
const MAX_CODE: usize = 16;
/// The largest record `seal` makes: what a relay needs to hold at most.
/// Each of its texts, five at most, is at most 255 bytes (`fits`).
pub const MAX_RECORD: usize = 2 + 32 + 1 + 16 + 16 + 8 + 5 * (1 + 255) + 64 + 16;

/// What a receiver shows: `<name> (<os>) wants to join — code <code>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub pairing: String,
    pub name: String,
    pub os: String,
    pub code: String,
    /// Unix seconds.
    pub expires_at: u64,
}

impl Notice {
    /// The line a notification shows.
    pub fn line(&self) -> String {
        format!(
            "{} ({}) wants to join · code {}",
            self.name, self.os, self.code
        )
    }
}

/// What a receiver shows for a teammate asking to join a workspace, as the
/// admin's machine that opened the pairing shows it:
/// `<name> (<email>) wants to join <workspace> — tell them: <code>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeammateNotice {
    pub pairing: String,
    pub name: String,
    pub email: String,
    pub workspace: String,
    pub code: String,
    /// Unix seconds.
    pub expires_at: u64,
}

impl TeammateNotice {
    /// The line a notification shows.
    pub fn line(&self) -> String {
        format!(
            "{} ({}) wants to join {}. Tell them: {}",
            self.name, self.email, self.workspace, self.code
        )
    }
}

/// A record opened: a new machine's code or a teammate's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relayed {
    Machine(Notice),
    Teammate(TeammateNotice),
}

impl Relayed {
    /// The pairing it is the code of.
    pub fn pairing(&self) -> &str {
        match self {
            Relayed::Machine(n) => &n.pairing,
            Relayed::Teammate(n) => &n.pairing,
        }
    }

    /// The line a notification shows.
    pub fn line(&self) -> String {
        match self {
            Relayed::Machine(n) => n.line(),
            Relayed::Teammate(n) => n.line(),
        }
    }
}

fn err(s: &str) -> Error {
    Error(s.to_string())
}

fn refused() -> Error {
    err(
        "the pairing code record does not open here, or was not signed by one of your machines: nothing is shown",
    )
}

/// Text the record carries: within its length, and none of the characters
/// a device list refuses in a name (they are shown on a person's screen).
/// A sender checks a new machine's name and OS with it before sealing.
pub fn fits(s: &str, max_chars: usize) -> bool {
    !s.is_empty()
        && s.len() <= usize::from(u8::MAX)
        && s.chars().count() <= max_chars
        && !s.chars().any(|c| c.is_control() || refused_in_name(c))
}

fn put(v: &mut Vec<u8>, s: &str) {
    v.push(u8::try_from(s.len()).expect("checked to fit"));
    v.extend_from_slice(s.as_bytes());
}

fn body(notice: &Notice, signer: DeviceId, recipient: DeviceId) -> Result<Vec<u8>, Error> {
    if !fits(&notice.pairing, MAX_PAIRING_ID)
        || !fits(&notice.name, MAX_NAME)
        || !fits(&notice.os, MAX_OS)
        || !fits(&notice.code, MAX_CODE)
    {
        return Err(err(
            "the pairing's id, name, OS or code is empty, too long, or has characters that cannot be shown",
        ));
    }
    Ok(body_of(
        BODY_V1,
        signer,
        recipient,
        notice.expires_at,
        &[&notice.pairing, &notice.name, &notice.os, &notice.code],
    ))
}

fn teammate_body(
    notice: &TeammateNotice,
    signer: DeviceId,
    recipient: DeviceId,
) -> Result<Vec<u8>, Error> {
    if !fits(&notice.pairing, MAX_PAIRING_ID)
        || !fits(&notice.name, MAX_NAME)
        || !fits(&notice.email, MAX_EMAIL)
        || !fits(&notice.workspace, MAX_NAME)
        || !fits(&notice.code, MAX_CODE)
    {
        return Err(err(
            "the pairing's id, the teammate's name or email, the workspace or the code is empty, too long, or has characters that cannot be shown",
        ));
    }
    Ok(body_of(
        BODY_TEAMMATE_V1,
        signer,
        recipient,
        notice.expires_at,
        &[
            &notice.pairing,
            &notice.name,
            &notice.email,
            &notice.workspace,
            &notice.code,
        ],
    ))
}

fn body_of(
    kind: u8,
    signer: DeviceId,
    recipient: DeviceId,
    expires_at: u64,
    texts: &[&String],
) -> Vec<u8> {
    let mut v = vec![kind];
    v.extend_from_slice(&signer.0);
    v.extend_from_slice(&recipient.0);
    v.extend_from_slice(&expires_at.to_be_bytes());
    for s in texts {
        put(&mut v, s);
    }
    v
}

fn signed_message(body: &[u8]) -> Vec<u8> {
    [LABEL_PAIRING_CODE_SIGNATURE_V1, body].concat()
}

fn info(recipient: DeviceId) -> Vec<u8> {
    [LABEL_PAIRING_CODE_V1, &recipient.0[..]].concat()
}

const HEAD: [u8; 2] = [BLOB_V1, SUITE_HPKE_X25519_SHA256_CHACHA20POLY1305];

/// The devices a code goes to: every machine-kind device on the verified
/// chain but the opener. Never a browser, the recovery device, or one
/// removed (which the chain no longer lists).
pub fn recipients(chain: &Chain, opener: DeviceId) -> Vec<DevicePublic> {
    chain
        .devices()
        .iter()
        .filter(|d| d.kind == Kind::Device && d.id() != opener)
        .map(|d| d.device)
        .collect()
}

/// The record for `to`, signed by the opening device `signer`.
pub fn seal(
    notice: &Notice,
    signer: (DeviceId, &SigningKey),
    to: &DevicePublic,
) -> Result<Vec<u8>, Error> {
    seal_body(&body(notice, signer.0, to.id())?, signer.1, to)
}

/// A teammate's record for `to`, signed by the admin's device `signer` that
/// opened the invite pairing.
pub fn seal_teammate(
    notice: &TeammateNotice,
    signer: (DeviceId, &SigningKey),
    to: &DevicePublic,
) -> Result<Vec<u8>, Error> {
    seal_body(&teammate_body(notice, signer.0, to.id())?, signer.1, to)
}

fn seal_body(body: &[u8], signer: &SigningKey, to: &DevicePublic) -> Result<Vec<u8>, Error> {
    let signature = signer.sign(&signed_message(body));
    let plain = zeroize::Zeroizing::new([body, &signature[..]].concat());
    let (enc, sealed) = e2e::hpke_seal(&plain, to, &info(to.id()), &HEAD)?;
    Ok([&HEAD[..], &enc, &sealed].concat())
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    if b.len() < n {
        return Err(refused());
    }
    let (head, rest) = b.split_at(n);
    *b = rest;
    Ok(head)
}

fn text(b: &mut &[u8], max_chars: usize) -> Result<String, Error> {
    let n = take(b, 1)?[0] as usize;
    let s = std::str::from_utf8(take(b, n)?)
        .map_err(|_| refused())?
        .to_string();
    if !fits(&s, max_chars) {
        return Err(refused());
    }
    Ok(s)
}

/// Opens a record `seal` made for this device, and checks it: sealed to
/// this device, signed by a machine-kind device on `chain` (this verified
/// chain, never one the registry served unverified), and not past its
/// expiry at `now` (unix seconds) nor further off than a pairing lives.
/// The replay set — records already shown — is the caller's.
/// A new machine's record only; `open_relayed` opens either kind.
pub fn open(record: &[u8], me: &DeviceKey, chain: &Chain, now: u64) -> Result<Notice, Error> {
    match open_relayed(record, me, chain, now)? {
        Relayed::Machine(n) => Ok(n),
        Relayed::Teammate(_) => Err(refused()),
    }
}

/// `open`, for a new machine's record or a teammate's, under the same
/// checks.
pub fn open_relayed(
    record: &[u8],
    me: &DeviceKey,
    chain: &Chain,
    now: u64,
) -> Result<Relayed, Error> {
    if record.len() < 2 + 32 || record[..2] != HEAD {
        return Err(refused());
    }
    let plain = e2e::hpke_open(me, &record[2..34], &record[34..], &info(me.id()), &HEAD)
        .ok_or_else(refused)?;
    if plain.len() < 64 {
        return Err(refused());
    }
    let (body, signature) = plain.split_at(plain.len() - 64);
    let mut b = body;
    let kind = take(&mut b, 1)?[0];
    if kind != BODY_V1 && kind != BODY_TEAMMATE_V1 {
        return Err(refused());
    }
    let signer = DeviceId(take(&mut b, 16)?.try_into().expect("16 bytes"));
    let recipient = DeviceId(take(&mut b, 16)?.try_into().expect("16 bytes"));
    let expires_at = u64::from_be_bytes(take(&mut b, 8)?.try_into().expect("8 bytes"));
    let notice = if kind == BODY_V1 {
        Relayed::Machine(Notice {
            pairing: text(&mut b, MAX_PAIRING_ID)?,
            name: text(&mut b, MAX_NAME)?,
            os: text(&mut b, MAX_OS)?,
            code: text(&mut b, MAX_CODE)?,
            expires_at,
        })
    } else {
        Relayed::Teammate(TeammateNotice {
            pairing: text(&mut b, MAX_PAIRING_ID)?,
            name: text(&mut b, MAX_NAME)?,
            email: text(&mut b, MAX_EMAIL)?,
            workspace: text(&mut b, MAX_NAME)?,
            code: text(&mut b, MAX_CODE)?,
            expires_at,
        })
    };
    if !b.is_empty() || recipient != me.id() || signer == me.id() {
        return Err(refused());
    }
    let device = chain
        .devices()
        .iter()
        .find(|d| d.id() == signer && d.kind == Kind::Device)
        .ok_or_else(refused)?;
    device
        .signing
        .verify(
            &signed_message(body),
            signature.try_into().expect("64 bytes"),
        )
        .map_err(|_| refused())?;
    if expires_at <= now {
        return Err(err("the pairing code has expired: nothing is shown"));
    }
    if expires_at > now + MAX_LIFETIME_SECS {
        return Err(refused());
    }
    Ok(notice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_too_long_in_bytes_is_refused_not_a_panic() {
        let k = SigningKey::generate();
        let to = DeviceKey::generate().public();
        let n = Notice {
            pairing: "pai_1".into(),
            name: "😀".repeat(MAX_NAME),
            os: "Linux".into(),
            code: "K7QF-9M3X".into(),
            expires_at: 1,
        };
        assert!(seal(&n, (DeviceId([1; 16]), &k), &to).is_err());
        let n = Notice {
            name: "desk".into(),
            pairing: "😀".repeat(MAX_PAIRING_ID),
            ..n
        };
        assert!(seal(&n, (DeviceId([1; 16]), &k), &to).is_err());
    }

    #[test]
    fn a_body_longer_than_its_fields_allow_is_refused_before_sealing() {
        let k = SigningKey::generate();
        let to = DeviceKey::generate().public();
        let n = Notice {
            pairing: "pai_1".into(),
            name: "x".repeat(MAX_NAME + 1),
            os: "Linux".into(),
            code: "K7QF-9M3X".into(),
            expires_at: 1,
        };
        assert!(seal(&n, (DeviceId([1; 16]), &k), &to).is_err());
        let n = Notice {
            name: "desk\u{202e}".into(),
            ..n
        };
        assert!(
            seal(&n, (DeviceId([1; 16]), &k), &to).is_err(),
            "a bidi override is never sealed for a screen"
        );
    }
}
