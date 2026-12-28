//! Each registered session's status, as the daemon keeps it: one A2A Task
//! per session (`gruntas_client::status`), id the session id (D1).
//!
//! The harness's part (D3, D4), every field it sets tagged `harness`:
//!
//! - A session registered is `SERVING` and back to the agent's last state:
//!   what its agent last reported, else working.
//! - `PermissionRequest` makes it input-required; its next activity of any
//!   other kind (`PostToolUse`, `PermissionDenied`, a tool call, the turn's
//!   end) clears that back to the agent's last state. Claude Code asks
//!   its hooks before it decides, and tells them nothing once a call is
//!   allowed (by its rules, its host or its own dialog), so a command seen
//!   running (`running`) clears its prompt too: allowed, it waits on no one.
//! - An agent's own input-required (a report) lasts until the person
//!   answers: the first activity after its turn ended, which only the
//!   person's next prompt starts, makes it working again. Within the turn
//!   that reported it, it stands.
//! - `SessionEnd` makes it completed, unless its agent last reported a
//!   terminal state, which stands.
//! - A harness process gone without `SessionEnd` makes it canceled, again
//!   unless its agent reported a terminal state, and `NOT_SERVING`.
//! - Its branch, HEAD, worktree and dirty flag are the daemon's own git run
//!   in its directory (`git`), never the hook's.
//! - Every event it is told of moves `lastActivity`.
//! - A session stopped at the API-key spend cap (`capped`, Rollover for
//!   launched sessions D3) is input-required with the reason as its
//!   message, until it registers again after it ended: no activity,
//!   report, compaction, end or exit clears it, and a background one is
//!   stopped once its turn has ended.
//!
//! An agent's own state (`agent_state`) is what its reports set
//! (`Activity::Report`, SL03's `gruntas_report`). A Task
//! stays once its session is over, `NOT_SERVING`, for the board's readers
//! (D8 drops the old ones from the board); at most `MAX_TASKS` are kept,
//! the longest-gone making room.
//!
//! Kept in `status.json` beside `registrations.json`, written as it is
//! (`registry::write_private`); one that cannot be read is started over.

use crate::protocol::{Activity, PluginHarness, Registration};
use gruntas_client::status::{Field, Health, Message, Provenance, Task, TaskMetadata, TaskState, TaskStatus, MAX_TASKS};
use gruntas_client::status::Turn as Published;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

pub const FILE: &str = "status.json";

/// The most characters a branch name keeps, and a path: a Task's fields
/// are capped as they come in, so a board fits its budget (D8). A session
/// id longer than a name makes no Task.
const MOST_NAME: usize = 256;
const MOST_PATH: usize = 1024;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tasks {
    /// By session id.
    #[serde(default)]
    tasks: BTreeMap<String, Entry>,
    /// The background sessions `gruntas run claude --unattended` started,
    /// by the id `claude --bg` printed, until they are stopped (`to_stop`)
    /// or end by themselves.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    launched: BTreeMap<String, Launch>,
    /// The sessions continued on the other harness that have not
    /// registered yet: the session they continue, by their id (or its
    /// first part, as `claude --bg` printed it).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    continued: BTreeMap<String, String>,
}

/// A background session to stop once it is done: `program stop <id>`
/// under its account's config home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_home: Option<String>,
    /// What it was started with, its task left out (`Activity::Launched`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

/// A launched session as rollover sees it (`launched`): the id `claude
/// --bg` printed, how it runs, its whole session id once its Task is
/// known, and whether its turn was under way.
#[derive(Debug, Clone, PartialEq)]
pub struct Worker {
    pub id: String,
    pub launch: Launch,
    pub session_id: String,
    pub mid_turn: bool,
}

/// The id of the message saying why rollover could not move a session
/// (`held`).
const HELD: &str = "rollover";

/// The most launched sessions kept: past it, the first by id goes.
const MOST_LAUNCHED: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    task: Task,
    /// The state its agent last reported, if it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_state: Option<TaskState>,
    /// Where its turn stands (`turn_end`).
    #[serde(default, skip_serializing_if = "Turn::going")]
    turn: Turn,
    /// Stopped at the API-key spend cap (`capped`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    capped: bool,
    /// The session it continued on, on the other harness: its Task stays
    /// canceled when it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continued_on: Option<String>,
    /// Registered and nothing done since: it waits at its first prompt,
    /// which its published turn says (W1 D3), so it reads Ready, not
    /// Running, and holds no slot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    fresh: bool,
    /// The calls its permission prompts asked for since its last activity,
    /// each until its command is seen running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    asked: Vec<Asked>,
    /// Its transcript and the directory it was started in, as it last
    /// registered: its registration goes when it ends, and what it left
    /// uncommitted is told from its transcript still (`crate::own`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    log: Option<(String, String)>,
}

/// A call a permission prompt asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// Its command's `letters`; none for a tool that runs none, which
    /// nothing but its end clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    /// When it was asked for, RFC 3339.
    at: String,
    /// The call as the board says it (`permission`); none when the prompt
    /// named no tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    what: Option<String>,
}

/// Where a session's turn stands, by its hooks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Turn {
    /// Under way: any activity but its end.
    #[default]
    Going,
    /// Its end was answered with `reportDue`, which the plugin's Stop hook
    /// turns into a block: the turn goes on, and its next end is the end,
    /// whatever was done between. As answered, not as the hook acted: a
    /// hook that died before reading the answer blocked nothing.
    Reminded,
    /// Over: the session waits.
    Ended,
}

impl Turn {
    fn going(&self) -> bool {
        *self == Turn::Going
    }
}

/// A session's git context, as `git` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Git {
    /// None when detached.
    pub branch: Option<String>,
    /// None before the first commit.
    pub head: Option<String>,
    pub worktree: String,
    pub dirty: bool,
}

/// Now, RFC 3339 to the second: a Task's times.
pub fn now() -> String {
    jiff::Timestamp::from_second(jiff::Timestamp::now().as_second()).unwrap_or(jiff::Timestamp::UNIX_EPOCH).to_string()
}

impl Tasks {
    /// The Tasks `dir` holds; none when there are none or they cannot be read.
    // blocking: once, as the daemon starts.
    pub fn load(dir: &Path) -> Tasks {
        Tasks::from_file(dir, true)
    }

    /// `load`, saying nothing when the file cannot be read: for a reader
    /// that reads it again and again (the status board's publisher).
    // blocking: a file read.
    pub fn read(dir: &Path) -> Tasks {
        Tasks::from_file(dir, false)
    }

