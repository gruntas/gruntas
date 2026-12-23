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
//! set aside as `lists.json.<time>.<pid>.unreadable` and the store started
//! over; one that can't be read at all, or can't be set aside, is an
//! error, so it is never overwritten. A reader (`Store::read`) never sets
//! anything aside: that is the writer's.
//!
//! Each change is loaded, checked and saved whole through `Store::update`.
//! Who may write is `Caller`'s to
//! say (the holder and the sessions it started, D3; a claim's live holder,
//! D2); the store holds the records to D11 and their shapes to D2–D5.
//! `page` is what a `lists` answers, this machine's or another's (R-LIST-4).
//! A session's own decision calls — asking, listing and resolving — come
//! as `lists` frames on the daemon's socket, answered by `local` (the
//! daemon holds a call that waits for an answer itself, reading the store
//! until one lands).

use gruntas_client::host_command::ListsQuery;
use gruntas_client::lists::{
    self, Answer, Answerer, Choice, Decision, DecisionState, Holder, List, ListState, ListSummary,
    ListTaskState, ListsPage, NewDecision, NewTask, Refusal, TaskPage,
};
use gruntas_client::permission;
use gruntas_client::protocol::{OriginKind, OriginRole};
use gruntas_client::status::Health;
use gruntas_client::store::fold::ListRecord;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "lists.json";
/// Held while a change is made (`Store::update`).
pub const LOCK: &str = "lists.lock";

/// A list the unfinished-lists cap does not count: a session's
/// permissions list (the Telegram spec, D12) or its rename decisions or
/// held questions (the Direction spec, D14), kept outside any project
/// (machine names D10).
fn uncapped(project: &str, key: &str) -> bool {
    key.starts_with(permission::LIST_PREFIX)
        || (project == gruntas_client::project::NOT_A_REPO
            && (key.starts_with(crate::sync::renames::LIST_PREFIX)
                || key.starts_with(crate::sync::questions::LIST_PREFIX)
                || key == crate::sync::task_trust::LIST))
}

/// Why an agent may not name a list `key`: its prefix is gruntas's own,
/// for the permission prompts and questions it holds, or the rename
/// decisions it asks.
fn reserved(key: &str) -> Option<String> {
    let own = |prefix: &str, what: &str| {
        key.starts_with(prefix).then(|| {
            format!("list keys starting {prefix:?} are gruntas's own, for {what}: name another")
        })
    };
    own(permission::LIST_PREFIX, "the permission prompts it holds")
        .or_else(|| {
            own(
                crate::sync::renames::LIST_PREFIX,
                "the changes to machine names it asks the person about",
            )
        })
        .or_else(|| {
            own(
                crate::sync::task_trust::LIST,
                "the trust it asks the person for, for delegated tasks",
            )
        })
        .or_else(|| {
            own(
                crate::sync::questions::LIST_PREFIX,
                "the questions its started sessions ask",
            )
        })
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    lists: Vec<List>,
    #[serde(default)]
    decisions: Vec<Decision>,
    /// The approvals spent on a permission prompt's Allow (the Telegram
    /// spec, D12), by signature: each is taken once. The newest
    /// `SPENT_KEPT` are kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spent: Vec<String>,
}

/// The spent approvals kept (`Store::spend`).
const SPENT_KEPT: usize = 4096;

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

/// One task's progress as its agent reports it (R-LIST-2): each field
/// left out is kept; a pull request, note or evidence given empty clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskUpdate {
    pub state: Option<ListTaskState>,
    pub pr: Option<String>,
    pub note: Option<String>,
    pub evidence: Option<Vec<String>>,
}

impl Store {
    /// The store kept in `dir`, its finished lists past their days dropped:
    /// empty when there is none yet. One that does not parse is set aside
    /// and the store starts over; one that can't be read, or can't be set
    /// aside, is an error, so the next save never overwrites it.
    pub fn load(dir: &Path, now: jiff::Timestamp) -> std::io::Result<Store> {
        let path = dir.join(FILE);
        let mut store = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(store) => store,
                Err(e) => {
                    let aside = format!(
                        "{FILE}.{}.{}.unreadable",
                        now.as_second(),
                        std::process::id()
                    );
                    std::fs::rename(&path, dir.join(&aside)).map_err(|r| {
                        std::io::Error::new(
                            r.kind(),
                            format!(
                                "{} does not read ({e}) and can't be set aside as {aside}: {r}",
                                path.display()
                            ),
                        )
                    })?;
                    eprintln!(
                        "gruntas: {} does not read ({e}); it is kept as {aside} and the lists start over",
                        path.display()
                    );
                    Store::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(e) => return Err(e),
        };
        store.prune(now);
        Ok(store)
    }

