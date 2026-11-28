//! The lists and decisions this machine owns (lists-and-decisions spec,
//! D2–D6, R-LIST-3): the daemon is their single writer, and keeps them in
//! `lists.json` beside `status.json`, so they outlive a restart. They are not on
//! the status board, and the registry gets no record of them.
//!
//! At most `MAX_UNFINISHED_LISTS` unfinished lists and `MAX_TASKS` tasks a
//! list, each refusal naming the cap. A finished list is kept, with its
//! decisions, for `FINISHED_KEPT_SECONDS` after it finished, and doesn't
//! count toward the cap; past that it is dropped (`prune`), as the store
//! loads and before each change; a reader that holds the store a while
//! prunes before it reads. Each write reaches the disk before it is in
//! place (`registry::write_private_synced`). A file that does not parse is
//! set aside as `lists.json.<time>.unreadable` and the store started over;
//! one that can't be read at all is an error, so it is never overwritten.
//!
//! Who may write is the caller's to check before it calls (the holder and
//! the sessions it started, D3); the store holds the records to D11 and
//! their shapes to D2–D5.

use gruntas_client::lists::{self, Answer, Answerer, Choice, Decision, DecisionState, Holder, List, ListState, NewDecision, NewTask, Refusal};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "lists.json";
/// Held while a change is made (`Store::update`).
pub const LOCK: &str = "lists.lock";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    lists: Vec<List>,
    #[serde(default)]
    decisions: Vec<Decision>,
}

/// A list as a session creates or claims it (R-LIST-1). On a claim, a
/// `reference` left out keeps the list's, one given empty clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claim {
    pub title: String,
    pub reference: Option<String>,
    pub tasks: Vec<NewTask>,
    /// The claiming session, the new holder.
    pub holder: String,
    /// The session that started it, if one did.
    pub started_by: Option<String>,
}

impl Store {
    /// The store kept in `dir`, its finished lists past their days dropped:
    /// empty when there is none yet.
    pub fn load(dir: &Path, now: jiff::Timestamp) -> std::io::Result<Store> {
        let path = dir.join(FILE);
        let mut store = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(store) => store,
                Err(e) => {
                    // Set aside before starting over, or it is an error: the
                    // next save would overwrite it.
                    let aside = format!("{FILE}.{}.unreadable", now.as_second());
                    std::fs::rename(&path, dir.join(&aside))?;
                    eprintln!("gruntas: {} does not read ({e}); it is kept as {aside} and the lists start over", path.display());
                    Store::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(e) => return Err(e),
        };
        store.prune(now);
        Ok(store)
    }

    /// Only `update` saves, under the lock, so no change is lost to another.
    fn save(&self, dir: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        super::registry::write_private_synced(dir, FILE, &json)
    }

