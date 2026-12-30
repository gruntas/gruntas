//! The backlog (FL19): delegated tasks that outlive the agent that queued
//! them, kept in the person's central store as `backlog` records
//! (`gruntas_client::store::backlog`), so any of the person's machines reads
//! them. An `idle` task waits there until a machine with spare tokens
//! releases it (FL20); a `now` one is run at once by a process of its own on
//! the queuing machine (`gruntas backlog run`), which outlives the supervisor.
//!
//! **Changes are revision-checked.** Each write replaces the version its
//! writer read: claiming a task (`Waiting` to `Running`) is such a write, so
//! two machines never both start it (`Changed::Conflict`).
//!
//! **A machine gone silent** (OC09, `super::takeover`) is kept in a record
//! of its own beside its tasks (`Quiet`), changed the same way.
//!
//! **Accepted risk**: every record is sealed and signed, so the registry
//! can neither read a task nor forge or alter one; it can serve an older
//! version of one (a rollback), which can make a task run again. No pin is
//! kept: a rerun spends tokens on work the person queued, nothing else.
//!
//! **Results** never land in the supervisor's working tree, which may be
//! gone: the machine that ran the task keeps them as a branch, in a worktree
//! of its own clone (`TaskState::Done` names both).

use super::records::Registry;
use gruntas_api::state::{conflict_version, Kind as Wire, Put};
use gruntas_api::Client;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::store::backlog::{open_held, seal_backlog, seal_silence, BacklogTask, Held, Moved, Silence, TaskState};
use gruntas_client::store::{id_key, IdKey, Kind as StoreKind, Reader, RecordId, Stored, Writer, FIRST_VERSION};
use gruntas_client::user_key::UserKeys;
use std::collections::BTreeMap;
use std::time::Duration;

/// One task as the store holds it: its body, and the version and sealed
/// bytes a change replaces.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub task: BacklogTask,
    pub version: u64,
    pub sealed: Vec<u8>,
}

/// A machine's silence as the store holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Quiet {
    pub silence: Silence,
    pub version: u64,
    pub sealed: Vec<u8>,
}

/// Everything the backlog holds, read at once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Read {
    /// Oldest queued first.
    pub tasks: Vec<Entry>,
    pub silences: Vec<Quiet>,
}

impl Read {
    pub fn task(&self, id: &str) -> Option<&Entry> {
        self.tasks.iter().find(|e| e.task.task == id)
    }

    /// The silence of the machine `device` that is not over.
    pub fn silence(&self, device: &str) -> Option<&Quiet> {
        self.silences.iter().find(|q| !q.silence.over && q.silence.silent.eq_ignore_ascii_case(device))
    }
}

/// Why a change was not written.
#[derive(Debug, Clone, PartialEq)]
pub enum Changed {
    /// Another device changed the task first: read it again.
    Conflict,
    Failed(String),
}

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Changed::Conflict => f.write_str("another of your machines changed the task first"),
            Changed::Failed(why) => f.write_str(why),
        }
    }
}

/// Where the backlog is kept, and what this device writes and reads it with.
pub trait Store {
    fn put(&self, put: &Put<'_>) -> Result<(), Changed>;
    fn remove(&self, id: &str, version: u64) -> Result<(), Changed>;
    /// Every live backlog record, by id.
    fn records(&self) -> Result<Vec<gruntas_api::state::Stored>, String>;
}

impl Store for Client {
    fn put(&self, put: &Put<'_>) -> Result<(), Changed> {
        self.put_state_record(put).map(|_| ()).map_err(|e| if conflict_version(&e).is_some() { Changed::Conflict } else { Changed::Failed(super::announce::words(&e)) })
    }

    fn remove(&self, id: &str, version: u64) -> Result<(), Changed> {
        self.remove_state_record(id, version).map(|_| ()).map_err(|e| if conflict_version(&e).is_some() { Changed::Conflict } else { Changed::Failed(super::announce::words(&e)) })
    }

