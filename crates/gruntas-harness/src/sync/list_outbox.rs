//! The outbox of list changes (central state D17, D22; R-CST-16):
//! `lists.json` is the daemon's cache of the store's lists, and a change
//! that did not reach the store — the registry unreachable, or the store
//! not connected — is kept here, beside it, in `OUTBOX` (0600), so it
//! outlives a restart. Each entry is one (project, key): the list as this
//! machine last changed it, and the copy that change started from.
//!
//! **Replay** (`flush`): before every change through the store, and from
//! the daemon's own thread (`keep_flushing`), each entry goes through the
//! same compare-and-swap rounds as any change (`shared_lists::rounds`),
//! merged into the store's copy (`merged`): tasks and decisions by id, a
//! side's change to one the other left as it was winning, and where both
//! changed it the copy changed later by its signed time. A list the store
//! does not hold is written as kept; one created here while another
//! machine created it there joins it (D4), its holder and title staying.
//! A list whose holder changed since this machine's copy — claimed
//! elsewhere — is not this session's any more: the change is dropped, and
//! the session told at its next list call (`told`).
//!
//! **Upload** (D22): on the first start with the store, every list in
//! `lists.json` is queued here once (`upload`) and sent as the rest of the
//! outbox is, never dropped for its holder: one (project, key) on
//! several machines becomes one list, tasks merged by id, every decision
//! kept, the most recently updated copy's holder and title winning.
//! `UPLOADED` marks it done.

