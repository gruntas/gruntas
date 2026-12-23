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
pub const FORBIDDEN: [&str; 7] = [
    "device list",
    "device",
    "chain",
    "enrol",
    "pairing",
    "daemon",
    "hosting",
];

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
            Breach::Wide { line, columns } => {
                write!(f, "line {line} is {columns} columns, over {WIDTH}")
            }
            Breach::Long { lines } => write!(f, "{lines} lines, over {LINES}"),
            Breach::Word { line, word } => write!(
                f,
                "line {line} says \"{word}\": say \"machine\", or say it another way"
            ),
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
            out.push(Breach::Wide {
                line: i + 1,
                columns,
            });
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
    line.match_indices(word).any(|(at, _)| {
        !line[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    })
}

/// What kind of screen a transcript is (CLI language D1): errors and
/// one-thing screens are at most [`LINES`] lines; lists and help have no
/// line cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Error,
    OneThing,
    List,
    Help,
}

impl Kind {
    /// From a golden transcript's file name: `error-…`, `list-…`, `help-…`,
    /// and anything else is one thing.
    pub fn of_file(stem: &str) -> Kind {
        match stem.split(['-', '.']).next() {
            Some("error") => Kind::Error,
            Some("list") => Kind::List,
            Some("help") => Kind::Help,
            _ => Kind::OneThing,
        }
    }

    fn capped(self) -> bool {
        matches!(self, Kind::Error | Kind::OneThing)
    }
}

/// Characters no human screen says (D1), outside commands, flags, usage
/// tokens and echoed input.
pub const BANNED_CHARS: [char; 3] = ['—', '`', ';'];
/// Words no human screen says (D1), matched as [`FORBIDDEN`] is.
pub const BANNED: [&str; 16] = [
    "device",
    "chain",
    "enrol",
    "pairing",
    "daemon",
    "hosting",
    "tailnet",
    "instance",
    "registry",
    "successfully",
    "please",
    "simply",
    "reads like",
    "calls itself",
    "device list",
    "but then",
];

/// One way a screen breaks the CLI language's rules (D1, D13), beyond
/// [`Breach`]'s width, length and words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// One of D18's (width, lines, words).
    D18(Breach),
    /// A banned character, outside what is exempt.
    Char { line: usize, ch: char },
    /// A second `→`: a screen has one next action.
    Arrow { line: usize },
    /// A `✓` line that goes on with "but": a ✓ is true, full stop.
    But { line: usize },
}

impl Rule {
    pub fn rule(&self) -> &'static str {
        match self {
            Rule::D18(b) => b.rule(),
            Rule::Char { .. } => "char",
            Rule::Arrow { .. } => "arrow",
            Rule::But { .. } => "but",
        }
    }
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Rule::D18(b) => b.fmt(f),
            Rule::Char { line, ch } => write!(
                f,
                "line {line} says {ch:?}: no em dash, backtick or semicolon"
            ),
            Rule::Arrow { line } => {
                write!(f, "line {line} is a second →: one next action a screen")
            }
            Rule::But { line } => write!(f, "line {line} is a ✓ with a \"but\": say it with !"),
        }
    }
}

/// The flags that take a value, by name: what follows one is its value.
fn valued_flags() -> &'static std::collections::HashSet<String> {
    static FLAGS: std::sync::LazyLock<std::collections::HashSet<String>> =
        std::sync::LazyLock::new(|| {
            let c = crate::cli::catalog::catalog("dev");
            c.all_flags()
                .into_iter()
                .filter(|f| f.kind != crate::cli::catalog::BOOL)
                .map(|f| format!("--{}", f.name))
                .collect()
        });
    &FLAGS
}

/// Every word that may follow `gruntas` in a command: the catalog's
/// commands and subcommands, and the older names.
fn command_words() -> &'static std::collections::HashSet<String> {
    static WORDS: std::sync::LazyLock<std::collections::HashSet<String>> =
        std::sync::LazyLock::new(|| {
            let c = crate::cli::catalog::catalog("dev");
            let mut w: std::collections::HashSet<String> = c
                .commands
                .iter()
                .flat_map(|cmd| {
                    std::iter::once(cmd.name.clone())
                        .chain(cmd.subcommands.iter().map(|s| s.name.clone()))
                })
                .collect();
            w.extend(
                crate::cli::catalog::ALIASES
                    .iter()
                    .map(|(old, _)| old.to_string()),
            );
            w
        });
    &WORDS
}

