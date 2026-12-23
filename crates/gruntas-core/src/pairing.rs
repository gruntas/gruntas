//! Pairing a new device by a short code, against a registry that is
//! assumed hostile (engineering/devices.md in Canon, → Adding a device).
//!
//! The paired device, **A**, draws an eight-character code and shows it.
//! The new device, **B**, has the person type it. Under the code is SPAKE2
//! (magic-wormhole's construction on the Ed25519 group, asymmetric mode),
//! so the registry that carries the messages learns nothing it can test a
//! guess against offline. Playing man in the middle, it gets one online
//! guess against each side — one posing as B to A, one posing as A to B —
//! so 2 in 30⁸, about 2⁻³⁸, and a wrong guess ends that side's pairing.
//! That bound holds only if B never starts twice with one code (see
//! `PairB::start`). The SPAKE2 identities bind the protocol label, the
//! kind of peer, the person's user id and both devices' ids, so a
//! transcript cannot be moved to another person or another pair of
//! devices.
//!
//! **Two versions.** A machine pairs by v1, byte for byte as it always has.
//! A browser pairs by v2, which binds the new device's kind (`browser`) into
//! the SPAKE2 identities and the transcript, and carries it in B's hello:
//! every message's first byte is the version, and A follows B's hello. A
//! kind changed in transit — a registry turning a browser's hello into a
//! machine's, or the reverse — makes the two sides' keys differ, so the
//! pairing fails at B's confirmation, and the person is never asked about a
//! kind the code did not cover. v2 is for the kinds v1 cannot say; a v2
//! hello naming `device` is refused, so a machine has one encoding.
//!
//! SPAKE2 yields a key with no confirmation, so the flow adds it both ways
//! before anything is trusted:
//!
//! 1. B → A, `hello`: B's device id and its SPAKE2 message.
//! 2. A → B: A's SPAKE2 message.
//! 3. B → A, `confirm`: B's X25519 and Ed25519 keys, its name and OS, and
//!    a MAC over the whole transcript. A checks it, and that the device id
//!    in the hello is the one B's X25519 key hashes to, before the caller
//!    sees the name and OS it asks the person about.
//! 4. A → B, `reply`: sealed under the shared key, the caller's opaque
//!    payload (the signed chain, the user key wrapped to B, A's signing
//!    key) and A's own MAC. B opens it and checks A's MAC before it hands
//!    the payload out.
//! 5. B → A, `ack`: a MAC over the transcript and the reply. Only once A
//!    has checked it does the caller get the `Paired` that completes the
//!    pairing. The reply carried the user key, so A's caller posts the
//!    `add` entry and the wrap once the reply is out, acked or not: a
//!    machine that may hold the key is listed (canon, devices.md).
//!
//! Every state is consumed by the step that leaves it, and a failed step
//! returns nothing to go on with: there is no retry against the same code.
//! Failures read alike, "the pairing failed", and never say which check it
//! was, which is all an attacker should learn.
//!
//! **A browser's approval key.** A browser pairing (v2) may carry the
//! fingerprint of the browser's approval key (`approval::fingerprint`,
//! 16 bytes) after its OS in B's confirmation, and the transcript binds it
//! (`PairB::start_with_approval`). A sees it in `Paired::approval` only
//! once B's MAC and ack checked, and pins that key, and no other, for the
//! browser it paired (`add_machine::pin`, onboarding spec D9). A
//! confirmation without it encodes exactly as before; a registry that adds,
//! strips or changes it makes B's MAC fail at A.
//!
//! B carries it only when A says it reads one: A's SPAKE2 message to a
//! browser ends in one more byte, `READS_APPROVAL`. A machine on a CLI from
//! before it sends none, and the browser pairs with it as before, carrying
//! no key, so it still pairs (and approves nothing until a machine pins it).
//! The byte is not in the transcript: a registry that strips it only gets a
//! browser paired without a pinned key, which fails closed; one that adds it
//! for an older A gets a pairing that fails, which it could cause anyway.
//!
//! **What is not wiped.** The code, the derived keys, the payload and the
//! states' own secrets are zeroized on drop. What the `spake2` crate holds
//! is not: its `Password` copy of the code and its two scalars have no
//! `Zeroize`, and neither do the HKDF and HMAC states, so they are left in
//! freed memory. A memory disclosure during or just after a pairing could
//! show them; the code is single-use and dies with the pairing, so that is
//! accepted rather than worked around.
//!
//! **What the registry sees.** The hello and the confirmation go in the
//! clear: B's device id, public keys, name and OS, all of which the
//! registry records once the device is added anyway.

