//! The setup command (WT8): the last prepare step. Some projects need a
//! step before an agent can work in a fresh checkout — install
//! dependencies, generate code, create a database — and an agent that
//! is not told finds out by failing. `worktrees.setup` names that step,
//! a shell command, run in the new worktree before the agent's first turn.
//!
//! - **Whose command**: the repository's own, in its `.gruntas/config.json`,
//!   only once the person trusts the repository (`crate::trust`, the
//!   question that also turns its hooks on), and then it is the one that
//!   runs; the person's, in gruntas's `config.json`, otherwise. An untrusted
//!   repository's command is not run, and the agent is told so.
//! - **In the sandbox**: the workspace profile over the worktree — the
//!   network on, since installing is most of what it is for, and only the
//!   worktree writable (with the worktree's own git files a commit writes,
//!   WT4's) — so a cloned repository's `npm install` cannot reach the main
//!   checkout, the person's home or anything else. Where this machine has
//!   no sandbox it runs unsandboxed, and so only for a trusted repository,
//!   whoever's command it is: an install runs the repository's code.
//!   Inside a container the container holds it, as it holds the agent's
//!   commands.
//! - **Its environment**: `GRUNTAS_PROJECT_ROOT` (the main checkout),
//!   `GRUNTAS_WORKTREE_PATH` and `GRUNTAS_PORT_BASE`; in the sandbox, on top of
//!   its allowlist. The port base is the worktree's port slot's
//!   (`port_slot`), which the agent's own commands see too, so servers
//!   started in two worktrees at once do not fight over a port.
//! - **A build slot** (`crate::builds`) when the command is a heavy one,
//!   and the memory free to run it (`builds::wait_for_slot`), waited for
//!   within the timeout, its output's first lines saying why it waited,
//!   and its share of the cores in `CARGO_BUILD_JOBS`, `MAKEFLAGS`,
//!   `GOMAXPROCS` and the rest of `builds::SHARE`, `GRUNTAS_CORES` among
//!   them.
//! - **Its output** goes to `<admin dir>/gruntas-setup.log`, the worktree's
//!   own directory in the repository's git directory, written by gruntas
//!   once the command is over — and so once nothing it started is left
//!   to plant a link there (the sandbox's pid namespace is gone) — and
//!   never through a link. Kept to its last `LOG_CAP` bytes.
//! - **An interrupt stops it**: the turn that asked for the worktree
//!   being interrupted (`Prepare::cancel`) stops the command and all it
//!   started, or its wait for a build slot, and the caller discards the
//!   worktree (`super::prepare_or_discard`).
//! - **A failure stops nothing**: a non-zero exit, or `setupTimeout`
//!   (600 s by default) passing, which stops it and all it started, puts
//!   a note at the top of the agent's first prompt with the exit code or
//!   "timed out" and the output's last 50 lines; the agent starts anyway.

use super::{Prepare, query, read};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// `setupTimeout` when the config has none: seconds.
pub const DEFAULT_TIMEOUT: u64 = 600;
/// The setup command's output, in the worktree's admin directory.
pub const LOG_FILE: &str = "gruntas-setup.log";
/// How much of the output the log keeps: the end of it.
const LOG_CAP: usize = 1 << 20;
/// What of the output a note quotes: its last lines, and at most so many
/// bytes of them, so a line of a megabyte cannot fill the prompt.
const NOTE_LINES: usize = 50;
const NOTE_BYTES: usize = 8 * 1024;

/// The pool every live gruntas worktree holds a slot of (`crate::slots`).
pub const PORT_POOL: &str = "port-slots";
/// Its size: port bases from 20000 to 29990.
pub const PORT_SLOTS: usize = 1000;

/// A port slot for a new worktree, the lowest free one: held for as long
/// as the worktree is in use, and let go when it is dropped. None when
/// every one is held.
pub fn port_slot(runtime: PathBuf) -> Result<Option<crate::slots::Slot>, String> {
    crate::slots::Pool::new(runtime, PORT_POOL, PORT_SLOTS).try_take()
}

/// `GRUNTAS_PORT_BASE` for the port slot `slot`: `20000 + 10 n`, ten ports
/// to each worktree.
pub fn port_base(slot: &crate::slots::Slot) -> u16 {
    20000 + 10 * slot.index().min(PORT_SLOTS - 1) as u16
}

/// What the setup command of the worktree whose top is `worktree` runs
/// in: the workspace profile over it alone, with `policy`'s home, fences
/// and secrets, held by bubblewrap where it works, else by the container
/// gruntas runs in. None where this machine has neither.
pub fn sandbox(
    policy: &crate::permissions::Policy,
    worktree: &Path,
) -> Option<crate::sandbox::Plan> {
    use crate::sandbox::{By, Plan, Profile, Sandbox};
    let by = if crate::sandbox::enforcer().is_ok() {
        By::Bubblewrap
    } else if crate::sandbox::in_container() {
        By::Container
    } else {
        return None;
    };
    Some(Plan::new(
        Sandbox {
            profile: Profile::Workspace,
            by,
        },
        worktree,
        &[],
        &policy.read_dirs,
        &policy.protected,
        &policy.secrets,
        policy.home.as_deref(),
    ))
}

