//! `changes` (GA03, D4): what this machine's sessions did since a time, from
//! the daemon's 24-hour log of their state transitions and reports.
//!
//! The log is kept by the board's publisher (`boards::tick`), which reads
//! the daemon's Tasks every `boards::POLL`: a session whose state moved is a
//! transition, one whose summary changed is a report (with the state it
//! set). Kept in `FILE` beside `status.json`, with what each session was
//! last seen as, so a restarted daemon logs no session twice. Each change's
//! time is later than every one before it, so an answer's `at`, the last
//! change it holds, is a `since` that skips nothing: neither a change
//! logged as the answer was read nor one an answer cut for size left out.
//!
//! The same look logs this machine's lists' events (R-CHG-1, D13), each
//! with its list's project, key and title (`Change::list`), from what
//! `lists.json` holds against what the log last saw of it: a decision
//! opened, a decision answered, a list finished (completed or canceled) or
//! failed, and a holder gone: an unfinished list's holder session alive on
//! no machine, with no session claiming the list for `HOLDER_GONE_AFTER`.
//! The log's first look at the lists logs none of what is already there.
//!
//! **Past a restart of the machine.** `FILE` and `lists.json` go with one
//! where the daemon's directory is on a `tmpfs`. What the lists were last
//! seen as is kept in gruntas's home too (`Watch::keep_in`, `SEEN`), so the
//! log begun again knows what it had said and what is news; a list not back
//! in `lists.json` yet (`answers::rule` reads this machine's again) stays
//! known meanwhile. The copy is `SETTLED` behind, so an event logged just
//! before the machine stopped, and maybe never sent, is logged once more:
//! what was sent is not sent twice (`rings`, by each event's own name).
//!
//! **Each event is one machine's.** Every machine that writes in a project
//! holds a copy of its lists, so each would log each event. Only the machine
//! running the list's holder logs it (`shared_lists::Standing`): the one
//! that has the holder registered, known without a network, else the one
//! the store says ran it last. A list no store read now holds is this
//! machine's only if it was at its last look, or its holder is on this
//! machine's board: else it is a copy whose store is not open here. While
//! the store cannot say, the event is left as not seen yet, so a later look
//! logs it: late, never lost. An event
//! from before the list or its session came to this machine was the machine's
//! it came from, and is not logged again; but a decision still open on a list
//! that is this machine's is logged however old, since no other says it. A
//! daemon older than this logs its copies' events as its own until it is
//! updated.
//!
//! And the machine's own auto-upgrade events (auto-upgrade R-AUP-18, D8),
//! the same way, from the binary-state record beside its binaries and the
//! version the daemon runs against what the log last saw of them
//! (`UpgradeSeen`): a release staged, a restart onto a newer version, a
//! release rolled back (with the failure), a pause and a block. Their
//! `session` is `MACHINE_SESSION`, and their `summary` says them in words,
//! which is what a gruntas older than the events shows. They are kept as
//! long as every other change.

use super::super::auto::Config;
use super::super::shared_lists::{self, Standing};
use crate::daemon::lists::Store;
use crate::daemon::registry::{write_private, write_private_synced, Registry};
use gruntas_api::autoupgrade::release::{is_release, version_less};
use gruntas_api::autoupgrade::state::{BinaryState, HaltKind};
use gruntas_client::host_command::{Change, ChangesSince, HostAnswer, ListChange, ListEvent, UpgradeChange, UpgradeEvent, MACHINE_SESSION, MAX_RECORD};
use gruntas_client::lists::{Decision, DecisionState, List, ListState};
use gruntas_client::status::{Task, TaskState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "changes.json";
/// What the lists were last seen as, in gruntas's home (`Watch::keep_in`).
pub const SEEN: &str = "lists-seen.json";
/// How far behind the log `SEEN` is written: longer than an event logged
/// takes to be queued as a ring (`announce`'s `Rings::EVERY`).
const SETTLED: jiff::SignedDuration = jiff::SignedDuration::from_mins(1);
/// How long a list or decision `lists.json` no longer holds stays known.
const ABSENT_KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(7 * 24);
/// How long a change is kept.
const KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);
/// The most changes kept, however recent.
const MAX_CHANGES: usize = 5000;
/// The most JSON an answer's changes take: within an answer record, with
/// room for its sealing. One change is far less (a summary is at most
/// `registry::SUMMARY_MOST` characters).
const MOST: usize = MAX_RECORD * 3 / 4;
/// How long an unfinished list's holder is gone, unclaimed, before it is
/// logged (D13).
const HOLDER_GONE_AFTER: jiff::SignedDuration = jiff::SignedDuration::from_mins(2);
/// How often the store is asked whose the lists are that this machine does
/// not run: a list held elsewhere is asked about for as long as it is
/// unfinished.
const ASK_EVERY: jiff::SignedDuration = jiff::SignedDuration::from_secs(30);
/// How old an event on a list this machine never held may be and still be
/// news here.
const NEWS_FOR: jiff::SignedDuration = jiff::SignedDuration::from_mins(2);

/// What a session was last seen as: its state and its summary.
type Seen = (TaskState, String);

#[derive(Debug, Default, Serialize, Deserialize)]
struct Log {
    #[serde(default)]
    seen: BTreeMap<String, Seen>,
    /// Oldest first, each later than the one before.
    #[serde(default)]
    changes: Vec<Change>,
    /// What the lists were last seen as; none before the first look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lists: Option<ListsSeen>,
    /// What the machine's auto-upgrade was last seen as; none before the
    /// first look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upgrade: Option<UpgradeSeen>,
}

/// What the changes log compares of the machine's auto-upgrade: the
/// version the daemon runs, and from the binary-state record the release
/// staged, the releases skipped (each one rolled back) and why the last
/// one failed, and a pause or block with its reason.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpgradeSeen {
    pub running: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<(String, String)>,
    /// `paused` or `blocked` (or a kind a newer gruntas names), and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub halt: Option<(String, String)>,
}

