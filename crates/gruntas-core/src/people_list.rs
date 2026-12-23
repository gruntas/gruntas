//! A workspace's people list (the clusters spec, D4, D5, R-CLU-1): who may
//! use the workspace's shared machines, as an append-only chain of entries
//! each signed by an admin's device, which every member's devices and every
//! shared machine verify and pin themselves. The registry serves it and is
//! assumed hostile, so a registry row can never add a person, an admin or a
//! device to it, roll it back or fork it. Membership in the registry is a
//! policy check on top that can only narrow what the list allows (D4, D18).
//!
//! A person on the list is their device list's root (`Chain::root`, the
//! hash of its entry 0) and its chain epoch, never a registry membership:
//! the registry's user id and a display name ride along so a reader can
//! match a person to the registry's word and show them, and prove nothing.
//!
//! # An entry's bytes
//!
//! One canonical encoding, big-endian, every field fixed or length-prefixed:
//!
//! ```text
//! version    u8        1
//! seq        u64       0 for the first entry, one more for each
//! prev       [32]      SHA-256 of the previous entry's bytes; zeros at seq 0
//! workspace  u16+utf8  the registry's workspace id, 1–64 bytes of ASCII
//!                      graphic characters; the same in every entry
//! kind       u8        what the entry does, then its body:
//!   1 start            person          seq 0 only: its signer, owner and admin
//!   2 add              person
//!   3 remove           root [32]
//!   4 admin-on         root [32]
//!   5 admin-off        root [32]
//!   6 create-cluster   cluster
//!   7 cluster-add      cluster, root [32]
//!   8 cluster-remove   cluster, root [32]
//!   9 refresh          (nothing)       re-signs the head, for freshness
//!   10 workspace-key   generation u32 ‖ key id [16] ‖ link u16+bytes
//!                      the workspace key (the projects spec, R-PRJ-21):
//!                      generation 1 first, each next one more; the key
//!                      itself is never here, only its id
//!                      (`workspace_key::WorkspaceKey::id`) and, from
//!                      generation 2, the one before it wrapped under it
//!                      (`LINK_LEN` bytes; none at 1)
//!   11 share           project [32] ‖ generation u32 ‖ keys [104] ‖
//!                      count u8 ‖ count × origin tag [32]
//!                      shares a project with the workspace, open: its id,
//!                      its keys wrapped under that generation of the
//!                      workspace key (`workspace_key::ProjectKeys::wrap`)
//!                      and 1–16 blinded origin tags (`workspace_key::
//!                      origin_tag`)
//!   12 restrict        project [32] ‖ cluster
//!   13 open            project [32]
//!   14 removal         project [32] ‖ root [32]
//!                      a reader's removal from a restricted project, which
//!                      they filed and an admin signs (PJ10); an admin
//!                      adding them to its cluster again, or opening it,
//!                      lets them back
//!   15–19              reserved for Projects. This version refuses them
//!                      as newer than it reads.
//! time       u64       Unix seconds by the signer's clock: the head's is
//!                      how fresh the list is (`STALE_AFTER`)
//! signer     root [32] ‖ device seq u64 ‖ device id [16]
//!                      the signing admin's device list root, the seq of
//!                      that list the device signs at, and the device
//!
//! person     root [32] ‖ epoch u64 ‖ device seq u64 ‖ user u16+utf8 ‖
//!            name u16+utf8
//!                      root and chain epoch of the person's device list,
//!                      and its head seq as the signer verified it (the
//!                      lowest seq that person may ever sign at);
//!                      the registry's user id (1–64 ASCII graphic bytes);
//!                      a name to show (1–64 bytes, the device list's rules)
//! cluster    u16+utf8  a named cluster: 1–32 bytes of a–z, 0–9 and `-`,
//!                      starting with a letter or digit, never `default`
//! ```
//!
//! The signature travels beside the bytes: Ed25519 (strict) over
//! `"gruntas/people-list/v1" ‖ bytes`, by the device the bytes name, so the
//! hash that chains and pins an entry — SHA-256 over the bytes alone —
//! commits to who signed it. A reader decodes strictly and re-encodes, and
//! refuses anything that does not come back byte for byte.
//!
//! # What a reader holds an entry to
//!
//! - It **chains**: `seq` is one more than the previous entry's and `prev`
//!   is its hash, in the workspace entry 0 names (`Code::Unchained`).
//! - It is **signed by an admin**: the signer's root is an admin on the list
//!   before this entry (`Code::NotAdmin`), or at seq 0 the person `start`
//!   names. The signer's device list is one the reader has verified, and
//!   the device was a machine on it at the device seq the entry names
//!   (`Chain::signer_at`); that seq is at most the device list's head and
//!   never lower than one an earlier entry named for the same person (as
//!   signer, or as the device seq their own add entry carries), so
//!   once an admin signs after removing a device, that device can sign
//!   nothing more (`Code::UnknownSigner`, `Code::BadSignature`).
//! - Making, unmaking or removing an admin is signed by the owner. The
//!   owner is never removed or unmade, so the list always has an admin.
//! - Time is the signer's word and orders nothing; a head dated more than
//!   `CLOCK_SKEW` ahead of a reader's clock is not fresh.
//! - A person's registry user id is on the list once.
//! - Its change makes sense: a person added once (re-added after removal),
//!   a removal, admin change or cluster change about someone on the list,
//!   a cluster created once (`Code::Invalid`).
//! - A project change makes sense too (`Code::Invalid`): a workspace key
//!   one generation past the last (its link present from generation 2),
//!   a share under the current generation of a project not shared yet,
//!   never while that generation is due to be made again (a person was
//!   removed from the list since it was made, so they may hold it),
//!   none of whose origin tags any share holds already — at most one
//!   project per workspace and origin, which every reader enforces here
//!   and never takes on the registry's word (D23); a restriction to a
//!   named cluster that exists, an open of a restricted project, a
//!   removal from a shared project of someone on the list, an origin
//!   added to a shared project (its repository renamed, D8) whose tag no
//!   share holds already, up to `MOST_TAGS` in all.
//!
//! A pinned reader refuses a list shorter than its pin (`Code::Rollback`)
//! and one whose entry at the pin's seq has another hash (`Code::Fork`).
//! Any entry refused refuses the whole list.
//!
//! The default cluster is every person on the list and is never an entry.
//!
//! A shared project's readers (`PeopleList::readers`) are its cluster's
//! people, less those removed from it, while it is restricted, and
//! everyone on the list while it is open; a new restriction starts with no
//! one removed. An entry that takes a reader away marks the
//! project's key as due to be made again (`SharedProject::rotate_after`).
//! One that removes a person from the list marks the workspace key as due
//! too (`PeopleList::workspace_key_due`): they may hold every generation
//! made so far, so no share is taken until an admin's device signs the
//! next one.

