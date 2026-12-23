//! The names the person gives their machines, as the browser device reads
//! and writes them (the machine names spec, D1, D2, D10, D11; R-NAME-1,
//! R-NAME-3, R-NAME-10): the registry app's Settings → Devices edits them
//! through the key origin, which seals and signs the write. Plain Rust, as
//! `device` and `store` are: `lib.rs` is only the bridge.
//!
//! Every rule is `gruntas_core::machine_names`, the one the CLI runs, so a
//! browser refuses exactly what a machine refuses, in the same words (the
//! shared vectors hold both to it).
//!
//! - **Reading** (`open`): the record the key origin kept (the last good
//!   one) and the one the registry serves now, the second held to the
//!   first's pin. A rollback, a fork, a broken chain, or none served once
//!   one was kept, is refused and the kept one shown, with why.
//! - **The roster** the collision check and the views run over is the
//!   verified device list's machines (chain names), with a Tailscale
//!   default only where the caller gives that machine's MagicDNS name.
//! - **Writing** (`write`): the change made by this browser
//!   (`ChangedBy::Browser`; a person in the registry app is never asked,
//!   D10), on top of the record opened, sealed one revision up and signed,
//!   for the key origin to sign as the PUT that replaces exactly that one.
//! - **A conflict** (`retry`, R-NAME-3): the registry said another write
//!   landed first. The same change, kept here, is made again once on the
//!   record read after it and checked again; a second conflict is
//!   reported, as the CLI reports it.

use gruntas_core::device_chain::{Chain, Kind as DeviceKind};
use gruntas_core::machine_names::{self as names, Change, ChangedBy, Held, Machine, NamesError};
use gruntas_core::store::{Pin, Reader, Refusal, Writer};
use gruntas_core::user_key::UserKeys;
use serde::Serialize;
use std::collections::BTreeMap;

/// One machine as Settings → Devices shows it (R-NAME-4, R-NAME-10).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamesMachine {
    pub device: String,
    /// The display name, else the Tailscale default, else the chain name.
    pub name: String,
    /// `name` is one the person chose.
    pub chosen: bool,
    /// What is typed to reach it; none when nothing usable is left of its
    /// name, and it answers to its chain name.
    pub handle: Option<String>,
    pub aliases: Vec<String>,
    /// Handles a change replaced, still answered to for 7 days (D11).
    pub retired: Vec<String>,
    pub chain_name: String,
    pub tailscale: Option<String>,
    /// The last change can be undone (D11).
    pub undo: bool,
}

/// The names record as this browser holds it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamesView {
    /// The revision held; 0: none was ever written.
    pub revision: u64,
    pub machines: Vec<NamesMachine>,
    /// Why the record the registry serves was refused, the last good one
    /// shown instead; none when it was taken. The key origin keeps what it
    /// was given only when none.
    pub refused: Option<String>,
}

/// What a write came to: signed, for the caller to send; or refused, with
/// the code and the words the CLI gives.
#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NamesOutcome {
    Signed {
        revision: u64,
        replaces: u64,
        request: crate::device::SignedRequest,
        /// What the change says (R-NAME-7): `Renamed … to "…" (handle).`
        message: String,
        /// What the ring says (D11), naming a browser as who made it.
        ring: String,
    },
    /// The change changes nothing (an alias the machine has, the name it
    /// shows): nothing is written or rung.
    Unchanged { message: String },
    Refused {
        /// A `NameRefusal`'s code, `names_refused` (the record held is
        /// refused, R-NAME-1), `unsealed` (this browser could not seal it)
        /// or `conflict` (R-NAME-3).
        code: String,
        message: String,
    },
}

impl NamesOutcome {
    /// A refused write, with its code and the CLI's words.
    pub fn refused(e: NamesError) -> NamesOutcome {
        let code = match &e {
            NamesError::Name(n) => n.code(),
            NamesError::Conflict { .. } => "conflict",
            NamesError::Refused(_) | NamesError::Store(_) => "names_refused",
            NamesError::Unsealed(_) => "unsealed",
        };
        NamesOutcome::Refused {
            code: code.into(),
            message: e.to_string(),
        }
    }
}

/// A write sent and not yet answered: what a conflict makes again, once.
struct Pending {
    device: String,
    change: Change,
    retried: bool,
}

/// The names record as the browser holds it for one person.
pub struct State {
    person: String,
    held: Option<Held>,
    roster: Vec<Machine>,
    refused: Option<NamesError>,
    /// The revision the registry served last: what a second conflict
    /// reports it holds now, as the CLI reports the 409's.
    served: u64,
    pending: Option<Pending>,
}

/// The machines on `chain`, each with its Tailscale default when
/// `tailscale` gives its MagicDNS name (D7).
fn roster(chain: &Chain, tailscale: &BTreeMap<String, String>) -> Vec<Machine> {
    chain
        .devices()
        .iter()
        .filter(|d| d.kind == DeviceKind::Device)
        .map(|d| {
            let device = d.id().to_string();
            let tailscale = tailscale
                .get(&device)
                .and_then(|dns| names::tailscale_default(dns));
            Machine {
                device,
                chain_name: d.name.clone(),
                tailscale,
            }
        })
        .collect()
}

/// A change made: sealed one revision up from the one it replaces, or
/// nothing to write.
pub enum Written {
    Sealed {
        revision: u64,
        replaces: u64,
        sealed: Vec<u8>,
        message: String,
        ring: String,
    },
    Unchanged {
        message: String,
    },
}