    fn from_file(dir: &Path, say: bool) -> Tasks {
        let path = dir.join(FILE);
        match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                if say {
                    eprintln!("{} cannot be read ({e}): starting with no status", path.display());
                }
                Tasks::default()
            }),
            Err(_) => Tasks::default(),
        }
    }

    /// What it writes.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("tasks serialize")
    }

    /// Writes it to `dir`, whole, in place of what was there.
    // blocking: the caller runs it off the daemon's thread, or on the way out.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        super::registry::write_private(dir, FILE, &self.to_json())
    }

    pub fn get(&self, session_id: &str) -> Option<&Task> {
        self.tasks.get(session_id).map(|e| &e.task)
    }

    /// The transcript of session `id` and the directory it was started in,
    /// where they are known.
    pub fn log_of(&self, id: &str) -> Option<(&str, &str)> {
        self.tasks.get(id)?.log.as_ref().map(|(log, cwd)| (log.as_str(), cwd.as_str()))
    }

    pub fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values().map(|e| &e.task)
    }

    /// Takes one activity at `now`; whether a Task changed. Only a
    /// registration makes a Task: any other activity of a session the
    /// daemon has none for changes nothing.
    pub fn apply(&mut self, a: &Activity, now: &str) -> bool {
        // Any activity of a session but its turn's end (`turn_end`) is its
        // turn under way: an ended one going again, a reminded one still
        // reminded until its next end, unless the session started anew.
        let mut going = false;
        // Registered again while it waited at its prompt (resumed, or
        // compacted idle): it waits there still, until its next prompt.
        if let Activity::Register(r) = a
            && let Some(e) = self.tasks.get_mut(&r.session_id)
            && e.turn == Turn::Ended
        {
            e.fresh = true;
        }
        // Any activity but its registration: no longer fresh.
        if !matches!(a, Activity::Register(_))
            && let Some(e) = activity_session(a).and_then(|id| self.tasks.get_mut(id))
            && std::mem::take(&mut e.fresh)
        {
            going |= publish_turn(e, now);
        }
        if !matches!(a, Activity::TurnEnd { .. })
            && let Some(e) = activity_session(a).and_then(|id| self.tasks.get_mut(id))
            && (e.turn == Turn::Ended || matches!(a, Activity::Register(_)))
        {
            let answered = e.turn == Turn::Ended && !matches!(a, Activity::Register(_));
            going = !std::mem::take(&mut e.turn).going();
            publish_turn(e, now);
            // A turn after an ended one is the person's answer: an agent
            // waiting on them waits no more. A registration (a compaction,
            // a resume) is no answer.
            if answered && e.agent_state == Some(TaskState::InputRequired) && !e.capped {
                e.agent_state = None;
                set_state(&mut e.task, TaskState::Working, Provenance::Harness, now);
            }
        }
        going | match a {
            Activity::Register(r) if r.session_id.len() > MOST_NAME => false,
            Activity::Register(r) => {
                self.make_room(&r.session_id);
                let e = self.tasks.entry(r.session_id.clone()).or_insert_with(|| Entry { task: blank(&r.session_id, now), agent_state: None, turn: Turn::Going, capped: false, continued_on: None, fresh: true, asked: Vec::new(), log: None });
                let before = e.clone();
                e.continued_on = None;
                e.log = r.transcript_path.clone().zip(r.cwd.clone()).or(e.log.take());
                if let Some(k) = self.continued.keys().find(|k| names(&r.session_id, k)).cloned() {
                    let from = self.continued.remove(&k).unwrap_or_default();
                    e.task.metadata.gruntas.continued_from = Some(Field::harness(from));
                }
                // A session resumed is at work again, whatever its agent said
                // as it ended.
                e.agent_state = e.agent_state.filter(|s| !s.is_terminal());
                // A session that ended and came back was moved on; one
                // registering while it serves (a compaction) was not.
                if e.capped && e.task.metadata.gruntas.health.as_ref().is_some_and(|h| h.value == Health::NotServing) {
                    e.capped = false;
                    e.task.status.message = None;
                }
                let (state, source) = e.last_state();
                set_state(&mut e.task, state, source, now);
                registered(&mut e.task, r);
                publish_turn(e, now);
                touch(&mut e.task, now);
                *e != before
            }
            Activity::Deregister { session_id } => self.change(session_id, now, |e| {
                e.task.metadata.gruntas.health = Some(Field::harness(Health::NotServing));
                if e.continued_on.is_some() {
                    return;
                }
                let (state, source) = match e.agent_state {
                    _ if e.capped => (TaskState::InputRequired, Provenance::Harness),
                    Some(s) if s.is_terminal() => (s, Provenance::Agent),
                    _ => (TaskState::Completed, Provenance::Harness),
                };
                set_state(&mut e.task, state, source, now);
            }),
            Activity::PermissionRequest { session_id, tool_name, tool_input } => self.change(session_id, now, |e| {
                // At the cap it waits for that, whatever it still asks.
                if !e.task.status.state.is_terminal() && !e.capped {
                    set_state(&mut e.task, TaskState::InputRequired, Provenance::Harness, now);
                    let what = tool_name.as_deref().map(|t| permission(t, tool_input.as_ref()));
                    e.task.metadata.gruntas.waiting_on = what.clone().map(Field::harness);
                    let command = tool_input.as_ref().and_then(|i| i["command"].as_str()).map(letters).filter(|c| !c.is_empty());
                    e.asked.push(Asked { command, at: now.to_string(), what });
                }
            }),
            // A report (SL03's `gruntas_report`) is the agent's own state:
            // the one it names, else the one it last named, else working.
            Activity::Report { session_id, report, .. } => self.change(session_id, now, |e| {
                let state = report.state.filter(|s| *s != TaskState::Unspecified).or(e.agent_state).unwrap_or(TaskState::Working);
                e.agent_state = Some(state);
                if !e.capped {
                    set_state(&mut e.task, state, Provenance::Agent, now);
                }
            }),
            Activity::Active { session_id } | Activity::ToolEnd { session_id, .. } | Activity::HeavyStart { session_id, .. } | Activity::HeavyEnd { session_id, .. } | Activity::TurnEnd { session_id } => self.change(session_id, now, |e| {
                e.asked.clear();
                if e.task.status.state == TaskState::InputRequired && e.task.metadata.gruntas.state_source == Some(Provenance::Harness) && !e.capped {
                    let (state, source) = e.last_state();
                    set_state(&mut e.task, state, source, now);
                }
            }),
            Activity::Launched { id, .. } if id.is_empty() || id.len() > MOST_NAME => false,
            Activity::Launched { id, program, config_home, args } => {
                if self.launched.len() >= MOST_LAUNCHED && !self.launched.contains_key(id) {
                    let first = self.launched.keys().next().cloned();
                    if let Some(k) = first {
                        self.launched.remove(&k);
                    }
                }
                let l = Launch { program: program.clone(), config_home: config_home.clone(), args: args.clone() };
                self.launched.insert(id.clone(), l.clone()) != Some(l)
            }
            Activity::Continued { from, to } if to.is_empty() || to.len() > MOST_NAME || from.len() > MOST_NAME => false,
            Activity::Continued { from, to } => {
                let old = self.change(from, now, |e| {
                    e.continued_on = Some(to.clone());
                    set_state(&mut e.task, TaskState::Canceled, Provenance::Harness, now);
                    e.task.status.message = Some(Message::text("continued", format!("continued on {to}")));
                });
                let new = match self.tasks.iter_mut().find(|(id, _)| names(id, to)) {
                    Some((_, e)) => {
                        let link = Some(Field::harness(from.clone()));
                        std::mem::replace(&mut e.task.metadata.gruntas.continued_from, link.clone()) != link
                    }
                    None => {
                        if self.continued.len() >= MOST_LAUNCHED && !self.continued.contains_key(to) {
                            let first = self.continued.keys().next().cloned();
                            if let Some(k) = first {
                                self.continued.remove(&k);
                            }
                        }
                        self.continued.insert(to.clone(), from.clone()) != Some(from.clone())
                    }
                };
                old | new
            }
            Activity::Usage { .. } | Activity::List { .. } | Activity::ListTask { .. } => false,
        }
    }

    /// The sessions whose permission prompt asked for a command, with each
    /// one asked for: whether it was allowed shows in whether it runs
    /// (`running_of`).
    pub fn asking(&self) -> Vec<(String, Vec<Asked>)> {
        self.tasks.iter().filter(|(_, e)| e.prompted()).map(|(id, e)| (id.clone(), e.asked.iter().filter(|a| a.command.is_some()).cloned().collect::<Vec<_>>())).filter(|(_, asked)| !asked.is_empty()).collect()
    }

    /// The calls `ran` that `session_id` asked for run now, so they were
    /// allowed: it waits on the last it asked for of the others, and once it
    /// asks for no other the session is back to its agent's last state.
    /// Whether it changed.
    pub fn running(&mut self, session_id: &str, ran: &[Asked], now: &str) -> bool {
        let Some(e) = self.tasks.get_mut(session_id).filter(|e| e.prompted()) else { return false };
        let before = e.asked.len();
        e.asked.retain(|a| !ran.contains(a));
        if e.asked.len() == before {
            return false;
        }
        match e.asked.last() {
            Some(a) => e.task.metadata.gruntas.waiting_on = a.what.clone().map(Field::harness),
            None => {
                let (state, source) = e.last_state();
                set_state(&mut e.task, state, source, now);
            }
        }
        true
    }

    /// A turn's end (`TurnEnd`), as the daemon answered it: with
    /// `reportDue`, the Stop hook blocks it once to remind its agent to
    /// report, so it is no end yet; otherwise, or the next time, it is.
    /// Whether it changed.
    /// Its published turn (W1 D3) says ended only for the end itself, never
    /// for the reminder.
    pub fn turn_end(&mut self, session_id: &str, report_due: bool, now: &str) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let turn = match (report_due, e.turn) {
            (true, Turn::Going) => Turn::Reminded,
            _ => Turn::Ended,
        };
        let changed = std::mem::replace(&mut e.turn, turn) != turn;
        publish_turn(e, now) | changed
    }

    /// A session's title (W1 D6), the first prompt `first_prompt` read
    /// from its transcript: its first line, cut to `board::TITLE_CHARS`.
    /// Set once: a later prompt never changes it. Whether it changed.
    pub fn set_title(&mut self, session_id: &str, first_prompt: Option<&str>) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let Some(title) = first_prompt.map(gruntas_client::board::first_line).filter(|t| !t.is_empty()) else { return false };
        if e.task.metadata.gruntas.title.is_some() {
            return false;
        }
        e.task.metadata.gruntas.title = Some(Field::harness(title));
        true
    }

    /// Whether `session_id` has a Task with no title yet: its transcript
    /// is read for one.
    pub fn untitled(&self, session_id: &str) -> bool {
        self.tasks.get(session_id).is_some_and(|e| e.task.metadata.gruntas.title.is_none())
    }

    /// Every serving session whose registration names no harness process
    /// (`unwatched`), whose turn has not ended (or that waits on an answer),
    /// and that neither its hooks nor its transcript (`written`, when it
    /// was last written) have shown active for `UNWATCHED_QUIET`, made
    /// `UNKNOWN`: its process may be gone, so the board reads it Quiet, not
    /// Running (W1 D7). Its next hook, or its transcript written again,
    /// makes it `SERVING`. Whether any changed.
    pub fn quiet_unwatched(&mut self, unwatched: impl Fn(&str) -> bool, written: impl Fn(&str) -> Option<jiff::Timestamp>, now: jiff::Timestamp) -> bool {
        let mut changed = false;
        let quiet = |at: Option<jiff::Timestamp>| at.is_none_or(|at| now.duration_since(at).as_secs() >= UNWATCHED_QUIET.as_secs() as i64);
        for (id, e) in &mut self.tasks {
            let g = &e.task.metadata.gruntas;
            let health = g.health.as_ref().map(|h| h.value);
            // A turn ended waits on the person: quiet is what it should be,
            // unless it waits on an answer, which a gone process never gives.
            let waiting = matches!(e.task.status.state, TaskState::InputRequired | TaskState::AuthRequired);
            if !matches!(health, Some(Health::Serving | Health::Unknown)) || ((e.turn == Turn::Ended || e.fresh) && !waiting) || !unwatched(id) {
                continue;
            }
            let hooked = g.last_activity.as_ref().and_then(|l| l.value.parse().ok());
            let silent = quiet(hooked) && quiet(written(id));
            let now_health = if silent { Health::Unknown } else { Health::Serving };
            if health != Some(now_health) {
                e.task.metadata.gruntas.health = Some(Field::harness(now_health));
                changed = true;
            }
        }
        changed
    }

    /// Whether `session_id`'s turn is over: it waits on a prompt.
    pub fn idle(&self, session_id: &str) -> bool {
        self.tasks.get(session_id).is_some_and(|e| e.turn == Turn::Ended)
    }

    /// The launched sessions that are done, taken out to be stopped: their
    /// Task terminal (Status layer) and their turn over, so a session is
    /// never stopped mid-turn. One that ended by itself (no longer
    /// serving) is forgotten, with nothing to stop. Whether anything was
    /// taken or forgotten is whether the Tasks changed.
    /// One rollover is moving (`moving` says whether the move is still
    /// under way) is never forgotten: it ends on the old account and goes
    /// on, registered again, on the new; nor stopped until it is there.
    pub fn to_stop(&mut self, moving: impl Fn(&str) -> Option<bool>) -> (Vec<(String, Launch)>, bool) {
        let mut due = Vec::new();
        let mut changed = false;
        let tasks = &self.tasks;
        self.launched.retain(|id, l| {
            let Some(e) = launched_entry(tasks, id) else { return true };
            let under_way = moving(id);
            if under_way == Some(true) {
                return true;
            }
            let moving = under_way.is_some();
            // Quiet for its silence (`quiet_unwatched`) is not gone.
            let serving = e.task.metadata.gruntas.health.as_ref().is_none_or(|h| h.value != Health::NotServing);
            let done = serving && (e.task.status.state.is_terminal() || e.capped) && e.turn == Turn::Ended;
            if done {
                due.push((id.clone(), l.clone()));
            }
            changed |= done || (!serving && !moving);
            (serving || moving) && !done
        });
        (due, changed)
    }

    /// The launched sessions still at work that rollover may move: Task
    /// known, not terminal, not already waiting on the person.
    pub fn launched(&self) -> Vec<Worker> {
        self.launched
            .iter()
            .filter_map(|(id, l)| {
                let (session_id, e) = launched_key(&self.tasks, id)?;
                let s = e.task.status.state;
                (!s.is_terminal() && s != TaskState::InputRequired).then(|| Worker { id: id.clone(), launch: l.clone(), session_id: session_id.clone(), mid_turn: e.turn != Turn::Ended && !e.fresh })
            })
            .collect()
    }

    /// How many launched sessions still have their process: those whose
    /// Task is known, still serving and not over, waiting on the person
    /// included. A restart would end each (R-AUP-8). One whose Task never
    /// came is not counted: it would hold every restart for ever.
    pub fn at_work(&self) -> usize {
        self.launched
            .keys()
            .filter_map(|id| launched_entry(&self.tasks, id))
            .filter(|e| !e.task.status.state.is_terminal() && e.task.metadata.gruntas.health.as_ref().is_none_or(|h| h.value != Health::NotServing))
            .count()
    }

    /// A launched session rollover moved: it runs as `l` now.
    pub fn moved(&mut self, id: &str, l: Launch) -> bool {
        self.launched.insert(id.to_string(), l.clone()) != Some(l)
    }

    /// A launched session rollover stopped and continued elsewhere: no
    /// longer this daemon's to stop.
    pub fn unlaunch(&mut self, id: &str) -> bool {
        self.launched.remove(id).is_some()
    }

    /// A session rollover could not move (D4): input-required, saying why.
    pub fn held(&mut self, session_id: &str, why: &str, now: &str) -> bool {
        self.change(session_id, now, |e| {
            e.stopped(now);
            e.task.status.message = Some(Message::text(HELD, why));
        })
    }

    /// What an agent's report sets: its own state, with agent provenance,
    /// over whatever the harness last observed. Whether it changed.
    pub fn agent_state(&mut self, session_id: &str, state: TaskState, now: &str) -> bool {
        self.change(session_id, now, |e| {
            e.agent_state = Some(state);
            set_state(&mut e.task, state, Provenance::Agent, now);
        })
    }

    /// `session_id` stopped at the API-key spend cap (D3): input-required,
    /// `reason` its message (`ladder::KeySpend::capped`). Whether it changed.
    pub fn capped(&mut self, session_id: &str, reason: &str, now: &str) -> bool {
        self.change(session_id, now, |e| {
            e.capped = true;
            e.stopped(now);
            e.task.status.message = Some(gruntas_client::status::Message::text(format!("capped-{now}"), reason));
        })
    }

    /// Whether gruntas itself says what `session_id` waits for or where it
    /// went (stopped at the cap, not moved by rollover, continued on the
    /// other harness), which its agent's last report does not.
    pub fn says_why(&self, session_id: &str) -> bool {
        self.tasks.get(session_id).is_some_and(|e| e.capped || e.continued_on.is_some() || (e.prompted() && e.task.status.message.as_ref().is_some_and(|m| m.message_id == HELD)))
    }

    /// Whether `session_id` was stopped at the spend cap.
    pub fn is_capped(&self, session_id: &str) -> bool {
        self.tasks.get(session_id).is_some_and(|e| e.capped)
    }

    /// Every Task still `SERVING` whose session `live` says is gone (its
    /// harness process exited without `SessionEnd`) made `NOT_SERVING`, and
    /// canceled unless its agent reported a terminal state; whether any was.
    pub fn vanished(&mut self, live: impl Fn(&str) -> bool, now: &str) -> bool {
        let mut changed = false;
        for (id, e) in &mut self.tasks {
            if e.task.metadata.gruntas.health.as_ref().is_some_and(|h| h.value == Health::NotServing) || live(id) {
                continue;
            }
            e.task.metadata.gruntas.health = Some(Field::harness(Health::NotServing));
            if !e.task.status.state.is_terminal() && !e.capped {
                set_state(&mut e.task, TaskState::Canceled, Provenance::Harness, now);
            }
            changed = true;
        }
        changed
    }

    /// What an agent's reports said (`registry::Registry::report`: its
    /// summary, history, phase and PR), kept on its Task so they outlive
    /// the session's registration and stay on the board once it ends.
    /// Whether it changed.
    pub fn take_reported(&mut self, reported: &Task) -> bool {
        // Its summary says why it stopped, or where it went.
        let says = self.says_why(&reported.id);
        let Some(e) = self.tasks.get_mut(&reported.id) else { return false };
        let before = e.clone();
        let (t, g) = (&mut e.task, &reported.metadata.gruntas);
        if !says {
            t.status.message.clone_from(&reported.status.message);
        }
        t.history.clone_from(&reported.history);
        t.metadata.gruntas.phase.clone_from(&g.phase);
        t.metadata.gruntas.pr.clone_from(&g.pr);
        *e != before
    }

    /// A session's git context, as the daemon read it: none outside a
    /// repository, which clears it. Whether it changed.
    pub fn set_git(&mut self, session_id: &str, git: Option<Git>) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let g = &mut e.task.metadata.gruntas;
        let before = (g.branch.clone(), g.head.clone(), g.worktree.clone(), g.dirty.clone());
        g.branch = git.as_ref().and_then(|x| x.branch.as_deref()).map(|b| Field::harness(cap(b, MOST_NAME)));
        g.head = git.as_ref().and_then(|x| x.head.as_deref()).map(|h| Field::harness(cap(h, MOST_NAME)));
        g.worktree = git.as_ref().map(|x| Field::harness(cap(&x.worktree, MOST_PATH)));
        g.dirty = git.as_ref().map(|x| Field::harness(x.dirty));
        before != (g.branch.clone(), g.head.clone(), g.worktree.clone(), g.dirty.clone())
    }

    /// The monorepo member a session's directory is in (projects D16): a
    /// label on its status line, none outside a workspace. Whether it
    /// changed.
    pub fn set_package(&mut self, session_id: &str, label: Option<String>) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let label = label.map(|l| Field::harness(cap(&l, MOST_NAME)));
        let g = &mut e.task.metadata.gruntas;
        if g.package.as_ref().map(|f| &f.value) == label.as_ref().map(|f| &f.value) {
            return false;
        }
        g.package = label;
        true
    }

    /// A session's project as the daemon resolved it again (projects D13):
    /// a remote changed mid-session is filed under its new origin. Whether
    /// it changed.
    pub fn set_project(&mut self, session_id: &str, project: Option<String>) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let project = project.map(|p| Field::harness(cap(&p, MOST_PATH)));
        let g = &mut e.task.metadata.gruntas;
        if g.project.as_ref().map(|f| &f.value) == project.as_ref().map(|f| &f.value) {
            return false;
        }
        g.project = project;
        true
    }

    /// Changes `session_id`'s Task with `f`, its last activity moved to
    /// `now`; whether it changed. Nothing for a session with none.
    fn change(&mut self, session_id: &str, now: &str, f: impl FnOnce(&mut Entry)) -> bool {
        let Some(e) = self.tasks.get_mut(session_id) else { return false };
        let before = e.clone();
        f(e);
        touch(&mut e.task, now);
        *e != before
    }

    /// Room for `session_id`'s Task: at `MAX_TASKS`, the one whose state
    /// was set longest ago among those no longer serving goes, else the
    /// first by id.
    fn make_room(&mut self, session_id: &str) {
        if self.tasks.len() < MAX_TASKS || self.tasks.contains_key(session_id) {
            return;
        }
        let gone = |e: &Entry| e.task.metadata.gruntas.health.as_ref().is_some_and(|h| h.value == Health::NotServing);
        let victim = self.tasks.iter().filter(|(_, e)| gone(e)).min_by(|a, b| a.1.task.status.timestamp.cmp(&b.1.task.status.timestamp)).map(|(k, _)| k.clone()).or_else(|| self.tasks.keys().next().cloned());
        if let Some(k) = victim {
            self.tasks.remove(&k);
        }
    }
}

