//! Artifact revisions' ledger (the artifact-revisions spec, D5, D6,
//! R-REV-1 to R-REV-6): each chain of revisions keeps an append-only list
//! of entries, each committing to the one before it, signed by the
//! registry with an Ed25519 ledger key, exported as JSON and verified here,
//! offline, by anyone.
//!
//! **An entry's bytes**, big-endian, every field fixed or length-prefixed:
//!
//! | field | size | value |
//! |---|---|---|
//! | label | 19 | `gruntas/revision/v1` |
//! | version | 1 | 1 |
//! | chain | 1 + n | the chain's id, ASCII letters, digits, `_` and `-`, 1–64 bytes |
//! | n | 4 | the revision's number, from 1 |
//! | prev | 32 | the previous entry's hash; zeros at n = 1 |
//! | content | 32 | SHA-256 of the revision's bytes |
//! | metadata | 32 | the metadata digest, below |
//! | created | 8 | Unix seconds, the registry's clock; informational |
//!
//! A reader decodes strictly and re-encodes, refusing anything that does
//! not come back byte for byte, so an entry has one encoding. The entry's
//! hash is SHA-256 over its bytes; the registry signs
//! `"gruntas/revision/v1" ‖ hash` with Ed25519 under a ledger key, and the
//! signature and the key's id travel beside the bytes, not in them.
//!
//! **The metadata digest** is SHA-256 over `gruntas/revision-metadata/v1`
//! then the note, filename, content type (each `u16` length ‖ UTF-8), the
//! byte size (`u64`), the run's slug (`u16` length ‖ UTF-8, empty for
//! none) and the production record: a count (`u16`), then each key and
//! value (`u16` length ‖ UTF-8 each), keys strictly ascending by their
//! bytes. Erasing a note or the bytes never changes a stored digest: a
//! tombstone keeps its entry whole and carries neither.
//!
//! **A ledger key's id** is `lk_` and the hex of the first 8 bytes of
//! SHA-256(`gruntas/ledger-key-id/v1` ‖ public key), so an id never names
//! two keys. The CLI trusts only the keys pinned in its release
//! (`pinned`); an entry under any other id is refused `unknown_key`.
//!
//! What the verifier refuses, each with a reason code the corpus
//! (`tests/revision_ledger_corpus.rs`) fixes: an empty or overlong ledger,
//! a malformed or unknown-version entry, an export whose fields, hash or
//! chain disagree with its bytes, a gap or repeat in n, a previous-hash
//! mismatch, an unknown key id, a bad signature, a tombstone carrying a
//! note, a link or bytes, metadata or bytes that do not match their
//! digests, and a ledger older than or forking from a head this machine
//! has seen.

use crate::e2e::{hex, unhex};
use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const LABEL: &[u8] = b"gruntas/revision/v1";
pub const METADATA_LABEL: &[u8] = b"gruntas/revision-metadata/v1";
pub const KEY_ID_LABEL: &[u8] = b"gruntas/ledger-key-id/v1";
/// The export's `format`, so a reader can tell a ledger from any other JSON.
pub const EXPORT_FORMAT: &str = "gruntas/revision-ledger/v1";
pub const VERSION: u8 = 1;
/// The most revisions a chain holds (D12, R-REV-14).
pub const MAX_REVISIONS: usize = 1000;

/// The production registry's ledger public keys, pinned in this release
/// (D6). A key is added here in the release before the registry signs with
/// it (R-REV-16). Empty until the registry mints its first.
pub const PRODUCTION_KEYS: &[[u8; 32]] = &[];

/// The stand-in registry's ledger key seed (gruntas-devregistry), and the
/// corpus's. Public, so anything it signs proves nothing: a release trusts
/// it only against a development registry (`pinned(true)`).
pub const DEV_SEED: [u8; 32] = [0x1d; 32];

/// Why a ledger was refused: a reason code, and the revision number it was
/// refused at (`None` for the ledger as a whole).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub n: Option<u32>,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.n {
            Some(n) => write!(f, "{} (v{n}): {}", self.code, self.message),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

impl std::error::Error for Refused {}

fn refuse(code: &'static str, n: Option<u32>, message: impl Into<String>) -> Refused {
    Refused {
        code,
        n,
        message: message.into(),
    }
}