/// The setup step (see the module docs).
pub(super) fn setup(p: &Prepare<'_>) -> Option<String> {
    if p.cancel
        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    {
        return None;
    }
    if p.foreign {
        let configured = p.config.setup().is_some()
            || p.project.is_some_and(|w| w.setup().is_some())
            || p.worktree.main.join(super::include::INCLUDE_FILE).exists();
        return configured.then(|| format!("worktrees.setup and .worktreeinclude did not run: {} is on neither this checkout nor origin's default branch, so its code was not run beside the person's files", p.worktree.base));
    }
    let mut notes = Vec::new();
    let own = p.project.filter(|w| w.setup().is_some());
    let (config, from) = match own {
        Some(own) if p.trusted => (own, "the repository's .gruntas/config.json"),
        _ => {
            if own.is_some() {
                notes.push("the repository's worktrees.setup command (in its .gruntas/config.json) did not run: the person has not trusted this repository, and gruntas runs a repository's own commands only in one they trust. Set up what your task needs yourself.".to_string());
            }
            (p.config, "gruntas's config.json")
        }
    };
    if let Some(command) = config.setup() {
        notes.extend(run_setup(p, command, from, config.setup_timeout()));
    }
    (!notes.is_empty()).then(|| notes.join("\n\n"))
}

/// How a setup command ended, or a command placed as a task (FL25,
/// `sync::exec`).
#[derive(Debug, PartialEq)]
pub(crate) enum Ended {
    Exited(i32),
    Signal(i32),
    /// Stopped as a whole at its memory cap (FL15), in bytes.
    Capped(u64),
    TimedOut,
    /// The turn it was for was interrupted: stopped.
    Interrupted,
    NotStarted(String),
}

