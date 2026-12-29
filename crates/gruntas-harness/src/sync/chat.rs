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
//! session's last status, the brief in short (`brief_chat`), the wrap whole
//! (split across messages), a failed plan step's reason. `rings::flush`
//! writes each as a `ChatSend::Message` labelled "<machine> · <project> ·
//! <kind>" with the ring's class, so the registry holds it to quiet hours,
//! the budget and the digest (D18); a registry without the chat's routes
//! gets today's content-free ring.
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
//!   to Gruntas (`ChatAct::admit`, `steer`), then dealt with at once: a
//!   question about how work is going answered from what the daemon knows,
//!   with no model (`chat_progress`), work placed by the rules, and
//!   anything else left for the assistant (`chat_asks::Asker`), which
//!   answers on a thread of its own, one at a time, in order: a stop, a
//!   message or new work typed while it runs waits for nothing. Nor does
//!   it wait for work that is slow to start (`Placing`): the desk goes on
//!   after `PLACING_WAIT`, and the start says its line when it has, or once,
//!   past `WORKING_AFTER`, that it is still starting. What is typed after it
//!   still means it (`direction::routing`, "Requests at once"). A run has
//!   the last 24 hours of the chat as context
//!   (`assistant::chat::Context`), "typing…" sent while it runs and
//!   "Working on it…" past `WORKING_AFTER`, then the reply sent labelled as
//!   Gruntas, or the one line saying why there is none (paused, capped,
//!   refused, out of time);
//! - any other update (a tap or a reply on a decision, a reply to a
//!   session, a Stop) goes to the slice that owns its item, on every
//!   machine: `handle` above, `follow::reply`, `interrupt` (`Live::item`).
//!
//! **Rules first** (the Direction spec, D5, D16, R-DIR-14): free text goes
//! to the action first (`Host::direct`), on the assistant's machine and on
//! any machine that routes chats (`Host::routes_chats`, which the machine
//! enforces itself, whatever the registry hands it). A placed sentence gets
//! its route line; a press or a reply on one, and a yes or a no typed for a
//! start just asked about, go to it (`chat_route`). Only unplaced text goes
//! to the assistant: run here on
//! its machine, or, on another, left with the registry for it, the chat
//! told once that it waits. A machine that routes chats says so to the
//! registry (`RoutesChatsFlag`, kept in `chat-routes-flag.json`); the
//! assistant's machine keeps the pinned count (`chat_route::pin`).
//!
//! **The transport** (TC08). The registry carries the chat on the machine's
//! own API key (`Link`, `Registry`: `gruntas_api`'s chat calls). The chat
//! thread (`spawn`) is the one reader of this machine's updates: every
//! `TICK` while the chat is in use, `IDLE` once it is quiet, backing off to
//! `BACKOFF_MOST` while the registry can't be read, so a slow or down
//! registry never holds up the daemon's other loops. An update is
//! acknowledged once taken, whatever it came to, after it is remembered in
//! `TAKEN`, so none is taken twice, across a restart too; one not taken
//! (left for the designated machine, or a store that can't be read now)
//! waits with the registry. Free text is kept until it is dealt with
//! (`chat_asks`), so a restart loses none. Everything said goes through one
//! outbox (`follow::say`, `follow::flush`), in order, kept through a
//! registry that is down; only "typing…" is sent as it happens. Nothing here logs
//! what the person or an agent wrote.

use super::auto::Config;
use super::chat_asks::{Asker, Asks, Step};
use super::chat_progress::{self, Work};
use super::rings::{self, Ringer, Unsent};
use crate::assistant::chat::{Context, Who};
use crate::daemon::lists::Store;
use gruntas_client::chat::{self, Act, AssistantFlag, Button, ChatItem, ChatRefusal, ChatSend, ChatUpdate, Label};
use gruntas_client::direction::hooks::HeldSession;
use gruntas_client::direction::telegram::Counts;
use gruntas_client::direction::{Origin, RoutesChatsFlag, SessionState};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{DecideRequest, HostAnswer};
use gruntas_client::lists::{self, Choice, Decision, DecisionState, Refusal};
use gruntas_client::permission;
use gruntas_client::remote::Remote;
use gruntas_client::ring::Class;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
    /// Sent in answer to the person (a card Gruntas showed again), not as a
    /// ring: never silent, never counted against the ring budget (D18, D20).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer: bool,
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