/// One ledger entry, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub chain: String,
    pub n: u32,
    pub prev: [u8; 32],
    pub content: [u8; 32],
    pub metadata: [u8; 32],
    pub created: u64,
}

fn chain_ok(c: &str) -> bool {
    (1..=64).contains(&c.len())
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Entry {
    /// The entry's bytes. Refuses a chain id or n the layout cannot hold.
    pub fn encode(&self) -> Result<Vec<u8>, Refused> {
        if !chain_ok(&self.chain) {
            return Err(refuse(
                "malformed",
                Some(self.n),
                "the chain id is not 1–64 ASCII letters, digits, _ or -",
            ));
        }
        if self.n == 0 {
            return Err(refuse(
                "malformed",
                Some(0),
                "revisions are numbered from 1",
            ));
        }
        let mut b = Vec::with_capacity(LABEL.len() + 2 + self.chain.len() + 4 + 96 + 8);
        b.extend_from_slice(LABEL);
        b.push(VERSION);
        b.push(self.chain.len() as u8);
        b.extend_from_slice(self.chain.as_bytes());
        b.extend_from_slice(&self.n.to_be_bytes());
        b.extend_from_slice(&self.prev);
        b.extend_from_slice(&self.content);
        b.extend_from_slice(&self.metadata);
        b.extend_from_slice(&self.created.to_be_bytes());
        Ok(b)
    }

    /// Reads an entry strictly: its one encoding or nothing.
    pub fn decode(b: &[u8]) -> Result<Entry, Refused> {
        let bad = |m: &str| refuse("malformed", None, m);
        let rest = b
            .strip_prefix(LABEL)
            .ok_or_else(|| bad("the entry does not start with gruntas/revision/v1"))?;
        let (&version, rest) = rest
            .split_first()
            .ok_or_else(|| bad("the entry is cut short"))?;
        if version != VERSION {
            return Err(refuse(
                "unknown_version",
                None,
                format!(
                    "the entry is version {version}, which this gruntas does not read — upgrade gruntas"
                ),
            ));
        }
        let (&len, rest) = rest
            .split_first()
            .ok_or_else(|| bad("the entry is cut short"))?;
        let len = usize::from(len);
        if rest.len() != len + 4 + 96 + 8 {
            return Err(bad("the entry is not its layout's length"));
        }
        let chain = std::str::from_utf8(&rest[..len])
            .map_err(|_| bad("the chain id is not ASCII"))?
            .to_owned();
        let rest = &rest[len..];
        let arr = |at: usize| -> [u8; 32] { rest[at..at + 32].try_into().expect("32 bytes") };
        let e = Entry {
            chain,
            n: u32::from_be_bytes(rest[..4].try_into().expect("4 bytes")),
            prev: arr(4),
            content: arr(36),
            metadata: arr(68),
            created: u64::from_be_bytes(rest[100..108].try_into().expect("8 bytes")),
        };
        if e.encode().ok().as_deref() != Some(b) {
            return Err(bad("the entry is not in canonical form"));
        }
        Ok(e)
    }
}

/// SHA-256 over an entry's bytes: what the next entry's `prev`, a head and
/// the signature commit to.
pub fn entry_hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// SHA-256 of a revision's bytes, as its entry's `content` holds it.
pub fn content_digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// What the metadata digest covers (R-REV-2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub note: String,
    pub filename: String,
    pub content_type: String,
    pub byte_size: u64,
    /// The run's slug, empty for none.
    pub run: String,
    /// The production record: commit, agent, model and the like.
    pub record: BTreeMap<String, String>,
}

fn put_str(b: &mut Vec<u8>, s: &str) -> Result<(), Refused> {
    let len = u16::try_from(s.len()).map_err(|_| {
        refuse(
            "malformed",
            None,
            "a metadata field is longer than 65,535 bytes",
        )
    })?;
    b.extend_from_slice(&len.to_be_bytes());
    b.extend_from_slice(s.as_bytes());
    Ok(())
}

