//! A session the person messages from the chat, and what it reports back
//! (the chat-first Telegram spec, D12, D21, R-TC-4, R-TC-7).
//!
//! **A reply to a session's message** (`reply`) reaches that session as a
//! message from the person, `via: telegram` (`ChatAct::origin`), by the path
//! its kind takes (`god::deliver`: an inbox for Claude Code and pi, the
//! daemon for a gruntas-run session). It is held to this machine's `remote`
//! level (`ChatAct::admit`), not to the agents' `steer` setting (D6). A
//! session gruntas can't steer (Codex, headless, a subagent) gets one line
//! with the machine's reason, and earns no follow-up.
//!
//! **The follow-up** (`observe`): each message delivered is remembered with
//! the chat message's id (`Pending`, D25). The session's first outcome after
//! it posts one message in the chat, labelled with the machine and project:
//! it finished (with its status summary), it asked (a decision, with the
//! decision's buttons, or input-required), or it failed. A later outcome
//! posts nothing unless the person messaged the session again. A decision it
//! asks is posted as this follow-up and rings no more (`claims`).
//!
//! **Sending.** What is to be said waits in `FILE`'s outbox until the
//! registry takes it (`flush`, through `Chatter`), for `KEPT`; one it refuses
//! as malformed goes. Nothing here learns who reads the chat (D5): the
//! texts are what the machine would show the person anyway.

use super::rings::Unsent;
use crate::daemon::lasting;
use crate::daemon::lists::Store;
use crate::daemon::registry::write_private_synced;
use crate::protocol::Origin;
use gruntas_client::chat::{
    Act, Button, ChatAct, ChatItem, ChatSend, ChatUpdate, Label, MAX_BUTTONS, MAX_SHORT, Press,
};
use gruntas_client::host_command::HostAnswer;
use gruntas_client::lists::{Decision, DecisionState, clean};
use gruntas_client::remote::Remote;
use gruntas_client::ring::{self, Class};
use gruntas_client::status::{Task, TaskState};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

use super::god::inbox::Steer;

/// What the follow-ups keep, and the chat's outbox, past a reboot
/// (`lasting`).
pub const FILE: &str = "chat-follow.json";
/// How long a message waits for its session's outcome.
pub const PENDING_KEPT: SignedDuration = SignedDuration::from_hours(7 * 24);
/// How long what is to be said waits for the registry to take it (D5: chat
/// text is held at most 24 hours).
pub const KEPT: SignedDuration = SignedDuration::from_hours(24);
/// The most decisions remembered as followed.
const MOST_ASKED: usize = 200;
/// The most messages waiting to be sent; past it the oldest go.
const MOST_WAITING: usize = 200;

static LOCK: Mutex<()> = Mutex::new(());
/// Held through a whole `flush`, so the chat's thread and the announce
/// loop never send the same waiting message twice.
static FLUSHING: Mutex<()> = Mutex::new(());

/// Where the chat's messages go: the registry (`gruntas_api::Client`), or a
/// test's stand-in.
pub trait Chatter {
    fn send(&self, m: &ChatSend) -> Result<(), Unsent>;
}

impl Chatter for gruntas_api::Client {
    fn send(&self, m: &ChatSend) -> Result<(), Unsent> {
        self.chat_send(m).map_err(|e| {
            let words = format!("{} ({})", super::announce::words(&e), e.code());
            if matches!(e.status, 400 | 413 | 422) {
                Unsent::Final(words)
            } else {
                Unsent::Later(words)
            }
        })
    }
}

/// A message the person sent a session, awaiting its first outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    session: String,
    /// The chat message it came from (D25).
    message: i64,
    /// When the latest message was delivered; it is kept `PENDING_KEPT`.
    at: String,
    /// When the first message still awaiting an outcome was delivered, if a
    /// later one took its follow-up over: outcomes count from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<String>,
}

