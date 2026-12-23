//! Where the board's rows come from (W1 D4, D5): the two read interfaces
//! `gruntas status` reads through, beside the sealed store.
//!
//! - `LocalRead`: this machine's sessions, from its own daemon, with no
//!   keys and no account.
//! - `Discovery`: the Claude Code and Codex sessions already running when
//!   gruntas was installed, found from their processes and transcripts.
//!   It takes pluggable `TranscriptReader`s, one per harness, and a
//!   `Processes` table, so tests give it fakes.
//!
//! Discovered sessions exist only in the board this machine prints: never
//! published to the store, an announcement or anything else (D5).
//!
//! The grouping and the merge are `gruntas_client::board`'s.

use gruntas_client::board::Session;
use std::path::{Path, PathBuf};

/// This machine's sessions as its daemon holds them, and what to tell the
/// person about the read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Local {
    /// This machine's shown name: its hostname before sign-in.
    pub machine_name: String,
    pub sessions: Vec<Session>,
    /// Lines for the person: the daemon is not running, say.
    pub attention: Vec<String>,
}

/// This machine's sessions, read from its own daemon (D4): no keys, no
/// account, no registry request, never staler than the daemon.
pub trait LocalRead {
    fn read(&self, now: jiff::Timestamp) -> Local;
}

/// A `LocalRead` that returns what it was given: for tests, and for slices
/// that land before the daemon's read.
#[derive(Debug, Clone, Default)]
pub struct FixedLocal(pub Local);

impl LocalRead for FixedLocal {
    fn read(&self, _now: jiff::Timestamp) -> Local {
        self.0.clone()
    }
}

/// This machine's sessions from its own daemon (W1-04, D4): the Tasks it
/// keeps beside its socket, read with no keys and no account, never
/// staler than the daemon. A daemon that does not answer on `socket`
/// gives none, and a line saying how to start it.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct DaemonRead {
    pub socket: PathBuf,
    /// This machine's shown name: its hostname before sign-in.
    pub machine_name: String,
}

/// What the board says when this machine's daemon is not running.
pub const NOT_SERVING: &str = "the gruntas daemon is not running here, so this machine's agents can't be read. Start it with gruntas server start";

#[cfg(unix)]
impl LocalRead for DaemonRead {
    fn read(&self, now: jiff::Timestamp) -> Local {
        let mut local = Local {
            machine_name: self.machine_name.clone(),
            sessions: Vec::new(),
            attention: Vec::new(),
        };
        if std::os::unix::net::UnixStream::connect(&self.socket).is_err() {
            local.attention.push(NOT_SERVING.to_string());
            return local;
        }
        let Some(dir) = self.socket.parent() else {
            return local;
        };
        local.sessions = crate::sync::boards::tasks(dir)
            .iter()
            .map(|t| {
                // The daemon's clock is this machine's: its age is now less
                // its last activity.
                let quiet = t
                    .metadata
                    .gruntas
                    .last_activity
                    .as_ref()
                    .and_then(|l| l.value.parse::<jiff::Timestamp>().ok())
                    .map(|at| now.duration_since(at).max(jiff::SignedDuration::ZERO));
                Session::of_task(
                    t,
                    gruntas_client::board::THIS_MACHINE,
                    &self.machine_name,
                    quiet,
                    now,
                )
            })
            .collect();
        local
    }
}

/// A process of this user's, as discovery sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Its executable's name: `claude`, `codex`.
    pub name: String,
    /// Its working directory, when it could be read.
    pub cwd: Option<PathBuf>,
    /// When it started.
    pub started: jiff::Timestamp,
    /// Its arguments, its program's own first, when they could be read.
    pub args: Vec<String>,
}

impl Process {
    /// Whether it resumes a session it did not start (`claude --resume`,
    /// `--continue`, `codex resume`): its transcript may have begun before it.
    pub fn resumes(&self) -> bool {
        let rest = self.args.iter().skip(1).map(String::as_str);
        match self.name.as_str() {
            "claude" => rest.clone().any(|a| {
                matches!(a, "--resume" | "-r" | "--continue" | "-c") || a.starts_with("--resume=")
            }),
            "codex" => rest.clone().any(|a| a == "resume"),
            _ => false,
        }
    }
}