impl Metadata {
    /// The canonical encoding the digest is taken over.
    pub fn encode(&self) -> Result<Vec<u8>, Refused> {
        let mut b = METADATA_LABEL.to_vec();
        put_str(&mut b, &self.note)?;
        put_str(&mut b, &self.filename)?;
        put_str(&mut b, &self.content_type)?;
        b.extend_from_slice(&self.byte_size.to_be_bytes());
        put_str(&mut b, &self.run)?;
        let count = u16::try_from(self.record.len()).map_err(|_| {
            refuse(
                "malformed",
                None,
                "the production record has too many fields",
            )
        })?;
        b.extend_from_slice(&count.to_be_bytes());
        // A BTreeMap of Strings iterates in byte order: strictly ascending.
        for (k, v) in &self.record {
            put_str(&mut b, k)?;
            put_str(&mut b, v)?;
        }
        Ok(b)
    }

    pub fn digest(&self) -> Result<[u8; 32], Refused> {
        Ok(Sha256::digest(self.encode()?).into())
    }

    /// The export's `metadata` object: everything but the note, which the
    /// export carries on its own.
    pub fn to_json(&self) -> Value {
        json!({ "filename": self.filename, "content_type": self.content_type, "byte_size": self.byte_size, "run": self.run, "record": self.record })
    }

    fn from_json(note: String, v: &Value) -> Option<Metadata> {
        let s = |k: &str| v.get(k)?.as_str().map(str::to_owned);
        let record = v
            .get("record")?
            .as_object()?
            .iter()
            .map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect::<Option<_>>()?;
        Some(Metadata {
            note,
            filename: s("filename")?,
            content_type: s("content_type")?,
            byte_size: v.get("byte_size")?.as_u64()?,
            run: s("run")?,
            record,
        })
    }
}

/// A ledger public key and its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerKey {
    pub id: String,
    pub public: [u8; 32],
}

/// A ledger key's id, derived from the key, so it can never disagree with
/// what it names.
pub fn key_id(public: &[u8; 32]) -> String {
    let h = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(public)
        .finalize();
    format!("lk_{}", hex(&h[..8]))
}

impl LedgerKey {
    pub fn new(public: [u8; 32]) -> LedgerKey {
        LedgerKey {
            id: key_id(&public),
            public,
        }
    }
}

/// The keys this release trusts: the production registry's, and the
/// stand-in's too when `development` (a registry that is not production).
pub fn pinned(development: bool) -> Vec<LedgerKey> {
    let mut keys: Vec<LedgerKey> = PRODUCTION_KEYS
        .iter()
        .copied()
        .map(LedgerKey::new)
        .collect();
    if development {
        keys.push(Signer::from_seed(&DEV_SEED).key());
    }
    keys
}

/// The registry's side: signs entries under a ledger key. For the stand-in
/// registry and the corpus; the registry signs its own in Ruby, to the same
/// bytes.
pub struct Signer(SigningKey);

impl Signer {
    pub fn from_seed(seed: &[u8; 32]) -> Signer {
        Signer(SigningKey::from_bytes(seed))
    }

    pub fn key(&self) -> LedgerKey {
        LedgerKey::new(self.0.verifying_key().to_bytes())
    }

    pub fn sign(&self, entry: &Entry) -> Result<SignedEntry, Refused> {
        let bytes = entry.encode()?;
        let signature = self
            .0
            .sign(&[LABEL, &entry_hash(&bytes)].concat())
            .to_bytes();
        Ok(SignedEntry {
            bytes,
            key_id: self.key().id,
            signature,
        })
    }
}

/// An entry's bytes, with the signature and key id beside them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedEntry {
    pub bytes: Vec<u8>,
    pub key_id: String,
    pub signature: [u8; 64],
}

impl SignedEntry {
    pub fn hash(&self) -> [u8; 32] {
        entry_hash(&self.bytes)
    }
}

/// A chain's head as a machine remembers it (R-REV-35).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub n: u32,
    pub hash: [u8; 32],
}

/// One revision in an export: its entry, and what the registry says beside
/// it. `bytes` is never in the export: a verifier that fetched the
/// revision's bytes puts them here to have their digest checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub signed: SignedEntry,
    pub slug: String,
    /// When it was tombstoned, RFC 3339; `None` while it stands.
    pub deleted_at: Option<String>,
    /// The note and the rest of the metadata, absent on a tombstone.
    pub metadata: Option<Metadata>,
    /// The byte URL, absent on a tombstone.
    pub url: Option<String>,
    pub bytes: Option<Vec<u8>>,
}

/// A chain's ledger as `GET /v1/artifacts/:slug/revisions` serves it and
/// `gruntas history --json` exports it (R-REV-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    pub chain: String,
    pub visibility: String,
    pub revisions: Vec<Revision>,
}

