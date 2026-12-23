//! The board as `gruntas status` and bare `gruntas` print it (CLI language
//! D8, D9, W1 R-BRD-2): pure functions from `board::View` to lines, every
//! string through the one sanitiser (D14).

use crate::output::{BOLD, DIM, paint};
use gruntas_client::board::{Group, Row, View, sanitise, width};

/// The age column's width.
const AGE: usize = 4;

/// A project key as a row shows it: its last path segment,
/// `github.com/acme/storefront` as `storefront`.
pub(crate) fn project_short(key: Option<&str>) -> String {
    let key = key.unwrap_or("-");
    key.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(key)
        .to_string()
}

/// An age as the board says it: "42s", "3m", "2h", "1d"; "-" unknown.
pub(crate) fn age(secs: Option<i64>) -> String {
    secs.map_or_else(
        || "-".into(),
        |s| super::agents::span(jiff::SignedDuration::from_secs(s)),
    )
}

/// `text` sanitised into exactly `cols` columns, padded with spaces.
fn column(text: &str, cols: usize) -> String {
    let s = sanitise(text, cols);
    let pad = cols.saturating_sub(width(&s));
    format!("{s}{}", " ".repeat(pad))
}

fn sentence(g: Group) -> &'static str {
    match g {
        Group::NeedsYou => "Needs you",
        Group::Failed => "Failed",
        Group::Ready => "Ready",
        Group::Running => "Running",
        Group::Quiet => "Quiet",
    }
}

/// How many rows a group shows on `gruntas status` before `+ N more`
/// (CLI language D9).
pub(crate) const STATUS_ROWS: usize = 3;

/// The glyph a group's rows carry: `?` needs the person, `✓` ready, `✗`
/// failed; running and quiet rows none.
fn glyph(g: Group) -> Option<crate::output::ui::Glyph> {
    use crate::output::ui::Glyph;
    match g {
        Group::NeedsYou => Some(Glyph::Ask),
        Group::Ready => Some(Glyph::Ok),
        Group::Failed => Some(Glyph::Fail),
        Group::Running | Group::Quiet => None,
    }
}

/// What a row says after its age and project: the question for one that
/// needs the person, the title and what came of it for the rest; with
/// `detail`, the title always.
fn said_of(r: &Row, detail: bool) -> String {
    let title = format!("\"{}\"", sanitise(&r.title, 40));
    match (r.reason.trim(), r.title.trim()) {
        ("", "") => String::new(),
        ("", _) => title,
        (reason, "") => sanitise(reason, 60),
        (reason, _) if matches!(r.group, Group::NeedsYou | Group::Failed) && !detail => {
            sanitise(reason, 60)
        }
        // What needs the person on the row; what it is about under it.
        (reason, _) if matches!(r.group, Group::NeedsYou | Group::Failed) => sanitise(reason, 60),
        (reason, _) => format!("{title} · {}", sanitise(reason, 40)),
    }
}

/// How a machine is named in a row: its name, and when its presence
/// lapsed, how long ago it was last heard from (W1 D7).
fn machine_of(r: &Row) -> String {
    sanitise(&r.machine_name, 24)
}

/// The machine column's width for `rows`: the longest name shown, up to 24.
pub(crate) fn machine_width<'a>(rows: impl IntoIterator<Item = &'a Row>) -> usize {
    rows.into_iter()
        .map(|r| width(&machine_of(r)))
        .max()
        .unwrap_or(0)
        .min(24)
}

