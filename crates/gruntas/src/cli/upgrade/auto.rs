//! Auto-upgrade's side in the CLI crate (the contract is
//! `gruntas_api::autoupgrade`): the production seams, staging, and the
//! checker's stub. Every build has the seams, since `gruntas upgrade` runs
//! on them; staging is Unix's, and the checker the full build's.
//!
//! - `seams`: the GitHub releases API and downloads (`GitHub`), the
//!   Sigstore verifier `gruntas upgrade` already uses (`Sigstore`), the
//!   system clock and this build's version, with a test's stand-ins in
//!   their place in a debug build (`autoupgrade::seams::injected`).
//! - `stage`: a release downloaded, verified and staged beside the live
//!   binaries (`autoupgrade::place::stage`); `gruntas upgrade` and the
//!   checker share it, and the swap is `autoupgrade::place::swap`.
//! - `spawn_checker` (AU04): the check-and-stage supervisor thread that
//!   `gruntas host serve` starts.

use super::{agent, RELEASES_API, RELEASE_DOWNLOAD};
use gruntas_api::autoupgrade::release::Release;
use gruntas_api::autoupgrade::seams::{self, Clock, ReleaseSource, Seams, SystemClock, Verifier};
#[cfg(all(feature = "harness", unix))]
use gruntas_harness::daemon::upgrade::Options;
use std::io::Read;
#[cfg(unix)]
use std::path::Path;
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

/// Release `release` downloaded through `seams`, its checksums.txt
/// verified and its archive checked against it, as `gruntas upgrade`
/// verifies one (R-AUP-6), and its binaries staged in `dir` beside the live
/// ones under fresh, exclusively created names, fsynced and checked
/// complete, then recorded as `staged` in the binary-state record
/// (`autoupgrade::place::stage`). The live binaries and any earlier staging
/// are left untouched on failure. Answers the version staged.
#[cfg(unix)]
#[allow(dead_code)] // AU04's checker calls it.
pub(crate) fn stage(seams: &Seams, dir: &Path, release: &Release) -> Result<String, String> {
    super::stage(seams, dir, &release.version).map_err(|e| e.fix())
}

/// AU04 fills this: the check-and-stage supervisor, a thread of its own
/// beside the daemon's (whose loop is single-threaded and is never held up
/// by it). It checks the releases when the daemon starts and whenever the
/// last check is 6 hours old (R-AUP-4), reads the settings again each time
/// (R-AUP-3), and stages the newest eligible release (`policy`, `stage`),
/// only where `opts.supported` is `Ok`. It is handed the daemon's hook
/// options: its binary's path (whose directory holds the live binaries),
/// its home, the seams, and whether auto-upgrade is supported here. None
/// while it starts no thread, as now.
#[cfg(all(feature = "harness", unix))]
pub(crate) fn spawn_checker(opts: Options) -> Option<std::thread::JoinHandle<()>> {
    let _ = opts;
    None
}
