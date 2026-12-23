//! The daemon holds the central state store's feed (central state spec,
//! D20; R-CST-18): a long-poll the registry answers the moment a host
//! command is sent this machine, so a `message`, `interrupt`, `start` or any
//! other command another device sends is taken within a second or two
//! rather than at the next presence refresh, up to `announce::EVERY` away.
//!
//! **Beside the publisher.** Its own thread, `gruntas-feed`, started with
//! the presence publisher and ending with it; it polls only while the
//! announcement is up (`live`), so a machine that does not sync, or has it
//! off, makes no call (R-SYNC-1). The presence refresh still delivers every
//! unanswered command: it is the fallback for a registry without the feed,
//! a poll that dropped, or this thread ending.
//!
//! **Once.** Both paths hand what they are delivered to the same
//! `Commands`, whose answered-id memory takes each command once: one
//! delivered again, by either path, is answered again as it was, never run
//! again. A poll that dropped is asked again from the same cursor, so the
//! registry carries every command sent since; and a fresh start asks from 0,
//! which carries every one waiting.
//!
//! **Its pace.** A poll that carried anything is asked again at once, as is
//! one held until it lapsed. One answered empty at once — a registry that
//! only short-polls, or a feed with nothing in it yet, which a cursor of 0
//! cannot wait on — is asked again no sooner than `QUICKEST` after the
//! last. One client serves every poll, built again every `FRESH_EVERY` and
//! after a failure. A failed call waits, doubling from a second to a
//! minute; a registry without the feed (a 404), or one refusing the key or
//! the plan, is left `REST`. Each refusal is said once in host.log until a
//! poll goes through. A poll that returns with sync turned off takes
//! nothing and keeps its cursor.
//!
//! **Answers.** A poll that carries an answer intent, a retraction or a
//! list record wakes this daemon's ruler (`answers::Ruler`, central state
//! D13), which rules on and applies the answers to the lists it holds; the
//! first poll, from 0, carries every one waiting. The other records are
//! the store's readers'.

use super::announce::{Announcer, FRESH_EVERY, words};
use super::auto::Config;
use super::commands::Commands;
use gruntas_api::state::Kind;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The least time between two polls that came back at once: a registry
/// that holds none is asked once a second, or every two once it has a
/// cursor to answer from.
const QUICKEST: Duration = Duration::from_secs(1);
const QUICKEST_CURSOR: Duration = Duration::from_secs(2);

/// How long a failed poll waits, at most.
const BACKOFF: Duration = Duration::from_secs(60);

/// How long a registry without the feed, or one refusing this key or the
/// plan, is left before it is asked again.
const REST: Duration = Duration::from_secs(5 * 60);

/// How often the thread looks up from a wait to see whether it should end.
const LOOK: Duration = Duration::from_millis(100);

/// Starts the thread; it ends once `stop` is set. It polls only while
/// `live` says the announcement is up.
pub(crate) fn spawn(
    c: Arc<Config>,
    stop: Arc<AtomicBool>,
    live: Arc<AtomicBool>,
    commands: Arc<Commands>,
) {
    let spawned = std::thread::Builder::new().name("gruntas-feed".into()).spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| follow(&c, &stop, &live, &commands))).is_err() {
            eprintln!("gruntas: this machine stopped holding the registry's feed: its thread panicked; commands from your other devices come with its presence refresh");
        }
    });
    if let Err(e) = spawned {
        eprintln!(
            "gruntas: this machine cannot hold the registry's feed: {e}; commands from your other devices come with its presence refresh"
        );
    }
}

fn follow(c: &Arc<Config>, stop: &AtomicBool, live: &AtomicBool, commands: &Arc<Commands>) {
    let Some(o) = c.announce.as_ref() else { return };
    let mut since = 0;
    let mut failed = 0u32;
    let mut said: HashSet<String> = HashSet::new();
    let mut next_at = Instant::now();
    let mut held: Option<(Announcer, Instant)> = None;
    let ruler = c
        .socket
        .parent()
        .and_then(|dir| super::answers::Ruler::spawn(dir.to_path_buf(), c.sessions.clone()));
    loop {
        if !rest_until(next_at, stop) {
            return;
        }
        if !live.load(Ordering::SeqCst) {
            next_at = Instant::now() + QUICKEST;
            continue;
        }
        // One client across polls, its connection and the person's id kept,
        // built again every `FRESH_EVERY` and after a failed poll.
        if held
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= FRESH_EVERY)
        {
            match (o.keys)(false) {
                Ok(a) => held = Some((a, Instant::now())),
                Err(_) => {
                    // The publisher says why in host.log.
                    held = None;
                    next_at = Instant::now() + QUICKEST_CURSOR;
                    continue;
                }
            }
        }
        let Some((a, _)) = held.as_ref() else {
            continue;
        };
        let asked = Instant::now();
        match a.api.state_feed(since, gruntas_api::state::LONGEST_WAIT) {
            Ok(feed) => {
                // Told to stop while it was held: the take-down is the last
                // word, and the presence refresh delivers it to the next run.
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                // Sync turned off while it was held: nothing taken, and the
                // cursor kept, so the feed carries it again once back on.
                if !live.load(Ordering::SeqCst) {
                    next_at = Instant::now() + QUICKEST;
                    continue;
                }
                failed = 0;
                said.clear();
                let empty = feed.commands.is_empty();
                if let Some(r) = &ruler
                    && feed
                        .records
                        .iter()
                        .map(|r| r.kind)
                        .chain(feed.removed.iter().map(|r| r.kind))
                        .any(|k| matches!(k, Kind::Answer | Kind::Retraction | Kind::List))
                {
                    r.wake();
                }
                // An add's order is the presence refresh's to carry to
                // `add_link`, never a host command's.
                let taken: Vec<_> = feed
                    .commands
                    .into_iter()
                    .filter(|d| !super::add_link::is_order(d, &a.device, &a.keys, &a.chain))
                    .collect();
                if !taken.is_empty() {
                    let host = a
                        .chain
                        .devices()
                        .iter()
                        .find(|d| d.id() == a.device)
                        .map(|d| d.name.clone())
                        .unwrap_or_default();
                    Commands::take(commands, c, a, &host, taken);
                }
                // Something came: asked again at once. Nothing came, at
                // once: no sooner than the least time after the last.
                let empty =
                    empty && feed.records.is_empty() && feed.removed.is_empty() && !feed.more;
                let quickest = if feed.next == 0 {
                    QUICKEST
                } else {
                    QUICKEST_CURSOR
                };
                next_at = if empty {
                    asked + quickest
                } else {
                    Instant::now()
                };
                since = feed.next;
            }
            Err(e) => {
                held = None;
                let code = e.code();
                // A cursor past the feed's end (a registry started over):
                // from 0 again.
                if e.status == 422 && since > 0 {
                    since = 0;
                    continue;
                }
                let wait = match code.as_str() {
                    _ if e.status == 404 => REST,
                    "unauthorized" | "sync_requires_paid_plan" => REST,
                    _ => BACKOFF.min(Duration::from_secs(1 << failed.min(6))),
                };
                failed = failed.saturating_add(1);
                if said.insert(code.clone()) {
                    eprintln!(
                        "gruntas: this machine could not hold the registry's feed: {} ({code}); commands from your other devices come with its presence refresh until it does",
                        words(&e)
                    );
                }
                next_at = Instant::now() + wait;
            }
        }
    }
}

/// Waits until `at`, looking up every `LOOK`; false once `stop` is set.
fn rest_until(at: Instant, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let left = at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(LOOK));
    }
}
