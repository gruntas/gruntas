//! What the paired device (A) seals to the new one (B) once the person has
//! said yes, and B's checks on it (R-E2E-3; canon, engineering/devices.md
//! → Adding a device). The reply carries the whole signed device chain with
//! the new `add` entry on its end, the user key wrapped to B, and A's
//! signing key. `pairing` carries it sealed and checks its MAC; this is
//! what's inside.
//!
//! B trusts the chain because the pairing authenticated it, not because the
//! registry served it: a new machine has no pin, so this reply is where its
//! trust comes from. `check` keeps nothing until the chain verifies from
//! seq 0 and its last entry adds exactly B's keys and OS, under its name or
//! that name with the clash suffix A picked (`enrol::final_of`), signed by A
//! alone, whose signing key the reply names; then the user key opens as the
//! id the chain names.
//!
//! Lock mode travels too (onboarding spec D9; to-do 10619423892): A's lock
//! records ride in the reply, so a machine added under lock mode is locked
//! from its first start, whatever the registry withholds. `check` hands
//! them on unjudged; B takes them (`add_machine::Locks::take`), which keeps
//! only what a machine on the chain this reply verified signed for the
//! person, as it does any record read from the registry.
//!
//! Pure: no IO, no clock. The format is JSON, version 1, and the field
//! names are the format.

use crate::Zeroizing;
use crate::add_machine::LockMode;
use crate::device_chain::{Action, Chain, Entry, Kind, SignedEntry, Subject};
use crate::e2e::{self, DeviceId, DeviceKey, SigningPublic};
use crate::pairing::NewDevice;
use crate::user_key::{UserKey, UserKeys};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Payload {
    v: u8,
    /// Each entry as `(hex(bytes), hex(signatures))`, entry 0 first.
    entries: Vec<(String, String)>,
    /// Every older generation of the user key wrapped under the next, so
    /// the new machine opens sessions sealed before it joined.
    previous: Vec<String>,
    generation: u32,
    wrapped_key: String,
    signing_key: String,
    /// The account A is signed in as (its email), for a browser to name on
    /// its approval page (onboarding spec R-ONB2-13). Optional, so a reader
    /// from before it reads a payload that carries it, and the reverse.
    /// A takes it from the registry (`verify_key`'s email): the pairing
    /// authenticates that A sent it, not that it is true, so it is held to
    /// an email's shape and nothing more is drawn from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    /// Lock mode is on at A (onboarding spec D9, D11): a browser keeps no
    /// restore blob. Optional, absent when off, so a reader from before it
    /// reads every payload; one from before it seals a blob regardless,
    /// which the registry refuses under lock mode (`restore_locked`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    restore_off: bool,
    /// The lock records A holds, compacted (`Record::published`), so a new
    /// machine holds lock mode before it reads any record the registry
    /// serves (D9). Each is its signer's word, which B verifies on the
    /// chain above: A's say-so adds nothing to it. Optional, absent when A
    /// holds none, so a reader from before it reads every payload.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    locks: Vec<LockMode>,
}

/// The most lock records a reply carries: what a published record may
/// hold (`Record::published` keeps a few per machine), so what B keeps is
/// never more than a record may; a reply over this is refused, not trimmed.
pub const MAX_LOCKS: usize = crate::add_machine::MAX_RECORD_ENTRIES;

/// The longest account label a payload carries: an email's limit.
pub const MAX_ACCOUNT: usize = 254;

/// What B keeps once the reply checks: the user keys, the chain's entries
/// as sent, and the chain they verify to.
///
/// Only `check` makes one that means anything: holding a `Checked` is not
/// proof the checks ran, so nothing should take one in place of calling it.
pub struct Checked {
    pub keys: UserKeys,
    pub entries: Vec<SignedEntry>,
    pub chain: Chain,
    /// The account A named, as the pairing authenticated it (A's word,
    /// which A had from the registry); none when A sent none, or one that
    /// isn't email-shaped (`readable_account`).
    pub account: Option<String>,
    /// A said lock mode is on, so this browser seals no restore blob
    /// (`restore_blob`): A's word, under the pairing's MAC.
    pub restore_off: bool,
    /// The lock records A sent, unjudged: B takes them into what it keeps
    /// before it serves anything (`add_machine::Locks::take`, which drops
    /// any a machine on `chain` did not sign for the person).
    pub locks: Vec<LockMode>,
}

/// A's half: `entries` is the whole chain with the new device's `add` on
/// its end, `generation` the one that chain leaves current, `wrapped_key`
/// the user key wrapped to the new device, and `signing` A's own key.
/// `account` names the account A is signed in as, for a browser to show.
/// `restore_off` says lock mode is on at A, so a browser seals no restore
/// blob (D11): every caller says which, as there is no default to fall
/// open to. A machine reads neither. `locks` are the lock records A holds,
/// for a machine to take (D9); a browser takes none, so a caller adding
/// one passes none.
#[allow(clippy::too_many_arguments)]
pub fn seal(
    entries: &[SignedEntry],
    keys: &UserKeys,
    generation: u32,
    wrapped_key: &[u8],
    signing: &SigningPublic,
    account: Option<&str>,
    restore_off: bool,
    locks: &[LockMode],
) -> Zeroizing<Vec<u8>> {
    let payload = Payload {
        v: 1,
        entries: entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        previous: keys.wraps().map(|(_, w)| e2e::hex(w)).collect(),
        generation,
        wrapped_key: e2e::hex(wrapped_key),
        signing_key: e2e::hex(&signing.0),
        account: account.filter(|a| readable_account(a)).map(str::to_owned),
        restore_off,
        locks: locks.to_vec(),
    };
    Zeroizing::new(serde_json::to_vec(&payload).expect("the payload serializes"))
}

