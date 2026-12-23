//! AU03: the release's signed metadata, the plugin bundles and the
//! approval gate (R-AUP-16, R-AUP-22).
//!
//! The release workflow's assembly step (`scripts/dist.sh assemble`, which
//! dist.yml runs once every platform is built) is run here as a dry run: in
//! a scratch copy of what it reads from the repository, over stand-in
//! platform archives, with a CHANGELOG.md the test writes.

use super::fixture::{Releases, unpack};
use gruntas_api::autoupgrade::release::{self, CHECKSUMS, METADATA, PluginBundles, SignedMetadata};
use gruntas_api::autoupgrade::seams::{DirSource, ManualClock, Seams, Verdict};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// What the assembly step reads from the repository.
const READ: [&str; 13] = [
    "scripts/dist.sh",
    "scripts/plugin_bundle.mjs",
    ".claude-plugin",
    ".codex-plugin",
    "hooks",
    "skills",
    "commands",
    "npm/pi/package.json",
    "npm/pi/README.md",
    "npm/pi/src/loader.ts",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES",
];

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    if from.is_dir() {
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            copy(&e.path(), &to.join(e.file_name()));
        }
    } else {
        std::fs::copy(from, to).unwrap();
    }
}

/// `scripts/dist.sh assemble <version>` in a scratch checkout whose
/// CHANGELOG.md is `changelog`, over a stand-in archive for every platform;
/// answers the scratch checkout's `dist/`.
fn assemble(name: &str, version: &str, changelog: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("release-metadata-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for f in READ {
        copy(&repo().join(f), &root.join(f));
    }
    std::fs::write(root.join("CHANGELOG.md"), changelog).unwrap();
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    let targets = Command::new("bash")
        .arg(root.join("scripts/dist.sh"))
        .arg("targets")
        .output()
        .unwrap();
    for row in String::from_utf8(targets.stdout).unwrap().lines() {
        let cols: Vec<&str> = row.split_whitespace().collect();
        for build in ["full", "lean"] {
            let name = Command::new("bash")
                .arg(root.join("scripts/dist.sh"))
                .args(["archive-name", cols[1], cols[2], version, build])
                .output()
                .unwrap();
            std::fs::write(
                dist.join(String::from_utf8(name.stdout).unwrap().trim()),
                format!("{row} {build}"),
            )
            .unwrap();
        }
    }
    let out = Command::new("bash")
        .arg(root.join("scripts/dist.sh"))
        .args(["assemble", version])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "dist.sh assemble: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    dist
}

fn changelog(version: &str, section: &str) -> String {
    format!(
        "# Changelog\n\n## [Unreleased]\n\n### Security\n\n- not this release's\n\n## [{version}] - 2026-12-12\n\n{section}\n## [2026.12.1] - 2026-12-01\n\n### Security\n\n- an older release's\n"
    )
}

/// release.json as the assembled release carries it, checked against its
/// checksums.txt.
fn signed_metadata(dist: &Path, version: &str) -> SignedMetadata {
    let sums = std::fs::read_to_string(dist.join(CHECKSUMS)).unwrap();
    let data = std::fs::read(dist.join(METADATA)).unwrap();
    assert!(
        release::covered(&sums, METADATA, &data),
        "checksums.txt covers {METADATA}:\n{sums}"
    );
    SignedMetadata::read(&data, version).unwrap()
}