    fn records(&self) -> Result<Vec<gruntas_api::state::Stored>, String> {
        // The feed from its start: the latest of each record, removals last.
        let mut by_id: BTreeMap<String, Option<gruntas_api::state::Stored>> = BTreeMap::new();
        let mut since = 0;
        for _ in 0..256 {
            let page = self.state_feed_of(since, Duration::ZERO, &[Wire::Backlog]).map_err(|e| super::announce::words(&e))?;
            let mut changes: Vec<(u64, String, Option<gruntas_api::state::Stored>)> = page.records.into_iter().filter(|r| r.kind == Wire::Backlog).map(|r| (r.seq, r.id.clone(), Some(r))).collect();
            changes.extend(page.removed.into_iter().filter(|r| r.kind == Wire::Backlog).map(|r| (r.seq, r.id, None)));
            changes.sort_by_key(|c| c.0);
            for (_, id, r) in changes {
                by_id.insert(id, r);
            }
            since = since.max(page.next);
            if !page.more {
                return Ok(by_id.into_values().flatten().collect());
            }
        }
        Err("the store's feed did not end".into())
    }
}

/// The person's backlog, as this device reads and writes it.
pub struct Backlog<'a> {
    store: &'a dyn Store,
    ids: IdKey,
    keys: &'a UserKeys,
    chain: &'a Chain,
    device: DeviceId,
    signing: &'a SigningKey,
}