use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::Mac as _;
use sha2::{Digest as _, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::device_chain::Kind;
use crate::e2e::{DeviceId, DevicePublic, Error, SigningPublic, random};

// Historical labels, kept byte for byte (the gruntas crate's
// `historical_names` test pins them).

/// The protocol's label, the first thing in both SPAKE2 identities and the
/// transcript.
pub const LABEL: &[u8] = b"krowk/pair/v1";
/// The label of v2, which binds the new device's kind.
pub const LABEL_V2: &[u8] = b"krowk/pair/v2";
/// HKDF-SHA256's info for the key all three MACs are made under.
pub const CONFIRM_KEY: &[u8] = b"krowk/pair-confirm/v1";
/// HKDF-SHA256's info for the key the reply is sealed under: a key apart
/// from the MACs', so no MAC is ever made under a cipher's key.
pub const SEAL_KEY: &[u8] = b"krowk/pair-seal/v1";
/// Each MAC names what it is, so an ack can never stand in for a
/// confirmation, or A's reply MAC for either.
pub const MAC_B_CONFIRM: &[u8] = b"krowk/pair/v1 b-confirm";
pub const MAC_A_REPLY: &[u8] = b"krowk/pair/v1 a-reply";
pub const MAC_B_ACK: &[u8] = b"krowk/pair/v1 b-ack";
/// The reply's associated data starts with this.
pub const REPLY_AD: &[u8] = b"krowk/pair/v1 reply";

/// Every message's first byte, then its type. v1 pairs a machine, v2 a
/// browser (`version_of`).
const V1: u8 = 1;
const V2: u8 = 2;
const HELLO: u8 = 1;
const SPAKE_A: u8 = 2;
const CONFIRM: u8 = 3;
const REPLY: u8 = 4;
const ACK: u8 = 5;

/// A SPAKE2 message on the Ed25519 group: a side byte and a point.
const SPAKE_MSG: usize = 33;
const MAC: usize = 32;
/// An approval key's fingerprint, a browser's pairing may carry.
pub const APPROVAL: usize = 16;
/// The byte after A's SPAKE2 message to a browser: A reads an approval
/// key's fingerprint in the confirmation, so B may carry one.
const READS_APPROVAL: u8 = 1;
const NONCE: usize = 24;
const TAG: usize = 16;

/// A device name and an OS reach a terminal prompt, so both are bounded
/// and hold no control or direction-changing characters. The bounds are the
/// device list's (`device_chain`: a name of 1–64 bytes, an OS of at most
/// 32), since what B confirms here is what A's `add` entry names: a longer
/// one would pass the pairing and be refused by every verifier after it.
pub const MAX_NAME: usize = 64;
pub const MAX_OS: usize = 32;

/// The pairing version that binds a new device of this kind. A recovery
/// device is never paired.
fn version_of(kind: Kind) -> Result<u8, Error> {
    match kind {
        Kind::Device => Ok(V1),
        Kind::Browser => Ok(V2),
        Kind::Recovery => Err(failed()),
    }
}

fn label_of(version: u8) -> &'static [u8] {
    if version == V2 { LABEL_V2 } else { LABEL }
}

fn failed() -> Error {
    Error("adding the machine failed. Run gruntas machines add again for a new code".into())
}

// ---------------------------------------------------------------- the code

/// Crockford's base32 alphabet less `0` and `1`: 30 symbols, none of
/// `0 O 1 I L U`, so nothing on the screen reads as something else.
pub const ALPHABET: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Eight symbols: 30⁸, about 39 bits, enough for one online guess a side.
pub const CODE_LEN: usize = 8;

/// The code the paired device shows and the new device's person types.
/// Held in canonical form (upper case, no separators), which is also the
/// SPAKE2 password. Wiped when dropped; `Debug` never shows it.
///
/// Neither `Clone` nor `PartialEq`: B's `PairB::start` takes it by value,
/// so one code starts one pairing, and nothing compares a typed code with
/// a shown one (SPAKE2 is the only comparison).
///
/// ```compile_fail,E0599
/// let code = gruntas_core::pairing::PairingCode::generate();
/// let _again = code.clone();
/// ```
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PairingCode([u8; CODE_LEN]);

impl PairingCode {
    /// A new code from the operating system's random source. Rejection
    /// sampling, not `byte % 30`, so every symbol is equally likely.
    pub fn generate() -> PairingCode {
        let mut code = [0u8; CODE_LEN];
        let mut filled = 0;
        while filled < CODE_LEN {
            let mut pool: Zeroizing<[u8; 16]> = Zeroizing::new(random());
            for b in pool.iter_mut() {
                // 240 is the largest multiple of 30 a byte holds.
                if *b < 240 && filled < CODE_LEN {
                    code[filled] = ALPHABET[usize::from(*b % 30)];
                    filled += 1;
                }
                *b = 0;
            }
        }
        PairingCode(code)
    }

    /// A code as typed: case, spaces and dashes are ignored, as is
    /// whitespace around it (a pasted newline), and anything else — a symbol outside the alphabet, the wrong length — is refused.
    pub fn parse(typed: &str) -> Option<PairingCode> {
        let mut code = [0u8; CODE_LEN];
        let mut n = 0;
        for c in typed.trim().bytes() {
            if c == b' ' || c == b'-' {
                continue;
            }
            let c = c.to_ascii_uppercase();
            if n == CODE_LEN || !ALPHABET.contains(&c) {
                code.zeroize();
                return None;
            }
            code[n] = c;
            n += 1;
        }
        if n != CODE_LEN {
            code.zeroize();
            return None;
        }
        Some(PairingCode(code))
    }

    /// The canonical form, the SPAKE2 password.
    pub fn as_bytes(&self) -> &[u8; CODE_LEN] {
        &self.0
    }
}

/// Shown as `XXXX-XXXX`.
impl std::fmt::Display for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = std::str::from_utf8(&self.0).map_err(|_| std::fmt::Error)?;
        write!(f, "{}-{}", &s[..4], &s[4..])
    }
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PairingCode(…)")
    }
}

// --------------------------------------------------------- the identities

/// Who the two peers are to each other. Both sides must agree, since it is
/// in the SPAKE2 identities: a transcript for one kind fails as another.
///
/// The kind byte comes right after the label, before any other field, so
/// each kind defines its own fields under `krowk/pair/v1` without two
/// kinds ever encoding alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerKind {
    /// Another device of the same person (`gruntas machines add`): kind 1.
    SamePersonDevice,
    /// A person joining a workspace's people list by an admin's code
    /// (`gruntas workspace join`, the clusters spec D6, R-CLU-2): kind 2.
    /// `Binding::user_id` is the inviting admin's, and `Member` names the
    /// workspace, the invitee and their device list's root. A machine only:
    /// it pairs by v1.
    WorkspaceMember,
}

