//! The assistant's segment of the status line the gruntas plugin draws
//! under every prompt (the assistant's spec, D15): `N waiting on you · M
//! answered by rules`, and `paused` or the lists failed when so. N is the
//! open decisions across the machines in the designation's reach, M the rule answers since
//! the last brief, the failures the lists failed since then, all from the
//! notebook's status counts (`Notebook::counts`).
//!
//! No draw makes a network call: every machine's daemon reads both records
//! at its presence refresh, when their revisions changed
//! (`sync::records::Keeper`), and keeps the segment in `FILE` in its own
//! directory, beside the steer inboxes (`sync::god::inbox::DIR`), stamped
//! with when it was kept: written when it changed and at least every
//! `FRESH`; the plugin reads that file with no process spawned, and draws
//! nothing from one older than `STALE` (a daemon that stopped). With the
//! assistant off, or no notebook read yet, there is no file.
//!
//! A brief starts the counts again (`super::keep`). Between briefs,
//! `changed` takes them forward from list changes: the designated daemon
//! (`sync::designated`) calls it with every list change it collects (not
//! only those that start a run, `sync::triggers::Triggers::take_seen`), and
//! writes the result through `Keeper::update_notebook`.

use gruntas_client::assistant::designation::pause_lifted;
use gruntas_client::assistant::{AssistantRecord, Notebook};
use gruntas_client::host_command::{Change, ListEvent};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The segment's file, in the daemon's directory.
pub const FILE: &str = "assistant-status.json";
/// How often the file is written again while nothing changes.
pub const FRESH: SignedDuration = SignedDuration::from_mins(1);
/// How old a file the plugin still draws (its `STALE_MS`): a daemon that
/// stopped leaves one that soon reads as nothing.
pub const STALE: SignedDuration = SignedDuration::from_mins(5);

/// How the plugin draws the segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tone {
    /// Nothing waits on the person.
    Dim,
    Plain,
    /// Paused by a cap.
    Warning,
    /// A list failed.
    Error,
}

/// The segment, as `FILE` holds it with `at`, when it was kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub text: String,
    pub tone: Tone,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    text: String,
    tone: Tone,
    at: String,
}

/// The counts after `changes`, collected from the person's machines: a
/// decision opened is one more waiting, one answered one fewer (a decision
/// withdrawn is counted out at the next brief), a list failed one more
/// failure since the brief.
pub fn changed(n: &mut Notebook, changes: &[Change]) {
    for l in changes.iter().filter_map(|c| c.list.as_ref()) {
        let c = &mut n.counts;
        match l.event {
            ListEvent::DecisionOpened => c.open_decisions = c.open_decisions.saturating_add(1),
            ListEvent::DecisionAnswered => c.open_decisions = c.open_decisions.saturating_sub(1),
            ListEvent::ListFailed => c.failed_lists = c.failed_lists.saturating_add(1),
            _ => {}
        }
    }
}

/// The segment for the assistant record and the notebook as this machine
/// accepted them: none while the assistant is off or before its notebook
/// was read. A pause `gruntas assistant resume` lifted is not shown.
pub fn segment(record: Option<&AssistantRecord>, notebook: Option<&Notebook>) -> Option<Segment> {
    let record = record.filter(|r| r.current().is_some())?;
    let n = notebook?;
    let c = &n.counts;
    let mut text = format!(
        "{} waiting on you · {} answered by rules",
        c.open_decisions, c.rule_answers
    );
    let mut tone = if c.open_decisions > 0 {
        Tone::Plain
    } else {
        Tone::Dim
    };
    if c.failed_lists > 0 {
        text += &format!(
            " · {} {} failed",
            c.failed_lists,
            if c.failed_lists == 1 { "list" } else { "lists" }
        );
        tone = Tone::Error;
    }
    if n.pause.as_ref().is_some_and(|p| !pause_lifted(p, record)) {
        text += " · paused";
        if tone != Tone::Error {
            tone = Tone::Warning;
        }
    }
    Some(Segment { text, tone })
}

