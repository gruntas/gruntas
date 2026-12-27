//! The daily brief as the chat gets it: at most `MOST` characters, made
//! here from what the machines say rather than cut from the brief the
//! assistant wrote, which stays whole in the notebook (`gruntas brief`).
//!
//! What needs the person comes first (the open decisions, the lists that
//! failed, the sessions that wait and say for what), then the lists that
//! finished, then how to ask for more. Each is read as it stands now (the
//! lists for as long as a finished one is kept, 7 days; the sessions from
//! the machines' boards), so neither a wait older than a day nor what
//! finished over a missed brief is left out.
//!
//! An item an earlier one listed, and that is as it was, is only counted;
//! one that did not fit is counted too, and listed by the next. What was
//! listed is kept in `FILE`, in gruntas's home, by each item's name and how
//! it stood (`Told`), once the message is queued. After the assistant moves
//! to another machine, that machine's first brief lists what is open again.

use super::chat;
use crate::assistant::OpenDecision;
use crate::daemon::registry::write_private_synced;
use gruntas_client::host_command::Change;
use gruntas_client::lists::{clean, DecisionState, ListState, ListSummary};
use gruntas_client::status::{Task, TaskState};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The most characters the brief takes in the chat, its label included.
pub const MOST: usize = 600;
/// What the label over it may take: the machine's name (`ring::MAX_MACHINE_NAME`),
/// the kind and what is between them.
const LABEL: usize = 48;
/// The most characters one item takes.
const ITEM: usize = 100;
/// What was listed, in gruntas's home.
pub const FILE: &str = "brief-told.json";
/// How far back the first one looks.
const FIRST: SignedDuration = SignedDuration::from_hours(24);
/// How long an item listed stays known once nothing says it stands: longer
/// than a finished list is kept, so one whose machine or list was not read
/// for a while is not listed again.
const TOLD_KEPT: SignedDuration = SignedDuration::from_hours(8 * 24);
/// How the message ends: where the whole of it is.
pub const MORE: &str = "For more, send \"brief me\" here, or run gruntas brief on a terminal.";

/// What the briefs in the chat listed, and from when on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Told {
    /// Where the first one started: what finished before it is never listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Each item listed, by its name.
    #[serde(default)]
    pub items: BTreeMap<String, Listed>,
}

/// An item listed: how it stood, and when a brief last saw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    pub stands: String,
    pub seen: String,
}

impl Told {
    /// What `home` holds; nothing listed when it holds none that reads.
    pub fn load(home: &Path) -> Told {
        std::fs::read(home.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        write_private_synced(home, FILE, &serde_json::to_vec(self).map_err(std::io::Error::other)?)
    }
}

/// A session that waits on the person, with what for.
#[derive(Debug, Clone, PartialEq)]
pub struct Waits {
    pub session: String,
    pub project: Option<String>,
    pub words: String,
}

impl Waits {
    /// Those on a machine's board, `tasks`: the ones that say what for
    /// (`rings::waits_for`).
    pub fn on_board(tasks: &[Task]) -> Vec<Waits> {
        let wait = |t: &Task| Some(Waits { session: t.id.clone(), project: t.metadata.gruntas.project.as_ref().map(|p| p.value.clone()), words: super::rings::waits_for(t)? });
        tasks.iter().filter(|t| t.status.state == TaskState::InputRequired).filter_map(wait).collect()
    }

    /// Those of a machine whose board is not read, from its `changes`,
    /// oldest first: the last thing each session said.
    pub fn in_changes(changes: &[Change]) -> Vec<Waits> {
        let mut last: BTreeMap<&str, (TaskState, Option<&str>, Option<&str>)> = BTreeMap::new();
        for c in changes {
            if let Some(state) = c.state {
                let s = last.entry(&c.session).or_insert((state, None, None));
                *s = (state, c.summary.as_deref().or(s.1), c.project.as_deref().or(s.2));
            }
        }
        // One that said nothing is a prompt that rang, or none.
        let wait = |(session, (state, words, project)): (&str, (TaskState, Option<&str>, Option<&str>))| {
            let words = words.filter(|w| state == TaskState::InputRequired && !clean(w).is_empty())?;
            Some(Waits { session: session.to_string(), project: project.map(str::to_string), words: words.to_string() })
        };
        last.into_iter().filter_map(wait).collect()
    }
}

/// What a brief is made of, as it stands now.
#[derive(Debug, Default)]
pub struct Standing<'a> {
    pub decisions: &'a [OpenDecision],
    pub lists: &'a [ListSummary],
    pub waits: &'a [Waits],
}

/// One thing a brief may list.
struct Item {
    name: String,
    stands: String,
    line: String,
}