impl PeerKind {
    fn byte(self) -> u8 {
        match self {
            PeerKind::SamePersonDevice => 1,
            PeerKind::WorkspaceMember => 2,
        }
    }
}

/// What a workspace member pairing binds besides the two devices: the
/// workspace, the invitee's user id, and the root of the invitee's device
/// list (`Chain::root`), which B's hello carries and the identities bind, so
/// a registry that serves the admin another device list holding B's keys
/// makes the keys differ. Both identities are
/// `LABEL ‖ 2 ‖ len ‖ workspace ‖ len ‖ inviter ‖ len ‖ invitee ‖ root ‖ device id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub workspace: String,
    pub invitee: String,
    pub root: [u8; 32],
}

/// A user id is a UUID; anything longer is refused, never truncated.
pub const MAX_USER_ID: usize = 64;

/// What both sides bind: the peer kind, the person's user id, and the ids
/// of the paired device (A) and the new one (B). A knows all but B's id
/// when it shows the code, and learns that from B's hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub kind: PeerKind,
    pub user_id: String,
    pub a_device: DeviceId,
    pub b_device: DeviceId,
    /// What the new device is: `Device` pairs by v1, `Browser` by v2, which
    /// binds it. Never `Recovery`.
    pub b_kind: Kind,
}

impl Binding {
    /// `LABEL ‖ kind ‖ len ‖ user id ‖ device id`, one per side; v2 is
    /// `LABEL_V2 ‖ kind ‖ new device's kind ‖ len ‖ user id ‖ device id`.
    /// The user id is length-prefixed so no two bindings encode alike.
    fn identity(&self, member: Option<&Member>, device: &DeviceId) -> Result<Vec<u8>, Error> {
        let version = version_of(self.b_kind)?;
        let mut v = Vec::with_capacity(LABEL_V2.len() + 4 + self.user_id.len() + 16);
        v.extend_from_slice(label_of(version));
        v.push(self.kind.byte());
        if version == V2 {
            v.push(self.b_kind as u8);
        }
        if self.user_id.is_empty() {
            return Err(failed());
        }
        match (self.kind, member) {
            (PeerKind::SamePersonDevice, None) => put_str(&mut v, &self.user_id, MAX_USER_ID)?,
            (PeerKind::WorkspaceMember, Some(m))
                if version == V1 && !m.workspace.is_empty() && !m.invitee.is_empty() =>
            {
                put_str(&mut v, &m.workspace, MAX_USER_ID)?;
                put_str(&mut v, &self.user_id, MAX_USER_ID)?;
                put_str(&mut v, &m.invitee, MAX_USER_ID)?;
                v.extend_from_slice(&m.root);
            }
            _ => return Err(failed()),
        }
        v.extend_from_slice(&device.0);
        Ok(v)
    }

    fn identities(&self, member: Option<&Member>) -> Result<(Identity, Identity, Vec<u8>), Error> {
        let a = self.identity(member, &self.a_device)?;
        let b = self.identity(member, &self.b_device)?;
        let mut both = Vec::with_capacity(a.len() + b.len() + 4);
        put_bytes(&mut both, &a)?;
        put_bytes(&mut both, &b)?;
        Ok((Identity::new(&a), Identity::new(&b), both))
    }
}

/// The new device as it describes itself, and as A, once B's MAC checks,
/// shows it to the person and keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDevice {
    /// What it is: the kind its pairing bound (`Binding::b_kind`).
    pub kind: Kind,
    pub device: DevicePublic,
    pub signing: SigningPublic,
    pub name: String,
    pub os: String,
}

impl NewDevice {
    pub fn id(&self) -> DeviceId {
        self.device.id()
    }
}

/// A name or an OS a terminal can print as it stands: not empty, bounded,
/// and none of the code points `device_chain::REFUSED_IN_NAMES` lists —
/// the control characters and Unicode's format and separator characters
/// (the direction marks and overrides, zero widths, the soft hyphen,
/// tags), which could make the prompt read as something it isn't. A
/// literal list, the chain's own, so the name pairing shows is one the
/// chain takes. Refused, not cleaned. Confusable letters (a Cyrillic `а`)
/// still pass: only the code's holder reaches the prompt.
fn printable(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(crate::device_chain::refused_in_name)
}

// ------------------------------------------------------------- the wire

fn put_bytes(v: &mut Vec<u8>, b: &[u8]) -> Result<(), Error> {
    let n = u16::try_from(b.len()).map_err(|_| failed())?;
    v.extend_from_slice(&n.to_be_bytes());
    v.extend_from_slice(b);
    Ok(())
}

fn put_str(v: &mut Vec<u8>, s: &str, max: usize) -> Result<(), Error> {
    if s.len() > max.min(usize::from(u16::MAX)) {
        return Err(failed());
    }
    put_bytes(v, s.as_bytes())
}

/// Reads a message front to back and refuses anything left over.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn header(b: &'a [u8], version: u8, kind: u8) -> Result<Reader<'a>, Error> {
        match b {
            [v, k, rest @ ..] if *v == version && *k == kind => Ok(Reader(rest)),
            _ => Err(failed()),
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if self.0.len() < n {
            return Err(failed());
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }

    fn string(&mut self, max: usize) -> Result<String, Error> {
        let n = u16::from_be_bytes(self.array()?);
        let s = std::str::from_utf8(self.take(usize::from(n))?).map_err(|_| failed())?;
        if !printable(s, max) {
            return Err(failed());
        }
        Ok(s.to_owned())
    }

    fn rest(self) -> &'a [u8] {
        self.0
    }

    fn end(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(failed())
        }
    }
}

// -------------------------------------------------------- the key schedule

