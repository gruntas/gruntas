//! A workspace's key and a shared project's keys (the projects spec,
//! R-PRJ-21, R-PRJ-22, D28; the adopted answer to its "workspace-wide key"
//! question).
//!
//! **The workspace key** is 32 random bytes per generation, which every
//! person on the workspace's people list holds. The list names each
//! generation by its id (`people_list::Change::WorkspaceKey`), never the
//! key: an admin's device makes it, and wraps it to each person's devices
//! (`seal_to_person_devices`), which the registry carries. A device takes a
//! generation only when the key it opens has the id the verified list
//! names for it (`open_from_admin`), so a key the registry wraps of its own
//! is never taken. From generation 2, the list's entry carries the
//! generation before it wrapped under it (`WorkspaceKey::link`), so the
//! newest opens every older one.
//!
//! **A project's keys** are made when it is shared: a project key, which
//! seals its records (its Project record, lists, status lines and the
//! ledger's activity part), and a project id key, which names them in the
//! store (`ProjectKeys`). The share entry carries both wrapped under the
//! workspace key (`ProjectKeys::wrap`), so every reader of the list who
//! holds the workspace key opens them and the registry does not.
//!
//! **An origin tag** is the share's blinded name for one of its origins:
//! an HMAC of the canonical origin under a key derived from generation 1
//! of the workspace key (`origin_tag`), so the registry, which holds no
//! generation, can't test origin guesses against it, and readers compare
//! tags byte for byte to hold a workspace to one project per origin. It
//! does not rotate: a person removed from the list keeps generation 1, and
//! with the registry's help could test guesses, as a removed device can
//! against list ids (central state D23).
//!
//! The constructions are the ones `crypto.md` already uses: SHA-256 for
//! ids, XChaCha20-Poly1305 for wraps under a 32-byte key, HKDF-SHA256 and
//! HMAC-SHA256 for the tag, and `e2e::seal_to_devices` (HPKE to each
//! device, signed by the sender) to a person.

use crate::e2e::{self, DeviceId, DeviceKey, DevicePublic, Error, SigningKey, SigningPublic};
use crate::people_list::{LINK_LEN, PeopleList, WRAPPED_KEYS_LEN};
use crate::store::IdKey;
use crate::user_key::{UserKey, UserKeys};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::Mac as _;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// What a workspace key's id hashes before the key.
pub const LABEL_KEY_ID: &[u8] = b"gruntas/workspace-key-id/v1";
/// What a link binds: generation g wrapped under g + 1.
pub const LABEL_LINK: &[u8] = b"gruntas/workspace-key-link/v1";
/// What a share's wrapped project keys bind.
pub const LABEL_PROJECT_KEYS: &[u8] = b"gruntas/project-keys/v1";
/// HKDF's info for the origin tag key.
pub const LABEL_TAG_KEY: &[u8] = b"gruntas/origin-tag-key/v1";
/// What an origin tag's HMAC covers before the origin.
pub const LABEL_TAG: &[u8] = b"gruntas/origin-tag/v1";
/// `seal_to_devices`' labels for a workspace key wrapped to a person.
pub const LABEL_TO_PERSON: &[u8] = b"gruntas/workspace-key/v1";
pub const LABEL_TO_PERSON_KEY: &[u8] = b"gruntas/workspace-key/v1-key";

const KEY: usize = 32;
const NONCE: usize = 24;

fn err(why: impl Into<String>) -> Error {
    Error(why.into())
}

/// `workspace` as every construction here binds it: its length (u16,
/// big-endian) and its bytes.
fn ws_bytes(workspace: &str) -> Vec<u8> {
    let mut b = (workspace.len() as u16).to_be_bytes().to_vec();
    b.extend_from_slice(workspace.as_bytes());
    b
}

fn seal(key: &[u8; KEY], nonce: [u8; NONCE], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let sealed = XChaCha20Poly1305::new(&(*key).into()).encrypt(&XNonce::from(nonce), Payload { msg: plain, aad }).expect("a key is far below XChaCha's limit");
    [&nonce[..], &sealed].concat()
}