/// The Task of the session `claude --bg` printed `id` for: the first part
/// of its session id, or the whole of it.
fn launched_entry<'t>(tasks: &'t BTreeMap<String, Entry>, id: &str) -> Option<&'t Entry> {
    launched_key(tasks, id).map(|(_, e)| e)
}

fn launched_key<'t>(tasks: &'t BTreeMap<String, Entry>, id: &str) -> Option<(&'t String, &'t Entry)> {
    tasks.get_key_value(id).or_else(|| tasks.range(id.to_string()..).take_while(|(k, _)| k.starts_with(id)).find(|(k, _)| k.as_bytes().get(id.len()) == Some(&b'-')))
}

/// Whether session `id` is the one `short` names: the whole id, or its
/// first part, as `claude --bg` prints it.
fn names(id: &str, short: &str) -> bool {
    id == short || (id.starts_with(short) && id.as_bytes().get(short.len()) == Some(&b'-'))
}

/// The session an activity is of, if it is of one.
pub fn activity_session(a: &Activity) -> Option<&str> {
    match a {
        Activity::Register(r) => Some(&r.session_id),
        Activity::Deregister { session_id }
        | Activity::HeavyStart { session_id, .. }
        | Activity::HeavyEnd { session_id, .. }
        | Activity::TurnEnd { session_id }
        | Activity::ToolEnd { session_id, .. }
        | Activity::Report { session_id, .. }
        | Activity::PermissionRequest { session_id, .. }
        | Activity::Active { session_id }
        | Activity::List { session_id, .. }
        | Activity::ListTask { session_id, .. } => Some(session_id),
        Activity::Launched { .. } | Activity::Continued { .. } | Activity::Usage { .. } => None,
    }
}

