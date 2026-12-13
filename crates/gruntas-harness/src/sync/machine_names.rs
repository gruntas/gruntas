//! The names the person gave their machines, as this device keeps them
//! (the machine names spec, D1, D2, D7; R-NAME-1, R-NAME-3, R-NAME-6): the
//! shared piece every surface that shows or takes a machine builds on.
//! The record, its rules and the resolver are
//! `gruntas_client::machine_names`; this keeps the last good record and
//! its pin in gruntas's home (`machine_names.json`), refreshes it from the
//! registry, writes changes through it, and builds the roster the resolver
//! and the collision check run over from the hosts.
//!
//! **Last good.** A record the registry serves that does not open, verify
//! or hold to the pin (a rollback, a fork, a broken chain, or none at all
//! once one was pinned) is refused, and the one kept here is still what
//! every surface shows and resolves by; `Current::refused` says why, for a
//! surface to show honestly.

use crate::sync::hosts::Host;
use gruntas_client::assistant::RecordStore;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{self, DeviceId, SigningKey};
use gruntas_client::machine_names::{self as names, Applied, Change, ChangedBy, Context, Held, Machine, Names, NamesError};
use gruntas_client::store::{Pin, Reader, Writer};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file in gruntas's home the last good record is kept in.
pub const FILE: &str = "machine_names.json";

/// This device, as the names record knows it.
pub struct Me<'a> {
    /// Where the record is kept: `records::Registry` over the person's
    /// signed client, or a fake in tests.
    pub store: &'a dyn RecordStore,
    /// The registry's user id for the person.
    pub user: &'a str,
    /// The person's verified device list.
    pub chain: &'a Chain,
    pub keys: &'a UserKeys,
    pub device: DeviceId,
    pub signing: &'a SigningKey,
    /// gruntas's home, where the last good record is kept.
    pub home: &'a Path,
}

/// The record as this device holds it: what every surface shows, and why
/// the registry's newest was refused, if it was.
#[derive(Debug, Clone, Default)]
pub struct Current {
    /// The last good record, none before any was written.
    pub held: Option<Held>,
    /// Why the registry's record was not taken this time (a refusal of the
    /// pins, or the registry unreachable), the last good one kept.
    pub refused: Option<NamesError>,
}

impl Current {
    /// The names to show and resolve by: the last good record's, else none
    /// chosen.
    pub fn names(&self) -> Names {
        self.held.as_ref().map(|h| h.names.clone()).unwrap_or_default()
    }
}

/// The file's shape: the record as opened, its revision, its pin and its
/// signer. Kept by this device for itself; the registry never sees it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    names: Names,
    revision: u64,
    pin_hash: String,
    signer: String,
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The last good record kept in `home`, none when none is (or the file
/// does not read: the next refresh fetches it again, with no pin).
pub fn kept(home: &Path) -> Option<Held> {
    let k: Kept = serde_json::from_slice(&std::fs::read(path(home)).ok()?).ok()?;
    let hash = e2e::unhex(&k.pin_hash).and_then(|b| <[u8; 32]>::try_from(b).ok())?;
    Some(Held { names: k.names, revision: k.revision, pin: Pin { version: k.revision, hash }, signer: DeviceId::parse(&k.signer)? })
}

/// `held` kept in `home` as the last good record, written whole then
/// renamed into place.
pub fn keep(home: &Path, held: &Held) -> std::io::Result<()> {
    let k = Kept { names: held.names.clone(), revision: held.revision, pin_hash: e2e::hex(&held.pin.hash), signer: held.signer.to_string() };
    std::fs::create_dir_all(home)?;
    let tmp = path(home).with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&k).expect("the kept names encode"))?;
    std::fs::rename(&tmp, path(home))
}

