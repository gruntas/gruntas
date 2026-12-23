//! A release as the releases API lists it, and what its signed content
//! says about it.
//!
//! The release's `checksums.txt` is signed by the release workflow
//! (Sigstore, `gruntas upgrade`'s verification) and names the SHA-256 of
//! every file it covers. One of them is `release.json`, the signed release
//! metadata (R-AUP-22): whether the release fixes a security issue (D13),
//! and the plugin bundles' archive and the bundles in it (R-AUP-16). Only
//! the signed content decides either: the editable release notes decide
//! nothing.
//!
//! ```json
//! { "version": "2026.12.12", "security": false,
//!   "plugins": { "archive": "gruntas-plugins_2026.12.12.tar.gz", "claude": "claude-code", "codex": "codex", "pi": "pi" } }
//! ```

use super::seams::Seams;
use serde::{Deserialize, Serialize};

/// The signed release metadata's file name, covered by checksums.txt.
pub const METADATA: &str = "release.json";
/// The checksums file, and its Sigstore bundle beside it.
pub const CHECKSUMS: &str = "checksums.txt";
pub const CHECKSUMS_BUNDLE: &str = "checksums.txt.sigstore.json";

/// A release version: three numbers, none with a leading zero — a calendar
/// version, `YYYY.M.N` (scripts/release_tag.sh), or a `0.x` one from before.
/// `dev`, `0.9.0-12-gabc` and the golden stamp are source builds, and nothing
/// touches a build git owns.
pub fn is_release(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

fn numbers(v: &str) -> Vec<u64> {
    v.split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Whether release `a` is older than release `b`; never for a source build.
pub fn version_less(a: &str, b: &str) -> bool {
    is_release(a) && is_release(b) && numbers(a) < numbers(b)
}

/// One release as the releases API lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Without the tag's leading `v`.
    pub version: String,
    /// When it was published: what the soak counts from (D4).
    pub published_at: Option<jiff::Timestamp>,
    pub draft: bool,
    pub prerelease: bool,
}

impl Release {
    /// The releases in a releases API answer (a list of GitHub's release
    /// objects); an entry whose tag is no release version is left out.
    pub fn list(answer: &serde_json::Value) -> Vec<Release> {
        let Some(list) = answer.as_array() else {
            return Vec::new();
        };
        list.iter()
            .filter_map(|r| {
                let tag = r.get("tag_name")?.as_str()?;
                let version = tag.strip_prefix('v').unwrap_or(tag);
                is_release(version).then(|| Release {
                    version: version.to_string(),
                    published_at: r
                        .get("published_at")
                        .and_then(|t| t.as_str())
                        .and_then(|t| t.parse().ok()),
                    draft: r.get("draft").and_then(|d| d.as_bool()).unwrap_or(false),
                    prerelease: r
                        .get("prerelease")
                        .and_then(|d| d.as_bool())
                        .unwrap_or(false),
                })
            })
            .collect()
    }
}

/// `release.json`, as the signed content carries it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SignedMetadata {
    /// The release it describes: refused when it is not the one asked for.
    pub version: String,
    /// The release fixes a security issue: it skips the soak and may
    /// restart at any idle moment (D3, D4). Absent is false.
    #[serde(default)]
    pub security: bool,
    /// The plugin bundles, from a release that carries them (R-AUP-16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<PluginBundles>,
}

/// The plugin bundles' archive and the directory each harness's bundle has
/// in it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginBundles {
    /// The archive's file name on the release, covered by checksums.txt.
    pub archive: String,
    /// The Claude Code plugin's directory in it.
    pub claude: String,
    /// The Codex plugin's directory in it.
    pub codex: String,
    /// The pi package's directory in it.
    pub pi: String,
}

impl PluginBundles {
    /// The names a release of `version` gives them.
    pub fn named(version: &str) -> PluginBundles {
        PluginBundles {
            archive: format!("gruntas-plugins_{version}.tar.gz"),
            claude: "claude-code".into(),
            codex: "codex".into(),
            pi: "pi".into(),
        }
    }
}

