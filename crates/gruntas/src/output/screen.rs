//! D18's lint for onboarding screens (R-ONB2-21): what install, setup,
//! `machines add`, a join, a toast and the not-visible lines print. A
//! screen is at most `WIDTH` columns and `LINES` lines, and says "machine",
//! never one of `FORBIDDEN`.
//!
//! The screens are checked as golden transcripts
//! (`crates/gruntas/tests/fixtures/journeys`, `tests/onboarding_screens.rs`)
//! and, for a line built in a unit test, by calling `lint` on it. The rest
//! of D18 (one next action, a command alone on an indented line, ✓ only once
//! true) is for the screen's own tests to hold.

/// The widest a line may be, in columns.
pub const WIDTH: usize = 72;
/// The most lines a screen may have.
pub const LINES: usize = 12;
/// Words an onboarding screen never says, matched at a word's start in any
/// case: "devices" is "device", "enrolled" is "enrol".
pub const FORBIDDEN: [&str; 7] = ["device list", "device", "chain", "enrol", "pairing", "daemon", "hosting"];

/// One way a screen breaks D18. Lines count from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Breach {
    Wide { line: usize, columns: usize },
    Long { lines: usize },
    Word { line: usize, word: &'static str },
}

impl Breach {
    /// `width`, `lines` or `word`.
    pub fn rule(&self) -> &'static str {
        match self {
            Breach::Wide { .. } => "width",
            Breach::Long { .. } => "lines",
            Breach::Word { .. } => "word",
        }
    }
}

impl std::fmt::Display for Breach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Breach::Wide { line, columns } => write!(f, "line {line} is {columns} columns, over {WIDTH}"),
            Breach::Long { lines } => write!(f, "{lines} lines, over {LINES}"),
            Breach::Word { line, word } => write!(f, "line {line} says \"{word}\": say \"machine\", or say it another way"),
        }
    }
}

/// Every way `screen` breaks D18's width, length and words. A screen's
/// last newline ends its last line, and starts none.
pub fn lint(screen: &str) -> Vec<Breach> {
    let lines: Vec<&str> = screen.lines().collect();
    let mut out = Vec::new();
    if lines.len() > LINES {
        out.push(Breach::Long { lines: lines.len() });
    }
    for (i, line) in lines.iter().enumerate() {
        let columns = line.chars().count();
        if columns > WIDTH {
            out.push(Breach::Wide { line: i + 1, columns });
        }
        let lower = line.to_lowercase();
        // "device list" is said once, not as "device" too.
        if let Some(word) = FORBIDDEN.iter().find(|w| says(&lower, w)) {
            out.push(Breach::Word { line: i + 1, word });
        }
    }
    out
}

/// Whether `line` has `word` at the start of one of its words.
fn says(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(at, _)| !line[..at].chars().next_back().is_some_and(char::is_alphanumeric))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-ONB2-21: a deliberate 73-column line fails; 72 passes.
    #[test]
    fn r_onb2_21_a_73_column_line_fails_and_72_passes() {
        let at = |n| "x".repeat(n);
        assert_eq!(lint(&at(72)), []);
        assert_eq!(lint(&at(73)), [Breach::Wide { line: 1, columns: 73 }]);
        // Columns are characters, not bytes: ✓ and → are one each.
        assert_eq!(lint(&format!("  ✓ {}", at(68))), []);
        assert_eq!(lint(&format!("ok\n  ✓ {}\n", at(69))), [Breach::Wide { line: 2, columns: 73 }]);
        assert_eq!(lint(&format!("ok\n  ✓ {}\n", at(69)))[0].to_string(), "line 2 is 73 columns, over 72");
    }

    #[test]
    fn r_onb2_21_a_screen_is_at_most_twelve_lines() {
        assert_eq!(lint(&"a\n".repeat(12)), []);
        assert_eq!(lint(&"a\n".repeat(13)), [Breach::Long { lines: 13 }]);
    }

    #[test]
    fn r_onb2_21_the_forbidden_words_fail_at_a_words_start_in_any_case() {
        for (line, word) in [("Your device list", "device list"), ("2 Devices", "device"), ("the chain name", "chain"), ("Enrolled", "enrol"), ("pairing code", "pairing"), ("the daemon is up", "daemon"), ("hosting sessions", "hosting")] {
            assert_eq!(lint(line), [Breach::Word { line: 1, word }], "{line}");
        }
        // "machine" is the word; another word that merely holds one is fine.
        for fine in ["This machine is set up.", "a blockchain", "hosts it", "repairing"] {
            assert_eq!(lint(fine), [], "{fine}");
        }
    }
}