/// Lines, each cleaned on its own, kept on lines of their own: a card reads
/// as its question, its context and its note, not one run-on line.
fn lines(ls: &[String]) -> String {
    cut(&ls.iter().map(|l| lists::clean(l)).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n"), chat::MAX_BODY)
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

/// The mark on the button of the option the agent recommends.
pub const RECOMMENDED: &str = " ★";

fn option_buttons(d: &Decision) -> Vec<Btn> {
    let recommended = d.recommendation.as_ref().map(|r| r.option.as_str());
    d.options
        .iter()
        .map(|o| {
            let mark = if recommended == Some(o.id.as_str()) { RECOMMENDED } else { "" };
            let room = chat::MAX_SHORT - mark.chars().count();
            Btn::Option { id: o.id.clone(), text: format!("{}{mark}", cut(&lists::clean(&o.label), room)) }
        })
        .collect()
}

/// The longest line of a decision's context shown on its card.
const CONTEXT_LINE: usize = 160;

/// A card's one line of context: the first sentence of what the agent said,
/// on one line, cut short; none when it said nothing.
fn context_line(d: &Decision) -> Option<String> {
    let c = lists::clean(d.context.as_deref()?);
    let line = c.lines().map(str::trim).find(|l| !l.is_empty())?;
    let first = line.find(". ").map_or(line, |i| &line[..=i]);
    Some(cut(first, CONTEXT_LINE))
}

/// A decision's card (D8): the question, bold; one line of context; its
/// options as buttons, the recommended one marked ★, when it is marked
/// reversible, and one Face ID button when it is not. Bold is the relay's
/// to draw (`**`), as Telegram's own formatting.
///
/// A held tool call (`questions::call_no`) is a permission prompt's card:
/// Deny by a tap, Allow with Face ID (R-DIR-14).
pub fn decision(d: &Decision) -> Spoken {
    let call = super::questions::call_no(d).is_some();
    let buttons = match (d.reversible, call) {
        (true, _) => option_buttons(d),
        (false, true) => vec![Btn::Deny, Btn::FaceId { text: "Allow with Face ID".into() }],
        (false, false) => vec![Btn::FaceId { text: "Approve with Face ID".into() }],
    };
    let mut card = vec![format!("**{}**", lists::clean(&d.question).replace("**", ""))];
    card.extend(context_line(d).filter(|c| *c != lists::clean(&d.question)));
    if call {
        card.push("Allow takes Face ID; Deny is a tap.".into());
    } else if !d.reversible {
        card.push(format!("Can't be undone, so it takes Face ID. Options: {}.", label_of(d)));
    }
    Spoken { project: project_name(&d.project), kind: "Decision".into(), text: lines(&card), buttons, item: Some(ChatItem::Decision { decision: d.id.clone() }), answer: false }
}

/// A rule's answer's ring: the answer, and the options to override it with.
pub fn rule_answer(d: &Decision) -> Spoken {
    let given = d.answer.as_ref().map_or_else(|| "an answer".to_string(), |a| said(d, &a.choice));
    let text = body(&format!("Answered under your rule: {given}.\n{}", d.question));
    Spoken { project: project_name(&d.project), kind: "Rule answer".into(), text, buttons: option_buttons(d), item: Some(ChatItem::Decision { decision: d.id.clone() }), answer: false }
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
    Some(Spoken { project: project_name(&d.project), kind: "Permission".into(), text: body(&format!("{}: {input}", p.tool)), buttons, item: Some(ChatItem::Decision { decision: d.id.clone() }), answer: false })
}

/// A message with no buttons and no item.
pub fn plain(project: Option<String>, kind: &str, text: &str) -> Spoken {
    Spoken { project, kind: kind.into(), text: text.to_string(), buttons: Vec::new(), item: None, answer: false }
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
            ChatSend::Message { id: message_id(nonce, i), label: Some(label(machine, s)), text, buttons, item: if first { s.item.clone() } else { None }, ring: (!s.answer).then_some(class) }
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
        // A held call's Deny is its No (R-DIR-14).
        None => match super::questions::call_no(d) {
            Some(no) => no,
            None => return say("That isn't a permission prompt.".into(), Vec::new(), project),
        },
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


/// How often a pass looks for the person's updates while the chat is in use.
pub const TICK: Duration = Duration::from_secs(2);
/// How often it looks once the chat has been quiet for `QUIET_AFTER`.
pub const IDLE: Duration = Duration::from_secs(6);
/// How long after the last update the chat counts as in use.
const QUIET_AFTER: Duration = Duration::from_secs(5 * 60);
/// The longest wait between looks while the registry can't be read.
pub const BACKOFF_MOST: Duration = Duration::from_secs(60);
/// How often "typing…" is sent again while a run works: Telegram shows it
/// for 5 seconds.
pub const TYPING_EVERY: Duration = Duration::from_secs(4);
/// How long a run may take before "Working on it…" is posted (D13).
pub const WORKING_AFTER: Duration = Duration::from_secs(10);
/// "Working on it…", as the spec words it.
pub const WORKING: &str = "Working on it…";

const FLAG: &str = "chat-flag.json";
/// What the registry was last told of this machine routing chats (D16).
const ROUTES_FLAG: &str = "chat-routes-flag.json";
/// How long a registry with no route for that flag is left before it is
/// asked again.
const ROUTES_AGAIN: Duration = Duration::from_secs(60 * 60);
/// The updates this machine took, kept against a second delivery, a
/// restart between taking one and acknowledging it included.
pub const TAKEN: &str = "chat-taken.json";
/// How long a taken update is remembered: past the registry's 24 hours.
const TAKEN_KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(48);
/// The most taken updates remembered; past it the oldest go.
const MOST_TAKEN: usize = 2000;
/// Held while `TAKEN` is read and written again.
static TAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The registry's side of the chat, as a machine reads and writes it on
/// its own API key (D6).
pub trait Link: Sync {
    /// The updates held for this machine, oldest first, those not yet
    /// acknowledged.
    fn updates(&self) -> Result<Vec<ChatUpdate>, String>;
    /// `update` taken: the registry drops it (and its queued text).
    ///
    /// Free text is never acknowledged while it waits for the assistant: a
    /// machine that is not the assistant's leaves unplaced text with the
    /// registry, having told the chat once that it waits (D16). The
    /// registry's half (U12) hands such an update to the assistant's
    /// machine when it returns, within the time it holds updates.
    fn ack(&self, update: &str) -> Result<(), String>;
    /// One message for the chat: `Later` when it is worth trying again (a
    /// 5xx, the network), `Final` when the registry refused it as malformed.
    fn send(&self, send: &ChatSend) -> Result<(), Unsent>;
    /// The designation flag, announced or withdrawn (D17).
    fn flag(&self, flag: &AssistantFlag) -> Result<(), String>;
    /// This machine's word that it routes chats, or no longer does
    /// (Direction D16). None by a registry that has no such route.
    fn routes(&self, _flag: &RoutesChatsFlag) -> Result<(), String> {
        Err("no_such_endpoint".into())
    }
}

/// The action, as a thread of its own calls it (`Host::action`).
pub type Action = dyn Fn(gruntas_client::direction::Request) -> gruntas_client::direction::Decision + Send + Sync;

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
    /// A chat act on one of this machine's items, `update` (a tap or a
    /// reply on a decision, a reply to a session, a Stop): taken by the
    /// slice that owns it, or left with the registry. None is taken by a
    /// host that has no items.
    fn item(&self, _update: &ChatUpdate, _now: Timestamp) -> Handled {
        Handled::Later
    }
    /// Whether this machine routes the person's chats (Direction D16): it
    /// accepts work, and the person did not turn routing off. A machine
    /// that does not takes no free text unless it is the assistant's,
    /// whatever the registry hands it.
    fn routes_chats(&self) -> bool {
        false
    }
    /// The action (Direction D1), handed a chat's request. `Unplaced` from
    /// a host with no action installed: the text is the assistant's, as
    /// before the action.
    fn direct(&self, _request: gruntas_client::direction::Request) -> gruntas_client::direction::Decision {
        gruntas_client::direction::Decision::Unplaced
    }
    /// `direct`, to be called on a thread of its own: a start waits for its
    /// clone, its turn or another machine, with no bound, and the desk waits
    /// for none of them. None from a host whose `direct` answers at once,
    /// which the desk calls itself.
    fn action(&self) -> Option<Arc<Action>> {
        None
    }
    /// The assistant's machine, by its name, when it is known: what
    /// unplaced text off it waits for.
    fn assistant_machine(&self) -> Option<String> {
        None
    }
    /// The person's held sessions on every machine, for the pinned count
    /// (D17); none while they can't be read.
    fn sessions(&self) -> Option<Vec<HeldSession>> {
        None
    }
    /// `sessions`, within seconds: this machine's alone when the others'
    /// can't be read in that time.
    fn sessions_now(&self) -> Option<Vec<HeldSession>> {
        self.sessions()
    }
    /// Whether a session on another of the person's machines waits on them,
    /// within seconds; None when that can't be told.
    fn asked_elsewhere(&self) -> Option<bool> {
        // Another machine's is held here with no worktree (`held_announced`).
        Some(self.sessions()?.iter().any(|h| h.state == SessionState::Waiting && h.worktree.is_empty()))
    }
    /// What each of `held`'s work came to, as this machine can tell within
    /// seconds.
    fn work(&self, held: &[HeldSession]) -> Vec<Work> {
        vec![Work::default(); held.len()]
    }
}

/// Which updates a desk takes: the daemon runs one desk for the items and
/// one for Gruntas, so placing a typed message never holds up a tap, a reply
/// or a Stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// Every update, the assistant's questions answered in the same pass (a
    /// test's desk).
    All,
    /// Taps, replies and Stops on this machine's items.
    Items,
    /// Free text for Gruntas, and the designation flag.
    Gruntas,
}

/// What a pass remembers.
pub struct Desk {
    dir: PathBuf,
    takes: Takes,
    tz: jiff::tz::TimeZone,
    typing_every: Duration,
    working_after: Duration,
    /// When an update last came.
    last: Option<Instant>,
    /// The registry's failures to be read in a row, and the last said.
    failures: u32,
    said: Option<String>,
    /// Unplaced free text left for the assistant on another machine, the
    /// chat told it waits (D16): not routed, nor said, again; kept on disk
    /// too (`chat_route::WAITING`), and here when that can't be written.
    waiting: Arc<Mutex<HashSet<String>>>,
    /// When a registry last answered that it has no route for routing
    /// chats' flag: asked again no sooner than `ROUTES_AGAIN` after.
    routeless: Option<Instant>,
    /// The typed messages not yet dealt with, shared with its `Asker`.
    asks: Arc<Asks>,
    /// Whether the messages a daemon before this one left did not read, and
    /// the chat is still to be told.
    lost: bool,
    /// Whether a message was placed since the last pass said what waited to
    /// be said: its line waits for nothing (`take_placed`).
    placed: Arc<AtomicBool>,
    /// Whether this pass left a typed message with the registry to try
    /// again: what is acted on after it waits too, as "stop it" is about
    /// what was typed before it.
    put_off: bool,
}

/// How long one pass waits for the action to place what was typed, all of
/// its messages together, before it goes on to the next: long enough that
/// what is quick to place is placed in the order it was typed.
const PLACING_WAIT: Duration = Duration::from_secs(1);
/// The least it waits for each, once `PLACING_WAIT` is used.
const PLACING_LEAST: Duration = Duration::from_millis(200);
/// How long it waits, past either, for a message to reach the action at
/// all: on a machine too busy to start its thread sooner, the next one must
/// not get there first.
const HANDED_WAIT: Duration = Duration::from_secs(5);

/// One typed message on its way through the action, whichever thread that
/// is on: kept as `Step::Placing` until it is dealt with.
struct Placing {
    dir: PathBuf,
    asks: Arc<Asks>,
    waiting: Arc<Mutex<HashSet<String>>>,
    /// The update it came in, and its id among `asks`.
    update: String,
    ask: String,
    text: String,
    message: i64,
    /// When it was typed, for a yes or a no that may answer the start asked
    /// about (`chat_route::word`); none for anything else.
    word: Option<Timestamp>,
    /// Whether the assistant is this machine's; else the machine it is on,
    /// by name.
    on: bool,
    assistant: Option<String>,
    placed: Arc<AtomicBool>,
}

impl Placing {
    /// Handed to the action (`direct`), and what it leaves unplaced left
    /// for the assistant. Whether the registry may drop it: not when it is
    /// the assistant's on another machine.
    fn run(self, direct: super::chat_route::Direct<'_>, now: Timestamp) -> bool {
        // A yes or a no for the start just asked about. Like a press, it acts
        // at most once, whether or not its line could be kept.
        if let Some(at) = self.word
            && super::chat_route::word(&self.dir, &self.text, at, direct, now).is_some()
        {
            self.asks.done(&self.ask);
            self.placed.store(true, Ordering::SeqCst);
            return true;
        }
        // Rules first (D5). An error once the action was handed the text is
        // not unplaced: it may have acted.
        let unplaced = super::chat_route::take(&self.dir, &self.text, self.message, direct, now).unwrap_or(false);
        if unplaced && self.on {
            // Not kept, it is still asked by this daemon; one after it says
            // it was cut short.
            let _ = self.asks.step(&self.ask, Step::Waiting);
        } else if unplaced {
            // Off the assistant's machine, unplaced text stays with the
            // registry, which hands it to the assistant's machine
            // (`Link::ack`), and the chat is told once that it waits (D16).
            // It is taken no longer only once it is known to wait, and is
            // being placed until then: the desk, on its own thread, never
            // finds it neither.
            if self.waiting.lock().unwrap_or_else(|p| p.into_inner()).insert(self.update.clone()) {
                let _ = super::chat_route::waiting(&self.dir, self.assistant.as_deref(), now);
            }
            let _ = super::chat_route::wait(&self.dir, &self.update, now);
            Taken::load(&self.dir, now).remove(&self.dir, &self.update, now);
            self.asks.done(&self.ask);
        } else {
            self.asks.done(&self.ask);
        }
        self.placed.store(true, Ordering::SeqCst);
        !unplaced || self.on
    }
}

impl Desk {
    /// For the daemon whose directory is `dir`.
    pub fn new(dir: PathBuf) -> Desk {
        Desk::taking(dir, Takes::All)
    }

    /// For the daemon whose directory is `dir`, taking only what `takes` says.
    pub fn taking(dir: PathBuf, takes: Takes) -> Desk {
        // The items' desk takes no typed text, and leaves its record alone.
        let (asks, lost) = if takes == Takes::Items { (Asks::none(&dir), false) } else { Asks::open(&dir) };
        Desk { asks: Arc::new(asks), lost, placed: Arc::default(), dir, takes, tz: jiff::tz::TimeZone::system(), typing_every: TYPING_EVERY, working_after: WORKING_AFTER, last: None, failures: 0, said: None, waiting: Default::default(), routeless: None, put_off: false }
    }

    /// With other times than the spec's, and the day told in `tz`: for tests.
    pub fn paced(mut self, tz: jiff::tz::TimeZone, typing_every: Duration, working_after: Duration) -> Desk {
        (self.tz, self.typing_every, self.working_after) = (tz, typing_every, working_after);
        self
    }

    /// What answers the questions this desk leaves the assistant.
    pub fn asker(&self) -> Asker {
        Asker { asks: self.asks.clone(), dir: self.dir.clone(), tz: self.tz.clone(), typing_every: self.typing_every, working_after: self.working_after }
    }

    /// One pass at `now`: the flag, then each update held for this machine,
    /// in order, given to the part that owns it: free text to Gruntas when
    /// this machine is designated (left for the one that is when it is
    /// not), anything on an item to `Host::item`, each at the time it is
    /// taken. One taken is remembered (`TAKEN`) before it is acknowledged,
    /// so a second delivery, after a restart too, is only acknowledged; free
    /// text is kept with how far it got (`chat_asks`), so a restart neither
    /// loses it nor runs it twice. Then what waits to be said is sent. A
    /// registry that can't be read loses nothing: the updates wait there,
    /// and the next look comes later (`wait`).
    pub fn pass(&mut self, link: &dyn Link, host: &dyn Host, now: Timestamp) {
        let started = Instant::now();
        let at = |now: Timestamp| now + jiff::SignedDuration::try_from(started.elapsed()).unwrap_or_default();
        let on = self.takes != Takes::Items && host.designated();
        // The machine enforces its own setting (D16), whatever the registry
        // hands it.
        let routing = self.takes != Takes::Items && host.routes_chats();
        if self.takes != Takes::Items {
            self.flag(link, host, on);
            self.routes_flag(link, host, routing);
        }
        if std::mem::take(&mut self.lost) {
            let _ = super::follow::say(&self.dir, ChatSend::Message { id: uuid(), label: None, text: super::chat_asks::LOST.into(), buttons: Vec::new(), item: None, ring: None }, now);
        }
        let updates = match link.updates() {
            Ok(u) => u,
            Err(e) => {
                self.failures = self.failures.saturating_add(1);
                // A registry without the chat's routes is not worth a line.
                let routeless = matches!(e.as_str(), "no_such_endpoint" | "not_found" | "http_404" | "http_405" | "http_501");
                if self.said.replace(e.clone()).as_ref() != Some(&e) && !routeless {
                    eprintln!("gruntas: this machine could not read your chat: {e}; it tries again shortly");
                }
                let _ = self.flush(link, now);
                return;
            }
        };
        (self.failures, self.said) = (0, None);
        let mut took = false;
        self.put_off = false;
        let placing_until = Instant::now() + PLACING_WAIT;
        // Read before `TAKEN`: a message placed in between is taken there,
        // or known to wait (`Placing::run`).
        let being_placed = self.asks.being_placed();
        let mut taken = Taken::load(&self.dir, now);
        for u in updates {
            // The registry names an update by a UUID: one it doesn't is
            // never acted on, acknowledged or kept.
            if !gruntas_client::host_command::session_id_shaped(&u.id) {
                continue;
            }
            // Typed text is Gruntas's desk's alone, to acknowledge too: the
            // action may still have it, and leave it to another machine.
            if self.takes == Takes::Items && matches!(u.act(), Ok(chat::ChatAct { act: Act::Ask { .. }, .. })) {
                continue;
            }
            if being_placed.contains(&u.id) {
                continue;
            }
            if taken.has(&u.id) {
                let _ = link.ack(&u.id);
                continue;
            }
            let now = at(now);
            // A press or a reply on a route line (R-DIR-14): the items'
            // desk's, as any tap is.
            if u.check().is_ok() && super::chat_route::ours(&self.dir, &u, now) {
                if self.takes == Takes::Gruntas {
                    continue;
                }
                // At most once, as free text: taken before it acts, and
                // acknowledged whether or not what it says could be kept,
                // so a failure to write the line never runs it again.
                taken.add(&self.dir, &u.id, now);
                let _ = self.on_line(host, &u, now);
                let _ = link.ack(&u.id);
                took = true;
                continue;
            }
            let handled = match u.check().and_then(|()| u.act()) {
                // Not shaped as the contract says, or a press that acts on
                // nothing: never acted on, and dropped.
                Err(_) => Handled::Done,
                Ok(chat) => match &chat.act {
                    Act::Ask { .. } if !(on || routing) || (!on && (self.waiting.lock().unwrap_or_else(|p| p.into_inner()).contains(&u.id) || super::chat_route::waits(&self.dir, &u.id, now))) => Handled::Later,
                    Act::Ask { text, quoted } => {
                        took |= self.free_text(link, host, &mut taken, &u, &chat, text, quoted.as_deref(), on, placing_until, now);
                        continue;
                    }
                    _ if self.takes == Takes::Gruntas => Handled::Later,
                    _ => host.item(&u, now),
                },
            };
            if handled == Handled::Done {
                taken.add(&self.dir, &u.id, now);
                let _ = link.ack(&u.id);
                took = true;
            }
        }
        // In use while this desk takes something; one left for the other
        // desk or for later keeps no desk looking often.
        if took {
            self.last = Some(Instant::now());
        }
        // The person's sessions: for the pinned count, and for work of this
        // chat's that another machine runs, whose end only that one says.
        let held = if on || (self.takes != Takes::Items && super::chat_route::any_live(&self.dir, now)) { host.sessions() } else { None };
        if let Some(held) = &held {
            let _ = super::chat_route::ended_elsewhere(&self.dir, held, now);
        }
        // The pinned count, on the assistant's machine only (D17): one pin.
        if on && let Some(held) = held {
            let _ = super::chat_route::pin(&self.dir, Counts::of(&held), now);
        } else if self.takes != Takes::Items && !on {
            let _ = super::chat_route::unpin(&self.dir, now);
        }
        self.still_placing(host, at(now));
        // One placed from here on is said by the next pass, at once.
        self.placed.store(false, Ordering::SeqCst);
        let _ = self.flush(link, at(now));
        if self.takes == Takes::All {
            self.asker().pass(link, host, at(now));
        }
    }

    /// Free text `text` in the update `u`, at `now`: taken at most once,
    /// and never waited for. How work is going is answered here; the rest is
    /// handed to the action first, and only what it leaves unplaced is the
    /// assistant's (D5, D16), left for the `Asker`. The action is waited for
    /// until `until`, and no less than `PLACING_LEAST`; past that it goes on
    /// by itself (`Placing`), and a later pass acknowledges the message.
    /// Whether it was taken.
    #[allow(clippy::too_many_arguments)]
    fn free_text(&mut self, link: &dyn Link, host: &dyn Host, taken: &mut Taken, u: &ChatUpdate, chat: &chat::ChatAct, text: &str, quoted: Option<&str>, on: bool, until: Instant, now: Timestamp) -> bool {
        let id = u.id.as_str();
        let known = match chat.admit(host.remote(), &host.name(), true) {
            Err(refusal) => Some((refusal.to_string(), on.then(|| Label { machine: host.name(), project: None, session: None, kind: "Gruntas".into() }))),
            Ok(()) => self.progress(host, text, quoted, now).map(|t| (t, None)),
        };
        if let Some((words, label)) = known {
            // Said before it is taken: cut short between the two, it is said
            // again under the same ids, which the registry shows once, and
            // nothing acted.
            let nonce = gruntas_client::e2e::hex(&sha2::Sha256::digest(id.as_bytes())[..16]);
            for (i, part) in chat::split(&words).into_iter().enumerate() {
                let _ = super::follow::say(&self.dir, ChatSend::Message { id: message_id(&nonce, i), label: label.clone(), text: part, buttons: Vec::new(), item: None, ring: None }, now);
            }
            taken.add(&self.dir, id, now);
            let _ = self.flush(link, now);
            let _ = link.ack(id);
            return true;
        }
        // Kept, then taken, then acted on: at most once, and not lost if
        // the daemon ends in between (`chat_asks`). One that can't be kept,
        // or taken, is not acted on: it stays with the registry, and the
        // next pass tries again.
        if std::mem::replace(&mut self.put_off, true) {
            return false;
        }
        let Ok(ask) = self.asks.placing(id, chat.message, text, quoted, now) else { return false };
        if !taken.add(&self.dir, id, now) {
            self.asks.done(&ask);
            return false;
        }
        let assistant = if on { None } else { host.assistant_machine() };
        let placing = Placing { dir: self.dir.clone(), asks: self.asks.clone(), waiting: self.waiting.clone(), update: id.into(), ask: ask.clone(), text: text.into(), message: chat.message, word: typed_word(host, u), on, assistant, placed: self.placed.clone() };
        let done = match host.action() {
            Some(action) => {
                let (hand, handed) = mpsc::channel();
                let begun = by(move || {
                    let direct = move |r| {
                        let _ = hand.send(());
                        action(r)
                    };
                    placing.run(&direct, now)
                });
                match begun {
                    Ok(done) => {
                        // Done without it, the sender is gone, and this too.
                        let _ = handed.recv_timeout(HANDED_WAIT);
                        done(until.max(Instant::now() + PLACING_LEAST))
                    }
                    // Nothing has it: left with the registry, as one that
                    // could not be kept, and tried again by the next pass.
                    Err(e) => {
                        eprintln!("gruntas: a chat message waits, as this machine could not start a thread for it: {e}");
                        taken.remove(&self.dir, id, now);
                        self.asks.done(&ask);
                        return false;
                    }
                }
            }
            None => Some(placing.run(&|r| host.direct(r), now)),
        };
        self.put_off = false;
        match done {
            Some(true) => drop(link.ack(id)),
            Some(false) => return false,
            // Still being placed: its line comes when it is.
            None => drop(link.send(&ChatSend::Typing)),
        }
        true
    }

    /// Each message placed for longer than `working_after` said once to be
    /// still on its way: as a start when its session is held already, which
    /// is known by the message it was asked in.
    fn still_placing(&self, host: &dyn Host, now: Timestamp) {
        let late = self.asks.late(self.working_after);
        if late.is_empty() {
            return;
        }
        let held = host.sessions_now().unwrap_or_default();
        for a in late {
            let what = held.iter().find(|h| begun_by(h, a.message) && h.state != SessionState::Ended).map_or_else(|| format!("Still working on \"{}\"", super::chat_asks::quote(&a.text)), |h| format!("Still starting \"{}\" in {}", lists::clean(&h.title), lists::clean(&h.project)));
            let text = format!("{what}: it is taking longer than usual. You'll hear here once it is done, or if it can't be");
            let _ = super::follow::say(&self.dir, ChatSend::Message { id: uuid(), label: None, text, buttons: Vec::new(), item: None, ring: None }, now);
        }
    }

    /// The answer to `text` when it asks how work is going and what the
    /// daemon knows can say (`chat_progress`), kept as part of the chat for
    /// the assistant's next answer. "Is it done?" in reply to a message
    /// (`quoted`) is about what that one says: the assistant's.
    fn progress(&self, host: &dyn Host, text: &str, quoted: Option<&str>, now: Timestamp) -> Option<String> {
        let asked = chat_progress::asks(text).filter(|a| quoted.is_none() || !a.general())?;
        // Those with no session here yet: sent to another machine, which
        // has not said it holds it. Read first: one done in between is held.
        let mut placed = self.asks.in_hand();
        let now_held = host.sessions_now()?;
        placed.retain(|a| asked.general() && !now_held.iter().any(|h| begun_by(h, a.message)));
        let placed: Vec<String> = placed.iter().map(|a| super::chat_asks::quote(&a.text)).collect();
        let all = now_held.into_iter().map(|h| {
            let line = super::chat_route::asked_at(&self.dir, &h, now);
            chat_progress::Told::of(h, line)
        });
        let (held, elsewhere) = chat_progress::relevant(&asked, all.collect(), now)?;
        let mut work = host.work(&held);
        work.resize(held.len(), Work::default());
        for (h, w) in held.iter().zip(&mut work) {
            let (changed, pr) = super::chat_route::ended_with(&self.dir, &h.session, now);
            if changed {
                w.changed = Some(true);
            }
            w.pr = pr.or(w.pr.take());
        }
        let said = chat_progress::said(&held, &work, &placed, elsewhere, now);
        let ctx = Context::open(&self.dir);
        ctx.record(now, Who::Person, text);
        ctx.record(now, Who::Gruntas, &said);
        Some(said)
    }

    /// A press or a reply on a route line, at `now`: held to this machine's
    /// `remote` as a request to the assistant is (a press may start work)
    /// and to whether it routes chats, then taken by the line
    /// (`chat_route::press`).
    fn on_line(&self, host: &dyn Host, u: &ChatUpdate, now: Timestamp) -> Handled {
        let asked = chat::ChatAct { message: u.message(), act: Act::Ask { text: String::new(), quoted: None } };
        if let Err(refusal) = asked.admit(host.remote(), &host.name(), true) {
            let said = ChatSend::Message { id: uuid(), label: None, text: refusal.to_string(), buttons: Vec::new(), item: None, ring: None };
            return if super::follow::say(&self.dir, said, now).is_ok() { Handled::Done } else { Handled::Later };
        }
        // Enforced here whatever the registry hands it, on either desk
        // (D16): a machine that no longer routes chats takes only what
        // reduces, unless it is the assistant's (asked second: on the
        // items' desk it reads the record).
        let routes = host.routes_chats() || host.designated();
        if super::chat_route::press(&self.dir, u, &|r| host.direct(r), routes, now) { Handled::Done } else { Handled::Later }
    }

    /// Whether this machine routes chats, told the registry when it differs
    /// from what it was last told (D16), kept in `chat-routes-flag.json`.
    /// A registry with no such route (before U12) is asked again no more
    /// than every `ROUTES_AGAIN`.
    fn routes_flag(&mut self, link: &dyn Link, host: &dyn Host, routes: bool) {
        let told: Option<bool> = std::fs::read(self.dir.join(ROUTES_FLAG)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        if told == Some(routes) || (told.is_none() && !routes) || self.routeless.is_some_and(|t| t.elapsed() < ROUTES_AGAIN) {
            return;
        }
        let Some(account) = host.account() else { return };
        match link.routes(&RoutesChatsFlag { account, routes }) {
            Ok(()) => {
                self.routeless = None;
                let _ = serde_json::to_vec(&routes).map(|b| crate::daemon::registry::write_private(&self.dir, ROUTES_FLAG, &b));
            }
            Err(e) if matches!(e.as_str(), "no_such_endpoint" | "not_found" | "http_404" | "http_405" | "http_501") => self.routeless = Some(Instant::now()),
            Err(_) => {}
        }
    }

    /// How long until the next pass: `TICK` while the chat is in use,
    /// `IDLE` once it is quiet, doubling up to `BACKOFF_MOST` while the
    /// registry can't be read.
    pub fn wait(&self) -> Duration {
        if self.failures > 0 {
            return TICK.saturating_mul(1 << self.failures.min(5)).min(BACKOFF_MOST);
        }
        if self.last.is_some_and(|t| t.elapsed() < QUIET_AFTER) { TICK } else { IDLE }
    }

    /// Whether a message was placed since the last pass, and its line waits
    /// to be said: the next pass is due now, whatever `wait` said. True
    /// once, so a pass that can't run then waits as any other.
    pub fn take_placed(&self) -> bool {
        self.placed.swap(false, Ordering::SeqCst)
    }

    /// What waits to be said (`follow::say`), sent in order through `link`.
    fn flush(&self, link: &dyn Link, now: Timestamp) -> Result<(), String> {
        super::follow::flush(&self.dir, &Via(link), now)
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
}

/// When the yes or no in `u` was typed, if it is a message of its own and no
/// session of another machine waits on the person: that machine asked it in
/// the chat, and whether since the start was asked about is not known here.
/// What this machine asked is (`chat_route::word`). None also while that
/// can't be told: the others were not read, or not in time.
fn typed_word(host: &dyn Host, u: &ChatUpdate) -> Option<Timestamp> {
    let chat::ChatInput::Text { text, .. } = &u.input else { return None };
    gruntas_client::direction::telegram::yes_or_no(text)?;
    let alone = host.asked_elsewhere() == Some(false);
    u.at.parse().ok().filter(|_| alone)
}

/// Whether `held` was started by the person's chat message `message`.
fn begun_by(held: &HeldSession, message: i64) -> bool {
    matches!(&held.origin, Some(Origin::Chat { chat, message: m }) if chat == chat::VIA && *m == message)
}

/// A `Link` as the outbox sends through it.
pub(crate) struct Via<'a>(pub(crate) &'a dyn Link);

impl super::follow::Chatter for Via<'_> {
    fn send(&self, m: &ChatSend) -> Result<(), Unsent> {
        self.0.send(m)
    }
}

/// Whether the update `id` was taken here, however long ago.
pub(crate) fn taken(dir: &Path, id: &str) -> bool {
    Taken::read(dir).has(id)
}

/// The updates taken here (`TAKEN`), oldest first, with when.
#[derive(Default, Serialize, Deserialize)]
struct Taken {
    #[serde(default)]
    taken: Vec<(String, String)>,
}

impl Taken {
    /// As kept; none when unreadable.
    fn read(dir: &Path) -> Taken {
        std::fs::read(crate::daemon::lasting::path(dir, TAKEN)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// As kept, less those older than `TAKEN_KEPT`.
    fn load(dir: &Path, now: Timestamp) -> Taken {
        let mut t = Taken::read(dir);
        t.taken.retain(|(_, at)| at.parse::<Timestamp>().is_ok_and(|at| now < at + TAKEN_KEPT));
        t
    }

    fn has(&self, id: &str) -> bool {
        self.taken.iter().any(|(t, _)| t == id)
    }

    /// `id` taken no longer: left with the registry after all.
    fn remove(&mut self, dir: &Path, id: &str, now: Timestamp) {
        let _held = TAKING.lock().unwrap_or_else(|p| p.into_inner());
        *self = Taken::load(dir, now);
        self.taken.retain(|(t, _)| t != id);
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = crate::daemon::registry::write_private_synced(&crate::daemon::lasting::at(dir, TAKEN), TAKEN, &b);
        }
    }

    /// `id` taken at `now`, kept on disk before the registry is told; read
    /// again under `TAKING`, so the daemon's two desks keep each other's.
    /// Whether it is there now: a write can fail once the file is in place.
    fn add(&mut self, dir: &Path, id: &str, now: Timestamp) -> bool {
        let _held = TAKING.lock().unwrap_or_else(|p| p.into_inner());
        *self = Taken::load(dir, now);
        self.taken.push((id.to_string(), now.to_string()));
        let over = self.taken.len().saturating_sub(MOST_TAKEN);
        self.taken.drain(..over);
        if let Ok(b) = serde_json::to_vec(self)
            && let Err(e) = crate::daemon::registry::write_private_synced(&crate::daemon::lasting::at(dir, TAKEN), TAKEN, &b)
        {
            eprintln!("gruntas: {TAKEN} could not be written: {e}");
            return Taken::read(dir).has(id);
        }
        true
    }
}

fn uuid() -> String {
    let h = gruntas_client::e2e::hex(&gruntas_client::e2e::random::<16>());
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The registry's chat on this daemon's own API key (`gruntas_api`'s
/// `chat_updates`, `chat_ack`, `chat_send`, `put_assistant_flag`): none
/// without sync.
pub(crate) fn link(c: &std::sync::Arc<Config>) -> Option<Box<dyn Link + Send>> {
    c.announce.as_ref()?;
    Some(Box::new(Registry { c: c.clone(), api: std::sync::Mutex::new(None) }))
}

/// The registry, through the client this daemon's keys build: built once
/// and kept for `CLIENT_KEPT` (it asks who the key's person is once), and
/// built again after a failure.
struct Registry {
    c: std::sync::Arc<Config>,
    api: std::sync::Mutex<Option<(Instant, std::sync::Arc<gruntas_api::Client>)>>,
}

/// How long the chat's registry client is kept before it is built again.
const CLIENT_KEPT: Duration = Duration::from_secs(5 * 60);

impl Registry {
    fn api(&self) -> Result<std::sync::Arc<gruntas_api::Client>, String> {
        let mut held = self.api.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, api)) = held.as_ref()
            && at.elapsed() < CLIENT_KEPT
        {
            return Ok(api.clone());
        }
        let o = self.c.announce.as_ref().ok_or("sync is not set up on this machine")?;
        let a = (o.keys)(false).map_err(|r| r.code)?;
        *held = Some((Instant::now(), a.api.clone()));
        Ok(a.api)
    }

    /// `r`, the client dropped when the key was refused (a rotated key, a
    /// device no longer on the list) or the registry not reached, so the
    /// next call builds it again.
    fn kept<T>(&self, r: Result<T, gruntas_api::Error>) -> Result<T, gruntas_api::Error> {
        if r.as_ref().is_err_and(|e| matches!(e.status, 0 | 401 | 403)) {
            *self.api.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        r
    }
}

impl Link for Registry {
    fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
        let api = self.api()?;
        let held = self.kept(api.chat_updates()).map_err(|e| e.code())?;
        Ok(held
            .into_iter()
            .filter_map(|v| match serde_json::from_value::<ChatUpdate>(v.clone()) {
                Ok(u) => Some(u),
                // One that doesn't read as an update is never acted on:
                // dropped, when its id is one the registry names one by.
                Err(_) => {
                    if let Some(id) = v.get("id").and_then(|i| i.as_str()).filter(|id| gruntas_client::host_command::session_id_shaped(id)) {
                        let _ = api.chat_ack(id);
                    }
                    None
                }
            })
            .collect())
    }

    fn ack(&self, update: &str) -> Result<(), String> {
        let api = self.api()?;
        self.kept(api.chat_ack(update)).map_err(|e| e.code())
    }

    fn send(&self, send: &ChatSend) -> Result<(), Unsent> {
        let api = self.api().map_err(Unsent::Later)?;
        self.kept(api.chat_send(send)).map_err(|e| {
            let words = format!("{} ({})", super::announce::words(&e), e.code());
            if matches!(e.status, 400 | 413 | 422) { Unsent::Final(words) } else { Unsent::Later(words) }
        })
    }

    fn flag(&self, flag: &AssistantFlag) -> Result<(), String> {
        let api = self.api()?;
        self.kept(api.put_assistant_flag(flag)).map_err(|e| e.code())
    }

    fn routes(&self, flag: &RoutesChatsFlag) -> Result<(), String> {
        let api = self.api()?;
        self.kept(api.put_routes_flag(flag)).map_err(|e| e.code())
    }
}

/// How long the chat's threads wait, as they start, for the publisher's
/// first refresh: short, so the chat answers within seconds of a start.
const FIRST: Duration = Duration::from_secs(2);

/// The chat's three threads, beside the assistant's, ending when `stop` is
/// set: one desk for the items, one for Gruntas (`Takes`), each one pass,
/// then the pass's `wait`; and what answers the questions Gruntas's desk
/// left the assistant (`answering`).
pub(crate) fn spawn(c: std::sync::Arc<Config>, stop: std::sync::Arc<std::sync::atomic::AtomicBool>) {
    let Some(dir) = c.socket.parent().map(PathBuf::from) else { return };
    for (takes, name) in [(Takes::Items, "chat-items"), (Takes::Gruntas, "chat-gruntas")] {
        let Some(link) = link(&c) else { return };
        let (c, stop, dir) = (c.clone(), stop.clone(), dir.clone());
        let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
            // The publisher's first refresh first, as the assistant's thread
            // waits for it: it decides whether this host announces itself at
            // all, and a removed device ends it, and these with it, before
            // either asks for its keys (R-HOST-3).
            let until = Instant::now() + FIRST;
            while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut desk = Desk::taking(dir, takes);
            if takes == Takes::Gruntas {
                answering(&c, &stop, desk.asker());
            }
            let mut person = None;
            while !stop.load(Ordering::SeqCst) {
                if let Some(host) = Live::new(&c, &mut person, takes == Takes::Gruntas) {
                    desk.pass(link.as_ref(), &host, Timestamp::now());
                }
                let until = Instant::now() + desk.wait();
                while Instant::now() < until && !desk.take_placed() && !stop.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        });
    }
}

/// How often the questions left for the assistant are looked for.
const ASKED_EVERY: Duration = Duration::from_millis(250);

/// The thread `asker` answers on. One the daemon stops under starts again
/// from what it kept (`chat_asks`).
fn answering(c: &Arc<Config>, stop: &Arc<std::sync::atomic::AtomicBool>, asker: Asker) {
    let Some(link) = link(c) else { return };
    let (c, stop) = (c.clone(), stop.clone());
    let _ = std::thread::Builder::new().name("chat-asks".into()).spawn(move || {
        let mut person = None;
        while !stop.load(Ordering::SeqCst) {
            // A registry that can't be read now: the question waits.
            let mut wait = ASKED_EVERY;
            if asker.waits() {
                match Live::new(&c, &mut person, true) {
                    Some(host) => asker.pass(link.as_ref(), &host, Timestamp::now()),
                    None => wait = TICK,
                }
            }
            std::thread::sleep(wait);
        }
    });
}

/// How long the chat waits for what it can only read slowly (another
/// machine's record, a worktree's git) before it answers without it: twice,
/// inside the 5 seconds a question about work is answered in.
const FACTS_WAIT: Duration = Duration::from_millis(1500);

/// `f`'s answer, on a thread of its own, if it comes by `until`; past it
/// `f` goes on, and what it says is dropped. `Err` when no thread could be
/// started: `f` never runs.
pub(crate) fn by<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> std::io::Result<impl FnOnce(Instant) -> Option<T>> {
    by_or(f, drop)
}

/// What `f` can tell within `wait`: None when it can't, when it is not done
/// by then, and when no thread could be started for it.
fn told_within<T: Send + 'static>(wait: Duration, f: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    by(f).ok()?(Instant::now() + wait)?
}

