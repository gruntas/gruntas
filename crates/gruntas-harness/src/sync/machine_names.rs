//! The names the person gave their machines, as this device keeps them
//! (the machine names spec, D1, D2, D7; R-NAME-1, R-NAME-3, R-NAME-6): the
//! shared piece every surface that shows or takes a machine builds on.
//! The record, its rules and the resolver are
//! `gruntas_client::machine_names`; this keeps the last good record and
//! its pin in gruntas's home (`machine_names.json`), refreshes it from the
//! registry, writes changes through it, and builds the roster the resolver
//! and the collision check run over from the hosts.
//!
//! **Rewrapped.** A record whose signer was removed from the device list,
//! or sealed under an older generation, is written again unchanged by the
//! next device that refreshes it (`names::rewrap`), so a removal neither
//! locks the record nor leaves it readable to the device removed.
//!
//! **Last good.** A record the registry serves that does not open, verify
//! or hold to the pin (a rollback, a fork, a broken chain, or none at all
//! once one was pinned) is refused, and the one kept here is still what
//! every surface shows and resolves by; `Current::refused` says why, for a
//! surface to show honestly.

use crate::sync::hosts::Host;
use crate::sync::tailscale::{Status, Tailnet};
use gruntas_client::assistant::RecordStore;
use gruntas_client::device_chain::{Chain, Kind};
use gruntas_client::e2e::{self, DeviceId, SigningKey};
use gruntas_client::machine_names::{
    self as names, Applied, Change, ChangedBy, Context, Held, Machine, Names, NamesError,
};
use gruntas_client::machine_names::{ResolveError, View};
use gruntas_client::store::{Pin, Reader, Writer};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
        self.held
            .as_ref()
            .map(|h| h.names.clone())
            .unwrap_or_default()
    }
}

/// The file's shape: the record as opened, its revision, its pin and its
/// signer. Kept by this device for itself; the registry never sees it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    /// The person it was read for: a file of another is not used.
    person: String,
    names: Names,
    revision: u64,
    pin_hash: String,
    signer: String,
    generation: u32,
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The last good record kept in `home` for `person`, none when none is
/// (or the file does not read, or is another person's: the next refresh
/// fetches it again, with no pin).
pub fn kept(home: &Path, person: &str) -> Option<Held> {
    let k: Kept = serde_json::from_slice(&std::fs::read(path(home)).ok()?).ok()?;
    if k.person != person {
        return None;
    }
    let hash = e2e::unhex(&k.pin_hash).and_then(|b| <[u8; 32]>::try_from(b).ok())?;
    Some(Held {
        names: k.names,
        revision: k.revision,
        pin: Pin {
            version: k.revision,
            hash,
        },
        signer: DeviceId::parse(&k.signer)?,
        generation: k.generation,
    })
}

/// `held` kept in `home` as `person`'s last good record: written whole,
/// `0600`, through a file of this process's own, synced, then renamed over
/// it (`status_store`'s cache is kept so too), so a daemon and a command
/// writing at once never leave half a file and lose the pin.
pub fn keep(home: &Path, person: &str, held: &Held) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let k = Kept {
        person: person.to_owned(),
        names: held.names.clone(),
        revision: held.revision,
        pin_hash: e2e::hex(&held.pin.hash),
        signer: held.signer.to_string(),
        generation: held.generation,
    };
    std::fs::create_dir_all(home)?;
    let tmp = path(home).with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(&k).map_err(std::io::Error::other)?)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path(home))
}

