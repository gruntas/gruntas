//! What every gruntas client shares (R-CLIENT-1), with the platform the
//! CLI runs on. The crypto, the device list and the protocol are
//! gruntas-core's, re-exported here module for module, so a path such as
//! `gruntas_client::device_chain::Chain` names the core's own type. This
//! crate adds what the core leaves to its platform:
//!
//! - `keystore`: the core's rules, over the keys as files in gruntas's home
//!   (`FileStorage`, `Keystore::new`), each `0600`.
//! - `e2e`: the core's constructions, and `DeviceSigner` as the registry
//!   client's request signer.
//! - `relay_ticket`: the core's ticket checks, and `now`, the system clock
//!   they are judged by.
//! - `pairing_join`: the new device's side of a pairing, from the hello to
//!   the claim, over a `Mailbox` each platform supplies.
//! - `sync`: the wire and at-rest shapes of a synced session — a viewer's
//!   frames, the host's answers, welcome and batches, and (`sync::store`)
//!   the sealed index and chunks its log is kept in, with the blocking
//!   reader that opens them from the registry (`attach`, `catch_up`).
//!
//! The design, and what a hostile server can and cannot learn from it, is
//! `docs/security/crypto.md` (R-OSS-1).

pub use gruntas_core::{
    add_link, add_machine, approval, assistant, board, chat, cluster, device_chain, direction,
    host_command, lists, logins, machine_names, pairing, pairing_code, pairing_payload,
    people_list, permission, presence, protocol, recovery, relay_link, remote, restore_blob,
    revision, ring, session_record, shell, status, store, teammate, user_key, workspace_invite,
    workspace_key,
};

pub mod enrol;
pub mod pairing_join;
pub mod project;
pub mod sync;

mod clock;
mod home_storage;
mod signer;

/// gruntas-core's `e2e`, with `DeviceSigner` as the registry client's
/// request signer.
pub mod e2e {
    pub use crate::signer::DeviceSigner;
    pub use gruntas_core::e2e::*;
}

/// gruntas-core's `keystore`, with the keys as files in gruntas's home:
/// `FileStorage`, and `Keystore::new` over it.
pub mod keystore {
    pub use crate::home_storage::{FileStorage, Keystore};
    pub use gruntas_core::keystore::*;
}

/// gruntas-core's `relay_ticket`, with `now`, the system clock its checks
/// are judged by.
pub mod relay_ticket {
    pub use crate::clock::now;
    pub use gruntas_core::relay_ticket::*;
}

/// A secret the caller holds for a moment — the kit's words — wiped on drop.
pub use gruntas_core::Zeroizing;
