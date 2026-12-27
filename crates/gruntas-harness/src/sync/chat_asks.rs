//! The person's typed messages from when the chat's desk takes one until it
//! is dealt with (OC03), and the assistant's answers to them (`Asker`), run
//! apart from the desk: the desk never waits on a run.
//!
//! **The record** (`Asks`, kept in `FILE`, `0600`). A message is written
//! here before it is remembered as taken (`chat::TAKEN`), and goes once it
//! was placed or answered, so none is lost between the two. Its `Step` says
//! how far it got, and so what a daemon that starts again does with it:
//!
//! - `Placing`: handed to the action. If the action's route line is there,
//!   it was placed. If not, whether it acted is not known: it is not sent
//!   again, and the chat is told. One not yet remembered as taken
//!   was never handed over: it goes, and the registry delivers it again.
//! - `Waiting`: the assistant's, its run not started: asked now.
//! - `Running`: its run started, and may have acted: never run again, and
//!   the chat is told to ask again.
//! - `Answered`: answered, and perhaps not yet said: said under the same
//!   message ids, so the registry shows it once.
//!
//! **The answers** (`Asker::pass`). One at a time, in the order they were
//! asked, each with the last 24 hours of the chat as context, the answer
//! before it included.
//!
//! Nothing here logs what the person wrote.

use super::chat::{message_id, Host, Link, Via, WORKING};
use crate::assistant::chat::{Context, Who};
use gruntas_client::chat::{self, ChatSend, Label};
use gruntas_client::host_command::HostAnswer;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// The messages taken and not yet dealt with.
pub const FILE: &str = "chat-asks.json";
/// How often a question's run is started before it counts as cut short: a
/// run whose start ends the daemon each time is not tried for ever.
const MOST_TRIES: u32 = 3;
/// The most of the person's words a line quotes back.
const QUOTED: usize = 60;

/// How far a message got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "camelCase")]
pub(crate) enum Step {
    Placing,
    Waiting,
    Running,
    Answered { text: String },
}

/// One typed message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ask {
    /// The update it came in.
    pub update: String,
    /// The person's chat message, by Telegram's id.
    pub message: i64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quoted: Option<String>,
    /// When it was taken, RFC 3339.
    pub at: String,
    /// Its own id here, which its answer's message ids are made from.
    pub nonce: String,
    #[serde(default)]
    pub tries: u32,
    #[serde(flatten)]
    pub step: Step,
    /// A daemon before this one left it here: this one has not looked at
    /// it yet.
    #[serde(skip)]
    left: bool,
}

/// The messages in `FILE`, shared by the desk and its `Asker`.
pub(crate) struct Asks {
    dir: PathBuf,
    held: Mutex<Vec<Ask>>,
}

impl Asks {
    /// As a daemon before this one left them, less any it never took: the
    /// registry delivers that again. A file that does not read is none, said
    /// so.
    pub(crate) fn open(dir: &Path) -> Asks {
        let mut held: Vec<Ask> = match std::fs::read(dir.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                eprintln!("gruntas: {FILE} does not read, so chat messages it held are not answered");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        held.retain(|a| a.step != Step::Placing || super::chat::taken(dir, &a.update));
        held.iter_mut().for_each(|a| a.left = true);
        Asks { dir: dir.to_path_buf(), held: Mutex::new(held) }
    }

    /// The messages changed by `f`, and written. One that can't be written
    /// is still answered by this daemon.
    fn change(&self, f: impl FnOnce(&mut Vec<Ask>)) {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut held);
        let written = serde_json::to_vec(&*held).map_err(std::io::Error::other).and_then(|b| crate::daemon::registry::write_private_synced(&self.dir, FILE, &b));
        if let Err(e) = written {
            eprintln!("gruntas: {FILE} could not be written: {e}");
        }
    }

    /// The message `text` of the update `update`, taken at `now`, about to
    /// be handed to the action: its id here.
    pub(crate) fn placing(&self, update: &str, message: i64, text: &str, quoted: Option<&str>, now: Timestamp) -> String {
        let ask = Ask { update: update.into(), message, text: text.into(), quoted: quoted.map(String::from), at: now.to_string(), nonce: gruntas_client::ring::nonce(), tries: 0, step: Step::Placing, left: false };
        let nonce = ask.nonce.clone();
        self.change(|held| held.push(ask));
        nonce
    }

    pub(crate) fn step(&self, nonce: &str, step: Step) {
        self.change(|held| {
            if let Some(a) = held.iter_mut().find(|a| a.nonce == nonce) {
                (a.step, a.left) = (step, false);
            }
        });
    }

    pub(crate) fn done(&self, nonce: &str) {
        self.change(|held| held.retain(|a| a.nonce != nonce));
    }

    /// The oldest message for the `Asker`: any but the one this daemon's
    /// desk is placing now.
    fn next(&self) -> Option<Ask> {
        self.held.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|a| a.left || a.step != Step::Placing).cloned()
    }
}

/// The person's words `text`, short enough to quote on one line.
fn quote(text: &str) -> String {
    let s = gruntas_client::lists::clean(text).replace('*', "");
    if s.chars().count() <= QUOTED { s } else { s.chars().take(QUOTED - 1).chain(std::iter::once('…')).collect() }
}

/// Answers the questions its desk left it (`Desk::asker`), on a thread of
/// its own.
pub struct Asker {
    pub(crate) asks: Arc<Asks>,
    pub(crate) dir: PathBuf,
    pub(crate) tz: jiff::tz::TimeZone,
    pub(crate) typing_every: Duration,
    pub(crate) working_after: Duration,
}