use crate::device_chain::{Chain, Head, refused_in_name};
use crate::e2e::{DeviceId, SigningKey};
use sha2::{Digest, Sha256};

/// The entry format this gruntas writes and reads.
pub const ENTRY_V1: u8 = 1;
/// What every people-list signature signs before the entry's bytes.
pub const SIGNATURE_LABEL: &[u8] = b"gruntas/people-list/v1";
/// The cluster every workspace has, whose people are every person on the
/// list (D15, R-CLU-6).
pub const DEFAULT_CLUSTER: &str = "default";
/// A list whose head is older than this takes no teammate's work (D8,
/// R-CLU-4): 7 days, in seconds.
pub const STALE_AFTER: u64 = 7 * 24 * 60 * 60;
/// How far ahead of a reader's clock a head may be dated and still count
/// as fresh: a day, in seconds.
pub const CLOCK_SKEW: u64 = 24 * 60 * 60;
/// How often an admin's device re-signs the head while it runs (R-CLU-4):
/// 3 days, in seconds.
pub const REFRESH_EVERY: u64 = 3 * 24 * 60 * 60;
/// The kinds reserved for Projects, refused by this version.
pub const RESERVED_KINDS: std::ops::RangeInclusive<u8> = 16..=19;
/// A workspace key's link: the generation before it wrapped under it,
/// nonce ‖ key ‖ tag (`workspace_key::WorkspaceKey::link`).
pub const LINK_LEN: usize = 24 + 32 + 16;
/// A share's project keys wrapped under the workspace key: nonce ‖
/// project key ‖ project id key ‖ tag (`workspace_key::ProjectKeys::wrap`).
pub const WRAPPED_KEYS_LEN: usize = 24 + 32 + 32 + 16;
/// The most origin tags one share carries: a project and its sibling
/// repositories (D14, D15).
pub const MOST_TAGS: usize = 16;

const ID_MAX: usize = 64;
const NAME_MAX: usize = 64;
const CLUSTER_MAX: usize = 32;

/// Why a list or an entry was refused. Each refusal the clusters spec names
/// has its own code, which the registry's suite matches (`code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// The bytes are not one canonical entry.
    Malformed,
    /// A kind this version does not read (Projects' reserved ones).
    Newer,
    /// It does not follow the entry before it, or names another workspace.
    Unchained,
    /// Shorter than the reader's pin: an older list.
    Rollback,
    /// Another hash at the pin's seq: a forked list.
    Fork,
    /// Signed by someone who is not an admin (or, for an admin change, not
    /// the owner).
    NotAdmin,
    /// The signing device is not one the reader knows on that person's
    /// device list at the seq the entry names.
    UnknownSigner,
    /// The signature does not verify.
    BadSignature,
    /// The change does not apply to the list as it stands.
    Invalid,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Malformed => "malformed",
            Code::Newer => "newer",
            Code::Unchained => "unchained",
            Code::Rollback => "rollback",
            Code::Fork => "fork",
            Code::NotAdmin => "not_admin",
            Code::UnknownSigner => "unknown_signer",
            Code::BadSignature => "bad_signature",
            Code::Invalid => "invalid",
        }
    }
}

/// A refusal: its code, and what a person reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: Code,
    pub message: String,
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        self.code.as_str()
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

fn refuse(code: Code, seq: u64, why: impl std::fmt::Display) -> Refusal {
    Refusal {
        code,
        message: format!("the people list's entry {seq} is refused: {why}"),
    }
}

/// A person on the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Their device list's root (`Chain::root`).
    pub root: [u8; 32],
    /// Their device list's chain epoch, as the registry numbers it.
    pub epoch: u64,
    /// Their device list's head seq as the entry's signer verified it: the
    /// lowest device seq they may sign at once an admin, so a device removed
    /// before they joined never signs for them.
    pub device_seq: u64,
    /// The registry's user id for them: what its membership answers name.
    pub user: String,
    /// What to call them.
    pub name: String,
}

/// What an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Seq 0: the signer's own person, owner and admin.
    Start(Person),
    Add(Person),
    Remove([u8; 32]),
    AdminOn([u8; 32]),
    AdminOff([u8; 32]),
    CreateCluster(String),
    ClusterAdd(String, [u8; 32]),
    ClusterRemove(String, [u8; 32]),
    Refresh,
    /// The workspace key's next generation (R-PRJ-21).
    WorkspaceKey(KeyEntry),
    /// A project shared with the workspace, open (R-PRJ-21, D23).
    Share(Share),
    /// A shared project restricted to a named cluster's people (D25).
    Restrict([u8; 32], String),
    /// A restricted project opened to the workspace again (D25).
    Open([u8; 32]),
    /// A reader's removal from a shared project, which they filed (D30).
    Removal([u8; 32], [u8; 32]),
    /// Another origin's tag added to a shared project: its repository
    /// renamed, an admin's yes to "renamed or a different project?" (D8).
    AddOrigin([u8; 32], [u8; 32]),
}

