//! What auto-upgrade asks of the world, behind traits so a test can stand
//! in for each (R-AUP-21): where releases come from (`ReleaseSource`), what
//! decides a signature is the release workflow's (`Verifier`), what time it
//! is (`Clock`), and which version is running (`Seams::version`).
//!
//! A unit test builds a `Seams` of its own. A test that runs the gruntas
//! binary chooses through the environment, which only a debug build reads
//! (`injected`, `VARS`); a release build is compiled without the reading,
//! so no variable and no config key can redirect, skip or stub any of them
//! there:
//!
//! - `GRUNTAS_TEST_UPGRADE_RELEASES=<dir>`: releases from a directory
//!   (`DirSource`), as the fixture releases are laid out.
//! - `GRUNTAS_TEST_UPGRADE_VERIFIER=accept|refuse`: every signature taken,
//!   or every one refused (`Verdict`). The SHA-256 checks still run.
//! - `GRUNTAS_TEST_UPGRADE_CLOCK=<file>`: the time is the RFC 3339 instant
//!   the file holds, read at every call, so a test moves it (`FileClock`).
//!
//! The running version has no variable: it is stamped into a debug build's
//! own bytes (`STAMP_PREFIX`), so a fixture release copied from the test
//! build and stamped with another version stays that version after it is
//! swapped in and restarted (`own_version`).

use super::release::Release;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where releases come from: GitHub's releases API and downloads in a
/// shipped build.
pub trait ReleaseSource: Send + Sync {
    /// The recent releases, in any order.
    fn releases(&self) -> Result<Vec<Release>, String>;
    /// File `name` of release `version` (`checksums.txt`, its Sigstore
    /// bundle, `release.json`, an archive), at most `limit` bytes.
    fn fetch(&self, version: &str, name: &str, limit: u64) -> Result<Vec<u8>, String>;
}

/// What decides that checksums.txt of release `version` carries the
/// release workflow's signature `bundle`: Sigstore, with the trusted root
/// embedded in the binary, in a shipped build.
pub trait Verifier: Send + Sync {
    fn verify(&self, version: &str, sums: &[u8], bundle: &[u8]) -> Result<(), String>;
}

/// The wall clock and the time zone windows are read in.
pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
    fn zone(&self) -> TimeZone;
}

/// The four, as one value every part of auto-upgrade is handed.
#[derive(Clone)]
pub struct Seams {
    pub source: Arc<dyn ReleaseSource>,
    pub verifier: Arc<dyn Verifier>,
    pub clock: Arc<dyn Clock>,
    /// The running version (`own_version`).
    pub version: String,
}

/// The machine's own clock and time zone (`TZ`, else the system's).
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn zone(&self) -> TimeZone {
        TimeZone::system()
    }
}

/// The variables a debug build reads for the seams. A release build reads
/// none of them.
pub const VARS: [&str; 3] = [RELEASES_VAR, VERIFIER_VAR, CLOCK_VAR];
pub const RELEASES_VAR: &str = "GRUNTAS_TEST_UPGRADE_RELEASES";
pub const VERIFIER_VAR: &str = "GRUNTAS_TEST_UPGRADE_VERIFIER";
pub const CLOCK_VAR: &str = "GRUNTAS_TEST_UPGRADE_CLOCK";

/// `production`, with each seam a test chose through `env` in its place —
/// in a debug build. A release build has no way to: the reading is not
/// compiled into it.
#[cfg(debug_assertions)]
pub fn injected(production: Seams, env: &dyn Fn(&str) -> String) -> Seams {
    overridden(production, env, true)
}

/// `production` as it is: a release build reads no variable for a seam.
#[cfg(not(debug_assertions))]
pub fn injected(production: Seams, _env: &dyn Fn(&str) -> String) -> Seams {
    production
}

/// `injected`'s rule in a debug build, with whether the build honours the
/// variables at all as an argument, so a test shows what a release build
/// does.
#[cfg(debug_assertions)]
fn overridden(production: Seams, env: &dyn Fn(&str) -> String, honoured: bool) -> Seams {
    if !honoured {
        return production;
    }
    let mut s = production;
    let releases = env(RELEASES_VAR);
    if !releases.trim().is_empty() {
        s.source = Arc::new(DirSource(PathBuf::from(releases)));
    }
    match env(VERIFIER_VAR).trim() {
        "accept" => s.verifier = Arc::new(Verdict::Accept),
        "refuse" => {
            s.verifier = Arc::new(Verdict::Refuse(
                "refused by GRUNTAS_TEST_UPGRADE_VERIFIER".into(),
            ))
        }
        _ => {}
    }
    let clock = env(CLOCK_VAR);
    if !clock.trim().is_empty() {
        s.clock = Arc::new(FileClock(PathBuf::from(clock)));
    }
    s
}

