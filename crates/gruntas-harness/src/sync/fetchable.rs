//! Whether a machine that joined can fetch the person's repositories
//! (Onboarding A15): a task for one it has no clone of is cloned there
//! (FL21, `super::clones`) with that machine's own git credentials, so a
//! refusal is said as it joins rather than by the first task.
//!
//! The machine that adds it says where its first trusted repositories are
//! fetched from (`offer`): over way A's channel, or in its announcement for
//! a join with a code. The join keeps that in `fetchable.json` (`ask`), and
//! the new machine's server runs `git ls-remote` on each (`spawn`), never a
//! shell: it is the server that clones, and over ssh macOS closes the
//! Keychain to a shell. What it can't fetch is announced (`cant_fetch`),
//! tried again ever more rarely, and gone once it can.
//!
//! A repository the adding machine can send directly (FL22,
//! `super::history`) is never said: a refused fetch falls back to its
//! history. That takes a direct path, so it holds only where this machine
//! sees the other on its tailnet (`covered`). With none, the clone is
//! refused and the task fails.

use super::tailscale::Status;
use gruntas_client::presence::{normalise_origin, FetchFrom, MAX_FETCH_FROM};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The file in gruntas's home.
pub const FILE: &str = "fetchable.json";
/// How soon what could not be fetched is first tried again, and the longest
/// between two tries.
const EVERY: Duration = Duration::from_secs(5 * 60);
const MOST: Duration = Duration::from_secs(24 * 60 * 60);
/// How long one remote has to answer.
const WITHIN: Duration = Duration::from_secs(10);

/// `fetchable.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    /// What the machine that added this one asked of it.
    pub from: FetchFrom,
    /// The server has tried them since.
    pub checked: bool,
    /// The normalised origins it can't fetch.
    pub cant_fetch: Vec<String>,
}

/// Where the repositories among the trusted `directories` are fetched from:
/// the first `MAX_FETCH_FROM`, each once, as a task's clone is made from it.
pub fn offer(directories: &[String], env: &dyn Fn(&str) -> String) -> FetchFrom {
    let mut seen = std::collections::HashSet::new();
    let urls: Vec<String> = directories
        .iter()
        .filter_map(|d| gruntas_client::project::remote_url(Path::new(d)))
        .filter(|(origin, _)| seen.insert(origin.clone()))
        .map(|(_, url)| super::hosts::without_credentials(&url))
        .filter(|url| super::clones::clonable(url))
        .take(MAX_FETCH_FROM)
        .collect();
    // Tailscale is asked only for a machine with something to send.
    let direct = if urls.is_empty() { Vec::new() } else { super::history::addresses(env).into_iter().filter(super::tailscale::is_tailnet).collect() };
    FetchFrom { urls, direct }
}

/// Asks this machine's server whether it can fetch from `from`: in place of
/// what was asked before.
pub fn ask(home: &Path, from: FetchFrom) -> std::io::Result<()> {
    write(home, &Record { checked: from.urls.is_empty(), from, cant_fetch: Vec::new() })
}

