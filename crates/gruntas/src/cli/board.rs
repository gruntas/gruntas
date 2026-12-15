//! The board as `gruntas status` and bare `gruntas` print it (CLI language
//! D8, D9, W1 R-BRD-2): pure functions from `board::View` to lines, every
//! string through the one sanitiser (D14).

use crate::output::{paint, BOLD, DIM};
use gruntas_client::board::{sanitise, width, Group, Row, View};

/// The age column's width.
const AGE: usize = 4;

/// A project key as a row shows it: its last path segment,
/// `github.com/acme/storefront` as `storefront`.
pub(crate) fn project_short(key: Option<&str>) -> String {
    let key = key.unwrap_or("-");
    key.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(key).to_string()
}

/// An age as the board says it: "42s", "3m", "2h", "1d"; "-" unknown.
pub(crate) fn age(secs: Option<i64>) -> String {
    secs.map_or_else(|| "-".into(), |s| super::agents::span(jiff::SignedDuration::from_secs(s)))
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
/// needs the person, the title and what came of it for the rest.
fn said_of(r: &Row) -> String {
    // A discovered row says how to steer it, never cut (W1 D5).
    if r.discovered {
        return sanitise(&r.reason, usize::MAX);
    }
    let title = format!("\"{}\"", sanitise(&r.title, 40));
    match (r.reason.trim(), r.title.trim()) {
        ("", "") => String::new(),
        ("", _) => title,
        (reason, "") => sanitise(reason, 60),
        (reason, _) if matches!(r.group, Group::NeedsYou | Group::Failed) => sanitise(reason, 60),
        (reason, _) => format!("{title} · {}", sanitise(reason, 30)),
    }
}

/// One row in the language (D1): glyph, age, project, what it says, and
/// with `machine`, its machine last; at most 72 columns.
pub(crate) fn status_row(r: &Row, machine: bool, colour: bool) -> String {
    let mark = glyph(r.group).map_or_else(|| " ".to_string(), |g| g.paint(colour));
    let head = format!("  {mark} {}  {}  ", column(&age(r.age_seconds), AGE), column(&project_short(r.project.as_deref()), 10));
    let room = 72usize.saturating_sub(width(&strip(&head)));
    let line = if r.discovered {
        format!("{head}{}", said_of(r))
    } else if machine {
        let name = sanitise(&r.machine_name, 10);
        let text = sanitise(&said_of(r), room.saturating_sub(width(&name) + 2));
        format!("{head}{}  {name}", column(&text, room.saturating_sub(width(&name) + 2)))
    } else {
        format!("{head}{}", sanitise(&said_of(r), room))
    };
    line.trim_end().to_string()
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
    let sessions = if n == 1 { "1 session".to_string() } else { format!("{n} sessions") };
    crate::output::ui::facts(colour, &[sessions, crate::output::ui::count(machines.max(1), crate::output::ui::Kind::Machine)])
}

/// `gruntas status`'s groups (D9): Needs you, Ready and Failed, at most
/// `STATUS_ROWS` rows each and `+ N more`, or every row with `detail`
/// (Running's too, each with its machine); then a dim `Running N · Quiet N`.
pub(crate) fn status_groups(v: &View, detail: bool, colour: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let mut quiet = Vec::new();
    for g in &v.groups {
        if g.count == 0 {
            continue;
        }
        let shown_rows = matches!(g.group, Group::NeedsYou | Group::Ready | Group::Failed) || detail && g.group == Group::Running;
        if !shown_rows {
            quiet.push(format!("{} {}", sentence(g.group), g.count));
            continue;
        }
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(paint(colour, BOLD, &format!("{} {}", sentence(g.group), g.count)));
        let cap = if detail { usize::MAX } else { STATUS_ROWS };
        lines.extend(g.rows.iter().take(cap).map(|r| status_row(r, detail, colour)));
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
pub(crate) fn needs_line(v: &View, machines: usize, colour: bool) -> String {
    use crate::output::ui::{facts, Glyph};
    let count = |g: Group| v.groups.iter().find(|x| x.group == g).map_or(0, |x| x.count);
    let (needs, ready, failed, running) = (count(Group::NeedsYou), count(Group::Ready), count(Group::Failed), count(Group::Running));
    if needs + failed == 0 {
        let mut parts = vec!["Nothing needs you".to_string(), format!("{running} running")];
        parts.push(crate::output::ui::count(machines.max(1), crate::output::ui::Kind::Machine));
        return format!("  {} {}", Glyph::Ok.paint(colour), facts(colour, &parts));
    }
    let mut parts = vec![format!("{} need{} you", needs + failed, if needs + failed == 1 { "s" } else { "" })];
    if ready > 0 {
        parts.push(format!("{ready} ready"));
    }
    parts.push(format!("{running} running"));
    format!("  {} {}", Glyph::Ask.paint(colour), facts(colour, &parts))
}

/// Bare `gruntas`'s top rows (D8): the first `n` that need the person,
/// each with its machine, and `+ N more: gruntas status`.
pub(crate) fn top_rows(v: &View, n: usize, colour: bool) -> Vec<String> {
    let rows: Vec<&Row> = [Group::NeedsYou, Group::Failed].iter().flat_map(|g| v.rows(*g)).collect();
    let mut lines: Vec<String> = rows.iter().take(n).map(|r| status_row(r, true, colour)).collect();
    if rows.len() > n {
        lines.push(crate::output::ui::more_line(colour, rows.len() - n, Some("gruntas status")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::board::{merge, sort, Scope, Session, THIS_MACHINE};
    use gruntas_client::status::{Provenance, TaskState};

    fn now() -> jiff::Timestamp {
        "2026-12-14T12:00:00Z".parse().unwrap()
    }

    fn at(secs: i64) -> Option<jiff::Timestamp> {
        Some(now() - jiff::SignedDuration::from_secs(secs))
    }

    fn s(id: &str, project: &str, title: &str, secs: i64) -> Session {
        Session { id: id.into(), project: Some(format!("github.com/acme/{project}")), title: Some(title.into()), state: TaskState::Working, live: true, last_activity: at(secs), machine_id: "m-arch".into(), machine_name: "arch".into(), ..Session::default() }
    }

    fn view(sessions: Vec<Session>) -> View {
        sort(&sessions, Scope { project: None, this_machine_only: false }, now())
    }

    /// The spec's screen, signed in with two machines.
    fn two_machines() -> Vec<Session> {
        let mac = |x: Session| Session { machine_id: "m-mac".into(), machine_name: "mac".into(), ..x };
        let mut v = vec![
            Session { state: TaskState::InputRequired, state_source: Some(Provenance::Agent), waiting_on: Some("run the migration?".into()), ..s("n1", "storefront", "fix the flaky checkout test", 120) },
            mac(Session { state: TaskState::InputRequired, state_source: Some(Provenance::Harness), waiting_on: Some("Bash(cargo test)".into()), ..s("n2", "gruntas", "implement the placement list", 300) }),
            Session { turn_ended: true, ..s("r1", "api", "bump rails to 8.1", 14 * 60) },
            Session { state: TaskState::Failed, live: false, summary: Some("build broke".into()), ..s("f1", "docs", "rewrite the install page", 3600) },
            Session { summary: Some("writing tests".into()), ..s("w1", "storefront", "add stripe webhooks", 60) },
        ];
        for i in 0..4 {
            v.push(Session { summary: Some("working".into()), ..s(&format!("w{}", i + 2), "storefront", "more storefront work", 120 + i) });
        }
        for i in 0..3 {
            v.push(Session { state: TaskState::Canceled, live: false, ..s(&format!("q{i}"), "api", "old", 2 * 24 * 3600) });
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
            sessions.push(Session { turn_ended: true, ..s(&format!("r{}", i + 2), "api", "another ready one", 20 * 60 + i) });
        }
        let lines = status_groups(&view(sessions), false, false);
        fits(&lines);
        let text = lines.join("\n");
        assert!(lines[0] == "Needs you 2" && lines[1] == "  ? 2m    storefront  asks: run the migration?", "{text}");
        assert!(text.contains("Ready 5") && text.contains("\n  + 2 more") && text.contains("  ✓ 14m   api         \"bump rails to 8.1\" · turn ended"), "{text}");
        assert!(text.contains("Failed 1") && text.contains("  ✗ 1h    docs        failed: build broke"), "{text}");
        assert_eq!(lines.last().map(String::as_str), Some("Running 5 · Quiet 3"), "{text}");
        assert!(!text.contains("add stripe webhooks"), "running rows wait for --detail: {text}");
    }

    #[test]
    fn r_cli_9_detail_shows_every_row_with_its_machine() {
        let lines = status_groups(&view(two_machines()), true, false);
        fits(&lines);
        let text = lines.join("\n");
        assert!(text.contains("Running 5") && text.contains("add stripe webhooks") && text.contains("Quiet 3"), "{text}");
        assert!(lines.iter().any(|l| l.contains("Bash(cargo test)") && l.trim_end().ends_with("mac")), "{text}");
        assert!(!text.contains("  + "), "{text}");
    }

    #[test]
    fn r_cli_8_the_needs_line_and_the_top_two() {
        let v = view(two_machines());
        assert_eq!(needs_line(&v, 2, false), "  ? 3 need you · 1 ready · 5 running");
        let top = top_rows(&v, 2, false);
        fits(&top);
        assert_eq!(top.len(), 3, "{top:?}");
        assert!(top[0].trim_end().ends_with("arch") && top[1].trim_end().ends_with("mac"), "{top:?}");
        assert_eq!(top[2], "  + 1 more: gruntas status");
        let calm = view(vec![s("w1", "storefront", "add stripe webhooks", 60)]);
        assert_eq!(needs_line(&calm, 3, false), "  ✓ Nothing needs you · 1 running · 3 machines");
        assert!(top_rows(&calm, 2, false).is_empty());
        assert_eq!(status_head(&calm, 1, false), "1 session · 1 machine");
    }

    #[test]
    fn d14_every_shown_string_is_sanitised() {
        let bad = Session { state: TaskState::InputRequired, state_source: Some(Provenance::Agent), waiting_on: Some("a\u{1b}[31mred\u{202e}".into()), ..s("x", "p\u{1b}]8;;x", "t\u{0007}", 10) };
        for l in status_groups(&view(vec![bad]), true, false) {
            assert!(!l.contains('\u{1b}') && !l.contains('\u{202e}') && !l.contains('\u{7}'), "{l:?}");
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
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screens").join(format!("{name}.txt"));
        let text = lines.join("\n") + "\n";
        if std::env::var_os("GRUNTAS_BLESS").is_some() {
            std::fs::write(&file, &text).unwrap();
        }
        assert_eq!(text, std::fs::read_to_string(&file).unwrap_or_default(), "{name} changed (GRUNTAS_BLESS=1 rewrites it)");
    }

    /// R-CLI-9, R-CLI-8: status, --detail, and bare gruntas in its three
    /// states, as goldens.
    #[test]
    fn r_cli_8_r_cli_9_the_screens_as_goldens() {
        let v = view(two_machines());
        let status = |detail| [vec!["$ gruntas status".to_string()], super::super::agents::screen_lines(&v, 2, None, &[], true, None, detail, false)].concat();
        golden("list-status", &status(false));
        golden("list-status-detail", &[vec!["$ gruntas status --detail".to_string()], super::super::agents::screen_lines(&v, 2, None, &[], true, None, true, false)].concat());
        let groups = super::super::help::group_lines(&super::super::catalog::catalog("dev"), false);
        let bare = |view: Option<(&View, usize)>| [vec!["$ gruntas".to_string()], super::super::first_run::bare_lines("primevise-arch", true, &[], view, &groups, false)].concat();
        golden("help-bare-needs-you", &bare(Some((&v, 3))));
        let calm = view(vec![s("w1", "storefront", "add stripe webhooks", 60)]);
        golden("help-bare-nothing-needs-you", &bare(Some((&calm, 3))));
        golden("help-bare-before-setup", &[vec!["$ gruntas".to_string()], super::super::first_run::before_setup(false)].concat());
    }
}
