//! The release pass (FL20): spare tokens turned into finished work. Usage
//! windows reset whether or not they were used, so once a minute a machine
//! that accepts work starts an `idle` backlog task (`super::backlog`) when
//! all of these hold:
//!
//! 1. **An account will waste tokens**: a login on this machine has at
//!    least `NEAR_RESET_HEADROOM` left in its tightest window and that
//!    window resets within `NEAR_RESET`, or it has had no turn for
//!    `IDLE_FOR` and has at least `IDLE_HEADROOM` left. A login that reports
//!    `warning` or `limited`, or whose usage is not known, is never used.
//! 2. **The machine is idle enough**: not busy as placement weighs it
//!    (`placement::busy`), nobody at its keyboard (FL14), and it has a clone
//!    of the task's repository.
//! 3. **The task fits**: it named one of those logins' instances or models,
//!    or none, and this machine has everything it needs (FL13).
//! 4. **Only one machine starts it**: the claim is a revision-checked write
//!    (`Backlog::claim`); a machine whose claim conflicts tries the next.
//!
//! Oldest first, and a task waiting over `AGED` ahead of every newer one,
//! so nothing starves. The pass is pure (`pick`, `release`); the daemon
//! (`Releaser`) feeds it this machine's announcement and usage, and starts
//! the claimed task as `gruntas backlog run <task> <instance>`, on this
//! machine and that account.

use super::backlog::{Backlog, Changed, Entry};
use crate::usage::Headroom;
use gruntas_client::presence::Announcement;
use gruntas_client::protocol::LimitState;
use gruntas_client::store::backlog::{BacklogTask, Priority, TaskState};
use std::time::{Duration, Instant};

/// A login whose tightest window resets within `NEAR_RESET` is spent on
/// with at least this much of it left.
pub const NEAR_RESET_HEADROOM: f64 = 20.0;
pub const NEAR_RESET_MS: i64 = 90 * 60_000;
/// A login with no turn for `IDLE_FOR_MS` is spent on with at least this
/// much left.
pub const IDLE_HEADROOM: f64 = 50.0;
pub const IDLE_FOR_MS: i64 = 30 * 60_000;
/// A task waiting longer goes ahead of every newer one.
pub const AGED_MS: i64 = 24 * 3_600_000;
/// How often the daemon runs the pass.
pub const EVERY: Duration = Duration::from_secs(60);
/// How long the daemon waits to read the backlog again after a pass that
/// found nothing to start: the store's feed is not read every minute.
pub const NOTHING_AGAIN: Duration = Duration::from_secs(10 * 60);

/// One login on this machine, as the pass weighs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Login {
    /// Its key, as announced (`usage::login_key`).
    pub key: String,
    /// This machine's instances on it, and their models.
    pub instances: Vec<String>,
    pub models: Vec<String>,
    /// What it has left (`usage::headroom`); none: not known.
    pub headroom: Option<Headroom>,
    /// Its last turn, as its last usage reading says.
    pub last_turn_ms: Option<i64>,
}

/// Whether `l` will waste tokens at `now_ms` unless something runs on it.
pub fn wasting(l: &Login, now_ms: i64) -> bool {
    let Some(h) = l.headroom else { return false };
    if h.status != LimitState::Allowed {
        return false;
    }
    let near = h.headroom >= NEAR_RESET_HEADROOM
        && h.resets_at_ms
            .is_some_and(|r| r > now_ms && r - now_ms <= NEAR_RESET_MS);
    let idle =
        h.headroom >= IDLE_HEADROOM && l.last_turn_ms.is_some_and(|t| now_ms - t >= IDLE_FOR_MS);
    near || idle
}

