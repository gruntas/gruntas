//! `gruntas upgrade`, and the notice that a newer release exists — said as
//! often as the gap is worth: a newer year or month once, a newer release in
//! the same month never, a security fix daily until it is installed. Which installer put this binary here decides how: a source build and an
//! npm install are told their own command rather than having files swapped
//! under a manager that believes it owns them.

pub(crate) mod auto;
mod sigstore;

use super::{Ctx, VERSION};
use crate::output::Format;
use gruntas_api::autoupgrade::seams::Seams;
use gruntas_api::{fail, Error};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The recent releases, for the check: a security fix in one skipped counts
/// as much as one in the newest. A hundred is GitHub's most to a page; a
/// gruntas further behind than that is months behind regardless.
const RELEASES_API: &str = "https://api.github.com/repos/gruntas/gruntas/releases?per_page=100";
const DAY: i64 = 24 * 3600;
const RELEASE_DOWNLOAD: &str = "https://github.com/gruntas/gruntas/releases/download";

/// A release version, and which of two is older: auto-upgrade's, shared
/// (`gruntas_api::autoupgrade::release`).
pub(crate) use gruntas_api::autoupgrade::release::{is_release, version_less};

fn numbers(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
}

/// How far behind `current` is. A calendar version's number promises
/// nothing about compatibility (the CHANGELOG announces breaking changes), so
/// there are two sizes: a newer year or month, or any jump from a `0.x`
/// version (`0.17.0` → `2026.11.0`), is an update; a newer `N` in the same
/// month is a patch.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Gap {
    Patch,
    Update,
}

