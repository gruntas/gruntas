//! The designated daemon (the assistant's spec, D2, D4, D7, D14, R-AST-2):
//! where the merged slices meet in a running `gruntas host serve`. On the
//! machine the assistant record designates (this device, under the current
//! epoch, its lease not lapsed), and only there, a thread of its own
//! (`gruntas-assistant`, beside the presence publisher) looks every `TICK`
//! (`Designated::look`):
//!
//! - both records read again when their revision changed (`Keeper`); not
//!   designated, it does nothing more;
//! - after a move, the previous designation's ledger head adopted
//!   (`Ledger::adopt`) while the notebook held is the one adopted from it;
//! - a pause the person lifted with `gruntas assistant resume` lifted in the
//!   notebook (`caps::resume`, once `designation::pause_lifted` says so);
//! - the schedule (`triggers::Triggers`): changes collected from the machines
//!   in the designation's reach every 2 minutes and after a presence change,
//!   batched, the brief at its time, the person's asked brief, the evening
//!   wrap at its time, follow-ups;
//! - every list change collected counted for the status line
//!   (`status::changed`), and the decisions seen taken into shadow mode
//!   (`shadow::Writer::observe`) whenever one opened, closed or changed;
//! - each run the schedule starts, one at a time (`TURN`): counted first
//!   (`caps::start_run`, refused while paused), then run through AS04's
//!   `Runner` with the designation's account's adapter (`adapter`), its
//!   tools exactly the assistant's (`RunTools`), every call written to the
//!   ledger (`Ledgered`); after it, the brief or wrap kept (`keep`) and,
//!   when the schedule started it, rung (`sync::rings`), the follow-up
//!   that started it dropped, and the ledger's head written into the
//!   notebook;
//! - each plan the person approved with `gruntas ok`, in force, carried out
//!   step by step (`sync::plans::carry_out`, AS12), each step written to the
//!   ledger.
//!
//! The machines are reached through `Fleet`: on a running daemon, this
//! machine's own handlers for itself and host commands through the registry
//! for the others (`Daemon`; a plan step goes through the registry even to
//! this machine, as its target's handler needs the command's own path); in
//! a test, whatever answers.
//!
//! The person's `/gruntas` requests (AS15, `sync::assistant`) take `TURN`
//! too, so a request never runs beside one of these.

use super::records::{Keeper, Reader};
use super::triggers::{Machines, Starter, Trigger, Triggers};
use crate::assistant::ledger::{Ledger, Ledgered};
use crate::assistant::repo::{Ask, Repository};
use crate::assistant::rules::Rules;
use crate::assistant::shadow::{Shadow, Writer};
use crate::assistant::{
    Adapter, Inputs, OpenDecision, RUN_LIMIT, RunError, RunKind, Runner, Tools, caps, keep, status,
};
use crate::engine::BoxFuture;
use gruntas_client::assistant::basis::Cites;
use gruntas_client::assistant::designation::{lease_lapses, pause_lifted};
use gruntas_client::assistant::{
    AssistantRecord, Designation, FollowUp, FollowUpOn, MAX_FOLLOW_UPS, Notebook, RecordStore,
    Step, plans, tool,
};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::host_command::{ChangesSince, HostAnswer, HostCommand, ListsQuery};
use gruntas_client::lists::{
    DecisionState, ListsPage, MAX_NAME, MAX_NOTE, clean, kind_shaped, required,
};
use gruntas_client::ring::Class;
use gruntas_client::user_key::UserKeys;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How often the designated daemon looks: the schedule's own times are its
/// (`triggers::COLLECT_EVERY`, `BATCH`), this is only how finely they fall.
pub const TICK: Duration = Duration::from_secs(10);

/// `TICK`, or a quarter of a test's shorter collection (`triggers::Pace`),
/// so its times fall as finely as D2's do.
fn tick() -> Duration {
    let every = super::triggers::Pace::from_env()
        .collect_every
        .unsigned_abs();
    TICK.min(every / 4).max(Duration::from_secs(1))
}

/// How soon after its run started a follow-up may come due, and how late.
pub const FOLLOW_UP_SOONEST: jiff::SignedDuration = jiff::SignedDuration::from_mins(5);
pub const FOLLOW_UP_LATEST: jiff::SignedDuration = jiff::SignedDuration::from_hours(30 * 24);

/// How much of the notebook the follow-ups may take, as JSON: well inside
/// D3's 256 KB, beside the briefs' room (`assistant::keep`).
pub const FOLLOW_UPS_ROOM: usize = 32 * 1024;

/// Why a plan step was not sent this time (`Designated::carry_out`).
const ANSWERED: &str = "step_answered";
const OFFLINE: &str = "host_offline";
const NOT_IN_REACH: &str = "not_in_reach";

/// What a page of the store's lists starts with, in the lists tool.
const STORE_PAGE: &str = "store/";

/// The most pages of one machine's lists read for one look.
const LIST_PAGES: usize = 16;

/// One run of the assistant at a time on this machine (D2), whatever
/// started it: the schedule's runs here, and the person's requests.
pub static TURN: Mutex<()> = Mutex::new(());

/// How many of the person's chat requests wait for `TURN` now: the
/// schedule's runs let them go first (D20, "ahead of scheduled runs").
static CHAT_WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A chat request waiting for the turn, as long as it is held.
pub(crate) struct ChatWaiting;

impl ChatWaiting {
    pub(crate) fn new() -> ChatWaiting {
        CHAT_WAITING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        ChatWaiting
    }
}

