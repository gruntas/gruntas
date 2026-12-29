//! Sessions Gruntas holds, their turns run by a test's own daemon: the
//! start path over its real engine (`start_engine::DaemonEngine`), its ends
//! told as the daemon's are (`direction::Ending`).

use gruntas_client::direction::fake::{self, FakeHold, FakePolicy};
use gruntas_client::direction::hooks::{HeldSession, HeldSessions, Profile, Route, Starter};
use gruntas_client::direction::{Act, Decision, End, Entrance, Harness, Request, SessionState};
use gruntas_harness::engine::EngineError;
use gruntas_harness::protocol::PermissionMode;
use gruntas_harness::sync::direction::Ending;
use gruntas_harness::sync::start::{fakes::FakePlace, Placement, StartPath};
use gruntas_harness::sync::start_engine::{DaemonEngine, Machine, QUIET};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Each end told, with why, or what its agent said.
pub type Told = Vec<(End, Option<String>)>;

pub struct Held {
    path: StartPath,
    pub store: Arc<dyn HeldSessions>,
    told: Arc<Mutex<Told>>,
}

/// `session` held idle, its turns run in `worktree`.
pub fn idle(session: &str, harness: Harness, worktree: &Path) -> HeldSession {
    HeldSession { session: session.into(), harness, worktree: worktree.display().to_string(), state: SessionState::Idle, ..fake::held_session() }
}

impl Held {
    /// The sessions `store` keeps, run by the daemon on `socket`, whose
    /// session logs are in `sessions`.
    pub fn new(store: Arc<dyn HeldSessions>, socket: PathBuf, sessions: PathBuf) -> Held {
        Held::quiet_for(QUIET, store, socket, sessions)
    }

    /// `new`, a turn taken for hung once it is quiet for `quiet`.
    pub fn quiet_for(quiet: Duration, store: Arc<dyn HeldSessions>, socket: PathBuf, sessions: PathBuf) -> Held {
        let told = Arc::<Mutex<Told>>::default();
        let t = told.clone();
        let store: Arc<dyn HeldSessions> = Arc::new(Ending { store, on_end: Arc::new(move |e, _| t.lock().unwrap().push((e.end, e.reason.or(e.said)))) });
        let machine = Machine {
            name: "studio".into(),
            socket,
            worktrees: sessions.join("worktrees"),
            sessions,
            version: "test".into(),
            capacity: Box::new(Default::default),
            sandbox: Box::new(|| false),
            clone_of: Box::new(|p: &str| panic!("a message needs no clone of {p}")),
            instances: Box::new(Vec::new),
            trust: Box::new(|_| Ok(())),
            untrust: Box::new(|_| {}),
            mode_for: Box::new(|_| Ok(PermissionMode::Default)),
            pi: Box::new(|| Err(EngineError::new("pi_missing", "no pi in this test"))),
            pin_for: Box::new(|_| Ok(Default::default())),
            quiet,
        };
        let path = StartPath::new(Arc::new(FakePolicy::allow(Profile::Safe)), Arc::new(FakeHold::default()), store.clone(), Arc::new(DaemonEngine::new(machine, store.clone())), Arc::new(FakePlace::new(Placement::Here)));
        Held { path, store, told }
    }

    /// `text` sent to `session`, which takes it.
    pub fn send(&self, session: &str, text: &str) {
        let d = self.path.start(&Request::new(text, Entrance::Terminal), &Route::Continue { session: session.into(), act: Act::Message });
        assert!(matches!(d, Decision::Sent(_)), "{text}: {d:?}");
    }

    /// What the daemon before left taken up, as one that starts does.
    #[allow(dead_code)] // Not by every test binary.
    pub fn take_up(&self) {
        self.path.take_up();
        self.path.go_on();
    }

    /// This start path installed as the daemon's, for a delegated task's end.
    #[allow(dead_code)] // Not by every test binary.
    pub fn install(&self) {
        assert!(gruntas_harness::sync::direction::install_path(self.path.clone()));
    }

    /// Every end told, once there are `n`.
    pub fn told(&self, n: usize) -> Told {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let told = self.told.lock().unwrap().clone();
            if told.len() >= n {
                return told;
            }
            assert!(Instant::now() < deadline, "{n} ends were never told: {told:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