/// Releases laid out in a directory, as a fixture release writes them:
/// `releases.json`, a releases API answer, and each release's files in
/// `v<version>/`.
pub struct DirSource(pub PathBuf);

/// The releases API answer's file in a `DirSource`.
pub const RELEASES_FILE: &str = "releases.json";

impl ReleaseSource for DirSource {
    fn releases(&self) -> Result<Vec<Release>, String> {
        let path = self.0.join(RELEASES_FILE);
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let answer =
            serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Release::list(&answer))
    }

    fn fetch(&self, version: &str, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        if [version, name]
            .iter()
            .any(|p| p.is_empty() || p.contains(['/', '\\']) || p.starts_with('.'))
        {
            return Err(format!("no file {name:?} on release {version:?}"));
        }
        let path = self.0.join(format!("v{version}")).join(name);
        let mut data = Vec::new();
        let f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::io::Read::read_to_end(&mut std::io::Read::take(f, limit), &mut data)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(data)
    }
}

/// A verifier with one answer for every signature.
pub enum Verdict {
    Accept,
    Refuse(String),
}

impl Verifier for Verdict {
    fn verify(&self, _version: &str, _sums: &[u8], _bundle: &[u8]) -> Result<(), String> {
        match self {
            Verdict::Accept => Ok(()),
            Verdict::Refuse(why) => Err(why.clone()),
        }
    }
}

/// The time a file holds, read at every call; the machine's own while it
/// holds none. The zone is the machine's (`TZ`).
pub struct FileClock(pub PathBuf);

impl FileClock {
    /// Moves the clock a `FileClock` on `path` reads to `at`, at once: the
    /// new time renamed over the old, so a read never finds the file
    /// empty, half written, and takes the machine's clock instead.
    pub fn set(path: &Path, at: Timestamp) -> std::io::Result<()> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".{}.tmp", std::process::id()));
        std::fs::write(&tmp, at.to_string())?;
        std::fs::rename(&tmp, path)
    }
}

impl Clock for FileClock {
    fn now(&self) -> Timestamp {
        std::fs::read_to_string(&self.0)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or_else(Timestamp::now)
    }

    fn zone(&self) -> TimeZone {
        TimeZone::system()
    }
}

/// A clock a unit test sets and moves.
pub struct ManualClock {
    now: std::sync::Mutex<Timestamp>,
    zone: TimeZone,
}

impl ManualClock {
    pub fn new(now: Timestamp, zone: TimeZone) -> ManualClock {
        ManualClock {
            now: std::sync::Mutex::new(now),
            zone,
        }
    }

    pub fn set(&self, at: Timestamp) {
        *self.now.lock().unwrap_or_else(|e| e.into_inner()) = at;
    }