impl Drop for ChatWaiting {
    fn drop(&mut self) {
        CHAT_WAITING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The turn, for a run the schedule or a plan started: taken only while no
/// chat request waits for it.
pub(crate) fn scheduled_turn() -> std::sync::MutexGuard<'static, ()> {
    loop {
        if CHAT_WAITING.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            match TURN.try_lock() {
                Ok(g) => return g,
                Err(std::sync::TryLockError::Poisoned(p)) => return p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {}
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// How the designated daemon reaches the person's machines.
pub trait Fleet: Sync {
    /// The machines announced online now, device ids in hex.
    fn online(&self) -> Vec<String>;
    /// `command` asked of the machine `to` (this one included), and its
    /// answer; `Err` is `(code, message)`.
    fn ask(&self, to: &DeviceId, command: &HostCommand) -> Result<HostAnswer, (String, String)>;
    /// `machine`'s changes after `since`, read from its change log in the
    /// store, when its state is read there (central state D21, D22: it
    /// announces the `state` capability, or the store holds its records),
    /// online or not; none: it is asked.
    fn stored_changes(&self, _machine: &str, _since: &str) -> Option<Result<ChangesSince, String>> {
        None
    }
    /// Whether `machine`'s lists are read from the store (central state
    /// D4, D22): it is never asked for them.
    fn in_store(&self, _machine: &str) -> bool {
        false
    }
    /// Every decision in the store's lists, each with the machine hosting
    /// its list's holder; none: the store's lists are not read.
    fn stored_decisions(&self) -> Option<Vec<OpenDecision>> {
        None
    }
    /// The store's lists as `q` asks, one page; none: not read.
    fn stored_lists(&self, _q: &ListsQuery) -> Option<Result<ListsPage, String>> {
        None
    }
}

/// How a run's adapter is made for the designation (`account_adapter`).
pub type MakeAdapter<'a> = dyn Fn(&Designation) -> Result<Box<dyn Adapter>, RunError> + Sync + 'a;

/// What one look works with: this device and the person's keys, the
/// registry the records are on, the machines, this daemon's directory
/// (the schedule, the ledger and the runs' directory are kept there) and
/// how a run's adapter is made for the designation.
pub struct World<'a> {
    pub me: DeviceId,
    pub person: &'a str,
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
    pub signing: &'a SigningKey,
    pub store: &'a (dyn RecordStore + Sync),
    pub fleet: &'a dyn Fleet,
    pub dir: &'a Path,
    pub adapter: &'a MakeAdapter<'a>,
}

impl<'a> World<'a> {
    fn reader(&self) -> Reader<'a> {
        Reader {
            person: self.person,
            keys: self.keys,
            chain: self.chain,
        }
    }
}

/// A run the schedule started, and how it ended: the run's output, or why
/// it gave none (paused, refused, failed, timed out).
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    pub trigger: Trigger,
    pub kind: RunKind,
    /// The run's name in the ledger; empty for one never started.
    pub run: String,
    pub ended: Result<String, String>,
}

/// The designated daemon's state across looks.
pub struct Designated {
    me: DeviceId,
    home: Option<PathBuf>,
    keeper: Keeper,
    tz: TimeZone,
    triggers: Option<Triggers>,
    online: Option<Vec<String>>,
    /// The previous designation's ledger head adopted last.
    adopted: Option<String>,
    limit: Duration,
    /// The approved plans' steps a target answered (or that can't be
    /// sent): never sent again by this daemon.
    answered: HashSet<(String, u32)>,
    /// Set when the daemon stops: no further run of a look starts.
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// What host.log was told since, so a repeat is said once.
    said: HashSet<String>,
}

impl Designated {
    /// For the device `me`, its records kept in `home` (`Keeper::new`),
    /// telling the time in `tz` (the system's).
    pub fn new(me: DeviceId, home: Option<PathBuf>, tz: TimeZone) -> Designated {
        Designated {
            me,
            keeper: Keeper::new(me, home.clone()),
            home,
            tz,
            triggers: None,
            online: None,
            adopted: None,
            limit: RUN_LIMIT,
            answered: HashSet::new(),
            stop: None,
            said: HashSet::new(),
        }
    }

    /// Stopping when `stop` is set, between one run and the next.
    pub fn stopping(mut self, stop: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Designated {
        self.stop = Some(stop);
        self
    }

    /// With another run limit than `RUN_LIMIT`: for tests.
    pub fn limited(mut self, limit: Duration) -> Designated {
        self.limit = limit;
        self
    }

    /// The records as this daemon last read them.
    pub fn keeper(&self) -> &Keeper {
        &self.keeper
    }

    /// One look at `now` (module docs). Answers the runs started, in order.
    pub fn look(&mut self, w: &World<'_>, now: Timestamp) -> Vec<Ran> {
        // A look on records that did not read would judge, adopt and
        // schedule on what may be stale: none this time. (A record refused
        // is said once per revision, so it costs one look; a registry that
        // doesn't answer stops the looks until it does, as it would every
        // notebook write.)
        let problems = self.keeper.refresh(w.store, &w.reader());
        if !problems.is_empty() {
            for p in problems {
                self.say(format!("the assistant's records were not read: {p}"));
            }
            return Vec::new();
        }
        let record = self
            .keeper
            .assistant()
            .map(|o| o.record.clone())
            .unwrap_or_default();
        let Some(d) = designated(&record, &self.me, now).cloned() else {
            return Vec::new();
        };
        let notebook = self.notebook();
        // Adopted from the previous designation, and not yet written under
        // this one: its ledger continues here (D4).
        if notebook.epoch < d.epoch
            && let Some(head) = notebook.ledger_head.clone()
            && self.adopted.as_ref() != Some(&head)
        {
            let adopted = {
                let _turn = scheduled_turn();
                Ledger::adopt(w.dir, &head, now)
            };
            match adopted {
                Ok(_) => self.adopted = Some(head),
                Err(e) => {
                    // No run without its ledger.
                    self.say(format!(
                        "the previous machine's ledger could not be continued here: {e}"
                    ));
                    return Vec::new();
                }
            }
        }
        if notebook
            .pause
            .as_ref()
            .is_some_and(|p| pause_lifted(p, &record))
        {
            self.write(w, now, |n| {
                if n.pause.as_ref().is_some_and(|p| pause_lifted(p, &record)) {
                    caps::resume(n);
                }
            });
        }
        let mut online = w.fleet.online();
        online.iter_mut().for_each(|m| m.make_ascii_lowercase());
        online.sort();
        let mut reach = Reach {
            fleet: w.fleet,
            reach: d.reach.clone(),
            online: online.clone(),
            me: self.me.to_string(),
        };
        self.carry_out(w, &record, &reach, now);
        let triggers = self
            .triggers
            .get_or_insert_with(|| Triggers::load(w.dir, self.tz.clone()));
        if self.online.as_ref().is_some_and(|o| *o != online) {
            triggers.presence_changed();
        }
        self.online = Some(online);
        let mut queue = Queue::default();
        let follow_ups = self
            .keeper
            .notebook()
            .map(|o| o.record.follow_ups.clone())
            .unwrap_or_default();
        triggers.tick(
            now,
            record.brief_time().unwrap_or(&d.brief),
            &follow_ups,
            &reach,
            &mut queue,
        );
        triggers.asked(now, record.brief_asked.as_deref(), &mut queue);
        triggers.wrap(now, record.wrap_at.as_deref(), &mut queue);
        let seen = triggers.take_seen();
        if !seen.is_empty() {
            let changes: Vec<_> = seen.iter().map(|c| c.change.clone()).collect();
            self.write(w, now, |n| status::changed(n, &changes));
            // A run takes the decisions in itself, just before it starts.
            if queue.0.is_empty()
                && seen
                    .iter()
                    .any(|c| c.change.list.as_ref().is_some_and(|l| l.decision.is_some()))
            {
                let all = reach.decisions();
                self.observe(w, now, &all);
            }
        }
        let (mut record, mut d) = (record, d);
        let mut ran = Vec::new();
        for (nth, t) in queue.0.into_iter().enumerate() {
            // Each run judged again, on the records read again: a stop, a
            // move, an `off`, a lapsed lease or records that did not read
            // start nothing more; a plan approved meanwhile is carried out.
            if nth > 0 {
                let Some((r, nd)) = self.rejudge(w, now) else {
                    break;
                };
                (record, d) = (r, nd);
                reach.reach = d.reach.clone();
                self.carry_out(w, &record, &reach, now);
            }
            ran.push(self.run(w, &record, &d, t, nth, &reach, now));
        }
        if !ran.is_empty()
            && let Some((r, _)) = self.rejudge(w, now)
        {
            self.carry_out(w, &r, &reach, now);
        }
        ran
    }

    /// The records read again and the designation judged again: none when
    /// the daemon is stopping, they did not read, or this machine is no
    /// longer the designated one.
    fn rejudge(&mut self, w: &World<'_>, now: Timestamp) -> Option<(AssistantRecord, Designation)> {
        if self
            .stop
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst))
            || !self.keeper.refresh(w.store, &w.reader()).is_empty()
        {
            return None;
        }
        let record = self.keeper.assistant()?.record.clone();
        let d = designated(&record, &self.me, now)?.clone();
        Some((record, d))
    }