use super::shared_lists::{self, Round, Shared};
use crate::daemon::lists::Store;
use gruntas_client::lists::{Decision, DecisionState, ListTask, Refusal};
use gruntas_client::permission;
use gruntas_client::store::fold::ListRecord;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// The outbox, beside `lists.json`.
pub const OUTBOX: &str = "lists-outbox.json";
/// Held while the outbox is read and written.
const LOCK: &str = "lists-outbox.lock";
/// Present once this machine's `lists.json` went to the store (D22).
pub const UPLOADED: &str = "lists-uploaded";
/// The most notices kept for sessions not yet told.
const TOLD_KEPT: usize = 64;
/// How often the daemon's thread looks for something to send.
pub const EVERY: Duration = Duration::from_secs(30);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outbox {
    #[serde(default)]
    queued: Vec<Queued>,
    #[serde(default)]
    told: Vec<Told>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Queued {
    project: String,
    key: String,
    /// The copy the first unsent change started from: none for a list
    /// made here.
    #[serde(default)]
    before: Option<ListRecord>,
    /// The list as this machine last changed it.
    record: ListRecord,
    /// Queued by the one-time upload (D22): merged as a copy of its own,
    /// never dropped for its holder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    upload: bool,
    /// The sends the store refused so far (`MOST_TRIES`).
    #[serde(default, skip_serializing_if = "is_zero")]
    tries: u32,
    /// Moved on at each change kept again, even one that left the list as
    /// it was (a replay whose write failed), so a send settles only the
    /// entry it sent.
    #[serde(default, skip_serializing_if = "is_zero")]
    kept: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The sends of one change the store may refuse — every race lost, a
/// record it holds refused — before the change is dropped, its session
/// told.
const MOST_TRIES: u32 = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    session: String,
    key: String,
    why: String,
}

/// `f` on the outbox kept in `dir`, under its lock; saved when `f` says so.
fn with<T>(dir: &Path, f: impl FnOnce(&mut Outbox) -> (T, bool)) -> std::io::Result<T> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join(LOCK))?;
    lock.lock()?;
    let mut o: Outbox = match std::fs::read(dir.join(OUTBOX)) {
        Ok(bytes) => serde_json::from_slice(&bytes).or_else(|e| {
            // Set aside, as an unreadable lists.json is: it never blocks a
            // list change.
            let aside = format!("{OUTBOX}.{}.{}.unreadable", jiff::Timestamp::now().as_second(), std::process::id());
            std::fs::rename(dir.join(OUTBOX), dir.join(&aside))?;
            // Its changes are still in lists.json: uploaded again, merged
            // by id, they are not lost.
            let _ = std::fs::remove_file(dir.join(UPLOADED));
            eprintln!("gruntas: {OUTBOX} does not read ({e}); it is kept as {aside} and the outbox starts over");
            Ok::<_, std::io::Error>(Outbox::default())
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outbox::default(),
        Err(e) => return Err(e),
    };
    let (t, save) = f(&mut o);
    if save {
        let json = serde_json::to_vec(&o).map_err(std::io::Error::other)?;
        crate::daemon::registry::write_private_synced(dir, OUTBOX, &json)?;
    }
    Ok(t)
}

/// `record`, the list `key` of `project` as a change left it, kept to send
/// later; `before`, the copy the change started from, counts only for the
/// first unsent change.
pub(crate) fn queue(
    dir: &Path,
    project: &str,
    key: &str,
    before: Option<&ListRecord>,
    record: &ListRecord,
) -> std::io::Result<()> {
    // A local project's lists never leave this machine (projects D6).
    if !gruntas_client::project::syncs(project) {
        return Ok(());
    }
    with(dir, |o| {
        match o
            .queued
            .iter_mut()
            .find(|q| q.project == project && q.key == key)
        {
            Some(q) => {
                (q.record, q.tries) = (record.clone(), 0);
                q.kept = q.kept.wrapping_add(1);
            }
            None => o.queued.push(Queued {
                project: project.into(),
                key: key.into(),
                before: before.cloned(),
                record: record.clone(),
                upload: false,
                tries: 0,
                kept: 0,
            }),
        }
        ((), true)
    })
}

/// What the store wants of this machine now: an unsent change, or
/// `lists.json` not uploaded yet.
pub fn pending(dir: &Path) -> bool {
    let queued = with(dir, |o| (!o.queued.is_empty(), false)).unwrap_or(false);
    queued
        || (!dir.join(UPLOADED).exists()
            && Store::read(dir, jiff::Timestamp::now()).is_ok_and(|s| {
                s.lists()
                    .iter()
                    .any(|l| !l.key.starts_with(permission::LIST_PREFIX))
            }))
}

/// What the session `session` is to be told at its list call: the
/// changes it made while the registry was not reached that were dropped,
/// each said once.
pub fn told(dir: &Path, session: &str) -> Vec<String> {
    with(dir, |o| {
        let (mine, rest): (Vec<Told>, Vec<Told>) = std::mem::take(&mut o.told).into_iter().partition(|t| t.session == session);
        o.told = rest;
        let said = !mine.is_empty();
        (mine.into_iter().map(|t| format!("Your changes to list {:?} made while this machine could not reach the registry were dropped: {}.", t.key, t.why)).collect(), said)
    })
    .unwrap_or_default()
}

/// The order a decision's states come in: a later one has gone further.
fn rank(s: DecisionState) -> u8 {
    match s {
        DecisionState::Open => 0,
        DecisionState::Answered => 1,
        DecisionState::Applied | DecisionState::Withdrawn => 2,
    }
}

fn at(s: &str) -> Option<jiff::Timestamp> {
    s.parse().ok()
}

/// One item kept on both sides: the side's that changed it when only one
/// did (against `base`), else `later`'s.
fn pick<'a, T: PartialEq>(theirs: &'a T, ours: &'a T, base: Option<&T>, later: bool) -> &'a T {
    if theirs == ours || base == Some(ours) {
        theirs
    } else if base == Some(theirs) || later {
        ours
    } else {
        theirs
    }
}

/// `ours` merged into `theirs`, the store's copy (D17, D22): tasks and
/// decisions by id, kept from both; one both hold the side's that changed
/// it since `base` when only one did, else the copy changed later by its
/// signed time (a decision the further along first). The list's own
/// fields — holder, title, state — are the later copy's, or, when
/// `joins` (a create here meeting one made there, D4), the store's.
pub fn merged(
    theirs: &ListRecord,
    ours: &ListRecord,
    base: Option<&ListRecord>,
    joins: bool,
) -> ListRecord {
    let later = at(&ours.list.updated_at) > at(&theirs.list.updated_at);
    let lead = if later && !joins { ours } else { theirs };
    let base_task = |id: &str| base.and_then(|b| b.list.tasks.iter().find(|t| t.id == id));
    let mut tasks: Vec<ListTask> = theirs
        .list
        .tasks
        .iter()
        .map(|t| match ours.list.tasks.iter().find(|o| o.id == t.id) {
            Some(o) => pick(t, o, base_task(&t.id), later).clone(),
            None => t.clone(),
        })
        .collect();
    tasks.extend(
        ours.list
            .tasks
            .iter()
            .filter(|o| !theirs.list.tasks.iter().any(|t| t.id == o.id))
            .cloned(),
    );
    let base_decision = |id: &str| base.and_then(|b| b.decisions.iter().find(|d| d.id == id));
    let mut decisions: Vec<Decision> = theirs
        .decisions
        .iter()
        .map(|t| match ours.decisions.iter().find(|o| o.id == t.id) {
            Some(o)
                if t != o
                    && base_decision(&t.id) != Some(t)
                    && base_decision(&t.id) != Some(o)
                    && rank(o.state) != rank(t.state) =>
            {
                if rank(o.state) > rank(t.state) {
                    o.clone()
                } else {
                    t.clone()
                }
            }
            Some(o) => pick(t, o, base_decision(&t.id), later).clone(),
            None => t.clone(),
        })
        .collect();
    decisions.extend(
        ours.decisions
            .iter()
            .filter(|o| !theirs.decisions.iter().any(|t| t.id == o.id))
            .cloned(),
    );
    let updated_at = if later {
        ours.list.updated_at.clone()
    } else {
        theirs.list.updated_at.clone()
    };
    let list = gruntas_client::lists::List {
        tasks,
        updated_at,
        ..lead.list.clone()
    };
    ListRecord {
        list,
        decisions,
        rulings: theirs.rulings.clone(),
    }
}

/// What one entry's replay came to.
enum Replay {
    Sent,
    /// The list is held by another session than this machine's copy said.
    Dropped {
        holder: String,
    },
}

/// `q` put into `s`, the store's copies adopted there, as a change.
fn replay(s: &mut Store, round: &Round<'_>, q: &Queued, now: jiff::Timestamp) -> Replay {
    let ours = &q.record;
    let Some(theirs) = round.stored(&q.key) else {
        s.adopt([ours], now);
        round.send(&q.key);
        return Replay::Sent;
    };
    if q.upload {
        s.adopt([&merged(theirs, ours, None, false)], now);
        return Replay::Sent;
    }
    let base = q.before.as_ref();
    let (holder, was) = (
        &theirs.list.holder.session,
        base.map(|b| &b.list.holder.session),
    );
    let merged = if *holder == ours.list.holder.session || was == Some(holder) {
        merged(theirs, ours, base, false)
    } else if base.is_none() {
        merged(theirs, ours, None, true)
    } else {
        return Replay::Dropped {
            holder: holder.clone(),
        };
    };
    s.adopt([&merged], now);
    Replay::Sent
}

/// Every change this machine kept while the store was not reached, sent
/// (after the one-time `upload` queued its lists), each through the
/// store's rounds. Only a refusal that will stand — a list over the
/// store's cap — or a list claimed elsewhere drops one, the session told;
/// one that lost every race stays for the next time. Whether the store
/// was reached for all of them: false at the first it was not read for,
/// the rest left for later. Each project's through its own store: a
/// shared project's (`project_share::scope_for`), else the person's,
/// `personal`. Blocking.
pub fn flush(dir: &Path, now: jiff::Timestamp, personal: &Shared) -> bool {
    if upload(dir, now).is_err() {
        return false;
    }
    let Ok(queued) = with(dir, |o| (o.queued.clone(), false)) else {
        return false;
    };
    let mut projects: Vec<&str> = queued.iter().map(|q| q.project.as_str()).collect();
    projects.sort_unstable();
    projects.dedup();
    for project in projects {
        let mine: Vec<&Queued> = queued.iter().filter(|q| q.project == project).collect();
        let scoped = super::project_share::scope_for(project);
        let sh = scoped.as_ref().map_or(personal, |s| &*s.lists);
        // One round for the project's changes; when the store refuses it,
        // one each, so one list over the cap holds back no other.
        let together = shared_lists::rounds(dir, now, sh, project, &mut |s, round| {
            Ok(mine
                .iter()
                .map(|q| replay(s, round, q, now))
                .collect::<Vec<_>>())
        });
        match together {
            Ok(None) | Err(_) => return false,
            Ok(Some(Ok(done))) => mine
                .iter()
                .zip(done)
                .for_each(|(q, r)| settle(dir, q, Ok(r))),
            Ok(Some(Err(_))) => {
                for q in mine {
                    let mut one = |s: &mut Store, round: &shared_lists::Round<'_>| {
                        Ok(replay(s, round, q, now))
                    };
                    let done = match shared_lists::rounds(dir, now, sh, project, &mut one) {
                        // A list of a name another reader of the shared
                        // project holds is kept in the person's own store.
                        Ok(Some(Err(Refusal::Invalid(why))))
                            if scoped.is_some() && why == shared_lists::FOREIGN =>
                        {
                            shared_lists::rounds(dir, now, personal, project, &mut one)
                        }
                        other => other,
                    };
                    match done {
                        Ok(None) | Err(_) => return false,
                        Ok(Some(done)) => settle(dir, q, done),
                    }
                }
            }
        }
    }
    true
}