/// Stops a launched session: `program stop <id>` under its config home
/// (none: Claude Code's own, whatever the daemon inherited), given
/// `STOP_WAIT` before it is killed.
// blocking: the daemon runs it on the blocking pool.
pub fn stop(id: &str, l: &Launch) -> Result<(), String> {
    let mut cmd = std::process::Command::new(&l.program);
    cmd.args(["stop", id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    crate::claude::shared_login::clear(&mut cmd);
    match &l.config_home {
        Some(h) => cmd.env("CLAUDE_CONFIG_DIR", h),
        None => cmd.env_remove("CLAUDE_CONFIG_DIR"),
    };
    let mut child = cmd.spawn().map_err(|e| format!("{} could not be run: {e}", l.program))?;
    let deadline = std::time::Instant::now() + STOP_WAIT;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                return Err(format!("{} stop {id} failed ({s}): {}", l.program, err.trim()));
            }
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} stop {id} did not finish within {}s", l.program, STOP_WAIT.as_secs()));
            }
            Err(e) => return Err(format!("{} stop {id}: {e}", l.program)),
        }
    }
}

/// How long `claude stop` may take.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// The most of a command's letters kept to know it by.
const MOST_ASKED: usize = 1024;

/// A command's letters and digits alone, which it keeps however the harness
/// quotes it to its shell; cut to `MOST_ASKED`.
fn letters(command: &str) -> String {
    command.chars().filter(|c| c.is_alphanumeric()).take(MOST_ASKED).collect()
}

/// How much earlier than it was asked for a command may seem to start: the
/// system gives a process's start in whole seconds, and Linux from a boot
/// time that is rounded too.
const START_SLACK: jiff::SignedDuration = jiff::SignedDuration::from_secs(2);

/// Which of the calls `asked` run now, in a process that `harness` started
/// since: Claude Code hands its shell one line that ends in `eval
/// '<command>' < /dev/null && pwd -P >| <file>`; a shell handed the command
/// alone counts too. A longer command that begins the same is another, and
/// so is one that ran before it was asked for.
// blocking: reads the process table; the daemon runs it on the blocking pool.
pub fn running_of(processes: &[crate::board::Process], harness: u32, asked: &[Asked]) -> Vec<Asked> {
    let runs = |p: &crate::board::Process, a: &Asked| {
        let Some(command) = a.command.as_deref() else { return false };
        let since = a.at.parse::<jiff::Timestamp>().is_ok_and(|at| p.started + START_SLACK >= at);
        let evals = format!("eval{command}");
        let cut = command.chars().count() == MOST_ASKED;
        since
            && p.args.iter().any(|arg| {
                let line: String = arg.chars().filter(|c| c.is_alphanumeric()).collect();
                let ends = |rest: &str| rest.is_empty() || cut || rest.starts_with("devnull") || rest.starts_with("pwdP");
                line == command || line.match_indices(&evals).any(|(at, _)| ends(&line[at + evals.len()..]))
            })
    };
    // Its parent asked last: off Linux each is a process of its own.
    let started = |p: &crate::board::Process| crate::hook::process(p.pid).is_some_and(|(parent, _)| parent == harness);
    asked.iter().filter(|a| processes.iter().any(|p| p.pid != harness && runs(p, a) && started(p))).cloned().collect()
}

impl Entry {
    /// Whether a permission prompt is what it waits on, as far as the
    /// harness said.
    fn prompted(&self) -> bool {
        self.task.status.state == TaskState::InputRequired && self.task.metadata.gruntas.state_source == Some(Provenance::Harness) && !self.capped
    }

    /// Stopped by gruntas, which says why: input-required, and for no
    /// permission prompt it was at.
    fn stopped(&mut self, now: &str) {
        set_state(&mut self.task, TaskState::InputRequired, Provenance::Harness, now);
        self.task.metadata.gruntas.waiting_on = None;
        self.asked.clear();
    }

    /// The agent's last state: what it reported, else working as far as
    /// the harness can tell; input-required while stopped at the cap.
    fn last_state(&self) -> (TaskState, Provenance) {
        if self.capped {
            return (TaskState::InputRequired, Provenance::Harness);
        }
        match self.agent_state {
            Some(s) => (s, Provenance::Agent),
            None => (TaskState::Working, Provenance::Harness),
        }
    }
}

fn blank(session_id: &str, now: &str) -> Task {
    Task { id: session_id.to_string(), status: TaskStatus { state: TaskState::Working, message: None, timestamp: now.to_string() }, history: Vec::new(), metadata: TaskMetadata::default() }
}

fn set_state(t: &mut Task, state: TaskState, source: Provenance, now: &str) {
    // What a permission prompt asked holds only while it is asked.
    if state != TaskState::InputRequired || source != Provenance::Harness {
        t.metadata.gruntas.waiting_on = None;
    }
    if t.status.state != state || t.metadata.gruntas.state_source != Some(source) {
        t.status.state = state;
        t.status.timestamp = now.to_string();
        t.metadata.gruntas.state_source = Some(source);
    }
}

/// Any activity: its last moved to `now`, and a session made `UNKNOWN`
/// for its quiet (`quiet_unwatched`) serving again.
fn touch(t: &mut Task, now: &str) {
    t.metadata.gruntas.last_activity = Some(Field::harness(now.to_string()));
    if let Some(h) = t.metadata.gruntas.health.as_mut().filter(|h| h.value == Health::Unknown) {
        h.value = Health::Serving;
    }
}

/// How long a session whose registration names no harness process may be
/// silent, hooks and transcript both, before the board reads it Quiet (W1
/// D7).
pub const UNWATCHED_QUIET: Duration = Duration::from_secs(2 * 60 * 60);

/// The published turn (W1 D3) brought in line with where the turn stands:
/// ended only once it ended, since `now` when that changed. Whether it
/// changed.
fn publish_turn(e: &mut Entry, now: &str) -> bool {
    let ended = e.turn == Turn::Ended || e.fresh;
    let t = &mut e.task.metadata.gruntas.turn;
    if t.as_ref().is_some_and(|f| f.value.ended == ended) {
        return false;
    }
    *t = Some(Field::harness(Published { ended, since: now.to_string() }));
    true
}

/// The most characters a permission's description keeps.
const MOST_PERMISSION: usize = 120;

/// A permission prompt as the board says it: the tool and what it would
/// run, `Bash(cargo test)`, cut to `MOST_PERMISSION` characters.
fn permission(tool: &str, input: Option<&serde_json::Value>) -> String {
    let detail = input.and_then(|i| ["command", "file_path", "path", "url", "pattern"].iter().find_map(|k| i[*k].as_str()));
    let text = match detail {
        Some(d) => format!("{tool}({})", d.lines().next().unwrap_or_default()),
        None => tool.to_string(),
    };
    cap(&text, MOST_PERMISSION)
}

/// What the registration says of the session: it is serving, and its
/// harness, account and project.
fn registered(t: &mut Task, r: &Registration) {
    let g = &mut t.metadata.gruntas;
    g.health = Some(Field::harness(Health::Serving));
    g.harness = Some(Field::harness(
        match r.harness {
            PluginHarness::Claude => "claude",
            PluginHarness::Codex => "codex",
            PluginHarness::Pi => "pi",
        }
        .to_string(),
    ));
    g.account = r.config_home.as_deref().map(|h| Field::harness(cap(h, MOST_PATH)));
    g.project = super::registry::project_of(r).key().map(|p| Field::harness(cap(&p, MOST_PATH)));
}

fn cap(s: &str, most: usize) -> String {
    s.chars().take(most).collect()
}

/// How long one git read (both its runs) may take before it is killed and
/// nothing read:
/// a huge tree or a stalled mount never holds a read, or the session's
/// next one, past this.
const GIT_DEADLINE: Duration = Duration::from_secs(3);

/// The most of git's output read.
const MOST_GIT_OUT: u64 = 64 << 10;