fn open(key: &[u8; KEY], aad: &[u8], blob: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    if blob.len() < NONCE {
        return Err(err("the wrapped key is cut short"));
    }
    let (nonce, sealed) = blob.split_at(NONCE);
    let nonce: [u8; NONCE] = nonce.try_into().expect("24 bytes");
    XChaCha20Poly1305::new(&(*key).into())
        .decrypt(&XNonce::from(nonce), Payload { msg: sealed, aad })
        .map(Zeroizing::new)
        .map_err(|_| err("the wrapped key does not open: it was changed, or wrapped under another key"))
}

/// One generation of a workspace's key.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkspaceKey {
    generation: u32,
    key: Zeroizing<[u8; KEY]>,
}

impl std::fmt::Debug for WorkspaceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WorkspaceKey(generation {})", self.generation)
    }
}

impl WorkspaceKey {
    /// A new generation from the operating system's randomness.
    pub fn generate(generation: u32) -> WorkspaceKey {
        WorkspaceKey { generation, key: Zeroizing::new(e2e::random()) }
    }

    pub fn from_bytes(generation: u32, key: [u8; KEY]) -> WorkspaceKey {
        WorkspaceKey { generation, key: Zeroizing::new(key) }
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn as_bytes(&self) -> &[u8; KEY] {
        &self.key
    }

    /// Its id: the first 16 bytes of `SHA-256(LABEL_KEY_ID ‖ workspace ‖
    /// generation (u32) ‖ key)`. Two workspaces or generations never share
    /// one.
    pub fn id(&self, workspace: &str) -> [u8; 16] {
        let mut h = Sha256::new();
        h.update(LABEL_KEY_ID);
        h.update(ws_bytes(workspace));
        h.update(self.generation.to_be_bytes());
        h.update(&self.key[..]);
        h.finalize()[..16].try_into().expect("16 bytes")
    }

    fn link_aad(workspace: &str, older: u32) -> Vec<u8> {
        [LABEL_LINK, &ws_bytes(workspace), &older.to_be_bytes()].concat()
    }

    /// `older`, the generation before this one, wrapped under this one:
    /// what the list's entry for this generation carries (`LINK_LEN`
    /// bytes).
    pub fn link(&self, older: &WorkspaceKey, workspace: &str) -> Vec<u8> {
        self.link_with(older, workspace, e2e::random())
    }

    #[doc(hidden)]
    pub fn link_with(&self, older: &WorkspaceKey, workspace: &str, nonce: [u8; NONCE]) -> Vec<u8> {
        seal(&self.key, nonce, &Self::link_aad(workspace, older.generation), &older.key[..])
    }

    /// The generation before this one, from the link the list carries for
    /// this one.
    pub fn unlink(&self, link: &[u8], workspace: &str) -> Result<WorkspaceKey, Error> {
        if self.generation < 2 || link.len() != LINK_LEN {
            return Err(err("generation 1 links to nothing"));
        }
        let older = self.generation - 1;
        let plain = open(&self.key, &Self::link_aad(workspace, older), link)?;
        Ok(WorkspaceKey::from_bytes(older, plain[..].try_into().map_err(|_| err("the linked key is not 32 bytes"))?))
    }
}

/// Every generation of the workspace key the list names, from `newest`
/// down by its links, each held to the id the list names: oldest first.
/// Refused when `newest` is not the list's current generation by id, or a
/// link does not open to the id its generation has.
pub fn ring(list: &PeopleList, newest: WorkspaceKey) -> Result<Vec<WorkspaceKey>, Error> {
    let ws = list.workspace();
    let entries = list.workspace_keys();
    let top = entries.last().ok_or_else(|| err("the people list has no workspace key yet"))?;
    if top.generation != newest.generation || top.id != newest.id(ws) {
        return Err(err("the workspace key is not the one the people list names"));
    }
    let mut out = vec![newest];
    for e in entries.iter().rev() {
        let held = out.last().expect("one at least");
        if e.generation == 1 {
            break;
        }
        let older = held.unlink(&e.link, ws)?;
        let want = entries.iter().find(|x| x.generation == older.generation).ok_or_else(|| err("the people list skips a workspace key generation"))?;
        if want.id != older.id(ws) {
            return Err(err("a workspace key's link opens to another key than the list names"));
        }
        out.push(older);
    }
    out.reverse();
    Ok(out)
}

/// The blinded tag of `origin` (canonical) in `workspace`:
/// `HMAC-SHA256(HKDF-SHA256(first, info LABEL_TAG_KEY ‖ workspace),
/// LABEL_TAG ‖ origin)`, under generation 1 of the workspace key.
pub fn origin_tag(first: &WorkspaceKey, workspace: &str, origin: &str) -> Result<[u8; 32], Error> {
    if first.generation != 1 {
        return Err(err("an origin tag is under the workspace key's generation 1"));
    }
    let hk = hkdf::Hkdf::<Sha256>::new(None, &first.key[..]);
    let mut key = Zeroizing::new([0u8; KEY]);
    hk.expand(&[LABEL_TAG_KEY, &ws_bytes(workspace)].concat(), &mut key[..]).expect("32 bytes is a valid HKDF length");
    let mut m = hmac::Hmac::<Sha256>::new_from_slice(&key[..]).expect("HMAC takes any key length");
    m.update(LABEL_TAG);
    m.update(origin.as_bytes());
    Ok(m.finalize().into_bytes().into())
}

/// A shared project's keys: the project key, generation 1, which seals its
/// records; and its id key, which names them.
#[derive(Clone, PartialEq, Eq)]
pub struct ProjectKeys {
    key: Zeroizing<[u8; KEY]>,
    ids: Zeroizing<[u8; KEY]>,
}

impl std::fmt::Debug for ProjectKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProjectKeys(..)")
    }
}

