//! Fixture releases for auto-upgrade's tests (R-AUP-21): a directory laid
//! out as the debug build's release source reads it (`DirSource`), with
//! releases published into it as the release workflow publishes them —
//! the platform's archive, `release.json`, `checksums.txt` covering both,
//! and a stand-in Sigstore bundle, which `GRUNTAS_TEST_UPGRADE_VERIFIER=
//! accept` takes.
//!
//! - `healthy`: a copy of this test build's `gruntas` with another version
//!   stamped into its bytes (`autoupgrade::seams::STAMP_PREFIX`), so it runs
//!   and says that version, also after it is swapped in and restarted; and
//!   a `gruntas-mcp` script that says the version (the debug `gruntas-mcp`
//!   is as large as `gruntas`, and no daemon runs it).
//! - `broken`: a `gruntas` and `gruntas-mcp` that exit at once with 3.
//!
//! A test points the gruntas it runs at the directory with `env`, and
//! moves its clock with `Releases::clock` (`FileClock`).
#![allow(dead_code)] // Each ticket's tests use what they need of it.

use gruntas_api::autoupgrade::release::{
    CHECKSUMS, CHECKSUMS_BUNDLE, METADATA, PluginBundles, SignedMetadata,
};
use gruntas_api::autoupgrade::seams::{
    CLOCK_VAR, FileClock, RELEASES_FILE, RELEASES_VAR, STAMP_LEN, STAMP_PREFIX, VERIFIER_VAR,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The release source's directory, and the clock file beside it.
pub struct Releases {
    pub dir: PathBuf,
}

/// A file in a release's archive: its name, bytes and mode.
pub type Entry = (String, Vec<u8>, u32);

impl Releases {
    /// An empty release source in `dir`, made afresh.
    pub fn new(dir: &Path) -> Releases {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(RELEASES_FILE), "[]").unwrap();
        Releases {
            dir: dir.to_path_buf(),
        }
    }

    /// The variables that point a debug gruntas at these releases, take
    /// their stand-in signature, and read the time from `clock`.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            (RELEASES_VAR, self.dir.display().to_string()),
            (VERIFIER_VAR, "accept".into()),
            (CLOCK_VAR, self.clock_file().display().to_string()),
        ]
    }

    fn clock_file(&self) -> PathBuf {
        self.dir.join("clock")
    }

    /// Moves the clock every gruntas pointed here reads to `at`.
    pub fn clock(&self, at: &str) {
        FileClock::set(&self.clock_file(), at.parse().unwrap()).unwrap();
    }

    /// A healthy release `version`, published at `published_at` (RFC 3339):
    /// its `gruntas` this test build stamped with `version`, its
    /// `gruntas-mcp` a script that says the version. A release says it
    /// fixes a security issue when `security`.
    pub fn healthy(&self, version: &str, published_at: &str, security: bool) -> PathBuf {
        let archive = self.release_dir(version).join(archive_name(version));
        std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&archive);
        let built = healthy_archive(version);
        // Linked where it can be; another file system's copy otherwise.
        std::fs::hard_link(&built, &archive)
            .or_else(|_| std::fs::copy(&built, &archive).map(drop))
            .unwrap();
        self.publish_archive(version, published_at, security);
        archive
    }

    /// A release `version` whose binaries exit at once with 3.
    pub fn broken(&self, version: &str, published_at: &str) -> PathBuf {
        let script = b"#!/bin/sh\nexit 3\n".to_vec();
        self.publish(
            version,
            published_at,
            false,
            vec![
                ("gruntas".into(), script.clone(), 0o755),
                ("gruntas-mcp".into(), script, 0o755),
            ],
        )
    }

    /// Release `version` with `files` in its archive, as the release
    /// workflow lays one out; answers the archive's path.
    pub fn publish(
        &self,
        version: &str,
        published_at: &str,
        security: bool,
        files: Vec<Entry>,
    ) -> PathBuf {
        let at = self.release_dir(version);
        std::fs::create_dir_all(&at).unwrap();
        let archive = at.join(archive_name(version));
        write_archive(&archive, &files);
        self.publish_archive(version, published_at, security);
        archive
    }

    /// Release `version`, already published, given its plugin bundles'
    /// archive (`plugin_bundle`): named in its `release.json` and covered
    /// with it by its checksums, as the release workflow publishes them.
    pub fn with_plugins(&self, version: &str) {
        let at = self.release_dir(version);
        let bundles = PluginBundles::named(version);
        std::fs::write(at.join(&bundles.archive), plugin_bundle(version)).unwrap();
        let mut metadata: SignedMetadata =
            serde_json::from_slice(&std::fs::read(at.join(METADATA)).unwrap()).unwrap();
        metadata.plugins = Some(bundles.clone());
        std::fs::write(at.join(METADATA), serde_json::to_vec(&metadata).unwrap()).unwrap();
        let sums: String = [archive_name(version), METADATA.into(), bundles.archive]
            .iter()
            .map(|n| format!("{}  {n}\n", sha256(&std::fs::read(at.join(n)).unwrap())))
            .collect();
        std::fs::write(at.join(CHECKSUMS), sums).unwrap();
    }

    /// Release `version` taken off the list, as a release pulled during
    /// its soak is.
    pub fn pull(&self, version: &str) {
        let list_path = self.dir.join(RELEASES_FILE);
        let mut list: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
        list.retain(|r| r["tag_name"] != format!("v{version}"));
        std::fs::write(&list_path, serde_json::to_vec(&list).unwrap()).unwrap();
    }

    /// Where release `version`'s files are.
    pub fn release_dir(&self, version: &str) -> PathBuf {
        self.dir.join(format!("v{version}"))
    }

    /// Release `version`, its archive in place: its `release.json`, the
    /// checksums covering both, the stand-in bundle, and its entry in the
    /// list.
    fn publish_archive(&self, version: &str, published_at: &str, security: bool) {
        let at = self.release_dir(version);
        let metadata = SignedMetadata {
            version: version.into(),
            security,
            plugins: None::<PluginBundles>,
        };
        std::fs::write(at.join(METADATA), serde_json::to_vec(&metadata).unwrap()).unwrap();
        let sums: String = [archive_name(version), METADATA.into()]
            .iter()
            .map(|n| format!("{}  {n}\n", sha256(&std::fs::read(at.join(n)).unwrap())))
            .collect();
        std::fs::write(at.join(CHECKSUMS), sums).unwrap();
        std::fs::write(at.join(CHECKSUMS_BUNDLE), "{}").unwrap();
        let list_path = self.dir.join(RELEASES_FILE);
        let mut list: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
        list.retain(|r| r["tag_name"] != format!("v{version}"));
        list.push(json!({ "tag_name": format!("v{version}"), "published_at": published_at, "draft": false, "prerelease": false }));
        std::fs::write(&list_path, serde_json::to_vec(&list).unwrap()).unwrap();
    }
}

