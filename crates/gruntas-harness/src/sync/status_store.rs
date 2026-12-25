//! Session status in the central store (central state D3, D8, D20, D22;
//! R-CST-6, R-CST-7, R-CST-17), published and read.
//!
//! **Publishing** (`Publisher`) rides on the board's publisher
//! (`boards::tick`), beside the board, which a daemon still publishes for
//! one release (D22): each session on the board is its own record
//! (`store::session`), written when its Task changes, at most once every
//! `boards::COALESCE` per session; a session that left the board has its
//! record removed. The daemon's head (`store::head`), naming every session
//! record it writes at its version, goes with each presence refresh and
//! whenever the records it names change. Each write names the version it
//! replaces and chains from its sealed bytes; the versions are learnt from
//! the store's snapshot when the publisher starts and after a conflict.
//! A session taken from another machine keeps its record (one id per
//! session), so its new host writes the next version over the old host's;
//! the old host, finding the record verifiably signed by another device
//! while its own Task for the session is over, leaves it to that machine.
//!
//! The registry takes `MINUTE` record writes a minute from a key, the
//! sessions' beside the ledger's (`Pace`): what people see, the sessions
//! and the head, goes first and the ledger keeps to a share, so a new key
//! generation's reseal of it goes on over several minutes, each record
//! once, and holds up neither. A refusal (429) ends the pass, and nothing is
//! written until its Retry-After has passed.
//!
//! **Reading** (`read`) catches up on the feed from the cursor this device
//! last read to, into a local cache of the sealed records and the pin of
//! each (`CACHE_FILE`, D7, D20): every session and head record is opened
//! against its pin, and one refused keeps the last good version, reported.
//! A machine with a head or a session record in the store is read from it,
//! with no board fetched and no host command sent; its sessions are held
//! to its head (`Head::compare`), a record withheld, behind or resurrected
//! reported. Its head is fresh while it was received within `LAPSE` and its
//! presence is live (D8); otherwise its sessions are its last known, health
//! unknown and never working (R-CST-7). A machine with nothing in the
//! store is read through its board, as before, and marked as needing an
//! update unless its announcement names the `state` capability (D22). With
//! the registry unreachable the cache is read as it was, and said. A read
//! whose head caught a record withheld, or behind, reads the snapshot
//! again next time rather than going on from its cursor.

use super::announce::{words, Announcer};
use super::records::Registry;
use gruntas_api::state::{self as wire, Put};
use gruntas_client::assistant::{Fetched, RecordKind, RecordStore};
use gruntas_client::device_chain::{Chain, Kind as DeviceKind};
use gruntas_client::e2e::{self, DeviceId, SigningKey};
use gruntas_client::host_command::Change;
use gruntas_client::presence;
use gruntas_client::status::{self, Board, Health, Task, TaskState};
use gruntas_client::store::changes::{open_segment, seal_segment, segments, Segment};
use gruntas_client::store::head::{open_head, seal_head, Head, HeadEntry};
use gruntas_client::store::ledger::{self as day_ledger, open_ledger, seal_ledger, LedgerProject, LedgerRecord};
use gruntas_client::store::session::{open_session, seal_session, SessionRecord};
use gruntas_client::store::{self, id_key, IdKey, Kind, Pin, RecordId, Refusal, Stored};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a head stays fresh after it was received, by the reader's
/// clock (D8): the presence's lapse.
pub const LAPSE: Duration = Duration::from_secs(super::announce::TTL);
/// The file under gruntas's home the reader's cache is kept in (D20).
pub const CACHE_FILE: &str = "state-cache.json";
/// How many pages of the feed one catch-up reads at most.
const PAGES: usize = 64;

// ---- Publishing ----

/// What the daemon writes to the store, across its ticks.
pub struct Publisher {
    home: Option<PathBuf>,
    /// The signing key given, in place of the keystore's (a test's).
    signing: Option<SigningKey>,
    mine: Option<Mine>,
    /// A presence refresh owes a head.
    head_owed: bool,
    /// The error codes said since the last publish that went.
    said: HashSet<String>,
    /// After a failure other than a conflict, nothing is tried before
    /// then: a registry without the store is not asked every second.
    rest_until: Option<Instant>,
    /// The registry's write limit, kept to.
    pace: Pace,
    /// The registry's limit was said, and not yet that it was caught up
    /// with.
    limit_said: bool,
    /// Where a line for host.log goes.
    say: Box<dyn Fn(String) + Send>,
    /// The change log's segments to publish (D21), by number, and what
    /// they were cut from: its length and its first and last change's
    /// times.
    log: Vec<(u64, Vec<Change>)>,
    log_of: Option<(usize, String, String)>,
    /// The first publish is on disk (R-ONB-10).
    recorded: bool,
    /// Where this machine's ledger days are read (projects D21); none
    /// writes no ledger.
    ledger: Option<Box<dyn super::ledger::Source>>,
    /// When the ledger was last written whole.
    ledger_at: Option<Instant>,
    /// The sessions on the board found ended at the last ledger write: one
    /// that ends since writes the ledger at once (D21).
    ended: BTreeSet<String>,
    /// The generation the ledger was last tried whole under: a new one
    /// writes it at once, and goes on past a limit; another failure then
    /// waits for the ledger's next turn.
    ledger_tried: Option<u32>,
}

/// What a ledger failure's code starts with: it waits for the ledger's
/// next turn (`ledger::EVERY`), a conflict's for the next tick, and rests
/// nothing else.
pub const LEDGER: &str = "ledger_";

/// How long a failed publish rests before it is tried again: a presence
/// refresh, so a passing failure costs a head no more than one refresh.
pub const REST: Duration = super::announce::EVERY;

/// The record writes the registry takes from one key in a minute; past it,
/// 429 with a Retry-After.
pub const MINUTE: usize = 120;
/// How long one pass writes sessions, changes and the ledger before the
/// head goes and the next tick takes up the rest.
const PASS: Duration = Duration::from_secs(5);
/// How many writes the ledger waits to have room for, so its days are not
/// read again for each.
const LEDGER_BATCH: usize = 10;

/// What a write is for: who may spend how much of a minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Share {
    Sessions,
    Log,
    Head,
    Ledger,
}

/// The writes of the last minute, held under the registry's `MINUTE` with a
/// few left for what else writes with this key (the lists), and where a
/// pass stops.
#[derive(Default)]
struct Pace {
    /// When each write of the last minute went, and whether the ledger's.
    sent: VecDeque<(Instant, bool)>,
    /// The pass under way: the time it was given, and when it began.
    pass: Option<(Instant, Instant)>,
    /// The ledger has records to write: the rest leaves it some room.
    beside_ledger: bool,
    /// The registry refused a write: none goes before then.
    limited: Option<Instant>,
    /// This pass left something unwritten for want of room or time.
    cut: bool,
    /// The publisher is told to end.
    stopping: Option<Arc<AtomicBool>>,
}

impl Pace {
    fn begin(&mut self, now: Instant) {
        self.pass = Some((now, Instant::now()));
        self.cut = false;
        self.limited = self.limited.filter(|until| now < *until);
    }

    /// The time by the clock the pass was given, and how long it has run.
    fn now(&self) -> (Instant, Duration) {
        let (given, began) = self.pass.unwrap_or_else(|| (Instant::now(), Instant::now()));
        let ran = began.elapsed();
        (given + ran, ran)
    }