/// `by`, an answer that comes too late handed to `late`: each answer goes
/// to one of the two.
pub(crate) fn by_or<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, late: impl FnOnce(T) + Send + 'static) -> std::io::Result<impl FnOnce(Instant) -> Option<T>> {
    #[cfg(test)]
    if tests::NO_THREADS.get() > 0 {
        tests::NO_THREADS.set(tests::NO_THREADS.get() - 1);
        return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
    }
    let (tx, rx) = mpsc::channel();
    let gone = Arc::new(Mutex::new(false));
    let left = gone.clone();
    std::thread::Builder::new().name("chat-by".into()).spawn(move || {
        let said = f();
        let left = left.lock().unwrap_or_else(|p| p.into_inner());
        if *left {
            drop(left);
            late(said);
        } else {
            let _ = tx.send(said);
        }
    })?;
    Ok(move |until: Instant| {
        rx.recv_timeout(until.saturating_duration_since(Instant::now())).ok().or_else(|| {
            let mut gone = gone.lock().unwrap_or_else(|p| p.into_inner());
            let just = rx.try_recv().ok();
            *gone = just.is_none();
            just
        })
    })
}

/// This daemon as the chat's host: the designation read again from the
/// registry each pass (`super::assistant::followed`).
struct Live<'a> {
    c: &'a Config,
    /// Read from the record as the pass starts on Gruntas's desk; on the
    /// items' desk, read only when a route line's press or reply asks it
    /// (routing chats off), and not designated while it can't be read.
    designated: std::sync::OnceLock<bool>,
    /// The assistant's machine, by name, as the record says (D16).
    assistant: Option<String>,
    name: String,
    account: String,
    device: DeviceId,
}

