//! A machine's announcement (onboarding R-ONB-32, D17 (4)): the device that
//! signed a machine's add entry writes, beside it, how the machine was added
//! (over ssh, or with a code) and by whom (the person, or an agent and its
//! session). One record per added device, at `IdKey::machine_added`, written
//! once; the registry cannot check that the id belongs to its device, so it
//! holds the id write-once and never removes it (gruntas/cloud's
//! `state_record.rb`).
//!
//! **Reading** trusts nothing in the envelope. The record opens only as
//! `super::open` allows (its signer on the verified chain, its signature
//! good); then it must sit at the id of the device it names, name the add
//! entry that device was listed by, and be signed by another machine on the
//! list. Anything else is refused, and the reader says "how unknown" — as
//! it does when there is no record at all. A device that writes an id first
//! hides the real announcement; it cannot make one a reader accepts.

use super::{FIRST_VERSION, IdKey, Kind, Reader, Refusal, Sealed, Stored, Write, Writer};
use crate::device_chain::{Device, Kind as DeviceKind};
use crate::e2e::DeviceId;
use serde::{Deserialize, Serialize};

/// How a machine was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum How {
    /// `gruntas machines add <host>`, over the person's ssh (way A).
    Ssh,
    /// A code shown on one of the person's machines (way B).
    Code,
    /// An add link approved in one of the person's browsers (the
    /// onboarding-link spec, D7, D10).
    Link,
}

impl How {
    pub fn word(self) -> &'static str {
        match self {
            How::Ssh => "ssh",
            How::Code => "code",
            How::Link => "link",
        }
    }
}

/// Who added it, as the adding machine classified the command (R-ONB-30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum By {
    /// A person at a terminal.
    Person,
    /// An agent, in the harness session the plugin registered.
    Agent { harness: String, session: String },
    /// The adding machine cannot tell: a code typed on the new machine.
    Unknown,
    /// The person, in the browser `device` (hex), whose approval the adding
    /// machine judged (`add_machine::accept`).
    Browser { device: String },
}

/// The announcement's body, as signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineAdded {
    /// The added device, hex.
    pub device: String,
    /// The seq of the entry that added it.
    pub added: u64,
    pub how: How,
    pub by: By,
}

/// `added` sealed as the announcement of its device, by the writer.
pub fn seal_machine_added(
    added: &MachineAdded,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(super::RecordId, Sealed), Refusal> {
    let device = DeviceId::parse(&added.device)
        .ok_or_else(|| Refusal::Unreadable("the announcement names no device".into()))?;
    let body = serde_json::to_vec(added).expect("an announcement encodes");
    let id = ids.machine_added(&device);
    super::seal(
        &Write {
            kind: Kind::MachineAdded,
            id,
            version: FIRST_VERSION,
            previous: None,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

/// The announcement of `device` (as the reader's verified chain lists it),
/// opened and held to it: at its id, naming it and the entry that added it,
/// signed by another machine on the list.
pub fn open_machine_added(
    stored: &Stored,
    ids: &IdKey,
    r: &Reader<'_>,
    device: &Device,
) -> Result<MachineAdded, Refusal> {
    open_machine_added_by(stored, ids, r, device).map(|(added, _)| added)
}

/// `open_machine_added`, and the machine that signed it: the one that
/// added `device`.
pub fn open_machine_added_by(
    stored: &Stored,
    ids: &IdKey,
    r: &Reader<'_>,
    device: &Device,
) -> Result<(MachineAdded, DeviceId), Refusal> {
    let opened = super::open(stored, None, r)?;
    if opened.kind != Kind::MachineAdded || opened.id != ids.machine_added(&device.id()) {
        return Err(Refusal::Unreadable(
            "it is not this machine's announcement".into(),
        ));
    }
    let added: MachineAdded = opened.body()?;
    if added.device != device.id().to_string() || added.added != device.added {
        return Err(Refusal::Unreadable(
            "it announces another device, or another entry".into(),
        ));
    }
    let by_a_machine = r
        .chain
        .devices()
        .iter()
        .any(|d| d.id() == opened.signer && d.kind == DeviceKind::Device);
    if opened.signer == device.id() || !by_a_machine {
        return Err(Refusal::Unreadable(
            "it is not signed by another of your machines".into(),
        ));
    }
    Ok((added, opened.signer))
}