/// A workspace key entry: the generation, the key's id, and from
/// generation 2 the one before it wrapped under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEntry {
    pub generation: u32,
    pub id: [u8; 16],
    pub link: Vec<u8>,
}

/// A share entry: the project's id, the workspace key generation its
/// keys are wrapped under, the wrapped keys and the project's origin tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub project: [u8; 32],
    pub generation: u32,
    pub keys: [u8; WRAPPED_KEYS_LEN],
    pub tags: Vec<[u8; 32]>,
}

impl Change {
    fn kind(&self) -> u8 {
        match self {
            Change::Start(_) => 1,
            Change::Add(_) => 2,
            Change::Remove(_) => 3,
            Change::AdminOn(_) => 4,
            Change::AdminOff(_) => 5,
            Change::CreateCluster(_) => 6,
            Change::ClusterAdd(..) => 7,
            Change::ClusterRemove(..) => 8,
            Change::Refresh => 9,
            Change::WorkspaceKey(_) => 10,
            Change::Share(_) => 11,
            Change::Restrict(..) => 12,
            Change::Open(_) => 13,
            Change::Removal(..) => 14,
            Change::AddOrigin(..) => 15,
        }
    }
}

/// Who signed an entry: an admin's device list root, the seq of that list
/// the device signs at, and the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signer {
    pub root: [u8; 32],
    pub device_seq: u64,
    pub device: DeviceId,
}

/// One entry, before it is signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub seq: u64,
    pub prev: [u8; 32],
    pub workspace: String,
    pub change: Change,
    pub time: u64,
    pub signer: Signer,
}

/// An entry as the registry holds and serves it: its bytes and the
/// signature beside them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedEntry {
    pub bytes: Vec<u8>,
    pub signature: [u8; 64],
}

impl SignedEntry {
    /// What the next entry's `prev` and a pin hold.
    pub fn hash(&self) -> [u8; 32] {
        Sha256::digest(&self.bytes).into()
    }

    pub fn from_parts(bytes: Vec<u8>, signature: &[u8]) -> Result<SignedEntry, Refusal> {
        let signature = signature.try_into().map_err(|_| Refusal {
            code: Code::Malformed,
            message: "a people list signature is 64 bytes".into(),
        })?;
        Ok(SignedEntry { bytes, signature })
    }
}

/// An entry's seq and prev, read from its first bytes without verifying
/// anything: what a registry, which stores entries as opaque bytes, needs
/// to refuse a write that does not chain onto the head it holds (R-CLU-26).
pub fn link(bytes: &[u8]) -> Result<(u64, [u8; 32]), Refusal> {
    let bad = || Refusal {
        code: Code::Malformed,
        message: "the people list entry is cut short or not format 1".into(),
    };
    if bytes.len() < 41 || bytes[0] != ENTRY_V1 {
        return Err(bad());
    }
    Ok((
        u64::from_be_bytes(bytes[1..9].try_into().expect("8 bytes")),
        bytes[9..41].try_into().expect("32 bytes"),
    ))
}

impl Entry {
    /// The canonical bytes. Refused for anything a reader would refuse.
    pub fn encode(&self) -> Result<Vec<u8>, Refusal> {
        let mut b = Vec::with_capacity(256);
        b.push(ENTRY_V1);
        b.extend_from_slice(&self.seq.to_be_bytes());
        b.extend_from_slice(&self.prev);
        put_text(&mut b, self.seq, "workspace", &self.workspace, check_id)?;
        b.push(self.change.kind());
        match &self.change {
            Change::Start(p) | Change::Add(p) => put_person(&mut b, self.seq, p)?,
            Change::Remove(r) | Change::AdminOn(r) | Change::AdminOff(r) => b.extend_from_slice(r),
            Change::CreateCluster(c) => put_text(&mut b, self.seq, "cluster", c, check_cluster)?,
            Change::ClusterAdd(c, r) | Change::ClusterRemove(c, r) => {
                put_text(&mut b, self.seq, "cluster", c, check_cluster)?;
                b.extend_from_slice(r);
            }
            Change::Refresh => {}
            Change::WorkspaceKey(k) => {
                b.extend_from_slice(&k.generation.to_be_bytes());
                b.extend_from_slice(&k.id);
                let want = if k.generation == 1 { 0 } else { LINK_LEN };
                if k.generation == 0 || k.link.len() != want {
                    return Err(refuse(
                        Code::Invalid,
                        self.seq,
                        format!(
                            "a workspace key at generation {} carries a link of {want} bytes",
                            k.generation
                        ),
                    ));
                }
                b.extend_from_slice(&(k.link.len() as u16).to_be_bytes());
                b.extend_from_slice(&k.link);
            }
            Change::Share(x) => {
                b.extend_from_slice(&x.project);
                b.extend_from_slice(&x.generation.to_be_bytes());
                b.extend_from_slice(&x.keys);
                if x.tags.is_empty() || x.tags.len() > MOST_TAGS {
                    return Err(refuse(
                        Code::Invalid,
                        self.seq,
                        format!("a share carries 1–{MOST_TAGS} origin tags"),
                    ));
                }
                b.push(x.tags.len() as u8);
                x.tags.iter().for_each(|t| b.extend_from_slice(t));
            }
            Change::Restrict(p, c) => {
                b.extend_from_slice(p);
                put_text(&mut b, self.seq, "cluster", c, check_cluster)?;
            }
            Change::Open(p) => b.extend_from_slice(p),
            Change::Removal(p, r) | Change::AddOrigin(p, r) => {
                b.extend_from_slice(p);
                b.extend_from_slice(r);
            }
        }
        b.extend_from_slice(&self.time.to_be_bytes());
        b.extend_from_slice(&self.signer.root);
        b.extend_from_slice(&self.signer.device_seq.to_be_bytes());
        b.extend_from_slice(&self.signer.device.0);
        Ok(b)
    }