/// This machine, as the pass weighs it.
#[derive(Debug, Clone, Default)]
pub struct Machine {
    /// Why it is busy, as placement says; none when it has room.
    pub busy: Option<String>,
    /// Someone is at its keyboard (FL14).
    pub attended: bool,
    /// The origins of the repositories it has clones of.
    pub origins: Vec<String>,
    /// What it can run (FL12).
    pub features: Vec<String>,
    pub logins: Vec<Login>,
}

/// The instance of `l` that `t` runs on, if `t` fits it: any, when `t`
/// named none.
fn fits(t: &BacklogTask, l: &Login) -> Option<String> {
    let first = l.instances.first().cloned();
    match t.model.as_deref() {
        None => first,
        Some(m) => {
            let instance = m.split_once('/').map_or(m, |(i, _)| i);
            l.instances
                .iter()
                .find(|i| *i == instance)
                .cloned()
                .or_else(|| {
                    if l.models.iter().any(|x| x == m) {
                        first
                    } else {
                        None
                    }
                })
        }
    }
}

/// The idle tasks `m` may start at `now_ms`, in the order it tries them,
/// each with the instance it would run on.
pub fn pick<'a>(
    m: &Machine,
    tasks: &'a [BacklogTask],
    now_ms: i64,
) -> Vec<(&'a BacklogTask, String)> {
    if m.busy.is_some() || m.attended {
        return Vec::new();
    }
    let mut waiting: Vec<&BacklogTask> = tasks
        .iter()
        .filter(|t| t.priority == Priority::Idle && t.state == TaskState::Waiting)
        .collect();
    waiting.sort_by(|a, b| {
        (now_ms - a.queued_at_ms < AGED_MS)
            .cmp(&(now_ms - b.queued_at_ms < AGED_MS))
            .then(a.queued_at_ms.cmp(&b.queued_at_ms))
            .then_with(|| a.task.cmp(&b.task))
    });
    let wasting: Vec<&Login> = m.logins.iter().filter(|l| wasting(l, now_ms)).collect();
    waiting
        .into_iter()
        .filter(|t| m.origins.contains(&t.origin) && t.needs.iter().all(|n| m.features.contains(n)))
        .filter_map(|t| wasting.iter().find_map(|l| fits(t, l)).map(|i| (t, i)))
        .collect()
}

/// One pass: the first task `m` may start that this device claims, and
/// the instance to run it on. A claim that conflicts (another machine's
/// first) moves on to the next.
pub fn release(
    b: &Backlog<'_>,
    m: &Machine,
    now_ms: i64,
) -> Result<Option<(Entry, String)>, String> {
    let all = b.all()?;
    let tasks: Vec<BacklogTask> = all.iter().map(|e| e.task.clone()).collect();
    for (t, instance) in pick(m, &tasks, now_ms) {
        let Some(e) = all.iter().find(|e| e.task.task == t.task) else {
            continue;
        };
        match b.claim(e, now_ms) {
            Ok(claimed) => return Ok(Some((claimed, instance))),
            Err(Changed::Conflict) => continue,
            Err(Changed::Failed(why)) => return Err(why),
        }
    }
    Ok(None)
}

/// This machine as the pass weighs it, from its announcement (its
/// capacity, keyboard, repositories, features and instances) and its usage.
pub fn machine(record: &Announcement, usage: &crate::usage::Data, now_ms: i64) -> Machine {
    let headroom = crate::usage::headroom([record], now_ms);
    let mut logins: Vec<Login> = Vec::new();
    for i in record.instances.iter().filter(|i| i.ready) {
        let Some(key) = &i.login else { continue };
        let last_turn_ms = usage
            .readings(usage.login_of(&i.name), now_ms)
            .iter()
            .map(|r| r.seen_at_ms)
            .max();
        match logins.iter_mut().find(|l| &l.key == key) {
            Some(l) => {
                l.instances.push(i.name.clone());
                l.models.extend(i.models.iter().cloned());
            }
            None => logins.push(Login {
                key: key.clone(),
                instances: vec![i.name.clone()],
                models: i.models.clone(),
                headroom: headroom.get(key).copied(),
                last_turn_ms,
            }),
        }
    }
    Machine {
        busy: record.capacity.as_ref().and_then(super::placement::busy),
        attended: record.attended,
        origins: record
            .repositories
            .iter()
            .map(|r| r.origin.clone())
            .collect(),
        features: record.features.clone(),
        logins,
    }
}