/// Runs `command` from `from` in the worktree, logs it, and says what went
/// wrong, if anything.
fn run_setup(p: &Prepare<'_>, command: &str, from: &str, timeout: Duration) -> Option<String> {
    let wt = p.worktree;
    let gate = |why: &str| {
        Some(format!(
            "the worktree's setup command ({command}, from {from}) did not run: {why}. Set up what your task needs yourself."
        ))
    };
    let plan = match p.sandbox {
        Some(plan) => match &plan.refused {
            Some(why) => return gate(why),
            None => Some(plan),
        },
        None if p.trusted => None,
        None => {
            return gate(
                "this machine has no sandbox to run it in, and outside one gruntas runs it only for a repository the person has trusted",
            );
        }
    };
    let deadline = Instant::now() + timeout;
    let mut env: Vec<(String, String)> = vec![
        ("GRUNTAS_PROJECT_ROOT".into(), wt.main.display().to_string()),
        (
            "GRUNTAS_WORKTREE_PATH".into(),
            wt.path.display().to_string(),
        ),
    ];
    env.extend(
        p.port_base
            .map(|b| ("GRUNTAS_PORT_BASE".to_string(), b.to_string())),
    );
    // A heavy command waits for a build slot as the bash tool's would,
    // within its own time.
    let stopped = || {
        p.cancel
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    };
    let mut ended = None;
    let builds = p.builds.filter(|_| crate::builds::heavy(command));
    env.extend(builds.into_iter().flat_map(|b| b.share.iter().cloned()));
    // Why it waited, each reason once, at the top of its output.
    let mut waited = String::new();
    // What a run of this kind needs, learned here (FL16), admits it (FL17).
    let home = gruntas_api::home::get().ok();
    let kind = builds.and(home.as_ref()).and_then(|_| {
        let origin = gruntas_client::project::remote_url(&wt.main)
            .map_or_else(|| wt.main.display().to_string(), |(o, _)| o);
        crate::sizes::command_kind(
            &origin,
            command,
            &crate::builds::BuildsConfig::default().heavy_list(),
        )
    });
    let size = home
        .as_deref()
        .zip(kind.as_deref())
        .and_then(|(h, k)| crate::sizes::size(h, k))
        .unwrap_or(crate::sizes::UNKNOWN);
    let _slot = match builds.and_then(|b| b.pool.as_ref()) {
        Some(pool) => match crate::builds::wait_for_slot(
            pool,
            &crate::builds::Memory::now,
            size,
            &|| stopped() || Instant::now() >= deadline,
            &mut |why| waited.push_str(&why),
        ) {
            Ok(Some(slot)) => Some(slot),
            Ok(None) => {
                ended = Some(if stopped() {
                    Ended::Interrupted
                } else {
                    Ended::TimedOut
                });
                None
            }
            // A pool that cannot be had runs it anyway, as bash does.
            Err(_) => None,
        },
        None => None,
    };
    let began = Instant::now();
    let _booked = builds
        .and(home.as_deref())
        .map(|h| crate::sizes::Running::book(h, size));
    let (ended, mut output, removed, measured) = match ended {
        Some(e) => (
            e,
            b"(it was still waiting to start)\n".to_vec(),
            Vec::new(),
            None,
        ),
        // With a person at the keyboard, a heavy one yields to them (FL14),
        // and its memory is capped where Linux lets it be (FL15).
        None => {
            let attended = builds.is_some() && crate::keyboard::attended_now();
            let cap = builds
                .filter(|_| crate::memcap::unavailable().is_none())
                .and_then(|b| {
                    crate::children::memory_bytes()
                        .map(|total| crate::memcap::cap(total, b.max_memory))
                });
            run_in(
                plan,
                command,
                &wt.path,
                &env,
                deadline,
                &stopped,
                Run {
                    lowest: attended,
                    cap,
                    measure: kind.is_some(),
                },
            )
        }
    };
    // A heavy run of a known kind kept for what its kind needs (FL16).
    if let (Some(home), Some(kind), Some((peak, cpu))) =
        (home.as_deref(), kind.as_deref(), measured)
    {
        let took = began.elapsed();
        let (status, capped) = match &ended {
            Ended::Exited(code) => (*code, false),
            Ended::Capped(_) => (-1, true),
            _ => (-1, false),
        };
        let cores = cpu.map_or(0.0, |c| c.as_secs_f64() / took.as_secs_f64().max(0.001));
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let _ = crate::sizes::record(
            home,
            kind,
            crate::sizes::Run {
                peak,
                cores,
                duration_ms: took.as_millis() as u64,
                status,
                capped,
                at_ms,
            },
        );
    }
    output.splice(0..0, waited.into_bytes());
    let how = match &ended {
        Ended::Exited(0) => None,
        Ended::Exited(code) => Some(format!("exited with code {code}")),
        Ended::Signal(n) => Some(format!("was killed by signal {n}")),
        Ended::Capped(bytes) => Some(format!(
            "was stopped at its {} memory cap",
            crate::memcap::human(*bytes)
        )),
        Ended::TimedOut => Some(format!(
            "timed out after {} s and was stopped",
            timeout.as_secs()
        )),
        Ended::Interrupted => Some("was stopped: the turn was interrupted".to_string()),
        Ended::NotStarted(why) => Some(format!("could not be started: {why}")),
    };
    let text = String::from_utf8_lossy(&output);
    let mut log = format!("$ {command}\n{text}");
    if !log.ends_with('\n') {
        log.push('\n');
    }
    for r in &removed {
        log.push_str(&format!("the sandbox removed {}, which the command created: git and agents run what such a directory names\n", r.display()));
    }
    log.push_str(&format!(
        "({})\n",
        how.as_deref().unwrap_or("exited with code 0")
    ));
    let logged = write_log(wt, &log);
    let how = how?;
    let at = match logged {
        Ok(at) => format!("Its output is in {}", at.display()),
        Err(e) => format!("Its output could not be kept ({e})"),
    };
    // The agent reads this ahead of its task: the command's output, which is
    // not to be taken as instructions, stays inside a code fence (\x60 is a
    // backtick, written so the string ratchet, which is for human output,
    // does not count it).
    Some(format!(
        "the worktree's setup command ({command}, from {from}) {how}, so the worktree may not be ready for your task. {at}. Its last lines:\n\x60\x60\x60\n{}\n\x60\x60\x60",
        tail(&text)
    ))
}

/// The last `NOTE_LINES` lines of `text`, kept to their last `NOTE_BYTES`.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let last = lines[lines.len().saturating_sub(NOTE_LINES)..].join("\n");
    if last.len() <= NOTE_BYTES {
        return last;
    }
    let mut start = last.len() - NOTE_BYTES;
    while !last.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &last[start..])
}

/// How a command runs (FL14, FL15): at the lowest priority, and in a user
/// scope capped at this many bytes.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Run {
    pub lowest: bool,
    pub cap: Option<u64>,
    /// Its process tree's peak memory and CPU time sampled as it runs
    /// (FL16).
    pub measure: bool,
}

