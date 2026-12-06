//! The chat (the chat-first Telegram spec), on both sides of it.
//!
//! **On the machine that owns the item** (D3, D8, D16, D18, R-TC-3,
//! R-TC-10): what a ring says in the chat, and a tap or a reply on it
//! answering its decision.
//!
//! *What a ring says* (`Spoken`, built where the ring is queued, kept in
//! its outbox entry until the registry takes it): the question and one
//! button per option for a decision marked reversible, one "Approve with
//! Face ID" button for one that is not; a rule's answer with the options
//! to override it; a permission prompt's tool and input with Deny, and
//! "Allow with Face ID" where `permissionPrompts` is `allow`; a failed
//! list's reason, a lost holder's list, a finished list's title, a waiting
//! session's last status, the brief and the wrap whole (split across
//! messages), a failed plan step's reason. `rings::flush` writes each as a
//! `ChatSend::Message` labelled "<machine> · <project> · <kind>" with the
//! ring's class, so the registry holds it to quiet hours, the budget and
//! the digest (D18); a registry without the chat's routes gets today's
//! content-free ring.
//!
//! *What a tap or a reply does* (`handle`): the update is read as
//! `ChatUpdate::act`, admitted by this machine's `remote` and the
//! decision's reversibility (`ChatAct::admit`), and answers the decision as
//! the person, `via: telegram`. The ring's message becomes "Answered: …"
//! with no buttons; a refusal, a decision no longer open and one already
//! answered are said in a message in words. An update that is not a decision
//! answer is not this part's: it is `Handled::Later`, and stays with the
//! registry.
//!
//! **On the designated machine** (D11, D13, D17, D20, R-TC-5, R-TC-13): it
//! tells the registry it runs Gruntas, takes the person's free text, and
//! posts Gruntas's reply.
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
//!   another part's (`handle`): left unacknowledged for it.
//!
//! How the registry carries updates to a machine and sends from it is
//! `Link`, which the registry's chat routes fill (the registry train);
//! until then `link` names none and `spawn` starts nothing.

use super::auto::Config;
use super::rings::{self, Ringer, Unsent};
use crate::assistant::chat::{Context, Who};
use crate::daemon::lists::Store;
use gruntas_client::chat::{self, Act, AssistantFlag, Button, ChatItem, ChatRefusal, ChatSend, ChatUpdate, Label};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{DecideRequest, HostAnswer};
use gruntas_client::lists::{self, Choice, Decision, DecisionState, Refusal};
use gruntas_client::permission;
use gruntas_client::remote::Remote;
use gruntas_client::ring::Class;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A ring's content, before it has a machine's label: what the message
/// says and shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spoken {
    /// The project's short name, if the ring is about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// What the message is: "Decision", "Permission", "List failed", …
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Btn>,
    /// What a reply or a press goes to; none for a message a reply to
    /// goes to Gruntas with (D8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ChatItem>,
}

/// A button as a ring's content names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Btn {
    /// One of a decision's options.
    Option { id: String, text: String },
    /// Deny a permission prompt.
    Deny,
    /// "Approve with Face ID": opens the Mini App on the ring's item.
    FaceId { text: String },
}

/// The project's short name: the last part of its origin, as the label
/// carries it.
pub fn project_name(project: &str) -> Option<String> {
    let last = project.rsplit('/').next().map(lists::clean).filter(|s| !s.is_empty())?;
    Some(cut(&last, chat::MAX_SHORT))
}

fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most { s.to_string() } else { s.chars().take(most - 1).chain(std::iter::once('…')).collect() }
}

fn body(s: &str) -> String {
    cut(&lists::clean(s), chat::MAX_BODY)
}

fn label_of(d: &Decision) -> String {
    d.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>().join(", ")
}

/// What an answer says in words: an option's label, or the person's own.
fn said(d: &Decision, choice: &Choice) -> String {
    match choice {
        Choice::Option(id) => d.options.iter().find(|o| o.id == *id).map_or_else(|| id.clone(), |o| o.label.clone()),
        Choice::Text(t) => t.clone(),
    }
}

fn option_buttons(d: &Decision) -> Vec<Btn> {
    d.options.iter().map(|o| Btn::Option { id: o.id.clone(), text: cut(&lists::clean(&o.label), chat::MAX_SHORT) }).collect()
}