impl State {
    /// The record for `person`: `kept`, the last good one the key origin
    /// kept (sealed, at its revision), and `served`, what the registry
    /// serves now (none: it holds none), opened against the kept one's pin
    /// (R-NAME-1). A kept record that no longer opens (its signer left the
    /// list since) shows nothing, but its pin still holds what is served:
    /// a machine on the list writes it again (`machine_names::rewrap`), and
    /// that opens. A write `previous` held waiting on a conflict carries
    /// over.
    pub fn open(
        person: &str,
        kept: Option<(&[u8], u64)>,
        served: Option<(&[u8], u64)>,
        tailscale: &BTreeMap<String, String>,
        keys: &UserKeys,
        chain: &Chain,
        previous: Option<State>,
    ) -> State {
        let r = Reader { keys, chain };
        let pin = kept.map(|(sealed, revision)| Pin::of(revision, sealed));
        let held = kept
            .and_then(|(sealed, revision)| names::open(sealed, revision, person, None, &r).ok());
        let (held, refused) = match (served, &pin) {
            (None, None) => (None, None),
            (None, Some(p)) => (
                held,
                Some(NamesError::Refused(Refusal::Rollback {
                    pinned: p.version,
                    got: 0,
                })),
            ),
            (Some((sealed, revision)), Some(p))
                if held.is_some() && *p == Pin::of(revision, sealed) =>
            {
                (held, None)
            }
            (Some((sealed, revision)), pin) => {
                match names::open(sealed, revision, person, pin.as_ref(), &r) {
                    Ok(fresh) => (Some(fresh), None),
                    Err(e) => (held, Some(NamesError::Refused(e))),
                }
            }
        };
        // A write waiting on a conflict carries over to the record read
        // after it, for the same person only.
        let pending = previous
            .filter(|p| p.person == person)
            .and_then(|p| p.pending);
        State {
            person: person.into(),
            held,
            roster: roster(chain, tailscale),
            refused,
            served: served.map_or(0, |(_, r)| r),
            pending,
        }
    }

    pub fn person(&self) -> &str {
        &self.person
    }

    /// The record as it shows at `now`.
    pub fn view(&self, now: jiff::Timestamp) -> NamesView {
        let record = self
            .held
            .as_ref()
            .map(|h| h.names.clone())
            .unwrap_or_default();
        let machines = self
            .roster
            .iter()
            .map(|m| {
                let v = record.view(m, now);
                let undo = record
                    .machines
                    .get(&m.device)
                    .is_some_and(|e| e.previous.is_some());
                NamesMachine {
                    device: v.device,
                    name: v.name,
                    chosen: v.chosen,
                    handle: v.handle,
                    aliases: v.aliases,
                    retired: v.retired,
                    chain_name: v.chain_name,
                    tailscale: v.tailscale,
                    undo,
                }
            })
            .collect();
        NamesView {
            revision: self.held.as_ref().map_or(0, |h| h.revision),
            machines,
            refused: self.refused.as_ref().map(ToString::to_string),
        }
    }

    /// `change` to the machine `device`, made by this browser at `now`, on
    /// the record held; when signed, kept to be made again once on a
    /// conflict.
    pub fn write(
        &mut self,
        device: &str,
        change: Change,
        by: &Writer<'_>,
        now: jiff::Timestamp,
    ) -> Result<Written, NamesError> {
        self.pending = Some(Pending {
            device: device.into(),
            change,
            retried: false,
        });
        self.attempt(by, now)
    }

    /// A write waits on a conflict: `retry` makes it again.
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// The write the registry refused as a conflict made again, on the
    /// record read since (R-NAME-3); a second conflict is reported.
    pub fn retry(&mut self, by: &Writer<'_>, now: jiff::Timestamp) -> Result<Written, NamesError> {
        let stored = self
            .served
            .max(self.held.as_ref().map_or(0, |h| h.revision));
        match self.pending.as_mut() {
            None => Err(NamesError::Conflict { stored }),
            Some(p) if p.retried => {
                self.pending = None;
                Err(NamesError::Conflict { stored })
            }
            Some(p) => {
                p.retried = true;
                self.attempt(by, now)
            }
        }
    }

    /// The pending change made on the record held: only a signed one stays
    /// pending, for a conflict to make again; a refused or unchanged one is
    /// done.
    fn attempt(&mut self, by: &Writer<'_>, now: jiff::Timestamp) -> Result<Written, NamesError> {
        let out = self.make(by, now);
        if !matches!(out, Ok(Written::Sealed { .. })) {
            self.pending = None;
        }
        out
    }

    fn make(&mut self, by: &Writer<'_>, now: jiff::Timestamp) -> Result<Written, NamesError> {
        if let Some(e) = &self.refused {
            return Err(e.clone());
        }
        let p = self.pending.as_ref().expect("a write is pending");
        let mut record = self
            .held
            .as_ref()
            .map(|h| h.names.clone())
            .unwrap_or_default();
        let who = ChangedBy::Browser {
            device: by.device.to_string(),
        };
        let applied = record
            .apply(&p.device, &p.change, &who, now, &self.roster)
            .map_err(NamesError::Name)?;
        // As the CLI: a change that changes nothing writes nothing, unless
        // there is no record yet.
        if applied.unchanged && self.held.is_some() {
            return Ok(Written::Unchanged {
                message: applied.message(),
            });
        }
        let replaces = self.held.as_ref().map_or(0, |h| h.revision);
        let sealed = names::seal(
            &record,
            &self.person,
            replaces + 1,
            self.held.as_ref().map(|h| &h.pin),
            by,
        )
        .map_err(NamesError::Unsealed)?;
        Ok(Written::Sealed {
            revision: replaces + 1,
            replaces,
            sealed,
            message: applied.message(),
            ring: applied.ring(),
        })
    }
}
