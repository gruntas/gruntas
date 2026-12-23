//! The language every human screen is written in (CLI language D1): line 1
//! is the answer, a glyph in column 0 and text in column 2, a command alone
//! in column 4, at most 72 columns. Six glyphs, each with one meaning, and
//! colour on the glyph only, so a screen reads the same with `NO_COLOR`.
//!
//! Each primitive is a [`Block`] with a human form ([`Block::human`]) and a
//! JSON form ([`Block::json`]); a screen is blocks, rendered by [`render`].

use super::{BOLD, DIM, GREEN, RED, YELLOW, paint};
use serde_json::{Value, json};

/// Blue, for `?`: a question waiting for the person.
pub(crate) const BLUE: &str = "34";

/// The most rows a list shows before `+ N more` (D1).
pub const ROWS: usize = 12;
/// The most columns a table has; the rest goes behind `--detail` (D1).
pub const COLUMNS: usize = 5;

/// The six glyphs, each with one meaning (D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// `✓` true right now, never followed by "but".
    Ok,
    /// `✗` failed, the person must act.
    Fail,
    /// `!` works, look at it.
    Warn,
    /// `?` a question waiting for the person.
    Ask,
}

impl Glyph {
    pub fn char(self) -> &'static str {
        match self {
            Glyph::Ok => "✓",
            Glyph::Fail => "✗",
            Glyph::Warn => "!",
            Glyph::Ask => "?",
        }
    }

    /// The glyph's name in JSON.
    pub fn name(self) -> &'static str {
        match self {
            Glyph::Ok => "ok",
            Glyph::Fail => "fail",
            Glyph::Warn => "warn",
            Glyph::Ask => "waiting",
        }
    }

    pub fn paint(self, colour: bool) -> String {
        let code = match self {
            Glyph::Ok => GREEN,
            Glyph::Fail => RED,
            Glyph::Warn => YELLOW,
            Glyph::Ask => BLUE,
        };
        paint(colour, code, self.char())
    }
}

/// `·`, dim: separates facts on one line.
pub fn dot(colour: bool) -> String {
    paint(colour, DIM, "·")
}

/// Facts joined by ` · `.
pub fn facts<S: AsRef<str>>(colour: bool, parts: &[S]) -> String {
    parts
        .iter()
        .map(AsRef::as_ref)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(&format!(" {} ", dot(colour)))
}

/// How a column's cells line up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

/// One row of a table: an optional glyph in column 0, then its cells.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub glyph: Option<Glyph>,
    pub cells: Vec<String>,
}

impl Row {
    pub fn new<S: Into<String>>(glyph: Option<Glyph>, cells: impl IntoIterator<Item = S>) -> Row {
        Row {
            glyph,
            cells: cells.into_iter().map(Into::into).collect(),
        }
    }
}

/// Many things with the same fields: at most five columns, at most
/// [`ROWS`] rows and then `+ N more`.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    /// Column names, shown upper case over the rows; empty shows no header.
    pub columns: Vec<(String, Align)>,
    pub rows: Vec<Row>,
    /// Rows shown before `+ N more`.
    pub cap: usize,
    /// Said after `+ N more`, a command to see them: `gruntas status`.
    pub more: Option<String>,
}

impl Table {
    pub fn new(columns: &[(&str, Align)], rows: Vec<Row>) -> Table {
        assert!(
            columns.len() <= COLUMNS,
            "a table has at most {COLUMNS} columns"
        );
        Table {
            columns: columns.iter().map(|(n, a)| (n.to_string(), *a)).collect(),
            rows,
            cap: ROWS,
            more: None,
        }
    }

    /// No header row: rows alone, as status's groups show them.
    pub fn bare(aligns: &[Align], rows: Vec<Row>) -> Table {
        assert!(
            aligns.len() <= COLUMNS,
            "a table has at most {COLUMNS} columns"
        );
        Table {
            columns: aligns.iter().map(|a| (String::new(), *a)).collect(),
            rows,
            cap: ROWS,
            more: None,
        }
    }

    pub fn cap(mut self, cap: usize) -> Table {
        self.cap = cap;
        self
    }

    pub fn more(mut self, cmd: impl Into<String>) -> Table {
        self.more = Some(cmd.into());
        self
    }

    fn headed(&self) -> bool {
        self.columns.iter().any(|(n, _)| !n.is_empty())
    }