/// A decision's ring (D8): the question; its options as buttons when it
/// is marked reversible, one Face ID button when it is not.
pub fn decision(d: &Decision) -> Spoken {
    let buttons = if d.reversible { option_buttons(d) } else { vec![Btn::FaceId { text: "Approve with Face ID".into() }] };
    let text = if d.reversible { body(&d.question) } else { body(&format!("{}\nOptions: {}", d.question, label_of(d))) };
    Spoken { project: project_name(&d.project), kind: "Decision".into(), text, buttons, item: Some(ChatItem::Decision { decision: d.id.clone() }) }
}

/// A rule's answer's ring: the answer, and the options to override it with.
pub fn rule_answer(d: &Decision) -> Spoken {
    let given = d.answer.as_ref().map_or_else(|| "an answer".to_string(), |a| said(d, &a.choice));
    let text = body(&format!("Answered under your rule: {given}.\n{}", d.question));
    Spoken { project: project_name(&d.project), kind: "Rule answer".into(), text, buttons: option_buttons(d), item: Some(ChatItem::Decision { decision: d.id.clone() }) }
}

/// A permission prompt's ring: the tool and its input; Deny, and Allow with
/// Face ID where this machine's `permissionPrompts` is `allow` and the
/// prompt is not deny-only.
pub fn permission_prompt(d: &Decision, allow: bool) -> Option<Spoken> {
    let p = d.permission.as_deref()?;
    let input = p.input.as_ref().map_or_else(|| "(input left out)".to_string(), |v| v.to_string());
    let mut buttons = vec![Btn::Deny];
    if allow && !p.deny_only {
        buttons.push(Btn::FaceId { text: "Allow with Face ID".into() });
    }
    Some(Spoken { project: project_name(&d.project), kind: "Permission".into(), text: body(&format!("{}: {input}", p.tool)), buttons, item: Some(ChatItem::Decision { decision: d.id.clone() }) })
}

/// A message with no buttons and no item.
pub fn plain(project: Option<String>, kind: &str, text: &str) -> Spoken {
    Spoken { project, kind: kind.into(), text: text.to_string(), buttons: Vec::new(), item: None }
}

/// What the machine's `Label` is for a ring's `Spoken`.
pub fn label(machine: &str, s: &Spoken) -> Label {
    Label { machine: machine.into(), project: s.project.clone(), session: None, kind: s.kind.clone() }
}

/// The id of the `part`th message of the ring with `nonce`: derived, so a
/// ring sent again after a failure names the messages it did the first time.
pub fn message_id(nonce: &str, part: usize) -> String {
    let n = format!("{}{:04x}", &nonce[..28.min(nonce.len())], part % 0x10000);
    format!("{}-{}-{}-{}-{}", &n[..8], &n[8..12], &n[12..16], &n[16..20], &n[20..32])
}

/// The messages that say `s` for the ring `nonce` of `class`, as machine
/// `machine`: the text split across messages at the limit (D8), buttons and
/// item on the first.
pub fn messages(machine: &str, class: Class, nonce: &str, s: &Spoken) -> Vec<ChatSend> {
    let parts = chat::split(&s.text);
    let parts = if parts.is_empty() { vec!["(nothing to say)".to_string()] } else { parts };
    parts
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let first = i == 0;
            let buttons = if first {
                s.buttons
                    .iter()
                    .map(|b| match b {
                        Btn::Option { id, text } => Button::Press { text: text.clone(), reference: chat::Press::Option(id.clone()).reference() },
                        Btn::Deny => Button::Press { text: "Deny".into(), reference: chat::Press::Deny.reference() },
                        Btn::FaceId { text } => Button::FaceId { text: text.clone(), nonce: nonce.to_string() },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            ChatSend::Message { id: message_id(nonce, i), label: Some(label(machine, s)), text, buttons, item: if first { s.item.clone() } else { None }, ring: Some(class) }
        })
        .collect()
}

/// This machine, as it takes a chat act.
pub struct Machine<'a> {
    /// The daemon's directory.
    pub dir: &'a Path,
    /// The session logs, `config.json` beside them.
    pub sessions: &'a Path,
    /// The machine's name, as a label and a refusal carry it.
    pub name: &'a str,
    /// The person, as the registry names them: whose answer it is.
    pub user: &'a str,
    pub device: &'a DeviceId,
}