fn gap(current: &str, latest: &str) -> Option<Gap> {
    if !version_less(current, latest) {
        return None;
    }
    let (a, b) = (numbers(current), numbers(latest));
    Some(if a[..2] != b[..2] { Gap::Update } else { Gap::Patch })
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

/// The newest release and the ones whose notes have a `### Security`
/// section — the notes are the tag's CHANGELOG.md section, and Keep a
/// Changelog names security fixes so. Drafts and pre-releases are not offered.
fn read_releases(list: &Value) -> Option<(String, Vec<String>)> {
    let mut latest: Option<String> = None;
    let mut security = Vec::new();
    for r in list.as_array()? {
        if r.get("draft").and_then(Value::as_bool).unwrap_or(false) || r.get("prerelease").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let tag = r.get("tag_name").and_then(Value::as_str).unwrap_or_default();
        let v = tag.strip_prefix('v').unwrap_or(tag);
        if !is_release(v) {
            continue;
        }
        let body = r.get("body").and_then(Value::as_str).unwrap_or_default();
        if body.lines().any(|l| l.trim().eq_ignore_ascii_case("### security")) {
            security.push(v.to_string());
        }
        if latest.as_deref().is_none_or(|l| version_less(l, v)) {
            latest = Some(v.to_string());
        }
    }
    Some((latest?, security))
}

fn recent_releases(timeout: Duration) -> Option<(String, Vec<String>)> {
    let mut res = agent(timeout).get(RELEASES_API).header("Accept", "application/vnd.github+json").call().ok()?;
    if res.status().as_u16() != 200 {
        return None;
    }
    read_releases(&res.body_mut().with_config().limit(16 << 20).read_json().ok()?)
}

pub(crate) fn upgrade(ctx: &mut Ctx) -> Result<(), Error> {
    let seams = auto::seams(ctx.io.env);
    let current = seams.version.clone();
    if !is_release(&current) {
        return Err(fail(
            "not_upgradable",
            format!("this build came from source (version {current}) — upgrade with `git pull && make install`, or `cargo install --locked --git https://github.com/gruntas/gruntas --features harness gruntas`"),
        ));
    }
    // The running binary's own file, before anything can replace it.
    let running = running_file();
    let releases = seams.source.releases().map_err(|e| fail(failed_fetch(&e), e))?;
    let latest = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .map(|r| r.version.clone())
        .reduce(|a, b| if version_less(&a, &b) { b } else { a })
        .ok_or_else(|| fail("malformed_response", format!("the release API named no release — try again, or see {RELEASE_DOWNLOAD}")))?;
    // The newest, for the notice; not when it was checked, since this asked
    // nothing about security fixes and the next check still should. Only
    // ever raised.
    if let Some(path) = state_path(ctx) {
        let mut state = read_state(&path);
        if state.get("latest").and_then(Value::as_str).is_none_or(|l| version_less(l, &latest)) {
            state["latest"] = json!(latest);
            write_state(&path, &state);
        }
    }
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| fail("not_upgradable", format!("could not find this binary to replace it: {e}")))?;
    let npm = exe.components().any(|c| c.as_os_str() == "node_modules");
    if !version_less(&current, &latest) {
        // Nothing newer, but a pause is still a person's to lift, and a
        // release binary with no receipt is adopted (R-AUP-14, R-AUP-2).
        let auto = if npm { Vec::new() } else { settle(ctx, &seams, &exe) };
        // The plugin may have moved on without gruntas (R-ONB-7).
        #[cfg(feature = "harness")]
        let plugins = super::plugins::update(ctx, &current);
        #[cfg(not(feature = "harness"))]
        let plugins: Vec<String> = Vec::new();
        let mut human = format!("gruntas {current} is the latest release");
        for line in auto.iter().chain(&plugins) {
            human.push_str(&format!("\n{line}"));
        }
        return report(ctx, json!({ "upgraded": false, "version": current, "latest": latest, "autoUpgrade": auto, "plugins": plugins }), &human);
    }
    if npm {
        return Err(fail("not_upgradable", "this gruntas was installed by npm, which owns its files — run `npm install -g @gruntas/cli@latest`"));
    }
    if cfg!(windows) {
        return Err(fail(
            "not_upgradable",
            format!(
                "gruntas does not replace itself on Windows — run `npm install -g @gruntas/cli@latest`, or unpack the release archive over this binary: {RELEASE_DOWNLOAD}/v{latest}"
            ),
        ));
    }
    let replaced = self_upgrade(ctx.io.env, &seams, &exe, running, &current, &latest)?;
    let auto = settle(ctx, &seams, &exe);
    // The plugin in each harness that has it, updated with it from the
    // same release (R-ONB-7, R-AUP-16).
    #[cfg(feature = "harness")]
    let plugins = super::plugins::update(ctx, &latest);
    #[cfg(not(feature = "harness"))]
    let plugins: Vec<String> = Vec::new();
    let mut human = format!("upgraded {current} → {latest}\n  {}", replaced.join("\n  "));
    for line in auto.iter().chain(&plugins) {
        human.push_str(&format!("\n{line}"));
    }
    report(ctx, json!({ "upgraded": true, "version": latest, "from": current, "binaries": replaced, "autoUpgrade": auto, "plugins": plugins }), &human)
}

/// What a person's `gruntas upgrade` settles beside the binary at `exe`,
/// whether or not there was anything newer, as lines to say: a pause and
/// the skipped releases cleared (R-AUP-14), and a release binary with no
/// receipt adopted, or why it is not (R-AUP-2).
#[cfg(unix)]
fn settle(ctx: &Ctx, seams: &Seams, exe: &Path) -> Vec<String> {
    use gruntas_api::autoupgrade::place;
    let Some(dir) = exe.parent() else { return Vec::new() };
    let mut lines = Vec::new();
    match place::resume(dir) {
        Ok(true) => lines.push("Auto-upgrade: resumed, and the releases it skipped may be taken again".to_string()),
        Ok(false) => {}
        Err(e) => lines.push(format!("Auto-upgrade: could not resume it: {e}")),
    }
    match place::adopt(exe, Path::new(&ctx.env("HOME")), &seams.version, seams.clock.now()) {
        Ok(place::Adopted::Now) => lines.push("Auto-upgrade: this gruntas keeps itself current from now on".to_string()),
        Ok(place::Adopted::Already(_)) => {}
        Err(e) => lines.push(format!("Auto-upgrade does not upgrade this gruntas: {e}")),
    }
    lines
}