impl SignedMetadata {
    /// `release.json`'s bytes, read for release `version`: refused when it
    /// does not read or describes another release. Its bytes must already
    /// match their line in verified checksums (`covered`).
    pub fn read(data: &[u8], version: &str) -> Result<SignedMetadata, String> {
        let m: SignedMetadata = serde_json::from_slice(data)
            .map_err(|e| format!("{METADATA} on release v{version} does not read: {e}"))?;
        if m.version != version {
            return Err(format!(
                "{METADATA} on release v{version} describes v{}",
                m.version
            ));
        }
        Ok(m)
    }
}

/// A release's signed content: its checksums.txt, whose signature has been
/// verified, and what its `release.json` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub sums: String,
    pub metadata: SignedMetadata,
}

impl Signed {
    /// `data`, checked to be the file the verified checksums name `name`.
    pub fn check(&self, name: &str, data: &[u8]) -> Result<(), String> {
        if covered(&self.sums, name, data) {
            Ok(())
        } else {
            Err(format!(
                "{name} on release v{} does not match its signed checksum",
                self.metadata.version
            ))
        }
    }
}

/// Release `version`'s signed content, through `seams`: its checksums.txt,
/// verified against its Sigstore bundle, and `release.json` checked against
/// it (`signed_with`).
pub fn signed(seams: &Seams, version: &str) -> Result<Signed, String> {
    signed_with(
        &|name| seams.source.fetch(version, name, 1 << 20),
        &|sums, bundle| seams.verifier.verify(version, sums, bundle),
        version,
    )
}

/// One of a release's files, by name.
pub type Fetch<'a> = dyn Fn(&str) -> Result<Vec<u8>, String> + 'a;
/// Whether checksums.txt (the first) carries the release workflow's
/// signature (its Sigstore bundle, the second).
pub type Verify<'a> = dyn Fn(&[u8], &[u8]) -> Result<(), String> + 'a;

/// Release `version`'s signed content, with `fetch` reading one of its
/// files and `verify` checking checksums.txt's signature. A release from
/// before the signed metadata (its checksums.txt names no `release.json`)
/// says no security fix and carries no plugin bundles. Nothing else is
/// read: a `### Security` heading in its notes decides nothing (D13).
pub fn signed_with(fetch: &Fetch, verify: &Verify, version: &str) -> Result<Signed, String> {
    let sums = fetch(CHECKSUMS)?;
    let bundle = fetch(CHECKSUMS_BUNDLE)?;
    verify(&sums, &bundle).map_err(|why| {
        format!(
            "checksums.txt on release v{version} is not signed by gruntas's release workflow: {why}"
        )
    })?;
    let sums = String::from_utf8_lossy(&sums).into_owned();
    if checksum(&sums, METADATA).is_none() {
        let metadata = SignedMetadata {
            version: version.to_string(),
            ..SignedMetadata::default()
        };
        return Ok(Signed { sums, metadata });
    }
    let data = fetch(METADATA)?;
    if !covered(&sums, METADATA, &data) {
        return Err(format!(
            "{METADATA} on release v{version} does not match its signed checksum"
        ));
    }
    let metadata = SignedMetadata::read(&data, version)?;
    Ok(Signed { sums, metadata })
}

/// The SHA-256 checksums.txt gives `name`, lower-case hex.
pub fn checksum<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, n)| n.trim().trim_start_matches('*') == name)
        .map(|(sum, _)| sum)
}

