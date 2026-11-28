//! The lists and decisions this machine owns (lists-and-decisions spec,
//! D2–D6, R-LIST-3): the daemon is their single writer, and keeps them in
//! `lists.json` beside `status.json`, written as it is
//! (`registry::write_private`), so they outlive a restart. They are not on
//! the status board, and the registry gets no record of them.
//!
//! At most `MAX_UNFINISHED_LISTS` unfinished lists and `MAX_TASKS` tasks a
//! list, each refusal naming the cap. A finished list is kept, with its
//! decisions, for `FINISHED_KEPT_SECONDS` after it finished, and doesn't
//! count toward the cap; past that it is dropped as the store is next
//! loaded or written. A file that does not read is set aside as
//! `lists.json.unreadable` and the store started over, rather than
//! overwritten.
//!
//! Who may write is the caller's to check before it calls (the holder and
//! the sessions it started, D3); the store holds the records to D11 and
//! their shapes to D2–D5.

use gruntas_client::lists::{self, Decision, DecisionState, Holder, List, ListState, NewDecision, NewTask, Refusal};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "lists.json";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    lists: Vec<List>,
    #[serde(default)]
    decisions: Vec<Decision>,
}

impl Store {
    /// The store kept in `dir`, its finished lists past their days dropped.
    pub fn load(dir: &Path, now: jiff::Timestamp) -> Store {
        let path = dir.join(FILE);
        let mut store = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                eprintln!("gruntas: {} does not read ({e}); it is kept as {FILE}.unreadable and the lists start over", path.display());
                let _ = std::fs::rename(&path, dir.join(format!("{FILE}.unreadable")));
                Store::default()
            }),
            Err(_) => Store::default(),
        };
        store.prune(now);
        store
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        super::registry::write_private(dir, FILE, &json)
    }

    pub fn lists(&self) -> &[List] {
        &self.lists
    }

    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    pub fn list(&self, project: &str, key: &str) -> Option<&List> {
        self.lists.iter().find(|l| l.project == project && l.key == key)
    }

    fn list_mut(&mut self, project: &str, key: &str) -> Result<&mut List, Refusal> {
        self.lists.iter_mut().find(|l| l.project == project && l.key == key).ok_or_else(|| Refusal::UnknownList(key.to_string()))
    }

    pub fn decision(&self, id: &str) -> Option<&Decision> {
        self.decisions.iter().find(|d| d.id == id)
    }

    /// Finished lists older than `FINISHED_KEPT_SECONDS` dropped, with
    /// their decisions.
    pub fn prune(&mut self, now: jiff::Timestamp) {
        let expired = |l: &List| {
            l.state.is_finished()
                && l.finished_at.as_deref().and_then(|f| f.parse::<jiff::Timestamp>().ok()).is_some_and(|f| now.duration_since(f).as_secs() >= lists::FINISHED_KEPT_SECONDS)
        };
        let gone: Vec<(String, String)> = self.lists.iter().filter(|l| expired(l)).map(|l| (l.project.clone(), l.key.clone())).collect();
        self.lists.retain(|l| !expired(l));
        self.decisions.retain(|d| !gone.iter().any(|(p, k)| d.project == *p && d.list == *k));
    }

    /// The list `project`/`key` created, or, already here, taken over by
    /// `holder` (D2): its title and reference replaced, `tasks` merged in
    /// by id. A new list past `MAX_UNFINISHED_LISTS` unfinished ones, or a
    /// list past `MAX_TASKS`, is refused naming the cap.
    #[allow(clippy::too_many_arguments)]
    pub fn put(&mut self, project: &str, key: &str, title: &str, reference: Option<&str>, tasks: Vec<NewTask>, holder: &str, now: jiff::Timestamp) -> Result<&List, Refusal> {
        self.prune(now);
        let (project, key) = (lists::required("the project", project, lists::MAX_NOTE)?, lists::required("the list's key", key, lists::MAX_NAME)?);
        let title = lists::required("the list's title", title, lists::MAX_TITLE)?;
        let reference = reference.map(|r| lists::capped("the list's reference", r, lists::MAX_NOTE)).transpose()?.filter(|r| !r.is_empty());
        let at = now.to_string();
        let holder = Holder { session: holder.to_string(), health: None, last_activity: None };
        let i = match self.lists.iter().position(|l| l.project == project && l.key == key) {
            Some(i) => {
                let l = &mut self.lists[i];
                lists::merge_tasks(&mut l.tasks, tasks)?;
                (l.title, l.reference, l.holder, l.updated_at) = (title, reference, holder, at);
                i
            }
            None => {
                let unfinished = self.lists.iter().filter(|l| !l.state.is_finished()).count();
                if unfinished >= lists::MAX_UNFINISHED_LISTS {
                    return Err(Refusal::Cap { what: format!("this machine's unfinished lists ({unfinished})"), most: lists::MAX_UNFINISHED_LISTS });
                }
                let mut l = List { project, key, title, reference, state: ListState::Working, holder, pr: None, tasks: Vec::new(), created_at: at.clone(), updated_at: at, finished_at: None };
                lists::merge_tasks(&mut l.tasks, tasks)?;
                self.lists.push(l);
                self.lists.len() - 1
            }
        };
        Ok(&self.lists[i])
    }

    /// The list's state set by its agent (D3). `waiting` is gruntas's to
    /// show, never set. Finishing it withdraws its open and answered
    /// decisions (D5) and starts its 7 days; an unfinished one again counts
    /// toward the cap.
    pub fn set_state(&mut self, project: &str, key: &str, state: ListState, now: jiff::Timestamp) -> Result<&List, Refusal> {
        if state == ListState::Waiting {
            return Err(Refusal::Invalid("waiting is what gruntas shows while a decision is open and no task is working; set working, completed, failed or canceled".into()));
        }
        let unfinished = self.lists.iter().filter(|l| !l.state.is_finished()).count();
        let at = now.to_string();
        let l = self.list_mut(project, key)?;
        if l.state.is_finished() && !state.is_finished() && unfinished >= lists::MAX_UNFINISHED_LISTS {
            return Err(Refusal::Cap { what: format!("this machine's unfinished lists ({unfinished})"), most: lists::MAX_UNFINISHED_LISTS });
        }
        l.finished_at = match (l.state.is_finished(), state.is_finished()) {
            (_, false) => None,
            (true, true) => l.finished_at.take(),
            (false, true) => Some(at.clone()),
        };
        (l.state, l.updated_at) = (state, at.clone());
        if state.is_finished() {
            for d in self.decisions.iter_mut().filter(|d| d.project == project && d.list == key && matches!(d.state, DecisionState::Open | DecisionState::Answered)) {
                (d.state, d.resolved_at) = (DecisionState::Withdrawn, Some(at.clone()));
            }
        }
        self.list(project, key).ok_or_else(|| Refusal::UnknownList(key.to_string()))
    }

    /// A decision opened on the list `project`/`key` by `opened_by` (D4,
    /// R-DEC-1), its id from `mint`: held to D11, its options `a`…`f`, the
    /// tasks it blocks set `blocked`. Asked again with a key already on
    /// the list, the decision that has it, unchanged.
    pub fn ask(&mut self, project: &str, key: &str, new: NewDecision, opened_by: &str, now: jiff::Timestamp, mint: impl FnOnce() -> String) -> Result<&Decision, Refusal> {
        let list = self.list(project, key).ok_or_else(|| Refusal::UnknownList(key.to_string()))?;
        let decision_key = lists::clean(&new.key);
        if let Some(i) = self.decisions.iter().position(|d| d.project == project && d.list == key && d.key == decision_key) {
            return Ok(&self.decisions[i]);
        }
        let d = new.into_decision(mint(), list, opened_by, &now.to_string())?;
        let l = self.list_mut(project, key)?;
        for t in l.tasks.iter_mut().filter(|t| d.blocks.contains(&t.id)) {
            (t.state, t.decision) = (lists::ListTaskState::Blocked, Some(d.id.clone()));
        }
        l.updated_at = now.to_string();
        self.decisions.push(d);
        Ok(self.decisions.last().expect("just pushed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::lists::{ListTaskState, MAX_TASKS, MAX_UNFINISHED_LISTS};

    const PROJECT: &str = "github.com/acme/app";
    const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000000a1";

    fn t0() -> jiff::Timestamp {
        "2026-11-28T10:00:00Z".parse().unwrap()
    }

    fn task(id: &str, deps: &[&str]) -> NewTask {
        NewTask { id: id.into(), title: format!("build {id}"), depends_on: deps.iter().map(|d| d.to_string()).collect(), estimate_minutes: Some(30), ..NewTask::default() }
    }

    fn ask(key: &str, options: &[&str]) -> NewDecision {
        NewDecision { key: key.into(), question: "Which store?".into(), options: options.iter().map(|o| o.to_string()).collect(), ..NewDecision::default() }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-lists-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mint() -> String {
        "0190f3c2-0000-4000-8000-0000000000d1".into()
    }

    /// R-LIST-3: lists, their tasks and their decisions survive a restart
    /// of the daemon: what one wrote, the next reads.
    #[test]
    fn ld01_the_store_survives_a_daemon_restart() {
        let dir = scratch("restart");
        let mut s = Store::load(&dir, t0());
        s.put(PROJECT, "integration/lists", "Lists and decisions", Some("https://example.com/t/1"), vec![task("LD01", &[]), task("LD02", &["LD01"])], HOLDER, t0()).unwrap();
        s.ask(PROJECT, "integration/lists", NewDecision { blocks: vec!["LD02".into()], ..ask("store", &["json", "sqlite"]) }, HOLDER, t0(), mint).unwrap();
        s.save(&dir).unwrap();
        let again = Store::load(&dir, t0());
        assert_eq!(again, s);
        let l = again.list(PROJECT, "integration/lists").unwrap();
        assert_eq!(l.task("LD02").unwrap().state, ListTaskState::Blocked);
        assert_eq!(l.task("LD02").unwrap().decision.as_deref(), Some(mint().as_str()));
        assert_eq!(l.shown_state(again.decisions()), ListState::Waiting);
        // A file that does not read is set aside, never overwritten.
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        assert_eq!(Store::load(&dir, t0()), Store::default());
        assert_eq!(std::fs::read(dir.join(format!("{FILE}.unreadable"))).unwrap(), b"{not json");
    }

    /// R-LIST-3: at most 32 unfinished lists and 200 tasks a list, each
    /// refusal naming the cap; a finished list makes room.
    #[test]
    fn ld01_the_store_holds_lists_and_tasks_to_their_caps() {
        let mut s = Store::default();
        for i in 0..MAX_UNFINISHED_LISTS {
            s.put(PROJECT, &format!("k{i}"), "t", None, vec![], HOLDER, t0()).unwrap();
        }
        let over = s.put(PROJECT, "one-more", "t", None, vec![], HOLDER, t0()).unwrap_err();
        assert_eq!(over.code(), "over_cap");
        assert_eq!(over.to_string(), "this machine's unfinished lists (32) is over its cap of 32");
        s.set_state(PROJECT, "k0", ListState::Completed, t0()).unwrap();
        s.put(PROJECT, "one-more", "t", None, vec![], HOLDER, t0()).unwrap();
        // Reopening a finished list counts it again.
        assert_eq!(s.set_state(PROJECT, "k0", ListState::Working, t0()).unwrap_err().code(), "over_cap");

        let many: Vec<NewTask> = (0..=MAX_TASKS).map(|i| task(&format!("t{i}"), &[])).collect();
        let over = s.put(PROJECT, "k1", "t", None, many.clone(), HOLDER, t0()).unwrap_err();
        assert_eq!(over.to_string(), "the list's tasks (201) is over its cap of 200");
        s.put(PROJECT, "k1", "t", None, many[..MAX_TASKS].to_vec(), HOLDER, t0()).unwrap();
        // Merged by id: a given one updates, a new one past the cap is refused.
        s.put(PROJECT, "k1", "t", None, vec![NewTask { title: "renamed".into(), ..task("t0", &[]) }], HOLDER, t0()).unwrap();
        assert_eq!(s.list(PROJECT, "k1").unwrap().tasks.len(), MAX_TASKS);
        assert_eq!(s.list(PROJECT, "k1").unwrap().task("t0").unwrap().title, "renamed");
        assert_eq!(s.put(PROJECT, "k1", "t", None, vec![task("t-new", &[])], HOLDER, t0()).unwrap_err().code(), "over_cap");
        // An unknown dependency and a cycle are refused naming which.
        assert_eq!(s.put(PROJECT, "k2", "t", None, vec![task("a", &["zz"])], HOLDER, t0()).unwrap_err(), Refusal::UnknownTask("zz".into()));
        let cycle = s.put(PROJECT, "k2", "t", None, vec![task("a", &["b"]), task("b", &["c"]), task("c", &["a"])], HOLDER, t0()).unwrap_err();
        assert_eq!(cycle, Refusal::Cycle(vec!["a".into(), "b".into(), "c".into(), "a".into()]));
        assert_eq!(cycle.code(), "dependency_cycle");
    }

    /// R-LIST-3, D5, D13: a finished list is kept 7 days with its
    /// decisions, which finishing it withdrew, then dropped with them.
    #[test]
    fn ld01_finished_lists_are_dropped_after_seven_days() {
        let dir = scratch("retention");
        let mut s = Store::default();
        s.put(PROJECT, "done", "t", None, vec![task("a", &[])], HOLDER, t0()).unwrap();
        s.put(PROJECT, "open", "t", None, vec![], HOLDER, t0()).unwrap();
        s.ask(PROJECT, "done", ask("q", &["yes", "no"]), HOLDER, t0(), mint).unwrap();
        s.set_state(PROJECT, "done", ListState::Completed, t0()).unwrap();
        assert_eq!(s.decision(&mint()).unwrap().state, DecisionState::Withdrawn);
        s.save(&dir).unwrap();
        let day = |d: i64| t0().checked_add(jiff::SignedDuration::from_hours(24 * d)).unwrap();
        assert!(Store::load(&dir, day(7) - jiff::SignedDuration::from_secs(1)).list(PROJECT, "done").is_some());
        let later = Store::load(&dir, day(7));
        assert!(later.list(PROJECT, "done").is_none());
        assert!(later.decision(&mint()).is_none());
        // An unfinished list stays, however old.
        assert!(Store::load(&dir, day(70)).list(PROJECT, "open").is_some());
        // Waiting is gruntas's to show, never the agent's to set.
        assert_eq!(s.set_state(PROJECT, "open", ListState::Waiting, t0()).unwrap_err().code(), "bad_arguments");
    }

    /// R-DEC-1, D11: a decision's text over its cap is refused naming the
    /// cap, control characters are removed, options get `a`…`f` in order,
    /// and asking again with the same key returns the same decision.
    #[test]
    fn ld01_a_decision_is_held_to_its_caps_and_gets_its_option_ids() {
        let mut s = Store::default();
        s.put(PROJECT, "k", "t", None, vec![task("a", &[])], HOLDER, t0()).unwrap();
        let refused = |n: NewDecision| s.clone().ask(PROJECT, "k", n, HOLDER, t0(), mint).unwrap_err();
        let q = |n: usize| "q".repeat(n);
        assert_eq!(refused(NewDecision { question: q(301), ..ask("k1", &["x", "y"]) }).to_string(), "the question (301 characters) is over its cap of 300");
        assert_eq!(refused(NewDecision { context: Some(q(1001)), ..ask("k1", &["x", "y"]) }).to_string(), "the context (1001 characters) is over its cap of 1000");
        assert_eq!(refused(ask("k1", &[&q(81), "y"])).to_string(), "option a (81 characters) is over its cap of 80");
        assert_eq!(refused(ask("k1", &["1", "2", "3", "4", "5", "6", "7"])).to_string(), "the options (7) is over its cap of 6");
        assert_eq!(refused(ask("k1", &["only"])).code(), "bad_arguments");
        assert_eq!(refused(NewDecision { evidence: (0..9).map(|i| format!("art_{i}")).collect(), ..ask("k1", &["x", "y"]) }).code(), "over_cap");
        assert_eq!(refused(NewDecision { evidence: vec!["https://gruntas.com/a/art_1?k=secret".into()], ..ask("k1", &["x", "y"]) }).code(), "bad_arguments");
        assert_eq!(refused(NewDecision { blocks: vec!["nope".into()], ..ask("k1", &["x", "y"]) }), Refusal::UnknownTask("nope".into()));
        assert_eq!(refused(NewDecision { recommendation: Some(lists::Recommendation { option: "c".into(), why: "w".into() }), ..ask("k1", &["x", "y"]) }).code(), "bad_arguments");

        let d = s
            .ask(PROJECT, "k", NewDecision { question: "Ship\u{1b}[31m it?\nNow".into(), context: Some("\u{7}ctx\u{0}".into()), ..ask("k1", &["json", "sqlite", "both"]) }, HOLDER, t0(), mint)
            .unwrap()
            .clone();
        assert_eq!(d.question, "Ship[31m it? Now");
        assert_eq!(d.context.as_deref(), Some("ctx"));
        assert_eq!(d.options.iter().map(|o| (o.id.as_str(), o.label.as_str())).collect::<Vec<_>>(), [("a", "json"), ("b", "sqlite"), ("c", "both")]);
        assert_eq!(d.state, DecisionState::Open);
        let again = s.ask(PROJECT, "k", ask("k1", &["other", "labels"]), HOLDER, t0(), || unreachable!("no new id")).unwrap();
        assert_eq!(*again, d);
        assert_eq!(s.decisions().len(), 1);
        assert_eq!(s.ask(PROJECT, "nope", ask("k2", &["x", "y"]), HOLDER, t0(), mint).unwrap_err().code(), "unknown_list");
    }
}