impl Pending {
    /// When the session's outcomes start counting.
    fn since(&self) -> Option<Timestamp> {
        at(self.since.as_deref().unwrap_or(&self.at))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    send: ChatSend,
    queued: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    pending: Vec<Pending>,
    /// The decisions a follow-up asked, which ring no more.
    #[serde(default)]
    asked: Vec<String>,
    #[serde(default)]
    waiting: Vec<Waiting>,
    /// The newest message this machine sent the chat (`newest`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    newest: Option<Newest>,
}

/// A message sent, by its id, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Newest {
    id: String,
    at: String,
}

fn load(dir: &Path) -> std::io::Result<State> {
    match std::fs::read(lasting::path(dir, FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{FILE} does not read: {e}"),
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e),
    }
}

/// The state, loaded under `LOCK`, changed by `f` and saved when it changed.
fn with<T>(dir: &Path, f: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
    let _held = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut s = load(dir)?;
    let before = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    let out = f(&mut s);
    let after = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    if after != before {
        write_private_synced(&lasting::at(dir, FILE), FILE, &after)?;
    }
    Ok(out)
}

fn at(s: &str) -> Option<Timestamp> {
    s.parse().ok()
}

/// A project as a label names it: the last part of its origin
/// (`github.com/acme/storefront` → `storefront`).
fn project_label(project: &str) -> Option<String> {
    let name: String = clean(project.rsplit('/').next().unwrap_or(project))
        .chars()
        .take(MAX_SHORT)
        .collect();
    (!name.is_empty()).then_some(name)
}

fn label(machine: &str, project: Option<&str>, kind: &str) -> Label {
    Label {
        machine: ring::machine_name(machine),
        project: project.and_then(project_label),
        session: None,
        kind: kind.into(),
    }
}

/// `text` as a message to the chat: cut to what a message holds, with a
/// visible "…".
fn said(label: Label, text: &str, buttons: Vec<Button>, item: Option<ChatItem>) -> ChatSend {
    let max = gruntas_client::chat::MAX_TEXT - label.line().chars().count() - 1;
    let text = if text.chars().count() > max {
        format!("{}…", text.chars().take(max - 1).collect::<String>())
    } else {
        text.to_string()
    };
    let text = if text.trim().is_empty() {
        "(empty)".to_string()
    } else {
        text
    };
    ChatSend::Message {
        id: gruntas_store::new_id(),
        label: Some(label),
        text,
        buttons,
        item,
        ring: None,
    }
}

/// `send` kept to be said in the chat, after what waits already: the chat's
/// one outbox for what answers the person (a refusal, "Answered: …",
/// Gruntas's reply), sent in order by `flush` and kept through a registry
/// that is down, for `KEPT`.
pub fn say(dir: &Path, send: ChatSend, now: Timestamp) -> std::io::Result<()> {
    say_all(dir, vec![send], now)
}

/// `sends` kept to be said, in order, in one write: all of them or none.
pub fn say_all(dir: &Path, sends: Vec<ChatSend>, now: Timestamp) -> std::io::Result<()> {
    with(dir, |s| sends.into_iter().for_each(|send| queue(s, send, now)))
}

fn queue(s: &mut State, send: ChatSend, now: Timestamp) {
    s.waiting.push(Waiting {
        send,
        queued: now.to_string(),
    });
    let over = s.waiting.len().saturating_sub(MOST_WAITING);
    s.waiting.drain(..over);
}

/// The project a session's Task names.
fn task_project(tasks: &[Task], session: &str) -> Option<String> {
    tasks
        .iter()
        .find(|t| t.id == session)
        .and_then(|t| t.metadata.gruntas.project.as_ref())
        .map(|f| f.value.clone())
}

/// What `reply` needs of the machine it runs on.
pub struct Machine<'a> {
    /// Its name, as the person knows it.
    pub name: &'a str,
    /// Its `remote` setting (`super::remote::level`).
    pub remote: Remote,
    /// Its board's Tasks, for a session's project.
    pub tasks: &'a [Task],
}