    /// How many more writes `share` may make now.
    fn room(&mut self, share: Share) -> usize {
        let (now, _) = self.now();
        while self.sent.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) >= Duration::from_secs(60)) {
            self.sent.pop_front();
        }
        let all = self.sent.len();
        let ledger = self.sent.iter().filter(|(_, l)| *l).count();
        let of = |most: usize, used: usize| most.saturating_sub(used);
        // A head goes with each refresh, 6 a minute, up to 30 while quick
        // (`Responsive`): always some of the minute is left for it.
        match share {
            Share::Sessions if self.beside_ledger => of(MINUTE - 20, all).min(of(MINUTE - 40, all - ledger)),
            Share::Sessions => of(MINUTE - 20, all),
            Share::Log => of(MINUTE - 15, all),
            Share::Head => of(MINUTE - 5, all),
            Share::Ledger => of(MINUTE - 10, all).min(of(MINUTE / 2, ledger)),
        }
    }

    /// Whether `share` may write one more record now; when not, the pass
    /// is `cut`.
    fn may(&mut self, share: Share) -> bool {
        let over = share != Share::Head && self.now().1 >= PASS;
        let stopped = self.stopping.as_ref().is_some_and(|s| s.load(Ordering::SeqCst));
        let may = self.limited.is_none() && !over && !stopped && self.room(share) > 0;
        self.cut |= !may;
        may
    }

    /// A write goes.
    fn sends(&mut self, share: Share) {
        let (now, _) = self.now();
        self.sent.push_back((now, share == Share::Ledger));
    }

    /// `e` as this publisher says it; the registry's limit kept to.
    fn failed(&mut self, e: &gruntas_api::Error) -> Failed {
        if e.status == 429 || e.code() == TOO_MANY {
            let (now, _) = self.now();
            self.limited = Some(now + gruntas_api::client::retry_after_for(e).unwrap_or(Duration::from_secs(60)));
            self.cut = true;
        }
        api_failed(e)
    }
}

/// The registry's code for a key past its limit.
const TOO_MANY: &str = "too_many_requests";

/// One device's writing state: who writes, and what the store holds.
struct Mine {
    device: DeviceId,
    generation: u32,
    signing: SigningKey,
    ids: IdKey,
    /// Read from the store since the last conflict.
    synced: bool,
    /// Every session and head record of the store as last read or
    /// written, any writer's: its version and sealed bytes (none for a
    /// tombstone, whose version is the one after the record it removed).
    stored: BTreeMap<RecordId, (u64, Vec<u8>)>,
    /// The session records this daemon writes: the Task last written, and
    /// when (none: not since the publisher started).
    written: BTreeMap<RecordId, (Option<Task>, Option<Instant>)>,
    /// The change-log segments this daemon writes, by number: their id,
    /// the changes last written, and when (D21).
    segments: BTreeMap<u64, Written>,
    /// Session records another of the person's machines wrote last, by a
    /// signature this daemon verified, with that record's publish time.
    /// While its Task here is over (a terminal state, or its harness not
    /// serving) and changed no later than that record, the session was
    /// taken there, and this daemon leaves it to that machine (D3: written
    /// only by its host); a live Task here, or one that changed since, is
    /// this machine's to write.
    taken: BTreeMap<RecordId, String>,
    /// A write this tick conflicted: the store is read again next tick.
    conflicted: bool,
    /// The ids and versions the last head named.
    named: Option<Vec<HeadEntry>>,
    /// This device's own ledger records as last read or written, by id
    /// (projects D21): what a write compares its figures with, and what
    /// retention removes.
    ledger: BTreeMap<RecordId, LedgerRecord>,
    /// Those of `ledger` still sealed under an older generation: each is
    /// written again, once, over as many passes as the limit makes it.
    ledger_stale: BTreeSet<RecordId>,
    /// Ledger records the registry says this device wrote that are sealed
    /// under an older generation than this daemon can still open (a key
    /// rotated while it was down): no reader opens them either, so they
    /// are removed, and their days written again from the store.
    ledger_unreadable: BTreeSet<RecordId>,
}

/// A segment this daemon writes: its id, the changes last written, and
/// when.
type Written = (RecordId, Option<Vec<Change>>, Option<Instant>);

/// An error: `(code, message)`.
type Failed = (String, String);

fn api_failed(e: &gruntas_api::Error) -> Failed {
    (e.code(), words(e))
}

fn refused(r: &Refusal) -> Failed {
    (r.code().to_string(), r.to_string())
}

/// Where gruntas's home records that this machine has published a session.
pub const FIRST_PUBLISH_FILE: &str = "first-publish";

/// Whether this machine has published a session (R-ONB-10): the marker is
/// in `home`.
pub fn published_here(home: &std::path::Path) -> bool {
    home.join(FIRST_PUBLISH_FILE).is_file()
}

/// Records the first publish in `home`; whether it is kept.
fn record_first_publish(home: &std::path::Path) -> bool {
    published_here(home) || std::fs::create_dir_all(home).and_then(|()| std::fs::write(home.join(FIRST_PUBLISH_FILE), b"")).is_ok()
}

impl Publisher {
    /// A publisher whose signing key is in `home`'s keystore (gruntas's
    /// home, `~/.gruntas`).
    pub fn new(home: Option<PathBuf>) -> Publisher {
        Publisher { home, signing: None, mine: None, head_owed: true, said: HashSet::new(), rest_until: None, log: Vec::new(), log_of: None, recorded: false, ledger: None, ledger_at: None, ended: BTreeSet::new(), ledger_tried: None, pace: Pace::default(), limit_said: false, say: Box::new(|line| eprintln!("{line}")) }
    }

    /// The publisher writing this machine's ledger too, its days read from
    /// `source` (projects D21).
    pub fn with_ledger(mut self, source: Box<dyn super::ledger::Source>) -> Publisher {
        self.ledger = Some(source);
        self
    }

    /// The publisher writing nothing more once `stopping` is set, a pass
    /// under way included.
    pub fn until(mut self, stopping: Arc<AtomicBool>) -> Publisher {
        self.pace.stopping = Some(stopping);
        self
    }

    /// The publisher's lines for host.log given to `say`, not written to
    /// stderr.
    pub fn saying(mut self, say: impl Fn(String) + Send + 'static) -> Publisher {
        self.say = Box::new(say);
        self
    }

    /// The daemon's change log as it now stands, oldest first (its last 24
    /// hours, `god::changes`): written as its segments at the next tick,
    /// each as it changed, at most once every `boards::COALESCE`.
    pub fn log(&mut self, changes: &[Change]) {
        let of = (changes.len(), changes.first().map(|c| c.at.clone()).unwrap_or_default(), changes.last().map(|c| c.at.clone()).unwrap_or_default());
        if self.log_of.as_ref() != Some(&of) {
            self.log = segments(changes);
            self.log_of = Some(of);
        }
    }

    /// A publisher signing with `signing` (its secret), not the keystore's.
    pub fn signed_by(signing: &SigningKey) -> Publisher {
        Publisher { signing: SigningKey::from_secret(&signing.secret_bytes()[..]).ok(), ..Publisher::new(None) }
    }

    /// A presence refresh went out: a head is owed with it (D8).
    pub fn refreshed(&mut self) {
        self.head_owed = true;
    }

    /// One tick: `board`'s sessions written as their records, as due, and
    /// the head when owed; a failure said once per code in host.log, and
    /// tried again at the next tick. The registry's limit is waited out,
    /// said once, and once more when all it held up is written.
    pub fn tick(&mut self, board: &Board, a: &Announcer, now: Instant) {
        if self.rest_until.is_some_and(|until| now < until) {
            return;
        }
        let published = self.publish(board, a, now);
        self.rest_until = self.pace.limited;
        if self.pace.limited.is_some() {
            if !std::mem::replace(&mut self.limit_said, true) {
                (self.say)(format!("gruntas: your store takes no more writes from this machine for a moment ({TOO_MANY}); it waits, then goes on, its sessions' status first"));
            }
            return;
        }
        match published {
            Ok(()) => {
                self.said.clear();
                if !self.pace.cut && std::mem::take(&mut self.limit_said) {
                    (self.say)("gruntas: this machine has caught up: all its sessions' status and its projects' ledger are in your store".to_string());
                }
            }
            Err((code, message)) => {
                if code != wire::CONFLICT && !code.starts_with(LEDGER) {
                    self.rest_until = Some(now + REST);
                }
                if self.said.insert(code.clone()) {
                    let what = if code.starts_with(LEDGER) { "its projects' ledger" } else { "its sessions' status" };
                    (self.say)(format!("gruntas: this machine could not publish {what} to your store: {message} ({code}); it tries again shortly"));
                }
            }
        }
    }