/// Where the command starting at `words[0]` (`gruntas`) ends: after the
/// catalog's words, flags, a flag's value, and `<usage>` tokens.
fn command_end(words: &[&str]) -> usize {
    let mut i = 1;
    let mut value_next = false;
    while let Some(w) = words.get(i) {
        let bare = w.trim_end_matches([',', '.', ':', ')']);
        let known = command_words().contains(bare) && i <= 3;
        let flag = bare.starts_with('-') && bare.len() > 1;
        let usage = bare.starts_with('<') || bare.starts_with('[');
        if !(known || flag || usage || value_next) {
            break;
        }
        value_next = valued_flags().contains(bare);
        i += 1;
        if *w != bare {
            break;
        }
    }
    i
}

/// The parts of a line no rule reads (D1's exemptions): a `$ ` line that
/// shows what was typed, a command alone in column 4, a command in a line
/// (`gruntas`, then the catalog's words and the flags it takes), a flag, a
/// `<usage>` token, a URL, and any word typed on a `$ ` line.
fn said(line: &str, typed: &[String]) -> String {
    let body = line.trim_start();
    if body.starts_with("$ ") {
        return String::new();
    }
    // A command alone in column 4 is exempt up to two spaces or ` · `.
    if line.starts_with("    gruntas ") && line.len() - body.len() == 4 {
        let end = [" · ", "  "]
            .iter()
            .filter_map(|sep| body.find(sep))
            .min()
            .unwrap_or(body.len());
        return said(&body[end..], typed);
    }
    let words: Vec<&str> = line.split(' ').collect();
    let mut kept = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if words[i].trim_start_matches('(') == "gruntas" && words.get(i + 1).is_some() {
            i += command_end(&words[i..]);
            continue;
        }
        let w = words[i];
        let bare = w.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | '.' | ':' | '"' | '\''));
        let exempt = bare.starts_with('-') && bare.len() > 1
            || bare.starts_with('<')
            || bare.contains("://")
            || typed.iter().any(|t| t.eq_ignore_ascii_case(bare));
        if !exempt {
            kept.push(w);
        }
        i += 1;
    }
    kept.join(" ")
}

/// A help row without its first column: `  devices list   Your machines` is
/// `Your machines`. A line that is not a row is itself.
fn help_row(line: &str) -> &str {
    let body = line.trim_start();
    if body.len() == line.len() {
        return line;
    }
    match body.find("  ") {
        Some(at) => &body[at..],
        None => line,
    }
}

/// Every way `screen`, a screen of `kind`, breaks the CLI language (D1,
/// D13): D18's width and, for errors and one-thing screens, its 12 lines;
/// the banned characters and words outside what is exempt; a second `→`;
/// a `✓` line with "but". Lines that show what was typed (`$ gruntas …`)
/// are not counted, and the words typed on them are echoed input; nor
/// are a QR block's (decision 01a28525), which [`qr_rows`] recognises.
pub fn lint_kind(screen: &str, kind: Kind) -> Vec<Rule> {
    let lines: Vec<&str> = screen.lines().collect();
    let typed: Vec<String> = lines
        .iter()
        .filter_map(|l| l.trim_start().strip_prefix("$ "))
        .flat_map(|l| l.split_whitespace().map(str::to_string))
        .collect();
    let mut out = Vec::new();
    let qr = qr_rows(&lines);
    let shown = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| !l.trim_start().starts_with("$ ") && !qr[*i])
        .count();
    if kind.capped() && shown > LINES {
        out.push(Rule::D18(Breach::Long { lines: shown }));
    }
    let mut arrows = 0;
    for (i, line) in lines.iter().enumerate() {
        let n = i + 1;
        let columns = line.chars().count();
        if columns > WIDTH && !line.trim_start().starts_with("$ ") {
            out.push(Rule::D18(Breach::Wide { line: n, columns }));
        }
        // A help row's first column is a command's name, which is exempt.
        let line_said = if kind == Kind::Help {
            help_row(line)
        } else {
            line
        };
        let words = said(line_said, &typed);
        let lower = words.to_lowercase();
        if let Some(word) = BANNED
            .iter()
            .filter(|w| says(&lower, w))
            .max_by_key(|w| w.len())
        {
            out.push(Rule::D18(Breach::Word { line: n, word }));
        }
        if let Some(ch) = words.chars().find(|c| BANNED_CHARS.contains(c)) {
            out.push(Rule::Char { line: n, ch });
        }
        if line.contains('→') && !line.trim_start().starts_with("$ ") {
            arrows += 1;
            if arrows == 2 {
                out.push(Rule::Arrow { line: n });
            }
        }
        if line.trim_start().starts_with('✓')
            && lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == "but")
        {
            out.push(Rule::But { line: n });
        }
    }
    out
}