impl UpgradeSeen {
    /// The daemon running `running` over binaries whose record is `record`.
    pub fn of(running: &str, record: &BinaryState) -> UpgradeSeen {
        UpgradeSeen {
            running: running.to_string(),
            staged: record.staged.as_ref().map(|b| b.version.clone()),
            skipped: record.skipped.clone(),
            failure: record.failure.as_ref().map(|f| (f.version.clone(), f.reason.clone())),
            halt: record.halt.as_ref().map(|h| (String::from(h.kind.clone()), h.reason.clone())),
        }
    }
}

/// The most of a reason an event's summary carries: as much as an
/// announcement's (`presence::MAX_UPGRADE_REASON`).
const MOST_REASON: usize = gruntas_client::presence::MAX_UPGRADE_REASON;

/// What this machine's lists and decisions were last seen as.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct ListsSeen {
    #[serde(default)]
    lists: Vec<ListSeen>,
    /// Each decision, by id: whether it was answered.
    #[serde(default)]
    decisions: BTreeMap<String, bool>,
    /// Those of `decisions` that `lists.json` does not hold: since when.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    absent: BTreeMap<String, String>,
}

impl ListsSeen {
    /// What `was` knew and `lists.json` does not hold `now`, kept known for
    /// `ABSENT_KEPT`.
    fn keep_absent(&mut self, was: &ListsSeen, store: &Store, now: jiff::Timestamp) {
        let since = |at: Option<&String>| at.cloned().unwrap_or_else(|| now.to_string());
        let fresh = |at: &str| at.parse::<jiff::Timestamp>().is_ok_and(|t| now.duration_since(t) < ABSENT_KEPT);
        for l in was.lists.iter().filter(|l| store.list(&l.project, &l.key).is_none()) {
            let at = since(l.absent.as_ref());
            if fresh(&at) {
                self.lists.push(ListSeen { absent: Some(at), ..l.clone() });
            }
        }
        for (id, answered) in was.decisions.iter().filter(|(id, _)| store.decision(id).is_none()) {
            let at = since(was.absent.get(id));
            if fresh(&at) {
                self.decisions.insert(id.clone(), *answered);
                self.absent.insert(id.clone(), at);
            }
        }
    }
}

/// A list as last seen: its state and holder, since when that holder has
/// been deregistered, whether its going was logged, how many times the list
/// was taken up again (or finished) after one that was, whether it was this
/// machine's to tell the person about, and since when `lists.json` does not
/// hold it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListSeen {
    project: String,
    key: String,
    state: ListState,
    holder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone_since: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gone_logged: bool,
    #[serde(default)]
    resumed: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ours: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    absent: Option<String>,
}

impl Log {
    fn load(dir: &Path) -> Log {
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
}

/// The publisher's log of the changes, loaded at its first look and kept;
/// and the lists as `lists.json` last read, with which file it was.
#[derive(Debug, Default)]
pub struct Watch {
    log: Option<Log>,
    store: Option<(Stamp, Store)>,
    whose: Whose,
    home: Option<Home>,
}

/// Where what the lists were last seen as outlives a restart of the machine
/// (the module's), as it was last written there, and what is written next,
/// from when it was seen.
#[derive(Debug, Default)]
struct Home {
    dir: PathBuf,
    written: Option<ListsSeen>,
    next: Option<(jiff::Timestamp, ListsSeen)>,
}

impl Home {
    fn load(&mut self) -> Option<ListsSeen> {
        self.written = std::fs::read(self.dir.join(SEEN)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        self.written.clone()
    }

    /// `seen` now: what it was `SETTLED` ago written. One that can't be is
    /// tried again after as long.
    fn keep(&mut self, seen: &ListsSeen, now: jiff::Timestamp) {
        if let Some((at, due)) = self.next.take_if(|(at, _)| now.duration_since(*at) >= SETTLED) {
            match self.write(&due) {
                Ok(()) => self.written = Some(due),
                Err(_) => self.next = Some((now.max(at), due)),
            }
        }
        if self.next.is_none() && self.written.as_ref() != Some(seen) {
            self.next = Some((now, seen.clone()));
        }
    }

    fn write(&self, seen: &ListsSeen) -> std::io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir)?;
        write_private_synced(&self.dir, SEEN, &serde_json::to_vec(seen).map_err(std::io::Error::other)?)
    }
}

/// Says whose each list is, given its project, key and holder session.
type Ask = Box<dyn FnMut(&[(&str, &str, &str)]) -> Vec<Standing> + Send>;

/// Who says whose a list is: the process's store, asked at most once every
/// `ASK_EVERY`, or a test's stand-in.
#[derive(Default)]
struct Whose {
    ask: Option<Ask>,
    asked: Option<jiff::Timestamp>,
}

impl std::fmt::Debug for Whose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Whose").field("asked", &self.asked).finish_non_exhaustive()
    }
}

impl Whose {
    /// Whether other machines may hold copies of this one's lists.
    fn copies(&self) -> bool {
        self.ask.is_some() || shared_lists::shares()
    }

    fn of(&mut self, lists: &[(&str, &str, &str)], now: jiff::Timestamp) -> Vec<Standing> {
        if lists.is_empty() {
            return Vec::new();
        }
        if let Some(ask) = &mut self.ask {
            return ask(lists);
        }
        if shared_lists::shares() {
            if self.asked.is_some_and(|at| now.duration_since(at) < ASK_EVERY) {
                return vec![Standing::Unread; lists.len()];
            }
            self.asked = Some(now);
        }
        shared_lists::standings(lists)
    }
}

impl Watch {
    /// A watch told whose each list is by `ask`, in place of the store.
    pub fn asking(ask: impl FnMut(&[(&str, &str, &str)]) -> Vec<Standing> + Send + 'static) -> Watch {
        Watch { whose: Whose { ask: Some(Box::new(ask)), asked: None }, ..Watch::default() }
    }

    /// What the lists were last seen as kept in `home` as well, past a
    /// restart of the machine (the module's).
    pub fn keep_in(&mut self, home: &Path) {
        self.home = Some(Home { dir: home.to_path_buf(), ..Home::default() });
    }