/// What a verified ledger says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub chain: String,
    pub head: Head,
    pub revisions: usize,
    pub tombstones: usize,
    /// The ledger keys that signed it, each once, in order of first use.
    pub key_ids: Vec<String>,
}

fn hex32(v: &Value) -> Option<[u8; 32]> {
    unhex(v.as_str()?)?.try_into().ok()
}

impl Revision {
    fn to_json(&self) -> Value {
        let e = Entry::decode(&self.signed.bytes).ok();
        let mut m = Map::new();
        m.insert("n".into(), json!(e.as_ref().map(|e| e.n)));
        m.insert("slug".into(), json!(self.slug));
        m.insert("entry".into(), json!(hex(&self.signed.bytes)));
        m.insert("hash".into(), json!(hex(&self.signed.hash())));
        m.insert("signature".into(), json!(hex(&self.signed.signature)));
        m.insert("key_id".into(), json!(self.signed.key_id));
        if let Some(e) = &e {
            m.insert("chain".into(), json!(e.chain));
            m.insert("prev".into(), json!(hex(&e.prev)));
            m.insert("sha256".into(), json!(hex(&e.content)));
            m.insert("metadata_digest".into(), json!(hex(&e.metadata)));
            m.insert("created_at".into(), json!(e.created));
        }
        m.insert("deleted_at".into(), json!(self.deleted_at));
        if let Some(md) = &self.metadata {
            m.insert("note".into(), json!(md.note));
            m.insert("metadata".into(), md.to_json());
        }
        if let Some(u) = &self.url {
            m.insert("url".into(), json!(u));
        }
        Value::Object(m)
    }

    /// One export entry, checked against its own bytes: the decoded fields
    /// and the hash an export shows are the bytes' or it is refused.
    fn from_json(v: &Value, at: u32) -> Result<Revision, Refused> {
        let bad = |m: &str| refuse("malformed", Some(at), m);
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        let bytes = s("entry")
            .and_then(unhex)
            .ok_or_else(|| bad("the entry is not hex"))?;
        let e = Entry::decode(&bytes).map_err(|r| Refused { n: Some(at), ..r })?;
        let signature = s("signature")
            .and_then(unhex)
            .and_then(|b| <[u8; 64]>::try_from(b).ok())
            .ok_or_else(|| bad("the signature is not 64 bytes of hex"))?;
        let signed = SignedEntry {
            bytes,
            key_id: s("key_id")
                .ok_or_else(|| bad("the key id is missing"))?
                .to_owned(),
            signature,
        };
        if v.get("hash").and_then(hex32) != Some(signed.hash()) {
            return Err(refuse(
                "hash_mismatch",
                Some(at),
                "the hash shown is not the entry's",
            ));
        }
        let shown = (
            v.get("n").and_then(Value::as_u64),
            s("chain"),
            v.get("prev").and_then(hex32),
            v.get("sha256").and_then(hex32),
            v.get("metadata_digest").and_then(hex32),
            v.get("created_at").and_then(Value::as_u64),
        );
        if shown
            != (
                Some(u64::from(e.n)),
                Some(e.chain.as_str()),
                Some(e.prev),
                Some(e.content),
                Some(e.metadata),
                Some(e.created),
            )
        {
            return Err(refuse(
                "fields_mismatch",
                Some(at),
                "the fields shown are not the entry's",
            ));
        }
        let deleted_at = match v.get("deleted_at") {
            None | Some(Value::Null) => None,
            Some(Value::String(t)) => Some(t.clone()),
            Some(_) => return Err(bad("deleted_at is not a time")),
        };
        let note = match v.get("note") {
            None => None,
            Some(Value::String(n)) => Some(n.clone()),
            Some(_) => return Err(bad("the note is not a string")),
        };
        let url = match v.get("url") {
            None => None,
            Some(Value::String(u)) => Some(u.clone()),
            Some(_) => return Err(bad("the url is not a string")),
        };
        let metadata = match (note, v.get("metadata")) {
            (None, None) => None,
            (Some(note), Some(m)) => {
                Some(Metadata::from_json(note, m).ok_or_else(|| bad("the metadata is malformed"))?)
            }
            // A note alone: a tombstone carrying one, refused as such by
            // `verify`; on a standing revision, half its metadata.
            (Some(note), None) if v.get("deleted_at").is_some_and(|d| !d.is_null()) => {
                Some(Metadata {
                    note,
                    ..Metadata::default()
                })
            }
            (Some(_), None) => return Err(bad("the note has no metadata beside it")),
            (None, Some(_)) => return Err(bad("the metadata has no note")),
        };
        Ok(Revision {
            signed,
            slug: s("slug")
                .ok_or_else(|| bad("the slug is missing"))?
                .to_owned(),
            deleted_at,
            metadata,
            url,
            bytes: None,
        })
    }
}

