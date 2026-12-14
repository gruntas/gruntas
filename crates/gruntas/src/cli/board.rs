//! The board as `gruntas status` prints it (W1 R-BRD-1, R-BRD-2), and the
//! compact board setup's end screen shows (D11): pure functions from
//! `board::View` to lines, every string through the one sanitiser (D14).

use crate::output::{paint, BOLD, DIM, GREEN, RED, YELLOW};
use gruntas_client::board::{cut, sanitise, width, Group, Row, View};

/// How many Running rows a project shows before "+N more" (R-BRD-1).
pub(crate) const RUNNING_PER_PROJECT: usize = 3;

/// The columns of a row: project, title, reason, age, machine.
#[derive(Clone, Copy)]
struct Widths {
    project: usize,
    title: usize,
    reason: usize,
    machine: usize,
}

/// The full board's columns.
const FULL: Widths = Widths { project: 12, title: 34, reason: 32, machine: 24 };
/// The end screen's, so a row fits an 80-column terminal.
const COMPACT: Widths = Widths { project: 10, title: 22, reason: 22, machine: 12 };
const AGE: usize = 4;

/// What the board says when it has no rows.
pub(crate) const EMPTY_HERE: &str = "No agents on this machine yet. Start Claude Code or Codex and they appear here.";
pub(crate) const EMPTY_ANYWHERE: &str = "No agents on any of your machines yet. Start Claude Code or Codex and they appear here.";

/// The footer before sign-in (R-BRD-3).
pub(crate) const SIGN_IN_FOOTER: &str = "See your other machines here: gruntas login";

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

fn colour_of(g: Group) -> &'static str {
    match g {
        Group::NeedsYou => YELLOW,
        Group::Failed => RED,
        Group::Ready => GREEN,
        Group::Running => BOLD,
        Group::Quiet => DIM,
    }
}

/// `text` sanitised into exactly `cols` columns, padded with spaces.
fn column(text: &str, cols: usize) -> String {
    let s = sanitise(text, cols);
    let pad = cols.saturating_sub(width(&s));
    format!("{s}{}", " ".repeat(pad))
}

/// One row's line (R-BRD-2): project, title, reason, age and machine,
/// and when its machine's presence lapsed, how long ago it was last heard
/// from (D7). A discovered row's label is never cut (D5).
pub(crate) fn row_line(r: &Row) -> String {
    row_in(r, FULL)
}

fn row_in(r: &Row, w: Widths) -> String {
    let title = format!("\"{}\"", sanitise(&r.title, w.title - 2));
    let reason = if r.discovered { sanitise(&r.reason, usize::MAX) } else { column(&r.reason, w.reason) };
    // The full board says it in words; the end screen within its column.
    let lapsed = match (r.lapsed, r.last_known_seconds) {
        (false, _) => String::new(),
        (true, Some(s)) if w.machine == FULL.machine => format!(" (last known {} ago)", age(Some(s))),
        (true, None) if w.machine == FULL.machine => " (last known)".to_string(),
        (true, s) => format!(" (seen {})", s.map_or_else(|| "?".to_string(), |s| age(Some(s)))),
    };
    let name = sanitise(&r.machine_name, if w.machine == FULL.machine { w.machine } else { w.machine.saturating_sub(width(&lapsed)).max(1) });
    let line = format!("  {}  {}  {}  {}  {name}{lapsed}", column(&project_short(r.project.as_deref()), w.project), column(&title, w.title), reason, column(&age(r.age_seconds), AGE));
    line.trim_end().to_string()
}

fn heading(g: Group, count: usize, colour: bool) -> String {
    let words = match g {
        Group::Quiet => format!("{} {count} this week", g.heading()),
        _ => format!("{} {count}", g.heading()),
    };
    paint(colour, colour_of(g), &words)
}

/// The board in full (R-BRD-1): each group with rows, in order, with its
/// count; Needs you, Failed and Ready every row; Running at most
/// `RUNNING_PER_PROJECT` a project, most recent first, then "+N more";
/// Quiet its count only.
pub(crate) fn full(v: &View, colour: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for g in &v.groups {
        if g.count == 0 {
            continue;
        }
        lines.push(heading(g.group, g.count, colour));
        match g.group {
            Group::Quiet => {}
            Group::Running => {
                let mut shown: Vec<(String, usize)> = Vec::new();
                for r in &g.rows {
                    let p = project_short(r.project.as_deref());
                    let i = shown.iter().position(|(q, _)| *q == p).unwrap_or_else(|| {
                        shown.push((p, 0));
                        shown.len() - 1
                    });
                    shown[i].1 += 1;
                    if shown[i].1 <= RUNNING_PER_PROJECT {
                        lines.push(row_line(r));
                    }
                }
                for (p, n) in shown.iter().filter(|(_, n)| *n > RUNNING_PER_PROJECT) {
                    lines.push(paint(colour, DIM, &format!("  … +{} more in {}", n - RUNNING_PER_PROJECT, sanitise(p, FULL.project))));
                }
            }
            _ => lines.extend(g.rows.iter().map(row_line)),
        }
    }
    lines
}