/// The outbox entry `q` as its send came to: gone once sent or dropped
/// (its session told), kept with one more try on a refusal that may pass.
fn settle(dir: &Path, q: &Queued, done: Result<Replay, Refusal>) {
    let why = match done {
        Ok(Replay::Sent) => None,
        Ok(Replay::Dropped { holder }) => Some(format!("the list is now held by session {holder}")),
        Err(r @ Refusal::Cap { .. }) => Some(format!("the store refused them ({r})")),
        Err(r) if q.tries + 1 >= MOST_TRIES => {
            Some(format!("the store refused them {MOST_TRIES} times ({r})"))
        }
        Err(r) => {
            eprintln!(
                "gruntas: the changes to list {:?} made while the registry was not reached are kept to send again: {r}",
                q.key
            );
            let _ = with(dir, |o| match o.queued.iter_mut().find(|e| *e == q) {
                Some(e) => {
                    e.tries += 1;
                    ((), true)
                }
                None => ((), false),
            });
            return;
        }
    };
    let _ = with(dir, |o| {
        // Only the entry as it was sent: a change kept since stays.
        let Some(i) = o.queued.iter().position(|e| e == q) else {
            return ((), false);
        };
        o.queued.remove(i);
        if let Some(why) = why {
            eprintln!(
                "gruntas: the changes to list {:?} made while the registry was not reached were dropped: {why}",
                q.key
            );
            o.told.push(Told {
                session: q.record.list.holder.session.clone(),
                key: q.key.clone(),
                why,
            });
            let over = o.told.len().saturating_sub(TOLD_KEPT);
            o.told.drain(..over);
        }
        ((), true)
    });
}

