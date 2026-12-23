//! AU10: auto-upgrade end to end, every part of it together on one
//! machine (R-AUP-1 to R-AUP-20): a release's daemon, detached as it runs
//! where there is no systemd, with gruntas's receipt, over the fixture
//! releases and the injected clock, with fake harness CLIs that took the
//! plugin from GitHub and npm before this build.
//!
//! It stages a soaked release and leaves the live binaries alone, restarts
//! onto it upgrade-idle inside the window with the plugins, and is shown
//! by `gruntas server status` and in the changes feed. A broken release is
//! then rolled back and skipped, a second one pauses, and `gruntas upgrade`
//! resumes it.
//!
//! The changes feed is derived here as the board's publisher derives it
//! (`upgrades::Source::seen` into `changes::Watch`), from the records the
//! daemon wrote, at each step: the publisher runs only on a machine signed
//! in to sync, which a test home is not. `gruntas machines` shows another
//! machine's state from its announcement, which `upgrades::Source::read`
//! makes as `gruntas server status` shows it (sync_cli's `r_host_3` carries
//! it through a real announcement).

use super::daemon::{Machine, exited, machine};
use super::fixture;
use gruntas_api::autoupgrade::Mode;
use gruntas_api::autoupgrade::policy::{self, Held};
use gruntas_api::autoupgrade::seams::{DirSource, FileClock, Seams, Verdict};
use gruntas_api::autoupgrade::state::HaltKind;
use gruntas_client::host_command::{MACHINE_SESSION, UpgradeEvent};
use gruntas_harness::daemon::upgrade::{Options, RunMode};
use gruntas_harness::plugins;
use gruntas_harness::sync::god::changes;
use gruntas_harness::sync::upgrades::Source;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The nights, inside the default window, 03:00-06:00 (the machine's `TZ`
/// is UTC), and the days between, outside it: a release is checked for and
/// staged at noon, and restarted onto the next night.
const NIGHT_1: &str = "2099-02-01T03:00:00Z";
const NOON_1: &str = "2099-02-01T12:00:00Z";
const NIGHT_2: &str = "2099-02-02T03:00:00Z";
const NOON_2: &str = "2099-02-02T12:00:00Z";
const NIGHT_3: &str = "2099-02-03T03:00:00Z";
const NOON_3: &str = "2099-02-03T12:00:00Z";
/// Every release here is long past its soak by the first night.
const LONG_AGO: &str = "2099-01-20T00:00:00Z";

#[test]
fn r_aup_auto_upgrade_end_to_end_on_a_detached_daemon() {
    let mut m = machine("e2e", "2099.1.2", true, NIGHT_1);
    let harnesses = fake_harnesses(&m);
    m.path = format!("{}:/usr/bin:/bin", harnesses.display());
    let mut feed = Feed::new(&m);
    upgrades_in_the_window(&m, &mut feed, &harnesses);
    a_broken_release_rolls_back(&m, &mut feed, &harnesses);
    a_second_pauses(&m, &mut feed, &harnesses);
    upgrade_resumes(&m, &mut feed);
}

/// A soaked release staged, the live binaries left alone, and restarted
/// onto upgrade-idle inside the window, the plugins with it.
fn upgrades_in_the_window(m: &Machine, feed: &mut Feed, harnesses: &Path) {
    use UpgradeEvent::*;
    let gruntas_home = m.home.join(".gruntas");
    m.releases.healthy("2099.1.3", LONG_AGO, false);
    m.releases.with_plugins("2099.1.3");
    let live = (sha(&m.bin.join("gruntas")), sha(&m.bin.join("gruntas-mcp")));

    // A detached daemon: the service's variables with no service manager,
    // as WSL without systemd runs it. Its first start, of the version the
    // installer put in, is a trial it watches itself; it checks at once.
    let mut d = m.serve(&[("GRUNTAS_HOST_IDLE", "0"), ("GRUNTAS_HOST_SERVICE", "1")]);
    m.said("listening on", 60);
    feed.look(m, "2099.1.2");
    m.wait("2099.1.3 staged", 60, |m| {
        m.record().staged.is_some_and(|s| s.version == "2099.1.3")
    });
    assert_eq!(
        (sha(&m.bin.join("gruntas")), sha(&m.bin.join("gruntas-mcp"))),
        live,
        "staging leaves the live binaries alone"
    );
    assert_eq!(m.live_version(), "2099.1.2");
    assert_eq!(plugins::placed(&gruntas_home), None, "nor the plugins");
    let shown = status(m);
    assert_eq!(
        (shown["state"].as_str(), shown["staged"].as_str()),
        (Some("on"), Some("2099.1.3")),
        "{shown}"
    );
    feed.look(m, "2099.1.2");

    // Confirmed at 5 minutes: the version a rollback restores.
    m.releases.clock("2099-02-01T03:05:00Z");
    m.wait("2099.1.2 confirmed", 60, |m| {
        m.record().trial.is_none()
            && m.record()
                .confirmed
                .is_some_and(|c| c.version == "2099.1.2")
    });

    // Upgrade-idle inside the window, it swaps both binaries and the
    // plugins in, and comes back detached on the new binary.
    let first = d.id();
    // The clock stays put from the swap on, so the trial it begins is not
    // over before it is looked at.
    steps(m, "2099-02-01T03:05:00Z", "the swap", |m| {
        m.log().contains("auto-upgrade: swapped in 2099.1.3")
    });
    assert_eq!(exited(&mut d, 60, m), Some(0), "{}", m.log());
    assert!(m.log().contains("auto-upgrade: swapped in 2099.1.3 (idle inside the window), restarting as a detached daemon"), "{}", m.log());
    m.said("gruntas server 2099.1.3 listening on", 60);
    let back = m.status().expect("the daemon is back");
    assert_eq!(
        (
            back.gruntas_version.as_str(),
            back.mode.as_deref(),
            back.idle_exit_ms
        ),
        ("2099.1.3", Some("service"), None),
        "{}",
        m.log()
    );
    assert_ne!(back.pid, first);
    assert_eq!(m.live_version(), "2099.1.3");
    assert_eq!(
        plugins::placed(&gruntas_home).as_deref(),
        Some("2099.1.3"),
        "the plugins move with the binaries"
    );
    assert_eq!(
        [copy(harnesses, "claude"), copy(harnesses, "codex")],
        ["2099.1.3", "2099.1.3"],
        "each harness took them from the local source"
    );
    let trial = m.record().trial.expect("2099.1.3 is on trial");
    assert_eq!(trial.version, "2099.1.3");
    feed.restarted();
    feed.look(m, "2099.1.3");
    let started: jiff::Timestamp = trial.started_at.parse().unwrap();
    m.releases
        .clock(&(started + jiff::SignedDuration::from_mins(5)).to_string());
    m.wait("2099.1.3 confirmed", 60, |m| {
        m.record().trial.is_none()
            && m.record()
                .confirmed
                .is_some_and(|c| c.version == "2099.1.3")
    });
    assert!(
        m.record().confirmed.unwrap().plugins.is_some(),
        "its plugins are kept with it, for a rollback: {:#?}",
        m.record()
    );
    assert_eq!(
        feed.since(NIGHT_1),
        [(Staged, "2099.1.3"), (Restarted, "2099.1.3")].map(event)
    );
}

/// A broken release: staged at noon, swapped in the next night, fails its
/// first start, and is rolled back with its plugins and skipped.
fn a_broken_release_rolls_back(m: &Machine, feed: &mut Feed, harnesses: &Path) {
    use UpgradeEvent::*;
    broken(m, "2099.1.4");
    m.releases.clock(NOON_1);
    m.wait("2099.1.4 staged", 60, |m| {
        m.record().staged.is_some_and(|s| s.version == "2099.1.4")
    });
    feed.look(m, "2099.1.3");
    steps(m, NIGHT_2, "2099.1.4 rolled back", |m| {
        m.record().skipped.contains(&"2099.1.4".to_string()) && m.record().trial.is_none()
    });
    let s = m.record();
    assert_eq!(
        (
            s.failures,
            s.halt.is_none(),
            s.failure.as_ref().map(|f| f.version.as_str())
        ),
        (1, true, Some("2099.1.4")),
        "{s:#?}"
    );
    back_on(m, "2099.1.3", harnesses);
    feed.restarted();
    feed.look(m, "2099.1.3");
    assert_eq!(
        feed.since(NOON_1),
        [(Staged, "2099.1.4"), (RolledBack, "2099.1.4")].map(event)
    );
}

/// A second broken release in a row: rolled back, and auto-upgrade paused
/// with the reason, so nothing more is staged.
fn a_second_pauses(m: &Machine, feed: &mut Feed, harnesses: &Path) {
    use UpgradeEvent::*;
    broken(m, "2099.1.5");
    m.releases.clock(NOON_2);
    m.wait("2099.1.5 staged", 60, |m| {
        m.record().staged.is_some_and(|s| s.version == "2099.1.5")
    });
    feed.look(m, "2099.1.3");
    steps(m, NIGHT_3, "the pause", |m| m.record().halt.is_some());
    let s = m.record();
    let halt = s.halt.clone().unwrap();
    assert_eq!(
        (halt.kind, s.failures, s.skipped.clone()),
        (
            HaltKind::Paused,
            2,
            vec!["2099.1.4".to_string(), "2099.1.5".to_string()]
        ),
        "{s:#?}"
    );
    assert!(matches!(
        policy::may_stage(&s, Mode::On),
        Err(Held::Paused(_))
    ));
    back_on(m, "2099.1.3", harnesses);
    let shown = status(m);
    assert_eq!(shown["state"].as_str(), Some("paused"), "{shown}");
    let human = m.run(&["server", "status", "--format", "human"]);
    let flat = human.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("paused: 2099.1.5 failed its first start")
            && flat.contains("until gruntas upgrade runs"),
        "{human}"
    );
    feed.restarted();
    feed.look(m, "2099.1.3");
    assert_eq!(
        feed.since(NOON_2),
        [
            (Staged, "2099.1.5"),
            (RolledBack, "2099.1.5"),
            (Paused, "2099.1.5")
        ]
        .map(event)
    );
}

