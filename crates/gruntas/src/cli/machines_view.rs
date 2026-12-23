//! `gruntas machines` and `gruntas machines show` in the language (CLI
//! language D10): pure functions from what was gathered to lines, so the
//! screens are goldens. The JSON is `synced::machines`'s, unchanged.

use crate::output::ui::{self, Align, Block, Glyph, Row as TableRow, Table};

/// One machine, as the table and its `!` lines say it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Machine {
    /// As it is shown: the person's name for it, else its own.
    pub name: String,
    pub this_machine: bool,
    pub online: bool,
    /// Joined, and its server not seen (onboarding D15).
    pub silent: bool,
    /// Agent slots in use and in all, from its announcement.
    pub slots: Option<(u64, u64)>,
    /// Load per core.
    pub load: Option<f64>,
    /// Free memory, in bytes.
    pub free: Option<u64>,
    /// Accounts ready, and not.
    pub ready: usize,
    pub not_ready: usize,
    /// What to look at, each said after the name: "is asleep".
    pub looks: Vec<String>,
    /// The key and value lines `machines show` gives it.
    pub detail: Vec<(String, String)>,
    /// The other names it answers to: its handle, aliases, own name.
    pub answers_to: Vec<String>,
}

/// The prefix every name shares, up to a `-`: `primevise-` of
/// `primevise-arch` and `primevise-mbp-m3`. None for one name.
fn shared_prefix(names: &[&str]) -> usize {
    let [first, rest @ ..] = names else { return 0 };
    if rest.is_empty() {
        return 0;
    }
    // Matching characters, so a cut never falls inside one.
    let mut n = first.len();
    for name in rest {
        n = n.min(
            first
                .char_indices()
                .zip(name.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, c), _)| i + c.len_utf8()),
        );
    }
    // Back to the last `-` within it, and never the whole of a name.
    let cut = first[..n].rfind('-').map_or(0, |i| i + 1);
    if names.iter().any(|name| name.len() <= cut) {
        0
    } else {
        cut
    }
}

/// `gruntas machines` (D10): line 1 the count and how many are online, the
/// table (name, sessions, load, free memory, accounts) with `✓` or `!` and
/// `*` for this machine, the `!` lines, and the one `→` to a machine's
/// details.
pub(crate) fn table_lines(machines: &[Machine], clients: usize, colour: bool) -> Vec<String> {
    let online = machines.iter().filter(|m| m.online && !m.silent).count();
    let state = match (online, machines.len()) {
        (_, 0) => String::new(),
        (o, n) if o == n => "all online".to_string(),
        (0, _) => "none online".to_string(),
        (o, _) => format!("{o} online"),
    };
    let mut lines = vec![ui::facts(
        colour,
        &[ui::counts(colour, machines.len(), clients), state],
    )];
    if machines.is_empty() {
        lines.push(String::new());
        lines.extend(ui::hint_lines(colour, "Add one", "gruntas machines add"));
        return lines;
    }
    let cut = shared_prefix(&machines.iter().map(|m| m.name.as_str()).collect::<Vec<_>>());
    let rows: Vec<TableRow> = machines
        .iter()
        .map(|m| {
            let glyph = if m.looks.is_empty() && m.online && !m.silent {
                Glyph::Ok
            } else {
                Glyph::Warn
            };
            let name = format!(
                "{}{}",
                &m.name[cut..],
                if m.this_machine { " *" } else { "" }
            );
            let slots = m
                .slots
                .map_or_else(|| "-".to_string(), |(used, all)| format!("{used}/{all}"));
            let load = m
                .load
                .map_or_else(|| "-".to_string(), |l| format!("{l:.2}"));
            let free = m.free.map_or_else(
                || "-".to_string(),
                |b| crate::output::human_bytes(i64::try_from(b).unwrap_or(i64::MAX)),
            );
            let accounts = match (m.ready, m.not_ready) {
                (0, 0) => "-".to_string(),
                (r, 0) => format!("{r} ready"),
                (r, n) => format!("{r} ready, {n} not"),
            };
            TableRow::new(Some(glyph), [name, slots, load, free, accounts])
        })
        .collect();
    let n = rows.len();
    let table = Table::new(
        &[
            ("name", Align::Left),
            ("sessions", Align::Right),
            ("load", Align::Right),
            ("free", Align::Right),
            ("accounts", Align::Left),
        ],
        rows,
    )
    .cap(n);
    lines.push(String::new());
    lines.extend(Block::Table(table).human(colour));
    if machines.iter().any(|m| m.this_machine) {
        lines.push(String::new());
        lines.push(crate::output::paint(
            colour,
            crate::output::DIM,
            "  * this machine",
        ));
    }
    let looks: Vec<String> = machines
        .iter()
        .flat_map(|m| {
            m.looks.iter().flat_map(move |l| {
                ui::wrap(
                    &format!("{} {l}", &m.name[cut..]),
                    72,
                    &format!("{} ", Glyph::Warn.paint(colour)),
                    "  ",
                )
            })
        })
        .collect();
    if !looks.is_empty() {
        lines.push(String::new());
        lines.extend(looks);
    }
    // The one next action: the first machine to look at, else the first.
    let pick = machines
        .iter()
        .find(|m| !m.looks.is_empty() || m.silent || !m.online)
        .unwrap_or(&machines[0]);
    lines.push(String::new());
    // The label, where it finds that machine; else its whole name.
    let label = if find(machines, &pick.name[cut..]).is_ok_and(|i| std::ptr::eq(&machines[i], pick))
    {
        &pick.name[cut..]
    } else {
        pick.name.as_str()
    };
    lines.extend(ui::hint_lines(
        colour,
        "Details for one machine",
        &format!("gruntas machines show {}", shell_word(label)),
    ));
    lines
}

