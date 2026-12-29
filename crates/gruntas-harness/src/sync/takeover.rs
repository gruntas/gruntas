//! A machine gone silent, and its backlog tasks (OC09). A machine that dies
//! (its power, its kernel, its disk, its network) has nothing left on it to
//! say so. The person's other machines watch: each, once a minute as it
//! announces itself, looks who has stopped.
//!
//! **Silent** is what the registry's presences say, never a clock of this
//! machine's held against another's: a machine not listed online for
//! `Timing::silent`, by this machine's own count, whose last announcement
//! does not say it was going to sleep (FL10). This machine counts only while
//! it announces itself and is seen: one that did not reach the registry for
//! `Timing::gap`, or slept, starts every count again, so it never takes its
//! own absence, or the registry's, for everyone else's.
//!
//! **Asked first.** A server that is stopped leaves its tasks running
//! (OC07). So a silent machine with work under way has a record opened
//! beside the backlog (`backlog::Quiet`), and the process of each of its
//! tasks, which reads the backlog as it runs, answers there that it lives:
//! that task stays with it. It is asked again every `Timing::again`, and
//! its backlog read again as often: a session there can queue a task with no
//! server (`gruntas_delegate`'s `detach`), whose process is asked first too.
//!
//! **Taken over once.** A task nothing answered for is claimed by one of the
//! others, whose write replaces the version it read (`Backlog::take_over`),
//! and started from its job as it was queued. Only by a machine that placement
//! would send it to now (`able`): with a clone of its repository, what it
//! needs, an account for it and room; and one queued for spare tokens only
//! by one that has them to spend (`release::pick`). While none is able it
//! waits, and why is said. One whose second machine goes silent too is lost.
//!
//! **Its first machine, back**, finds the task is not its own: its run asks
//! before it writes an end (`BacklogTask::lost_to`), stops, and keeps what it
//! did on a branch there (`cli::backlog`). A run of a gruntas that does not
//! ask is left alone (`BacklogTask::yields`).
//!
//! **Said once.** The person is told of the silence, not of each task, by
//! the machine whose write marks it told (`Silence::told`): once its tasks
//! are placed, or `Timing::tell` later with why some are not. One that was at
//! work (`Announcement::working`) with nothing in the backlog is said too; one
//! that was idle is not, nor one that stopped cleanly, which takes its
//! announcement down, unless a task of its is left. When no machine is left
//! to say any of this, the registry does, from the one bit each tells it.

use super::announce::Announcer;
use super::backlog::{Backlog, Changed, Entry, Quiet, Read};
use super::placement::{busy_for, ruled_out, Ask, Candidate};
use super::rings;
use gruntas_client::device_chain::Kind;
use gruntas_client::presence::{self, Announcement};
use gruntas_client::protocol::ModelRef;
use gruntas_client::ring::{Class, Item};
use gruntas_client::store::backlog::{BacklogTask, Priority, Silence, TaskState};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a machine is silent before its tasks are taken over.
pub const SILENT_FOR: Duration = Duration::from_secs(5 * 60);
/// The variable a debug build's test sets to a shorter one, in seconds.
pub const SILENT_SECS: &str = "GRUNTAS_TEST_SILENT_SECS";
/// The most tasks a message names, of those that could not be moved.
const NAMED_MOST: usize = 5;

/// How long each step waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// Between two looks at who is there.
    pub every: Duration,
    /// Past this with no look, what was counted is forgotten.
    pub gap: Duration,
    /// How long a machine is silent before its tasks are asked for, and
    /// before they are taken.
    pub ask: Duration,
    pub silent: Duration,
    /// How long a task's process has to answer.
    pub answer: Duration,
    /// How long an answer stands, and how often a silent machine is looked
    /// at that has nothing to take over yet, or that the person was told of.
    pub again: Duration,
    /// How much longer the message waits for tasks nothing has taken.
    pub tell: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        let minute = Duration::from_secs(60);
        Timing { every: minute, gap: minute * 3, ask: SILENT_FOR - minute, silent: SILENT_FOR, answer: minute, again: SILENT_FOR, tell: minute * 2 }
    }
}

impl Timing {
    /// The defaults, or a debug build's test's shorter ones (`SILENT_SECS`).
    fn from_env() -> Timing {
        let secs = std::env::var(SILENT_SECS).ok().and_then(|s| s.parse::<u32>().ok()).filter(|_| cfg!(debug_assertions));
        secs.map_or_else(Timing::default, |s| {
            let of = |n: u32| Duration::from_secs(1) * s * n / 6;
            Timing { every: Duration::from_secs(1), gap: of(6), ask: of(2), silent: of(6), answer: of(4), again: of(6), tell: of(2) }
        })
    }
}

/// Another of the person's machines, as the registry and its own last word
/// have it.
#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    /// Hex.
    pub device: String,
    /// When it last announced itself, as the registry says it: only ever
    /// compared with what it said before.
    pub heard: String,
    pub standing: Standing,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Standing {
    /// Online and awake.
    Here(Box<Announcement>),
    /// It said it was going to sleep.
    Asleep,
    /// Its announcement does not open here, so nothing is said of it.
    Unread,
    /// Offline with no word of why, and whether it was at work.
    Silent { working: bool },
    /// It announces nothing: its server stopped cleanly, or never ran.
    Gone,
}

impl Standing {
    fn silent(&self) -> bool {
        matches!(self, Standing::Silent { .. } | Standing::Gone)
    }
}

/// The person's other machines, from `presences`.
pub fn peers(a: &Announcer, presences: &[gruntas_api::sync::Presence]) -> Vec<Peer> {
    let standing = |d: &gruntas_client::e2e::DeviceId| {
        let Some(p) = presences.iter().find(|p| p.device.eq_ignore_ascii_case(&d.to_string())) else { return Standing::Gone };
        match presence::open(&p.sealed, d, &a.keys, &a.chain) {
            Err(_) => Standing::Unread,
            Ok(said) if said.asleep => Standing::Asleep,
            Ok(said) if p.online => Standing::Here(Box::new(said)),
            Ok(said) => Standing::Silent { working: said.working },
        }
    };
    let heard = |device: &str| presences.iter().find(|p| p.device.eq_ignore_ascii_case(device)).map(|p| p.updated_at.clone()).unwrap_or_default();
    a.chain.devices().iter().filter(|d| d.kind == Kind::Device && d.id() != a.device).map(|d| (d.id().to_string(), standing(&d.id()))).map(|(device, standing)| Peer { heard: heard(&device), device, standing }).collect()
}

/// The machine that announces `a`, as one a task may go to.
pub fn candidate(a: &Announcement) -> Candidate {
    Candidate { announcement: a.clone(), online: true, here: false, placed_recently: 0, teammate: None, chain_name: None }
}