/// The two keys derived from SPAKE2's shared key, and the hash of the
/// transcript every MAC and the reply are bound to. Wiped when dropped.
#[derive(Zeroize, ZeroizeOnDrop)]
struct Keys {
    /// The pairing's version, the first byte of its messages.
    version: u8,
    confirm: [u8; 32],
    seal: [u8; 32],
    transcript: [u8; 32],
}

impl Keys {
    fn derive(version: u8, shared: &[u8], transcript: [u8; 32]) -> Keys {
        let hk = hkdf::Hkdf::<Sha256>::new(None, shared);
        let mut confirm = [0u8; 32];
        let mut seal = [0u8; 32];
        hk.expand(CONFIRM_KEY, &mut confirm)
            .expect("32 bytes is a valid HKDF-SHA256 length");
        hk.expand(SEAL_KEY, &mut seal)
            .expect("32 bytes is a valid HKDF-SHA256 length");
        Keys {
            version,
            confirm,
            seal,
            transcript,
        }
    }

    fn mac(&self, what: &[u8], extra: &[u8]) -> [u8; MAC] {
        let mut m =
            hmac::Hmac::<Sha256>::new_from_slice(&self.confirm).expect("HMAC takes any key length");
        m.update(what);
        m.update(&self.transcript);
        m.update(extra);
        m.finalize().into_bytes().into()
    }

    /// In constant time, through `hmac`'s own comparison.
    fn verify(&self, what: &[u8], extra: &[u8], tag: &[u8]) -> Result<(), Error> {
        let mut m =
            hmac::Hmac::<Sha256>::new_from_slice(&self.confirm).expect("HMAC takes any key length");
        m.update(what);
        m.update(&self.transcript);
        m.update(extra);
        m.verify_slice(tag).map_err(|_| failed())
    }

    fn reply_ad(&self) -> Vec<u8> {
        [REPLY_AD, &[self.version, REPLY], &self.transcript[..]].concat()
    }
}

/// SHA-256 over everything both sides said and bound: the identities, both
/// SPAKE2 messages, and B's keys, name and OS; v2 adds B's kind.
/// A browser's approval key, when it carries one, adds `1 ‖ fingerprint`
/// after its kind; without one, v2's bytes are unchanged.
fn transcript(
    identities: &[u8],
    msg_a: &[u8],
    msg_b: &[u8],
    me: &NewDevice,
    approval: Option<&[u8; APPROVAL]>,
) -> Result<[u8; 32], Error> {
    let version = version_of(me.kind)?;
    let mut v = Vec::new();
    v.extend_from_slice(label_of(version));
    v.extend_from_slice(identities);
    v.extend_from_slice(msg_a);
    v.extend_from_slice(msg_b);
    v.extend_from_slice(&me.device.0);
    v.extend_from_slice(&me.signing.0);
    put_str(&mut v, &me.name, MAX_NAME)?;
    put_str(&mut v, &me.os, MAX_OS)?;
    if version == V2 {
        v.push(me.kind as u8);
        if let Some(fp) = approval {
            v.push(1);
            v.extend_from_slice(fp);
        }
    } else if approval.is_some() {
        return Err(failed());
    }
    Ok(Sha256::digest(&v).into())
}

/// The operating system's random source, as the RNG SPAKE2 draws its
/// scalar from (its own `getrandom` feature stays off: see Cargo.toml).
struct OsRng;

impl spake2::rand_core::TryRng for OsRng {
    type Error = core::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_le_bytes(random()))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from_le_bytes(random()))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        getrandom::fill(dst).expect("the operating system's random number generator failed");
        Ok(())
    }
}

impl spake2::rand_core::TryCryptoRng for OsRng {}

fn spake_key(state: Spake2<Ed25519Group>, theirs: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    check_point(theirs)?;
    state
        .finish(theirs)
        .map(Zeroizing::new)
        .map_err(|_| failed())
}

/// The peer's SPAKE2 point, after its side byte: on the curve, spelled the
/// one canonical way, and not one of the eight points of small order (or a
/// sum with one). Belt and braces: SPAKE2's blinding already keeps a
/// small-order point from revealing the code, but a peer sending one is
/// not following the protocol, and it is refused rather than reasoned
/// about (review n1 of #198).
fn check_point(msg: &[u8]) -> Result<(), Error> {
    use curve25519_dalek::edwards::CompressedEdwardsY;
    let bytes: [u8; 32] = msg
        .get(1..)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(failed)?;
    let point = CompressedEdwardsY(bytes).decompress().ok_or_else(failed)?;
    if point.compress().0 != bytes || !point.is_torsion_free() || point.is_small_order() {
        return Err(failed());
    }
    Ok(())
}

// ------------------------------------------------------- A, the paired device

/// The paired device, showing its code and waiting for the new device's
/// hello.
pub struct PairA {
    code: PairingCode,
    kind: PeerKind,
    user_id: String,
    a_device: DeviceId,
    /// A workspace invite's workspace and invitee; B's hello names the root.
    invite: Option<(String, String)>,
    /// An approved add's machine (`with_code`): B's MAC'd keys, name and
    /// OS must be these.
    expect: Option<Expected>,
    /// A first-ever machine's first browser (`first_browser`): only a
    /// browser's hello is answered.
    browser_only: bool,
}

/// The new machine an add's act approved (`add_machine::Taken`): the hash
/// of its keys as the link carries it (`add_link::key_hash`), its name and
/// its OS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub key_hash: String,
    pub name: String,
    pub os: String,
}

