//! The designated machine's side of the chat (the chat-first Telegram
//! spec, D11, D13, D17, D20, R-TC-5, R-TC-13): it tells the registry it
//! runs Gruntas, takes the person's free text, and posts Gruntas's reply.
//!
//! One `Desk::pass` a tick, on a thread of its own beside the assistant's
//! (`spawn`), so a chat message never waits for the schedule's look:
//!
//! - the designation flag (`AssistantFlag`, D17): announced as this machine
//!   is designated, withdrawn once it is not (`gruntas assistant off`, a
//!   `move`, a lapsed lease), kept in `chat-flag.json` so an `off` while
//!   the daemon was down is still withdrawn;
//! - each free text (a message that is no reply, or a reply to a message
//!   with no item, D2) judged against this machine's `remote` as a request
//!   to Gruntas (`ChatAct::admit`, `steer`), run at once with the last 24
//!   hours of the chat as context (`assistant::chat::Context`), "typing…"
//!   sent while it runs and "Working on it…" past `WORKING_AFTER`, then the
//!   reply sent labelled as Gruntas, or the one line saying why there is
//!   none (paused, capped, refused);
//! - any other update (a reply to a decision or a session, a button) is
//!   another slice's: left unacknowledged for it.
//!
//! How the registry carries updates to a machine and sends from it is
//! `Link`, which the registry's chat routes fill (the registry train);
//! until then `link` names none and `spawn` starts nothing.

use super::auto::Config;
use crate::assistant::chat::{Context, Who};
use gruntas_client::chat::{Act, AssistantFlag, ChatSend, ChatUpdate, Label};
use gruntas_client::host_command::HostAnswer;
use gruntas_client::remote::Remote;
use jiff::Timestamp;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How often a pass looks for the person's messages.
pub const TICK: Duration = Duration::from_secs(2);
/// How often "typing…" is sent again while a run works: Telegram shows it
/// for 5 seconds.
pub const TYPING_EVERY: Duration = Duration::from_secs(4);
/// How long a run may take before "Working on it…" is posted (D13).
pub const WORKING_AFTER: Duration = Duration::from_secs(10);
/// "Working on it…", as the spec words it.
pub const WORKING: &str = "Working on it…";

const FLAG: &str = "chat-flag.json";
/// How many answered updates' ids are remembered against a second delivery.
const REMEMBERED: usize = 256;

/// The registry's side of the chat, as a machine reads and writes it on
/// its own API key (D6).
pub trait Link: Sync {
    /// The updates held for this machine, oldest first, those not yet
    /// acknowledged.
    fn updates(&self) -> Result<Vec<ChatUpdate>, String>;
    /// `update` taken: the registry drops it (and its queued text).
    fn ack(&self, update: &str) -> Result<(), String>;
    fn send(&self, send: &ChatSend) -> Result<(), String>;
    /// The designation flag, announced or withdrawn (D17).
    fn flag(&self, flag: &AssistantFlag) -> Result<(), String>;
}

/// This machine, as a pass judges and answers with it.
pub trait Host: Sync {
    /// Whether this machine is Gruntas's now: designated, its lease running.
    fn designated(&self) -> bool;
    fn name(&self) -> String;
    /// The person's opaque account id the flag names (D17).
    fn account(&self) -> Option<String>;
    fn remote(&self) -> Remote;
    /// A request to Gruntas run at once with `text`, answered when it ends.
    /// `take` counts it against the day's chat requests once its run is
    /// sure to start (`assistant::chat::take`): a request refused before
    /// that (busy, paused, not designated) is not counted.
    /// `message` is the chat message's id, which every act of the run
    /// cites (D14).
    fn ask(&self, text: &str, message: i64, take: &super::assistant::Take<'_>) -> HostAnswer;
}

/// What a pass remembers.
pub struct Desk {
    dir: PathBuf,
    done: VecDeque<String>,
    tz: jiff::tz::TimeZone,
    typing_every: Duration,
    working_after: Duration,
}

impl Desk {
    /// For the daemon whose directory is `dir`.
    pub fn new(dir: PathBuf) -> Desk {
        Desk { dir, done: VecDeque::new(), tz: jiff::tz::TimeZone::system(), typing_every: TYPING_EVERY, working_after: WORKING_AFTER }
    }

    /// With other times than the spec's, and the day told in `tz`: for tests.
    pub fn paced(mut self, tz: jiff::tz::TimeZone, typing_every: Duration, working_after: Duration) -> Desk {
        (self.tz, self.typing_every, self.working_after) = (tz, typing_every, working_after);
        self
    }

    /// One pass at `now`: the flag, then each free text held for this
    /// machine, in order.
    pub fn pass(&mut self, link: &dyn Link, host: &dyn Host, now: Timestamp) {
        let on = host.designated();
        self.flag(link, host, on);
        if !on {
            return;
        }
        let Ok(updates) = link.updates() else { return };
        for u in updates {
            if u.check().is_err() {
                // Not shaped as the contract says: never acted on, and dropped.
                let _ = link.ack(&u.id);
                continue;
            }
            let Ok(chat) = u.act() else { continue };
            let Act::Ask { ref text, ref quoted } = chat.act else { continue };
            if self.done.contains(&u.id) {
                let _ = link.ack(&u.id);
                continue;
            }
            self.answer(link, host, now, text, quoted.as_deref(), &chat);
            let _ = link.ack(&u.id);
            self.done.push_back(u.id);
            if self.done.len() > REMEMBERED {
                self.done.pop_front();
            }
        }
    }