/// Whether `c` could take `t` over now, or why not: what placement asks of
/// another machine (`ruled_out`, `busy_for`), and a clone of its own, which
/// a backlog task's result is kept in.
pub fn able(c: &Candidate, t: &BacklogTask) -> Result<(), String> {
    let a = &c.announcement;
    if !a.repositories.iter().any(|r| r.origin == t.origin) {
        return Err(format!("{} has no clone of {}", a.name, t.origin));
    }
    let (account, model) = match t.model.as_deref() {
        Some(m) => m.split_once('/').map_or((None, Some(m)), |(i, m)| (Some(i), Some(m))),
        None => (None, None),
    };
    let runs = |i: &presence::AnnouncedInstance| match (account, model) {
        (Some(account), _) => i.name == account,
        (None, Some(m)) => i.name == m || i.models.iter().any(|x| x == m) || crate::instances::runs(&i.kind, m),
        (None, None) => true,
    };
    let accounts: Vec<presence::AnnouncedInstance> = a.instances.iter().filter(|i| i.ready && runs(i)).cloned().collect();
    let Some(first) = accounts.first() else {
        return Err(t.model.as_ref().map_or_else(|| format!("{} has no account ready", a.name), |m| format!("{} has no account ready for {m}", a.name)));
    };
    let model = ModelRef { instance: first.name.clone(), model: model.filter(|m| *m != first.name).map(str::to_string).or_else(|| first.models.first().cloned()).unwrap_or_default() };
    let c = Candidate { announcement: Announcement { instances: accounts, ..a.clone() }, ..c.clone() };
    let ask = Ask { origin: &t.origin, clone_url: &t.clone_url, model: &model, exact: false, host: None, needs: &t.needs, task_memory: None, commands: t.commands };
    ruled_out(&c, &ask).or_else(|| busy_for(&c, &ask).map(|b| format!("{} is busy ({b})", a.name))).map_or(Ok(()), Err)
}

/// Why none of `all`, the machines that are there, takes over `t` from one
/// that is silent; Ok when one is about to.
pub fn waits_for(all: &[Candidate], t: &BacklogTask) -> Result<(), String> {
    if older(t) {
        return Err("the gruntas that runs it is too old to have a task taken over".into());
    }
    let why: Vec<String> = all.iter().filter_map(|c| able(c, t).err()).collect();
    if why.len() == all.len() {
        return Err(if why.is_empty() { "no other machine of yours is online".into() } else { why.join(", ") });
    }
    if t.priority == Priority::Idle { Err("it was queued for spare tokens, and no machine has any to spend now".into()) } else { Ok(()) }
}

/// Whether `t` runs under a gruntas that writes its end over whatever is
/// there: another run's result would not be safe from it.
fn older(t: &BacklogTask) -> bool {
    !t.yields && matches!(t.state, TaskState::Running { .. })
}

/// One of the person's machines gone, or back, to be told of once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub device: String,
    /// `Silence::id`.
    pub silence: String,
    pub text: String,
}

/// How a claimed task's runner is started, on this account when one is given.
pub type Start<'a> = dyn Fn(&BacklogTask, Option<&str>) -> Result<(), String> + 'a;

/// Whether a task has a run on this machine, going or over.
pub type Ran<'a> = dyn Fn(&str) -> bool + 'a;

/// What a look is made with.
pub struct Look<'a> {
    pub backlog: &'a Backlog<'a>,
    /// This machine, as it just announced itself.
    pub record: &'a Announcement,
    pub usage: &'a crate::usage::Data,
    pub peers: &'a [Peer],
    /// A machine's name as the person reads it, by its device.
    pub named: &'a dyn Fn(&str) -> String,
    /// This machine's own time since it began to look, which stands still
    /// while it sleeps, and its clock.
    pub at: Duration,
    pub now_ms: i64,
    /// Starts the runner of a task claimed here, on an account when one was
    /// picked for it.
    pub start: &'a Start<'a>,
    pub ran: &'a Ran<'a>,
}

/// A machine that is silent, as this one counts.
#[derive(Debug, Clone)]
struct Since {
    at: Duration,
    /// `Peer::heard`: heard of since, however briefly, it counts anew.
    heard: String,
    /// It was at work when it was last heard of.
    working: bool,
    /// The backlog was read for it.
    looked: bool,
    /// Its silence as last read (its id and version), and since when.
    opened: Option<(String, u64, Duration)>,
    /// Not looked at before then.
    next: Duration,
    /// When each task it holds was first seen here: its process has
    /// `Timing::answer` from then too.
    seen: BTreeMap<String, Duration>,
    /// Since when some are neither taken over nor lost.
    open: Option<Duration>,
    /// This machine wrote that it tells the person, and did not hear whether
    /// that was taken.
    unsure: bool,
}

/// The watch each machine keeps over the person's others.
#[derive(Default)]
pub struct Watch {
    timing: Timing,
    begun: Option<Instant>,
    looked_at: Option<Instant>,
    /// The last look that reached the registry.
    last: Option<(Duration, i64)>,
    silent: BTreeMap<String, Since>,
    /// Tasks taken over here that did not start, which could not be written
    /// either: tried again at the next look.
    stranded: BTreeSet<String>,
    said: Option<String>,
}

impl Watch {
    pub fn new() -> Watch {
        Watch::timed(Timing::from_env())
    }

    pub fn timed(timing: Timing) -> Watch {
        Watch { timing, ..Default::default() }
    }

    /// One look when it is due: this machine announced itself as `record`
    /// just now. What is to be said waits in the outbox of the daemon in
    /// `dir`.
    pub fn tick(&mut self, home: &Path, dir: &Path, a: &Announcer, record: &Announcement) {
        if self.looked_at.is_some_and(|at| at.elapsed() < self.timing.every) {
            return;
        }
        self.looked_at = Some(Instant::now());
        match self.looked(home, a, record) {
            Ok(words) => {
                self.said = None;
                for w in words {
                    ring(dir, &w);
                }
            }
            // Said once in host.log, until it changes. What was counted
            // stands for `Timing::gap`.
            Err(why) => {
                if self.said.replace(why.clone()).is_none_or(|was| was != why) {
                    eprintln!("gruntas: whether your other machines still run their tasks could not be read: {why}");
                }
            }
        }
    }

    fn looked(&mut self, home: &Path, a: &Announcer, record: &Announcement) -> Result<Vec<Word>, String> {
        let presences = a.api.list_presences().map_err(|e| super::announce::words(&e))?;
        // A registry that does not list this machine, announced just now, is
        // no judge of the others.
        if !presences.iter().any(|p| p.online && p.device.eq_ignore_ascii_case(&a.device.to_string())) {
            return Err("the registry does not list this machine".into());
        }
        let peers = peers(a, &presences);
        let (at, now_ms) = (self.begun.get_or_insert_with(Instant::now).elapsed(), jiff::Timestamp::now().as_millisecond());
        if !self.wants(&peers, at, now_ms) {
            return Ok(Vec::new());
        }
        let signing = gruntas_client::keystore::Keystore::new(home).signing_key()?;
        let backlog = Backlog::open(&a.api, &a.keys, &a.chain, a.device, &signing)?;
        let named = |device: &str| {
            let listed = || a.chain.devices().iter().find(|d| d.id().to_string().eq_ignore_ascii_case(device)).map_or_else(|| device[..device.len().min(8)].to_string(), |d| d.name.clone());
            let kept = || {
                let named = super::machine_names::Named::kept(home, &a.api.user_id().ok()?, &a.chain, &a.device.to_string(), None);
                named.view(device).map(|v| if v.chosen { v.typed().to_string() } else { v.name.clone() })
            };
            kept().unwrap_or_else(listed)
        };
        let usage = crate::usage::Usage::in_home(home).read();
        self.look(&Look { backlog: &backlog, record, usage: &usage, peers: &peers, named: &named, at, now_ms, start: &|t, i| super::release::start(home, t, i), ran: &|id| crate::detached::dir(home, id).is_some_and(|d| d.is_dir()) })
    }

    /// Whether this machine itself was away until now: it did not look for
    /// `Timing::gap`, by its own time or by its clock, which goes on while
    /// it sleeps.
    fn away(&self, at: Duration, now_ms: i64) -> bool {
        let gap = self.timing.gap;
        self.last.is_none_or(|(was, ms)| at.saturating_sub(was) > gap || now_ms.saturating_sub(ms) > gap.as_millis() as i64)
    }