/// This machine's `lists.json` queued for the store once (D22), each list
/// to merge into the store's copy as `merged` does with no base (the later
/// copy's holder and title) when `flush` sends it: in the outbox, so a
/// list the store's copy is put over here before it is sent is not lost.
pub fn upload(dir: &Path, now: jiff::Timestamp) -> std::io::Result<()> {
    let marker = dir.join(UPLOADED);
    if marker.exists() {
        return Ok(());
    }
    // Read and queued under the lists' lock, so no round puts the store's
    // copies over them in between.
    Store::update(dir, now, |s| {
        let mut projects: Vec<String> = s
            .lists()
            .iter()
            .map(|l| l.project.clone())
            .filter(|p| gruntas_client::project::syncs(p))
            .collect();
        projects.sort_unstable();
        projects.dedup();
        let mut queued = Vec::new();
        for project in projects {
            queued.extend(
                s.records(&project)
                    .into_values()
                    .map(|r| (project.clone(), r)),
            );
        }
        with(dir, |o| {
            for (project, record) in queued {
                let key = &record.list.key;
                match o
                    .queued
                    .iter_mut()
                    .find(|q| q.project == project && q.key == *key)
                {
                    Some(q) => q.upload = true,
                    None => o.queued.push(Queued {
                        project,
                        key: key.clone(),
                        before: None,
                        record,
                        upload: true,
                        tries: 0,
                        kept: 0,
                    }),
                }
            }
            ((), true)
        })
        .map_err(|e| Refusal::Invalid(e.to_string()))
    })?
    .map_err(|r| std::io::Error::other(r.to_string()))?;
    crate::daemon::registry::write_private_synced(dir, UPLOADED, b"")
}