/// Whether `data` is the file checksums.txt names `name`.
pub fn covered(sums: &str, name: &str, data: &[u8]) -> bool {
    use sha2::Digest;
    let got: String = sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    checksum(sums, name).is_some_and(|want| want.eq_ignore_ascii_case(&got))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_release_list_reads_versions_times_and_flags() {
        let list = Release::list(&json!([
            { "tag_name": "v2026.12.12", "published_at": "2026-12-12T10:00:00Z" },
            { "tag_name": "v2026.12.13", "prerelease": true, "draft": false },
            { "tag_name": "nightly" },
        ]));
        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            Release {
                version: "2026.12.12".into(),
                published_at: Some("2026-12-12T10:00:00Z".parse().unwrap()),
                draft: false,
                prerelease: false
            }
        );
        assert!(list[1].prerelease && list[1].published_at.is_none());
    }

    #[test]
    fn r_aup_22_the_signed_metadata_names_the_marker_and_the_bundles_and_its_release() {
        let m = SignedMetadata {
            version: "2026.12.12".into(),
            security: true,
            plugins: Some(PluginBundles::named("2026.12.12")),
        };
        let data = serde_json::to_vec(&m).unwrap();
        assert_eq!(SignedMetadata::read(&data, "2026.12.12"), Ok(m));
        assert!(
            SignedMetadata::read(&data, "2026.12.13")
                .unwrap_err()
                .contains("describes v2026.12.12")
        );
        let bare = SignedMetadata::read(br#"{"version": "1.2.3", "later": 1}"#, "1.2.3").unwrap();
        assert!(
            !bare.security && bare.plugins.is_none(),
            "absent is no security fix and no bundles"
        );
        let sums =
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  release.json\n";
        assert!(
            covered(sums, METADATA, b"")
                && !covered(sums, METADATA, b"x")
                && !covered(sums, "other", b"")
        );
    }

    fn sha(data: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A release's files by name, as `signed_with` fetches them.
    fn files(list: Vec<(&'static str, Vec<u8>)>) -> impl Fn(&str) -> Result<Vec<u8>, String> {
        move |name: &str| {
            list.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, d)| d.clone())
                .ok_or_else(|| format!("no {name}"))
        }
    }

    #[test]
    fn r_aup_22_the_signed_marker_decides_and_a_release_from_before_it_says_no_security_fix() {
        let accept = |_: &[u8], _: &[u8]| Ok(());
        let metadata = br#"{"version":"2026.12.13","security":true,"plugins":{"archive":"gruntas-plugins_2026.12.13.tar.gz","claude":"claude-code","codex":"codex","pi":"pi"}}"#.to_vec();
        let sums = format!("{}  release.json\n", sha(&metadata)).into_bytes();
        let release = files(vec![
            (CHECKSUMS, sums.clone()),
            (CHECKSUMS_BUNDLE, b"{}".to_vec()),
            (METADATA, metadata.clone()),
        ]);
        let s = signed_with(&release, &accept, "2026.12.13").unwrap();
        assert!(s.metadata.security);
        assert_eq!(s.metadata.plugins, Some(PluginBundles::named("2026.12.13")));
        assert!(
            s.check(METADATA, &metadata).is_ok()
                && s.check(METADATA, b"{}").is_err()
                && s.check("gruntas-plugins_2026.12.13.tar.gz", b"").is_err()
        );

        let refuse = |_: &[u8], _: &[u8]| Err("not the release workflow".to_string());
        assert!(
            signed_with(&release, &refuse, "2026.12.13")
                .unwrap_err()
                .contains("not signed"),
            "an unverified checksums.txt is no marker"
        );
        let forged = files(vec![
            (CHECKSUMS, sums),
            (CHECKSUMS_BUNDLE, b"{}".to_vec()),
            (
                METADATA,
                br#"{"version":"2026.12.13","security":false}"#.to_vec(),
            ),
        ]);
        assert!(
            signed_with(&forged, &accept, "2026.12.13")
                .unwrap_err()
                .contains("does not match"),
            "a release.json the checksums do not name"
        );

        let before = files(vec![
            (
                CHECKSUMS,
                b"0000  gruntas_2026.12.1_linux_amd64.tar.gz\n".to_vec(),
            ),
            (CHECKSUMS_BUNDLE, b"{}".to_vec()),
        ]);
        let s = signed_with(&before, &accept, "2026.12.1").unwrap();
        assert!(
            !s.metadata.security
                && s.metadata.plugins.is_none()
                && s.metadata.version == "2026.12.1"
        );
    }
}