/// One row in the language (D1): glyph, age, project, what it says, and
/// with a `machine` column that wide, its machine last; at most 72
/// columns. A discovered row's label is never cut (W1 D5): it goes on a
/// line of its own under the row when there is no room.
pub(crate) fn status_row(r: &Row, machine: usize, detail: bool, colour: bool) -> Vec<String> {
    let mark = glyph(r.group).map_or_else(|| " ".to_string(), |g| g.paint(colour));
    let head = format!(
        "  {mark} {}  {}  ",
        column(&age(r.age_seconds), AGE),
        column(&project_short(r.project.as_deref()), 10)
    );
    let room = 72usize.saturating_sub(width(&strip(&head)));
    let said = if r.discovered {
        format!("\"{}\"", sanitise(&r.title, 40))
    } else {
        said_of(r, detail)
    };
    // A lapsed machine says so on the row even with no machine column.
    // A lapsed machine's row says when it was last heard from (W1 D7).
    let said = match (r.lapsed, r.last_known_seconds) {
        (true, Some(secs)) => format!("last known {} ago · {said}", age(Some(secs))),
        (true, None) => format!("last known · {said}"),
        _ => said,
    };
    let mut line = if machine > 0 {
        let text = room.saturating_sub(machine + 2);
        format!("{head}{}  {}", column(&said, text), machine_of(r))
    } else {
        format!("{head}{}", sanitise(&said, room))
    };
    line = line.trim_end().to_string();
    let mut lines = vec![line];
    let indent = " ".repeat(width(&strip(&head)));
    if detail
        && !r.discovered
        && matches!(r.group, Group::NeedsYou | Group::Failed)
        && !r.title.trim().is_empty()
        && !r.reason.trim().is_empty()
    {
        lines.push(format!(
            "{indent}\"{}\"",
            sanitise(&r.title, 72usize.saturating_sub(indent.len() + 2))
        ));
    }
    if r.discovered {
        lines.push(format!(
            "{}{}",
            " ".repeat(width(&strip(&head))),
            sanitise(&r.reason, usize::MAX)
        ));
    }
    lines
}

/// A question a started session's daemon holds for the person (the
/// Direction spec, D14), as the top of `gruntas status` shows it: `?`, how
/// long it has waited, the project, the session's title and the question;
/// at most 72 columns.
pub(crate) fn question_row(
    age_secs: i64,
    project: &str,
    title: &str,
    question: &str,
    colour: bool,
) -> String {
    let mark = crate::output::ui::Glyph::Ask.paint(colour);
    let head = format!(
        "  {mark} {}  {}  ",
        column(&age(Some(age_secs)), AGE),
        column(&project_short(Some(project).filter(|p| !p.is_empty())), 10)
    );
    let room = 72usize.saturating_sub(width(&strip(&head)));
    let said = format!(
        "\"{}\" asks: {}",
        sanitise(title, 40),
        sanitise(question, 200)
    );
    format!("{head}{}", sanitise(&said, room))
        .trim_end()
        .to_string()
}