    /// `tick`, its error returned: the ledger's, last, under a code
    /// starting `LEDGER`.
    pub fn publish(&mut self, board: &Board, a: &Announcer, now: Instant) -> Result<(), Failed> {
        self.pace.begin(now);
        if self.mine.as_ref().is_none_or(|m| m.device != a.device) {
            self.mine = Some(self.setup(a)?);
            self.head_owed = true;
        }
        let mine = self.mine.as_mut().expect("set up above");
        if mine.generation != a.chain.generation() {
            // Every record resealed under the new generation: a reader
            // refuses one sealed under an older one.
            mine.generation = a.chain.generation();
            mine.written.values_mut().for_each(|w| *w = (None, None));
            mine.segments.values_mut().for_each(|w| (w.1, w.2) = (None, None));
            mine.ledger_stale = mine.ledger.keys().copied().collect();
            self.head_owed = true;
        }
        if !mine.synced {
            mine.sync(a, &mut self.pace)?;
        }
        // The ledger at most every `ledger::EVERY`, and at once when a
        // session ended (D21) or a new generation left it to reseal; one
        // the limit cut short is due still.
        let ended: BTreeSet<String> = board.tasks.iter().filter(|t| t.status.state.is_terminal()).map(|t| t.id.clone()).collect();
        let due = self.ledger.is_some() && (self.ledger_at.is_none_or(|at| now.saturating_duration_since(at) >= super::ledger::EVERY) || !ended.is_subset(&self.ended) || (!mine.ledger_stale.is_empty() && self.ledger_tried != Some(mine.generation)));
        self.pace.beside_ledger = due;
        let owed = self.head_owed;
        mine.conflicted = false;
        let sessions = mine.write_sessions(board, a, now, &mut self.pace);
        // The first session this machine publishes is kept on disk: the
        // recovery-kit reminder waits for it (R-ONB-10).
        if !self.recorded
            && !mine.written.is_empty()
            && let Some(home) = &self.home
        {
            self.recorded = record_first_publish(home);
        }
        let log = mine.write_log(&self.log, a, now, &mut self.pace);
        let mut head = Ok(());
        if (owed || mine.head_stale()) && self.pace.may(Share::Head) {
            head = mine.write_head(a, &mut self.pace);
            self.head_owed = head.is_err();
        }
        let ledger = match &self.ledger {
            // Not for a few: the days are read again for each pass. What
            // people see has gone first, and nothing goes past a limit.
            Some(_) if due && (!self.pace.may(Share::Ledger) || self.pace.room(Share::Ledger) < LEDGER_BATCH) => {
                self.pace.cut = true;
                Ok(())
            }
            Some(source) if due => {
                let today = source.today();
                let written = source
                    .days(&today)
                    .map_err(|e| ("unread".to_string(), format!("this machine's session store could not be read for its ledger: {e}")))
                    .and_then(|days| mine.write_ledger(&days, &today, a, &mut self.pace))
                    // Its own codes: a ledger that fails waits for its own
                    // next turn, and holds up no session's status (`tick`).
                    .map_err(|(code, message)| (format!("{LEDGER}{code}"), message));
                match &written {
                    // Cut short: it goes on at the next tick there is room.
                    Ok(false) => {}
                    Err(_) if self.pace.limited.is_some() => {}
                    Err((code, _)) if code == &format!("{LEDGER}{}", wire::CONFLICT) => {}
                    _ => (self.ledger_at, self.ended, self.ledger_tried) = (Some(now), ended, Some(mine.generation)),
                }
                written.map(|_| ())
            }
            _ => Ok(()),
        };
        // Any conflict, whatever else failed, reads the store again.
        if mine.conflicted || matches!(&head, Err((code, _)) if code == wire::CONFLICT) {
            mine.synced = false;
        }
        sessions.and(log).and(head).and(ledger)
    }

    fn setup(&self, a: &Announcer) -> Result<Mine, Failed> {
        let signing = match (&self.signing, self.home.as_deref()) {
            (Some(given), _) => SigningKey::from_secret(&given.secret_bytes()[..]).map_err(|e| ("no_signing_key".to_string(), e.0))?,
            (None, Some(home)) => gruntas_client::keystore::Keystore::new(home).signing_key().map_err(|why| ("no_signing_key".to_string(), format!("this machine's signing key could not be read: {why}")))?,
            (None, None) => return Err(("no_home".to_string(), "gruntas has no home on this machine to read its signing key from".to_string())),
        };
        let person = a.api.user_id().map_err(|e| api_failed(&e))?;
        let writer = store::Writer { device: a.device, signing: &signing, keys: &a.keys, current_generation: a.chain.generation() };
        let reader = store::Reader { keys: &a.keys, chain: &a.chain };
        let (ids, _) = id_key::establish(&Registry(&a.api), &person, &writer, &reader).map_err(|e| ("id_key".to_string(), e.to_string()))?;
        Ok(Mine { device: a.device, generation: a.chain.generation(), signing, ids, synced: false, stored: BTreeMap::new(), written: BTreeMap::new(), segments: BTreeMap::new(), taken: BTreeMap::new(), conflicted: false, named: None, ledger: BTreeMap::new(), ledger_stale: BTreeSet::new(), ledger_unreadable: BTreeSet::new() })
    }
}

impl Mine {
    /// The store's session, head and change-log records read whole: their
    /// versions and bytes, which session records this device wrote last,
    /// and the segments it wrote, with what they hold.
    fn sync(&mut self, a: &Announcer, pace: &mut Pace) -> Result<(), Failed> {
        let (feed, whole) = snapshot(&a.api).map_err(|e| pace.failed(&e))?;
        // The ledger records a reseal has yet to reach: known still, though
        // the snapshot's do not open under the new generation.
        let mut unsealed: BTreeMap<RecordId, (LedgerRecord, Vec<u8>)> = self.ledger_stale.iter().filter_map(|id| Some((*id, (self.ledger.get(id)?.clone(), self.stored.get(id)?.1.clone())))).collect();
        // A tombstone learnt from a conflict stays: the snapshot does not
        // carry it.
        self.stored.retain(|_, (_, bytes)| bytes.is_empty());
        let reader = store::Reader { keys: &a.keys, chain: &a.chain };
        self.taken.clear();
        // Rebuilt from a whole snapshot: a segment it does not hold is
        // written again, not left out of the head.
        if whole {
            self.segments.clear();
            self.ledger.clear();
            self.ledger_stale.clear();
            self.ledger_unreadable.clear();
        }
        for r in feed.records {
            let Some(id) = RecordId::parse(&r.id) else { continue };
            if !matches!(r.kind, wire::Kind::Session | wire::Kind::Head | wire::Kind::Changes | wire::Kind::Ledger) {
                continue;
            }
            if r.kind == wire::Kind::Ledger {
                // Only this device's own: each machine writes, and removes,
                // only its own (D21). One that does not open stays in
                // `stored`, so its rewrite chains from it.
                let stored = Stored { id, kind: Kind::Ledger, version: r.version, sealed: r.sealed.clone() };
                match open_ledger(&stored, None, &self.ids, &reader) {
                    Ok((record, o)) if o.signer == self.device => {
                        self.ledger.insert(id, record);
                        self.ledger_stale.remove(&id);
                    }
                    Ok(_) => continue,
                    Err(Refusal::OlderGeneration { .. }) if unsealed.get(&id).is_some_and(|(_, bytes)| *bytes == r.sealed) => {
                        self.ledger.extend(unsealed.remove(&id).map(|(record, _)| (id, record)));
                        self.ledger_stale.insert(id);
                    }
                    Err(Refusal::OlderGeneration { .. }) if r.device.eq_ignore_ascii_case(&self.device.to_string()) => {
                        self.ledger_unreadable.insert(id);
                    }
                    Err(_) => {}
                }
            }
            if r.kind == wire::Kind::Changes {
                let stored = Stored { id, kind: Kind::Changes, version: r.version, sealed: r.sealed.clone() };
                // One that does not open (sealed under an older generation)
                // is kept, so its rewrite chains from it.
                if let Ok((s, o)) = open_segment(&stored, None, &self.ids, &reader)
                    && o.signer == self.device
                {
                    self.segments.insert(s.segment, (id, Some(s.changes), None));
                }
            }
            if r.kind == wire::Kind::Session {
                // Who wrote it is the record's verified signature, never
                // what the registry says beside it: this daemon writes (and
                // removes) only a record it verifiably wrote last, or one it
                // takes over with a live Task.
                let stored = Stored { id, kind: Kind::Session, version: r.version, sealed: r.sealed.clone() };
                match open_session(&stored, None, &self.ids, &reader) {
                    Ok((_, o)) if o.signer == self.device => {
                        self.written.entry(id).or_insert((None, None));
                    }
                    Ok((record, _)) => {
                        self.written.remove(&id);
                        self.taken.insert(id, record.published_at);
                    }
                    Err(_) => {
                        self.written.remove(&id);
                    }
                }
            }
            self.stored.insert(id, (r.version, r.sealed));
        }
        // Cut short: what lies past the cut is learnt by a conflict.
        self.synced = whole;
        Ok(())
    }