/// A healthy release's archive for `version`, built once for this test
/// build and kept in the target's scratch directory: a debug build is
/// hundreds of megabytes, which every test copying, hashing and packing
/// again would take most of a minute over.
fn healthy_archive(version: &str) -> PathBuf {
    let archive = built_dir(version).join(archive_name(version));
    once(&archive, |tmp| {
        let mcp = format!("#!/bin/sh\necho {version}\n").into_bytes();
        write_archive(
            tmp,
            &[
                ("gruntas".into(), stamped(version), 0o755),
                ("gruntas-mcp".into(), mcp, 0o755),
            ],
        );
    });
    archive
}

/// The scratch directory of what this test build makes for `version`,
/// named after the build, so a rebuild makes it again.
pub fn built_dir(version: &str) -> PathBuf {
    let exe = std::fs::metadata(env!("CARGO_BIN_EXE_gruntas")).unwrap();
    let built = exe
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("auto-upgrade-fixtures")
        .join(format!("{}-{built}-{version}", exe.len()))
}

/// Makes `path` with `make` (given a name of its own to write) unless it is
/// there, once for every test process of the build: under a lock they all
/// take, and never replaced once made. nextest runs each test in a process
/// of its own, and a test linking the file while another renamed a second
/// copy over it found it unlinked under its name (NotFound).
pub fn once(path: &Path, make: impl FnOnce(&Path)) {
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".lock"))
        .unwrap();
    lock.lock().unwrap();
    if path.exists() {
        return;
    }
    // The thread's too: tests in one process may build at once.
    let me = format!("{}-{:?}", std::process::id(), std::thread::current().id())
        .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "");
    let tmp = dir.join(format!(".{}.{me}", path.file_name().unwrap().display()));
    make(&tmp);
    std::fs::rename(&tmp, path).unwrap();
}

/// The full build's archive for this platform, as the release names it
/// (`cli::upgrade::archive_name`).
pub fn archive_name(version: &str) -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("gruntas_{version}_{os}_{arch}.tar.gz")
}

/// This test build's `gruntas` with `version` written into its stamp.
pub fn stamped(version: &str) -> Vec<u8> {
    assert!(
        version.len() <= STAMP_LEN - STAMP_PREFIX.len(),
        "{version} is longer than the stamp holds"
    );
    let mut bin = std::fs::read(env!("CARGO_BIN_EXE_gruntas")).unwrap();
    let at: Vec<usize> = bin
        .windows(STAMP_PREFIX.len())
        .enumerate()
        .filter(|(_, w)| w[0] == STAMP_PREFIX[0] && *w == STAMP_PREFIX)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        at.len(),
        1,
        "the debug build carries its version stamp once"
    );
    let slot = &mut bin[at[0] + STAMP_PREFIX.len()..at[0] + STAMP_LEN];
    slot.fill(0);
    slot[..version.len()].copy_from_slice(version.as_bytes());
    bin
}

/// A gzipped tar of `files`, stored rather than compressed: a debug build
/// is hundreds of megabytes, and nothing here is about the compression.
fn write_archive(path: &Path, files: &[Entry]) {
    let gz = flate2::write::GzEncoder::new(
        std::fs::File::create(path).unwrap(),
        flate2::Compression::none(),
    );
    let mut tar = tar::Builder::new(gz);
    for (name, data, mode) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(*mode);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        tar.append_data(&mut h, name, &data[..]).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap();
}

/// A release's plugin bundles' archive for `version`: each harness's
/// bundle, its manifest saying the version, which the fake harness CLIs
/// (tests/fixtures/plugins) take as the copy they installed.
pub fn plugin_bundle(version: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for name in [
        "claude-code/plugin.json",
        "codex/plugin.json",
        "pi/package.json",
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(version.len() as u64);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        tar.append_data(&mut h, name, version.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

pub fn sha256(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The files of `archive`, by name.
pub fn unpack(archive: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut a = tar::Archive::new(flate2::read::GzDecoder::new(
        std::fs::File::open(archive).unwrap(),
    ));
    for e in a.entries().unwrap() {
        let mut e = e.unwrap();
        let name = e.path().unwrap().display().to_string();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut e, &mut data).unwrap();
        out.push((name, data));
    }
    out
}
