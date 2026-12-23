//! The engine's side of the pi gate's handshake (D10,
//! `gruntas_client::direction::pi_gate`): one Unix socket for each pi the
//! engine starts, in a directory of its own, mode `0700`, the socket `0600`;
//! a fresh nonce; and exactly one proven connection for pi's life.
//!
//! - The first connection whose first line proves the nonce
//!   (`pi_gate::proves_loaded`) is kept. Every other connection, before or
//!   after, with the right nonce or not, is closed at once: a tool that read
//!   the nonce from `/proc/<pi>/environ` finds the one connection taken.
//! - When the proven one drops, none is accepted again ([`Phase::Lost`]):
//!   the engine runs no turn on this pi from then.
//! - Each `ask` on it is put to the daemon's [`PermissionCheck`], off the
//!   async threads (it may wait as long as the person does), and answered
//!   with the verdict echoing the ask's id. No answer the check can give is
//!   a denial: the gate refuses on it (`pi_gate::allows`).
//!
//! **What reaches the socket.** The directory is the person's alone, under
//! the gruntas home, or the daemon's runtime directory when that path is
//! too long for a socket. pi itself runs outside any sandbox (its model
//! provider needs the gruntas home), so the socket is hidden only from the
//! commands of a pi the engine sandboxes (a fenced session's, a chat
//! start's: `pi::Confine`), whose sandbox hides both directories and runs
//! them in a pid namespace of their own, away from `/proc/<pi>/environ`.
//! An unsandboxed pi's tools run as the person and can reach it. The
//! socket is unauthenticated beyond the nonce: what keeps a tool from
//! answering for the gate is the one proven connection, taken before any
//! tool can run, because no prompt is sent until it is.

use gruntas_client::direction::pi_gate::{
    self, CallAsk, GateAnswer, GateMessage, PermissionCheck, Verdict,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex, watch};

/// The longest a socket's path may be: `sun_path` is 104 bytes on macOS,
/// 108 on Linux, with its terminating nul.
const MAX_SOCKET_PATH: usize = 100;

/// The longest the first line of a connection may take to arrive: a
/// connection that says nothing is closed, never left holding a slot.
const FIRST_LINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Where the gate is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// No connection has proven the nonce yet: no turn runs.
    Waiting,
    /// The one proven connection is held: turns run.
    Proven,
    /// The proven connection dropped: no turn runs on this pi again.
    Lost,
}

/// One pi's gate socket, for as long as that pi lives. Dropping it stops
/// accepting, and removes the socket and its directory.
pub struct GateSocket {
    dir: PathBuf,
    path: PathBuf,
    nonce: String,
    phase: watch::Receiver<Phase>,
    /// Drops the proven connection: the test's `drop_proven`, and how the
    /// engine lets go of a pi it ends.
    close: Arc<tokio::sync::Notify>,
    accept: tokio::task::JoinHandle<()>,
}