    /// The ids of the session records and change-log segments this daemon
    /// writes that the store holds live: what its head names.
    fn live(&self) -> Vec<HeadEntry> {
        let entry = |id: &RecordId, kind: Kind| self.stored.get(id).filter(|(_, b)| !b.is_empty()).map(|(v, _)| HeadEntry { id: id.to_string(), kind, version: *v });
        let sessions = self.written.keys().filter_map(|id| entry(id, Kind::Session));
        sessions.chain(self.segments.values().filter_map(|(id, ..)| entry(id, Kind::Changes))).collect()
    }

    /// Whether the records the head would name now are other than those
    /// it named last.
    fn head_stale(&self) -> bool {
        let ids = |e: &[HeadEntry]| e.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        self.named.as_deref().is_none_or(|named| ids(named) != ids(&self.live()))
    }

    /// The sessions on `board` written as due, and the records of those
    /// that left it removed: each on its own, so one that fails holds up
    /// no other, nor the head, but for the registry's limit, which ends the
    /// pass. Those never written under this generation go first, the live
    /// ones before the ended, then the longest unwritten, so none waits on
    /// the rest. The first failure is returned.
    fn write_sessions(&mut self, board: &Board, a: &Announcer, now: Instant, pace: &mut Pace) -> Result<(), Failed> {
        let writer = store::Writer { device: self.device, signing: &self.signing, keys: &a.keys, current_generation: a.chain.generation() };
        let mut first: Option<Failed> = None;
        let mut wanted = BTreeSet::new();
        let mut due: Vec<((Option<Instant>, bool), &Task)> = Vec::new();
        for t in &board.tasks {
            let id = self.ids.session(&t.id);
            wanted.insert(id);
            let live = !t.status.state.is_terminal() && t.metadata.gruntas.health.as_ref().is_none_or(|h| h.value == Health::Serving);
            // Compares this machine's clock with the other's, by necessity:
            // only which of the two changed the session last tells a stale
            // Task here from one that finished here.
            let since = |other: &String| t.status.timestamp.parse::<jiff::Timestamp>().ok().zip(other.parse::<jiff::Timestamp>().ok()).is_some_and(|(here, there)| here > there);
            if self.taken.get(&id).is_some_and(|other| !live && !since(other)) {
                continue;
            }
            let (last, at) = self.written.get(&id).cloned().unwrap_or((None, None));
            if last.as_ref() == Some(t) || at.is_some_and(|at| now.saturating_duration_since(at) < super::boards::COALESCE) {
                continue;
            }
            due.push(((at, !live), t));
        }
        due.sort_by_key(|(order, _)| *order);
        for (_, t) in due {
            if !pace.may(Share::Sessions) {
                break;
            }
            let id = self.ids.session(&t.id);
            let last = self.written.get(&id).and_then(|(last, _)| last.clone());
            let record = SessionRecord { device: self.device.to_string(), published_at: jiff::Timestamp::now().to_string(), task: t.clone() };
            // Finished once, as this daemon sees it finish: a rewrite of a
            // finished session (a reseal, a restart) pushes nothing (D10).
            let finished = t.status.state == TaskState::Completed && t.metadata.gruntas.health.as_ref().is_none_or(|h| h.value != Health::NotServing) && last.as_ref().is_some_and(|l| l.status.state != TaskState::Completed);
            let hint = if finished { wire::Hint::Finished } else { wire::Hint::None };
            let ids = &self.ids;
            match put(&mut self.stored, a, (pace, Share::Sessions), wire::Kind::Session, id, hint, |version, previous| seal_session(&record, version, previous, ids, &writer).map(|(_, s)| s)) {
                Ok(()) => {
                    // A shared project's readers see its status line (D27).
                    if super::project_share::mirror_status(&record) {
                        pace.sends(Share::Sessions);
                    }
                    self.taken.remove(&id);
                    self.written.insert(id, (Some(t.clone()), Some(now)));
                }
                Err(e) => {
                    self.conflicted |= e.0 == wire::CONFLICT;
                    first.get_or_insert(e);
                }
            }
        }
        let gone: Vec<RecordId> = self.written.keys().filter(|id| !wanted.contains(id)).copied().collect();
        for id in gone {
            if !pace.may(Share::Sessions) {
                break;
            }
            if let Some((Some(task), _)) = self.written.get(&id) {
                super::project_share::withdraw_status(task);
            }
            let Some((version, _)) = self.stored.get(&id).cloned().filter(|(_, b)| !b.is_empty()) else {
                self.written.remove(&id);
                continue;
            };
            match remove(a, (pace, Share::Sessions), id, version) {
                Ok(t) => {
                    self.written.remove(&id);
                    self.stored.insert(id, (t.version.max(version.saturating_add(1)), Vec::new()));
                }
                // Written since by another machine (the session moved
                // there), or gone already: not ours to remove.
                Err(e) if e.code() == wire::CONFLICT || e.status == 404 => {
                    self.written.remove(&id);
                    self.stored.remove(&id);
                }
                // Kept, so the removal is tried again next tick.
                Err(e) => {
                    first.get_or_insert(pace.failed(&e));
                }
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// The change log's segments `log` written as they changed, at most
    /// once every `boards::COALESCE` each, oldest first: one held back (by
    /// its coalescing, or a failure) holds back every later one, so no
    /// reader is served a later change while an earlier one is unwritten
    /// and reads past it. Those past the log (older than it keeps) are
    /// removed. The first failure is returned.
    fn write_log(&mut self, log: &[(u64, Vec<Change>)], a: &Announcer, now: Instant, pace: &mut Pace) -> Result<(), Failed> {
        let writer = store::Writer { device: self.device, signing: &self.signing, keys: &a.keys, current_generation: a.chain.generation() };
        let mut first: Option<Failed> = None;
        for (n, changes) in log {
            let id = self.ids.changes(&self.device, *n);
            let (last, at) = self.segments.get(n).map(|(_, l, at)| (l.as_ref(), *at)).unwrap_or((None, None));
            if last == Some(changes) {
                continue;
            }
            if at.is_some_and(|at| now.saturating_duration_since(at) < super::boards::COALESCE) || !pace.may(Share::Log) {
                break;
            }
            let segment = Segment { device: self.device.to_string(), published_at: jiff::Timestamp::now().to_string(), segment: *n, changes: changes.clone() };
            let ids = &self.ids;
            match put(&mut self.stored, a, (pace, Share::Log), wire::Kind::Changes, id, wire::Hint::None, |version, previous| seal_segment(&segment, version, previous, ids, &writer).map(|(_, s)| s)) {
                Ok(()) => {
                    self.segments.insert(*n, (id, Some(changes.clone()), Some(now)));
                }
                Err(e) => {
                    self.conflicted |= e.0 == wire::CONFLICT;
                    first.get_or_insert(e);
                    break;
                }
            }
        }
        let gone: Vec<u64> = self.segments.keys().filter(|n| !log.iter().any(|(m, _)| m == *n)).copied().collect();
        for n in gone {
            if !pace.may(Share::Log) {
                break;
            }
            let id = self.segments[&n].0;
            let Some((version, _)) = self.stored.get(&id).cloned().filter(|(_, b)| !b.is_empty()) else {
                self.segments.remove(&n);
                continue;
            };
            match remove(a, (pace, Share::Log), id, version) {
                Ok(t) => {
                    self.segments.remove(&n);
                    self.stored.insert(id, (t.version.max(version.saturating_add(1)), Vec::new()));
                }
                Err(e) if e.code() == wire::CONFLICT || e.status == 404 => {
                    self.conflicted |= e.code() == wire::CONFLICT;
                    self.segments.remove(&n);
                    self.stored.remove(&id);
                }
                Err(e) => {
                    first.get_or_insert(pace.failed(&e));
                }
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// This machine's ledger (projects D21): each of `days` within
    /// retention of `today` written whose figures changed since it was
    /// last written, and after a new generation every record it holds
    /// resealed; this device's own records past retention, or sealed under
    /// a generation no one opens any more, removed. A record's
    /// `written_at` moves only when its activity does — a new price or a
    /// reseal keeps it — so "last active" is never one a write made up.
    /// Newest days first, and each on its own, so one that fails holds up
    /// no other; the first failure is returned. The registry's limit, and
    /// the ledger's share of it, end the pass: false, and the next goes on
    /// from there.
    fn write_ledger(&mut self, days: &[super::ledger::Day], today: &str, a: &Announcer, pace: &mut Pace) -> Result<bool, Failed> {
        let writer = store::Writer { device: self.device, signing: &self.signing, keys: &a.keys, current_generation: a.chain.generation() };
        let now = jiff::Timestamp::now().to_string();
        let mut first: Option<Failed> = None;
        let mut due: BTreeMap<RecordId, LedgerRecord> = BTreeMap::new();
        for d in days.iter().filter(|d| !day_ledger::expired(&d.day, today)) {
            let project = d.project.as_deref().map_or(LedgerProject::Unattributed, |origin| LedgerProject::Project(self.ids.canonical_project(origin)));
            let id = self.ids.ledger(&self.device, &project, &d.day);
            let before = self.ledger.get(&id);
            if !self.ledger_stale.contains(&id) && before.is_some_and(|r| r.activity == d.activity && r.cost == d.cost) {
                continue;
            }
            let written_at = before.filter(|r| r.activity == d.activity).map_or_else(|| now.clone(), |r| r.written_at.clone());
            due.insert(id, LedgerRecord { device: self.device.to_string(), project, day: d.day.clone(), written_at, activity: d.activity, cost: d.cost.clone() });
        }
        for id in &self.ledger_stale {
            if let Some(r) = self.ledger.get(id).filter(|r| !day_ledger::expired(&r.day, today)) {
                due.entry(*id).or_insert_with(|| r.clone());
            }
        }
        let mut due: Vec<(RecordId, LedgerRecord)> = due.into_iter().collect();
        due.sort_by(|(_, a), (_, b)| b.day.cmp(&a.day));
        for (id, record) in due {
            if !pace.may(Share::Ledger) {
                return first.map_or(Ok(false), Err);
            }
            let ids = &self.ids;
            match put(&mut self.stored, a, (pace, Share::Ledger), wire::Kind::Ledger, id, wire::Hint::None, |version, previous| seal_ledger(&record, version, previous, ids, &writer).map(|(_, s)| s)) {
                Ok(()) => {
                    // Written again, readable: no longer one to remove.
                    self.ledger_unreadable.remove(&id);
                    self.ledger_stale.remove(&id);
                    self.ledger.insert(id, record);
                }
                Err(e) => {
                    self.conflicted |= e.0 == wire::CONFLICT;
                    first.get_or_insert(e);
                }
            }
        }
        if pace.limited.is_some() {
            return first.map_or(Ok(false), Err);
        }
        // Today's and yesterday's records, as last written, by origin: their
        // activity part goes to a shared project's store too (D27). Never
        // an older day, so a machine that starts publishing sends no days
        // from before.
        let yesterday = today.parse::<jiff::civil::Date>().ok().and_then(|d| d.yesterday().ok()).map(|d| d.to_string());
        let recorded: Vec<(&str, &LedgerRecord)> = days
            .iter()
            .filter(|d| d.day == today || yesterday.as_deref() == Some(d.day.as_str()))
            .filter_map(|d| {
                let origin = d.project.as_deref()?;
                let project = LedgerProject::Project(self.ids.canonical_project(origin));
                Some((origin, self.ledger.get(&self.ids.ledger(&self.device, &project, &d.day))?))
            })
            .collect();
        super::project_share::mirror_activity(&recorded);
        let gone: Vec<RecordId> = self.ledger.iter().filter(|(_, r)| day_ledger::expired(&r.day, today)).map(|(id, _)| *id).chain(self.ledger_unreadable.iter().copied()).collect();
        for id in gone {
            if !pace.may(Share::Ledger) {
                return first.map_or(Ok(false), Err);
            }
            self.ledger_stale.remove(&id);
            let Some((version, _)) = self.stored.get(&id).cloned().filter(|(_, b)| !b.is_empty()) else {
                self.ledger.remove(&id);
                self.ledger_unreadable.remove(&id);
                continue;
            };
            match remove(a, (pace, Share::Ledger), id, version) {
                Ok(t) => {
                    self.ledger.remove(&id);
                    self.ledger_unreadable.remove(&id);
                    self.stored.insert(id, (t.version.max(version.saturating_add(1)), Vec::new()));
                }
                Err(e) if e.code() == wire::CONFLICT || e.status == 404 => {
                    self.conflicted |= e.code() == wire::CONFLICT;
                    self.ledger.remove(&id);
                    self.ledger_unreadable.remove(&id);
                    self.stored.remove(&id);
                }
                Err(e) => {
                    first.get_or_insert(pace.failed(&e));
                }
            }
        }
        first.map_or(Ok(true), Err)
    }

    /// The head, naming every session record this daemon writes at its
    /// version, with its publish time (D8).
    fn write_head(&mut self, a: &Announcer, pace: &mut Pace) -> Result<(), Failed> {
        let records = self.live();
        let head = Head { device: self.device.to_string(), published_at: jiff::Timestamp::now().to_string(), records: records.clone() };
        let writer = store::Writer { device: self.device, signing: &self.signing, keys: &a.keys, current_generation: a.chain.generation() };
        let ids = &self.ids;
        put(&mut self.stored, a, (pace, Share::Head), wire::Kind::Head, ids.head(&self.device), wire::Hint::None, |version, previous| seal_head(&head, version, previous, ids, &writer).map(|(_, s)| s))?;
        self.named = Some(records);
        Ok(())
    }
}

/// Record `id` of `kind` written over what `stored` holds of it, sealed by
/// `seal` at its next version over the bytes it replaces. A conflict with
/// a record `stored` does not hold is a tombstone, whose version is kept
/// so the next write goes over it. Counted against `pace`.
fn put(stored: &mut BTreeMap<RecordId, (u64, Vec<u8>)>, a: &Announcer, (pace, share): (&mut Pace, Share), kind: wire::Kind, id: RecordId, hint: wire::Hint, seal: impl FnOnce(u64, Option<&[u8]>) -> Result<store::Sealed, Refusal>) -> Result<(), Failed> {
    let (version, replaces) = match stored.get(&id) {
        Some((v, _)) => (v.checked_add(1).ok_or_else(|| ("version_exhausted".to_string(), "the record's version has no next".to_string()))?, *v),
        None => (store::FIRST_VERSION, 0),
    };
    let sealed = seal(version, stored.get(&id).map(|(_, b)| b.as_slice())).map_err(|r| refused(&r))?;
    let put = Put { id: &id.to_string(), kind, version, replaces, hint, sealed: &sealed.bytes };
    pace.sends(share);
    match a.api.put_state_record(&put) {
        Ok(_) => {
            stored.insert(id, (version, sealed.bytes));
            Ok(())
        }
        Err(e) => {
            if let Some(at) = wire::conflict_version(&e)
                && !stored.contains_key(&id)
            {
                stored.insert(id, (at, Vec::new()));
            }
            Err(pace.failed(&e))
        }
    }
}

/// The record `id` removed at `version`, counted against `pace`.
fn remove(a: &Announcer, (pace, share): (&mut Pace, Share), id: RecordId, version: u64) -> Result<wire::Stored, gruntas_api::Error> {
    pace.sends(share);
    a.api.remove_state_record(&id.to_string(), version)
}

/// The store's snapshot (`since=0`), every page up to `PAGES`, and whether
/// that was all of it.
fn snapshot(api: &gruntas_api::Client) -> Result<(wire::Feed, bool), gruntas_api::Error> {
    let mut all = api.state_feed(0, Duration::ZERO)?;
    let mut pages = 1;
    while all.more && pages < PAGES {
        let page = api.state_feed(all.next, Duration::ZERO)?;
        all.records.extend(page.records);
        all.removed.extend(page.removed);
        (all.next, all.more) = (page.next, page.more);
        pages += 1;
    }
    let whole = !all.more;
    Ok((all, whole))
}

// ---- Reading ----

/// A machine read from the store: whether its head is fresh, when this
/// device last heard from it, and when each session's record was
/// published (its machine's clock) and received (this one's).
#[derive(Debug, Clone)]
pub struct Live {
    /// Its head was received within `LAPSE` and its presence is live.
    pub fresh: bool,
    /// When its head was received, by this device's clock; none when the
    /// store holds none of it.
    pub head_received_at: Option<jiff::Timestamp>,
    /// Session id → (its record's publish time, when it was received).
    pub sessions: BTreeMap<String, (String, jiff::Timestamp)>,
}

/// One machine as read.
#[derive(Debug)]
pub struct Read {
    /// The device, in hex.
    pub device: String,
    /// Whether its presence is live.
    pub online: bool,
    /// When its board was received, or its head.
    pub received_at: jiff::Timestamp,
    /// Its board, or its session records as one, or why it did not open.
    pub board: Result<Board, String>,
    /// Read from the store.
    pub live: Option<Live>,
    /// Read through its board, and its announcement does not name the
    /// `state` capability: it needs updating to show live (D22).
    pub needs_update: bool,
    /// What its head caught, and the records of it refused.
    pub reports: Vec<String>,
    /// Read from the store: its change log, oldest first, from the
    /// segments its head names (D21); its last known when `live` is not
    /// fresh. None: read through its board.
    pub changes: Option<Vec<Change>>,
}

/// Every machine, and what was said of the read as a whole.
#[derive(Debug, Default)]
pub struct Reading {
    pub machines: Vec<Read>,
    /// The machines, in lowercase hex, whose announcement names the `state`
    /// capability: their state is read from the store, never asked of them
    /// (D22), whether or not it holds any of theirs yet.
    /// Empty when the store could not be read.
    pub capable: Vec<String>,
    /// The registry could not be reached, so the cache was read as it was;
    /// or the store's id key could not be read.
    pub notes: Vec<String>,
    /// Every machine's ledger records (projects D21), each as its machine
    /// last reported it: one served stale against its pin is refused and
    /// the one this device accepted before kept; one withheld is not here.
    pub ledger: Vec<super::ledger::Reported>,
    /// The machines, in lowercase hex, whose presence is live or that
    /// announced they are asleep: seen (D15), board or none.
    pub present: Vec<String>,
}

/// Where the feed is read from: the registry, or, in a test, one that
/// misbehaves.
pub trait Source {
    /// The feed after `since` (0: the snapshot), answered at once.
    fn feed(&self, since: u64) -> Result<wire::Feed, gruntas_api::Error>;
}

impl Source for gruntas_api::Client {
    fn feed(&self, since: u64) -> Result<wire::Feed, gruntas_api::Error> {
        self.state_feed(since, Duration::ZERO)
    }
}

/// A record as the cache keeps it: the registry's envelope, its sealed
/// bytes, and when this device received this version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cached {
    kind: wire::Kind,
    version: u64,
    device: String,
    /// Hex.
    sealed: String,
    /// RFC 3339.
    received_at: String,
}

impl Cached {
    fn received(&self) -> jiff::Timestamp {
        self.received_at.parse().unwrap_or(jiff::Timestamp::UNIX_EPOCH)
    }
}

/// A pin as the cache keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeptPin {
    version: u64,
    /// Hex.
    hash: String,
    /// The device whose verified signature it carried, hex.
    #[serde(default)]
    signer: String,
}

/// The reader's cache (D20): the cursor it read the feed to, the records
/// it accepted with their sealed bytes, and the pin of every id it ever
/// accepted, a removed one's included, so a version below it served again
/// is refused.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cache {
    /// The person it was read for: a cache of another is not used.
    person: String,
    cursor: u64,
    records: BTreeMap<String, Cached>,
    pins: BTreeMap<String, KeptPin>,
    /// The store's id key record as the registry held it, sealed: its
    /// revision and bytes (hex).
    #[serde(default)]
    id_key: Option<(u64, String)>,
}

impl Cache {
    /// The cache at `path`, or an empty one; the caller holds it to the
    /// person it reads for.
    fn load(path: Option<&Path>) -> Cache {
        path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice::<Cache>(&b).ok()).unwrap_or_default()
    }

    /// Written whole, `0600`, through a file of its own renamed over it.
    fn save(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        f.write_all(&serde_json::to_vec(self).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    }

    fn pin(&self, id: &str) -> Option<Pin> {
        let p = self.pins.get(id)?;
        Some(Pin { version: p.version, hash: e2e::unhex(&p.hash)?.try_into().ok()? })
    }

    fn stored(id: RecordId, c: &Cached) -> Option<Stored> {
        let kind = match c.kind {
            wire::Kind::Session => Kind::Session,
            wire::Kind::Head => Kind::Head,
            wire::Kind::Changes => Kind::Changes,
            wire::Kind::Ledger => Kind::Ledger,
            _ => return None,
        };
        Some(Stored { id, kind, version: c.version, sealed: e2e::unhex(&c.sealed)? })
    }
}

/// What the reader holds every record to.
pub struct Reader<'a> {
    pub api: &'a gruntas_api::Client,
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
    /// The cache's file (`CACHE_FILE` under gruntas's home); none: no
    /// cache, every read a snapshot.
    pub cache: Option<&'a Path>,
}

/// Every machine of the person, read from the store where it is there and
/// through its board where not (D22), the feed read from the registry.
pub fn read(r: &Reader<'_>) -> Result<Reading, gruntas_api::Error> {
    read_from(r, r.api)
}

/// `read`, the feed read from `source`.
pub fn read_from(r: &Reader<'_>, source: &dyn Source) -> Result<Reading, gruntas_api::Error> {
    let mut reading = Reading::default();
    let unreachable = |what: &str, e: &gruntas_api::Error| format!("the registry could not be reached for {what} ({}), so this shows what this device last read", words(e));
    // With the registry unreachable, the cache is read as it was: its
    // person, and every machine offline.
    let mut cache = Cache::load(r.cache);
    let person = match r.api.user_id() {
        Ok(p) => p,
        Err(e) if !cache.person.is_empty() && (e.code() == "network_unreachable" || e.status >= 500) => {
            reading.notes.push(unreachable("your account", &e));
            cache.person.clone()
        }
        Err(e) => return Err(e),
    };
    if cache.person != person {
        cache = Cache { person: person.clone(), ..Cache::default() };
    }
    let presences = match r.api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => {
            reading.notes.push(unreachable("your machines' presence", &e));
            Vec::new()
        }
    };
    let mut capable = HashSet::new();
    for p in &presences {
        let Some(d) = DeviceId::parse(&p.device) else { continue };
        let a = presence::open(&p.sealed, &d, r.keys, r.chain).ok();
        if a.as_ref().is_some_and(|a| a.can(presence::STATE)) {
            capable.insert(d.to_string());
        }
        if p.online || a.is_some_and(|a| a.asleep) {
            reading.present.push(d.to_string());
        }
    }
    let now = jiff::Timestamp::now();
    let used = !cache.pins.is_empty();
    let mut caught_up = false;
    let changed = match catch_up(&mut cache, source, now) {
        Ok(changed) => {
            caught_up = true;
            changed
        }
        Err(e) if e.status == 404 => {
            // A registry without the store: every machine by its board.
            if used {
                reading.notes.push("the registry answered that it holds no status store, though this device read one before; showing every machine's board".into());
            }
            cache.records.clear();
            Changed::new()
        }
        Err(e) => {
            reading.notes.push(unreachable("your sessions' status", &e));
            Changed::new()
        }
    };
    let reader = store::Reader { keys: r.keys, chain: r.chain };
    let ids = id_key_of(r.api, &person, &reader, &mut cache, &mut reading.notes);
    let opened = match &ids {
        Some(ids) => open_all(&mut cache, &changed, ids, &reader, &mut reading.notes, &mut reading.ledger),
        None => BTreeMap::new(),
    };
    // Every record this device accepted, at its version, with its verified
    // signer, those removed since included: one a head names that another
    // machine wrote over was taken there (moved), not withheld.
    let everywhere: BTreeMap<RecordId, (u64, String)> = cache.pins.iter().filter_map(|(id, p)| Some((RecordId::parse(id)?, (p.version, p.signer.clone())))).collect();
    let devices = super::boards::listed(presences.iter().map(|p| (p.device.as_str(), p.online)), r.chain.devices().iter().filter(|d| d.kind != DeviceKind::Recovery).map(|d| d.id().to_string()));
    for (device, online) in devices {
        let key = device.to_ascii_lowercase();
        if let Some(of) = opened.get(&key) {
            let (read, short) = from_store(device, online, of, &everywhere, now);
            // A record the head names and the feed did not carry is asked
            // for again in the next read's snapshot.
            if short {
                cache.cursor = 0;
            }
            reading.machines.push(read);
            continue;
        }
        let mut reports = Vec::new();
        // One that announces the store and has nothing there: its head
        // withheld when this device holds a pin for it, or a daemon just
        // started. Either way its board, which is sealed but not signed,
        // is said to be what shows.
        let pinned = ids.as_ref().zip(DeviceId::parse(&device)).is_some_and(|(ids, d)| cache.pins.contains_key(&ids.head(&d).to_string()));
        if pinned {
            reports.push("the registry served none of its records, its head included, though this device read them before; this shows its board, which may be older".into());
        }
        let record = match r.api.status_board(&device) {
            Ok(None) if reports.is_empty() => continue,
            Ok(None) => Err("it has no status board either".to_string()),
            Ok(Some(rec)) => Ok(rec),
            Err(e) => Err(format!("its status board could not be fetched: {} ({})", words(&e), e.code())),
        };
        let received_at = jiff::Timestamp::now();
        let board = record.and_then(|rec| DeviceId::parse(&device).ok_or_else(|| "not a device id".to_string()).and_then(|d| status::open_board(&rec.sealed, &d, r.keys, r.chain)));
        reading.machines.push(Read { needs_update: !capable.contains(&key), device, online, received_at, board, live: None, reports, changes: None });
    }
    // Only a store read whole speaks for a machine with nothing in it.
    if caught_up && ids.is_some() {
        reading.capable = capable.into_iter().collect();
    }
    reading.capable.sort();
    if let Some(path) = r.cache
        && let Err(e) = cache.save(path)
    {
        reading.notes.push(format!("the status cache could not be written to {}: {e}", path.display()));
    }
    Ok(reading)
}

/// What changed in a catch-up: the ids whose bytes came from the feed,
/// and what each replaced (none: new to the cache).
type Changed = BTreeMap<String, Option<Cached>>;

/// The feed read from the cache's cursor into it: a snapshot replaces
/// what it held, a cursor's records and tombstones are applied over it. A
/// cursor the registry no longer knows starts again from the snapshot.
/// Every page is read before any is applied, so a catch-up that fails
/// part way changes nothing. Only session, head, change-log and ledger
/// records are kept.
fn catch_up(cache: &mut Cache, source: &dyn Source, now: jiff::Timestamp) -> Result<Changed, gruntas_api::Error> {
    let mut since = cache.cursor;
    let mut pages = Vec::new();
    let mut snapshot = since == 0;
    for _ in 0..PAGES {
        let feed = match source.feed(since) {
            Err(e) if e.status == 422 && since != 0 && pages.is_empty() => {
                since = 0;
                snapshot = true;
                continue;
            }
            other => other?,
        };
        let (next, more) = (feed.next, feed.more);
        pages.push(feed);
        since = next;
        if !more {
            break;
        }
    }
    let mut changed = Changed::new();
    let whole = pages.last().is_some_and(|f| !f.more);
    if snapshot && !whole {
        // Cut short at `PAGES`: what it holds is applied, nothing is taken
        // as gone, and the next read starts again from the snapshot.
        since = 0;
    }
    if snapshot && whole {
        // The snapshot is every live record: what the cache held and it
        // does not name is gone (or withheld, which the head catches).
        let live: HashSet<&str> = pages.iter().flat_map(|f| f.records.iter().map(|r| r.id.as_str())).collect();
        cache.records.retain(|id, _| live.contains(id.as_str()));
    }
    for feed in pages {
        for r in feed.records {
            if RecordId::parse(&r.id).is_none() || !matches!(r.kind, wire::Kind::Session | wire::Kind::Head | wire::Kind::Changes | wire::Kind::Ledger) {
                continue;
            }
            let sealed = e2e::hex(&r.sealed);
            if cache.records.get(&r.id).is_some_and(|h| h.version == r.version && h.sealed == sealed) {
                continue;
            }
            let entry = Cached { kind: r.kind, version: r.version, device: r.device.to_ascii_lowercase(), sealed, received_at: now.to_string() };
            let before = cache.records.insert(r.id.clone(), entry);
            changed.entry(r.id).or_insert(before);
        }
        for r in feed.removed {
            cache.records.remove(&r.id);
        }
    }
    cache.cursor = since;
    Ok(changed)
}

/// One machine's records as opened: its head with when it was received,
/// its sessions with their ids, versions and receipts, and its change-log
/// segments with their ids and versions.
#[derive(Default)]
struct Opened {
    head: Option<(Head, jiff::Timestamp)>,
    sessions: Vec<(RecordId, u64, SessionRecord, jiff::Timestamp)>,
    segments: Vec<(RecordId, u64, Segment)>,
    reports: Vec<String>,
}

/// A record's body, as opened.
enum Body {
    Session(Box<SessionRecord>),
    Head(Head),
    Segment(Segment),
    Ledger(LedgerRecord),
}

/// A session, head or change-log record opened against `pin`.
fn open_one(stored: &Stored, pin: Option<&Pin>, ids: &IdKey, reader: &store::Reader<'_>) -> Result<(Body, store::Opened), Refusal> {
    match stored.kind {
        Kind::Head => open_head(stored, pin, ids, reader).map(|(h, o)| (Body::Head(h), o)),
        Kind::Changes => open_segment(stored, pin, ids, reader).map(|(s, o)| (Body::Segment(s), o)),
        Kind::Ledger => open_ledger(stored, pin, ids, reader).map(|(l, o)| (Body::Ledger(l), o)),
        _ => open_session(stored, pin, ids, reader).map(|(s, o)| (Body::Session(Box::new(s)), o)),
    }
}

/// Every session and head record in the cache opened against its pin
/// (D7, R-CST-3), by the signer it opened as. One that came from the feed
/// and is refused keeps the version before it, its refusal reported with
/// that version's signer; one refused with none before it (or from the
/// cache, after a rotation) is dropped, and said as a note, since what
/// the registry says of its writer is not to be taken.
fn open_all(cache: &mut Cache, changed: &Changed, ids: &IdKey, reader: &store::Reader<'_>, notes: &mut Vec<String>, ledger: &mut Vec<super::ledger::Reported>) -> BTreeMap<String, Opened> {
    let mut by: BTreeMap<String, Opened> = BTreeMap::new();
    let mut refusals: Vec<(Option<String>, String)> = Vec::new();
    let names: Vec<String> = cache.records.keys().cloned().collect();
    for name in names {
        let Some(id) = RecordId::parse(&name) else { continue };
        let entry = cache.records[&name].clone();
        let Some(stored) = Cache::stored(id, &entry) else { continue };
        let pin = cache.pin(&name);
        let what = match stored.kind {
            Kind::Head => "head",
            Kind::Changes => "change-log segment",
            Kind::Ledger => "ledger record",
            _ => "session record",
        };
        let (opened, at) = match open_one(&stored, pin.as_ref(), ids, reader) {
            Ok(o) => (o, entry.received()),
            Err(refusal) => {
                let before = changed.get(&name).cloned().flatten();
                let kept = before.as_ref().and_then(|b| Cache::stored(id, b)).and_then(|s| open_one(&s, pin.as_ref(), ids, reader).ok());
                match (kept, before) {
                    // The last good version kept, and shown.
                    (Some(o), Some(b)) => {
                        refusals.push((Some(o.1.signer.to_string()), format!("a {what} was refused: {refusal}")));
                        cache.records.insert(name.clone(), b.clone());
                        (o, b.received())
                    }
                    _ => {
                        refusals.push((None, format!("a {what} the registry served was refused: {refusal}")));
                        cache.records.remove(&name);
                        continue;
                    }
                }
            }
        };
        let ((body, o), at) = (opened, at);
        cache.pins.insert(name.clone(), KeptPin { version: o.pin.version, hash: e2e::hex(&o.pin.hash), signer: o.signer.to_string() });
        // A machine's ledger is read beside its status, not as it: a
        // machine that wrote only its ledger is no machine with sessions.
        if let Body::Ledger(record) = body {
            ledger.push(super::ledger::Reported { record, received_at: at });
            continue;
        }
        let of = by.entry(o.signer.to_string()).or_default();
        match body {
            Body::Head(head) => of.head = Some((head, at)),
            Body::Session(s) => of.sessions.push((id, o.version, *s, at)),
            Body::Segment(s) => of.segments.push((id, o.version, s)),
            Body::Ledger(_) => {}
        }
    }
    for (signer, report) in refusals {
        match signer.and_then(|d| by.get_mut(&d)) {
            Some(of) => of.reports.push(report),
            None => notes.push(report),
        }
    }
    by
}

/// The store's id key, read (never minted: a reader writes nothing) and
/// its sealed record kept in the cache, so a read with the registry
/// unreachable still opens what the cache holds. None when there is none
/// yet, or it cannot be had, which is said.
fn id_key_of(api: &gruntas_api::Client, person: &str, reader: &store::Reader<'_>, cache: &mut Cache, notes: &mut Vec<String>) -> Option<IdKey> {
    let held = || cache.id_key.as_ref().and_then(|(rev, hex)| Some((*rev, e2e::unhex(hex)?)));
    let (revision, sealed) = match Registry(api).get(RecordKind::StoreIdKey, 0) {
        Ok(Fetched::Record(row)) => (row.revision, row.sealed),
        Ok(Fetched::Absent | Fetched::Unchanged) => {
            if !cache.pins.is_empty() {
                notes.push("the registry holds no id key for your store, though this device read the store before; nothing in it is read".into());
            }
            return None;
        }
        Err(e) => match held() {
            Some(kept) => kept,
            None => {
                if !cache.records.is_empty() || !cache.pins.is_empty() {
                    notes.push(format!("your store's id key could not be read, so no status in it is read: {}", e.message));
                }
                return None;
            }
        },
    };
    match id_key::open(&sealed, revision, person, reader) {
        Ok(k) => {
            cache.id_key = Some((revision, e2e::hex(&sealed)));
            Some(k)
        }
        Err(r) => {
            notes.push(format!("your store's id key is refused, so no status in it is read: {r}"));
            None
        }
    }
}

/// A machine read from the store: its sessions as one board, held to its
/// head (a record its head names served signed by another machine at that
/// version or later was taken there, not withheld); last known when its
/// head is not fresh. Whether the head named a record not served, or one
/// at an older version.
fn from_store(device: String, online: bool, of: &Opened, everywhere: &BTreeMap<RecordId, (u64, String)>, now: jiff::Timestamp) -> (Read, bool) {
    let mut reports = of.reports.clone();
    let head_received_at = of.head.as_ref().map(|(_, at)| *at);
    let fresh = online && head_received_at.is_some_and(|at| now.duration_since(at) <= jiff::SignedDuration::try_from(LAPSE).unwrap_or_default());
    let mut short = false;
    let mut resurrected: Vec<RecordId> = Vec::new();
    match &of.head {
        Some((head, _)) => {
            let named = head;
            let mut served: Vec<(RecordId, u64)> = of.sessions.iter().map(|(id, v, ..)| (*id, *v)).chain(of.segments.iter().map(|(id, v, _)| (*id, *v))).collect();
            for e in &named.records {
                if let Some(id) = RecordId::parse(&e.id)
                    && !served.iter().any(|(s, _)| *s == id)
                    && everywhere.get(&id).is_some_and(|(v, signer)| *v >= e.version && !signer.is_empty() && !signer.eq_ignore_ascii_case(&device))
                {
                    served.push((id, e.version));
                }
            }
            let check = named.compare(&served);
            short = !check.withheld.is_empty() || !check.behind.is_empty();
            let published = |id: &RecordId| of.sessions.iter().find(|(i, ..)| i == id).map(|(_, _, s, _)| s.published_at.clone()).or_else(|| of.segments.iter().find(|(i, ..)| i == id).map(|(_, _, s)| s.published_at.clone()));
            let head_at = head.published_at.parse::<jiff::Timestamp>().ok();
            // One newer than the head (written since it) is not resurrected.
            resurrected = check.unlisted.iter().filter(|id| published(id).and_then(|p| p.parse::<jiff::Timestamp>().ok()).zip(head_at).is_none_or(|(p, h)| p <= h)).copied().collect();
            if !check.withheld.is_empty() {
                reports.push(format!("the registry withheld {} of its records that its head names: {}", check.withheld.len(), joined(check.withheld.iter())));
            }
            if !check.behind.is_empty() {
                reports.push(format!("the registry served {} of its records at an older version than its head names: {}", check.behind.len(), joined(check.behind.iter().map(|(id, ..)| id))));
            }
            if !resurrected.is_empty() {
                reports.push(format!("the registry served {} records its head no longer names, left out: {}", resurrected.len(), joined(resurrected.iter())));
            }
        }
        None => reports.push("the registry served its session records but not its head, so they show as last known".into()),
    }
    let shown: Vec<&(RecordId, u64, SessionRecord, jiff::Timestamp)> = of.sessions.iter().filter(|(id, ..)| !resurrected.contains(id)).collect();
    let mut tasks: Vec<Task> = shown.iter().map(|(_, _, s, _)| s.task.clone()).collect();
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    tasks.dedup_by(|a, b| a.id == b.id);
    if !fresh {
        // Last known: health unknown, and never working (R-CST-7).
        for t in &mut tasks {
            t.metadata.gruntas.health = Some(status::Field::harness(Health::Unknown));
            if matches!(t.status.state, TaskState::Working | TaskState::Submitted) {
                t.status.state = TaskState::Unspecified;
            }
        }
    }
    let sessions = shown.iter().map(|(_, _, s, at)| (s.task.id.clone(), (s.published_at.clone(), *at))).collect();
    // Its change log: the segments not left out, their changes in the
    // order logged (each later than the one before).
    let mut changes: Vec<Change> = of.segments.iter().filter(|(id, ..)| !resurrected.contains(id)).flat_map(|(_, _, s)| s.changes.iter().cloned()).collect();
    changes.sort_by_key(|c| c.at.parse::<jiff::Timestamp>().unwrap_or(jiff::Timestamp::UNIX_EPOCH));
    // A change moved between two parts as the log was cut, served in both.
    changes.dedup_by(|a, b| a.at == b.at && a.session == b.session);
    let published_at = of.head.as_ref().map_or_else(|| of.sessions.iter().map(|(_, _, s, _)| s.published_at.clone()).max().unwrap_or_default(), |(h, _)| h.published_at.clone());
    let board = Board { device: device.clone(), published_at, sessions: tasks.iter().map(|t| t.id.clone()).collect(), tasks, load_history: Vec::new() };
    (Read { device, online, received_at: head_received_at.unwrap_or(now), board: Ok(board), live: Some(Live { fresh, head_received_at, sessions }), needs_update: false, reports, changes: Some(changes) }, short)
}

fn joined<'a>(ids: impl Iterator<Item = &'a RecordId>) -> String {
    ids.map(|id| id.to_string()[..12].to_string()).collect::<Vec<_>>().join(", ")
}
