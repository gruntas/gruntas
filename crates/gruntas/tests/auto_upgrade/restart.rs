//! AU06: the daemon comes back on the new binary in every run mode
//! (R-AUP-10, R-AUP-11). A release's daemon (`daemon::Machine`) stages a
//! healthy fixture release itself, is left upgrade-idle inside the window
//! on the injected clock until it restarts (AU05's decision), swaps both
//! binaries in, and comes back as its mode says; read through its log, its
//! exit, and the daemon answering afterwards.

use super::daemon::{Machine, exited, install, machine};
use super::fixture;
use gruntas_api::autoupgrade::place;
use std::path::Path;
use std::process::Child;

/// Inside the default window, 03:00-06:00 (the machines' `TZ` is UTC).
const NIGHT: &str = "2099-02-01T03:10:00Z";

/// A machine on 2099.1.2 with the healthy 2099.1.3, long published.
fn with_release(name: &str) -> Machine {
    let m = machine(name, "2099.1.2", true, NIGHT);
    m.releases
        .healthy("2099.1.3", "2099-01-02T00:00:00Z", false);
    m
}

/// Waits for daemon `d` to have staged 2099.1.3, then moves the clock on
/// eleven minutes every two seconds, inside the window, until it is
/// upgrade-idle and swaps it in: the quiet starts at the sweep after the
/// last client let go, whenever that was. The clock then stays put: the
/// new version's trial fails should its daemon not open its socket within
/// 30 seconds by this clock, which a move made while it starts under load
/// would be. Answers its exit code.
fn restart_when_staged(m: &Machine, d: &mut Child) -> Option<i32> {
    m.wait("2099.1.3 staged", 60, |m| {
        m.record().staged.is_some_and(|s| s.version == "2099.1.3")
    });
    let swapped = |m: &Machine| m.log().contains("auto-upgrade: swapped in 2099.1.3");
    let mut at: jiff::Timestamp = NIGHT.parse().unwrap();
    for _ in 0..15 {
        if swapped(m) {
            break;
        }
        at = at.checked_add(jiff::SignedDuration::from_mins(11)).unwrap();
        m.releases.clock(&at.to_string());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < until && !swapped(m) {
            if let Some(status) = d.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    exited(d, 60, m)
}

/// R-AUP-11: a service's daemon swaps the binaries in and exits with the
/// restart code, which its unit or agent restarts on (the planned step's
/// own test is `daemon::upgrade`'s).
#[test]
fn r_aup_11_a_service_daemon_exits_with_the_restart_code() {
    let m = with_release("service");
    let mut d = m.serve(&[
        ("GRUNTAS_HOST_IDLE", "0"),
        ("GRUNTAS_HOST_SERVICE", "1"),
        ("INVOCATION_ID", "0123456789abcdef"),
    ]);
    assert_eq!(
        restart_when_staged(&m, &mut d),
        Some(gruntas_harness::daemon::upgrade::RESTART_CODE),
        "{}",
        m.log()
    );
    assert_eq!(m.live_version(), "2099.1.3");
    assert!(m.log().contains("auto-upgrade: swapped in 2099.1.3 (idle inside the window), restarting as a service daemon"), "{}", m.log());
    assert_eq!(m.record().staged, None, "{}", m.log());
    assert!(
        m.status().is_none(),
        "the service manager starts it again, not the daemon"
    );
}

/// R-AUP-11: a detached daemon (a service's variables, no service manager)
/// spawns itself again as its `@reboot` line starts it, from the path it
/// was started as, now the swapped-in binary.
#[test]
fn r_aup_11_a_detached_daemon_is_spawned_again_on_the_new_binary() {
    let m = with_release("detached");
    let mut d = m.serve(&[("GRUNTAS_HOST_IDLE", "0"), ("GRUNTAS_HOST_SERVICE", "1")]);
    let first = d.id();
    assert_eq!(restart_when_staged(&m, &mut d), Some(0), "{}", m.log());
    m.said("gruntas server 2099.1.3 listening on", 30);
    let s = m.status().expect("the daemon is back");
    assert_eq!(
        (
            s.gruntas_version.as_str(),
            s.mode.as_deref(),
            s.idle_exit_ms
        ),
        ("2099.1.3", Some("service"), None),
        "{}",
        m.log()
    );
    assert_ne!(s.pid, first);
    m.pids.borrow_mut().push(s.pid);
    assert_eq!(m.live_version(), "2099.1.3");
}

/// R-AUP-11: a daemon `server start` told to stay comes back still told
/// to: no idle exit, its mode `started`, on the new binary.
#[test]
fn r_aup_11_a_started_daemon_comes_back_still_told_to_stay() {
    let m = with_release("started");
    // On demand, with ten idle minutes, until `server start` says stay.
    let mut d = m.serve(&[("GRUNTAS_HOST_IDLE", "600")]);
    m.said("listening on", 30);
    let out = m.client(&["server", "start"]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        m.log()
    );
    m.said("asked to stay up", 30);
    assert_eq!(restart_when_staged(&m, &mut d), Some(0), "{}", m.log());
    m.said("gruntas server 2099.1.3 listening on", 30);
    let s = m.status().expect("the daemon is back");
    m.pids.borrow_mut().push(s.pid);
    assert_eq!(
        (
            s.gruntas_version.as_str(),
            s.mode.as_deref(),
            s.idle_exit_ms
        ),
        ("2099.1.3", Some("started"), None),
        "{}",
        m.log()
    );
    assert!(
        m.log().contains("restarting as a started daemon"),
        "{}",
        m.log()
    );
}

/// R-AUP-10: an on-demand daemon's idle exit swaps the staged release in,
/// at any hour; the trial's watcher (AU07) then starts it on demand, so
/// its first start is watched at once.
#[test]
fn r_aup_10_an_on_demand_daemons_idle_exit_swaps_in_the_staged_release() {
    let m = machine("on-demand", "2099.1.2", true, "2099-02-01T12:00:00Z");
    // Staged before it starts: its idle exit comes in a few seconds, a
    // minute later by the clock, so the trial its own start began and the
    // one its exit begins are two.
    let archive = m
        .releases
        .healthy("2099.1.3", "2099-01-02T00:00:00Z", false);
    place::stage(&m.bin, "2099.1.3", &fixture::unpack(&archive), None).unwrap();
    let mut d = m.serve(&[("GRUNTAS_HOST_IDLE", "4")]);
    m.said("listening on", 30);
    m.releases.clock("2099-02-01T12:01:00Z");
    assert_eq!(exited(&mut d, 60, &m), Some(0), "{}", m.log());
    assert!(
        m.log()
            .contains("auto-upgrade: swapped in 2099.1.3 as the daemon exits idle"),
        "{}",
        m.log()
    );
    assert_eq!(m.live_version(), "2099.1.3");
    m.said("auto-upgrade: 2099.1.3 is on trial from", 30);
    m.said("gruntas server 2099.1.3 listening on", 30);

    // A daemon told to stop, rather than idle, swaps nothing.
    let stopped = machine(
        "on-demand-stopped",
        "2099.1.2",
        true,
        "2099-02-01T12:00:00Z",
    );
    place::stage(&stopped.bin, "2099.1.3", &fixture::unpack(&archive), None).unwrap();
    let mut d = stopped.serve(&[("GRUNTAS_HOST_IDLE", "600")]);
    stopped.said("listening on", 30);
    // SAFETY: signalling the daemon this test started.
    unsafe { libc::kill(d.id() as i32, libc::SIGTERM) };
    assert_eq!(exited(&mut d, 60, &stopped), Some(0), "{}", stopped.log());
    assert_eq!(stopped.live_version(), "2099.1.2");
}

/// R-AUP-11: the daemon captures its own path once, as it starts, and
/// never asks the system again (`daemon::own_exe`): after a swap that
/// answer would name the old file, deleted. No source of the daemon, the
/// CLI around it, or what either runs calls `current_exe` but the capture
/// itself, a person's `gruntas upgrade` and `machines add` (never run by a
/// daemon), and tests.
#[test]
fn r_aup_11_the_daemon_runs_the_path_it_captured_at_start_after_a_swap() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let allowed = [
        "gruntas-harness/src/daemon/mod.rs",
        "gruntas-harness/src/slots.rs",
        "gruntas-harness/src/worktree/template.rs",
        "gruntas/src/cli/upgrade.rs",
        "gruntas/src/cli/way_a.rs",
    ];
    let mut found = Vec::new();
    let mut dirs = vec![root.join("gruntas-harness/src"), root.join("gruntas/src")];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
                continue;
            }
            let rel = p.strip_prefix(root).unwrap().display().to_string();
            if p.extension().is_none_or(|x| x != "rs") || allowed.contains(&rel.as_str()) {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for (n, line) in text.lines().enumerate() {
                if line.contains("current_exe()") && !line.trim_start().starts_with("//") {
                    found.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "the daemon's path is `daemon::own_exe()`, captured once:\n{}",
        found.join("\n")
    );
}

/// A19: a person's `gruntas upgrade` replaces the binary of a daemon that
/// never exits idle (no auto-upgrade staged anything, and it is noon,
/// outside the window). Once nothing has run in it for half a minute by
/// the clock, it restarts onto the new binary, and answers, and so
/// announces itself, as the new release.
#[test]
fn a19_a_daemon_whose_binary_was_replaced_restarts_onto_it_when_idle() {
    let m = machine("replaced", "2099.1.2", true, "2099-02-01T12:00:00Z");
    let mut d = m.serve(&[("GRUNTAS_HOST_IDLE", "0")]);
    m.said("listening on", 30);
    // As `gruntas upgrade` leaves it: the new binary in place, its receipt.
    install(&m.bin, "2099.1.3");
    gruntas_api::autoupgrade::state::modify(&m.bin, |s| {
        s.receipt.as_mut().unwrap().version = "2099.1.3".into();
        ((), true)
    })
    .unwrap();
    // The quiet counts by the clock: a minute on, every two seconds.
    let mut at: jiff::Timestamp = "2099-02-01T12:00:00Z".parse().unwrap();
    for _ in 0..15 {
        if m.log().contains("restarting onto it") {
            break;
        }
        at = at.checked_add(jiff::SignedDuration::from_mins(1)).unwrap();
        m.releases.clock(&at.to_string());
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    assert_eq!(exited(&mut d, 60, &m), Some(0), "{}", m.log());
    assert!(m.log().contains("auto-upgrade: this binary was replaced by 2099.1.3, restarting onto it as a started daemon"), "{}", m.log());
    m.said("gruntas server 2099.1.3 listening on", 30);
    let s = m.status().expect("the daemon is back");
    m.pids.borrow_mut().push(s.pid);
    assert_eq!(
        (s.gruntas_version.as_str(), s.mode.as_deref()),
        ("2099.1.3", Some("started")),
        "{}",
        m.log()
    );
}
