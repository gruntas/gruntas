//! The daemon's held-session store (the Direction spec, D2; U01's
//! `HeldSessions`): the sessions this machine started from a sentence, by
//! id, in `held.json`, kept past a reboot (`daemon::lasting`) and written
//! as they are, on the disk before a write returns. Only the start path
//! writes it (`super::start`), and the daemon as it goes
//! (`start_engine::daemon_going`). Beside each record, in the same write,
//! is what takes its work up again (`Work`). A file that cannot be read,
//! or parsed, is kept aside (`held.json.unread.<time>`, one per time), said
//! so, and started over: the records it held, and their chat marks, are
//! never silently dropped.
//!
//! **Across a restart.** What each session was doing as the daemon went is
//! read back as what the start path does next (`StartPath::take_up`):
//!
//! - **Queued**, or getting its clone: queued still, its sentence kept with
//!   it (`Work::start`), to begin when there is room. One a gruntas from
//!   before that kept is failed, with nothing begun, never left looking
//!   queued forever.
//! - **Being begun**, its harness's session not known yet: queued again, its
//!   cut said (`Work::cut`).
//! - **Running** a turn, which ended with the daemon: idle, so it never
//!   counts as a slot taken, and cut (`Work::cut`): a restart when the
//!   daemon said so as it went, else a crash. It keeps its chat mark, which
//!   the turn that takes it up again is held to.
//! - **Waiting** for the person's answer: waiting still.
//! - **Idle** and not cut: its chat mark is cleared, as U01 says of an idle
//!   session (`HeldSession::chat_turn`); the unread messages were in
//!   memory.
//!
//! One the person was stopping as the daemon went (`Work::stopped`) is
//! idle, and one they stopped is ended: neither is cut.

use crate::daemon::lasting;
use gruntas_client::direction::hooks::{Cut, HeldSession, HeldSessions, Work};
use gruntas_client::direction::SessionState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "held.json";

/// The most sessions kept: the oldest ended ones make room.
pub const MAX_HELD: usize = 512;

/// A record as it is kept, with its work.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    held: HeldSession,
    #[serde(default)]
    work: Work,
}

impl Kept {
    /// As a daemon that starts reads it (the module docs).
    fn read_back(&mut self) {
        let (h, w) = (&mut self.held, &mut self.work);
        let begun = !h.worktree.is_empty() && w.start.is_none();
        let cut = w.cut.unwrap_or(Cut::Crash);
        let turn = matches!(h.state, SessionState::Running | SessionState::Waiting);
        match h.state {
            SessionState::Queued | SessionState::Cloning if w.start.is_some() => h.state = SessionState::Queued,
            SessionState::Queued | SessionState::Cloning => h.state = SessionState::Failed,
            SessionState::Running if w.stopped && begun => {
                h.state = SessionState::Idle;
                w.clear();
            }
            SessionState::Running if begun => (h.state, w.cut) = (SessionState::Idle, Some(cut)),
            SessionState::Running if w.start.is_some() => {
                (h.state, w.cut) = (SessionState::Queued, Some(cut));
                (h.worktree, h.branch) = (String::new(), String::new());
            }
            SessionState::Running => h.state = SessionState::Failed,
            SessionState::Waiting if !begun => h.state = SessionState::Failed,
            _ => {}
        }
        if turn && matches!(h.state, SessionState::Idle | SessionState::Failed) {
            h.ended_ms = Some(jiff::Timestamp::now().as_millisecond());
        }
        // One given up on with something still to tell it keeps the limits
        // that came with it.
        if h.state == SessionState::Idle && w.cut.is_none() && w.next.is_none() {
            h.chat_turn = false;
        }
    }
}

pub struct HeldStore {
    dir: PathBuf,
    held: Mutex<Vec<Kept>>,
}

impl HeldStore {
    /// The store of the daemon in `dir`, read now.
    pub fn open(dir: &Path) -> HeldStore {
        let file = lasting::path(dir, FILE);
        let unreadable = |e: String| {
            let aside = file.with_file_name(format!("{FILE}.unread.{}", jiff::Timestamp::now().as_nanosecond()));
            let kept = std::fs::rename(&file, &aside).map_or_else(|e| format!("and could not be kept aside: {e}"), |()| format!("kept at {}", aside.display()));
            eprintln!("gruntas: the held sessions in {} could not be read ({e}), {kept}. Starting over", file.display());
            Vec::new()
        };
        let mut held: Vec<Kept> = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| unreadable(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => unreadable(e.to_string()),
        };
        held.iter_mut().for_each(Kept::read_back);
        HeldStore { dir: dir.to_path_buf(), held: Mutex::new(held) }
    }

