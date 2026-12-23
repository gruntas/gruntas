//! The daemon's held-session store (the Direction spec, D2; U01's
//! `HeldSessions`): the sessions this machine started from a sentence, by
//! id, in `held.json` beside the daemon's registrations, written as they
//! are (`registry::write_private`). Only the start path writes it
//! (`super::start`). A file that cannot be read, or parsed, is kept aside
//! (`held.json.unread.<time>`, one per time), said so, and started over:
//! the records it held, and their chat marks, are never silently dropped.
//!
//! **Across a restart.** A start that was queued or getting its clone when
//! the daemon went did not keep its sentence: it is read back failed, with
//! nothing begun, never left looking queued forever. One running a turn,
//! or waiting on a question, had that turn ended with the daemon: it is
//! read back idle, so it takes a message as its next turn and never counts
//! as a slot taken; one held before its harness's session existed (no
//! worktree named yet) has none to take a message, and is read back failed.
//! A session read back idle has no chat-held message unread (the unread
//! ones were in memory), so its chat mark is cleared, as U01 says of an
//! idle session (`HeldSession::chat_turn`).

use gruntas_client::direction::SessionState;
use gruntas_client::direction::hooks::{HeldSession, HeldSessions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "held.json";

/// The most sessions kept: the oldest ended ones make room.
pub const MAX_HELD: usize = 512;

pub struct HeldStore {
    dir: PathBuf,
    held: Mutex<Vec<HeldSession>>,
}

impl HeldStore {
    /// The store in the daemon's directory `dir`, read now.
    pub fn open(dir: &Path) -> HeldStore {
        let file = dir.join(FILE);
        let unreadable = |e: String| {
            let aside = dir.join(format!(
                "{FILE}.unread.{}",
                jiff::Timestamp::now().as_nanosecond()
            ));
            let kept = std::fs::rename(&file, &aside).map_or_else(
                |e| format!("and could not be kept aside: {e}"),
                |()| format!("kept at {}", aside.display()),
            );
            eprintln!(
                "gruntas: the held sessions in {} could not be read ({e}), {kept}. Starting over",
                file.display()
            );
            Vec::new()
        };
        let mut held: Vec<HeldSession> = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| unreadable(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => unreadable(e.to_string()),
        };
        for h in &mut held {
            h.state = match h.state {
                SessionState::Queued | SessionState::Cloning => SessionState::Failed,
                SessionState::Running | SessionState::Waiting if h.worktree.is_empty() => {
                    SessionState::Failed
                }
                SessionState::Running | SessionState::Waiting => SessionState::Idle,
                s => s,
            };
            if h.state == SessionState::Idle {
                h.chat_turn = false;
            }
        }
        HeldStore {
            dir: dir.to_path_buf(),
            held: Mutex::new(held),
        }
    }

    fn write(&self, held: &[HeldSession]) {
        let bytes = serde_json::to_vec(held).unwrap_or_default();
        if let Err(e) = crate::daemon::registry::write_private(&self.dir, FILE, &bytes) {
            eprintln!("gruntas: the held sessions could not be written: {e}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<HeldSession>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The held sessions the store in `dir` keeps, read as they are on disk,
/// for a process that has no store open (a host outside the daemon): none
/// when there is no file; why not when it does not read, which is never
/// taken for none.
pub fn read(dir: &Path) -> Result<Vec<HeldSession>, String> {
    let file = dir.join(FILE);
    match std::fs::read(&file) {
        Ok(b) => {
            serde_json::from_slice(&b).map_err(|e| format!("{} does not read: {e}", file.display()))
        }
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
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
        })
        .min()
}

impl HeldSessions for HeldStore {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.lock().iter().find(|h| h.session == session).cloned()
    }

    fn list(&self) -> Vec<HeldSession> {
        self.lock().clone()
    }

    fn put(&self, held: HeldSession) {
        let mut all = self.lock();
        match all.iter_mut().find(|h| h.session == held.session) {
            Some(h) => *h = held,
            None => all.push(held),
        }
        let mut gone = Vec::new();
        while all.len() > MAX_HELD {
            match all.iter().position(|h| h.state == SessionState::Ended) {
                Some(i) => gone.push(all.remove(i)),
                None => break,
            }
        }
        self.write(&all);
        // Its pin goes with it, unless another held there keeps it.
        for h in gone
            .iter()
            .filter(|g| !g.worktree.is_empty() && !all.iter().any(|h| h.worktree == g.worktree))
        {
            super::start_engine::unpin_started(&self.dir, Path::new(&h.worktree));
        }
    }

    fn remove(&self, session: &str) {
        let mut all = self.lock();
        all.retain(|h| h.session != session);
        self.write(&all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake;

    /// Held across a restart; a start that only waited comes back failed.
    #[test]
    fn d2_held_sessions_outlive_a_restart() {
        let dir = std::env::temp_dir().join(format!("gruntas-held-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = HeldStore::open(&dir);
        s.put(fake::held_session());
        s.put(HeldSession {
            session: fake::OTHER.into(),
            state: SessionState::Queued,
            ..fake::held_session()
        });
        s.put(HeldSession {
            title: "Renamed".into(),
            ..fake::held_session()
        });
        s.put(HeldSession {
            session: "waiting".into(),
            state: SessionState::Waiting,
            chat_turn: true,
            ..fake::held_session()
        });
        // Held running before its harness's session existed: no worktree.
        s.put(HeldSession {
            session: "unbegun".into(),
            state: SessionState::Running,
            worktree: String::new(),
            ..fake::held_session()
        });
        assert_eq!(s.get(fake::SESSION).unwrap().state, SessionState::Running);
        let again = HeldStore::open(&dir);
        assert_eq!(again.get(fake::SESSION).unwrap().title, "Renamed");
        assert_eq!(again.get(fake::OTHER).unwrap().state, SessionState::Failed);
        // A turn the daemon's end ended: idle, never a slot taken forever.
        assert_eq!(again.get(fake::SESSION).unwrap().state, SessionState::Idle);
        let w = again.get("waiting").unwrap();
        assert_eq!(
            (w.state, w.chat_turn),
            (SessionState::Idle, false),
            "idle with nothing chat-held unread: its mark cleared"
        );
        assert_eq!(
            again.get("unbegun").unwrap().state,
            SessionState::Failed,
            "never idle: no session takes its messages"
        );
        assert!(
            !again
                .list()
                .iter()
                .any(|h| matches!(h.state, SessionState::Running | SessionState::Waiting))
        );
        assert_eq!(again.list().len(), 4);
        again.remove(fake::SESSION);
        assert!(HeldStore::open(&dir).get(fake::SESSION).is_none());
        // One that cannot be read is kept aside, not lost; a second one
        // beside it, not over it.
        let asides = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with(&format!("{FILE}.unread."))
                })
                .map(|e| std::fs::read(e.path()).unwrap())
                .collect::<Vec<_>>()
        };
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
}