    /// The changes logged, oldest first, as of the last look: what the
    /// daemon publishes as its change log's segments (central state D21).
    pub fn log(&self) -> &[Change] {
        self.log.as_ref().map_or(&[], |l| &l.changes)
    }
}

/// Which `lists.json` was read: each save puts a new file in place, so its
/// inode tells one from the next, its time as well.
type Stamp = (u64, std::time::SystemTime);

impl Watch {
    /// `tasks`, as the daemon's board has them `now`: each session's change
    /// since the last look added to `dir`'s log, and each of its lists'
    /// events; the log cut to 24 hours and `MAX_CHANGES`. Written only
    /// when something changed.
    pub fn observe(&mut self, dir: &Path, tasks: &[Task], now: jiff::Timestamp) {
        self.observe_with(dir, tasks, None, now);
    }

    /// `observe`, with the machine's auto-upgrade as it stands `now`
    /// (`UpgradeSeen`): its events logged too. None leaves them as last
    /// seen.
    pub fn observe_with(&mut self, dir: &Path, tasks: &[Task], upgrade: Option<&UpgradeSeen>, now: jiff::Timestamp) {
        let store = read_lists(&mut self.store, dir);
        let home = &mut self.home;
        let log = self.log.get_or_insert_with(|| {
            let mut log = Log::load(dir);
            log.lists = log.lists.or_else(|| home.as_mut()?.load());
            log
        });
        let mut at = log.changes.last().and_then(|c| c.at.parse::<jiff::Timestamp>().ok()).map_or(now, |last| now.max(last));
        let mut changed = false;
        for t in tasks {
            let state = t.status.state;
            let summary = t.status.message.as_ref().map(|m| m.summary()).unwrap_or_default();
            let was = log.seen.get(&t.id);
            let moved = was.is_none_or(|w| w.0 != state);
            let reported = !summary.is_empty() && was.is_none_or(|w| w.1 != summary);
            if moved || reported {
                at += jiff::SignedDuration::from_nanos(1);
                log.changes.push(Change { session: t.id.clone(), at: at.to_string(), state: Some(state), summary: reported.then(|| summary.clone()), list: None, project: t.metadata.gruntas.project.as_ref().map(|p| p.value.clone()), upgrade: None });
                changed = true;
            }
            if was != Some(&(state, summary.clone())) {
                log.seen.insert(t.id.clone(), (state, summary));
                changed = true;
            }
        }
        // A session no longer on the board is forgotten; an empty board
        // (`status.json` unread) forgets none, or each would log again.
        let before = log.seen.len();
        if !tasks.is_empty() {
            log.seen.retain(|id, _| tasks.iter().any(|t| t.id == *id));
        }
        if let Some(store) = store {
            changed |= log.observe_lists(dir, store, tasks, &mut self.whose, now, &mut at);
        }
        if let (Some(home), Some(seen)) = (home, &log.lists) {
            home.keep(seen, now);
        }
        if let Some(upgrade) = upgrade {
            changed |= log.observe_upgrade(upgrade, &mut at);
        }
        if !changed && log.seen.len() == before {
            return;
        }
        let oldest = now - KEPT;
        log.changes.retain(|c| c.at.parse::<jiff::Timestamp>().is_ok_and(|t| t >= oldest));
        let over = log.changes.len().saturating_sub(MAX_CHANGES);
        log.changes.drain(..over);
        if let Ok(bytes) = serde_json::to_vec(&*log) {
            let _ = write_private(dir, FILE, &bytes);
        }
    }
}

/// `dir`'s lists, read again into `kept` only when `lists.json` changed;
/// none when it can't be read (no file is no lists).
fn read_lists<'a>(kept: &'a mut Option<(Stamp, Store)>, dir: &Path) -> Option<&'a Store> {
    use std::os::unix::fs::MetadataExt;
    let path = dir.join(crate::daemon::lists::FILE);
    let stamp = match std::fs::metadata(&path) {
        Ok(m) => (m.ino(), m.modified().ok()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, std::time::SystemTime::UNIX_EPOCH),
        Err(_) => return None,
    };
    if kept.as_ref().is_none_or(|(at, _)| *at != stamp) {
        let store = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(_) => return None,
        };
        *kept = Some((stamp, store));
    }
    kept.as_ref().map(|(_, s)| s)
}