    fn write(&self, held: &[Kept]) {
        let bytes = serde_json::to_vec(held).unwrap_or_default();
        if let Err(e) = crate::daemon::registry::write_private_synced(&lasting::at(&self.dir, FILE), FILE, &bytes) {
            eprintln!("gruntas: the held sessions could not be written: {e}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Kept>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `held` in place of the one held as `was`, or added, with `work`, or
    /// else what was kept beside that one; and written. The oldest ended
    /// ones past `MAX_HELD` are let go.
    fn keep(&self, was: &str, held: HeldSession, work: Option<Work>) {
        let mut all = self.lock();
        let session = held.session.clone();
        match all.iter_mut().find(|k| k.held.session == was) {
            Some(k) => *k = Kept { held, work: work.unwrap_or_else(|| std::mem::take(&mut k.work)) },
            None => all.push(Kept { held, work: work.unwrap_or_default() }),
        }
        // Never two under one id.
        let mut found = false;
        all.retain(|k| k.held.session != session || !std::mem::replace(&mut found, true));
        let mut gone = Vec::new();
        while all.len() > MAX_HELD {
            match all.iter().position(|k| k.held.state == SessionState::Ended) {
                Some(i) => gone.push(all.remove(i).held),
                None => break,
            }
        }
        self.write(&all);
        // Its pin goes with it, unless another held there keeps it.
        for h in gone.iter().filter(|g| !g.worktree.is_empty() && !all.iter().any(|k| k.held.worktree == g.worktree)) {
            super::start_engine::unpin_started(&self.dir, Path::new(&h.worktree));
        }
    }
}

/// The held sessions the store in `dir` keeps, read as they are on disk,
/// for a process that has no store open (a host outside the daemon): none
/// when there is no file; why not when it does not read, which is never
/// taken for none.
pub fn read(dir: &Path) -> Result<Vec<HeldSession>, String> {
    let file = lasting::path(dir, FILE);
    match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} does not read: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{} cannot be read: {e}", file.display())),
    }
}

/// A record the store in `dir` could not read and kept aside as it
/// started over (`held.json.unread.<time>`), while one is there: a turn in
/// a started worktree is refused until it is dealt with
/// (`start_engine::started_in`).
pub fn unread_aside(dir: &Path) -> Option<PathBuf> {
    let prefix = format!("{FILE}.unread.");
    lasting::all(dir).iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix))).min()
}