/// The daemon's side: the pass once every `EVERY`. It reads the registry
/// only when an account here will waste tokens and the machine is idle, so
/// it rarely holds the announcement back, and never for long.
#[derive(Default)]
pub struct Releaser {
    last: Option<Instant>,
    /// No registry read before then: the last pass found nothing.
    quiet_until: Option<Instant>,
    signing: Option<gruntas_client::e2e::SigningKey>,
    said: Option<String>,
}

impl Releaser {
    /// Runs the pass when one is due: only on a machine that accepts work.
    pub fn tick(
        &mut self,
        home: &std::path::Path,
        a: &super::announce::Announcer,
        record: &Announcement,
    ) {
        if !record.accepting
            || self.last.is_some_and(|at| at.elapsed() < EVERY)
            || self.quiet_until.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        self.last = Some(Instant::now());
        let now_ms = jiff::Timestamp::now().as_millisecond();
        let m = machine(record, &crate::usage::Usage::in_home(home).read(), now_ms);
        // Nothing to spend, or nowhere to spend it: the registry is not read.
        if m.busy.is_some() || m.attended || !m.logins.iter().any(|l| wasting(l, now_ms)) {
            return;
        }
        if self.signing.is_none() {
            self.signing = gruntas_client::keystore::Keystore::new(home)
                .signing_key()
                .ok();
        }
        let Some(signing) = self.signing.as_ref() else {
            return;
        };
        let b = match Backlog::open(&a.api, &a.keys, &a.chain, a.device, signing) {
            Ok(b) => b,
            Err(why) => {
                return self.say(Some(format!(
                    "the backlog could not be read for spare tokens: {why}"
                )));
            }
        };
        let said = match release(&b, &m, now_ms) {
            Ok(Some((e, instance))) => start(&e.task.task, &instance).err().map(|why| {
                // Let go, for this machine or another to start later.
                let _ = b.change(&e, |t| t.state = TaskState::Waiting);
                format!(
                    "backlog task {} was claimed here but did not start: {why}",
                    e.task.task
                )
            }),
            Ok(None) => {
                self.quiet_until = Some(Instant::now() + NOTHING_AGAIN);
                None
            }
            Err(why) => Some(format!(
                "the backlog could not be read for spare tokens: {why}"
            )),
        };
        self.say(said);
    }

    fn say(&mut self, said: Option<String>) {
        // Said once in host.log, until it changes.
        if let Some(s) = &said
            && self.said.as_ref() != Some(s)
        {
            eprintln!("gruntas: {s}");
        }
        self.said = said;
    }
}