/// `gruntas upgrade place <into> <by> <version>`, hidden: what the
/// installer and `gruntas machines add` run with the binaries they brought
/// (R-AUP-15). This binary and the `gruntas-mcp` beside it, release
/// `version`, staged in `into` and swapped in together: the binaries they
/// replace kept as the last confirmed version, and the receipt written as
/// `by`'s (`installer` or `machinesAdd`, R-AUP-2). A failure leaves the
/// live binaries as they were.
#[cfg(unix)]
pub(crate) fn place(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    use gruntas_api::autoupgrade::place;
    use gruntas_api::autoupgrade::state::Installer;
    let [into, by, version] = args else {
        return Err(fail("bad_flag", "usage: gruntas upgrade place <into> <by> <version>"));
    };
    let by = match by.as_str() {
        "installer" => Installer::Installer,
        "machinesAdd" => Installer::MachinesAdd,
        other => return Err(fail("bad_flag", format!("{other:?} is not an installer — use installer or machinesAdd"))),
    };
    if !is_release(version) {
        return Err(fail("bad_flag", format!("{version:?} is not a release version")));
    }
    let exe = std::env::current_exe().and_then(|e| e.canonicalize()).map_err(|e| fail("not_upgradable", format!("could not find this binary: {e}")))?;
    let from = exe.parent().unwrap_or(Path::new("."));
    let into = Path::new(into);
    let files = place::BINARIES
        .iter()
        .map(|n| std::fs::read(from.join(n)).map(|d| (n.to_string(), d)).map_err(|e| fail("not_upgradable", format!("{} could not be read: {e}", from.join(n).display()))))
        .collect::<Result<Vec<_>, _>>()?;
    let live = live_version(&into.join(place::BINARIES[0]));
    place::stage(into, version, &files, None).map_err(|e| fail("not_upgradable", e))?;
    let how = place::Swap { live: live.as_ref().map(|(v, _)| v.clone()), by: Some(by), now: auto::seams(ctx.io.env).clock.now(), running: live.map(|(_, f)| f) };
    // The installer and `machines add` bring no plugin bundles: `gruntas
    // setup`, which follows each, puts this release's in place.
    let kept = place::swap(into, &how, None).map_err(|e| fail("not_upgradable", e))?.kept;
    let human = match &kept {
        Some(v) => format!("gruntas {version} is in place; {v} is kept to come back to"),
        None => format!("gruntas {version} is in place"),
    };
    report(ctx, json!({ "version": version, "into": into.display().to_string(), "kept": kept }), &human)
}

#[cfg(not(unix))]
pub(crate) fn place(_ctx: &mut Ctx, _args: &[String]) -> Result<(), Error> {
    Err(fail("not_upgradable", "gruntas upgrade place runs on Linux and macOS"))
}

/// The version the gruntas at `exe` says it is, asked with `--version`
/// for at most ten seconds, and the file that said it (its device and
/// inode); none when there is none there, or it says nothing a release
/// would.
#[cfg(unix)]
fn live_version(exe: &Path) -> Option<(String, (u64, u64))> {
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};
    let meta = std::fs::symlink_metadata(exe).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut child = Command::new(exe).arg("--version").env("GRUNTAS_NO_UPDATE_CHECK", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let until = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    let v = out.split_whitespace().last()?.trim_start_matches('v').to_string();
    is_release(&v).then_some((v, (meta.dev(), meta.ino())))
}

#[cfg(not(unix))]
fn settle(_ctx: &Ctx, _seams: &Seams, _exe: &Path) -> Vec<String> {
    Vec::new()
}

fn report(ctx: &mut Ctx, data: Value, human: &str) -> Result<(), Error> {
    if ctx.format != Format::Human {
        return ctx.emit(&crate::output::encode(&data));
    }
    let _ = writeln!(ctx.io.stdout, "{human}");
    Ok(())
}

/// The platform's archive, named as the release publishes it — the same
/// names the Go build's upgrader asks for, so an install of either upgrades
/// into the other. An upgrade stays on the build it is (R-PKG-3): the lean
/// build, which an installer put in a container or on a CI runner, into
/// `gruntas-lean_…`; anything with the session store into the full build,
/// under the name every earlier release used.
fn archive_name(version: &str) -> String {
    let os = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS };
    let name = if cfg!(feature = "sessions") { "gruntas" } else { "gruntas-lean" };
    format!("{name}_{version}_{os}_{}.tar.gz", release_arch(std::env::consts::ARCH))
}

