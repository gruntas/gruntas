//! AU01: the fixture releases every other ticket builds on, read through
//! the debug build's release source as the daemon will read them.

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::release::{CHECKSUMS, METADATA, SignedMetadata, covered};
use gruntas_api::autoupgrade::seams::{DirSource, ReleaseSource};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("gruntas-au-contract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The archive's binaries, unpacked into `dir` and made executable.
fn unpacked(archive: &Path, dir: &Path) {
    for (name, data) in fixture::unpack(archive) {
        let to = dir.join(&name);
        std::fs::write(&to, data).unwrap();
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn version(exe: &Path) -> String {
    let out = Command::new(exe)
        .arg("--version")
        .env_clear()
        .env("GRUNTAS_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// R-AUP-21: a healthy fixture release is listed with its publication
/// time, its archive and `release.json` are covered by its checksums, and
/// its `gruntas` runs as the version stamped into it, where the test
/// build it was copied from runs as its own.
#[test]
fn r_aup_21_a_healthy_fixture_release_runs_as_its_stamped_version() {
    let root = scratch("healthy");
    let releases = Releases::new(&root.join("releases"));
    let archive = releases.healthy("2099.1.2", "2099-01-02T00:00:00Z", true);
    let source = DirSource(releases.dir.clone());
    let listed = source.releases().unwrap();
    assert_eq!((listed.len(), listed[0].version.as_str()), (1, "2099.1.2"));
    assert_eq!(
        listed[0].published_at,
        Some("2099-01-02T00:00:00Z".parse().unwrap())
    );
    let sums = String::from_utf8(source.fetch("2099.1.2", CHECKSUMS, 1 << 20).unwrap()).unwrap();
    let meta = source.fetch("2099.1.2", METADATA, 1 << 20).unwrap();
    assert!(covered(&sums, METADATA, &meta));
    assert!(SignedMetadata::read(&meta, "2099.1.2").unwrap().security);
    let name = fixture::archive_name("2099.1.2");
    assert!(covered(&sums, &name, &std::fs::read(&archive).unwrap()));

    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    unpacked(&archive, &bin);
    assert_eq!(version(&bin.join("gruntas")), "2099.1.2");
    assert!(bin.join("gruntas-mcp").exists());
    assert_ne!(
        version(Path::new(env!("CARGO_BIN_EXE_gruntas"))),
        "2099.1.2",
        "the build it was copied from is unchanged"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// R-AUP-21: a broken fixture release's binaries exit at once, failing.
#[test]
fn r_aup_21_a_broken_fixture_release_exits_at_once() {
    let root = scratch("broken");
    let releases = Releases::new(&root.join("releases"));
    let archive = releases.broken("2099.1.3", "2099-01-03T00:00:00Z");
    assert_eq!(
        DirSource(releases.dir.clone()).releases().unwrap()[0].version,
        "2099.1.3"
    );
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    unpacked(&archive, &bin);
    let started = Instant::now();
    let status = Command::new(bin.join("gruntas"))
        .args(["host", "serve"])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(3));
    assert!(started.elapsed() < Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&root);
}