impl PairA {
    /// A new pairing, with a new code from the OS random source. Refused
    /// for a user id that is empty or longer than `MAX_USER_ID`.
    pub fn new(
        kind: PeerKind,
        user_id: impl Into<String>,
        a_device: DeviceId,
    ) -> Result<PairA, Error> {
        let user_id = user_id.into();
        if user_id.is_empty() || user_id.len() > MAX_USER_ID {
            return Err(Error(format!("a user id is 1 to {MAX_USER_ID} bytes")));
        }
        if kind != PeerKind::SamePersonDevice {
            return Err(Error(
                "a workspace invite is opened by PairA::invite".into(),
            ));
        }
        Ok(PairA {
            code: PairingCode::generate(),
            kind,
            user_id,
            a_device,
            invite: None,
            expect: None,
            browser_only: false,
        })
    }

    /// A pairing with the new machine's own code, which an approved add
    /// brought (D7 step 5): the same SPAKE2 pairing, of a machine only,
    /// that aborts at B's confirmation unless the keys, name and OS B's MAC
    /// covers are `expect`'s.
    pub fn with_code(
        user_id: impl Into<String>,
        a_device: DeviceId,
        code: PairingCode,
        expect: Expected,
    ) -> Result<PairA, Error> {
        let mut a = PairA::new(PeerKind::SamePersonDevice, user_id, a_device)?;
        a.code = code;
        a.expect = Some(expect);
        Ok(a)
    }

    /// A pairing with the code the new machine shows, typed on this one
    /// (`gruntas machines add <code>`, the onboarding-link spec, D13, D21):
    /// the same SPAKE2 pairing of a machine, run with B's code instead of
    /// one A drew.
    pub fn typed(
        user_id: impl Into<String>,
        a_device: DeviceId,
        code: PairingCode,
    ) -> Result<PairA, Error> {
        let mut a = PairA::new(PeerKind::SamePersonDevice, user_id, a_device)?;
        a.code = code;
        Ok(a)
    }

    /// A first-ever machine's pairing of the browser that signed it in
    /// (the onboarding-link spec, D12): the same SPAKE2 pairing, under the
    /// code the machine's own add link carried, which only that browser
    /// read from the fragment, so the code is the consent. Only a
    /// browser's hello is answered: a machine is never added by it.
    pub fn first_browser(
        user_id: impl Into<String>,
        a_device: DeviceId,
        code: PairingCode,
    ) -> Result<PairA, Error> {
        let mut a = PairA::new(PeerKind::SamePersonDevice, user_id, a_device)?;
        a.code = code;
        a.browser_only = true;
        Ok(a)
    }

    /// A workspace invite (kind 2): the admin `inviter`'s device `a_device`
    /// lets `invitee` onto `workspace`'s people list. Refused for an id
    /// that is empty or longer than `MAX_USER_ID`.
    pub fn invite(
        workspace: &str,
        inviter: &str,
        invitee: &str,
        a_device: DeviceId,
    ) -> Result<PairA, Error> {
        if [workspace, inviter, invitee]
            .iter()
            .any(|s| s.is_empty() || s.len() > MAX_USER_ID)
        {
            return Err(Error(format!(
                "a workspace or user id is 1 to {MAX_USER_ID} bytes"
            )));
        }
        Ok(PairA {
            code: PairingCode::generate(),
            kind: PeerKind::WorkspaceMember,
            user_id: inviter.into(),
            a_device,
            invite: Some((workspace.into(), invitee.into())),
            expect: None,
            browser_only: false,
        })
    }

    /// The code to show, `XXXX-XXXX` when displayed.
    pub fn code(&self) -> &PairingCode {
        &self.code
    }

    /// Takes B's hello, and answers with A's SPAKE2 message.
    pub fn receive_hello(self, hello: &[u8]) -> Result<(AwaitConfirm, Vec<u8>), Error> {
        // v1 is a machine's hello; v2 names the kind it binds, a browser.
        let (b_kind, mut r) = match hello {
            [V1, HELLO, rest @ ..] if !self.browser_only => (Kind::Device, Reader(rest)),
            [V2, HELLO, k, rest @ ..]
                if *k == Kind::Browser as u8 && self.invite.is_none() && self.expect.is_none() =>
            {
                (Kind::Browser, Reader(rest))
            }
            _ => return Err(failed()),
        };
        let b_device = DeviceId(r.array()?);
        // A workspace invite's hello carries the root B's identity binds.
        let member = match self.invite {
            Some((workspace, invitee)) => Some(Member {
                workspace,
                invitee,
                root: r.array()?,
            }),
            None => None,
        };
        let msg_b = r.array::<SPAKE_MSG>()?;
        r.end()?;
        let binding = Binding {
            kind: self.kind,
            user_id: self.user_id,
            a_device: self.a_device,
            b_device,
            b_kind,
        };
        let (id_a, id_b, identities) = binding.identities(member.as_ref())?;
        let (state, msg_a) = Spake2::<Ed25519Group>::start_a_with_rng(
            &Password::new(self.code.as_bytes()),
            &id_a,
            &id_b,
            OsRng,
        );
        let shared = spake_key(state, &msg_b)?;
        let mut out = [&[version_of(b_kind)?, SPAKE_A][..], &msg_a].concat();
        if b_kind == Kind::Browser {
            out.push(READS_APPROVAL);
        }
        Ok((
            AwaitConfirm {
                binding,
                member,
                identities,
                msg_a,
                msg_b: msg_b.to_vec(),
                shared,
                expect: self.expect,
            },
            out,
        ))
    }
}

/// A, waiting for B's confirmation.
pub struct AwaitConfirm {
    binding: Binding,
    member: Option<Member>,
    identities: Vec<u8>,
    msg_a: Vec<u8>,
    msg_b: Vec<u8>,
    shared: Zeroizing<Vec<u8>>,
    expect: Option<Expected>,
}