    /// The store kept in `dir` as a reader sees it, the daemon's or another
    /// process's: nothing set aside, a file that does not parse an error.
    pub fn read(dir: &Path, now: jiff::Timestamp) -> std::io::Result<Store> {
        let mut store: Store = match std::fs::read(dir.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("{FILE} does not read: {e}"),
                )
            })?,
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
    pub fn update<T>(
        dir: &Path,
        now: jiff::Timestamp,
        change: impl FnOnce(&mut Store) -> Result<T, Refusal>,
    ) -> std::io::Result<Result<T, Refusal>> {
        use std::os::unix::fs::OpenOptionsExt;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(dir.join(LOCK))?;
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
    ///
    /// One exception (the assistant's D10): a person's answer (person
    /// origin, no role) replaces an answer under a rule (role `assistant`)
    /// until the holder applies it, the rule answer's choice kept as
    /// `replaced`, the decision answered still, for the holder to apply the
    /// new one. Once applied, it is refused `already_applied`. An agent's
    /// answer never replaces one, nor does a person's replace a person's.
    /// The person giving the rule's own answer changes nothing: it stays
    /// the rule's, still the person's to replace until applied.
    pub fn answer(
        &mut self,
        id: &str,
        choice: &Choice,
        by: Answerer,
        now: jiff::Timestamp,
    ) -> Result<&Decision, Refusal> {
        self.prune(now);
        let d = self
            .decisions
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| Refusal::UnknownDecision(lists::clean(id)))?;
        let choice = choice.cleaned(&d.options)?;
        let person = by.kind == OriginKind::Person && by.role.is_none();
        // A grouping proposal (projects D17): a person's alone, never a
        // rule's or an agent's, since a yes changes a project.
        if d.group.is_some() && !person {
            return Err(Refusal::NotPermitted {
                why: "only a person answers a proposal to group repos into one project".into(),
            });
        }
        // A change to the machine names an agent asked for (the machine
        // names spec, D10): a person's alone, since a yes renames a machine.
        if d.kind.as_deref() == Some(crate::sync::renames::KIND) && !person {
            return Err(Refusal::NotPermitted {
                why: "only a person allows an agent's change to your machines' names".into(),
            });
        }
        // Trust for delegated tasks (FL21): a person's alone, since a yes
        // runs what a repository configures.
        if d.kind.as_deref() == Some(crate::sync::task_trust::KIND) && !person {
            return Err(Refusal::NotPermitted {
                why: "only a person trusts a repository's files for delegated tasks".into(),
            });
        }
        // A permission prompt (the Telegram spec, D12): a person's, and one
        // of its two options.
        if d.permission.is_some() {
            if !person {
                return Err(Refusal::PersonOnly);
            }
            if matches!(choice, Choice::Text(_)) {
                return Err(Refusal::Invalid(
                    "a permission prompt is answered Allow once or Deny, never in words".into(),
                ));
            }
        }
        let mut replaced = None;
        match &d.answer {
            Some(won) if won.choice == choice => return Ok(d),
            Some(won) if person && won.by.role == Some(OriginRole::Assistant) => match d.state {
                DecisionState::Answered => replaced = Some(won.choice.clone()),
                DecisionState::Applied => {
                    return Err(Refusal::AlreadyApplied {
                        answer: won.choice.clone(),
                    });
                }
                _ => {
                    return Err(Refusal::Closed {
                        state: d.state,
                        asked_again: d.asked_again.clone(),
                    });
                }
            },
            Some(won) => {
                return Err(Refusal::AlreadyAnswered {
                    answer: won.choice.clone(),
                });
            }
            None if d.state != DecisionState::Open => {
                return Err(Refusal::Closed {
                    state: d.state,
                    asked_again: d.asked_again.clone(),
                });
            }
            None => {}
        }
        (d.answer, d.state) = (
            Some(Answer {
                choice,
                by,
                at: now.to_string(),
                replaced,
            }),
            DecisionState::Answered,
        );
        Ok(d)
    }

    /// The unfinished lists filed under the local project `from` moved to
    /// `to`, with their decisions, as the repository gained an origin
    /// (projects D6); one whose key `to` already has stays. How many moved.
    pub fn adopt_local(&mut self, from: &str, to: &str) -> usize {
        let taken: std::collections::HashSet<String> = self
            .lists
            .iter()
            .filter(|l| l.project == to)
            .map(|l| l.key.clone())
            .collect();
        let mut moved = std::collections::HashSet::new();
        for l in self
            .lists
            .iter_mut()
            .filter(|l| l.project == from && !l.state.is_finished() && !taken.contains(&l.key))
        {
            l.project = to.to_string();
            moved.insert(l.key.clone());
        }
        for d in self
            .decisions
            .iter_mut()
            .filter(|d| d.project == from && moved.contains(&d.list))
        {
            d.project = to.to_string();
        }
        moved.len()
    }

    /// Every list, and its decisions, of a project `of` says yes to: what
    /// a machine holds of a shared project it no longer reads, dropped
    /// (the projects spec, R-PRJ-25).
    pub fn forget(&mut self, of: impl Fn(&str) -> bool) {
        self.lists.retain(|l| !of(&l.project));
        self.decisions.retain(|d| !of(&d.project));
    }

    pub fn lists(&self) -> &[List] {
        &self.lists
    }

    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    pub fn list(&self, project: &str, key: &str) -> Option<&List> {
        self.lists
            .iter()
            .find(|l| l.project == project && l.key == key)
    }

    fn list_mut(&mut self, project: &str, key: &str) -> Result<&mut List, Refusal> {
        self.lists
            .iter_mut()
            .find(|l| l.project == project && l.key == key)
            .ok_or_else(|| Refusal::UnknownList(key.to_string()))
    }

    pub fn decision(&self, id: &str) -> Option<&Decision> {
        self.decisions.iter().find(|d| d.id == id)
    }

    /// The unfinished lists of `project` the cap counts: not the
    /// per-session permissions lists (the Telegram spec, D12), nor a
    /// session's rename decisions (machine names D10).
    fn unfinished(&self, project: &str) -> usize {
        self.lists
            .iter()
            .filter(|l| {
                l.project == project && !l.state.is_finished() && !uncapped(&l.project, &l.key)
            })
            .count()
    }

    /// A refusal when one more unfinished list in `project` would be over
    /// the cap (R-CST-4: a project's, counted over the store's lists the
    /// change put here).
    fn room(&self, project: &str) -> Result<(), Refusal> {
        let n = self.unfinished(project);
        if n >= lists::MAX_UNFINISHED_LISTS {
            return Err(Refusal::Cap {
                what: format!("this project's unfinished lists ({})", n + 1),
                most: lists::MAX_UNFINISHED_LISTS,
            });
        }
        Ok(())
    }

    /// The store's lists `records` put here over what this machine held of
    /// them, each with its decisions (central state D17: `lists.json` is
    /// the store's cache); those finished past their days dropped.
    pub fn adopt<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a ListRecord>,
        now: jiff::Timestamp,
    ) {
        for r in records {
            let (project, key) = (&r.list.project, &r.list.key);
            self.lists
                .retain(|l| !(l.project == *project && l.key == *key));
            self.decisions
                .retain(|d| !(d.project == *project && d.list == *key));
            self.lists.push(r.list.clone());
            self.decisions.extend(r.decisions.iter().cloned());
        }
        self.prune(now);
    }

    /// Each list of `project` as the store keeps it, by key: the list and
    /// its decisions, no rulings (those are the store's own). A session's
    /// permissions list stays this machine's (the Telegram spec, D12;
    /// central state D2: approvals stay live, off the store).
    pub fn records(&self, project: &str) -> std::collections::BTreeMap<String, ListRecord> {
        self.lists
            .iter()
            .filter(|l| l.project == project && !l.key.starts_with(permission::LIST_PREFIX))
            .map(|l| {
                (
                    l.key.clone(),
                    ListRecord {
                        list: l.clone(),
                        decisions: self
                            .decisions
                            .iter()
                            .filter(|d| d.project == project && d.list == l.key)
                            .cloned()
                            .collect(),
                        rulings: Vec::new(),
                    },
                )
            })
            .collect()
    }

    /// Finished lists older than `FINISHED_KEPT_SECONDS` dropped, with
    /// their decisions.
    pub fn prune(&mut self, now: jiff::Timestamp) {
        let expired = |l: &List| {
            l.state.is_finished()
                && l.finished_at
                    .as_deref()
                    .and_then(|f| f.parse::<jiff::Timestamp>().ok())
                    .is_some_and(|f| {
                        now.duration_since(f).as_secs() >= lists::FINISHED_KEPT_SECONDS
                    })
        };
        let gone: Vec<(String, String)> = self
            .lists
            .iter()
            .filter(|l| expired(l))
            .map(|l| (l.project.clone(), l.key.clone()))
            .collect();
        self.lists.retain(|l| !expired(l));
        self.decisions
            .retain(|d| !gone.iter().any(|(p, k)| d.project == *p && d.list == *k));
        // A held prompt whose hook is gone (killed, or given up on before
        // it held): withdrawn once Claude Code's own timeout for the hook
        // has passed, and its per-session list finished.
        let stale = |d: &Decision| {
            d.permission.is_some()
                && matches!(d.state, DecisionState::Open | DecisionState::Answered)
                && d.opened_at.parse::<jiff::Timestamp>().is_ok_and(|t| {
                    now.duration_since(t).as_secs() >= permission::HOOK_TIMEOUT_SECONDS
                })
        };
        let mut emptied = Vec::new();
        for d in self.decisions.iter_mut().filter(|d| stale(d)) {
            (d.state, d.resolved_at) = (DecisionState::Withdrawn, Some(now.to_string()));
            emptied.push((d.project.clone(), d.list.clone()));
        }
        for (project, key) in emptied {
            let open = self.decisions.iter().any(|o| {
                o.project == project
                    && o.list == key
                    && matches!(o.state, DecisionState::Open | DecisionState::Answered)
            });
            if let Some(l) = self
                .lists
                .iter_mut()
                .find(|l| {
                    l.project == project
                        && l.key == key
                        && key.starts_with(permission::LIST_PREFIX)
                        && !l.state.is_finished()
                })
                .filter(|_| !open)
            {
                (l.state, l.finished_at, l.updated_at) =
                    (ListState::Completed, Some(now.to_string()), now.to_string());
            }
        }
    }

    /// The list `project`/`key` created, or, already here, taken over by
    /// the claim's holder (D2): its title replaced, its reference where
    /// given, the claim's tasks merged in by id. A finished list claimed
    /// again is working again. A list past `MAX_UNFINISHED_LISTS`
    /// unfinished ones, or past `MAX_TASKS`, is refused naming the cap.
    pub fn put(
        &mut self,
        project: &str,
        key: &str,
        claim: Claim,
        now: jiff::Timestamp,
    ) -> Result<&List, Refusal> {
        self.prune(now);
        let (project, key) = (
            name("the project", project, lists::MAX_NOTE)?,
            name("the list's key", key, lists::MAX_NAME)?,
        );
        let title = lists::required("the list's title", &claim.title, lists::MAX_TITLE)?;
        let reference = claim
            .reference
            .as_deref()
            .map(|r| lists::capped("the list's reference", r, lists::MAX_NOTE))
            .transpose()?;
        let at = now.to_string();
        let holder = Holder {
            session: claim.holder,
            started_by: claim.started_by,
            since: at.clone(),
            health: None,
            last_activity: None,
        };
        let i = match self
            .lists
            .iter()
            .position(|l| l.project == project && l.key == key)
        {
            Some(i) => {
                if self.lists[i].state.is_finished() && !uncapped(&project, &key) {
                    self.room(&project)?;
                }
                let l = &mut self.lists[i];
                lists::merge_tasks(&mut l.tasks, claim.tasks)?;
                if let Some(r) = reference {
                    l.reference = Some(r).filter(|r| !r.is_empty());
                }
                if l.state.is_finished() {
                    (l.state, l.finished_at) = (ListState::Working, None);
                }
                let since = if l.holder.session == holder.session {
                    l.holder.since.clone()
                } else {
                    holder.since
                };
                (l.title, l.holder, l.updated_at) = (title, Holder { since, ..holder }, at);
                i
            }
            None => {
                if !uncapped(&project, &key) {
                    self.room(&project)?;
                }
                let reference = reference.filter(|r| !r.is_empty());
                let mut l = List {
                    project,
                    key,
                    title,
                    reference,
                    state: ListState::Working,
                    holder,
                    pr: None,
                    tasks: Vec::new(),
                    created_at: at.clone(),
                    updated_at: at,
                    finished_at: None,
                };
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
    pub fn set_state(
        &mut self,
        project: &str,
        key: &str,
        state: ListState,
        now: jiff::Timestamp,
    ) -> Result<&List, Refusal> {
        self.prune(now);
        if state == ListState::Waiting {
            return Err(Refusal::Invalid("waiting is what gruntas shows while a decision is open and no task is working; set working, completed, failed or canceled".into()));
        }
        let reopening = self
            .list(project, key)
            .ok_or_else(|| Refusal::UnknownList(key.to_string()))?
            .state
            .is_finished()
            && !state.is_finished();
        if reopening {
            self.room(project)?;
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
            for d in self.decisions.iter_mut().filter(|d| {
                d.project == project
                    && d.list == key
                    && matches!(d.state, DecisionState::Open | DecisionState::Answered)
            }) {
                (d.state, d.resolved_at) = (DecisionState::Withdrawn, Some(at.clone()));
            }
        }
        self.list(project, key)
            .ok_or_else(|| Refusal::UnknownList(key.to_string()))
    }

    /// The list's pull request set by its agent; given empty, cleared.
    pub fn set_pr(
        &mut self,
        project: &str,
        key: &str,
        pr: &str,
        now: jiff::Timestamp,
    ) -> Result<&List, Refusal> {
        let pr = link("the list's pull request", pr)?;
        let l = self.list_mut(project, key)?;
        (l.pr, l.updated_at) = (pr, now.to_string());
        Ok(l)
    }

    /// One task's progress (R-LIST-2), held to D11: an id not on the list
    /// is refused naming it. Its first move to `working` starts it; a move
    /// to `done`, `failed` or `dropped` finishes it, and a move back from
    /// those clears the finish.
    pub fn set_task(
        &mut self,
        project: &str,
        key: &str,
        id: &str,
        u: TaskUpdate,
        now: jiff::Timestamp,
    ) -> Result<&List, Refusal> {
        self.prune(now);
        let pr =
            u.pr.as_deref()
                .map(|p| link("a task's pull request", p))
                .transpose()?;
        let note = u
            .note
            .as_deref()
            .map(|n| lists::capped("a task's note", n, lists::MAX_NOTE))
            .transpose()?;
        let evidence = u.evidence.as_deref().map(lists::evidence).transpose()?;
        let at = now.to_string();
        let l = self.list_mut(project, key)?;
        let t = l
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| Refusal::UnknownTask(lists::clean(id)))?;
        if let Some(state) = u.state {
            let ends = matches!(
                state,
                ListTaskState::Done | ListTaskState::Failed | ListTaskState::Dropped
            );
            if state == ListTaskState::Working && t.started_at.is_none() {
                t.started_at = Some(at.clone());
            }
            t.finished_at = if ends {
                t.finished_at
                    .take()
                    .filter(|_| t.state == state)
                    .or_else(|| Some(at.clone()))
            } else {
                None
            };
            if state != ListTaskState::Blocked {
                t.decision = None;
            }
            t.state = state;
        }
        if let Some(pr) = pr {
            t.pr = pr;
        }
        if let Some(note) = note {
            t.note = Some(note).filter(|n| !n.is_empty());
        }
        if let Some(evidence) = evidence {
            t.evidence = evidence;
        }
        l.updated_at = at;
        Ok(l)
    }

    /// A decision opened on the list `project`/`key` by `opened_by` (D4,
    /// R-DEC-1), its id from `mint`: held to D11, its options `a`…`f`, the
    /// tasks it blocks set `blocked`. Asked again with a key already on
    /// the list, the decision that has it, unchanged. A finished list takes
    /// none.
    pub fn ask(
        &mut self,
        project: &str,
        key: &str,
        new: NewDecision,
        opened_by: &str,
        now: jiff::Timestamp,
        mint: impl FnOnce() -> String,
    ) -> Result<&Decision, Refusal> {
        self.prune(now);
        let list = self
            .list(project, key)
            .ok_or_else(|| Refusal::UnknownList(key.to_string()))?;
        let decision_key = lists::clean(&new.key);
        if let Some(i) = self
            .decisions
            .iter()
            .position(|d| d.project == project && d.list == key && d.key == decision_key)
        {
            return Ok(&self.decisions[i]);
        }
        if list.state.is_finished() {
            return Err(Refusal::Invalid(format!(
                "the list {:?} is finished: it takes no new decisions",
                list.key
            )));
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

    /// A Claude Code permission prompt held for the phone (the Telegram
    /// spec, D12): a decision of kind `permission` opened by `session` on a
    /// list it holds, else on its own `permissions/<session>` list in
    /// `project`, which the cap doesn't count. Its id from `mint`.
    pub fn hold(
        &mut self,
        session: &str,
        project: &str,
        prompt: permission::Prompt,
        now: jiff::Timestamp,
        mint: impl FnOnce() -> String,
    ) -> Result<&Decision, Refusal> {
        self.prune(now);
        let own = self
            .held_by(session)
            .map(|l| (l.project.clone(), l.key.clone()))
            .next();
        let (project, key) = match own {
            Some(at) => at,
            None => {
                let key = format!("{}{session}", permission::LIST_PREFIX);
                let claim = Claim {
                    title: "Permission prompts".into(),
                    reference: None,
                    tasks: Vec::new(),
                    holder: session.into(),
                    started_by: None,
                };
                let l = self.put(project, &key, claim, now)?;
                (l.project.clone(), l.key.clone())
            }
        };
        let id = mint();
        let new = NewDecision {
            key: format!("permission:{id}"),
            question: prompt.question(),
            options: permission::OPTIONS.map(String::from).to_vec(),
            ..NewDecision::default()
        };
        self.ask(&project, &key, new, session, now, || id.clone())?;
        let d = self
            .decisions
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| Refusal::UnknownDecision(id.clone()))?;
        (d.kind, d.permission) = (Some(permission::KIND.into()), Some(Box::new(prompt)));
        Ok(d)
    }

    /// A held prompt's decision closed (`outcome`), and its per-session
    /// list finished once nothing on it is open or answered.
    pub fn release(
        &mut self,
        id: &str,
        outcome: lists::Resolution,
        now: jiff::Timestamp,
    ) -> Result<(), Refusal> {
        let d = self.resolve(id, outcome, None, now)?.clone();
        let rest = self.decisions.iter().any(|o| {
            o.project == d.project
                && o.list == d.list
                && matches!(o.state, DecisionState::Open | DecisionState::Answered)
        });
        if d.list.starts_with(permission::LIST_PREFIX)
            && !rest
            && self
                .list(&d.project, &d.list)
                .is_some_and(|l| !l.state.is_finished())
        {
            self.set_state(&d.project, &d.list, ListState::Completed, now)?;
        }
        Ok(())
    }

    /// The open permission decisions `session` opened, those for the call
    /// `call` names (`permission::call_key`) or all, withdrawn: the
    /// session's own dialog answered them. Their ids.
    pub fn withdraw_held(
        &mut self,
        session: &str,
        call: Option<&str>,
        now: jiff::Timestamp,
    ) -> Vec<String> {
        let matches = |d: &Decision| {
            d.permission
                .as_deref()
                .is_some_and(|p| call.is_none_or(|c| p.call == c))
        };
        let ids: Vec<String> = self
            .decisions
            .iter()
            .filter(|d| matches(d) && d.opened_by == session && d.state == DecisionState::Open)
            .map(|d| d.id.clone())
            .collect();
        ids.into_iter()
            .filter(|id| self.release(id, lists::Resolution::Withdrawn, now).is_ok())
            .collect()
    }

    /// `signature`, an approval for a permission prompt's Allow, taken: a
    /// second time is refused, so one approval allows one prompt.
    pub fn spend(&mut self, signature: &str) -> Result<(), Refusal> {
        // One signature, however its hex is cased.
        let signature = signature.to_ascii_lowercase();
        if self.spent.contains(&signature) {
            return Err(Refusal::NotPermitted {
                why: "this approval was used already: each Allow is approved once".into(),
            });
        }
        self.spent.push(signature);
        let over = self.spent.len().saturating_sub(SPENT_KEPT);
        self.spent.drain(..over);
        Ok(())
    }

    /// The unfinished lists `session` holds.
    pub fn held_by<'a>(&'a self, session: &'a str) -> impl Iterator<Item = &'a List> + 'a {
        self.lists
            .iter()
            .filter(move |l| l.holder.session == session && !l.state.is_finished())
    }

    /// The decisions on `list` in `states`.
    fn on<'a>(
        &'a self,
        list: &'a List,
        states: &'a [DecisionState],
    ) -> impl Iterator<Item = &'a Decision> + 'a {
        self.decisions.iter().filter(move |d| {
            d.project == list.project && d.list == list.key && states.contains(&d.state)
        })
    }

    /// The answered decisions not yet applied on the lists `session` holds
    /// (D7): what its claim, its wait and its turn's end hand it.
    pub fn answered_for(&self, session: &str) -> Vec<Decision> {
        self.held_by(session)
            .flat_map(|l| self.on(l, &[DecisionState::Answered]))
            .filter(|d| d.permission.is_none())
            .cloned()
            .collect()
    }

    /// Whether `answered` (what a turn's end hands its session) holds a
    /// person's answer that replaced a rule answer and that `handed`, the
    /// replacements this session's turn ends were handed already, doesn't
    /// (the assistant's D10): a Stop-hook block for it counts as new even
    /// right after another. Each is handed once: `handed` becomes the
    /// replacements still waiting, so one applied is forgotten.
    pub fn renewed(
        handed: &mut std::collections::HashSet<(String, String)>,
        answered: &[Decision],
    ) -> bool {
        let waiting: std::collections::HashSet<(String, String)> = answered
            .iter()
            .filter_map(|d| {
                d.answer
                    .as_ref()
                    .filter(|a| a.replaced.is_some())
                    .map(|a| (d.id.clone(), a.at.clone()))
            })
            .collect();
        let new = !waiting.is_subset(handed);
        *handed = waiting;
        new
    }

    /// Whether `session` has a decision open on a list it holds (R-DEC-7).
    pub fn asking(&self, session: &str) -> bool {
        self.held_by(session)
            .any(|l| self.on(l, &[DecisionState::Open]).next().is_some())
    }

    /// The list by `key` that `caller` may write to (D3): its holder, or a
    /// session the holder started. It is the one in `project`, the
    /// caller's, as a list's change looks it up (`take`); a caller in no
    /// project finds the key's one list, if there is one.
    pub fn writable(
        &self,
        key: &str,
        caller: &Caller,
        project: Option<&str>,
    ) -> Result<&List, Refusal> {
        let named: Vec<&List> = self
            .lists
            .iter()
            .filter(|l| l.key == key && project.is_none_or(|p| l.project == p))
            .collect();
        let l = match named[..] {
            [] => return Err(Refusal::UnknownList(key.to_string())),
            [one] => one,
            _ => {
                return Err(Refusal::Invalid(format!(
                    "the key {key:?} names lists in more than one project, and this session is in none"
                )));
            }
        };
        caller.may_write(&l.holder)?;
        Ok(l)
    }

    /// The decision `id` closed by the holder (D5): applied once answered,
    /// withdrawn while open or answered, naming the decision that asks
    /// again when one does. Closing it again the same way changes nothing.
    pub fn resolve(
        &mut self,
        id: &str,
        outcome: lists::Resolution,
        asked_again: Option<&str>,
        now: jiff::Timestamp,
    ) -> Result<&Decision, Refusal> {
        self.prune(now);
        let again = asked_again.map(lists::clean).filter(|a| !a.is_empty());
        let d = self
            .decision(id)
            .ok_or_else(|| Refusal::UnknownDecision(lists::clean(id)))?;
        let takes_it = outcome == lists::Resolution::Withdrawn
            && matches!(d.state, DecisionState::Open | DecisionState::Answered);
        if let Some(a) = again.as_ref().filter(|_| takes_it)
            && (a == id
                || self
                    .decision(a)
                    .is_none_or(|o| (&o.project, &o.list) != (&d.project, &d.list)))
        {
            return Err(Refusal::Invalid(format!(
                "asked_again ({a:?}) must name another decision on the same list"
            )));
        }
        let d = self
            .decisions
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| Refusal::UnknownDecision(lists::clean(id)))?;
        let want = match outcome {
            lists::Resolution::Applied => DecisionState::Applied,
            lists::Resolution::Withdrawn => DecisionState::Withdrawn,
        };
        match (d.state, outcome) {
            (s, _) if s == want => {}
            (DecisionState::Open, lists::Resolution::Applied) => {
                return Err(Refusal::Invalid(
                    "the decision is not answered yet: wait for its answer, or withdraw it".into(),
                ));
            }
            (DecisionState::Applied | DecisionState::Withdrawn, _) => {
                return Err(Refusal::Closed {
                    state: d.state,
                    asked_again: d.asked_again.clone(),
                });
            }
            _ => {
                (d.state, d.resolved_at) = (want, Some(now.to_string()));
                if want == DecisionState::Withdrawn {
                    d.asked_again = again;
                }
            }
        }
        Ok(d)
    }
}