impl Log {
    /// `store`'s events since the last look logged, each at the next
    /// nanosecond from `at`; whether the log changed. The first look logs
    /// none: what is there already happened. Only this machine's (`whose`,
    /// the module's): another's is passed over, and one not known yet is
    /// left as it was last seen.
    fn observe_lists(&mut self, dir: &Path, store: &Store, tasks: &[Task], whose: &mut Whose, now: jiff::Timestamp, at: &mut jiff::Timestamp) -> bool {
        let first = self.lists.is_none();
        let was = self.lists.take().unwrap_or_default();
        let seen_as = |l: &List| was.lists.iter().find(|s| s.project == l.project && s.key == l.key);
        // Read once, at the first list looked at; none when it doesn't read.
        let registry = if store.lists().is_empty() { None } else { Registry::try_read(dir) };
        let here = |session: &str| registry.as_ref().map(|r| r.get(session).is_some());
        // Since when an unfinished list's holder is gone from this machine,
        // and whether its going is settled; as it stood while the
        // registrations don't read.
        let gone = |l: &List| {
            let kept = seen_as(l).filter(|b| b.holder == l.holder.session && !b.state.is_finished()).map(|b| (b.gone_since.clone(), b.gone_logged)).unwrap_or_default();
            match here(&l.holder.session) {
                _ if l.state.is_finished() => (None, false),
                None => kept,
                Some(true) => (None, false),
                Some(false) => (Some(kept.0.unwrap_or_else(|| now.to_string())), kept.1),
            }
        };
        let gone_due = |l: &List| {
            let (since, logged) = gone(l);
            here(&l.holder.session) == Some(false) && !logged && since.and_then(|s| s.parse::<jiff::Timestamp>().ok()).is_some_and(|t| now.duration_since(t) >= HOLDER_GONE_AFTER)
        };
        // Only a list that moves to finished: from one finished state to
        // another is no news.
        let ended = |l: &List| !first && l.state.is_finished() && seen_as(l).is_none_or(|b| !b.state.is_finished());
        let opened = |d: &Decision| !first && !was.decisions.contains_key(&d.id);
        let answered = |d: &Decision| !first && d.answer.is_some() && was.decisions.get(&d.id) != Some(&true);

        // Whose each list with something to say is: this machine's when it
        // has the holder, else as the store says.
        let news = |l: &List| ended(l) || gone_due(l) || store.decisions().iter().any(|d| d.project == l.project && d.list == l.key && (opened(d) || answered(d)));
        let asked: Vec<&List> = store.lists().iter().filter(|l| here(&l.holder.session) != Some(true) && news(l)).collect();
        let told = whose.of(&asked.iter().map(|l| (l.project.as_str(), l.key.as_str(), l.holder.session.as_str())).collect::<Vec<_>>(), now);
        // Whether what happened at `when` on `l` was before the list, or the
        // session `by` it, came here: the machine it came from says it.
        let copies = whose.copies();
        let hosted = |session: &str| here(session) == Some(true) || tasks.iter().any(|t| t.id == session);
        let before = |a: &str, b: &str| a.parse::<jiff::Timestamp>().ok().zip(b.parse::<jiff::Timestamp>().ok()).is_some_and(|(a, b)| a < b);
        // Never on a list that was this machine's at its last look: what
        // happened since is its to say, its session here again or not.
        let was_ours = |l: &List| seen_as(l).is_some_and(|b| b.ours && b.holder == l.holder.session);
        let standing = |l: &List| match asked.iter().position(|a| std::ptr::eq(*a, l)) {
            Some(i) => match told.get(i).copied().unwrap_or(Standing::Unread) {
                Standing::Unheld if was_ours(l) || hosted(&l.holder.session) => Standing::Mine,
                Standing::Unheld => Standing::Unread,
                s => s,
            },
            None => Standing::Mine,
        };
        let elsewhere = |l: &List, by: &str, when: &str| {
            let came = registry.as_ref().and_then(|r| r.registered_at(by));
            copies
                && !was_ours(l)
                && if here(&l.holder.session) == Some(true) {
                    came.is_some_and(|came| before(when, came)) || (!hosted(by) && before(when, &l.holder.since))
                } else {
                    seen_as(l).is_none() && when.parse::<jiff::Timestamp>().is_ok_and(|t| now.duration_since(t) > NEWS_FOR)
                }
        };
        // A decision still open on a list whose session is gone, however old:
        // no other machine says it, and it rings once by its id.
        let waits = |l: &List, d: &Decision| d.state == DecisionState::Open && here(&l.holder.session) != Some(true);

        let mut seen = ListsSeen::default();
        let mut events: Vec<(String, ListChange)> = Vec::new();
        let event = |l: &List, event: ListEvent, decision: Option<&str>| ListChange { event, project: l.project.clone(), key: l.key.clone(), title: l.title.clone(), decision: decision.map(str::to_string), resumed: None };
        for d in store.decisions() {
            if let Some(l) = store.lists().iter().find(|l| l.project == d.project && l.key == d.list).filter(|_| opened(d) || answered(d)) {
                match standing(l) {
                    Standing::Mine => {
                        if opened(d) && (waits(l, d) || !elsewhere(l, &d.opened_by, &d.opened_at)) {
                            events.push((d.opened_by.clone(), event(l, ListEvent::DecisionOpened, Some(&d.id))));
                        }
                        if answered(d) && !d.answer.as_ref().is_some_and(|a| elsewhere(l, &l.holder.session, &a.at)) {
                            events.push((l.holder.session.clone(), event(l, ListEvent::DecisionAnswered, Some(&d.id))));
                        }
                    }
                    Standing::Theirs { .. } => {}
                    Standing::Unheld | Standing::Unread => {
                        if let Some(b) = was.decisions.get(&d.id) {
                            seen.decisions.insert(d.id.clone(), *b);
                        }
                        continue;
                    }
                }
            }
            seen.decisions.insert(d.id.clone(), d.answer.is_some());
        }
        for l in store.lists() {
            let (gone_since, gone_logged) = gone(l);
            // Only a going that was logged and no longer stands counts, so a
            // restart, which finds its holder gone still, raises nothing.
            let resumed = seen_as(l).map_or(0, |b| b.resumed.saturating_add(u32::from(b.gone_logged && !gone_logged)));
            let mut s = ListSeen { project: l.project.clone(), key: l.key.clone(), state: l.state, holder: l.holder.session.clone(), gone_since, gone_logged, resumed, ours: false, absent: None };
            s.ours = here(&l.holder.session) == Some(true)
                || match asked.iter().any(|a| std::ptr::eq(*a, l)).then(|| standing(l)) {
                    Some(Standing::Mine) => true,
                    Some(Standing::Theirs { .. }) => false,
                    Some(Standing::Unheld | Standing::Unread) | None => was_ours(l),
                };
            if ended(l) {
                match standing(l) {
                    Standing::Mine if !l.finished_at.as_deref().is_some_and(|f| elsewhere(l, &l.holder.session, f)) => {
                        let e = if l.state == ListState::Failed { ListEvent::ListFailed } else { ListEvent::ListFinished };
                        events.push((l.holder.session.clone(), event(l, e, None)));
                    }
                    Standing::Mine | Standing::Theirs { .. } => {}
                    // Unfinished still, as far as the log saw.
                    Standing::Unheld | Standing::Unread => s.state = seen_as(l).map_or(ListState::Working, |b| b.state),
                }
            }
            // A finished list's holder is never gone; one reopened is
            // judged anew.
            if gone_due(l) {
                match standing(l) {
                    Standing::Mine => {
                        events.push((l.holder.session.clone(), ListChange { resumed: Some(resumed), ..event(l, ListEvent::HolderGone, None) }));
                        s.gone_logged = true;
                    }
                    // Its machine says it, or did.
                    Standing::Theirs { ended: true } => s.gone_logged = true,
                    // Alive there, or that machine asleep, which says it
                    // once it is back.
                    Standing::Theirs { ended: false } | Standing::Unheld | Standing::Unread => {}
                }
            }
            seen.lists.push(s);
        }
        seen.keep_absent(&was, store, now);
        let changed = !events.is_empty() || first || seen != was;
        for (session, list) in events {
            *at += jiff::SignedDuration::from_nanos(1);
            self.changes.push(Change { session, at: at.to_string(), state: None, summary: None, list: Some(list), project: None, upgrade: None });
        }
        self.lists = Some(seen);
        changed
    }
}

