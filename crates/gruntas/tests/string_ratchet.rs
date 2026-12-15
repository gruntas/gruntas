//! The string ratchet (CLI language D13, R-CLI-13): how many non-test
//! string literals in each source file of gruntas, gruntas-harness,
//! gruntas-api, gruntas-core and gruntas-client carry an em dash or a
//! backtick, which human output never says. The counts are checked in
//! (tests/fixtures/ratchet/counts.txt) and may only fall: a file whose
//! count rises fails, and one whose count fell fails until its line is
//! lowered, so the fall is kept. The strings lists take them to zero.
//!
//! tests/fixtures/ratchet/allow.txt names what is not human output, a
//! file whole (MCP tool descriptions, markdown output, JSON-only strings),
//! with the reason after a `#`. `GRUNTAS_BLESS=1` rewrites the counts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CRATES: [&str; 5] = ["gruntas", "gruntas-harness", "gruntas-api", "gruntas-core", "gruntas-client"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ratchet").join(name)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

fn starts(s: &[char], i: usize, word: &str) -> bool {
    s[i..].iter().take(word.chars().count()).copied().eq(word.chars())
}

/// The end of a comment that starts at `i`, if one does: `//` to the end
/// of the line, `/* */` nested.
fn comment_end(s: &[char], mut i: usize) -> Option<usize> {
    if starts(s, i, "//") {
        while i < s.len() && s[i] != '\n' {
            i += 1;
        }
        return Some(i);
    }
    if !starts(s, i, "/*") {
        return None;
    }
    let mut nest = 0;
    while i < s.len() {
        if starts(s, i, "/*") {
            nest += 1;
            i += 2;
        } else if starts(s, i, "*/") {
            nest -= 1;
            i += 2;
            if nest == 0 {
                break;
            }
        } else {
            i += 1;
        }
    }
    Some(i)
}

/// A raw string at `i` (`r"…"`, `r#"…"#`, `br"…"`): its body and its end.
fn raw_string(s: &[char], i: usize) -> Option<(String, usize)> {
    let ident_before = i > 0 && (s[i - 1].is_alphanumeric() || s[i - 1] == '_');
    let mut j = match s[i] {
        _ if ident_before => return None,
        'r' => i + 1,
        'b' if s.get(i + 1) == Some(&'r') => i + 2,
        _ => return None,
    };
    let mut hashes = 0;
    while j < s.len() && s[j] == '#' {
        hashes += 1;
        j += 1;
    }
    if s.get(j) != Some(&'"') {
        return None;
    }
    let close: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
    let mut k = j + 1;
    while k < s.len() && !starts(s, k, &close) {
        k += 1;
    }
    Some((s[j + 1..k.min(s.len())].iter().collect(), k + close.chars().count()))
}

/// A quoted string at `i`: its body, escapes as written, and its end.
fn quoted(s: &[char], i: usize) -> (String, usize) {
    let mut k = i + 1;
    while k < s.len() && s[k] != '"' {
        k += if s[k] == '\\' { 2 } else { 1 };
    }
    (s[i + 1..k.min(s.len())].iter().collect(), k + 1)
}

/// Past a char literal (`'x'`, `'\n'`, `'\u{2014}'`) or a lifetime at `i`.
fn past_quote(s: &[char], i: usize) -> usize {
    if s.get(i + 1) == Some(&'\\') {
        // Past the escaped character, which may be a quote itself: '\''.
        let mut k = i + 3;
        while k < s.len() && s[k] != '\'' {
            k += 1;
        }
        k + 1
    } else if s.get(i + 2) == Some(&'\'') {
        i + 3
    } else {
        i + 1
    }
}

/// Where test code is: the depth of the braces a `#[cfg(test)]` or
/// `#[test]` item opened, while inside it.
#[derive(Default)]
struct Tests {
    depth: usize,
    from: Option<usize>,
    pending: bool,
}

impl Tests {
    fn brace(&mut self, c: char) {
        match c {
            '{' => {
                self.depth += 1;
                if self.pending {
                    self.from = Some(self.depth);
                    self.pending = false;
                }
            }
            '}' => {
                if self.from == Some(self.depth) {
                    self.from = None;
                }
                self.depth = self.depth.saturating_sub(1);
            }
            ';' => self.pending = false,
            _ => {}
        }
    }

    fn inside(&self) -> bool {
        self.from.is_some()
    }
}

/// The string literals of `src` outside test code: `#[cfg(test)]` items
/// and `#[test]` functions. Comments are skipped; a char literal is not a
/// string; a raw string ends at its own number of `#`s.
pub fn literals(src: &str) -> Vec<String> {
    let s: Vec<char> = src.chars().collect();
    let (mut i, mut tests, mut out) = (0usize, Tests::default(), Vec::new());
    while i < s.len() {
        if let Some(end) = comment_end(&s, i) {
            i = end;
            continue;
        }
        if ["#[cfg(test)]", "#[cfg(all(test", "#[test]"].iter().any(|w| starts(&s, i, w)) {
            tests.pending = !tests.inside();
            i += 2;
            continue;
        }
        let found = raw_string(&s, i).or_else(|| (s[i] == '"').then(|| quoted(&s, i)));
        if let Some((body, end)) = found {
            if !tests.inside() {
                out.push(body);
            }
            i = end;
            continue;
        }
        if s[i] == '\'' {
            i = past_quote(&s, i);
            continue;
        }
        tests.brace(s[i]);
        i += 1;
    }
    out
}