#[test]
fn r_aup_22_the_security_marker_is_inside_the_signed_content() {
    let v = "2026.12.13";
    let fixed = assemble(
        "security",
        v,
        &changelog(
            v,
            "### Fixed\n\n- a thing\n\n### Security\n\n- a hole closed\n",
        ),
    );
    assert!(
        signed_metadata(&fixed, v).security,
        "a section with ### Security marks the release"
    );
    let plain = assemble(
        "plain",
        v,
        &changelog(
            v,
            "### Fixed\n\n- a thing\n\n#### Security of the notes\n\n- a heading of another level\n",
        ),
    );
    assert!(
        !signed_metadata(&plain, v).security,
        "a section without one does not, whatever the sections around it say"
    );
    let rc = assemble(
        "rc",
        "2026.12.13-rc1",
        &changelog(v, "### Security\n\n- a hole closed\n"),
    );
    assert!(
        signed_metadata(&rc, "2026.12.13-rc1").security,
        "a release candidate reads its release's section"
    );

    // The reader ignores a ### Security heading in the notes and honours
    // the signed marker: two fixture releases, one marked and one whose
    // notes have the heading.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("release-metadata-reader-{}", std::process::id()));
    let r = Releases::new(&dir);
    r.broken("2099.1.2", "2099-01-02T00:00:00Z");
    r.publish("2099.1.3", "2099-01-03T00:00:00Z", true, Vec::new());
    let list_path = dir.join("releases.json");
    let mut list: Vec<Value> = serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
    for entry in &mut list {
        entry["body"] = json!(if entry["tag_name"] == "v2099.1.2" {
            "### Fixed\n\n- x\n\n### Security\n\n- y\n"
        } else {
            "### Fixed\n\n- x\n"
        });
    }
    std::fs::write(&list_path, serde_json::to_vec(&list).unwrap()).unwrap();
    let clock = Arc::new(ManualClock::new(
        "2099-01-03T00:00:00Z".parse().unwrap(),
        jiff::tz::TimeZone::UTC,
    ));
    let seams = Seams {
        source: Arc::new(DirSource(dir.clone())),
        verifier: Arc::new(Verdict::Accept),
        clock,
        version: "2099.1.1".into(),
    };
    assert!(
        !release::signed(&seams, "2099.1.2")
            .unwrap()
            .metadata
            .security,
        "the notes' heading decides nothing"
    );
    assert!(
        release::signed(&seams, "2099.1.3")
            .unwrap()
            .metadata
            .security,
        "the signed marker decides"
    );
    let published = seams.source.releases().unwrap();
    assert_eq!(
        published
            .iter()
            .find(|r| r.version == "2099.1.3")
            .unwrap()
            .published_at,
        Some("2099-01-03T00:00:00Z".parse().unwrap()),
        "when, from what is published"
    );
    let refused = Seams {
        verifier: Arc::new(Verdict::Refuse("not the release workflow".into())),
        ..seams
    };
    assert!(
        release::signed(&refused, "2099.1.3").is_err(),
        "a marker whose checksums do not verify is no marker"
    );

    // The approval gate: the jobs that sign and publish run in an environment,
    // which the repository protects with a required reviewer (SECURITY.md).
    let workflow = std::fs::read_to_string(repo().join(".github/workflows/release.yml")).unwrap();
    for name in ["sign", "publish"] {
        let at = workflow
            .find(&format!("\n  {name}:\n"))
            .unwrap_or_else(|| panic!("a {name} job"));
        let job: Vec<&str> = workflow[at..]
            .lines()
            .skip(2)
            .take_while(|l| l.is_empty() || l.starts_with("    "))
            .collect();
        assert!(
            job.iter()
                .take_while(|l| l.trim() != "steps:")
                .any(|l| l.trim() == "environment: release"),
            "the {name} job names the release environment"
        );
    }
    let security = std::fs::read_to_string(repo().join("SECURITY.md")).unwrap();
    assert!(
        security.contains("Required reviewers")
            && security.contains("`release`")
            && security.contains("Rulesets"),
        "SECURITY.md says how the environment and the tags are protected"
    );
    for scratch in [
        fixed.parent().unwrap(),
        plain.parent().unwrap(),
        rc.parent().unwrap(),
        &dir,
    ] {
        let _ = std::fs::remove_dir_all(scratch);
    }
}

#[test]
fn r_aup_16_the_release_carries_the_plugin_bundles_under_its_checksums() {
    let v = "2026.12.13";
    let dist = assemble("plugins", v, &changelog(v, "### Fixed\n\n- a thing\n"));
    let metadata = signed_metadata(&dist, v);
    let bundles = metadata
        .plugins
        .expect("release.json names the plugin bundles");
    assert_eq!(bundles, PluginBundles::named(v));
    let sums = std::fs::read_to_string(dist.join(CHECKSUMS)).unwrap();
    let archive = dist.join(&bundles.archive);
    assert!(
        release::covered(&sums, &bundles.archive, &std::fs::read(&archive).unwrap()),
        "checksums.txt covers {}:\n{sums}",
        bundles.archive
    );

    // The three bundles at the archive's top level, each at the release's
    // version, and nothing else.
    let files = unpack(&archive);
    let tops: std::collections::BTreeSet<&str> = files
        .iter()
        .map(|(n, _)| n.split('/').next().unwrap())
        .collect();
    assert_eq!(
        tops.into_iter().collect::<Vec<_>>(),
        ["claude-code", "codex", "pi"]
    );
    let json = |name: &str| -> Value {
        serde_json::from_slice(
            &files
                .iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("{name} in the archive"))
                .1,
        )
        .unwrap()
    };
    for manifest in [
        "claude-code/.claude-plugin/plugin.json",
        "codex/.claude-plugin/plugin.json",
        "codex/.codex-plugin/plugin.json",
        "pi/package.json",
    ] {
        assert_eq!(json(manifest)["version"], v, "{manifest}");
    }
    for marketplace in [
        "claude-code/.claude-plugin/marketplace.json",
        "codex/.claude-plugin/marketplace.json",
    ] {
        let m = json(marketplace);
        assert!(
            m["name"] == "gruntas"
                && m["plugins"][0]["name"] == "gruntas"
                && m["plugins"][0]["source"] == "./",
            "{marketplace}: marketplace gruntas offering plugin gruntas from its root"
        );
    }
    assert!(
        json("pi/package.json").get("devDependencies").is_none(),
        "the pi package as npm stages it"
    );
    for f in [
        "claude-code/hooks/hooks.json",
        "codex/hooks/codex.json",
        "codex/skills/gruntas/SKILL.md",
        "pi/src/loader.ts",
        "pi/LICENSE-MIT",
    ] {
        assert!(files.iter().any(|(n, _)| n == f), "{f} in the archive");
    }
    assert!(
        !files.iter().any(|(n, _)| n.ends_with(".test.ts")),
        "no tests in a bundle"
    );

    // gruntas takes it as AU08 places a release's bundles.
    let home = dist.parent().unwrap().join("home");
    gruntas_harness::plugins::place_bytes(&home, &std::fs::read(&archive).unwrap(), v)
        .unwrap()
        .keep();
    assert_eq!(gruntas_harness::plugins::placed(&home).as_deref(), Some(v));
    let _ = std::fs::remove_dir_all(dist.parent().unwrap());
}