/// The broken releases pulled, a person's `gruntas upgrade` finds nothing
/// newer and resumes auto-upgrade; the daemon then stages the next release
/// at its next check.
fn upgrade_resumes(m: &Machine, feed: &mut Feed) {
    m.releases.pull("2099.1.4");
    m.releases.pull("2099.1.5");
    let said = m.run(&["upgrade", "--json"]);
    let s = m.record();
    assert!(
        s.halt.is_none() && s.skipped.is_empty() && s.failures == 0,
        "{said}\n{s:#?}"
    );
    assert!(said.contains("resumed"), "{said}");
    m.releases.healthy("2099.1.6", LONG_AGO, false);
    m.releases.clock(NOON_3);
    m.wait("2099.1.6 staged", 60, |m| {
        m.record().staged.is_some_and(|s| s.version == "2099.1.6")
    });
    assert_eq!(status(m)["state"].as_str(), Some("on"));
    feed.look(m, "2099.1.3");
    assert_eq!(
        feed.since(NOON_3),
        [(UpgradeEvent::Staged, "2099.1.6")].map(event)
    );
}

fn event((e, v): (UpgradeEvent, &str)) -> (UpgradeEvent, String) {
    (e, v.to_string())
}

/// Release `version` whose binaries exit at once, long published, with its
/// own plugins.
fn broken(m: &Machine, version: &str) {
    m.releases.broken(version, LONG_AGO);
    m.releases.with_plugins(version);
}

