//! The crypto core every gruntas client shares (R-CLIENT-1): the end-to-end
//! encryption is written here once and never again per client (R-E2E-2).
//! The CLI links it through gruntas-client, which re-exports every module
//! below and adds the home directory, the registry and the system clock;
//! the browser device links it compiled to WebAssembly.
//!
//! - `e2e`: the constructions — device keypairs, the account key wrapped to
//!   each device with HPKE, session keys wrapped under the account key, and
//!   session content sealed under a session key (R-E2E-2, R-E2E-3).
//! - `keystore`: the rules for a device's keys, over the `KeyStorage` a
//!   platform supplies.
//! - `pairing`: adding a device by a short code — SPAKE2 with key
//!   confirmation both ways, as a sans-IO state machine for each side.
//! - `pairing_payload`: what the paired device seals to the new one — the
//!   chain, the wrapped user key, its signing key — and the new device's
//!   checks that the chain adds exactly it.
//! - `user_key`: the person's user key, by generation, HPKE-wrapped to each
//!   device, each generation wrapping the one before it.
//! - `recovery`: the 12-word recovery kit, its words, and the recovery
//!   device it derives.
//! - `device_chain`: the signed, append-only device list and its verifier.
//! - `session_record`: a synced session's record, signed by the device
//!   that published it and checked against the device list.
//! - `status`: each agent session's A2A Task, the sealed board a machine
//!   publishes of them, and the counts the registry sees.
//! - `store`: the central store's records — sealed to the person, signed
//!   by the writing device, named by HMACs under the id key, chained and
//!   pinned — the answer intent, the head, and the fold that says each
//!   decision's effective answer.
//! - `add_link`: the add link's fragment — the route of the new machine's
//!   keyless pairing request, its code and the hash of its keys.
//! - `approval`: a browser device's approval key, the step-up acts it
//!   signs, the pins a machine keeps, and the check a target runs.
//! - `add_machine`: adding a machine by link — the `AddMachine` act a
//!   pinned approval key signs, the rule a machine judges it by, the pins,
//!   the claim, the sealed order and lock mode.
//! - `assistant`: the assistant's two records sealed to the person, its
//!   rules, plans and allow-list, and the basis check every target runs.
//! - `permission`: a Claude Code permission prompt held for the phone, and
//!   the RFC 8785 input hash an Allow's approval signs.
//! - `lists`: lists, their tasks, and decisions — the records the daemon
//!   of the machine where work runs keeps, and their wire shapes.
//! - `people_list`: a workspace's signed, chained list of people, admins
//!   and named clusters' people, and its verifier (the clusters spec).
//! - `cluster`: a machine's record, signed by its owner, that it is in a
//!   cluster, with what it shares with teammates.
//! - `presence`: a host's announcement of itself — its instances, models,
//!   directories and session ids — sealed to the person's devices.
//! - `host_command`: a command one device sends a host, and the host's
//!   answer, each sealed and bound to its id and both devices.
//! - `logins`: a machine's logins handed to another of the person's
//!   machines — the `logins` answer's record, sealed to the asking machine
//!   alone, and the type every login byte is held in.
//! - `relay_ticket`, `relay_link`: the registry's signed word that a device
//!   may join a relay channel, and the sealed frames sent over one.
//! - `revision`: artifact revisions' ledger — the signed, hash-chained
//!   entries, their JSON export and the verifier.
//! - `direction`: Direction's contract — the start-or-continue request,
//!   its decision, titles, the failure catalog, and the hooks and fakes
//!   the units build on.
//! - `protocol`: the typed commands, events and log lines every client
//!   speaks, and the daemon's frame-envelope layout (`protocol::frame`).
//!
//! # What the core asks of its platform
//!
//! It does no I/O and builds for `wasm32-unknown-unknown` (`make
//! core-wasm`): no networking, no filesystem, no home directory, no libc
//! of its own. What it needs from outside comes through three seams, and
//! nothing else:
//!
//! - **Randomness**: every key and nonce is drawn through `getrandom` — the
//!   operating system's on a native target, the browser's
//!   `crypto.getRandomValues` on wasm32 (getrandom's `wasm_js` backend,
//!   which this crate's manifest turns on for that target alone). hpke and
//!   SPAKE2 draw from the same source. A dependent builds for the browser
//!   with nothing more to configure.
//! - **Time**: the core never reads a clock (no `SystemTime::now`, no
//!   `Instant::now`, no `jiff::Timestamp::now`). A function that judges
//!   time takes it from its caller: `relay_ticket::verify(.., now)` in unix
//!   seconds, `status::quiet_for(.., received, now)` and a board's
//!   `published` as `jiff::Timestamp`s. gruntas-client's
//!   `relay_ticket::now` is the CLI's system clock; a browser passes
//!   `Date.now()`.
//! - **Keys at rest**: only through `keystore::KeyStorage`, synchronous,
//!   bytes in and bytes out, one slot at a time. `Keystore` makes every
//!   rule over it; the platform supplies a storage, never a rule
//!   (R-CLIENT-1, R-CLIENT-4).
//!
//! The design, and what a hostile server can and cannot learn from it, is
//! `docs/security/crypto.md` (R-OSS-1).

pub mod add_link;
pub mod add_machine;
pub mod approval;
pub mod assistant;
pub mod board;
pub mod chat;
pub mod cluster;
pub mod device_chain;
pub mod direction;
pub mod e2e;
pub mod enrol;
pub mod host_command;
pub mod keystore;
pub mod lists;
pub mod logins;
pub mod machine_names;
pub mod memory;
pub mod pairing;
pub mod pairing_code;
pub mod pairing_payload;
pub mod people_list;
pub mod permission;
pub mod presence;
pub mod protocol;
pub mod recovery;
pub mod relay_link;
pub mod relay_ticket;
pub mod remote;
pub mod restore_blob;
pub mod revision;
pub mod ring;
pub mod session_record;
pub mod shell;
pub mod status;
pub mod store;
pub mod teammate;
pub mod user_key;
pub mod workspace_invite;
pub mod workspace_key;

/// A secret the caller holds for a moment — the kit's words — wiped on drop.
pub use zeroize::Zeroizing;