    fn human(&self, colour: bool) -> Vec<String> {
        let shown = &self.rows[..self.rows.len().min(self.cap)];
        let n = self.columns.len();
        let mut widths = vec![0; n];
        let header: Vec<String> = self.columns.iter().map(|(c, _)| c.to_uppercase()).collect();
        for cells in shown
            .iter()
            .map(|r| &r.cells)
            .chain(self.headed().then_some(&header))
        {
            for (i, c) in cells.iter().enumerate().take(n) {
                widths[i] = widths[i].max(c.chars().count());
            }
        }
        let line = |cells: &[String]| -> String {
            let mut out = Vec::new();
            for (i, w) in widths.iter().enumerate() {
                let c = cells.get(i).map(String::as_str).unwrap_or_default();
                let pad = " ".repeat(w - c.chars().count());
                out.push(match self.columns[i].1 {
                    Align::Left => format!("{c}{pad}"),
                    Align::Right => format!("{pad}{c}"),
                });
            }
            out.join("  ").trim_end().to_string()
        };
        let mut lines = Vec::new();
        if self.headed() {
            lines.push(format!("  {}", paint(colour, DIM, &line(&header))));
        }
        for r in shown {
            let mark = r
                .glyph
                .map(|g| g.paint(colour))
                .unwrap_or_else(|| " ".into());
            lines.push(format!("{mark} {}", line(&r.cells)));
        }
        if self.rows.len() > shown.len() {
            lines.push(more_line(
                colour,
                self.rows.len() - shown.len(),
                self.more.as_deref(),
            ));
        }
        lines
    }

    fn json(&self) -> Value {
        let rows: Vec<Value> = self
            .rows
            .iter()
            .map(|r| json!({ "glyph": r.glyph.map(Glyph::name), "cells": r.cells }))
            .collect();
        let columns: Vec<&str> = self.columns.iter().map(|(c, _)| c.as_str()).collect();
        json!({ "kind": "table", "columns": columns, "rows": rows })
    }
}

/// `+ N more`, and the command that shows them.
pub fn more_line(colour: bool, n: usize, cmd: Option<&str>) -> String {
    match cmd {
        Some(cmd) => format!("  + {n} more: {}", paint(colour, BOLD, cmd)),
        None => format!("  + {n} more"),
    }
}

/// One primitive of a screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// Line 1, the answer: `3 machines · all online`.
    Header(String),
    Table(Table),
    /// One thing's fields, key and value, keys lined up.
    Kv(Vec<(String, String)>),
    /// `✓` something true now.
    Ok(String),
    /// `!` works, look at it.
    Warn(String),
    /// `✗` failed, the person must act.
    Fail(String),
    /// `?` a question waiting for the person.
    Waiting(String),
    /// `→ label:` then the command alone on its own line, in column 4.
    Hint {
        label: String,
        command: String,
    },
    /// One line: what it waits for, and the time left.
    Wait {
        what: String,
        left_secs: u64,
    },
    /// An error, in four parts (D2).
    Error(Box<super::problem::Problem>),
    /// Dim detail, in column 2.
    Note(String),
    /// A blank line between groups.
    Gap,
}

impl Block {
    pub fn hint(label: impl Into<String>, command: impl Into<String>) -> Block {
        Block::Hint {
            label: label.into(),
            command: command.into(),
        }
    }

    pub fn kv<K: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (K, V)>) -> Block {
        Block::Kv(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }

    /// The lines a person reads.
    pub fn human(&self, colour: bool) -> Vec<String> {
        let mark = |g: Glyph, s: &str| vec![format!("{} {s}", g.paint(colour))];
        match self {
            Block::Header(s) => vec![s.clone()],
            Block::Table(t) => t.human(colour),
            Block::Kv(pairs) => {
                let w = pairs
                    .iter()
                    .map(|(k, _)| k.chars().count())
                    .max()
                    .unwrap_or(0);
                pairs
                    .iter()
                    .map(|(k, v)| format!("  {k}{}   {v}", " ".repeat(w - k.chars().count())))
                    .collect()
            }
            Block::Ok(s) => mark(Glyph::Ok, s),
            Block::Warn(s) => mark(Glyph::Warn, s),
            Block::Fail(s) => mark(Glyph::Fail, s),
            Block::Waiting(s) => mark(Glyph::Ask, s),
            Block::Hint { label, command } => hint_lines(colour, label, command),
            Block::Wait { what, left_secs } => {
                vec![format!("{what} {} {} left", dot(colour), clock(*left_secs))]
            }
            Block::Error(p) => p.human(colour),
            Block::Note(s) => vec![paint(colour, DIM, &format!("  {s}"))],
            Block::Gap => vec![String::new()],
        }
    }

    /// The same, as data.
    pub fn json(&self) -> Value {
        match self {
            Block::Header(s) => json!({ "kind": "header", "text": s }),
            Block::Table(t) => t.json(),
            Block::Kv(pairs) => {
                let map: serde_json::Map<String, Value> = pairs
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect();
                json!({ "kind": "kv", "fields": map })
            }
            Block::Ok(s) => json!({ "kind": "ok", "text": s }),
            Block::Warn(s) => json!({ "kind": "warn", "text": s }),
            Block::Fail(s) => json!({ "kind": "fail", "text": s }),
            Block::Waiting(s) => json!({ "kind": "waiting", "text": s }),
            Block::Hint { label, command } => {
                json!({ "kind": "hint", "label": label, "command": command })
            }
            Block::Wait { what, left_secs } => {
                json!({ "kind": "wait", "what": what, "left_secs": left_secs })
            }
            Block::Error(p) => json!({ "kind": "error", "error": p.body() }),
            Block::Note(s) => json!({ "kind": "note", "text": s }),
            Block::Gap => json!({ "kind": "gap" }),
        }
    }
}

