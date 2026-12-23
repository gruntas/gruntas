//! AU04: the daemon checks the releases and stages the newest eligible one
//! (R-AUP-1, R-AUP-3, R-AUP-4, R-AUP-5, R-AUP-7), run as a release's
//! `host serve` against the fixture releases (`daemon::Machine`). Each
//! release here carries small scripts for binaries: staging is AU02's, and
//! nothing here runs them.

use super::daemon::{Machine, machine, small};
use std::time::Duration;

/// Noon on a day well after every release here.
const NOON: &str = "2099-02-01T12:00:00Z";

/// A daemon that stays, on `m`, until the test ends.
fn serve(m: &Machine) {
    m.start(&[("GRUNTAS_HOST_IDLE", "0")]);
}

fn staged(m: &Machine) -> Option<(String, bool)> {
    m.record().staged.map(|s| (s.version, s.security))
}

fn checked(m: &Machine) -> Option<String> {
    m.home_record().checked_at
}

/// R-AUP-5, D4: under `on`, a release 25 hours old is staged and one 2
/// hours old is not; under `asap` the 2-hour-old one is; a 2-hour-old one
/// whose signed marker says it fixes a security issue is staged under
/// `on`; and the home's pending-since is set with it.
#[test]
fn r_aup_5_a_fresh_release_waits_out_the_soak_and_a_security_fix_does_not() {
    let on = machine("soak-on", "2099.1.2", true, NOON);
    small(&on.releases, "2099.1.3", "2099-01-31T11:00:00Z", false);
    small(&on.releases, "2099.1.4", "2099-02-01T10:00:00Z", false);
    serve(&on);
    on.said("auto-upgrade: staged 2099.1.3", 30);
    assert_eq!(
        staged(&on),
        Some(("2099.1.3".into(), false)),
        "{}",
        on.log()
    );
    assert_eq!(on.home_record().pending_since.as_deref(), Some(NOON));
    assert_eq!(
        checked(&on).as_deref(),
        Some(NOON),
        "the check is the home's last"
    );

    let asap = machine("soak-asap", "2099.1.2", true, NOON);
    asap.config(r#"{"autoUpgrade": "asap"}"#);
    small(&asap.releases, "2099.1.3", "2099-01-31T11:00:00Z", false);
    small(&asap.releases, "2099.1.4", "2099-02-01T10:00:00Z", false);
    serve(&asap);
    asap.said("auto-upgrade: staged 2099.1.4", 30);
    assert_eq!(staged(&asap), Some(("2099.1.4".into(), false)));

    let security = machine("soak-security", "2099.1.2", true, NOON);
    small(
        &security.releases,
        "2099.1.3",
        "2099-01-31T11:00:00Z",
        false,
    );
    small(&security.releases, "2099.1.4", "2099-02-01T10:00:00Z", true);
    serve(&security);
    security.said("auto-upgrade: staged 2099.1.4, a security fix", 30);
    assert_eq!(
        staged(&security),
        Some(("2099.1.4".into(), true)),
        "the marker is kept with the staging, for the restart"
    );
}

/// R-AUP-4: a daemon whose last check is over 6 hours old checks as it
/// starts; one whose last check is an hour old does not until 5 hours
/// later, plus its random delay of up to 30 minutes, by the clock.
#[test]
fn r_aup_4_the_daemon_checks_at_start_and_when_the_last_check_is_six_hours_old() {
    let old = machine("start-old", "2099.1.2", true, NOON);
    old.set_home_record(|h| h.checked_at = Some("2099-02-01T05:00:00Z".into()));
    small(&old.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&old);
    old.wait("the check at start", 30, |m| {
        checked(m).as_deref() == Some(NOON)
    });
    old.said("auto-upgrade: staged 2099.1.3", 30);

    let recent = machine("start-recent", "2099.1.2", true, NOON);
    recent.set_home_record(|h| h.checked_at = Some("2099-02-01T11:00:00Z".into()));
    small(&recent.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&recent);
    recent.said("listening on", 30);
    std::thread::sleep(Duration::from_secs(2));
    recent.releases.clock("2099-02-01T15:59:00Z");
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(
        checked(&recent).as_deref(),
        Some("2099-02-01T11:00:00Z"),
        "nothing was checked 5 hours after the last:\n{}",
        recent.log()
    );
    assert_eq!(staged(&recent), None);
    recent.releases.clock("2099-02-01T17:31:00Z");
    recent.wait("the check 6 hours and the delay after the last", 30, |m| {
        checked(m).as_deref() == Some("2099-02-01T17:31:00Z")
    });
    recent.said("auto-upgrade: staged 2099.1.3", 30);
}

/// R-AUP-7: a release that does not verify blocks auto-upgrade with the
/// error, and is not tried again at the next check; a newer release is.
#[test]
fn r_aup_7_a_release_that_does_not_verify_blocks_and_is_not_retried() {
    let m = machine("blocked", "2099.1.2", true, NOON);
    small(&m.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    let mut d = m.serve(&[
        ("GRUNTAS_HOST_IDLE", "0"),
        ("GRUNTAS_TEST_UPGRADE_VERIFIER", "refuse"),
    ]);
    m.said(
        "auto-upgrade: blocked: release 2099.1.3 does not verify",
        30,
    );
    let halt = m.record().halt.expect("blocked");
    assert_eq!(
        (halt.kind.clone(), halt.version.as_deref(), halt.at.as_str()),
        (
            gruntas_api::autoupgrade::state::HaltKind::Blocked,
            Some("2099.1.3"),
            NOON
        )
    );
    assert!(
        halt.reason
            .contains("refused by GRUNTAS_TEST_UPGRADE_VERIFIER"),
        "{}",
        halt.reason
    );
    assert_eq!(staged(&m), None);

    m.releases.clock("2099-02-01T18:31:00Z");
    m.wait("the next check", 30, |m| {
        checked(m).as_deref() == Some("2099-02-01T18:31:00Z")
    });
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        m.record().halt.map(|h| h.at),
        Some(NOON.into()),
        "the release that blocked was not tried again:\n{}",
        m.log()
    );
    assert_eq!(
        m.log()
            .matches("refused by GRUNTAS_TEST_UPGRADE_VERIFIER\n")
            .count(),
        1,
        "verified once, then only said blocked:\n{}",
        m.log()
    );

    // A newer release is tried, and lifts the block when it verifies.
    d.kill().unwrap();
    let _ = d.wait();
    small(&m.releases, "2099.1.4", "2099-01-21T00:00:00Z", false);
    // 7 hours after the last check: past 6 hours and the largest delay.
    m.releases.clock("2099-02-02T01:31:00Z");
    serve(&m);
    m.said("auto-upgrade: staged 2099.1.4", 30);
    assert_eq!(m.record().halt, None, "{}", m.log());
}

/// R-AUP-1: without a receipt (beside binaries nobody may adopt), with
/// auto-upgrade off, on CI, from an npm install's path or from a source
/// build, the daemon never checks and stages nothing.
#[test]
fn r_aup_1_no_receipt_or_auto_upgrade_off_stages_nothing() {
    let none = machine("no-receipt", "2099.1.2", false, NOON);
    small(&none.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&none);
    none.said("auto-upgrade: unsupported:", 30);
    assert_eq!(checked(&none), None);
    assert!(
        !gruntas_api::autoupgrade::state::BinaryState::path(&none.bin).exists(),
        "nothing was written beside binaries gruntas did not install"
    );

    let off = machine("off", "2099.1.2", true, NOON);
    off.config(r#"{"autoUpgrade": "off"}"#);
    small(&off.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&off);
    off.said("auto-upgrade: off", 30);
    assert_eq!((checked(&off), staged(&off)), (None, None));

    let ci = machine("ci", "2099.1.2", true, NOON);
    small(&ci.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    ci.start(&[("GRUNTAS_HOST_IDLE", "0"), ("CI", "true")]);
    ci.said("auto-upgrade does not run here: this is a CI run", 30);

    let npm = machine("npm", "2099.1.2", true, NOON);
    let modules = npm.root.join("node_modules/@gruntas/cli/bin");
    std::fs::create_dir_all(&modules).unwrap();
    super::daemon::install(&modules, "2099.1.2");
    npm.start_from(&modules.join("gruntas"), &[("GRUNTAS_HOST_IDLE", "0")]);
    npm.said("is an npm install, which npm upgrades", 30);

    let source = machine("source", "2099.1.2", true, NOON);
    source.start_from(
        std::path::Path::new(env!("CARGO_BIN_EXE_gruntas")),
        &[("GRUNTAS_HOST_IDLE", "0")],
    );
    source.said("is not a release build", 30);
    for m in [&ci, &npm, &source] {
        assert_eq!((checked(m), staged(m)), (None, None), "{}", m.log());
    }
}

/// R-AUP-3: the daemon reads the settings again at each check: one that
/// started with auto-upgrade off stages at the next check once it is on.
#[test]
fn r_aup_3_the_daemon_reads_the_settings_again_at_each_check() {
    let m = machine("settings", "2099.1.2", true, NOON);
    m.config(r#"{"autoUpgrade": "off"}"#);
    small(&m.releases, "2099.1.3", "2099-02-01T10:00:00Z", false);
    serve(&m);
    m.said("auto-upgrade: off", 30);
    m.config(r#"{"autoUpgrade": "asap"}"#);
    m.releases.clock("2099-02-01T18:31:00Z");
    m.said("auto-upgrade: staged 2099.1.3", 30);
}

/// R-AUP-5, R-AUP-2: only a release newer than the binaries are is staged —
/// a person's `gruntas upgrade` since the daemon started, said by the
/// receipt, is not replaced by an older soaked release — and binaries in a
/// directory others may write are not upgraded.
#[test]
fn r_aup_5_an_upgrade_by_hand_is_not_replaced_by_an_older_release() {
    let m = machine("by-hand", "2099.1.2", true, NOON);
    gruntas_api::autoupgrade::state::modify(&m.bin, |s| {
        s.receipt.as_mut().unwrap().version = "2099.1.4".into();
        ((), true)
    })
    .unwrap();
    small(&m.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&m);
    m.wait("the check", 30, |m| checked(m).is_some());
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(staged(&m), None, "{}", m.log());

    let shared = machine("shared-dir", "2099.1.2", true, NOON);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&shared.bin, std::fs::Permissions::from_mode(0o777)).unwrap();
    small(&shared.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&shared);
    shared.said("auto-upgrade: unsupported: others may write", 30);
    assert_eq!((checked(&shared), staged(&shared)), (None, None));

    // Writable by the user's own group, as umask 002 leaves `~/.local/bin`.
    let own = machine("own-group", "2099.1.2", true, NOON);
    std::fs::set_permissions(&own.bin, std::fs::Permissions::from_mode(0o775)).unwrap();
    small(&own.releases, "2099.1.3", "2099-01-20T00:00:00Z", false);
    serve(&own);
    own.said("auto-upgrade: staged 2099.1.3", 30);
}