/// A grouping proposal `call` makes refused when the list's `project` or
/// the repo it names is part of a project shared in the workspace, or
/// whether either is can't be told (projects D17): a shared project's repos
/// are its admins' to change. Called before the store is locked, since
/// telling may open the workspace, whose reading takes that lock too.
pub fn refuse_shared(call: &lists::LocalCall, project: Option<&str>) -> Result<(), Refusal> {
    let lists::LocalCall::Ask { decision, .. } = call else {
        return Ok(());
    };
    let (Some(g), Some(project)) = (&decision.group, project) else {
        return Ok(());
    };
    let origin = gruntas_client::project::canonicalise_typed(g).unwrap_or_else(|| g.clone());
    if crate::sync::projects::shared_either(project, &origin) {
        return Err(Refusal::NotPermitted { why: "a shared project's repos are its admins' to change, never an agent's proposal, or this machine can't tell yet whether it is shared".into() });
    }
    Ok(())
}

/// A session's `LocalCall` on `store` (R-DEC-1, R-DEC-4), but a wait,
/// which the daemon holds: its reply. The caller saves the store
/// (`Store::update`).
/// `caller` is the calling session as the daemon knows it, `project` its
/// project (its repository's normalised origin), when it has one.
pub fn local(
    store: &mut Store,
    call: &lists::LocalCall,
    caller: &Caller,
    project: Option<&str>,
    now: jiff::Timestamp,
    mint: impl FnOnce() -> String,
) -> Result<lists::LocalReply, Refusal> {
    use lists::LocalCall;
    let one = |d: &Decision| lists::LocalReply {
        decision: Some(d.clone()),
        decisions: Vec::new(),
    };
    match call {
        LocalCall::Ask { list, decision, .. } => {
            let l = store.writable(list, caller, project)?;
            let (project, key) = (l.project.clone(), l.key.clone());
            if let Some(why) = reserved(&key) {
                return Err(Refusal::Invalid(why));
            }
            let mut decision = (**decision).clone();
            // A grouping proposal (projects D17): its repo by its
            // canonical origin, for a project that syncs and is the
            // person's own — never a shared one.
            if let Some(g) = &decision.group {
                let origin = gruntas_client::project::canonicalise_typed(g)
                    .filter(|o| gruntas_client::project::syncs(o) && o.contains('/'))
                    .ok_or_else(|| {
                        Refusal::Invalid(
                            "group names a repo by its origin, like github.com/acme/api".into(),
                        )
                    })?;
                if !gruntas_client::project::syncs(&project) {
                    return Err(Refusal::Invalid(
                        "this list's repo has no remote, so no other repo joins its project".into(),
                    ));
                }
                // A shared project's (D17) is refused before the store is
                // locked: telling one may open the workspace (`refuse_shared`).
                decision.group = Some(origin);
            }
            Ok(one(store.ask(
                &project,
                &key,
                decision,
                &caller.session,
                now,
                mint,
            )?))
        }
        LocalCall::Decisions { list, .. } => {
            let decisions = store
                .decisions
                .iter()
                .filter(|d| {
                    d.permission.is_none()
                        && matches!(d.state, DecisionState::Open | DecisionState::Answered)
                        && list.as_ref().is_none_or(|k| d.list == *k)
                })
                .cloned()
                .collect();
            Ok(lists::LocalReply {
                decision: None,
                decisions,
            })
        }
        LocalCall::Resolve {
            decision,
            outcome,
            asked_again,
            ..
        } => {
            let d = store
                .decision(decision)
                .ok_or_else(|| Refusal::UnknownDecision(lists::clean(decision)))?;
            if d.permission.is_some() {
                return Err(Refusal::Invalid(
                    "a permission prompt is gruntas's to close: its hook does, as the prompt ends"
                        .into(),
                ));
            }
            let l = store
                .list(&d.project, &d.list)
                .ok_or_else(|| Refusal::UnknownList(d.list.clone()))?;
            caller.may_write(&l.holder)?;
            Ok(one(store.resolve(
                decision,
                *outcome,
                asked_again.as_deref(),
                now,
            )?))
        }
    }
}