    /// Each plan the person approved and in force carried out
    /// (`sync::plans::carry_out`): each of its steps not yet answered sent
    /// to the machine it names, the plan judged in force again before each
    /// (a move or an `off` stops it), each step sent written to the ledger.
    /// A step to a machine offline now waits for a later look, and one that
    /// got no answer is sent again while the approval is in force: a target
    /// runs a step at most once, so one sent again is refused there, as is
    /// one sent again after a restart.
    fn carry_out(
        &mut self,
        w: &World<'_>,
        record: &AssistantRecord,
        reach: &Reach<'_>,
        now: Timestamp,
    ) {
        self.answered
            .retain(|(p, _)| record.plans.iter().any(|a| a.plan == *p));
        let notebook = self.notebook();
        let due: Vec<_> = record
            .plans
            .iter()
            .filter(|a| plans::in_force(record, &a.plan, now).is_some())
            .filter_map(|a| notebook.plans.iter().find(|p| p.id == a.plan).cloned())
            .filter(|p| {
                (0..p.steps.len() as u32).any(|i| !self.answered.contains(&(p.id.clone(), i)))
            })
            .collect();
        for plan in due {
            let _turn = scheduled_turn();
            let ledger = match Ledger::open(w.dir, now) {
                Ok(l) => l,
                Err(e) => {
                    self.say(format!("plan {} was not carried out: this machine's ledger could not be opened: {e}", clean(&plan.id)));
                    continue;
                }
            };
            let (me, keeper, answered) = (self.me, &mut self.keeper, &self.answered);
            let mut in_force = || {
                let _ = keeper.refresh(w.store, &w.reader());
                keeper.assistant().is_some_and(|o| {
                    designated(&o.record, &me, now).is_some()
                        && plans::in_force(&o.record, &plan.id, now).is_some()
                })
            };
            let mut send = |to: &DeviceId, c: HostCommand| -> super::plans::Answered {
                let index = match &c {
                    HostCommand::PlanStep(r) => match r.basis.cites {
                        Cites::Step { index, .. } => index,
                        _ => u32::MAX,
                    },
                    _ => u32::MAX,
                };
                let m = to.to_string();
                if answered.contains(&(plan.id.clone(), index)) {
                    Err((ANSWERED.into(), String::new()))
                } else if !reach.reach.iter().any(|r| r.eq_ignore_ascii_case(&m)) {
                    Err((
                        NOT_IN_REACH.into(),
                        format!("machine {m} is not one the assistant reaches"),
                    ))
                } else if !reach.up(&m) {
                    Err((OFFLINE.into(), format!("machine {m} is offline")))
                } else {
                    w.fleet.ask(to, &c)
                }
            };
            let sent = super::plans::carry_out(&plan, record.epoch, &mut in_force, &mut send);
            for s in &sent {
                let outcome = match &s.answer {
                    Err((code, _)) if code == ANSWERED || code == OFFLINE => continue,
                    Ok(HostAnswer::Refused { code, .. }) => format!("refused: {code}"),
                    Ok(_) => "ok".to_string(),
                    Err((code, _)) if code == NOT_IN_REACH => format!("refused: {code}"),
                    Err((code, _)) => format!("not answered: {code}"),
                };
                // Answered (or never sendable): not sent again.
                if !outcome.starts_with("not answered") {
                    self.answered.insert((plan.id.clone(), s.index));
                }
                // A step refused has failed: rung (the Telegram spec, D7).
                // Not one refused as used: a step done before this daemon
                // restarted, sent again since `answered` is not kept.
                if outcome.starts_with("refused")
                    && outcome
                        != format!(
                            "refused: {}",
                            gruntas_client::assistant::basis::BasisRefusal::Used.code()
                        )
                {
                    let item = crate::sync::rings::Item::PlanStep {
                        plan: plan.id.clone(),
                        step: s.index,
                    };
                    let spoken = crate::sync::chat::plain(
                        None,
                        "Plan failed",
                        &format!(
                            "Step {} of the plan failed: {}.",
                            s.index + 1,
                            outcome.trim_start_matches("refused: ")
                        ),
                    );
                    if let Err(e) = crate::sync::rings::ring_saying(
                        w.dir,
                        Class::PlanFailed,
                        1,
                        item,
                        &format!("plan_failed:{}:{}", plan.id, s.index),
                        now,
                        Some(spoken),
                    ) {
                        self.say(format!("a failed plan step was not rung: {e}"));
                    }
                }
                if let Err(e) = ledger.record(
                    &plan.id,
                    "planStep",
                    &json!({ "plan": plan.id, "step": s.index + 1 }),
                    &outcome,
                    Timestamp::now(),
                ) {
                    self.say(format!(
                        "a plan step's entry could not be written to the ledger: {e}"
                    ));
                }
            }
            let head = ledger.head();
            self.write(w, now, |n| n.ledger_head = head.clone());
        }
    }

    fn notebook(&self) -> Notebook {
        self.keeper
            .notebook()
            .map(|o| o.record.clone())
            .unwrap_or_default()
    }

    /// The notebook changed by `change` and written; a failure said once.
    fn write(&mut self, w: &World<'_>, now: Timestamp, change: impl FnMut(&mut Notebook)) -> bool {
        let written = Writer {
            keeper: &mut self.keeper,
            store: w.store,
            reader: w.reader(),
            signing: w.signing,
        }
        .update(now, change);
        match written {
            Ok(_) => true,
            Err(p) => {
                self.say(format!("the assistant's notebook was not written: {p}"));
                false
            }
        }
    }

    fn observe(&mut self, w: &World<'_>, now: Timestamp, decisions: &[OpenDecision]) {
        let observed = Writer {
            keeper: &mut self.keeper,
            store: w.store,
            reader: w.reader(),
            signing: w.signing,
        }
        .observe(now, decisions);
        if let Err(p) = observed {
            self.say(format!(
                "the decisions answered were not taken into the notebook: {p}"
            ));
        }
    }