/// The board in at most `budget` lines, for the end screen (D11): a line
/// of each group's count, then the Needs you, Failed and Ready rows as
/// many as fit, and a last line naming how many more when they do not.
pub(crate) fn compact(v: &View, budget: usize, colour: bool) -> Vec<String> {
    if budget == 0 || v.is_empty() {
        return Vec::new();
    }
    let counts: Vec<String> = v.groups.iter().filter(|g| g.count > 0).map(|g| paint(colour, colour_of(g.group), &format!("{} {}", sentence(g.group), g.count))).collect();
    let mut lines = vec![cut(&counts.join(" · "), usize::MAX)];
    let rows: Vec<&Row> = [Group::NeedsYou, Group::Failed, Group::Ready].iter().flat_map(|g| v.rows(*g)).collect();
    let room = budget - 1;
    if rows.len() <= room {
        lines.extend(rows.iter().map(|r| row_in(r, COMPACT)));
    } else if room > 0 {
        lines.extend(rows.iter().take(room - 1).map(|r| row_in(r, COMPACT)));
        lines.push(paint(colour, DIM, &format!("  … +{} more: gruntas status", rows.len() - (room - 1))));
    }
    lines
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

    #[test]
    fn r_brd_1_the_full_board_signed_in_with_two_machines() {
        let lines = full(&view(two_machines()), false);
        let want = [
            "NEEDS YOU 2",
            "  storefront    \"fix the flaky checkout test\"       asks: run the migration?          2m    arch",
            "  gruntas       \"implement the placement list\"      permission: Bash(cargo test)      5m    mac",
            "FAILED 1",
            "  docs          \"rewrite the install page\"          failed: build broke               1h    arch",
            "READY 1",
            "  api           \"bump rails to 8.1\"                 turn ended                        14m   arch",
            "RUNNING 5",
            "  storefront    \"add stripe webhooks\"               writing tests                     1m    arch",
            "  storefront    \"more storefront work\"              working                           2m    arch",
            "  storefront    \"more storefront work\"              working                           2m    arch",
            "  … +2 more in storefront",
            "QUIET 3 this week",
        ];
        assert_eq!(lines, want, "\n{}", lines.join("\n"));
    }

    #[test]
    fn r_brd_2_discovered_rows_say_so() {
        let found = Session { harness: Some("claude".into()), ..s("d1", "trip1", "add points to checkout", 180) };
        let v = view(merge(Vec::new(), vec![found], Vec::new(), None, "primevise-arch"));
        let lines = full(&v, false);
        assert_eq!(lines, ["RUNNING 1", "  trip1         \"add points to checkout\"            started before gruntas · restart it to steer  3m    primevise-arch"], "\n{}", lines.join("\n"));
        assert_eq!(v.rows(Group::Running)[0].machine_id, THIS_MACHINE);
    }

    #[test]
    fn d14_every_shown_string_is_sanitised() {
        let evil = Session { summary: Some("\u{1b}]52;c;cm0gLXJm\u{7}ok\nthen\u{1b}[2J".into()), machine_name: "a\u{202e}rch".into(), ..s("x", "\u{1b}[31mapp", "ti\u{1b}]8;;https://x.example\u{7}tle", 60) };
        let lines = full(&view(vec![evil]), false);
        assert!(lines.iter().all(|l| !l.chars().any(|c| c.is_control() || c == '\u{202e}')), "{lines:?}");
        assert!(lines[1].contains("\"title\"") && lines[1].contains("ok then") && lines[1].ends_with("arch"), "{lines:?}");
    }

    /// D7: a lapsed machine's rows say how long ago it was last heard
    /// from, whatever the length of its name.
    #[test]
    fn d7_a_lapsed_machines_rows_say_last_known() {
        let gone = Session { live: false, state: TaskState::Completed, machine_name: "primevise-arch-machine-1".into(), machine_lapsed: true, machine_last_known: Some(jiff::SignedDuration::from_secs(3 * 3600)), ..s("x", "app", "t", 60) };
        let lines = full(&view(vec![gone.clone()]), false);
        assert!(lines[1].ends_with("primevise-arch-machine-1 (last known 3h ago)"), "{lines:?}");
        let unknown = Session { machine_last_known: None, ..gone.clone() };
        assert!(full(&view(vec![unknown]), false)[1].ends_with("(last known)"), "no age made up");
        let lines = compact(&view(vec![gone]), 5, false);
        assert!(lines[1].ends_with("(seen 3h)") && width(&lines[1]) <= 80, "{lines:?}");
    }

    #[test]
    fn colour_paints_only_the_headings() {
        let lines = full(&view(vec![s("a", "app", "t", 60)]), true);
        assert_eq!(lines[0], "\u{1b}[1mRUNNING 1\u{1b}[0m");
        assert!(!lines[1].contains('\u{1b}'));
    }

    /// R-BRD-1 (property): the compact board fits any budget it is given.
    #[test]
    fn compact_fits_any_budget() {
        let mut sessions = two_machines();
        for i in 0..40 {
            sessions.push(Session { turn_ended: true, ..s(&format!("ready{i}"), "api", "parked", 60 + i) });
        }
        let v = view(sessions);
        for budget in 0..60 {
            let lines = compact(&v, budget, false);
            assert!(lines.len() <= budget, "budget {budget}: {} lines", lines.len());
            if budget >= 3 {
                assert!(lines[1].contains("fix the flaky"), "Needs you first: {lines:?}");
            }
        }
        for budget in 0..60 {
            let lines = compact(&v, budget, false);
            assert!(lines.iter().all(|l| width(l) <= 80), "every row fits 80 columns: {lines:?}");
        }
        let lines = compact(&v, 5, false);
        assert_eq!(lines[0], "Needs you 2 · Failed 1 · Ready 41 · Running 5 · Quiet 3");
        assert_eq!(lines[4], "  … +41 more: gruntas status");
        assert!(compact(&view(Vec::new()), 5, false).is_empty());
    }
}