/// The record as the registry serves it now, held to the pin of the one
/// kept, and kept when it is good; else the one kept, with why.
pub fn refresh(me: &Me<'_>) -> Current {
    let held = kept(me.home, me.user);
    let reader = Reader {
        keys: me.keys,
        chain: me.chain,
    };
    // The one kept, signed by a device since removed or sealed under an
    // older generation: written again by this device first (when it is on
    // the list itself), so the read below takes it, or another device's
    // rewrap that got there first.
    let listed = me
        .chain
        .devices()
        .iter()
        .any(|d| d.id() == me.device && d.kind == Kind::Device);
    let mut rewrap_failed = None;
    if let Some(h) = held.as_ref().filter(|h| listed && names::stale(h, &reader)) {
        match names::rewrap(me.store, h, me.user, &writer(me), &reader) {
            Ok(fresh) => {
                let _ = keep(me.home, me.user, &fresh);
                return Current {
                    held: Some(fresh),
                    refused: None,
                };
            }
            Err(e @ (NamesError::Unsealed(_) | NamesError::Store(_))) => rewrap_failed = Some(e),
            Err(_) => {}
        }
    }
    let c = current(me.store, me.user, me.keys, me.chain, me.home);
    // A rewrap that failed for a reason of this device's says what to fix
    // better than the refusal it leaves.
    Current {
        refused: c.refused.map(|e| rewrap_failed.unwrap_or(e)),
        ..c
    }
}

/// `refresh` with no rewrap, for a surface that only reads: no signing
/// key needed (MN03).
pub fn current(
    store: &dyn RecordStore,
    user: &str,
    keys: &UserKeys,
    chain: &Chain,
    home: &Path,
) -> Current {
    let held = kept(home, user);
    let reader = Reader { keys, chain };
    match names::read(store, user, held.as_ref(), &reader) {
        Ok(fresh) => {
            if let Some(f) = fresh
                .as_ref()
                .filter(|f| held.as_ref().is_none_or(|h| h.revision != f.revision))
            {
                // A record not kept is fetched again next time, held to the
                // same pin: nothing is lost but the saving.
                let _ = keep(home, user, f);
            }
            Current {
                held: fresh,
                refused: None,
            }
        }
        Err(e) => Current {
            held,
            refused: Some(e),
        },
    }
}

fn writer<'a>(me: &'a Me<'_>) -> Writer<'a> {
    Writer {
        device: me.device,
        signing: me.signing,
        keys: me.keys,
        current_generation: me.chain.generation(),
    }
}

/// `change` to the machine `device`, made by `by`, checked against
/// `machines`, written on top of the record refreshed now (R-NAME-3: one
/// retry on a conflict), and kept as the last good one.
pub fn write(
    me: &Me<'_>,
    device: &str,
    change: &Change,
    by: ChangedBy,
    machines: &[Machine],
) -> Result<Applied, NamesError> {
    let now = gruntas_client::relay_ticket::now();
    let current = refresh(me);
    if let Some(e @ NamesError::Refused(_)) = current.refused {
        return Err(e);
    }
    let writer = writer(me);
    let reader = Reader {
        keys: me.keys,
        chain: me.chain,
    };
    let cx = Context {
        person: me.user,
        writer: &writer,
        reader: &reader,
        machines,
        by,
        now: jiff::Timestamp::from_second(now as i64).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
    };
    let (held, applied) = names::write(me.store, current.held.as_ref(), device, change, &cx)?;
    let _ = keep(me.home, me.user, &held);
    Ok(applied)
}

/// The roster the resolver and the collision check run over: every
/// machine on the device list (browsers, phones and the recovery kit are
/// not named, D3), by device id and chain name, with its Tailscale default
/// (D7) where `hosts` knows its node. The live one — the node this
/// machine's Tailscale finds now — wins over the one the host last kept, so
/// a Tailscale rename is followed.
pub fn roster(chain: &Chain, hosts: &[Host]) -> Vec<Machine> {
    chain
        .devices()
        .iter()
        .filter(|d| d.kind == Kind::Device)
        .map(|d| {
            let device = d.id().to_string();
            let host = hosts.iter().find(|h| h.device == device);
            let dns = host.and_then(|h| {
                h.peer
                    .as_ref()
                    .map(|p| p.dns_name.as_str())
                    .filter(|d| !d.is_empty())
                    .or_else(|| h.tailnet.as_ref().map(|t| t.dns_name.as_str()))
            });
            Machine {
                device,
                chain_name: d.name.clone(),
                tailscale: dns.and_then(names::tailscale_default),
            }
        })
        .collect()
}