/// The file as it is: none when nothing was asked, or it does not read.
pub fn read(home: &Path) -> Option<Record> {
    std::fs::read(home.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn write(home: &Path, r: &Record) -> std::io::Result<()> {
    crate::daemon::registry::write_private(home, FILE, &serde_json::to_vec_pretty(r).expect("the record encodes"))
}

/// The server's thread: what was asked is tried as soon as it is, what
/// failed again at the server's start and then ever more rarely (`Tries`),
/// until `stopping`.
pub(super) fn spawn(home: std::path::PathBuf, stopping: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new().name("gruntas-fetchable".into()).spawn(move || {
        let mut tries = Tries::default();
        while !stopping.load(Ordering::SeqCst) {
            tries.step(&home, Instant::now(), &|from| {
                let status = super::tailscale::status(&super::tailscale::socket(&gruntas_api::home::process_env)).ok();
                let git = !git_is_a_stub();
                refused(from, status.as_ref(), &|url| git && super::clones::clonable(url) && answers(url, WITHIN))
            });
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// When what failed is tried again: `EVERY` after the first, then twice as
/// long each time up to `MOST`. Each try may have an ssh agent ask the
/// person to approve it, so one nobody mends is not asked about all day.
#[derive(Default)]
struct Tries {
    next: Option<(Instant, Duration)>,
}

impl Tries {
    /// Tries what is due at `now`, `refused` saying what can't be fetched.
    fn step(&mut self, home: &Path, now: Instant, refused: &dyn Fn(&FetchFrom) -> Vec<String>) {
        let Some(r) = read(home) else { return };
        let due = !r.checked || (!r.cant_fetch.is_empty() && self.next.is_none_or(|(at, _)| now >= at));
        if !due {
            return;
        }
        let wait = self.next.filter(|_| r.checked).map_or(EVERY, |(_, last)| (last * 2).min(MOST));
        self.next = Some((now + wait, wait));
        let cant_fetch = refused(&r.from);
        // Asked something else meanwhile: that is tried next.
        if read(home).is_some_and(|now| now.from == r.from)
            && let Err(e) = write(home, &Record { checked: true, cant_fetch, from: r.from })
        {
            eprintln!("gruntas: whether this machine can fetch your repositories could not be recorded: {e}");
        }
    }
}

/// On a Mac with no developer tools `/usr/bin/git` is a stand-in that opens
/// an installer on the person's screen: never run, and nothing is fetched
/// without them.
fn git_is_a_stub() -> bool {
    let git = || std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("git")).find(|p| p.is_file());
    let tools = || std::process::Command::new("/usr/bin/xcode-select").arg("-p").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    cfg!(target_os = "macos") && git().is_some_and(|p| p == Path::new("/usr/bin/git")) && !tools()
}

/// The origins `from` names that `answers` says can't be fetched: none
/// where the machine that asked sends the history itself.
fn refused(from: &FetchFrom, status: Option<&Status>, answers: &(dyn Fn(&str) -> bool + Sync)) -> Vec<String> {
    if covered(from, status) {
        return Vec::new();
    }
    std::thread::scope(|s| {
        let asked: Vec<_> = from.urls.iter().take(MAX_FETCH_FROM).filter_map(|url| normalise_origin(url).map(|origin| (origin, s.spawn(move || answers(url))))).collect();
        asked.into_iter().filter_map(|(origin, t)| (!t.join().unwrap_or(false)).then_some(origin)).collect()
    })
}

/// Whether this machine reaches the one that asked directly: its address
/// is an online peer's on the tailnet here.
fn covered(from: &FetchFrom, status: Option<&Status>) -> bool {
    status.filter(|s| s.running()).and_then(|s| s.peer.as_ref()).is_some_and(|peers| peers.values().any(|p| p.online && p.tailscale_ips.iter().any(|ip| from.direct.contains(ip))))
}

/// Whether `url` answers `git ls-remote` within `within`, with this
/// process's own git credentials and nobody asked for any: no terminal (a
/// session of its own, so ssh finds no `/dev/tty` either) and no askpass.
fn answers(url: &str, within: Duration) -> bool {
    use std::os::unix::process::CommandExt;
    // In no repository: one's config is not this question's.
    let Ok(mut c) = gruntas_api::git::command(Path::new("/")) else { return false };
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_ASKPASS", "").env("SSH_ASKPASS", "").env("SSH_ASKPASS_REQUIRE", "never").env("GCM_INTERACTIVE", "never");
    c.args(["-c", "protocol.file.allow=never", "-c", "protocol.ext.allow=never", "ls-remote", "--quiet", "--", url, "HEAD"]);
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // SAFETY: setsid is async-signal-safe, and the closure touches no memory.
    unsafe { c.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
    let Ok(mut child) = c.spawn() else { return false };
    let until = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                // git and the ssh or helper it started, which share its group.
                // SAFETY: the group is the child's own, not reaped yet.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(urls: &[&str], direct: &[&str]) -> FetchFrom {
        FetchFrom { urls: urls.iter().map(|u| u.to_string()).collect(), direct: direct.iter().map(|a| a.parse().unwrap()).collect() }
    }

    /// A refusal is said by its origin, unless the machine that asked is
    /// an online peer, which sends the history itself (FL22).
    #[test]
    fn a15_a_refused_fetch_is_said_unless_the_history_comes_directly() {
        let asked = from(&["git@github.com:acme/app.git", "https://github.com/acme/site"], &["100.64.0.1"]);
        let app_refused = |url: &str| !url.contains("acme/app");
        assert_eq!(refused(&asked, None, &app_refused), ["github.com/acme/app"]);
        let tailnet = |ip: &str, online: bool| -> Status { serde_json::from_value(serde_json::json!({"BackendState": "Running", "Self": {"TailscaleIPs": ["100.64.0.9"]}, "Peer": {"k": {"HostName": "laptop", "TailscaleIPs": [ip], "Online": online}}})).unwrap() };
        assert!(refused(&asked, Some(&tailnet("100.64.0.1", true)), &app_refused).is_empty());
        assert_eq!(refused(&asked, Some(&tailnet("100.64.0.1", false)), &app_refused).len(), 1, "offline there");
        assert_eq!(refused(&asked, Some(&tailnet("100.64.0.2", true)), &app_refused).len(), 1, "another machine");
        assert_eq!(refused(&from(&asked.urls.iter().map(String::as_str).collect::<Vec<_>>(), &[]), Some(&tailnet("100.64.0.1", true)), &app_refused).len(), 1, "it has no direct path");
    }

    /// A remote that takes the connection and never answers is given up
    /// on, git gone with it; a refused one is no answer either.
    #[test]
    fn a15_a_silent_or_refusing_remote_does_not_answer() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let start = Instant::now();
        assert!(!answers(&format!("http://127.0.0.1:{port}/acme/app.git"), Duration::from_millis(500)));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        drop(silent);
        assert!(!answers(&format!("http://127.0.0.1:{port}/acme/app.git"), WITHIN));
    }

    /// A remote that answers is fetchable: git's dumb http protocol, served
    /// by hand.
    #[test]
    fn a15_a_remote_that_lists_its_refs_answers() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let body = if head.contains("/info/refs") { format!("{}\trefs/heads/main\n", "a".repeat(40)) } else { "ref: refs/heads/main\n".into() };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        assert!(answers(&format!("http://127.0.0.1:{port}/acme/app.git"), WITHIN));
    }

    /// A refusal is tried again after `EVERY`, then twice as long, and is
    /// gone once it answers; something new asked is tried at once.
    #[test]
    fn a15_a_refusal_is_tried_again_ever_more_rarely_and_clears() {
        let home = std::env::temp_dir().join(format!("gruntas-fetchable-tries-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        ask(&home, from(&["https://github.com/acme/app"], &[])).unwrap();
        let (asked, refuses) = (std::cell::Cell::new(0), std::cell::Cell::new(true));
        let start = Instant::now();
        let mut tries = Tries::default();
        let mut at = |minutes: u64| {
            tries.step(&home, start + Duration::from_secs(minutes * 60), &|_| {
                asked.set(asked.get() + 1);
                if refuses.get() { vec!["github.com/acme/app".into()] } else { Vec::new() }
            });
            asked.get()
        };
        assert_eq!([at(0), at(4), at(5), at(14), at(15)], [1, 1, 2, 2, 3]);
        assert_eq!(read(&home).unwrap().cant_fetch, ["github.com/acme/app"]);
        refuses.set(false);
        assert_eq!([at(34), at(35)], [3, 4]);
        assert!(read(&home).unwrap().cant_fetch.is_empty(), "it answers now");
        assert_eq!(at(10_000), 4, "nothing left to try");
        ask(&home, from(&["https://github.com/acme/site"], &[])).unwrap();
        assert_eq!(at(10_000), 5);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a15_what_is_asked_is_kept_until_the_server_has_tried_it() {
        let home = std::env::temp_dir().join(format!("gruntas-fetchable-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(read(&home), None);
        let asked = from(&["https://github.com/acme/app"], &[]);
        ask(&home, asked.clone()).unwrap();
        assert_eq!(read(&home), Some(Record { from: asked, checked: false, cant_fetch: Vec::new() }));
        ask(&home, FetchFrom::default()).unwrap();
        assert!(read(&home).unwrap().checked, "nothing to try");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
