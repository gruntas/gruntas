//! The string ratchet (CLI language D13, R-CLI-13), held at zero: no
//! non-test string literal in a source file of gruntas, gruntas-harness,
//! gruntas-api, gruntas-core or gruntas-client carries an em dash or a
//! backtick, which human output never says.
//!
//! tests/fixtures/ratchet/allow.txt names what is not human output, a
//! file whole (MCP tool descriptions, markdown output, JSON-only strings),
//! with the reason after a `#`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CRATES: [&str; 5] = [
    "gruntas",
    "gruntas-harness",
    "gruntas-api",
    "gruntas-core",
    "gruntas-client",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ratchet")
        .join(name)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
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
    s[i..]
        .iter()
        .take(word.chars().count())
        .copied()
        .eq(word.chars())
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
    let close: String = std::iter::once('"')
        .chain(std::iter::repeat_n('#', hashes))
        .collect();
    let mut k = j + 1;
    while k < s.len() && !starts(s, k, &close) {
        k += 1;
    }
    Some((
        s[j + 1..k.min(s.len())].iter().collect(),
        k + close.chars().count(),
    ))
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
        if ["#[cfg(test)]", "#[cfg(all(test", "#[test]"]
            .iter()
            .any(|w| starts(&s, i, w))
        {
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

/// The files that carry one, relative to crates/, with how many.
fn counts() -> BTreeMap<String, usize> {
    let allowed = allowed();
    let mut files = Vec::new();
    for c in CRATES {
        walk(&root().join(c).join("src"), &mut files);
    }
    let mut out = BTreeMap::new();
    for f in files {
        let rel = f
            .strip_prefix(root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if allowed
            .iter()
            .any(|a| rel == *a || rel.starts_with(&format!("{a}/")))
        {
            continue;
        }
        let n = literals(&std::fs::read_to_string(&f).unwrap())
            .iter()
            .filter(|l| carries(l))
            .count();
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

/// R-CLI-13: not one string with an em dash or a backtick, outside the
/// allowlist.
#[test]
fn r_cli_13_the_string_ratchet_is_at_zero() {
    let failed: Vec<String> = counts()
        .iter()
        .map(|(f, n)| {
            format!("{f}: {n} strings with an em dash or a backtick: say it without them")
        })
        .collect();
    assert!(
        failed.is_empty(),
        "the string ratchet:\n{}",
        failed.join("\n")
    );
}

/// Every allowlist entry says why, after a `#`.
#[test]
fn r_cli_13_every_allowed_path_says_why() {
    let text = std::fs::read_to_string(fixture("allow.txt")).unwrap();
    for l in text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        assert!(
            l.split_once('#')
                .is_some_and(|(_, why)| !why.trim().is_empty()),
            "{l} is allowlisted without a reason after a #"
        );
    }
}

/// Every allowlisted path is there: a renamed file is not allowed by name.
#[test]
fn r_cli_13_every_allowed_path_exists() {
    for a in allowed() {
        assert!(
            root().join(&a).exists(),
            "{a} is allowlisted and not in crates/"
        );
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
    assert_eq!(
        said,
        ["one — two", "raw `x`", "esc \\\" `q`", "after — tests"]
    );
}
