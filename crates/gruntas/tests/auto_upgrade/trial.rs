//! AU07: every new version's first start is a trial, and a failed one is
//! rolled back (R-AUP-12, R-AUP-13, R-AUP-14, R-AUP-15, R-AUP-20).
//!
//! Each test is a machine of its own (`Machine`): a binary directory with
//! gruntas's receipt and a last confirmed version (2099.1.1, this test
//! build stamped with it) kept beside the live binaries, a home, and the
//! clock every gruntas it runs reads. A swap is played as the restart step
//! plays it: the new binaries renamed over the live ones, and, where the
//! new version could not record its own trial, the trial recorded for it
//! (`trial::begin`) before it starts.

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::Mode;
use gruntas_api::autoupgrade::policy::{self, Held};
use gruntas_api::autoupgrade::seams::{DirSource, FileClock, Seams, Verdict};
use gruntas_api::autoupgrade::state::{
    self, Binaries, BinaryState, HaltKind, Installer, Kept, Receipt,
};
use gruntas_harness::daemon::upgrade::trial::{self, Begun, Start};
use gruntas_harness::daemon::upgrade::{Options, RunMode};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const OLD: &str = "2099.1.1";
const T0: &str = "2099-01-05T03:10:00Z";
/// The last confirmed version's live binaries' SHA-256, and how long a
/// test waits for what a watcher does.
const WAIT: Duration = Duration::from_secs(60);

/// This test build stamped with `version`, written once for the build in
/// the target's scratch directory, and its SHA-256: a debug build is
/// hundreds of megabytes, which each machine writing again would take
/// seconds and memory over.
fn stamped(version: &str) -> (PathBuf, String) {
    let bin = super::daemon::stamped(version);
    let sum = bin.with_file_name("sha256");
    fixture::once(&sum, |tmp| {
        std::fs::write(tmp, fixture::sha256(&std::fs::read(&bin).unwrap())).unwrap()
    });
    (bin, std::fs::read_to_string(&sum).unwrap())
}

/// A fixture `gruntas-mcp`: a script that says its version.
fn mcp(version: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho {version}\n").into_bytes()
}

/// A broken release's binaries: they exit at once with 3.
const BROKEN: &[u8] = b"#!/bin/sh\nexit 3\n";

/// One machine: its binaries (`bin`), its home (`home`, the user's home
/// directory, gruntas's beneath it), its runtime directory (`run`, short,
/// for the socket's path) and its release source and clock.
struct Machine {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
    releases: Releases,
    /// The `PATH` its gruntas runs with.
    path: String,
    /// The daemons this test started itself, reaped as they end.
    daemons: Vec<Child>,
}

impl Machine {
    /// A machine whose live binaries are the last confirmed version, `OLD`,
    /// kept beside them as `.gruntas.confirmed` and `.gruntas-mcp.confirmed`
    /// (hard links, as a swap keeps them), with the receipt; the clock at
    /// `T0`.
    fn new(name: &str) -> Machine {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("au07")
            .join(format!("{name}-{}", std::process::id()));
        let run = PathBuf::from("/tmp").join(format!("gruntas-au07-{name}-{}", std::process::id()));
        for d in [&root, &run] {
            let _ = std::fs::remove_dir_all(d);
        }
        let bin = root.join("bin");
        for d in [&bin, &root.join("home/.gruntas"), &run] {
            std::fs::create_dir_all(d).unwrap();
        }
        let releases = Releases::new(&root.join("releases"));
        releases.clock(T0);
        let m = Machine {
            root,
            run,
            bin,
            releases,
            path: std::env::var("PATH").unwrap_or_default(),
            daemons: Vec::new(),
        };
        m.put(OLD, true);
        let (_, sha) = stamped(OLD);
        std::fs::hard_link(m.bin.join("gruntas"), m.bin.join(".gruntas.confirmed")).unwrap();
        std::fs::hard_link(
            m.bin.join("gruntas-mcp"),
            m.bin.join(".gruntas-mcp.confirmed"),
        )
        .unwrap();
        let kept = |name: &str, sha256: String| Kept {
            name: name.into(),
            path: format!(".{name}.confirmed"),
            sha256,
            ..Kept::default()
        };
        let confirmed = Binaries {
            version: OLD.into(),
            files: vec![
                kept("gruntas", sha),
                kept("gruntas-mcp", fixture::sha256(&mcp(OLD))),
            ],
            ..Binaries::default()
        };
        state::modify(&m.bin, |s| {
            s.receipt = Some(Receipt {
                by: Installer::Installer,
                version: OLD.into(),
                at: T0.into(),
                ..Receipt::default()
            });
            s.confirmed = Some(confirmed);
            ((), true)
        })
        .unwrap();
        m
    }