    /// An entry from its bytes, strictly: see the module doc.
    pub fn decode(bytes: &[u8]) -> Result<Entry, Refusal> {
        let (seq, prev) = link(bytes)?;
        let mut r = Reader {
            b: &bytes[41..],
            seq,
        };
        let workspace = r.text()?;
        let change = match r.u8()? {
            1 => Change::Start(r.person()?),
            2 => Change::Add(r.person()?),
            3 => Change::Remove(r.array()?),
            4 => Change::AdminOn(r.array()?),
            5 => Change::AdminOff(r.array()?),
            6 => Change::CreateCluster(r.text()?),
            7 => Change::ClusterAdd(r.text()?, r.array()?),
            8 => Change::ClusterRemove(r.text()?, r.array()?),
            9 => Change::Refresh,
            10 => {
                let generation = u32::from_be_bytes(r.array()?);
                let id = r.array()?;
                let n = u16::from_be_bytes(r.array()?) as usize;
                Change::WorkspaceKey(KeyEntry {
                    generation,
                    id,
                    link: r.take(n)?.to_vec(),
                })
            }
            11 => {
                let project = r.array()?;
                let generation = u32::from_be_bytes(r.array()?);
                let keys = r.array()?;
                let n = r.u8()? as usize;
                let tags = (0..n).map(|_| r.array()).collect::<Result<_, _>>()?;
                Change::Share(Share {
                    project,
                    generation,
                    keys,
                    tags,
                })
            }
            12 => Change::Restrict(r.array()?, r.text()?),
            13 => Change::Open(r.array()?),
            14 => Change::Removal(r.array()?, r.array()?),
            15 => Change::AddOrigin(r.array()?, r.array()?),
            k if RESERVED_KINDS.contains(&k) => {
                return Err(refuse(
                    Code::Newer,
                    seq,
                    format!("kind {k} is newer than this gruntas reads. Upgrade gruntas"),
                ));
            }
            k => return Err(refuse(Code::Malformed, seq, format!("unknown kind {k}"))),
        };
        let time = u64::from_be_bytes(r.array()?);
        let signer = Signer {
            root: r.array()?,
            device_seq: u64::from_be_bytes(r.array()?),
            device: DeviceId(r.array()?),
        };
        if !r.b.is_empty() {
            return Err(refuse(Code::Malformed, seq, "trailing bytes"));
        }
        let e = Entry {
            seq,
            prev,
            workspace,
            change,
            time,
            signer,
        };
        if e.encode().map_err(|x| Refusal {
            code: Code::Malformed,
            ..x
        })? != bytes
        {
            return Err(refuse(Code::Malformed, seq, "not in canonical form"));
        }
        Ok(e)
    }

    /// The entry signed by `key`, the signer's device's key.
    pub fn sign(&self, key: &SigningKey) -> Result<SignedEntry, Refusal> {
        let bytes = self.encode()?;
        let signature = key.sign(&signed_message(&bytes));
        Ok(SignedEntry { bytes, signature })
    }
}

fn signed_message(bytes: &[u8]) -> Vec<u8> {
    [SIGNATURE_LABEL, bytes].concat()
}

fn check_id(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > ID_MAX || !s.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("must be 1–64 ASCII letters, digits or punctuation");
    }
    Ok(())
}

fn check_name(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > NAME_MAX || s.chars().any(refused_in_name) {
        return Err("must be 1–64 bytes with no control or format characters");
    }
    Ok(())
}

/// A named cluster's name: what `--on cluster:<name>` takes.
pub fn check_cluster(s: &str) -> Result<(), &'static str> {
    let ok = !s.is_empty()
        && s.len() <= CLUSTER_MAX
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !s.starts_with('-');
    if !ok {
        return Err("must be 1–32 of a–z, 0–9 and -, not starting with -");
    }
    if s == DEFAULT_CLUSTER {
        return Err(
            "default is every workspace's own cluster, and no named cluster takes its name",
        );
    }
    Ok(())
}