/// `update`, if it is a reply to one of this machine's sessions: its text
/// given to the session as a message from the person (`deliver`, which
/// takes the path the session's kind takes), and the follow-up it earns
/// remembered. A refusal (`remote` below `steer`, a session that can't be
/// steered) is one line to the chat. Whether `update` was one: anything
/// else is not this slice's.
pub fn reply(
    dir: &Path,
    m: &Machine,
    update: &ChatUpdate,
    deliver: &dyn Fn(&Steer) -> HostAnswer,
    now: Timestamp,
) -> std::io::Result<bool> {
    let Ok(act) = update.act() else {
        return Ok(false);
    };
    let Act::Message { session, text } = &act.act else {
        return Ok(false);
    };
    let project = task_project(m.tasks, session);
    let line = |kind: &str, text: &str| {
        said(
            label(m.name, project.as_deref(), kind),
            text,
            Vec::new(),
            None,
        )
    };
    if let Err(refusal) = act.admit(m.remote, &ring::machine_name(m.name), false) {
        with(dir, |s| {
            queue(
                s,
                said(
                    Label {
                        machine: ring::machine_name(m.name),
                        project: None,
                        session: None,
                        kind: "Not delivered".into(),
                    },
                    &refusal.to_string(),
                    Vec::new(),
                    None,
                ),
                now,
            )
        })?;
        return Ok(true);
    }
    let origin = Origin {
        device: Some(m.name.to_string()),
        ..ChatAct::origin()
    };
    let steer = Steer::Message {
        id: update.id.clone(),
        text: text.clone(),
        origin,
        at: now.to_string(),
    };
    // Remembered before it is delivered: a decision the session opens the
    // moment it reads the message is then the follow-up's (`claims`), never
    // a ring of its own. Taken back when the message didn't go.
    let before = with(dir, |s| {
        let before = s.pending.iter().find(|p| p.session == *session).cloned();
        remember(s, session, &act, now);
        before
    })?;
    let undelivered = match deliver(&steer) {
        HostAnswer::Delivered { .. } => None,
        HostAnswer::Refused { message, .. } => Some(message),
        other => Some(format!("{other:?}")),
    };
    if let Some(why) = undelivered {
        with(dir, |s| {
            s.pending.retain(|p| p.session != *session);
            s.pending.extend(before);
            queue(s, line("Not delivered", &why), now);
        })?;
    }
    Ok(true)
}

/// A message delivered to `session`: it earns a follow-up, one per session.
/// A second message before an outcome takes the follow-up over (it answers
/// the newer chat message) but outcomes still count from the first, so a
/// decision the session opened between the two, which `claims` already
/// keeps from ringing, is still said.
fn remember(s: &mut State, session: &str, act: &ChatAct, now: Timestamp) {
    let since = s
        .pending
        .iter()
        .find(|p| p.session == session)
        .map(|p| p.since.clone().unwrap_or_else(|| p.at.clone()));
    s.pending.retain(|p| p.session != session);
    s.pending.push(Pending {
        session: session.to_string(),
        message: act.message,
        at: now.to_string(),
        since,
    });
}

/// Whether a follow-up has `d`, a decision a messaged session opened, and
/// so rings no more (D21): the session is awaiting its outcome, or the
/// follow-up asked it already. A permission prompt rings as it always did.
pub fn claims(dir: &Path, d: &Decision) -> bool {
    if d.permission.is_some() {
        return false;
    }
    load(dir).is_ok_and(|s| s.asked.contains(&d.id) || s.pending.iter().any(|p| follows(p, d)))
}

/// Whether `d` was opened by `p`'s session after the message.
fn follows(p: &Pending, d: &Decision) -> bool {
    d.opened_by == p.session
        && d.state == DecisionState::Open
        && d.permission.is_none()
        && matches!((at(&d.opened_at), p.since()), (Some(o), Some(m)) if o >= m)
}

