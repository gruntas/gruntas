//! The commands another of the person's devices sends this host (R-HOST-4;
//! engineering/harness.md → Sync → Starting a session from another device),
//! delivered in each presence refresh's answer (`announce`) until the host
//! answers, and over the registry's feed as it is sent (`feed`): `start`, a session in a directory this host announced, on a
//! model it has ready, in the host's own default permission mode for that
//! directory, whatever the command says; and `take`, a session another host
//! holds moved here (R-HAND-1, R-HAND-4).
//!
//! **Once.** The last `KEEP` ids answered are kept with the sealed answer
//! given, as the bridge keeps its command ids: a delivered id already
//! answered is answered the same again, and nothing runs. One being worked
//! on, or whose answer is on its way, is skipped until it is done. One that
//! does not open gets no answer (an answer would need a key the sender
//! proved it holds) and is said once in host.log; it is tried again a
//! minute later, as the host reads its device list again each minute,
//! since a device paired since, or a user key rotated since, is not yet on
//! the list this host holds. Those
//! are kept apart, `UNOPENED` at most, so bytes nobody can open never push
//! an answered id out.
//!
//! **Start.** On a thread of its own, so a slow start never holds the
//! refresh up, nor does an answer sent: the directory checked against what
//! this host offers, read again now; the model checked by the daemon
//! (`switchModel` with no session); then a background client of the daemon,
//! connected in that directory and answering approvals as a bridge's does,
//! sends the prompt and waits for the turn's `turn.started`, whose session
//! id is the answer. Automatic sync takes the session up at that first
//! turn, and the client follows that turn to its end (`follow_start`): each
//! approval and question it asks waits for the person — handed to the
//! question hold (`announce::Options::questions`) when there is one, else
//! answered from the session's bridge or an attached client — and none is
//! denied for want of an answering client, after a minute or ever (the
//! Direction spec, replacing the 60-second hold). The session runs in a
//! fresh worktree of the directory (D2), held live until that turn ends.
//!
//! **Take.** The directory checked as for a start, then `gruntas sync take
//! <session>` run there (`Options::take`), detached, as the person would run
//! it on this machine: this host is still the one that asks for the session,
//! and the take's own checks — the instance by name and ready, a backend's
//! repository trusted, the clone having the commit — refuse before anything
//! moves. Its output is read until it says the session moved here
//! (`moved_line`), when the answer is `taken` and the take is left running,
//! hosting the session as it does on a terminal; or until it ends, when its
//! error's fix, the refusal, is the answer. One at a time: another is
//! `busy`. A take still running after `TAKE_WAIT` is answered
//! `take_unfinished` and left to finish: it may hold the lease by then.
//!
//! **The god agent's** `read`, `changes`, `message` and `interrupt` are
//! answered by `super::god`, on a thread as a start is. An answer too big
//! for the registry's 4 KB goes in the command's answer record, written
//! before the answer that points at it (`host_command::seal_answer_or_record`).
//! Lists and decisions' `lists` and `decide` are answered by
//! `super::lists` the same way; a `decide` is told the device that sent it.
//! The assistant's five (`repoRead`, `ledger`, `planStep`, `ruleAnswer`,
//! `assistantRequest`) by `super::assistant`, told it too.
//!
//! **Run** (R-ALLOC-3, R-ALLOC-5): a task a supervisor hands this machine.
//! A job named in no shape a stored job has is refused `bad_job` as the
//! command opens (`host_command::open_command`). Then it is admitted
//! (`admit`) before anything else, in this order: within its
//! `notAfterMs` by this machine's clock (else `bad_job`), accepting (else
//! `not_accepting`), on mains power (else `on_battery`, R-SRV-8; a task
//! already running when the machine goes on battery runs to its end), a
//! trusted directory whose origin is the task's (else
//! `no_clone`), the model's instance ready here (else `no_model`), then an
//! agent slot claimed (else `no_slot`), held until the child's turn
//! completes. Then the job is read (never spent: a fallback machine may
//! read it too) and applied into a fresh worktree (`handoff::apply_job`;
//! else `bad_job`, the slot let go), and the child, a full session, runs
//! the one turn, the job's prompt. Its mode is the host's own for that
//! directory, made `default` when it asks nobody, as for a start, or the
//! `run`'s, when that is stricter or lets the child edit its worktree
//! (`host_command::child_mode`, A17). Its lease refused over the machine limit is
//! `machine_limit`. `started` carries the child's session id, and is not
//! sent past `notAfterMs`: the child is stopped and its worktree removed
//! instead, as the supervisor has moved on. When the turn completes, the
//! child's bridge stores its result and logs `task.result` (slice 06),
//! reading the child's `task.json` (`TaskRun`) for what to pack it against.
//! The child's turn runs in the daemon; this host follows it, holding the
//! slot, and denies each approval it asks, keeping them in `task.json`.

use super::announce::{Announcer, FRESH_EVERY, Options};
use super::auto::Config;
use super::handoff;
use crate::daemon::client::Client as Daemon;
use crate::protocol::{
    ApprovalDecision, Attendance, Command, LiveEvent, LogBody, PermissionMode, StreamLine,
};
use gruntas_api::sync::DeliveredCommand;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{
    self, HostAnswer, HostCommand, RunRefusal, RunTask, SessionPing,
};
use gruntas_client::presence::{AnnouncedInstance, AnnouncedRepository};
use gruntas_client::status::Health;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many answered command ids are kept, as the bridge keeps its own.
pub const KEEP: usize = 4096;

/// How many ids that did not open are kept, apart from the answered ones.
const UNOPENED: usize = 256;

/// How long a take is waited for: its own wait for the session's host to
/// hand it over (five minutes), and a minute for the rest.
pub const TAKE_WAIT: Duration = Duration::from_secs(6 * 60);

/// How often a take's output is read.
const TAKE_EVERY: Duration = Duration::from_millis(200);

/// The start of the line `gruntas sync take` says once the session moved
/// here, and before it hosts it: how the take's watcher knows.
pub fn moved_line(session: &str) -> String {
    format!("gruntas: session {session} moved here")
}

/// What is kept of a command answered.
enum Kept {
    /// Answered, not yet sealed: the keys were not to hand.
    Answer { from: DeviceId, answer: HostAnswer },
    /// The sealed answer given, and its answer record when it did not fit,
    /// sent again as they are whenever the command is delivered again: the
    /// registry takes the same bytes as a repeat.
    Sealed(Sealed),
}

/// A sealed answer, and the answer record it points at, if any.
type Sealed = (Vec<u8>, Option<Record>);

/// An answer record, and the `host_failed` answer sent instead when the
/// registry refuses it for good (too big, the command gone, a registry
/// without answer records), so the asker is told rather than left waiting.
#[derive(Clone)]
struct Record {
    sealed: Vec<u8>,
    failed: Vec<u8>,
}

/// The commands this host has taken, across its publisher's runs; the
/// second lock makes one `take` at a time, as two paths deliver (the
/// presence refresh and the feed, `super::feed`).
#[derive(Default)]
pub(crate) struct Commands(Mutex<State>, Mutex<()>);

#[derive(Default)]
struct State {
    /// Ids answered, oldest first, at most `KEEP`.
    order: VecDeque<String>,
    kept: HashMap<String, Kept>,
    /// Ids that did not open, and when they were last tried.
    unopened: HashMap<String, Instant>,
    /// Ids a thread is working on, or sending the answer to, now.
    working: HashSet<String>,
    /// A take runs.
    taking: bool,
}

impl State {
    fn keep(&mut self, id: &str, k: Kept) {
        self.unopened.remove(id);
        if self.kept.insert(id.to_string(), k).is_none() {
            self.order.push_back(id.to_string());
        }
        while self.order.len() > KEEP {
            if let Some(old) = self.order.pop_front() {
                self.kept.remove(&old);
            }
        }
    }

    fn not_opened(&mut self, id: &str) {
        if self.unopened.len() >= UNOPENED
            && let Some(oldest) = self
                .unopened
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(id, _)| id.clone())
        {
            self.unopened.remove(&oldest);
        }
        self.unopened.insert(id.to_string(), Instant::now());
    }

    /// The answer to `id` sealed by `a`, if it is not yet, and kept so.
    fn sealed(&mut self, id: &str, a: &Announcer) -> Option<Sealed> {
        let sealed = match self.kept.get(id)? {
            Kept::Sealed(b) => return Some(b.clone()),
            Kept::Answer { from, answer } => match host_command::seal_answer_or_record(
                answer,
                id,
                &a.device,
                from,
                &a.keys,
                a.chain.generation(),
            ) {
                Ok((answer, None)) => (answer, None),
                Ok((answer, Some(record))) => {
                    let refused = HostAnswer::refused(
                        "host_failed",
                        "the answer was too big to send and its record could not be stored. See host.log there",
                    );
                    let failed = host_command::seal_answer(
                        &refused,
                        id,
                        &a.device,
                        from,
                        &a.keys,
                        a.chain.generation(),
                    )
                    .ok()?;
                    (
                        answer,
                        Some(Record {
                            sealed: record,
                            failed,
                        }),
                    )
                }
                // Too big even for an answer record: sealing it again won't
                // help, so the asker is told, in a refusal, which fits.
                Err(e) => match host_command::seal_answer(
                    &HostAnswer::refused(
                        "host_failed",
                        format!("the answer could not be sent: {e}"),
                    ),
                    id,
                    &a.device,
                    from,
                    &a.keys,
                    a.chain.generation(),
                ) {
                    Ok(b) => {
                        eprintln!(
                            "gruntas: the answer to command {id} could not be sealed: {e}; it is answered host_failed"
                        );
                        (b, None)
                    }
                    Err(e) => {
                        eprintln!(
                            "gruntas: the answer to command {id} could not be sealed: {e}; it is tried again at the next refresh"
                        );
                        return None;
                    }
                },
            },
        };
        self.keep(id, Kept::Sealed(sealed.clone()));
        Some(sealed)
    }

    /// The answer to `id` landed: its record's bytes, up to 64 KB, are not
    /// kept for a resend that won't come.
    fn landed(&mut self, id: &str) {
        if let Some(Kept::Sealed((_, record))) = self.kept.get_mut(id) {
            *record = None;
        }
    }
}

impl Commands {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Each delivered command taken: answered again, skipped, refused, or
    /// started on a thread of its own. `host` is this device's name on the
    /// list, named in a refusal. Nothing here waits on the network: an
    /// answer goes from a thread of its own.
    pub(crate) fn take(
        me: &Arc<Commands>,
        c: &Arc<Config>,
        a: &Announcer,
        host: &str,
        delivered: Vec<DeliveredCommand>,
    ) {
        // One at a time: the same command delivered by both paths at once
        // is checked against what the first did, never started twice.
        let _one = me.1.lock().unwrap_or_else(|e| e.into_inner());
        for d in delivered {
            // The registry's, so said escaped.
            let id = d.id.to_ascii_lowercase();
            // A teammate's, over the link between two people's devices
            // (the clusters spec, R-CLU-13): never one of the person's own.
            if !d.workspace.is_empty() {
                teammate(me, c, a, host, d);
                continue;
            }
            let shown = id.escape_debug().to_string();
            {
                let mut s = me.lock();
                if s.working.contains(&id)
                    || s.unopened
                        .get(&id)
                        .is_some_and(|at| at.elapsed() < FRESH_EVERY)
                {
                    continue;
                }
                if s.kept.contains_key(&id) {
                    // Not landed before: sent again as it was.
                    if let Some(sealed) = s.sealed(&id, a) {
                        drop(s);
                        send(me, &id, sealed, a.api.clone());
                    }
                    continue;
                }
            }
            let opened = DeviceId::parse(&d.from)
                .ok_or_else(|| {
                    format!(
                        "the registry names its sender {:?}, which is no device id",
                        d.from
                    )
                })
                .and_then(|from| {
                    host_command::open_command(
                        &d.sealed,
                        &id,
                        &from,
                        &a.device,
                        &a.keys,
                        &a.chain,
                        super::remote::level(&c.sessions),
                    )
                    .map(|o| (from, o))
                });
            match opened {
                Err(e) => {
                    let mut s = me.lock();
                    if !s.unopened.contains_key(&id) {
                        eprintln!(
                            "gruntas: a command delivered to this machine ({shown}) did not open, and is not answered: {e}"
                        );
                    }
                    s.not_opened(&id);
                }
                Ok((from, Ok(HostCommand::Ping { session }))) => {
                    // Answered here and now: nothing to run (D5).
                    let answer = HostAnswer::Pong {
                        session: session.map(|s| ping_session(&c.socket, &s)),
                        remote: Some(super::remote::level(&c.sessions).name().into()),
                    };
                    let sealed = {
                        let mut s = me.lock();
                        s.keep(&id, Kept::Answer { from, answer });
                        s.sealed(&id, a)
                    };
                    if let Some(sealed) = sealed {
                        send(me, &id, sealed, a.api.clone());
                    }
                }
                Ok((from, Err(answer))) => {
                    let sealed = {
                        let mut s = me.lock();
                        s.keep(&id, Kept::Answer { from, answer });
                        s.sealed(&id, a)
                    };
                    if let Some(sealed) = sealed {
                        send(me, &id, sealed, a.api.clone());
                    }
                }
                Ok((from, Ok(command))) => {
                    // Counted until its thread ends, unless the daemon is
                    // restarting onto a new release: then it is not
                    // started, and runs when delivered again, to the
                    // daemon that comes back.
                    let Some(flight) = InFlight::enter() else {
                        continue;
                    };
                    me.lock().working.insert(id.clone());
                    let sent = sent_at(&d.created_at);
                    let (me2, c2, id2, host) =
                        (me.clone(), c.clone(), id.clone(), host.to_string());
                    let spawned = std::thread::Builder::new().name("gruntas-host-command".into()).spawn(move || {
                        let told = std::cell::Cell::new(false);
                        let tell = |answer: HostAnswer| {
                            told.set(true);
                            finish(&me2, &c2, &id2, from, answer);
                        };
                        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&me2, &c2, &host, &id2, &from, sent, command, &tell)));
                        if ran.is_err() && !told.get() {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tell(HostAnswer::refused("host_failed", "the host's command panicked. See host.log on it, and send it again"))));
                        }
                        // However it ended, the id is no longer worked on.
                        me2.lock().working.remove(&id2);
                        drop(flight);
                    });
                    if spawned.is_err() {
                        // Not started: delivered again, it is tried again.
                        me.lock().working.remove(&id);
                    }
                }
            }
        }
    }
}