    /// One run `trigger` started, as the module docs say. A follow-up
    /// that started it is dropped from the notebook whether it ran or not:
    /// the schedule never starts one twice, so one left would only hold a
    /// place.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        w: &World<'_>,
        record: &AssistantRecord,
        d: &Designation,
        trigger: Trigger,
        nth: usize,
        reach: &Reach<'_>,
        now: Timestamp,
    ) -> Ran {
        let (kind, by) = match &trigger {
            Trigger::Changes(_) => (RunKind::Triage, caps::Started::Changes),
            Trigger::Brief { .. } => (RunKind::Brief, caps::Started::Schedule),
            Trigger::Asked { .. } => (RunKind::Brief, caps::Started::Request),
            Trigger::Wrap => (RunKind::Wrap, caps::Started::Schedule),
            Trigger::FollowUp(_) => (RunKind::Triage, caps::Started::FollowUp),
        };
        let follow_up = match &trigger {
            Trigger::FollowUp(f) => Some(f.clone()),
            _ => None,
        };
        let drop_follow_up = |n: &mut Notebook| {
            if let Some(f) = &follow_up {
                n.follow_ups.retain(|g| g != f);
            }
        };
        // The decisions as they are now, taken into shadow mode whether the
        // run starts or not.
        let all = reach.decisions();
        self.observe(w, now, &all);
        let tz = self.tz.clone();
        let mut paused = None;
        let counted = self.write(w, now, |n| {
            paused = caps::start_run(n, by, now, &tz).err();
            if paused.is_some() {
                drop_follow_up(n);
            }
        });
        let started = match (counted, paused) {
            (false, _) => Err("the run was not counted, so it was not started".to_string()),
            (true, Some(p)) => {
                return Ran {
                    trigger,
                    kind,
                    run: String::new(),
                    ended: Err(p.to_string()),
                };
            }
            (true, None) => (w.adapter)(d).map_err(|e| e.to_string()),
        };
        let adapter = match started {
            Ok(a) => a,
            Err(why) => {
                self.write(w, now, drop_follow_up);
                return Ran {
                    trigger,
                    kind,
                    run: String::new(),
                    ended: Err(why),
                };
            }
        };
        let open: Vec<OpenDecision> = all
            .into_iter()
            .filter(|o| o.decision.state == DecisionState::Open)
            .collect();
        let notebook = self.notebook();
        let (changes, gaps) = match &trigger {
            Trigger::Changes(batch) => (
                batch
                    .iter()
                    .filter_map(|c| serde_json::to_value(c).ok())
                    .collect(),
                Vec::new(),
            ),
            Trigger::Brief { gaps } | Trigger::Asked { gaps } => (Vec::new(), gaps.clone()),
            Trigger::Wrap => (Vec::new(), Vec::new()),
            Trigger::FollowUp(f) => (vec![json!({ "followUp": f })], Vec::new()),
        };
        let inputs = Inputs {
            decisions: open,
            changes,
            record: Some(record.clone()),
            notebook: Some(notebook.clone()),
            gaps,
            ..Inputs::default()
        };
        // Named apart from the look's other runs, which share its time.
        let nth = if nth == 0 {
            String::new()
        } else {
            format!("-{nth}")
        };
        let run = format!("{}-{}{nth}", word(kind), now.as_millisecond());
        // The ledger's head written while the turn is still held, so a run
        // after this one never has its head overwritten by this one's.
        let _turn = scheduled_turn();
        let ledger = match Ledger::open(w.dir, now) {
            Ok(l) => l,
            Err(e) => {
                self.write(w, now, drop_follow_up);
                return Ran {
                    trigger,
                    kind,
                    run: String::new(),
                    ended: Err(format!("this machine's ledger could not be opened: {e}")),
                };
            }
        };
        let ended = self.serve(
            w, now, &ledger, &run, kind, &inputs, adapter, reach, record, &notebook,
        );
        let head = ledger.head();
        let id = format!("b{}{nth}", now.as_millisecond());
        let at = now.to_string();
        let kept = self.write(w, now, |n| {
            if let Ok(end) = &ended {
                keep(kind, &inputs, &end.output, &id, &at, n);
            }
            drop_follow_up(n);
            n.ledger_head = head.clone();
        });
        // The scheduled brief and the wrap, kept, ring (the Telegram spec,
        // D7, D13); a brief the person asked for is answered where they
        // asked.
        let rung = match kind {
            RunKind::Brief => Some((
                Class::Brief,
                "Brief",
                crate::sync::rings::Item::Brief { brief: id.clone() },
            )),
            RunKind::Wrap => Some((
                Class::Wrap,
                "Evening wrap",
                crate::sync::rings::Item::Wrap { wrap: id.clone() },
            )),
            _ => None,
        };
        if let Some((class, label, item)) =
            rung.filter(|_| kept && ended.is_ok() && by == caps::Started::Schedule)
            && let Err(e) = {
                // Their full text, which the chat splits across messages (D8).
                let spoken = ended
                    .as_ref()
                    .ok()
                    .map(|end| crate::sync::chat::plain(None, label, &end.output));
                crate::sync::rings::ring_saying(
                    w.dir,
                    class,
                    1,
                    item,
                    &format!("{}:{}:{id}", class.as_str(), self.me),
                    now,
                    spoken,
                )
            }
        {
            self.say(format!("the {} was not rung: {e}", word(kind)));
        }
        Ran {
            trigger,
            kind,
            run,
            ended: ended.map(|e| e.output).map_err(|e| e.to_string()),
        }
    }

    /// The run itself, its tools answered by `RunTools` through `ledger`.
    #[allow(clippy::too_many_arguments)]
    fn serve(
        &self,
        w: &World<'_>,
        started: Timestamp,
        ledger: &Ledger,
        run: &str,
        kind: RunKind,
        inputs: &Inputs,
        adapter: Box<dyn Adapter>,
        reach: &Reach<'_>,
        record: &AssistantRecord,
        notebook: &Notebook,
    ) -> Result<crate::assistant::RunEnd, RunError> {
        // Each tool writes the notebook through a keeper of its own: each
        // write re-reads what another wrote (`Keeper::update_notebook`).
        let (mut ks, mut kr, mut kf) = (
            Keeper::new(self.me, self.home.clone()),
            Keeper::new(self.me, self.home.clone()),
            Keeper::new(self.me, self.home.clone()),
        );
        let writer = |k| Writer {
            keeper: k,
            store: w.store,
            reader: w.reader(),
            signing: w.signing,
        };
        let fleet = w.fleet;
        let send = Box::new(move |to: &DeviceId, c: HostCommand| fleet.ask(to, &c));
        let ask = |machine: Option<String>,
                   c: HostCommand|
         -> BoxFuture<'static, Result<HostAnswer, String>> {
            let answered = reach.owner_of(machine.as_deref(), &c);
            Box::pin(async move { answered })
        };
        let ask: &Ask<'_> = &ask;
        let tools = RunTools {
            started,
            limit: self.limit,
            shadow: Shadow::new(&inputs.decisions, writer(&mut ks)),
            rules: Rules::new(self.me, &inputs.decisions, writer(&mut kr), send)
                .clocked(Timestamp::now, self.tz.clone()),
            repository: Repository { ask },
            own: Mutex::new(writer(&mut kf)),
            reads: Reads {
                reach,
                chain: w.chain,
                ledger_dir: w.dir,
                record,
                notebook,
                decisions: &inputs.decisions,
            },
        };
        let ledgered = Ledgered {
            ledger,
            run: run.to_string(),
            tools: &tools,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RunError::Failed(format!("no runtime for the run: {e}")))?;
        runtime.block_on(Runner::limited(adapter, self.limit).run(kind, inputs, &ledgered))
    }

    fn say(&mut self, line: String) {
        if self.said.insert(line.clone()) {
            eprintln!("gruntas: {line}");
        }
    }
}

