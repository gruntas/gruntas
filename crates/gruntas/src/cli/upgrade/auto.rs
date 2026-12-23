//! Auto-upgrade's side in the CLI crate (the contract is
//! `gruntas_api::autoupgrade`): the production seams, staging, and the
//! checker. Every build has the seams, since `gruntas upgrade` runs
//! on them; staging is Unix's, and the checker the full build's.
//!
//! - `seams`: the GitHub releases API and downloads (`GitHub`), the
//!   Sigstore verifier `gruntas upgrade` already uses (`Sigstore`), the
//!   system clock and this build's version, with a test's stand-ins in
//!   their place in a debug build (`autoupgrade::seams::injected`).
//! - `stage`: a release downloaded, verified and staged beside the live
//!   binaries (`autoupgrade::place::stage`); `gruntas upgrade` and the
//!   checker share it, and the swap is `autoupgrade::place::swap`.
//! - `spawn_checker`: the check-and-stage supervisor thread that `gruntas
//!   host serve` starts (R-AUP-4 to R-AUP-7).

use super::{RELEASE_DOWNLOAD, RELEASES_API, agent};
#[cfg(all(feature = "harness", unix))]
use gruntas_api::autoupgrade::home;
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
        let mut res = agent(Duration::from_secs(30))
            .get(RELEASES_API)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("could not reach {RELEASES_API}: {e}"))?;
        if res.status().as_u16() != 200 {
            return Err(format!(
                "the release API answered HTTP {}",
                res.status().as_u16()
            ));
        }
        let answer = res
            .body_mut()
            .with_config()
            .limit(16 << 20)
            .read_json()
            .map_err(|e| format!("the release API answered something unreadable: {e}"))?;
        Ok(Release::list(&answer))
    }

    fn fetch(&self, version: &str, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        let url = format!("{RELEASE_DOWNLOAD}/v{version}/{name}");
        let mut res = agent(Duration::from_secs(300))
            .get(&url)
            .call()
            .map_err(|e| format!("could not reach {url}: {e}"))?;
        if res.status().as_u16() != 200 {
            return Err(format!("{url} answered HTTP {}", res.status().as_u16()));
        }
        let mut data = Vec::new();
        res.body_mut()
            .as_reader()
            .take(limit)
            .read_to_end(&mut data)
            .map_err(|e| format!("the download from {url} broke off: {e}"))?;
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
    let production = Seams {
        source: Arc::new(GitHub),
        verifier: Arc::new(Sigstore),
        clock,
        version: seams::own_version(crate::cli::VERSION),
    };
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
#[cfg_attr(not(feature = "harness"), allow(dead_code))] // The checker calls it.
pub(crate) fn stage(seams: &Seams, dir: &Path, release: &Release) -> Result<String, String> {
    super::stage(seams, dir, &release.version).map_err(|e| e.fix())
}

/// How long after the last check the next one is due (R-AUP-4), before
/// each daemon's random delay.
#[cfg(all(feature = "harness", unix))]
const CHECK_EVERY: jiff::SignedDuration = jiff::SignedDuration::from_hours(6);
/// The most random delay a daemon adds to it, so machines do not all ask
/// at once.
#[cfg(all(feature = "harness", unix))]
const MOST_DELAY: u64 = 30 * 60;
/// How often the checker looks whether a check is due, and keeps the
/// home's pending-since current. A debug build's test moves its clock by
/// seconds, not minutes.
#[cfg(all(feature = "harness", unix))]
const LOOK: Duration = if cfg!(debug_assertions) {
    Duration::from_millis(500)
} else {
    Duration::from_secs(60)
};

/// The check-and-stage supervisor, a thread of its own beside the daemon's
/// (whose loop is single-threaded and is never held up by it), started only
/// where auto-upgrade is supported (R-AUP-1). It checks the releases when
/// the daemon starts and whenever the last check, shared with the daily
/// notice (`home::HomeState::checked_at`), is 6 hours old plus this
/// daemon's random delay of up to 30 minutes (R-AUP-4); reads the settings
/// again each time (R-AUP-3); and stages the newest eligible release
/// (`check`). Between checks it keeps the home's pending-since current
/// with the binaries' record, which another home's daemon may have staged
/// in. Gone with the process.
#[cfg(all(feature = "harness", unix))]
pub(crate) fn spawn_checker(opts: Options) -> Option<std::thread::JoinHandle<()>> {
    if let Err(why) = &opts.supported {
        eprintln!("auto-upgrade does not run here: {why}");
        return None;
    }
    let delay = {
        use std::hash::{BuildHasher, Hasher};
        // Seeded afresh by every process: random enough to spread machines.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        jiff::SignedDuration::from_secs((h.finish() % (MOST_DELAY + 1)) as i64)
    };
    std::thread::Builder::new()
        .name("gruntas-upgrade-check".into())
        .spawn(move || {
            // Each check is the last one, whatever it found: one that
            // failed is tried again at the next, not in a loop, and one that
            // found auto-upgrade off reads the settings again then.
            let mut tried: Option<jiff::Timestamp> = None;
            loop {
                let now = opts.seams.clock.now();
                // A last check in the future is a clock set back: not one.
                let last = home::read(&home::path(&opts.home)).checked().into_iter().chain(tried).filter(|t| *t <= now).max();
                let due = last.is_none_or(|l| now.duration_since(l) >= CHECK_EVERY + delay);
                if due {
                    tried = Some(now);
                    match check(&opts) {
                        Ok(Some(said)) => eprintln!("auto-upgrade: {said}"),
                        Ok(None) => {}
                        Err(e) => eprintln!("auto-upgrade: the check failed, and is tried again at the next one: {e}"),
                    }
                }
                if let Err(e) = keep_pending(&opts) {
                    eprintln!("auto-upgrade: {e}");
                }
                std::thread::sleep(LOOK);
            }
        })
        .map_err(|e| eprintln!("auto-upgrade: the checker could not start: {e}"))
        .ok()
}

/// One check (R-AUP-4 to R-AUP-7): when the settings, the receipt (adopted
/// once where it may be, R-AUP-2) and the record allow, the releases are
/// asked for and the check recorded as the home's last; the newest eligible
/// one (`policy::eligible`, its signed security marker read where the soak
/// would hold it) is staged beside the live binaries and marked a security
/// fix or not; and the home's pending-since set. Answers what it did, or
/// why it did nothing, to say in the log; an error is a failed check or
/// download, which changes nothing.
///
/// A release whose signature does not verify blocks auto-upgrade with the
/// error, and is not tried again; only a newer release is, or a person's
/// `gruntas upgrade`. A directory gruntas cannot write to is unsupported.
#[cfg(all(feature = "harness", unix))]
fn check(opts: &Options) -> Result<Option<String>, String> {
    use gruntas_api::autoupgrade::policy::{self, Held};
    use gruntas_api::autoupgrade::release::version_less;
    use gruntas_api::autoupgrade::{Mode, place, state};
    let seams = &opts.seams;
    let dir = opts
        .exe
        .parent()
        .ok_or_else(|| format!("{} is in no directory", opts.exe.display()))?;
    let mode = gruntas_harness::daemon::upgrade::settings(&opts.home)
        .map(|s| s.mode)
        .unwrap_or_else(|e| {
            eprintln!("auto-upgrade: {e}");
            Mode::Off
        });
    if mode == Mode::Off {
        return Ok(Some("off: nothing is checked".into()));
    }
    // A release binary with no receipt, where gruntas installs itself,
    // is adopted once; anywhere else it is not gruntas's to replace.
    if let Err(why) = place::adopt(
        &opts.exe,
        Path::new(&home_dir()),
        &seams.version,
        seams.clock.now(),
    ) {
        return Ok(Some(format!("unsupported: {why}")));
    }
    if !writable(dir) {
        return Ok(Some(format!(
            "unsupported: {} is not writable by you, so gruntas cannot stage a release beside it",
            dir.display()
        )));
    }
    if others_may_write(dir) {
        return Ok(Some(format!(
            "unsupported: others may write {}, so a release staged there could be swapped for theirs",
            dir.display()
        )));
    }
    let record = state::read(dir)?;
    // A block set by a release no newer than the running one is moot.
    let blocked = match policy::may_stage(&record, mode) {
        Ok(()) => None,
        Err(Held::Blocked(why)) => match record.halt.as_ref().and_then(|h| h.version.clone()) {
            Some(v) if version_less(&seams.version, &v) => Some((v, why)),
            Some(_) => {
                // Read again under the lock: a pause written since stays.
                state::modify(dir, |s| {
                    let moot = s
                        .halt
                        .as_ref()
                        .is_some_and(|h| h.kind == state::HaltKind::Blocked);
                    if moot {
                        s.halt = None;
                    }
                    ((), moot)
                })?;
                None
            }
            None => return Ok(Some(format!("blocked: {why}"))),
        },
        Err(Held::Paused(why)) => {
            return Ok(Some(format!("paused: {why}. gruntas upgrade resumes it")));
        }
        Err(held) => return Ok(Some(format!("not checked: {held:?}"))),
    };
    let releases = seams.source.releases()?;
    let now = seams.clock.now();
    // The notice's newest release and signed markers too: it shares the
    // check's time, so it reads what this one found.
    super::record_check(
        &home::path(&opts.home),
        &releases,
        &seams.version,
        &mut |v| security_marker(seams, v).ok(),
        now,
    )?;
    // Newer than these binaries are: a person's `gruntas upgrade` since the
    // daemon started is not replaced by an older release.
    let here = gruntas_harness::daemon::upgrade::newest_here(&seams.version, &record).to_string();
    let mut candidates: Vec<&Release> = releases
        .iter()
        .filter(|r| policy::eligible(r, true, &here, mode, &record.skipped, now))
        .collect();
    candidates.sort_by(|a, b| {
        if version_less(&a.version, &b.version) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Less
        }
    });
    // Only a release newer than the one that blocked is tried again.
    if let Some((v, why)) = &blocked {
        candidates.retain(|r| version_less(v, &r.version));
        if candidates.is_empty() {
            return Ok(Some(format!("blocked: {why}")));
        }
    }
    let mut failed = None;
    for r in candidates {
        let soaked = policy::eligible(r, false, &here, mode, &record.skipped, now);
        let security = match security_marker(seams, &r.version) {
            Ok(s) => s,
            Err(Marker::Unverified(why)) => {
                block(dir, &r.version, &why, now)?;
                return Ok(Some(format!(
                    "blocked: release {} does not verify: {why}",
                    r.version
                )));
            }
            // A download that failed holds back no other release: one
            // soaked is staged without the marker (`stage` verifies it
            // all the same), and one not is passed over until next time.
            Err(Marker::Failed(e)) => {
                failed.get_or_insert(e);
                false
            }
        };
        if !soaked && !security {
            continue;
        }
        if record
            .staged
            .as_ref()
            .is_some_and(|s| s.version == r.version)
        {
            return Ok(None);
        }
        let version = stage(seams, dir, r)?;
        state::modify(dir, |s| {
            let mut changed = false;
            if let Some(st) = s
                .staged
                .as_mut()
                .filter(|st| st.version == version && st.security != security)
            {
                st.security = security;
                changed = true;
            }
            // A newer release verified: the block is lifted.
            if s.halt
                .as_ref()
                .is_some_and(|h| h.kind == state::HaltKind::Blocked)
            {
                s.halt = None;
                changed = true;
            }
            ((), changed)
        })?;
        keep_pending(opts)?;
        return Ok(Some(format!(
            "staged {version}{}: the daemon restarts onto it when idle",
            if security { ", a security fix" } else { "" }
        )));
    }
    failed.map_or(Ok(None), Err)
}

