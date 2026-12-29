//! The chat's side of a ship (OC12): what a typed "ship it", a reply or a
//! press comes to. Each is only kept as something asked (`Want`), which the
//! daemon's worker answers (`flow`): the chat's desk waits on no GitHub call,
//! and nothing here opens a decision, approves one or merges.
//!
//! The chat's routing (`chat_route`, `chat::Desk`) asks this module first,
//! with one call each: `typed` for a message of its own, `replied` for a
//! reply to a line about a session, `pressed` for `[Ship]` on one, and `ours`
//! and `press` for this module's own messages.

use super::{adopt, read, with, Elsewhere, State, Want, WantKind, LATELY};
use crate::sync::chat::Host;
use crate::sync::chat_route::{self, Direct};
use crate::sync::follow;
use gruntas_client::chat::{ChatInput, ChatItem, ChatSend, ChatUpdate};
use gruntas_client::direction::ship::{self, Press, Which};
use gruntas_client::direction::{Entrance, SessionState};
use jiff::Timestamp;
use std::path::Path;

const UNSAVED: &str = "This machine can't save its files, so nothing is being shipped. Its disk may be full: free some space, then ask again";
const GONE: &str = "This is no longer open.";

/// What a message is about: to ship, or where the delivery stands. None for
/// any other, which goes where it always did.
fn asked(text: &str) -> Option<(WantKind, Which)> {
    ship::asks(text).map(|w| (WantKind::Ship, w)).or_else(|| ship::about_delivery(text).then(|| (WantKind::Where, Which::default())))
}

fn want(id: String, message: i64, (kind, which): (WantKind, Which), session: Option<String>, elsewhere: Vec<Elsewhere>) -> Want {
    Want { id, message, kind, session, number: which.number, words: which.words, elsewhere }
}

/// `w` kept to be answered; one asked already under its id is not kept again.
fn keep(dir: &Path, w: Want, now: Timestamp) -> std::io::Result<()> {
    with(dir, now, |s| {
        if !s.wants.iter().any(|x| x.id == w.id) {
            s.wants.push(w);
        }
    })
}

fn plain(dir: &Path, text: &str, now: Timestamp) -> std::io::Result<()> {
    follow::say(dir, ChatSend::Message { id: gruntas_store::new_id(), label: None, text: text.into(), buttons: Vec::new(), item: None, ring: None }, now)
}

impl State {
    /// Whether a message about delivery is about `session`'s PR: one to
    /// ship, or merged lately.
    fn delivers(&self, session: &str, now: Timestamp) -> bool {
        let lately = |at: &String| at.parse::<Timestamp>().is_ok_and(|t| now < t + LATELY);
        self.open(session).is_some() || self.pr(session).and_then(|p| p.merged.as_ref()).is_some_and(lately)
    }
}

/// A typed message of its own, `text`, in the update `id`: when it asks to
/// ship, or says where the delivery stands while a PR is open, it is this
/// module's, never a session's nor the assistant's. What to say at once;
/// empty when the answer comes from the worker. None when it is not this
/// module's.
///
/// "Ship it" is taken with no PR in question too: it is work for nobody.
pub fn typed(dir: &Path, host: &dyn Host, id: &str, message: i64, text: &str, quoted: Option<&str>, now: Timestamp) -> Option<String> {
    let asked = asked(text)?;
    let kept = adopt(dir, now).and_then(|()| read(dir));
    let Ok(state) = kept else { return Some(UNSAVED.into()) };
    let elsewhere = elsewhere(host);
    if asked.0 == WantKind::Where && elsewhere.is_empty() && !state.prs.iter().any(|p| state.delivers(&p.session, now)) {
        return None;
    }
    // A reply to a message whose item is gone: the PR it links to.
    let linked = |url: &str| quoted.is_some_and(|q| q.split_whitespace().any(|w| w == url));
    let session = state.prs.iter().rev().find(|p| linked(&p.url)).map(|p| p.session.clone());
    match keep(dir, want(id.into(), message, asked, session, elsewhere), now) {
        Ok(()) => Some(String::new()),
        Err(_) => Some(UNSAVED.into()),
    }
}

/// The PRs of chat-started sessions on the person's other machines, as their
/// boards say them.
fn elsewhere(host: &dyn Host) -> Vec<Elsewhere> {
    // A session here has its worktree's path; another machine never says it.
    let held: Vec<_> = host.sessions_now().unwrap_or_default().into_iter().filter(|h| h.worktree.is_empty() && h.entrance == Entrance::Chat && h.state != SessionState::Ended).collect();
    if held.is_empty() {
        return Vec::new();
    }
    let work = host.work(&held);
    held.into_iter().zip(work).filter_map(|(h, w)| Some(Elsewhere { title: h.title, project: h.project, url: w.pr? })).collect()
}