/// The designation in `record` when it is `me`'s (as `Keeper` judges the
/// notebook's writer), under the current epoch, its lease not lapsed at
/// `now`.
pub fn designated<'r>(
    record: &'r AssistantRecord,
    me: &DeviceId,
    now: Timestamp,
) -> Option<&'r Designation> {
    record
        .current()
        .filter(|d| d.device == me.to_string() && lease_lapses(d).is_some_and(|at| now <= at))
}

fn word(kind: RunKind) -> &'static str {
    match kind {
        RunKind::Triage => "triage",
        RunKind::Brief => "brief",
        RunKind::Wrap => "wrap",
        RunKind::Request => "request",
        RunKind::Plan => "plan",
    }
}

/// What the schedule started in one look, run after it.
#[derive(Default)]
struct Queue(Vec<Trigger>);

impl Starter for Queue {
    fn start(&mut self, trigger: Trigger) {
        self.0.push(trigger);
    }
}

/// The machines in the designation's reach, as one look sees them.
struct Reach<'a> {
    fleet: &'a dyn Fleet,
    reach: Vec<String>,
    /// Lowercase hex, sorted.
    online: Vec<String>,
    me: String,
}

impl Reach<'_> {
    /// Whether `machine` can be asked: this one, or one announced online.
    fn up(&self, machine: &str) -> bool {
        machine.eq_ignore_ascii_case(&self.me)
            || self.online.iter().any(|o| o.eq_ignore_ascii_case(machine))
    }

    fn ask(&self, machine: &str, command: &HostCommand) -> Result<HostAnswer, String> {
        if !self.up(machine) {
            return Err(format!("machine {} is offline", clean(machine)));
        }
        let to = DeviceId::parse(machine)
            .ok_or_else(|| format!("{:?} is not a machine", clean(machine)))?;
        match self.fleet.ask(&to, command) {
            Ok(HostAnswer::Refused { code, message }) => Err(format!("{code}: {message}")),
            Ok(answer) => Ok(answer),
            Err((code, message)) => Err(format!("{code}: {message}")),
        }
    }

    /// The machines to ask for one the run named, or every one in reach.
    fn named(&self, machine: Option<&str>) -> Result<Vec<String>, String> {
        match machine {
            Some(m) if self.reach.iter().any(|r| r.eq_ignore_ascii_case(m)) => {
                Ok(vec![m.to_ascii_lowercase()])
            }
            Some(m) => Err(format!(
                "machine {} is not one the assistant reaches",
                clean(m)
            )),
            None => Ok(self.reach.clone()),
        }
    }

    /// Every decision, open and answered, on the machines in reach that
    /// answer, each with its machine; one that doesn't is left out.
    fn decisions(&self) -> Vec<OpenDecision> {
        // The store's, of the machines in reach; then each machine whose
        // lists are not in the store, asked (D22).
        let stored = self.fleet.stored_decisions();
        let read = stored.is_some();
        let mut all: Vec<OpenDecision> = stored
            .unwrap_or_default()
            .into_iter()
            .filter(|d| {
                self.reach
                    .iter()
                    .any(|r| r.eq_ignore_ascii_case(&d.machine))
            })
            .collect();
        for m in self
            .reach
            .iter()
            .filter(|m| self.up(m) && !(read && self.fleet.in_store(m)))
        {
            let mut page = None;
            for _ in 0..LIST_PAGES {
                let Ok(HostAnswer::Lists(p)) = self.ask(
                    m,
                    &HostCommand::Lists(ListsQuery {
                        page: page.take(),
                        ..ListsQuery::default()
                    }),
                ) else {
                    break;
                };
                // One the store holds is the store's, not a copy's.
                let fresh: Vec<_> = p
                    .decisions
                    .into_iter()
                    .filter(|d| !all.iter().any(|o: &OpenDecision| o.decision.id == d.id))
                    .collect();
                all.extend(fresh.into_iter().map(|decision| OpenDecision {
                    machine: m.to_ascii_lowercase(),
                    decision,
                }));
                match p.next {
                    Some(n) => page = Some(n),
                    None => break,
                }
            }
        }
        all
    }

    /// `command` (a `repoRead`) asked of the machine the run named, or of
    /// each in reach in turn until one holds the list.
    fn owner_of(&self, machine: Option<&str>, command: &HostCommand) -> Result<HostAnswer, String> {
        let mut last = Err("no machine the assistant reaches holds that list".to_string());
        for m in self
            .named(machine)?
            .iter()
            .filter(|m| machine.is_some() || self.up(m))
        {
            last = self.ask(m, command);
            if last.is_ok() {
                break;
            }
        }
        last
    }
}

impl Machines for Reach<'_> {
    fn machines(&self) -> Vec<String> {
        self.reach.clone()
    }

    fn changes(&self, machine: &str, since: &str) -> Result<ChangesSince, String> {
        if let Some(c) = self.fleet.stored_changes(machine, since) {
            return c;
        }
        match self.ask(
            machine,
            &HostCommand::Changes {
                since: since.into(),
            },
        )? {
            HostAnswer::Changes(c) => Ok(c),
            other => Err(format!(
                "machine {} answered something else: {}",
                clean(machine),
                tag(&other)
            )),
        }
    }
}

/// A run's tools: each of the assistant's, answered by the slice that
/// owns it.
struct RunTools<'a> {
    /// When the run started, and how long it may take: what a
    /// follow-up's time is judged from.
    started: Timestamp,
    limit: Duration,
    shadow: Shadow<'a>,
    rules: Rules<'a>,
    repository: Repository<'a>,
    /// The notebook written for the follow-ups and plans.
    own: Mutex<Writer<'a>>,
    reads: Reads<'a>,
}

impl Tools for RunTools<'_> {
    fn call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                tool::RECOMMEND => self.shadow.call(name, arguments).await,
                tool::PROPOSE_RULE | tool::ANSWER => self.rules.call(name, arguments).await,
                tool::REPOSITORY => self.repository.call(name, arguments).await,
                tool::FOLLOW_UP => self.follow_up(arguments),
                tool::PROPOSE_PLAN => self.propose_plan(arguments),
                other => self.reads.read(other, arguments),
            }
        })
    }
}