/// For a wait by `caller`: whether an answer not yet applied is on a list
/// it may write to (of key `list`, when given); none when there is no such
/// list, so nothing to wait for.
pub fn answered(store: &Store, caller: &Caller, list: Option<&str>) -> Option<bool> {
    let held: Vec<&List> = store
        .lists
        .iter()
        .filter(|l| {
            !l.state.is_finished()
                && list.is_none_or(|k| l.key == k)
                && caller.may_write(&l.holder).is_ok()
        })
        .collect();
    if held.is_empty() {
        return None;
    }
    Some(
        held.iter()
            .any(|l| store.on(l, &[DecisionState::Answered]).next().is_some()),
    )
}

/// A pull request's link as a list or task keeps it: an http or https URL
/// within `MAX_NAME` characters, or, given empty, none.
fn link(what: &str, s: &str) -> Result<Option<String>, Refusal> {
    let s = lists::capped(what, s, lists::MAX_NAME)?;
    if s.is_empty() {
        return Ok(None);
    }
    if !super::registry::is_web_link(&s) {
        return Err(Refusal::Invalid(format!(
            "{what} is its http or https URL, not {s:?}"
        )));
    }
    Ok(Some(s))
}

/// The session asking to write to a list, as the daemon knows it (D2, D3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Caller {
    pub session: String,
    /// The session that started it, if one did: a subagent's or a
    /// delegated session's.
    pub started_by: Option<String>,
    /// The session it continues (rollover), if it does.
    pub continues: Option<String>,
}

impl Caller {
    /// Whether it may write to a list `holder` holds: it is the holder, or
    /// the holder started it (D3).
    pub fn may_write(&self, holder: &Holder) -> Result<(), Refusal> {
        if self.session == holder.session || self.started_by.as_deref() == Some(&holder.session) {
            return Ok(());
        }
        Err(Refusal::NotHolder {
            holder: holder.session.clone(),
        })
    }

    /// Whether it may claim a list `holder` holds, `live` saying whether
    /// the daemon still has the holder's session: a holder gone, or one
    /// it continues, or `may_write` (D2).
    pub fn may_claim(&self, holder: &Holder, live: bool) -> Result<(), Refusal> {
        if !live
            || self.continues.as_deref() == Some(&holder.session)
            || self.may_write(holder).is_ok()
        {
            return Ok(());
        }
        Err(Refusal::LiveHolder {
            holder: holder.session.clone(),
        })
    }
}

/// A session asking a list's change, as the daemon knows it (`asker`):
/// read on the daemon's thread, so the change itself (`take`) can be made
/// off it.
#[derive(Debug, Clone, Default)]
pub struct Asker {
    pub caller: Caller,
    /// Its project's key (`project::Resolution::key`): the canonical
    /// origin, or `local:<id>` for a repository with no remote.
    pub project: String,
    /// The local project's key this repository's lists were filed under
    /// before it gained an origin: its unfinished ones move to `project`
    /// with this change (projects D6).
    pub adopts: Option<String>,
    /// The sessions this daemon has registered now: each a live holder.
    pub here: std::collections::HashSet<String>,
    /// The sessions this daemon has hosted, its tasks keeping them.
    pub hosted: std::collections::HashSet<String>,
}

/// The session of `a`, a list's change (`Activity::List` or `ListTask`),
/// told apart by what the daemon has of it (`registry`, `tasks`, and the
/// start records under `sessions`), its project its registration's
/// repository.
pub fn asker(
    a: &gruntas_client::protocol::Activity,
    registry: &super::registry::Registry,
    tasks: &super::tasks::Tasks,
    sessions: Option<&Path>,
) -> Result<Asker, Refusal> {
    let session = super::tasks::activity_session(a).unwrap_or_default();
    let r = registry.get(session).ok_or_else(|| Refusal::Invalid("this session is not registered with the gruntas daemon, so it holds no list: its SessionStart hook registers it".into()))?;
    // Resolved at each change, so a remote set mid-session is seen; an
    // unresolved repository's writes wait for its remote (projects D4).
    let resolution = super::registry::project_of(r);
    if let Some(why) = resolution.refusal() {
        return Err(Refusal::Invalid(why));
    }
    let project = resolution.key().unwrap_or_default();
    let adopts = super::registry::adopts(r, &resolution);
    let caller = Caller {
        session: session.to_string(),
        started_by: sessions
            .and_then(|d| crate::steer::start_of(d, session))
            .and_then(|s| s.parent),
        continues: tasks
            .get(session)
            .and_then(|t| t.metadata.gruntas.continued_from.as_ref())
            .map(|c| c.value.clone()),
    };
    Ok(Asker {
        caller,
        project,
        adopts,
        here: registry.sessions().map(|r| r.session_id.clone()).collect(),
        hosted: tasks.tasks().map(|t| t.id.clone()).collect(),
    })
}

/// A list's change the session's agent asked of the daemon (`Activity::List`
/// or `ListTask`, R-LIST-1, R-LIST-2), by `who`, made on `dir`'s store and,
/// given `shared`, the central store's (`sync::shared_lists::update`). A
/// holder is live while this daemon has it, or it is live elsewhere
/// (`Round::holds`: a fresh head of another device names it, D16). A `List` answers the list and its
/// answered decisions not yet applied; a `ListTask` the list alone.
/// Blocking, with `shared`: it reads and writes the registry.
pub fn take(
    dir: &Path,
    a: &gruntas_client::protocol::Activity,
    who: &Asker,
    shared: Option<&crate::sync::shared_lists::Shared>,
    now: jiff::Timestamp,
) -> Result<(List, Vec<Decision>), Refusal> {
    use gruntas_client::protocol::Activity;
    let caller = &who.caller;
    // A list filed under another origin of the project (a former one, an
    // old spelling) is written where it is, keeping its id (projects D7).
    let filed = match a {
        Activity::List { key, .. } | Activity::ListTask { key, .. } => {
            crate::sync::projects::filing(dir, shared, &who.project, key)
        }
        _ => who.project.clone(),
    };
    let project = &filed;
    // A local project's lists never leave this machine (projects D6).
    let syncs = gruntas_client::project::syncs(project);
    let changed = crate::sync::shared_lists::update(
        dir,
        now,
        shared.filter(|_| syncs),
        syncs.then_some(project.as_str()),
        |store, round| {
            if let Some(from) = &who.adopts {
                store.adopt_local(from, project);
            }
            match a {
                Activity::List { key, .. } if reserved(key).is_some() => {
                    Err(Refusal::Invalid(reserved(key).unwrap_or_default()))
                }
                Activity::List {
                    key,
                    title,
                    reference,
                    tasks: given,
                    state,
                    pr,
                    ..
                } => {
                    let mut holder = (caller.session.clone(), caller.started_by.clone());
                    let (mut reopens, mut joined, mut title) = (true, false, title.clone());
                    if let Some(l) = store.list(project, key) {
                        let live = who.here.contains(&l.holder.session)
                            || round
                                .holds(&l.holder.session, who.hosted.contains(&l.holder.session));
                        match caller.may_claim(&l.holder, live) {
                            Ok(()) => {}
                            // Two creates of the key raced and this one lost: it
                            // joins the winner's list, the holder and its title
                            // staying (central state D4).
                            Err(Refusal::LiveHolder { .. }) if round.raced(key) => {
                                (holder, title, joined) = (
                                    (l.holder.session.clone(), l.holder.started_by.clone()),
                                    l.title.clone(),
                                    true,
                                );
                            }
                            Err(r) => return Err(r),
                        }
                        // One the live holder started writes as the holder's own:
                        // it joins the list, the holder stays (D3).
                        if live
                            && caller.session != l.holder.session
                            && caller.may_write(&l.holder).is_ok()
                        {
                            holder = (l.holder.session.clone(), l.holder.started_by.clone());
                        }
                        // Finishing it again keeps it finished, and its days.
                        reopens =
                            !(l.state.is_finished() && state.is_some_and(ListState::is_finished));
                    }
                    if reopens {
                        let claim = Claim {
                            title,
                            reference: reference.clone(),
                            tasks: given.clone(),
                            holder: holder.0,
                            started_by: holder.1,
                        };
                        store.put(project, key, claim, now)?;
                    }
                    if let Some(pr) = pr.as_ref().filter(|_| !joined) {
                        store.set_pr(project, key, pr, now)?;
                    }
                    if let Some(state) = state.filter(|_| !joined) {
                        store.set_state(project, key, state, now)?;
                    }
                    let l = store
                        .list(project, key)
                        .cloned()
                        .ok_or_else(|| Refusal::UnknownList(key.clone()))?;
                    // Answers are the holder's to apply, never a joining session's.
                    let mine = l.holder.session == caller.session;
                    let answered = store
                        .decisions
                        .iter()
                        .filter(|d| {
                            mine && d.project == *project
                                && d.list == *key
                                && d.state == DecisionState::Answered
                        })
                        .cloned()
                        .collect();
                    Ok((l, answered))
                }
                Activity::ListTask {
                    key,
                    task,
                    state,
                    pr,
                    note,
                    evidence,
                    ..
                } => {
                    caller.may_write(
                        &store
                            .list(project, key)
                            .ok_or_else(|| Refusal::UnknownList(key.clone()))?
                            .holder,
                    )?;
                    let u = TaskUpdate {
                        state: *state,
                        pr: pr.clone(),
                        note: note.clone(),
                        evidence: evidence.clone(),
                    };
                    Ok((
                        store.set_task(project, key, task, u, now)?.clone(),
                        Vec::new(),
                    ))
                }
                _ => Err(Refusal::Invalid("not a list's change".into())),
            }
        },
    );
    changed.map_err(|e| {
        Refusal::Invalid(format!(
            "this machine's lists can't be read or written: {e}"
        ))
    })?
}

