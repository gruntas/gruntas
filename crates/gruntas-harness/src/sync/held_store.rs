//! The daemon's held-session store (the Direction spec, D2; U01's
//! `HeldSessions`): the sessions this machine started from a sentence, by
//! id, in `held.json` beside the daemon's registrations, written as they
//! are (`registry::write_private`). Only the start path writes it
//! (`super::start`). A file that cannot be read is started over, as the
//! daemon's status is.
//!
//! **Across a restart.** A start that was queued or getting its clone when
//! the daemon went did not keep its sentence: it is read back failed, with
//! nothing begun, never left looking queued forever. A held chat turn is
//! kept as it was: the start path clears it only once the session is idle
//! (`HeldSession::chat_turn`).

use gruntas_client::direction::hooks::{HeldSession, HeldSessions};
use gruntas_client::direction::SessionState;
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
        let mut held: Vec<HeldSession> = std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for h in &mut held {
            if matches!(h.state, SessionState::Queued | SessionState::Cloning) {
                h.state = SessionState::Failed;
            }
        }
        HeldStore { dir: dir.to_path_buf(), held: Mutex::new(held) }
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
        while all.len() > MAX_HELD {
            match all.iter().position(|h| h.state == SessionState::Ended) {
                Some(i) => drop(all.remove(i)),
                None => break,
            }
        }
        self.write(&all);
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
        s.put(HeldSession { session: fake::OTHER.into(), state: SessionState::Queued, ..fake::held_session() });
        s.put(HeldSession { title: "Renamed".into(), ..fake::held_session() });
        let again = HeldStore::open(&dir);
        assert_eq!(again.get(fake::SESSION).unwrap().title, "Renamed");
        assert_eq!(again.get(fake::OTHER).unwrap().state, SessionState::Failed);
        assert_eq!(again.list().len(), 2);
        again.remove(fake::SESSION);
        assert!(HeldStore::open(&dir).get(fake::SESSION).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