impl ProjectKeys {
    pub fn generate() -> ProjectKeys {
        ProjectKeys { key: Zeroizing::new(e2e::random()), ids: Zeroizing::new(e2e::random()) }
    }

    pub fn from_bytes(key: [u8; KEY], ids: [u8; KEY]) -> ProjectKeys {
        ProjectKeys { key: Zeroizing::new(key), ids: Zeroizing::new(ids) }
    }

    /// The project's id key, which names its records in the store.
    pub fn id_key(&self) -> IdKey {
        IdKey::from_bytes(*self.ids)
    }

    /// The project key as the store seals with it: a ring of one
    /// generation, 1.
    pub fn sealing(&self) -> UserKeys {
        UserKeys::new(UserKey::from_bytes(1, *self.key).expect("generation 1 is a generation"), []).expect("one generation is a ring")
    }

    /// The project's id: its first canonical origin under its own id key
    /// (D7, as a personal project's is under the person's).
    pub fn project_id(&self, origin: &str) -> [u8; 32] {
        self.id_key().canonical_project(origin).0
    }

    fn aad(workspace: &str, project: &[u8; 32], generation: u32) -> Vec<u8> {
        [LABEL_PROJECT_KEYS, &ws_bytes(workspace), project, &generation.to_be_bytes()].concat()
    }

    /// Both keys wrapped under `under`, bound to the workspace, the
    /// project and the generation: what a share carries
    /// (`WRAPPED_KEYS_LEN` bytes).
    pub fn wrap(&self, under: &WorkspaceKey, workspace: &str, project: &[u8; 32]) -> [u8; WRAPPED_KEYS_LEN] {
        self.wrap_with(under, workspace, project, e2e::random())
    }

    #[doc(hidden)]
    pub fn wrap_with(&self, under: &WorkspaceKey, workspace: &str, project: &[u8; 32], nonce: [u8; NONCE]) -> [u8; WRAPPED_KEYS_LEN] {
        let plain = Zeroizing::new([&self.key[..], &self.ids[..]].concat());
        seal(&under.key, nonce, &Self::aad(workspace, project, under.generation), &plain).try_into().expect("the wrapped keys' length")
    }

    /// The keys a share carries, opened under the generation it names.
    pub fn unwrap(blob: &[u8; WRAPPED_KEYS_LEN], under: &WorkspaceKey, workspace: &str, project: &[u8; 32]) -> Result<ProjectKeys, Error> {
        let plain = open(&under.key, &Self::aad(workspace, project, under.generation), blob)?;
        Ok(ProjectKeys::from_bytes(plain[..KEY].try_into().expect("32 bytes"), plain[KEY..].try_into().expect("32 bytes")))
    }
}

