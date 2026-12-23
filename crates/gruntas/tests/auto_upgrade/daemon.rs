//! A machine whose host daemon runs a release of gruntas, for the daemon's
//! own auto-upgrade tests (`check`, `restart`): a stamped copy of this test
//! build in a binary directory of its own, a test home, and the fixture
//! releases its debug seams read. The daemon is `<bin>/gruntas host serve`,
//! started with the run mode's variables, and read through its log and the
//! two records it keeps.
#![allow(dead_code)] // Each ticket's tests use what they need of it.

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::home::{self, HomeState};
use gruntas_api::autoupgrade::state::{self, BinaryState, Installer, Receipt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub struct Machine {
    pub root: PathBuf,
    pub home: PathBuf,
    /// The binaries' directory: not the home's `~/.local/bin`, so nothing
    /// adopts them unless a test says so.
    pub bin: PathBuf,
    /// `XDG_RUNTIME_DIR`, where the daemon's socket is: under /tmp, short
    /// enough for a unix socket's path.
    pub run: PathBuf,
    pub releases: Releases,
    /// The `PATH` every gruntas here runs with: the system's, unless a test
    /// puts fake harness CLIs on it.
    pub path: String,
    /// Daemons this test started, stopped as it ends.
    pub pids: std::cell::RefCell<Vec<u32>>,
    /// Those it started and left to run (`start`), reaped as it ends.
    children: std::cell::RefCell<Vec<Child>>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        // The daemon answering now, and a trial's watcher.
        let watcher = state::read(&self.bin)
            .ok()
            .and_then(|s| s.trial)
            .and_then(|t| t.watcher);
        for pid in self
            .pids
            .borrow()
            .iter()
            .copied()
            .chain(self.daemon_pid())
            .chain(watcher)
        {
            // SAFETY: kill with a pid this test started has no preconditions.
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
        for mut c in self.children.borrow_mut().drain(..) {
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// A release of `version` stamped into this test build's `gruntas`, made
/// once for this build and kept in the target's scratch directory, for
/// each machine to link: a debug build is hundreds of megabytes.
pub fn stamped(version: &str) -> PathBuf {
    let file = fixture::built_dir(version).join("gruntas");
    fixture::once(&file, |tmp| {
        std::fs::write(tmp, fixture::stamped(version)).unwrap();
        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    file
}

/// A machine running release `installed`, its record carrying a receipt
/// when `receipt`, the releases' clock at `at`.
pub fn machine(name: &str, installed: &str, receipt: bool, at: &str) -> Machine {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("au-daemon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (home, bin) = (root.join("home"), root.join("bin"));
    let run = PathBuf::from(format!("/tmp/gruntas-au-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&run);
    for d in [&home.join(".gruntas"), &bin, &run] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    install(&bin, installed);
    if receipt {
        state::modify(&bin, |s| {
            s.receipt = Some(Receipt {
                by: Installer::Installer,
                version: installed.into(),
                at: at.into(),
                ..Receipt::default()
            });
            ((), true)
        })
        .unwrap();
    }
    let releases = Releases::new(&root.join("releases"));
    releases.clock(at);
    Machine {
        root,
        home,
        bin,
        run,
        releases,
        path: "/usr/bin:/bin".into(),
        pids: Default::default(),
        children: Default::default(),
    }
}

/// Release `version`'s binaries in `bin`: the stamped `gruntas`, linked,
/// and a `gruntas-mcp` that says the version.
pub fn install(bin: &Path, version: &str) {
    let gruntas = bin.join("gruntas");
    let _ = std::fs::remove_file(&gruntas);
    std::fs::hard_link(stamped(version), &gruntas)
        .or_else(|_| std::fs::copy(stamped(version), &gruntas).map(drop))
        .unwrap();
    std::fs::write(
        bin.join("gruntas-mcp"),
        format!("#!/bin/sh\necho {version}\n"),
    )
    .unwrap();
    std::fs::set_permissions(
        bin.join("gruntas-mcp"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

/// A release whose binaries are small scripts: what staging needs, without
/// a debug build's size.
pub fn small(releases: &Releases, version: &str, published_at: &str, security: bool) {
    let script = format!("#!/bin/sh\necho {version}\n").into_bytes();
    releases.publish(
        version,
        published_at,
        security,
        vec![
            ("gruntas".into(), script.clone(), 0o755),
            ("gruntas-mcp".into(), script, 0o755),
        ],
    );
}

impl Machine {
    /// The variables every gruntas of this machine runs with.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = vec![
            ("HOME".into(), self.home.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), self.run.display().to_string()),
            ("PATH".into(), self.path.clone()),
            ("TZ".into(), "UTC".into()),
            ("GRUNTAS_TEST_POWER".into(), "ac".into()),
            ("GRUNTAS_RELAY_URL".into(), "ws://127.0.0.1:9".into()),
            (
                "GRUNTAS_TAILSCALE_SOCKET".into(),
                self.run.join("no-tailscaled.sock").display().to_string(),
            ),
        ];
        env.extend(
            self.releases
                .env()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v)),
        );
        env
    }

    /// `<bin>/gruntas host serve` with `extra` variables (a run mode's),
    /// its output in `serve.log`.
    pub fn serve(&self, extra: &[(&str, &str)]) -> Child {
        self.serve_from(&self.bin.join("gruntas"), extra)
    }

    /// `serve`, the daemon left to run until the test ends.
    pub fn start(&self, extra: &[(&str, &str)]) {
        let child = self.serve(extra);
        self.children.borrow_mut().push(child);
    }

    /// `serve_from`, the daemon left to run until the test ends.
    pub fn start_from(&self, exe: &Path, extra: &[(&str, &str)]) {
        let child = self.serve_from(exe, extra);
        self.children.borrow_mut().push(child);
    }

    pub fn serve_from(&self, exe: &Path, extra: &[(&str, &str)]) -> Child {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("serve.log"))
            .unwrap();
        let mut c = Command::new(exe);
        c.args(["host", "serve"])
            .env_clear()
            .envs(self.env())
            .envs(extra.iter().copied())
            .current_dir(&self.home);
        let child = c
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.pids.borrow_mut().push(child.id());
        child
    }

    /// A gruntas command run by this test build, as a client.
    pub fn client(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(args)
            .env_clear()
            .envs(self.env())
            .current_dir(&self.home)
            .output()
            .unwrap()
    }

    /// What the daemons said: the first's stderr, and `host.log`, where a
    /// daemon spawned again writes.
    pub fn log(&self) -> String {
        let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
        format!(
            "{}{}",
            read(self.root.join("serve.log")),
            read(self.home.join(".gruntas/host.log"))
        )
    }

    pub fn record(&self) -> BinaryState {
        state::read(&self.bin).unwrap()
    }

    pub fn home_record(&self) -> HomeState {
        home::read(&home::path(&self.home.join(".gruntas")))
    }

    pub fn set_home_record(&self, edit: impl FnOnce(&mut HomeState)) {
        home::update(&home::path(&self.home.join(".gruntas")), edit).unwrap();
    }

    pub fn config(&self, json: &str) {
        std::fs::write(self.home.join(".gruntas/config.json"), json).unwrap();
    }

    /// Waits up to `secs` seconds for `done`, failing with the log.
    pub fn wait(&self, what: &str, secs: u64, done: impl Fn(&Machine) -> bool) {
        let until = Instant::now() + Duration::from_secs(secs);
        while !done(self) {
            assert!(
                Instant::now() < until,
                "{what} never happened:\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Waits for the log to say `line`.
    pub fn said(&self, line: &str, secs: u64) {
        self.wait(&format!("the log saying {line:?}"), secs, |m| {
            m.log().contains(line)
        });
    }

    /// The version of `<bin>/gruntas`.
    pub fn live_version(&self) -> String {
        let out = Command::new(self.bin.join("gruntas"))
            .arg("--version")
            .env_clear()
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The daemon answering on this machine's socket now, as it says
    /// itself: its version, process id and mode. None when none answers.
    pub fn status(&self) -> Option<gruntas_harness::protocol::HostStatus> {
        let env = self.env();
        let get = move |k: &str| {
            env.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        gruntas_harness::daemon::status(&get, "dev").ok().flatten()
    }

    pub fn daemon_pid(&self) -> Option<u32> {
        self.status().map(|s| s.pid)
    }
}

/// `child`'s exit code once it exits, within `secs` seconds.
pub fn exited(child: &mut Child, secs: u64, m: &Machine) -> Option<i32> {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        assert!(
            Instant::now() < until,
            "the daemon never exited:\n{}",
            m.log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