    /// `announced` kept in `chat-flag.json`: the flag sent when it differs
    /// from what the registry was last told, once it was sent.
    fn flag(&self, link: &dyn Link, host: &dyn Host, on: bool) {
        let told: Option<bool> = std::fs::read(self.dir.join(FLAG)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        // Never announced and not designated: nothing to withdraw.
        if told.unwrap_or(false) == on {
            return;
        }
        let Some(account) = host.account() else { return };
        if link.flag(&AssistantFlag { account, runs: on }).is_ok() {
            let _ = serde_json::to_vec(&on).map(|b| crate::daemon::registry::write_private(&self.dir, FLAG, &b));
        }
    }

    fn answer(&self, link: &dyn Link, host: &dyn Host, now: Timestamp, text: &str, quoted: Option<&str>, chat: &gruntas_client::chat::ChatAct) {
        let name = host.name();
        let say = |text: &str| {
            let label = Label { machine: name.clone(), project: None, session: None, kind: "Gruntas".into() };
            let _ = link.send(&ChatSend::Message { id: uuid(), label: Some(label), text: text.into(), buttons: Vec::new(), item: None, ring: None });
        };
        if let Err(refusal) = chat.admit(host.remote(), &name, true) {
            say(&refusal.to_string());
            return;
        }
        // The cap reached is said at once, with nothing started; counted
        // only once the run is sure to start (`Host::ask`'s `take`).
        if let Err(used) = crate::assistant::chat::left(&self.dir, now, &self.tz) {
            say(&used.to_string());
            return;
        }
        let ctx = Context::open(&self.dir);
        let request = ctx.request(now, text, quoted);
        let _ = link.send(&ChatSend::Typing);
        let take = || crate::assistant::chat::take(&self.dir, now, &self.tz).map_err(|used| used.to_string());
        let started = Instant::now();
        let message = chat.message;
        let reply = std::thread::scope(|s| {
            let (tx, rx) = mpsc::channel();
            s.spawn(move || {
                // A run that panics is a refusal, not the end of the chat's
                // thread, in a build that unwinds (tests, dev builds). A
                // release build aborts on a panic (`panic = "abort"`): the
                // daemon ends, and its supervisor starts it again.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host.ask(&request, message, &take)));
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
                            say(WORKING);
                        }
                        let _ = link.send(&ChatSend::Typing);
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break HostAnswer::refused("host_failed", "Gruntas's run stopped without an answer"),
                }
            }
        });
        let said = match reply {
            HostAnswer::Reply(r) => r.text,
            HostAnswer::Refused { message, .. } => message,
            _ => "Gruntas gave no answer.".into(),
        };
        ctx.record(now, Who::Person, text);
        ctx.record(now, Who::Gruntas, &said);
        say(&said);
    }
}

fn uuid() -> String {
    let h = gruntas_client::e2e::hex(&gruntas_client::e2e::random::<16>());
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The registry's chat link for this daemon: none until the registry
/// carries the chat (its train's routes), so none runs.
pub(crate) fn link(_c: &Config) -> Option<Box<dyn Link + Send>> {
    None
}

/// The chat thread, beside the assistant's, ending when `stop` is set.
pub(crate) fn spawn(c: std::sync::Arc<Config>, stop: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::atomic::Ordering;
    let Some(link) = link(&c) else { return };
    let Some(dir) = c.socket.parent().map(PathBuf::from) else { return };
    let _ = std::thread::Builder::new().name("gruntas-chat".into()).spawn(move || {
        let mut desk = Desk::new(dir);
        while !stop.load(Ordering::SeqCst) {
            if let Some(host) = Live::new(&c) {
                desk.pass(link.as_ref(), &host, Timestamp::now());
            }
            std::thread::sleep(TICK);
        }
    });
}

/// This daemon as the chat's host: the designation read again from the
/// registry each pass (`super::assistant::followed`).
struct Live<'a> {
    c: &'a Config,
    designated: bool,
    name: String,
    account: String,
}

impl<'a> Live<'a> {
    fn new(c: &'a Config) -> Option<Live<'a>> {
        let (record, me, person) = super::assistant::followed(c).ok()?;
        let designated = super::assistant::designated(&record, &me, Timestamp::now()).is_ok();
        let name = super::assistant::shown_name(&(c.announce.as_ref()?.keys)(false).ok()?.chain, &me.to_string());
        Some(Live { c, designated, name, account: person })
    }
}

impl Host for Live<'_> {
    fn designated(&self) -> bool {
        self.designated
    }
    fn name(&self) -> String {
        self.name.clone()
    }
    fn account(&self) -> Option<String> {
        Some(self.account.clone())
    }
    fn remote(&self) -> Remote {
        super::remote::level(&self.c.sessions)
    }
    fn ask(&self, text: &str, message: i64, take: &super::assistant::Take<'_>) -> HostAnswer {
        super::assistant::chat_request(self.c, text, message, take)
    }
}
