//! Way A's enrolment (D15, R-ONB-26; engineering/crypto.md → Enrolment over
//! a trusted channel): a machine the person already has (A) adds a new one
//! (B) over a channel that authenticates both ends — the person's own ssh —
//! with no code and nothing for the registry to vouch for.
//!
//! The messages are JSON lines, one object each with its type in `t`:
//!
//! 1. B → A `hello`: its version, OS, state, new X25519 and Ed25519 public
//!    keys, name and a nonce. A holds the name and OS to the chain's rules
//!    (refused characters, length) and suffixes a name that reads like a
//!    listed device's (`final_name`).
//! 2. A → B `accept`: A's device id, the user id, the final name, A's nonce,
//!    and a random challenge HPKE-sealed to B's X25519 key.
//! 3. B → A `proof`: B's Ed25519 signature over `proof_message`, which binds
//!    `LABEL`, both device ids, both of B's keys, the final name, the OS, the
//!    user id, both nonces and the opened challenge. Only a holder of both
//!    keys can make it: the challenge opens with the X25519 key, and the
//!    signature needs the Ed25519 one. B's device id is never sent; A derives
//!    it from the X25519 key, and the signature covers it.
//! 4. `confirm_code`, `payload` (`pairing_payload`'s, unchanged), `joined`
//!    and `event` carry the rest (the client's `enrol` runs them).
//! 5. Once joined, A → B `repositories` and B → A `ready` (A15) say what B
//!    can do; neither is part of the trust argument, and either may be lost.
//!
//! A signs nothing to B: the channel is the authentication, and B checks
//! the device list in the payload as a pairing does.
//!
//! The approval (`approval_message`) is what A signs to let the registry
//! hand B its own key: `APPROVE_LABEL`, the sign-in's confirm code, B's
//! device id, the workspace and an expiry. The registry checks it against
//! A's listed signing key.
//!
//! Pure: no IO, no clock (the expiry is the caller's). The field names and
//! byte layouts are the format (`tests/enrol.rs` holds them byte for byte).

use crate::device_chain::{Kind, confusable_names, refused_in_name};
use crate::e2e::{self, DeviceId, DeviceKey, DevicePublic, Error, SigningKey, SigningPublic};
use crate::pairing::{MAX_NAME, MAX_OS, MAX_USER_ID, NewDevice};
use crate::presence::FetchFrom;
use serde::{Deserialize, Serialize};

/// What B's proof signs under.
pub const LABEL: &[u8] = b"gruntas/enrol/v1";
/// What A's approval of B's sign-in signs under.
pub const APPROVE_LABEL: &[u8] = b"gruntas/approve/v1";
/// The HPKE info prefix of the sealed challenge.
pub const CHALLENGE_LABEL: &[u8] = b"gruntas/enrol/v1 challenge";
/// How long an approval holds, in seconds: the registry refuses a longer one.
pub const APPROVAL_LIFETIME: u64 = 10 * 60;
/// The format of the messages.
pub const VERSION: u8 = 1;

const NONCE: usize = 32;
const CHALLENGE: usize = 32;

/// One line of the enrolment, either way. Byte strings are lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Message {
    Hello {
        v: u8,
        version: String,
        os: String,
        state: String,
        x25519: String,
        ed25519: String,
        name: String,
        nonce: String,
    },
    Accept {
        a_device: String,
        user_id: String,
        name: String,
        nonce: String,
        challenge: String,
    },
    Proof {
        signature: String,
    },
    ConfirmCode {
        code: String,
    },
    Payload {
        payload: String,
    },
    Joined {
        seq: u64,
        name: String,
    },
    Event {
        text: String,
    },
    /// A → B, once B joined (A15): the repositories B checks it can fetch.
    Repositories(FetchFrom),
    /// B → A, after its setup's events (A15): whether B can take work.
    Ready(Ready),
}

/// Whether a machine that just joined can take work (A15), as its own
/// server sees it: what the join's second line says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ready {
    /// The harness of an account that is ready there, as shown: none while
    /// the machine can't take work.
    pub account: Option<String>,
    /// Why it can't: `no_account`, `usage_limit`, `not_running` (its server),
    /// `accept_off`, `on_battery`, `sync_off`, `config_invalid`, `older` (its
    /// server runs an earlier gruntas), `not_announced` (the person's other
    /// machines can't see it) or `checking` (the server can't say yet).
    /// Empty when it can.
    pub reason: String,
    /// Which command starts a server that is `not_running`: `install`,
    /// `start`, or `status` for one that should run and does not. A word A
    /// matches, never a command it prints.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    /// `gruntas` is on the `PATH` a command run there over ssh gets.
    pub on_path: bool,
    /// The normalised origins it can't fetch yet: said, and never a reason.
    pub cant_fetch: Vec<String>,
}

