//! The daily brief as the chat gets it: at most `MOST` characters, made
//! here from what the machines say rather than cut from the brief the
//! assistant wrote, which stays whole in the notebook (`gruntas brief`).
//!
//! What needs the person comes first (the open decisions, the lists that
//! failed, the sessions whose agent reports it waits on them), then the
//! lists that finished, then how to ask for more. An item an earlier one
//! listed, and that is as it was, is only counted; one that did not fit is
//! counted too, and listed by the next. What was listed is kept in `FILE`,
//! in gruntas's home, by each item's name and how it stood (`Told`), once
//! the message is queued. After the assistant moves to another machine,
//! that machine's first brief lists what is open again.

use super::chat;
use crate::assistant::OpenDecision;
use crate::daemon::registry::write_private_synced;
use gruntas_client::host_command::{Change, ListEvent};
use gruntas_client::lists::{clean, DecisionState};
use gruntas_client::status::TaskState;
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
/// How far back the first one looks: as long as a change log goes.
const FIRST: SignedDuration = SignedDuration::from_hours(24);
/// How the message ends: where the whole of it is.
pub const MORE: &str = "For more, send \"brief me\" here, or run gruntas brief on a terminal.";

/// What the briefs in the chat listed, and up to when they looked.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Told {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Each item listed that still stands, by its name: how it stood.
    #[serde(default)]
    pub items: BTreeMap<String, String>,
}