fn line(project: Option<String>, text: &str) -> String {
    let text = match project {
        Some(p) => format!("{p}: {}", clean(text)),
        None => clean(text),
    };
    let text = text.replace("**", "");
    let cut: String = if text.chars().count() <= ITEM { text } else { text.chars().take(ITEM - 1).chain(std::iter::once('…')).collect() };
    format!("- {cut}")
}

/// What needs the person, then what finished since `from`, of `now`.
fn items(now: &Standing<'_>, from: Timestamp) -> (Vec<Item>, Vec<Item>) {
    let mut needs: Vec<Item> = Vec::new();
    let open: Vec<_> = now.decisions.iter().map(|d| &d.decision).filter(|d| d.state == DecisionState::Open).collect();
    for d in &open {
        needs.push(Item { name: format!("decision:{}", d.id), stands: gruntas_client::assistant::fingerprint(d), line: line(chat::project_name(&d.project), &d.question) });
    }
    let mut finished = Vec::new();
    // By name, one a list however many machines hold a copy.
    let mut lists: BTreeMap<(&str, &str), &ListSummary> = BTreeMap::new();
    for l in now.lists {
        let kept = lists.entry((&l.project, &l.key)).or_insert(l);
        if l.updated_at.parse::<Timestamp>().ok() > kept.updated_at.parse().ok() {
            *kept = l;
        }
    }
    for ((project, key), l) in lists.into_iter().filter(|(_, l)| l.state.is_finished()) {
        let Some(at) = l.finished_at.as_deref().filter(|f| f.parse::<Timestamp>().is_ok_and(|f| f >= from)) else { continue };
        let failed = l.state == ListState::Failed;
        let text = if failed { format!("{} failed", l.title) } else { l.title.clone() };
        let item = Item { name: format!("list:{project}\u{0}{key}"), stands: format!("{} {at}", if failed { "failed" } else { "finished" }), line: line(chat::project_name(project), &text) };
        if failed { needs.push(item) } else { finished.push(item) }
    }
    // One at a prompt held for the phone is that decision.
    for w in now.waits.iter().filter(|w| !open.iter().any(|d| d.permission.is_some() && d.opened_by == w.session)) {
        let project = w.project.as_deref().filter(|p| *p != gruntas_client::project::NOT_A_REPO).and_then(chat::project_name);
        needs.push(Item { name: format!("session:{}", w.session), stands: clean(&w.words), line: line(project, &w.words) });
    }
    (needs, finished)
}