impl RunTools<'_> {
    /// `assistant_propose_plan`: the plan's steps, cleaned and checked, kept
    /// in the notebook under an id the daemon mints (`plans::propose`), for
    /// the person to approve with `gruntas ok <id>` on a terminal (D11).
    fn propose_plan(&self, arguments: &Value) -> Result<Value, String> {
        let steps: Vec<Step> =
            serde_json::from_value(arguments.get("steps").cloned().unwrap_or(Value::Null))
                .map_err(|e| {
                    format!(
                        "{} takes steps, each a message, an interrupt or a delegate: {e}",
                        tool::PROPOSE_PLAN
                    )
                })?;
        let id = format!(
            "plan-{}",
            gruntas_client::e2e::hex(&gruntas_client::e2e::random::<4>())
        );
        let mut proposed = Err(String::new());
        let mut w = self.own.lock().unwrap_or_else(|p| p.into_inner());
        // The record as it is now: an approval since the run started keeps
        // its plan, which `propose` would otherwise drop as lapsed.
        let record = {
            let Writer {
                keeper,
                store,
                reader,
                ..
            } = &mut *w;
            let _ = keeper.refresh(*store, reader);
            keeper
                .assistant()
                .map_or_else(|| self.reads.record.clone(), |o| o.record.clone())
        };
        w.update(Timestamp::now(), |n| {
            proposed = plans::propose(n, &record, &id, steps.clone(), Timestamp::now())
                .map_err(|r| r.to_string())
        })
        .map_err(|p| format!("the plan was not kept: {p}"))?;
        let plan = proposed?;
        Ok(
            json!({ "plan": plan.id, "steps": plan.steps.len(), "approve": format!("gruntas ok {}", plan.id) }),
        )
    }

    /// `assistant_follow_up`: a follow-up kept in the notebook, which
    /// starts a run when it comes due (`Triggers`), up to `MAX_FOLLOW_UPS`.
    /// Its time is `FOLLOW_UP_SOONEST` after the run's limit (when it can
    /// have ended at the latest) to `FOLLOW_UP_LATEST` after it started, so
    /// a run can't chain runs back to back; what it is on is a list or a
    /// decision on a machine the assistant reaches, its names cleaned and
    /// bounded, and all of them within `FOLLOW_UPS_ROOM`, so the notebook
    /// stays sealable.
    fn follow_up(&self, arguments: &Value) -> Result<Value, String> {
        let f: FollowUp = serde_json::from_value(arguments.clone())
            .map_err(|e| format!("{} takes at, on and kind: {e}", tool::FOLLOW_UP))?;
        let at = f.at.parse::<Timestamp>().map_err(|_| {
            format!(
                "a follow-up's time {:?} is not an RFC 3339 time",
                clean(&f.at)
            )
        })?;
        let soonest = self.started + self.limit + FOLLOW_UP_SOONEST;
        if at < soonest || at > self.started + FOLLOW_UP_LATEST {
            return Err(format!(
                "a follow-up is due from {soonest} (5 minutes after this run's own limit) to {} days after it started",
                FOLLOW_UP_LATEST.as_hours() / 24
            ));
        }
        if !kind_shaped(&f.kind) {
            return Err(format!(
                "a follow-up's kind {:?} is not a kind",
                clean(&f.kind)
            ));
        }
        let bad = |e: gruntas_client::lists::Refusal| e.to_string();
        let on = match &f.on {
            FollowUpOn::List { project, key } => FollowUpOn::List {
                project: required("a follow-up's project", project, MAX_NOTE).map_err(bad)?,
                key: required("a follow-up's list", key, MAX_NAME).map_err(bad)?,
            },
            FollowUpOn::Decision { machine, id } => {
                self.reads.reach.named(Some(machine))?;
                FollowUpOn::Decision {
                    machine: machine.to_ascii_lowercase(),
                    id: required("a follow-up's decision", id, MAX_NAME).map_err(bad)?,
                }
            }
        };
        let f = FollowUp {
            at: at.to_string(),
            on,
            kind: f.kind,
        };
        let mut refused = None;
        let mut w = self.own.lock().unwrap_or_else(|p| p.into_inner());
        w.update(Timestamp::now(), |n| {
            refused = None;
            if n.follow_ups.contains(&f) {
                return;
            }
            if n.follow_ups.len() >= MAX_FOLLOW_UPS {
                refused = Some(format!(
                    "the notebook holds {MAX_FOLLOW_UPS} follow-ups, the most it takes"
                ));
                return;
            }
            if serde_json::to_vec(&n.follow_ups).map_or(usize::MAX, |v| v.len())
                + serde_json::to_vec(&f).map_or(usize::MAX, |v| v.len())
                > FOLLOW_UPS_ROOM
            {
                refused = Some(format!(
                    "the notebook's follow-ups take {} KB, the most they may",
                    FOLLOW_UPS_ROOM / 1024
                ));
                return;
            }
            n.follow_ups.push(f.clone());
        })
        .map_err(|p| format!("the follow-up was not kept: {p}"))?;
        match refused {
            Some(why) => Err(why),
            None => Ok(json!({ "scheduled": { "at": f.at, "kind": f.kind } })),
        }
    }
}

/// The read tools, answered from what the daemon handed the run and from
/// the machines in reach.
struct Reads<'a> {
    reach: &'a Reach<'a>,
    chain: &'a Chain,
    ledger_dir: &'a Path,
    record: &'a AssistantRecord,
    notebook: &'a Notebook,
    decisions: &'a [OpenDecision],
}