impl Ledger {
    pub fn to_json(&self) -> Value {
        json!({
            "format": EXPORT_FORMAT,
            "chain": self.chain,
            "visibility": self.visibility,
            "revisions": self.revisions.iter().map(Revision::to_json).collect::<Vec<_>>(),
        })
    }

    /// Reads an export. Each entry's shown fields and hash are checked
    /// against its bytes here; everything else is `verify`'s.
    pub fn from_json(v: &Value) -> Result<Ledger, Refused> {
        let bad = |m: &str| refuse("malformed", None, m);
        if v.get("format").and_then(Value::as_str) != Some(EXPORT_FORMAT) {
            return Err(bad("this is not a gruntas/revision-ledger/v1 export"));
        }
        let list = v
            .get("revisions")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("the export has no revisions"))?;
        if list.len() > MAX_REVISIONS {
            return Err(refuse(
                "too_long",
                None,
                format!(
                    "the ledger has {} revisions, more than a chain holds ({MAX_REVISIONS})",
                    list.len()
                ),
            ));
        }
        let revisions = list
            .iter()
            .zip(1u32..)
            .map(|(r, at)| Revision::from_json(r, at))
            .collect::<Result<_, _>>()?;
        Ok(Ledger {
            chain: v
                .get("chain")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("the export has no chain"))?
                .to_owned(),
            visibility: v
                .get("visibility")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            revisions,
        })
    }

    /// Verifies the ledger under `keys`, against the head this machine last
    /// verified for the chain, if any (R-REV-4, R-REV-35).
    pub fn verify(&self, keys: &[LedgerKey], seen: Option<Head>) -> Result<Verified, Refused> {
        if self.revisions.is_empty() {
            return Err(refuse("empty", None, "the ledger has no revisions"));
        }
        if self.revisions.len() > MAX_REVISIONS {
            return Err(refuse(
                "too_long",
                None,
                format!(
                    "the ledger has {} revisions, more than a chain holds ({MAX_REVISIONS})",
                    self.revisions.len()
                ),
            ));
        }
        let mut prev = [0u8; 32];
        let mut key_ids: Vec<String> = Vec::new();
        let mut tombstones = 0;
        for (r, at) in self.revisions.iter().zip(1u32..) {
            check(r, at, &self.chain, &prev, keys)?;
            if !key_ids.contains(&r.signed.key_id) {
                key_ids.push(r.signed.key_id.clone());
            }
            tombstones += usize::from(r.deleted_at.is_some());
            prev = r.signed.hash();
        }
        let len = self.revisions.len() as u32;
        if let Some(seen) = seen {
            if seen.n > len {
                return Err(refuse(
                    "head_older",
                    Some(len),
                    format!(
                        "the ledger ends at v{len}, older than v{} this machine has verified",
                        seen.n
                    ),
                ));
            }
            if seen.n == 0 || self.revisions[seen.n as usize - 1].signed.hash() != seen.hash {
                return Err(refuse(
                    "head_forked",
                    Some(seen.n),
                    format!(
                        "the ledger differs at v{} from the one this machine has verified",
                        seen.n
                    ),
                ));
            }
        }
        Ok(Verified {
            chain: self.chain.clone(),
            head: Head { n: len, hash: prev },
            revisions: self.revisions.len(),
            tombstones,
            key_ids,
        })
    }
}