/// `cwd`'s git context, as git reads it there (hooks and fsmonitor off, no
/// optional locks, submodules not looked into, and none of the daemon's
/// own `GIT_*` variables, which are whichever session's started it): its
/// worktree's top, branch, HEAD and whether anything is changed or
/// untracked. `Some(None)` outside a repository; None when git could not
/// say (it failed, or ran past `GIT_DEADLINE`), so what was read before
/// stands. A teammate's task's repository (`worktree::in_apart`) reads as
/// none: git is never run there as the owner, while its task may be
/// writing its config, and its state is the teammate's to see.
// blocking: the daemon runs it on the blocking pool.
pub fn git(cwd: &Path) -> Option<Option<Git>> {
    // A directory gone (a worktree removed under the session) is no
    // repository any more.
    if !cwd.is_dir() || crate::worktree::in_apart(cwd) {
        return Some(None);
    }
    let deadline = std::time::Instant::now() + GIT_DEADLINE;
    let query = || {
        gruntas_api::git::query(cwd).ok().map(|mut c| {
            for (k, _) in std::env::vars_os() {
                if k.to_string_lossy().starts_with("GIT_") {
                    c.env_remove(k);
                }
            }
            c.stderr(Stdio::null());
            c
        })
    };
    let mut top = query()?;
    top.args(["rev-parse", "--show-toplevel"]);
    let (out, code) = bounded(top, deadline)?;
    let worktree = String::from_utf8_lossy(&out).trim_end_matches(['\n', '\r']).to_string();
    match code {
        // git's own "not a git repository" (and a repository it refuses).
        Some(128) => return Some(None),
        Some(0) if !worktree.is_empty() => {}
        _ => return None,
    }
    let mut status = query()?;
    status.args(["status", "--porcelain=v2", "--branch", "--ignore-submodules=all"]);
    let (out, code) = bounded(status, deadline)?;
    // Cut off at `MOST_GIT_OUT`, it fails for the pipe closed: what it said
    // is still so, and dirty.
    if code != Some(0) && (out.len() as u64) < MOST_GIT_OUT {
        return None;
    }
    let (mut branch, mut head, mut dirty) = (None, None, false);
    for line in String::from_utf8_lossy(&out).lines() {
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            head = Some(oid.to_string()).filter(|o| o != "(initial)");
        } else if let Some(name) = line.strip_prefix("# branch.head ") {
            branch = Some(name.to_string()).filter(|n| n != "(detached)");
        } else if !line.starts_with('#') && !line.is_empty() {
            dirty = true;
            break;
        }
    }
    Some(Some(Git { branch, head, worktree, dirty }))
}