impl Message {
    /// The message as one line, newline included.
    pub fn line(&self) -> String {
        let mut s = serde_json::to_string(self).expect("a message serializes");
        s.push('\n');
        s
    }

    /// A line as a message: None for anything that is not one.
    pub fn parse(line: &str) -> Option<Message> {
        serde_json::from_str(line.trim_end_matches(['\n', '\r'])).ok()
    }
}

fn failed(why: &str) -> Error {
    Error(format!("enrolment refused: {why}"))
}

fn put(v: &mut Vec<u8>, b: &[u8]) {
    let n = u16::try_from(b.len()).expect("bounded before it is encoded");
    v.extend_from_slice(&n.to_be_bytes());
    v.extend_from_slice(b);
}

fn array<const N: usize>(hex: &str) -> Option<[u8; N]> {
    e2e::unhex(hex).and_then(|b| <[u8; N]>::try_from(b).ok())
}

/// A name or OS a terminal can print, bounded: refused, never cleaned.
fn printable(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(refused_in_name)
}

/// `LABEL ‖ A's id ‖ B's id ‖ B's X25519 ‖ B's Ed25519 ‖ name ‖ OS ‖ user id
/// ‖ B's nonce ‖ A's nonce ‖ challenge`; the strings each a big-endian u16
/// length and their bytes, so no two encode alike.
pub fn proof_message(
    a_device: DeviceId,
    b: &NewDevice,
    user_id: &str,
    b_nonce: &[u8; NONCE],
    a_nonce: &[u8; NONCE],
    challenge: &[u8; CHALLENGE],
) -> Vec<u8> {
    let mut v = Vec::with_capacity(
        LABEL.len() + 16 * 2 + 32 * 5 + 6 + b.name.len() + b.os.len() + user_id.len(),
    );
    v.extend_from_slice(LABEL);
    v.extend_from_slice(&a_device.0);
    v.extend_from_slice(&b.id().0);
    v.extend_from_slice(&b.device.0);
    v.extend_from_slice(&b.signing.0);
    put(&mut v, b.name.as_bytes());
    put(&mut v, b.os.as_bytes());
    put(&mut v, user_id.as_bytes());
    v.extend_from_slice(b_nonce);
    v.extend_from_slice(a_nonce);
    v.extend_from_slice(challenge);
    v
}

/// B's signature over `proof_message`.
pub fn proof_signature(
    signing: &SigningKey,
    a_device: DeviceId,
    b: &NewDevice,
    user_id: &str,
    b_nonce: &[u8; NONCE],
    a_nonce: &[u8; NONCE],
    challenge: &[u8; CHALLENGE],
) -> Result<[u8; 64], Error> {
    signing.sign_enrol(&proof_message(
        a_device, b, user_id, b_nonce, a_nonce, challenge,
    ))
}

/// `APPROVE_LABEL ‖ code ‖ B's id ‖ workspace ‖ expiry` (Unix seconds,
/// big-endian u64); the strings length-prefixed as in `proof_message`.
/// None when a string is longer than any the registry hands out.
pub fn approval_message(
    code: &str,
    b_device: DeviceId,
    workspace: &str,
    expires_at: u64,
) -> Option<Vec<u8>> {
    if code.len() > 64 || workspace.len() > 128 {
        return None;
    }
    let mut v = Vec::with_capacity(APPROVE_LABEL.len() + 16 + 8 + 4 + code.len() + workspace.len());
    v.extend_from_slice(APPROVE_LABEL);
    put(&mut v, code.as_bytes());
    v.extend_from_slice(&b_device.0);
    put(&mut v, workspace.as_bytes());
    v.extend_from_slice(&expires_at.to_be_bytes());
    Some(v)
}

/// A's signature approving B's sign-in.
pub fn sign_approval(
    key: &SigningKey,
    code: &str,
    b_device: DeviceId,
    workspace: &str,
    expires_at: u64,
) -> Result<[u8; 64], Error> {
    let m = approval_message(code, b_device, workspace, expires_at)
        .ok_or_else(|| failed("the code or workspace is too long"))?;
    key.sign_enrol(&m)
}

/// Whether `signature` is `signing`'s approval of exactly this sign-in: the
/// registry's check.
pub fn verify_approval(
    signing: &SigningPublic,
    signature: &[u8],
    code: &str,
    b_device: DeviceId,
    workspace: &str,
    expires_at: u64,
) -> bool {
    let (Some(m), Ok(sig)) = (
        approval_message(code, b_device, workspace, expires_at),
        <[u8; 64]>::try_from(signature),
    ) else {
        return false;
    };
    signing.verify(&m, &sig).is_ok()
}

fn challenge_info(a_device: DeviceId, b_device: DeviceId, a_nonce: &[u8; NONCE]) -> Vec<u8> {
    [CHALLENGE_LABEL, &a_device.0, &b_device.0, a_nonce].concat()
}