/// The machine `wanted` names among `machines`: the label the table printed
/// (its name less the shared prefix), else its whole name, any case. None
/// when nothing is, or more than one is.
pub(crate) fn find(machines: &[Machine], wanted: &str) -> Result<usize, usize> {
    let cut = shared_prefix(&machines.iter().map(|m| m.name.as_str()).collect::<Vec<_>>());
    let wanted = wanted.trim();
    // In order: a whole name, then the label the table printed, then any
    // other name it answers to; the first that names one machine.
    let tiers: [&dyn Fn(&Machine) -> bool; 3] = [
        &|m| m.name.eq_ignore_ascii_case(wanted),
        &|m| m.name[cut..].eq_ignore_ascii_case(wanted),
        &|m| m.answers_to.iter().any(|a| a.eq_ignore_ascii_case(wanted)),
    ];
    let mut most = 0;
    for tier in tiers {
        let hits: Vec<usize> = machines
            .iter()
            .enumerate()
            .filter(|(_, m)| tier(m))
            .map(|(i, _)| i)
            .collect();
        match hits[..] {
            [one] => return Ok(one),
            _ => most = most.max(hits.len()),
        }
    }
    Err(most)
}

/// `gruntas machines show <name>` (D10): its name and state, then key and
/// value, no internals.
pub(crate) fn show_lines(m: &Machine, colour: bool) -> Vec<String> {
    let state = if m.silent {
        "not running".to_string()
    } else if m.online {
        "online".to_string()
    } else {
        "offline".to_string()
    };
    let glyph = if m.looks.is_empty() && m.online && !m.silent {
        Glyph::Ok
    } else {
        Glyph::Warn
    };
    let mut head = vec![format!(
        "{} {}",
        glyph.paint(colour),
        ui::facts(
            colour,
            &[
                m.name.clone(),
                state,
                if m.this_machine {
                    "this machine".to_string()
                } else {
                    String::new()
                }
            ]
        )
    )];
    head.push(String::new());
    // Values wrapped under themselves, within the line.
    let w = m
        .detail
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    for (k, v) in &m.detail {
        let first = format!("  {k}{}   ", " ".repeat(w - k.chars().count()));
        let hang = " ".repeat(first.chars().count());
        head.extend(ui::wrap(v, 72, &first, &hang));
    }
    if !m.looks.is_empty() {
        head.push(String::new());
        head.extend(
            m.looks
                .iter()
                .flat_map(|l| ui::wrap(l, 72, &format!("{} ", Glyph::Warn.paint(colour)), "  ")),
        );
    }
    head
}

