//! Rings from the machine that has the news (the Telegram spec, D7,
//! R-TG-5): what rings, when, with what, and what a ring's nonce opens.
//!
//! **What rings.** This machine rings for its own events, read from its
//! change log (`god::changes`) and its board (`Watch::observe`):
//!
//! - a decision opened that no rule answered: at once when no rule of the
//!   person's could answer it (the assistant off, this machine outside its
//!   reach, the decision not reversible, no rule naming its project, kind,
//!   list and labels); otherwise once the assistant's rule check had its
//!   time (`RULE_CHECK`: a collection, its batch and a run), if it is
//!   still open then;
//! - a decision answered under a rule (`rule_answer`) and a list finished
//!   (`list_finished`), always sent with their class: the registry drops
//!   the classes the person left off (D8);
//! - a list failed, and a holder gone, said as its agent having stopped.
//!   The change log holds only this machine's lists' events (its module
//!   docs), so of the machines holding a copy one rings;
//! - a session input-required for over `STALL` that says what it waits for
//!   (`waits_for`): its agent's report, once for those words however often
//!   it goes back to work in between, or a permission prompt still
//!   unanswered, once per stall. A wait nobody described never rings.
//!
//! - a permission prompt held for the phone (D12, `daemon::held`), class
//!   `permission`: an unattended session's at once, an attended one's once
//!   it is `ATTENDED_WAIT` open, and only then; its session's wait never
//!   rings as a stall.
//!
//! The designated daemon rings the brief, the evening wrap and a failed
//! plan step through `ring` (`super::designated`).
//!
//! **What a ring carries** is `ring::RingRequest`: the class, a count (the
//! open decisions for `decision`, the stalled sessions for `stalled`, else
//! 1), the machine's name and fingerprint, a fresh nonce and the digest of
//! this machine's own id for the event; never a title, a question or any
//! other text an agent wrote. The digest is keyed by a secret this
//! machine keeps beside its nonces (`ring::digest`), so the registry cannot
//! confirm a guess at a project or list behind it.
//!
//! **Kept.** Each nonce, with its class, what it rang for and when, is kept
//! for `ring::NONCE_KEPT` in `NONCES`, a file of its own; an event whose
//! digest is there already never rings again. The rings not yet taken by
//! the registry wait in `FILE`'s outbox with the change log's cursor, the
//! decisions waiting on the rule check and the stalls; `flush` sends them
//! on the presence publisher's thread, outside the files' lock, a failure
//! tried again after a backoff (`BACKOFF` doubling to `BACKOFF_MOST`) and
//! never blocking the daemon, for `kept_for` its class, and one dropped
//! for its age is said in host.log; one the registry refuses
//! as malformed is dropped, so it holds up none behind it, and a decision's
//! or a permission prompt's ring whose decision is answered or withdrawn
//! before it went is dropped unsent, however it was answered. `resolve`
//! answers the `ring` host command.
//!
//! **Where.** The daemon's directory is gone with a restart of the machine
//! where it is on a `tmpfs` (Linux's `XDG_RUNTIME_DIR`), so the daemon keeps
//! the files under gruntas's home (`keep_in`) and leaves their place in
//! `PLACE` for every other process.

use super::chat::{self, Spoken};
use super::god::changes;
use crate::daemon::lists::Store;
use crate::daemon::registry::write_private_synced;
use gruntas_client::assistant::{label_set, AssistantRecord};
use gruntas_client::chat::ChatSend;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, ListEvent};
use gruntas_client::lists::{Decision, DecisionState};
use gruntas_client::protocol::OriginRole;
pub use gruntas_client::ring::Item;
use gruntas_client::ring::{self, Class, Rang, RingRequest};
use gruntas_client::status::{Task, TaskState};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The nonces rung, beside the daemon's other state.
pub const NONCES: &str = "ring-nonces.json";
/// The outbox and what the watch has seen.
pub const FILE: &str = "rings.json";
/// How long a session is input-required before it rings (D7).
pub const STALL: SignedDuration = SignedDuration::from_mins(5);
/// How long an attended session's permission prompt waits for its own
/// dialog before it rings (D12).
pub const ATTENDED_WAIT: SignedDuration = SignedDuration::from_mins(2);
/// How long a decision a rule could answer waits for the assistant's rule
/// check: a collection and its batch (`triggers::BATCH_MOST`, after the
/// 2-minute collection), and a run (`assistant::RUN_LIMIT`).
pub const RULE_CHECK: SignedDuration = SignedDuration::from_mins(2 + 3 + 10);
/// How long a ring the registry has not taken is tried (R-TG-5): one that
/// is only about now, as a stall or a brief is.
pub const OUTBOX_KEPT: SignedDuration = SignedDuration::from_hours(24);