/// `segment` kept in `dir`'s `FILE` at `now`: written when it changed or
/// was kept `FRESH` ago, removed when there is none. A failure is the next
/// refresh's to try again.
pub fn keep(dir: &Path, segment: Option<&Segment>, now: Timestamp) {
    let path = dir.join(FILE);
    let Some(s) = segment else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let held = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Kept>(&b).ok());
    let fresh = |k: &Kept| {
        k.at.parse::<Timestamp>()
            .is_ok_and(|at| at <= now && now.duration_since(at) < FRESH)
    };
    if held.is_some_and(|k| k.text == s.text && k.tone == s.tone && fresh(&k)) {
        return;
    }
    let Ok(json) = serde_json::to_vec(&Kept {
        text: s.text.clone(),
        tone: s.tone,
        at: now.to_string(),
    }) else {
        return;
    };
    let _ = crate::daemon::registry::write_private(dir, FILE, &json);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::assistant::{Designation, Pause, PauseReason, StatusCounts};

    fn on() -> AssistantRecord {
        let d = Designation {
            device: "aa".into(),
            account: "claude:work".into(),
            harness: None,
            epoch: 1,
            previous: None,
            reach: Vec::new(),
            lease_start: "2026-11-20T00:00:00Z".into(),
            brief: "08:30".into(),
        };
        AssistantRecord {
            epoch: 1,
            designation: Some(d),
            ..AssistantRecord::default()
        }
    }

    fn counted(open: u32, rules: u32, failed: u32) -> Notebook {
        Notebook {
            counts: StatusCounts {
                open_decisions: open,
                rule_answers: rules,
                failed_lists: failed,
                at: None,
            },
            ..Notebook::default()
        }
    }

    #[test]
    fn the_segment_counts_and_says_paused_and_failures() {
        let r = on();
        let s = segment(Some(&r), Some(&counted(3, 4, 0))).unwrap();
        assert_eq!(
            (s.text.as_str(), s.tone),
            ("3 waiting on you · 4 answered by rules", Tone::Plain)
        );
        assert_eq!(
            segment(Some(&r), Some(&counted(0, 0, 0))).unwrap().tone,
            Tone::Dim
        );
        let failed = segment(Some(&r), Some(&counted(1, 0, 2))).unwrap();
        assert_eq!(
            (failed.text.as_str(), failed.tone),
            (
                "1 waiting on you · 0 answered by rules · 2 lists failed",
                Tone::Error
            )
        );

        let mut paused = counted(2, 50, 0);
        paused.pause = Some(Pause {
            reason: PauseReason::RuleAnswers,
            since: "2026-11-29T10:00:00Z".into(),
        });
        let s = segment(Some(&r), Some(&paused)).unwrap();
        assert_eq!(
            (s.text.as_str(), s.tone),
            (
                "2 waiting on you · 50 answered by rules · paused",
                Tone::Warning
            )
        );
        let resumed = AssistantRecord {
            resumed_at: Some("2026-11-29T10:05:00Z".into()),
            ..r.clone()
        };
        assert!(
            !segment(Some(&resumed), Some(&paused))
                .unwrap()
                .text
                .contains("paused"),
            "a resume lifts it"
        );

        assert_eq!(
            segment(
                Some(&AssistantRecord {
                    epoch: 2,
                    ..r.clone()
                }),
                Some(&paused)
            ),
            None,
            "off"
        );
        assert_eq!(segment(Some(&r), None), None, "no notebook yet");
        assert_eq!(segment(None, Some(&paused)), None);
    }

    #[test]
    fn changes_keep_the_counts_between_briefs() {
        use gruntas_client::host_command::ListChange;
        let change = |event| Change {
            session: "s".into(),
            at: "2026-11-29T09:00:00Z".into(),
            state: None,
            summary: None,
            list: Some(ListChange {
                event,
                project: "p".into(),
                key: "k".into(),
                title: "t".into(),
                decision: None,
            }),
            project: None,
            upgrade: None,
        };
        let mut n = counted(1, 0, 0);
        changed(
            &mut n,
            &[
                change(ListEvent::DecisionOpened),
                change(ListEvent::DecisionOpened),
                change(ListEvent::DecisionAnswered),
                change(ListEvent::ListFailed),
                change(ListEvent::ListFinished),
            ],
        );
        assert_eq!((n.counts.open_decisions, n.counts.failed_lists), (2, 1));
        changed(
            &mut n,
            &[
                change(ListEvent::DecisionAnswered),
                change(ListEvent::DecisionAnswered),
                change(ListEvent::DecisionAnswered),
            ],
        );
        assert_eq!(n.counts.open_decisions, 0, "never below none");
    }

    #[test]
    fn the_file_is_written_when_it_changes_or_ages_and_removed_with_no_segment() {
        let dir =
            std::env::temp_dir().join(format!("gruntas-assistant-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Segment {
            text: "1 waiting on you · 0 answered by rules".into(),
            tone: Tone::Plain,
        };
        let t0: Timestamp = "2026-11-29T09:00:00Z".parse().unwrap();
        keep(&dir, Some(&s), t0);
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            r#"{"text":"1 waiting on you · 0 answered by rules","tone":"plain","at":"2026-11-29T09:00:00Z"}"#
        );
        keep(&dir, Some(&s), t0 + SignedDuration::from_secs(30));
        assert!(
            std::fs::read_to_string(dir.join(FILE))
                .unwrap()
                .contains("09:00:00Z"),
            "unchanged and fresh: not written"
        );
        keep(&dir, Some(&s), t0 + FRESH);
        assert!(
            std::fs::read_to_string(dir.join(FILE))
                .unwrap()
                .contains("09:01:00Z"),
            "written again once it ages"
        );
        keep(&dir, None, t0);
        assert!(!dir.join(FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