/// What `cmd` prints on stdout, at most `MOST_GIT_OUT` of it, before
/// `deadline`, and its exit code: none when a signal ended it, this one's
/// kill past the deadline included. None when it could not start or its
/// output did not end in time.
fn bounded(mut cmd: std::process::Command, deadline: std::time::Instant) -> Option<(Vec<u8>, Option<i32>)> {
    use std::io::Read;
    let mut child = cmd.stdout(Stdio::piped()).spawn().ok()?;
    let out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.take(MOST_GIT_OUT).read_to_end(&mut b);
        let _ = tx.send(b);
    });
    let got = rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).ok();
    // Once its output is read it is given until the deadline to exit, and
    // its own status counts; past that, or with nothing read, it is killed.
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if got.is_some() && std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    got.map(|out| (out, code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PluginHarness;

    const T0: &str = "2026-11-23T12:00:00Z";
    const T1: &str = "2026-11-23T12:00:01Z";
    const T2: &str = "2026-11-23T12:00:02Z";

    fn reg(id: &str) -> Activity {
        Activity::Register(Registration {
            session_id: id.into(),
            harness: PluginHarness::Claude,
            harness_pid: Some(1),
            config_home: Some("/h/.claude".into()),
            cwd: Some("/r".into()),
            repository: Some("git@github.com:Acme/app.git".into()),
            transcript_path: None,
            attendance: None,
        })
    }

    fn state(t: &Tasks, id: &str) -> (TaskState, Option<Provenance>) {
        let t = t.get(id).unwrap();
        (t.status.state, t.metadata.gruntas.state_source)
    }

    fn health(t: &Tasks, id: &str) -> Health {
        t.get(id).unwrap().metadata.gruntas.health.as_ref().unwrap().value
    }

    #[test]
    fn sl04_a_registration_is_serving_and_working_with_its_fields() {
        let mut t = Tasks::default();
        assert!(t.apply(&reg("s"), T0));
        assert_eq!(state(&t, "s"), (TaskState::Working, Some(Provenance::Harness)));
        assert_eq!(health(&t, "s"), Health::Serving);
        let g = &t.get("s").unwrap().metadata.gruntas;
        assert_eq!(g.project, Some(Field::harness("github.com/acme/app".into())), "canonical: github.com folds case (projects D5)");
        assert_eq!(g.harness, Some(Field::harness("claude".into())));
        assert_eq!(g.account, Some(Field::harness("/h/.claude".into())));
        assert_eq!(g.last_activity, Some(Field::harness(T0.into())));
        assert!(!t.apply(&reg("s"), T0), "the same again changes nothing");
        assert!(!t.apply(&Activity::Active { session_id: "unregistered".into() }, T1), "no Task without a registration");
        assert!(t.get("unregistered").is_none());
    }

    #[test]
    fn sl04_a_permission_request_is_input_required_until_the_next_activity() {
        for clearing in [Activity::Active { session_id: "s".into() }, Activity::HeavyEnd { session_id: "s".into(), tool_call_id: "t".into(), prompt: None }, Activity::TurnEnd { session_id: "s".into() }] {
            let mut t = Tasks::default();
            t.apply(&reg("s"), T0);
            assert!(t.agent_state("s", TaskState::Working, T0));
            assert!(t.apply(&Activity::PermissionRequest { session_id: "s".into(), tool_name: None, tool_input: None }, T1));
            assert_eq!(state(&t, "s"), (TaskState::InputRequired, Some(Provenance::Harness)));
            assert_eq!(t.get("s").unwrap().status.timestamp, T1);
            assert!(t.apply(&clearing, T2));
            assert_eq!(state(&t, "s"), (TaskState::Working, Some(Provenance::Agent)), "back to the agent's last state after {clearing:?}");
        }
        // With no report, back to working as the harness sees it.
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&Activity::PermissionRequest { session_id: "s".into(), tool_name: None, tool_input: None }, T1);
        t.apply(&Activity::Active { session_id: "s".into() }, T2);
        assert_eq!(state(&t, "s"), (TaskState::Working, Some(Provenance::Harness)));
    }

    /// A command that was allowed and runs reads as working, though no hook
    /// says it was allowed; a prompt still open beside it, and one for a
    /// tool that runs no command, read as waiting for the person.
    #[test]
    fn oc06_an_allowed_command_that_runs_is_no_wait_and_an_open_prompt_is() {
        let ask = |tool: &str, input: serde_json::Value| Activity::PermissionRequest { session_id: "s".into(), tool_name: Some(tool.into()), tool_input: Some(input) };
        let waits = (TaskState::InputRequired, Some(Provenance::Harness));
        let waits_on = |t: &Tasks| t.get("s").unwrap().metadata.gruntas.waiting_on.as_ref().map(|w| w.value.clone());
        let long = "read -r; echo 'it is long' \"$HOME\"\n# two lines";
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&ask("Bash", serde_json::json!({ "command": long })), T1);
        t.apply(&ask("Bash", serde_json::json!({ "command": "rm -rf build" })), T1);
        assert_eq!(state(&t, "s"), waits);
        let (_, asked) = t.asking().remove(0);
        // As Claude Code starts it, from this process.
        let line = format!("shopt -u extglob || true && eval '{}' && pwd -P", long.replace('\'', "'\"'\"'"));
        let mut child = std::process::Command::new("bash").args(["-c", &line]).stdin(Stdio::piped()).spawn().unwrap();
        let processes = crate::board::Processes::list(&crate::discovery::System);
        let me = std::process::id();
        let ran = running_of(&processes, me, &asked);
        assert!(running_of(&processes, 1, &asked).is_empty(), "another process's child");
        let call = |command: &str, at: &str| Asked { command: Some(letters(command)), at: at.into(), what: Some(permission("Bash", Some(&serde_json::json!({ "command": command })))) };
        let begins = call(long.lines().next().unwrap(), T1);
        assert!(running_of(&processes, me, &[begins]).is_empty(), "a longer command that begins the same");
        let later = (jiff::Timestamp::now() + jiff::SignedDuration::from_secs(60)).to_string();
        assert!(running_of(&processes, me, &[call(long, &later)]).is_empty(), "one that ran already is not the one asked for");
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(ran, [call(long, T1)]);
        assert!(t.running("s", &ran, T2));
        assert_eq!(state(&t, "s"), waits, "the other prompt is still open");
        assert_eq!(waits_on(&t).as_deref(), Some("Bash(rm -rf build)"));
        assert!(!t.running("s", &ran, T2));
        assert!(t.running("s", &[call("rm -rf build", T1)], T2));
        assert_eq!(state(&t, "s"), (TaskState::Working, Some(Provenance::Harness)));
        assert!(t.asking().is_empty());
        // Of two, the one asked for last runs: it waits on the first.
        t.apply(&ask("Bash", serde_json::json!({ "command": "git push" })), T1);
        t.apply(&ask("Bash", serde_json::json!({ "command": "cargo test" })), T1);
        assert!(t.running("s", &[call("cargo test", T1)], T2));
        assert_eq!((state(&t, "s"), waits_on(&t).as_deref()), (waits, Some("Bash(git push)")));
        t.apply(&Activity::Active { session_id: "s".into() }, T2);

        t.apply(&ask("WebFetch", serde_json::json!({ "url": "https://example.com" })), T2);
        assert!(t.asking().is_empty(), "no command to look for");
        assert_eq!(state(&t, "s"), waits);
        // What its prompts asked goes with its next activity.
        t.apply(&Activity::Active { session_id: "s".into() }, T2);
        t.apply(&ask("Bash", serde_json::json!({ "command": "ls" })), T2);
        assert_eq!(t.asking(), [("s".to_string(), vec![call("ls", T2)])]);
    }

    /// A session gruntas stopped, at the spend cap or unmoved by rollover,
    /// says why on the board: no prompt it was at then, its command seen
    /// running later, or its agent's last report hides that.
    #[test]
    fn oc06_a_session_gruntas_stopped_says_why_whatever_it_was_asking() {
        let ask = Activity::PermissionRequest { session_id: "s".into(), tool_name: Some("Bash".into()), tool_input: Some(serde_json::json!({ "command": "cargo test" })) };
        let dir = std::env::temp_dir().join(format!("gruntas-oc06-stopped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut registry = crate::daemon::registry::Registry::default();
        let Activity::Register(mut r) = reg("s") else { unreachable!() };
        r.harness_pid = Some(std::process::id());
        registry.apply(&Activity::Register(r));
        registry.apply(&report("s", TaskState::Working));
        registry.save(&dir).unwrap();
        for cap in [true, false] {
            let mut t = Tasks::default();
            t.apply(&reg("s"), T0);
            t.apply(&report("s", TaskState::Working), T0);
            t.apply(&ask, T1);
            let asked = t.asking().remove(0).1;
            assert!(if cap { t.capped("s", "The spend cap is reached", T1) } else { t.held("s", "The spend cap is reached", T1) });
            assert!(!t.running("s", &asked, T2), "it waits for no prompt");
            if cap {
                t.apply(&ask, T2);
            }
            assert_eq!(state(&t, "s"), (TaskState::InputRequired, Some(Provenance::Harness)));
            t.save(&dir).unwrap();
            let board = crate::sync::boards::tasks(&dir);
            assert_eq!(crate::sync::rings::waits_for(&board[0]).as_deref(), Some("The spend cap is reached"), "cap: {cap}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn report(id: &str, state: TaskState) -> Activity {
        let report = gruntas_client::status::Report { state: Some(state), phase: None, blocked_on: None, pr: None, next: None, timestamp: T1.into() };
        Activity::Report { session_id: id.into(), summary: "s".into(), report }
    }

    fn launched(id: &str) -> Activity {
        Activity::Launched { id: id.into(), program: "/bin/claude".into(), config_home: Some("/h/work".into()), args: Vec::new() }
    }

    /// A turn's end as the daemon takes it: the activity, then its answer.
    fn turn_end(t: &mut Tasks, id: &str, report_due: bool) {
        t.apply(&Activity::TurnEnd { session_id: id.into() }, T1);
        t.turn_end(id, report_due, T1);
    }

    /// R-RUN-3: a launched session is stopped once its Task is terminal
    /// and its turn has ended, never before; one that ended by itself is
    /// forgotten. `claude --bg` names it by its session id's first part.
    #[test]
    fn ln03_a_finished_task_with_an_ended_turn_stops_its_session() {
        let (done, working, mid_turn, reminded, gone) = ("aaaa0001-1111", "aaaa0002-2222", "aaaa0003-3333", "aaaa0005-5555", "aaaa0004-4444");
        let mut t = Tasks::default();
        for id in [done, working, mid_turn, reminded, gone] {
            assert!(t.apply(&launched(&id[..8]), T0));
            t.apply(&reg(id), T0);
        }
        assert!(!t.apply(&launched(&done[..8]), T0), "the same again changes nothing");
        for a in [report(done, TaskState::Completed), report(mid_turn, TaskState::Completed), report(reminded, TaskState::Completed), Activity::Deregister { session_id: gone.into() }] {
            t.apply(&a, T1);
        }
        turn_end(&mut t, done, false);
        turn_end(&mut t, working, false);
        turn_end(&mut t, mid_turn, false);
        t.apply(&Activity::Active { session_id: mid_turn.into() }, T1);
        // Work after its report: its Stop hook blocks the end to remind it.
        turn_end(&mut t, reminded, true);
        let launch = Launch { program: "/bin/claude".into(), config_home: Some("/h/work".into()), args: Vec::new() };
        assert_eq!(t.to_stop(|_| None), (vec![("aaaa0001".to_string(), launch)], true), "only the finished one, its turn over");
        assert_eq!(t.to_stop(|_| None), (vec![], false), "taken once");
        // The working one stays until its agent says it is done.
        t.apply(&report(working, TaskState::Failed), T2);
        assert!(t.to_stop(|_| None).0.is_empty(), "its turn is under way again");
        turn_end(&mut t, working, false);
        turn_end(&mut t, mid_turn, false);
        // The reminded turn's next end is its end, after more work and
        // reminded again or not.
        t.apply(&Activity::ToolEnd { session_id: reminded.into(), prompt: None, dir: None }, T2);
        turn_end(&mut t, reminded, true);
        let stopped: Vec<String> = t.to_stop(|_| None).0.into_iter().map(|(id, _)| id).collect();
        assert_eq!(stopped, ["aaaa0002", "aaaa0003", "aaaa0005"]);
        assert!(t.launched.is_empty(), "the one that ended by itself is forgotten");
        // Kept across a restart: in the status file.
        let mut t = Tasks::default();
        t.apply(&launched("bbbb"), T0);
        let back: Tasks = serde_json::from_slice(&t.to_json()).unwrap();
        assert_eq!(back, t);
    }

    /// R-AUP-8: a launched session holds a restart while its process may
    /// run, waiting on the person included; not once its Task is over or it
    /// ended by itself, nor when its Task never came.
    #[test]
    fn r_aup_8_launched_sessions_at_work_hold_a_restart() {
        let (working, waiting, done, gone) = ("cccc0001-1111", "cccc0002-2222", "cccc0003-3333", "cccc0004-4444");
        let mut t = Tasks::default();
        for id in [working, waiting, done, gone] {
            t.apply(&launched(&id[..8]), T0);
            t.apply(&reg(id), T0);
        }
        t.apply(&launched("cccc0005"), T0);
        t.apply(&report(waiting, TaskState::InputRequired), T1);
        t.apply(&report(done, TaskState::Completed), T1);
        t.apply(&Activity::Deregister { session_id: gone.into() }, T1);
        assert_eq!(t.at_work(), 2, "the working one and the one waiting on the person");
    }

    #[test]
    fn sl04_activity_moves_last_activity_and_leaves_an_agents_input_required() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.agent_state("s", TaskState::InputRequired, T0);
        assert!(t.apply(&Activity::Active { session_id: "s".into() }, T1));
        assert_eq!(state(&t, "s"), (TaskState::InputRequired, Some(Provenance::Agent)), "the agent's own input-required stands");
        assert_eq!(t.get("s").unwrap().metadata.gruntas.last_activity, Some(Field::harness(T1.into())));
    }

    #[test]
    fn an_agents_input_required_ends_when_the_person_answers() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&report("s", TaskState::InputRequired), T0);
        turn_end(&mut t, "s", false);
        // A compaction or resume registers again: no answer.
        t.apply(&reg("s"), T1);
        turn_end(&mut t, "s", false);
        assert_eq!(state(&t, "s"), (TaskState::InputRequired, Some(Provenance::Agent)));
        // The person's next prompt starts a turn: its first activity.
        assert!(t.apply(&Activity::ToolEnd { session_id: "s".into(), prompt: None, dir: None }, T2));
        assert_eq!(state(&t, "s"), (TaskState::Working, Some(Provenance::Harness)));
        assert_eq!(t.get("s").unwrap().status.timestamp, T2);
        // And it stays working through the turn's end, as an unreported session.
        turn_end(&mut t, "s", false);
        t.apply(&Activity::Active { session_id: "s".into() }, T2);
        assert_eq!(state(&t, "s").0, TaskState::Working);
    }

    #[test]
    fn the_spend_cap_is_no_input_required_an_answer_ends() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&report("s", TaskState::InputRequired), T0);
        t.capped("s", "at the cap", T0);
        turn_end(&mut t, "s", false);
        t.apply(&Activity::ToolEnd { session_id: "s".into(), prompt: None, dir: None }, T1);
        assert_eq!(state(&t, "s"), (TaskState::InputRequired, Some(Provenance::Harness)));
    }

    #[test]
    fn sl04_session_end_completes_unless_the_agent_reported_a_terminal_state() {
        let mut t = Tasks::default();
        t.apply(&reg("a"), T0);
        t.apply(&reg("b"), T0);
        t.agent_state("a", TaskState::Working, T0);
        t.agent_state("b", TaskState::Failed, T0);
        t.apply(&Activity::Deregister { session_id: "a".into() }, T1);
        t.apply(&Activity::Deregister { session_id: "b".into() }, T1);
        assert_eq!(state(&t, "a"), (TaskState::Completed, Some(Provenance::Harness)));
        assert_eq!(state(&t, "b"), (TaskState::Failed, Some(Provenance::Agent)));
        assert_eq!(health(&t, "a"), Health::NotServing);
        // A permission prompt changes nothing once it is over; a resume
        // starts it again.
        assert!(!t.apply(&Activity::PermissionRequest { session_id: "a".into(), tool_name: None, tool_input: None }, T1));
        t.apply(&reg("b"), T2);
        assert_eq!(state(&t, "b"), (TaskState::Working, Some(Provenance::Harness)));
        assert_eq!(health(&t, "b"), Health::Serving);
    }

    /// A report's summary, history, phase and PR stay on the Task once
    /// its session ends: the registry forgets them with the session.
    #[test]
    fn sl04_an_agents_last_report_outlives_its_session() {
        let mut r = crate::daemon::registry::Registry::default();
        let mut t = Tasks::default();
        r.apply(&reg("s"));
        t.apply(&reg("s"), T0);
        let report = gruntas_client::status::Report { state: Some(TaskState::Completed), pr: Some("https://github.com/o/r/pull/1".into()), ..Default::default() };
        r.report("s", "done", &report, jiff::Timestamp::now());
        t.agent_state("s", TaskState::Completed, T1);
        assert!(t.take_reported(r.task("s").unwrap()));
        assert!(!t.take_reported(r.task("s").unwrap()), "once");
        let end = Activity::Deregister { session_id: "s".into() };
        r.apply(&end);
        t.apply(&end, T2);
        assert!(r.task("s").is_none(), "the registry forgot it");
        let k = t.get("s").unwrap();
        assert_eq!(k.status.state, TaskState::Completed);
        assert_eq!(k.status.message.as_ref().map(|m| m.summary()).as_deref(), Some("done"));
        assert_eq!(k.history.len(), 1);
        assert_eq!(k.metadata.gruntas.pr.as_ref().map(|f| f.value.as_str()), Some("https://github.com/o/r/pull/1"));
    }

    #[test]
    fn sl04_a_vanished_harness_is_canceled_and_not_serving() {
        let mut t = Tasks::default();
        for id in ["live", "gone", "done"] {
            t.apply(&reg(id), T0);
        }
        t.apply(&Activity::PermissionRequest { session_id: "gone".into(), tool_name: None, tool_input: None }, T0);
        t.agent_state("done", TaskState::Completed, T0);
        assert!(t.vanished(|id| id == "live", T1));
        assert!(!t.vanished(|id| id == "live", T2), "once");
        assert_eq!((state(&t, "live"), health(&t, "live")), ((TaskState::Working, Some(Provenance::Harness)), Health::Serving));
        assert_eq!((state(&t, "gone"), health(&t, "gone")), ((TaskState::Canceled, Some(Provenance::Harness)), Health::NotServing));
        assert_eq!(t.get("gone").unwrap().status.timestamp, T1);
        assert_eq!((state(&t, "done"), health(&t, "done")), ((TaskState::Completed, Some(Provenance::Agent)), Health::NotServing), "the agent's terminal report stands");
    }

    #[test]
    fn sl04_it_keeps_at_most_max_tasks_the_longest_gone_first() {
        let mut t = Tasks::default();
        for n in 0..MAX_TASKS {
            t.apply(&reg(&format!("s{n:05}")), T1);
        }
        t.apply(&Activity::Deregister { session_id: "s00500".into() }, T2);
        t.apply(&Activity::Deregister { session_id: "s00700".into() }, T1);
        t.apply(&reg("new"), T2);
        assert_eq!(t.tasks().count(), MAX_TASKS);
        assert!(t.get("s00700").is_none() && t.get("s00500").is_some() && t.get("new").is_some());
    }

    #[test]
    fn sl04_git_reads_branch_head_worktree_and_dirty_and_none_outside_a_repository() {
        let root = std::env::temp_dir().join(format!("gruntas-tasks-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let root = root.canonicalize().unwrap();
        let git_ = |args: &[&str]| assert!(std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false"]).args(args).current_dir(&root).stdout(Stdio::null()).status().unwrap().success());
        git_(&["init", "-q", "-b", "trunk"]);
        let g = git(&root.join("sub")).unwrap().unwrap();
        assert_eq!((g.branch.as_deref(), g.head.as_deref(), g.worktree.as_str(), g.dirty), (Some("trunk"), None, root.to_str().unwrap(), false));
        std::fs::write(root.join("f"), "x").unwrap();
        assert!(git(&root).unwrap().unwrap().dirty, "untracked counts");
        git_(&["add", "f"]);
        git_(&["commit", "-q", "-m", "c"]);
        let g = git(&root).unwrap().unwrap();
        assert_eq!(g.head.as_ref().map(String::len), Some(40));
        assert!(!g.dirty);
        git_(&["checkout", "-q", "--detach"]);
        assert_eq!(git(&root).unwrap().unwrap().branch, None);
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        assert!(t.set_git("s", Some(g.clone())));
        assert!(!t.set_git("s", Some(g)));
        assert_eq!(t.get("s").unwrap().metadata.gruntas.worktree, Some(Field::harness(root.display().to_string())));
        assert!(t.set_git("s", None));
        assert_eq!(t.get("s").unwrap().metadata.gruntas.branch, None);
        assert_eq!(git(Path::new("/")), Some(None));
        assert_eq!(git(&root.join("gone")), Some(None), "a directory gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sl04_it_is_read_back_as_written_and_garbage_starts_empty() {
        let dir = std::env::temp_dir().join(format!("gruntas-tasks-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.agent_state("s", TaskState::Working, T1);
        t.save(&dir).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Tasks::load(&dir), t);
        std::fs::write(dir.join(FILE), b"{nope").unwrap();
        assert_eq!(Tasks::load(&dir), Tasks::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rl05_a_session_at_the_key_cap_stops_input_required_with_the_reason() {
        let id = "cccc0001-1111";
        let mut t = Tasks::default();
        t.apply(&launched(&id[..8]), T0);
        t.apply(&reg(id), T0);
        let k = crate::ladder::KeySpend { account: "claude:key".into(), baseline_usd: 4.0, cap_usd: 10.0 };
        assert_eq!(k.capped(13.9), None);
        let reason = k.capped(14.0).unwrap();
        assert!(t.capped(id, &reason, T1));
        assert_eq!(state(&t, id), (TaskState::InputRequired, Some(Provenance::Harness)));
        assert_eq!(t.get(id).unwrap().status.message.as_ref().unwrap().summary(), reason);
        assert!(t.is_capped(id));
        // Nor does its agent's report, a compaction, or the report's summary.
        t.apply(&report(id, TaskState::Completed), T1);
        t.apply(&reg(id), T1);
        let mut said = t.get(id).unwrap().clone();
        said.status.message = Some(gruntas_client::status::Message::text("m", "all done"));
        t.take_reported(&said);
        assert_eq!((state(&t, id).0, t.get(id).unwrap().status.message.as_ref().unwrap().summary()), (TaskState::InputRequired, reason.clone()));
        // No activity clears it, and once its turn ends its background
        // session is stopped.
        t.apply(&Activity::ToolEnd { session_id: id.into(), prompt: None, dir: None }, T1);
        assert!(t.to_stop(|_| None).0.is_empty(), "mid-turn");
        turn_end(&mut t, id, false);
        assert_eq!(state(&t, id).0, TaskState::InputRequired);
        assert_eq!(t.to_stop(|_| None).0.into_iter().map(|(i, _)| i).collect::<Vec<_>>(), ["cccc0001"]);
        // Its end, or its process gone, leaves it input-required.
        t.apply(&Activity::Deregister { session_id: id.into() }, T2);
        assert_eq!((state(&t, id).0, health(&t, id)), (TaskState::InputRequired, Health::NotServing));
        let mut gone = Tasks::default();
        gone.apply(&reg("g"), T0);
        gone.capped("g", &reason, T1);
        gone.vanished(|_| false, T2);
        assert_eq!(state(&gone, "g").0, TaskState::InputRequired);
        // Resumed (moved on by the person): at work again.
        gone.apply(&reg("g"), T2);
        assert_eq!(state(&gone, "g").0, TaskState::Working);
        assert_eq!(gone.get("g").unwrap().status.message, None, "the cap's reason goes with it");
        let back: Tasks = serde_json::from_slice(&t.to_json()).unwrap();
        assert_eq!(back, t, "kept across a restart");
    }

    /// RL04 (D6): a session continued on the other harness cancels the old
    /// Task, "continued on" the new one, which stays so as its harness
    /// ends; the new Task carries `continuedFrom` once it registers by its
    /// full id, or at once when it already has.
    #[test]
    fn rl04_a_continued_session_cancels_the_old_task_and_links_the_new() {
        let mut t = Tasks::default();
        t.apply(&reg("old"), T0);
        let continued = Activity::Continued { from: "old".into(), to: "075bf2a9".into() };
        assert!(t.apply(&continued, T1));
        let old = t.get("old").unwrap();
        assert_eq!((old.status.state, old.status.message.as_ref().map(Message::summary)), (TaskState::Canceled, Some("continued on 075bf2a9".into())));
        t.apply(&Activity::Deregister { session_id: "old".into() }, T2);
        assert_eq!((state(&t, "old").0, health(&t, "old")), (TaskState::Canceled, Health::NotServing), "its end leaves it canceled");
        t.apply(&reg("075bf2a9-1111-4222-8333-444455556666"), T2);
        let new = t.get("075bf2a9-1111-4222-8333-444455556666").unwrap();
        assert_eq!(new.metadata.gruntas.continued_from, Some(Field::harness("old".into())));
        assert!(t.continued.is_empty(), "the link is taken once");

        t.apply(&reg("already"), T0);
        t.apply(&Activity::Continued { from: "old".into(), to: "already".into() }, T1);
        assert_eq!(t.get("already").unwrap().metadata.gruntas.continued_from, Some(Field::harness("old".into())));
    }

    fn turn(t: &Tasks, id: &str) -> Option<(bool, String)> {
        t.get(id).unwrap().metadata.gruntas.turn.as_ref().map(|f| (f.value.ended, f.value.since.clone()))
    }

    /// W1-02 (D3, R-BRD-4): the published turn is set at the turn's end,
    /// cleared by the next activity, and a registration starts it going.
    #[test]
    fn w1_02_the_turn_is_published_ended_at_its_end_and_cleared_on_the_next_prompt() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        assert_eq!(turn(&t, "s"), Some((true, T0.into())), "registered, it waits at its first prompt");
        t.apply(&Activity::Active { session_id: "s".into() }, T0);
        assert_eq!(turn(&t, "s"), Some((false, T0.into())), "its first prompt starts its turn");
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T1);
        assert!(t.turn_end("s", false, T1));
        assert_eq!(turn(&t, "s"), Some((true, T1.into())));
        assert!(t.apply(&Activity::Active { session_id: "s".into() }, T2));
        assert_eq!(turn(&t, "s"), Some((false, T2.into())), "the next prompt clears it");
        // The A2A state is not what moves.
        assert_eq!(state(&t, "s").0, TaskState::Working);
    }

    /// Review: a session registered again while it waited at its prompt
    /// (a resume) waits there still; one registered mid-turn (compacted)
    /// works on.
    #[test]
    fn w1_02_a_resumed_session_waits_at_its_prompt() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&Activity::Active { session_id: "s".into() }, T0);
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T1);
        t.turn_end("s", false, T1);
        t.apply(&reg("s"), T2);
        assert_eq!(turn(&t, "s").map(|x| x.0), Some(true), "resumed, it waits");
        t.apply(&Activity::Active { session_id: "s".into() }, T2);
        assert_eq!(turn(&t, "s").map(|x| x.0), Some(false));
        t.apply(&reg("s"), T2);
        assert_eq!(turn(&t, "s").map(|x| x.0), Some(false), "compacted mid-turn, it works on");
    }

    /// W1-02: the Stop hook's reminder block is no end; the end after it is.
    #[test]
    fn w1_02_the_report_reminder_leaves_the_turn_going() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T1);
        t.turn_end("s", true, T1);
        assert_eq!(turn(&t, "s").map(|x| x.0), Some(false));
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T2);
        t.turn_end("s", true, T2);
        assert_eq!(turn(&t, "s").map(|x| x.0), Some(true), "the end after the reminder is the end");
    }

    /// W1-02 with D2: an agent's own input-required still wins over an
    /// ended turn on the board.
    #[test]
    fn w1_02_an_agent_reported_input_required_still_wins() {
        use gruntas_client::board::{group_of, Group, Session};
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&report("s", TaskState::InputRequired), T1);
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T1);
        t.turn_end("s", false, T1);
        let task = t.get("s").unwrap();
        assert_eq!(task.metadata.gruntas.turn.as_ref().map(|f| f.value.ended), Some(true));
        let now: jiff::Timestamp = T2.parse().unwrap();
        assert_eq!(group_of(&Session::of_task(task, "m", "m", Some(jiff::SignedDuration::from_secs(1)), now), now), Some(Group::NeedsYou));
    }

    /// W1-02 (D6): the title is the transcript's first prompt, its first
    /// line cut to 80 characters, set once; no prompt gives none.
    #[test]
    fn w1_02_the_title_is_the_first_prompt_set_once() {
        let long = "x".repeat(120);
        let transcript = format!(
            "{}\n{}\n",
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"meta"}}"#,
            serde_json::json!({"type": "user", "message": {"role": "user", "content": format!("{long}\nsecond line")}})
        );
        let first = crate::transcript_head::parse(transcript.as_bytes()).first_prompt;
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        assert!(t.untitled("s"));
        assert!(t.set_title("s", first.as_deref()));
        let title = t.get("s").unwrap().metadata.gruntas.title.clone().unwrap().value;
        assert_eq!(title, "x".repeat(gruntas_client::board::TITLE_CHARS));
        assert!(!t.set_title("s", Some("a later prompt")), "set once");
        assert!(!t.untitled("s"));
        let mut u = Tasks::default();
        u.apply(&reg("u"), T0);
        let none = crate::transcript_head::parse(br#"{"type":"summary"}"#).first_prompt;
        assert!(!u.set_title("u", none.as_deref()));
        assert!(u.get("u").unwrap().metadata.gruntas.title.is_none());
    }

    /// W1-02: a permission prompt says what it asks, until it is answered.
    #[test]
    fn w1_02_a_permission_prompt_says_what_it_asks() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&Activity::PermissionRequest { session_id: "s".into(), tool_name: Some("Bash".into()), tool_input: Some(serde_json::json!({"command": "cargo test\nrm -rf /"})) }, T1);
        assert_eq!(t.get("s").unwrap().metadata.gruntas.waiting_on, Some(Field::harness("Bash(cargo test)".into())));
        t.apply(&Activity::Active { session_id: "s".into() }, T2);
        assert_eq!(t.get("s").unwrap().metadata.gruntas.waiting_on, None);
    }

    /// W1-02 (D6): the title, the turn and what a session waits on travel
    /// only inside the sealed board: never in the clear-text counts, nor
    /// in a shared project's status line.
    #[test]
    fn w1_02_neither_field_is_in_clear_text() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.set_title("s", Some("a secret first prompt"));
        t.apply(&Activity::PermissionRequest { session_id: "s".into(), tool_name: Some("Bash".into()), tool_input: Some(serde_json::json!({"command": "secret-cmd"})) }, T1);
        let task = t.get("s").unwrap().clone();
        let board = gruntas_client::status::Board { device: "d".into(), published_at: T1.into(), sessions: vec!["s".into()], tasks: vec![task.clone()], load_history: Vec::new() };
        let counts = serde_json::to_string(&gruntas_client::status::Counts::of(&board)).unwrap();
        let shared = serde_json::to_string(&crate::sync::project_share::status_line(&task)).unwrap();
        for clear in [counts, shared] {
            assert!(!clear.contains("secret") && !clear.contains("\"turn\"") && !clear.contains("title"), "{clear}");
        }
    }

    /// W1-02 (R-BRD-4): twenty turn ends in a second publish one board.
    #[test]
    fn w1_02_a_burst_of_turns_sends_one_board() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        let mut c = crate::sync::boards::Coalescer::default();
        let start = std::time::Instant::now();
        let mut published = 0;
        for i in 0..20u64 {
            let now = format!("2026-11-23T12:00:0{}Z", i / 10);
            t.apply(&Activity::Active { session_id: "s".into() }, &now);
            t.apply(&Activity::TurnEnd { session_id: "s".into() }, &now);
            t.turn_end("s", false, &now);
            let tasks: Vec<Task> = t.tasks().cloned().collect();
            let at = start + std::time::Duration::from_millis(i * 50);
            if c.due(&tasks, at) {
                c.sent(tasks, at);
                published += 1;
            }
        }
        assert_eq!(published, 1);
    }

    /// W1-03 (D7): a registration with no harness process goes Quiet after
    /// two hours of silence, and back to Running on new activity.
    #[test]
    fn w1_03_a_registration_without_a_process_goes_quiet_after_two_hours() {
        use gruntas_client::board::{group_of, Group, Session};
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&Activity::Active { session_id: "s".into() }, T0);
        let at = |secs: i64| T0.parse::<jiff::Timestamp>().unwrap() + jiff::SignedDuration::from_secs(secs);
        let group = |t: &Tasks, now: jiff::Timestamp| {
            let task = t.get("s").unwrap();
            let last: jiff::Timestamp = task.metadata.gruntas.last_activity.as_ref().unwrap().value.parse().unwrap();
            group_of(&Session::of_task(task, "m", "m", Some(now.duration_since(last)), now), now)
        };
        let two_hours = UNWATCHED_QUIET.as_secs() as i64;
        assert!(!t.quiet_unwatched(|_| true, |_| None, at(two_hours - 1)));
        assert!(!t.quiet_unwatched(|_| true, |_| Some(at(two_hours)), at(two_hours)), "its transcript was written");
        assert!(!t.quiet_unwatched(|_| false, |_| None, at(two_hours)), "a watched process is the prune's");
        assert_eq!(group(&t, at(two_hours)), Some(Group::Running));
        assert!(t.quiet_unwatched(|_| true, |_| None, at(two_hours)));
        assert_eq!(group(&t, at(two_hours)), Some(Group::Quiet));
        // Its transcript written again: back.
        assert!(t.quiet_unwatched(|_| true, |_| Some(at(two_hours + 30)), at(two_hours + 30)));
        assert_eq!(health(&t, "s"), Health::Serving);
        assert!(t.quiet_unwatched(|_| true, |_| None, at(2 * two_hours)));
        let later = at(2 * two_hours + 60).to_string();
        t.apply(&Activity::Active { session_id: "s".into() }, &later);
        assert_eq!(health(&t, "s"), Health::Serving, "a hook brings it back");
        assert_eq!(group(&t, at(2 * two_hours + 60)), Some(Group::Running));
    }

    /// Review (W1 D3, D7): a session registered and not yet prompted waits
    /// at its prompt: Ready, not made Quiet after two hours.
    #[test]
    fn w1_03_a_fresh_session_without_a_process_stays_ready() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        let late = T0.parse::<jiff::Timestamp>().unwrap() + jiff::SignedDuration::from_secs(UNWATCHED_QUIET.as_secs() as i64);
        assert!(!t.quiet_unwatched(|_| true, |_| None, late));
        assert_eq!(health(&t, "s"), Health::Serving);
    }

    /// Review (W1 D7): a session waiting on the person's answer, its turn
    /// over, goes quiet too once silent: a gone process never answers.
    #[test]
    fn w1_03_a_waiting_session_without_a_process_goes_quiet_too() {
        let mut t = Tasks::default();
        t.apply(&reg("s"), T0);
        t.apply(&report("s", TaskState::InputRequired), T0);
        t.apply(&Activity::TurnEnd { session_id: "s".into() }, T0);
        t.turn_end("s", false, T0);
        let late = T0.parse::<jiff::Timestamp>().unwrap() + jiff::SignedDuration::from_secs(UNWATCHED_QUIET.as_secs() as i64);
        assert!(t.quiet_unwatched(|_| true, |_| None, late));
        assert_eq!(health(&t, "s"), Health::Unknown);
        // One merely Ready stays as it is.
        let mut r = Tasks::default();
        r.apply(&reg("r"), T0);
        r.apply(&Activity::TurnEnd { session_id: "r".into() }, T0);
        r.turn_end("r", false, T0);
        assert!(!r.quiet_unwatched(|_| true, |_| None, late));
    }

    /// Review: quiet for its silence is not gone: a launched session is
    /// still stopped once done, and still holds a restart.
    #[test]
    fn w1_03_a_quiet_launched_session_is_still_stopped_and_still_at_work() {
        let id = "aaaa0001-1111";
        let mut t = Tasks::default();
        t.apply(&launched(&id[..8]), T0);
        t.apply(&reg(id), T0);
        t.apply(&Activity::Active { session_id: id.into() }, T0);
        let late = T0.parse::<jiff::Timestamp>().unwrap() + jiff::SignedDuration::from_secs(UNWATCHED_QUIET.as_secs() as i64);
        assert!(t.quiet_unwatched(|_| true, |_| None, late));
        assert_eq!(t.at_work(), 1, "it still holds a restart");
        t.apply(&report(id, TaskState::Completed), T1);
        turn_end(&mut t, id, false);
        assert_eq!(t.to_stop(|_| None).0.len(), 1, "and is stopped once done");
    }
}