impl Reads<'_> {
    fn read(&self, name: &str, a: &Value) -> Result<Value, String> {
        let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
        match name {
            tool::STATUS => {
                let machines: Vec<Value> = self
                    .reach
                    .reach
                    .iter()
                    .map(|m| {
                        let name = self.chain.devices().iter().find(|d| d.id().to_string().eq_ignore_ascii_case(m)).map(|d| clean(&d.name));
                        json!({ "machine": m, "name": name, "online": self.reach.up(m), "designated": m.eq_ignore_ascii_case(&self.reach.me) })
                    })
                    .collect();
                Ok(json!({ "machines": machines }))
            }
            tool::CHANGES => {
                let since = s("since")
                    .ok_or_else(|| format!("{} takes since, an RFC 3339 time", tool::CHANGES))?;
                let stored = |m: &str| {
                    self.reach
                        .fleet
                        .stored_changes(m, &since)
                        .map(|c| c.map(HostAnswer::Changes))
                };
                Ok(Value::Array(self.each_or(
                    s("machine").as_deref(),
                    &stored,
                    &HostCommand::Changes {
                        since: since.clone(),
                    },
                )?))
            }
            tool::TRANSCRIPT => {
                let (Some(machine), Some(session)) = (s("machine"), s("session")) else {
                    return Err(format!(
                        "{} takes machine, session and page",
                        tool::TRANSCRIPT
                    ));
                };
                self.reach.named(Some(&machine))?;
                answered(self.reach.ask(
                    &machine,
                    &HostCommand::Read {
                        session,
                        page: s("page"),
                    },
                ))
            }
            tool::LISTS => {
                // The store's lists once, for the machines whose lists are
                // there; each other machine asked. A page names where it
                // came from: the store's start `store/`, and goes only there.
                let page = s("page");
                let store_page = page
                    .as_deref()
                    .and_then(|p| p.strip_prefix(STORE_PAGE))
                    .map(str::to_string);
                let named = self.reach.named(s("machine").as_deref())?;
                // The project by D10, its other origins' lists its too.
                let (project, also) = match s("project") {
                    Some(p) => crate::sync::projects::named_here(self.ledger_dir, &p)
                        .map(|(o, also)| (Some(o), also))?,
                    None => (None, Vec::new()),
                };
                let fleet = self.reach.fleet;
                let mut out = Vec::new();
                // A store that does not read: every machine asked.
                let mut stored = false;
                if (page.is_none() || store_page.is_some())
                    && named.iter().any(|m| fleet.in_store(m))
                    && let Some(page) = fleet.stored_lists(&ListsQuery {
                        project: project.clone(),
                        key: s("key"),
                        page: store_page.clone(),
                        also: also.clone(),
                    })
                {
                    let page = page.map(|mut p| {
                        p.next = p.next.map(|n| format!("{STORE_PAGE}{n}"));
                        p
                    });
                    out.push(
                        match page.and_then(|p| answered(Ok(HostAnswer::Lists(Box::new(p))))) {
                            Ok(v) => {
                                stored = true;
                                json!({ "machine": "store", "answer": v })
                            }
                            Err(e) => json!({ "machine": "store", "error": e }),
                        },
                    );
                }
                if store_page.is_none() {
                    // Another machine's page is that machine's, never the
                    // store's machines'.
                    let skip = stored || page.is_some();
                    let command = HostCommand::Lists(ListsQuery {
                        project,
                        key: s("key"),
                        page,
                        also,
                    });
                    for m in named.iter().filter(|m| !(skip && fleet.in_store(m))) {
                        out.extend(self.each(Some(m), &command)?);
                    }
                }
                Ok(Value::Array(out))
            }
            tool::DECISIONS => Ok(json!({ "decisions": self.decisions })),
            tool::LEDGER => {
                let ledger = Ledger::read(self.ledger_dir)
                    .map_err(|e| format!("the ledger could not be read: {e}"))?;
                ledger
                    .page(s("page").as_deref(), Timestamp::now())
                    .map(|p| json!(p))
            }
            tool::RECORDS => {
                Ok(json!({ "assistantRecord": self.record, "notebook": self.notebook }))
            }
            other => Err(format!("the assistant has no tool {:?}", clean(other))),
        }
    }

    /// `command` asked of the machine named, or of each in reach: each
    /// machine's answer, or why it gave none.
    fn each(&self, machine: Option<&str>, command: &HostCommand) -> Result<Vec<Value>, String> {
        self.each_or(machine, &|_| None, command)
    }

    /// `each`, a machine `stored` answers for from the store left unasked.
    fn each_or(
        &self,
        machine: Option<&str>,
        stored: &dyn Fn(&str) -> Option<Result<HostAnswer, String>>,
        command: &HostCommand,
    ) -> Result<Vec<Value>, String> {
        Ok(self
            .reach
            .named(machine)?
            .iter()
            .map(|m| {
                match stored(m)
                    .unwrap_or_else(|| self.reach.ask(m, command))
                    .and_then(|a| answered(Ok(a)))
                {
                    Ok(v) => json!({ "machine": m, "answer": v }),
                    Err(e) => json!({ "machine": m, "error": e }),
                }
            })
            .collect())
    }
}

/// A command's or an answer's type, as its JSON names it.
fn tag(t: &impl serde::Serialize) -> String {
    serde_json::to_value(t)
        .ok()
        .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn answered(a: Result<HostAnswer, String>) -> Result<Value, String> {
    serde_json::to_value(a?).map_err(|e| e.to_string())
}

/// The machines as a running daemon reaches them: itself through its own
/// handlers, the others through host commands sent by way of the registry
/// (`god::ask`).
struct Daemon<'a> {
    c: &'a super::auto::Config,
    a: &'a super::announce::Announcer,
}

/// The file under gruntas's home the designated daemon's store cache is
/// kept in: its own, beside the one `gruntas status` keeps.
pub const DAEMON_CACHE_FILE: &str = "state-cache-daemon.json";

/// The machines as the designated daemon reaches them for state (central
/// state D21, D22): a machine that publishes to the store (it announces
/// the `state` capability, or the store holds its records) is read from
/// there, online or not, and never asked for its changes; `fleet` is asked
/// everything else. The store is read once, when first needed: one per
/// look.
pub struct FromStore<'a> {
    pub fleet: &'a dyn Fleet,
    pub reader: super::status_store::Reader<'a>,
    /// The store's lists (`shared_lists`); none: every machine is asked
    /// for its lists.
    pub lists: Option<std::sync::Arc<super::shared_lists::Shared>>,
    reading: std::sync::OnceLock<Option<super::status_store::Reading>>,
}

impl<'a> FromStore<'a> {
    pub fn new(
        fleet: &'a dyn Fleet,
        reader: super::status_store::Reader<'a>,
        lists: Option<std::sync::Arc<super::shared_lists::Shared>>,
    ) -> FromStore<'a> {
        FromStore {
            fleet,
            reader,
            lists,
            reading: std::sync::OnceLock::new(),
        }
    }

    fn reading(&self) -> Option<&super::status_store::Reading> {
        self.reading
            .get_or_init(|| super::status_store::read(&self.reader).ok())
            .as_ref()
    }
}