/// A teammate's command (`super::teammates`), answered on a thread of its
/// own, once: its answer kept as a person's command's is, and sent again as
/// it was whenever it is delivered again.
fn teammate(me: &Arc<Commands>, c: &Arc<Config>, a: &Announcer, host: &str, d: DeliveredCommand) {
    let id = d.id.to_ascii_lowercase();
    {
        let mut s = me.lock();
        if s.working.contains(&id)
            || s.unopened
                .get(&id)
                .is_some_and(|at| at.elapsed() < FRESH_EVERY)
        {
            return;
        }
        // Answered before this process started: sent again as it was, and
        // never run a second time.
        if !s.kept.contains_key(&id)
            && let Some(sealed) = c
                .gruntas_home
                .as_deref()
                .and_then(|h| super::teammates::answered(h, &id, unix_now()))
        {
            s.keep(&id, Kept::Sealed((sealed, None)));
        }
        // Only ever kept sealed: answered again as it was.
        if let Some(Kept::Sealed(sealed)) = s.kept.get(&id) {
            let sealed = sealed.clone();
            drop(s);
            send(me, &id, sealed, a.api.clone());
            return;
        }
        // A bounded number at once: the rest are delivered again.
        if TEAMMATE_THREADS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            >= MOST_TEAMMATE_THREADS
        {
            TEAMMATE_THREADS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        s.working.insert(id.clone());
    }
    let (me2, c2, api, host, id2) = (
        me.clone(),
        c.clone(),
        a.api.clone(),
        host.to_string(),
        id.clone(),
    );
    let spawned = std::thread::Builder::new().name("gruntas-teammate".into()).spawn(move || {
        let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let a = c2.announce.as_ref().and_then(|o| (o.keys)(false).ok())?;
            teammate_answer(&c2, &a, &host, &d)
        }))
        .ok()
        .flatten();
        let mut s = me2.lock();
        match answered {
            Some((answer, sealed)) => {
                if let HostAnswer::Refused { code, message } = &answer {
                    eprintln!("gruntas: a teammate (user {}) asked something of this machine, refused: {} ({})", d.user.escape_debug(), message.escape_debug(), code.escape_debug());
                }
                if let Some(Err(e)) = c2.gruntas_home.as_deref().map(|h| super::teammates::remember(h, &id2, &sealed, unix_now())) {
                    eprintln!("gruntas: the answer to a teammate's command ({}) could not be kept, so a restart may not know it was answered: {e}", id2.escape_debug());
                }
                s.keep(&id2, Kept::Sealed((sealed.clone(), None)));
                s.working.remove(&id2);
                drop(s);
                deliver(&me2, &api, &id2, &(sealed, None));
            }
            None => {
                s.not_opened(&id2);
                s.working.remove(&id2);
            }
        }
        TEAMMATE_THREADS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    });
    if spawned.is_err() {
        TEAMMATE_THREADS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        me.lock().working.remove(&id);
    }
}

/// Teammates' commands worked on now, and the most at once.
static TEAMMATE_THREADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MOST_TEAMMATE_THREADS: usize = 8;

/// The revocations this host keeps (R-CLU-15), across its commands: read
/// from `home` the first time, so a restart keeps each loss's time.
fn revocations(home: Option<&Path>) -> &'static Mutex<gruntas_client::teammate::Revocations> {
    static R: std::sync::OnceLock<Mutex<gruntas_client::teammate::Revocations>> =
        std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(home.map(super::teammates::revocations).unwrap_or_default()))
}

use super::teammates::running;

fn unix_now() -> u64 {
    jiff::Timestamp::now().as_second().max(0) as u64
}

/// How often the revocation sweep looks at the teammates' running turns.
const SWEEP_EVERY: Duration = Duration::from_secs(30);

/// The revocation sweep (R-CLU-15), on a thread of its own while any
/// teammate's turn runs here: every `SWEEP_EVERY`, each workspace's running
/// turns held to the machine as it reads now (`teammates::stop_due`), the
/// losses kept, and each turn due stopped through the daemon. One at a
/// time; it ends when no turn is left.
fn sweep(c: Arc<Config>, host: String) {
    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ON.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("gruntas-teammate-sweep".into())
        .spawn(move || {
            loop {
                while running().in_use() > 0 {
                    std::thread::sleep(SWEEP_EVERY);
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        sweep_once(&c, &host)
                    }));
                }
                ON.store(false, std::sync::atomic::Ordering::SeqCst);
                // A turn that started as this one was ending found it still on:
                // it is swept all the same.
                if running().in_use() == 0 || ON.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
            }
        });
    if spawned.is_err() {
        ON.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

fn sweep_once(c: &Config, host: &str) {
    let Some(a) = c.announce.as_ref().and_then(|o| (o.keys)(false).ok()) else {
        return;
    };
    for ws in running().workspaces() {
        let Some((now, home, keys)) = machine_now(c, &a, &ws, None) else {
            continue;
        };
        let (device, signing) = keys;
        let h = super::teammates::Host {
            api: &a.api,
            home: &home,
            sessions: &c.sessions,
            device: &device,
            signing: &signing,
            chain: &a.chain,
            keys: &a.keys,
            user: &now.1,
            name: host,
            owner: "its owner",
        };
        let sharing = super::sharing::Sharing::load(&home).unwrap_or_default();
        let read = super::teammates::read(super::teammates::list(&h, &ws), &sharing, &ws, &now.0);
        let m = read.machine(&h, &ws, &now.0);
        let interrupt = |session: &str| interrupt(c, session);
        let mut r = revocations(Some(&home))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        super::teammates::stop_due(&m, &mut r, &running().in_workspace(&ws), &interrupt);
        super::teammates::keep_revocations(&home, &r);
    }
}

/// `session`'s running turn stopped by the daemon, as the machine's own
/// act (R-CLU-15): nobody's steer.
fn interrupt(c: &Config, session: &str) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(async {
        if let Ok(d) = Daemon::connect_as(&c.socket, Path::new("/"), &c.version, false, true).await
        {
            let (tx, _rx) = tokio::sync::mpsc::channel(1);
            if let Err(e) = d
                .execute(
                    Command::Interrupt {
                        session_id: session.to_string(),
                        origin: None,
                    },
                    tx,
                )
                .await
            {
                eprintln!(
                    "gruntas: session {session}'s turn could not be stopped: {}",
                    e.message
                );
            }
        }
    });
}

/// This machine read now for `ws`, as admission and the sweep read it,
/// with gruntas's home, this device's keys and its owner's user id. `user`,
/// when given, is a teammate whose membership the registry is asked about.
#[allow(clippy::type_complexity)]
fn machine_now(
    c: &Config,
    a: &Announcer,
    ws: &str,
    user: Option<&str>,
) -> Option<(
    (super::teammates::Now, String),
    std::path::PathBuf,
    (
        gruntas_client::e2e::DeviceKey,
        gruntas_client::e2e::SigningKey,
    ),
)> {
    let o = c.announce.as_ref()?;
    let home = c.gruntas_home.clone()?;
    let store = gruntas_client::keystore::Keystore::new(&home);
    let keys = match (store.device_key(), store.signing_key()) {
        (Ok(d), Ok(s)) => (d, s),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!(
                "gruntas: a teammate's work could not be looked at: this machine's keys could not be read: {e}"
            );
            return None;
        }
    };
    // A registry that doesn't answer still has the machine look at its
    // teammates. The user id only opens the person's sealed pins: with
    // this machine's own pin the list reads as before, and without one it
    // can't be read, which stops teammates' running turns at the window
    // (`Revocations::observe`) until a sweep reads it again.
    let me_user = a.api.verify_key().map(|k| k.user_id).unwrap_or_default();
    let (accepting, on_battery) = (
        (c.policy)().is_ok_and(|p| p.on && p.accepting),
        (o.on_battery)(),
    );
    let (registry, reports) = (o.instances)();
    let instances = super::announce::instances(&registry, &reports, None);
    let agent_slots = registry.agents.as_ref().map_or(0, |p| p.size());
    // The registry's word narrows only: a frozen cluster, and a membership
    // it no longer lists.
    let frozen = a
        .api
        .named_clusters(ws)
        .map(|n| n.into_iter().filter(|c| c.frozen).map(|c| c.name).collect())
        .unwrap_or_default();
    let members = a.api.members(ws).ok();
    let ended = match (&members, user) {
        (Some(m), Some(u)) if !m.iter().any(|m| m.user_id == u) => vec![u.to_string()],
        (Some(m), None) => running()
            .in_workspace(ws)
            .into_iter()
            .map(|(_, u)| u)
            .filter(|u| !m.iter().any(|m| m.user_id == *u))
            .collect(),
        _ => Vec::new(),
    };
    let now = super::teammates::Now {
        now: unix_now(),
        accepting,
        on_battery,
        instances,
        agent_slots: u32::try_from(agent_slots).unwrap_or(u32::MAX),
        in_use: running().in_use(),
        frozen,
        ended,
    };
    Some(((now, me_user), home, keys))
}

/// `d` answered by `super::teammates` with this machine read now.
fn teammate_answer(
    c: &Arc<Config>,
    a: &Announcer,
    host: &str,
    d: &DeliveredCommand,
) -> Option<(HostAnswer, Vec<u8>)> {
    let ws = d.workspace.as_str();
    let ((now, me), home, (device, signing)) = machine_now(c, a, ws, Some(&d.user))?;
    let h = super::teammates::Host {
        api: &a.api,
        home: &home,
        sessions: &c.sessions,
        device: &device,
        signing: &signing,
        chain: &a.chain,
        keys: &a.keys,
        user: &me,
        name: host,
        owner: "its owner",
    };
    let sender = |ws: &str, user: &str| super::people::member_chain(&a.api, ws, user);
    let deliver = |session: &str, s: super::god::inbox::Steer| steer_teammates(c, session, s);
    let start = |hosting: &super::teammates::Hosting| start_teammate(c, host, hosting);
    super::teammates::answer(
        &h,
        d,
        &now,
        revocations(Some(&home)),
        &sender,
        &deliver,
        &start,
    )
}

/// A teammate's steer of their running turn, through the daemon: words
/// into the turn or the turn stopped, never a new turn — each of a
/// teammate's turns is one their task started, holding a slot and swept
/// (R-CLU-15).
fn steer_teammates(c: &Config, session: &str, s: super::god::inbox::Steer) -> HostAnswer {
    let command = match s {
        super::god::inbox::Steer::Message { text, origin, .. } => Command::Steer {
            session_id: session.to_string(),
            text,
            images: Vec::new(),
            origin: Some(Box::new(origin)),
        },
        super::god::inbox::Steer::Interrupt { origin, .. } => Command::Interrupt {
            session_id: session.to_string(),
            origin: Some(Box::new(origin)),
        },
        super::god::inbox::Steer::Notice { .. } => {
            return HostAnswer::refused("bad_command", "not a teammate's steer");
        }
    };
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return HostAnswer::refused(
            "host_failed",
            "this machine has no async runtime for the steer. Try again",
        );
    };
    rt.block_on(async {
        let d = match Daemon::connect_as(&c.socket, Path::new("/"), &c.version, false, true).await {
            Ok(d) => d,
            Err(_) => return HostAnswer::refused("host_unavailable", "gruntas is not running in the background on the host. It starts again with the next gruntas there"),
        };
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        match d.execute(command, tx).await {
            Ok(_) => HostAnswer::Delivered { session: session.to_string() },
            Err(e) if e.code == "no_running_turn" => HostAnswer::refused("nothing_running", format!("nothing is running in session {session}. Send a new task for more")),
            Err(e) => HostAnswer::refused(&e.code, e.message),
        }
    })
}

/// An admitted teammate's task started (R-CLU-12 – R-CLU-14): its teammate
/// slot held from here to the end of its turn, and the task run on a
/// thread of its own as a `run` is (`teammate_run`). Answered with its
/// first answer: `started` once the turn is and its bridge holds the lease
/// as the teammate's, else the refusal.
fn start_teammate(c: &Arc<Config>, host: &str, h: &super::teammates::Hosting) -> HostAnswer {
    // Only where the daemon fences a teammate's session (`host.rs`, unix).
    if cfg!(not(unix)) {
        return HostAnswer::refused(
            "host_refused",
            format!("{host} can't fence a teammate's task on this system, so it runs none"),
        );
    }
    let id = h.run.grant.session.to_ascii_lowercase();
    if !crate::log::valid_id(&id) || h.run.grant.key().is_none() {
        return HostAnswer::refused(
            gruntas_client::teammate::Refusal::BadRequest.code(),
            "the task's session grant is not one gruntas reads. Send it again",
        );
    }
    if c.sessions.join(&id).exists() {
        return HostAnswer::refused(
            gruntas_client::teammate::Refusal::BadRequest.code(),
            format!("{host} already has a session {id}. Send the task again, with a new session"),
        );
    }
    let turn = gruntas_client::teammate::Turn {
        session: id.clone(),
        teammate: h.admitted.root,
        name: h.admitted.name.clone(),
    };
    let Some(held) = running().hold(turn, &h.user, &h.run.workspace) else {
        return HostAnswer::refused(
            gruntas_client::teammate::Refusal::BadRequest.code(),
            format!("{host} is already starting session {id}"),
        );
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let (c2, host2) = (c.clone(), host.to_string());
    let (admitted, run, user, signer) = (
        h.admitted.clone(),
        h.run.clone(),
        h.user.clone(),
        h.signer.clone(),
    );
    let spawned = std::thread::Builder::new()
        .name("gruntas-teammate-run".into())
        .spawn(move || {
            let _held = held;
            let tell = move |a: HostAnswer| {
                let _ = tx.send(a);
            };
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                teammate_run(&c2, &host2, &admitted, &run, &user, &signer, &tell)
            }));
        });
    if spawned.is_err() {
        return HostAnswer::refused(
            "host_failed",
            format!("{host} could not start the task. Try again"),
        );
    }
    sweep(c.clone(), host.to_string());
    let wait = Duration::from_millis(
        u64::try_from(h.run.not_after_ms.saturating_sub(now_ms())).unwrap_or(0),
    ) + LEASE_WAIT;
    rx.recv_timeout(wait).unwrap_or_else(|_| {
        HostAnswer::refused(
            "not_started",
            format!("the task did not start on {host} in time. Send it again"),
        )
    })
}