/// One entry's checks, in the order the corpus fixes.
fn check(
    r: &Revision,
    at: u32,
    chain: &str,
    prev: &[u8; 32],
    keys: &[LedgerKey],
) -> Result<(), Refused> {
    let e = Entry::decode(&r.signed.bytes).map_err(|x| Refused { n: Some(at), ..x })?;
    if e.chain != chain {
        return Err(refuse(
            "chain_mismatch",
            Some(at),
            format!("v{at}'s entry is in chain {}, not {chain}", e.chain),
        ));
    }
    if e.n != at {
        return Err(refuse(
            "n_gap",
            Some(at),
            format!("the entry numbered {} stands where v{at} should", e.n),
        ));
    }
    if &e.prev != prev {
        return Err(refuse(
            "prev_mismatch",
            Some(at),
            format!("v{at} does not extend v{}", at - 1),
        ));
    }
    let key = keys.iter().find(|k| k.id == r.signed.key_id).ok_or_else(|| refuse("unknown_key", Some(at), format!("v{at} is signed under {}, a ledger key this gruntas does not pin — upgrade gruntas", r.signed.key_id)))?;
    let verifies = VerifyingKey::from_bytes(&key.public).is_ok_and(|k| {
        k.verify_strict(
            &[LABEL, &r.signed.hash()].concat(),
            &ed25519_dalek::Signature::from_bytes(&r.signed.signature),
        )
        .is_ok()
    });
    if !verifies {
        return Err(refuse(
            "bad_signature",
            Some(at),
            format!("v{at}'s signature does not verify under {}", key.id),
        ));
    }
    if r.deleted_at.is_some() {
        if r.metadata.is_some() || r.url.is_some() || r.bytes.is_some() {
            return Err(refuse(
                "tombstone_content",
                Some(at),
                format!("v{at} is deleted, yet carries a note, a link or bytes"),
            ));
        }
        return Ok(());
    }
    let md = r.metadata.as_ref().ok_or_else(|| {
        refuse(
            "malformed",
            Some(at),
            format!("v{at} stands, and has no note or metadata"),
        )
    })?;
    if md.digest().map_err(|x| Refused { n: Some(at), ..x })? != e.metadata {
        return Err(refuse(
            "metadata_mismatch",
            Some(at),
            format!("v{at}'s note or metadata is not what its entry signed"),
        ));
    }
    if let Some(b) = &r.bytes
        && content_digest(b) != e.content
    {
        return Err(refuse(
            "content_mismatch",
            Some(at),
            format!("v{at}'s bytes are not the ones its entry signed"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(note: &str) -> Metadata {
        Metadata {
            note: note.into(),
            filename: "chart.png".into(),
            content_type: "image/png".into(),
            byte_size: 3,
            run: String::new(),
            record: BTreeMap::new(),
        }
    }

    #[test]
    fn r_rev_1_an_entry_has_one_encoding() {
        let e = Entry {
            chain: "chn_1".into(),
            n: 1,
            prev: [0; 32],
            content: [1; 32],
            metadata: [2; 32],
            created: 1_790_000_000,
        };
        let b = e.encode().unwrap();
        assert_eq!(b.len(), 19 + 1 + 1 + 5 + 4 + 96 + 8);
        assert_eq!(Entry::decode(&b).unwrap(), e);
        let mut long = b.clone();
        long.push(0);
        assert_eq!(Entry::decode(&long).unwrap_err().code, "malformed");
        let mut v2 = b.clone();
        v2[19] = 2;
        assert_eq!(Entry::decode(&v2).unwrap_err().code, "unknown_version");
        let mut bad_chain = b.clone();
        bad_chain[21] = b'!';
        assert_eq!(Entry::decode(&bad_chain).unwrap_err().code, "malformed");
    }

    #[test]
    fn r_rev_2_the_metadata_digest_is_canonical() {
        let mut a = md("x");
        a.record.insert("b".into(), "2".into());
        a.record.insert("a".into(), "1".into());
        let enc = a.encode().unwrap();
        let at = enc.windows(3).position(|w| w == [0, 1, b'a']).unwrap();
        assert!(at < enc.windows(3).position(|w| w == [0, 1, b'b']).unwrap());
        assert_ne!(a.digest().unwrap(), md("y").digest().unwrap());
    }

    #[test]
    fn r_rev_3_key_ids_are_derived_and_pinned() {
        let dev = Signer::from_seed(&DEV_SEED).key();
        assert!(dev.id.starts_with("lk_") && dev.id.len() == 19);
        assert!(
            !pinned(false).contains(&dev),
            "a release never trusts the public dev key against production"
        );
        assert!(pinned(true).contains(&dev));
        for k in PRODUCTION_KEYS {
            assert_ne!(*k, dev.public);
        }
    }
}