    /// Counts who is silent at `at`, and says whether the backlog is to be
    /// read: this machine was away, one that was silent is back, one has
    /// been silent long enough, or a task is stranded here. Nothing is read
    /// otherwise.
    fn wants(&mut self, peers: &[Peer], at: Duration, now_ms: i64) -> bool {
        let away = self.away(at, now_ms);
        if away {
            self.silent.clear();
        }
        for p in peers.iter().filter(|p| p.standing.silent()) {
            let working = matches!(p.standing, Standing::Silent { working: true });
            let new = Since { at, heard: p.heard.clone(), working, looked: false, opened: None, next: Duration::ZERO, seen: BTreeMap::new(), open: None, unsure: false };
            let s = self.silent.entry(p.device.clone()).or_insert_with(|| new.clone());
            if s.heard != p.heard {
                *s = Since { looked: s.looked, ..new };
            }
        }
        let wants = away || !self.stranded.is_empty() || !self.back(peers).is_empty() || !self.due(at).is_empty();
        if !wants {
            // Those never looked at that are back leave nothing to close.
            self.forget(peers);
            self.last = Some((at, now_ms));
        }
        wants
    }

    /// Those counted silent and looked at that are not any more.
    fn back(&self, peers: &[Peer]) -> Vec<String> {
        self.silent.iter().filter(|(d, s)| s.looked && !peers.iter().any(|p| p.device == **d && p.standing.silent())).map(|(d, _)| d.clone()).collect()
    }

    fn forget(&mut self, peers: &[Peer]) {
        self.silent.retain(|d, _| peers.iter().any(|p| p.device == *d && p.standing.silent()));
    }

    fn due(&self, at: Duration) -> Vec<String> {
        self.silent.iter().filter(|(_, s)| at.saturating_sub(s.at) >= self.timing.ask && at >= s.next).map(|(d, _)| d.clone()).collect()
    }

    /// One look: what of the silent machines' work is taken over here, and
    /// what the person is told by this machine.
    pub fn look(&mut self, l: &Look<'_>) -> Result<Vec<Word>, String> {
        let away = self.away(l.at, l.now_ms);
        if !self.wants(l.peers, l.at, l.now_ms) {
            return Ok(Vec::new());
        }
        let read = l.backlog.read()?;
        self.last = Some((l.at, l.now_ms));
        let me = l.backlog.me();
        let back = self.back(l.peers);
        self.forget(l.peers);
        unstarted(l, &read, &mut self.stranded);
        let mut words: Vec<Word> = away.then_some(me).iter().chain(&back).filter_map(|d| over(l, &read, d)).collect();
        for device in self.due(l.at) {
            words.extend(self.silence(l, &read, &device));
        }
        Ok(words)
    }

    /// The silent machine `device`, looked at: asked, its tasks taken over
    /// where this machine can, and the person told when it is time and this
    /// machine is the one.
    fn silence(&mut self, l: &Look<'_>, read: &Read, device: &str) -> Option<Word> {
        let t = self.timing;
        let s = self.silent.get_mut(device)?;
        s.looked = true;
        let left: Vec<&Entry> = held_by(read, device).collect();
        s.seen = left.iter().map(|e| (e.task.task.clone(), s.seen.get(&e.task.task).copied().unwrap_or(l.at))).collect();
        let Some(q) = read.silence(device) else {
            if left.is_empty() && !s.working {
                // Nothing of its is left behind now. A session there may
                // queue a task yet: that needs no server.
                s.next = l.at + t.again;
            } else {
                let was = read.silences.iter().find(|q| q.silence.silent.eq_ignore_ascii_case(device));
                let new = Silence { silent: device.into(), id: gruntas_store::new_id(), lives: Vec::new(), told: None, over: false };
                s.opened = l.backlog.say_silence(was, &new).ok().map(|q| (q.silence.id, q.version, l.at));
            }
            return None;
        };
        if !matches!(&s.opened, Some((id, version, _)) if *id == q.silence.id && *version == q.version) {
            s.opened = Some((q.silence.id.clone(), q.version, l.at));
        }
        let stands = l.at.saturating_sub(s.opened.as_ref().map_or(l.at, |(_, _, at)| *at));
        if !q.silence.lives.is_empty() && stands >= t.again {
            // Asked again: a task that lived may have gone since.
            let _ = l.backlog.say_silence(Some(q), &Silence { lives: Vec::new(), ..q.silence.clone() });
            return None;
        }
        if l.at.saturating_sub(s.at) < t.silent || stands < t.answer {
            return None;
        }
        let left: Vec<&Entry> = left.into_iter().filter(|e| !q.silence.lives.contains(&e.task.task)).collect();
        // One queued since is not taken before its process could answer.
        let (asked, new): (Vec<&Entry>, Vec<&Entry>) = left.iter().partition(|e| s.seen.get(&e.task.task).is_some_and(|at| l.at.saturating_sub(*at) >= t.answer));
        let open = take(l, q, &asked, &mut self.stranded) + new.len();
        s.open = (open > 0).then(|| s.open.unwrap_or(l.at));
        let waited = s.open.map_or(Duration::ZERO, |at| l.at.saturating_sub(at));
        let by_me = q.silence.told.as_ref() == Some(&l.backlog.me());
        if std::mem::take(&mut s.unsure) && by_me {
            // It was this machine, then: nobody else says it.
            return told(l, read, q, s.working.then_some(true)).map(|text| Word { device: device.into(), silence: q.silence.id.clone(), text });
        }
        // Once told, only a process that is asked is waited for closely.
        let asking = !new.is_empty() || open == 0 && !q.silence.lives.is_empty();
        s.next = if q.silence.told.is_some() && !asking { l.at + t.again } else { l.at };
        if q.silence.told.is_some() || open > 0 && waited < t.tell {
            return None;
        }
        match tell(l, device, s.working) {
            Ok(word) => {
                if word.is_none() && left.is_empty() && q.silence.lives.is_empty() {
                    // All of its were stopped, or taken out: nothing to say.
                    s.next = l.at + t.again;
                }
                word
            }
            // Another tells it, or it was not written: read again.
            Err(e) => {
                s.unsure = matches!(e, Changed::Failed(_));
                None
            }
        }
    }
}

/// The tasks nothing runs while `device` is gone.
fn held_by<'a>(read: &'a Read, device: &'a str) -> impl Iterator<Item = &'a Entry> {
    read.tasks.iter().filter(move |e| e.task.held_by().is_some_and(|d| d.eq_ignore_ascii_case(device)))
}

/// Of `left`, the tasks of the machine silent in `q` that nothing answered
/// for, each that this machine can run claimed and started, and each that
/// was taken over before said lost: how many are neither. One that does not
/// start and cannot be let go is `stranded`.
fn take(l: &Look<'_>, q: &Quiet, left: &[&Entry], stranded: &mut BTreeSet<String>) -> usize {
    let mut me = candidate(l.record);
    let spare = super::release::machine(l.record, l.usage, l.now_ms);
    let mut open = 0;
    for e in left {
        let t = &e.task;
        if t.moved.is_some() {
            open += usize::from(!lose(l, q, e));
            continue;
        }
        // On spare tokens, on the account that has them.
        let account = (t.priority == Priority::Idle).then(|| spares(l, &spare, t));
        if older(t) || able(&me, t).is_err() || account == Some(None) {
            open += 1;
            continue;
        }
        let Ok(claimed) = l.backlog.take_over(e, &q.silence.id, l.now_ms) else {
            // Another's, or not written: looked at again.
            open += 1;
            continue;
        };
        match (l.start)(&claimed.task, account.flatten().as_deref()) {
            Ok(()) => {
                eprintln!("gruntas: backlog task {} is taken over from {}, which went silent", t.task, (l.named)(&q.silence.silent));
                me.placed_recently += 1;
            }
            Err(why) => {
                eprintln!("gruntas: backlog task {} was taken over here but did not start: {why}", t.task);
                // Let go, for this machine or another to take later.
                if let Err(Changed::Failed(_)) = l.backlog.change(&claimed, |now| *now = t.clone()) {
                    stranded.insert(t.task.clone());
                }
                open += 1;
            }
        }
    }
    open
}