/// Whether a literal says what human output never does.
fn carries(lit: &str) -> bool {
    lit.contains('—') || lit.contains('`')
}

/// `path` relative to crates/, counted.
fn counts() -> BTreeMap<String, usize> {
    let allowed = allowed();
    let mut files = Vec::new();
    for c in CRATES {
        walk(&root().join(c).join("src"), &mut files);
    }
    let mut out = BTreeMap::new();
    for f in files {
        let rel = f.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
        if allowed.iter().any(|a| rel == *a || rel.starts_with(&format!("{a}/"))) {
            continue;
        }
        let n = literals(&std::fs::read_to_string(&f).unwrap()).iter().filter(|l| carries(l)).count();
        if n > 0 {
            out.insert(rel, n);
        }
    }
    out
}

fn allowed() -> Vec<String> {
    std::fs::read_to_string(fixture("allow.txt"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.split('#').next().unwrap_or_default().trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn recorded() -> BTreeMap<String, usize> {
    std::fs::read_to_string(fixture("counts.txt"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let (n, f) = l.trim().split_once(' ').unwrap_or_else(|| panic!("a counts line is `<n> <file>`: {l}"));
            (f.trim().to_string(), n.parse().unwrap())
        })
        .collect()
}

/// What the counts `now` break against the counts `was`: a rise, and a
/// fall not yet written down.
fn breaches(was: &BTreeMap<String, usize>, now: &BTreeMap<String, usize>) -> Vec<String> {
    let mut failed = Vec::new();
    for (f, n) in now {
        let before = was.get(f).copied().unwrap_or(0);
        if *n > before {
            failed.push(format!("{f}: {n} strings with an em dash or a backtick, up from {before}: say it without them"));
        }
    }
    for (f, before) in was {
        let n = now.get(f).copied().unwrap_or(0);
        if n < *before {
            failed.push(format!("{f}: down to {n} from {before}: lower its line in tests/fixtures/ratchet/counts.txt (GRUNTAS_BLESS=1)"));
        }
    }
    failed
}

/// R-CLI-13: no file's count rises, and a fall is written down.
#[test]
fn r_cli_13_the_string_ratchet_only_falls() {
    let now = counts();
    let was = recorded();
    // Blessing writes the falls down, never a rise.
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        let kept: BTreeMap<String, usize> = now.iter().map(|(f, n)| (f.clone(), (*n).min(was.get(f).copied().unwrap_or(0)))).filter(|(_, n)| *n > 0).collect();
        let total: usize = kept.values().sum();
        let mut text = format!("# Non-test string literals with an em dash or a backtick, per file: {total} in all.\n# Only ever lowered; see tests/string_ratchet.rs.\n");
        for (f, n) in &kept {
            text.push_str(&format!("{n} {f}\n"));
        }
        std::fs::write(fixture("counts.txt"), text).unwrap();
    }
    let failed = breaches(&recorded(), &now);
    assert!(failed.is_empty(), "the string ratchet:\n{}", failed.join("\n"));
}

/// Every allowlisted path is there: a renamed file is not allowed by name.
#[test]
fn r_cli_13_every_allowed_path_exists() {
    for a in allowed() {
        assert!(root().join(&a).exists(), "{a} is allowlisted and not in crates/");
    }
}

#[test]
fn r_cli_13_the_scanner_reads_literals_outside_tests_and_comments() {
    let src = r##"
        // "— in a comment"
        /* "— in a block" */
        fn a() -> &'static str { let c = '"'; let d = '\u{2014}'; let q = ['\'', '"']; "one — two" }
        fn b() { let _ = r#"raw `x`"#; let _ = "plain"; let _ = "esc \" `q`"; }
        #[cfg(test)]
        mod tests { fn t() { let _ = "— test"; } }
        #[test]
        fn t2() { let _ = "— also test"; }
        fn c() { let _ = "after — tests"; }
    "##;
    let lits = literals(src);
    let said: Vec<&String> = lits.iter().filter(|l| carries(l)).collect();
    assert_eq!(said, ["one — two", "raw `x`", "esc \\\" `q`", "after — tests"]);
}

/// A rise fails, a new file with one fails, and a fall must be written down.
#[test]
fn r_cli_13_a_rise_fails() {
    let was: BTreeMap<String, usize> = [("a.rs".to_string(), 2), ("c.rs".to_string(), 4)].into();
    let now: BTreeMap<String, usize> = [("a.rs".to_string(), 3), ("b.rs".to_string(), 1), ("c.rs".to_string(), 4)].into();
    let failed = breaches(&was, &now);
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed[0].starts_with("a.rs: 3") && failed[1].starts_with("b.rs: 1"));
    assert!(breaches(&was, &was).is_empty());
    let fell: BTreeMap<String, usize> = [("a.rs".to_string(), 1), ("c.rs".to_string(), 4)].into();
    assert_eq!(breaches(&was, &fell), ["a.rs: down to 1 from 2: lower its line in tests/fixtures/ratchet/counts.txt (GRUNTAS_BLESS=1)"]);
}
