//! Auto-upgrade's side in the CLI crate (the contract is
//! `gruntas_api::autoupgrade`): the production seams, and the stubs the
//! later tickets fill. Nothing here runs yet: `spawn_checker` starts no
//! thread and `stage` stages nothing.
//!
//! - `seams`: the GitHub releases API and downloads (`GitHub`), the
//!   Sigstore verifier `gruntas upgrade` already uses (`Sigstore`), the
//!   system clock and this build's version, with a test's stand-ins in
//!   their place in a debug build (`autoupgrade::seams::injected`).
//! - `stage` (AU02): a release downloaded, verified and staged beside the
//!   live binaries; `gruntas upgrade` and the checker share it.
//! - `spawn_checker` (AU04): the check-and-stage supervisor thread that
//!   `gruntas host serve` starts.

use super::{agent, RELEASES_API, RELEASE_DOWNLOAD};
use gruntas_api::autoupgrade::release::Release;
use gruntas_api::autoupgrade::seams::{self, Clock, ReleaseSource, Seams, SystemClock, Verifier};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The releases API and the release downloads on GitHub.
pub(crate) struct GitHub;

impl ReleaseSource for GitHub {
    fn releases(&self) -> Result<Vec<Release>, String> {
        let mut res = agent(Duration::from_secs(30)).get(RELEASES_API).header("Accept", "application/vnd.github+json").call().map_err(|e| format!("could not reach {RELEASES_API}: {e}"))?;
        if res.status().as_u16() != 200 {
            return Err(format!("the release API answered HTTP {}", res.status().as_u16()));
        }
        let answer = res.body_mut().with_config().limit(16 << 20).read_json().map_err(|e| format!("the release API answered something unreadable: {e}"))?;
        Ok(Release::list(&answer))
    }

    fn fetch(&self, version: &str, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        let url = format!("{RELEASE_DOWNLOAD}/v{version}/{name}");
        let mut res = agent(Duration::from_secs(300)).get(&url).call().map_err(|e| format!("could not reach {url}: {e}"))?;
        if res.status().as_u16() != 200 {
            return Err(format!("{url} answered HTTP {}", res.status().as_u16()));
        }
        let mut data = Vec::new();
        res.body_mut().as_reader().take(limit).read_to_end(&mut data).map_err(|e| format!("the download from {url} broke off: {e}"))?;
        Ok(data)
    }
}

/// The Sigstore bundle of checksums.txt, checked against the release
/// workflow's identity with the trusted root embedded in this binary, as
/// `gruntas upgrade` checks it.
pub(crate) struct Sigstore;

impl Verifier for Sigstore {
    fn verify(&self, version: &str, sums: &[u8], bundle: &[u8]) -> Result<(), String> {
        super::sigstore::verify(sums, bundle, &super::sigstore::identity(version))
    }
}

/// The seams a shipped build runs on, and in a debug build any a test
/// chose through `env` in their place.
pub(crate) fn seams(env: &dyn Fn(&str) -> String) -> Seams {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let production = Seams { source: Arc::new(GitHub), verifier: Arc::new(Sigstore), clock, version: seams::own_version(crate::cli::VERSION) };
    seams::injected(production, env)
}

/// AU02 fills this: release `release` downloaded through `seams`, its
/// checksums.txt verified and its archive checked against it, as `gruntas
/// upgrade` verifies one (R-AUP-6), and its binaries and plugin bundles
/// staged in `dir` beside the live ones under fresh, exclusively created
/// names, fsynced and checked complete, then recorded as `staged` in the
/// binary-state record. The live binaries and any earlier staging are left
/// untouched on failure. Answers the version staged.
#[allow(dead_code)] // AU02 and AU04 call it.
pub(crate) fn stage(seams: &Seams, dir: &Path, release: &Release) -> Result<String, String> {
    let _ = (seams, dir);
    Err(format!("staging {} is not built yet", release.version))
}

/// What the checker is handed by `gruntas host serve`.
#[allow(dead_code)] // AU04 reads them.
pub(crate) struct Checker {
    pub seams: Seams,
    /// The daemon's gruntas home: its `cache/update-check.json` holds the
    /// last check and since when a restart is pending.
    pub home: PathBuf,
    /// The live binaries' directory, from the daemon's own path as it
    /// started (R-AUP-11).
    pub dir: PathBuf,
}

/// AU04 fills this: the check-and-stage supervisor, a thread of its own
/// beside the daemon's (whose loop is single-threaded and is never held up
/// by it). It checks the releases when the daemon starts and whenever the
/// last check is 6 hours old (R-AUP-4), reads the settings again each time
/// (R-AUP-3), and stages the newest eligible release (`policy`, `stage`).
/// None while it starts no thread, as now.
pub(crate) fn spawn_checker(checker: Checker) -> Option<std::thread::JoinHandle<()>> {
    let _ = checker;
    None
}