/// Which of `lines` are a QR block as `telegram::qr` draws it: a run of
/// at least 15 lines (the smallest QR's 21 modules and its quiet zone of
/// four, two modules a line) of one width, each made only of `█`, `▀`, `▄` and spaces and opening
/// and closing on its light quiet zone, `█`.
fn qr_rows(lines: &[&str]) -> Vec<bool> {
    let row = |l: &str| {
        l.starts_with('█')
            && l.ends_with('█')
            && l.chars().all(|c| matches!(c, '█' | '▀' | '▄' | ' '))
    };
    let mut out = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let width = lines[i].chars().count();
        let run = lines[i..]
            .iter()
            .take_while(|l| row(l) && l.chars().count() == width)
            .count();
        if run >= 15 {
            out[i..i + run].iter_mut().for_each(|r| *r = true);
        }
        i += run.max(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-ONB2-21: a deliberate 73-column line fails; 72 passes.
    #[test]
    fn r_onb2_21_a_73_column_line_fails_and_72_passes() {
        let at = |n| "x".repeat(n);
        assert_eq!(lint(&at(72)), []);
        assert_eq!(
            lint(&at(73)),
            [Breach::Wide {
                line: 1,
                columns: 73
            }]
        );
        // Columns are characters, not bytes: ✓ and → are one each.
        assert_eq!(lint(&format!("  ✓ {}", at(68))), []);
        assert_eq!(
            lint(&format!("ok\n  ✓ {}\n", at(69))),
            [Breach::Wide {
                line: 2,
                columns: 73
            }]
        );
        assert_eq!(
            lint(&format!("ok\n  ✓ {}\n", at(69)))[0].to_string(),
            "line 2 is 73 columns, over 72"
        );
    }

    #[test]
    fn r_onb2_21_a_screen_is_at_most_twelve_lines() {
        assert_eq!(lint(&"a\n".repeat(12)), []);
        assert_eq!(lint(&"a\n".repeat(13)), [Breach::Long { lines: 13 }]);
    }

    #[test]
    fn r_onb2_21_the_forbidden_words_fail_at_a_words_start_in_any_case() {
        for (line, word) in [
            ("Your device list", "device list"),
            ("2 Devices", "device"),
            ("the chain name", "chain"),
            ("Enrolled", "enrol"),
            ("pairing code", "pairing"),
            ("the daemon is up", "daemon"),
            ("hosting sessions", "hosting"),
        ] {
            assert_eq!(lint(line), [Breach::Word { line: 1, word }], "{line}");
        }
        // "machine" is the word; another word that merely holds one is fine.
        for fine in [
            "This machine is set up.",
            "a blockchain",
            "hosts it",
            "repairing",
        ] {
            assert_eq!(lint(fine), [], "{fine}");
        }
    }

    /// R-CLI-13, L02: a 73-column line, a banned word and a second → each
    /// fail; `gruntas devices` in a hint passes.
    #[test]
    fn r_cli_13_the_screen_lint_fails_width_words_and_a_second_arrow() {
        let k = Kind::OneThing;
        assert_eq!(lint_kind(&"x".repeat(72), k), []);
        assert_eq!(
            lint_kind(&"x".repeat(73), k),
            [Rule::D18(Breach::Wide {
                line: 1,
                columns: 73
            })]
        );
        assert_eq!(
            lint_kind("Removed successfully", k),
            [Rule::D18(Breach::Word {
                line: 1,
                word: "successfully"
            })]
        );
        assert_eq!(lint_kind("Your tailnet is up", k)[0].rule(), "word");
        assert_eq!(
            lint_kind(
                "→ Fix it:\n    gruntas doctor --fix\n→ Or:\n    gruntas setup",
                k
            ),
            [Rule::Arrow { line: 3 }]
        );
        assert_eq!(
            lint_kind("→ Your machines:\n    gruntas devices", k),
            [],
            "a command is exempt"
        );
        assert_eq!(
            lint_kind("! Older name: gruntas devices list · gruntas help --all", k),
            []
        );
        assert_eq!(
            lint_kind("  --model <instance/model>   pick one", k),
            [],
            "flags and usage tokens are exempt"
        );
        // "gruntas" before a word that is no command exempts nothing after it.
        let rules: Vec<&str> = lint_kind("The gruntas daemon is down; please wait", k)
            .iter()
            .map(Rule::rule)
            .collect();
        assert_eq!(rules, ["word", "char"]);
        assert_eq!(
            lint_kind("Run gruntas connect anthropic --name work", k),
            []
        );
        // A flag with no value exempts nothing after it; a command alone in
        // column 4 is exempt only up to two spaces.
        assert_eq!(
            lint_kind("Use gruntas status --all daemon here", k)[0].rule(),
            "word"
        );
        assert_eq!(
            lint_kind("    gruntas status  the daemon", k)[0].rule(),
            "word"
        );
    }

    #[test]
    fn r_cli_13_banned_characters_and_the_check_but() {
        let k = Kind::OneThing;
        assert_eq!(
            lint_kind("Saved — done", k),
            [Rule::Char { line: 1, ch: '—' }]
        );
        assert_eq!(lint_kind("run `x`", k), [Rule::Char { line: 1, ch: '`' }]);
        assert_eq!(lint_kind("one; two", k), [Rule::Char { line: 1, ch: ';' }]);
        assert_eq!(
            lint_kind("✓ Server running, but slow", k),
            [Rule::But { line: 1 }]
        );
        assert_eq!(lint_kind("! Server running, but slow", k), []);
        assert_eq!(
            lint_kind("✓ Contributed by butler", k),
            [],
            "a word holding \"but\" is fine"
        );
    }

    /// Decision 01a28525: a QR block is not counted toward the 12 lines;
    /// the text around it still is.
    #[test]
    fn a_qr_block_is_not_counted_toward_the_twelve_lines() {
        let qr = "█▀▄ ▄▀██ ▀▄█\n".repeat(15);
        let k = Kind::OneThing;
        assert_eq!(
            lint_kind(
                &format!(
                    "$ gruntas setup\n{}{qr}{}",
                    "a\n".repeat(3),
                    "a\n".repeat(9)
                ),
                k
            ),
            []
        );
        assert_eq!(
            lint_kind(&format!("{}{qr}{}", "a\n".repeat(3), "a\n".repeat(10)), k),
            [Rule::D18(Breach::Long { lines: 13 })]
        );
        // Too few rows, or rows of more than one width, are no QR.
        assert_eq!(
            lint_kind(&"█▀▄ █\n".repeat(14), k),
            [Rule::D18(Breach::Long { lines: 14 })]
        );
        let ragged = format!("{}█▀▄█\n", "█▀▄ █\n".repeat(14));
        assert_eq!(
            lint_kind(&ragged, k),
            [Rule::D18(Breach::Long { lines: 15 })]
        );
    }

    #[test]
    fn r_cli_13_echoed_input_is_exempt_and_the_cap_is_per_kind() {
        let screen = "$ gruntas pairing\n✗ No command called pairing\n\n→ To add a machine:\n    gruntas machines add\n";
        assert_eq!(lint_kind(screen, Kind::Error), []);
        assert_eq!(
            lint_kind("✗ No command called pairing", Kind::Error)[0].rule(),
            "word",
            "not typed, so not exempt"
        );
        let long = "a\n".repeat(13);
        assert_eq!(
            lint_kind(&long, Kind::Error),
            [Rule::D18(Breach::Long { lines: 13 })]
        );
        assert_eq!(lint_kind(&long, Kind::OneThing).len(), 1);
        assert_eq!(lint_kind(&long, Kind::List), []);
        assert_eq!(lint_kind(&long, Kind::Help), []);
        assert_eq!(
            lint_kind(
                &format!("$ gruntas status\n{}", "a\n".repeat(12)),
                Kind::OneThing
            ),
            [],
            "the typed line is not counted"
        );
        assert_eq!(
            (
                Kind::of_file("error-no-account"),
                Kind::of_file("list-machines"),
                Kind::of_file("help"),
                Kind::of_file("server-status")
            ),
            (Kind::Error, Kind::List, Kind::Help, Kind::OneThing)
        );
    }
}