/// Each messaged session's first outcome since, said in the chat (queued
/// for `flush`): the decisions it opened after the message, each as one
/// "Asks" with its buttons, else its Task's state set after it. `machine` is
/// this machine's name. Sessions the board does not show wait; a message
/// older than `PENDING_KEPT` is forgotten.
pub fn observe(dir: &Path, machine: &str, tasks: &[Task], store: Option<&Store>, now: Timestamp) -> std::io::Result<()> {
    let held = |s: &str| store.is_some_and(|st| st.decisions().iter().any(|d| d.opened_by == s && d.state == DecisionState::Open && d.permission.is_some()));
    let failed = with(dir, |s| {
        let mut failed = None;
        s.pending.retain(|p| at(&p.at).is_some_and(|t| now < t + PENDING_KEPT));
        for p in s.pending.clone() {
            // Every decision it opened since, so none claimed by `claims`
            // goes unsaid.
            let asked: Vec<&Decision> = store.map(|st| st.decisions().iter().filter(|d| follows(&p, d)).collect()).unwrap_or_default();
            // One that can't be said whole (its Face ID button's nonce not
            // kept) leaves the session pending, so the next look tries again.
            let sends: Result<Vec<ChatSend>, _> = asked.iter().map(|d| asks(dir, machine, d, now)).collect();
            let mut sends = match sends {
                Ok(sends) => sends,
                Err(e) => {
                    failed.get_or_insert(e);
                    continue;
                }
            };
            if sends.is_empty() {
                sends.extend(outcome(machine, tasks, &p, held(&p.session)));
            }
            if sends.is_empty() {
                continue;
            }
            s.pending.retain(|q| q.session != p.session);
            s.asked.extend(asked.iter().map(|d| d.id.clone()));
            let over = s.asked.len().saturating_sub(MOST_ASKED);
            s.asked.drain(..over);
            for send in sends {
                queue(s, send, now);
            }
        }
        s.waiting.retain(|w| at(&w.queued).is_some_and(|t| now < t + KEPT));
        failed
    })?;
    if let Some(e) = failed {
        eprintln!("gruntas: a messaged session's question waits to be said in the chat: its Face ID button could not be kept: {e}");
    }
    Ok(())
}

/// A decision a messaged session asked, as the chat is told: its question
/// and its options as buttons when it is marked reversible, else one
/// "Approve with Face ID" (D4) opening it in the Mini App. Fails when that
/// button's nonce can't be kept.
fn asks(dir: &Path, machine: &str, d: &Decision, now: Timestamp) -> std::io::Result<ChatSend> {
    let buttons = if d.reversible {
        d.options.iter().take(MAX_BUTTONS).map(|o| Button::Press { text: Some(clean(&o.label)).filter(|l| !l.is_empty()).unwrap_or_else(|| o.id.clone()).chars().take(MAX_SHORT).collect(), reference: Press::Option(o.id.clone()).reference() }).collect()
    } else {
        let item = super::rings::Item::Decision { decision: d.id.clone(), project: d.project.clone(), list: d.list.clone() };
        let nonce = super::rings::nonce_for(dir, Class::Decision, item, &format!("follow-up:{}", d.id), now)?;
        vec![Button::FaceId { text: "Approve with Face ID".into(), nonce }]
    };
    Ok(said(label(machine, Some(&d.project), "Asks"), &d.question, buttons, Some(ChatItem::Decision { decision: d.id.clone() })))
}