/// An architecture as the release archives name it.
pub(crate) fn release_arch(arch: &str) -> &str {
    match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// The full build's binaries for another machine (`darwin` or `linux`, and
/// `amd64` or `arm64`), downloaded and checked as `gruntas upgrade` checks
/// its own (way A, R-ONB-25): by name, with their bytes.
#[cfg(all(feature = "harness", unix))]
pub(crate) fn full_build_for(seams: &Seams, version: &str, os: &str, arch: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    verified_binaries(seams, &format!("gruntas_{version}_{os}_{arch}.tar.gz"), version)
}

/// The running binary's file, its device and inode: what a swap checks is
/// still the live one before it keeps it as this version.
#[cfg(unix)]
fn running_file() -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    // Linux names the file the process runs even once it is replaced.
    let m = std::fs::metadata("/proc/self/exe").or_else(|_| std::env::current_exe().and_then(std::fs::metadata)).ok()?;
    Some((m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn running_file() -> Option<(u64, u64)> {
    None
}

/// What a failed download says, by its code: a server's answer is a
/// malformed response, anything else an unreachable network.
fn failed_fetch(e: &str) -> &'static str {
    if e.contains("answered HTTP") { "malformed_response" } else { "network_unreachable" }
}

/// Release `version` staged beside the live binaries, the directory of
/// `exe`, then swapped in, both binaries together: the live ones kept first
/// as the last confirmed version, `current`, when they are still the
/// `running` binary's, and the receipt written as `gruntas upgrade`'s where
/// there is one already or adoption's rule allows one (R-AUP-2, R-AUP-11,
/// R-AUP-15): another installer's directory gets none, and auto-upgrade
/// stays away from it. A failure leaves the live binaries as they were.
/// Answers the binaries' paths.
#[cfg(unix)]
fn self_upgrade(env: &dyn Fn(&str) -> String, seams: &Seams, exe: &Path, running: Option<(u64, u64)>, current: &str, version: &str) -> Result<Vec<String>, Error> {
    use gruntas_api::autoupgrade::{place, state};
    let dir = exe.parent().unwrap_or(Path::new("."));
    let receipted = state::BinaryState::path(dir).exists() && state::read(dir).is_ok_and(|s| s.receipt.is_some());
    let by = (receipted || place::adoptable(exe, Path::new(&env("HOME"))).is_ok()).then_some(state::Installer::Upgrade);
    stage(seams, dir, version)?;
    let how = place::Swap { live: Some(current.to_string()), by, now: seams.clock.now(), running };
    // The plugins move with the binaries, into the gruntas home the
    // harnesses read them from (R-AUP-16); a build without them has none.
    #[cfg(feature = "harness")]
    let home = gruntas_api::home::dir(env);
    #[cfg(feature = "harness")]
    let step = home.as_ref().ok().map(|h| gruntas_harness::plugins::swap_step(h));
    #[cfg(feature = "harness")]
    let plugins = step.as_ref().map(|s| s as place::PlacePlugins);
    #[cfg(not(feature = "harness"))]
    let plugins = {
        let _ = env;
        None
    };
    place::swap(dir, &how, plugins).map_err(|e| fail("not_upgradable", format!("{e} — nothing was installed")))?;
    Ok(place::BINARIES.iter().map(|n| dir.join(n).display().to_string()).collect())
}

#[cfg(not(unix))]
fn self_upgrade(_env: &dyn Fn(&str) -> String, _seams: &Seams, _exe: &Path, _running: Option<(u64, u64)>, _current: &str, _version: &str) -> Result<Vec<String>, Error> {
    Err(fail("not_upgradable", "gruntas does not replace itself here"))
}

/// Release `version`, downloaded and verified through `seams`, staged in
/// `dir` (`autoupgrade::place::stage`): what `gruntas upgrade` and the
/// checker (`auto::stage`) share.
#[cfg(unix)]
fn stage(seams: &Seams, dir: &Path, version: &str) -> Result<String, Error> {
    let sums = verified_sums(seams, version)?;
    let files = binaries_in(seams, &sums, &archive_name(version), version)?;
    // The plugin bundles only where something puts them in place.
    #[cfg(feature = "harness")]
    let plugins = plugins_in(seams, &sums, version)?;
    #[cfg(not(feature = "harness"))]
    let plugins: Option<Vec<u8>> = None;
    gruntas_api::autoupgrade::place::stage(dir, version, &files, plugins.as_deref()).map_err(|e| fail("not_upgradable", format!("{e} — nothing was installed")))?;
    Ok(version.to_string())
}

/// The plugin bundle archive of release `version`, when its signed
/// `release.json` names one (R-AUP-16), checked against `sums`. A release
/// from before the metadata, whose checksums cover no `release.json`, has
/// none.
#[cfg(all(feature = "harness", unix))]
fn plugins_in(seams: &Seams, sums: &str, version: &str) -> Result<Option<Vec<u8>>, Error> {
    use gruntas_api::autoupgrade::release::{checksum, covered, SignedMetadata, METADATA};
    if checksum(sums, METADATA).is_none() {
        return Ok(None);
    }
    let fetch = |name: &str, limit: u64| seams.source.fetch(version, name, limit).map_err(|e| fail(failed_fetch(&e), format!("{e} — nothing was installed")));
    let unsigned = |name: &str| fail("malformed_response", format!("{name} on release v{version} does not match its signed checksum — nothing was installed"));
    let metadata = fetch(METADATA, 1 << 20)?;
    if !covered(sums, METADATA, &metadata) {
        return Err(unsigned(METADATA));
    }
    let Some(bundles) = SignedMetadata::read(&metadata, version).map_err(|e| fail("malformed_response", e))?.plugins else { return Ok(None) };
    let data = fetch(&bundles.archive, 1 << 28)?;
    if !covered(sums, &bundles.archive, &data) {
        return Err(unsigned(&bundles.archive));
    }
    Ok(Some(data))
}

/// Downloads `archive` of release `version` and its checksum through
/// `seams`, refuses a checksum the release workflow did not sign
/// (`sigstore`, the verifier) and a mismatch, and answers the binaries in
/// it, by name, with their bytes.
#[cfg(all(feature = "harness", unix))]
fn verified_binaries(seams: &Seams, archive: &str, version: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    binaries_in(seams, &verified_sums(seams, version)?, archive, version)
}

/// Release `version`'s checksums.txt, its signature checked by `seams`'
/// verifier (Sigstore, against the release workflow's identity).
#[cfg(unix)]
fn verified_sums(seams: &Seams, version: &str) -> Result<String, Error> {
    use gruntas_api::autoupgrade::release::{CHECKSUMS, CHECKSUMS_BUNDLE};
    let fetch = |name: &str, limit: u64| seams.source.fetch(version, name, limit).map_err(|e| fail(failed_fetch(&e), format!("{e} — nothing was installed")));
    let sums = fetch(CHECKSUMS, 1 << 20)?;
    let bundle = fetch(CHECKSUMS_BUNDLE, 1 << 20)?;
    seams.verifier.verify(version, &sums, &bundle).map_err(|why| {
        fail(
            "unverified_release",
            format!(
                "checksums.txt on release v{version} is not signed by gruntas's release workflow: {why} — nothing was installed. If this gruntas is older than a change to Sigstore's keys, install cosign (https://docs.sigstore.dev/cosign/system_config/installation/) and reinstall with `curl -fsSL https://gruntas.com/install | GRUNTAS_REQUIRE_SIGNATURE=1 bash`, which checks the signature with it, or verify the release by hand (SECURITY.md → Verifying a release)"
            ),
        )
    })?;
    Ok(String::from_utf8_lossy(&sums).into_owned())
}

/// The binaries in `archive` of release `version`, the archive checked
/// against the verified `sums`.
#[cfg(unix)]
fn binaries_in(seams: &Seams, sums: &str, archive: &str, version: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    use gruntas_api::autoupgrade::release::checksum;
    let fetch = |name: &str, limit: u64| seams.source.fetch(version, name, limit).map_err(|e| fail(failed_fetch(&e), format!("{e} — nothing was installed")));
    let want = checksum(sums, archive)
        .map(str::to_string)
        .ok_or_else(|| fail("malformed_response", format!("checksums.txt on release v{version} does not cover {archive} — nothing was installed")))?;
    let data = fetch(archive, 1 << 30)?;
    use sha2::Digest;
    let got: String = sha2::Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(&want) {
        return Err(fail("malformed_response", format!("{archive} does not match its published checksum — nothing was installed; try again")));
    }
    let mut binaries = Vec::new();
    let mut entries = tar::Archive::new(flate2::read::GzDecoder::new(&data[..]));
    let unreadable = |e: std::io::Error| fail("malformed_response", format!("the release archive is unreadable: {e} — nothing was installed"));
    for entry in entries.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        let name = entry.path().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        if !entry.header().entry_type().is_file() || !matches!(name.as_str(), "gruntas" | "gruntas-mcp") {
            continue;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).map_err(unreadable)?;
        binaries.push((name, bytes));
    }
    if binaries.is_empty() {
        return Err(fail("malformed_response", format!("{archive} holds no gruntas binary — nothing was installed")));
    }
    Ok(binaries)
}

/// `cache/update-check.json` in gruntas's home; none without one. It holds
/// when the releases were last asked about, the newest, the security ones,
/// and the notice already given for the newest (`shown`).
fn state_path(ctx: &Ctx) -> Option<PathBuf> {
    gruntas_api::home::dir(ctx.io.env).ok().map(|h| h.join(gruntas_api::home::CACHE).join("update-check.json"))
}

fn read_state(path: &Path) -> Value {
    std::fs::read(path).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok()).filter(Value::is_object).unwrap_or(json!({}))
}