    /// `change` made to the store kept in `dir`, one change at a time
    /// whichever thread or process on this machine makes it: `LOCK` held
    /// from the load to the save, and the store saved only when `change`
    /// is not refused.
    pub fn update<T>(dir: &Path, now: jiff::Timestamp, change: impl FnOnce(&mut Store) -> Result<T, Refusal>) -> std::io::Result<Result<T, Refusal>> {
        use std::os::unix::fs::OpenOptionsExt;
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(LOCK))?;
        lock.lock()?;
        let mut store = Store::load(dir, now)?;
        let changed = change(&mut store);
        if changed.is_ok() {
            store.save(dir)?;
        }
        Ok(changed)
    }

    /// `choice` given to the decision `id` by `by` (D8): the first answer
    /// wins. The same answer again (the same option, or the same text once
    /// cleaned) is the decision as it stands; a different one is refused
    /// `already_answered`, naming the answer that won; a decision withdrawn
    /// unanswered is refused as closed. Who may answer is the caller's to
    /// check first (D9).
    pub fn answer(&mut self, id: &str, choice: &Choice, by: Answerer, now: jiff::Timestamp) -> Result<&Decision, Refusal> {
        self.prune(now);
        let d = self.decisions.iter_mut().find(|d| d.id == id).ok_or_else(|| Refusal::UnknownDecision(lists::clean(id)))?;
        let choice = choice.cleaned(&d.options)?;
        match &d.answer {
            Some(won) if won.choice == choice => return Ok(d),
            Some(won) => return Err(Refusal::AlreadyAnswered { answer: won.choice.clone() }),
            None if d.state != DecisionState::Open => return Err(Refusal::Closed { state: d.state, asked_again: d.asked_again.clone() }),
            None => {}
        }
        (d.answer, d.state) = (Some(Answer { choice, by, at: now.to_string() }), DecisionState::Answered);
        Ok(d)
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

    fn unfinished(&self) -> usize {
        self.lists.iter().filter(|l| !l.state.is_finished()).count()
    }

    /// A refusal when one more unfinished list would be over the cap.
    fn room(&self) -> Result<(), Refusal> {
        let n = self.unfinished();
        if n >= lists::MAX_UNFINISHED_LISTS {
            return Err(Refusal::Cap { what: format!("this machine's unfinished lists ({})", n + 1), most: lists::MAX_UNFINISHED_LISTS });
        }
        Ok(())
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
    /// the claim's holder (D2): its title replaced, its reference where
    /// given, the claim's tasks merged in by id. A finished list claimed
    /// again is working again. A list past `MAX_UNFINISHED_LISTS`
    /// unfinished ones, or past `MAX_TASKS`, is refused naming the cap.
    pub fn put(&mut self, project: &str, key: &str, claim: Claim, now: jiff::Timestamp) -> Result<&List, Refusal> {
        self.prune(now);
        let (project, key) = (name("the project", project, lists::MAX_NOTE)?, name("the list's key", key, lists::MAX_NAME)?);
        let title = lists::required("the list's title", &claim.title, lists::MAX_TITLE)?;
        let reference = claim.reference.as_deref().map(|r| lists::capped("the list's reference", r, lists::MAX_NOTE)).transpose()?;
        let at = now.to_string();
        let holder = Holder { session: claim.holder, started_by: claim.started_by, since: at.clone(), health: None, last_activity: None };
        let i = match self.lists.iter().position(|l| l.project == project && l.key == key) {
            Some(i) => {
                if self.lists[i].state.is_finished() {
                    self.room()?;
                }
                let l = &mut self.lists[i];
                lists::merge_tasks(&mut l.tasks, claim.tasks)?;
                if let Some(r) = reference {
                    l.reference = Some(r).filter(|r| !r.is_empty());
                }
                if l.state.is_finished() {
                    (l.state, l.finished_at) = (ListState::Working, None);
                }
                (l.title, l.holder, l.updated_at) = (title, holder, at);
                i
            }
            None => {
                self.room()?;
                let reference = reference.filter(|r| !r.is_empty());
                let mut l = List { project, key, title, reference, state: ListState::Working, holder, pr: None, tasks: Vec::new(), created_at: at.clone(), updated_at: at, finished_at: None };
                lists::merge_tasks(&mut l.tasks, claim.tasks)?;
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
        self.prune(now);
        if state == ListState::Waiting {
            return Err(Refusal::Invalid("waiting is what gruntas shows while a decision is open and no task is working; set working, completed, failed or canceled".into()));
        }
        let reopening = self.list(project, key).ok_or_else(|| Refusal::UnknownList(key.to_string()))?.state.is_finished() && !state.is_finished();
        if reopening {
            self.room()?;
        }
        let at = now.to_string();
        let l = self.list_mut(project, key)?;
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
    /// the list, the decision that has it, unchanged. A finished list takes
    /// none.
    pub fn ask(&mut self, project: &str, key: &str, new: NewDecision, opened_by: &str, now: jiff::Timestamp, mint: impl FnOnce() -> String) -> Result<&Decision, Refusal> {
        self.prune(now);
        let list = self.list(project, key).ok_or_else(|| Refusal::UnknownList(key.to_string()))?;
        let decision_key = lists::clean(&new.key);
        if let Some(i) = self.decisions.iter().position(|d| d.project == project && d.list == key && d.key == decision_key) {
            return Ok(&self.decisions[i]);
        }
        if list.state.is_finished() {
            return Err(Refusal::Invalid(format!("the list {:?} is finished: it takes no new decisions", list.key)));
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

/// A list's project or key as given, refused when cleaning would change
/// it: it is looked up as given, so `ab ` or `a\u{200b}b` never reaches the
/// list `ab` past its holder's check.
fn name(what: &str, s: &str, most: usize) -> Result<String, Refusal> {
    let kept = lists::required(what, s, most)?;
    if kept != s {
        return Err(Refusal::Invalid(format!("{what} {:?} has spaces at its ends or characters gruntas doesn't keep", s)));
    }
    Ok(kept)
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
        NewTask { id: id.into(), title: format!("build {id}"), depends_on: Some(deps.iter().map(|d| d.to_string()).collect()), estimate_minutes: Some(30), ..NewTask::default() }
    }

    fn claim(tasks: Vec<NewTask>) -> Claim {
        Claim { title: "t".into(), tasks, holder: HOLDER.into(), ..Claim::default() }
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
        let mut s = Store::load(&dir, t0()).unwrap();
        s.put(PROJECT, "integration/lists", Claim { title: "Lists and decisions".into(), reference: Some("https://example.com/t/1".into()), ..claim(vec![task("LD01", &[]), task("LD02", &["LD01"])]) }, t0()).unwrap();
        s.ask(PROJECT, "integration/lists", NewDecision { blocks: vec!["LD02".into()], ..ask("store", &["json", "sqlite"]) }, HOLDER, t0(), mint).unwrap();
        s.save(&dir).unwrap();
        let again = Store::load(&dir, t0()).unwrap();
        assert_eq!(again, s);
        let l = again.list(PROJECT, "integration/lists").unwrap();
        assert_eq!(l.task("LD02").unwrap().state, ListTaskState::Blocked);
        assert_eq!(l.task("LD02").unwrap().decision.as_deref(), Some(mint().as_str()));
        assert_eq!(l.shown_state(again.decisions()), ListState::Waiting);
        // A file that does not read is set aside, never overwritten.
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        assert_eq!(Store::load(&dir, t0()).unwrap(), Store::default());
        assert_eq!(std::fs::read(dir.join(format!("{FILE}.{}.unreadable", t0().as_second()))).unwrap(), b"{not json");
    }

    /// D2: a key is taken as given, so one that cleaning would change never
    /// claims the list it would clean to past its holder's check.
    #[test]
    fn ld01_a_key_cleaning_would_change_is_refused() {
        let mut s = Store::default();
        s.put(PROJECT, "ab", claim(vec![]), t0()).unwrap();
        for key in ["ab ", "a\u{200b}b", "a\u{e0041}b"] {
            assert_eq!(s.put(PROJECT, key, Claim { holder: "0190f3c2-0000-7000-8000-0000000000ff".into(), ..claim(vec![]) }, t0()).unwrap_err().code(), "bad_arguments", "{key:?}");
        }
        assert_eq!(s.list(PROJECT, "ab").unwrap().holder.session, HOLDER);
        assert_eq!(s.lists().len(), 1);
    }

    /// R-LIST-3: at most 32 unfinished lists and 200 tasks a list, each
    /// refusal naming the cap; a finished list makes room.
    #[test]
    fn ld01_the_store_holds_lists_and_tasks_to_their_caps() {
        let mut s = Store::default();
        for i in 0..MAX_UNFINISHED_LISTS {
            s.put(PROJECT, &format!("k{i}"), claim(vec![]), t0()).unwrap();
        }
        let over = s.put(PROJECT, "one-more", claim(vec![]), t0()).unwrap_err();
        assert_eq!(over.code(), "over_cap");
        assert_eq!(over.to_string(), "this machine's unfinished lists (33) is over its cap of 32");
        s.set_state(PROJECT, "k0", ListState::Completed, t0()).unwrap();
        s.put(PROJECT, "one-more", claim(vec![]), t0()).unwrap();
        // Reopening a finished list counts it again.
        assert_eq!(s.set_state(PROJECT, "k0", ListState::Working, t0()).unwrap_err().code(), "over_cap");

        let many: Vec<NewTask> = (0..=MAX_TASKS).map(|i| task(&format!("t{i}"), &[])).collect();
        let over = s.put(PROJECT, "k1", claim(many.clone()), t0()).unwrap_err();
        assert_eq!(over.to_string(), "the list's tasks (201) is over its cap of 200");
        s.put(PROJECT, "k1", claim(many[..MAX_TASKS].to_vec()), t0()).unwrap();
        // Merged by id: a given one updates, a new one past the cap is refused.
        s.put(PROJECT, "k1", claim(vec![NewTask { title: "renamed".into(), ..task("t0", &[]) }]), t0()).unwrap();
        assert_eq!(s.list(PROJECT, "k1").unwrap().tasks.len(), MAX_TASKS);
        assert_eq!(s.list(PROJECT, "k1").unwrap().task("t0").unwrap().title, "renamed");
        assert_eq!(s.put(PROJECT, "k1", claim(vec![task("t-new", &[])]), t0()).unwrap_err().code(), "over_cap");
        // An unknown dependency and a cycle are refused naming which.
        assert_eq!(s.put(PROJECT, "k2", claim(vec![task("a", &["zz"])]), t0()).unwrap_err(), Refusal::UnknownTask("zz".into()));
        let cycle = s.put(PROJECT, "k2", claim(vec![task("a", &["b"]), task("b", &["c"]), task("c", &["a"])]), t0()).unwrap_err();
        assert_eq!(cycle, Refusal::Cycle(vec!["a".into(), "b".into(), "c".into(), "a".into()]));
        assert_eq!(cycle.code(), "dependency_cycle");
    }

    /// R-LIST-3, D5, D13: a finished list is kept 7 days with its
    /// decisions, which finishing it withdrew, then dropped with them.
    #[test]
    fn ld01_finished_lists_are_dropped_after_seven_days() {
        let dir = scratch("retention");
        let mut s = Store::default();
        s.put(PROJECT, "done", claim(vec![task("a", &[])]), t0()).unwrap();
        s.put(PROJECT, "open", claim(vec![]), t0()).unwrap();
        s.ask(PROJECT, "done", ask("q", &["yes", "no"]), HOLDER, t0(), mint).unwrap();
        s.set_state(PROJECT, "done", ListState::Completed, t0()).unwrap();
        assert_eq!(s.decision(&mint()).unwrap().state, DecisionState::Withdrawn);
        s.save(&dir).unwrap();
        let day = |d: i64| t0().checked_add(jiff::SignedDuration::from_hours(24 * d)).unwrap();
        assert!(Store::load(&dir, day(7) - jiff::SignedDuration::from_secs(1)).unwrap().list(PROJECT, "done").is_some());
        let later = Store::load(&dir, day(7)).unwrap();
        assert!(later.list(PROJECT, "done").is_none());
        assert!(later.decision(&mint()).is_none());
        // An unfinished list stays, however old.
        assert!(Store::load(&dir, day(70)).unwrap().list(PROJECT, "open").is_some());
        // Waiting is gruntas's to show, never the agent's to set.
        assert_eq!(s.set_state(PROJECT, "open", ListState::Waiting, t0()).unwrap_err().code(), "bad_arguments");
    }

    /// R-DEC-1, D11: a decision's text over its cap is refused naming the
    /// cap, control characters are removed, options get `a`…`f` in order,
    /// and asking again with the same key returns the same decision.
    #[test]
    fn ld01_a_decision_is_held_to_its_caps_and_gets_its_option_ids() {
        let mut s = Store::default();
        s.put(PROJECT, "k", claim(vec![task("a", &[])]), t0()).unwrap();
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

    /// D2: claiming a key takes the list over, merging tasks by id and
    /// keeping what the claim leaves out; a finished list claimed again is
    /// working again, and takes no new decision while finished.
    #[test]
    fn ld01_a_claim_merges_by_id_and_keeps_what_it_leaves_out() {
        let mut s = Store::default();
        let first = vec![NewTask { reference: Some("https://example.com/a".into()), ..task("a", &[]) }, task("b", &["a"])];
        s.put(PROJECT, "k", Claim { reference: Some("https://example.com/list".into()), ..claim(first) }, t0()).unwrap();
        let later = t0().checked_add(jiff::SignedDuration::from_hours(1)).unwrap();
        let next = Claim { holder: "next".into(), started_by: Some(HOLDER.into()), ..claim(vec![NewTask { id: "b".into(), title: "b again".into(), ..NewTask::default() }, task("c", &[])]) };
        let l = s.put(PROJECT, "k", next, later).unwrap();
        assert_eq!(l.reference.as_deref(), Some("https://example.com/list"));
        assert_eq!(l.tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        let b = l.task("b").unwrap();
        assert_eq!((b.title.as_str(), b.depends_on.as_slice(), b.estimate_minutes), ("b again", &["a".to_string()][..], Some(30)));
        assert_eq!(l.task("a").unwrap().reference.as_deref(), Some("https://example.com/a"));
        assert_eq!((l.holder.session.as_str(), l.holder.started_by.as_deref(), l.holder.since.as_str()), ("next", Some(HOLDER), later.to_string().as_str()));
        // A reference given empty clears it.
        assert_eq!(s.put(PROJECT, "k", Claim { reference: Some(" ".into()), ..claim(vec![]) }, later).unwrap().reference, None);

        s.ask(PROJECT, "k", ask("q", &["x", "y"]), HOLDER, t0(), mint).unwrap();
        s.set_state(PROJECT, "k", ListState::Completed, later).unwrap();
        assert_eq!(s.ask(PROJECT, "k", ask("q2", &["x", "y"]), HOLDER, later, mint).unwrap_err().code(), "bad_arguments");
        assert_eq!(s.ask(PROJECT, "k", ask("q", &["x", "y"]), HOLDER, later, mint).unwrap().state, DecisionState::Withdrawn);
        let l = s.put(PROJECT, "k", claim(vec![]), later).unwrap();
        assert_eq!((l.state, l.finished_at.as_deref()), (ListState::Working, None));
    }
}