/// `s` as one shell word: as it is when it is plain, else single-quoted.
pub(crate) fn shell_word(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@+=-".contains(c))
        && !s.starts_with('-')
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(
        name: &str,
        slots: (u64, u64),
        load: f64,
        free_gb: u64,
        ready: usize,
        not: usize,
    ) -> Machine {
        Machine {
            name: name.into(),
            online: true,
            slots: Some(slots),
            load: Some(load),
            free: Some(free_gb << 30),
            ready,
            not_ready: not,
            ..Machine::default()
        }
    }

    fn fleet() -> Vec<Machine> {
        vec![
            Machine {
                this_machine: true,
                ..m("primevise-arch", (0, 32), 0.12, 14, 4, 2)
            },
            Machine {
                looks: vec!["has no free memory".into(), "runs gruntas 2026.12.5".into()],
                free: Some(0),
                ..m("primevise-mbp-m3", (5, 22), 0.44, 0, 5, 0)
            },
            m("primevise-mbp-x86", (1, 16), 0.41, 17, 1, 0),
            Machine {
                silent: true,
                online: false,
                slots: None,
                load: None,
                free: None,
                looks: vec!["is not running: on it, run gruntas".into()],
                ..m("primevise-studio", (0, 0), 0.0, 0, 0, 0)
            },
        ]
    }

    #[test]
    fn r_cli_10_the_table_drops_the_shared_prefix_and_marks_rows() {
        let lines = table_lines(&fleet(), 3, false);
        let text = lines.join("\n");
        assert_eq!(lines[0], "4 machines · 3 clients · 3 online", "{text}");
        assert!(
            text.contains("  NAME") && text.contains("SESSIONS") && text.contains("ACCOUNTS"),
            "{text}"
        );
        assert!(
            text.contains("✓ arch *")
                && text.contains("! mbp-m3")
                && text.contains("✓ mbp-x86")
                && text.contains("! studio"),
            "{text}"
        );
        assert!(
            text.contains("! mbp-m3 has no free memory")
                && text.contains("! studio is not running"),
            "{text}"
        );
        assert!(
            text.ends_with("→ Details for one machine:\n    gruntas machines show mbp-m3"),
            "{text}"
        );
        assert_eq!(text.matches('→').count(), 1);
        for l in &lines {
            assert!(l.chars().count() <= 72, "{l:?}");
        }
    }

    #[test]
    fn r_cli_10_one_machine_keeps_its_name_and_show_is_key_and_value() {
        let one = vec![Machine {
            this_machine: true,
            ..m("primevise-arch", (0, 32), 0.12, 14, 4, 0)
        }];
        let text = table_lines(&one, 0, false).join("\n");
        assert!(
            text.starts_with("1 machine · all online") && text.contains("✓ primevise-arch *"),
            "{text}"
        );
        let mut d = fleet().remove(1);
        d.detail = vec![
            ("Version".into(), "2026.12.5".into()),
            ("Load".into(), "0.44 a core".into()),
        ];
        let show = show_lines(&d, false).join("\n");
        assert_eq!(
            show,
            "! primevise-mbp-m3 · online\n\n  Version   2026.12.5\n  Load      0.44 a core\n\n! has no free memory\n! runs gruntas 2026.12.5"
        );
    }

    #[test]
    fn r_cli_10_a_prefix_is_cut_on_characters_and_show_finds_one_machine() {
        let names = |n: &[&str]| -> Vec<Machine> {
            n.iter()
                .map(|n| Machine {
                    name: (*n).into(),
                    ..Machine::default()
                })
                .collect()
        };
        // Differing inside a character: no panic, and no cut there.
        let accented = names(&["box-é1", "box-è2"]);
        assert!(
            table_lines(&accented, 0, false)
                .iter()
                .any(|l| l.contains("é1"))
        );
        let lab = names(&["primevise-lab-mbp", "primevise-mbp"]);
        assert_eq!(find(&lab, "mbp"), Ok(1), "the label the table printed");
        assert_eq!(find(&lab, "lab-mbp"), Ok(0));
        assert_eq!(find(&lab, "PRIMEVISE-MBP"), Ok(1));
        assert_eq!(find(&lab, "studio"), Err(0));
        let twins = names(&["a-mbp", "A-MBP"]);
        assert_eq!(find(&twins, "a-mbp"), Err(2), "ambiguous");
    }

    #[test]
    fn shell_words() {
        assert_eq!(shell_word("mbp-m3"), "mbp-m3");
        assert_eq!(shell_word("Telegram on iPhone"), "'Telegram on iPhone'");
        assert_eq!(shell_word("it's"), "'it'\\''s'");
        assert_eq!(shell_word("-rf"), "'-rf'");
    }

    /// R-CLI-10: the table (three machines, one silent) and one machine's
    /// details, as goldens the lint holds (tests/cli_screens.rs).
    #[test]
    fn r_cli_10_the_screens_as_goldens() {
        let golden = |name: &str, lines: &[String]| {
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/screens")
                .join(format!("{name}.txt"));
            let text = lines.join("\n") + "\n";
            if std::env::var_os("GRUNTAS_BLESS").is_some() {
                std::fs::write(&file, &text).unwrap();
            }
            assert_eq!(
                text,
                std::fs::read_to_string(&file).unwrap_or_default(),
                "{name} changed (GRUNTAS_BLESS=1 rewrites it)"
            );
        };
        let mut three = fleet();
        three.remove(2);
        golden(
            "list-machines",
            &[
                vec!["$ gruntas machines".to_string()],
                table_lines(&three, 3, false),
            ]
            .concat(),
        );
        golden(
            "list-machines.colour",
            &[
                vec!["$ gruntas machines".to_string()],
                table_lines(&three, 3, true),
            ]
            .concat(),
        );
        let mut one = three.remove(1);
        one.detail = vec![
            ("Name".into(), "mbp-m3".into()),
            ("System".into(), "macOS".into()),
            ("Seen".into(), "now".into()),
            ("Version".into(), "2026.12.5".into()),
            ("Load".into(), "0.44 a core, 9 cores".into()),
            ("Free".into(), "0 B".into()),
            ("Sessions".into(), "5 of 22 slots".into()),
            (
                "Ready".into(),
                "claude (claude-opus-5-5), claude:herder".into(),
            ),
            ("Hosts".into(), "28 sessions".into()),
        ];
        golden(
            "list-machines-show",
            &[
                vec!["$ gruntas machines show mbp-m3".to_string()],
                show_lines(&one, false),
            ]
            .concat(),
        );
        golden(
            "list-machines-show.colour",
            &[
                vec!["$ gruntas machines show mbp-m3".to_string()],
                show_lines(&one, true),
            ]
            .concat(),
        );
    }
}