/// After a rollback: the last confirmed `version`'s binaries live again,
/// its daemon started again detached, as its `@reboot` line starts it, and
/// its plugins back in place and in each harness.
fn back_on(m: &Machine, version: &str, harnesses: &Path) {
    let confirmed = m.record().confirmed.unwrap();
    assert_eq!(confirmed.version, version);
    assert_eq!(
        sha(&m.bin.join("gruntas")),
        confirmed
            .files
            .iter()
            .find(|k| k.name == "gruntas")
            .unwrap()
            .sha256,
        "the confirmed copy is the live one"
    );
    assert_eq!(m.live_version(), version);
    m.said("auto-upgrade: started the daemon again (detached)", 60);
    m.wait("the daemon back on the last confirmed version", 60, |m| {
        m.status()
            .is_some_and(|s| s.gruntas_version == version && s.mode.as_deref() == Some("service"))
    });
    m.wait("its plugins back", 60, |m| {
        plugins::placed(&m.home.join(".gruntas")).as_deref() == Some(version)
            && copy(harnesses, "claude") == version
    });
}

/// Moves the clock on eleven minutes every two seconds from `from`, at
/// most fifteen times, until `done` holds: the quiet starts at the sweep
/// after the last client let go, whenever that was, and a trial fails 30
/// seconds into it by this clock. `done` is asked before each move too, so
/// the clock stays where it was once it holds.
fn steps(m: &Machine, from: &str, what: &str, done: impl Fn(&Machine) -> bool) {
    let mut at: jiff::Timestamp = from.parse().unwrap();
    for _ in 0..15 {
        if done(m) {
            return;
        }
        at += jiff::SignedDuration::from_mins(11);
        m.releases.clock(&at.to_string());
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && !done(m) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    m.wait(what, 60, |m| done(m));
}

/// The fake harness CLIs (tests/fixtures/plugins) in a directory of their
/// own, each with the plugin from GitHub or npm, as before this build.
fn fake_harnesses(m: &Machine) -> PathBuf {
    let dir = m.root.join("harnesses");
    std::fs::create_dir_all(&dir).unwrap();
    for h in ["claude", "codex", "pi"] {
        std::os::unix::fs::symlink(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/plugins")
                .join(h),
            dir.join(h),
        )
        .unwrap();
    }
    for h in ["claude", "codex"] {
        std::fs::create_dir_all(dir.join(format!("{h}-state"))).unwrap();
        std::fs::write(
            dir.join(format!("{h}-state/marketplace")),
            "gruntas/gruntas",
        )
        .unwrap();
        std::fs::write(dir.join(format!("{h}-state/installed")), "github\n").unwrap();
    }
    std::fs::create_dir_all(dir.join("pi-state")).unwrap();
    std::fs::write(dir.join("pi-state/packages"), "npm:@gruntas/pi\n").unwrap();
    dir
}

/// The copy of the plugin fake harness `h` installed last: the version its
/// source said.
fn copy(harnesses: &Path, h: &str) -> String {
    std::fs::read_to_string(harnesses.join(format!("{h}-state/installed")))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn sha(path: &Path) -> String {
    fixture::sha256(&std::fs::read(path).unwrap())
}

/// This machine's auto-upgrade as `gruntas server status --format json`
/// shows it, from the live binary.
fn status(m: &Machine) -> Value {
    let out = m.run(&["server", "status", "--format", "json"]);
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    v["data"]["autoUpgrade"].clone()
}

impl Machine {
    /// The live `gruntas` with `args`, as a person runs it here: what it
    /// printed.
    fn run(&self, args: &[&str]) -> String {
        let out: Output = Command::new(self.bin.join("gruntas"))
            .args(args)
            .env_clear()
            .envs(self.env())
            .current_dir(&self.home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }
}

/// The machine's changes feed, as the board's publisher keeps it: a watch
/// over the record, a new one each time the daemon is a new process.
struct Feed {
    dir: PathBuf,
    watch: changes::Watch,
}

impl Feed {
    fn new(m: &Machine) -> Feed {
        let dir = m.root.join("changes");
        std::fs::create_dir_all(&dir).unwrap();
        Feed {
            dir,
            watch: changes::Watch::default(),
        }
    }

    /// The publisher's look at the record, its daemon running `running`.
    fn look(&mut self, m: &Machine, running: &str) {
        let clock = FileClock(m.releases.dir.join("clock"));
        let now = gruntas_api::autoupgrade::seams::Clock::now(&clock);
        let seams = Seams {
            source: Arc::new(DirSource(m.releases.dir.clone())),
            verifier: Arc::new(Verdict::Accept),
            clock: Arc::new(clock),
            version: running.into(),
        };
        let source = Source {
            opts: Options {
                exe: m.bin.join("gruntas"),
                home: m.home.join(".gruntas"),
                seams,
                supported: Ok(()),
            },
            mode: RunMode::Detached,
        };
        self.watch
            .observe_with(&self.dir, &[], source.seen().as_ref(), now);
    }

    /// The daemon is a new process: its publisher starts from the log.
    fn restarted(&mut self) {
        self.watch = changes::Watch::default();
    }

    /// The machine's auto-upgrade events in the log since `at`, in order:
    /// the log keeps a day of them.
    fn since(&self, at: &str) -> Vec<(UpgradeEvent, String)> {
        let all = changes::since_in(&self.dir, at).changes;
        assert!(all.iter().all(|c| c.session == MACHINE_SESSION), "{all:#?}");
        all.iter()
            .filter_map(|c| c.upgrade.as_ref())
            .map(|u| (u.event, u.version.clone()))
            .collect()
    }
}