impl GateSocket {
    /// Makes the socket in a fresh directory under `parent`, for `session`'s
    /// pi, each call put to `check`. Needs a tokio runtime.
    pub fn bind(
        parent: &Path,
        session: &str,
        check: Arc<dyn PermissionCheck>,
    ) -> std::io::Result<GateSocket> {
        let nonce = crate::oauth::random_token(32).map_err(|e| std::io::Error::other(e.message))?;
        let tag = crate::oauth::random_token(9)
            .map_err(|e| std::io::Error::other(e.message))?
            .replace(['-', '_'], "x");
        std::fs::create_dir_all(parent)?;
        let dir = parent.join(format!("g-{tag}"));
        make_private_dir(&dir)?;
        let path = dir.join("s");
        if path.as_os_str().len() > MAX_SOCKET_PATH {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidFilename,
                format!("{} is too long a path for a socket", path.display()),
            ));
        }
        let listener = UnixListener::bind(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        let (tx, phase) = watch::channel(Phase::Waiting);
        let close = Arc::new(tokio::sync::Notify::new());
        let accept = tokio::spawn(accept_loop(
            listener,
            nonce.clone(),
            session.to_string(),
            check,
            Arc::new(tx),
            close.clone(),
        ));
        Ok(GateSocket {
            dir,
            path,
            nonce,
            phase,
            close,
            accept,
        })
    }

    /// The socket's path, for `pi_gate::SOCKET_ENV`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The nonce, for `pi_gate::NONCE_ENV`.
    pub fn nonce(&self) -> &str {
        &self.nonce
    }

    pub fn phase(&self) -> Phase {
        *self.phase.borrow()
    }

    /// Whether a turn may run: the gate proved itself and still holds its
    /// connection.
    pub fn runs_turn(&self) -> bool {
        self.phase() == Phase::Proven
    }

    /// Resolves once the gate has proven itself (true), or can no longer
    /// (false: the proven connection was lost, or the socket is gone).
    pub async fn proven(&self) -> bool {
        let mut rx = self.phase.clone();
        match rx.wait_for(|p| *p != Phase::Waiting).await {
            Ok(p) => *p == Phase::Proven,
            Err(_) => false,
        }
    }

    /// Resolves once the proven connection is lost.
    pub async fn lost(&self) {
        let mut rx = self.phase.clone();
        if rx.wait_for(|p| *p == Phase::Lost).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Drops the proven connection, if one is held: no connection is
    /// accepted after.
    pub fn drop_proven(&self) {
        self.close.notify_one();
    }
}

impl Drop for GateSocket {
    fn drop(&mut self) {
        self.close.notify_one();
        self.accept.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Whether `bind` failed because the socket's path is too long, the one
/// failure another directory answers.
pub fn too_long(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::InvalidFilename
}

fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(dir)
    }
}

async fn accept_loop(
    listener: UnixListener,
    nonce: String,
    session: String,
    check: Arc<dyn PermissionCheck>,
    phase: Arc<watch::Sender<Phase>>,
    close: Arc<tokio::sync::Notify>,
) {
    // Whether a connection has been taken as the proven one: set in the
    // same step as the check, so two connections proving at once keep one.
    let taken = Arc::new(std::sync::Mutex::new(false));
    while let Ok((stream, _)) = listener.accept().await {
        if *phase.borrow() != Phase::Waiting {
            // Proven or lost already: closed at once.
            drop(stream);
            continue;
        }
        let (nonce, session, check, phase, close, taken) = (
            nonce.clone(),
            session.clone(),
            check.clone(),
            phase.clone(),
            close.clone(),
            taken.clone(),
        );
        tokio::spawn(async move {
            first_line(stream, &nonce, &session, check, phase, close, taken).await
        });
    }
}