fn to_person_plain(workspace: &str, key: &WorkspaceKey) -> Zeroizing<Vec<u8>> {
    Zeroizing::new([&ws_bytes(workspace)[..], &key.generation.to_be_bytes(), &key.key[..]].concat())
}

/// `key` wrapped to one person's devices (`to`, from their verified device
/// list) by an admin's device `from`, which signs it.
pub fn seal_to_person_devices(key: &WorkspaceKey, workspace: &str, from: &DeviceId, signer: &SigningKey, to: &[DevicePublic]) -> Result<Vec<u8>, Error> {
    e2e::seal_to_devices(LABEL_TO_PERSON, LABEL_TO_PERSON_KEY, from, signer, to, &to_person_plain(workspace, key))
}

/// A workspace key wrapped to this device by `from`, whose signing key is
/// `signing`, taken only as the generation the verified `list` names, with
/// its id: a key wrapped by the registry, or for another workspace or
/// generation, is refused.
pub fn open_from_admin(blob: &[u8], list: &PeopleList, from: &DeviceId, signing: &SigningPublic, me: &DeviceKey) -> Result<WorkspaceKey, Error> {
    let plain = Zeroizing::new(e2e::open_from_devices(blob, LABEL_TO_PERSON, LABEL_TO_PERSON_KEY, from, signing, me)?);
    let ws = ws_bytes(list.workspace());
    if plain.len() != ws.len() + 4 + KEY || plain[..ws.len()] != ws[..] {
        return Err(err("the workspace key is another workspace's"));
    }
    let generation = u32::from_be_bytes(plain[ws.len()..ws.len() + 4].try_into().expect("4 bytes"));
    let key = WorkspaceKey::from_bytes(generation, plain[ws.len() + 4..].try_into().expect("32 bytes"));
    let named = list.workspace_keys().iter().find(|k| k.generation == generation).ok_or_else(|| err("the people list names no such workspace key generation"))?;
    if named.id != key.id(list.workspace()) {
        return Err(err("the workspace key is not the one the people list names"));
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_opens_to_the_generation_before_and_nothing_else() {
        let (g1, g2) = (WorkspaceKey::generate(1), WorkspaceKey::generate(2));
        let link = g2.link(&g1, "ws");
        assert_eq!(link.len(), LINK_LEN);
        assert_eq!(g2.unlink(&link, "ws").unwrap(), g1);
        assert!(g2.unlink(&link, "other").is_err());
        assert!(WorkspaceKey::generate(2).unlink(&link, "ws").is_err());
    }

    #[test]
    fn project_keys_open_only_under_their_workspace_project_and_generation() {
        let (w, k) = (WorkspaceKey::generate(1), ProjectKeys::generate());
        let wrapped = k.wrap(&w, "ws", &[1; 32]);
        assert_eq!(ProjectKeys::unwrap(&wrapped, &w, "ws", &[1; 32]).unwrap(), k);
        assert!(ProjectKeys::unwrap(&wrapped, &w, "ws", &[2; 32]).is_err());
        assert!(ProjectKeys::unwrap(&wrapped, &w, "other", &[1; 32]).is_err());
        assert!(ProjectKeys::unwrap(&wrapped, &WorkspaceKey::from_bytes(2, *w.as_bytes()), "ws", &[1; 32]).is_err());
    }

    #[test]
    fn an_origin_tag_differs_by_workspace_key_and_origin() {
        let (a, b) = (WorkspaceKey::generate(1), WorkspaceKey::generate(1));
        let t = origin_tag(&a, "ws", "github.com/acme/app").unwrap();
        assert_eq!(t, origin_tag(&a, "ws", "github.com/acme/app").unwrap());
        assert_ne!(t, origin_tag(&b, "ws", "github.com/acme/app").unwrap());
        assert_ne!(t, origin_tag(&a, "ws2", "github.com/acme/app").unwrap());
        assert_ne!(t, origin_tag(&a, "ws", "github.com/acme/web").unwrap());
        assert!(origin_tag(&WorkspaceKey::generate(2), "ws", "x").is_err());
    }
}
