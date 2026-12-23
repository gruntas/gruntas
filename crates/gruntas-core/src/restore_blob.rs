//! A browser's restore blob (the onboarding-link spec, D11, R-ONB2-15): what
//! a fresh browser rebuilds its approver from, in one passkey prompt.
//!
//! **What it holds.** The browser device's keys (its device and signing
//! secrets), the person's user keys as it holds them, the person's id and
//! the account its pairing named, and the device list's root and head as
//! the browser verified them at its pairing. Never the list itself: the
//! restoring browser reads that from the registry and holds it to the head
//! sealed here.
//!
//! **Under what.** XChaCha20-Poly1305 under HKDF-SHA256 of the approval
//! seed (the passkey's PRF output under the approval salt, which only that
//! passkey gives, and only with user verification), info `LABEL`. Since a
//! PRF is per credential, a blob moved to another credential id, or another
//! browser's or person's put in its place, does not open. The registry
//! keeps it by credential id and can't read it.
//!
//! **Restoring** (`Contents::chain`). The registry's list must verify from
//! entry 0, reach the sealed head and hold its hash there (a rolled-back or
//! forked list is refused, as `device_chain::Chain::verify`'s pin refuses
//! it), and list this browser, as a browser, with the signing key sealed
//! here: a removed browser's blob restores nothing. A list newer than the
//! head is taken: the head is where trust starts, not where it ends.
//!
//! **Sealed again at each add.** A browser whose pairing sealed one seals
//! it again after each add it approves (`gruntas-wasm`'s
//! `sign_restore_reseal`): over the list and user keys that add's ceremony
//! took, under the same ceremony's approval seed, sent once the registry
//! took the add's claim. So the head a restore holds the list to moves on.
//!
//! **The trade, as D11 states it.** The passkey provider and the registry
//! together hold what rebuilds an approver.
//!
//! **Lock mode.** A machine with lock mode on says so inside the pairing of
//! a browser (`pairing_payload::Checked::restore_off`, read from what it
//! keeps of lock mode, failing closed), and that browser seals no blob and
//! never seals one at an add. Under lock mode the registry refuses an add
//! link's claim and the machines refuse its approval, so no add re-seals
//! one either. Lock mode does not reach a blob published before it was
//! turned on: that blob still opens with the passkey and rebuilds a listed
//! browser holding the user keys, which reads what they open; its approvals
//! are refused while lock mode is on. Only removing that browser (which
//! rotates the user key and leaves its blob restoring nothing), or the
//! registry dropping the blob, ends it. A machine that hasn't yet read a
//! lock another machine set pairs a browser as if lock mode were off.
//!
//! **What a registry can still do.** Serve a restoring browser its list
//! rolled back to the head of a blob it holds, hiding every removal after
//! it. That head is the browser's last add, or its pairing if it made none.
//! And the registry keeps every blob it was sent: one that serves an older
//! blob in place of the latest takes the window back to that blob's head,
//! the pairing's at worst. In that window:
//! - A browser removed since looks listed. It can then sign, but the
//!   person's machines judge an add by their own list
//!   (`add_machine::accept`), on which it is not, so nothing opens.
//! - A machine removed since looks listed too. The restored browser then
//!   seals an add's order (the link's code and the signed act) to that
//!   machine as well, under the user key of that head, which the removed
//!   machine still holds. That machine can read the order; the person's
//!   other machines, on their own list, never sealed to it.
//!
//! Re-sealing narrows the window against a registry that serves the latest
//! blob, not against one that keeps and replays an older one, which needs
//! the registry and the removed machine both. Lock mode turns restore off
//! for browsers paired after it.

use crate::Zeroizing;
use crate::device_chain::{Chain, Head, Kind, SignedEntry};
use crate::e2e::{self, DeviceKey, SigningKey};
use crate::user_key::{UserKey, UserKeys};
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// The HKDF info and the AEAD's associated data.
pub const LABEL: &[u8] = b"gruntas/restore-blob/v1";
/// The format byte.
pub const V1: u8 = 1;
/// The most sealed bytes the registry keeps (add_link_wire.json, `blob_put`).
pub const MAX_SEALED: usize = 4096;
const NONCE: usize = 24;
const TAG: usize = 16;

/// What a restore blob opens to.
pub struct Contents {
    pub person: String,
    pub account: Option<String>,
    pub device: DeviceKey,
    pub signing: SigningKey,
    pub keys: UserKeys,
    /// Entry 0's hash and the head, as the browser verified them when it sealed this.
    pub root: [u8; 32],
    pub head: Head,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plain {
    person: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    device: String,
    signing: String,
    generation: u32,
    user_key: String,
    previous: Vec<String>,
    root: String,
    seq: u64,
    head: String,
}

/// The key a blob is sealed under, from the approval seed: kept in place of
/// the seed while a pairing runs, so the seed that signs approvals is not.
pub struct BlobKey(Zeroizing<[u8; 32]>);

impl BlobKey {
    pub fn from_seed(seed: &[u8]) -> Result<BlobKey, String> {
        if seed.len() != 32 {
            return Err("a restore blob's key comes from a 32-byte approval seed".into());
        }
        let mut k = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<Sha256>::new(None, seed)
            .expand(LABEL, &mut k[..])
            .expect("32 bytes is a valid HKDF length");
        Ok(BlobKey(k))
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&(*self.0).into())
    }
}

