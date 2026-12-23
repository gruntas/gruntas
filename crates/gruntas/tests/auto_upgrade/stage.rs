//! AU02: a release staged beside the live binaries, and both swapped in
//! together (R-AUP-2, R-AUP-6, R-AUP-11, R-AUP-14), through `gruntas
//! upgrade` run from a fixture release in a test home's `~/.local/bin`.
//! Staging on its own, a newer staging replacing an older one, the kept
//! copies and adoption's rule are `autoupgrade::place`'s unit tests; the
//! receipt `machines add` writes is `first_run::way_a_add`'s, and the
//! installer's is scripts/install_test.sh's.

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::place::{self, Swap};
use gruntas_api::autoupgrade::state::{self, Halt, HaltKind, Installer, Receipt};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A machine with a release of gruntas installed in its home's
/// `~/.local/bin`, and the releases it upgrades from.
struct Machine {
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
    releases: Releases,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Release `installed`, published a while back, unpacked into a fresh
/// home's `~/.local/bin`. In the target's scratch directory, not the
/// system's temporary one: each machine holds a few copies of a debug
/// build, hundreds of megabytes each.
fn machine(name: &str, installed: &str) -> Machine {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("au-stage-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (home, releases) = (root.join("home"), Releases::new(&root.join("releases")));
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, data) in fixture::unpack(&releases.healthy(installed, "2099-01-01T00:00:00Z", false))
    {
        std::fs::write(bin.join(&name), data).unwrap();
        std::fs::set_permissions(bin.join(&name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    releases.clock("2099-02-01T00:00:00Z");
    Machine {
        root,
        home,
        bin,
        releases,
    }
}

impl Machine {
    /// `gruntas upgrade --json`, run by the binary at `exe`, with these
    /// releases and `extra` variables.
    fn upgrade_with(&self, exe: &Path, extra: &[(&str, &str)]) -> Output {
        let mut c = Command::new(exe);
        c.args(["upgrade", "--json"])
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("TZ", "UTC")
            .envs(self.releases.env());
        c.envs(extra.iter().copied());
        c.output().unwrap()
    }

    fn upgrade(&self) -> Output {
        self.upgrade_with(&self.bin.join("gruntas"), &[])
    }

    fn live(&self) -> Vec<Vec<u8>> {
        place::BINARIES
            .iter()
            .map(|n| std::fs::read(self.bin.join(n)).unwrap())
            .collect()
    }

    fn record(&self) -> state::BinaryState {
        state::read(&self.bin).unwrap()
    }
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn answer(out: &Output) -> Value {
    assert!(out.status.success(), "{}", said(out));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", said(out)))
}

fn version(exe: &Path) -> String {
    let out = Command::new(exe)
        .arg("--version")
        .env_clear()
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// R-AUP-6: a release that fails to verify, or whose archive does not
/// match its checksum, installs nothing: the live binaries and the staging
/// already there are as they were.
#[test]
fn r_aup_6_a_failed_stage_leaves_the_live_binaries_and_earlier_staging_untouched() {
    let m = machine("failed", "2099.1.2");
    let earlier: Vec<(String, Vec<u8>)> = place::BINARIES
        .iter()
        .map(|n| (n.to_string(), b"#!/bin/sh\nexit 0\n".to_vec()))
        .collect();
    place::stage(&m.bin, "2099.1.5", &earlier, None).unwrap();
    let (live, record) = (m.live(), m.record());
    let staged_files = |r: &state::BinaryState| {
        r.staged
            .as_ref()
            .unwrap()
            .files
            .iter()
            .map(|k| std::fs::read(m.bin.join(&k.path)).unwrap())
            .collect::<Vec<_>>()
    };
    let staged = staged_files(&record);
    m.releases
        .healthy("2099.1.3", "2099-01-02T00:00:00Z", false);

    let refused = m.upgrade_with(
        &m.bin.join("gruntas"),
        &[("GRUNTAS_TEST_UPGRADE_VERIFIER", "refuse")],
    );
    assert_eq!(refused.status.code(), Some(4), "{}", said(&refused));
    assert!(
        said(&refused).contains("unverified_release")
            && said(&refused).contains("Nothing was installed"),
        "{}",
        said(&refused)
    );
    assert_eq!(
        (m.live(), m.record()),
        (live.clone(), record.clone()),
        "a release that does not verify changes nothing"
    );

    let archive = m
        .releases
        .release_dir("2099.1.3")
        .join(fixture::archive_name("2099.1.3"));
    std::fs::remove_file(&archive).unwrap();
    std::fs::write(&archive, b"not the archive checksums.txt names").unwrap();
    let corrupt = m.upgrade();
    assert!(
        !corrupt.status.success()
            && said(&corrupt).contains("does not match its published checksum"),
        "{}",
        said(&corrupt)
    );
    assert_eq!(
        (m.live(), m.record()),
        (live, record.clone()),
        "nor does an archive that does not match"
    );
    assert_eq!(
        staged_files(&record),
        staged,
        "the earlier staging's files are there as they were"
    );
}

/// R-AUP-11: the staged binaries swap in together; a failed rename of the
/// second puts the first back, both live binaries byte for byte as before,
/// and the next swap takes both.
#[test]
fn r_aup_11_both_binaries_swap_together_and_a_failed_second_swap_undoes_the_first() {
    let m = machine("swap", "2099.1.2");
    let newer = fixture::unpack(
        &m.releases
            .healthy("2099.1.3", "2099-01-02T00:00:00Z", false),
    );
    place::stage(&m.bin, "2099.1.3", &newer, None).unwrap();
    let (live, record) = (m.live(), m.record());
    let how = Swap {
        live: Some("2099.1.2".into()),
        by: None,
        now: "2099-02-01T00:00:00Z".parse().unwrap(),
        running: None,
        keep_on_trial: false,
    };
    let mut renames = 0;
    let e = place::swap_with(&m.bin, &how, None, &mut |from, to| {
        renames += 1;
        if renames == 2 {
            Err(std::io::Error::other("the second rename fails"))
        } else {
            std::fs::rename(from, to)
        }
    })
    .unwrap_err();
    assert!(e.contains("the second rename fails"), "{e}");
    assert_eq!(renames, 2);
    assert_eq!(m.live(), live, "both live binaries are as before");
    assert_eq!(m.record(), record, "and the staging waits for the next try");
    assert_eq!(version(&m.bin.join("gruntas")), "2099.1.2");

    assert_eq!(place::swap(&m.bin, &how, None).unwrap().version, "2099.1.3");
    assert_eq!(version(&m.bin.join("gruntas")), "2099.1.3");
    let mcp = Command::new(m.bin.join("gruntas-mcp")).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&mcp.stdout).trim(),
        "2099.1.3",
        "gruntas-mcp swapped with it"
    );
    let confirmed = m.record().confirmed.unwrap();
    assert_eq!(confirmed.version, "2099.1.2");
    for (k, before) in confirmed.files.iter().zip(&live) {
        assert_eq!(
            k.sha256,
            fixture::sha256(before),
            "the last confirmed {} is the binary it replaced",
            k.name
        );
    }
}

/// R-AUP-2, R-AUP-15: `gruntas upgrade` with nothing newer adopts a release
/// binary in `~/.local/bin` once; with a newer release it swaps both
/// binaries in, keeps the ones it replaced as the last confirmed version,
/// and writes its own receipt. A binary in `~/.cargo/bin` is not adopted,
/// and the person is told why.
#[test]
fn r_aup_2_gruntas_upgrade_writes_the_receipt_and_adopts_a_release_binary_once() {
    let m = machine("receipt", "2099.1.2");
    let a = answer(&m.upgrade());
    assert_eq!(
        (a["upgraded"].as_bool(), a["version"].as_str()),
        (Some(false), Some("2099.1.2")),
        "{a}"
    );
    assert!(
        a["autoUpgrade"]
            .to_string()
            .contains("keeps itself current"),
        "{a}"
    );
    let adopted = m.record().receipt.unwrap();
    assert_eq!(
        (&adopted.by, adopted.version.as_str()),
        (&Installer::Adopted, "2099.1.2")
    );
    let again = answer(&m.upgrade());
    assert_eq!(again["autoUpgrade"], serde_json::json!([]), "{again}");
    assert_eq!(m.record().receipt.unwrap(), adopted, "adopted once");

    let before = m.live();
    m.releases
        .healthy("2099.1.3", "2099-01-02T00:00:00Z", false);
    let a = answer(&m.upgrade());
    assert_eq!(
        (
            a["upgraded"].as_bool(),
            a["version"].as_str(),
            a["from"].as_str()
        ),
        (Some(true), Some("2099.1.3"), Some("2099.1.2")),
        "{a}"
    );
    assert_eq!(version(&m.bin.join("gruntas")), "2099.1.3");
    let s = m.record();
    let Receipt {
        by, version: v, at, ..
    } = s.receipt.unwrap();
    assert_eq!(
        (by, v.as_str(), at.as_str()),
        (Installer::Upgrade, "2099.1.3", "2099-02-01T00:00:00Z")
    );
    assert!(s.staged.is_none());
    let confirmed = s.confirmed.unwrap();
    assert_eq!(confirmed.version, "2099.1.2");
    for (k, data) in confirmed.files.iter().zip(&before) {
        assert_eq!(
            (
                k.sha256.as_str(),
                place::sha256_of(&m.bin.join(&k.path)).unwrap().as_str()
            ),
            (
                fixture::sha256(data).as_str(),
                fixture::sha256(data).as_str()
            )
        );
    }

    let cargo = m.home.join(".cargo/bin");
    std::fs::create_dir_all(&cargo).unwrap();
    for n in place::BINARIES {
        std::fs::hard_link(m.bin.join(n), cargo.join(n)).unwrap();
    }
    let a = answer(&m.upgrade_with(&cargo.join("gruntas"), &[]));
    assert!(
        a["autoUpgrade"]
            .to_string()
            .contains("does not upgrade this gruntas")
            && a["autoUpgrade"].to_string().contains(".cargo/bin"),
        "{a}"
    );
    assert!(
        state::read(&cargo).unwrap().receipt.is_none(),
        "not adopted"
    );

    // Upgraded there all the same, but no receipt: auto-upgrade stays away
    // from another installer's directory.
    m.releases
        .healthy("2099.1.4", "2099-01-03T00:00:00Z", false);
    let a = answer(&m.upgrade_with(&cargo.join("gruntas"), &[]));
    assert_eq!(a["upgraded"].as_bool(), Some(true), "{a}");
    assert_eq!(version(&cargo.join("gruntas")), "2099.1.4");
    assert!(
        state::read(&cargo).unwrap().receipt.is_none(),
        "gruntas upgrade writes no receipt in ~/.cargo/bin"
    );
    assert!(
        a["autoUpgrade"]
            .to_string()
            .contains("does not upgrade this gruntas"),
        "{a}"
    );
}

/// R-AUP-15, R-AUP-2: what the installer and `machines add` run, `gruntas
/// upgrade place`, puts the binaries beside it in place together, keeps the
/// release they replace as the last confirmed version, and writes the
/// receipt as theirs.
#[test]
fn r_aup_15_the_installer_keeps_what_it_replaces_and_writes_the_receipt() {
    let m = machine("place", "2099.1.2");
    let before = m.live();
    let from = m.root.join("download");
    std::fs::create_dir_all(&from).unwrap();
    for (name, data) in fixture::unpack(&m.releases.healthy(
        "2099.1.3",
        "2099-01-02T00:00:00Z",
        false,
    )) {
        std::fs::write(from.join(&name), data).unwrap();
        std::fs::set_permissions(from.join(&name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = Command::new(from.join("gruntas"))
        .args(["upgrade", "place"])
        .arg(&m.bin)
        .args(["installer", "2099.1.3", "--json"])
        .env_clear()
        .env("HOME", &m.home)
        .envs(m.releases.env())
        .output()
        .unwrap();
    let a = answer(&out);
    assert_eq!(
        (a["version"].as_str(), a["kept"].as_str()),
        (Some("2099.1.3"), Some("2099.1.2")),
        "{a}"
    );
    assert_eq!(version(&m.bin.join("gruntas")), "2099.1.3");
    let s = m.record();
    let r = s.receipt.unwrap();
    assert_eq!(
        (r.by, r.version.as_str()),
        (Installer::Installer, "2099.1.3")
    );
    let confirmed = s.confirmed.unwrap();
    assert_eq!(confirmed.version, "2099.1.2");
    for (k, data) in confirmed.files.iter().zip(&before) {
        assert_eq!(k.sha256, fixture::sha256(data));
    }

    for bad in [
        &["installer", "next"][..],
        &["brew", "2099.1.3"],
        &["installer"],
    ] {
        let out = Command::new(from.join("gruntas"))
            .args(["upgrade", "place"])
            .arg(&m.bin)
            .args(bad)
            .env_clear()
            .env("HOME", &m.home)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad:?}: {}", said(&out));
    }
    assert_eq!(
        version(&m.bin.join("gruntas")),
        "2099.1.3",
        "a refused place changes nothing"
    );
}

/// R-AUP-14: a person's `gruntas upgrade` clears a pause, the skipped
/// releases and the failures in a row, even with nothing newer.
#[test]
fn r_aup_14_gruntas_upgrade_clears_the_pause_and_the_skipped_releases() {
    let m = machine("resume", "2099.1.2");
    state::modify(&m.bin, |s| {
        s.receipt = Some(Receipt {
            by: Installer::Installer,
            version: "2099.1.2".into(),
            at: "2099-01-01T00:00:00Z".into(),
            ..Receipt::default()
        });
        s.halt = Some(Halt {
            kind: HaltKind::Paused,
            reason: "two failed trials in a row".into(),
            at: "2099-01-20T00:00:00Z".into(),
            ..Halt::default()
        });
        (s.skipped, s.failures) = (vec!["2099.1.3".into(), "2099.1.4".into()], 2);
        ((), true)
    })
    .unwrap();
    let a = answer(&m.upgrade());
    assert_eq!(a["upgraded"].as_bool(), Some(false), "{a}");
    assert!(a["autoUpgrade"].to_string().contains("resumed"), "{a}");
    let s = m.record();
    assert!(
        s.halt.is_none() && s.skipped.is_empty() && s.failures == 0,
        "{s:?}"
    );
    assert_eq!(
        s.receipt.unwrap().by,
        Installer::Installer,
        "the receipt is left as it was"
    );
}
