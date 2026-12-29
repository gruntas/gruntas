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
//! What can't be written is not acted on: a message whose record can't be
//! kept stays with the registry, and a question's run is not started before
//! its `Running` is kept. A file that does not read is set aside, and the
//! chat is told (`Desk::pass`).
//!
//! **The answers** (`Asker::pass`). One at a time, in the order they were
//! asked, each with the last 24 hours of the chat as context, the answer
//! before it included.
//!
//! Nothing here logs what the person wrote.

use super::chat::{message_id, Host, Link, Via, WORKING};
use crate::assistant::chat::{Context, Who};
use crate::daemon::lasting;
use gruntas_client::chat::{self, ChatSend, Label};
use gruntas_client::host_command::HostAnswer;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// The messages taken and not yet dealt with, kept past a reboot
/// (`lasting`).
pub const FILE: &str = "chat-asks.json";
/// How often a question's run is started before it counts as cut short: a
/// run whose start ends the daemon each time is not tried for ever.
const MOST_TRIES: u32 = 3;
/// How long a question waits for a message before it that the desk is still
/// placing, which may turn out to be a question too: they are answered in
/// the order they were asked. Past it, that one is a start or a stop that
/// takes its time, and no question waits for it.
const ORDER_WAIT: Duration = Duration::from_secs(5);
/// The most of the person's words a line quotes back.
const QUOTED: usize = 60;

/// What a question whose run could not be recorded says.
pub(crate) const UNSAVED: &str = "This machine can't save its files, so Gruntas started nothing. Its disk may be full: free some space, then ask again";
/// What the chat is told once `FILE` did not read.
pub(crate) const LOST: &str = "Gruntas restarted and couldn't read which of your messages it was still working on. Send again any it hasn't answered";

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
    /// When this daemon's desk took it; none for one a daemon before it
    /// left.
    #[serde(skip)]
    taken: Option<Instant>,
    /// The chat was told that it is still being placed.
    #[serde(skip)]
    late: bool,
}

impl Ask {
    /// Whether this daemon's desk is placing it now.
    fn placing(&self) -> bool {
        self.taken.is_some() && self.step == Step::Placing
    }
}

/// The messages in `FILE`, shared by the desk and its `Asker`.
pub(crate) struct Asks {
    dir: PathBuf,
    held: Mutex<Vec<Ask>>,
    /// Whether the last write failed: said once, not at every look.
    failing: AtomicBool,
}

impl Asks {
    /// None yet, written in `dir`.
    pub(crate) fn none(dir: &Path) -> Asks {
        Asks { dir: dir.to_path_buf(), held: Mutex::default(), failing: AtomicBool::new(false) }
    }

    /// As a daemon before this one left them, less any it never took: the
    /// registry delivers that again. A file that does not read is set aside,
    /// never written over, and whether one was is told with them: what it
    /// held is not known.
    pub(crate) fn open(dir: &Path) -> (Asks, bool) {
        let file = lasting::path(dir, FILE);
        let read = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<Vec<Ask>>(&b).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        };
        let lost = read.is_err();
        let mut held = read.unwrap_or_else(|e| {
            let aside = file.with_file_name(format!("{FILE}.unread.{}", Timestamp::now().as_nanosecond()));
            let kept = std::fs::rename(&file, &aside).map_or_else(|e| format!("it could not be set aside: {e}"), |()| format!("it is kept at {}", aside.display()));
            eprintln!("gruntas: {FILE} does not read ({e}), so the chat messages it held are not answered; {kept}");
            Vec::new()
        });
        held.retain(|a| a.step != Step::Placing || super::chat::taken(dir, &a.update));
        (Asks { held: Mutex::new(held), ..Asks::none(dir) }, lost)
    }

    /// The messages changed by `f`, and written: `Err` when they could not
    /// be, and then only this daemon knows of the change.
    fn change(&self, f: impl FnOnce(&mut Vec<Ask>)) -> std::io::Result<()> {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut held);
        let written = serde_json::to_vec(&*held).map_err(std::io::Error::other).and_then(|b| crate::daemon::registry::write_private_synced(&lasting::at(&self.dir, FILE), FILE, &b));
        let failed = self.failing.swap(written.is_err(), Ordering::SeqCst);
        if let Err(e) = &written
            && !failed
        {
            eprintln!("gruntas: {FILE} could not be written: {e}");
        }
        written
    }

    /// The message `text` of the update `update`, taken at `now`, about to
    /// be handed to the action: its id here. `Err` when it can't be kept: it
    /// is not here then, and must not be acted on.
    pub(crate) fn placing(&self, update: &str, message: i64, text: &str, quoted: Option<&str>, now: Timestamp) -> std::io::Result<String> {
        let ask = Ask { update: update.into(), message, text: text.into(), quoted: quoted.map(String::from), at: now.to_string(), nonce: gruntas_client::ring::nonce(), tries: 0, step: Step::Placing, taken: Some(Instant::now()), late: false };
        let nonce = ask.nonce.clone();
        if let Err(e) = self.change(|held| held.push(ask)) {
            self.held.lock().unwrap_or_else(|p| p.into_inner()).retain(|a| a.nonce != nonce);
            return Err(e);
        }
        Ok(nonce)
    }

    pub(crate) fn step(&self, nonce: &str, step: Step) -> std::io::Result<()> {
        self.change(|held| {
            if let Some(a) = held.iter_mut().find(|a| a.nonce == nonce) {
                a.step = step;
            }
        })
    }

    pub(crate) fn done(&self, nonce: &str) {
        let _ = self.change(|held| held.retain(|a| a.nonce != nonce));
    }

    /// The updates this daemon's desk is placing now: not yet the registry's
    /// to drop, as one may turn out to be the assistant's on another machine.
    pub(crate) fn being_placed(&self) -> Vec<String> {
        self.held.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|a| a.placing()).map(|a| a.update.clone()).collect()
    }

    /// The messages this daemon's desk is placing now, oldest first.
    pub(crate) fn in_hand(&self) -> Vec<Ask> {
        self.held.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|a| a.placing()).cloned().collect()
    }

    /// The messages this daemon's desk has been placing for `after`, each
    /// told of once.
    pub(crate) fn late(&self, after: Duration) -> Vec<Ask> {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        held.iter_mut().filter(|a| a.placing() && !a.late && a.taken.is_some_and(|t| t.elapsed() >= after)).map(|a| {
            a.late = true;
            a.clone()
        }).collect()
    }

    /// The oldest message for the `Asker`: none the desk is placing now, nor
    /// one asked after a message it began to place within `ORDER_WAIT`.
    fn next(&self) -> Option<Ask> {
        let held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        held.iter().take_while(|a| !a.placing() || a.taken.is_some_and(|t| t.elapsed() >= ORDER_WAIT)).find(|a| !a.placing()).cloned()
    }
}