/// Why a release's signed security marker could not be read.
#[cfg(all(feature = "harness", unix))]
enum Marker {
    /// Its checksums.txt is not signed by the release workflow (R-AUP-7).
    Unverified(String),
    /// A download failed: tried again at the next check.
    Failed(String),
}

/// Whether release `version`'s signed metadata (`release.json`, covered by
/// its verified checksums.txt) says it fixes a security issue (R-AUP-22). A
/// release from before the metadata says not.
#[cfg(all(feature = "harness", unix))]
fn security_marker(seams: &Seams, version: &str) -> Result<bool, Marker> {
    use gruntas_api::autoupgrade::release::{
        CHECKSUMS, CHECKSUMS_BUNDLE, METADATA, SignedMetadata, checksum, covered,
    };
    let fetch = |name: &str| {
        seams
            .source
            .fetch(version, name, 1 << 20)
            .map_err(Marker::Failed)
    };
    let sums = fetch(CHECKSUMS)?;
    let bundle = fetch(CHECKSUMS_BUNDLE)?;
    seams
        .verifier
        .verify(version, &sums, &bundle)
        .map_err(Marker::Unverified)?;
    let sums = String::from_utf8_lossy(&sums);
    if checksum(&sums, METADATA).is_none() {
        return Ok(false);
    }
    let metadata = fetch(METADATA)?;
    if !covered(&sums, METADATA, &metadata) {
        return Err(Marker::Unverified(format!(
            "{METADATA} of release {version} does not match its signed checksum"
        )));
    }
    SignedMetadata::read(&metadata, version)
        .map(|m| m.security)
        .map_err(Marker::Unverified)
}