impl<'a> Live<'a> {
    /// `person` keeps the account id the registry names this device's
    /// person by, asked once per device. With `judged`, for Gruntas's desk,
    /// the designation is read from the record: one that can't be read now
    /// is no host, so that pass is skipped, the flag left as it was and the
    /// free text left with the registry until it can be. Without, for the
    /// items' desk, it is read when asked (`Host::designated`): the
    /// assistant's machine takes its own route lines whether or not it
    /// routes chats for others (D16).
    fn new(c: &'a Config, person: &mut Option<(DeviceId, String)>, judged: bool) -> Option<Live<'a>> {
        let a = (c.announce.as_ref()?.keys)(false).ok()?;
        let account = match person {
            Some((d, p)) if *d == a.device => p.clone(),
            _ => {
                let p = a.api.user_id().ok()?;
                *person = Some((a.device, p.clone()));
                p
            }
        };
        let designated = std::sync::OnceLock::new();
        let assistant = if judged {
            let (record, me, _) = super::assistant::followed(c).ok()?;
            let _ = designated.set(super::assistant::designated(&record, &me, Timestamp::now()).is_ok());
            record.current().map(|d| super::assistant::shown_name(&a.chain, &d.device))
        } else {
            None
        };
        let name = super::assistant::shown_name(&a.chain, &a.device.to_string());
        Some(Live { c, designated, assistant, name, account, device: a.device })
    }
}

impl Host for Live<'_> {
    fn designated(&self) -> bool {
        *self.designated.get_or_init(|| super::assistant::followed(self.c).is_ok_and(|(record, me, _)| super::assistant::designated(&record, &me, Timestamp::now()).is_ok()))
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

    /// As its announcement says (`announce::routes_chats`: sync on, it
    /// accepts work, not on battery, unless `sync.routesChats` is false,
    /// D16); a policy that does not read is off.
    fn routes_chats(&self) -> bool {
        let on_battery = self.c.announce.as_ref().is_some_and(|o| (o.on_battery)());
        (self.c.policy)().is_ok_and(|p| super::announce::routes_chats(&p, on_battery))
    }

    /// The installed action (`direction::installed`): none until U11, and
    /// the text is the assistant's, as before.
    fn direct(&self, request: gruntas_client::direction::Request) -> gruntas_client::direction::Decision {
        super::direction::installed().map_or(gruntas_client::direction::Decision::Unplaced, |a| a.direct(request))
    }

    fn action(&self) -> Option<Arc<Action>> {
        let action = super::direction::installed()?;
        Some(Arc::new(move |r| action.direct(r)))
    }

    fn assistant_machine(&self) -> Option<String> {
        self.assistant.clone()
    }

    /// The person's held sessions on every machine, as installed
    /// (`direction::held`): none until U11, and no pin is said.
    fn sessions(&self) -> Option<Vec<HeldSession>> {
        super::direction::held().map(|h| h.list())
    }

    fn sessions_now(&self) -> Option<Vec<HeldSession>> {
        let held = super::direction::held()?;
        by(move || held.list()).ok().and_then(|by| by(Instant::now() + FACTS_WAIT)).or_else(|| super::direction::here().map(|h| h.list()))
    }

    fn asked_elsewhere(&self) -> Option<bool> {
        told_within(FACTS_WAIT, super::direction::asked_elsewhere)
    }

    /// This machine's sessions by their worktrees and their boards' Tasks;
    /// another machine's by the board it published (`Work::seen`).
    fn work(&self, held: &[HeldSession]) -> Vec<Work> {
        let until = Instant::now() + FACTS_WAIT;
        let changed: Vec<_> = held
            .iter()
            .map(|h| {
                let h = h.clone();
                (!h.worktree.is_empty() && Path::new(&h.worktree).is_dir()).then(|| by(move || super::direction::files_changed(&h)).ok()).flatten()
            })
            .collect();
        let mut tasks = self.c.socket.parent().map(|dir| super::boards::board(dir, &self.device).tasks).unwrap_or_default();
        if held.iter().any(|h| h.worktree.is_empty())
            && let Some(Ok(a)) = self.c.announce.as_ref().map(|o| (o.keys)(false))
            && let Ok(read) = by(move || super::boards::read(&a.api, &a.keys, &a.chain))
            && let Some(Ok(read)) = read(until)
        {
            tasks.extend(read.into_iter().filter_map(|r| r.board.ok()).flat_map(|b| b.tasks));
        }
        held.iter().zip(changed).map(|(h, changed)| Work::seen(&h.session, changed.and_then(|by| by(until)).flatten(), &tasks)).collect()
    }

    /// A tap or a reply on a decision to `handle` (TC03), a reply to a
    /// session to `follow::reply` (TC04), a Stop to `interrupt`; what they
    /// say goes through the chat's outbox.
    fn item(&self, update: &ChatUpdate, now: Timestamp) -> Handled {
        let Some(dir) = self.c.socket.parent() else { return Handled::Later };
        let Ok(act) = update.act() else { return Handled::Done };
        match &act.act {
            Act::Answer { .. } | Act::Deny { .. } => {
                let m = Machine { dir, sessions: &self.c.sessions, name: &self.name, user: &self.account, device: &self.device };
                handle(&m, update, &Outboxed { dir, now }, now)
            }
            Act::Message { session, .. } => {
                let tasks = super::boards::board(dir, &self.device).tasks;
                let m = super::follow::Machine { name: &self.name, remote: self.remote(), tasks: &tasks };
                match super::follow::reply(dir, &m, update, &|s| super::god::deliver(self.c, session, s), now) {
                    Ok(_) => Handled::Done,
                    Err(_) => Handled::Later,
                }
            }
            Act::Interrupt { .. } => interrupt(dir, &self.name, self.remote(), update, &|session, s| super::god::deliver(self.c, session, s), now),
            Act::Ask { .. } => Handled::Later,
        }
    }
}

/// A Stop on a session's message (D3), `update`, on the machine `name` at
/// `remote`: the session's running turn stopped as the person's act, `via:
/// telegram`, by `deliver` (`god::deliver`); a refusal said in one line,
/// through the chat's outbox in `dir`. Anything but a Stop is not this.
pub fn interrupt(dir: &Path, name: &str, remote: Remote, update: &ChatUpdate, deliver: &dyn Fn(&str, &super::god::inbox::Steer) -> HostAnswer, now: Timestamp) -> Handled {
    let Ok(act) = update.act() else { return Handled::Done };
    let Act::Interrupt { session } = &act.act else { return Handled::Later };
    let refused = match act.admit(remote, name, false) {
        Err(r) => Some(r.to_string()),
        Ok(()) => {
            let origin = crate::protocol::Origin { device: Some(name.to_string()), ..chat::ChatAct::origin() };
            match deliver(session, &super::god::inbox::Steer::Interrupt { id: update.id.clone(), origin, at: now.to_string() }) {
                HostAnswer::Delivered { .. } => None,
                HostAnswer::Refused { message, .. } => Some(message),
                _ => Some(format!("{name} could not stop that session.")),
            }
        }
    };
    let Some(text) = refused else { return Handled::Done };
    let label = Label { machine: name.to_string(), project: None, session: None, kind: "Not stopped".into() };
    let said = ChatSend::Message { id: uuid(), label: Some(label), text: cut(&text, chat::MAX_BODY), buttons: Vec::new(), item: None, ring: None };
    match super::follow::say(dir, said, now) {
        Ok(()) => Handled::Done,
        Err(_) => Handled::Later,
    }
}

/// The chat's outbox as `handle`'s `Ringer`: what it says is kept and sent
/// in order with the rest (`follow::say`).
struct Outboxed<'a> {
    dir: &'a Path,
    now: Timestamp,
}