/// Of a session: its health and last activity while the daemon has it,
/// none once it is deregistered.
pub type Observe<'a> = &'a dyn Fn(&str) -> Option<(Health, Option<String>)>;

/// Holder health as a reader gets it (R-LIST-5), from `health`: a holder
/// the daemon no longer has is gone, `NOT_SERVING`.
pub fn observed(mut l: List, health: Observe) -> List {
    let (h, last) = health(&l.holder.session).unwrap_or((Health::NotServing, None));
    (l.holder.health, l.holder.last_activity) = (Some(h), last);
    l
}

/// What a `lists` answers (R-LIST-4, R-DEC-2): the lists `q` names (a
/// project's, one by key, or all), their holders' health from `health`;
/// for one list, its tasks; the open and answered decisions on what it
/// names. Filled in that order up to `PAGE_BUDGET` and `TASKS_PAGE` tasks,
/// `next` (`l<i>`, `t<i>` or `d<i>`) saying where the rest starts.
pub fn page(
    store: &Store,
    q: &ListsQuery,
    now: jiff::Timestamp,
    health: Observe,
) -> Result<ListsPage, Refusal> {
    let named = |l: &List| {
        q.project
            .as_deref()
            .is_none_or(|p| l.project == p || q.also.contains(&l.project))
            && q.key.as_deref().is_none_or(|k| l.key == k)
    };
    let lists: Vec<ListSummary> = store
        .lists
        .iter()
        .filter(|l| named(l))
        .map(|l| ListSummary::of(&observed(l.clone(), health), &store.decisions))
        .collect();
    let one = match (&q.key, lists.as_slice()) {
        (None, _) => None,
        (Some(k), []) => return Err(Refusal::UnknownList(k.clone())),
        (Some(_), [l]) => store.list(&l.project, &l.key),
        (Some(k), _) => {
            return Err(Refusal::Invalid(format!(
                "the list {k:?} is in more than one project here: name its project"
            )));
        }
    };
    let decisions: Vec<&Decision> = store
        .decisions
        .iter()
        .filter(|d| {
            matches!(d.state, DecisionState::Open | DecisionState::Answered)
                && lists
                    .iter()
                    .any(|l| l.project == d.project && l.key == d.list)
        })
        .collect();
    let (part, from) = match q.page.as_deref() {
        None => ('l', 0),
        Some(c) => {
            let bad = || Refusal::Invalid(format!("{c:?} is not a page this machine gave"));
            let (p, i) = c.split_at_checked(1).ok_or_else(bad)?;
            (
                p.chars()
                    .next()
                    .filter(|p| matches!(p, 'l' | 't' | 'd'))
                    .ok_or_else(bad)?,
                i.parse::<usize>().map_err(|_| bad())?,
            )
        }
    };
    let mut out = ListsPage {
        at: now.to_string(),
        ..ListsPage::default()
    };
    let mut used = serde_json::to_vec(&out).map_or(0, |b| b.len()) + 64;
    let mut fits = |n: usize| {
        let fit = used + n < lists::PAGE_BUDGET;
        used += n + 1;
        fit
    };
    let rank = |p: char| match p {
        'l' => 0,
        't' => 1,
        _ => 2,
    };
    if rank(part) == 0 {
        for (i, l) in lists.iter().enumerate().skip(from) {
            if !fits(size(l)) {
                out.next = Some(format!("l{i}"));
                return Ok(out);
            }
            out.lists.push(l.clone());
        }
    }
    if let Some(l) = one
        && rank(part) <= 1
    {
        let start = if part == 't' { from } else { 0 };
        let mut page = TaskPage {
            project: l.project.clone(),
            key: l.key.clone(),
            from: start as u32,
            total: l.tasks.len() as u32,
            tasks: Vec::new(),
        };
        for (i, t) in l.tasks.iter().enumerate().skip(start) {
            if page.tasks.len() >= lists::TASKS_PAGE || !fits(size(t)) {
                out.tasks = Some(page);
                out.next = Some(format!("t{i}"));
                return Ok(out);
            }
            page.tasks.push(t.clone());
        }
        out.tasks = Some(page);
    }
    let start = if part == 'd' { from } else { 0 };
    for (i, d) in decisions.iter().enumerate().skip(start) {
        if !fits(size(*d)) {
            out.next = Some(format!("d{i}"));
            return Ok(out);
        }
        out.decisions.push((*d).clone());
    }
    Ok(out)
}

/// `page` of `dir`'s store as its files stand, read by any process: the
/// holders' health from the daemon's registrations and status there.
pub fn read_page(dir: &Path, q: &ListsQuery, now: jiff::Timestamp) -> Result<ListsPage, Refusal> {
    let store = Store::read(dir, now)
        .map_err(|e| Refusal::Invalid(format!("this machine's lists can't be read: {e}")))?;
    let (registry, tasks) = (
        super::registry::Registry::read(dir),
        super::tasks::Tasks::read(dir),
    );
    let health = |session: &str| {
        registry.get(session)?;
        let t = tasks.get(session).or_else(|| registry.task(session));
        let g = t.map(|t| &t.metadata.gruntas);
        Some((
            g.and_then(|g| g.health.as_ref())
                .map_or(Health::Serving, |h| h.value),
            g.and_then(|g| g.last_activity.as_ref())
                .map(|a| a.value.clone()),
        ))
    };
    page(&store, q, now, &health)
}

/// A record's size as JSON, for `page`'s budget.
fn size<T: Serialize>(v: &T) -> usize {
    serde_json::to_vec(v).map_or(lists::PAGE_BUDGET, |b| b.len())
}