impl Log {
    /// The machine's auto-upgrade events since the last look, from `now`
    /// against what the log last saw, each at the next nanosecond from
    /// `at`; whether the log changed. The first look logs none.
    fn observe_upgrade(&mut self, now: &UpgradeSeen, at: &mut jiff::Timestamp) -> bool {
        let Some(was) = self.upgrade.replace(now.clone()) else { return true };
        if was == *now {
            return false;
        }
        for (event, summary) in upgrade_events(&was, now) {
            *at += jiff::SignedDuration::from_nanos(1);
            self.changes.push(Change { session: MACHINE_SESSION.into(), at: at.to_string(), state: None, summary: Some(summary), list: None, project: None, upgrade: Some(event) });
        }
        true
    }
}

/// What happened to the machine's binaries between two looks, oldest
/// first, each with its words: a release staged; the daemon onto a newer
/// version than it ran (a restart: a rollback brings an older one back);
/// each release newly skipped, which is one rolled back; a pause, and a
/// block.
fn upgrade_events(was: &UpgradeSeen, now: &UpgradeSeen) -> Vec<(UpgradeChange, String)> {
    let mut out = Vec::new();
    let halt = |kind: &str| now.halt.as_ref().filter(|(k, _)| k == kind && was.halt.as_ref().is_none_or(|(w, _)| w != kind)).map(|(_, r)| trimmed(r));
    let (paused, blocked) = (halt(&String::from(HaltKind::Paused)), halt(&String::from(HaltKind::Blocked)));
    let change = |event, version: &str, from: Option<&str>, reason: Option<&str>| UpgradeChange { event, version: version.to_string(), from: from.map(str::to_string), reason: reason.map(str::to_string) };
    if let Some(v) = now.staged.as_deref().filter(|v| was.staged.as_deref() != Some(v)) {
        out.push((change(UpgradeEvent::Staged, v, None, None), format!("auto-upgrade: {v} staged")));
    }
    if version_less(&was.running, &now.running) {
        let (v, from) = (&now.running, &was.running);
        out.push((change(UpgradeEvent::Restarted, v, Some(from), None), format!("auto-upgrade: restarted onto {v}, from {from}")));
    }
    for v in now.skipped.iter().filter(|v| !was.skipped.contains(v)) {
        // The record keeps the failure of the release last rolled back; a
        // record without it says why only when it pauses.
        let failure = now.failure.as_ref().filter(|(of, _)| of == v).map(|(_, f)| trimmed(&format!("{v} failed its first start ({f})")));
        let last = now.skipped.last() == Some(v);
        let why = failure.or_else(|| paused.clone().filter(|_| last)).unwrap_or_else(|| "it failed its first start".into());
        out.push((change(UpgradeEvent::RolledBack, v, None, Some(&why)), format!("auto-upgrade: {v} rolled back: {why}")));
    }
    // The release a halt is about: the one its reason names other than the
    // running one (a rollback's reason names where it went back to), else
    // the one last skipped, else the running one.
    let about = |reason: &str| named_release(reason, &now.running).or_else(|| now.skipped.last().cloned()).unwrap_or_else(|| now.running.clone());
    if let Some(why) = paused {
        out.push((change(UpgradeEvent::Paused, &about(&why), None, Some(&why)), format!("auto-upgrade paused: {why}")));
    }
    if let Some(why) = blocked {
        out.push((change(UpgradeEvent::Blocked, &about(&why), None, Some(&why)), format!("auto-upgrade blocked: {why}")));
    }
    out
}

/// The first release version a reason names (`2026.12.18`, `v2026.12.18`)
/// other than `not`.
fn named_release(reason: &str, not: &str) -> Option<String> {
    reason.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ':' | ';' | '`')).map(|w| w.trim_end_matches('.').trim_start_matches('v')).find(|w| is_release(w) && *w != not).map(str::to_string)
}

/// `reason` on one line, cut at a character to `MOST_REASON` bytes.
fn trimmed(reason: &str) -> String {
    let one: String = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = one.len().min(MOST_REASON);
    while !one.is_char_boundary(end) {
        end -= 1;
    }
    one[..end].to_string()
}

/// The answer to `changes { since }`: `HostAnswer::Changes`, oldest first.
pub(crate) fn answer(c: &Config, since: &str) -> HostAnswer {
    let dir = c.socket.parent().unwrap_or(Path::new("/"));
    HostAnswer::Changes(since_in(dir, since))
}

/// `dir`'s logged changes after `since`, oldest first, as many as an answer
/// record holds; `at`, the next `since`, the last of them (`since` itself
/// when there are none).
pub fn since_in(dir: &Path, since: &str) -> ChangesSince {
    after(Log::load(dir).changes, since)
}