/// Auto-upgrade blocked in `dir`'s record by release `version`, which did
/// not verify (R-AUP-7).
#[cfg(all(feature = "harness", unix))]
fn block(dir: &Path, version: &str, why: &str, now: jiff::Timestamp) -> Result<(), String> {
    use gruntas_api::autoupgrade::state::{self, Halt, HaltKind};
    let reason = format!(
        "release {version} does not verify: {why}. Run gruntas upgrade once a newer gruntas can, or reinstall"
    );
    state::modify(dir, |s| {
        s.halt = Some(Halt {
            kind: HaltKind::Blocked,
            reason,
            at: now.to_string(),
            version: Some(version.into()),
            ..Halt::default()
        });
        ((), true)
    })
}

/// The home's pending-since kept with the binaries' record: set when a
/// release newer than the running one is staged and it has none, cleared
/// when nothing newer is (R-AUP-9).
#[cfg(all(feature = "harness", unix))]
fn keep_pending(opts: &Options) -> Result<(), String> {
    use gruntas_api::autoupgrade::release::version_less;
    use gruntas_api::autoupgrade::state::{self, BinaryState};
    let Some(dir) = opts.exe.parent() else {
        return Ok(());
    };
    let record = if BinaryState::path(dir).exists() {
        Some(state::read(dir)?)
    } else {
        None
    };
    let staged = record.as_ref().is_some_and(|r| {
        r.staged.as_ref().is_some_and(|s| {
            version_less(
                gruntas_harness::daemon::upgrade::newest_here(&opts.seams.version, r),
                &s.version,
            )
        })
    });
    let path = home::path(&opts.home);
    let pending = home::read(&path).pending_since.is_some();
    if staged == pending {
        return Ok(());
    }
    let now = opts.seams.clock.now().to_string();
    home::update(&path, |h| h.pending_since = staged.then_some(now))
}

/// The person's home directory, where `place::adopt` looks for
/// `~/.local/bin` and `~/bin`.
#[cfg(all(feature = "harness", unix))]
fn home_dir() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Whether other users may write `dir` and replace a file in it that is
/// not theirs: not sticky, and writable by everyone, or by a group not the
/// user's own (umask 002 makes `~/.local/bin` writable by the user's
/// private group, which is no one else).
#[cfg(all(feature = "harness", unix))]
fn others_may_write(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getegid has no preconditions.
    let own = unsafe { libc::getegid() };
    std::fs::metadata(dir).is_ok_and(|m| {
        m.mode() & 0o1000 == 0
            && (m.mode() & 0o002 != 0 || (m.mode() & 0o020 != 0 && m.gid() != own))
    })
}

/// Whether this user may write `dir`.
#[cfg(all(feature = "harness", unix))]
fn writable(dir: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a NUL-terminated path; access reads it and nothing else.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}