impl Ringer for Outboxed<'_> {
    fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), Unsent> {
        Err(Unsent::Unsupported)
    }

    fn chat(&self, m: &ChatSend) -> Result<(), Unsent> {
        super::follow::say(self.dir, m.clone(), self.now).map_err(|e| Unsent::Later(e.to_string()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// How often `by`, called on this thread, finds no thread to start.
        pub(crate) static NO_THREADS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// OC11: other machines that don't answer in time, or can't be read, are
    /// not known to ask nothing.
    #[test]
    fn oc11_what_is_not_told_in_time_is_not_known() {
        let soon = Duration::from_secs(30);
        assert_eq!(told_within(soon, || Some(false)), Some(false));
        assert_eq!(told_within(soon, || None::<bool>), None);
        let (go, wait) = mpsc::channel::<()>();
        let slow = move || {
            let _ = wait.recv();
            Some(false)
        };
        assert_eq!(told_within(Duration::from_millis(20), slow), None);
        drop(go);
        NO_THREADS.set(1);
        assert_eq!(told_within(soon, || Some(false)), None);
    }

    /// OC03: a typed message whose thread can't be started is not taken: it
    /// stays with the registry, and the next pass places it, once, and
    /// before the one typed after it.
    #[test]
    fn oc03_a_message_with_no_thread_for_it_is_tried_again() {
        const IDS: [&str; 2] = ["00000000-0000-4000-8000-000000000301", "00000000-0000-4000-8000-000000000302"];
        #[derive(Default)]
        struct Chat {
            acked: Mutex<Vec<String>>,
            handed: Arc<Mutex<Vec<String>>>,
        }
        impl Link for Chat {
            fn updates(&self) -> Result<Vec<ChatUpdate>, String> {
                let typed = |(n, text): (usize, &str)| ChatUpdate { id: IDS[n].into(), at: Timestamp::now().to_string(), input: gruntas_client::chat::ChatInput::Text { message: n as i64 + 1, text: text.into() } };
                let acked = self.acked.lock().unwrap();
                Ok(["make the hero calmer", "stop it"].into_iter().enumerate().map(typed).filter(|u| !acked.contains(&u.id)).collect())
            }
            fn ack(&self, id: &str) -> Result<(), String> {
                self.acked.lock().unwrap().push(id.into());
                Ok(())
            }
            fn send(&self, _: &ChatSend) -> Result<(), Unsent> {
                Ok(())
            }
            fn flag(&self, _: &AssistantFlag) -> Result<(), String> {
                Ok(())
            }
        }
        impl Host for Chat {
            fn designated(&self) -> bool {
                true
            }
            fn name(&self) -> String {
                "studio".into()
            }
            fn account(&self) -> Option<String> {
                None
            }
            fn remote(&self) -> Remote {
                Remote::Steer
            }
            fn ask(&self, _: &str, _: i64, _: &crate::sync::assistant::Take<'_>) -> HostAnswer {
                HostAnswer::refused("none", "none")
            }
            fn action(&self) -> Option<Arc<Action>> {
                let handed = self.handed.clone();
                Some(Arc::new(move |r| {
                    handed.lock().unwrap().push(r.sentence);
                    gruntas_client::direction::fake::started()
                }))
            }
        }
        let dir = std::env::temp_dir().join(format!("gruntas-oc03-no-thread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let chat = Chat::default();
        let mut desk = Desk::taking(dir.clone(), Takes::Gruntas);
        NO_THREADS.set(1);
        desk.pass(&chat, &chat, Timestamp::now());
        assert!(chat.acked.lock().unwrap().is_empty() && !taken(&dir, IDS[0]) && desk.asks.being_placed().is_empty(), "left with the registry");
        assert!(chat.handed.lock().unwrap().is_empty(), "nor is what was typed after it acted on first");
        desk.pass(&chat, &chat, Timestamp::now());
        assert_eq!(*chat.acked.lock().unwrap(), IDS);
        assert_eq!(*chat.handed.lock().unwrap(), ["make the hero calmer", "stop it"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// OC03: an answer that comes just as it is no longer waited for is
    /// neither dropped nor given twice.
    #[test]
    fn oc03_an_answer_goes_to_the_one_who_waits_or_to_the_chat() {
        let late = Arc::new(Mutex::new(0));
        let mut in_time = 0;
        for i in 0..200_u64 {
            let l = late.clone();
            let wait = Duration::from_micros(300 + i * 5);
            let answer = by_or(move || std::thread::sleep(Duration::from_micros(600)), move |()| *l.lock().unwrap() += 1).unwrap();
            in_time += usize::from(answer(Instant::now() + wait).is_some());
        }
        let until = Instant::now() + Duration::from_secs(20);
        while in_time + *late.lock().unwrap() < 200 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(in_time + *late.lock().unwrap(), 200);
    }

    /// OC03: a fact that is slow to read is answered without, inside the 5
    /// seconds a question about work has; one read in time is said.
    #[test]
    fn oc03_a_fact_slow_to_read_does_not_hold_up_the_answer() {
        assert!(FACTS_WAIT * 2 < Duration::from_secs(5), "the sessions, then their work");
        let started = Instant::now();
        let (go, held) = mpsc::channel::<()>();
        let slow = by(move || held.recv()).unwrap();
        let quick = by(|| 7).unwrap();
        assert_eq!(quick(started + FACTS_WAIT), Some(7));
        assert!(slow(Instant::now() + Duration::from_millis(20)).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(go);
    }
}