/// How long a waiting ring of `class` is tried: a decision's and a list's
/// for as long as its nonce opens it, since no other machine says it.
pub fn kept_for(class: Class) -> SignedDuration {
    match class {
        Class::Decision | Class::RuleAnswer | Class::ListFinished | Class::ListFailed | Class::HolderGone => ring::NONCE_KEPT,
        _ => OUTBOX_KEPT,
    }
}
/// The first wait after a failed send, doubled per failure.
pub const BACKOFF: SignedDuration = SignedDuration::from_secs(15);
pub const BACKOFF_MOST: SignedDuration = SignedDuration::from_mins(10);
/// The most rings waiting; past it the oldest go.
const MOST_WAITING: usize = 1000;
/// The most pages of the change log one look reads.
const PAGES: usize = 64;

/// One thread at a time reads and writes both files: the presence
/// publisher's, the designated daemon's and the command workers'.
static LOCK: Mutex<()> = Mutex::new(());
/// And one process: a command outside the daemon queues a ring too (the
/// machine names spec's, `renames::ring`).
const FILE_LOCK: &str = "rings.lock";
/// In the daemon's directory, where the files are kept instead (`keep_in`).
const PLACE: &str = "rings-place";

/// The directory the files of the daemon in `dir` are in: `dir`, or the one
/// `keep_in` moved them to.
pub fn place(dir: &Path) -> PathBuf {
    std::fs::read_to_string(dir.join(PLACE)).ok().map(|p| PathBuf::from(p.trim())).filter(|p| p.is_dir()).unwrap_or_else(|| dir.to_path_buf())
}

/// The files of the daemon in `dir` kept in `home` from now on, those `dir`
/// holds (an older daemon's) moved there unless it has its own.
pub fn keep_in(dir: &Path, home: &Path) -> std::io::Result<()> {
    if place(dir) == home {
        return Ok(());
    }
    use std::os::unix::fs::DirBuilderExt;
    let _held = locked(dir);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(home)?;
    // The outbox first, as `with` saves them.
    for file in [FILE, NONCES] {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) if !home.join(file).exists() => write_private_synced(home, file, &bytes)?,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    write_private_synced(dir, PLACE, home.to_string_lossy().as_bytes())?;
    for file in [FILE, NONCES] {
        let _ = std::fs::remove_file(dir.join(file));
    }
    Ok(())
}

/// `LOCK`, and `FILE_LOCK` in `dir` while it can be taken: a directory not
/// made yet has no other process to keep out.
fn locked(dir: &Path) -> (std::sync::MutexGuard<'static, ()>, Option<std::fs::File>) {
    let held = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    (held, crate::usage::lock(&place(dir).join(FILE_LOCK)).ok())
}

/// A nonce kept: what it rang for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    nonce: String,
    class: Class,
    item: Item,
    at: String,
    digest: String,
    /// What the ring said, when it carried content: its message's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    said: Option<Said>,
}

/// The label parts of a ring that carried content, which the edit that
/// shows its answer keeps (D8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Said {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub kind: String,
}

/// A ring this machine sent for an item: its nonce, which its messages'
/// ids derive from (`chat::message_id`), and what it said, if it did.
#[derive(Debug, Clone, PartialEq)]
pub struct Rung {
    pub nonce: String,
    pub said: Option<Said>,
}

/// The rings this machine rang for `decision`, newest first.
pub fn rung_for(dir: &Path, decision: &str) -> Vec<Rung> {
    let Ok(nonces) = load::<Nonces>(dir, NONCES) else { return Vec::new() };
    nonces.rung.into_iter().rev().filter(|k| matches!(&k.item, Item::Decision { decision: d, .. } if d == decision)).map(|k| Rung { nonce: k.nonce, said: k.said }).collect()
}

/// The rings with these nonces that the registry has not taken yet,
/// dropped: their decision was just answered in the chat. `flush` drops a
/// decision's or a permission prompt's ring whose decision is closed however
/// it was answered (`closed`); this also takes a rule's answer's ring, which
/// an answer in the chat overrides (R-TC-3).
pub fn withdraw(dir: &Path, nonces: &[String]) -> std::io::Result<()> {
    with(dir, |_, o| o.waiting.retain(|w| !nonces.contains(&w.nonce)))
}