impl Fleet for FromStore<'_> {
    fn online(&self) -> Vec<String> {
        self.fleet.online()
    }

    fn ask(&self, to: &DeviceId, command: &HostCommand) -> Result<HostAnswer, (String, String)> {
        self.fleet.ask(to, command)
    }

    fn stored_changes(&self, machine: &str, since: &str) -> Option<Result<ChangesSince, String>> {
        let reading = self.reading()?;
        match reading.machines.iter().find(|r| r.device.eq_ignore_ascii_case(machine)).and_then(|r| r.changes.clone()) {
            Some(log) => Some(Ok(super::god::changes::after(log, since))),
            // It publishes to the store, which was read whole, and holds
            // none of it: not asked, and said.
            None => reading.capable.iter().any(|c| c.eq_ignore_ascii_case(machine)).then(|| Err(format!("machine {} publishes to the store, but the store served none of its records", clean(machine)))),
        }
    }

    fn in_store(&self, machine: &str) -> bool {
        self.lists.is_some()
            && self.reading().is_some_and(|r| {
                r.capable.iter().any(|c| c.eq_ignore_ascii_case(machine))
                    || r.machines
                        .iter()
                        .any(|m| m.live.is_some() && m.device.eq_ignore_ascii_case(machine))
            })
    }

    fn stored_decisions(&self) -> Option<Vec<OpenDecision>> {
        let held = self.lists.as_ref()?.lists(None).ok()?;
        let reading = self.reading();
        // The machine whose store-read sessions hold the list's holder,
        // else the list's last writer.
        let host = |session: &str| {
            reading.and_then(|r| {
                r.machines
                    .iter()
                    .find(|m| {
                        m.live.is_some()
                            && m.board
                                .as_ref()
                                .is_ok_and(|b| b.tasks.iter().any(|t| t.id == session))
                    })
                    .map(|m| m.device.to_ascii_lowercase())
            })
        };
        Some(
            held.into_iter()
                .flat_map(|h| {
                    let machine =
                        host(&h.record.list.holder.session).unwrap_or_else(|| h.signer.to_string());
                    h.record
                        .decisions
                        .into_iter()
                        .map(move |decision| OpenDecision {
                            machine: machine.clone(),
                            decision,
                        })
                })
                .collect(),
        )
    }

    fn stored_lists(&self, q: &ListsQuery) -> Option<Result<ListsPage, String>> {
        let shared = self.lists.as_ref()?;
        Some(
            super::shared_lists::page(shared, q, Timestamp::now(), None)
                .and_then(|p| p.map_err(|r| r.to_string())),
        )
    }
}

impl Fleet for Daemon<'_> {
    fn online(&self) -> Vec<String> {
        self.a
            .api
            .list_presences()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.online)
            .map(|p| p.device)
            .collect()
    }

    fn ask(&self, to: &DeviceId, command: &HostCommand) -> Result<HostAnswer, (String, String)> {
        if *to != self.a.device {
            return super::god::ask(self.a, to, &to.to_string(), command, super::god::ASK_WAIT);
        }
        let me = self.a.device;
        Ok(match command.clone() {
            c @ (HostCommand::Changes { .. } | HostCommand::Read { .. }) => {
                super::god::answer(self.c, &super::fleet::command_id(), c)
            }
            HostCommand::Lists(q) => super::lists::lists(self.c, &q),
            c
            @ (HostCommand::RepoRead(_) | HostCommand::RuleAnswer(_) | HostCommand::Ledger(_)) => {
                super::assistant::answer(self.c, &me, std::time::Instant::now(), c)
            }
            other => HostAnswer::refused(
                "bad_command",
                format!(
                    "the assistant does not send {} to its own machine",
                    tag(&other)
                ),
            ),
        })
    }
}

/// One designated daemon a process: a publisher started again waits for
/// the one before it to end.
static ONE: Mutex<()> = Mutex::new(());

/// The designated daemon's thread, beside the presence publisher, ending
/// when `stop` is set. It looks every `TICK` while this host announces
/// itself; on a machine that is not the designated one a look reads the
/// records when they changed and does nothing more.
pub(crate) fn spawn(
    c: std::sync::Arc<super::auto::Config>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let spawned = std::thread::Builder::new()
        .name("gruntas-assistant".into())
        .spawn(move || {
            let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| serve(&c, &stop))).is_err()
            {
                eprintln!("gruntas: the assistant stopped on this machine: its thread panicked");
            }
        });
    if let Err(e) = spawned {
        eprintln!("gruntas: the assistant cannot run on this machine: {e}");
    }
}

fn serve(c: &super::auto::Config, stop: &std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    let (Some(o), Some(dir), Some(home)) = (
        c.announce.as_ref(),
        c.socket.parent(),
        c.gruntas_home.clone(),
    ) else {
        return;
    };
    let mut designated: Option<Designated> = None;
    let mut person: Option<(DeviceId, String)> = None;
    loop {
        // A tick first: the publisher's first refresh decides whether this
        // host announces itself at all (a removed device ends it, and this
        // with it, before anything is asked).
        let until = std::time::Instant::now() + tick();
        while !stop.load(Ordering::SeqCst) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(a) = (o.keys)(false) else { continue };
        if person.as_ref().is_none_or(|(d, _)| *d != a.device) {
            person = a.api.user_id().ok().map(|p| (a.device, p));
        }
        let signing = gruntas_client::keystore::Keystore::new(&home).signing_key();
        let (Some((_, p)), Ok(signing)) = (&person, signing) else {
            continue;
        };
        let d = match &mut designated {
            Some(d) if d.me == a.device => d,
            slot => slot.insert(
                Designated::new(a.device, Some(home.clone()), TimeZone::system())
                    .stopping(stop.clone()),
            ),
        };
        let store = super::records::Registry(&a.api);
        let adapter = |des: &Designation| account_adapter(&home, dir, des);
        let daemon = Daemon { c, a: &a };
        let cache = home.join(DAEMON_CACHE_FILE);
        let fleet = FromStore::new(
            &daemon,
            super::status_store::Reader {
                api: &a.api,
                keys: &a.keys,
                chain: &a.chain,
                cache: Some(&cache),
            },
            super::shared_lists::installed(),
        );
        let w = World {
            me: a.device,
            person: p,
            keys: &a.keys,
            chain: &a.chain,
            signing: &signing,
            store: &store,
            fleet: &fleet,
            dir,
            adapter: &adapter,
        };
        for r in d.look(&w, Timestamp::now()) {
            if let Err(why) = &r.ended {
                d.say(format!(
                    "the assistant's {} run did not run to its end: {why}",
                    word(r.kind)
                ));
            }
        }
    }
}

/// The adapter for the designation's harness and account on this machine
/// (AS06, AS06b), its runs started in the daemon's `assistant` directory.
pub fn account_adapter(
    home: &Path,
    dir: &Path,
    d: &Designation,
) -> Result<Box<dyn Adapter>, RunError> {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let raw = std::fs::read(home.join(gruntas_api::home::CONFIG))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .unwrap_or_default();
    let mut cfg = crate::instances::from_config_json(&raw).map_err(|why| {
        RunError::Failed(format!("this machine's accounts could not be read: {why}"))
    })?;
    // Stored keys and received logins, as every launch reads them.
    cfg.keys_from = Some(home.join(gruntas_api::home::CREDENTIALS));
    let instances = crate::instances::Registry::resolve(&cfg, &env);
    let account = instances.get(&d.account).map_err(|_| RunError::Refused(format!("this machine has no account {:?} for the assistant's runs. See them with gruntas providers list", clean(&d.account))))?;
    // The harness the designation names (pi, on a Claude Code account), else the account's own.
    let harness = crate::assistant::Harness::designated(d.harness.as_deref(), account.kind)
        .map_err(|why| RunError::Refused(format!("{:?}: {}", clean(&d.account), clean(&why))))?;
    let cwd = dir.join("assistant");
    std::fs::create_dir_all(&cwd).map_err(|e| {
        RunError::Failed(format!(
            "the assistant's run directory could not be made: {e}"
        ))
    })?;
    crate::assistant::adapter(harness, account, cwd)
}