impl<'a> Backlog<'a> {
    /// The backlog over the person's registry, its id key established.
    pub fn open(api: &'a Client, keys: &'a UserKeys, chain: &'a Chain, device: DeviceId, signing: &'a SigningKey) -> Result<Backlog<'a>, String> {
        let person = api.user_id().map_err(|e| super::announce::words(&e))?;
        let writer = Writer { device, signing, keys, current_generation: chain.generation() };
        let (ids, _) = id_key::establish(&Registry(api), &person, &writer, &Reader { keys, chain }).map_err(|e| e.to_string())?;
        Ok(Backlog::with(api, ids, keys, chain, device, signing))
    }

    /// The backlog over `store`, under the id key `ids`.
    pub fn with(store: &'a dyn Store, ids: IdKey, keys: &'a UserKeys, chain: &'a Chain, device: DeviceId, signing: &'a SigningKey) -> Backlog<'a> {
        Backlog { store, ids, keys, chain, device, signing }
    }

    fn writer(&self) -> Writer<'_> {
        Writer { device: self.device, signing: self.signing, keys: self.keys, current_generation: self.chain.generation() }
    }

    /// This device, hex.
    pub fn me(&self) -> String {
        self.device.to_string()
    }

    /// `task` queued: its first version.
    pub fn queue(&self, task: &BacklogTask) -> Result<Entry, Changed> {
        self.write(task, FIRST_VERSION, None)
    }

    fn write(&self, task: &BacklogTask, version: u64, previous: Option<&[u8]>) -> Result<Entry, Changed> {
        let (id, sealed) = seal_backlog(task, version, previous, &self.ids, &self.writer()).map_err(|e| Changed::Failed(e.to_string()))?;
        // A task that finished rings as finished work does (FL20): the push
        // says only that an agent finished.
        let hint = if matches!(task.state, TaskState::Done { .. } | TaskState::Failed { .. }) { gruntas_api::state::Hint::Finished } else { gruntas_api::state::Hint::None };
        let put = Put { id: &id.to_string(), kind: Wire::Backlog, version, replaces: version - 1, hint, sealed: &sealed.bytes };
        self.store.put(&put)?;
        Ok(Entry { task: task.clone(), version, sealed: sealed.bytes })
    }

    /// Every task that opens, oldest queued first. One that does not open
    /// (another device's forgery, a record this build cannot read) is left
    /// out.
    pub fn all(&self) -> Result<Vec<Entry>, String> {
        Ok(self.read()?.tasks)
    }

    /// Every task and every silence that opens.
    pub fn read(&self) -> Result<Read, String> {
        let reader = Reader { keys: self.keys, chain: self.chain };
        let mut out = Read::default();
        for r in self.store.records()? {
            let Some(id) = RecordId::parse(&r.id) else { continue };
            let stored = Stored { id, kind: StoreKind::Backlog, version: r.version, sealed: r.sealed.clone() };
            match open_held(&stored, &self.ids, &reader) {
                Ok((opened, Held::Task(task))) => out.tasks.push(Entry { task: *task, version: opened.version, sealed: r.sealed }),
                Ok((opened, Held::Silence(silence))) => out.silences.push(Quiet { silence, version: opened.version, sealed: r.sealed }),
                Err(_) => {}
            }
        }
        out.tasks.sort_by(|a, b| a.task.queued_at_ms.cmp(&b.task.queued_at_ms).then_with(|| a.task.task.cmp(&b.task.task)));
        Ok(out)
    }

    /// `silence` written over `was`, the version it was read at, or as the
    /// machine's first.
    pub fn say_silence(&self, was: Option<&Quiet>, silence: &Silence) -> Result<Quiet, Changed> {
        let version = was.map_or(FIRST_VERSION, |q| q.version + 1);
        let (id, sealed) = seal_silence(silence, version, was.map(|q| q.sealed.as_slice()), &self.ids, &self.writer()).map_err(|e| Changed::Failed(e.to_string()))?;
        self.store.put(&Put { id: &id.to_string(), kind: Wire::Backlog, version, replaces: version - 1, hint: gruntas_api::state::Hint::None, sealed: &sealed.bytes })?;
        Ok(Quiet { silence: silence.clone(), version, sealed: sealed.bytes })
    }

    /// The task `id`, or the one task whose id starts with it.
    pub fn find(&self, id: &str) -> Result<Entry, String> {
        let all = self.all()?;
        if let Some(e) = all.iter().find(|e| e.task.task == id) {
            return Ok(e.clone());
        }
        let mut matching = all.into_iter().filter(|e| !id.is_empty() && e.task.task.starts_with(id));
        match (matching.next(), matching.next()) {
            (Some(e), None) => Ok(e),
            (Some(_), Some(_)) => Err(format!("more than one backlog task starts with {id}: give more of its id")),
            _ => Err(format!("no backlog task {id}. See them with gruntas backlog")),
        }
    }

    /// `e` changed by `change`, written over the version it was read at.
    pub fn change(&self, e: &Entry, change: impl FnOnce(&mut BacklogTask)) -> Result<Entry, Changed> {
        let mut task = e.task.clone();
        change(&mut task);
        if task.state.ended() {
            task.job.clear();
        }
        self.write(&task, e.version + 1, Some(&e.sealed))
    }

    /// `e` claimed by this device: `Waiting` to `Running`, only if no other
    /// device changed it since it was read.
    pub fn claim(&self, e: &Entry, now_ms: i64) -> Result<Entry, Changed> {
        if e.task.state != TaskState::Waiting {
            return Err(Changed::Conflict);
        }
        let by = self.me();
        self.change(e, |t| {
            t.state = TaskState::Running { by, at_ms: now_ms, unreachable: false };
            t.yields = true;
        })
    }

    /// `e`, a task of a machine gone silent, taken over by this device in
    /// `silence` (OC09), only if no other device changed it since it was
    /// read: of two that try, one does. One taken over before is not.
    pub fn take_over(&self, e: &Entry, silence: &str, now_ms: i64) -> Result<Entry, Changed> {
        let by = self.me();
        let from = e.task.held_by().filter(|from| *from != by && e.task.moved.is_none()).ok_or(Changed::Conflict)?.to_string();
        self.change(e, |t| {
            t.state = TaskState::Running { by, at_ms: now_ms, unreachable: false };
            t.yields = true;
            t.moved = Some(Moved { from, silence: silence.into(), lost_in: None });
        })
    }

    /// `e` taken out of the backlog.
    pub fn remove(&self, e: &Entry) -> Result<(), Changed> {
        self.store.remove(&self.ids.backlog(&e.task.task).to_string(), e.version)
    }

    /// Cancels `e`: a waiting or ended task is removed; a running one is
    /// asked to stop, which the machine running it does.
    pub fn cancel(&self, e: &Entry, now_ms: i64) -> Result<&'static str, Changed> {
        match &e.task.state {
            TaskState::Running { by, .. } => {
                let by = by.clone();
                self.change(e, |t| t.state = TaskState::Stopping { by, at_ms: now_ms })?;
                Ok("asked to stop: the machine running it stops it")
            }
            // Asked before and still not stopped (its machine gone, or its
            // runner): taken out, so the person is never stuck with it.
            TaskState::Stopping { .. } => self.remove(e).map(|()| "removed, though its machine never said it stopped"),
            _ => self.remove(e).map(|()| "removed"),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A registry that keeps what it is given and checks versions, as the
    /// real one does, and can be made hostile.
    #[derive(Default)]
    pub struct Fake {
        pub rows: Mutex<BTreeMap<String, gruntas_api::state::Stored>>,
        /// How many of the next writes are kept, and their answers lost.
        pub unheard: Mutex<u32>,
        /// How many of the next writes do not reach it.
        pub refused: Mutex<u32>,
    }

    impl Store for Fake {
        fn put(&self, put: &Put<'_>) -> Result<(), Changed> {
            let mut refused = self.refused.lock().unwrap();
            if *refused > 0 {
                *refused -= 1;
                return Err(Changed::Failed("not reached".into()));
            }
            let mut rows = self.rows.lock().unwrap();
            let have = rows.get(put.id).map_or(0, |r| r.version);
            if have != put.replaces {
                return Err(Changed::Conflict);
            }
            rows.insert(put.id.into(), gruntas_api::state::Stored { id: put.id.into(), kind: put.kind, version: put.version, sealed: put.sealed.to_vec(), ..Default::default() });
            let mut unheard = self.unheard.lock().unwrap();
            if *unheard > 0 {
                *unheard -= 1;
                return Err(Changed::Failed("no answer".into()));
            }
            Ok(())
        }
        fn remove(&self, id: &str, version: u64) -> Result<(), Changed> {
            let mut rows = self.rows.lock().unwrap();
            if rows.get(id).map(|r| r.version) != Some(version) {
                return Err(Changed::Conflict);
            }
            rows.remove(id);
            Ok(())
        }
        fn records(&self) -> Result<Vec<gruntas_api::state::Stored>, String> {
            Ok(self.rows.lock().unwrap().values().cloned().collect())
        }
    }

    use gruntas_client::assistant::fake::Person;
    use gruntas_client::store::backlog::Priority;

    pub fn task(id: &str, priority: Priority, queued_at_ms: i64) -> BacklogTask {
        BacklogTask { task: id.into(), description: "tidy the docs".into(), prompt: format!("secret prompt {id}"), origin: "github.com/acme/app".into(), clone_url: "https://github.com/acme/app.git".into(), model: None, needs: Vec::new(), commands: false, mode: None, priority, queued_at_ms, queued_by: "aa".repeat(16), asked_by: None, yields: false, moved: None, waits: None, job: "am9i".into(), state: TaskState::Waiting }
    }

    /// FL19: a task queued on one machine is in the backlog another reads;
    /// of two machines claiming it from the same read, only one does; cancel
    /// removes a waiting task and asks a running one to stop.
    #[test]
    fn fl19_a_queued_task_is_seen_everywhere_claimed_once_and_cancelled() {
        let p = Person::new("u_1", &["laptop", "desk", "mini"]);
        let store = Fake::default();
        let ids = IdKey::mint();
        let at = |name: &str| {
            let d = p.device(name);
            Backlog::with(&store, ids.clone(), &p.keys, &p.chain, d.id(), &d.signing)
        };
        let (laptop, desk, mini) = (at("laptop"), at("desk"), at("mini"));
        laptop.queue(&task("t-1", Priority::Idle, 2)).unwrap();
        laptop.queue(&task("t-0", Priority::Now, 1)).unwrap();
        let seen: Vec<String> = desk.all().unwrap().into_iter().map(|e| e.task.task).collect();
        assert_eq!(seen, ["t-0", "t-1"], "oldest first, on another machine");
        assert_eq!(desk.find("t-1").unwrap().task.prompt, "secret prompt t-1");

        let read = desk.find("t-1").unwrap();
        let won = desk.claim(&read, 10).unwrap();
        assert_eq!(mini.claim(&read, 11), Err(Changed::Conflict), "the second claim conflicts");
        assert_eq!(mini.claim(&mini.find("t-1").unwrap(), 12), Err(Changed::Conflict), "a running task is not claimed again");
        assert_eq!(won.task.state, TaskState::Running { by: desk.me(), at_ms: 10, unreachable: false });

        assert_eq!(laptop.cancel(&laptop.find("t-1").unwrap(), 20).unwrap(), "asked to stop: the machine running it stops it");
        assert!(matches!(desk.find("t-1").unwrap().task.state, TaskState::Stopping { .. }));
        assert_eq!(laptop.cancel(&laptop.find("t-0").unwrap(), 21).unwrap(), "removed");
        assert!(desk.find("t-0").is_err(), "a waiting task is gone once cancelled");
        let done = desk.change(&desk.find("t-1").unwrap(), |t| t.state = TaskState::Canceled { by: "d".into(), at_ms: 30 }).unwrap();
        assert!(done.task.job.is_empty(), "an ended task's job is let go");
    }

    /// FL19: the registry sees only sealed bytes: no prompt in them, and a
    /// record it moves to another task's id, or alters, does not open.
    #[test]
    fn fl19_the_backlog_is_sealed_against_a_hostile_registry() {
        let p = Person::with_browsers("u_1", &["laptop", "desk"], &["phone"]);
        let store = Fake::default();
        let ids = IdKey::mint();
        let d = p.device("laptop");
        let laptop = Backlog::with(&store, ids.clone(), &p.keys, &p.chain, d.id(), &d.signing);
        laptop.queue(&task("t-1", Priority::Idle, 1)).unwrap();
        laptop.queue(&task("t-2", Priority::Idle, 2)).unwrap();
        let rows = store.rows.lock().unwrap().clone();
        for r in rows.values() {
            assert!(!r.sealed.windows(13).any(|w| w == b"secret prompt"), "no prompt in the clear");
            assert!(!r.sealed.windows(6).any(|w| w == b"github"), "no origin in the clear");
        }
        let (one, two) = (ids.backlog("t-1").to_string(), ids.backlog("t-2").to_string());
        // Moved: t-2's bytes served as t-1.
        store.rows.lock().unwrap().get_mut(&one).unwrap().sealed = rows[&two].sealed.clone();
        // Altered: a byte of t-2 flipped.
        store.rows.lock().unwrap().get_mut(&two).unwrap().sealed[40] ^= 1;
        assert_eq!(laptop.all().unwrap(), Vec::new(), "neither opens");
        // A browser device's task is not one to run.
        let phone = p.device("phone");
        let from_phone = Backlog::with(&store, ids.clone(), &p.keys, &p.chain, phone.id(), &phone.signing);
        store.rows.lock().unwrap().clear();
        from_phone.queue(&task("t-3", Priority::Now, 3)).unwrap();
        assert_eq!(laptop.all().unwrap(), Vec::new(), "not signed by a machine");
    }
}