/// `gruntas backlog run <task> <instance>`, detached from the daemon, which
/// it outlives.
fn start(task: &str, instance: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt as _;
    let exe = crate::daemon::own_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["backlog", "run", task, instance])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches nothing of the parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::backlog::tests::{Fake, task};
    use gruntas_client::assistant::fake::Person;
    use gruntas_client::presence::{AnnouncedRepository, AnnouncedWindow, Capacity, Slots};
    use gruntas_client::store::IdKey;

    const H: i64 = 3_600_000;
    const NOW: i64 = 1_000 * H;

    fn window(used: f64, resets_in: i64, status: LimitState) -> AnnouncedWindow {
        AnnouncedWindow {
            window: "five_hour".into(),
            status,
            used_percent: Some(used),
            resets_at_ms: Some(NOW + resets_in),
            seen_at_ms: NOW - 60_000,
        }
    }

    /// This machine's announcement: one login, `claude:work`, with `w`;
    /// room, nobody at the keyboard, a clone of the task's repository.
    fn record(w: AnnouncedWindow) -> Announcement {
        let mut i = crate::sync::announce::tests_instance("claude:work");
        i.login = Some("k-work".into());
        i.models = vec!["claude-opus-5-5".into()];
        i.windows = vec![w];
        Announcement {
            instances: vec![i],
            capacity: Some(Capacity {
                cores: 8,
                load_1m: 0.5,
                free_memory: 16 << 30,
                memory_pressure: None,
                build_slots: Slots {
                    in_use: 0,
                    total: 4,
                },
                agent_slots: Slots {
                    in_use: 0,
                    total: 4,
                },
            }),
            repositories: vec![AnnouncedRepository {
                directory: "/work/app".into(),
                origin: "github.com/acme/app".into(),
            }],
            accepting: true,
            ..Default::default()
        }
    }

    fn idle(id: &str, queued: i64) -> BacklogTask {
        task(id, Priority::Idle, queued)
    }

    fn picked(m: &Machine, tasks: &[BacklogTask]) -> Vec<(String, String)> {
        pick(m, tasks, NOW)
            .into_iter()
            .map(|(t, i)| (t.task.clone(), i))
            .collect()
    }

    /// FL20: with a login at 40% headroom resetting in an hour, an idle
    /// machine starts the oldest fitting idle task, on that login.
    #[test]
    fn fl20_spare_tokens_near_a_reset_start_the_oldest_fitting_task() {
        let m = machine(
            &record(window(60.0, H, LimitState::Allowed)),
            &crate::usage::Data::default(),
            NOW,
        );
        let elsewhere = BacklogTask {
            origin: "github.com/acme/other".into(),
            ..idle("t-0", NOW - 3 * H)
        };
        let needs_xcode = BacklogTask {
            needs: vec!["xcode".into()],
            ..idle("t-1", NOW - 2 * H)
        };
        let other_account = BacklogTask {
            model: Some("claude:home".into()),
            ..idle("t-2", NOW - 2 * H)
        };
        let now_task = task("t-3", Priority::Now, NOW - 2 * H);
        let tasks = vec![
            idle("t-5", NOW - H),
            elsewhere,
            needs_xcode,
            other_account,
            now_task,
            idle("t-4", NOW - 90 * 60_000),
            BacklogTask {
                model: Some("claude-opus-5-5".into()),
                ..idle("t-6", NOW)
            },
        ];
        assert_eq!(
            picked(&m, &tasks),
            [
                ("t-4".to_string(), "claude:work".to_string()),
                ("t-5".into(), "claude:work".into()),
                ("t-6".into(), "claude:work".into())
            ],
            "oldest first; no clone, a need unmet, another account and a now task are passed by"
        );
    }

    /// FL20: low headroom, a far-away reset, an attended machine, a busy
    /// one, or a login at `warning`: nothing starts.
    #[test]
    fn fl20_nothing_starts_without_spare_tokens_or_an_idle_machine() {
        let tasks = vec![idle("t-1", NOW - H)];
        let none =
            |r: Announcement| picked(&machine(&r, &crate::usage::Data::default(), NOW), &tasks);
        assert_eq!(
            none(record(window(90.0, H, LimitState::Allowed))),
            [],
            "10% left"
        );
        assert_eq!(
            none(record(window(60.0, 3 * H, LimitState::Allowed))),
            [],
            "the reset is three hours off"
        );
        assert_eq!(
            none(record(window(60.0, H, LimitState::Warning))),
            [],
            "a login at warning stops releases"
        );
        assert_eq!(
            none(record(window(60.0, H, LimitState::Limited))),
            [],
            "a limited login is never touched"
        );
        assert_eq!(
            none(Announcement {
                attended: true,
                ..record(window(60.0, H, LimitState::Allowed))
            }),
            [],
            "someone is at the keyboard"
        );
        let mut busy = record(window(60.0, H, LimitState::Allowed));
        busy.capacity.as_mut().unwrap().agent_slots.in_use = 4;
        assert_eq!(none(busy), [], "every agent slot in use");
        let mut unknown = record(window(60.0, H, LimitState::Allowed));
        unknown.instances[0].windows.clear();
        assert_eq!(none(unknown), [], "usage not known");
        assert!(
            !none(record(window(60.0, H, LimitState::Allowed))).is_empty(),
            "and with all of them right, it starts"
        );
    }

    /// FL20: a login idle for half an hour with half its window left is
    /// spent on, its reset however far; with less left, it is not.
    #[test]
    fn fl20_an_idle_login_with_half_left_is_spent_on() {
        let tasks = vec![idle("t-1", NOW - H)];
        let mut usage = crate::usage::Data::default();
        usage
            .logins
            .entry("claude:work".into())
            .or_default()
            .insert(
                "five_hour".into(),
                crate::usage::Window {
                    status: LimitState::Allowed,
                    used_percent: Some(40.0),
                    resets_at_ms: Some(NOW + 4 * H),
                    seen_at_ms: NOW - 40 * 60_000,
                    first_span_ms: None,
                },
            );
        let at = |used: f64| {
            picked(
                &machine(
                    &record(window(used, 4 * H, LimitState::Allowed)),
                    &usage,
                    NOW,
                ),
                &tasks,
            )
        };
        assert_eq!(at(40.0).len(), 1, "60% left, no turn for 40 minutes");
        assert_eq!(
            at(60.0).len(),
            0,
            "40% left is not enough when the reset is far"
        );
    }

    /// FL20: a task waiting over 24 hours goes ahead of newer ones.
    #[test]
    fn fl20_a_task_waiting_a_day_goes_first() {
        let m = machine(
            &record(window(60.0, H, LimitState::Allowed)),
            &crate::usage::Data::default(),
            NOW,
        );
        let tasks = vec![
            idle("new", NOW - H),
            idle("aged", NOW - 25 * H),
            idle("newer", NOW - 60_000),
        ];
        let order: Vec<String> = picked(&m, &tasks).into_iter().map(|(t, _)| t).collect();
        assert_eq!(order, ["aged", "new", "newer"]);
    }

    /// FL20: two machines evaluating the same task from the same backlog:
    /// only one claims it; the other moves on to the next, or to nothing.
    #[test]
    fn fl20_two_machines_never_start_the_same_task() {
        let p = Person::new("u_1", &["desk", "mini"]);
        let store = Fake::default();
        let ids = IdKey::mint();
        let at = |name: &str| {
            let d = p.device(name);
            Backlog::with(&store, ids.clone(), &p.keys, &p.chain, d.id(), &d.signing)
        };
        let (desk, mini) = (at("desk"), at("mini"));
        desk.queue(&idle("t-1", NOW - H)).unwrap();
        let m = machine(
            &record(window(60.0, H, LimitState::Allowed)),
            &crate::usage::Data::default(),
            NOW,
        );
        let (first, instance) = release(&desk, &m, NOW).unwrap().expect("desk releases it");
        assert_eq!(
            (first.task.task.as_str(), instance.as_str()),
            ("t-1", "claude:work")
        );
        assert_eq!(
            release(&mini, &m, NOW).unwrap(),
            None,
            "mini finds it claimed"
        );
        assert!(
            matches!(mini.find("t-1").unwrap().task.state, TaskState::Running { ref by, .. } if *by == desk.me())
        );

        // Both read before either writes: the second claim conflicts.
        desk.queue(&idle("t-2", NOW - H)).unwrap();
        let read = mini.find("t-2").unwrap();
        desk.claim(&desk.find("t-2").unwrap(), NOW).unwrap();
        assert_eq!(mini.claim(&read, NOW), Err(Changed::Conflict));
    }
}