/// What became of an update.
#[derive(Debug, PartialEq)]
pub enum Handled {
    /// Taken, whatever it came to: the registry may drop it.
    Done,
    /// Not this module's, or not sayable yet: the registry keeps it.
    Later,
}

/// `update` taken at `now`, answers sent through `to`.
pub fn handle(m: &Machine<'_>, update: &ChatUpdate, to: &dyn Ringer, now: Timestamp) -> Handled {
    let Ok(act) = update.check().and_then(|()| update.act()) else { return Handled::Done };
    let (decision, choice) = match &act.act {
        Act::Answer { decision, choice } => (decision.as_str(), Some(choice.clone())),
        Act::Deny { decision } => (decision.as_str(), None),
        _ => return Handled::Later,
    };
    let Ok(store) = Store::read(m.dir, now) else { return Handled::Later };
    let say = |text: String, buttons: Vec<Button>, project: Option<String>| -> Handled {
        let msg = ChatSend::Message { id: message_id(&gruntas_client::ring::nonce(), 0), label: Some(Label { machine: m.name.into(), project, session: None, kind: "Decision".into() }), text, buttons, item: None, ring: None };
        match to.chat(&msg) {
            Ok(()) | Err(Unsent::Final(_)) => Handled::Done,
            Err(_) => Handled::Later,
        }
    };
    let Some(d) = store.decision(decision) else { return say("This is no longer open.".into(), Vec::new(), None) };
    let project = project_name(&d.project);
    let choice = match choice {
        Some(c) => c,
        None if d.permission.is_some() => Choice::Option(permission::DENY.into()),
        None => return say("That isn't a permission prompt.".into(), Vec::new(), project),
    };
    if let Err(refusal) = act.admit(super::remote::level(m.sessions), m.name, d.reversible) {
        let faceid = match refusal {
            ChatRefusal::NeedsFaceId => rings::rung_for(m.dir, &d.id).into_iter().next().map(|r| Button::FaceId { text: "Approve with Face ID".into(), nonce: r.nonce }).into_iter().collect(),
            ChatRefusal::RemoteTooLow { .. } => Vec::new(),
        };
        return say(refusal.to_string(), faceid, project);
    }
    // The answer is the person's, by the chat: the message's id is in
    // host.log, as the answer's `via` has no room for it (D25).
    let request = DecideRequest { decision: d.id.clone(), choice: choice.clone(), origin: chat::ChatAct::origin(), approval: None };
    let user = m.user;
    eprintln!("gruntas: chat message {} answered decision {} on this machine", act.message, d.id);
    match super::lists::answer_with(m.dir, m.sessions, user, &m.device.to_string(), &request, now, None, |_| Ok(())) {
        Ok(Ok(done)) => {
            let words = chat::answered(&said(&done, &choice));
            let rung = rings::rung_for(m.dir, &done.id);
            let _ = rings::withdraw(m.dir, &rung.iter().map(|r| r.nonce.clone()).collect::<Vec<_>>());
            for r in rung {
                let Some(said) = r.said else { continue };
                let edit = ChatSend::Edit { of: message_id(&r.nonce, 0), label: Some(Label { machine: m.name.into(), project: said.project, session: None, kind: said.kind }), text: words.clone(), buttons: Vec::new() };
                // Best effort: a ring never sent (it went content-free, or
                // was withdrawn above) has no message to edit, and one the
                // registry could not take just now keeps its buttons; a tap
                // on them says it was answered.
                let _ = to.chat(&edit);
            }
            Handled::Done
        }
        Ok(Err(Refusal::AlreadyAnswered { .. })) => say("This was already answered.".into(), Vec::new(), project),
        Ok(Err(Refusal::UnknownDecision(_))) => say("This is no longer open.".into(), Vec::new(), project),
        Ok(Err(r)) if d.state != DecisionState::Open => say(format!("This was already answered. ({r})"), Vec::new(), project),
        Ok(Err(r)) => say(r.to_string(), Vec::new(), project),
        Err(_) => Handled::Later,
    }
}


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