/// Each task this machine took over that has no run here: that it was taken
/// was written, and the answer never heard, or it is `stranded`. Started
/// now.
fn unstarted(l: &Look<'_>, read: &Read, stranded: &mut BTreeSet<String>) {
    let me = l.backlog.me();
    let again = std::mem::take(stranded);
    for e in read.tasks.iter().filter(|e| e.task.moved.is_some() && e.task.held_by() == Some(&me) && (again.contains(&e.task.task) || !(l.ran)(&e.task.task))) {
        let spare = super::release::machine(l.record, l.usage, l.now_ms);
        let account = if e.task.priority == Priority::Idle { spares(l, &spare, &e.task) } else { None };
        if let Err(why) = (l.start)(&e.task, account.as_deref()) {
            let wrote = l.backlog.change(e, |t| t.state = TaskState::failed(&me, l.now_ms, format!("it was taken over here but did not start: {why}")));
            if let Err(Changed::Failed(_)) = wrote {
                stranded.insert(e.task.task.clone());
            }
        }
    }
}

/// The account here with tokens to spare for `t`, which waits for those.
fn spares(l: &Look<'_>, machine: &super::release::Machine, t: &BacklogTask) -> Option<String> {
    let waits = BacklogTask { state: TaskState::Waiting, ..t.clone() };
    super::release::pick(machine, std::slice::from_ref(&waits), l.now_ms).pop().map(|(_, i)| i)
}

/// `e`, whose second machine is silent too, said lost: whether it was, by
/// this machine or another.
fn lose(l: &Look<'_>, q: &Quiet, e: &Entry) -> bool {
    let from = e.task.moved.as_ref().map(|m| (l.named)(&m.from)).unwrap_or_default();
    let why = format!("it was taken over from {from}, which went silent, and {}, which took it over, went silent too. It is not started again. Queue it again to run it", (l.named)(&q.silence.silent));
    let wrote = l.backlog.change(e, |t| {
        t.state = TaskState::lost(&q.silence.silent, l.now_ms, why);
        if let Some(m) = &mut t.moved {
            m.lost_in = Some(q.silence.id.clone());
        }
    });
    !matches!(wrote, Err(Changed::Failed(_)))
}

/// The machine `device` is back: its silence closed, and what moved
/// meanwhile told, unless it was already, by whoever closes it.
fn over(l: &Look<'_>, read: &Read, device: &str) -> Option<Word> {
    let q = read.silence(device)?;
    let text = told(l, read, q, Some(false));
    l.backlog.say_silence(Some(q), &Silence { told: q.silence.told.clone().or(Some(l.backlog.me())), over: true, ..q.silence.clone() }).ok()?;
    let text = text.filter(|_| q.silence.told.is_none())?;
    Some(Word { device: device.into(), silence: q.silence.id.clone(), text })
}

/// The person told of the silent machine `device` by this one, if it is the
/// one whose write says so; None where there is nothing to say, as when all
/// its tasks live.
fn tell(l: &Look<'_>, device: &str, working: bool) -> Result<Option<Word>, Changed> {
    // As it stands now, with what was just taken.
    let read = l.backlog.read().map_err(Changed::Failed)?;
    let q = read.silence(device).filter(|q| q.silence.told.is_none()).ok_or(Changed::Conflict)?;
    let Some(text) = told(l, &read, q, working.then_some(true)) else { return Ok(None) };
    l.backlog.say_silence(Some(q), &Silence { told: Some(l.backlog.me()), ..q.silence.clone() })?;
    Ok(Some(Word { device: device.into(), silence: q.silence.id.clone(), text }))
}

/// What the person is told of the silence `q`. `at_work`: it had work that
/// is in no backlog; `Some(false)`: it is back. None when nothing came of it.
fn told(l: &Look<'_>, read: &Read, q: &Quiet, at_work: Option<bool>) -> Option<String> {
    let id = Some(&q.silence.id);
    let back = at_work == Some(false);
    let name = (l.named)(&q.silence.silent).replace("**", "");
    let mut moved: BTreeMap<String, usize> = BTreeMap::new();
    for t in read.tasks.iter().map(|e| &e.task).filter(|t| t.moved.as_ref().is_some_and(|m| Some(&m.silence) == id)) {
        *moved.entry(l.on(t)).or_default() += 1;
    }
    let lost: Vec<&BacklogTask> = read.tasks.iter().map(|e| &e.task).filter(|t| t.moved.as_ref().is_some_and(|m| m.lost_in.as_ref() == id)).collect();
    let stuck: Vec<&BacklogTask> = held_by(read, &q.silence.silent).map(|e| &e.task).filter(|t| !back && !q.silence.lives.contains(&t.task)).collect();
    if moved.is_empty() && lost.is_empty() && stuck.is_empty() && (at_work != Some(true) || !q.silence.lives.is_empty()) {
        return None;
    }
    let mut lines = vec![if back { format!("**{name}** was silent for a while, and is back.") } else { format!("**{name}** has gone silent, and did not say it was going to sleep.") }];
    let tasks = |n: usize| format!("{n} backlog task{}", if n == 1 { "" } else { "s" });
    if !moved.is_empty() {
        let n = tasks(moved.values().sum());
        lines.push(match moved.first_key_value().filter(|_| moved.len() == 1) {
            Some((to, _)) => format!("{n} moved to {to}, and started again there."),
            None => format!("{n} moved, and started again: {}.", moved.iter().map(|(to, n)| format!("{n} to {to}")).collect::<Vec<_>>().join(", ")),
        });
    }
    let each = |all: &[&BacklogTask], why: &dyn Fn(&BacklogTask) -> String| -> Vec<String> {
        let more = all.len().saturating_sub(NAMED_MOST);
        all.iter().take(NAMED_MOST).map(|t| format!("- {}: {}", gruntas_client::lists::clean(&t.description), why(t))).chain((more > 0).then(|| format!("- and {more} more"))).collect()
    };
    if !lost.is_empty() {
        lines.push(format!("{} lost:", tasks(lost.len())));
        lines.extend(each(&lost, &|_| "it had been taken over once already".into()));
    }
    if !stuck.is_empty() {
        let there: Vec<Candidate> = l.there();
        lines.push(format!("{} could not be moved, and wait{}:", tasks(stuck.len()), if stuck.len() == 1 { "s" } else { "" }));
        lines.extend(each(&stuck, &|t| waits_for(&there, t).err().unwrap_or_else(|| "it has not started elsewhere yet".into())));
    }
    if moved.is_empty() && lost.is_empty() && stuck.is_empty() {
        lines.push("It was at work, with nothing in the backlog that another machine could take over.".into());
    }
    Some(lines.join("\n"))
}