/// A teammate's task, run (R-CLU-14): as `run_task` runs a person's own,
/// in a fresh worktree of a repository of its own made from this machine's
/// trusted clone of its origin (`handoff::apply_job_apart`), its
/// job read through the holder's calls, on the admitted shareable instance;
/// in a session at the grant's id, its teammate record and grant written
/// before its log, so the daemon fences its turn (`teammates::sandbox`) and
/// the bridge publishes it as theirs (`teammates::bridged`).
fn teammate_run(
    c: &Config,
    host: &str,
    admitted: &gruntas_client::teammate::Admitted,
    run: &gruntas_client::teammate::TeammateRun,
    user: &str,
    signer: &str,
    tell: &dyn Fn(HostAnswer),
) {
    let Some(o) = c.announce.as_ref() else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} does not announce itself, so it runs no task"),
        ));
    };
    let repositories = match (c.policy)() {
        Ok(p) => repositories(&offered(c, o, &p)),
        Err(e) => {
            return tell(
                RunRefusal::NotAccepting
                    .answer(format!("{host} cannot read its sync settings: {e}")),
            );
        }
    };
    let Some(repository) = repositories.into_iter().find(|r| r.origin == run.origin) else {
        return tell(RunRefusal::NoClone.answer(format!(
            "{host} has no clone of {}. Its owner can clone it there and run gruntas trust in it",
            run.origin
        )));
    };
    let directory = std::path::PathBuf::from(&repository.directory);
    let a = match (o.keys)(false) {
        Ok(a) => a,
        Err(super::announce::Refusal { code, message, .. }) => {
            return tell(HostAnswer::refused(&code, message));
        }
    };
    // Every write of the teammate's session, the job read included, is the
    // holder's for them: none of it is the owner's.
    let a = Announcer {
        api: Arc::new(a.api.holder_for(&run.workspace, user)),
        ..a
    };
    let mode = match (o.mode_for)(&directory) {
        Ok(m) => host_command::child_mode(m, None),
        Err((code, message)) => return tell(HostAnswer::refused(&code, message)),
    };
    let bad = |message: String| tell(RunRefusal::BadJob.answer(message));
    let bundle = match read_job(&a.api, &run.job) {
        Ok(b) if b.prompt.trim().is_empty() => return bad("the job carries no prompt".into()),
        Ok(b) => b,
        Err(e) => return bad(e),
    };
    let Some(worktrees) = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env) else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} found no home directory to make worktrees under"),
        ));
    };
    // A worktree of a repository of its own, which holds the job's base and
    // snapshot and nothing else of the clone's (`apply_job_apart`).
    let handoff::JobApplied {
        applied:
            handoff::Applied {
                worktree,
                held,
                cwd,
            },
        snapshot,
    } = match handoff::apply_job_apart(&bundle, &directory, &worktrees) {
        Ok(j) => j,
        Err(e) => return bad(e),
    };
    let _ = o.trusted.trust(&crate::trust::root(&cwd));
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut fresh = Fresh(Some(worktree), ran.clone());
    // Past when the teammate stopped waiting, nothing starts: they were
    // told it didn't, and may send it again.
    if now_ms() > run.not_after_ms {
        return tell(RunRefusal::BadJob.answer(format!("the task reached {host} after you stopped waiting for it, so it was not run. Send it again")));
    }
    // Where the task may reach, asked of the worktree just made, before
    // anything of the teammate's runs in it; and what it never reaches
    // wherever that is: the clone it came through, and other tasks'
    // worktrees.
    let reach = super::teammates::reach(&cwd);
    let mut from = super::teammates::reach(&directory);
    from.push(
        worktrees
            .canonicalize()
            .unwrap_or_else(|_| worktrees.clone()),
    );
    let session = run.grant.session.to_ascii_lowercase();
    let hosted = super::teammates::Hosted {
        teammate: gruntas_client::e2e::hex(&admitted.root),
        user: user.to_string(),
        name: admitted.name.clone(),
        workspace: run.workspace.clone(),
        instance: admitted.instance.clone(),
        reach,
        from,
    };
    let grant = gruntas_client::teammate::SessionGrant {
        session: session.clone(),
        ..run.grant.clone()
    };
    let begun = super::teammates::keep(&c.sessions, &hosted, &grant, signer).and_then(|()| {
        crate::log::SessionLog::create_as(
            &c.sessions,
            session.clone(),
            &cwd,
            &c.version,
            None,
            None,
            Some(Attendance::Unattended),
            None,
            true,
        )
        .map(|_| ())
        .map_err(|e| match e {
            crate::log::LogError::NotFound(m)
            | crate::log::LogError::Busy(m)
            | crate::log::LogError::Io(m) => m,
        })
    });
    if let Err(e) = begun {
        let _ = std::fs::remove_dir_all(c.sessions.join(&session));
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} could not make the session: {e}"),
        ));
    }
    let model = crate::protocol::ModelRef {
        instance: admitted.instance.clone(),
        model: run.model.clone(),
    };
    let task = RunTask {
        origin: run.origin.clone(),
        model: model.clone(),
        job: run.job.clone(),
        budget: run.budget,
        requested_by: signer.to_string(),
        sending_session: None,
        permission_mode: None,
        not_after_ms: run.not_after_ms,
        clone_url: None,
        history: None,
    };
    let child = Child {
        cwd,
        worktree: fresh
            .0
            .as_ref()
            .map(|w| w.path.display().to_string())
            .unwrap_or_default(),
        snapshot,
        model,
        mode,
        prompt: bundle.prompt,
        session: Some(session),
    };
    let kept = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(follow(c, &a, &task, &child, &ran, None, tell)),
        Err(_) => {
            tell(HostAnswer::refused(
                "host_failed",
                format!("{host} has no async runtime for the task. Try again"),
            ));
            false
        }
    };
    if kept {
        fresh.0.take();
    } else {
        ran.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    drop((fresh, held));
}

/// What this host's daemon, whose socket is `socket`, knows of `session`
/// (D5): its board Task's health and last activity, or `UNKNOWN` when it
/// is not registered here; with the time now, by this machine's clock.
fn ping_session(socket: &Path, session: &str) -> SessionPing {
    let dir = socket.parent().unwrap_or(Path::new("/"));
    let task = crate::daemon::registry::Registry::load(dir)
        .board_tasks()
        .into_iter()
        .find(|t| t.id == session);
    let g = task.as_ref().map(|t| &t.metadata.gruntas);
    SessionPing {
        health: g
            .and_then(|g| g.health.as_ref())
            .map_or(Health::Unknown, |h| h.value),
        last_activity: g
            .and_then(|g| g.last_activity.as_ref())
            .map(|l| l.value.clone()),
        at: jiff::Timestamp::now().to_string(),
    }
}

/// A worker's answer kept, then sealed and sent with keys of its own; one
/// that cannot be is sent from the next refresh.
fn finish(me: &Arc<Commands>, c: &Config, id: &str, from: DeviceId, answer: HostAnswer) {
    match &answer {
        HostAnswer::Started { session_id } => {
            eprintln!("gruntas: device {from} started session {session_id} on this machine")
        }
        HostAnswer::Taken { session_id } => {
            eprintln!("gruntas: device {from} moved session {session_id} to this machine")
        }
        HostAnswer::Refused { code, message } => eprintln!(
            "gruntas: device {from} asked something of this machine, refused: {} ({})",
            message.escape_debug(),
            code.escape_debug()
        ),
        HostAnswer::Delivered { session } => {
            eprintln!("gruntas: device {from} steered session {session} on this machine")
        }
        HostAnswer::Decided(d) => eprintln!(
            "gruntas: device {from} answered decision {} on this machine",
            d.id
        ),
        HostAnswer::Lowered { setting, value } => eprintln!(
            "gruntas: device {from} lowered {} to {} on this machine",
            setting.name(),
            value.escape_debug()
        ),
        HostAnswer::Woke { subnet } => {
            eprintln!("gruntas: device {from} had this machine send a wake packet on {subnet}")
        }
        HostAnswer::Directed(d) => eprintln!(
            "gruntas: device {from} directed work on this machine, {}",
            d.kind()
        ),
        // Named and never shown: the answer is the sealed logins.
        HostAnswer::Logins { .. } => {
            eprintln!("gruntas: device {from} was handed this machine's logins, sealed to it alone")
        }
        HostAnswer::Pong { .. }
        | HostAnswer::AddEnded { .. }
        | HostAnswer::Recorded
        | HostAnswer::Page(_)
        | HostAnswer::Changes(_)
        | HostAnswer::Lists(_)
        | HostAnswer::Repository(_)
        | HostAnswer::Ledger(_)
        | HostAnswer::Reply(_)
        | HostAnswer::Ring(_)
        | HostAnswer::Shown { .. } => {}
    }
    let a = c.announce.as_ref().and_then(|o| (o.keys)(false).ok());
    let sealed = {
        let mut s = me.lock();
        s.keep(id, Kept::Answer { from, answer });
        a.as_ref().and_then(|a| s.sealed(id, a))
    };
    // On a thread of its own already: sent from here, the id still worked on.
    if let (Some(sealed), Some(a)) = (sealed, a) {
        deliver(me, &a.api, id, &sealed);
    }
    me.lock().working.remove(id);
}

/// `sealed`, the answer to `id`, sent from a thread of its own, the id
/// skipped meanwhile. Not landed, it is sent again at the next delivery.
fn send(me: &Arc<Commands>, id: &str, sealed: Sealed, api: Arc<gruntas_api::Client>) {
    me.lock().working.insert(id.to_string());
    let (me2, id2) = (me.clone(), id.to_string());
    let spawned = std::thread::Builder::new()
        .name("gruntas-host-answer".into())
        .spawn(move || {
            deliver(&me2, &api, &id2, &sealed);
            me2.lock().working.remove(&id2);
        });
    if spawned.is_err() {
        me.lock().working.remove(id);
    }
}

/// The answer record first, when there is one, then the answer that points
/// at it: an answer whose record did not land is not sent, so it is sent
/// again, both, at the next delivery. A record already written (by this
/// host before a restart) is landed: the first is kept, bound to the same
/// command and devices. One the registry refuses for good is answered
/// `host_failed` instead.
fn deliver(me: &Commands, api: &gruntas_api::Client, id: &str, (answer, record): &Sealed) {
    let mut answer = answer;
    if let Some(r) = record
        && let Err(e) = api.put_answer_record(id, &r.sealed)
        && e.code() != "answer_record_written"
    {
        let again = e.status == 0 || e.status == 429 || e.status >= 500;
        eprintln!(
            "gruntas: the answer record for command {} did not land: {}; {}",
            id.escape_debug(),
            e.code(),
            if again {
                "it is sent again at the next delivery"
            } else {
                "it is answered host_failed"
            }
        );
        if again {
            return;
        }
        answer = &r.failed;
    }
    if api.answer_host_command(id, answer).is_ok() {
        me.lock().landed(id);
    }
}

/// The directories this host offers now: the trusted repositories, less
/// those the policy opts out.
pub(crate) fn offered(c: &Config, o: &Options, policy: &super::auto::Policy) -> Vec<String> {
    let worktrees = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env);
    o.trusted
        .directories()
        .into_iter()
        .filter(|d| {
            not_gruntas_own(d, worktrees.as_deref())
                && policy.opted_out(d, c.gruntas_home.as_deref()).is_none()
        })
        .map(|d| d.display().to_string())
        .collect()
}

/// The directories as repositories: each one's project's canonical origin,
/// as it is announced (the resolver's, projects D2); one with no project
/// that syncs is left out.
fn repositories(directories: &[String]) -> Vec<AnnouncedRepository> {
    directories
        .iter()
        .filter_map(|d| match gruntas_client::project::cached(Path::new(d)) {
            gruntas_client::project::Resolution::Project(p) => Some(AnnouncedRepository {
                directory: d.clone(),
                origin: p.origin,
            }),
            _ => None,
        })
        .collect()
}

/// Whether `dir` is a repository rather than a worktree gruntas made under
/// `worktrees`, which a handoff or a task trusts for its backend but is
/// no clone to offer.
fn not_gruntas_own(dir: &Path, worktrees: Option<&Path>) -> bool {
    worktrees.is_none_or(|w| !dir.starts_with(w))
}

/// How long the registry holds a command: the most a command is aged by
/// its `createdAt` (`sent_at`).
const HELD: Duration = Duration::from_secs(10 * 60);

/// When a command the registry stamped `created_at` was sent, as an instant
/// on this machine's clock: now, less its age, held to 0 to `HELD`. A clock
/// that runs ahead of the registry's ages it too much, so a request is
/// refused `busy` rather than answered after the registry dropped it. The
/// registry drops a command 10 minutes after it was sent; what answers late
/// (`super::assistant`'s requests) times itself by this.
fn sent_at(created_at: &str) -> Instant {
    let age = created_at.parse::<jiff::Timestamp>().ok().map_or(0, |at| {
        jiff::Timestamp::now()
            .duration_since(at)
            .as_secs()
            .clamp(0, HELD.as_secs() as i64)
    });
    let now = Instant::now();
    now.checked_sub(Duration::from_secs(age as u64))
        .unwrap_or(now)
}