/// This user's processes, as the operating system lists them.
pub trait Processes {
    fn list(&self) -> Vec<Process>;
}

/// A fixed process table: for tests, and for the liveness seam of the
/// seeded fixture.
#[derive(Debug, Clone, Default)]
pub struct FixedProcesses(pub Vec<Process>);

impl Processes for FixedProcesses {
    fn list(&self) -> Vec<Process> {
        self.0.clone()
    }
}

/// What a transcript says of its session, from a bounded head of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Transcript {
    pub session_id: String,
    /// The directory the session ran in.
    pub cwd: Option<PathBuf>,
    /// The person's first prompt, whole: the board takes its first line.
    pub first_prompt: Option<String>,
    /// Its first entry's time.
    pub started: Option<jiff::Timestamp>,
    /// When the file was last written.
    pub modified: Option<jiff::Timestamp>,
    pub path: PathBuf,
}

/// One harness's transcripts (Claude Code's, Codex's rollouts): where they
/// are and what one says. A reader follows no symlink out of a home, reads
/// a bounded head of each file, tolerates malformed lines, and never
/// executes or expands what it reads (R-BRD-6).
pub trait TranscriptReader {
    /// The harness, as a row names it: `claude`, `codex`.
    fn harness(&self) -> &'static str;
    /// The process names whose sessions it reads.
    fn process_names(&self) -> &[&'static str];
    /// The transcripts under `home` written since `since`.
    fn recent(&self, home: &Path, since: jiff::Timestamp) -> Vec<PathBuf>;
    /// What `path` says; none when it says nothing usable.
    fn read(&self, path: &Path) -> Option<Transcript>;
}

/// The sessions running here that never registered (D5), as board
/// sessions with no flags set: the merge marks them discovered.
pub trait Discovery {
    /// Every one found, leaving out the ids in `registered`.
    fn discover(&self, registered: &[String], now: jiff::Timestamp) -> Vec<Session>;
}

/// A `Discovery` that returns what it was given, less the registered.
#[derive(Debug, Clone, Default)]
pub struct FixedDiscovery(pub Vec<Session>);

impl Discovery for FixedDiscovery {
    fn discover(&self, registered: &[String], _now: jiff::Timestamp) -> Vec<Session> {
        self.0
            .iter()
            .filter(|s| !registered.contains(&s.id))
            .cloned()
            .collect()
    }
}

/// A discovered session as the board reads it: live, its turn unknown so
/// not ended, titled with its first prompt.
pub fn discovered(t: &Transcript, harness: &str, machine_name: &str) -> Session {
    let project = t
        .cwd
        .as_deref()
        .and_then(|d| gruntas_client::project::cached(d).key());
    Session {
        id: t.session_id.clone(),
        project,
        title: t
            .first_prompt
            .as_deref()
            .map(gruntas_client::board::first_line)
            .filter(|s| !s.is_empty()),
        harness: Some(harness.to_string()),
        worktree: t.cwd.as_ref().map(|d| d.display().to_string()),
        live: true,
        last_activity: t.modified.or(t.started),
        machine_name: machine_name.to_string(),
        ..Session::default()
    }
}

/// The live sessions holding an agent slot by D8 (W1): Running or Needs
/// you, of every harness, as the daemon whose directory is `dir` last
/// wrote them; each with its harness process, when its registration
/// names one.
#[cfg(unix)]
pub fn working_sessions(dir: &Path, now: jiff::Timestamp) -> Vec<(String, Option<u32>)> {
    use gruntas_client::board::{Group, group_of};
    let (tasks, registry) = (
        crate::daemon::tasks::Tasks::read(dir),
        crate::daemon::registry::Registry::read(dir),
    );
    tasks
        .tasks()
        .filter(|t| {
            let quiet = t
                .metadata
                .gruntas
                .last_activity
                .as_ref()
                .and_then(|l| l.value.parse::<jiff::Timestamp>().ok())
                .map(|at| now.duration_since(at));
            let s = Session::of_task(t, "", "", quiet, now);
            matches!(group_of(&s, now), Some(Group::Running | Group::NeedsYou))
        })
        .map(|t| {
            (
                t.id.clone(),
                registry.get(&t.id).and_then(|r| r.harness_pid),
            )
        })
        .collect()
}

/// How many of `working` hold no agent slot of their own (W1 D8): each
/// counted once, by its session id. A session a slot names is the slot's;
/// so is one whose harness process is below the holder of a slot that
/// names none (`gruntas run`, whose harness is its child), by `parent`.
pub fn unslotted(
    working: &[(String, Option<u32>)],
    holders: &[crate::slots::Holder],
    parent: &dyn Fn(u32) -> Option<u32>,
) -> usize {
    /// How far up a session's processes a holder is looked for.
    const DEPTH: usize = 16;
    let named: std::collections::BTreeSet<&str> = holders
        .iter()
        .filter_map(|h| h.session.as_deref())
        .collect();
    let ancestors: Vec<u32> = holders.iter().filter(|h| !h.named).map(|h| h.pid).collect();
    let under_holder = |pid: u32| {
        if ancestors.is_empty() {
            return false;
        }
        let mut at = pid;
        for _ in 0..DEPTH {
            if ancestors.contains(&at) {
                return true;
            }
            match parent(at) {
                Some(p) if p > 1 && p != at => at = p,
                _ => return false,
            }
        }
        false
    };
    let ids: std::collections::BTreeSet<&str> = working
        .iter()
        .filter(|(id, pid)| !named.contains(id.as_str()) && pid.is_none_or(|p| !under_holder(p)))
        .map(|(id, _)| id.as_str())
        .collect();
    ids.len()
}

/// Process `pid`'s parent, as the operating system says.
pub fn parent_pid(pid: u32) -> Option<u32> {
    #[cfg(unix)]
    {
        crate::hook::process(pid).map(|(ppid, _)| ppid)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::board::{Group, Scope, merge, sort};

    fn now() -> jiff::Timestamp {
        "2026-12-14T12:00:00Z".parse().unwrap()
    }

    /// The stubs slices test against: a fixed local read and a fixed
    /// discovery, merged and sorted into a board.
    #[test]
    fn the_stubs_feed_the_merge_and_the_board() {
        let here = Session {
            id: "a".into(),
            live: true,
            last_activity: Some(now()),
            machine_name: "arch".into(),
            ..Session::default()
        };
        let local = FixedLocal(Local {
            machine_name: "arch".into(),
            sessions: vec![here],
            attention: Vec::new(),
        })
        .read(now());
        let t = Transcript {
            session_id: "b".into(),
            first_prompt: Some("add points\nto checkout".into()),
            modified: Some(now()),
            ..Transcript::default()
        };
        let found = FixedDiscovery(vec![
            discovered(&t, "claude", "arch"),
            Session {
                id: "a".into(),
                ..Session::default()
            },
        ]);
        let registered: Vec<String> = local.sessions.iter().map(|s| s.id.clone()).collect();
        let found = found.discover(&registered, now());
        assert_eq!(
            found.len(),
            1,
            "a registered session is not discovered twice"
        );
        let v = sort(
            &merge(local.sessions, found, Vec::new(), None, "arch"),
            Scope {
                project: None,
                this_machine_only: true,
            },
            now(),
        );
        let running = v.rows(Group::Running);
        assert_eq!(running.len(), 2);
        let b = running.iter().find(|r| r.session_id == "b").unwrap();
        assert!(b.discovered && !b.steerable);
        assert_eq!(b.title, "add points");
    }

    #[test]
    fn a_fixed_process_table_lists_what_it_was_given() {
        let p = Process {
            args: Vec::new(),
            pid: 7,
            name: "claude".into(),
            cwd: None,
            started: now(),
        };
        assert_eq!(FixedProcesses(vec![p.clone()]).list(), vec![p]);
    }
}