/// By rename: the refresh runs on a thread the process may end
/// mid-write, and a torn file would lose what was already shown.
fn write_state(path: &Path, state: &Value) {
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!(".update-check-{}.json", std::process::id()));
    if std::fs::write(&tmp, state.to_string()).and_then(|()| std::fs::rename(&tmp, path)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn at(state: &Value, key: &str) -> Option<jiff::Timestamp> {
    state.get(key).and_then(Value::as_str).and_then(|t| t.parse().ok())
}

fn since(t: Option<jiff::Timestamp>, now: jiff::Timestamp) -> Option<i64> {
    t.map(|t| now.duration_since(t).as_secs())
}

/// Never on a source build, on CI, or when GRUNTAS_NO_UPDATE_CHECK says not to.
fn enabled(ctx: &Ctx) -> bool {
    is_release(VERSION) && !gruntas_api::truthy(&ctx.env("CI")) && ctx.env("GITHUB_ACTIONS").is_empty() && !gruntas_api::truthy(&ctx.env("GRUNTAS_NO_UPDATE_CHECK"))
}

fn stale(state: &Value, now: jiff::Timestamp) -> bool {
    since(at(state, "checked_at"), now).is_none_or(|s| s >= DAY)
}

/// Asks for the releases and folds them into what the file holds now —
/// read again here, so a notice another gruntas marked meanwhile is kept.
fn refresh(path: &Path, timeout: Duration) {
    let found = recent_releases(timeout);
    let mut state = read_state(path);
    if let Some((latest, security)) = found {
        state["latest"] = json!(latest);
        state["security"] = json!(security);
    }
    state["checked_at"] = json!(jiff::Timestamp::now().to_string());
    write_state(path, &state);
}

/// A newer release, as the last check found it.
pub(crate) struct Newer {
    pub latest: String,
    /// A release between this one and `latest` fixes a security issue.
    pub security: bool,
    /// Worth a line now; otherwise it is only there to be looked up.
    pub due: bool,
    /// What saying it is kept against (`line`).
    line: String,
}

/// What a notice is kept against: the month the gap is to (`2026.11`), so
/// a patch in a month already mentioned is not news, and a security fix is
/// its own.
fn line(latest: &str, security: bool) -> String {
    let n = numbers(latest);
    let line = format!("{}.{}", n[0], n[1]);
    if security { format!("{line} security") } else { line }
}

/// What `state` says about `current` at `now`; none when it is current.
fn newer(state: &Value, current: &str, now: jiff::Timestamp) -> Option<Newer> {
    let latest = state.get("latest").and_then(Value::as_str)?.to_string();
    let gap = gap(current, &latest)?;
    let security = state
        .get("security")
        .and_then(Value::as_array)
        .is_some_and(|s| s.iter().filter_map(Value::as_str).any(|v| version_less(current, v) && !version_less(&latest, v)));
    let key = line(&latest, security);
    let shown = state.get("shown").filter(|s| s.get("line").and_then(Value::as_str) == Some(key.as_str()));
    let last = shown.and_then(|s| since(at(s, "last"), now));
    let due = if security {
        last.is_none_or(|s| s >= DAY)
    } else {
        match gap {
            Gap::Update => shown.is_none(),
            Gap::Patch => false,
        }
    };
    Some(Newer { latest, security, due, line: key })
}

/// Records that the notice for `line` was given at `now`.
fn mark_shown(state: &mut Value, line: &str, now: jiff::Timestamp) {
    let now = json!(now.to_string());
    match state.get_mut("shown").filter(|s| s.get("line").and_then(Value::as_str) == Some(line)) {
        Some(s) => {
            s["times"] = json!(s.get("times").and_then(Value::as_u64).unwrap_or(0) + 1);
            s["last"] = now;
        }
        None => state["shown"] = json!({ "line": line, "first": now, "last": now, "times": 1 }),
    }
}

/// After a command that worked: a line on stderr when a newer release is
/// worth one. The check itself runs at most once a day, waiting up to two
/// seconds, as it always has here.
pub(crate) fn maybe_notify(ctx: &mut Ctx) {
    if !enabled(ctx) {
        return;
    }
    let Some(path) = state_path(ctx) else { return };
    if stale(&read_state(&path), jiff::Timestamp::now()) {
        refresh(&path, Duration::from_secs(2));
    }
    let mut state = read_state(&path);
    let now = jiff::Timestamp::now();
    let Some(n) = newer(&state, VERSION, now).filter(|n| n.due) else { return };
    let what = if n.security { "with a security fix " } else { "" };
    let _ = writeln!(ctx.io.stderr, "gruntas {} is available {what}(this is {VERSION}) — run `gruntas upgrade`", n.latest);
    mark_shown(&mut state, &n.line, now);
    write_state(&path, &state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_numbers_are_a_release_and_order_is_numeric() {
        assert!(is_release("1.2.3") && !is_release("dev") && !is_release("0.0.0-golden") && !is_release("0.9.0-12-gabc"));
        assert!(is_release("2026.11.0") && is_release("2026.1.3") && is_release("0.17.0"));
        assert!(!is_release("2026.03.0") && !is_release("2026.11.01") && !is_release("1.2"), "no leading zero, as scripts/release_tag.sh");
        assert!(version_less("1.9.0", "1.10.0") && !version_less("1.10.0", "1.9.0") && !version_less("dev", "9.9.9"));
        assert!(version_less("0.17.0", "2026.11.0") && version_less("2026.9.4", "2026.10.0") && version_less("2026.12.3", "2027.1.0"));
        let build = if cfg!(feature = "sessions") { "gruntas" } else { "gruntas-lean" };
        assert!(archive_name("1.2.3").starts_with(&format!("{build}_1.2.3_")) && archive_name("1.2.3").ends_with(".tar.gz"));
    }

    #[test]
    fn a_newer_year_or_month_is_an_update_and_a_newer_n_a_patch() {
        assert_eq!(gap("2026.12.3", "2027.1.0"), Some(Gap::Update), "a year change");
        assert_eq!(gap("2026.11.2", "2026.12.0"), Some(Gap::Update), "a month change");
        assert_eq!(gap("2026.11.0", "2026.11.1"), Some(Gap::Patch), "a same-month patch");
        assert_eq!(gap("0.17.0", "2026.11.0"), Some(Gap::Update), "the jump from 0.x");
        assert_eq!(gap("0.12.1", "0.13.0"), Some(Gap::Update));
        assert_eq!(gap("2026.11.0", "2026.11.0"), None);
        assert_eq!(gap("dev", "2026.11.0"), None);
    }

    #[test]
    fn the_releases_name_the_newest_and_the_security_fixes() {
        let list = json!([
            { "tag_name": "v0.14.0-rc1", "prerelease": true, "body": "### Security" },
            { "tag_name": "v0.13.1", "body": "### Fixed\n\n- a thing" },
            { "tag_name": "v0.13.0", "body": "### Added\n\n- x\n\n### Security\n\n- y" },
            { "tag_name": "v0.12.9", "draft": true, "body": "" },
        ]);
        assert_eq!(read_releases(&list), Some(("0.13.1".into(), vec!["0.13.0".into()])));
        assert_eq!(read_releases(&json!([])), None);
    }

    fn ts(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }

    /// Run `now` through the notice as a start would: said or not, and
    /// marked when said.
    fn start(state: &mut Value, current: &str, now: &str) -> bool {
        let n = newer(state, current, ts(now));
        let due = n.as_ref().is_some_and(|n| n.due);
        if due {
            mark_shown(state, &n.unwrap().line, ts(now));
        }
        due
    }

    #[test]
    fn an_update_is_said_once_and_a_patch_never() {
        let mut s = json!({ "latest": "2026.11.0" });
        assert!(start(&mut s, "0.17.0", "2026-11-23T09:00:00Z"), "the jump from 0.x");
        assert!(!start(&mut s, "0.17.0", "2026-11-23T10:00:00Z"));
        assert!(!start(&mut s, "0.17.0", "2026-12-01T09:00:00Z"), "no reminder a week later");
        s["latest"] = json!("2026.11.1");
        assert!(!start(&mut s, "0.17.0", "2026-12-01T10:00:00Z"), "a patch in a month already said is not news");
        s["latest"] = json!("2026.12.0");
        assert!(start(&mut s, "0.17.0", "2026-12-02T09:00:00Z"), "a newer month is news again");
        let mut s = json!({ "latest": "2027.1.0" });
        assert!(start(&mut s, "2026.12.3", "2027-01-05T09:00:00Z"), "a newer year");
        let mut s = json!({ "latest": "2026.12.0" });
        assert!(start(&mut s, "2026.11.2", "2026-12-05T09:00:00Z"), "a newer month");
        let mut s = json!({ "latest": "0.12.2" });
        assert!(!start(&mut s, "0.12.1", "2026-10-01T09:00:00Z"), "a same-line patch before calendar versions");
        let mut s = json!({ "latest": "2026.11.1" });
        assert!(!start(&mut s, "2026.11.0", "2026-11-25T09:00:00Z"), "a same-month patch");
        let n = newer(&s, "2026.11.0", ts("2026-11-25T09:00:00Z")).unwrap();
        assert!(n.latest == "2026.11.1" && !n.due, "known, for the details overlay, but not said");
    }

    #[test]
    fn a_security_fix_is_said_daily_even_in_a_patch_and_only_when_skipped() {
        let mut s = json!({ "latest": "0.12.3", "security": ["0.12.2"] });
        assert!(start(&mut s, "0.12.1", "2026-10-01T09:00:00Z"));
        assert!(!start(&mut s, "0.12.1", "2026-10-01T20:00:00Z"));
        assert!(start(&mut s, "0.12.1", "2026-10-02T09:00:00Z"));
        assert!(!start(&mut s, "0.12.2", "2026-10-09T09:00:00Z"), "already has the fix: a patch, so nothing");
        let mut s = json!({ "latest": "0.13.0" });
        assert!(start(&mut s, "0.12.1", "2026-10-01T09:00:00Z"));
        s["latest"] = json!("0.13.1");
        s["security"] = json!(["0.13.1"]);
        assert!(start(&mut s, "0.12.1", "2026-10-01T12:00:00Z"), "a security fix on a line just said is said at once");
    }
}