/// The challenge sealed to B: `enc (32) ‖ ciphertext + tag`, the version
/// byte its associated data.
pub fn seal_challenge(
    challenge: &[u8; CHALLENGE],
    to: &DevicePublic,
    a_device: DeviceId,
    a_nonce: &[u8; NONCE],
) -> Result<Vec<u8>, Error> {
    let (enc, sealed) = e2e::hpke_seal(
        challenge,
        to,
        &challenge_info(a_device, to.id(), a_nonce),
        &[VERSION],
    )?;
    Ok([&enc[..], &sealed].concat())
}

/// The challenge out of `sealed`, opened with B's key: None for any other.
pub fn open_challenge(
    sealed: &[u8],
    device: &DeviceKey,
    a_device: DeviceId,
    a_nonce: &[u8; NONCE],
) -> Option<[u8; CHALLENGE]> {
    if sealed.len() < 32 {
        return None;
    }
    let plain = e2e::hpke_open(
        device,
        &sealed[..32],
        &sealed[32..],
        &challenge_info(a_device, device.id(), a_nonce),
        &[VERSION],
    )?;
    <[u8; CHALLENGE]>::try_from(&plain[..]).ok()
}

/// The name B is listed under (Onboarding A's D4): its own, or, when it
/// reads like a name the signer knows for a device other than B (`listed`:
/// the list's names, and any the person gave their machines), the first of
/// `name-2`, `name-3`… that does not, or `name (2)`, `name (3)`… for a
/// browser (D22), the name cut on a character boundary so the suffix fits.
/// Every join path signs B on under it, in place of refusing the name. None
/// only when a hundred are taken.
pub fn final_name(
    kind: Kind,
    name: &str,
    b_device: DeviceId,
    listed: &[(DeviceId, String)],
) -> Option<String> {
    let taken = |n: &str| {
        listed
            .iter()
            .any(|(id, l)| *id != b_device && confusable_names(l, n))
    };
    if !taken(name) {
        return Some(name.to_owned());
    }
    (2..100)
        .map(|i| suffixed(kind, name, i))
        .find(|n| !taken(n))
}

/// Whether `listed` is a name `final_name` could give a device of `kind`
/// that proposed `proposed`: the name itself, or it with its kind's suffix.
/// What a new device holds its own entry to: the signer picks the suffix,
/// never another name.
pub fn final_of(kind: Kind, proposed: &str, listed: &str) -> bool {
    listed == proposed || (2..100).any(|i| suffixed(kind, proposed, i) == listed)
}

/// A machine's name is typed, so its suffix is too (`studio-2`); a browser's
/// is only read (`Chrome on macOS (2)`).
fn suffixed(kind: Kind, name: &str, i: u32) -> String {
    let suffix = if kind == Kind::Browser {
        format!(" ({i})")
    } else {
        format!("-{i}")
    };
    let mut end = name.len().min(MAX_NAME - suffix.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}{suffix}",
        name[..end].trim_end_matches(|c: char| c.is_whitespace() || c == '-')
    )
}

// ------------------------------------------------------------------ A

/// A, once it has answered the hello: waiting for B's proof.
pub struct AwaitProof {
    a_device: DeviceId,
    user_id: String,
    b: NewDevice,
    b_nonce: [u8; NONCE],
    a_nonce: [u8; NONCE],
    challenge: [u8; CHALLENGE],
}

/// A's answer to B's hello. `listed` is the verified chain's devices, by id
/// and name, for the confusable rule. Refused: a hello that is not one, of
/// another version, with weak keys, or a name or OS the chain would refuse.
pub fn accept(
    hello: &Message,
    a_device: DeviceId,
    user_id: &str,
    listed: &[(DeviceId, String)],
) -> Result<(AwaitProof, Message), Error> {
    let Message::Hello {
        v,
        os,
        x25519,
        ed25519,
        name,
        nonce,
        ..
    } = hello
    else {
        return Err(failed("the new machine did not say hello"));
    };
    if *v != VERSION {
        return Err(failed(
            "the new machine runs another setup version. Run the same gruntas release on both",
        ));
    }
    if user_id.is_empty() || user_id.len() > MAX_USER_ID {
        return Err(failed("the user id is not one gruntas binds"));
    }
    let device = array::<32>(x25519)
        .map(DevicePublic)
        .ok_or_else(|| failed("the new machine's X25519 key is not one"))?;
    let signing = array::<32>(ed25519)
        .map(SigningPublic)
        .filter(SigningPublic::is_strong)
        .ok_or_else(|| failed("the new machine's Ed25519 key is not one"))?;
    let b_nonce = array::<NONCE>(nonce).ok_or_else(|| failed("the hello's nonce is not one"))?;
    if !printable(name, MAX_NAME) || !printable(os, MAX_OS) {
        return Err(failed(
            "the new machine's name or OS has characters gruntas refuses, or is empty or too long",
        ));
    }
    let name = final_name(Kind::Device, name, device.id(), listed).ok_or_else(|| {
        failed("the new machine's name reads like a listed device's, and no suffix fits")
    })?;
    let (a_nonce, challenge) = (e2e::random::<NONCE>(), e2e::random::<CHALLENGE>());
    let sealed = seal_challenge(&challenge, &device, a_device, &a_nonce)?;
    let b = NewDevice {
        kind: Kind::Device,
        device,
        signing,
        name: name.clone(),
        os: os.clone(),
    };
    let reply = Message::Accept {
        a_device: a_device.to_string(),
        user_id: user_id.to_owned(),
        name,
        nonce: e2e::hex(&a_nonce),
        challenge: e2e::hex(&sealed),
    };
    Ok((
        AwaitProof {
            a_device,
            user_id: user_id.to_owned(),
            b,
            b_nonce,
            a_nonce,
            challenge,
        },
        reply,
    ))
}