    /// Release `version`'s binaries renamed over the live ones, as a swap
    /// puts them: this build stamped with it when `healthy`, else ones that
    /// exit at once.
    fn put(&self, version: &str, healthy: bool) {
        let tmp = self.bin.join(".gruntas.incoming");
        let _ = std::fs::remove_file(&tmp);
        if healthy {
            std::fs::hard_link(stamped(version).0, &tmp).unwrap();
        } else {
            std::fs::write(&tmp, BROKEN).unwrap();
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::rename(&tmp, self.bin.join("gruntas")).unwrap();
        std::fs::write(
            &tmp,
            if healthy {
                mcp(version)
            } else {
                BROKEN.to_vec()
            },
        )
        .unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, self.bin.join("gruntas-mcp")).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.root.join("home/.gruntas")
    }

    /// The variables every gruntas on this machine runs with.
    fn vars(&self) -> Vec<(String, String)> {
        let mut v = vec![
            (
                "HOME".to_string(),
                self.root.join("home").display().to_string(),
            ),
            (
                "XDG_RUNTIME_DIR".to_string(),
                self.run.display().to_string(),
            ),
            ("PATH".to_string(), self.path.clone()),
            ("GRUNTAS_TEST_POWER".to_string(), "ac".to_string()),
        ];
        v.extend(
            self.releases
                .env()
                .into_iter()
                .map(|(k, x)| (k.to_string(), x)),
        );
        v
    }