fn put_text(
    b: &mut Vec<u8>,
    seq: u64,
    what: &str,
    s: &str,
    check: fn(&str) -> Result<(), &'static str>,
) -> Result<(), Refusal> {
    check(s).map_err(|why| refuse(Code::Invalid, seq, format!("its {what} {s:?} {why}")))?;
    b.extend_from_slice(&(s.len() as u16).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
    Ok(())
}

fn put_person(b: &mut Vec<u8>, seq: u64, p: &Person) -> Result<(), Refusal> {
    b.extend_from_slice(&p.root);
    b.extend_from_slice(&p.epoch.to_be_bytes());
    b.extend_from_slice(&p.device_seq.to_be_bytes());
    put_text(b, seq, "user", &p.user, check_id)?;
    put_text(b, seq, "name", &p.name, check_name)
}

struct Reader<'a> {
    b: &'a [u8],
    seq: u64,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Refusal> {
        if self.b.len() < n {
            return Err(refuse(Code::Malformed, self.seq, "the entry is cut short"));
        }
        let (head, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, Refusal> {
        Ok(self.take(1)?[0])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Refusal> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }

    fn text(&mut self) -> Result<String, Refusal> {
        let n = u16::from_be_bytes(self.array()?) as usize;
        let seq = self.seq;
        String::from_utf8(self.take(n)?.to_vec())
            .map_err(|_| refuse(Code::Malformed, seq, "a text field is not UTF-8"))
    }

    fn person(&mut self) -> Result<Person, Refusal> {
        Ok(Person {
            root: self.array()?,
            epoch: u64::from_be_bytes(self.array()?),
            device_seq: u64::from_be_bytes(self.array()?),
            user: self.text()?,
            name: self.text()?,
        })
    }
}

/// A named cluster and its people's roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster {
    pub name: String,
    pub people: Vec<[u8; 32]>,
}

/// A project shared on the list, as its entries leave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedProject {
    /// The project's id, as its share names it.
    pub project: [u8; 32],
    /// The seq of its share entry.
    pub seq: u64,
    /// The workspace key generation its keys are wrapped under.
    pub generation: u32,
    /// Its keys, wrapped under that generation.
    pub keys: [u8; WRAPPED_KEYS_LEN],
    /// Its origins' blinded tags.
    pub tags: Vec<[u8; 32]>,
    /// The named cluster it is restricted to, or None while open.
    pub restricted: Option<String>,
    /// The readers whose removal from it an admin signed, and not re-added
    /// to its cluster since.
    pub removed: Vec<[u8; 32]>,
    /// The seq of the latest entry that restricted it or took a reader away
    /// from it — a removal from its cluster or from the list, a reader's
    /// removal — else of its share: its key must have been made at this
    /// seq or later before anyone writes under it (PJ10, R-PRJ-25).
    pub rotate_after: u64,
    /// The seq at which each person who reads it now last began to — a
    /// cluster add, an open, a person added to the list — for those who
    /// did after its share: a removal they filed before then is stale.
    pub joined: Vec<([u8; 32], u64)>,
}

impl SharedProject {
    /// The seq at which `root` last began to read it: 0 for a reader since
    /// its share.
    pub fn joined_at(&self, root: &[u8; 32]) -> u64 {
        self.joined
            .iter()
            .find(|(r, _)| r == root)
            .map_or(0, |(_, s)| *s)
    }
}

/// A people list verified up to its head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeopleList {
    workspace: String,
    head: Head,
    /// The head entry's time: how fresh the list is.
    time: u64,
    owner: [u8; 32],
    people: Vec<Person>,
    admins: Vec<[u8; 32]>,
    clusters: Vec<Cluster>,
    /// The highest device seq each admin has signed at.
    signed_at: Vec<([u8; 32], u64)>,
    /// The workspace key's generations, oldest first.
    workspace_keys: Vec<KeyEntry>,
    /// Whether a person was removed from the list since its current
    /// workspace key generation: the next must be made before anything is
    /// shared again (WSROT).
    workspace_key_due: bool,
    /// The projects shared, in the order they were.
    projects: Vec<SharedProject>,
}

impl PeopleList {
    /// Verifies a whole list from seq 0 against the signers' verified device
    /// lists (`chains`, found by root). With a pin it must reach the pin's
    /// seq and hold the pinned hash there. It must be `workspace`'s, the
    /// one the reader asked for, so another workspace's genuine list is
    /// refused. Without a pin, entry 0 is trusted on first use (D7): only
    /// the device that starts a list reads one unpinned; every other reader
    /// is handed a pin by an admin's device or its own person's (R-CLU-2).
    pub fn verify(
        entries: &[SignedEntry],
        pin: Option<Head>,
        chains: &[Chain],
        workspace: &str,
    ) -> Result<PeopleList, Refusal> {
        let (first, rest) = entries.split_first().ok_or_else(|| Refusal {
            code: Code::Malformed,
            message: "the people list is empty".into(),
        })?;
        if let Some(p) = pin
            && (entries.len() as u64) <= p.seq
        {
            return Err(Refusal {
                code: Code::Rollback,
                message: format!(
                    "the people list ends at entry {}, older than entry {} this machine last verified. The server sent an old list",
                    entries.len() - 1,
                    p.seq
                ),
            });
        }
        let mut list = PeopleList::genesis(first, chains)?;
        if list.workspace != workspace {
            return Err(refuse(
                Code::Unchained,
                0,
                format!(
                    "it is workspace {:?}'s list, not {workspace:?}'s",
                    list.workspace
                ),
            ));
        }
        list.check_pin(pin)?;
        for e in rest {
            list = list.extend(e, chains)?;
            list.check_pin(pin)?;
        }
        Ok(list)
    }

    fn check_pin(&self, pin: Option<Head>) -> Result<(), Refusal> {
        match pin {
            Some(p) if p.seq == self.head.seq && p.hash != self.head.hash => Err(refuse(
                Code::Fork,
                p.seq,
                "it is not the entry this machine pinned, so the list forked",
            )),
            _ => Ok(()),
        }
    }

    fn genesis(entry: &SignedEntry, chains: &[Chain]) -> Result<PeopleList, Refusal> {
        let e = Entry::decode(&entry.bytes)?;
        let Change::Start(person) = &e.change else {
            return Err(refuse(
                if e.seq == 0 {
                    Code::Invalid
                } else {
                    Code::Unchained
                },
                e.seq,
                "the list must begin with a start entry at 0",
            ));
        };
        if e.seq != 0 || e.prev != [0; 32] {
            return Err(refuse(
                Code::Unchained,
                e.seq,
                "the list must begin at entry 0",
            ));
        }
        if e.signer.root != person.root {
            return Err(refuse(
                Code::NotAdmin,
                0,
                "entry 0 is signed by someone other than the person it names",
            ));
        }
        let mut list = PeopleList {
            workspace: e.workspace.clone(),
            head: Head {
                seq: 0,
                hash: entry.hash(),
            },
            time: e.time,
            owner: person.root,
            people: Vec::new(),
            admins: Vec::new(),
            clusters: Vec::new(),
            signed_at: Vec::new(),
            workspace_keys: Vec::new(),
            workspace_key_due: false,
            projects: Vec::new(),
        };
        list.floor(person);
        list.check_signature(&e, entry, chains)?;
        list.people.push(person.clone());
        list.admins.push(person.root);
        Ok(list)
    }