/// What `p`'s session did since the message, if it did: its Task's state
/// set after it. `held` is a permission prompt it waits on, which rings as
/// itself.
fn outcome(machine: &str, tasks: &[Task], p: &Pending, held: bool) -> Option<ChatSend> {
    let t = tasks.iter().find(|t| t.id == p.session)?;
    if !matches!((at(&t.status.timestamp), p.since()), (Some(s), Some(m)) if s >= m) {
        return None;
    }
    let project = t
        .metadata
        .gruntas
        .project
        .as_ref()
        .map(|f| f.value.as_str());
    let summary = t
        .status
        .message
        .as_ref()
        .map(|m| m.summary())
        .unwrap_or_default();
    let item = Some(ChatItem::Session {
        session: p.session.clone(),
    });
    let kind_text = match t.status.state {
        TaskState::Completed => (
            "Finished",
            if summary.trim().is_empty() {
                "Done.".to_string()
            } else {
                summary
            },
        ),
        TaskState::Failed | TaskState::Rejected => (
            "Failed",
            if summary.trim().is_empty() {
                "It gave no reason.".to_string()
            } else {
                summary
            },
        ),
        TaskState::InputRequired if !held => (
            "Asks",
            if summary.trim().is_empty() {
                "It needs your input.".to_string()
            } else {
                summary
            },
        ),
        _ => return None,
    };
    Some(said(
        label(machine, project, kind_text.0),
        &kind_text.1,
        Vec::new(),
        item,
    ))
}

/// The message `id` is being sent to the chat at `now`, past this outbox (a
/// ring): it is the newest.
pub fn sent(dir: &Path, id: &str, now: Timestamp) -> std::io::Result<()> {
    with(dir, |s| s.newest = Some(Newest { id: id.to_string(), at: now.to_string() }))
}

/// The newest thing this machine said in the chat, and when it was sent:
/// what a word typed now can be about. None while a message still waits to
/// be sent, as the person has not seen what this machine said last.
pub fn newest(dir: &Path) -> Option<(String, Timestamp)> {
    let s = load(dir).ok()?;
    if s.waiting.iter().any(|w| matches!(w.send, ChatSend::Message { .. })) {
        return None;
    }
    let n = s.newest?;
    Some((n.id, at(&n.at)?))
}

/// What waits, sent as `to` takes it, in order: one `Later` stops the rest
/// for this time; one refused as malformed goes (said in host.log). The
/// failure, if any.
pub fn flush(dir: &Path, to: &dyn Chatter, now: Timestamp) -> Result<(), String> {
    let _flushing = FLUSHING.lock().unwrap_or_else(|p| p.into_inner());
    let due: Vec<Waiting> = {
        let _held = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        load(dir).map_err(|e| e.to_string())?.waiting
    };
    let (mut gone, mut said) = (0, None);
    let mut failed = None;
    for w in &due {
        if !at(&w.queued).is_some_and(|t| now < t + KEPT) {
            gone += 1;
            continue;
        }
        match to.send(&w.send) {
            Ok(()) => {
                gone += 1;
                // The count of sessions, sent to be pinned, says nothing a
                // word could be about.
                if let ChatSend::Message { id, .. } = &w.send
                    && !due.iter().any(|p| matches!(&p.send, ChatSend::Pin { of } if of == id))
                {
                    said = Some(Newest { id: id.clone(), at: now.to_string() });
                }
            }
            Err(Unsent::Final(e)) => {
                gone += 1;
                eprintln!(
                    "gruntas: the registry refused one of this machine's chat messages, which is dropped: {e}"
                );
            }
            Err(Unsent::Later(e)) => {
                failed = Some(e);
                break;
            }
            // A registry without the chat yet: kept, and tried again until
            // it has one or the message is a day old.
            Err(Unsent::Unsupported) => {
                failed = Some("the registry has no chat yet".into());
                break;
            }
        }
    }
    if gone > 0 {
        with(dir, |s| {
            let sent: Vec<&Waiting> = due.iter().take(gone).collect();
            s.waiting.retain(|w| !sent.contains(&w));
            s.newest = said.or(s.newest.take());
        })
        .map_err(|e| format!("{FILE} could not be written: {e}"))?;
    }
    failed.map_or(Ok(()), Err)
}