    fn env(&self) -> impl Fn(&str) -> String + '_ {
        let vars = self.vars();
        move |k| {
            vars.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        }
    }

    /// The live `gruntas`, `args`, with this machine's variables alone.
    fn gruntas(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.bin.join("gruntas"));
        c.args(args)
            .env_clear()
            .envs(self.vars())
            .current_dir(&self.root)
            .stdin(Stdio::null());
        c
    }

    /// The live `gruntas host serve`, started as a plugin hook or `ensure`
    /// starts it, with `vars` too.
    fn serve(&mut self, vars: &[(&str, &str)]) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("serve.log"))
            .unwrap();
        let c = self
            .gruntas(&["host", "serve"])
            .envs(vars.iter().copied())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemons.push(c);
    }

    /// The record beside the binaries.
    fn record(&self) -> BinaryState {
        state::read(&self.bin).unwrap()
    }

    /// The record once `want` holds of it, within `WAIT`.
    fn until(&self, what: &str, want: impl Fn(&BinaryState) -> bool) -> BinaryState {
        let deadline = Instant::now() + WAIT;
        loop {
            let s = self.record();
            if want(&s) {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "never {what}: {s:#?}\n{}",
                self.logs()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The version the daemon answers on, once one answers, within `WAIT`.
    fn answers(&self) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Ok(Some(s)) = gruntas_harness::daemon::status(&self.env(), "dev") {
                return s.gruntas_version;
            }
            assert!(
                Instant::now() < deadline,
                "no daemon answered\n{}",
                self.logs()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The daemon stopped, when one runs.
    fn stop(&mut self) {
        let _ = gruntas_harness::daemon::stop(&self.env(), "dev", true);
        for c in &mut self.daemons {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.daemons.clear();
    }

    /// The trial of `version` recorded as the restart step records it for
    /// the release it swapped in, before the daemon comes back in `mode`.
    fn begin(&self, version: &str, mode: RunMode) -> Result<Begun, String> {
        let seams = Seams {
            source: Arc::new(DirSource(self.releases.dir.clone())),
            verifier: Arc::new(Verdict::Accept),
            clock: Arc::new(FileClock(self.releases.dir.join("clock"))),
            version: OLD.into(),
        };
        let opts = Options {
            exe: self.bin.join("gruntas"),
            home: self.home(),
            seams,
            supported: Ok(()),
        };
        trial::begin(
            &opts,
            &Start {
                version: version.into(),
                mode,
                daemon: None,
                start: false,
            },
            &self.env(),
        )
    }

    /// The live `gruntas`'s SHA-256.
    fn live(&self) -> String {
        fixture::sha256(&std::fs::read(self.bin.join("gruntas")).unwrap())
    }

    /// The clock moved `secs` past `T0`.
    fn at(&self, secs: i64) {
        let t: jiff::Timestamp = T0.parse().unwrap();
        self.releases
            .clock(&(t + jiff::SignedDuration::from_secs(secs)).to_string());
    }

    fn logs(&self) -> String {
        let read = |p: PathBuf| {
            std::fs::read_to_string(&p)
                .map(|s| format!("{}:\n{s}\n", p.display()))
                .unwrap_or_default()
        };
        read(self.home().join("host.log")) + &read(self.root.join("serve.log"))
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.stop();
        // A watcher still running finds its record gone, and ends.
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// A trial of `version` running, its watcher there, its daemon listening.
fn watched(m: &Machine, version: &str) -> BinaryState {
    let s = m.until(&format!("put {version} on trial with its watcher"), |s| {
        s.trial
            .as_ref()
            .is_some_and(|t| t.version == version && t.watcher.is_some())
    });
    assert_eq!(m.answers(), version);
    s
}

/// R-AUP-12: a version that runs is confirmed once it has run 5 minutes by
/// the clock, and not a second sooner: it is then the last confirmed
/// version, kept by its SHA-256, and the failures in a row are 0 again.
#[test]
fn r_aup_12_a_healthy_release_is_confirmed_after_five_minutes() {
    let mut m = Machine::new("healthy");
    state::modify(&m.bin, |s| {
        s.failures = 1;
        ((), true)
    })
    .unwrap();
    m.put("2099.1.2", true);
    m.serve(&[]);
    let s = watched(&m, "2099.1.2");
    let t = s.trial.unwrap();
    assert_eq!(
        (t.started_at.as_str(), t.home, t.mode.as_deref()),
        (T0, m.home().display().to_string(), Some("on_demand"))
    );
    m.at(299);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        m.record().confirmed.unwrap().version,
        OLD,
        "not confirmed before 5 minutes"
    );
    m.at(300);
    let s = m.until("confirm 2099.1.2", |s| s.trial.is_none());
    let confirmed = s.confirmed.unwrap();
    assert_eq!((confirmed.version.as_str(), s.failures), ("2099.1.2", 0));
    let gruntas = confirmed
        .files
        .iter()
        .find(|k| k.name == "gruntas")
        .unwrap();
    assert_eq!(
        (gruntas.path.as_str(), gruntas.sha256.as_str()),
        (".gruntas.confirmed", stamped("2099.1.2").1.as_str())
    );
    assert_eq!(
        fixture::sha256(&std::fs::read(m.bin.join(".gruntas.confirmed")).unwrap()),
        gruntas.sha256
    );
    assert_eq!(m.answers(), "2099.1.2", "the daemon runs on");
}

/// R-AUP-12: a daemon on trial that exits on purpose (here its idle exit)
/// writes the deliberate-exit mark first, and its watcher takes it for no
/// failure: nothing is rolled back or skipped, and the trial is cleared
/// for the next start.
#[test]
fn r_aup_12_a_deliberate_exit_during_the_trial_is_no_failure() {
    let mut m = Machine::new("deliberate");
    m.put("2099.1.2", true);
    m.serve(&[("GRUNTAS_HOST_IDLE", "2")]);
    watched(&m, "2099.1.2");
    m.at(60);
    let s = m.until("end the trial on the idle exit", |s| s.trial.is_none());
    assert!(
        m.daemons[0].wait().unwrap().success(),
        "it exited idle\n{}",
        m.logs()
    );
    assert_eq!(
        (
            s.skipped.len(),
            s.failures,
            s.halt.is_none(),
            s.confirmed.unwrap().version.as_str()
        ),
        (0, 0, true, OLD)
    );
    assert_eq!(m.live(), stamped("2099.1.2").1, "nothing rolled back");
}

/// R-AUP-12: a daemon that opened its socket and is gone a minute later
/// with no deliberate-exit mark failed its trial: it is rolled back.
#[test]
fn r_aup_12_a_daemon_gone_within_five_minutes_without_the_mark_fails() {
    let mut m = Machine::new("gone");
    m.put("2099.1.2", true);
    m.serve(&[]);
    watched(&m, "2099.1.2");
    m.at(60);
    m.daemons[0].kill().unwrap();
    m.daemons[0].wait().unwrap();
    let s = m.until("roll 2099.1.2 back", |s| s.trial.is_none());
    assert_eq!((s.skipped, s.failures), (vec!["2099.1.2".to_string()], 1));
    assert_eq!(m.live(), stamped(OLD).1);
    assert_eq!(
        m.answers(),
        OLD,
        "started again on the last confirmed version"
    );
}

/// How a broken release's first start was made.
#[derive(Debug, Clone, Copy)]
enum Starter {
    /// A CLI command that starts a missing daemon (`ensure`).
    Ensure,
    /// A plugin hook, which spawns `gruntas host serve`.
    Hook,
    /// The detached daemon's re-spawn, with the `@reboot` line's
    /// arguments.
    Detached,
}

/// R-AUP-13: a release whose binaries exit at once never opens its socket;
/// 30 seconds into its trial by the clock, the watcher restores the last
/// confirmed binaries, skips the release, and starts the daemon again in
/// its mode — whoever made the first start — and it answers on the old
/// version.
#[test]
fn r_aup_13_a_broken_release_rolls_back_and_is_skipped() {
    for starter in [Starter::Ensure, Starter::Hook, Starter::Detached] {
        let m = Machine::new(&format!("broken-{starter:?}").to_lowercase());
        m.put("2099.1.3", false);
        let mode = if matches!(starter, Starter::Detached) {
            RunMode::Detached
        } else {
            RunMode::OnDemand
        };
        assert_eq!(m.begin("2099.1.3", mode), Ok(Begun::Watching(T0.into())));
        let status = match starter {
            Starter::Ensure => {
                m.gruntas(&["-p", "--daemon", "hello"])
                    .output()
                    .unwrap()
                    .status
            }
            Starter::Hook => {
                m.gruntas(&["hook", "claude", "SessionStart"])
                    .output()
                    .unwrap()
                    .status
            }
            Starter::Detached => {
                let argv =
                    gruntas_harness::daemon::service::detached(&m.bin.join("gruntas"), &m.env());
                Command::new("/usr/bin/env")
                    .args(argv)
                    .env_clear()
                    .envs(m.vars())
                    .output()
                    .unwrap()
                    .status
            }
        };
        assert_eq!(
            status.code(),
            Some(3),
            "{starter:?}: the broken release ran"
        );
        m.until(&format!("{starter:?}: watch the trial"), |s| {
            s.trial.as_ref().is_some_and(|t| t.watcher.is_some())
        });
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            m.record().trial.is_some(),
            "{starter:?}: not failed before 30 seconds by the clock"
        );
        m.at(31);
        let s = m.until(&format!("{starter:?}: roll 2099.1.3 back"), |s| {
            s.trial.is_none()
        });
        assert_eq!(
            (&s.skipped, s.failures, s.halt.is_none()),
            (&vec!["2099.1.3".to_string()], 1, true),
            "{starter:?}"
        );
        assert!(
            s.failure
                .as_ref()
                .is_some_and(|f| f.version == "2099.1.3" && !f.reason.is_empty()),
            "{starter:?}: why it failed, for its rollback event: {:?}",
            s.failure
        );
        assert_eq!(m.live(), stamped(OLD).1, "{starter:?}");
        assert_eq!(
            std::fs::read(m.bin.join("gruntas-mcp")).unwrap(),
            mcp(OLD),
            "{starter:?}"
        );
        assert!(
            m.bin.join(".gruntas.confirmed").exists(),
            "{starter:?}: the kept copy stays"
        );
        assert_eq!(m.answers(), OLD, "{starter:?}");
        let mode = gruntas_harness::daemon::status(&m.env(), "dev")
            .unwrap()
            .unwrap()
            .mode;
        assert_eq!(
            mode.as_deref(),
            Some(if matches!(starter, Starter::Detached) {
                "service"
            } else {
                "on_demand"
            }),
            "{starter:?}: started again in its mode"
        );
        assert!(
            matches!(
                m.begin("2099.1.3", RunMode::OnDemand),
                Ok(Begun::NotNeeded(_))
            ),
            "{starter:?}: a skipped release is not tried again"
        );
    }
}

/// A plugin bundle archive for `version`: each harness's bundle, a file in
/// it that says the version.
fn bundle(version: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let data = version.as_bytes();
    for dir in ["claude-code", "codex", "pi"] {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, format!("{dir}/version"), data)
            .unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

/// R-AUP-13, R-AUP-16: a rollback puts the last confirmed plugin bundles
/// back in place with the binaries.
#[test]
fn r_aup_13_a_rollback_puts_the_last_confirmed_plugins_back() {
    use gruntas_harness::plugins;
    let mut m = Machine::new("plugins");
    // No harness CLI to update: this machine's own `PATH`, empty.
    let nothing = m.root.join("no-harnesses");
    std::fs::create_dir_all(&nothing).unwrap();
    m.path = nothing.display().to_string();
    let old = bundle(OLD);
    std::fs::write(m.bin.join(".gruntas-plugins.confirmed"), &old).unwrap();
    state::modify(&m.bin, |s| {
        s.confirmed.as_mut().unwrap().plugins = Some(Kept {
            name: "plugins".into(),
            path: ".gruntas-plugins.confirmed".into(),
            sha256: fixture::sha256(&old),
            ..Kept::default()
        });
        ((), true)
    })
    .unwrap();
    // The swap: the broken release's bundles in place with its binaries.
    plugins::place_bytes(&m.home(), &bundle("2099.1.3"), "2099.1.3")
        .unwrap()
        .keep();
    m.put("2099.1.3", false);
    assert_eq!(
        m.begin("2099.1.3", RunMode::OnDemand),
        Ok(Begun::Watching(T0.into()))
    );
    m.until("watch the trial", |s| {
        s.trial.as_ref().is_some_and(|t| t.watcher.is_some())
    });
    m.at(31);
    m.until("roll 2099.1.3 back", |s| s.trial.is_none());
    assert_eq!(m.answers(), OLD);
    let deadline = Instant::now() + WAIT;
    while plugins::placed(&m.home()).as_deref() != Some(OLD) {
        assert!(
            Instant::now() < deadline,
            "the plugins never came back: {:?}\n{}",
            plugins::placed(&m.home()),
            m.logs()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        std::fs::read_to_string(plugins::current(&m.home()).join("claude-code/version")).unwrap(),
        OLD
    );
}

/// R-AUP-13: a last confirmed copy that no longer matches its SHA-256 is
/// never run: a rollback restores nothing and leaves the machine paused
/// with the reason, and a trial that would be watched from it is refused
/// the same way.
#[test]
fn r_aup_13_a_rollback_refuses_a_last_confirmed_binary_that_does_not_match() {
    let tamper = |m: &Machine| {
        let tmp = m.bin.join(".tampered");
        std::fs::write(&tmp, b"#!/bin/sh\necho not what was confirmed\n").unwrap();
        std::fs::rename(&tmp, m.bin.join(".gruntas.confirmed")).unwrap();
    };
    let m = Machine::new("tampered");
    m.put("2099.1.3", false);
    assert_eq!(
        m.begin("2099.1.3", RunMode::OnDemand),
        Ok(Begun::Watching(T0.into()))
    );
    m.until("watch the trial", |s| {
        s.trial.as_ref().is_some_and(|t| t.watcher.is_some())
    });
    tamper(&m);
    m.at(31);
    let s = m.until("refuse the rollback", |s| s.trial.is_none());
    let halt = s.halt.unwrap();
    assert_eq!(halt.kind, HaltKind::Paused);
    assert!(
        halt.reason.contains("not rolled back")
            && halt.reason.contains("does not match the SHA-256"),
        "{}",
        halt.reason
    );
    assert_eq!(m.live(), fixture::sha256(BROKEN), "nothing restored");

    let m = Machine::new("tampered-early");
    m.put("2099.1.3", false);
    tamper(&m);
    let e = m.begin("2099.1.3", RunMode::OnDemand).unwrap_err();
    assert!(e.contains("does not match the SHA-256"), "{e}");
    let s = m.record();
    assert!(
        s.trial.is_none()
            && s.halt
                .as_ref()
                .is_some_and(|h| h.kind == HaltKind::Paused && h.reason == e),
        "{s:#?}"
    );
}

/// R-AUP-14: a second broken release in a row is rolled back too, and
/// pauses auto-upgrade with the reason: nothing more is staged until a
/// person runs `gruntas upgrade`.
#[test]
fn r_aup_14_a_second_failure_in_a_row_pauses() {
    let m = Machine::new("twice");
    for (i, version) in ["2099.1.3", "2099.1.4"].into_iter().enumerate() {
        let start = 60 * i as i64;
        m.at(start);
        m.put(version, false);
        assert!(matches!(
            m.begin(version, RunMode::OnDemand),
            Ok(Begun::Watching(_))
        ));
        m.until(&format!("watch {version}"), |s| {
            s.trial
                .as_ref()
                .is_some_and(|t| t.version == version && t.watcher.is_some())
        });
        m.at(start + 31);
        m.until(&format!("roll {version} back"), |s| s.trial.is_none());
        assert_eq!(m.answers(), OLD);
        if i == 0 {
            assert!(m.record().halt.is_none(), "one failure does not pause");
            let _ = gruntas_harness::daemon::stop(&m.env(), "dev", true);
        }
    }
    let s = m.record();
    assert_eq!(
        (s.skipped.clone(), s.failures),
        (vec!["2099.1.3".to_string(), "2099.1.4".to_string()], 2)
    );
    let halt = s.halt.clone().unwrap();
    assert!(
        halt.kind == HaltKind::Paused
            && halt.reason.contains("second new version in a row")
            && halt.reason.contains("gruntas upgrade"),
        "{}",
        halt.reason
    );
    assert!(
        matches!(policy::may_stage(&s, Mode::On), Err(Held::Paused(_))),
        "nothing more is staged"
    );
    assert_eq!(m.live(), stamped(OLD).1);
}

/// R-AUP-15: binaries a person put in place, with no swap of auto-upgrade's
/// and nothing recorded, are tried all the same when the daemon first
/// starts on them, however it is started (here `gruntas server start`).
#[test]
fn r_aup_15_binaries_a_person_replaced_are_tried_like_any_other() {
    let m = Machine::new("person");
    // A copy of its own: the live file is a link to the build's stamped
    // one, which writing through it would change.
    std::fs::remove_file(m.bin.join("gruntas")).unwrap();
    std::fs::copy(stamped("2099.1.2").0, m.bin.join("gruntas")).unwrap();
    assert!(
        m.gruntas(&["server", "start"])
            .output()
            .unwrap()
            .status
            .success(),
        "{}",
        m.logs()
    );
    watched(&m, "2099.1.2");
    m.at(300);
    let s = m.until("confirm 2099.1.2", |s| s.trial.is_none());
    assert_eq!(s.confirmed.unwrap().version, "2099.1.2");
}

/// R-AUP-20: two homes whose daemons run from one binary directory share
/// its one record: the second daemon on the new version joins the first's
/// trial rather than starting its own, its exit does not end the other's,
/// and the version confirmed is confirmed for both.
#[test]
fn r_aup_20_two_homes_on_one_binary_directory_agree_on_the_state() {
    let mut m = Machine::new("two-homes");
    m.put("2099.1.2", true);
    m.serve(&[]);
    let first = watched(&m, "2099.1.2").trial.unwrap();
    let other = m.root.join("other/.gruntas");
    std::fs::create_dir_all(&other).unwrap();
    let other_s = other.display().to_string();
    m.serve(&[("GRUNTAS_HOME", &other_s)]);
    let vars = m.vars();
    let other_env = |k: &str| {
        if k == "GRUNTAS_HOME" {
            other_s.clone()
        } else {
            vars.iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        }
    };
    let deadline = Instant::now() + WAIT;
    while !matches!(
        gruntas_harness::daemon::status(&other_env, "dev"),
        Ok(Some(_))
    ) {
        assert!(
            Instant::now() < deadline,
            "the other home's daemon never answered\n{}",
            m.logs()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(m.record().trial.unwrap(), first, "one trial for both homes");
    gruntas_harness::daemon::stop(&other_env, "dev", true).unwrap();
    assert!(
        m.record().trial.unwrap().deliberate_exit.is_none(),
        "the other home's exit is not this one's"
    );
    m.at(300);
    let s = m.until("confirm 2099.1.2", |s| s.trial.is_none());
    assert_eq!(s.confirmed.unwrap().version, "2099.1.2");
}

/// R-ONB2-8, D16: a trial passes only once the new version has announced
/// itself (`server.json`, `gruntas_harness::daemon::state`, written by the
/// new daemon): on a machine that announces, to the stand-in registry
/// (`gruntas_devregistry`), one that runs and never announces is rolled
/// back, and the old one runs, and announces, again. The new release is
/// silent by the debug build's `GRUNTAS_TEST_SILENT_VERSION`, which names
/// it, so the old one, under the same variables, is not.
#[test]
fn r_onb2_8_an_upgrade_whose_new_server_does_not_announce_rolls_back() {
    use gruntas_harness::daemon::state;
    const TOKEN: &str = "krowk_sk_au07_silent_0000000000000000000";
    let registry = gruntas_devregistry::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let mut m = Machine::new("silent");
    let ks = gruntas_client::keystore::Keystore::new(&m.home());
    ks.recover(gruntas_client::e2e::AccountKey::generate())
        .unwrap();
    let mut people = super::device_list::People::default();
    people.enlist(&ks, "silent");
    people.publish(&api, TOKEN);
    let (key, relay, tailscale) = (
        super::device_list::key(TOKEN, "silent"),
        "ws://127.0.0.1:9".to_string(),
        m.run.join("no-tailscaled.sock").display().to_string(),
    );
    let vars = [
        ("GRUNTAS_API_URL", api.as_str()),
        ("GRUNTAS_TOKEN", key.as_str()),
        ("GRUNTAS_RELAY_URL", relay.as_str()),
        ("GRUNTAS_TAILSCALE_SOCKET", tailscale.as_str()),
        (gruntas_harness::sync::announce::SILENT_VERSION, "2099.1.2"),
    ];
    let announced_on = |m: &Machine, version: &str| {
        let deadline = Instant::now() + WAIT;
        loop {
            let s = state::read(&m.home());
            if let Some(s) = s.as_ref().filter(|s| {
                s.version.as_deref() == Some(version)
                    && s.last_announce_ms
                        .zip(s.started_ms)
                        .is_some_and(|(at, since)| at >= since)
            }) {
                return s.clone();
            }
            assert!(
                Instant::now() < deadline,
                "{version} never announced: {s:?}\n{}",
                m.logs()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    // The last confirmed version runs, and announces.
    m.serve(&vars);
    assert_eq!(m.answers(), OLD);
    announced_on(&m, OLD);
    m.stop();
    // The new one runs, and never announces: by the trial's end it failed.
    m.put("2099.1.2", true);
    m.serve(&vars);
    watched(&m, "2099.1.2");
    m.at(300);
    let s = m.until("roll the silent 2099.1.2 back", |s| s.trial.is_none());
    assert_eq!(s.skipped, vec!["2099.1.2".to_string()]);
    assert!(
        s.failure
            .as_ref()
            .is_some_and(|f| f.reason.contains("announce")),
        "{:?}",
        s.failure
    );
    assert_eq!(m.live(), stamped(OLD).1);
    assert_eq!(m.answers(), OLD);
    let after = announced_on(&m, OLD);
    assert!(after.announced, "the old one announces again: {after:?}");
}