impl HeldSessions for HeldStore {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.lock().iter().find(|k| k.held.session == session).map(|k| k.held.clone())
    }

    fn list(&self) -> Vec<HeldSession> {
        self.lock().iter().map(|k| k.held.clone()).collect()
    }

    fn put(&self, held: HeldSession) {
        self.keep(&held.session.clone(), held, None);
    }

    fn remove(&self, session: &str) {
        let mut all = self.lock();
        all.retain(|k| k.held.session != session);
        self.write(&all);
    }

    fn work(&self, session: &str) -> Work {
        self.lock().iter().find(|k| k.held.session == session).map(|k| k.work.clone()).unwrap_or_default()
    }

    fn hold(&self, was: &str, held: HeldSession, work: Work) {
        self.keep(was, held, Some(work));
    }

    fn change(&self, session: &str, change: &mut dyn FnMut(&mut HeldSession, &mut Work)) {
        let mut all = self.lock();
        let Some(k) = all.iter_mut().find(|k| k.held.session == session) else { return };
        change(&mut k.held, &mut k.work);
        self.write(&all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gruntas-held-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn plan(held_as: &str) -> gruntas_client::direction::hooks::Plan {
        let h = fake::held_session();
        gruntas_client::direction::hooks::Plan { held_as: held_as.into(), project: h.project, title: h.title, sentence: "fix the login test".into(), harness: h.harness, profile: h.profile, rollover: true, entrance: h.entrance, origin: h.origin, started_by: h.started_by, remote: false }
    }

    /// Held across a restart, each read back as what is done with it next.
    #[test]
    fn d2_held_sessions_outlive_a_restart() {
        let dir = scratch("restart");
        let s = HeldStore::open(&dir);
        let at = |session: &str, state: SessionState| HeldSession { session: session.into(), state, ..fake::held_session() };
        s.put(fake::held_session());
        s.put(at(fake::OTHER, SessionState::Queued));
        s.put(HeldSession { title: "Renamed".into(), ..fake::held_session() });
        s.put(HeldSession { chat_turn: true, ..at("idle", SessionState::Idle) });
        // Held running before its harness's session existed: no worktree.
        s.put(HeldSession { worktree: String::new(), ..at("unbegun", SessionState::Running) });
        assert_eq!(s.get(fake::SESSION).unwrap().state, SessionState::Running);
        let again = HeldStore::open(&dir);
        assert_eq!(again.get(fake::SESSION).unwrap().title, "Renamed");
        // One an older gruntas queued kept no sentence.
        assert_eq!(again.get(fake::OTHER).unwrap().state, SessionState::Failed);
        // A turn the daemon's end ended: idle, never a slot taken forever.
        assert_eq!(again.get(fake::SESSION).unwrap().state, SessionState::Idle);
        let w = again.get("idle").unwrap();
        assert_eq!((w.state, w.chat_turn), (SessionState::Idle, false), "idle with nothing chat-held unread: its mark cleared");
        assert!(again.get(fake::SESSION).unwrap().ended_ms.is_some() && again.get(fake::OTHER).unwrap().ended_ms.is_none(), "its turn ended with the daemon");
        assert_eq!(again.get("unbegun").unwrap().state, SessionState::Failed, "never idle: no session takes its messages");
        assert!(!again.list().iter().any(|h| h.state == SessionState::Running));
        assert_eq!(again.list().len(), 4);
        again.remove(fake::SESSION);
        assert!(HeldStore::open(&dir).get(fake::SESSION).is_none());
        // One that cannot be read is kept aside, not lost; a second one
        // beside it, not over it.
        let asides = || std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{FILE}.unread."))).map(|e| std::fs::read(e.path()).unwrap()).collect::<Vec<_>>();
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        assert!(HeldStore::open(&dir).list().is_empty());
        assert_eq!(asides(), [b"{not json".to_vec()]);
        std::thread::sleep(std::time::Duration::from_millis(2));
        std::fs::write(dir.join(FILE), b"[oops").unwrap();
        assert!(HeldStore::open(&dir).list().is_empty());
        assert_eq!(asides().len(), 2, "the first kept");
        // A file there that cannot be read at all: kept aside the same.
        std::fs::create_dir(dir.join(FILE)).unwrap();
        assert!(HeldStore::open(&dir).list().is_empty());
        assert!(!dir.join(FILE).exists(), "moved aside, never written over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: what each session was doing as the daemon went is read back as
    /// what is to be done with it: a turn cut by a crash or, once the daemon
    /// said it was going, by a restart, its chat mark kept; a start with its
    /// sentence, one being begun marked cut; a question waited on still. One
    /// the person was stopping, or stopped, is not to be taken up.
    #[test]
    fn oc04_a_restart_finds_what_each_session_was_doing() {
        let dir = scratch("cut");
        let s = HeldStore::open(&dir);
        let at = |session: &str, state: SessionState| HeldSession { session: session.into(), state, chat_turn: true, ..fake::held_session() };
        let none = Work::default;
        s.hold("", at("crashed", SessionState::Running), none());
        s.hold("", at("restarted", SessionState::Running), Work { cut: Some(Cut::Restart), ..none() });
        s.hold("", at("stopping", SessionState::Running), Work { stopped: true, ..none() });
        s.hold("", at("stopped", SessionState::Ended), none());
        s.hold("", at("asking", SessionState::Waiting), none());
        s.hold("", at("queued", SessionState::Queued), Work { start: Some(plan("queued")), ..none() });
        s.hold("", at("cloning", SessionState::Cloning), Work { start: Some(plan("cloning")), ..none() });
        s.hold("", at("beginning", SessionState::Running), Work { start: Some(plan("beginning")), ..none() });
        let again = HeldStore::open(&dir);
        let read = |id: &str| again.get(id).map(|h| (h.state, again.work(id).cut, h.chat_turn)).unwrap();
        assert_eq!(read("crashed"), (SessionState::Idle, Some(Cut::Crash), true));
        assert_eq!(read("restarted"), (SessionState::Idle, Some(Cut::Restart), true));
        assert_eq!(read("stopping"), (SessionState::Idle, None, false));
        assert_eq!((read("stopped").0, read("stopped").1), (SessionState::Ended, None));
        assert_eq!((read("asking").0, read("asking").1), (SessionState::Waiting, None));
        for id in ["queued", "cloning"] {
            assert_eq!((read(id).0, read(id).1, again.work(id).start.unwrap().sentence.as_str()), (SessionState::Queued, None, "fix the login test"), "{id}");
        }
        assert_eq!((read("beginning").0, read("beginning").1), (SessionState::Queued, Some(Cut::Crash)));
        assert!(again.get("beginning").unwrap().worktree.is_empty(), "its next begin makes another");
        // Read once more with nothing done meanwhile: the same.
        again.put(at("another", SessionState::Ended));
        assert_eq!(HeldStore::open(&dir).work("crashed").cut, Some(Cut::Crash));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a start held under its harness's id takes the place of the one
    /// it was accepted under in one write: never both, never neither.
    #[test]
    fn oc04_a_begun_start_takes_its_own_place() {
        let dir = scratch("place");
        let s = HeldStore::open(&dir);
        s.hold("", HeldSession { session: "accepted".into(), ..fake::held_session() }, Work { start: Some(plan("accepted")), ..Work::default() });
        s.hold("accepted", HeldSession { accepted_as: Some("accepted".into()), ..fake::held_session() }, Work::default());
        let on_disk = read(&dir).unwrap();
        assert_eq!(on_disk.iter().map(|h| h.session.as_str()).collect::<Vec<_>>(), [fake::SESSION]);
        assert_eq!((on_disk[0].accepted_as.as_deref(), s.work(fake::SESSION)), (Some("accepted"), Work::default()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