/// A line without its paint, for measuring.
fn strip(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// `N sessions · N machines`: line 1 of `gruntas status` (D9, the
/// Direction spec's D6: started work is a session).
pub(crate) fn status_head(v: &View, machines: usize, colour: bool) -> String {
    let n = v.len();
    let sessions = if n == 1 {
        "1 session".to_string()
    } else {
        format!("{n} sessions")
    };
    crate::output::ui::facts(
        colour,
        &[
            sessions,
            crate::output::ui::count(machines.max(1), crate::output::ui::Kind::Machine),
        ],
    )
}

/// `gruntas status`'s groups (D9): Needs you, Ready and Failed, at most
/// `STATUS_ROWS` rows each and `+ N more`, or every row with `detail`
/// (Running's too, each with its machine); then a dim `Running N · Quiet N`.
pub(crate) fn status_groups(v: &View, detail: bool, colour: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut quiet = Vec::new();
    let machine = if detail {
        machine_width(v.groups.iter().flat_map(|g| &g.rows))
    } else {
        0
    };
    for g in &v.groups {
        if g.count == 0 {
            continue;
        }
        let shown_rows =
            matches!(g.group, Group::NeedsYou | Group::Ready | Group::Failed) || detail;
        if !shown_rows {
            quiet.push(format!("{} {}", sentence(g.group), g.count));
            continue;
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(paint(
            colour,
            BOLD,
            &format!("{} {}", sentence(g.group), g.count),
        ));
        let cap = if detail { usize::MAX } else { STATUS_ROWS };
        lines.extend(
            g.rows
                .iter()
                .take(cap)
                .flat_map(|r| status_row(r, machine, detail, colour)),
        );
        let more = g.count.saturating_sub(g.rows.len().min(cap));
        if more > 0 {
            lines.push(crate::output::ui::more_line(colour, more, None));
        }
    }
    if !quiet.is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(paint(colour, DIM, &quiet.join(" · ")));
    }
    lines
}

/// Bare `gruntas`'s line of counts (D8): `? 6 need you · 14 ready · 7
/// running`, or `✓ Nothing needs you · 7 running · 3 machines`.
pub(crate) fn needs_line(
    v: &View,
    machines: usize,
    complete: bool,
    colour: bool,
) -> Option<String> {
    use crate::output::ui::{Glyph, facts};
    let count = |g: Group| {
        v.groups
            .iter()
            .find(|x| x.group == g)
            .map_or(0, |x| x.count)
    };
    let (needs, ready, failed, running) = (
        count(Group::NeedsYou),
        count(Group::Ready),
        count(Group::Failed),
        count(Group::Running),
    );
    if needs + failed == 0 {
        // Nothing known to need the person is no "nothing needs you" when
        // a machine could not be read: the line under it says why.
        if !complete {
            return None;
        }
        let parts = vec![
            "Nothing needs you".to_string(),
            format!("{running} running"),
            crate::output::ui::count(machines.max(1), crate::output::ui::Kind::Machine),
        ];
        return Some(format!(
            "  {} {}",
            Glyph::Ok.paint(colour),
            facts(colour, &parts)
        ));
    }
    let mut parts = Vec::new();
    if needs > 0 {
        parts.push(format!(
            "{needs} need{} you",
            if needs == 1 { "s" } else { "" }
        ));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if ready > 0 {
        parts.push(format!("{ready} ready"));
    }
    parts.push(format!("{running} running"));
    let glyph = if needs > 0 { Glyph::Ask } else { Glyph::Fail };
    Some(format!(
        "  {} {}",
        glyph.paint(colour),
        facts(colour, &parts)
    ))
}

/// Bare `gruntas`'s top rows (D8): the first `n` that need the person,
/// each with its machine, and `+ N more: gruntas status`.
pub(crate) fn top_rows(v: &View, n: usize, colour: bool) -> Vec<String> {
    let rows: Vec<&Row> = [Group::NeedsYou, Group::Failed]
        .iter()
        .flat_map(|g| v.rows(*g))
        .collect();
    let machine = machine_width(rows.iter().take(n).copied());
    let mut lines: Vec<String> = rows
        .iter()
        .take(n)
        .flat_map(|r| status_row(r, machine, false, colour))
        .collect();
    if rows.len() > n {
        lines.push(crate::output::ui::more_line(
            colour,
            rows.len() - n,
            Some("gruntas status"),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::board::{Scope, Session, sort};
    use gruntas_client::status::{Provenance, TaskState};

    /// The Direction spec, D14: a held question at the top of `gruntas
    /// status`, with its age, its project, the session's title and the
    /// question; within 72 columns.
    #[test]
    fn u09_a_held_question_shows_with_its_age() {
        let line = question_row(
            4 * 60,
            "github.com/acme/shop",
            "Fix the login test",
            "Merge it?",
            false,
        );
        assert_eq!(
            line,
            "  ? 4m    shop        \"Fix the login test\" asks: Merge it?"
        );
        let long = question_row(
            2 * 3600,
            "shop",
            "Fix the login test",
            &"Which of these should go first? ".repeat(5),
            false,
        );
        assert!(width(&long) <= 72 && long.starts_with("  ? 2h"), "{long}");
    }

    fn now() -> jiff::Timestamp {
        "2026-12-14T12:00:00Z".parse().unwrap()
    }

    fn at(secs: i64) -> Option<jiff::Timestamp> {
        Some(now() - jiff::SignedDuration::from_secs(secs))
    }

    fn s(id: &str, project: &str, title: &str, secs: i64) -> Session {
        Session {
            id: id.into(),
            project: Some(format!("github.com/acme/{project}")),
            title: Some(title.into()),
            state: TaskState::Working,
            live: true,
            last_activity: at(secs),
            machine_id: "m-arch".into(),
            machine_name: "arch".into(),
            ..Session::default()
        }
    }

    fn view(sessions: Vec<Session>) -> View {
        sort(
            &sessions,
            Scope {
                project: None,
                this_machine_only: false,
            },
            now(),
        )
    }

    /// The spec's screen, signed in with two machines.
    fn two_machines() -> Vec<Session> {
        let mac = |x: Session| Session {
            machine_id: "m-mac".into(),
            machine_name: "mac".into(),
            ..x
        };
        let mut v = vec![
            Session {
                state: TaskState::InputRequired,
                state_source: Some(Provenance::Agent),
                waiting_on: Some("run the migration?".into()),
                ..s("n1", "storefront", "fix the flaky checkout test", 120)
            },
            mac(Session {
                state: TaskState::InputRequired,
                state_source: Some(Provenance::Harness),
                waiting_on: Some("Bash(cargo test)".into()),
                ..s("n2", "gruntas", "implement the placement list", 300)
            }),
            Session {
                turn_ended: true,
                ..s("r1", "api", "bump rails to 8.1", 14 * 60)
            },
            Session {
                state: TaskState::Failed,
                live: false,
                summary: Some("build broke".into()),
                ..s("f1", "docs", "rewrite the install page", 3600)
            },
            Session {
                summary: Some("writing tests".into()),
                ..s("w1", "storefront", "add stripe webhooks", 60)
            },
        ];
        for i in 0..4 {
            v.push(Session {
                summary: Some("working".into()),
                ..s(
                    &format!("w{}", i + 2),
                    "storefront",
                    "more storefront work",
                    120 + i,
                )
            });
        }
        for i in 0..3 {
            v.push(Session {
                state: TaskState::Canceled,
                live: false,
                ..s(&format!("q{i}"), "api", "old", 2 * 24 * 3600)
            });
        }
        v
    }

    fn fits(lines: &[String]) {
        for l in lines {
            assert!(width(l) <= 72, "over 72 columns: {l:?}");
        }
    }

    /// R-CLI-9: Needs you, Ready and Failed, three rows at most each, glyph
    /// first; Running and Quiet as one dim count line.
    #[test]
    fn r_cli_9_status_shows_three_rows_a_group_and_counts_the_rest() {
        let mut sessions = two_machines();
        for i in 0..4 {
            sessions.push(Session {
                turn_ended: true,
                ..s(
                    &format!("r{}", i + 2),
                    "api",
                    "another ready one",
                    20 * 60 + i,
                )
            });
        }
        let lines = status_groups(&view(sessions), false, false);
        fits(&lines);
        let text = lines.join("\n");
        assert!(
            lines[0] == "Needs you 2"
                && lines[1] == "  ? 2m    storefront  asks: run the migration?",
            "{text}"
        );
        assert!(
            text.contains("Ready 5")
                && text.contains("\n  + 2 more")
                && text.contains("  ✓ 14m   api         \"bump rails to 8.1\" · turn ended"),
            "{text}"
        );
        assert!(
            text.contains("Failed 1") && text.contains("  ✗ 1h    docs        failed: build broke"),
            "{text}"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Running 5 · Quiet 3"),
            "{text}"
        );
        assert!(
            !text.contains("add stripe webhooks"),
            "running rows wait for --detail: {text}"
        );
    }

    #[test]
    fn r_cli_9_detail_shows_every_row_with_its_machine() {
        let lines = status_groups(&view(two_machines()), true, false);
        fits(&lines);
        let text = lines.join("\n");
        assert!(
            text.contains("Running 5")
                && text.contains("add stripe webhooks")
                && text.contains("Quiet 3"),
            "{text}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Bash(cargo test)") && l.trim_end().ends_with("mac")),
            "{text}"
        );
        assert!(!text.contains("  + "), "{text}");
    }

    #[test]
    fn r_cli_8_the_needs_line_and_the_top_two() {
        let v = view(two_machines());
        assert_eq!(
            needs_line(&v, 2, true, false).as_deref(),
            Some("  ? 2 need you · 1 failed · 1 ready · 5 running")
        );
        let top = top_rows(&v, 2, false);
        fits(&top);
        assert_eq!(top.len(), 3, "{top:?}");
        assert!(
            top[0].trim_end().ends_with("arch") && top[1].trim_end().ends_with("mac"),
            "{top:?}"
        );
        assert_eq!(top[2], "  + 1 more: gruntas status");
        let calm = view(vec![s("w1", "storefront", "add stripe webhooks", 60)]);
        assert_eq!(
            needs_line(&calm, 3, true, false).as_deref(),
            Some("  ✓ Nothing needs you · 1 running · 3 machines")
        );
        // A read that missed a machine is no "nothing needs you".
        assert_eq!(needs_line(&calm, 3, false, false), None);
        assert!(top_rows(&calm, 2, false).is_empty());
        assert_eq!(status_head(&calm, 1, false), "1 session · 1 machine");
    }

    /// W1 D7: a lapsed machine's rows say when it was last heard from;
    /// W1 D5: a discovered row keeps its label whole, under the row, and in
    /// --detail its machine; long machine names stay told apart.
    #[test]
    fn d5_d7_lapsed_discovered_and_long_names() {
        let lapsed = Session {
            state: TaskState::Completed,
            turn_ended: true,
            machine_name: "primevise-mac".into(),
            ..s("r1", "api", "bump rails", 600)
        };
        let mut v = view(vec![lapsed]);
        for g in &mut v.groups {
            for r in &mut g.rows {
                r.lapsed = true;
                r.last_known_seconds = Some(3 * 3600);
            }
        }
        let plain = status_groups(&v, false, false).join("\n");
        assert!(plain.contains("last known 3h ago"), "{plain}");
        let detail = status_groups(&v, true, false);
        assert!(detail.iter().any(|l| l.contains("last known 3h ago") && l.trim_end().ends_with("primevise-mac")), "{detail:?}");
        fits(&detail);
        let two = view(vec![
            Session {
                machine_name: "primevise-arch".into(),
                ..s("a", "app", "one", 60)
            },
            Session {
                machine_name: "primevise-mac".into(),
                ..s("b", "app", "two", 60)
            },
        ]);
        let detail = status_groups(&two, true, false).join("\n");
        assert!(
            detail.contains("primevise-arch") && detail.contains("primevise-mac"),
            "{detail}"
        );
        let mut found = view(vec![s("d", "app", "add points", 0)]);
        for g in &mut found.groups {
            for r in &mut g.rows {
                r.discovered = true;
                r.reason = "started before gruntas · restart it to steer".into();
            }
        }
        let detail = status_groups(&found, true, false);
        assert!(
            detail
                .iter()
                .any(|l| l.contains("\"add points\"") && l.trim_end().ends_with("arch")),
            "{detail:?}"
        );
        assert!(
            detail
                .iter()
                .any(|l| l.trim() == "started before gruntas · restart it to steer"),
            "{detail:?}"
        );
    }

    /// R-ONB-16: bare gruntas stays within 15 lines, with warnings.
    #[test]
    fn r_onb_16_bare_gruntas_keeps_to_fifteen_lines() {
        let v = view(two_machines());
        let groups = super::super::help::group_lines(&super::super::catalog::catalog("dev"), false);
        let warnings = vec!["the gruntas daemon is not running here, so this machine's agents can't be read, start it: gruntas server start".to_string(), "Your recovery kit is not saved".to_string()];
        let lead = vec![
            "Not visible to your other machines yet".to_string(),
            "Why: the registry refused this machine's key".to_string(),
            "Run this to fix it:".to_string(),
            "  gruntas doctor --fix".to_string(),
        ];
        let lines = super::super::first_run::bare_lines(
            &lead,
            "primevise-arch",
            false,
            &warnings,
            Some((&v, 2)),
            false,
            &groups,
            false,
        );
        assert!(
            lines.len() <= 15,
            "{} lines:\n{}",
            lines.len(),
            lines.join("\n")
        );
        assert!(
            lines.iter().any(|l| l.contains("recovery kit"))
                && lines.iter().any(|l| l.contains("gruntas login")),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("Nothing needs you")));
        for l in &lines {
            assert!(width(l) <= 72, "{l:?}");
        }
    }

    #[test]
    fn d14_every_shown_string_is_sanitised() {
        let bad = Session {
            state: TaskState::InputRequired,
            state_source: Some(Provenance::Agent),
            waiting_on: Some("a\u{1b}[31mred\u{202e}".into()),
            ..s("x", "p\u{1b}]8;;x", "t\u{0007}", 10)
        };
        for l in status_groups(&view(vec![bad]), true, false) {
            assert!(
                !l.contains('\u{1b}') && !l.contains('\u{202e}') && !l.contains('\u{7}'),
                "{l:?}"
            );
        }
    }

    #[test]
    fn colour_paints_only_glyphs_and_headings() {
        let v = view(two_machines());
        let plain = status_groups(&v, false, false).join("\n");
        let painted = status_groups(&v, false, true).join("\n");
        let strip = regex_lite::Regex::new("\x1b\\[[0-9;]*m").unwrap();
        assert_eq!(strip.replace_all(&painted, ""), plain);
    }

    /// Held to its golden screen in tests/fixtures/screens, which
    /// `GRUNTAS_BLESS=1` rewrites; `tests/cli_screens.rs` lints them all.
    fn golden(name: &str, lines: &[String]) {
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
    }

    /// R-CLI-9, R-CLI-8: status, --detail, and bare gruntas in its three
    /// states, as goldens.
    #[test]
    fn r_cli_8_r_cli_9_the_screens_as_goldens() {
        let v = view(two_machines());
        let status = |detail| {
            [
                vec!["$ gruntas status".to_string()],
                super::super::agents::screen_lines(&v, 2, None, &[], true, None, detail, false),
            ]
            .concat()
        };
        golden("list-status", &status(false));
        golden(
            "list-status.colour",
            &[
                vec!["$ gruntas status".to_string()],
                super::super::agents::screen_lines(&v, 2, None, &[], true, None, false, true),
            ]
            .concat(),
        );
        golden(
            "list-status-detail",
            &[
                vec!["$ gruntas status --detail".to_string()],
                super::super::agents::screen_lines(&v, 2, None, &[], true, None, true, false),
            ]
            .concat(),
        );
        let groups = super::super::help::group_lines(&super::super::catalog::catalog("dev"), false);
        let bare = |view: Option<(&View, usize)>| {
            [
                vec!["$ gruntas".to_string()],
                super::super::first_run::bare_lines(
                    &[],
                    "primevise-arch",
                    true,
                    &[],
                    view,
                    true,
                    &groups,
                    false,
                ),
            ]
            .concat()
        };
        golden("help-bare-needs-you", &bare(Some((&v, 3))));
        let groups_c =
            super::super::help::group_lines(&super::super::catalog::catalog("dev"), true);
        golden(
            "help-bare-needs-you.colour",
            &[
                vec!["$ gruntas".to_string()],
                super::super::first_run::bare_lines(
                    &[],
                    "primevise-arch",
                    true,
                    &[],
                    Some((&v, 3)),
                    true,
                    &groups_c,
                    true,
                ),
            ]
            .concat(),
        );
        let calm = view(vec![s("w1", "storefront", "add stripe webhooks", 60)]);
        golden("help-bare-nothing-needs-you", &bare(Some((&calm, 3))));
        golden(
            "help-bare-before-setup",
            &[
                vec!["$ gruntas".to_string()],
                super::super::first_run::before_setup(false),
            ]
            .concat(),
        );
    }
}