/// `→ label:` and, under it in column 4, the command alone (bold).
pub fn hint_lines(colour: bool, label: &str, command: &str) -> Vec<String> {
    let label = label.trim_end_matches(':');
    vec![
        format!("{} {label}:", paint(colour, BOLD, "→")),
        format!("    {}", paint(colour, BOLD, command)),
    ]
}

/// A time left, the way a wait line says it: `9:41`, or `1h 05m`.
pub fn clock(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

/// `text` in lines of at most `width` columns: the first after `first`,
/// the rest after `hang`, broken at spaces.
pub fn wrap(text: &str, width: usize, first: &str, hang: &str) -> Vec<String> {
    let mut lines = vec![first.to_string()];
    let mut fresh = true;
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let last = lines.last_mut().expect("one line at least");
        if !fresh && visible(last) + 1 + visible(word) > width {
            lines.push(format!("{hang}{word}"));
        } else {
            if !fresh {
                last.push(' ');
            }
            last.push_str(word);
        }
        fresh = false;
    }
    lines
}

/// How many columns `s` takes on screen: its characters, less colour codes.
pub fn visible(s: &str) -> usize {
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (true, _) => {}
            (false, _) => n += 1,
        }
    }
    n
}

/// A screen, for a person.
pub fn render(blocks: &[Block], colour: bool) -> String {
    blocks
        .iter()
        .flat_map(|b| b.human(colour))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A screen, as data.
pub fn render_json(blocks: &[Block]) -> Value {
    Value::Array(blocks.iter().map(Block::json).collect())
}

/// What a joined thing is, in the words a person uses (D1): a computer is a
/// machine; a browser or a phone is a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Machine,
    Client,
}

impl Kind {
    /// The word for one, or for `n`.
    pub fn noun(self, n: usize) -> &'static str {
        match (self, n) {
            (Kind::Machine, 1) => "machine",
            (Kind::Machine, _) => "machines",
            (Kind::Client, 1) => "client",
            (Kind::Client, _) => "clients",
        }
    }
}

/// A joined thing's kind, from the platform it announced: a browser or a
/// phone is a client, everything else a machine.
pub fn kind_of(platform: &str) -> Kind {
    let p = platform.to_ascii_lowercase();
    const CLIENT: [&str; 8] = [
        "browser", "web", "ios", "iphone", "ipad", "android", "phone", "telegram",
    ];
    if CLIENT.iter().any(|c| p.contains(c)) {
        Kind::Client
    } else {
        Kind::Machine
    }
}

/// `n machines`, `1 client`.
pub fn count(n: usize, kind: Kind) -> String {
    format!("{n} {}", kind.noun(n))
}

