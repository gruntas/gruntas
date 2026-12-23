//! AU09: every machine's auto-upgrade, shown from any machine (R-AUP-17,
//! R-AUP-18, R-AUP-19).
//!
//! A release build of gruntas (a fixture stamped with a release version)
//! over a binary-state record written as the rest of auto-upgrade writes
//! it: `gruntas server status` shows this machine's state, and the changes
//! log derives the machine's events from the record on disk. What `gruntas
//! machines` shows of another machine is held by sync_cli's announced-host
//! test (the field through a real announcement) and synced.rs's lines, the
//! notice by upgrade.rs's (`r_aup_19_…`), and an older machine's
//! announcement by synced.rs's `r_aup_17_an_older_machine_shows_nothing_never_off`.

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::seams::{DirSource, Seams, SystemClock, Verdict};
use gruntas_api::autoupgrade::state::{
    self, Binaries, BinaryState, Failure, Halt, HaltKind, Installer, Kept, Receipt,
};
use gruntas_client::host_command::{MACHINE_SESSION, UpgradeEvent};
use gruntas_harness::daemon::upgrade::{Options, RunMode};
use gruntas_harness::sync::god::changes;
use gruntas_harness::sync::upgrades::Source;
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

struct Machine {
    root: PathBuf,
    /// `XDG_RUNTIME_DIR`: under /tmp, short enough for a unix socket's
    /// path where the temporary directory is long (macOS's is).
    run: PathBuf,
    bin: PathBuf,
    home: PathBuf,
    releases: Releases,
}