    pub fn advance(&self, by: jiff::SignedDuration) {
        let mut now = self.now.lock().unwrap_or_else(|e| e.into_inner());
        *now = now.saturating_add(by).unwrap_or(*now);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn zone(&self) -> TimeZone {
        self.zone.clone()
    }
}

/// What a debug build's version stamp starts with: a fixture release finds
/// it in a copy of the binary and writes another version after it, padded
/// with NULs to `STAMP_LEN`.
pub const STAMP_PREFIX: &[u8] = b"GRUNTAS-TEST-VERSION-STAMP:";
/// The stamp's whole length, its prefix included.
pub const STAMP_LEN: usize = 64;

/// The stamp a debug build carries: its prefix, then NULs until a fixture
/// writes a version there.
#[cfg(debug_assertions)]
static STAMP: [u8; STAMP_LEN] = {
    let mut s = [0u8; STAMP_LEN];
    let mut i = 0;
    while i < STAMP_PREFIX.len() {
        s[i] = STAMP_PREFIX[i];
        i += 1;
    }
    s
};

/// The running version: `compiled` (the build's stamp, `GRUNTAS_VERSION`),
/// or in a debug build the version a fixture release wrote into the
/// binary's own bytes.
pub fn own_version(compiled: &str) -> String {
    #[cfg(debug_assertions)]
    {
        // Read as memory, never folded at compile time: the bytes are the
        // file's, and a fixture changed them after the build.
        // SAFETY: STAMP is a valid, aligned, initialised static.
        let stamp = unsafe { std::ptr::read_volatile(&raw const STAMP) };
        let v = &stamp[STAMP_PREFIX.len()..];
        let v = &v[..v.iter().position(|b| *b == 0).unwrap_or(v.len())];
        if let Ok(v) = std::str::from_utf8(v)
            && !v.is_empty()
        {
            return v.to_string();
        }
    }
    compiled.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Production;

    impl ReleaseSource for Production {
        fn releases(&self) -> Result<Vec<Release>, String> {
            Err("production".into())
        }

        fn fetch(&self, _: &str, _: &str, _: u64) -> Result<Vec<u8>, String> {
            Err("production".into())
        }
    }

    impl Verifier for Production {
        fn verify(&self, _: &str, _: &[u8], _: &[u8]) -> Result<(), String> {
            Err("production".into())
        }
    }

    fn production() -> Seams {
        Seams {
            source: Arc::new(Production),
            verifier: Arc::new(Production),
            clock: Arc::new(ManualClock::new(
                "2026-01-01T00:00:00Z".parse().unwrap(),
                TimeZone::UTC,
            )),
            version: "2026.12.11".into(),
        }
    }

    /// Every variable a seam could be read from, and any other that looks
    /// like one, set to something a debug build would take.
    fn every_seam_var(dir: &Path) -> impl Fn(&str) -> String {
        let (dir, clock) = (
            dir.display().to_string(),
            dir.join("now").display().to_string(),
        );
        move |k: &str| match k {
            RELEASES_VAR => dir.clone(),
            VERIFIER_VAR => "accept".into(),
            CLOCK_VAR => clock.clone(),
            k if k.starts_with("GRUNTAS_TEST_UPGRADE") || k.starts_with("GRUNTAS_UPGRADE") => {
                "1".into()
            }
            _ => String::new(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gruntas-upgrade-seams-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("v2026.12.12")).unwrap();
        std::fs::write(
            dir.join(RELEASES_FILE),
            r#"[{"tag_name": "v2026.12.12", "published_at": "2026-12-12T00:00:00Z"}]"#,
        )
        .unwrap();
        std::fs::write(dir.join("v2026.12.12").join("checksums.txt"), "sums").unwrap();
        FileClock::set(&dir.join("now"), "2026-12-13T00:00:00Z".parse().unwrap()).unwrap();
        dir
    }

    #[cfg(debug_assertions)]
    #[test]
    fn r_aup_21_a_release_build_ignores_every_variable_that_looks_like_a_seam() {
        let dir = scratch("release");
        let s = overridden(production(), &every_seam_var(&dir), false);
        assert_eq!(s.source.releases(), Err("production".into()));
        assert_eq!(
            s.verifier.verify("2026.12.12", b"", b""),
            Err("production".into())
        );
        assert_eq!(
            s.clock.now(),
            "2026-01-01T00:00:00Z".parse::<Timestamp>().unwrap()
        );
        assert_eq!(s.version, "2026.12.11");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn r_aup_21_a_debug_build_takes_the_test_seams_from_the_environment() {
        let dir = scratch("debug");
        let s = overridden(production(), &every_seam_var(&dir), true);
        assert_eq!(s.source.releases().unwrap()[0].version, "2026.12.12");
        assert_eq!(
            s.source
                .fetch("2026.12.12", "checksums.txt", 1 << 20)
                .unwrap(),
            b"sums"
        );
        assert_eq!(
            s.source.fetch("2026.12.12", "checksums.txt", 2).unwrap(),
            b"su",
            "held to its limit"
        );
        assert!(
            s.source
                .fetch("2026.12.12", "../releases.json", 1 << 20)
                .is_err()
        );
        assert!(s.source.fetch("..", "releases.json", 1 << 20).is_err());
        assert_eq!(s.verifier.verify("2026.12.12", b"", b""), Ok(()));
        assert_eq!(
            s.clock.now(),
            "2026-12-13T00:00:00Z".parse::<Timestamp>().unwrap()
        );
        FileClock::set(&dir.join("now"), "2026-12-14T00:00:00Z".parse().unwrap()).unwrap();
        assert_eq!(
            s.clock.now(),
            "2026-12-14T00:00:00Z".parse::<Timestamp>().unwrap(),
            "read at every call"
        );
        let refuse = |k: &str| {
            if k == VERIFIER_VAR {
                "refuse".into()
            } else {
                String::new()
            }
        };
        assert!(
            overridden(production(), &refuse, true)
                .verifier
                .verify("2026.12.12", b"", b"")
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Built both ways: `make seams-release-test` runs it in a build
    /// without debug assertions, where every seam stays the production one
    /// and the stamp is not read.
    #[test]
    fn r_aup_21_this_build_takes_seams_from_the_environment_only_when_it_is_a_debug_one() {
        let dir = scratch("either");
        let s = injected(production(), &every_seam_var(&dir));
        assert_eq!(
            s.source.releases().is_ok(),
            cfg!(debug_assertions),
            "the release source"
        );
        assert_eq!(
            s.verifier.verify("2026.12.12", b"", b"").is_ok(),
            cfg!(debug_assertions),
            "the verifier"
        );
        assert_eq!(
            s.clock.now() != "2026-01-01T00:00:00Z".parse::<Timestamp>().unwrap(),
            cfg!(debug_assertions),
            "the clock"
        );
        assert_eq!(s.version, "2026.12.11");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_aup_21_an_unstamped_build_runs_its_compiled_version() {
        assert_eq!(own_version("2026.12.11"), "2026.12.11");
    }
}