impl AwaitConfirm {
    /// Checks B's MAC over the transcript, and that its X25519 key is the
    /// device its hello named. A wrong code fails here, and ends the
    /// pairing.
    pub fn receive_confirm(self, confirm: &[u8]) -> Result<Confirmed, Error> {
        let mut r = Reader::header(confirm, version_of(self.binding.b_kind)?, CONFIRM)?;
        let device = DevicePublic(r.array()?);
        let signing = SigningPublic(r.array()?);
        let name = r.string(MAX_NAME)?;
        let os = r.string(MAX_OS)?;
        let approval = if self.binding.b_kind == Kind::Browser && r.0.len() == APPROVAL + MAC {
            Some(r.array::<APPROVAL>()?)
        } else {
            None
        };
        let tag = r.array::<MAC>()?;
        r.end()?;
        let new = NewDevice {
            kind: self.binding.b_kind,
            device,
            signing,
            name,
            os,
        };
        let keys = Keys::derive(
            version_of(new.kind)?,
            &self.shared,
            transcript(
                &self.identities,
                &self.msg_a,
                &self.msg_b,
                &new,
                approval.as_ref(),
            )?,
        );
        keys.verify(MAC_B_CONFIRM, &[], &tag)?;
        if new.id() != self.binding.b_device {
            return Err(failed());
        }
        if let Some(e) = &self.expect
            && (crate::add_link::key_hash(&new.device, &new.signing).as_str() != e.key_hash
                || new.name != e.name
                || new.os != e.os)
        {
            return Err(failed());
        }
        Ok(Confirmed {
            binding: self.binding,
            member: self.member,
            new,
            approval,
            keys,
        })
    }
}

/// A, with B confirmed: what the person is asked about is `device()`, and
/// only what B's MAC covered.
pub struct Confirmed {
    binding: Binding,
    member: Option<Member>,
    new: NewDevice,
    approval: Option<[u8; APPROVAL]>,
    keys: Keys,
}

impl Confirmed {
    pub fn device(&self) -> &NewDevice {
        &self.new
    }

    pub fn binding(&self) -> &Binding {
        &self.binding
    }

    /// A workspace invite's workspace, invitee and root, as B's MAC covered.
    pub fn member(&self) -> Option<&Member> {
        self.member.as_ref()
    }

    /// Whether this browser's pairing carried an approval key, as B's MAC
    /// covered it: the key A will pin once the pairing ends (D9), so the
    /// person's question can say the browser will approve new machines.
    pub fn carries_approval(&self) -> bool {
        self.approval.is_some()
    }

    /// The person said yes: seals `payload` (opaque here — the signed chain
    /// with the new `add` entry, the user key wrapped to B, A's signing key)
    /// with A's MAC, for B. Declining is dropping this.
    pub fn approve(self, payload: &[u8]) -> Result<(AwaitAck, Vec<u8>), Error> {
        let tag = self.keys.mac(MAC_A_REPLY, &Sha256::digest(payload));
        let plain = Zeroizing::new([payload, &tag[..]].concat());
        let nonce: [u8; NONCE] = random();
        let aead = XChaCha20Poly1305::new((&self.keys.seal).into());
        let sealed = aead
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &plain,
                    aad: &self.keys.reply_ad(),
                },
            )
            .map_err(|_| failed())?;
        let reply = [&[self.keys.version, REPLY][..], &nonce, &sealed].concat();
        let reply_hash: [u8; 32] = Sha256::digest(&reply).into();
        Ok((
            AwaitAck {
                binding: self.binding,
                member: self.member,
                new: self.new,
                approval: self.approval,
                keys: self.keys,
                reply_hash,
            },
            reply,
        ))
    }
}

/// A, waiting for B to acknowledge the reply.
pub struct AwaitAck {
    binding: Binding,
    member: Option<Member>,
    new: NewDevice,
    approval: Option<[u8; APPROVAL]>,
    keys: Keys,
    reply_hash: [u8; 32],
}

impl AwaitAck {
    /// Checks B's ack. The `Paired` this returns is the only proof that B
    /// confirmed the reply.
    pub fn receive_ack(self, ack: &[u8]) -> Result<Paired, Error> {
        let mut r = Reader::header(ack, self.keys.version, ACK)?;
        let tag = r.array::<MAC>()?;
        r.end()?;
        self.keys.verify(MAC_B_ACK, &self.reply_hash, &tag)?;
        Ok(Paired {
            binding: self.binding,
            member: self.member,
            device: self.new,
            approval: self.approval,
        })
    }
}

/// Both sides confirmed. Its fields are private, so it comes only from a
/// verified ack.
#[derive(Debug)]
pub struct Paired {
    binding: Binding,
    member: Option<Member>,
    device: NewDevice,
    approval: Option<[u8; APPROVAL]>,
}

impl Paired {
    pub fn binding(&self) -> &Binding {
        &self.binding
    }

    /// The device to add: the keys, name and OS B's MAC covered.
    pub fn device(&self) -> &NewDevice {
        &self.device
    }

    pub fn member(&self) -> Option<&Member> {
        self.member.as_ref()
    }

    /// A `Paired` as no exchange makes one today (a workspace invite of a
    /// browser carrying a key), for the witness rule's own test.
    #[cfg(test)]
    pub(crate) fn forged(
        binding: Binding,
        member: Option<Member>,
        device: NewDevice,
        approval: Option<[u8; APPROVAL]>,
    ) -> Paired {
        Paired {
            binding,
            member,
            device,
            approval,
        }
    }

    /// The fingerprint of the approval key a browser's pairing carried, in
    /// lowercase hex, as B's MAC covered it: the only key this pairing
    /// lets A pin (`add_machine::pin`). None for a machine, or a browser
    /// that carried none.
    pub fn approval(&self) -> Option<String> {
        self.approval.map(|fp| crate::e2e::hex(&fp))
    }
}