impl AwaitProof {
    /// The new machine, as it will be listed, once its proof checks: the
    /// signature by its Ed25519 key over the challenge only its X25519 key
    /// opened. A tampered proof or a wrong challenge is refused.
    pub fn receive_proof(self, proof: &Message) -> Result<NewDevice, Error> {
        let Message::Proof { signature } = proof else {
            return Err(failed("the new machine sent no proof"));
        };
        let sig = array::<64>(signature).ok_or_else(|| failed("the proof is not a signature"))?;
        let m = proof_message(
            self.a_device,
            &self.b,
            &self.user_id,
            &self.b_nonce,
            &self.a_nonce,
            &self.challenge,
        );
        self.b.signing.verify(&m, &sig).map_err(|_| {
            failed("the new machine's proof does not check: it does not hold the keys it named")
        })?;
        Ok(self.b)
    }
}

// ------------------------------------------------------------------ B

/// B, once it has said hello.
pub struct Joiner {
    me: NewDevice,
    nonce: [u8; NONCE],
}

/// What B learned from A's accept, once its proof is out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub a_device: DeviceId,
    pub user_id: String,
    /// This machine as it will be listed: the name A settled on.
    pub me: NewDevice,
}

/// B's hello: `me` is this machine with its new keys, `version` the gruntas
/// release and `state` what B already holds (for A's idempotent re-run).
pub fn hello(me: NewDevice, version: &str, state: &str) -> (Joiner, Message) {
    let nonce = e2e::random::<NONCE>();
    let msg = Message::Hello {
        v: VERSION,
        version: version.to_owned(),
        os: me.os.clone(),
        state: state.to_owned(),
        x25519: e2e::hex(&me.device.0),
        ed25519: e2e::hex(&me.signing.0),
        name: me.name.clone(),
        nonce: e2e::hex(&nonce),
    };
    (Joiner { me, nonce }, msg)
}

impl Joiner {
    /// B's proof, over A's accept: the challenge opened with `device`, and
    /// the whole signed with `signing`, the keys `me` named.
    pub fn receive_accept(
        self,
        accept: &Message,
        device: &DeviceKey,
        signing: &SigningKey,
    ) -> Result<(Accepted, Message), Error> {
        let Message::Accept {
            a_device,
            user_id,
            name,
            nonce,
            challenge,
        } = accept
        else {
            return Err(failed("the other machine did not accept"));
        };
        if device.public() != self.me.device || signing.public() != self.me.signing {
            return Err(failed(
                "the keys are not the ones this machine said hello with",
            ));
        }
        let a_device = DeviceId::parse(a_device)
            .ok_or_else(|| failed("the other machine's device id is not one"))?;
        let a_nonce =
            array::<NONCE>(nonce).ok_or_else(|| failed("the accept's nonce is not one"))?;
        if user_id.is_empty() || user_id.len() > MAX_USER_ID || !printable(name, MAX_NAME) {
            return Err(failed("the accept names a user or a name gruntas refuses"));
        }
        let sealed = e2e::unhex(challenge).ok_or_else(|| failed("the challenge is not hex"))?;
        let opened = open_challenge(&sealed, device, a_device, &a_nonce)
            .ok_or_else(|| failed("the challenge does not open with this machine's key"))?;
        let me = NewDevice {
            name: name.clone(),
            ..self.me
        };
        let proof = Message::Proof {
            signature: e2e::hex(&proof_signature(
                signing,
                a_device,
                &me,
                user_id,
                &self.nonce,
                &a_nonce,
                &opened,
            )?),
        };
        Ok((
            Accepted {
                a_device,
                user_id: user_id.clone(),
                me,
            },
            proof,
        ))
    }
}