impl Machine {
    /// Release `version`'s `gruntas` in a bin directory of its own, with
    /// the installer's receipt beside it.
    fn new(name: &str, version: &str) -> Machine {
        let root = std::env::temp_dir().join(format!("gruntas-au09-{name}-{}", std::process::id()));
        let run = PathBuf::from("/tmp").join(format!("gruntas-au09-{name}-{}", std::process::id()));
        for d in [&root, &run] {
            let _ = std::fs::remove_dir_all(d);
        }
        let m = Machine {
            bin: root.join("bin"),
            home: root.join("gruntas-home"),
            releases: Releases::new(&root.join("releases")),
            root,
            run,
        };
        for d in [
            &m.bin,
            &m.home,
            &m.root.join("user"),
            &m.root.join("tools"),
            &m.run,
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let exe = m.bin.join("gruntas");
        std::fs::write(&exe, fixture::stamped(version)).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        m.record(|s| {
            s.receipt = Some(Receipt {
                by: Installer::Installer,
                version: version.into(),
                at: "2099-01-01T00:00:00Z".into(),
                ..Receipt::default()
            })
        });
        m
    }

    fn record(&self, edit: impl FnOnce(&mut BinaryState)) {
        state::modify(&self.bin, |s| {
            edit(s);
            ((), true)
        })
        .unwrap();
    }

    /// `gruntas server status` here, in `format`, in UTC, off CI.
    fn status(&self, format: &str) -> String {
        let out = Command::new(self.bin.join("gruntas"))
            .args(["server", "status", "--format", format])
            .env_clear()
            .env("PATH", self.root.join("tools"))
            .env("HOME", self.root.join("user"))
            .env("GRUNTAS_HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("GRUNTAS_API_URL", "http://127.0.0.1:9")
            .env("TZ", "UTC")
            .envs(self.releases.env())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            !out.stdout.is_empty(),
            "server status said nothing: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn json(&self) -> Value {
        let out = self.status("json");
        let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
        v["data"].clone()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn staged(version: &str) -> Binaries {
    Binaries {
        version: version.into(),
        files: vec![Kept {
            name: "gruntas".into(),
            path: format!(".gruntas.staged-{version}"),
            sha256: "ab".repeat(32),
            ..Kept::default()
        }],
        ..Binaries::default()
    }
}

fn halt(kind: HaltKind, reason: &str) -> Option<Halt> {
    Some(Halt {
        kind,
        reason: reason.into(),
        at: "2099-01-02T00:00:00Z".into(),
        ..Halt::default()
    })
}

#[test]
fn r_aup_17_machines_and_server_status_show_each_machines_auto_upgrade() {
    let m = Machine::new("status", "2099.1.1");
    m.releases.clock("2099-01-02T14:00:00Z");
    let v = m.json();
    assert_eq!(
        v["autoUpgrade"],
        serde_json::json!({ "state": "on" }),
        "on, nothing staged: {v}"
    );
    assert!(
        m.status("human")
            .lines()
            .any(|l| l.trim_start().starts_with("Upgrades") && l.ends_with(" on")),
        "{}",
        m.status("human")
    );

    m.record(|s| s.staged = Some(staged("2099.1.2")));
    let v = m.json();
    // No service here and no daemon: the next one gruntas starts runs on
    // demand, and its idle exit is the restart, at any hour.
    let due: jiff::Timestamp = "2099-01-02T14:00:00Z".parse().unwrap();
    assert_eq!(
        v["autoUpgrade"],
        serde_json::json!({ "state": "on", "staged": "2099.1.2", "restartDueMs": due.as_millisecond() }),
        "{v}"
    );
    assert!(
        m.status("human")
            .lines()
            .any(|l| l.ends_with(" 2099.1.2 staged, restarts when idle")),
        "{}",
        m.status("human")
    );

    m.record(|s| s.halt = halt(HaltKind::Paused, "2099.1.3 failed to start twice"));
    assert!(
        m.status("human")
            .lines()
            .any(|l| l
                .ends_with(" paused: 2099.1.3 failed to start twice. Resume with gruntas upgrade")),
        "{}",
        m.status("human")
    );
    m.record(|s| s.halt = halt(HaltKind::Blocked, "can't verify 2099.1.4"));
    let v = m.json();
    assert_eq!(
        (
            v["autoUpgrade"]["state"].as_str(),
            v["autoUpgrade"]["reason"].as_str()
        ),
        (Some("blocked"), Some("can't verify 2099.1.4")),
        "{v}"
    );
    assert!(
        m.status("human")
            .lines()
            .any(|l| l.ends_with(" blocked: can't verify 2099.1.4. Reinstall gruntas")),
        "{}",
        m.status("human")
    );

    std::fs::write(m.home.join("config.json"), r#"{"autoUpgrade": "off"}"#).unwrap();
    assert_eq!(
        m.json()["autoUpgrade"],
        serde_json::json!({ "state": "off" })
    );
    std::fs::remove_file(m.home.join("config.json")).unwrap();
    std::fs::remove_file(state::BinaryState::path(&m.bin)).unwrap();
    let v = m.json();
    assert_eq!(v["autoUpgrade"]["state"], "unsupported", "no receipt: {v}");
    assert!(
        v["autoUpgrade"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("no install receipt")),
        "{v}"
    );
}

/// The machine's events, as the board's publisher derives them from the
/// record beside its binaries and the version its daemon runs, each with
/// its machine (`MACHINE_SESSION`) and in `since`'s answer.
#[test]
fn r_aup_18_staging_restart_rollback_pause_and_block_appear_in_changes() {
    let m = Machine::new("changes", "2099.1.1");
    let socket_dir = m.root.join("run");
    std::fs::create_dir_all(&socket_dir).unwrap();
    let source = |version: &str| {
        let seams = Seams {
            source: Arc::new(DirSource(m.releases.dir.clone())),
            verifier: Arc::new(Verdict::Accept),
            clock: Arc::new(SystemClock),
            version: version.into(),
        };
        Source {
            opts: Options {
                exe: m.bin.join("gruntas"),
                home: m.home.clone(),
                seams,
                supported: Ok(()),
            },
            mode: RunMode::Service,
        }
    };
    let mut watch = changes::Watch::default();
    let mut at = "2099-01-02T10:00:00Z".parse::<jiff::Timestamp>().unwrap();
    let mut look = |watch: &mut changes::Watch, version: &str| {
        at += jiff::SignedDuration::from_mins(10);
        watch.observe_with(&socket_dir, &[], source(version).seen().as_ref(), at);
    };
    look(&mut watch, "2099.1.1");
    m.record(|s| s.staged = Some(staged("2099.1.2")));
    look(&mut watch, "2099.1.1");
    // The daemon restarted onto 2099.1.2: a new process, a new watch over
    // the same log.
    m.record(|s| s.staged = None);
    let mut watch = changes::Watch::default();
    look(&mut watch, "2099.1.2");
    m.record(|s| {
        s.skipped.push("2099.1.3".into());
        s.failures = 1;
    });
    look(&mut watch, "2099.1.2");
    m.record(|s| {
        s.skipped.push("2099.1.4".into());
        s.failures = 2;
        s.failure = Some(Failure { version: "2099.1.4".into(), reason: "it exited at once".into(), ..Failure::default() });
        s.halt = halt(HaltKind::Paused, "2099.1.4 failed its first start (it exited at once), the second new version in a row to fail");
    });
    look(&mut watch, "2099.1.2");
    m.record(|s| {
        s.halt = halt(
            HaltKind::Blocked,
            "checksums.txt on release v2099.1.5 is not signed by gruntas's release workflow",
        )
    });
    look(&mut watch, "2099.1.2");

    let all = changes::since_in(&socket_dir, "2099-01-02T00:00:00Z").changes;
    assert!(
        all.iter().all(|c| c.session == MACHINE_SESSION
            && c.summary
                .as_deref()
                .is_some_and(|s| s.starts_with("auto-upgrade"))),
        "{all:#?}"
    );
    let events: Vec<(UpgradeEvent, &str)> = all
        .iter()
        .filter_map(|c| c.upgrade.as_ref())
        .map(|u| (u.event, u.version.as_str()))
        .collect();
    assert_eq!(
        events,
        [
            (UpgradeEvent::Staged, "2099.1.2"),
            (UpgradeEvent::Restarted, "2099.1.2"),
            (UpgradeEvent::RolledBack, "2099.1.3"),
            (UpgradeEvent::RolledBack, "2099.1.4"),
            (UpgradeEvent::Paused, "2099.1.4"),
            (UpgradeEvent::Blocked, "2099.1.5")
        ]
    );
    let rolled = all
        .iter()
        .filter_map(|c| c.upgrade.as_ref())
        .find(|u| u.version == "2099.1.4" && u.event == UpgradeEvent::RolledBack)
        .unwrap();
    assert!(
        rolled
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("exited at once")),
        "a rollback with its failure: {rolled:?}"
    );
}