// ------------------------------------------------------ B, the new device

/// The new device, having sent its hello and waiting for A's SPAKE2
/// message.
pub struct PairB {
    binding: Binding,
    member: Option<Member>,
    me: NewDevice,
    approval: Option<[u8; APPROVAL]>,
    identities: Vec<u8>,
    msg_b: Vec<u8>,
    state: Spake2<Ed25519Group>,
}

impl PairB {
    /// Starts with the code the person typed and the binding: A's device id
    /// from the registry's routing, B's own from its key. A lying registry
    /// makes the keys differ, and the pairing fails at A.
    ///
    /// **The code is consumed.** Any failure on B's side — a step that
    /// fails, a timeout, a dropped connection, a transport error before or
    /// after the confirmation — throws the code away, and the person asks A
    /// for a new one. Never call `start` again with the same code, and never
    /// restart on the caller's own: every start gives a registry posing as
    /// A one more guess, since B's confirmation MAC lets it test one code
    /// offline. The caller must not keep the typed string to parse again.
    pub fn start(
        binding: Binding,
        code: PairingCode,
        me: NewDevice,
    ) -> Result<(PairB, Vec<u8>), Error> {
        PairB::begin(binding, None, code, me, None)
    }

    /// `start` for a browser that carries its approval key's fingerprint
    /// (`approval::fingerprint`, 16 bytes) in its confirmation, for the
    /// machine pairing it to pin (onboarding spec D9). Refused for any kind
    /// but a browser. The same rules: the code is consumed.
    pub fn start_with_approval(
        binding: Binding,
        code: PairingCode,
        me: NewDevice,
        approval: [u8; APPROVAL],
    ) -> Result<(PairB, Vec<u8>), Error> {
        if me.kind != Kind::Browser {
            return Err(Error(
                "only a browser's pairing carries an approval key".into(),
            ));
        }
        PairB::begin(binding, None, code, me, Some(approval))
    }

    /// `start` for a workspace invite (kind 2): `member` names the
    /// workspace, this person's user id and their device list's root, and
    /// `binding.user_id` the inviting admin. The same rules: the code is
    /// consumed, and never started again.
    pub fn join_workspace(
        binding: Binding,
        member: Member,
        code: PairingCode,
        me: NewDevice,
    ) -> Result<(PairB, Vec<u8>), Error> {
        PairB::begin(binding, Some(member), code, me, None)
    }

    fn begin(
        binding: Binding,
        member: Option<Member>,
        code: PairingCode,
        me: NewDevice,
        approval: Option<[u8; APPROVAL]>,
    ) -> Result<(PairB, Vec<u8>), Error> {
        if binding.b_device != me.id()
            || binding.b_kind != me.kind
            || !printable(&me.name, MAX_NAME)
            || !printable(&me.os, MAX_OS)
        {
            return Err(Error("the new device's name or OS cannot be sent: use printable text, 64 and 32 bytes at most".into()));
        }
        let (id_a, id_b, identities) = binding.identities(member.as_ref())?;
        let (state, msg_b) = Spake2::<Ed25519Group>::start_b_with_rng(
            &Password::new(code.as_bytes()),
            &id_a,
            &id_b,
            OsRng,
        );
        let hello = match (version_of(binding.b_kind)?, &member) {
            (V1, Some(m)) => [&[V1, HELLO][..], &binding.b_device.0, &m.root, &msg_b].concat(),
            (V1, None) => [&[V1, HELLO][..], &binding.b_device.0, &msg_b].concat(),
            (v, _) => [
                &[v, HELLO, binding.b_kind as u8][..],
                &binding.b_device.0,
                &msg_b,
            ]
            .concat(),
        };
        Ok((
            PairB {
                binding,
                member,
                me,
                approval,
                identities,
                msg_b,
                state,
            },
            hello,
        ))
    }

    /// Takes A's SPAKE2 message, and answers with B's confirmation.
    pub fn receive_spake(self, msg: &[u8]) -> Result<(AwaitReply, Vec<u8>), Error> {
        let version = version_of(self.binding.b_kind)?;
        let mut r = Reader::header(msg, version, SPAKE_A)?;
        let msg_a = r.array::<SPAKE_MSG>()?;
        // A browser's A that reads an approval key says so; one on an older
        // CLI doesn't, and gets a confirmation as it knows it, with no key.
        let reads = version == V2 && r.0 == [READS_APPROVAL];
        if reads {
            r.0 = &[];
        }
        r.end()?;
        let approval = if reads { self.approval } else { None };
        let shared = spake_key(self.state, &msg_a)?;
        let keys = Keys::derive(
            version,
            &shared,
            transcript(
                &self.identities,
                &msg_a,
                &self.msg_b,
                &self.me,
                approval.as_ref(),
            )?,
        );
        let mut out = vec![version, CONFIRM];
        out.extend_from_slice(&self.me.device.0);
        out.extend_from_slice(&self.me.signing.0);
        put_str(&mut out, &self.me.name, MAX_NAME)?;
        put_str(&mut out, &self.me.os, MAX_OS)?;
        if let Some(fp) = &approval {
            out.extend_from_slice(fp);
        }
        out.extend_from_slice(&keys.mac(MAC_B_CONFIRM, &[]));
        Ok((
            AwaitReply {
                binding: self.binding,
                member: self.member,
                keys,
                approval: approval.is_some(),
            },
            out,
        ))
    }
}

/// B, waiting for A's sealed reply.
pub struct AwaitReply {
    binding: Binding,
    member: Option<Member>,
    keys: Keys,
    approval: bool,
}