/// B's half, on what `pairing::Received::payload` opened: `a_device` is the
/// device the pairing bound, `me` this machine as it introduced itself,
/// and `device` its key. The message says which check failed; it is for a
/// test or a debugger, not the person, to whom every failure reads alike.
pub fn check(
    payload: &[u8],
    a_device: DeviceId,
    me: &NewDevice,
    device: &DeviceKey,
) -> Result<Checked, String> {
    check_as(payload, a_device, me, device, false)
}

/// `check` for a chain sent again to a machine already on it (way A's
/// re-run, R-ONB-27): B's keys need not be the last entry's, only listed
/// as a machine, under whatever name the list gave them. For a channel
/// that authenticates A by itself, as way A's ssh does; a pairing, whose
/// reply this is too, holds the new device to `check`.
pub fn check_listed(
    payload: &[u8],
    a_device: DeviceId,
    me: &NewDevice,
    device: &DeviceKey,
) -> Result<Checked, String> {
    check_as(payload, a_device, me, device, true)
}

/// `subjects` is this device alone: its keys, kind and OS, under the name
/// it proposed or that name with the suffix the signer added for a clash
/// (Onboarding A's D4 and D22, `enrol::final_of`).
fn adds_me(subjects: &[Subject], mine: &Subject) -> bool {
    match subjects {
        [s] => {
            s.kind == mine.kind
                && s.os == mine.os
                && s.device == mine.device
                && s.signing == mine.signing
                && crate::enrol::final_of(mine.kind, &mine.name, &s.name)
        }
        _ => false,
    }
}

fn check_as(
    payload: &[u8],
    a_device: DeviceId,
    me: &NewDevice,
    device: &DeviceKey,
    listed: bool,
) -> Result<Checked, String> {
    let p: Payload =
        serde_json::from_slice(payload).map_err(|_| "the reply is not a payload gruntas reads")?;
    if p.v != 1 {
        return Err("the reply is from a newer gruntas".into());
    }
    if p.locks.len() > MAX_LOCKS {
        return Err("the reply carries more lock records than a record holds".into());
    }
    let entries = p
        .entries
        .iter()
        .map(|(e, s)| {
            SignedEntry::from_parts(
                e2e::unhex(e).ok_or("not hex")?,
                &e2e::unhex(s).ok_or("not hex")?,
            )
            .map_err(|e| e.0)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let chain = Chain::verify(&entries, None).map_err(|e| e.0)?;
    let last =
        Entry::decode(&entries.last().ok_or("the chain is empty")?.bytes).map_err(|e| e.0)?;
    let mine = Subject {
        kind: me.kind,
        name: me.name.clone(),
        os: me.os.clone(),
        device: me.device,
        signing: me.signing,
    };
    if listed {
        if !chain
            .devices()
            .iter()
            .any(|d| d.kind == me.kind && d.device == me.device && d.signing == me.signing)
        {
            return Err("the chain does not list this device".into());
        }
    } else if last.action != Action::Add
        || !adds_me(&last.subjects, &mine)
        || last.signers != [a_device]
        || last.seq == 0
    {
        return Err("the chain's last entry does not add exactly this device, signed by the device that paired it".into());
    }
    let signing = e2e::unhex(&p.signing_key)
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .map(SigningPublic)
        .ok_or("no signing key")?;
    if !chain
        .devices()
        .iter()
        .any(|d| d.id() == a_device && d.kind == Kind::Device && d.signing == signing)
    {
        return Err(
            "the device that paired this one is not on the chain with the signing key it sent"
                .into(),
        );
    }
    if p.generation != chain.generation() {
        return Err("the user key sent is not the generation the chain leaves current".into());
    }
    let wrapped = e2e::unhex(&p.wrapped_key).ok_or("not hex")?;
    let newest =
        UserKey::unwrap(&wrapped, chain.generation(), chain.key_id(), device).map_err(|e| e.0)?;
    let previous = p
        .previous
        .iter()
        .map(|w| e2e::unhex(w).ok_or("not hex"))
        .collect::<Result<Vec<_>, _>>()?;
    let keys = UserKeys::new(newest, previous)
        .and_then(|k| k.verified_by(&chain))
        .map_err(|e| e.0)?;
    let account = p.account.filter(|a| readable_account(a));
    Ok(Checked {
        keys,
        entries,
        chain,
        account,
        restore_off: p.restore_off,
        locks: p.locks,
    })
}

/// An email a page can print as it stands: `MAX_ACCOUNT` bytes at most,
/// one `@` between a local part and a domain, no space, and none of the
/// characters a device name refuses. The label is the registry's word, so
/// a sentence or anything else that would read as the page's own copy is
/// refused.
pub fn readable_account(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else {
        return false;
    };
    a.len() <= MAX_ACCOUNT
        && !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !a
            .chars()
            .any(|c| c.is_whitespace() || crate::device_chain::refused_in_name(c))
}
