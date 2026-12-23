//! A machine just added takes the newest release at once (D16, R-AUP-8,
//! R-AUP-9, R-AUP-13): its first version, on its first-start trial, once it
//! serves announced and with no work done, restarts onto a release staged
//! at 14:00, outside the window, keeping itself as the version to roll
//! back to. Each test is a fresh install (a receipt, nothing confirmed) of
//! a detached daemon that announces to the stand-in registry
//! (`gruntas_devregistry`); the clock stands at 14:00 until a test moves it.
//! A daemon with a turn running is `gruntas_harness`'s own test
//! (`daemon::r_aup_8_a_fresh_daemon_takes_a_staged_release_unless_it_has_done_work`),
//! where a turn runs against the fake harness.

use super::daemon::{Machine, machine, stamped};
use super::fixture;
use gruntas_harness::daemon::state::{self, ServerState};
use std::time::{Duration, Instant};

const V1: &str = "2099.1.2";
const V2: &str = "2099.1.3";
const DAY: &str = "2099-02-01T14:00:00Z";
const LONG_AGO: &str = "2099-01-20T00:00:00Z";
const WAIT: Duration = Duration::from_secs(60);

/// A machine signed in to the stand-in registry, which it announces to,
/// and the variables its daemon runs with to do so, detached.
struct Announcing {
    _registry: gruntas_devregistry::Running,
    vars: Vec<(&'static str, String)>,
}

fn announcing(m: &Machine, name: &str) -> Announcing {
    const TOKEN: &str = "krowk_sk_au10_fresh0_0000000000000000000";
    let registry = gruntas_devregistry::start(
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        Default::default(),
    )
    .unwrap();
    let api = format!("{}/v1", registry.url());
    let ks = gruntas_client::keystore::Keystore::new(&m.home.join(".gruntas"));
    ks.recover(gruntas_client::e2e::AccountKey::generate())
        .unwrap();
    let mut people = super::device_list::People::default();
    people.enlist(&ks, name);
    people.publish(&api, TOKEN);
    let vars = vec![
        ("GRUNTAS_API_URL", api),
        ("GRUNTAS_TOKEN", super::device_list::key(TOKEN, name)),
        ("GRUNTAS_HOST_IDLE", "0".into()),
        ("GRUNTAS_HOST_SERVICE", "1".into()),
    ];
    Announcing {
        _registry: registry,
        vars,
    }
}

impl Announcing {
    fn start(&self, m: &Machine) {
        let vars: Vec<(&str, &str)> = self.vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
        m.start(&vars);
    }
}

/// `server.json` once a daemon of `version` serves and has announced
/// itself since it started, within `WAIT`.
fn announced_on(m: &Machine, version: &str) -> ServerState {
    let deadline = Instant::now() + WAIT;
    loop {
        let s = state::read(&m.home.join(".gruntas"));
        if let Some(s) = s.as_ref().filter(|s| {
            s.answering
                && s.announced
                && s.version.as_deref() == Some(version)
                && s.last_announce_ms
                    .zip(s.started_ms)
                    .is_some_and(|(at, since)| at >= since)
        }) {
            return s.clone();
        }
        assert!(
            Instant::now() < deadline,
            "{version} never served announced: {s:?}\n{}",
            m.log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn sha(path: &std::path::Path) -> String {
    fixture::sha256(&std::fs::read(path).unwrap())
}

/// D16, R-AUP-8, R-AUP-13: a fresh install of V1 meets V2 staged at 14:00
/// and is on V2, serving and announced, with V1 kept as the last confirmed
/// version by its SHA-256, and V2 on its own trial.
#[test]
fn r_aup_8_a_machine_just_added_takes_the_newest_release_at_once() {
    let m = machine("fresh", V1, true, DAY);
    m.releases.healthy(V2, LONG_AGO, false);
    let reg = announcing(&m, "fresh");
    reg.start(&m);
    let before = announced_on(&m, V1);
    let after = announced_on(&m, V2);
    assert_ne!(after.pid, before.pid, "a new daemon");
    assert!(m.log().contains(&format!("auto-upgrade: swapped in {V2} (a machine just added, announced and never at work), restarting as a detached daemon")), "{}", m.log());
    m.wait("the daemon answering on V2", 60, |m| {
        m.status().is_some_and(|s| s.gruntas_version == V2)
    });
    let s = m.record();
    let confirmed = s.confirmed.clone().expect("V1 is kept to roll back to");
    assert_eq!(confirmed.version, V1, "{s:#?}");
    let kept = confirmed
        .files
        .iter()
        .find(|k| k.name == "gruntas")
        .unwrap();
    assert_eq!(
        (kept.sha256.clone(), sha(&m.bin.join(&kept.path))),
        (sha(&stamped(V1)), sha(&stamped(V1)))
    );
    assert_eq!(
        s.trial.as_ref().map(|t| t.version.as_str()),
        Some(V2),
        "V2's first start is on trial: {s:#?}"
    );
    assert_eq!(m.live_version(), V2);
}

/// D16, R-AUP-13: the same with a V2 that never opens its socket: it rolls
/// back to V1, serving and announced again, V2 skipped and auto-upgrade not
/// paused. There is always a version to go back to.
#[test]
fn r_aup_13_a_machine_just_added_rolls_back_to_the_version_it_joined_on() {
    let m = machine("fresh-back", V1, true, DAY);
    m.releases.broken(V2, LONG_AGO);
    let reg = announcing(&m, "fresh-back");
    reg.start(&m);
    let before = announced_on(&m, V1);
    m.wait("V2 swapped in, on trial", 60, |m| {
        m.record().trial.is_some_and(|t| t.version == V2)
    });
    // Past the 30 seconds a new version has to open its socket.
    let at: jiff::Timestamp = DAY.parse().unwrap();
    m.releases
        .clock(&(at + jiff::SignedDuration::from_secs(40)).to_string());
    m.wait("V2 rolled back", 60, |m| {
        m.record().trial.is_none() && m.record().skipped.iter().any(|v| v == V2)
    });
    let s = m.record();
    assert_eq!(
        (
            s.failures,
            s.halt.is_none(),
            s.confirmed.as_ref().map(|c| c.version.as_str())
        ),
        (1, true, Some(V1)),
        "{s:#?}"
    );
    assert_eq!(
        sha(&m.bin.join("gruntas")),
        sha(&stamped(V1)),
        "V1's binary is live again"
    );
    let after = announced_on(&m, V1);
    assert_ne!(after.pid, before.pid, "V1 started again");
    m.wait("the daemon answering on V1", 60, |m| {
        m.status().is_some_and(|s| s.gruntas_version == V1)
    });
    assert!(
        !m.log().contains("no last confirmed version"),
        "{}",
        m.log()
    );
}