impl AwaitReply {
    /// Whether B's confirmation carried an approval key's fingerprint for A
    /// to pin: false when B had none, or A didn't say it reads one.
    pub fn carries_approval(&self) -> bool {
        self.approval
    }

    /// Opens A's reply and checks A's MAC. The payload is not yet to be
    /// kept: the caller checks the chain adds exactly B's keys, and only
    /// then acknowledges.
    pub fn receive_reply(self, reply: &[u8]) -> Result<Received, Error> {
        let mut r = Reader::header(reply, self.keys.version, REPLY)?;
        let nonce = r.array::<NONCE>()?;
        let sealed = r.rest();
        if sealed.len() < MAC + TAG {
            return Err(failed());
        }
        let aead = XChaCha20Poly1305::new((&self.keys.seal).into());
        let plain = Zeroizing::new(
            aead.decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: &self.keys.reply_ad(),
                },
            )
            .map_err(|_| failed())?,
        );
        let (payload, tag) = plain.split_at(plain.len() - MAC);
        self.keys
            .verify(MAC_A_REPLY, &Sha256::digest(payload), tag)?;
        let reply_hash: [u8; 32] = Sha256::digest(reply).into();
        Ok(Received {
            binding: self.binding,
            member: self.member,
            payload: Zeroizing::new(payload.to_vec()),
            keys: self.keys,
            reply_hash,
        })
    }
}

/// B, holding A's authenticated payload and not yet having acknowledged it.
/// Refusing it is dropping this.
pub struct Received {
    binding: Binding,
    member: Option<Member>,
    payload: Zeroizing<Vec<u8>>,
    keys: Keys,
    reply_hash: [u8; 32],
}

impl Received {
    /// What A sealed: the chain, the wrap and A's signing key, for the
    /// caller to check before `acknowledge`. This module does not look
    /// inside, so those checks are the caller's: that the signing key and
    /// the chain entry's signer are `binding().a_device`'s, and that the
    /// new entry adds exactly this device's X25519 and Ed25519 keys.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn binding(&self) -> &Binding {
        &self.binding
    }

    pub fn member(&self) -> Option<&Member> {
        self.member.as_ref()
    }

    /// The payload checked out: the ack for A, and the payload to keep.
    pub fn acknowledge(self) -> (Zeroizing<Vec<u8>>, Vec<u8>) {
        let ack = [
            &[self.keys.version, ACK][..],
            &self.keys.mac(MAC_B_ACK, &self.reply_hash),
        ]
        .concat();
        (self.payload, ack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(kind: Kind) -> (Binding, NewDevice) {
        let me = NewDevice {
            kind,
            device: DevicePublic([3; 32]),
            signing: SigningPublic([4; 32]),
            name: "Firefox".into(),
            os: "Linux".into(),
        };
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: "user-1".into(),
            a_device: DeviceId([0xA1; 16]),
            b_device: DeviceId([0xB2; 16]),
            b_kind: kind,
        };
        (binding, me)
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Known answers for the identities and the transcript, v1 and v2: a
    /// change to either encoding fails here, since two implementations
    /// (this one, and the browser's build of it) must agree byte for byte.
    #[test]
    fn bc02_the_v1_and_v2_identities_and_transcripts_are_pinned() {
        let (msg_a, msg_b) = ([0x11u8; SPAKE_MSG], [0x22u8; SPAKE_MSG]);
        let (v1, me1) = fixed(Kind::Device);
        let id_a = v1.identity(None, &v1.a_device).unwrap();
        assert_eq!(
            hex(&id_a),
            format!(
                "{}01{:04x}{}{}",
                hex(LABEL),
                6,
                hex(b"user-1"),
                "a1".repeat(16)
            ),
            "v1 is unchanged: label, peer kind, user id, device id"
        );
        let (_, _, both1) = v1.identities(None).unwrap();
        let t1 = transcript(&both1, &msg_a, &msg_b, &me1, None).unwrap();
        let (v2, me2) = fixed(Kind::Browser);
        let id_a = v2.identity(None, &v2.a_device).unwrap();
        assert_eq!(
            hex(&id_a),
            format!(
                "{}0103{:04x}{}{}",
                hex(LABEL_V2),
                6,
                hex(b"user-1"),
                "a1".repeat(16)
            ),
            "v2 binds the new device's kind after the peer kind"
        );
        let (_, _, both2) = v2.identities(None).unwrap();
        let t2 = transcript(&both2, &msg_a, &msg_b, &me2, None).unwrap();
        let t3 = transcript(&both2, &msg_a, &msg_b, &me2, Some(&[0x33; APPROVAL])).unwrap();
        assert!(
            transcript(&both1, &msg_a, &msg_b, &me1, Some(&[0x33; APPROVAL])).is_err(),
            "v1 carries no approval key"
        );
        assert_ne!(t1, t2);
        assert_eq!(
            hex(&t3),
            V2_APPROVAL_TRANSCRIPT,
            "v2 transcript with an approval key"
        );
        assert_eq!(hex(&t1), V1_TRANSCRIPT, "v1 transcript");
        assert_eq!(hex(&t2), V2_TRANSCRIPT, "v2 transcript");
    }

    const V1_TRANSCRIPT: &str = "19ff6d2d5e65a20dff30ac4d8cdb19e969f3a88c919b284d1e9a4375584b3048";
    const V2_TRANSCRIPT: &str = "7d884baf017ea6353931ee5bd49be6802e75caf6fd12c1b7248d4bc420570256";
    const V2_APPROVAL_TRANSCRIPT: &str =
        "132592b58efb2049f7f85451c17b9619fdcf8db7615da4412762a4c84287fa46";
}