/// Whether `w` is a decision's or a permission prompt's ring whose decision
/// is no longer open in `store`: answered (in the chat, the Mini App, at the
/// terminal, by an agent or a rule) or withdrawn. A ring that went out now
/// would carry buttons for a question that is closed. A rule's answer's ring
/// is about an answered decision, so it is never one.
fn closed(store: Option<&Store>, rung: &[Kept], w: &Waiting) -> bool {
    if !matches!(w.class, Class::Decision | Class::Permission) {
        return false;
    }
    let Some(store) = store else { return false };
    rung.iter()
        .find(|k| k.nonce == w.nonce)
        .and_then(|k| match &k.item {
            Item::Decision { decision, .. } => store.decision(decision),
            _ => None,
        })
        .is_some_and(|d| d.state != DecisionState::Open)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Nonces {
    /// The digests' key: 32 random bytes, hex, made on first use.
    #[serde(default)]
    key: String,
    #[serde(default)]
    rung: Vec<Kept>,
}

impl Nonces {
    fn key(&mut self) -> Vec<u8> {
        if self.key.len() != 64 {
            self.key = format!("{}{}", ring::nonce(), ring::nonce());
        }
        self.key.as_bytes().to_vec()
    }
}

/// A ring the registry has not taken yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    class: Class,
    count: u32,
    nonce: String,
    digest: String,
    queued: String,
    #[serde(default)]
    tries: u32,
    next: String,
    /// What the ring says in the chat; none for one that rings content-free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spoken: Option<Spoken>,
}

/// A decision a rule could answer, waiting for the rule check until `until`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checking {
    decision: String,
    until: String,
}

/// A session seen input-required: since when, for what (`waits_for`), and
/// whether it rang.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stall {
    since: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    words: Option<String>,
    #[serde(default)]
    rung: bool,
    /// Whether it is a prompt at its terminal (a tool to allow, a question
    /// to answer), not its agent's own words.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    prompt: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outbox {
    /// The change log's `at` read up to; none before the first look, which
    /// rings none of what is already there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<String>,
    #[serde(default)]
    checking: Vec<Checking>,
    #[serde(default)]
    stalls: BTreeMap<String, Stall>,
    #[serde(default)]
    waiting: Vec<Waiting>,
}