    /// The list with one more entry, verified onto it.
    pub fn extend(&self, entry: &SignedEntry, chains: &[Chain]) -> Result<PeopleList, Refusal> {
        let e = Entry::decode(&entry.bytes)?;
        if Some(e.seq) != self.head.seq.checked_add(1) {
            return Err(refuse(
                Code::Unchained,
                e.seq,
                format!("it does not follow entry {}", self.head.seq),
            ));
        }
        if e.prev != self.head.hash {
            return Err(refuse(
                Code::Unchained,
                e.seq,
                format!(
                    "it does not extend entry {} as this machine verified it, so the list forked",
                    self.head.seq
                ),
            ));
        }
        if e.workspace != self.workspace {
            return Err(refuse(
                Code::Unchained,
                e.seq,
                format!(
                    "it is about workspace {:?}, not {:?}",
                    e.workspace, self.workspace
                ),
            ));
        }
        if !self.is_admin(&e.signer.root) {
            return Err(refuse(
                Code::NotAdmin,
                e.seq,
                "its signer is not an admin on the list",
            ));
        }
        let about_an_admin = matches!(&e.change, Change::Remove(r) if self.is_admin(r));
        if (about_an_admin || matches!(e.change, Change::AdminOn(_) | Change::AdminOff(_)))
            && e.signer.root != self.owner
        {
            return Err(refuse(
                Code::NotAdmin,
                e.seq,
                "only the owner makes, unmakes or removes an admin",
            ));
        }
        let mut next = self.clone();
        next.check_signature(&e, entry, chains)?;
        next.apply(&e)?;
        next.head = Head {
            seq: e.seq,
            hash: entry.hash(),
        };
        next.time = e.time;
        Ok(next)
    }

    /// The signer's device on their verified device list at the seq the
    /// entry names, that seq never below one the same admin signed at, and
    /// the signature. Records the seq.
    fn check_signature(
        &mut self,
        e: &Entry,
        entry: &SignedEntry,
        chains: &[Chain],
    ) -> Result<(), Refusal> {
        let s = e.signer;
        let chain = chains.iter().find(|c| c.root() == s.root).ok_or_else(|| {
            refuse(
                Code::UnknownSigner,
                e.seq,
                "its signer's device list is not one this device has verified",
            )
        })?;
        let at = self.signed_at.iter().position(|(r, _)| *r == s.root);
        if at.is_some_and(|i| self.signed_at[i].1 > s.device_seq) {
            return Err(refuse(
                Code::UnknownSigner,
                e.seq,
                "it is signed at an older device list than its signer signed at before",
            ));
        }
        let key = chain.signer_at(s.device, s.device_seq).ok_or_else(|| refuse(Code::UnknownSigner, e.seq, "its signing device is not a machine on its signer's device list at the seq it names"))?;
        key.verify(&signed_message(&entry.bytes), &entry.signature)
            .map_err(|_| refuse(Code::BadSignature, e.seq, "its signature does not verify"))?;
        match at {
            Some(i) => self.signed_at[i].1 = s.device_seq,
            None => self.signed_at.push((s.root, s.device_seq)),
        }
        Ok(())
    }

    fn apply(&mut self, e: &Entry) -> Result<(), Refusal> {
        // Who reads each project before the change: one who doesn't after
        // it was taken away, and its key must be made again.
        let before: Vec<Vec<[u8; 32]>> = self
            .projects
            .iter()
            .map(|p| self.readers(&p.project).iter().map(|x| x.root).collect())
            .collect();
        self.change(e)?;
        for (i, was) in before.into_iter().enumerate() {
            let id = self.projects[i].project;
            // A restriction always: generation 1 is wrapped under the
            // workspace key, which every newcomer to the list is handed.
            if was.iter().any(|r| !self.reads(r, &id))
                || matches!(&e.change, Change::Restrict(p, _) if *p == id)
            {
                self.projects[i].rotate_after = e.seq;
            }
            let now: Vec<[u8; 32]> = self
                .readers(&id)
                .iter()
                .map(|x| x.root)
                .filter(|r| !was.contains(r))
                .collect();
            let p = &mut self.projects[i];
            p.joined.retain(|(r, _)| !now.contains(r));
            p.joined.extend(now.into_iter().map(|r| (r, e.seq)));
        }
        Ok(())
    }