/// `4 machines · 3 clients`, leaving out clients when there are none.
pub fn counts(colour: bool, machines: usize, clients: usize) -> String {
    if clients == 0 {
        return count(machines, Kind::Machine);
    }
    facts(
        colour,
        &[count(machines, Kind::Machine), count(clients, Kind::Client)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::problem::Problem;

    /// Every primitive, with and without colour: the words are the same,
    /// and colour sits on the glyph only.
    fn both(b: &Block) -> (String, String) {
        let plain = b.human(false).join("\n");
        let painted = b.human(true).join("\n");
        assert_eq!(strip(&painted), plain, "colour changes only the paint");
        (plain, painted)
    }

    fn strip(s: &str) -> String {
        let re = regex_lite::Regex::new("\x1b\\[[0-9;]*m").unwrap();
        re.replace_all(s, "").into_owned()
    }

    #[test]
    fn r_cli_1_header_is_the_answer_plain() {
        let (plain, painted) = both(&Block::Header("3 machines · all online".into()));
        assert_eq!(plain, "3 machines · all online");
        assert_eq!(painted, plain);
        assert_eq!(
            Block::Header("x".into()).json(),
            json!({ "kind": "header", "text": "x" })
        );
    }

    #[test]
    fn r_cli_1_marks_put_colour_on_the_glyph_only() {
        for (b, glyph, code, kind) in [
            (Block::Ok("Server running".into()), "✓", GREEN, "ok"),
            (
                Block::Fail("Cancelled, nothing changed".into()),
                "✗",
                RED,
                "fail",
            ),
            (
                Block::Warn("mbp-m3 has no free memory".into()),
                "!",
                YELLOW,
                "warn",
            ),
            (Block::Waiting("6 need you".into()), "?", BLUE, "waiting"),
        ] {
            let (plain, painted) = both(&b);
            let text = plain[glyph.len() + 1..].to_string();
            assert_eq!(plain, format!("{glyph} {text}"));
            assert_eq!(painted, format!("\x1b[{code}m{glyph}\x1b[0m {text}"));
            assert_eq!(b.json(), json!({ "kind": kind, "text": text }));
        }
    }

    #[test]
    fn r_cli_1_hint_is_an_arrow_and_a_command_alone_in_column_4() {
        let b = Block::hint("Fix it", "gruntas doctor --fix");
        let (plain, painted) = both(&b);
        assert_eq!(plain, "→ Fix it:\n    gruntas doctor --fix");
        assert_eq!(
            painted,
            "\x1b[1m→\x1b[0m Fix it:\n    \x1b[1mgruntas doctor --fix\x1b[0m"
        );
        // A label already ending in a colon gets one.
        assert_eq!(Block::hint("Fix it:", "x").human(false)[0], "→ Fix it:");
        assert_eq!(
            b.json(),
            json!({ "kind": "hint", "label": "Fix it", "command": "gruntas doctor --fix" })
        );
    }

    #[test]
    fn r_cli_1_wait_is_one_line_with_the_time_left() {
        let b = Block::Wait {
            what: "Waiting for approval".into(),
            left_secs: 581,
        };
        let (plain, painted) = both(&b);
        assert_eq!(plain, "Waiting for approval · 9:41 left");
        assert!(painted.contains("\x1b[2m·\x1b[0m"));
        assert_eq!(clock(3900), "1h 05m");
        assert_eq!(
            b.json(),
            json!({ "kind": "wait", "what": "Waiting for approval", "left_secs": 581 })
        );
    }

    #[test]
    fn r_cli_1_kv_lines_up_its_keys() {
        let b = Block::kv([("Machine", "primevise-arch"), ("Up", "4h 27m")]);
        let (plain, painted) = both(&b);
        assert_eq!(plain, "  Machine   primevise-arch\n  Up        4h 27m");
        assert_eq!(painted, plain);
        assert_eq!(
            b.json(),
            json!({ "kind": "kv", "fields": { "Machine": "primevise-arch", "Up": "4h 27m" } })
        );
    }

    #[test]
    fn r_cli_1_table_heads_aligns_and_caps() {
        let rows = vec![
            Row::new(Some(Glyph::Ok), ["arch *", "0/32", "14 GB"]),
            Row::new(Some(Glyph::Warn), ["mbp-m3", "5/22", "0 B"]),
            Row::new(None, ["mbp-x86", "1/16", "17 GB"]),
        ];
        let t = Table::new(
            &[
                ("name", Align::Left),
                ("agents", Align::Right),
                ("free", Align::Right),
            ],
            rows,
        );
        let (plain, painted) = both(&Block::Table(t.clone()));
        assert_eq!(
            plain,
            "  NAME     AGENTS   FREE\n✓ arch *     0/32  14 GB\n! mbp-m3     5/22    0 B\n  mbp-x86    1/16  17 GB"
        );
        assert!(painted.starts_with("  \x1b[2mNAME"));
        let capped = t.clone().cap(2).more("gruntas machines --detail");
        let (plain, _) = both(&Block::Table(capped.clone()));
        assert_eq!(
            plain.lines().last(),
            Some("  + 1 more: gruntas machines --detail")
        );
        assert_eq!(plain.lines().count(), 4);
        let j = Block::Table(capped).json();
        assert_eq!(j["columns"], json!(["name", "agents", "free"]));
        assert_eq!(j["rows"].as_array().unwrap().len(), 3, "JSON has every row");
        assert_eq!(
            j["rows"][0],
            json!({ "glyph": "ok", "cells": ["arch *", "0/32", "14 GB"] })
        );
    }

    #[test]
    #[should_panic(expected = "at most 5 columns")]
    fn r_cli_1_a_table_has_at_most_five_columns() {
        let c = ("c", Align::Left);
        Table::new(&[c, c, c, c, c, c], vec![]);
    }

    #[test]
    fn r_cli_1_a_bare_table_has_no_header() {
        let t = Table::bare(
            &[Align::Left, Align::Left],
            vec![
                Row::new(Some(Glyph::Ask), ["8m", "gruntas"]),
                Row::new(Some(Glyph::Ask), ["12m", "trip1"]),
            ],
        );
        assert_eq!(
            Block::Table(t).human(false).join("\n"),
            "? 8m   gruntas\n? 12m  trip1"
        );
    }

    #[test]
    fn r_cli_2_error_block_renders_the_problem() {
        let p = Problem::new("not_announced", "Not visible to your other machines")
            .why("The server is running but hasn't announced")
            .fix("Fix it", "gruntas doctor --fix");
        let b = Block::Error(Box::new(p.clone()));
        let (plain, _) = both(&b);
        assert_eq!(plain, p.human(false).join("\n"));
        assert_eq!(b.json()["error"]["fix_command"], "gruntas doctor --fix");
    }

    #[test]
    fn r_cli_1_note_and_gap() {
        assert_eq!(
            both(&Block::Note("* this machine".into())).0,
            "  * this machine"
        );
        assert_eq!(Block::Note("x".into()).human(true)[0], "\x1b[2m  x\x1b[0m");
        assert_eq!(both(&Block::Gap).0, "");
        assert_eq!(
            render(
                &[Block::Header("a".into()), Block::Gap, Block::Ok("b".into())],
                false
            ),
            "a\n\n✓ b"
        );
        assert_eq!(render_json(&[Block::Gap]), json!([{ "kind": "gap" }]));
    }

    #[test]
    fn r_cli_1_a_computer_is_a_machine_a_browser_or_phone_a_client() {
        for p in ["linux", "macOS", "windows", "Darwin"] {
            assert_eq!(kind_of(p), Kind::Machine, "{p}");
        }
        for p in [
            "browser",
            "Brave on macOS (web)",
            "iOS",
            "Telegram on iPhone",
            "android",
        ] {
            assert_eq!(kind_of(p), Kind::Client, "{p}");
        }
        assert_eq!(counts(false, 4, 3), "4 machines · 3 clients");
        assert_eq!(counts(false, 1, 1), "1 machine · 1 client");
        assert_eq!(counts(false, 3, 0), "3 machines");
        assert_eq!(counts(true, 4, 3), "4 machines \x1b[2m·\x1b[0m 3 clients");
    }

    /// R-CLI-1, L16: the language's legend, the mockup's first screen, with
    /// and without colour.
    #[test]
    fn r_cli_1_the_legend_as_goldens() {
        let legend = |colour: bool| -> String {
            let mut lines = vec![
                format!("{} True right now", Glyph::Ok.paint(colour)),
                format!("{} Failed, you must act", Glyph::Fail.paint(colour)),
                format!("{} Works, look at it", Glyph::Warn.paint(colour)),
                format!("{} A question waiting for you", Glyph::Ask.paint(colour)),
                format!("{} Separates facts on one line", dot(colour)),
            ];
            lines.extend(hint_lines(
                colour,
                "The one next action, its command alone below it",
                "gruntas doctor --fix",
            ));
            lines.join("\n") + "\n"
        };
        for (name, colour) in [("legend", false), ("legend.colour", true)] {
            let file = std::path::PathBuf::from(format!(
                "{}/tests/fixtures/screens/{name}.txt",
                env!("CARGO_MANIFEST_DIR")
            ));
            if std::env::var_os("GRUNTAS_BLESS").is_some() {
                std::fs::write(&file, legend(colour)).unwrap();
            }
            assert_eq!(
                legend(colour),
                std::fs::read_to_string(&file).unwrap_or_default(),
                "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
            );
        }
    }
}