/// `file` read: the default when there is none yet, and an error when it
/// does not read, so it is never saved over.
fn load<T: Default + for<'de> Deserialize<'de>>(dir: &Path, file: &str) -> std::io::Result<T> {
    match std::fs::read(place(dir).join(file)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{file} does not read: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

fn save<T: Serialize>(dir: &Path, file: &str, v: &T) -> std::io::Result<()> {
    write_private_synced(&place(dir), file, &serde_json::to_vec(v).map_err(std::io::Error::other)?)
}

fn at(s: &str) -> Option<Timestamp> {
    s.parse().ok()
}

/// Both files, loaded under `LOCK`, changed by `f` and saved when they
/// changed: the outbox first, so a ring whose digest is kept is never one
/// that was not queued.
fn with<T>(dir: &Path, f: impl FnOnce(&mut Nonces, &mut Outbox) -> T) -> std::io::Result<T> {
    let _held = locked(dir);
    let (mut nonces, mut outbox): (Nonces, Outbox) = (load(dir, NONCES)?, load(dir, FILE)?);
    let before = (serde_json::to_vec(&nonces).ok(), serde_json::to_vec(&outbox).ok());
    let out = f(&mut nonces, &mut outbox);
    if serde_json::to_vec(&outbox).ok() != before.1 {
        save(dir, FILE, &outbox)?;
    }
    if serde_json::to_vec(&nonces).ok() != before.0 {
        save(dir, NONCES, &nonces)?;
    }
    Ok(out)
}

/// A ring for `event`, this machine's own id for it, queued at `now`: a
/// fresh nonce kept beside `item`. Whether it was queued: an event that
/// rang already does not ring again.
pub fn ring(dir: &Path, class: Class, count: u32, item: Item, event: &str, now: Timestamp) -> std::io::Result<bool> {
    ring_saying(dir, class, count, item, event, now, None)
}

/// `ring`, saying `spoken` in the chat (D8) where the registry takes it.
pub fn ring_saying(dir: &Path, class: Class, count: u32, item: Item, event: &str, now: Timestamp, spoken: Option<Spoken>) -> std::io::Result<bool> {
    with(dir, |n, o| queue(n, o, class, count, item, event, now, spoken))
}

#[allow(clippy::too_many_arguments)]
fn queue(n: &mut Nonces, o: &mut Outbox, class: Class, count: u32, item: Item, event: &str, now: Timestamp, spoken: Option<Spoken>) -> bool {
    let digest = ring::digest(&n.key(), event);
    let oldest = now - ring::NONCE_KEPT;
    n.rung.retain(|k| at(&k.at).is_some_and(|t| t > oldest));
    if n.rung.iter().any(|k| k.digest == digest) {
        return false;
    }
    let nonce = ring::nonce();
    let said = spoken.as_ref().map(|s| Said { project: s.project.clone(), kind: s.kind.clone() });
    n.rung.push(Kept { nonce: nonce.clone(), class, item, at: now.to_string(), digest: digest.clone(), said });
    o.waiting.push(Waiting { class, count: count.max(1), nonce, digest, queued: now.to_string(), tries: 0, next: now.to_string(), spoken });
    let over = o.waiting.len().saturating_sub(MOST_WAITING);
    o.waiting.drain(..over);
    true
}

/// What showing a decision's card again came to.
#[derive(Debug, PartialEq)]
pub enum Shown {
    /// Queued: it goes out with the next flush, as an answer to the person.
    Queued,
    /// No open decision by that id on this machine.
    NotOpen,
}

/// The card of the open decision `decision` sent to the chat again (the
/// chat-first spec, D8): when Gruntas is asked what waits, so the person
/// answers with a tap rather than in words, and for a decision whose first
/// card never reached them (one that opened before their Telegram was bound).
/// A new nonce each time, so its Face ID button opens it; never silent and
/// never counted as a ring, since it answers the person.
pub fn show(dir: &Path, store: &Store, decision: &str, now: Timestamp) -> std::io::Result<Shown> {
    let Some(d) = store.decisions().iter().find(|d| d.id == decision && d.state == DecisionState::Open) else { return Ok(Shown::NotOpen) };
    let spoken = match d.permission {
        Some(_) => return Ok(Shown::NotOpen),
        None => Spoken { answer: true, ..chat::decision(d) },
    };
    with(dir, |n, o| queue(n, o, Class::Decision, 1, decision_item(d), &format!("shown:{}:{now}", d.id), now, Some(spoken)))?;
    Ok(Shown::Queued)
}

/// `showDecision` answered (the chat-first spec, D8): `shown` once the card
/// is queued, refused `no_decision` when no open decision here has that id.
pub fn show_answer(dir: &Path, decision: &str, now: Timestamp) -> HostAnswer {
    let store = match Store::read(dir, now) {
        Ok(s) => s,
        Err(e) => return HostAnswer::refused("host_failed", format!("this machine's lists could not be read: {e}")),
    };
    match show(dir, &store, decision, now) {
        Ok(Shown::Queued) => HostAnswer::Shown { decision: decision.to_string() },
        Ok(Shown::NotOpen) => HostAnswer::refused("no_decision", format!("no open decision {decision} on this machine")),
        Err(e) => HostAnswer::refused("host_failed", format!("the card could not be kept to send: {e}")),
    }
}

/// A nonce kept for `item` without a ring (a chat message's Face ID button
/// opens the Mini App by it, D4): one per `event`, as a ring's is.
pub fn nonce_for(dir: &Path, class: Class, item: Item, event: &str, now: Timestamp) -> std::io::Result<String> {
    with(dir, |n, _| {
        let digest = ring::digest(&n.key(), event);
        if let Some(k) = n.rung.iter().find(|k| k.digest == digest) {
            return k.nonce.clone();
        }
        let nonce = ring::nonce();
        n.rung.push(Kept { nonce: nonce.clone(), class, item, at: now.to_string(), digest, said: None });
        nonce
    })
}

/// Whether a session's prompt, answered only at its terminal, rang and still
/// waits there. Yes when that can't be read.
pub fn prompted(dir: &Path) -> bool {
    load::<Outbox>(dir, FILE).map_or(true, |o| o.stalls.values().any(|s| s.rung && s.prompt))
}

/// The answer to `ring { nonce }` at `now`: what it names, or
/// `unknown_ring` for one this machine does not hold or held too long.
/// The answer carries this machine's `remote` level, which also says it
/// takes chat acts (the chat-first Telegram spec, D22).
pub fn resolve(dir: &Path, nonce: &str, now: Timestamp, remote: gruntas_client::remote::Remote) -> HostAnswer {
    let refused = || HostAnswer::refused(ring::UNKNOWN_RING, "this machine rang nothing with that nonce in the last 7 days. Open Needs you");
    if !ring::nonce_shaped(nonce) {
        return refused();
    }
    // Written whole and renamed into place: read without `LOCK`, so a send
    // in progress never holds up the answer.
    let Ok(nonces) = load::<Nonces>(dir, NONCES) else {
        return HostAnswer::refused("unreadable", format!("this machine's {NONCES} could not be read"));
    };
    match nonces.rung.into_iter().find(|k| k.nonce == nonce) {
        Some(k) if at(&k.at).is_some_and(|t| now < t + ring::NONCE_KEPT) => HostAnswer::Ring(Box::new(Rang { class: k.class, item: k.item, at: k.at, remote: Some(remote.name().into()) })),
        _ => refused(),
    }
}

/// Why a ring did not go: `Later` is tried again after its backoff;
/// `Final` (the registry refused the ring itself as malformed) never is.
#[derive(Debug, Clone, PartialEq)]
pub enum Unsent {
    Later(String),
    Final(String),
    /// The registry has no route for it (a chat message to a registry
    /// before the chat): the caller falls back to what it sent before.
    Unsupported,
}

/// Where a ring goes: the registry (`gruntas_api::Client::ring`), or a
/// test's stand-in.
pub trait Ringer {
    fn ring(&self, r: &RingRequest) -> Result<(), Unsent>;

    /// A message for the chat (R-TC-1). `Unsupported` where the registry
    /// has no chat.
    fn chat(&self, _: &ChatSend) -> Result<(), Unsent> {
        Err(Unsent::Unsupported)
    }
}

impl Ringer for gruntas_api::Client {
    fn ring(&self, r: &RingRequest) -> Result<(), Unsent> {
        gruntas_api::Client::ring(self, r).map_err(|e| {
            let words = format!("{} ({})", super::announce::words(&e), e.code());
            if matches!(e.status, 400 | 413 | 422) { Unsent::Final(words) } else { Unsent::Later(words) }
        })
    }

    fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
        gruntas_api::Client::chat_send(self, m).map_err(|e| {
            let words = format!("{} ({})", super::announce::words(&e), e.code());
            match e.status {
                404 | 405 | 501 => Unsent::Unsupported,
                400 | 413 | 422 => Unsent::Final(words),
                _ => Unsent::Later(words),
            }
        })
    }
}

/// The waiting rings due at `now` sent as the machine `name` with device
/// `me`, outside `LOCK`; one refused waits its backoff and the rest due wait
/// as long, one refused as malformed goes, one older than `kept_for` its
/// class goes (both said in host.log), and one whose decision is no longer open goes
/// unsent (`closed`), however it was answered. The failure to try again
/// after, if any.
pub fn flush(dir: &Path, to: &dyn Ringer, name: &str, me: &DeviceId, now: Timestamp) -> Result<(), String> {
    let fresh = |w: &Waiting| at(&w.queued).is_some_and(|t| t > now - kept_for(w.class));
    // Read before `LOCK`, as `observe` does; unreadable, no ring is closed.
    let store = Store::read(dir, now).ok();
    let (due, shut): (Vec<Waiting>, Vec<String>) = {
        let _held = locked(dir);
        let waiting = load::<Outbox>(dir, FILE).map_err(|e| e.to_string())?.waiting;
        let rung = load::<Nonces>(dir, NONCES).map(|n| n.rung).unwrap_or_default();
        let shut: Vec<String> = waiting.iter().filter(|w| closed(store.as_ref(), &rung, w)).map(|w| w.nonce.clone()).collect();
        (waiting.into_iter().filter(|w| fresh(w) && !shut.contains(&w.nonce) && !at(&w.next).is_some_and(|t| t > now)).collect(), shut)
    };
    let machine = ring::machine_name(name);
    let mut gone: Vec<String> = shut;
    let mut failed: Option<(String, String)> = None;

    for w in &due {
        // The newest thing in the chat from here on, which a "yes" typed next
        // may be about: also one whose sending was not answered for.
        if let Err(e) = super::follow::sent(dir, &w.nonce, now) {
            eprintln!("gruntas: that a ring is the newest message in the chat was not kept: {e}");
        }
        // With content, through the chat; a registry that has none gets
        // the ring as it was.
        if let Some(spoken) = &w.spoken {
            let mut result = Ok(());
            for m in chat::messages(&machine, w.class, &w.nonce, spoken) {
                result = to.chat(&m);
                if result.is_err() {
                    break;
                }
            }
            match result {
                Ok(()) => {
                    gone.push(w.nonce.clone());
                    continue;
                }
                Err(Unsent::Final(e)) => {
                    gone.push(w.nonce.clone());
                    eprintln!("gruntas: the registry refused one of this machine's rings, which is dropped: {e}");
                    continue;
                }
                Err(Unsent::Later(e)) => {
                    failed = Some((w.nonce.clone(), e));
                    break;
                }
                Err(Unsent::Unsupported) => {}
            }
        }
        let r = RingRequest { class: w.class, count: w.count, machine: machine.clone(), fingerprint: me.to_string(), nonce: w.nonce.clone(), digest: w.digest.clone() };
        match to.ring(&r) {
            Ok(()) => gone.push(w.nonce.clone()),
            Err(Unsent::Final(e)) => {
                gone.push(w.nonce.clone());
                eprintln!("gruntas: the registry refused one of this machine's rings, which is dropped: {e}");
            }
            Err(Unsent::Later(e)) => {
                failed = Some((w.nonce.clone(), e));
                break;
            }
            Err(Unsent::Unsupported) => {
                failed = Some((w.nonce.clone(), "the registry has no route for a ring".into()));
                break;
            }
        }
    }
    let _held = locked(dir);
    let mut o: Outbox = load(dir, FILE).map_err(|e| e.to_string())?;
    let before = o.waiting.clone();
    for w in o.waiting.iter().filter(|w| !fresh(w) && !gone.contains(&w.nonce)) {
        eprintln!("gruntas: a {} ring queued at {} was never taken by the registry and is dropped for its age", w.class.as_str(), w.queued);
    }
    o.waiting.retain(|w| fresh(w) && !gone.contains(&w.nonce));
    if let Some((nonce, _)) = &failed {
        let tries = o.waiting.iter().find(|w| w.nonce == *nonce).map_or(1, |w| w.tries + 1);
        let wait = BACKOFF.checked_mul(1 << tries.saturating_sub(1).min(16)).unwrap_or(BACKOFF_MOST).min(BACKOFF_MOST);
        let retry = (now + wait).to_string();
        for w in o.waiting.iter_mut().filter(|w| due.iter().any(|d| d.nonce == w.nonce)) {
            if w.nonce == *nonce {
                w.tries = tries;
            }
            w.next = retry.clone();
        }
    }
    if o.waiting != before {
        save(dir, FILE, &o).map_err(|e| format!("{FILE} could not be written: {e}"))?;
    }
    failed.map_or(Ok(()), |(_, e)| Err(e))
}

/// Whether a rule of `record`'s could answer `d` on this machine `me`: the
/// assistant on with `me` in its reach, and a rule the basis check
/// (`assistant::basis::rule_answer`) would take for it.
fn ruled(record: Option<&AssistantRecord>, me: &DeviceId, d: &Decision) -> bool {
    let Some(r) = record else { return false };
    let Some(des) = r.current() else { return false };
    let me = me.to_string();
    d.reversible
        && des.reach.iter().any(|m| m.eq_ignore_ascii_case(&me))
        && r.rules.iter().any(|rule| rule.project == d.project && d.kind.as_deref() == Some(rule.kind.as_str()) && rule.list.as_ref().is_none_or(|l| *l == d.list) && label_set(&d.options).as_ref() == Some(&rule.labels))
}

fn open_count(store: &Store) -> u32 {
    store.decisions().iter().filter(|d| d.state == DecisionState::Open).count() as u32
}

fn decision_item(d: &Decision) -> Item {
    Item::Decision { decision: d.id.clone(), project: d.project.clone(), list: d.list.clone() }
}

/// This machine's own events looked at, as the presence publisher sees
/// them: its change log, its lists and its board's `tasks`.
/// While the lists cannot be read the change log is left unread, so no
/// decision's event is passed over.
/// `prompts_allow`: this machine's `permissionPrompts` is `allow`, so a
/// permission prompt's ring offers Allow with Face ID beside Deny (D4).
pub fn observe(dir: &Path, tasks: &[Task], record: Option<&AssistantRecord>, me: &DeviceId, prompts_allow: bool, now: Timestamp) -> std::io::Result<()> {
    let store = Store::read(dir, now).ok();
    with(dir, |n, o| look(dir, n, o, store.as_ref(), tasks, record, me, prompts_allow, now))
}

/// What a list's ring says: its title, and for a failed one the tasks that
/// failed with their notes (the reason), for one whose agent stopped how
/// many of its tasks are left.
fn list_spoken(store: Option<&Store>, project: &str, key: &str, class: Class) -> Spoken {
    use gruntas_client::lists::ListTaskState;
    let list = store.and_then(|s| s.list(project, key));
    let title = list.map_or_else(|| key.to_string(), |l| l.title.clone());
    let (kind, text) = match class {
        Class::ListFinished => ("List finished", title.clone()),
        Class::HolderGone => {
            let left = list.map_or(0, |l| l.tasks.iter().filter(|t| !matches!(t.state, ListTaskState::Done | ListTaskState::Dropped)).count());
            let left = match (list.map_or(0, |l| l.tasks.len()), left) {
                (0, _) => "It has no tasks yet, and it is not finished.".to_string(),
                (_, 0) => "No tasks are left, but it was not marked finished.".to_string(),
                (all, 1) => format!("1 of {all} tasks is left."),
                (all, n) => format!("{n} of {all} tasks are left."),
            };
            ("Agent stopped", format!("**{}**\nIts agent stopped. {left}", title.replace("**", "")))
        }
        _ => {
            let why: Vec<String> = list.map(|l| l.tasks.iter().filter(|t| t.state == ListTaskState::Failed).map(|t| t.note.as_ref().map_or_else(|| t.title.clone(), |n| format!("{}: {n}", t.title))).collect()).unwrap_or_default();
            ("List failed", if why.is_empty() { format!("{title} failed.") } else { format!("{title} failed.\n{}", why.join("\n")) })
        }
    };
    chat::plain(chat::project_name(project), kind, &lists_clean(&text))
}

/// What an input-required session waits for, in words: its agent's report
/// (its summary, and what it says it is blocked on), the tool a permission
/// prompt asks for, or why gruntas stopped it. None when nobody said.
pub(crate) fn waits_for(t: &Task) -> Option<String> {
    let g = &t.metadata.gruntas;
    let said = t.status.message.as_ref().map(|m| (m, lists_clean(&m.summary()))).filter(|(_, s)| !s.is_empty());
    if g.state_source == Some(gruntas_client::status::Provenance::Harness) {
        // The agent's last report is about its work, not about this wait.
        return match &g.waiting_on {
            Some(tool) => Some(format!("It asks to run {}", lists_clean(&tool.value))),
            None => said.filter(|(m, _)| !m.message_id.starts_with("report-")).map(|(_, s)| s),
        };
    }
    let (message, summary) = said?;
    let blocked = t.history.iter().rev().find(|h| h.message_id == message.message_id).and_then(|h| h.metadata.as_ref()).and_then(|m| m.report.blocked_on.as_deref()).map(lists_clean).filter(|b| !b.is_empty() && !summary.contains(b.as_str()));
    Some(blocked.map_or_else(|| summary.clone(), |b| format!("{summary}\nNeeds: {b}")))
}

/// A waiting session's ring: what it waits for, under its project; a session
/// outside any names itself by its title.
fn stall_spoken(t: &Task, words: &str) -> Spoken {
    let g = &t.metadata.gruntas;
    let project = g.project.as_ref().map(|p| p.value.as_str()).filter(|p| *p != gruntas_client::project::NOT_A_REPO).and_then(chat::project_name);
    let text = match g.title.as_ref().filter(|_| project.is_none()) {
        Some(title) => format!("{}\n{words}", lists_clean(&title.value)),
        None => words.to_string(),
    };
    Spoken { item: Some(gruntas_client::chat::ChatItem::Session { session: t.id.clone() }), ..chat::plain(project, "Waiting", &text) }
}

fn lists_clean(s: &str) -> String {
    s.lines().map(gruntas_client::lists::clean).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// A rename's list finishing or its holder gone (machine names D10): not
/// rung, since the list is the decision alone, the change rings itself,
/// and the session that asked has usually gone.
fn rename_list_end(l: &gruntas_client::host_command::ListChange) -> bool {
    l.project == gruntas_client::project::NOT_A_REPO && l.key.starts_with(super::renames::LIST_PREFIX) && matches!(l.event, ListEvent::ListFinished | ListEvent::HolderGone)
}
#[allow(clippy::too_many_arguments)]
fn look(dir: &Path, n: &mut Nonces, o: &mut Outbox, store: Option<&Store>, tasks: &[Task], record: Option<&AssistantRecord>, me: &DeviceId, prompts_allow: bool, now: Timestamp) {
    // The change log's list events since the last look.
    let mut since = o.since.clone().unwrap_or_else(|| now.to_string());
    for _ in 0..if store.is_some() { PAGES } else { 0 } {
        let page = changes::since_in(dir, &since);
        if page.changes.is_empty() {
            break;
        }
        since = page.at.clone();
        for c in page.changes {
            let Some(l) = c.list.filter(|l| !rename_list_end(l)) else { continue };
            let find = |id: &Option<String>| store.and_then(|s| s.decisions().iter().find(|d| Some(&d.id) == id.as_ref()));
            let list = Item::List { project: l.project.clone(), list: l.key.clone() };
            // Named by what happened, never by when it was logged: a log
            // begun again rings none of it twice. An agent that stopped is
            // named by which stop it is: one taken up again stops anew.
            let ended = store.and_then(|s| s.list(&l.project, &l.key)).and_then(|l| l.finished_at.clone()).unwrap_or_else(|| c.at.clone());
            let event = |class: Class| format!("{}:{}\u{0}{}\u{0}{}", class.as_str(), l.project, l.key, if class == Class::HolderGone { format!("{}\u{0}{}", c.session, l.resumed.unwrap_or(0)) } else { ended.clone() });
            match l.event {
                ListEvent::DecisionOpened => match find(&l.decision) {
                    // A held permission prompt rings as one, below.
                    Some(d) if d.permission.is_some() => {}
                    // A messaged session's decision is its follow-up's.
                    Some(d) if super::follow::claims(dir, d) => {}
                    Some(d) if d.state == DecisionState::Open && ruled(record, me, d) => {
                        o.checking.push(Checking { decision: d.id.clone(), until: (now + RULE_CHECK).to_string() });
                    }
                    Some(d) if d.state == DecisionState::Open => {
                        queue(n, o, Class::Decision, store.map_or(1, open_count), decision_item(d), &format!("decision:{}", d.id), now, Some(chat::decision(d)));
                    }
                    _ => {}
                },
                ListEvent::DecisionAnswered => {
                    if let Some(d) = find(&l.decision).filter(|d| d.answer.as_ref().is_some_and(|a| a.by.role == Some(OriginRole::Assistant))) {
                        queue(n, o, Class::RuleAnswer, 1, decision_item(d), &format!("rule_answer:{}", d.id), now, Some(chat::rule_answer(d)));
                    }
                }
                ListEvent::ListFinished => _ = queue(n, o, Class::ListFinished, 1, list, &event(Class::ListFinished), now, Some(list_spoken(store, &l.project, &l.key, Class::ListFinished))),
                ListEvent::ListFailed => _ = queue(n, o, Class::ListFailed, 1, list, &event(Class::ListFailed), now, Some(list_spoken(store, &l.project, &l.key, Class::ListFailed))),
                ListEvent::HolderGone => _ = queue(n, o, Class::HolderGone, 1, list, &event(Class::HolderGone), now, Some(list_spoken(store, &l.project, &l.key, Class::HolderGone))),
                ListEvent::Other => {}
            }
        }
    }
    o.since = Some(since);

    // The decisions waiting on the rule check: gone once answered or
    // withdrawn, rung once it had its time and they are still open. Lists
    // that did not read keep them for the next look.
    if let Some(store) = store {
        let checking = std::mem::take(&mut o.checking);
        for c in checking {
            let Some(d) = store.decisions().iter().find(|d| d.id == c.decision && d.state == DecisionState::Open) else { continue };
            if super::follow::claims(dir, d) {
                continue;
            }
            if at(&c.until).is_some_and(|t| now < t) {
                o.checking.push(c);
            } else {
                queue(n, o, Class::Decision, open_count(store), decision_item(d), &format!("decision:{}", d.id), now, Some(chat::decision(d)));
            }
        }
    }

    // The permission prompts held for the phone (D12): an unattended
    // session's at once, an attended one's once its own dialog has had
    // `ATTENDED_WAIT`; each once.
    let held: Vec<&Decision> = store.map(|s| s.decisions().iter().filter(|d| d.permission.is_some() && d.state == DecisionState::Open).collect()).unwrap_or_default();
    for d in &held {
        let attended = d.permission.as_ref().is_some_and(|p| p.attended);
        if !attended || at(&d.opened_at).is_some_and(|t| now.duration_since(t) >= ATTENDED_WAIT) {
            queue(n, o, Class::Permission, held.len() as u32, decision_item(d), &format!("permission:{}", d.id), now, chat::permission_prompt(d, prompts_allow));
        }
    }

    stalls(dir, n, o, &held, tasks, now);
}

/// The stalls. An empty board (`status.json` unread) changes none. A
/// session waiting on a `held` prompt, or on a question its daemon holds
/// (`questions`, the Direction spec, D14), rang for it, never as a stall.
fn stalls(dir: &Path, n: &mut Nonces, o: &mut Outbox, held: &[&Decision], tasks: &[Task], now: Timestamp) {
    if tasks.is_empty() {
        return;
    }
    let asking: Vec<String> = super::questions::waiting(dir, now).into_iter().map(|w| w.session).collect();
    o.stalls.retain(|id, _| tasks.iter().any(|t| t.id == *id && t.status.state == TaskState::InputRequired));
    let mut waits: BTreeMap<&str, (&Task, String)> = BTreeMap::new();
    for t in tasks.iter().filter(|t| t.status.state == TaskState::InputRequired) {
        let words = waits_for(t);
        let s = o.stalls.entry(t.id.clone()).or_insert_with(|| Stall { since: now.to_string(), words: words.clone(), rung: false, prompt: false });
        // Waiting for something else now: a wait of its own.
        if s.words.is_some() && words.is_some() && s.words != words {
            *s = Stall { since: now.to_string(), words: words.clone(), rung: false, prompt: false };
        } else if words.is_some() {
            s.words.clone_from(&words);
        }
        s.prompt = t.metadata.gruntas.waiting_on.is_some();
        if let Some(words) = words {
            waits.insert(&t.id, (t, words));
        }
    }
    let stalled = |s: &Stall| at(&s.since).is_some_and(|t| now.duration_since(t) >= STALL);
    let count = o.stalls.iter().filter(|(id, s)| stalled(s) && waits.contains_key(id.as_str())).count() as u32;
    let due: Vec<(String, String)> = o.stalls.iter().filter(|(_, s)| !s.rung && stalled(s)).map(|(id, s)| (id.clone(), s.since.clone())).collect();
    for (id, since) in due {
        if !held.iter().any(|d| d.opened_by == id) && !asking.contains(&id) {
            // Not described yet: it rings once it is, if it ever is.
            let Some((t, words)) = waits.get(id.as_str()) else { continue };
            // A report rings once for its words, a prompt once a stall.
            let event = match t.metadata.gruntas.state_source {
                Some(gruntas_client::status::Provenance::Harness) => format!("stalled:{id}:{since}"),
                _ => format!("waiting:{id}:{words}"),
            };
            queue(n, o, Class::Stalled, count, Item::Session { session: id.clone() }, &event, now, Some(stall_spoken(t, words)));
        }
        if let Some(s) = o.stalls.get_mut(&id) {
            s.rung = true;
        }
    }
}

#[cfg(test)]
mod tests;