/// A list's project or key as given, refused when cleaning would change
/// it: it is looked up as given, so `ab ` or `a\u{200b}b` never reaches the
/// list `ab` past its holder's check.
fn name(what: &str, s: &str, most: usize) -> Result<String, Refusal> {
    let kept = lists::required(what, s, most)?;
    if kept != s {
        return Err(Refusal::Invalid(format!(
            "{what} {:?} has spaces at its ends or characters gruntas doesn't keep",
            s
        )));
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
        NewTask {
            id: id.into(),
            title: format!("build {id}"),
            depends_on: Some(deps.iter().map(|d| d.to_string()).collect()),
            estimate_minutes: Some(30),
            ..NewTask::default()
        }
    }

    /// Machine names D10: a rename's list key is gruntas's own, refused to
    /// an agent, and out of the cap only outside a project.
    #[test]
    fn mn04_a_rename_list_key_is_reserved_and_uncapped_outside_a_project() {
        let key = format!("{}{HOLDER}", crate::sync::renames::LIST_PREFIX);
        assert!(reserved(&key).is_some_and(|why| why.contains("machine names")));
        assert!(reserved("permissions/x").is_some() && reserved("build").is_none());
        assert!(uncapped(gruntas_client::project::NOT_A_REPO, &key));
        assert!(
            !uncapped(PROJECT, &key)
                && uncapped(PROJECT, "permissions/x")
                && !uncapped(PROJECT, "build")
        );
    }

    fn claim(tasks: Vec<NewTask>) -> Claim {
        Claim {
            title: "t".into(),
            tasks,
            holder: HOLDER.into(),
            ..Claim::default()
        }
    }

    fn ask(key: &str, options: &[&str]) -> NewDecision {
        NewDecision {
            key: key.into(),
            question: "Which store?".into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            ..NewDecision::default()
        }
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
        s.put(
            PROJECT,
            "integration/lists",
            Claim {
                title: "Lists and decisions".into(),
                reference: Some("https://example.com/t/1".into()),
                ..claim(vec![task("LD01", &[]), task("LD02", &["LD01"])])
            },
            t0(),
        )
        .unwrap();
        s.ask(
            PROJECT,
            "integration/lists",
            NewDecision {
                blocks: vec!["LD02".into()],
                ..ask("store", &["json", "sqlite"])
            },
            HOLDER,
            t0(),
            mint,
        )
        .unwrap();
        s.save(&dir).unwrap();
        let again = Store::load(&dir, t0()).unwrap();
        assert_eq!(again, s);
        let l = again.list(PROJECT, "integration/lists").unwrap();
        assert_eq!(l.task("LD02").unwrap().state, ListTaskState::Blocked);
        assert_eq!(
            l.task("LD02").unwrap().decision.as_deref(),
            Some(mint().as_str())
        );
        assert_eq!(l.shown_state(again.decisions()), ListState::Waiting);
        // A file that does not read is set aside, never overwritten.
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        assert_eq!(Store::load(&dir, t0()).unwrap(), Store::default());
        assert_eq!(
            std::fs::read(dir.join(format!(
                "{FILE}.{}.{}.unreadable",
                t0().as_second(),
                std::process::id()
            )))
            .unwrap(),
            b"{not json"
        );
    }

    /// D2: a key is taken as given, so one that cleaning would change never
    /// claims the list it would clean to past its holder's check.
    #[test]
    fn ld01_a_key_cleaning_would_change_is_refused() {
        let mut s = Store::default();
        s.put(PROJECT, "ab", claim(vec![]), t0()).unwrap();
        for key in ["ab ", "a\u{200b}b", "a\u{e0041}b"] {
            assert_eq!(
                s.put(
                    PROJECT,
                    key,
                    Claim {
                        holder: "0190f3c2-0000-7000-8000-0000000000ff".into(),
                        ..claim(vec![])
                    },
                    t0()
                )
                .unwrap_err()
                .code(),
                "bad_arguments",
                "{key:?}"
            );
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
            s.put(PROJECT, &format!("k{i}"), claim(vec![]), t0())
                .unwrap();
        }
        let over = s.put(PROJECT, "one-more", claim(vec![]), t0()).unwrap_err();
        assert_eq!(over.code(), "over_cap");
        assert_eq!(
            over.to_string(),
            "this project's unfinished lists (33) is over its cap of 32"
        );
        // The cap is a project's (R-CST-4): another project has room.
        s.put("github.com/acme/other", "k0", claim(vec![]), t0())
            .unwrap();
        s.set_state(PROJECT, "k0", ListState::Completed, t0())
            .unwrap();
        s.put(PROJECT, "one-more", claim(vec![]), t0()).unwrap();
        // Reopening a finished list counts it again.
        assert_eq!(
            s.set_state(PROJECT, "k0", ListState::Working, t0())
                .unwrap_err()
                .code(),
            "over_cap"
        );

        let many: Vec<NewTask> = (0..=MAX_TASKS)
            .map(|i| task(&format!("t{i}"), &[]))
            .collect();
        let over = s.put(PROJECT, "k1", claim(many.clone()), t0()).unwrap_err();
        assert_eq!(
            over.to_string(),
            "the list's tasks (201) is over its cap of 200"
        );
        s.put(PROJECT, "k1", claim(many[..MAX_TASKS].to_vec()), t0())
            .unwrap();
        // Merged by id: a given one updates, a new one past the cap is refused.
        s.put(
            PROJECT,
            "k1",
            claim(vec![NewTask {
                title: "renamed".into(),
                ..task("t0", &[])
            }]),
            t0(),
        )
        .unwrap();
        assert_eq!(s.list(PROJECT, "k1").unwrap().tasks.len(), MAX_TASKS);
        assert_eq!(
            s.list(PROJECT, "k1").unwrap().task("t0").unwrap().title,
            "renamed"
        );
        assert_eq!(
            s.put(PROJECT, "k1", claim(vec![task("t-new", &[])]), t0())
                .unwrap_err()
                .code(),
            "over_cap"
        );
        // An unknown dependency and a cycle are refused naming which.
        assert_eq!(
            s.put(PROJECT, "k2", claim(vec![task("a", &["zz"])]), t0())
                .unwrap_err(),
            Refusal::UnknownTask("zz".into())
        );
        let cycle = s
            .put(
                PROJECT,
                "k2",
                claim(vec![
                    task("a", &["b"]),
                    task("b", &["c"]),
                    task("c", &["a"]),
                ]),
                t0(),
            )
            .unwrap_err();
        assert_eq!(
            cycle,
            Refusal::Cycle(vec!["a".into(), "b".into(), "c".into(), "a".into()])
        );
        assert_eq!(cycle.code(), "dependency_cycle");
    }

    /// R-LIST-3, D5, D13: a finished list is kept 7 days with its
    /// decisions, which finishing it withdrew, then dropped with them.
    #[test]
    fn ld01_finished_lists_are_dropped_after_seven_days() {
        let dir = scratch("retention");
        let mut s = Store::default();
        s.put(PROJECT, "done", claim(vec![task("a", &[])]), t0())
            .unwrap();
        s.put(PROJECT, "open", claim(vec![]), t0()).unwrap();
        s.ask(
            PROJECT,
            "done",
            ask("q", &["yes", "no"]),
            HOLDER,
            t0(),
            mint,
        )
        .unwrap();
        s.set_state(PROJECT, "done", ListState::Completed, t0())
            .unwrap();
        assert_eq!(s.decision(&mint()).unwrap().state, DecisionState::Withdrawn);
        s.save(&dir).unwrap();
        let day = |d: i64| {
            t0().checked_add(jiff::SignedDuration::from_hours(24 * d))
                .unwrap()
        };
        assert!(
            Store::load(&dir, day(7) - jiff::SignedDuration::from_secs(1))
                .unwrap()
                .list(PROJECT, "done")
                .is_some()
        );
        let later = Store::load(&dir, day(7)).unwrap();
        assert!(later.list(PROJECT, "done").is_none());
        assert!(later.decision(&mint()).is_none());
        // An unfinished list stays, however old.
        assert!(
            Store::load(&dir, day(70))
                .unwrap()
                .list(PROJECT, "open")
                .is_some()
        );
        // Waiting is gruntas's to show, never the agent's to set.
        assert_eq!(
            s.set_state(PROJECT, "open", ListState::Waiting, t0())
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
    }

    /// R-DEC-1, D11: a decision's text over its cap is refused naming the
    /// cap, control characters are removed, options get `a`…`f` in order,
    /// and asking again with the same key returns the same decision.
    #[test]
    fn ld01_a_decision_is_held_to_its_caps_and_gets_its_option_ids() {
        let mut s = Store::default();
        s.put(PROJECT, "k", claim(vec![task("a", &[])]), t0())
            .unwrap();
        let refused = |n: NewDecision| {
            s.clone()
                .ask(PROJECT, "k", n, HOLDER, t0(), mint)
                .unwrap_err()
        };
        let q = |n: usize| "q".repeat(n);
        assert_eq!(
            refused(NewDecision {
                question: q(301),
                ..ask("k1", &["x", "y"])
            })
            .to_string(),
            "the question (301 characters) is over its cap of 300"
        );
        assert_eq!(
            refused(NewDecision {
                context: Some(q(1001)),
                ..ask("k1", &["x", "y"])
            })
            .to_string(),
            "the context (1001 characters) is over its cap of 1000"
        );
        assert_eq!(
            refused(ask("k1", &[&q(81), "y"])).to_string(),
            "option a (81 characters) is over its cap of 80"
        );
        assert_eq!(
            refused(ask("k1", &["1", "2", "3", "4", "5", "6", "7"])).to_string(),
            "the options (7) is over its cap of 6"
        );
        assert_eq!(refused(ask("k1", &["only"])).code(), "bad_arguments");
        assert_eq!(
            refused(NewDecision {
                evidence: (0..9).map(|i| format!("art_{i}")).collect(),
                ..ask("k1", &["x", "y"])
            })
            .code(),
            "over_cap"
        );
        assert_eq!(
            refused(NewDecision {
                evidence: vec!["https://gruntas.com/a/art_1?k=secret".into()],
                ..ask("k1", &["x", "y"])
            })
            .code(),
            "bad_arguments"
        );
        assert_eq!(
            refused(NewDecision {
                blocks: vec!["nope".into()],
                ..ask("k1", &["x", "y"])
            }),
            Refusal::UnknownTask("nope".into())
        );
        assert_eq!(
            refused(NewDecision {
                recommendation: Some(lists::Recommendation {
                    option: "c".into(),
                    why: "w".into()
                }),
                ..ask("k1", &["x", "y"])
            })
            .code(),
            "bad_arguments"
        );

        let d = s
            .ask(
                PROJECT,
                "k",
                NewDecision {
                    question: "Ship\u{1b}[31m it?\nNow".into(),
                    context: Some("\u{7}ctx\u{0}".into()),
                    ..ask("k1", &["json", "sqlite", "both"])
                },
                HOLDER,
                t0(),
                mint,
            )
            .unwrap()
            .clone();
        assert_eq!(d.question, "Ship[31m it? Now");
        assert_eq!(d.context.as_deref(), Some("ctx"));
        assert_eq!(
            d.options
                .iter()
                .map(|o| (o.id.as_str(), o.label.as_str()))
                .collect::<Vec<_>>(),
            [("a", "json"), ("b", "sqlite"), ("c", "both")]
        );
        assert_eq!(d.state, DecisionState::Open);
        let again = s
            .ask(
                PROJECT,
                "k",
                ask("k1", &["other", "labels"]),
                HOLDER,
                t0(),
                || unreachable!("no new id"),
            )
            .unwrap();
        assert_eq!(*again, d);
        assert_eq!(s.decisions().len(), 1);
        assert_eq!(
            s.ask(PROJECT, "nope", ask("k2", &["x", "y"]), HOLDER, t0(), mint)
                .unwrap_err()
                .code(),
            "unknown_list"
        );
    }

    /// D2: claiming a key takes the list over, merging tasks by id and
    /// keeping what the claim leaves out; a finished list claimed again is
    /// working again, and takes no new decision while finished.
    #[test]
    fn ld01_a_claim_merges_by_id_and_keeps_what_it_leaves_out() {
        let mut s = Store::default();
        let first = vec![
            NewTask {
                reference: Some("https://example.com/a".into()),
                ..task("a", &[])
            },
            task("b", &["a"]),
        ];
        s.put(
            PROJECT,
            "k",
            Claim {
                reference: Some("https://example.com/list".into()),
                ..claim(first)
            },
            t0(),
        )
        .unwrap();
        let later = t0()
            .checked_add(jiff::SignedDuration::from_hours(1))
            .unwrap();
        let next = Claim {
            holder: "next".into(),
            started_by: Some(HOLDER.into()),
            ..claim(vec![
                NewTask {
                    id: "b".into(),
                    title: "b again".into(),
                    ..NewTask::default()
                },
                task("c", &[]),
            ])
        };
        let l = s.put(PROJECT, "k", next, later).unwrap();
        assert_eq!(l.reference.as_deref(), Some("https://example.com/list"));
        assert_eq!(
            l.tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        let b = l.task("b").unwrap();
        assert_eq!(
            (
                b.title.as_str(),
                b.depends_on.as_slice(),
                b.estimate_minutes
            ),
            ("b again", &["a".to_string()][..], Some(30))
        );
        assert_eq!(
            l.task("a").unwrap().reference.as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(
            (
                l.holder.session.as_str(),
                l.holder.started_by.as_deref(),
                l.holder.since.as_str()
            ),
            ("next", Some(HOLDER), later.to_string().as_str())
        );
        // A reference given empty clears it.
        assert_eq!(
            s.put(
                PROJECT,
                "k",
                Claim {
                    reference: Some(" ".into()),
                    ..claim(vec![])
                },
                later
            )
            .unwrap()
            .reference,
            None
        );

        s.ask(PROJECT, "k", ask("q", &["x", "y"]), HOLDER, t0(), mint)
            .unwrap();
        s.set_state(PROJECT, "k", ListState::Completed, later)
            .unwrap();
        assert_eq!(
            s.ask(PROJECT, "k", ask("q2", &["x", "y"]), HOLDER, later, mint)
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
        assert_eq!(
            s.ask(PROJECT, "k", ask("q", &["x", "y"]), HOLDER, later, mint)
                .unwrap()
                .state,
            DecisionState::Withdrawn
        );
        let l = s.put(PROJECT, "k", claim(vec![]), later).unwrap();
        assert_eq!(
            (l.state, l.finished_at.as_deref()),
            (ListState::Working, None)
        );
    }

    /// D2, D3, R-LIST-1, R-LIST-2: the holder and the sessions it started
    /// write; a claim while the holder is live is refused naming it, unless
    /// the caller continues the holder or the holder started it.
    #[test]
    fn ld02_only_the_holder_writes_and_a_live_holder_is_claimed_only_by_its_own() {
        let holder = Holder {
            session: HOLDER.into(),
            started_by: None,
            since: t0().to_string(),
            health: None,
            last_activity: None,
        };
        let who = |s: &str, started_by: Option<&str>, continues: Option<&str>| Caller {
            session: s.into(),
            started_by: started_by.map(String::from),
            continues: continues.map(String::from),
        };
        let stranger = who("stranger", None, None);
        assert_eq!(who(HOLDER, None, None).may_write(&holder), Ok(()));
        assert_eq!(who("child", Some(HOLDER), None).may_write(&holder), Ok(()));
        assert_eq!(
            stranger.may_write(&holder),
            Err(Refusal::NotHolder {
                holder: HOLDER.into()
            })
        );
        assert_eq!(
            who("next", None, Some(HOLDER))
                .may_write(&holder)
                .unwrap_err()
                .code(),
            "not_holder",
            "continuing claims, it doesn't write"
        );
        assert_eq!(
            stranger.may_claim(&holder, true),
            Err(Refusal::LiveHolder {
                holder: HOLDER.into()
            })
        );
        assert_eq!(
            stranger.may_claim(&holder, false),
            Ok(()),
            "a holder gone is taken over"
        );
        assert_eq!(
            who("next", None, Some(HOLDER)).may_claim(&holder, true),
            Ok(())
        );
        assert_eq!(
            who("child", Some(HOLDER), None).may_claim(&holder, true),
            Ok(())
        );
    }

    /// R-LIST-2: a task's progress, held to D11; an unknown task is refused
    /// naming it; the first `working` starts it, an end finishes it.
    #[test]
    fn ld02_a_task_update_is_stamped_and_held_to_its_caps() {
        let mut s = Store::default();
        s.put(
            PROJECT,
            "k",
            claim(vec![task("a", &[]), task("b", &["a"])]),
            t0(),
        )
        .unwrap();
        let later = t0()
            .checked_add(jiff::SignedDuration::from_hours(1))
            .unwrap();
        let up = |state| TaskUpdate {
            state: Some(state),
            ..TaskUpdate::default()
        };
        s.set_task(PROJECT, "k", "a", up(ListTaskState::Working), t0())
            .unwrap();
        let l = s
            .set_task(
                PROJECT,
                "k",
                "a",
                TaskUpdate {
                    pr: Some("https://github.com/acme/app/pull/1".into()),
                    note: Some("halfway\nthere".into()),
                    evidence: Some(vec!["art_x1".into()]),
                    ..up(ListTaskState::Done)
                },
                later,
            )
            .unwrap();
        let a = l.task("a").unwrap();
        assert_eq!(
            (a.started_at.clone(), a.finished_at.clone()),
            (Some(t0().to_string()), Some(later.to_string()))
        );
        assert_eq!(
            (a.pr.as_deref(), a.note.as_deref(), a.evidence.as_slice()),
            (
                Some("https://github.com/acme/app/pull/1"),
                Some("halfway there"),
                &["art_x1".to_string()][..]
            )
        );
        assert_eq!(
            l.counts(),
            lists::ListCounts {
                done: 1,
                total: 2,
                blocked: 0,
                failed: 0
            }
        );
        assert_eq!(
            s.set_task(PROJECT, "k", "a", up(ListTaskState::Working), later)
                .unwrap()
                .task("a")
                .unwrap()
                .finished_at,
            None
        );
        assert_eq!(
            s.set_task(PROJECT, "k", "zz", up(ListTaskState::Done), later)
                .unwrap_err(),
            Refusal::UnknownTask("zz".into())
        );
        assert_eq!(
            s.set_task(
                PROJECT,
                "k",
                "a",
                TaskUpdate {
                    pr: Some("javascript:x".into()),
                    ..TaskUpdate::default()
                },
                later
            )
            .unwrap_err()
            .code(),
            "bad_arguments"
        );
        assert_eq!(
            s.set_task(
                PROJECT,
                "k",
                "a",
                TaskUpdate {
                    note: Some("n".repeat(301)),
                    ..TaskUpdate::default()
                },
                later
            )
            .unwrap_err()
            .code(),
            "over_cap"
        );
        assert_eq!(
            s.set_task(PROJECT, "nope", "a", TaskUpdate::default(), later)
                .unwrap_err()
                .code(),
            "unknown_list"
        );
    }

    /// A store that does not read and can't be set aside is an error, and
    /// stays as it was: the next save never overwrites it.
    #[test]
    fn ld02_a_store_that_cant_be_set_aside_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("aside");
        std::fs::write(dir.join(FILE), b"{not json").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (held, changed, read) = (
            Store::load(&dir, t0()),
            Store::update(&dir, t0(), |_| Ok(())),
            Store::read(&dir, t0()),
        );
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if nix_root() {
            return; // root renames in a read-only directory
        }
        let e = held.unwrap_err().to_string();
        assert!(
            e.contains("lists.json does not read") && e.contains("can't be set aside"),
            "{e}"
        );
        assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), b"{not json");
        assert!(changed.is_err(), "nothing written over it");
        assert!(read.is_err(), "a reader sets nothing aside");
    }

    /// D2, D3: through the daemon's own reading of the caller, one the
    /// live holder started joins its list, the holder staying; the holder
    /// finishing it again keeps it finished, and its days.
    #[test]
    fn ld02_one_the_holder_started_joins_and_finishing_again_keeps_it_finished() {
        use crate::protocol::{Activity, LogBody, LogEvent, PluginHarness, Registration};
        let dir = scratch("take");
        let (child, stranger) = (
            "01a0ec7b-0000-7000-8000-0000000000c1",
            "01a0ec7b-0000-7000-8000-0000000000e1",
        );
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(sessions.join(child)).unwrap();
        let body = LogBody::SessionStarted {
            cwd: "/r".into(),
            gruntas_version: "t".into(),
            protocol_version: 1,
            parent_session_id: None,
            agent: None,
            attendance: None,
            started_by_session_id: Some(HOLDER.into()),
            fenced: false,
        };
        let e = LogEvent {
            id: child.into(),
            parent_id: None,
            session_id: child.into(),
            time_ms: 1,
            body,
        };
        std::fs::write(
            sessions.join(child).join(crate::log::EVENTS_FILE),
            format!("{}\n", serde_json::to_string(&e).unwrap()),
        )
        .unwrap();
        let mut registry = super::super::registry::Registry::default();
        for s in [HOLDER, child, stranger] {
            registry.apply(&Activity::Register(Registration {
                session_id: s.into(),
                harness: PluginHarness::Claude,
                harness_pid: None,
                config_home: None,
                cwd: None,
                repository: Some("https://github.com/acme/app".into()),
                transcript_path: None,
                attendance: None,
            }));
        }
        let tasks = super::super::tasks::Tasks::default();
        let list = |by: &str, tasks: Vec<NewTask>, state: Option<ListState>| Activity::List {
            session_id: by.into(),
            key: "k".into(),
            title: "K".into(),
            reference: None,
            tasks,
            state,
            pr: None,
        };
        let take = |a: &Activity, now| {
            take(
                &dir,
                a,
                &asker(a, &registry, &tasks, Some(&sessions))?,
                None,
                now,
            )
        };
        take(&list(HOLDER, vec![task("a", &[])], None), t0()).unwrap();
        let later = t0()
            .checked_add(jiff::SignedDuration::from_hours(1))
            .unwrap();
        let (l, _) = take(&list(child, vec![task("b", &["a"])], None), later).unwrap();
        assert_eq!(
            (
                l.holder.session.as_str(),
                l.holder.since.clone(),
                l.tasks.len()
            ),
            (HOLDER, t0().to_string(), 2),
            "joined, the holder staying"
        );
        assert_eq!(
            take(&list(stranger, vec![], None), later).unwrap_err(),
            Refusal::LiveHolder {
                holder: HOLDER.into()
            }
        );
        let reported = take(
            &Activity::ListTask {
                session_id: child.into(),
                key: "k".into(),
                task: "b".into(),
                state: Some(ListTaskState::Done),
                pr: None,
                note: None,
                evidence: None,
            },
            later,
        );
        assert!(reported.is_ok(), "{reported:?}");
        let (done, _) = take(&list(HOLDER, vec![], Some(ListState::Completed)), later).unwrap();
        let again = later
            .checked_add(jiff::SignedDuration::from_hours(1))
            .unwrap();
        let (still, _) = take(&list(HOLDER, vec![], Some(ListState::Completed)), again).unwrap();
        assert_eq!(
            (still.state, still.finished_at.clone()),
            (ListState::Completed, done.finished_at.clone())
        );
    }

    fn nix_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    fn person() -> lists::Answerer {
        lists::Answerer {
            role: None,
            user: "usr_1".into(),
            device: "0a0b".into(),
            kind: gruntas_client::protocol::OriginKind::Person,
            session: None,
            via: None,
        }
    }

    /// D2, D7, R-DEC-3: an answer to a decision the asking session left
    /// open waits for whoever holds the list next, not for the asker.
    #[test]
    fn ld03_an_answer_waits_for_the_lists_next_holder() {
        let mut s = Store::default();
        s.put(PROJECT, "k", claim(vec![task("a", &[])]), t0())
            .unwrap();
        let id = s
            .ask(
                PROJECT,
                "k",
                NewDecision {
                    blocks: vec!["a".into()],
                    ..ask("q", &["x", "y"])
                },
                HOLDER,
                t0(),
                mint,
            )
            .unwrap()
            .id
            .clone();
        let who = |s: &str, started_by: Option<&str>| Caller {
            session: s.into(),
            started_by: started_by.map(String::from),
            continues: None,
        };
        assert_eq!(answered(&s, &who(HOLDER, None), None), Some(false));
        assert!(s.asking(HOLDER));
        s.answer(&id, &lists::Choice::Option("b".into()), person(), t0())
            .unwrap();
        assert_eq!(s.answered_for(HOLDER).len(), 1);
        // The asker is gone; the next session claims the list.
        s.put(
            PROJECT,
            "k",
            Claim {
                holder: "next".into(),
                ..claim(vec![])
            },
            t0(),
        )
        .unwrap();
        assert!(s.answered_for(HOLDER).is_empty());
        assert_eq!(
            s.answered_for("next")
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            [id.as_str()]
        );
        assert_eq!(answered(&s, &who("next", None), Some("k")), Some(true));
        assert_eq!(
            answered(&s, &who("next", None), Some("other")),
            None,
            "nothing to wait for"
        );
        assert_eq!(
            answered(&s, &who("child", Some("next")), None),
            Some(true),
            "a session the holder started waits too"
        );
        assert!(!s.asking("next"), "answered, not open");
        // Applied, it is handed over no more.
        s.resolve(&id, lists::Resolution::Applied, None, t0())
            .unwrap();
        assert!(s.answered_for("next").is_empty());
    }

    /// D5, D8: the first answer wins and the same again changes nothing;
    /// applied only once answered; withdrawn from open or answered, naming
    /// the decision that asks again; a list that ends withdraws its open
    /// and answered decisions.
    #[test]
    fn ld03_a_decision_moves_through_its_states() {
        let mut s = Store::default();
        s.put(PROJECT, "k", claim(vec![]), t0()).unwrap();
        let ids = [
            "0190f3c2-0000-4000-8000-0000000000d1",
            "0190f3c2-0000-4000-8000-0000000000d2",
            "0190f3c2-0000-4000-8000-0000000000d3",
        ];
        for (n, id) in ids.iter().enumerate() {
            s.ask(
                PROJECT,
                "k",
                ask(&format!("q{n}"), &["x", "y"]),
                HOLDER,
                t0(),
                || id.to_string(),
            )
            .unwrap();
        }
        let [one, two, three] = ids;
        assert_eq!(
            s.resolve(one, lists::Resolution::Applied, None, t0())
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
        s.answer(one, &lists::Choice::Option("a".into()), person(), t0())
            .unwrap();
        assert_eq!(
            s.answer(one, &lists::Choice::Option("a".into()), person(), t0())
                .unwrap()
                .state,
            DecisionState::Answered,
            "the same answer again"
        );
        assert_eq!(
            s.answer(one, &lists::Choice::Option("b".into()), person(), t0())
                .unwrap_err(),
            Refusal::AlreadyAnswered {
                answer: lists::Choice::Option("a".into())
            }
        );
        assert_eq!(
            s.answer(one, &lists::Choice::Option("z".into()), person(), t0())
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
        assert_eq!(
            s.resolve(one, lists::Resolution::Applied, None, t0())
                .unwrap()
                .state,
            DecisionState::Applied
        );
        assert_eq!(
            s.resolve(one, lists::Resolution::Applied, None, t0())
                .unwrap()
                .state,
            DecisionState::Applied,
            "again, the same"
        );
        assert_eq!(
            s.resolve(one, lists::Resolution::Withdrawn, None, t0())
                .unwrap_err()
                .code(),
            "decision_closed"
        );
        s.put(PROJECT, "elsewhere", claim(vec![]), t0()).unwrap();
        let far = s
            .ask(
                PROJECT,
                "elsewhere",
                ask("q", &["x", "y"]),
                HOLDER,
                t0(),
                || "0190f3c2-0000-4000-8000-0000000000e1".into(),
            )
            .unwrap()
            .id
            .clone();
        for again in ["nope", two, far.as_str()] {
            assert_eq!(
                s.resolve(two, lists::Resolution::Withdrawn, Some(again), t0())
                    .unwrap_err()
                    .code(),
                "bad_arguments",
                "{again}"
            );
        }
        let w = s
            .resolve(two, lists::Resolution::Withdrawn, Some(three), t0())
            .unwrap();
        assert_eq!(
            (w.state, w.asked_again.as_deref()),
            (DecisionState::Withdrawn, Some(three))
        );
        // An asked_again it doesn't keep is not looked at.
        assert_eq!(
            s.resolve(two, lists::Resolution::Withdrawn, Some("nope"), t0())
                .unwrap()
                .asked_again
                .as_deref(),
            Some(three)
        );
        assert_eq!(
            s.resolve(one, lists::Resolution::Applied, Some("nope"), t0())
                .unwrap()
                .asked_again,
            None
        );
        assert_eq!(
            s.answer(two, &lists::Choice::Option("a".into()), person(), t0())
                .unwrap_err(),
            Refusal::Closed {
                state: DecisionState::Withdrawn,
                asked_again: Some(three.into())
            }
        );
        s.answer(
            three,
            &lists::Choice::Text("both, json first".into()),
            person(),
            t0(),
        )
        .unwrap();
        s.set_state(PROJECT, "k", ListState::Canceled, t0())
            .unwrap();
        assert_eq!(
            s.decision(three).unwrap().state,
            DecisionState::Withdrawn,
            "an answered one too"
        );
        assert_eq!(s.decision(one).unwrap().state, DecisionState::Applied);
    }

    /// D3: the holder and the sessions it started ask on its list; anyone
    /// else is refused naming the holder. A key in two projects is the
    /// caller's project's.
    #[test]
    fn ld03_a_decision_is_asked_on_a_list_the_caller_may_write() {
        let mut s = Store::default();
        s.put(PROJECT, "k", claim(vec![]), t0()).unwrap();
        s.put(
            "github.com/acme/other",
            "k",
            Claim {
                holder: "other".into(),
                ..claim(vec![])
            },
            t0(),
        )
        .unwrap();
        let who = |s: &str, started_by: Option<&str>| Caller {
            session: s.into(),
            started_by: started_by.map(String::from),
            continues: None,
        };
        assert_eq!(
            s.writable("k", &who("child", Some(HOLDER)), Some(PROJECT))
                .unwrap()
                .project,
            PROJECT
        );
        assert_eq!(
            s.writable("k", &who("stranger", None), Some(PROJECT))
                .unwrap_err(),
            Refusal::NotHolder {
                holder: HOLDER.into()
            }
        );
        assert_eq!(
            s.writable("k", &who("other", None), Some("github.com/acme/other"))
                .unwrap()
                .holder
                .session,
            "other"
        );
        assert_eq!(
            s.writable("k", &who(HOLDER, None), None)
                .unwrap_err()
                .code(),
            "bad_arguments",
            "which project's cannot be told"
        );
        assert_eq!(
            s.writable("k", &who(HOLDER, None), Some("github.com/acme/third"))
                .unwrap_err()
                .code(),
            "unknown_list",
            "another project's key is not this one's"
        );
        assert_eq!(
            s.writable("nope", &who(HOLDER, None), Some(PROJECT))
                .unwrap_err()
                .code(),
            "unknown_list"
        );
        let call = lists::LocalCall::Ask {
            session: "child".into(),
            list: "k".into(),
            decision: Box::new(ask("q", &["x", "y"])),
        };
        let d = local(
            &mut s,
            &call,
            &who("child", Some(HOLDER)),
            Some(PROJECT),
            t0(),
            mint,
        )
        .unwrap()
        .decision
        .unwrap();
        assert_eq!(
            (d.project.as_str(), d.opened_by.as_str()),
            (PROJECT, "child")
        );
    }

    /// TG05 (the Telegram spec, D12, R-TG-11): a held permission prompt is
    /// answered by a person alone: an agent, a rule (the assistant's basis
    /// check) and the assistant are refused `person_only`, and words are no
    /// answer. No agent asks a decision of its kind, writes a list under
    /// its prefix or closes one.
    #[test]
    fn tg05_a_permission_decision_is_a_persons_alone() {
        use gruntas_client::permission::{ALLOW, DENY, KIND, LIST_PREFIX, Prompt};
        use gruntas_client::protocol::{OriginKind, OriginRole};
        let mut s = Store::default();
        let prompt = Prompt::new(
            HOLDER,
            "Bash",
            &serde_json::json!({ "command": "ls" }),
            false,
        )
        .unwrap();
        let id = s
            .hold(HOLDER, PROJECT, prompt, t0(), mint)
            .unwrap()
            .id
            .clone();
        let agent = lists::Answerer {
            kind: OriginKind::Agent,
            session: Some(HOLDER.into()),
            ..person()
        };
        let rule = lists::Answerer {
            kind: OriginKind::Agent,
            role: Some(OriginRole::Assistant),
            ..person()
        };
        let assistant_as_person = lists::Answerer {
            role: Some(OriginRole::Assistant),
            ..person()
        };
        for by in [agent, rule, assistant_as_person] {
            for choice in [ALLOW, DENY] {
                assert_eq!(
                    s.answer(&id, &Choice::Option(choice.into()), by.clone(), t0())
                        .unwrap_err(),
                    Refusal::PersonOnly,
                    "{by:?}"
                );
            }
        }
        assert_eq!(
            s.answer(&id, &Choice::Text("yes, go".into()), person(), t0())
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
        assert_eq!(s.decision(&id).unwrap().state, DecisionState::Open);
        assert_eq!(
            s.answer(&id, &Choice::Option(DENY.into()), person(), t0())
                .unwrap()
                .state,
            DecisionState::Answered
        );
        // Gruntas's own: the kind, the lists' prefix, and the closing.
        assert_eq!(
            s.ask(
                PROJECT,
                &format!("{LIST_PREFIX}{HOLDER}"),
                NewDecision {
                    kind: Some(KIND.into()),
                    ..ask("q", &["x", "y"])
                },
                HOLDER,
                t0(),
                mint
            )
            .unwrap_err()
            .code(),
            "bad_arguments"
        );
        let who = |s: &str, started_by: Option<&str>| Caller {
            session: s.into(),
            started_by: started_by.map(String::from),
            continues: None,
        };
        let resolve = lists::LocalCall::Resolve {
            session: HOLDER.into(),
            decision: id.clone(),
            outcome: lists::Resolution::Applied,
            asked_again: None,
        };
        assert_eq!(
            local(
                &mut s,
                &resolve,
                &who(HOLDER, None),
                Some(PROJECT),
                t0(),
                mint
            )
            .unwrap_err()
            .code(),
            "bad_arguments"
        );
        let ask_there = lists::LocalCall::Ask {
            session: HOLDER.into(),
            list: format!("{LIST_PREFIX}{HOLDER}"),
            decision: Box::new(ask("q", &["x", "y"])),
        };
        assert_eq!(
            local(
                &mut s,
                &ask_there,
                &who(HOLDER, None),
                Some(PROJECT),
                t0(),
                mint
            )
            .unwrap_err()
            .code(),
            "bad_arguments"
        );
        // Not handed to the session as a decision of its own.
        assert!(s.answered_for(HOLDER).is_empty());
    }

    /// TG05 (D12): a session with no list of its own gets its per-session
    /// permissions list, which the 32-list cap doesn't count: a prompt is
    /// held at the cap, and the cap still refuses the 33rd list.
    #[test]
    fn tg05_the_per_session_permissions_list_is_outside_the_cap() {
        use gruntas_client::permission::{LIST_PREFIX, Prompt};
        let mut s = Store::default();
        for n in 0..MAX_UNFINISHED_LISTS {
            s.put(
                PROJECT,
                &format!("l{n}"),
                Claim {
                    holder: format!("h{n}"),
                    ..claim(vec![])
                },
                t0(),
            )
            .unwrap();
        }
        let prompt = || {
            Prompt::new(
                "lone",
                "Bash",
                &serde_json::json!({ "command": "ls" }),
                true,
            )
            .unwrap()
        };
        let d = s
            .hold("lone", PROJECT, prompt(), t0(), || "p1".into())
            .unwrap()
            .clone();
        assert_eq!(d.list, format!("{LIST_PREFIX}lone"));
        assert_eq!(s.unfinished(PROJECT), MAX_UNFINISHED_LISTS);
        assert_eq!(
            s.put(PROJECT, "one-more", claim(vec![]), t0())
                .unwrap_err()
                .code(),
            "over_cap"
        );
        // Released, the list finishes; held again, it reopens past the cap.
        s.release("p1", lists::Resolution::Withdrawn, t0()).unwrap();
        assert!(s.list(PROJECT, &d.list).unwrap().state.is_finished());
        assert!(
            s.hold("lone", PROJECT, prompt(), t0(), || "p2".into())
                .is_ok()
        );
        // A held prompt whose hook is gone is withdrawn once the hook's
        // timeout has passed, answered or not, and its list finished.
        let p2 = s.decision("p2").unwrap().list.clone();
        s.answer(
            "p2",
            &Choice::Option(gruntas_client::permission::ALLOW.into()),
            person(),
            t0(),
        )
        .unwrap();
        s.prune(t0() + jiff::SignedDuration::from_secs(599));
        assert_eq!(s.decision("p2").unwrap().state, DecisionState::Answered);
        s.prune(t0() + jiff::SignedDuration::from_secs(600));
        assert_eq!(s.decision("p2").unwrap().state, DecisionState::Withdrawn);
        assert!(s.list(PROJECT, &p2).unwrap().state.is_finished());
        // A session holding a list gets its prompt there.
        assert_eq!(
            s.hold("h3", PROJECT, prompt(), t0(), || "p3".into())
                .unwrap()
                .list,
            "l3"
        );
    }
}