/// The person's words `text`, short enough to quote on one line.
pub(crate) fn quote(text: &str) -> String {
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
                let _ = self.asks.step(&a.nonce, Step::Answered { text: text.clone() });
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
        let _ = self.asks.change(|held| held.iter_mut().filter(|x| x.nonce == a.nonce).for_each(|x| x.tries += 1));
        let ctx = Context::open(&self.dir);
        let request = ctx.request(now, &a.text, a.quoted.as_deref());
        let _ = link.send(&ChatSend::Typing);
        let take = || {
            // From here it may act: a restart never runs it again, so with
            // that not kept nothing starts, and nothing is counted.
            self.asks.step(&a.nonce, Step::Running).map_err(|_| UNSAVED.to_string())?;
            crate::assistant::chat::take(&self.dir, now, &self.tz).map_err(|used| used.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// OC03: a question asked after a message the desk is still placing
    /// waits for it a little, as that may be a question too, and is asked
    /// second if it is; it waits no longer than `ORDER_WAIT`.
    #[test]
    fn oc03_a_question_waits_a_little_for_the_message_before_it() {
        let dir = std::env::temp_dir().join(format!("gruntas-oc03-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let asks = Asks::none(&dir);
        let now = Timestamp::now();
        let ask = |n: i64| asks.placing(&format!("u{n}"), n, "why?", None, now).unwrap();
        let (first, second) = (ask(1), ask(2));
        asks.step(&second, Step::Waiting).unwrap();
        assert_eq!(asks.next(), None, "the first may be a question too");
        assert_eq!(asks.being_placed(), ["u1"]);
        // It is a start that takes its time: no longer waited for.
        let long_ago = Instant::now().checked_sub(ORDER_WAIT).unwrap();
        asks.held.lock().unwrap()[0].taken = Some(long_ago);
        assert_eq!(asks.next().map(|a| a.message), Some(2));
        // It was a question after all: first.
        asks.step(&first, Step::Waiting).unwrap();
        assert_eq!(asks.next().map(|a| a.message), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC04: a question not answered yet is kept past a reboot, which
    /// empties the runtime directory, and so is what became of it since.
    #[test]
    fn oc04_a_question_not_answered_yet_outlives_a_reboot() {
        let root = std::env::temp_dir().join(format!("gruntas-oc04-asks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, home) = (root.join("run"), root.join("home"));
        let boot = || {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            lasting::keep_in(&dir, &home).unwrap();
        };
        // One an older gruntas kept in the runtime directory is moved.
        std::fs::create_dir_all(&dir).unwrap();
        let asks = Asks::none(&dir);
        let first = asks.placing("u1", 1, "why?", None, Timestamp::now()).unwrap();
        asks.step(&first, Step::Waiting).unwrap();
        lasting::keep_in(&dir, &home).unwrap();
        for step in [Step::Waiting, Step::Running] {
            boot();
            let (asks, lost) = Asks::open(&dir);
            assert_eq!((asks.next().map(|a| (a.text, a.step)), lost), (Some(("why?".to_string(), step)), false));
            asks.step(&first, Step::Running).unwrap();
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
