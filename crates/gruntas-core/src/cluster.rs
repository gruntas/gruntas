//! A machine's cluster record (the clusters spec, D9, D13, R-CLU-8): its
//! owner's word that the machine is in, or has left, one cluster of one
//! workspace, with the instances teammates' tasks may use and how many
//! agent slots they may take. Signed by a device of the owner's device list,
//! so a registry row can neither put a machine in a cluster nor take it
//! out. The registry stores each as opaque bytes and refuses a write whose
//! version is not one past the stored one for the same machine and cluster
//! (`Record::key`, R-CLU-26).
//!
//! # A record's bytes
//!
//! ```text
//! version    u8        1
//! workspace  u16+utf8  the registry's workspace id (people_list's rules)
//! cluster    u16+utf8  `default`, or a named cluster (`check_cluster`)
//! machine    [16]      the machine's device id
//! revision   u64       1 for the first record of this machine and cluster,
//!                      one more for each after
//! state      u8        1 in, 2 left
//! slots      u32       the teammate slot cap; 0 when left
//! instances  u8        how many (0–32; 0 when left), then each name as
//!                      u16+utf8 (1–64 bytes, the device list's name rules),
//!                      strictly ascending: the shareable instances
//! time       u64       Unix seconds by the signer's clock
//! owner      [32]      the owner's device list root
//! signer     [16]      the device that signed it
//! ```
//!
//! Ed25519 (strict) over `"gruntas/cluster-record/v1" ‖ bytes`, beside the
//! bytes. A reader decodes strictly and refuses a non-canonical record. It
//! takes a record only from a device on the owner's verified device list
//! that is a machine there now, about a machine on that list now.

use crate::device_chain::{Chain, Kind, refused_in_name};
use crate::e2e::{DeviceId, SigningKey};
use crate::people_list::{DEFAULT_CLUSTER, check_cluster};

pub const RECORD_V1: u8 = 1;
pub const SIGNATURE_LABEL: &[u8] = b"gruntas/cluster-record/v1";
/// The most shareable instances a record names.
pub const MAX_INSTANCES: usize = 32;

/// Whether the machine is in the cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    In = 1,
    Left = 2,
}

/// One record, before it is signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub workspace: String,
    pub cluster: String,
    pub machine: DeviceId,
    pub revision: u64,
    pub state: State,
    pub slots: u32,
    pub instances: Vec<String>,
    pub time: u64,
    pub owner: [u8; 32],
    pub signer: DeviceId,
}

/// A record as the registry holds and serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRecord {
    pub bytes: Vec<u8>,
    pub signature: [u8; 64],
}

/// Why a record was refused, with a code the registry's suite matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

fn refuse(code: &'static str, why: impl std::fmt::Display) -> Refusal {
    Refusal {
        code,
        message: format!("the cluster record is refused: {why}"),
    }
}

fn malformed(why: impl std::fmt::Display) -> Refusal {
    refuse("malformed", why)
}

impl Record {
    pub fn encode(&self) -> Result<Vec<u8>, Refusal> {
        self.check()?;
        let mut b = Vec::with_capacity(160);
        b.push(RECORD_V1);
        put_text(&mut b, &self.workspace);
        put_text(&mut b, &self.cluster);
        b.extend_from_slice(&self.machine.0);
        b.extend_from_slice(&self.revision.to_be_bytes());
        b.push(self.state as u8);
        b.extend_from_slice(&self.slots.to_be_bytes());
        b.push(self.instances.len() as u8);
        self.instances.iter().for_each(|i| put_text(&mut b, i));
        b.extend_from_slice(&self.time.to_be_bytes());
        b.extend_from_slice(&self.owner);
        b.extend_from_slice(&self.signer.0);
        Ok(b)
    }