/// A command, run: a start's answer told to `tell` once known, then held
/// for the bridge (`hold`); a take's once it moved or was refused.
/// `from` is the device that sent it, as the command opened: never what
/// the command says; `sent`, when it was sent (`sent_at`).
#[allow(clippy::too_many_arguments)]
fn run(
    me: &Arc<Commands>,
    c: &Config,
    host: &str,
    id: &str,
    from: &DeviceId,
    sent: Instant,
    command: HostCommand,
    tell: &dyn Fn(HostAnswer),
) {
    let Some(o) = c.announce.as_ref() else {
        return tell(HostAnswer::refused(
            "host_failed",
            "this host takes no commands",
        ));
    };
    // Gruntas's acts on the chat's word (the chat-first Telegram spec, D14).
    if super::acts::is_chat_act(&command) {
        return tell(super::acts::answer(c, host, id, from, command));
    }
    let cwd = match command {
        HostCommand::Run(task) => return run_task(c, o, host, task, tell),
        HostCommand::Exec(task) => return exec_task(c, o, host, task, tell),
        HostCommand::Ping { session } => {
            return tell(HostAnswer::Pong {
                session: session.map(|s| ping_session(&c.socket, &s)),
                remote: Some(super::remote::level(&c.sessions).name().into()),
            });
        }
        HostCommand::Read { .. }
        | HostCommand::Changes { .. }
        | HostCommand::Message { .. }
        | HostCommand::Interrupt { .. } => return tell(super::god::answer(c, id, command)),
        HostCommand::Lists(query) => return tell(super::lists::lists(c, &query)),
        HostCommand::Decide(request) => return tell(super::lists::decide(c, host, from, request)),
        // What a ring's nonce names (the Telegram spec, D7): a hint for the
        // Mini App, never authority.
        HostCommand::Ring(q) => {
            return tell(super::rings::resolve(
                c.socket.parent().unwrap_or(Path::new("/")),
                &q.nonce,
                jiff::Timestamp::now(),
                super::remote::level(&c.sessions),
            ));
        }
        HostCommand::ShowDecision { decision } => {
            return tell(super::rings::show_answer(
                c.socket.parent().unwrap_or(Path::new("/")),
                &decision,
                jiff::Timestamp::now(),
            ));
        }
        HostCommand::PlanStep(request) => return plan_step(c, o, host, id, from, request, tell),
        HostCommand::Lower { setting, value } => {
            return tell(super::remote::lower(&c.sessions, host, setting, &value));
        }
        // This machine's logins, for another of the person's machines
        // (the login copy spec, R-LOGIN-6, D7): answered without asking,
        // the device list brought up to date and verified against its pin
        // first.
        HostCommand::Logins { have } => {
            let Some(home) = c.gruntas_home.as_deref() else {
                return tell(HostAnswer::refused(
                    "host_failed",
                    format!("{host} has no gruntas home to read its accounts from"),
                ));
            };
            return tell(match (o.keys)(true) {
                Ok(a) => crate::logins::holder::answer_here(home, &a, id, from, &have),
                Err(super::announce::Refusal { code, message, .. }) => {
                    HostAnswer::refused(&code, message)
                }
            });
        }
        // A magic packet on this machine's own network (FL23).
        HostCommand::Wake { mac, subnet } => {
            return tell(super::wake::answer(&*o.wire(), &mac, &subnet));
        }
        // Direction's one action (D1): dark until U11 installs it.
        HostCommand::Direct(request) => {
            return tell(super::direction::answer_at(
                super::direction::installed(),
                request,
                &from.to_string(),
                jiff::Timestamp::now().as_millisecond(),
            ));
        }
        // Work asked at this machine's terminal, run on another (D14).
        HostCommand::Outcome { text } => {
            let dir = c.socket.parent().unwrap_or(Path::new("/"));
            return tell(match super::outcomes::keep(dir, &text) {
                Ok(()) => HostAnswer::Recorded,
                Err(e) => {
                    HostAnswer::refused("host_failed", format!("{host} could not keep it: {e}"))
                }
            });
        }
        HostCommand::RepoRead(_)
        | HostCommand::Ledger(_)
        | HostCommand::RuleAnswer(_)
        | HostCommand::AssistantRequest(_) => {
            return tell(super::assistant::answer(c, from, sent, command));
        }
        HostCommand::Start { ref cwd, .. }
        | HostCommand::Take {
            ref cwd,
            from_log: None,
            ..
        } => cwd.clone(),
        // A continue names the repository: the host's own clone of it is
        // where the session goes (central state D18).
        HostCommand::Take {
            from_log: Some(ref project),
            ..
        } => {
            let policy = match (c.policy)() {
                Ok(p) if p.on => p,
                _ => {
                    return tell(HostAnswer::refused(
                        "sync_off",
                        format!(
                            "automatic sync is off on {host}. Turn it on there to continue sessions from your other machines"
                        ),
                    ));
                }
            };
            match repositories(&offered(c, o, &policy))
                .into_iter()
                .find(|r| r.origin == *project)
            {
                Some(r) => r.directory,
                None => {
                    return tell(HostAnswer::refused(
                        "no_clone",
                        format!(
                            "{host} offers no clone of {project}: clone it there and run gruntas trust in it, or pick another machine"
                        ),
                    ));
                }
            }
        }
    };
    let policy = match (c.policy)() {
        Ok(p) if p.on => p,
        Ok(_) => {
            return tell(HostAnswer::refused(
                "sync_off",
                format!(
                    "automatic sync is off on {host}. Turn it on there to start or move sessions from your other machines"
                ),
            ));
        }
        Err(e) => {
            return tell(HostAnswer::refused(
                "sync_off",
                format!("{host} cannot read its sync settings: {e}"),
            ));
        }
    };
    let offered = offered(c, o, &policy);
    if !offered.contains(&cwd) {
        let pick = if offered.is_empty() {
            "it offers none yet".to_string()
        } else {
            format!("pick one of: {}", offered.join(", "))
        };
        return tell(HostAnswer::refused(
            "directory_not_offered",
            format!(
                "{host} does not offer {cwd}: run gruntas trust {} on {host}, or {pick}",
                crate::worktree::manage::quote(Path::new(&cwd))
            ),
        ));
    }
    let (model, prompt, sending_session) = match command {
        HostCommand::Start {
            model,
            prompt,
            sending_session,
            ..
        } => (model, prompt, sending_session),
        HostCommand::Take { session_id, .. }
            if let Some(h) = super::teammates::hosted(&c.sessions, &session_id) =>
        {
            return tell(super::teammates::not_the_owners(&session_id, &h));
        }
        HostCommand::Take {
            session_id,
            origin,
            from_log,
            ..
        } if crate::log::valid_id(&session_id) => {
            // The signature said whose command it is; the `steer` setting
            // says whether its origin may move this session (D4, R-SEC-4).
            if let Err(why) = crate::steer::allow(
                crate::steer::read(&c.sessions),
                origin.as_ref(),
                &session_id,
                &c.sessions,
            ) {
                return tell(HostAnswer::refused("steer_refused", why));
            }
            return take(me, c, o, host, &session_id, &cwd, from_log.is_some(), tell);
        }
        HostCommand::Take { session_id, .. } => {
            return tell(HostAnswer::refused(
                "bad_command",
                format!(
                    "{:?} is not a session id",
                    session_id.escape_debug().to_string()
                ),
            ));
        }
        _ => unreachable!("only a start or a take gets here"),
    };
    // The host's own default for the directory, never what the command
    // carried, and never a mode that asks nobody.
    let mode = match (o.mode_for)(Path::new(&cwd)) {
        Ok(m) if m.asks_nothing() => PermissionMode::Default,
        Ok(m) => m,
        Err((code, message)) => return tell(HostAnswer::refused(&code, message)),
    };
    // This machine's own account when the one sent is not ready here or
    // is at its limit (the Direction spec, D8): never refused for want of
    // the sender's.
    let model = match super::start_engine::account_for(
        &super::start_engine::instances_now(o, c.gruntas_home.as_deref()),
        &model,
        now_ms(),
    ) {
        Ok(m) => m,
        Err(r) => return tell(HostAnswer::refused(&r.code, r.line)),
    };
    // A fresh worktree on its own branch from the project's default
    // branch, never the clone itself (D2).
    let Some(worktrees) = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env) else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} found no home directory to make worktrees under"),
        ));
    };
    let (wt, live) = match crate::worktree::create_from_default(
        Path::new(&cwd),
        &worktrees,
        &gruntas_store::new_id(),
    ) {
        Ok(w) => w,
        Err(e) => {
            return tell(HostAnswer::refused(
                "worktree_failed",
                format!("{host} could not make a worktree of {cwd}: {e}"),
            ));
        }
    };
    // The worktree is the trusted repository's, which a backend may run in.
    let root = crate::trust::root(&wt.path);
    let discard = |live: crate::worktree::manage::Held, trusted: bool| {
        drop(live);
        if trusted {
            let _ = o.trusted.revoke(&root);
        }
        let _ = crate::worktree::discard(&wt);
    };
    if let Err(e) = o.trusted.trust(&root) {
        discard(live, false);
        return tell(HostAnswer::refused(
            "trust_failed",
            format!("{host} could not trust the worktree it made of {cwd}: {e}"),
        ));
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        discard(live, true);
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} has no async runtime for the start. Try again"),
        ));
    };
    let dir = wt.path.display().to_string();
    let started = std::cell::Cell::new(false);
    // Held live — `gruntas worktrees remove` leaves it be — while the first
    // turn runs: `start` follows it to its end.
    rt.block_on(start(
        c,
        &dir,
        model,
        prompt,
        sending_session,
        mode,
        &|answer: HostAnswer| {
            started.set(started.get() || matches!(answer, HostAnswer::Started { .. }));
            tell(answer)
        },
    ));
    if started.get() {
        drop(live);
    } else {
        discard(live, true);
    }
}

/// A step of a plan the person approved (the assistant's D11, D12), from
/// the device `from`: judged on its basis against the assistant record
/// re-read now (`super::plans::judge`), in place of the `steer` setting,
/// then run. A message or an interrupt takes the path a steer of its
/// session takes; a delegation starts as a `start` does, held to the same
/// conditions: sync on, the directory offered here and a clone of the
/// step's repository, the account here, ready, of the step's harness.
fn plan_step(
    c: &Config,
    o: &Options,
    host: &str,
    id: &str,
    from: &DeviceId,
    request: gruntas_client::host_command::PlanStepRequest,
    tell: &dyn Fn(HostAnswer),
) {
    use gruntas_client::assistant::Step;
    let (record, me, _) = match super::assistant::followed(c) {
        Ok(held) => held,
        Err(refused) => return tell(refused),
    };
    let target = super::assistant::target(
        Some(&record),
        me,
        super::assistant::setting(&c.sessions),
        jiff::Timestamp::now(),
    );
    let mut ready = None;
    // Each step's own conditions here, before it is used up: a session
    // this machine holds and can steer, or what a start needs.
    let mut fit = |s: &Step| -> Result<(), HostAnswer> {
        match s {
            Step::Message { session, .. } | Step::Interrupt { session, .. } => {
                super::god::run::target(c, session).map(|_| ())
            }
            Step::Delegate { .. } => delegation(c, o, host, s).map(|d| ready = Some(d)),
        }
    };
    if let Err(refused) = super::plans::judge(
        &target,
        from,
        &request,
        &super::plans::dir(&c.sessions),
        &mut fit,
    ) {
        return tell(refused);
    }
    let at = jiff::Timestamp::now().to_string();
    let origin = request.origin;
    match (request.step, ready) {
        (Step::Message { session, text, .. }, _) => tell(super::god::deliver(
            c,
            &session,
            &super::god::inbox::Steer::Message {
                id: id.to_string(),
                text,
                origin,
                at,
            },
        )),
        (Step::Interrupt { session, .. }, _) => tell(super::god::deliver(
            c,
            &session,
            &super::god::inbox::Steer::Interrupt {
                id: id.to_string(),
                origin,
                at,
            },
        )),
        (Step::Delegate { text, .. }, Some((cwd, model, mode))) => {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return tell(HostAnswer::refused(
                    "host_failed",
                    format!("{host} has no async runtime for the start. Try again"),
                ));
            };
            rt.block_on(start(c, &cwd, model, text, None, mode, tell));
        }
        (Step::Delegate { .. }, None) => tell(HostAnswer::refused(
            "host_failed",
            "the delegation was judged without its conditions",
        )),
    }
}

/// A delegation's conditions on this machine, as a `start`'s: what it
/// starts in, on and how.
fn delegation(
    c: &Config,
    o: &Options,
    host: &str,
    s: &gruntas_client::assistant::Step,
) -> Result<(String, crate::protocol::ModelRef, PermissionMode), HostAnswer> {
    let gruntas_client::assistant::Step::Delegate {
        repository,
        directory,
        harness,
        account,
        model,
        ..
    } = s
    else {
        return Err(HostAnswer::refused("bad_command", "not a delegation"));
    };
    let policy = match (c.policy)() {
        Ok(p) if p.on => p,
        Ok(_) => {
            return Err(HostAnswer::refused(
                "sync_off",
                format!(
                    "automatic sync is off on {host}. Turn it on there to start sessions from your other machines"
                ),
            ));
        }
        Err(e) => {
            return Err(HostAnswer::refused(
                "sync_off",
                format!("{host} cannot read its sync settings: {e}"),
            ));
        }
    };
    let offered = offered(c, o, &policy);
    if !offered.contains(directory) {
        return Err(HostAnswer::refused(
            "directory_not_offered",
            format!(
                "{host} does not offer {directory}: run gruntas trust {} on {host}",
                crate::worktree::manage::quote(Path::new(directory))
            ),
        ));
    }
    if !repositories(std::slice::from_ref(directory))
        .iter()
        .any(|r| r.origin == *repository)
    {
        return Err(HostAnswer::refused(
            "no_clone",
            format!("{directory} on {host} is not a clone of {repository}"),
        ));
    }
    let (registry, reports) = (o.instances)();
    match super::announce::instances(&registry, &reports, None)
        .iter()
        .find(|i| i.name == *account)
    {
        Some(i) if i.kind != *harness => {
            return Err(HostAnswer::refused(
                "no_model",
                format!(
                    "the {account} account on {host} is a {} account, not {harness}",
                    i.kind
                ),
            ));
        }
        Some(i) if !i.ready => {
            return Err(HostAnswer::refused(
                "no_model",
                i.fix.clone().unwrap_or_else(|| {
                    format!("the {account} account is not ready on {host} ({})", i.state)
                }),
            ));
        }
        Some(_) => {}
        None => {
            return Err(HostAnswer::refused(
                "no_model",
                format!("{host} has no {account} account"),
            ));
        }
    }
    let mode = match (o.mode_for)(Path::new(directory)) {
        Ok(m) if m.asks_nothing() => PermissionMode::Default,
        Ok(m) => m,
        Err((code, message)) => return Err(HostAnswer::refused(&code, message)),
    };
    Ok((
        directory.clone(),
        crate::protocol::ModelRef {
            instance: account.clone(),
            model: model.clone(),
        },
        mode,
    ))
}

/// What a host holds a `run` to before it answers (R-ALLOC-5): what it
/// would announce of itself, read now, and its agent slots. Its
/// repositories and instances are read directly (as `announce::fill`
/// builds them), never from the published record, which `announce::fit`
/// may have trimmed: a repository left out of the record is still here.
pub struct Admission<'a> {
    /// This machine's clock, in milliseconds since the Unix epoch.
    pub now_ms: i64,
    pub accepting: bool,
    /// Drawing from its battery now (R-SRV-8).
    pub on_battery: bool,
    pub repositories: &'a [AnnouncedRepository],
    pub instances: &'a [AnnouncedInstance],
    pub agents: &'a crate::slots::Pool,
    /// It clones a repository it has no trusted clone of (FL21).
    pub clones: bool,
}

/// A `run` admitted: the trusted directory it runs in (none: a clone
/// gruntas makes for it, FL21), the model it runs on, and the agent slot it
/// holds until its turn completes.
#[derive(Debug)]
pub struct Admitted {
    pub directory: Option<std::path::PathBuf>,
    pub model: crate::protocol::ModelRef,
    pub slot: crate::slots::Slot,
}

/// `task` checked against `here` in the module's order: the first check it
/// fails is the refusal, with its fix line; passing them all, the agent
/// slot is held in the `Admitted` (D9).
pub fn admit(task: &RunTask, here: &Admission<'_>) -> Result<Admitted, (RunRefusal, String)> {
    if here.now_ms > task.not_after_ms {
        return Err((RunRefusal::BadJob, "the task came after the time its sender gave up waiting for an answer, so it was not run. Send it again".into()));
    }
    if !here.accepting {
        return Err((RunRefusal::NotAccepting, "this machine does not take tasks from your other machines. Turn that on there with gruntas server accept on".into()));
    }
    if here.on_battery {
        return Err((
            RunRefusal::OnBattery,
            "this machine is on battery. It takes work again on mains power".into(),
        ));
    }
    let repository = here.repositories.iter().find(|r| r.origin == task.origin);
    if repository.is_none() && !here.clones {
        return Err((
            RunRefusal::NoClone,
            format!("this machine has no trusted clone of {}", task.origin),
        ));
    }
    match here
        .instances
        .iter()
        .find(|i| i.name == task.model.instance)
    {
        Some(i) if i.ready => {}
        Some(i) => {
            return Err((
                RunRefusal::NoModel,
                i.fix.clone().unwrap_or_else(|| {
                    format!(
                        "the {} account is not ready on this machine ({})",
                        i.name, i.state
                    )
                }),
            ));
        }
        None => {
            return Err((
                RunRefusal::NoModel,
                format!("this machine has no {} account", task.model.instance),
            ));
        }
    }
    match here.agents.try_take_for_session() {
        Ok(Some(slot)) => Ok(Admitted {
            directory: repository.map(|r| std::path::PathBuf::from(&r.directory)),
            model: task.model.clone(),
            slot,
        }),
        Ok(None) => Err((
            RunRefusal::NoSlot,
            format!(
                "all {} of this machine's agent slots are in use",
                here.agents.size()
            ),
        )),
        Err(e) => Err((
            RunRefusal::NoSlot,
            format!("this machine's agent slots could not be read: {e}"),
        )),
    }
}

/// The file a task's child leaves in its session's directory for its bridge
/// (slice 06): where the job's state was recorded and the worktree the child
/// works in, so the bridge packs the result against it when the turn ends,
/// and the approvals denied so far, which it logs with the result (R-ALLOC-14).
pub const TASK_FILE: &str = "task.json";

/// The contents of `TASK_FILE`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    /// The snapshot commit of the job's state in the worktree
    /// (`handoff::JobApplied::snapshot`): what the result is packed against.
    pub snapshot: String,
    /// The worktree the child works in.
    pub worktree: String,
    /// What the child asked and was refused, one line each, in order.
    #[serde(default)]
    pub denied: Vec<String>,
}

