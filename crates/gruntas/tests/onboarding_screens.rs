//! D18 over every onboarding screen's golden transcript (R-ONB2-21): each
//! file in tests/fixtures/journeys is one screen as a person reads it
//! (`first_run.rs` writes them, `GRUNTAS_BLESS=1` rewrites them), and
//! `gruntas::output::screen::lint` holds it to 72 columns, 12 lines and
//! D18's words. A new onboarding screen's transcript goes there.
//!
//! `OWED` names the transcripts that broke D18 before the lint, each with
//! the rule it breaks and the ticket that fixes it. An owed breach that is
//! fixed fails here too, so its line comes out with the fix.

use gruntas::output::screen::{Breach, lint};
use std::path::{Path, PathBuf};

/// `(transcript, rule, ticket)`: a breach the lint found the day it landed.
const OWED: &[(&str, &str, &str)] = &[];

fn transcripts() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/journeys");
    let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    all.sort();
    assert!(!all.is_empty(), "no transcripts in {}", dir.display());
    all
}

fn owes(name: &str, rule: &str) -> bool {
    OWED.iter().any(|(n, r, _)| *n == name && *r == rule)
}

/// The CLI language's rules (D13) over the same transcripts, `(transcript,
/// rule, ticket)` for each breach they had the day the rules landed: the
/// onboarding screens list (B12–B14) rewrites these screens in the
/// language, and takes its lines out.
const OWED_CLI: &[(&str, &str, &str)] = &[("not-visible-status", "word", "onboarding B12–B14")];

/// R-CLI-13: the onboarding transcripts under the CLI language's rules,
/// less what is owed; an owed breach that is fixed fails until its line
/// comes out.
#[test]
fn r_cli_13_onboarding_transcripts_pass_the_cli_language_or_are_owed() {
    use gruntas::output::screen::{Kind, lint_kind};
    let mut failed = Vec::new();
    for file in transcripts() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&file).unwrap();
        let rules = lint_kind(&text, Kind::OneThing);
        let owed = |rule: &str| OWED_CLI.iter().any(|(n, r, _)| *n == name && *r == rule);
        // D18's own breaches are the test above's.
        for r in rules
            .iter()
            .filter(|r| !matches!(r.rule(), "width" | "lines") && !owed(r.rule()))
        {
            failed.push(format!("{name}: {r}"));
        }
        for (_, rule, ticket) in OWED_CLI.iter().filter(|(n, ..)| *n == name) {
            if !rules.iter().any(|r| r.rule() == *rule) {
                failed.push(format!("{name} no longer breaks the CLI language's {rule}: take its line out of OWED_CLI ({ticket})"));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "the CLI language:\n{}",
        failed.join("\n")
    );
}

#[test]
fn r_onb2_21_every_onboarding_transcript_passes_d18() {
    let mut failed = Vec::new();
    for file in transcripts() {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&file).unwrap();
        let breaches = lint(&text);
        for b in breaches.iter().filter(|b| !owes(&name, b.rule())) {
            failed.push(format!("{name}: {b}"));
        }
        // Fixed: the owed line comes out.
        for (_, rule, ticket) in OWED.iter().filter(|(n, ..)| *n == name) {
            if !breaches.iter().any(|b| b.rule() == *rule) {
                failed.push(format!(
                    "{name} no longer breaks D18's {rule}: take its line out of OWED ({ticket})"
                ));
            }
        }
    }
    assert!(failed.is_empty(), "D18:\n{}", failed.join("\n"));
}

/// Every owed transcript is there: a renamed one is not owed by name.
#[test]
fn r_onb2_21_every_owed_transcript_exists() {
    let names: Vec<String> = transcripts()
        .iter()
        .map(|f| f.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    for (name, _, ticket) in OWED {
        assert!(
            names.iter().any(|n| n == name),
            "{name} ({ticket}) is owed and not in tests/fixtures/journeys"
        );
    }
}

/// The lint as the suite runs it fails a transcript with a deliberate
/// 73-column line, and passes it at 72.
#[test]
fn r_onb2_21_the_lint_fails_a_73_column_transcript() {
    let screen = |n: usize| format!("  ✓ Joined as 'studio'.\n  {}\n", "x".repeat(n - 2));
    assert_eq!(lint(&screen(72)), []);
    assert_eq!(
        lint(&screen(73)),
        [Breach::Wide {
            line: 2,
            columns: 73
        }]
    );
}

/// The string literals of the CLI's source, outside comments: what output
/// can say. `(file, line number, line)`.
fn said_in_source() -> Vec<(String, usize, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        // A file's tests say what output must not.
        let text = text
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        for (i, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if !code.starts_with("//") && code.contains('"') {
                out.push((f.display().to_string(), i + 1, line.to_string()));
            }
        }
    }
    out
}

/// Every golden transcript, the onboarding ones and the black-box cases'.
fn every_transcript() -> Vec<(PathBuf, String)> {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden");
    let mut all: Vec<PathBuf> = transcripts();
    for dir in ["cases", "cases-full"] {
        if let Ok(entries) = std::fs::read_dir(cases.join(dir)) {
            all.extend(
                entries
                    .map(|e| e.unwrap().path().join("expected"))
                    .filter(|p| p.is_file()),
            );
        }
    }
    all.into_iter()
        .map(|p| (p.clone(), std::fs::read_to_string(&p).unwrap()))
        .collect()
}

/// R-ONB2-7, D4, D5: no name output holds a raw hostname, the device
/// list's own word for a name, or sudo and OS-hostname advice.
#[test]
fn r_onb2_7_no_name_output_says_a_raw_hostname_chain_name_or_sudo() {
    const NEVER: [&str; 5] = [
        "chain name",
        ".localdomain",
        "DESKTOP-",
        "scutil",
        "sudo hostname",
    ];
    let mut found = Vec::new();
    for (file, text) in every_transcript() {
        for word in NEVER.iter().filter(|w| text.contains(**w)) {
            found.push(format!("{}: {word}", file.display()));
        }
    }
    for (file, n, line) in said_in_source() {
        for word in NEVER.iter().filter(|w| line.contains(**w)) {
            found.push(format!("{file}:{n}: {word}"));
        }
    }
    assert!(found.is_empty(), "name output says:\n{}", found.join("\n"));
}

/// R-ONB2-8, D16: nothing offers `gruntas server stop` as a fix: the
/// stale-daemon fix, and every other, is a restart.
#[test]
fn r_onb2_8_no_output_offers_server_stop_as_a_fix() {
    let offers = |l: &str| {
        l.contains("Some(\"gruntas server stop\")")
            || l.contains("— gruntas server stop")
            || l.contains("fix: gruntas server stop")
    };
    let found: Vec<String> = said_in_source()
        .into_iter()
        .filter(|(_, _, l)| offers(l))
        .map(|(f, n, l)| format!("{f}:{n}: {}", l.trim()))
        .collect();
    assert!(found.is_empty(), "offered as a fix:\n{}", found.join("\n"));
}