/// Reads a connection's first line; keeps it as the proven one when it
/// proves the nonce and no other was kept first, else closes it.
async fn first_line(
    stream: UnixStream,
    nonce: &str,
    session: &str,
    check: Arc<dyn PermissionCheck>,
    phase: Arc<watch::Sender<Phase>>,
    close: Arc<tokio::sync::Notify>,
    taken: Arc<std::sync::Mutex<bool>>,
) {
    let (read, write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    let first = match tokio::time::timeout(FIRST_LINE, lines.next_line()).await {
        Ok(Ok(Some(l))) => serde_json::from_str::<GateMessage>(&l).ok(),
        _ => None,
    };
    {
        let mut t = taken.lock().unwrap_or_else(|e| e.into_inner());
        if *t || !pi_gate::proves_loaded(first.as_ref(), nonce) {
            return;
        }
        *t = true;
    }
    phase.send_replace(Phase::Proven);
    let write = Arc::new(Mutex::new(write));
    loop {
        let line = tokio::select! {
            l = lines.next_line() => l,
            _ = close.notified() => break,
        };
        let Ok(Some(line)) = line else { break };
        let Ok(GateMessage::Ask(ask)) = serde_json::from_str::<GateMessage>(&line) else {
            continue;
        };
        let (check, session, write) = (check.clone(), session.to_string(), write.clone());
        tokio::spawn(async move { answer(check, session, ask, write).await });
    }
    phase.send_replace(Phase::Lost);
}

/// Puts one ask to the check and writes its verdict back.
async fn answer(
    check: Arc<dyn PermissionCheck>,
    session: String,
    ask: CallAsk,
    write: Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
) {
    let id = ask.ask.clone();
    let verdict = tokio::task::spawn_blocking(move || check.check(&session, &ask))
        .await
        .ok()
        .flatten()
        .unwrap_or(Verdict::Deny {
            reason: "gruntas could not answer for this call".into(),
        });
    let Ok(mut line) = serde_json::to_string(&GateAnswer { ask: id, verdict }) else {
        return;
    };
    line.push('\n');
    let _ = write.lock().await.write_all(line.as_bytes()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake::FakeCheck;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-pi-gate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    async fn send(
        path: &Path,
        line: &str,
    ) -> (
        tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
        tokio::net::unix::OwnedWriteHalf,
    ) {
        let s = UnixStream::connect(path).await.unwrap();
        let (r, mut w) = s.into_split();
        w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        (BufReader::new(r).lines(), w)
    }

    /// The socket and its directory are the person's alone.
    #[tokio::test]
    async fn the_socket_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let parent = dir("private");
        let g = GateSocket::bind(
            &parent,
            "s1",
            Arc::new(FakeCheck::new(Some(Verdict::Allow))),
        )
        .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(g.path().parent().unwrap()), 0o700);
        assert_eq!(mode(g.path()), 0o600);
        assert!(g.nonce().len() >= 32);
        let path = g.path().to_path_buf();
        drop(g);
        assert!(!path.exists(), "removed with the pi it was for");
    }

    /// A path too long for a socket is its own failure (the one the engine
    /// answers with another directory); others are not.
    #[tokio::test]
    async fn a_path_too_long_is_told_apart() {
        let check = || Arc::new(FakeCheck::new(Some(Verdict::Allow)));
        let deep = dir("deep").join("d".repeat(120));
        let e = GateSocket::bind(&deep, "s1", check()).err().unwrap();
        assert!(too_long(&e), "{e}");
        let file = dir("file");
        std::fs::write(&file, "not a directory").unwrap();
        let e = GateSocket::bind(&file, "s1", check()).err().unwrap();
        assert!(!too_long(&e), "{e}");
    }

    /// Each ask is put to the daemon's check, and answered echoing its id.
    #[tokio::test]
    async fn an_ask_is_answered_from_the_check() {
        let parent = dir("ask");
        let check = Arc::new(FakeCheck::new(Some(Verdict::Allow)));
        let g = GateSocket::bind(&parent, "s1", check.clone()).unwrap();
        let (mut lines, mut w) = send(
            g.path(),
            &format!(r#"{{"type":"loaded","nonce":"{}"}}"#, g.nonce()),
        )
        .await;
        assert!(g.proven().await);
        w.write_all(b"{\"type\":\"ask\",\"ask\":\"a1\",\"call\":\"c1\",\"tool\":\"bash\",\"input\":{\"command\":\"ls\"}}\n").await.unwrap();
        let answer: GateAnswer =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert!(pi_gate::allows(Some(&answer), "a1"));
        assert_eq!(check.asked.lock().unwrap()[0].0, "s1");
    }

    /// No answer the check can give is a denial.
    #[tokio::test]
    async fn no_answer_is_a_denial() {
        let parent = dir("none");
        let g = GateSocket::bind(&parent, "s1", Arc::new(FakeCheck::new(None))).unwrap();
        let (mut lines, mut w) = send(
            g.path(),
            &format!(r#"{{"type":"loaded","nonce":"{}"}}"#, g.nonce()),
        )
        .await;
        assert!(g.proven().await);
        w.write_all(b"{\"type\":\"ask\",\"ask\":\"a1\",\"call\":\"c1\",\"tool\":\"bash\"}\n")
            .await
            .unwrap();
        let answer: GateAnswer =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert!(!pi_gate::allows(Some(&answer), "a1"));
    }
}