impl Asker {
    /// Whether a question waits for its answer.
    pub fn waits(&self) -> bool {
        self.asks.next().is_some()
    }

    /// Every question waiting, answered in the order they were asked,
    /// starting at `now`; those asked meanwhile too.
    pub fn pass(&self, link: &dyn Link, host: &dyn Host, now: Timestamp) {
        let started = Instant::now();
        while let Some(a) = self.asks.next() {
            let now = now + jiff::SignedDuration::try_from(started.elapsed()).unwrap_or_default();
            self.one(link, host, &a, now);
            self.asks.done(&a.nonce);
        }
    }

    fn one(&self, link: &dyn Link, host: &dyn Host, a: &Ask, now: Timestamp) {
        let old = a.at.parse::<Timestamp>().is_ok_and(|at| now >= at + super::follow::KEPT);
        let text = match &a.step {
            Step::Answered { text } => text.clone(),
            // Placed, its route line said.
            Step::Placing if super::chat_route::said_for(&self.dir, a.message, now) => return,
            Step::Placing => format!("Gruntas restarted as it took \"{}\". Ask how it is going, and send it again if it isn't there", quote(&a.text)),
            Step::Waiting if !old && a.tries < MOST_TRIES => {
                let text = self.answer(link, host, a, now);
                self.asks.step(&a.nonce, Step::Answered { text: text.clone() });
                text
            }
            Step::Waiting | Step::Running => format!("Gruntas restarted before it answered \"{}\". Ask it again", quote(&a.text)),
        };
        self.say(link, host, &a.nonce, &text, now);
    }

    /// `text` said as Gruntas, its messages' ids made from `nonce`: kept
    /// and sent in order, through a registry that is down too.
    fn say(&self, link: &dyn Link, host: &dyn Host, nonce: &str, text: &str, now: Timestamp) {
        let parts = chat::split(text);
        for (i, part) in if parts.is_empty() { vec!["(empty)".to_string()] } else { parts }.into_iter().enumerate() {
            let label = Label { machine: host.name(), project: None, session: None, kind: "Gruntas".into() };
            let _ = super::follow::say(&self.dir, ChatSend::Message { id: message_id(nonce, i), label: Some(label), text: part, buttons: Vec::new(), item: None, ring: None }, now);
        }
        let _ = super::follow::flush(&self.dir, &Via(link), now);
    }

    /// The assistant's answer to `a`, or the one line saying why there is
    /// none (paused, capped, refused, out of time). "typing…" is sent while
    /// it runs, and "Working on it…" once it takes long.
    fn answer(&self, link: &dyn Link, host: &dyn Host, a: &Ask, now: Timestamp) -> String {
        // This machine's `remote` as it is now: it may have been lowered
        // while the question waited.
        let asked = chat::ChatAct { message: a.message, act: chat::Act::Ask { text: a.text.clone(), quoted: a.quoted.clone() } };
        if let Err(refusal) = asked.admit(host.remote(), &host.name(), true) {
            return refusal.to_string();
        }
        // The cap reached is said at once, with nothing started; counted
        // only once the run is sure to start (`Host::ask`'s `take`).
        if let Err(used) = crate::assistant::chat::left(&self.dir, now, &self.tz) {
            return used.to_string();
        }
        self.asks.change(|held| held.iter_mut().filter(|x| x.nonce == a.nonce).for_each(|x| x.tries += 1));
        let ctx = Context::open(&self.dir);
        let request = ctx.request(now, &a.text, a.quoted.as_deref());
        let _ = link.send(&ChatSend::Typing);
        let take = || {
            crate::assistant::chat::take(&self.dir, now, &self.tz).map_err(|used| used.to_string())?;
            // From here it may act: a restart never runs it again.
            self.asks.step(&a.nonce, Step::Running);
            Ok(())
        };
        let said = match self.run(link, host, &request, a.message, &take, now) {
            HostAnswer::Reply(r) => r.text,
            HostAnswer::Refused { message, .. } => message,
            _ => "Gruntas gave no answer.".into(),
        };
        ctx.record(now, Who::Person, &a.text);
        ctx.record(now, Who::Gruntas, &said);
        said
    }

    fn run(&self, link: &dyn Link, host: &dyn Host, request: &str, message: i64, take: &super::assistant::Take<'_>, now: Timestamp) -> HostAnswer {
        let started = Instant::now();
        std::thread::scope(|s| {
            let (tx, rx) = mpsc::channel();
            s.spawn(move || {
                // A run that panics is a refusal, not the end of the
                // thread, in a build that unwinds (tests, dev builds). A
                // release build aborts on a panic (`panic = "abort"`): the
                // daemon ends, and its supervisor starts it again.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.ask(request, message, take)));
                let _ = tx.send(r.unwrap_or_else(|_| HostAnswer::refused("host_failed", "Gruntas's run failed")));
            });
            let mut working = false;
            loop {
                // Wake for "Working on it…" on time, not at the next typing tick.
                let wait = if working { self.typing_every } else { self.typing_every.min(self.working_after.saturating_sub(started.elapsed()).max(Duration::from_millis(1))) };
                match rx.recv_timeout(wait) {
                    Ok(r) => break r,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !working && started.elapsed() >= self.working_after {
                            working = true;
                            self.say(link, host, &gruntas_client::ring::nonce(), WORKING, now);
                        }
                        let _ = link.send(&ChatSend::Typing);
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break HostAnswer::refused("host_failed", "Gruntas's run stopped without an answer"),
                }
            }
        })
    }
}