/// The task record in `sessions/<session>`, if the session is a task's child.
pub fn read_task(sessions: &Path, session: &str) -> Option<TaskRun> {
    serde_json::from_slice(&std::fs::read(sessions.join(session).join(TASK_FILE)).ok()?).ok()
}

/// `t` written in `sessions/<session>`, all at once.
fn write_task(sessions: &Path, session: &str, t: &TaskRun) -> Result<(), String> {
    let dir = sessions.join(session);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
    let (tmp, to) = (dir.join(format!("{TASK_FILE}.tmp")), dir.join(TASK_FILE));
    let bytes = serde_json::to_vec(t).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, &to))
        .map_err(|e| format!("{} could not be written: {e}", to.display()))
}

/// How long a child waits to learn its lease: its bridge takes it up at the
/// child's first turn, and a supervisor gives up on the answer in 30 seconds.
const LEASE_WAIT: Duration = Duration::from_secs(20);

/// How many denied approvals a task's record keeps, and how long each line is.
const MAX_DENIED: usize = 100;
const DENIED_CHARS: usize = 200;

/// How often the registry is asked whether the child's lease is this
/// machine's.
const LEASE_EVERY: Duration = Duration::from_millis(200);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The job read from the registry and opened (never spent: a fallback
/// machine may read it too).
fn read_job(
    api: &gruntas_api::Client,
    job: &host_command::JobRef,
) -> Result<handoff::Bundle, String> {
    let key = handoff::key_from_hex(&job.key).ok_or("the job's key is not 64 hex digits")?;
    let sealed = api
        .read_transport(&job.transport)
        .map_err(|e| format!("the job could not be read from the registry: {}", e.fix()))?;
    let plain =
        gruntas_client::e2e::open_transport(&sealed, &crate::daemon::ws::uuid(&job.session), &key)
            .map_err(|e| e.to_string())?;
    handoff::Bundle::decode(&plain, &job.session)
}

/// A `run`, answered (R-ALLOC-3, R-ALLOC-5): admitted, the job read and
/// applied in a fresh worktree of the trusted clone, then the child — a
/// full session in that worktree, the one turn the job's prompt — started
/// and followed until the turn is over, holding the agent slot throughout.
/// The session a delegated child's agent slot is named for (W1 D8): its
/// harness's own id, which the harness's hooks register under, once the
/// log says it; never gruntas's own session id.
fn slot_session(body: &LogBody) -> Option<&str> {
    match body {
        LogBody::BackendSession {
            vendor_session_id, ..
        } => Some(vendor_session_id),
        _ => None,
    }
}

/// `started` is told once the child's bridge holds its lease, so one
/// refused over the machine limit is `machine_limit` instead, and never
/// past `notAfterMs`: the child is then stopped and its worktree removed.
fn run_task(c: &Config, o: &Options, host: &str, task: RunTask, tell: &dyn Fn(HostAnswer)) {
    // Read now, never from the announcement, which is trimmed to fit.
    let (accepting, repositories) = match (c.policy)() {
        Ok(p) => (p.on && p.accepting, repositories(&offered(c, o, &p))),
        Err(e) => {
            return tell(
                RunRefusal::NotAccepting
                    .answer(format!("{host} cannot read its sync settings: {e}")),
            );
        }
    };
    let (registry, reports) = (o.instances)();
    let Some(agents) = registry.agents.as_ref() else {
        return tell(
            RunRefusal::NoSlot.answer(format!("{host} has no agent slots to run a task in")),
        );
    };
    let instances = super::announce::instances(&registry, &reports, None);
    let here = Admission {
        now_ms: now_ms(),
        accepting,
        on_battery: (o.on_battery)(),
        repositories: &repositories,
        instances: &instances,
        agents,
        clones: accepting,
    };
    let Admitted {
        directory,
        model,
        slot,
    } = match admit(&task, &here) {
        Ok(a) => a,
        Err((refusal, message)) => return tell(refusal.answer(message)),
    };
    // The slot is the child session's (W1 D8), as its harness names it once
    // it starts (`Following::line`).
    // Kept awake while the child runs (FL10): let go with the slot.
    let awake = o.awake.then(|| crate::awake::Awake::system().hold());
    // What a task of this repository needs here, learned (FL16), booked
    // against the machine's memory while it runs (FL17).
    let booked = c.gruntas_home.as_deref().map(|h| {
        crate::sizes::Running::book(
            h,
            crate::sizes::size(h, &crate::sizes::task_kind(&task.origin))
                .unwrap_or(crate::sizes::UNKNOWN),
        )
    });
    let bad = |message: String| tell(RunRefusal::BadJob.answer(message));
    let a = match (o.keys)(false) {
        Ok(a) => a,
        Err(super::announce::Refusal { code, message, .. }) => {
            return tell(HostAnswer::refused(&code, message));
        }
    };
    let bundle = match read_job(&a.api, &task.job) {
        Ok(b) if b.prompt.trim().is_empty() => return bad("the job carries no prompt".into()),
        Ok(b) => b,
        Err(e) => return bad(e),
    };
    let Some(worktrees) = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env) else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} found no home directory to make worktrees under"),
        ));
    };
    let dir = c.socket.parent().unwrap_or(Path::new("/"));
    let (directory, applied) = match directory {
        Some(d) => (d, None),
        // No trusted clone here: one of gruntas's own, the supervisor's
        // trust pinned to it (FL21).
        None => match take_cloned(&o.trusted, dir, host, &task, &bundle, &worktrees) {
            // A clone that took past the supervisor's wait: it has moved on,
            // and the clone stays warm for the next task.
            Ok((_, j)) if now_ms() > task.not_after_ms => {
                let _ = crate::worktree::discard(&j.applied.worktree);
                return tell(RunRefusal::BadJob.answer(format!("{host} cloned {} after the time the machine that sent the task gave up waiting, so it was not run", task.origin)));
            }
            Ok((d, j)) => (d, Some(j)),
            Err(refused) => return tell(refused),
        },
    };
    let host_mode = match (o.mode_for)(&directory) {
        Ok(m) => m,
        Err((code, message)) => {
            if let Some(j) = &applied {
                let _ = crate::worktree::discard(&j.applied.worktree);
            }
            return tell(HostAnswer::refused(&code, message));
        }
    };
    let mode = host_command::child_mode(host_mode, task.permission_mode);
    let applied = match applied {
        Some(j) => j,
        None => match handoff::apply_job_with(
            &bundle,
            &directory,
            &worktrees,
            task.history.as_ref(),
            false,
        ) {
            Ok(j) => {
                // The worktree is the trusted repository's, which a backend
                // may run in.
                let _ = o.trusted.trust(&crate::trust::root(&j.applied.cwd));
                j
            }
            Err(e) => return bad(e),
        },
    };
    let handoff::JobApplied {
        applied:
            handoff::Applied {
                worktree,
                held,
                cwd,
            },
        snapshot,
    } = applied;
    let child = Child {
        cwd,
        worktree: worktree.path.display().to_string(),
        snapshot,
        model,
        mode,
        prompt: bundle.prompt,
        session: None,
    };
    // Removed however this ends, a panic included, unless the child ran.
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut fresh = Fresh(Some(worktree), ran.clone());
    let kept = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(follow(c, &a, &task, &child, &ran, Some(slot.path()), tell)),
        Err(_) => {
            tell(HostAnswer::refused(
                "host_failed",
                format!("{host} has no async runtime for the task. Try again"),
            ));
            false
        }
    };
    if kept {
        // The turn is over: the worktree stays for the bridge to pack, as a
        // finished child's does, and the slot is let go.
        fresh.0.take();
    } else {
        // Over, stopped or never started: nothing runs in it.
        ran.store(false, std::sync::atomic::Ordering::SeqCst);
    }
    drop((fresh, held, slot, awake, booked));
}

/// An `exec` (FL25, `super::exec`): admitted as a `run` is, but holding no
/// agent slot and needing no account; the job applied in a fresh worktree
/// of the trusted clone, the session its result is logged in registered,
/// `started` told with it, then the command run to its end and its answer
/// and artifacts logged. The worktree is removed however it ends: nothing
/// of it but the artifacts goes back.
fn exec_task(
    c: &Config,
    o: &Options,
    host: &str,
    task: gruntas_client::host_command::ExecTask,
    tell: &dyn Fn(HostAnswer),
) {
    let (accepting, repositories) = match (c.policy)() {
        Ok(p) => (p.on && p.accepting, repositories(&offered(c, o, &p))),
        Err(e) => {
            return tell(
                RunRefusal::NotAccepting
                    .answer(format!("{host} cannot read its sync settings: {e}")),
            );
        }
    };
    if now_ms() > task.not_after_ms {
        return tell(RunRefusal::BadJob.answer("the command came after the time its sender gave up waiting for an answer, so it was not run. Send it again"));
    }
    if !accepting {
        return tell(RunRefusal::NotAccepting.answer("this machine does not take work from your other machines. Turn that on there with gruntas server accept on"));
    }
    if (o.on_battery)() {
        return tell(
            RunRefusal::OnBattery
                .answer("this machine is on battery. It takes work again on mains power"),
        );
    }
    let Some(repository) = repositories.iter().find(|r| r.origin == task.origin) else {
        return tell(RunRefusal::NoClone.answer(format!(
            "this machine has no trusted clone of {}",
            task.origin
        )));
    };
    let bad = |message: String| tell(RunRefusal::BadJob.answer(message));
    if let Err(why) = super::exec::check_artifacts(&task.artifacts) {
        return bad(why);
    }
    let a = match (o.keys)(false) {
        Ok(a) => a,
        Err(super::announce::Refusal { code, message, .. }) => {
            return tell(HostAnswer::refused(&code, message));
        }
    };
    let Some(home) = c.gruntas_home.clone() else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} has no gruntas home to keep the command's result under"),
        ));
    };
    let signing = match gruntas_client::keystore::Keystore::new(&home).signing_key() {
        Ok(s) => s,
        Err(e) => {
            return tell(HostAnswer::refused(
                "host_failed",
                format!("{host} could not read its signing key: {e}"),
            ));
        }
    };
    let bundle = match read_job(&a.api, &task.job) {
        Ok(b) if b.prompt.trim().is_empty() => return bad("the job carries no command".into()),
        Ok(b) => b,
        Err(e) => return bad(e),
    };
    let Some(worktrees) = gruntas_api::home::worktrees_root(&gruntas_api::home::process_env) else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} found no home directory to make worktrees under"),
        ));
    };
    let directory = std::path::PathBuf::from(&repository.directory);
    let handoff::JobApplied {
        applied:
            handoff::Applied {
                worktree,
                held,
                cwd,
            },
        ..
    } = match handoff::apply_job(&bundle, &directory, &worktrees) {
        Ok(j) => j,
        Err(e) => return bad(e),
    };
    // Removed however this ends, a panic included.
    let fresh = Fresh(
        Some(worktree),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    // Kept awake while it runs (FL10).
    let _awake = o.awake.then(|| crate::awake::Awake::system().hold());
    let log = match super::exec::Log::open(&a, &signing, &bundle.prompt, &cwd) {
        Ok(l) => l,
        Err(e) => {
            return tell(HostAnswer::refused(
                "host_failed",
                format!("{host} could not register the command's session: {e}"),
            ));
        }
    };
    // Past it, by this clock, the supervisor has moved on: nothing runs.
    if now_ms() > task.not_after_ms {
        return;
    }
    tell(HostAnswer::Started {
        session_id: log.id.clone(),
    });
    let (registry, _) = (o.instances)();
    let origin = task.origin.clone();
    let ran = super::exec::run(
        &bundle.prompt,
        &cwd,
        Some(&registry.builds),
        Some(&home),
        &origin,
    );
    let top = fresh.0.as_ref().map(|w| w.path.clone()).unwrap_or_default();
    let artifacts = super::exec::artifacts(&top, &cwd, &task.artifacts);
    if let Err(e) = log.finish(&ran, artifacts) {
        eprintln!("gruntas: a command's result could not be logged: {e}");
    }
    drop((fresh, held));
}

/// A task for a repository this machine has no trusted clone of (FL21):
/// its job applied in a worktree of the clone gruntas keeps of it
/// (`super::clones`), made or fetched now, the history read from the
/// supervisor when it offers it and origin does not have it (FL22). The
/// worktree is trusted for this task alone (`trust::Store::grant`) when its
/// code-running files are those the supervisor trusted, or those the person
/// said yes to (`super::task_trust`); else it is removed, the person asked
/// once, from `dir` (the daemon's), naming the files, and the task refused
/// `untrusted` for the supervisor to place it elsewhere. Refused `no_clone`
/// as it always was when the supervisor sent no print (it does not trust
/// the repository either), and with git's own reason when no clone can be
/// made and the supervisor offers no history to make it from.
pub fn take_cloned(
    trusted: &crate::trust::Store,
    dir: &Path,
    host: &str,
    task: &RunTask,
    bundle: &handoff::Bundle,
    worktrees: &Path,
) -> Result<(std::path::PathBuf, handoff::JobApplied), HostAnswer> {
    let Some(print) = bundle.trust.as_ref() else {
        return Err(RunRefusal::NoClone.answer(format!("{host} has no trusted clone of {}, and the machine that sent the task does not trust it either. Run gruntas trust in it there", task.origin)));
    };
    let made = match task.clone_url.as_deref() {
        Some(url) => super::clones::ensure(worktrees, &task.origin, Some(url)).or_else(|e| {
            if task.history.is_some() {
                super::clones::ensure(worktrees, &task.origin, None)
            } else {
                Err(e)
            }
        }),
        None => super::clones::ensure(worktrees, &task.origin, None),
    };
    let repo = made.map_err(|e| {
        RunRefusal::NoClone.answer(format!(
            "{host} has no clone of {} and could not make one: {e}",
            task.origin
        ))
    })?;
    let job = handoff::apply_job_with(bundle, &repo, worktrees, task.history.as_ref(), true)
        .map_err(|e| RunRefusal::BadJob.answer(e))?;
    let root = crate::trust::root(&job.applied.cwd);
    let now = crate::trust::print(&root);
    let differs = print.differs(&now);
    if !differs.is_empty() && !super::task_trust::approved(dir, &task.origin, &now) {
        let _ = crate::worktree::discard(&job.applied.worktree);
        let asked = match super::task_trust::ask(
            dir,
            host,
            &task.origin,
            &differs,
            &now,
            jiff::Timestamp::now(),
        ) {
            Ok((id, true)) => format!("decision {id} asks you whether to run it with them here"),
            Ok((id, false)) => format!("you said no to running it with them here in decision {id}"),
            Err(e) => format!("the question to you could not be asked: {e}"),
        };
        return Err(RunRefusal::Untrusted.answer(format!("{host} cloned {} for the task, but {} differ from what the machine that sent it trusted, so it was not run; {asked}", task.origin, differs.join(", "))));
    }
    if let Err(e) = trusted.grant(&root) {
        let _ = crate::worktree::discard(&job.applied.worktree);
        return Err(HostAnswer::refused(
            "host_failed",
            format!("{host} could not trust the task's worktree: {e}"),
        ));
    }
    Ok((repo, job))
}