/// `log`'s changes (oldest first) after `since`, as many as an answer
/// record holds, as `since_in` gives them: what a daemon's change log in
/// the store reads as (central state D21).
pub fn after(log: impl IntoIterator<Item = Change>, since: &str) -> ChangesSince {
    let from = since.parse::<jiff::Timestamp>().ok();
    let mut changes: Vec<Change> = Vec::new();
    let mut size = 0;
    for change in log {
        if from.is_some_and(|f| change.at.parse::<jiff::Timestamp>().is_ok_and(|t| t <= f)) {
            continue;
        }
        size += serde_json::to_vec(&change).map_or(0, |b| b.len() + 1);
        if size > MOST {
            break;
        }
        changes.push(change);
    }
    let at = changes.last().map_or_else(|| since.to_string(), |c| c.at.clone());
    ChangesSince { since: since.to_string(), at, changes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::status::{Message, TaskMetadata, TaskStatus};

    const PROJECT: &str = "github.com/acme/app";
    const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000000a1";

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-ld05-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `sessions` registered with the daemon in `dir`, and no others.
    fn registered(dir: &Path, sessions: &[&str]) {
        use crate::protocol::{Activity, PluginHarness, Registration};
        let mut r = Registry::default();
        for s in sessions {
            r.apply(&Activity::Register(Registration { session_id: s.to_string(), harness: PluginHarness::Claude, harness_pid: None, config_home: None, cwd: None, repository: None, transcript_path: None, attendance: None }));
        }
        r.save(dir).unwrap();
    }

    /// `change` made to `dir`'s lists at `now`.
    fn lists<T>(dir: &Path, now: jiff::Timestamp, change: impl FnOnce(&mut Store) -> Result<T, gruntas_client::lists::Refusal>) {
        Store::update(dir, now, change).unwrap().unwrap();
    }

    fn claim(title: &str, holder: &str) -> crate::daemon::lists::Claim {
        crate::daemon::lists::Claim { title: title.into(), holder: holder.into(), ..Default::default() }
    }

    fn plus(t: jiff::Timestamp, secs: i64) -> jiff::Timestamp {
        t + jiff::SignedDuration::from_secs(secs)
    }

    /// The list events logged, as (session, event, key, title, decision).
    fn events(dir: &Path, since: &str) -> Vec<(String, ListEvent, String, String, Option<String>)> {
        since_in(dir, since).changes.into_iter().filter_map(|c| c.list.map(|l| (c.session, l.event, l.key, l.title, l.decision))).collect()
    }

    /// R-CHG-1: a decision opened, a decision answered, a list finished and
    /// a list failed are each logged once, with the list's key and title,
    /// for a reader asking since a time before them; what the first look
    /// found is not, and a restarted watch logs none again.
    #[test]
    fn ld05_changes_report_list_and_decision_events() {
        use gruntas_client::lists::{Answerer, Choice, NewDecision};
        use gruntas_client::protocol::OriginKind;
        let dir = scratch("events");
        let d = dir.as_path();
        let t0 = at("2026-11-28T10:00:00Z");
        registered(d, &[HOLDER, "asker"]);
        lists(d, t0, |s| s.put(PROJECT, "old", claim("Old work", HOLDER), t0).map(|_| ()));
        lists(d, t0, |s| s.set_state(PROJECT, "old", ListState::Completed, t0).map(|_| ()));
        let mut w = Watch::default();
        w.observe(d, &[], t0);
        assert!(events(d, "2026-11-28T00:00:00Z").is_empty(), "the first look logs what is already there as nothing new");

        let t1 = plus(t0, 60);
        lists(d, t1, |s| s.put(PROJECT, "train", claim("Lists and decisions", HOLDER), t1).map(|_| ()));
        lists(d, t1, |s| s.put(PROJECT, "other", claim("Other work", HOLDER), t1).map(|_| ()));
        let ask = NewDecision { key: "store".into(), question: "Which store?".into(), options: vec!["json".into(), "sqlite".into()], ..NewDecision::default() };
        lists(d, t1, |s| s.ask(PROJECT, "train", ask, "asker", t1, || "dec-1".into()).map(|_| ()));
        w.observe(d, &[], t1);
        let t2 = plus(t1, 1);
        let by = Answerer { role: None, user: "usr_1".into(), device: "dev".into(), kind: OriginKind::Person, session: None, via: None };
        lists(d, t2, |s| s.answer("dec-1", &Choice::Option("a".into()), by, t2).map(|_| ()));
        w.observe(d, &[], t2);
        let t3 = plus(t2, 1);
        lists(d, t3, |s| s.set_state(PROJECT, "train", ListState::Completed, t3).map(|_| ()));
        lists(d, t3, |s| s.set_state(PROJECT, "other", ListState::Failed, t3).map(|_| ()));
        w.observe(d, &[], t3);
        // From one finished state to another is no news.
        lists(d, plus(t3, 1), |s| s.set_state(PROJECT, "train", ListState::Canceled, plus(t3, 1)).map(|_| ()));
        w.observe(d, &[], plus(t3, 1));
        Watch::default().observe(d, &[], plus(t3, 2));

        let s = |x: &str| x.to_string();
        let want = vec![
            (s("asker"), ListEvent::DecisionOpened, s("train"), s("Lists and decisions"), Some(s("dec-1"))),
            (s(HOLDER), ListEvent::DecisionAnswered, s("train"), s("Lists and decisions"), Some(s("dec-1"))),
            (s(HOLDER), ListEvent::ListFinished, s("train"), s("Lists and decisions"), None),
            (s(HOLDER), ListEvent::ListFailed, s("other"), s("Other work"), None),
        ];
        assert_eq!(events(d, "2026-11-28T00:00:00Z"), want);
        // Each carries its project, and none a session's state or summary.
        let all = since_in(d, "2026-11-28T00:00:00Z");
        assert!(all.changes.iter().all(|c| c.list.as_ref().is_some_and(|l| l.project == PROJECT) && c.state.is_none() && c.summary.is_none()));
        // Asked since the answer, only what came after it.
        assert_eq!(events(d, &all.changes[1].at), want[2..]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC06: what happens on a list no store read now holds, whose session
    /// left before a look saw it here, is this machine's to say while its
    /// board has that session, and waits while it doesn't.
    #[test]
    fn oc06_a_list_no_store_holds_is_the_machines_whose_board_has_its_session() {
        use gruntas_client::lists::NewDecision;
        let dir = scratch("unheld");
        let d = dir.as_path();
        let t0 = at("2026-11-28T10:00:00Z");
        registered(d, &[]);
        let mut w = Watch::asking(|lists| vec![Standing::Unheld; lists.len()]);
        w.observe(d, &[], t0);
        lists(d, t0, |s| s.put(PROJECT, "train", claim("Train", HOLDER), t0).map(|_| ()));
        let ask = NewDecision { key: "store".into(), question: "Which store?".into(), options: vec!["json".into(), "sqlite".into()], ..NewDecision::default() };
        lists(d, t0, |s| s.ask(PROJECT, "train", ask, HOLDER, t0, || "dec-1".into()).map(|_| ()));
        for i in 1..10 {
            w.observe(d, &[], plus(t0, i * 60));
        }
        assert!(events(d, "2026-11-28T00:00:00Z").is_empty(), "a copy, as far as it knows");
        w.observe(d, &[task(HOLDER, TaskState::Working, "")], plus(t0, 600));
        let said: Vec<_> = events(d, "2026-11-28T00:00:00Z").into_iter().map(|e| e.1).collect();
        assert_eq!(said, [ListEvent::DecisionOpened, ListEvent::HolderGone]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D13: an unfinished list's holder deregistered is logged gone once,
    /// 2 minutes on, when no session claimed the list in between; the 2
    /// minutes start again for a new holder; never for a list finished
    /// before or during them; and once more for a list reopened with its
    /// holder still gone.
    #[test]
    fn ld05_a_gone_holder_is_reported_after_two_minutes_unclaimed() {
        let dir = scratch("gone");
        let d = dir.as_path();
        let t0 = at("2026-11-28T10:00:00Z");
        registered(d, &["h1", "h2", "h3", "h5"]);
        for (key, title, holder) in [("left", "Left behind", "h1"), ("taken", "Taken over", "h2"), ("done", "Done work", "h3"), ("ending", "Ending", "h5")] {
            lists(d, t0, |s| s.put(PROJECT, key, claim(title, holder), t0).map(|_| ()));
        }
        lists(d, t0, |s| s.set_state(PROJECT, "done", ListState::Completed, t0).map(|_| ()));
        let mut w = Watch::default();
        w.observe(d, &[], t0);

        // Every holder's session ends.
        let t1 = plus(t0, 10);
        registered(d, &[]);
        w.observe(d, &[], t1);
        // Within the 2 minutes, another session claims one (and is gone
        // by the next look), and another list is finished.
        let t2 = plus(t1, 60);
        lists(d, t2, |s| s.put(PROJECT, "taken", claim("Taken over", "h4"), t2).map(|_| ()));
        lists(d, t2, |s| s.set_state(PROJECT, "ending", ListState::Completed, t2).map(|_| ()));
        w.observe(d, &[], t2);
        let gone = |since: &str| events(d, since).into_iter().filter(|e| e.1 == ListEvent::HolderGone).map(|e| (e.0, e.2)).collect::<Vec<_>>();
        w.observe(d, &[], plus(t1, 119));
        assert!(gone("2026-11-28T00:00:00Z").is_empty(), "not gone 2 minutes yet");
        w.observe(d, &[], plus(t1, 120));
        let s = |x: &str| x.to_string();
        assert_eq!(gone("2026-11-28T00:00:00Z"), [(s("h1"), s("left"))]);
        // The new holder has its own 2 minutes.
        w.observe(d, &[], plus(t2, 119));
        assert_eq!(gone("2026-11-28T00:00:00Z").len(), 1);
        w.observe(d, &[], plus(t2, 120));
        // A restarted watch, later, logs neither a second time.
        Watch::default().observe(d, &[], plus(t1, 600));
        assert_eq!(gone("2026-11-28T00:00:00Z"), [(s("h1"), s("left")), (s("h4"), s("taken"))]);
        // Reopened with its holder still gone, it is gone anew.
        let t4 = plus(t1, 700);
        lists(d, t4, |s| s.set_state(PROJECT, "done", ListState::Working, t4).map(|_| ()));
        w.observe(d, &[], t4);
        w.observe(d, &[], plus(t4, 120));
        assert_eq!(gone(&plus(t1, 600).to_string()), [(s("h3"), s("done"))]);
        // A registry that doesn't read judges no holder; read again, the
        // time a holder has been gone still counts.
        let t5 = plus(t4, 200);
        let mark = since_in(d, "2026-11-28T00:00:00Z").at;
        lists(d, t5, |s| s.put(PROJECT, "stuck", claim("Stuck", "h6"), t5).map(|_| ()));
        w.observe(d, &[], t5);
        std::fs::write(d.join(crate::daemon::registry::FILE), b"{not json").unwrap();
        w.observe(d, &[], plus(t5, 300));
        assert!(gone(&mark).is_empty(), "an unread registry is no holder gone");
        registered(d, &[]);
        w.observe(d, &[], plus(t5, 301));
        assert_eq!(gone(&mark), [(s("h6"), s("stuck"))]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn task(id: &str, state: TaskState, summary: &str) -> Task {
        let message = (!summary.is_empty()).then(|| Message::text("m", summary));
        Task { id: id.into(), status: TaskStatus { state, message, timestamp: String::new() }, history: Vec::new(), metadata: TaskMetadata::default() }
    }

    fn at(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }

    /// D4: transitions and reports are logged, a day's worth; asked since a
    /// time, the ones after it come back, oldest first; a restarted watch
    /// logs nothing it saw before.
    #[test]
    fn ga03_changes_since_a_time_are_its_transitions_and_reports() {
        let dir = std::env::temp_dir().join(format!("gruntas-ga03-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.as_path();
        let mut w = Watch::default();
        w.observe(d, &[task("a", TaskState::Working, "")], at("2026-11-23T09:00:00Z"));
        w.observe(d, &[task("a", TaskState::Working, "")], at("2026-11-24T09:00:00Z"));
        w.observe(d, &[task("a", TaskState::InputRequired, ""), task("b", TaskState::Working, "")], at("2026-11-24T10:00:00Z"));
        w.observe(d, &[task("a", TaskState::Completed, "built it"), task("b", TaskState::Working, "")], at("2026-11-24T10:05:00Z"));
        Watch::default().observe(d, &[task("a", TaskState::Completed, "built it"), task("b", TaskState::Working, "")], at("2026-11-24T10:06:00Z"));
        let all = since_in(d, "2026-11-24T00:00:00Z");
        let said: Vec<(&str, Option<TaskState>, Option<&str>)> = all.changes.iter().map(|c| (c.session.as_str(), c.state, c.summary.as_deref())).collect();
        assert_eq!(said, [("a", Some(TaskState::InputRequired), None), ("b", Some(TaskState::Working), None), ("a", Some(TaskState::Completed), Some("built it"))]);
        // Logged at one look, each later than the one before; the next since
        // is the last.
        assert_eq!(all.changes[..2].iter().map(|c| c.at.as_str()).collect::<Vec<_>>(), ["2026-11-24T10:00:00.000000001Z", "2026-11-24T10:00:00.000000002Z"]);
        assert_eq!(all.at, all.changes[2].at);
        // The first sight, more than a day before the last change, was cut.
        assert_eq!(Log::load(d).changes.len(), 3);
        assert_eq!(since_in(d, "2026-11-24T10:00:00.000000002Z").changes.len(), 1);
        assert_eq!(since_in(d, &all.at).at, all.at);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PJ05 (projects R-PRJ-16): a session's change carries the key its
    /// Task files it under, so its project is told after it leaves the board.
    #[test]
    fn pj05_a_sessions_change_carries_its_project() {
        let dir = std::env::temp_dir().join(format!("gruntas-pj05-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut filed = task("a", TaskState::Working, "");
        filed.metadata.gruntas.project = Some(gruntas_client::status::Field::harness("github.com/acme/app".to_string()));
        let mut w = Watch::default();
        w.observe(&dir, &[filed, task("b", TaskState::Working, "")], at("2026-11-24T10:00:00Z"));
        let projects: Vec<Option<String>> = since_in(&dir, "2026-11-24T00:00:00Z").changes.into_iter().map(|c| c.project).collect();
        assert_eq!(projects, [Some("github.com/acme/app".to_string()), None]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-AUP-18: the machine's auto-upgrade events, derived from the
    /// binary-state record and the running version as list events are from
    /// lists.json, each with its words; the first look logs none, and a
    /// restarted daemon's log remembers what it last saw.
    #[test]
    fn r_aup_18_staging_restart_rollback_pause_and_block_are_derived() {
        use gruntas_api::autoupgrade::state::{Binaries, Halt};
        let dir = std::env::temp_dir().join(format!("gruntas-aup18-changes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seen = |running: &str, staged: Option<&str>, skipped: &[&str], halt: Option<(HaltKind, &str)>| {
            let record = BinaryState {
                staged: staged.map(|v| Binaries { version: v.into(), ..Binaries::default() }),
                skipped: skipped.iter().map(|v| v.to_string()).collect(),
                halt: halt.map(|(kind, reason)| Halt { kind, reason: reason.into(), ..Halt::default() }),
                ..BinaryState::default()
            };
            UpgradeSeen::of(running, &record)
        };
        let mut w = Watch::default();
        let look = |w: &mut Watch, s: UpgradeSeen, t: &str| w.observe_with(&dir, &[], Some(&s), at(t));
        look(&mut w, seen("2026.12.15", Some("2026.12.16"), &[], None), "2026-12-16T10:00:00Z");
        assert!(since_in(&dir, "2026-12-16T00:00:00Z").changes.is_empty(), "the first look logs none");
        look(&mut w, seen("2026.12.15", Some("2026.12.17"), &[], None), "2026-12-16T11:00:00Z");
        // A daemon restarted onto 2026.12.17 reads the log the last one left.
        let mut w = Watch::default();
        look(&mut w, seen("2026.12.17", None, &[], None), "2026-12-16T12:00:00Z");
        look(&mut w, seen("2026.12.17", None, &["2026.12.18"], None), "2026-12-16T13:00:00Z");
        // Within a day: the log keeps 24 hours.
        let reason = "2026.12.19 failed its first start (it exited at once), the second new version in a row to fail: rolled back to 2026.12.17";
        let mut second = seen("2026.12.17", None, &["2026.12.18", "2026.12.19"], Some((HaltKind::Paused, reason)));
        second.failure = Some(("2026.12.19".into(), "it exited at once".into()));
        look(&mut w, second, "2026-12-16T14:00:00Z");
        look(&mut w, seen("2026.12.17", None, &[], Some((HaltKind::Blocked, "checksums.txt on release v2026.12.20 is not signed by gruntas's release workflow"))), "2026-12-16T15:00:00Z");
        look(&mut w, seen("2026.12.17", None, &[], Some((HaltKind::Blocked, "the same block, said again"))), "2026-12-16T16:00:00Z");
        let all = since_in(&dir, "2026-12-16T00:00:00Z").changes;
        assert!(all.iter().all(|c| c.session == MACHINE_SESSION && c.state.is_none() && c.list.is_none()));
        let events: Vec<(UpgradeEvent, &str, Option<&str>)> = all.iter().map(|c| c.upgrade.as_ref().map(|u| (u.event, u.version.as_str(), u.from.as_deref())).unwrap()).collect();
        assert_eq!(
            events,
            [
                (UpgradeEvent::Staged, "2026.12.17", None),
                (UpgradeEvent::Restarted, "2026.12.17", Some("2026.12.15")),
                (UpgradeEvent::RolledBack, "2026.12.18", None),
                (UpgradeEvent::RolledBack, "2026.12.19", None),
                (UpgradeEvent::Paused, "2026.12.19", None),
                (UpgradeEvent::Blocked, "2026.12.20", None),
            ]
        );
        let said: Vec<&str> = all.iter().filter_map(|c| c.summary.as_deref()).collect();
        assert_eq!(said[..3], ["auto-upgrade: 2026.12.17 staged", "auto-upgrade: restarted onto 2026.12.17, from 2026.12.15", "auto-upgrade: 2026.12.18 rolled back: it failed its first start"]);
        assert_eq!(said[3], "auto-upgrade: 2026.12.19 rolled back: 2026.12.19 failed its first start (it exited at once)", "the failure, where the record keeps it");
        assert_eq!(all[4].upgrade.as_ref().unwrap().reason.as_deref(), Some(reason));
        assert!(said[5].starts_with("auto-upgrade blocked: checksums.txt on release v2026.12.20"));
        assert_eq!(named_release("rolled back to 2026.12.17: 2026.12.19 failed", "2026.12.17").as_deref(), Some("2026.12.19"), "never the version it runs");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