    fn check(&self) -> Result<(), Refusal> {
        let invalid = |why: &str| refuse("invalid", why);
        if self.workspace.is_empty()
            || self.workspace.len() > 64
            || !self.workspace.bytes().all(|c| c.is_ascii_graphic())
        {
            return Err(invalid(
                "its workspace is not 1–64 ASCII letters, digits or punctuation",
            ));
        }
        if self.cluster != DEFAULT_CLUSTER {
            check_cluster(&self.cluster).map_err(|why| {
                refuse("invalid", format!("its cluster {:?} {why}", self.cluster))
            })?;
        }
        if self.revision == 0 {
            return Err(invalid("its revision starts at 1"));
        }
        if self.instances.len() > MAX_INSTANCES {
            return Err(invalid("it names more than 32 instances"));
        }
        if self
            .instances
            .iter()
            .any(|i| i.is_empty() || i.len() > 64 || i.chars().any(refused_in_name))
        {
            return Err(invalid(
                "an instance name is not 1–64 bytes without control or format characters",
            ));
        }
        if !self.instances.windows(2).all(|w| w[0] < w[1]) {
            return Err(invalid("its instances are not distinct and in order"));
        }
        if self.state == State::Left && (self.slots != 0 || !self.instances.is_empty()) {
            return Err(invalid("a machine that left shares no slots or instances"));
        }
        Ok(())
    }

    pub fn decode(bytes: &[u8]) -> Result<Record, Refusal> {
        let mut r = Reader { b: bytes };
        if r.u8()? != RECORD_V1 {
            return Err(malformed("it is not format 1 — upgrade gruntas"));
        }
        let workspace = r.text()?;
        let cluster = r.text()?;
        let machine = DeviceId(r.array()?);
        let revision = u64::from_be_bytes(r.array()?);
        let state = match r.u8()? {
            1 => State::In,
            2 => State::Left,
            s => return Err(malformed(format!("unknown state {s}"))),
        };
        let slots = u32::from_be_bytes(r.array()?);
        let n = r.u8()?;
        let instances = (0..n).map(|_| r.text()).collect::<Result<Vec<_>, _>>()?;
        let time = u64::from_be_bytes(r.array()?);
        let owner = r.array()?;
        let signer = DeviceId(r.array()?);
        if !r.b.is_empty() {
            return Err(malformed("trailing bytes"));
        }
        let record = Record {
            workspace,
            cluster,
            machine,
            revision,
            state,
            slots,
            instances,
            time,
            owner,
            signer,
        };
        if record.encode()? != bytes {
            return Err(malformed("not in canonical form"));
        }
        Ok(record)
    }

    /// What the registry chains records by: one line of revisions per
    /// workspace, cluster and machine.
    pub fn key(&self) -> (String, String, DeviceId) {
        (self.workspace.clone(), self.cluster.clone(), self.machine)
    }

    pub fn sign(&self, key: &SigningKey) -> Result<SignedRecord, Refusal> {
        let bytes = self.encode()?;
        Ok(SignedRecord {
            signature: key.sign(&[SIGNATURE_LABEL, &bytes].concat()),
            bytes,
        })
    }
}

impl SignedRecord {
    pub fn from_parts(bytes: Vec<u8>, signature: &[u8]) -> Result<SignedRecord, Refusal> {
        let signature = signature
            .try_into()
            .map_err(|_| malformed("a signature is 64 bytes"))?;
        Ok(SignedRecord { bytes, signature })
    }

    /// The record, verified against its owner's verified device list.
    pub fn verify(&self, owner: &Chain) -> Result<Record, Refusal> {
        let r = Record::decode(&self.bytes)?;
        if owner.root() != r.owner {
            return Err(refuse(
                "not_owner",
                "it names an owner other than this device list's",
            ));
        }
        let machine = |id: DeviceId| {
            owner
                .devices()
                .iter()
                .find(|d| d.id() == id && d.kind == Kind::Device)
        };
        if machine(r.machine).is_none() {
            return Err(refuse(
                "not_owner",
                "its machine is not on its owner's device list",
            ));
        }
        let signer = machine(r.signer).ok_or_else(|| {
            refuse(
                "unknown_signer",
                "its signer is not a machine on its owner's device list",
            )
        })?;
        signer
            .signing
            .verify(&[SIGNATURE_LABEL, &self.bytes].concat(), &self.signature)
            .map_err(|_| refuse("bad_signature", "its signature does not verify"))?;
        Ok(r)
    }
}

fn put_text(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&(s.len() as u16).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
}

struct Reader<'a> {
    b: &'a [u8],
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], Refusal> {
        if self.b.len() < n {
            return Err(malformed("it is cut short"));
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
        String::from_utf8(self.take(n)?.to_vec())
            .map_err(|_| malformed("a text field is not UTF-8"))
    }
}