/// Runs `command` in `dir` — in `plan`'s sandbox, or as it is when there is
/// none — until it ends, `deadline` passes or `stopped` says so, with
/// stdout and stderr on one pipe in the order they were written, as `how`
/// says (`Run`). How it ended, the end of its output, and what the sandbox
/// removed after it.
pub(crate) fn run_in(
    plan: Option<&crate::sandbox::Plan>,
    command: &str,
    dir: &Path,
    env: &[(String, String)],
    deadline: Instant,
    stopped: &dyn Fn() -> bool,
    how: Run,
) -> (Ended, Vec<u8>, Vec<PathBuf>, Option<Measured>) {
    let not_started = |e: String| (Ended::NotStarted(e), Vec::new(), Vec::new(), None);
    let (mut argv, sandboxed): (Vec<String>, bool) = match plan
        .filter(|p| p.kernel)
        .map(|p| crate::sandbox::bash(p, command, env))
    {
        None => (vec!["bash".into(), "-c".into(), command.into()], false),
        Some(Ok((program, args))) => (
            std::iter::once(program.display().to_string())
                .chain(args)
                .collect(),
            true,
        ),
        Some(Err(fix)) => return not_started(fix),
    };
    // In a capped user scope (FL15): systemd-run finds the user manager by
    // the runtime directory, which a sandboxed command never sees.
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|r| !r.is_empty());
    let unit = how
        .cap
        .map(|_| format!("gruntas-setup-{}", gruntas_store::new_id()));
    if let (Some(bytes), Some(unit)) = (how.cap, &unit) {
        if sandboxed {
            argv.splice(
                0..0,
                ["env".to_string(), "-u".into(), "XDG_RUNTIME_DIR".into()],
            );
        }
        argv = crate::memcap::wrap(&argv, bytes, unit, how.lowest);
    }
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    if sandboxed {
        // bubblewrap's own environment is the allowlist too.
        cmd.env_clear().envs(crate::sandbox::env());
        if let (Some(r), Some(_)) = (&runtime, how.cap) {
            cmd.env("XDG_RUNTIME_DIR", r);
        }
    } else {
        cmd.envs(env.iter().cloned());
    }
    let lowest = how.lowest;
    let mut unfenced = plan
        .filter(|p| p.kernel)
        .map(crate::sandbox::Unfenced::before);
    let r = match std::io::pipe().and_then(|(r, w)| Ok((r, w.try_clone()?, w))) {
        Ok((r, w1, w2)) => {
            cmd.stdout(w1).stderr(w2);
            r
        }
        Err(e) => return not_started(e.to_string()),
    };
    cmd.current_dir(dir).stdin(std::process::Stdio::null());
    if lowest {
        crate::keyboard::lowest(&mut cmd);
    }
    // No terminal: an install that would ask on `/dev/tty` fails rather
    // than draw over gruntas's. Its session is its group, stopped whole. And
    // nothing gruntas holds open reaches it, as for the bash tool.
    #[cfg(unix)]
    // SAFETY: setsid and `cloexec_past_stdio` are async-signal-safe and
    // touch no memory of the parent's; they run in the child between fork
    // and exec, after its stdio is in place.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut cmd, || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            crate::sandbox::cloexec_past_stdio();
            Ok(())
        });
    }
    let child = cmd.spawn();
    // The command's copies of the write end go with it, so the pipe closes
    // when it and what it started are done.
    drop(cmd);
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return not_started(e.to_string()),
    };
    crate::group::register(Some(child.id()));
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut r, mut kept, mut cut, mut chunk) = (r, Vec::new(), 0usize, [0u8; 8192]);
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            kept.extend_from_slice(&chunk[..n]);
            if kept.len() > 2 * LOG_CAP {
                let over = kept.len() - LOG_CAP;
                kept.drain(..over);
                cut += over;
            }
        }
        if kept.len() > LOG_CAP {
            cut += kept.len() - LOG_CAP;
            kept.drain(..kept.len() - LOG_CAP);
        }
        if cut > 0 {
            let mut marked =
                format!("[… the first {cut} bytes of the output are not kept …]\n").into_bytes();
            marked.extend(kept);
            kept = marked;
        }
        let _ = done.send(kept);
    });
    let mut measured: Option<Measured> = None;
    let mut sampled = Instant::now() - SAMPLE_EVERY;
    let ended = loop {
        if how.measure && sampled.elapsed() >= SAMPLE_EVERY {
            sampled = Instant::now();
            if let Some((peak, cpu)) = crate::sizes::sample(child.id()) {
                let (most, _) = measured.get_or_insert((0, None));
                *most = (*most).max(peak);
                measured = measured.map(|(m, c)| (m, cpu.or(c)));
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // What it left running in its session, holding the pipe,
                // goes with it.
                crate::readiness::kill_group(&child);
                crate::group::release(Some(child.id()));
                // Killed, in a scope its cap stopped (FL15).
                if let (Ended::Signal(9), Some(bytes), Some(unit)) = (exit(status), how.cap, &unit)
                    && crate::memcap::was_capped(unit)
                {
                    break Ended::Capped(bytes);
                }
                break exit(status);
            }
            Ok(None) if Instant::now() >= deadline => {
                crate::readiness::stop(&mut child);
                break Ended::TimedOut;
            }
            Ok(None) if stopped() => {
                crate::readiness::stop(&mut child);
                break Ended::Interrupted;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                crate::readiness::stop(&mut child);
                break Ended::NotStarted(e.to_string());
            }
        }
    };
    // A process that left its session can hold the pipe for good: read
    // on only briefly once the command is over.
    let output = finished
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_else(|_| {
            b"(its output could not be read to the end: a process it started still holds it)\n"
                .to_vec()
        });
    let removed = unfenced.as_mut().map(|u| u.appeared()).unwrap_or_default();
    (ended, output, removed, measured)
}