/// The file in gruntas's home each machine's tailnet node is kept in, as
/// `gruntas machines` last found it in the sessions' indexes: what every
/// other surface finds a machine's live Tailscale name by (D7, R-NAME-6),
/// none of them reading every session.
pub const NODES_FILE: &str = "machine_nodes.json";

/// The nodes kept in `home`, by device id; none when none are.
pub fn kept_nodes(home: &Path) -> BTreeMap<String, Tailnet> {
    std::fs::read(home.join(NODES_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Each of `hosts`' nodes kept in `home`, over the one kept for it before;
/// a host with none known now keeps its old one. Written as `keep` writes
/// the record — `0600`, through a file of this process's own, synced, then
/// renamed over it — so two commands at once never leave half a file.
/// Best effort.
pub fn keep_nodes(home: &Path, hosts: &[Host]) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut nodes = kept_nodes(home);
    let before = nodes.clone();
    nodes.extend(
        hosts
            .iter()
            .filter_map(|h| Some((h.device.clone(), h.tailnet.clone()?))),
    );
    if nodes == before {
        return;
    }
    let tmp = home
        .join(NODES_FILE)
        .with_extension(format!("{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(home)?;
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(&nodes).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, home.join(NODES_FILE))
    };
    if write().is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The roster every surface that does not list the hosts resolves by:
/// each machine on `chain` (the recovery kit none), with its Tailscale
/// default (D7) — live when this machine's Tailscale (`status`) finds its
/// node now, so a Tailscale rename is followed; else as `nodes` kept it.
/// `me` is this device, whose own MagicDNS name `status` says.
pub fn roster_of(
    chain: &Chain,
    me: &str,
    nodes: &BTreeMap<String, Tailnet>,
    status: Option<&Status>,
) -> Vec<Machine> {
    chain
        .devices()
        .iter()
        .filter(|d| d.kind == Kind::Device)
        .map(|d| {
            let device = d.id().to_string();
            let kept = nodes.get(&device);
            let live = if device == me {
                status.and_then(Status::magic_dns)
            } else {
                kept.and_then(|t| status?.peer_for(t))
                    .map(|p| p.dns_name.clone())
                    .filter(|n| !n.is_empty())
            };
            let dns = live.or_else(|| kept.map(|t| t.dns_name.clone()));
            Machine {
                device,
                chain_name: d.name.clone(),
                tailscale: dns.as_deref().and_then(names::tailscale_default),
            }
        })
        .collect()
}

/// A machine as a person reads it (R-NAME-4): its shown name with its
/// handle beside it, `Elvinas' Arch (elvinas-arch)`; the name alone when
/// it is its own handle.
pub fn label(v: &View) -> String {
    match v.handle.as_deref() {
        Some(h) if h != v.name => format!("{} ({h})", v.name),
        _ => v.name.clone(),
    }
}

/// What every surface shows and resolves machines by: the names record as
/// held, the roster, and the time retired handles are judged at.
#[derive(Debug, Clone)]
pub struct Named {
    pub names: Names,
    pub machines: Vec<Machine>,
    pub now: jiff::Timestamp,
    /// Why the registry's record was not taken, the last good one kept.
    pub refused: Option<NamesError>,
}

impl Named {
    /// `names` over `machines`, now.
    pub fn new(names: Names, machines: Vec<Machine>) -> Named {
        Named {
            names,
            machines,
            now: jiff::Timestamp::now(),
            refused: None,
        }
    }

    /// The names kept in `home` for `person` (no registry read) over the
    /// person's machines on `chain`: what a surface that must not wait
    /// shows.
    pub fn kept(
        home: &Path,
        person: &str,
        chain: &Chain,
        me: &str,
        status: Option<&Status>,
    ) -> Named {
        Named::new(
            kept(home, person).map(|h| h.names).unwrap_or_default(),
            roster_of(chain, me, &kept_nodes(home), status),
        )
    }

    /// The record refreshed from `store` (`current`) over the person's
    /// machines on `chain`.
    pub fn read(
        store: &dyn RecordStore,
        user: &str,
        keys: &UserKeys,
        chain: &Chain,
        me: &str,
        home: &Path,
        status: Option<&Status>,
    ) -> Named {
        let c = current(store, user, keys, chain, home);
        Named {
            refused: c.refused.clone(),
            ..Named::new(c.names(), roster_of(chain, me, &kept_nodes(home), status))
        }
    }

    /// The machine `device` as it shows; none when it is no machine of the
    /// roster.
    pub fn view(&self, device: &str) -> Option<View> {
        self.machines
            .iter()
            .find(|m| m.device.eq_ignore_ascii_case(device))
            .map(|m| self.names.view(m, self.now))
    }

    /// `label` of the machine `device`; none when it is no machine of the
    /// roster.
    pub fn shown(&self, device: &str) -> Option<String> {
        self.view(device).as_ref().map(label)
    }

    /// The machine `reference` names (D8, R-NAME-5): by handle, alias,
    /// chain name or Tailscale default, or D8's refusal.
    pub fn resolve(&self, reference: &str) -> Result<&Machine, ResolveError> {
        self.names
            .resolve(reference, &self.machines, self.now)
            .map(|(m, _)| m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::assistant::fake::{MemoryRegistry, Person};
    use gruntas_client::assistant::{RecordKind, Stored};

    #[test]
    fn mn01_a_write_is_kept_a_refused_record_leaves_the_last_good_one() {
        let p = Person::new("u_1", &["laptop", "desk"]);
        let home =
            std::env::temp_dir().join(format!("gruntas-machine-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let reg = MemoryRegistry::new();
        let d = p.device("laptop");
        let client = reg.as_device(d.id());
        let me = Me {
            store: &client,
            user: &p.id,
            chain: &p.chain,
            keys: &p.keys,
            device: d.id(),
            signing: &d.signing,
            home: &home,
        };
        let machines: Vec<Machine> = p
            .devices
            .iter()
            .map(|d| Machine {
                device: d.id().to_string(),
                chain_name: d.name.clone(),
                tailscale: None,
            })
            .collect();
        assert!(refresh(&me).held.is_none());

        let a = write(
            &me,
            &machines[0].device,
            &Change::Rename {
                name: "Elvinas' Mac".into(),
            },
            ChangedBy::Person {
                device: machines[0].device.clone(),
            },
            &machines,
        )
        .unwrap();
        assert_eq!(a.after.handle.as_deref(), Some("elvinas-mac"));
        let first = reg.row(RecordKind::MachineNames).unwrap();
        write(
            &me,
            &machines[1].device,
            &Change::AliasAdd {
                alias: "studio".into(),
            },
            ChangedBy::Person {
                device: machines[0].device.clone(),
            },
            &machines,
        )
        .unwrap();
        assert_eq!(kept(&home, &p.id).unwrap().revision, 2);
        assert!(
            kept(&home, "u_other").is_none(),
            "another person's file is not used"
        );

        reg.set_row(
            RecordKind::MachineNames,
            Stored {
                revision: 3,
                ..first
            },
        );
        let c = refresh(&me);
        assert!(
            matches!(c.refused, Some(NamesError::Refused(_))),
            "older bytes served as newer are refused"
        );
        assert_eq!(c.held.unwrap().revision, 2, "the last good one is kept");
        assert!(
            write(
                &me,
                &machines[1].device,
                &Change::Clear,
                ChangedBy::Person {
                    device: machines[0].device.clone()
                },
                &machines
            )
            .is_err(),
            "nothing is written over a refused record"
        );
    }
}