    fn change(&mut self, e: &Entry) -> Result<(), Refusal> {
        let bad = |why: &str| refuse(Code::Invalid, e.seq, why);
        match &e.change {
            Change::Start(_) => return Err(bad("only entry 0 starts a list")),
            Change::Add(p) => {
                if self.person(&p.root).is_some() {
                    return Err(bad("it adds a person already on the list"));
                }
                if self.people.iter().any(|x| x.user == p.user) {
                    return Err(bad("it adds a registry user already on the list"));
                }
                self.floor(p);
                self.people.push(p.clone());
            }
            Change::Remove(r) => {
                self.on_list(r)
                    .map_err(|_| bad("it removes a person not on the list"))?;
                if *r == self.owner {
                    return Err(bad("the owner is never removed"));
                }
                self.people.retain(|p| p.root != *r);
                self.admins.retain(|a| a != r);
                // They may hold every generation made so far.
                self.workspace_key_due |= !self.workspace_keys.is_empty();
                self.clusters
                    .iter_mut()
                    .for_each(|c| c.people.retain(|p| p != r));
            }
            Change::AdminOn(r) => {
                self.on_list(r)
                    .map_err(|_| bad("it makes an admin of a person not on the list"))?;
                if self.is_admin(r) {
                    return Err(bad("they are already an admin"));
                }
                self.admins.push(*r);
            }
            Change::AdminOff(r) => {
                if !self.is_admin(r) {
                    return Err(bad("they are not an admin"));
                }
                if *r == self.owner {
                    return Err(bad("the owner is always an admin"));
                }
                self.admins.retain(|a| a != r);
            }
            Change::CreateCluster(c) => {
                if self.cluster(c).is_some() {
                    return Err(bad("the cluster exists"));
                }
                self.clusters.push(Cluster {
                    name: c.clone(),
                    people: Vec::new(),
                });
            }
            Change::ClusterAdd(c, r) => {
                self.on_list(r)
                    .map_err(|_| bad("it adds a person not on the list to a cluster"))?;
                let cluster = self
                    .clusters
                    .iter_mut()
                    .find(|x| x.name == *c)
                    .ok_or_else(|| bad("no such cluster"))?;
                if cluster.people.contains(r) {
                    return Err(bad("they are already in the cluster"));
                }
                cluster.people.push(*r);
                // An admin adding them back to the cluster is the only way
                // back into a project they left (D30).
                self.projects
                    .iter_mut()
                    .filter(|p| p.restricted.as_deref() == Some(c.as_str()))
                    .for_each(|p| p.removed.retain(|x| x != r));
            }
            Change::ClusterRemove(c, r) => {
                let cluster = self
                    .clusters
                    .iter_mut()
                    .find(|x| x.name == *c)
                    .ok_or_else(|| bad("no such cluster"))?;
                if !cluster.people.contains(r) {
                    return Err(bad("they are not in the cluster"));
                }
                cluster.people.retain(|p| p != r);
            }
            Change::Refresh => {}
            Change::WorkspaceKey(k) => {
                let next = self
                    .workspace_keys
                    .last()
                    .map_or(1, |l| l.generation.saturating_add(1));
                if k.generation != next {
                    return Err(bad("a workspace key must be the generation after the last"));
                }
                if self.workspace_keys.iter().any(|l| l.id == k.id) {
                    return Err(bad("it repeats a workspace key's id"));
                }
                self.workspace_keys.push(k.clone());
                self.workspace_key_due = false;
            }
            Change::Share(x) => {
                if self.workspace_keys.last().map(|k| k.generation) != Some(x.generation) {
                    return Err(bad(
                        "a share's keys must be wrapped under the current workspace key",
                    ));
                }
                if self.workspace_key_due {
                    return Err(bad(
                        "a share after a person's removal must wait for the workspace key's next generation",
                    ));
                }
                if self.project(&x.project).is_some() {
                    return Err(bad("the project is shared already"));
                }
                let mut seen = Vec::with_capacity(x.tags.len());
                for t in &x.tags {
                    if seen.contains(&t) || self.shared_as(t).is_some() {
                        return Err(bad("an origin it shares is shared already"));
                    }
                    seen.push(t);
                }
                self.projects.push(SharedProject {
                    project: x.project,
                    seq: e.seq,
                    generation: x.generation,
                    keys: x.keys,
                    tags: x.tags.clone(),
                    restricted: None,
                    removed: Vec::new(),
                    rotate_after: e.seq,
                    joined: Vec::new(),
                });
            }
            Change::Restrict(p, c) => {
                if self.cluster(c).is_none() {
                    return Err(bad("no such cluster"));
                }
                let project = self
                    .projects
                    .iter_mut()
                    .find(|x| x.project == *p)
                    .ok_or_else(|| bad("the project is not shared"))?;
                if project.restricted.as_deref() == Some(c.as_str()) {
                    return Err(bad("the project is restricted to that cluster already"));
                }
                // A restriction starts with no one taken away: whoever was
                // removed under an earlier one is back to their cluster.
                if project.restricted.is_none() {
                    project.removed.clear();
                }
                project.restricted = Some(c.clone());
            }
            Change::Open(p) => {
                let project = self
                    .projects
                    .iter_mut()
                    .find(|x| x.project == *p)
                    .ok_or_else(|| bad("the project is not shared"))?;
                if project.restricted.take().is_none() {
                    return Err(bad("the project is open already"));
                }
            }
            Change::Removal(p, r) => {
                if self.person(r).is_none() {
                    return Err(bad("it removes a person not on the list from a project"));
                }
                let project = self
                    .projects
                    .iter_mut()
                    .find(|x| x.project == *p)
                    .ok_or_else(|| bad("the project is not shared"))?;
                if project.removed.contains(r) {
                    return Err(bad("they are removed from the project already"));
                }
                project.removed.push(*r);
            }
            Change::AddOrigin(p, t) => {
                if self.shared_as(t).is_some() {
                    return Err(bad("an origin it shares is shared already"));
                }
                let project = self
                    .projects
                    .iter_mut()
                    .find(|x| x.project == *p)
                    .ok_or_else(|| bad("the project is not shared"))?;
                if project.tags.len() >= MOST_TAGS {
                    return Err(bad("a shared project has at most 16 origins"));
                }
                project.tags.push(*t);
            }
        }
        Ok(())
    }

    /// Raises `p`'s device seq floor to the one their entry names.
    fn floor(&mut self, p: &Person) {
        match self.signed_at.iter_mut().find(|(r, _)| *r == p.root) {
            Some(at) => at.1 = at.1.max(p.device_seq),
            None => self.signed_at.push((p.root, p.device_seq)),
        }
    }