/// A worktree made for a task, removed when dropped, unless its child's
/// turn was started (the flag): one that may still be running keeps it.
struct Fresh(
    Option<crate::worktree::Worktree>,
    Arc<std::sync::atomic::AtomicBool>,
);

impl Drop for Fresh {
    fn drop(&mut self) {
        if let Some(w) = self
            .0
            .take()
            .filter(|_| !self.1.load(std::sync::atomic::Ordering::SeqCst))
        {
            let _ = crate::worktree::discard(&w);
        }
    }
}

/// What a child runs with.
struct Child {
    cwd: std::path::PathBuf,
    worktree: String,
    snapshot: String,
    model: crate::protocol::ModelRef,
    mode: PermissionMode,
    prompt: String,
    /// The session it runs in, made before it (a teammate's, at their
    /// grant's id); a new one when none.
    session: Option<String>,
}

/// Where a started child stands on its way to `started`.
struct Following<'a> {
    c: &'a Config,
    a: &'a Announcer,
    task: &'a RunTask,
    child: &'a Child,
    /// The agent slot it holds, named for its session once it starts.
    slot: Option<&'a Path>,
    session: Option<String>,
    denied: Vec<String>,
    /// Told when the turn started: the lease asked for, at the registry.
    lease: Option<std::sync::mpsc::Receiver<Result<(), HostAnswer>>>,
    told: bool,
    /// The child must not go on: the answer owed, none for one past its deadline.
    stopping: Option<Option<HostAnswer>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Following<'_> {
    fn record(&self) -> Result<(), String> {
        let Some(s) = &self.session else {
            return Ok(());
        };
        write_task(
            &self.c.sessions,
            s,
            &TaskRun {
                snapshot: self.child.snapshot.clone(),
                worktree: self.child.worktree.clone(),
                denied: self.denied.clone(),
            },
        )
    }

    async fn stop_child(&mut self, d: &Daemon, answer: Option<HostAnswer>) {
        if self.stopping.is_some() {
            return;
        }
        self.stopping = Some(answer);
        if let Some(s) = &self.session {
            let (tx, _rx) = tokio::sync::mpsc::channel(1);
            let _ = d
                .execute(
                    Command::Interrupt {
                        session_id: s.clone(),
                        origin: None,
                    },
                    tx,
                )
                .await;
        }
    }

    /// One line of the child's stream: its first turn starting is where
    /// its record is written and its lease watched for; an approval it asks
    /// is denied, and kept (D13, R-ALLOC-14).
    async fn line(&mut self, d: &Daemon, l: StreamLine) {
        match l {
            StreamLine::Log(ev)
                if self.session.is_none() && matches!(ev.body, LogBody::TurnStarted { .. }) =>
            {
                self.session = Some(ev.session_id.clone());
                if let Err(e) = self.record() {
                    return self
                        .stop_child(d, Some(HostAnswer::refused("host_failed", e)))
                        .await;
                }
                let (tx, rx) = std::sync::mpsc::channel();
                self.lease = Some(rx);
                watch_lease(
                    self.a.api.clone(),
                    ev.session_id,
                    self.a.device.to_string(),
                    self.stop.clone(),
                    tx,
                );
            }
            // Its turn over: what it took is kept for tasks of its
            // repository (FL16).
            StreamLine::Log(ev) if self.session.as_deref() == Some(ev.session_id.as_str()) => {
                // The harness's own session id, which its hooks register
                // under: the agent slot is that session's (W1 D8).
                if let (Some(vendor), Some(slot)) = (slot_session(&ev.body), self.slot) {
                    crate::slots::name_at(slot, Some(vendor));
                }
                if let (
                    LogBody::TurnCompleted {
                        status,
                        duration_ms,
                        peak_memory_bytes: Some(peak),
                        ..
                    },
                    Some(home),
                ) = (&ev.body, self.c.gruntas_home.as_deref())
                {
                    let at_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis() as i64);
                    let run = crate::sizes::Run {
                        peak: *peak,
                        cores: 0.0,
                        duration_ms: *duration_ms,
                        status: if *status == crate::protocol::TurnStatus::Completed {
                            0
                        } else {
                            1
                        },
                        capped: false,
                        at_ms,
                    };
                    let _ = crate::sizes::record(
                        home,
                        &crate::sizes::task_kind(&self.task.origin),
                        run,
                    );
                }
            }
            StreamLine::Live(LiveEvent::ApprovalRequested(r)) => {
                deny(&mut self.denied, &r.summary);
                // Kept before it is answered, so the result never misses it.
                let _ = self.record();
                let (tx, _rx) = tokio::sync::mpsc::channel(1);
                let _ = d
                    .execute(
                        Command::Approve {
                            session_id: r.session_id,
                            request_id: r.request_id,
                            decision: ApprovalDecision::Deny,
                            answers: Vec::new(),
                            origin: None,
                        },
                        tx,
                    )
                    .await;
            }
            _ => {}
        }
    }

    /// The lease's outcome, once it is known: `started` told, or the child
    /// stopped.
    async fn lease_known(&mut self, d: &Daemon, tell: &dyn Fn(HostAnswer)) {
        if self.told || self.stopping.is_some() {
            return;
        }
        let Some(rx) = &self.lease else { return };
        let known = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(HostAnswer::refused(
                "host_failed",
                "the child's lease could not be watched",
            )),
        };
        match known {
            // Past it, by this clock: the supervisor has moved on.
            Ok(()) if now_ms() > self.task.not_after_ms => self.stop_child(d, None).await,
            Ok(()) => {
                if let Some(session_id) = self.session.clone() {
                    // Told, and so sent, while this client still answers
                    // the turn's approvals.
                    tell(HostAnswer::Started { session_id });
                    self.told = true;
                }
            }
            Err(answer) => self.stop_child(d, Some(answer)).await,
        }
    }
}

/// `summary` of a refused approval added to `denied`: one short line, and
/// at most `MAX_DENIED` of them.
fn deny(denied: &mut Vec<String>, summary: &str) {
    match denied.len().cmp(&MAX_DENIED) {
        std::cmp::Ordering::Less => {
            let line = summary.lines().next().unwrap_or_default();
            let cut = line
                .char_indices()
                .nth(DENIED_CHARS)
                .map_or(line.len(), |(i, _)| i);
            denied.push(if cut < line.len() {
                format!("{}…", &line[..cut])
            } else {
                line.to_string()
            });
        }
        std::cmp::Ordering::Equal => denied.push("and more it asked after these".into()),
        std::cmp::Ordering::Greater => {}
    }
}