impl Look<'_> {
    /// The machines that are there, this one first, by the names the person
    /// reads.
    fn there(&self) -> Vec<Candidate> {
        let others = self.peers.iter().filter_map(|p| match &p.standing {
            Standing::Here(a) => Some(&**a),
            _ => None,
        });
        std::iter::once(self.record)
            .chain(others)
            .map(|a| {
                let mut c = candidate(a);
                c.announcement.name = (self.named)(&a.device);
                c
            })
            .collect()
    }

    /// The machine `t` is, or was, on.
    fn on(&self, t: &BacklogTask) -> String {
        match &t.state {
            TaskState::Running { by, .. } | TaskState::Stopping { by, .. } | TaskState::Done { by, .. } | TaskState::Failed { by, .. } | TaskState::Canceled { by, .. } => (self.named)(by),
            TaskState::Waiting => "no machine yet".into(),
        }
    }
}

/// `w` queued for the person's chat and phone, as an agent that stopped is:
/// the registry's classes are a fixed list.
fn ring(dir: &Path, w: &Word) {
    let spoken = super::chat::plain(None, "Machine silent", &w.text);
    if let Err(e) = rings::ring_saying(dir, Class::HolderGone, 1, Item::Machine { device: w.device.clone() }, &format!("silence:{}", w.silence), jiff::Timestamp::now(), Some(spoken)) {
        eprintln!("gruntas: that a machine of yours went silent could not be kept to tell you: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::backlog::tests::{task, Fake};
    use gruntas_client::assistant::fake::Person;
    use gruntas_client::presence::{AnnouncedRepository, Capacity, Slots};
    use gruntas_client::store::IdKey;
    use std::cell::RefCell;

    const NOW: i64 = 1_800_000_000_000;

    /// The person's machines `desk`, `mini` and `arch` over one registry.
    struct Fleet {
        person: Person,
        store: Fake,
        ids: IdKey,
        /// Each machine's watch.
        watches: RefCell<BTreeMap<&'static str, Watch>>,
        /// The tasks each machine started, with the account.
        started: RefCell<Vec<(&'static str, String, Option<String>)>>,
        /// What each machine told the person.
        told: RefCell<Vec<(&'static str, String)>>,
    }

    impl Fleet {
        fn new() -> Fleet {
            Fleet { person: Person::new("u_1", &["desk", "mini", "arch"]), store: Fake::default(), ids: IdKey::mint(), watches: RefCell::default(), started: RefCell::default(), told: RefCell::default() }
        }

        fn id(&self, name: &str) -> String {
            self.person.device(name).id().to_string()
        }

        fn at(&self, name: &str) -> Backlog<'_> {
            let d = self.person.device(name);
            Backlog::with(&self.store, self.ids.clone(), &self.person.keys, &self.person.chain, d.id(), &d.signing)
        }

        /// `name`'s announcement, with room and a clone of the tasks'
        /// repository.
        fn record(&self, name: &str) -> Announcement {
            let slots = |total| Slots { in_use: 0, total };
            let mut account = crate::sync::announce::tests_instance("claude");
            account.kind = "claude-code".into();
            account.models = vec!["claude-opus-5-5".into()];
            Announcement {
                device: self.id(name),
                name: name.into(),
                instances: vec![account],
                capacity: Some(Capacity { cores: 8, load_1m: 0.5, free_memory: 32 << 30, memory_pressure: None, build_slots: slots(4), agent_slots: slots(4) }),
                repositories: vec![AnnouncedRepository { directory: "/work/app".into(), origin: "github.com/acme/app".into() }],
                accepting: true,
                commands: Some(true),
                features: vec!["linux".into()],
                ..Default::default()
            }
        }

        fn here(&self, name: &str) -> Peer {
            self.is(name, Standing::Here(Box::new(self.record(name))))
        }

        fn is(&self, name: &str, standing: Standing) -> Peer {
            Peer { device: self.id(name), heard: String::new(), standing }
        }

        /// `name`'s look at `secs` with `record`, the others being `peers`.
        fn looks(&self, name: &'static str, record: &Announcement, peers: &[Peer], secs: u64) {
            let backlog = self.at(name);
            let named = |d: &str| ["desk", "mini", "arch"].into_iter().find(|n| self.id(n) == d).unwrap_or("?").to_string();
            let start = |t: &BacklogTask, i: Option<&str>| {
                self.started.borrow_mut().push((name, t.task.clone(), i.map(str::to_string)));
                Ok(())
            };
            let mut watches = self.watches.borrow_mut();
            let w = watches.entry(name).or_insert_with(|| Watch::timed(Timing::default()));
            let l = Look { backlog: &backlog, record, usage: &Default::default(), peers, named: &named, at: Duration::from_secs(secs), now_ms: NOW + secs as i64 * 1_000, start: &start, ran: &|id| self.started.borrow().iter().any(|(m, t, _)| *m == name && t == id) };
            let words = w.look(&l).unwrap();
            self.told.borrow_mut().extend(words.into_iter().map(|w| (name, w.text)));
        }

        /// Both others' looks, once a minute over `minutes`, with `desk` as
        /// `standing` says.
        fn minutes(&self, minutes: std::ops::Range<u64>, desk: &Standing) {
            for m in minutes {
                self.looks("mini", &self.record("mini"), &[self.is("desk", desk.clone()), self.here("arch")], m * 60);
                self.looks("arch", &self.record("arch"), &[self.is("desk", desk.clone()), self.here("mini")], m * 60 + 7);
            }
        }

        /// `t` queued and claimed by `desk`.
        fn runs_on_desk(&self, t: &BacklogTask) {
            let desk = self.at("desk");
            desk.claim(&desk.queue(t).unwrap(), 1).unwrap();
        }

        fn now(&self, id: &str) -> BacklogTask {
            self.at("arch").find(id).unwrap().task
        }

        fn started(&self) -> Vec<(&'static str, String)> {
            self.started.borrow().iter().map(|(m, t, _)| (*m, t.clone())).collect()
        }

        fn told(&self) -> Vec<(&'static str, String)> {
            self.told.borrow().clone()
        }
    }

    const DEAD: Standing = Standing::Silent { working: true };

    fn now_task(id: &str, at: i64) -> BacklogTask {
        task(id, Priority::Now, at)
    }

    /// OC09: a task of a machine silent for five minutes is taken over by
    /// one of the others, and started once, from the job it was queued with;
    /// not a minute before, and never by the second to try.
    #[test]
    fn oc09_a_dead_machines_task_is_taken_over_by_exactly_one() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..5, &DEAD);
        assert_eq!((f.started(), f.now("t-1").state.word()), (vec![], "running"), "silent for four minutes");
        assert!(matches!(&f.now("t-1").state, TaskState::Running { by, .. } if *by == f.id("desk")));
        // Read by both before either writes.
        let (mini, arch) = (f.at("mini"), f.at("arch"));
        let read = arch.find("t-1").unwrap();
        f.minutes(5..9, &DEAD);
        assert_eq!(f.started(), [("mini", "t-1".to_string())]);
        assert_eq!(arch.take_over(&read, "s", 9), Err(Changed::Conflict), "the second of two to take it does not");
        let t = f.now("t-1");
        assert!(matches!(&t.state, TaskState::Running { by, .. } if *by == mini.me()) && t.yields);
        assert_eq!((t.job.as_str(), t.moved.as_ref().map(|m| m.from.clone())), ("am9i", Some(f.id("desk"))), "from the job it was queued with");
        assert!(t.lost_to(&f.id("desk")) && !t.lost_to(&mini.me()));
    }

    /// OC09: one task that waits on the machine that queued it, to run now,
    /// is the others' too once that machine is gone; one that waits for any
    /// machine, was asked to stop or has ended is not.
    #[test]
    fn oc09_only_what_nothing_else_runs_is_taken_over() {
        let f = Fleet::new();
        let desk = f.at("desk");
        desk.queue(&BacklogTask { queued_by: desk.me(), ..now_task("t-queued", 1) }).unwrap();
        desk.queue(&BacklogTask { queued_by: desk.me(), ..task("t-idle", Priority::Idle, 2) }).unwrap();
        f.runs_on_desk(&now_task("t-stopping", 3));
        desk.cancel(&desk.find("t-stopping").unwrap(), 4).unwrap();
        f.runs_on_desk(&now_task("t-done", 5));
        desk.change(&desk.find("t-done").unwrap(), |t| t.state = TaskState::failed("d", 6, "no")).unwrap();
        f.minutes(0..12, &DEAD);
        assert_eq!(f.started(), [("mini", "t-queued".to_string())]);
    }

    /// OC09: a machine that said it was going to sleep keeps its tasks, for
    /// as long as it sleeps, and nothing is said of it; so does one whose
    /// announcement cannot be read here.
    #[test]
    fn oc09_a_sleeping_machine_keeps_its_tasks() {
        for standing in [Standing::Asleep, Standing::Unread] {
            let f = Fleet::new();
            f.runs_on_desk(&now_task("t-1", 1));
            f.minutes(0..60, &standing);
            assert_eq!((f.started(), f.told()), (vec![], vec![]), "{standing:?}");
            assert!(f.at("arch").read().unwrap().silences.is_empty());
            // It wakes, and goes on; then it dies.
            f.minutes(60..61, &Standing::Here(Box::new(f.record("desk"))));
            f.minutes(61..70, &DEAD);
            assert_eq!(f.started().len(), 1);
        }
    }

    /// OC09: a task is taken over once: the machine that took it over dead
    /// too, it reads as lost, and nothing starts it again.
    #[test]
    fn oc09_a_task_taken_over_once_is_lost_with_its_second_machine() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..8, &DEAD);
        assert_eq!(f.started(), [("mini", "t-1".to_string())]);
        assert_eq!(f.at("arch").take_over(&f.at("arch").find("t-1").unwrap(), "s", 1), Err(Changed::Conflict), "whoever asks");
        for m in 8..20 {
            f.looks("arch", &f.record("arch"), &[f.is("desk", DEAD), f.is("mini", DEAD)], m * 60);
        }
        let t = f.now("t-1");
        let TaskState::Failed { reason, lost: true, by, .. } = &t.state else { panic!("{t:?}") };
        assert_eq!((by, reason.as_str()), (&f.id("mini"), "it was taken over from desk, which went silent, and mini, which took it over, went silent too. It is not started again. Queue it again to run it"));
        assert_eq!(f.started().len(), 1, "not started again");
        let told = f.told();
        assert_eq!(told.len(), 2, "{told:?}");
        assert_eq!(told[1].1, "**mini** has gone silent, and did not say it was going to sleep.\n1 backlog task lost:\n- tidy the docs: it had been taken over once already");
    }

    /// OC09: the person hears once of a dead machine, from one of the
    /// others: its name, how many tasks moved and where, and each that could
    /// not with why. One taken over later is not said again.
    #[test]
    fn oc09_the_person_is_told_once_of_a_dead_machine() {
        let f = Fleet::new();
        for (n, id) in ["t-1", "t-2", "t-3", "t-4"].into_iter().enumerate() {
            f.runs_on_desk(&now_task(id, n as i64));
        }
        f.runs_on_desk(&BacklogTask { needs: vec!["xcode".into()], description: "sign the app".into(), ..now_task("t-5", 9) });
        // One slot is free on each.
        let tight = |name: &str| {
            let mut r = f.record(name);
            r.capacity.as_mut().unwrap().agent_slots.in_use = 2;
            r
        };
        for m in 0..30 {
            f.looks("mini", &tight("mini"), &[f.is("desk", DEAD), f.here("arch")], m * 60);
            f.looks("arch", &tight("arch"), &[f.is("desk", DEAD), f.here("mini")], m * 60 + 7);
        }
        let on = |m: &str| f.started().iter().filter(|(on, _)| *on == m).count();
        assert_eq!((on("mini"), on("arch")), (2, 2), "as many as each has room for");
        let told = f.told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].1, "**desk** has gone silent, and did not say it was going to sleep.\n4 backlog tasks moved, and started again: 2 to arch, 2 to mini.\n1 backlog task could not be moved, and waits:\n- sign the app: mini has no xcode, arch has no xcode");
        // A machine with what it needs comes: it is taken, and not said.
        let mut able = f.record("arch");
        able.features.push("xcode".into());
        for m in 30..40 {
            f.looks("arch", &able, &[f.is("desk", DEAD), f.here("mini")], m * 60 + 7);
        }
        assert_eq!(f.started().last().unwrap(), &("arch", "t-5".to_string()));
        assert_eq!(f.told().len(), 1);
    }

    /// OC09: a machine with no room, on battery, that lets no task run
    /// commands or has no clone takes nothing, and says why; one whose
    /// tokens are not to spare leaves a task queued for spare tokens.
    #[test]
    fn oc09_only_a_machine_that_can_run_a_task_takes_it() {
        let f = Fleet::new();
        let t = BacklogTask { commands: true, yields: true, state: TaskState::Running { by: "d".into(), at_ms: 1, unreachable: false }, ..now_task("t-1", 1) };
        let why = |change: &dyn Fn(&mut Announcement), t: &BacklogTask| {
            let mut a = f.record("arch");
            change(&mut a);
            waits_for(&[candidate(&a)], t).err().unwrap_or_default()
        };
        assert_eq!(why(&|_| {}, &t), "");
        assert!(why(&|a| a.commands = Some(false), &t).contains("gruntas server commands on"));
        assert_eq!(why(&|a| a.repositories.clear(), &t), "arch has no clone of github.com/acme/app");
        assert!(why(&|a| (a.accepting, a.not_accepting_reason) = (false, Some(presence::NotAccepting::OnBattery)), &t).starts_with("arch is on battery"));
        assert_eq!(why(&|a| a.capacity.as_mut().unwrap().load_1m = 9.0, &t), "arch is busy (load 9.0 on 8 cores)");
        assert_eq!(why(&|a| a.instances[0].ready = false, &t), "arch has no account ready");
        assert_eq!(why(&|_| {}, &BacklogTask { model: Some("codex/gpt-5".into()), ..t.clone() }), "arch has no account ready for codex/gpt-5");
        assert_eq!(why(&|_| {}, &BacklogTask { model: Some("claude/claude-opus-5-5".into()), ..t.clone() }), "");
        assert_eq!(waits_for(&[], &t), Err("no other machine of yours is online".into()));
        // A run that would write over another's result is left alone.
        assert_eq!(why(&|_| {}, &BacklogTask { yields: false, ..t.clone() }), "the gruntas that runs it is too old to have a task taken over");

        f.runs_on_desk(&task("t-idle", Priority::Idle, 1));
        f.minutes(0..12, &DEAD);
        assert_eq!(f.started(), [], "no tokens to spare");
        assert!(f.told()[0].1.ends_with("- tidy the docs: it was queued for spare tokens, and no machine has any to spend now"), "{:?}", f.told());
        let mut spare = f.record("arch");
        spare.instances[0].login = Some("k".into());
        spare.instances[0].windows = vec![presence::AnnouncedWindow { window: "five_hour".into(), status: gruntas_client::protocol::LimitState::Allowed, used_percent: Some(10.0), resets_at_ms: Some(NOW + 60 * 60_000), seen_at_ms: NOW }];
        for m in 12..20 {
            f.looks("arch", &spare, &[f.is("desk", DEAD), f.here("mini")], m * 60 + 7);
        }
        assert_eq!(*f.started.borrow(), [("arch", "t-idle".to_string(), Some("claude".to_string()))], "on the account that has them");
    }

    /// OC09: a task taken over that does not start is let go as it was, for
    /// the next look.
    #[test]
    fn oc09_a_task_that_does_not_start_is_let_go() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        let before = f.now("t-1");
        let mini = f.at("mini");
        let q = mini.say_silence(None, &Silence { silent: f.id("desk"), id: "s".into(), lives: vec![], told: None, over: false }).unwrap();
        let read = mini.read().unwrap();
        let l = Look { backlog: &mini, record: &f.record("mini"), usage: &Default::default(), peers: &[], named: &|d| d.to_string(), at: Duration::ZERO, now_ms: NOW, start: &|_, _| Err("no".into()), ran: &|_| false };
        assert_eq!(take(&l, &q, &read.tasks.iter().collect::<Vec<_>>(), &mut BTreeSet::new()), 1);
        assert_eq!(f.now("t-1"), before);
    }

    /// OC09: one that neither starts nor can be let go, as the registry is
    /// not reached, is not left running with nothing that runs it: it is
    /// started at the next look, or said to have failed once that is written.
    #[test]
    fn oc09_a_task_that_neither_starts_nor_is_let_go_is_tried_again() {
        for starts in [true, false] {
            let f = Fleet::new();
            f.runs_on_desk(&now_task("t-1", 1));
            let mini = f.at("mini");
            let (record, tries, mut w) = (f.record("mini"), RefCell::new(0), Watch::timed(Timing::default()));
            let start = |_: &BacklogTask, _: Option<&str>| {
                *tries.borrow_mut() += 1;
                if starts && *tries.borrow() > 1 {
                    return Ok(());
                }
                // Nor is the next write, that lets it go or says it failed.
                *f.store.refused.lock().unwrap() = u32::from(*tries.borrow() < 3);
                Err("no".into())
            };
            for m in 0..12u64 {
                // The runner that did not start left its directory here.
                let ran = |_: &str| *tries.borrow() > 0;
                w.look(&Look { backlog: &mini, record: &record, usage: &Default::default(), peers: &[f.is("desk", DEAD)], named: &|d| d.to_string(), at: Duration::from_secs(m * 60), now_ms: NOW + m as i64 * 60_000, start: &start, ran: &ran }).unwrap();
                if m == 5 {
                    assert!(*tries.borrow() == 1 && f.now("t-1").held_by() == Some(&mini.me()), "claimed, and nothing runs it");
                }
            }
            let state = f.now("t-1").state;
            if starts {
                assert!(*tries.borrow() == 2 && matches!(state, TaskState::Running { .. }), "{state:?}");
            } else {
                assert!(*tries.borrow() == 3 && matches!(&state, TaskState::Failed { reason, .. } if reason == "it was taken over here but did not start: no"), "{state:?}");
            }
        }
    }

    /// OC09: a session on a machine whose server is off queues a task (it
    /// needs none) after the others looked and found nothing, and the machine
    /// dies: it is taken over, and the person told, once, that it moved.
    #[test]
    fn oc09_a_task_queued_after_the_first_look_is_taken_over() {
        for standing in [Standing::Gone, Standing::Silent { working: false }] {
            let f = Fleet::new();
            f.minutes(0..10, &standing);
            f.runs_on_desk(&now_task("t-1", 1));
            f.minutes(10..40, &standing);
            assert_eq!(f.started(), [("mini", "t-1".to_string())], "{standing:?}");
            let told = f.told();
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].1.ends_with("\n1 backlog task moved to mini, and started again there."), "{told:?}");
            // Told of it already: one more is taken over, and not said.
            f.runs_on_desk(&now_task("t-2", 2));
            f.minutes(40..70, &standing);
            assert_eq!((f.started().len(), f.told().len()), (2, 1), "{:?}", f.told());
        }

        // The one before was stopped, with nothing said: the next is.
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..5, &Standing::Gone);
        let desk = f.at("desk");
        desk.change(&desk.find("t-1").unwrap(), |t| t.state = TaskState::failed("d", 2, "no")).unwrap();
        f.minutes(5..20, &Standing::Gone);
        assert_eq!((f.started(), f.told()), (vec![], vec![]));
        f.runs_on_desk(&now_task("t-2", 3));
        f.minutes(20..40, &Standing::Gone);
        assert_eq!((f.started().len(), f.told().len()), (1, 1), "{:?}", f.told());
    }

    /// OC09: one queued there later that only another machine can take is not
    /// said to be stuck before that one had its look.
    #[test]
    fn oc09_a_task_queued_later_waits_for_all_before_it_is_said() {
        let f = Fleet::new();
        let mut arch = f.record("arch");
        arch.features.push("xcode".into());
        for m in 0..40 {
            if m == 10 {
                f.runs_on_desk(&BacklogTask { needs: vec!["xcode".into()], ..now_task("t-1", 1) });
            }
            f.looks("mini", &f.record("mini"), &[f.is("desk", Standing::Gone), f.is("arch", Standing::Here(Box::new(arch.clone())))], m * 60);
            f.looks("arch", &arch, &[f.is("desk", Standing::Gone), f.here("mini")], m * 60 + 7);
        }
        assert_eq!(f.started(), [("arch", "t-1".to_string())]);
        assert_eq!(f.told().len(), 1, "{:?}", f.told());
        assert!(f.told()[0].1.ends_with("\n1 backlog task moved to arch, and started again there."), "{:?}", f.told());
    }

    /// OC09, OC07: one queued on a machine that lives, its server off, after
    /// the person was told of that machine is not taken from its process,
    /// which has the time to answer that any other has.
    #[test]
    fn oc09_a_task_queued_after_the_person_was_told_is_asked_for_first() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..12, &Standing::Gone);
        assert_eq!((f.started().len(), f.told().len()), (1, 1));
        f.runs_on_desk(&now_task("t-2", 2));
        for m in 12..60 {
            f.minutes(m..m + 1, &Standing::Gone);
            // Its process looks after the others did, each minute.
            let desk = f.at("desk");
            let read = desk.read().unwrap();
            if let Some(q) = read.silence(&desk.me()).filter(|q| q.silence.lives.is_empty()) {
                desk.say_silence(Some(q), &Silence { lives: vec!["t-2".into()], ..q.silence.clone() }).unwrap();
            }
        }
        assert_eq!((f.started().len(), f.told().len()), (1, 1), "it lives: {:?}", f.started());
        assert!(matches!(&f.now("t-2").state, TaskState::Running { by, .. } if *by == f.id("desk")));
    }

    /// OC09: what the registry lists of a machine is read for what it is: an
    /// announcement that says it sleeps still says so once it has lapsed.
    #[test]
    fn oc09_a_lapsed_announcement_is_read_for_what_it_said() {
        let f = Fleet::new();
        let mini = f.person.device("mini").id();
        let a = Announcer { api: std::sync::Arc::new(gruntas_api::Client::new("http://127.0.0.1:9/v1", "t")), keys: gruntas_client::user_key::UserKeys::new(f.person.keys.newest().clone(), []).unwrap(), chain: f.person.chain.clone(), device: mini };
        let desk = f.person.device("desk").id();
        let read = |online: bool, change: &dyn Fn(&mut Announcement)| {
            let mut said = f.record("desk");
            change(&mut said);
            let sealed = presence::seal(&said, &f.person.keys, f.person.chain.generation(), &desk).unwrap();
            let listed = gruntas_api::sync::Presence { device: desk.to_string(), sealed, updated_at: "then".into(), expires_at: String::new(), online };
            let peers = peers(&a, &[listed]);
            assert_eq!(peers.iter().map(|p| p.device.clone()).collect::<Vec<_>>(), [f.id("desk"), f.id("arch")], "never itself");
            assert_eq!((peers[1].standing.clone(), peers[0].heard.as_str()), (Standing::Gone, "then"), "not listed");
            peers[0].standing.clone()
        };
        assert_eq!(read(false, &|a| a.asleep = true), Standing::Asleep);
        assert_eq!(read(false, &|a| (a.asleep, a.working) = (true, true)), Standing::Asleep);
        assert_eq!(read(false, &|a| a.working = true), Standing::Silent { working: true });
        assert_eq!(read(false, &|_| {}), Standing::Silent { working: false });
        assert!(matches!(read(true, &|_| {}), Standing::Here(_)));
    }

    /// OC09: a machine that did not reach the registry, or slept, counts
    /// from the start again: the others are not dead for its own absence.
    #[test]
    fn oc09_a_machine_that_was_away_itself_takes_nobody_for_dead() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        let looks = |at: u64| f.looks("mini", &f.record("mini"), &[f.is("desk", DEAD)], at);
        looks(0);
        looks(60);
        // Cut off for an hour; back, it finds the desk not listed yet.
        for m in 60..64 {
            looks(m * 60);
        }
        assert!(f.at("arch").read().unwrap().silences.is_empty(), "not even asked");
        assert_eq!(f.started(), []);
        // By its clock alone: its own time stood still while it slept.
        let mut w = Watch::timed(Timing::default());
        assert!(w.wants(&[f.is("desk", DEAD)], Duration::from_secs(1), NOW));
        w.last = Some((Duration::from_secs(1), NOW));
        assert!(!w.wants(&[f.is("desk", DEAD)], Duration::from_secs(2), NOW + 60_000));
        assert!(w.away(Duration::from_secs(3), NOW + 8 * 3_600_000));
        looks(64 * 60);
        looks(65 * 60);
        assert_eq!(f.started().len(), 1, "silent for five minutes that it saw");
    }

    /// OC09: a machine heard of between two looks, however briefly, was not
    /// silent for five minutes.
    #[test]
    fn oc09_a_machine_that_comes_and_goes_is_not_dead() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        for m in 0..30u64 {
            let desk = Peer { heard: format!("{}", m / 3), ..f.is("desk", DEAD) };
            f.looks("mini", &f.record("mini"), &[desk], m * 60);
        }
        assert_eq!((f.started(), f.told()), (vec![], vec![]));
    }

    /// OC09: a write that landed with its answer lost is not lost: the task
    /// it took over is started at the next look, by the machine it is, and
    /// the person is told, once.
    #[test]
    fn oc09_a_write_whose_answer_was_lost_is_followed_up() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..5, &DEAD);
        *f.store.unheard.lock().unwrap() = 1;
        f.looks("mini", &f.record("mini"), &[f.is("desk", DEAD), f.here("arch")], 5 * 60);
        assert_eq!((f.started(), *f.store.unheard.lock().unwrap()), (vec![], 0));
        assert!(matches!(&f.now("t-1").state, TaskState::Running { by, .. } if *by == f.id("mini")), "it was taken");
        // What says that this machine tells the person, unheard too.
        *f.store.unheard.lock().unwrap() = 1;
        f.minutes(6..20, &DEAD);
        assert_eq!((f.started(), f.told().len()), (vec![("mini", "t-1".to_string())], 1), "{:?}", f.told());
    }

    /// OC09: a task run by a gruntas that would write over another's result
    /// is not taken over, and the person is told why.
    #[test]
    fn oc09_an_older_gruntass_run_is_left_alone() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        let desk = f.at("desk");
        desk.change(&desk.find("t-1").unwrap(), |t| t.yields = false).unwrap();
        f.minutes(0..12, &DEAD);
        assert_eq!(f.started(), []);
        assert_eq!(f.told().len(), 1);
        assert!(f.told()[0].1.ends_with("- tidy the docs: the gruntas that runs it is too old to have a task taken over"), "{:?}", f.told());
    }

    /// OC09, OC07: with its server stopped a machine is silent, and its
    /// task runs on: the task's process answers, and it stays; asked again
    /// later with no answer, it is taken over.
    #[test]
    fn oc09_a_task_whose_process_answers_stays() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        let answers = || {
            let desk = f.at("desk");
            let read = desk.read().unwrap();
            if let Some(q) = read.silence(&desk.me()).filter(|q| q.silence.lives.is_empty()) {
                desk.say_silence(Some(q), &Silence { lives: vec!["t-1".into()], ..q.silence.clone() }).unwrap();
            }
        };
        for m in 0..30 {
            f.minutes(m..m + 1, &Standing::Gone);
            answers();
        }
        assert_eq!((f.started(), f.told()), (vec![], vec![]), "it lives, and nothing is wrong");
        f.minutes(30..45, &Standing::Gone);
        assert_eq!(f.started().len(), 1);
        assert_eq!(f.told().len(), 1);
        assert!(f.told()[0].1.contains("1 backlog task moved to "), "{:?}", f.told());
    }

    /// OC09: a machine back closes its silence, so that its next is told
    /// anew; what moved meanwhile is said by it if nobody had said it.
    #[test]
    fn oc09_a_machine_that_is_back_can_go_silent_again() {
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        f.minutes(0..8, &DEAD);
        assert_eq!((f.started().len(), f.told().len()), (1, 1));
        f.looks("desk", &f.record("desk"), &[f.here("mini"), f.here("arch")], 0);
        assert!(f.at("arch").read().unwrap().silence(&f.id("desk")).is_none(), "over");
        f.minutes(8..9, &Standing::Here(Box::new(f.record("desk"))));
        assert_eq!(f.told().len(), 1, "said already");
        f.runs_on_desk(&now_task("t-2", 2));
        f.minutes(9..20, &DEAD);
        assert_eq!((f.started().len(), f.told().len()), (2, 2), "{:?}", f.told());
        assert!(f.told()[1].1.contains("\n1 backlog task moved to mini, and started again there."), "that silence's alone: {:?}", f.told());

        // Taken over, and the machine back before anyone said so.
        let f = Fleet::new();
        f.runs_on_desk(&now_task("t-1", 1));
        let mini = f.at("mini");
        mini.say_silence(None, &Silence { silent: f.id("desk"), id: "s".into(), lives: vec![], told: None, over: false }).unwrap();
        mini.take_over(&mini.find("t-1").unwrap(), "s", 5).unwrap();
        f.looks("desk", &f.record("desk"), &[f.here("mini")], 0);
        assert_eq!(f.told(), [("desk", "**desk** was silent for a while, and is back.\n1 backlog task moved to mini, and started again there.".to_string())]);
    }

    /// OC09: a machine that was at work with nothing in the backlog is said,
    /// once; one that was idle, or stopped cleanly, is not.
    #[test]
    fn oc09_a_machine_at_work_is_said_and_an_idle_one_is_not() {
        let f = Fleet::new();
        f.minutes(0..20, &DEAD);
        assert_eq!(f.told().iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(), ["**desk** has gone silent, and did not say it was going to sleep.\nIt was at work, with nothing in the backlog that another machine could take over."]);
        for quiet in [Standing::Silent { working: false }, Standing::Gone] {
            let f = Fleet::new();
            f.minutes(0..20, &quiet);
            assert_eq!(f.told(), [], "{quiet:?}");
            assert!(f.store.rows.lock().unwrap().is_empty(), "nothing written of it");
        }
    }
}