/// The daemon's thread: every `EVERY`, while the store wants something of
/// this machine (`pending`), connects and sends it (`flush`), so a change
/// kept while the registry was down goes when it is back, with no other
/// change to carry it. While the store does not connect, it waits longer
/// each time, up to `LONGEST`.
pub fn keep_flushing(dir: std::path::PathBuf) {
    const LONGEST: Duration = Duration::from_secs(5 * 60);
    std::thread::Builder::new()
        .name("gruntas-list-outbox".into())
        .spawn(move || {
            let mut wait = EVERY;
            loop {
                if pending(&dir) {
                    match shared_lists::installed() {
                        Some(sh) => {
                            flush(&dir, jiff::Timestamp::now(), &sh);
                            wait = EVERY;
                        }
                        None => wait = (wait * 2).min(LONGEST),
                    }
                }
                std::thread::sleep(wait);
            }
        })
        .map(|_| ())
        .unwrap_or_else(|e| eprintln!("gruntas: the list outbox's thread did not start: {e}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::lists::{Holder, List, ListState, ListTaskState};

    fn record(holder: &str, title: &str, at: &str, tasks: &[(&str, ListTaskState)]) -> ListRecord {
        let tasks = tasks
            .iter()
            .map(|(id, state)| ListTask {
                id: (*id).into(),
                title: (*id).into(),
                reference: None,
                depends_on: vec![],
                state: *state,
                estimate_minutes: None,
                started_at: None,
                finished_at: None,
                pr: None,
                note: None,
                evidence: vec![],
                decision: None,
            })
            .collect();
        let holder = Holder {
            session: holder.into(),
            started_by: None,
            since: at.into(),
            health: None,
            last_activity: None,
        };
        ListRecord {
            list: List {
                project: "p".into(),
                key: "k".into(),
                title: title.into(),
                reference: None,
                state: ListState::Working,
                holder,
                pr: None,
                tasks,
                created_at: at.into(),
                updated_at: at.into(),
                finished_at: None,
            },
            decisions: vec![],
            rulings: vec![],
        }
    }

    fn states(r: &ListRecord) -> Vec<(String, ListTaskState)> {
        r.list
            .tasks
            .iter()
            .map(|t| (t.id.clone(), t.state))
            .collect()
    }

    const T1: &str = "2026-12-04T10:00:00Z";
    const T2: &str = "2026-12-04T10:05:00Z";
    const T3: &str = "2026-12-04T10:10:00Z";
    use ListTaskState::{Done, Pending, Working};

    #[test]
    fn a_task_one_side_changed_since_the_base_is_that_sides_and_one_both_changed_the_later_copys() {
        let base = record(
            "s",
            "t",
            T1,
            &[("a", Pending), ("b", Pending), ("c", Pending)],
        );
        // Offline here (earlier): a done, c working. There (later): b done, c done.
        let ours = record(
            "s",
            "ours",
            T2,
            &[("a", Done), ("b", Pending), ("c", Working), ("d", Pending)],
        );
        let theirs = record(
            "s",
            "theirs",
            T3,
            &[("a", Pending), ("b", Done), ("c", Done)],
        );
        let m = merged(&theirs, &ours, Some(&base), false);
        assert_eq!(
            states(&m),
            [
                ("a".into(), Done),
                ("b".into(), Done),
                ("c".into(), Done),
                ("d".into(), Pending)
            ]
        );
        assert_eq!(
            (m.list.title.as_str(), m.list.updated_at.as_str()),
            ("theirs", T3)
        );
        // Ours changed later: c is ours, and so are the list's fields.
        let ours = record("s2", "ours", "2026-12-04T10:20:00Z", &[("c", Working)]);
        let m = merged(&theirs, &ours, Some(&base), false);
        assert_eq!(states(&m)[2], ("c".into(), Working));
        assert_eq!(
            (m.list.title.as_str(), m.list.holder.session.as_str()),
            ("ours", "s2")
        );
    }

    #[test]
    fn without_a_base_the_later_copy_wins_each_task_and_a_join_keeps_the_stores_holder_and_title() {
        let theirs = record(
            "there",
            "theirs",
            T1,
            &[("a", Pending), ("shared", Pending)],
        );
        let ours = record("here", "ours", T2, &[("b", Pending), ("shared", Done)]);
        let m = merged(&theirs, &ours, None, false);
        assert_eq!(
            states(&m),
            [
                ("a".into(), Pending),
                ("shared".into(), Done),
                ("b".into(), Pending)
            ]
        );
        assert_eq!(
            (m.list.holder.session.as_str(), m.list.title.as_str()),
            ("here", "ours")
        );
        let j = merged(&theirs, &ours, None, true);
        assert_eq!(
            (j.list.holder.session.as_str(), j.list.title.as_str()),
            ("there", "theirs")
        );
        assert_eq!(states(&j), states(&m), "the tasks merge the same");
    }

    #[test]
    fn every_decision_is_kept_and_one_both_moved_is_the_one_further_along() {
        let d = |id: &str, state| -> Decision {
            serde_json::from_value(serde_json::json!({ "id": id, "key": id, "project": "p", "list": "k", "question": "q", "options": [{"id": "a", "label": "a"}], "openedBy": "s", "openedAt": T1, "state": state })).unwrap()
        };
        let mut base = record("s", "t", T1, &[]);
        base.decisions = vec![d("x", "open")];
        let mut theirs = base.clone();
        theirs.list.updated_at = T3.into();
        theirs.decisions = vec![d("x", "withdrawn"), d("y", "open")];
        let mut ours = base.clone();
        ours.list.updated_at = T2.into();
        ours.decisions = vec![d("x", "answered"), d("z", "open")];
        let m = merged(&theirs, &ours, Some(&base), false);
        let got: Vec<(String, DecisionState)> = m
            .decisions
            .iter()
            .map(|d| (d.id.clone(), d.state))
            .collect();
        assert_eq!(
            got,
            [
                ("x".into(), DecisionState::Withdrawn),
                ("y".into(), DecisionState::Open),
                ("z".into(), DecisionState::Open)
            ]
        );
    }

    #[test]
    fn an_outbox_that_does_not_read_is_set_aside_and_blocks_nothing() {
        let dir = std::env::temp_dir().join(format!(
            "gruntas-outbox-{}-{}",
            std::process::id(),
            gruntas_store::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(OUTBOX), b"{ not json").unwrap();
        assert!(!pending(&dir));
        assert!(!dir.join(OUTBOX).exists());
        let aside = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".unreadable"))
            .count();
        assert_eq!(aside, 1);
        queue(&dir, "p", "k", None, &record("s", "t", T1, &[])).unwrap();
        assert!(pending(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