/// Stops a child's watch on its lease once dropped.
struct Watch(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Asks the registry until `session`'s lease is `me`'s, or the bridge was
/// refused over the machine limit, or `LEASE_WAIT` has passed, and says
/// which.
fn watch_lease(
    api: Arc<gruntas_api::Client>,
    session: String,
    me: String,
    stop: Arc<std::sync::atomic::AtomicBool>,
    tx: std::sync::mpsc::Sender<Result<(), HostAnswer>>,
) {
    let _ = std::thread::Builder::new().name("gruntas-task-lease".into()).spawn(move || {
        let until = Instant::now() + LEASE_WAIT;
        let said = loop {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            if let Some(said) = super::auto::limited(&session) {
                break Err(RunRefusal::MachineLimit.answer(said));
            }
            if api.show_sync_session(&session).ok().and_then(|s| s.lease).is_some_and(|l| l.device.eq_ignore_ascii_case(&me)) {
                break Ok(());
            }
            if Instant::now() >= until {
                break Err(HostAnswer::refused("not_synced", "the child's session did not sync here in time, so it could not be followed. Is automatic sync on?"));
            }
            std::thread::sleep(LEASE_EVERY);
        };
        let _ = tx.send(said);
    });
}

/// The child run and followed to the end of its turn (R-ALLOC-5): its
/// answer told as `lease_known` says, its approvals denied. Answers whether
/// its worktree is kept: a child stopped before it was told started, or
/// that never started, leaves nothing.
async fn follow(
    c: &Config,
    a: &Announcer,
    task: &RunTask,
    child: &Child,
    ran: &std::sync::atomic::AtomicBool,
    slot: Option<&Path>,
    tell: &dyn Fn(HostAnswer),
) -> bool {
    let refused = |e: crate::engine::EngineError| HostAnswer::refused(&e.code, e.message);
    // Background, answering approvals as a bridge's client does, so none
    // the turn asks waits for a person: it is denied here.
    let d = match Daemon::connect_as(&c.socket, &child.cwd, &c.version, true, true).await {
        Ok(d) => d,
        Err(e) => {
            tell(match e {
                crate::daemon::client::ConnectError::Failed(e) => refused(e),
                crate::daemon::client::ConnectError::Absent => HostAnswer::refused(
                    "host_unavailable",
                    "gruntas is not running in the background on the host. It starts again with the next gruntas there",
                ),
            });
            return false;
        }
    };
    // A session made for it takes its model from the prompt alone.
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    if child.session.is_none()
        && let Err(e) = d
            .execute(
                Command::SwitchModel {
                    session_id: None,
                    model: child.model.clone(),
                    origin: None,
                },
                tx,
            )
            .await
    {
        tell(refused(e));
        return false;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let budget = (!task.budget.is_empty()).then_some(task.budget);
    let origin = delegated(
        sent_by(task.sending_session.as_deref()),
        child.session.is_some(),
    );
    let prompt = Command::Prompt {
        session_id: child.session.clone(),
        text: child.prompt.clone(),
        images: Vec::new(),
        model: Some(child.model.clone()),
        permission_mode: child.mode,
        toolset: None,
        effort: None,
        rollover: None,
        budget,
        attendance: Some(Attendance::Unattended),
        fenced: false,
        origin,
    };
    ran.store(true, std::sync::atomic::Ordering::SeqCst);
    let run = d.execute(prompt, tx);
    tokio::pin!(run);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _watch = Watch(stop.clone());
    let mut f = Following {
        c,
        a,
        task,
        child,
        slot,
        session: None,
        denied: Vec::new(),
        lease: None,
        told: false,
        stopping: None,
        stop,
    };
    let (mut ended, mut closed, mut failed) = (false, false, None);
    loop {
        let tick = tokio::time::sleep(LEASE_EVERY);
        tokio::pin!(tick);
        loop {
            tokio::select! {
                // The tick first, so a stream that never pauses does not hold
                // `started` back; then the turn's lines, which all arrive
                // before its end.
                biased;
                () = &mut tick => break,
                line = rx.recv(), if !closed => match line {
                    Some(l) => f.line(&d, l).await,
                    None => closed = true,
                },
                done = &mut run, if !ended => {
                    ended = true;
                    while let Ok(l) = rx.try_recv() {
                        f.line(&d, l).await;
                    }
                    if let Err(e) = done {
                        failed = Some(e);
                    }
                }
            }
        }
        f.lease_known(&d, tell).await;
        // Over once the turn ended and its answer is settled: the slot is
        // held until the turn is, a stopped child's included.
        if ended && (f.told || f.stopping.is_some() || f.session.is_none()) {
            break;
        }
    }
    match f.stopping {
        Some(answer) => {
            // Never a refusal after `started`.
            if let (Some(answer), false) = (answer, f.told) {
                tell(answer);
            }
            false
        }
        None if f.told => true,
        // The prompt ended before a turn started.
        None => {
            tell(match failed {
                Some(e) => refused(e),
                None => HostAnswer::refused(
                    "not_started",
                    "the task's prompt ended before a turn started. Send it again",
                ),
            });
            false
        }
    }
}

/// The origin a host command's prompt carries when an agent sent the
/// command: its session, which the started session records as the session
/// that started it (its steering parent, D4; not a subagent's parent). An id
/// that is no session id is dropped, as a command from another device is
/// not trusted to name what the log then records.
/// A task's prompt's origin, marked delegated so its backend yields to a
/// person at this machine's keyboard (FL14): the sending session's, or an
/// agent's of none for a new session. A prompt to a session made before
/// it (a teammate's) with no sending session carries none, as before: an
/// agent's of no session would be judged as steering it (`steer::judge`),
/// and the host takes a teammate's session as delegated anyway.
fn delegated(
    sent: Option<Box<crate::protocol::Origin>>,
    existing: bool,
) -> Option<Box<crate::protocol::Origin>> {
    let o = match sent {
        Some(o) => *o,
        None if existing => return None,
        None => crate::protocol::Origin {
            role: None,
            kind: crate::protocol::OriginKind::Agent,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        },
    };
    Some(Box::new(crate::protocol::Origin {
        role: Some(crate::protocol::OriginRole::Delegated),
        ..o
    }))
}

fn sent_by(session: Option<&str>) -> Option<Box<crate::protocol::Origin>> {
    session.filter(|s| crate::log::valid_id(s)).map(|s| {
        Box::new(crate::protocol::Origin {
            role: None,
            kind: crate::protocol::OriginKind::Agent,
            session_id: Some(s.to_string()),
            device: None,
            attendance: None,
            via: None,
        })
    })
}

async fn start(
    c: &Config,
    cwd: &str,
    model: crate::protocol::ModelRef,
    prompt: String,
    sending_session: Option<String>,
    mode: PermissionMode,
    tell: &dyn Fn(HostAnswer),
) {
    let refused = |e: crate::engine::EngineError| HostAnswer::refused(&e.code, e.message);
    // Background, so it never keeps the daemon up; answering approvals, as
    // a bridge's client does, so the turn's are asked of its followers.
    let d = match Daemon::connect_as(&c.socket, Path::new(cwd), &c.version, true, true).await {
        Ok(d) => d,
        Err(crate::daemon::client::ConnectError::Failed(e)) => return tell(refused(e)),
        Err(crate::daemon::client::ConnectError::Absent) => {
            return tell(HostAnswer::refused(
                "host_unavailable",
                "gruntas is not running in the background on the host. It starts again with the next gruntas there",
            ));
        }
    };
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    if let Err(e) = d
        .execute(
            Command::SwitchModel {
                session_id: None,
                model: model.clone(),
                origin: None,
            },
            tx,
        )
        .await
    {
        return tell(refused(e));
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let title = prompt
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect::<String>();
    // Rollover on, recorded by the session for every later turn (D2).
    let prompt = super::start_engine::first_prompt(
        &prompt,
        model,
        mode,
        false,
        sent_by(sending_session.as_deref()),
    );
    let run = d.execute(prompt, tx);
    tokio::pin!(run);
    let started = |l: &StreamLine| match l {
        StreamLine::Log(ev) if matches!(ev.body, LogBody::TurnStarted { .. }) => {
            Some(ev.session_id.clone())
        }
        _ => None,
    };
    // No deadline of its own: a refusal said while a turn may yet start
    // would have the sender start it again. A daemon that goes ends it.
    let mut closed = false;
    let session = loop {
        tokio::select! {
            // The turn's lines first: they all arrive before its end. Their
            // stream closes as the command is done, a refusal included, so
            // the end is waited for then.
            biased;
            line = rx.recv(), if !closed => match line {
                Some(l) => if let Some(s) = started(&l) { break s },
                None => closed = true,
            },
            done = &mut run => {
                if let Some(s) = std::iter::from_fn(|| rx.try_recv().ok()).find_map(|l| started(&l)) {
                    return tell(HostAnswer::Started { session_id: s });
                }
                return tell(match done {
                    Err(e) => refused(e),
                    Ok(_) => HostAnswer::refused("not_started", "the prompt ended before a turn started. Send it again"),
                });
            }
        }
    };
    // Told, and so sent, while this client still answers the turn's
    // approvals: sending blocks this thread's runtime, and the daemon
    // queues this client's lines meanwhile.
    tell(HostAnswer::Started {
        session_id: session.clone(),
    });
    let questions = c.announce.as_ref().and_then(|o| o.questions.clone());
    follow_start(&title, &mut rx, run, questions.as_deref()).await;
}

/// A take, run (R-HAND-1, R-HAND-4): `gruntas sync take` started in `cwd`
/// and watched until it says the session moved here, or ends refused. A
/// client of the daemon is held meanwhile, so it does not exit idle with
/// the answer unsent. Past `TAKE_WAIT` the take is left to finish, never
/// stopped: it may hold the session's lease by then.
///
/// `from_log`: continued from the session's synced log and pushed commits
/// (`gruntas sync take --from-log`), its host asleep (central state D18).
#[allow(clippy::too_many_arguments)]
fn take(
    me: &Arc<Commands>,
    c: &Config,
    o: &Options,
    host: &str,
    session: &str,
    cwd: &str,
    from_log: bool,
    tell: &dyn Fn(HostAnswer),
) {
    let Some(up) = &o.take else {
        return tell(HostAnswer::refused(
            "take_unavailable",
            format!(
                "{host} doesn't take sessions up from your other machines. Upgrade gruntas there"
            ),
        ));
    };
    if std::mem::replace(&mut me.lock().taking, true) {
        return tell(HostAnswer::refused(
            "busy",
            format!("{host} is taking another session up. Try again once it has"),
        ));
    }
    // Cleared however this ends, unless handed to the thread that waits
    // for a take still running.
    struct Taking(Option<Arc<Commands>>);
    impl Drop for Taking {
        fn drop(&mut self) {
            if let Some(me) = self.0.take() {
                me.lock().taking = false;
            }
        }
    }
    let mut taking = Taking(Some(me.clone()));
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return tell(HostAnswer::refused(
            "host_failed",
            format!("{host} has no async runtime for the take. Try again"),
        ));
    };
    // Counted from before it starts until it is reaped, past the command's
    // own thread: the daemon does not restart under it.
    let running = InFlight::new();
    let (mut child, log) = match up(session, Path::new(cwd), from_log) {
        Ok(started) => started,
        Err(e) => {
            return tell(HostAnswer::refused(
                "host_failed",
                format!("{host} couldn't run gruntas sessions take: {e}"),
            ));
        }
    };
    let moved = moved_line(session);
    let read = {
        let log = log.clone();
        move || {
            std::fs::read(&log)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        }
    };
    let has_moved = {
        let moved = moved.clone();
        move |out: &str| out.lines().any(|l| l.starts_with(&moved))
    };
    let (answer, held) = rt.block_on(async {
        // Not a background client: the daemon stays up until the answer is
        // sent.
        let held = Daemon::connect(&c.socket, Path::new(cwd), &c.version, false).await.ok();
        let taken = || HostAnswer::Taken { session_id: session.to_string() };
        let until = Instant::now() + TAKE_WAIT;
        let answer = loop {
            if has_moved(&read()) {
                break Some(taken());
            }
            if let Ok(Some(status)) = child.try_wait() {
                let out = read();
                break Some(match refusal(&out) {
                    _ if has_moved(&out) => taken(),
                    // The same take asked again (a daemon restarted under
                    // it): it moved here the first time.
                    Some((code, _)) if code == "already_here" => taken(),
                    Some((_, fix)) => HostAnswer::refused("take_refused", fix),
                    None => HostAnswer::refused("take_refused", format!("gruntas sessions take on {host} ended ({status}) and said nothing. The session stays on its host")),
                });
            }
            if Instant::now() >= until {
                break None;
            }
            tokio::time::sleep(TAKE_EVERY).await;
        };
        (answer, held)
    });
    let answer = answer.unwrap_or_else(|| {
        HostAnswer::refused("take_unfinished", format!("gruntas sessions take on {host} hasn't finished after {} minutes. It goes on, and the session may yet move. See {} there", TAKE_WAIT.as_secs() / 60, log.display()))
    });
    let unfinished =
        matches!(answer, HostAnswer::Refused { ref code, .. } if code == "take_unfinished");
    if !matches!(answer, HostAnswer::Refused { ref code, .. } if code == "take_refused") {
        // Hosting the session now, or still taking it: left to run, and
        // reaped once it ends. One still taking it stays the take under way
        // — another is `busy` — until it moves the session or ends.
        let still = Taking(if unfinished { taking.0.take() } else { None });
        let _ = std::thread::Builder::new()
            .name("gruntas-take".into())
            .spawn(move || {
                while still.0.is_some()
                    && !has_moved(&read())
                    && matches!(child.try_wait(), Ok(None))
                {
                    std::thread::sleep(TAKE_EVERY);
                }
                drop(still);
                let _ = child.wait();
                drop(running);
            });
    }
    drop(taking);
    tell(answer);
    drop(held);
}

/// Work from the person's other devices this daemon runs: each command on
/// its thread, and each `gruntas sync take` it started until it is reaped.
static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Set once the daemon has decided to restart onto a new release: no
/// command starts from then (`InFlight::enter`).
static RESTARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How much work from the person's other devices runs now: a restart would
/// cut each (R-AUP-8).
pub fn in_flight() -> usize {
    IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst)
}

/// The daemon restarts now, unless a command started meanwhile: from here
/// none starts (`InFlight::enter` sees the mark), and one that started
/// before is seen in the count. Each side marks before it looks at the
/// other's, so one of them always sees the other. Whether it may.
pub fn hold_for_restart() -> bool {
    RESTARTING.store(true, std::sync::atomic::Ordering::SeqCst);
    if in_flight() == 0 {
        return true;
    }
    RESTARTING.store(false, std::sync::atomic::Ordering::SeqCst);
    false
}

/// Commands may start again: a daemon starting in this process (a test's
/// next one) is not restarting.
pub fn release_restart_hold() {
    RESTARTING.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// One piece of work counted in `in_flight` until dropped.
struct InFlight;

impl InFlight {
    fn new() -> InFlight {
        IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        InFlight
    }

    /// Counted, unless the daemon is restarting.
    fn enter() -> Option<InFlight> {
        let flight = InFlight::new();
        (!RESTARTING.load(std::sync::atomic::Ordering::SeqCst)).then_some(flight)
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// What a take that ended refused with, as `(code, fix)`: the error it
/// wrote last, as JSON (`{"ok": false, "error": {"error": …, "fix": …}}`,
/// as `--format json` writes one); else its last line, with no code.
fn refusal(out: &str) -> Option<(String, String)> {
    let error = out
        .match_indices('{')
        .map(|(i, _)| i)
        .rfind(|i| *i == 0 || out[..*i].ends_with('\n'))
        .and_then(|i| {
            let v: serde_json::Value = serde_json::from_str(out[i..].trim()).ok()?;
            let fix = gruntas_api::error::reason(&v["error"])?;
            Some((
                v["error"]["error"].as_str().unwrap_or_default().to_string(),
                fix,
            ))
        });
    error.or_else(|| {
        out.lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .map(|l| {
                (
                    String::new(),
                    l.strip_prefix("gruntas: ").unwrap_or(l).to_string(),
                )
            })
    })
}

/// Follows a started session's first turn to its end, as the
/// approval-answering client that sent it: each approval and question the
/// turn asks waits for the person, handed to the question hold (U01's
/// `QuestionHold`, `titled`) when there is one, and none is refused for want
/// of an answering client however long it waits. No deadline of its own:
/// the turn's end, or the daemon's, ends it. Its lines drained meanwhile, so
/// its stream never backs up.
async fn follow_start<F: std::future::Future>(
    titled: &str,
    rx: &mut tokio::sync::mpsc::Receiver<StreamLine>,
    run: std::pin::Pin<&mut F>,
    hold: Option<&dyn gruntas_client::direction::hooks::QuestionHold>,
) {
    let mut run = run;
    let mut closed = false;
    loop {
        tokio::select! {
            biased;
            line = rx.recv(), if !closed => match line {
                Some(StreamLine::Live(crate::protocol::LiveEvent::ApprovalRequested(r))) => {
                    if let Some(hold) = hold {
                        for question in super::start_engine::questions_of(&r) {
                            hold.hold(gruntas_client::direction::hooks::HeldQuestion { session: r.session_id.clone(), title: titled.to_string(), request: r.request_id.clone(), question });
                        }
                    }
                }
                Some(StreamLine::Live(crate::protocol::LiveEvent::ApprovalResolved { session_id, request_id, .. })) => {
                    if let Some(hold) = hold {
                        hold.answered(&session_id, &request_id);
                    }
                }
                Some(_) => {}
                None => closed = true,
            },
            _ = &mut run => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::host_command::JobRef;
    use gruntas_client::protocol::BudgetLimits;

    /// A host's config for `run`'s own path, with nothing behind it: no
    /// keys, no instances, no repository.
    fn bare_host(dir: &Path) -> Config {
        let options = Options {
            every: Duration::from_secs(60),
            ttl: 10,
            online_since_ms: 0,
            keys: Box::new(|_| {
                Err(super::super::announce::Refusal {
                    code: "none".into(),
                    message: "none".into(),
                    retryable: false,
                })
            }),
            instances: Box::new(|| (crate::instances::Registry::default(), Vec::new())),
            catalog: Box::new(|| None),
            trusted: crate::trust::Store::new(None, None),
            mode_for: Box::new(|_| Ok(PermissionMode::Default)),
            pin_for: Box::new(|_| Ok(Default::default())),
            take: None,
            introductions: None,
            joins: None,
            announced: None,
            on_battery: Box::new(|| false),
            ledger: None,
            upgrade: None,
            awake: false,
            wire: None,
            questions: None,
        };
        Config {
            socket: dir.join("daemon.sock"),
            sessions: dir.join("sessions"),
            version: "test".into(),
            gruntas_home: None,
            build: Box::new(|_, _| Err(("none".into(), "none".into()))),
            policy: Box::new(|| Err("off".into())),
            ready: Box::new(|| Ok(())),
            bridged: Default::default(),
            paid_pause: super::super::auto::PAID_PAUSE,
            parked_recheck: super::super::auto::PARKED_RECHECK,
            lease_held_wait: Duration::from_secs(1),
            announce: Some(options),
        }
    }

    /// D11, through the daemon's own path: a `direct` stop that reaches
    /// this machine over an hour after it was sent, by this machine's
    /// clock, does nothing, however recently the registry stamped it. One
    /// sent within the hour, or a start, goes on to the action (dark here:
    /// `unknown_command`). One the registry stamped long ago but that says
    /// no send time is judged by the registry's 10-minute hold alone.
    #[test]
    fn d11_a_stop_that_waited_over_an_hour_does_nothing_on_arrival() {
        use gruntas_client::direction::{Entrance, Intent, Request};
        let dir = std::env::temp_dir().join(format!("gruntas-d11-run-{}", std::process::id()));
        let c = bare_host(&dir);
        let me = Arc::new(Commands::default());
        let from = DeviceId::parse("00112233445566778899aabbccddeeff").unwrap();
        let now = jiff::Timestamp::now();
        let ago = |mins: i64| now.as_millisecond() - mins * 60_000;
        let stamped = |mins: i64| (now - jiff::SignedDuration::from_mins(mins)).to_string();
        let ran = |intent: Intent, sent_at_ms: Option<i64>, created_at: &str| {
            let r = Request {
                intent: Some(intent),
                sent_at_ms,
                ..Request::new("", Entrance::Terminal)
            };
            let said = Mutex::new(None);
            run(
                &me,
                &c,
                "desk",
                "cmd_1",
                &from,
                sent_at(created_at),
                HostCommand::Direct(r),
                &|a| *said.lock().unwrap() = Some(a),
            );
            said.into_inner().unwrap().expect("answered")
        };
        let code = |a: HostAnswer| match a {
            HostAnswer::Refused { code, .. } => code,
            a => panic!("{a:?}"),
        };
        assert_eq!(
            code(ran(Intent::Stop, Some(ago(61)), &stamped(0))),
            "stop_expired"
        );
        assert_eq!(
            code(ran(Intent::StopAll, Some(ago(61)), &stamped(1))),
            "stop_expired"
        );
        assert_eq!(
            code(ran(Intent::Stop, Some(ago(5)), &stamped(5))),
            host_command::refusal::UNKNOWN_COMMAND,
            "within the hour: on to the action"
        );
        assert_eq!(
            code(ran(Intent::New, Some(ago(120)), &stamped(0))),
            host_command::refusal::UNKNOWN_COMMAND,
            "only a stop expires"
        );
        assert_eq!(
            code(ran(Intent::Stop, None, &stamped(120))),
            host_command::refusal::UNKNOWN_COMMAND,
            "no send time"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-LOGIN-6, through the daemon's own path: a `logins` command has the
    /// device list brought up to date from the registry and verified
    /// against its pin (`keys(true)`) before anything is read or sealed,
    /// and one whose list cannot be had is refused in that refusal's own
    /// words, with nothing sealed. A host with no gruntas home is refused
    /// without asking for the list at all.
    #[test]
    fn lc04_a_logins_command_refreshes_the_list_first_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("gruntas-lc04-run-{}", std::process::id()));
        let from = DeviceId::parse("00112233445566778899aabbccddeeff").unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let host = |home: Option<std::path::PathBuf>| {
            let mut c = bare_host(&dir);
            c.gruntas_home = home;
            let asked = asked.clone();
            c.announce.as_mut().unwrap().keys = Box::new(move |refresh| {
                asked.lock().unwrap().push(refresh);
                Err(super::super::announce::Refusal {
                    code: "list_unverified".into(),
                    message: "the device list did not verify against its pin".into(),
                    retryable: true,
                })
            });
            c
        };
        let me = Arc::new(Commands::default());
        let ran = |c: &Config| {
            let said = Mutex::new(None);
            run(
                &me,
                c,
                "desk",
                "cmd_1",
                &from,
                Instant::now(),
                HostCommand::Logins {
                    have: vec!["claude".into()],
                },
                &|a| *said.lock().unwrap() = Some(a),
            );
            said.into_inner().unwrap().expect("answered")
        };
        let refused = ran(&host(Some(dir.join("home"))));
        assert_eq!(
            *asked.lock().unwrap(),
            [true],
            "the list is refreshed and verified, not read as kept"
        );
        assert_eq!(
            refused,
            HostAnswer::refused(
                "list_unverified",
                "the device list did not verify against its pin"
            ),
            "nothing sealed"
        );
        asked.lock().unwrap().clear();
        let refused = ran(&host(None));
        assert!(
            matches!(&refused, HostAnswer::Refused { code, message } if code == "host_failed" && message.contains("no gruntas home")),
            "{refused:?}"
        );
        assert!(
            asked.lock().unwrap().is_empty(),
            "no list asked for with no home to answer from"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Direction spec (replacing the 60-second hold): a started
    /// session's question asked well past a minute is still handed to the
    /// question hold, its client still following the turn, which only the
    /// turn's end ends.
    #[test]
    fn direction_a_started_sessions_question_waits_past_60_seconds() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        rt.block_on(async {
            let hold = gruntas_client::direction::fake::FakeHold::default();
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let (end, ended) = tokio::sync::oneshot::channel::<()>();
            let run = async move {
                let _ = ended.await;
            };
            tokio::pin!(run);
            let follow = follow_start("Fix the login test", &mut rx, run, Some(&hold));
            tokio::pin!(follow);
            // Ten minutes pass with nothing asked: still following.
            tokio::select! {
                () = &mut follow => panic!("stopped following before the turn ended"),
                () = tokio::time::sleep(Duration::from_secs(600)) => {}
            }
            let asked = crate::protocol::ApprovalRequest {
                session_id: "s1".into(),
                turn_id: "t".into(),
                request_id: "r1".into(),
                tool: "Bash".into(),
                input: serde_json::Value::Null,
                summary: "Bash rm -rf build".into(),
                reason: String::new(),
                remember: Vec::new(),
                questions: Vec::new(),
            };
            tx.send(StreamLine::Live(
                crate::protocol::LiveEvent::ApprovalRequested(asked),
            ))
            .await
            .unwrap();
            tokio::select! {
                () = &mut follow => panic!("stopped following before the turn ended"),
                () = tokio::time::sleep(Duration::from_secs(61)) => {}
            }
            let held = hold.held.lock().unwrap().clone();
            assert_eq!(held.len(), 1, "handed to the hold, not refused");
            assert_eq!(
                (
                    held[0].session.as_str(),
                    held[0].title.as_str(),
                    held[0].request.as_str(),
                    held[0].question.id.as_str()
                ),
                ("s1", "Fix the login test", "r1", "r1")
            );
            // Answered at the terminal: the hold is told, and rings no more.
            tx.send(StreamLine::Live(
                crate::protocol::LiveEvent::ApprovalResolved {
                    session_id: "s1".into(),
                    turn_id: "t".into(),
                    request_id: "r1".into(),
                    decision: crate::protocol::ApprovalDecision::Allow,
                },
            ))
            .await
            .unwrap();
            tokio::select! {
                () = &mut follow => panic!("stopped following before the turn ended"),
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            assert_eq!(
                *hold.answered.lock().unwrap(),
                [("s1".to_string(), "r1".to_string())]
            );
            // Only the turn's end ends it.
            end.send(()).unwrap();
            follow.await;
        });
    }

    /// W1 D8 (review): a delegated child's slot is named for its harness's
    /// own session id, the one its hooks register under, never for
    /// gruntas's; and as the slot reads it.
    #[test]
    fn w1_03_a_childs_slot_is_named_for_its_harness_session() {
        let vendor = LogBody::BackendSession {
            turn_id: "t".into(),
            backend: "claude-code".into(),
            vendor_session_id: "v-123".into(),
            transcript_path: None,
            billing: None,
        };
        assert_eq!(slot_session(&vendor), Some("v-123"));
        let started: LogBody = serde_json::from_value(serde_json::json!({"type": "turn.started", "turn_id": "t", "model": {"instance": "claude", "model": "m"}, "provider": "anthropic", "wire_api": "claude-code", "permission_mode": "default"})).unwrap_or(LogBody::BackendSession { turn_id: String::new(), backend: String::new(), vendor_session_id: String::new(), transcript_path: None, billing: None });
        assert_eq!(
            slot_session(&started).filter(|s| !s.is_empty()),
            None,
            "gruntas's turn names no slot"
        );
        let runtime = std::env::temp_dir().join(format!("gruntas-w1-slot-{}", std::process::id()));
        let pool = crate::slots::Pool::new(runtime.clone(), "agents", 1);
        let slot = pool.try_take_for_session().unwrap().unwrap();
        assert_eq!(pool.holders()[0].session, None, "one to come");
        crate::slots::name_at(slot.path(), slot_session(&vendor));
        assert_eq!(pool.holders()[0].session.as_deref(), Some("v-123"));
        // A shorter id after a longer one leaves nothing of the longer.
        crate::slots::name_at(slot.path(), Some("v"));
        assert_eq!(pool.holders()[0].session.as_deref(), Some("v"));
        drop(slot);
        let _ = std::fs::remove_dir_all(&runtime);
    }

    /// Slice 05 (R-ALLOC-3, R-ALLOC-5, D9, D14): each refusal in its case,
    /// checked in order, and an admitted run holding an agent slot.
    #[test]
    fn alloc_05_a_run_is_refused_in_each_case_and_admitted_holding_a_slot() {
        let runtime = std::env::temp_dir().join(format!("gruntas-admit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runtime);
        let agents = crate::slots::Pool::new(runtime.clone(), crate::children::AGENT_SLOTS, 1);
        let repositories = [AnnouncedRepository {
            directory: "/home/ann/app".into(),
            origin: "github.com/acme/app".into(),
        }];
        let instances = [AnnouncedInstance {
            name: "anthropic".into(),
            kind: "anthropic".into(),
            ready: true,
            state: "ready".into(),
            fix: None,
            models: vec!["claude-opus-5-5".into()],
            limit: None,
            login: None,
            windows: Vec::new(),
        }];
        let here = Admission {
            now_ms: 1_000,
            accepting: true,
            on_battery: false,
            repositories: &repositories,
            instances: &instances,
            agents: &agents,
            clones: false,
        };
        let task = RunTask {
            origin: "github.com/acme/app".into(),
            model: crate::protocol::ModelRef {
                instance: "anthropic".into(),
                model: "claude-opus-5-5".into(),
            },
            job: JobRef {
                session: "0190f3c2-0000-7000-8000-000000000001".into(),
                transport: "art_1".into(),
                key: "ab".repeat(32),
            },
            budget: BudgetLimits::default(),
            requested_by: "00".repeat(16),
            permission_mode: None,
            not_after_ms: 31_000,
            sending_session: None,
            clone_url: None,
            history: None,
        };
        let refused = |t: &RunTask, h: &Admission<'_>| admit(t, h).map(|_| ()).unwrap_err().0;
        assert_eq!(
            refused(
                &task,
                &Admission {
                    now_ms: 31_001,
                    ..here
                }
            ),
            RunRefusal::BadJob,
            "past its deadline: the supervisor has moved on"
        );
        assert_eq!(
            refused(
                &task,
                &Admission {
                    accepting: false,
                    ..here
                }
            ),
            RunRefusal::NotAccepting
        );
        assert_eq!(
            refused(
                &task,
                &Admission {
                    accepting: false,
                    on_battery: true,
                    ..here
                }
            ),
            RunRefusal::NotAccepting,
            "accept off says so first"
        );
        assert_eq!(
            refused(
                &RunTask {
                    origin: "github.com/acme/other".into(),
                    ..task.clone()
                },
                &here
            ),
            RunRefusal::NoClone
        );
        // FL21: one that clones on demand admits it, to a clone of its own.
        let other = RunTask {
            origin: "github.com/acme/other".into(),
            ..task.clone()
        };
        let cold = admit(
            &other,
            &Admission {
                clones: true,
                ..here
            },
        )
        .unwrap();
        assert_eq!(
            cold.directory, None,
            "no trusted clone: gruntas's own, made for it"
        );
        drop(cold);
        assert_eq!(
            refused(
                &RunTask {
                    model: crate::protocol::ModelRef {
                        instance: "codex".into(),
                        model: "gpt-5.5".into()
                    },
                    ..task.clone()
                },
                &here
            ),
            RunRefusal::NoModel
        );
        // R-SRV-8: on battery, refused before its one agent slot is claimed.
        let (refusal, fix) = admit(
            &task,
            &Admission {
                on_battery: true,
                ..here
            },
        )
        .unwrap_err();
        assert_eq!(
            (refusal, refusal.code()),
            (RunRefusal::OnBattery, "on_battery")
        );
        assert!(
            fix.contains("mains power") && !fix.contains("accept on"),
            "{fix}"
        );
        let admitted = admit(&task, &here).unwrap();
        assert_eq!(
            admitted.directory,
            Some(std::path::PathBuf::from("/home/ann/app")),
            "a trusted clone first, cloning or not"
        );
        assert_eq!(admitted.model.instance, "anthropic");
        assert_eq!(
            refused(&task, &here),
            RunRefusal::NoSlot,
            "its one agent slot is held by the first"
        );
        // On battery with the slot held, a new `run` is refused with
        // `on_battery`, and the refusal leaves the held slot as it was.
        assert_eq!(
            refused(
                &task,
                &Admission {
                    on_battery: true,
                    ..here
                }
            ),
            RunRefusal::OnBattery,
            "a new run on battery is refused"
        );
        assert_eq!(
            refused(&task, &here),
            RunRefusal::NoSlot,
            "the held slot is untouched by the refusal"
        );
        drop(admitted);
        assert!(
            admit(&task, &here).is_ok(),
            "let go as the child's turn completes"
        );
        let _ = std::fs::remove_dir_all(&runtime);
    }

    /// D13, A17: the child runs in the host's own mode, or the supervisor's
    /// when that is stricter or lets it edit its own worktree, and never one
    /// that asks nobody.
    #[test]
    fn a17_a_tasks_child_edits_when_asked_to_and_never_runs_looser() {
        use PermissionMode::*;
        use host_command::child_mode;
        assert_eq!(child_mode(AcceptEdits, None), AcceptEdits);
        assert_eq!(
            child_mode(AcceptEdits, Some(Default)),
            Default,
            "stricter asked"
        );
        assert_eq!(child_mode(AcceptEdits, Some(Plan)), Plan);
        assert_eq!(
            child_mode(Default, Some(AcceptEdits)),
            AcceptEdits,
            "asked to edit, it edits"
        );
        for asks_nobody in [BypassPermissions, Unhinged] {
            assert_eq!(
                child_mode(Default, Some(asks_nobody)),
                AcceptEdits,
                "held to edits"
            );
            assert_eq!(child_mode(AcceptEdits, Some(asks_nobody)), AcceptEdits);
            assert_eq!(child_mode(asks_nobody, Some(AcceptEdits)), AcceptEdits);
            assert_eq!(
                child_mode(Plan, Some(asks_nobody)),
                Plan,
                "a host in plan stays in it"
            );
        }
        assert_eq!(
            child_mode(Default, None),
            Default,
            "nothing asked: the host's own"
        );
        assert_eq!(child_mode(Plan, Some(Default)), Plan);
        assert_eq!(
            child_mode(Unhinged, None),
            Default,
            "a host that asks nobody still has a remote child ask"
        );
        assert_eq!(child_mode(BypassPermissions, Some(Plan)), Plan);
    }

    /// The record a child leaves for its bridge reads back as written, and a
    /// session that is no task's has none.
    #[test]
    fn a_tasks_record_is_read_back_by_its_session() {
        let dir = std::env::temp_dir().join(format!("gruntas-task-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_task(&dir, "s1"), None);
        let mut t = TaskRun {
            snapshot: "abc".into(),
            worktree: "/w/x".into(),
            denied: Vec::new(),
        };
        write_task(&dir, "s1", &t).unwrap();
        assert_eq!(read_task(&dir, "s1"), Some(t.clone()));
        t.denied.push("Bash `rm -rf build`".into());
        write_task(&dir, "s1", &t).unwrap();
        assert_eq!(read_task(&dir, "s1"), Some(t));
        assert_eq!(read_task(&dir, "s2"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A machine over its limit is told by the supervisor's refusal.
    #[test]
    fn a_session_refused_over_the_machine_limit_is_found() {
        assert_eq!(super::super::auto::limited("limited-session"), None);
        super::super::auto::limit_refused(
            "limited-session",
            "Free syncs sessions from two machines",
        );
        assert_eq!(
            super::super::auto::limited("limited-session").as_deref(),
            Some("Free syncs sessions from two machines")
        );
    }

    /// A worktree gruntas made, trusted for its backend, is not offered as a
    /// clone; a repository beside it is.
    #[test]
    fn a_gruntas_worktree_is_not_offered_as_a_clone() {
        let root = Path::new("/home/ann/.local/share/gruntas/worktrees");
        assert!(!not_gruntas_own(&root.join("4fb7/e117ff1a"), Some(root)));
        assert!(not_gruntas_own(Path::new("/home/ann/app"), Some(root)));
        assert!(not_gruntas_own(Path::new("/home/ann/app"), None));
    }

    /// A child's denials are short lines, and few.
    #[test]
    fn denied_approvals_are_kept_short_and_bounded() {
        let long = format!("Bash `{}`\nsecond line", "x".repeat(500));
        let mut denied = Vec::new();
        deny(&mut denied, &long);
        assert!(denied[0].chars().count() <= DENIED_CHARS + 1 && !denied[0].contains('\n'));
        for _ in 0..MAX_DENIED * 2 {
            deny(&mut denied, "Bash `ls`");
        }
        assert_eq!(denied.len(), MAX_DENIED + 1);
        assert_eq!(denied.last().unwrap(), "and more it asked after these");
    }

    #[test]
    fn r_hand_4_a_takes_refusal_is_its_last_errors_fix() {
        // What `gruntas sync take` writes when its output is no terminal: its
        // lines on stderr, then the error as JSON.
        let out = "gruntas: asking the session's host to hand it over…\n{\n  \"ok\": false,\n  \"error\": {\n    \"error\": \"instance_missing\",\n    \"fix\": \"session s runs on the work-claude instance, which this machine does not have — the session stays where it is\",\n    \"retryable\": false\n  }\n}\n";
        assert_eq!(refusal(out), Some(("instance_missing".into(), "session s runs on the work-claude instance, which this machine does not have — the session stays where it is".into())));
        assert_eq!(
            refusal("gruntas: something went wrong\n\n"),
            Some((String::new(), "something went wrong".into()))
        );
        assert_eq!(refusal(""), None);
    }

    #[test]
    fn r_hand_4_the_moved_line_names_the_session() {
        assert!(
            format!(
                "{}, working in /w (branch b); hosting it until interrupted",
                moved_line("s1")
            )
            .starts_with("gruntas: session s1 moved here")
        );
    }

    /// FL14: a task's prompt is marked delegated, keeping how it is judged
    /// as a steer: the sending session's origin, an agent's of none for a
    /// new session, and none for a session made before it with no sender.
    #[test]
    fn fl14_a_tasks_prompt_is_marked_delegated_and_judged_as_before() {
        use crate::protocol::{OriginKind, OriginRole};
        let sender = "01a0ec7b-0000-7000-8000-0000000000d1";
        let sent = delegated(sent_by(Some(sender)), true).unwrap();
        assert_eq!(
            (sent.role, sent.kind, sent.session_id.as_deref()),
            (Some(OriginRole::Delegated), OriginKind::Agent, Some(sender))
        );
        let new = delegated(None, false).unwrap();
        assert_eq!(
            (new.role, new.session_id),
            (Some(OriginRole::Delegated), None)
        );
        assert!(
            delegated(None, true).is_none(),
            "a teammate's made session, no sender: as before"
        );
    }
}