/// `text`, the person's message `message` in reply to a line about
/// `session`: taken when it asks to ship, or says where its PR stands; none
/// when it is for the session.
pub fn replied(dir: &Path, session: &str, message: i64, text: &str, now: Timestamp) -> Option<std::io::Result<()>> {
    let asked = asked(text)?;
    let kept = adopt(dir, now).and_then(|()| read(dir));
    if asked.0 == WantKind::Where && !kept.as_ref().is_ok_and(|s| s.delivers(session, now)) {
        return None;
    }
    Some(keep(dir, want(gruntas_store::new_id(), message, asked, Some(session.into()), Vec::new()), now).or_else(|_| plain(dir, UNSAVED, now)))
}

/// `[Ship]` pressed on a line about `session`.
pub fn pressed(dir: &Path, session: &str, message: i64, now: Timestamp) -> std::io::Result<()> {
    adopt(dir, now)?;
    keep(dir, want(gruntas_store::new_id(), message, (WantKind::Ship, Which::default()), Some(session.into()), Vec::new()), now).or_else(|_| plain(dir, UNSAVED, now))
}

/// Whether `update` is about one of this module's messages, or asks a
/// session's own message (`ChatItem::Session`) to ship.
pub fn ours(dir: &Path, update: &ChatUpdate, now: Timestamp) -> bool {
    match &update.input {
        ChatInput::Button { reference, .. } => Press::parse(reference).is_some(),
        ChatInput::Reply { item: Some(ChatItem::Decision { decision }), .. } => read(dir).is_ok_and(|s| s.said.iter().any(|m| m.id == *decision)),
        ChatInput::Reply { item: Some(ChatItem::Session { session }), text, .. } => asked(text).is_some() && adopt(dir, now).and_then(|()| read(dir)).is_ok_and(|s| s.delivers(session, now)),
        _ => false,
    }
}

/// A press or a reply `ours` takes; `direct` is the action, for what goes on
/// to a session. None when it is not this module's.
pub fn press(dir: &Path, update: &ChatUpdate, direct: Direct<'_>, now: Timestamp) -> Option<std::io::Result<()>> {
    if !ours(dir, update, now) {
        return None;
    }
    let said = |id: &str| read(dir).ok()?.said.into_iter().find(|m| m.id == id);
    Some(match &update.input {
        ChatInput::Button { reference, item: ChatItem::Decision { decision }, to } => match (Press::parse(reference), said(decision)) {
            (Some(p), Some(m)) => tapped(dir, p, &m, *to, direct, now),
            _ => plain(dir, GONE, now),
        },
        ChatInput::Reply { item: Some(ChatItem::Session { session }), message, text, .. } => replied(dir, session, *message, text, now).unwrap_or(Ok(())),
        ChatInput::Reply { item: Some(ChatItem::Decision { decision }), message, text, .. } => match said(decision) {
            Some(m) => answered(dir, &m, *message, text, direct, now),
            None => plain(dir, GONE, now),
        },
        _ => plain(dir, GONE, now),
    })
}

fn tapped(dir: &Path, press: Press, m: &super::Said, to: i64, direct: Direct<'_>, now: Timestamp) -> std::io::Result<()> {
    match (press, &m.session) {
        (Press::Ship, Some(session)) => pressed(dir, session, to, now),
        (Press::Pick(i), _) => match m.picks.get(usize::from(i)) {
            Some(session) => pressed(dir, session, to, now),
            None => plain(dir, GONE, now),
        },
        (Press::Fix, Some(session)) => {
            // Once: its text goes as it is taken, whatever is pressed again.
            let fix = with(dir, now, |s| s.said.iter_mut().find(|x| x.id == m.id).and_then(|x| x.fix.take()))?;
            let Some(fix) = fix else { return Ok(()) };
            follow::say(dir, ChatSend::Edit { of: m.id.clone(), label: None, text: m.text.clone(), buttons: Vec::new() }, now)?;
            chat_route::to_session(dir, session, to, &fix, direct, now)
        }
        _ => plain(dir, GONE, now),
    }
}

/// A reply to one of this module's messages: to ship, which one, where it
/// stands, or, about one session, what to do next.
fn answered(dir: &Path, m: &super::Said, message: i64, text: &str, direct: Direct<'_>, now: Timestamp) -> std::io::Result<()> {
    match &m.session {
        Some(session) => replied(dir, session, message, text, now).unwrap_or_else(|| chat_route::to_session(dir, session, message, text, direct, now)),
        // "Which one?": "the login test one", "42".
        None => match ship::asks(text).filter(Which::names).or_else(|| ship::asks(&format!("ship #{}", text.trim().trim_start_matches('#')))).or_else(|| ship::asks(&format!("ship the {text} pr"))) {
            Some(which) => keep(dir, want(gruntas_store::new_id(), message, (WantKind::Ship, which), None, Vec::new()), now),
            None => plain(dir, "Press the one to ship, or reply with its number", now),
        },
    }
}