/// The brief at `now` for the chat, and what is listed once it goes.
pub fn message(standing: &Standing<'_>, told: &Told, now: Timestamp) -> (String, Told) {
    let from = told.from.as_deref().and_then(|f| f.parse().ok()).unwrap_or(now - FIRST);
    let (needs, finished) = items(standing, from);
    let fresh = |l: &Listed| l.seen.parse::<Timestamp>().is_ok_and(|t| now.duration_since(t) < TOLD_KEPT);
    let mut next = Told { from: Some(from.to_string()), items: told.items.iter().filter(|(_, l)| fresh(l)).map(|(n, l)| (n.clone(), l.clone())).collect() };
    let seen = now.to_string();
    let mut old = 0;
    let mut news = |items: Vec<Item>, waits: bool| -> Vec<Item> {
        items
            .into_iter()
            .filter(|i| match next.items.get_mut(&i.name).filter(|l| l.stands == i.stands) {
                Some(l) => {
                    l.seen.clone_from(&seen);
                    old += usize::from(waits);
                    false
                }
                None => true,
            })
            .collect()
    };
    let (needs, finished) = (news(needs, true), news(finished, false));
    let still = match old {
        0 => None,
        1 => Some("1 thing listed before still waits.".to_string()),
        n => Some(format!("{n} things listed before still wait.")),
    };
    // What always goes is counted first; the items take what is left.
    let mut room = MOST - LABEL - MORE.chars().count() - still.as_ref().map_or(0, |s| s.chars().count() + 1) - 2;
    let mut out: Vec<String> = Vec::new();
    let nothing = needs.is_empty();
    if nothing {
        out.push("**Nothing new needs you.**".into());
        room -= out[0].chars().count() + 1;
    }
    // Room for the finished ones' title and count, when there are any.
    let kept = if finished.is_empty() { 0 } else { 40 };
    let mut section = |title: &str, items: Vec<Item>, most: usize, room: &mut usize, out: &mut Vec<String>| {
        if items.is_empty() || most < title.chars().count() + 1 + "- 999 more".len() + 1 {
            return;
        }
        // Each line with its break; the count's own line kept free.
        let mut left = most - (title.chars().count() + 1) - ("- 999 more".len() + 1);
        let all = items.len();
        let mut lines = vec![title.to_string()];
        for i in items {
            let takes = i.line.chars().count() + 1;
            if takes > left {
                break;
            }
            left -= takes;
            lines.push(i.line);
            next.items.insert(i.name, Listed { stands: i.stands, seen: seen.clone() });
        }
        if lines.len() - 1 < all {
            lines.push(format!("- {} more", (all + 1 - lines.len()).min(999)));
        }
        *room -= lines.iter().map(|l| l.chars().count() + 1).sum::<usize>();
        out.extend(lines);
    };
    let most = room - kept;
    section("**Needs you**", needs, most, &mut room, &mut out);
    let most = room;
    section("**Finished**", finished, most, &mut room, &mut out);
    out.extend(still);
    out.push(MORE.into());
    (out.join("\n"), next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::lists::Decision;

    fn t(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn decision(id: &str, question: &str) -> OpenDecision {
        let decision: Decision = serde_json::from_value(serde_json::json!({
            "id": id, "key": id, "project": "github.com/acme/app", "list": "train", "question": question,
            "options": [{"id": "a", "label": "Yes"}, {"id": "b", "label": "No"}], "reversible": true,
            "openedBy": "s", "openedAt": "2026-12-26T10:00:00Z", "state": "open"
        }))
        .unwrap();
        OpenDecision { machine: "aa".repeat(16), decision }
    }

    fn list(state: &str, key: &str, finished: &str) -> ListSummary {
        serde_json::from_value(serde_json::json!({
            "project": "github.com/acme/app", "key": key, "title": format!("Work on {key}"), "state": state,
            "holder": { "session": "s", "since": "2026-12-26T09:00:00Z" }, "counts": gruntas_client::lists::ListCounts::default(), "openDecisions": 0,
            "updatedAt": finished, "finishedAt": finished
        }))
        .unwrap()
    }

    fn waits(id: &str, words: &str) -> Waits {
        Waits { session: id.into(), project: Some("github.com/acme/site".into()), words: words.into() }
    }

    fn brief(decisions: &[OpenDecision], lists: &[ListSummary], waits: &[Waits], told: &Told, now: Timestamp) -> (String, Told) {
        message(&Standing { decisions, lists, waits }, told, now)
    }

    const NOW: &str = "2026-12-27T08:30:00Z";

    fn days(n: i64) -> Timestamp {
        t(NOW) + SignedDuration::from_hours(24 * n)
    }

    /// What needs the person first, then what finished, then how to ask
    /// for more.
    #[test]
    fn oc06_the_chat_brief_says_what_needs_you_then_what_finished_then_how_to_ask() {
        let lists = [
            list("completed", "docs", "2026-12-27T01:00:00Z"),
            // Another machine's copy.
            list("completed", "docs", "2026-12-27T01:00:00Z"),
            list("failed", "deploy", "2026-12-27T02:00:00Z"),
            list("completed", "old", "2026-12-20T02:00:00Z"),
        ];
        let (text, told) = brief(&[decision("d1", "Which store?")], &lists, &[waits("s1", "Needs the 1Password unlock")], &Told::default(), t(NOW));
        assert_eq!(text, format!("**Needs you**\n- app: Which store?\n- app: Work on deploy failed\n- site: Needs the 1Password unlock\n**Finished**\n- app: Work on docs\n{MORE}"));
        assert_eq!(told.items.len(), 4);
    }

    /// The sessions that wait are those whose board says what for; without
    /// the board, those whose last change does.
    #[test]
    fn oc06_a_session_that_waits_is_known_from_its_board_else_from_its_changes() {
        use gruntas_client::status::{Field, Message, Provenance, TaskMetadata, TaskStatus};
        let task = |id: &str, state: TaskState, words: &str| {
            let mut t = Task { id: id.into(), status: TaskStatus { state, message: Some(Message::text("report-1", words)), timestamp: "2026-12-20T03:00:00Z".into() }, history: Vec::new(), metadata: TaskMetadata::default() };
            t.metadata.gruntas.state_source = Some(Provenance::Agent);
            t.metadata.gruntas.project = Some(Field::harness("github.com/acme/site".into()));
            t
        };
        assert_eq!(Waits::on_board(&[task("s1", TaskState::InputRequired, "Needs the key"), task("s2", TaskState::Working, "Asked once"), task("s3", TaskState::InputRequired, "")]), [waits("s1", "Needs the key")]);
        let change = |id: &str, state: TaskState, summary: Option<&str>| Change { session: id.into(), at: NOW.into(), state: Some(state), summary: summary.map(str::to_string), list: None, project: Some("github.com/acme/site".into()), upgrade: None };
        let changes = [
            change("s1", TaskState::InputRequired, Some("Needs the key")),
            change("s2", TaskState::InputRequired, Some("Asked once")),
            change("s2", TaskState::Working, None),
            change("s3", TaskState::InputRequired, None),
        ];
        assert_eq!(Waits::in_changes(&changes), [waits("s1", "Needs the key")]);
    }

    /// However much there is, it stays within 600 characters with its
    /// label, needs first; what did not fit is counted, and listed by a
    /// later day's.
    #[test]
    fn oc06_the_chat_brief_is_at_most_600_characters_and_lists_the_rest_next() {
        let long = "é".repeat(300);
        let decisions: Vec<OpenDecision> = (0..40).map(|i| decision(&format!("d{i:02}"), &format!("{i:02} {long}"))).collect();
        let lists: Vec<ListSummary> = (0..1200).map(|i| list("completed", &format!("l{i:04}"), "2026-12-27T01:00:00Z")).collect();
        let mut told = Told::default();
        let mut shown = std::collections::BTreeSet::new();
        for day in 0..20 {
            let (text, next) = brief(&decisions, &lists, &[], &told, days(day));
            let label = gruntas_client::chat::Label { machine: "m".repeat(gruntas_client::ring::MAX_MACHINE_NAME), project: None, session: None, kind: "Brief".into() };
            assert!(text.chars().count() + label.line().chars().count() < MOST, "day {day}: {} characters\n{text}", text.chars().count());
            assert!(text.ends_with(MORE), "{text}");
            for l in text.lines().filter(|l| l.starts_with("- app: ")) {
                assert!(shown.insert(l.to_string()), "listed twice: {l}");
            }
            told = next;
        }
        assert_eq!(shown.iter().filter(|l| l.contains('é')).count(), 40, "every decision was listed, once");
        for n in 0..20 {
            let (text, _) = brief(&decisions[..n], &lists[..n], &[], &Told::default(), t(NOW));
            assert!(text.chars().count() <= MOST - LABEL, "{n}: {text}");
        }
    }

    /// Days on, a session still waiting is still counted, a finished list
    /// that did not fit is listed, and so is one that finished over the
    /// days no brief went; one from before the first brief never is.
    #[test]
    fn oc06_what_is_older_than_a_day_is_neither_forgotten_nor_missed() {
        let mut lists: Vec<ListSummary> = (0..30).map(|i| list("completed", &format!("first-{i:02} {}", "x".repeat(60)), "2026-12-27T01:00:00Z")).collect();
        lists.push(list("completed", "long-ago", "2026-12-24T01:00:00Z"));
        let waiting = [waits("s1", "Needs the key")];
        let (text, mut told) = brief(&[], &lists, &waiting, &Told::default(), t(NOW));
        assert!(text.contains(" more\n"), "{text}");
        let mut listed = text;
        // None on the first two days after; then one finished on the first.
        lists.push(list("completed", "missed", &days(1).to_string()));
        for day in 3..15 {
            let (text, next) = brief(&[], &lists, &waiting, &told, days(day));
            assert!(text.starts_with("**Nothing new needs you.**\n") && text.contains("\n1 thing listed before still waits.\n"), "day {day}: {text}");
            listed.push_str(&text);
            told = next;
        }
        for i in 0..30 {
            assert_eq!(listed.matches(&format!("Work on first-{i:02}")).count(), 1, "{i}");
        }
        assert!(listed.contains("- app: Work on missed\n") && !listed.contains("long-ago"), "{listed}");
    }

    /// An item listed before and unchanged is only counted; one that
    /// changed is listed again; one gone is forgotten after 8 days, so a
    /// machine not read for one brief brings nothing twice.
    #[test]
    fn oc06_an_item_listed_before_and_unchanged_is_not_listed_again() {
        let (lists, waiting) = ([list("completed", "docs", "2026-12-27T01:00:00Z")], [waits("s1", "Needs the key")]);
        let (_, told) = brief(&[decision("d1", "Which store?")], &lists, &waiting, &Told::default(), t(NOW));
        let (_, unread) = brief(&[], &[], &[], &told, days(1));
        assert_eq!(unread.items, told.items);
        let (text, again) = brief(&[decision("d1", "Which store?")], &lists, &waiting, &unread, days(2));
        assert_eq!(text, format!("**Nothing new needs you.**\n2 things listed before still wait.\n{MORE}"));
        assert_eq!(again.items.len(), 3);
        let (text, _) = brief(&[decision("d1", "Which store, then?")], &lists, &[], &told, days(1));
        assert_eq!(text, format!("**Needs you**\n- app: Which store, then?\n{MORE}"));
        // Finished once more, it is news.
        let (text, _) = brief(&[], &[list("completed", "docs", "2026-12-27T20:00:00Z")], &[], &told, days(1));
        assert!(text.contains("- app: Work on docs\n"), "{text}");
        let (_, empty) = brief(&[], &[], &[], &told, days(8));
        assert!(empty.items.is_empty());
        // Kept across a restart.
        let home = std::env::temp_dir().join(format!("gruntas-oc06-told-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        told.save(&home).unwrap();
        assert_eq!(Told::load(&home), told);
        let _ = std::fs::remove_dir_all(&home);
    }
}