    fn on_list(&self, root: &[u8; 32]) -> Result<&Person, ()> {
        self.person(root).ok_or(())
    }

    /// The next entry after this head, unsigned.
    pub fn next_entry(&self, change: Change, signer: Signer, time: u64) -> Entry {
        Entry {
            seq: self.head.seq + 1,
            prev: self.head.hash,
            workspace: self.workspace.clone(),
            change,
            time,
            signer,
        }
    }

    /// Entry 0 of a new list for `workspace`: `me`, owner and admin, signed
    /// by `device` of my device list `chain`, at its head.
    pub fn start(
        workspace: &str,
        me: Person,
        chain: &Chain,
        device: DeviceId,
        key: &SigningKey,
        time: u64,
    ) -> Result<(PeopleList, SignedEntry), Refusal> {
        let signer = Signer {
            root: me.root,
            device_seq: chain.head().seq,
            device,
        };
        let entry = Entry {
            seq: 0,
            prev: [0; 32],
            workspace: workspace.into(),
            change: Change::Start(me),
            time,
            signer,
        }
        .sign(key)?;
        let list = PeopleList::genesis(&entry, std::slice::from_ref(chain))?;
        Ok((list, entry))
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The head to pin.
    pub fn head(&self) -> Head {
        self.head
    }

    /// The head entry's time, in Unix seconds.
    pub fn time(&self) -> u64 {
        self.time
    }

    /// Whether the head is more than `STALE_AFTER` old at `now` (Unix
    /// seconds), or dated more than `CLOCK_SKEW` ahead of it, so a head
    /// signed far into the future never stays fresh: a machine then takes
    /// no teammate's work (R-CLU-4).
    pub fn stale(&self, now: u64) -> bool {
        now.saturating_sub(self.time) > STALE_AFTER || self.time > now.saturating_add(CLOCK_SKEW)
    }

    /// Entry 0's person.
    pub fn owner(&self) -> &[u8; 32] {
        &self.owner
    }

    pub fn people(&self) -> &[Person] {
        &self.people
    }

    pub fn person(&self, root: &[u8; 32]) -> Option<&Person> {
        self.people.iter().find(|p| p.root == *root)
    }

    pub fn is_admin(&self, root: &[u8; 32]) -> bool {
        self.admins.contains(root)
    }

    pub fn admins(&self) -> &[[u8; 32]] {
        &self.admins
    }

    /// The named clusters, in the order they were made.
    pub fn clusters(&self) -> &[Cluster] {
        &self.clusters
    }

    pub fn cluster(&self, name: &str) -> Option<&Cluster> {
        self.clusters.iter().find(|c| c.name == name)
    }

    /// The workspace key's generations, oldest first.
    pub fn workspace_keys(&self) -> &[KeyEntry] {
        &self.workspace_keys
    }

    /// The workspace key's current generation, if it has one.
    pub fn workspace_key(&self) -> Option<&KeyEntry> {
        self.workspace_keys.last()
    }

    /// Whether a person was removed from the list since the workspace
    /// key's current generation was made: an admin's device makes the next
    /// one, and nothing is shared until it does (WSROT).
    pub fn workspace_key_due(&self) -> bool {
        self.workspace_key_due
    }

    /// The projects shared, in the order they were.
    pub fn projects(&self) -> &[SharedProject] {
        &self.projects
    }

    pub fn project(&self, id: &[u8; 32]) -> Option<&SharedProject> {
        self.projects.iter().find(|p| p.project == *id)
    }

    /// The shared project one of whose origins has the tag `tag`.
    pub fn shared_as(&self, tag: &[u8; 32]) -> Option<&SharedProject> {
        self.projects.iter().find(|p| p.tags.contains(tag))
    }

    /// Who reads shared project `project` (D25, D30): while it is
    /// restricted, its cluster's people; while open, everyone on the list;
    /// either way but those whose removal from it an admin signed. Nobody
    /// when it is not shared.
    pub fn readers(&self, project: &[u8; 32]) -> Vec<&Person> {
        let Some(p) = self.project(project) else {
            return Vec::new();
        };
        // Open is everyone's: a removal counts only while it is restricted.
        self.people
            .iter()
            .filter(|x| {
                p.restricted
                    .as_deref()
                    .is_none_or(|c| !p.removed.contains(&x.root) && self.in_cluster(&x.root, c))
            })
            .collect()
    }

    /// Whether `root` reads shared project `project` (`readers`).
    pub fn reads(&self, root: &[u8; 32], project: &[u8; 32]) -> bool {
        self.readers(project).iter().any(|x| x.root == *root)
    }

    /// Whether `root` is in cluster `name`: for `default`, whether they are
    /// on the list at all.
    pub fn in_cluster(&self, root: &[u8; 32], name: &str) -> bool {
        if name == DEFAULT_CLUSTER {
            return self.person(root).is_some();
        }
        self.cluster(name).is_some_and(|c| c.people.contains(root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_names() {
        assert!(check_cluster("design").is_ok());
        assert!(check_cluster("team-2").is_ok());
        for bad in ["", "default", "-x", "Design", "a b", &"x".repeat(33)] {
            assert!(check_cluster(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn link_reads_the_header_only() {
        let e = Entry {
            seq: 5,
            prev: [7; 32],
            workspace: "ws".into(),
            change: Change::Refresh,
            time: 1,
            signer: Signer {
                root: [1; 32],
                device_seq: 0,
                device: DeviceId([2; 16]),
            },
        };
        assert_eq!(link(&e.encode().unwrap()).unwrap(), (5, [7; 32]));
        assert_eq!(link(&[1, 2]).unwrap_err().code, Code::Malformed);
    }
}