impl Told {
    /// What `home` holds; nothing listed when it holds none that reads.
    pub fn load(home: &Path) -> Told {
        std::fs::read(home.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        write_private_synced(home, FILE, &serde_json::to_vec(self).map_err(std::io::Error::other)?)
    }

    /// Since when a brief at `now` asks the machines for their changes: a
    /// day back, so a session waiting since before the last brief is known
    /// to wait still.
    pub fn since(now: Timestamp) -> Timestamp {
        now - FIRST
    }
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

/// The last a session said: when, its state, its summary and its project.
type Said<'a> = (&'a str, TaskState, Option<&'a str>, Option<&'a str>);

/// What needs the person, then what finished, of the open `decisions` and
/// the machines' `changes` (each machine's oldest first).
fn items(decisions: &[OpenDecision], changes: &[Change]) -> (Vec<Item>, Vec<Item>) {
    let mut needs: Vec<Item> = Vec::new();
    for d in decisions.iter().map(|d| &d.decision).filter(|d| d.state == DecisionState::Open) {
        needs.push(Item { name: format!("decision:{}", d.id), stands: gruntas_client::assistant::fingerprint(d), line: line(chat::project_name(&d.project), &d.question) });
    }
    // The last thing each list and each session said.
    let mut lists: BTreeMap<(&str, &str), (&str, ListEvent, &str)> = BTreeMap::new();
    let mut sessions: BTreeMap<&str, Said<'_>> = BTreeMap::new();
    for c in changes {
        if let Some(l) = c.list.as_ref().filter(|l| matches!(l.event, ListEvent::ListFinished | ListEvent::ListFailed)) {
            let last = lists.entry((&l.project, &l.key)).or_insert((&c.at, l.event, &l.title));
            if c.at.as_str() >= last.0 {
                *last = (&c.at, l.event, &l.title);
            }
        }
        if let Some(state) = c.state {
            let last = sessions.entry(&c.session).or_insert((&c.at, state, None, None));
            if c.at.as_str() >= last.0 {
                *last = (&c.at, state, c.summary.as_deref().or(last.2), c.project.as_deref().or(last.3));
            }
        }
    }
    let mut finished = Vec::new();
    for ((project, key), (_, event, title)) in lists {
        let failed = event == ListEvent::ListFailed;
        let text = if failed { format!("{title} failed") } else { title.to_string() };
        let item = Item { name: format!("list:{project}\u{0}{key}"), stands: if failed { "failed" } else { "finished" }.into(), line: line(chat::project_name(project), &text) };
        if failed { needs.push(item) } else { finished.push(item) }
    }
    for (session, (_, state, summary, project)) in sessions {
        // One that said nothing is a prompt that rang, or none.
        let Some(summary) = summary.filter(|s| state == TaskState::InputRequired && !clean(s).is_empty()) else { continue };
        let project = project.filter(|p| *p != gruntas_client::project::NOT_A_REPO).and_then(chat::project_name);
        needs.push(Item { name: format!("session:{session}"), stands: clean(summary), line: line(project, summary) });
    }
    (needs, finished)
}

/// The brief at `now` for the chat, and what is listed once it goes.
pub fn message(decisions: &[OpenDecision], changes: &[Change], told: &Told, now: Timestamp) -> (String, Told) {
    let (needs, finished) = items(decisions, changes);
    let mut next = Told { at: Some(now.to_string()), items: BTreeMap::new() };
    let mut old = 0;
    let mut news = |items: Vec<Item>, waits: bool| -> Vec<Item> {
        items
            .into_iter()
            .filter(|i| {
                let listed = told.items.get(&i.name) == Some(&i.stands);
                if listed {
                    next.items.insert(i.name.clone(), i.stands.clone());
                    old += usize::from(waits);
                }
                !listed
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
            next.items.insert(i.name, i.stands);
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
    use gruntas_client::host_command::ListChange;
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

    fn list(event: ListEvent, key: &str, at: &str) -> Change {
        Change { session: "s".into(), at: at.into(), state: None, summary: None, list: Some(ListChange { event, project: "github.com/acme/app".into(), key: key.into(), title: format!("Work on {key}"), decision: None }), project: None, upgrade: None }
    }

    fn session(id: &str, state: TaskState, summary: Option<&str>, at: &str) -> Change {
        Change { session: id.into(), at: at.into(), state: Some(state), summary: summary.map(str::to_string), list: None, project: Some("github.com/acme/site".into()), upgrade: None }
    }

    const NOW: &str = "2026-12-27T08:30:00Z";

    /// What needs the person first, then what finished, then how to ask
    /// for more; a session that went back to work, or that waits on a
    /// prompt nobody described, is not listed.
    #[test]
    fn oc06_the_chat_brief_says_what_needs_you_then_what_finished_then_how_to_ask() {
        let changes = [
            list(ListEvent::ListFinished, "docs", "2026-12-27T01:00:00Z"),
            // A second machine's copy, of a daemon before the owner's rule.
            list(ListEvent::ListFinished, "docs", "2026-12-27T01:00:01Z"),
            list(ListEvent::ListFailed, "deploy", "2026-12-27T02:00:00Z"),
            session("s1", TaskState::InputRequired, Some("Needs the 1Password unlock"), "2026-12-27T03:00:00Z"),
            session("s2", TaskState::InputRequired, Some("Asked once"), "2026-12-27T03:00:00Z"),
            session("s2", TaskState::Working, None, "2026-12-27T03:10:00Z"),
            session("s3", TaskState::InputRequired, None, "2026-12-27T03:00:00Z"),
        ];
        let (text, told) = message(&[decision("d1", "Which store?")], &changes, &Told::default(), t(NOW));
        assert_eq!(text, format!("**Needs you**\n- app: Which store?\n- app: Work on deploy failed\n- site: Needs the 1Password unlock\n**Finished**\n- app: Work on docs\n{MORE}"));
        assert_eq!(told.items.len(), 4);
    }

    /// However much there is, it stays within 600 characters with its
    /// label, needs first; what did not fit is counted, and listed next.
    #[test]
    fn oc06_the_chat_brief_is_at_most_600_characters_and_lists_the_rest_next() {
        let long = "é".repeat(300);
        let decisions: Vec<OpenDecision> = (0..40).map(|i| decision(&format!("d{i:02}"), &format!("{i:02} {long}"))).collect();
        let changes: Vec<Change> = (0..1200).map(|i| list(ListEvent::ListFinished, &format!("l{i:04}"), "2026-12-27T01:00:00Z")).collect();
        let mut told = Told::default();
        let mut shown = std::collections::BTreeSet::new();
        for day in 0..20 {
            let (text, next) = message(&decisions, &changes, &told, t(NOW));
            let label = gruntas_client::chat::Label { machine: "m".repeat(gruntas_client::ring::MAX_MACHINE_NAME), project: None, session: None, kind: "Brief".into() };
            assert!(text.chars().count() + label.line().chars().count() < MOST, "day {day}: {} characters\n{text}", text.chars().count());
            assert!(text.ends_with(MORE), "{text}");
            for l in text.lines().filter(|l| l.starts_with("- app: ") && l.contains('é')) {
                assert!(shown.insert(l.to_string()), "listed twice: {l}");
            }
            told = next;
        }
        assert_eq!(shown.len(), 40, "every decision was listed, once");
        for n in 0..20 {
            let (text, _) = message(&decisions[..n], &changes[..n], &Told::default(), t(NOW));
            assert!(text.chars().count() <= MOST - LABEL, "{n}: {text}");
        }
    }

    /// An item listed before and unchanged is only counted; one that
    /// changed is listed again; one gone is forgotten.
    #[test]
    fn oc06_an_item_listed_before_and_unchanged_is_not_listed_again() {
        let changes = [list(ListEvent::ListFinished, "docs", "2026-12-27T01:00:00Z"), session("s1", TaskState::InputRequired, Some("Needs the key"), "2026-12-27T03:00:00Z")];
        let (_, told) = message(&[decision("d1", "Which store?")], &changes, &Told::default(), t(NOW));
        let (text, again) = message(&[decision("d1", "Which store?")], &changes, &told, t(NOW));
        assert_eq!(text, format!("**Nothing new needs you.**\n2 things listed before still wait.\n{MORE}"));
        assert_eq!(again.items, told.items);
        let (text, _) = message(&[decision("d1", "Which store, then?")], &changes[..1], &told, t(NOW));
        assert_eq!(text, format!("**Needs you**\n- app: Which store, then?\n{MORE}"));
        let (_, empty) = message(&[], &[], &told, t(NOW));
        assert!(empty.items.is_empty());
        // Kept across a restart.
        let home = std::env::temp_dir().join(format!("gruntas-oc06-told-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        told.save(&home).unwrap();
        assert_eq!(Told::load(&home), told);
        let _ = std::fs::remove_dir_all(&home);
    }
}