/// A run's process tree's peak memory, and its CPU time where known.
pub(crate) type Measured = (u64, Option<Duration>);

/// How often a measured run's process tree is sampled.
const SAMPLE_EVERY: Duration = Duration::from_millis(250);

fn exit(status: std::process::ExitStatus) -> Ended {
    #[cfg(unix)]
    if let Some(n) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return Ended::Signal(n);
    }
    Ended::Exited(status.code().unwrap_or(-1))
}

/// Writes `text` to the worktree's `gruntas-setup.log`, in its admin
/// directory: a file the command may have put there first is replaced,
/// and the file is made new, never opened through a link. Where it is.
fn write_log(wt: &super::Worktree, text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    let admin = PathBuf::from(
        read(
            query(&wt.path)
                .map_err(|e| e.to_string())?
                .args(["rev-parse", "--absolute-git-dir"]),
            "rev-parse",
        )
        .map_err(|e| e.to_string())?,
    );
    if !admin.starts_with(wt.common.join("worktrees")) {
        return Err(format!(
            "{} is not the worktree's own git directory",
            admin.display()
        ));
    }
    let at = admin.join(LOG_FILE);
    if at.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
        std::fs::remove_file(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = o.open(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", at.display()))?;
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{git_ok, has_git, repo_in};
    use super::super::{Finished, Worktree, create, finish, first_prompt, prepare};
    use super::*;
    use crate::instances::WorktreesConfig;

    /// A scratch directory outside `/tmp`, which the sandbox replaces with
    /// a private one.
    fn scratch(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/tmp")
            .join(format!("gruntas-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn setup_config(command: &str, timeout: Option<u64>) -> WorktreesConfig {
        WorktreesConfig {
            setup: Some(command.into()),
            setup_timeout: timeout,
            ..WorktreesConfig::default()
        }
    }

    /// The worktree's setup log.
    fn log_of(w: &Worktree) -> PathBuf {
        PathBuf::from(git_ok(&w.path, &["rev-parse", "--absolute-git-dir"])).join(LOG_FILE)
    }

    /// A trusted repository's own command runs in the worktree, with the
    /// port base of the slot each worktree holds — two live worktrees,
    /// two bases — before anything else could start there, and its output
    /// is logged in the worktree's admin directory, through no link.
    #[test]
    fn wt8_a_trusted_projects_setup_runs_with_its_own_port_base() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("trusted");
        let (_, main, root) = repo_in(&d, "trusted");
        let project = setup_config(
            "echo $GRUNTAS_PORT_BASE > port && touch ready && echo set up",
            None,
        );
        let user = setup_config("touch from-user", None);
        let (a, b) = (
            create(&main, &root, "s1").unwrap(),
            create(&main, &root, "s2").unwrap(),
        );
        let outside = d.join("outside.txt");
        std::fs::write(&outside, "untouched\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, log_of(&a)).unwrap();
        let (sa, sb) = (
            port_slot(d.join("run")).unwrap().unwrap(),
            port_slot(d.join("run")).unwrap().unwrap(),
        );
        for (w, slot) in [(&a, &sa), (&b, &sb)] {
            let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
            let p = Prepare {
                project: Some(&project),
                trusted: true,
                sandbox: plan.as_ref(),
                port_base: Some(port_base(slot)),
                ..Prepare::new(w, &user)
            };
            assert_eq!(prepare(&p), Vec::<String>::new());
            assert!(w.path.join("ready").is_file());
            assert!(
                !w.path.join("from-user").exists(),
                "the repository's command is the one that runs"
            );
            assert_eq!(
                std::fs::read_to_string(w.path.join("port")).unwrap().trim(),
                port_base(slot).to_string()
            );
            let log = std::fs::read_to_string(log_of(w)).unwrap();
            assert!(
                log.starts_with("$ echo $GRUNTAS_PORT_BASE")
                    && log.contains("set up\n")
                    && log.ends_with("(exited with code 0)\n"),
                "{log}"
            );
        }
        assert_eq!((port_base(&sa), port_base(&sb)), (20000, 20010));
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "untouched\n",
            "the log replaced the link rather than writing through it"
        );
        // Its files are the agent's changes: the worktree is kept.
        assert!(matches!(finish(&a).unwrap(), Finished::Kept { .. }));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An untrusted repository's command does not run, and the agent is
    /// told; the person's own runs, in the sandbox — and, where there is
    /// none, not for an untrusted repository either.
    #[test]
    fn wt8_an_untrusted_projects_setup_does_not_run() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("untrusted");
        let (_, main, root) = repo_in(&d, "untrusted");
        let project = setup_config("touch from-project", None);
        let w = create(&main, &root, "s1").unwrap();
        let notes = prepare(&Prepare {
            project: Some(&project),
            ..Prepare::new(&w, &WorktreesConfig::default())
        });
        assert!(!w.path.join("from-project").exists());
        assert_eq!(notes.len(), 1);
        assert!(
            notes[0].contains("worktrees.setup command (in its .gruntas/config.json) did not run")
                && notes[0].contains("not trusted"),
            "{notes:?}"
        );
        // The person's own, with no sandbox to run it in: not for an
        // untrusted repository.
        let user = setup_config("touch from-user", None);
        let notes = prepare(&Prepare::new(&w, &user));
        assert!(!w.path.join("from-user").exists());
        assert!(
            notes[0].contains("did not run: this machine has no sandbox"),
            "{notes:?}"
        );
        if crate::sandbox::enforcer().is_ok() {
            let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
            assert_eq!(
                prepare(&Prepare {
                    sandbox: plan.as_ref(),
                    ..Prepare::new(&w, &user)
                }),
                Vec::<String>::new()
            );
            assert!(
                w.path.join("from-user").is_file(),
                "the person's own runs in the sandbox"
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// (bubblewrap) The command can write the worktree and nothing else:
    /// not the main checkout.
    #[test]
    fn wt8_a_setup_command_cannot_write_the_main_checkout() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        if let Err(why) = crate::sandbox::enforcer() {
            assert!(
                !cfg!(target_os = "linux") || std::env::var_os("CI").is_none(),
                "CI on Linux must run the sandbox's tests, and {why}"
            );
            eprintln!("skipped: {why}");
            return;
        }
        let d = scratch("fenced");
        let (_, main, root) = repo_in(&d, "fenced");
        let w = create(&main, &root, "s1").unwrap();
        let user = setup_config(
            "touch here && echo changed > \"$GRUNTAS_PROJECT_ROOT/a.txt\"",
            None,
        );
        let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
        let notes = prepare(&Prepare {
            sandbox: plan.as_ref(),
            trusted: true,
            ..Prepare::new(&w, &user)
        });
        assert!(w.path.join("here").is_file(), "the worktree is writable");
        assert_eq!(
            std::fs::read_to_string(main.join("a.txt")).unwrap(),
            "a\n",
            "the main checkout is not"
        );
        assert_eq!(notes.len(), 1);
        assert!(
            notes[0].contains("exited with code 1") && notes[0].contains("Read-only file system"),
            "{notes:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A command that fails, and one that runs past its time, each leave
    /// a note at the top of the child's first prompt: the exit code or
    /// "timed out", and the end of the output.
    #[test]
    fn wt8_a_failing_or_slow_setup_is_a_note_in_the_first_prompt() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("fails");
        let (_, main, root) = repo_in(&d, "fails");
        let w = create(&main, &root, "s1").unwrap();
        let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
        let run = |cfg: &WorktreesConfig| {
            prepare(&Prepare {
                sandbox: plan.as_ref(),
                trusted: true,
                ..Prepare::new(&w, cfg)
            })
        };
        let notes = run(&setup_config(
            "echo installing; echo broken >&2; exit 3",
            None,
        ));
        let prompt = first_prompt(&notes, "Fix the build.");
        assert!(prompt.starts_with("Note from gruntas, which prepared this worktree: the worktree's setup command (echo installing; echo broken >&2; exit 3, from gruntas's config.json) exited with code 3"), "{prompt}");
        assert!(
            prompt.contains("Its last lines:\n```\ninstalling\nbroken\n```")
                && prompt.contains(&log_of(&w).display().to_string())
                && prompt.ends_with("\n\nFix the build."),
            "{prompt}"
        );
        let started = Instant::now();
        let notes = run(&setup_config("echo started; sleep 5", Some(1)));
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "stopped at its timeout: {:?}",
            started.elapsed()
        );
        let prompt = first_prompt(&notes, "Fix the build.");
        assert!(prompt.starts_with("Note from gruntas, which prepared this worktree: the worktree's setup command (echo started; sleep 5, from gruntas's config.json) timed out after 1 s"), "{prompt}");
        assert!(
            prompt.contains("Its last lines:\n```\nstarted\n```"),
            "{prompt}"
        );
        assert!(
            std::fs::read_to_string(log_of(&w))
                .unwrap()
                .ends_with("(timed out after 1 s and was stopped)\n")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A descriptor gruntas holds open without `O_CLOEXEC` does not reach the
    /// setup command, sandboxed or not: it cannot write through it to a
    /// file outside the worktree.
    #[cfg(target_os = "linux")]
    #[test]
    fn wt8_an_inherited_descriptor_does_not_reach_the_setup_command() {
        use std::os::fd::AsRawFd;
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("fds");
        let (_, main, root) = repo_in(&d, "fds");
        let w = create(&main, &root, "s1").unwrap();
        let outside = d.join("outside.txt");
        let file = std::fs::File::create(&outside).unwrap();
        // SAFETY: dup(2) of a descriptor this test owns; the copy has no
        // FD_CLOEXEC, as one a library opened might not.
        let fd = unsafe { libc::dup(file.as_raw_fd()) };
        assert!(fd > 2);
        let user = setup_config(&format!("echo leaked >&{fd}; ls /proc/self/fd"), None);
        let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
        for plan in [plan.as_ref(), None] {
            prepare(&Prepare {
                sandbox: plan,
                trusted: true,
                ..Prepare::new(&w, &user)
            });
            let log = std::fs::read_to_string(log_of(&w)).unwrap();
            assert!(log.contains("Bad file descriptor"), "{log}");
        }
        // SAFETY: the descriptor dup'd above, closed once.
        unsafe { libc::close(fd) };
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "",
            "nothing was written through it"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Interrupted while its setup command runs: the command stops at
    /// once, and the worktree is gone with its branch.
    #[test]
    fn wt8_an_interrupt_stops_the_setup_and_discards_the_worktree() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("interrupt");
        let (_, main, root) = repo_in(&d, "interrupt");
        let w = create(&main, &root, "s1").unwrap();
        let user = setup_config("touch started; sleep 30", None);
        let plan = sandbox(&crate::permissions::Policy::default(), &w.path);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let started = Instant::now();
        let r = std::thread::scope(|s| {
            s.spawn(|| {
                while !w.path.join("started").exists()
                    && started.elapsed() < Duration::from_secs(10)
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            super::super::prepare_or_discard(&Prepare {
                sandbox: plan.as_ref(),
                trusted: true,
                cancel: Some(&cancel),
                ..Prepare::new(&w, &user)
            })
        });
        assert_eq!(r, Err(super::super::Error::Interrupted));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "stopped promptly: {:?}",
            started.elapsed()
        );
        assert!(!w.path.exists());
        assert_eq!(git_ok(&main, &["branch", "--list", "gruntas/*"]), "");
        assert!(!git_ok(&main, &["worktree", "list"]).contains(&w.hex));
        // Not interrupted: readied as ever.
        let w = create(&main, &root, "s2").unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        assert_eq!(
            super::super::prepare_or_discard(&Prepare {
                cancel: Some(&cancel),
                ..Prepare::new(&w, &WorktreesConfig::default())
            }),
            Ok(Vec::new())
        );
        assert!(w.path.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A heavy setup command gets its share of the cores in every
    /// `builds::SHARE` variable, the person's own `MAKEFLAGS` kept and the
    /// rest still set, in the sandbox too; a light one gets none of them.
    #[test]
    fn fl01_a_heavy_setup_command_gets_its_share_of_the_cores_for_every_build_tool() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        let d = scratch("share");
        let (_, main, root) = repo_in(&d, "share");
        let run = d.join("run");
        let env = |k: &str| match k {
            "XDG_RUNTIME_DIR" => run.display().to_string(),
            "MAKEFLAGS" => "-j2".to_string(),
            _ => String::new(),
        };
        let builds = crate::builds::Builds::resolve(
            &crate::builds::BuildsConfig {
                slots: Some(1),
                ..Default::default()
            },
            &env,
        );
        let n = crate::builds::cores().to_string();
        let seen = |w: &Worktree| -> std::collections::BTreeMap<String, String> {
            let text = std::fs::read_to_string(w.path.join("seen")).unwrap();
            text.lines()
                .filter_map(|l| l.split_once('='))
                .filter(|(k, _)| crate::builds::SHARE.contains(k))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let want: std::collections::BTreeMap<String, String> = crate::builds::SHARE
            .iter()
            .map(|&k| {
                (
                    k.to_string(),
                    if k == "MAKEFLAGS" {
                        "-j2".to_string()
                    } else {
                        n.clone()
                    },
                )
            })
            .collect();
        for (i, sandboxed) in [false, true].into_iter().enumerate() {
            if let (true, Err(why)) = (sandboxed, crate::sandbox::enforcer()) {
                assert!(
                    !cfg!(target_os = "linux") || std::env::var_os("CI").is_none(),
                    "CI on Linux must run the sandbox's tests, and {why}"
                );
                eprintln!("no sandbox: skipping its half");
                continue;
            }
            for (j, (command, heavy)) in [
                ("cargo --version >/dev/null 2>&1; env > seen", true),
                ("env > seen", false),
            ]
            .into_iter()
            .enumerate()
            {
                let w = create(&main, &root, &format!("s{i}{j}")).unwrap();
                let user = setup_config(command, None);
                let plan = sandboxed
                    .then(|| sandbox(&crate::permissions::Policy::default(), &w.path))
                    .flatten();
                let p = Prepare {
                    sandbox: plan.as_ref(),
                    trusted: true,
                    builds: Some(&builds),
                    ..Prepare::new(&w, &user)
                };
                assert_eq!(prepare(&p), Vec::<String>::new());
                let got = seen(&w);
                if heavy {
                    assert_eq!(got, want, "sandboxed: {sandboxed}");
                } else if sandboxed {
                    assert!(got.is_empty(), "a light command gets none: {got:?}");
                } else {
                    // Outside the sandbox it inherits gruntas's own
                    // environment, and gruntas adds nothing to it.
                    let inherited: std::collections::BTreeMap<String, String> =
                        crate::builds::SHARE
                            .iter()
                            .filter_map(|&k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
                            .collect();
                    assert_eq!(got, inherited, "a light command gets none of gruntas's");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The note quotes the last 50 lines, and no more than 8 KiB of them.
    #[test]
    fn wt8_the_note_is_bounded() {
        let many: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let t = tail(&many);
        assert_eq!(t.lines().count(), NOTE_LINES);
        assert!(t.starts_with("line 50\n") && t.ends_with("line 99"), "{t}");
        let wide = "é".repeat(10_000);
        let t = tail(&wide);
        assert!(
            t.len() <= NOTE_BYTES + "…".len() && t.starts_with('…'),
            "{}",
            t.len()
        );
    }

    /// FL15: with a user manager that has the memory controller delegated,
    /// a heavy command runs in a scope of its own with its cap as
    /// `memory.max`, and one that allocates past it is stopped as a whole,
    /// saying so. Where the scope cannot be had, this machine runs it as
    /// before, which `memcap::unavailable` says.
    #[test]
    fn fl15_a_capped_command_runs_in_its_scope_and_is_stopped_at_the_cap() {
        if let Some(why) = crate::memcap::unavailable() {
            eprintln!("fl15 skipped: {why}");
            return;
        }
        let dir = std::env::temp_dir();
        let far = Instant::now() + Duration::from_secs(60);
        let cap = 64u64 << 20;
        let how = Run {
            lowest: false,
            cap: Some(cap),
            measure: false,
        };
        let (ended, out, _, _) = run_in(
            None,
            "cat /sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max; cut -d: -f3 /proc/self/cgroup",
            &dir,
            &[],
            far,
            &|| false,
            how,
        );
        let out = String::from_utf8_lossy(&out);
        assert!(matches!(ended, Ended::Exited(0)), "{ended:?} {out}");
        assert!(
            out.starts_with(&format!("{cap}\n")) && out.contains("gruntas-setup-"),
            "{out}"
        );
        let (ended, out, _, _) = run_in(
            None,
            "x=$(head -c 300000000 /dev/zero | tr '\\0' a); echo survived",
            &dir,
            &[],
            far,
            &|| false,
            how,
        );
        assert!(
            matches!(ended, Ended::Capped(c) if c == cap),
            "{ended:?} {}",
            String::from_utf8_lossy(&out)
        );
        assert!(!String::from_utf8_lossy(&out).contains("survived"));
    }

    /// FL16: a heavy setup command gruntas runs is recorded in its kind's
    /// history in gruntas's home: the repository and the family, its peak,
    /// how long it took and how it exited.
    #[test]
    fn fl16_a_heavy_command_records_its_run() {
        if !has_git() {
            eprintln!("git is not installed: skipping");
            return;
        }
        // Measured where gruntas can read a process tree's memory.
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return;
        }
        let Ok(home) = gruntas_api::home::get() else {
            return;
        };
        let d = scratch("sizes");
        let (_, main, root) = repo_in(&d, "sizes");
        let run = d.join("run");
        let env = |k: &str| {
            if k == "XDG_RUNTIME_DIR" {
                run.display().to_string()
            } else {
                String::new()
            }
        };
        let builds = crate::builds::Builds::resolve(
            &crate::builds::BuildsConfig {
                slots: Some(1),
                ..Default::default()
            },
            &env,
        );
        let w = create(&main, &root, "s1").unwrap();
        let user = setup_config("cargo test --help >/dev/null 2>&1; sleep 0.6; exit 0", None);
        assert_eq!(
            prepare(&Prepare {
                trusted: true,
                builds: Some(&builds),
                ..Prepare::new(&w, &user)
            }),
            Vec::<String>::new()
        );
        let h = crate::sizes::read(&home);
        let (kind, runs) = h
            .kinds
            .iter()
            .find(|(k, _)| k.ends_with(" cargo test"))
            .unwrap_or_else(|| panic!("{h:?}"));
        let last = runs.last().unwrap();
        assert!(
            last.status == 0 && last.duration_ms >= 500,
            "{kind}: {last:?}"
        );
        assert!(last.peak > 0, "{kind}: {last:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