/// The record as the registry serves it now, held to the pin of the one
/// kept, and kept when it is good; else the one kept, with why.
pub fn refresh(me: &Me<'_>) -> Current {
    let held = kept(me.home);
    let reader = Reader { keys: me.keys, chain: me.chain };
    match names::read(me.store, me.user, held.as_ref(), &reader) {
        Ok(fresh) => {
            if let Some(f) = fresh.as_ref().filter(|f| held.as_ref().is_none_or(|h| h.revision != f.revision)) {
                // A record not kept is fetched again next time, held to the
                // same pin: nothing is lost but the saving.
                let _ = keep(me.home, f);
            }
            Current { held: fresh, refused: None }
        }
        Err(e) => Current { held, refused: Some(e) },
    }
}

/// `change` to the machine `device`, made by `by`, checked against
/// `machines`, written on top of the record refreshed now (R-NAME-3: one
/// retry on a conflict), and kept as the last good one.
pub fn write(me: &Me<'_>, device: &str, change: &Change, by: ChangedBy, machines: &[Machine]) -> Result<Applied, NamesError> {
    let now = gruntas_client::relay_ticket::now();
    let current = refresh(me);
    if let Some(e @ NamesError::Refused(_)) = current.refused {
        return Err(e);
    }
    let writer = Writer { device: me.device, signing: me.signing, keys: me.keys, current_generation: me.chain.generation() };
    let reader = Reader { keys: me.keys, chain: me.chain };
    let cx = Context { person: me.user, writer: &writer, reader: &reader, machines, by, now: jiff::Timestamp::from_second(now as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH) };
    let (held, applied) = names::write(me.store, current.held.as_ref(), device, change, &cx)?;
    let _ = keep(me.home, &held);
    Ok(applied)
}

/// The roster the resolver and the collision check run over: each host's
/// device id, chain name and Tailscale default (D7). The live one — the
/// node this machine's Tailscale finds now — wins over the one the host
/// last kept, so a Tailscale rename is followed.
pub fn roster(hosts: &[Host]) -> Vec<Machine> {
    hosts
        .iter()
        .map(|h| {
            let dns = h.peer.as_ref().map(|p| p.dns_name.as_str()).filter(|d| !d.is_empty()).or_else(|| h.tailnet.as_ref().map(|t| t.dns_name.as_str()));
            Machine { device: h.device.clone(), chain_name: h.name.clone(), tailscale: dns.and_then(names::tailscale_default) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::assistant::fake::{MemoryRegistry, Person};
    use gruntas_client::assistant::{RecordKind, Stored};

    #[test]
    fn mn01_a_write_is_kept_a_refused_record_leaves_the_last_good_one() {
        let p = Person::new("u_1", &["laptop", "desk"]);
        let home = std::env::temp_dir().join(format!("gruntas-machine-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let reg = MemoryRegistry::new();
        let d = p.device("laptop");
        let client = reg.as_device(d.id());
        let me = Me { store: &client, user: &p.id, chain: &p.chain, keys: &p.keys, device: d.id(), signing: &d.signing, home: &home };
        let machines: Vec<Machine> = p.devices.iter().map(|d| Machine { device: d.id().to_string(), chain_name: d.name.clone(), tailscale: None }).collect();
        assert!(refresh(&me).held.is_none());

        let a = write(&me, &machines[0].device, &Change::Rename { name: "Elvinas' Mac".into() }, ChangedBy::Person { device: machines[0].device.clone() }, &machines).unwrap();
        assert_eq!(a.after.handle.as_deref(), Some("elvinas-mac"));
        let first = reg.row(RecordKind::MachineNames).unwrap();
        write(&me, &machines[1].device, &Change::AliasAdd { alias: "studio".into() }, ChangedBy::Person { device: machines[0].device.clone() }, &machines).unwrap();
        assert_eq!(kept(&home).unwrap().revision, 2);

        reg.set_row(RecordKind::MachineNames, Stored { revision: 3, ..first });
        let c = refresh(&me);
        assert!(matches!(c.refused, Some(NamesError::Refused(_))), "older bytes served as newer are refused");
        assert_eq!(c.held.unwrap().revision, 2, "the last good one is kept");
        assert!(write(&me, &machines[1].device, &Change::Clear, ChangedBy::Person { device: machines[0].device.clone() }, &machines).is_err(), "nothing is written over a refused record");
    }
}