fn hash32(hex: &str) -> Option<[u8; 32]> {
    e2e::unhex(hex)
        .filter(|b| e2e::hex(b) == hex)
        .and_then(|b| b.try_into().ok())
}

impl Contents {
    /// Sealed under `key`: `V1 ‖ nonce (24) ‖ ciphertext
    /// + tag`. Refused past `MAX_SEALED`, which the registry would refuse.
    pub fn seal(&self, key: &BlobKey) -> Result<Vec<u8>, String> {
        let plain = PlainWiped(Plain {
            person: self.person.clone(),
            account: self.account.clone(),
            device: e2e::hex(&self.device.secret_bytes()[..]),
            signing: e2e::hex(&self.signing.secret_bytes()[..]),
            generation: self.keys.newest().generation(),
            user_key: e2e::hex(self.keys.newest().as_bytes()),
            previous: self.keys.wraps().map(|(_, w)| e2e::hex(w)).collect(),
            root: e2e::hex(&self.root),
            seq: self.head.seq,
            head: e2e::hex(&self.head.hash),
        });
        let bytes =
            Zeroizing::new(serde_json::to_vec(&plain.0).expect("a restore blob serializes"));
        drop(plain);
        let nonce: [u8; NONCE] = e2e::random();
        let aad = [LABEL, &[V1]].concat();
        let sealed = key
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &bytes,
                    aad: &aad,
                },
            )
            .map_err(|_| "the restore blob did not seal")?;
        let out = [&[V1][..], &nonce, &sealed].concat();
        if out.len() > MAX_SEALED {
            return Err(format!(
                "the restore blob is {} bytes, over the {MAX_SEALED} the registry keeps",
                out.len()
            ));
        }
        Ok(out)
    }

    /// `sealed` opened under `key`, or why not. Every
    /// refusal reads alike to the person: this passkey restores nothing here.
    pub fn open(key: &BlobKey, sealed: &[u8]) -> Result<Contents, String> {
        let refused = || {
            "the restore blob does not open with this passkey: it is another's, or it was changed"
                .to_string()
        };
        if sealed.len() < 1 + NONCE + TAG || sealed.len() > MAX_SEALED || sealed[0] != V1 {
            return Err(refused());
        }
        let nonce: [u8; NONCE] = sealed[1..1 + NONCE].try_into().expect("24 bytes");
        let aad = [LABEL, &[V1]].concat();
        let bytes = Zeroizing::new(
            key.cipher()
                .decrypt(
                    &XNonce::from(nonce),
                    Payload {
                        msg: &sealed[1 + NONCE..],
                        aad: &aad,
                    },
                )
                .map_err(|_| refused())?,
        );
        let p: Plain = serde_json::from_slice(&bytes).map_err(|_| refused())?;
        let p = PlainWiped(p);
        let secret = |h: &str| Zeroizing::new(e2e::unhex(h).unwrap_or_default());
        let device = DeviceKey::from_secret(&secret(&p.0.device)).map_err(|_| refused())?;
        let signing = SigningKey::from_secret(&secret(&p.0.signing)).map_err(|_| refused())?;
        let raw: [u8; 32] = secret(&p.0.user_key)
            .as_slice()
            .try_into()
            .map_err(|_| refused())?;
        let newest = UserKey::from_bytes(p.0.generation, raw).map_err(|_| refused())?;
        let previous =
            p.0.previous
                .iter()
                .map(|w| e2e::unhex(w).ok_or_else(refused))
                .collect::<Result<Vec<_>, _>>()?;
        let keys = UserKeys::new(newest, previous).map_err(|_| refused())?;
        let (root, hash) = (
            hash32(&p.0.root).ok_or_else(refused)?,
            hash32(&p.0.head).ok_or_else(refused)?,
        );
        Ok(Contents {
            person: p.0.person.clone(),
            account: p.0.account.clone(),
            device,
            signing,
            keys,
            root,
            head: Head { seq: p.0.seq, hash },
        })
    }

    /// The registry's list, held to this blob: verified from entry 0, from
    /// the sealed root, reaching the sealed head and holding its hash there,
    /// and listing this browser as a browser with its signing key. The
    /// user keys are the caller's to hold to the chain (they may be a
    /// generation behind it, which a wrap of this browser's brings up).
    pub fn chain(&self, entries: &[SignedEntry]) -> Result<Chain, String> {
        if entries.first().map(SignedEntry::hash) != Some(self.root) {
            return Err("device_list_reset: the device list was started over, and this passkey's browser is not on it".into());
        }
        let chain = Chain::verify(entries, Some(self.head))
            .map_err(|e| format!("device_list_refused: {}", e.0))?;
        let me = self.device.id();
        match chain.devices().iter().find(|d| d.id() == me) {
            Some(d) if d.kind == Kind::Browser && d.signing == self.signing.public() => Ok(chain),
            _ => Err(
                "device_removed: the browser this passkey restores is no longer on the device list"
                    .into(),
            ),
        }
    }
}

/// The opened plaintext, its secrets wiped when it goes.
struct PlainWiped(Plain);

impl Drop for PlainWiped {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.0.device.zeroize();
        self.0.signing.zeroize();
        self.0.user_key.zeroize();
    }
}
