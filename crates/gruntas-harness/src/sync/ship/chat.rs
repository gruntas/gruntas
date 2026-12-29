//! The chat's side of a ship and its steps (OC12, OC13): what a typed "ship
//! it" or "deploy it", a reply or a press comes to. Each is only kept as something asked (`Want`), which the
//! daemon's worker answers (`flow`): the chat's desk waits on no GitHub call,
//! and nothing here opens a decision, approves one, merges or runs a step.
//!
//! The chat's routing (`chat_route`, `chat::Desk`) asks this module first,
//! with one call each: `typed` for a message of its own, `replied` for a
//! reply to a line about a session, `pressed` for `[Ship]` on one, and `ours`
//! and `press` for this module's own messages.

use super::{adopt, read, with, Elsewhere, State, Want, WantKind};
use crate::sync::chat::Host;
use crate::sync::chat_route::{self, Direct};
use crate::sync::follow;
use gruntas_client::chat::{ChatInput, ChatItem, ChatSend, ChatUpdate};
use gruntas_client::direction::ship::{self, Press, Which};
use gruntas_client::direction::{Entrance, SessionState};
use jiff::Timestamp;
use std::path::Path;

const UNSAVED: &str = "This machine can't save its files, so nothing was asked. Its disk may be full: free some space, then ask again";
const GONE: &str = "This is no longer open.";

/// What a message asks of this module: a step by its name, for `Step`.
struct Asked {
    kind: WantKind,
    which: Which,
    step: Option<String>,
}

impl Asked {
    fn ship(which: Which) -> Asked {
        Asked { kind: WantKind::Ship, which, step: None }
    }

    fn step(name: String, which: Which) -> Asked {
        Asked { kind: WantKind::Step, which, step: Some(name) }
    }

    /// It kept as the update `id`, about `session` when that is known.
    fn want(self, id: String, message: i64, session: Option<String>) -> Want {
        Want { id, message, kind: self.kind, session, number: self.which.number, words: self.which.words, elsewhere: Vec::new(), step: self.step, repo: None }
    }
}

/// What a message is about: to ship, a step to run, or where the delivery
/// stands. None for any other, which goes where it always did, with nothing
/// written here.
fn asked(dir: &Path, text: &str) -> Option<Asked> {
    // What does not read names no step; "ship it" is known without it.
    let state = read(dir).unwrap_or_default();
    let step = || {
        let names: Vec<&str> = state.offers.iter().flat_map(|o| &o.steps).map(String::as_str).collect();
        let repositories: Vec<&str> = state.offers.iter().filter_map(|o| o.repo.rsplit('/').next()).collect();
        ship::asks_step(text, &names, &repositories).map(|a| Asked::step(a.step, a.which))
    };
    let r#where = || ship::about_delivery(text).then(|| Asked { kind: WantKind::Where, which: Which::default(), step: None });
    ship::asks(text).map(Asked::ship).or_else(step).or_else(r#where)
}

/// What is kept, the PRs an older gruntas showed among it.
fn kept(dir: &Path, now: Timestamp) -> std::io::Result<State> {
    adopt(dir, now).and_then(|()| read(dir))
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
        self.open(session).is_some() || self.pr(session).is_some_and(|p| p.lately(now))
    }

    /// Whether a step of this name is set for a repository here.
    fn has_step(&self, name: Option<&str>) -> bool {
        name.is_some_and(|n| self.offers.iter().any(|o| o.steps.iter().any(|s| s == n)))
    }
}

/// A typed message of its own, `text`, in the update `id`: when it asks to
/// ship, or for a step, or says where the delivery stands while a PR is open,
/// it is this module's, never a session's nor the assistant's. What to say at
/// once; empty when the answer comes from the worker. None when it is not this
/// module's.
///
/// "Ship it" is taken with no PR in question too: it is work for nobody. So is
/// a step's own name; "deploy it" with no such step, only while a PR is.
pub fn typed(dir: &Path, host: &dyn Host, id: &str, message: i64, text: &str, quoted: Option<&str>, now: Timestamp) -> Option<String> {
    let asked = asked(dir, text)?;
    let Ok(state) = kept(dir, now) else { return Some(UNSAVED.into()) };
    let elsewhere = elsewhere(host);
    let in_question = !elsewhere.is_empty() || state.prs.iter().any(|p| state.delivers(&p.session, now));
    if asked.kind != WantKind::Ship && !in_question && !state.has_step(asked.step.as_deref()) {
        return None;
    }
    // A reply to a message whose item is gone: the PR it links to.
    let linked = |url: &str| quoted.is_some_and(|q| q.split_whitespace().any(|w| w == url));
    let session = state.prs.iter().rev().find(|p| linked(&p.url)).map(|p| p.session.clone());
    match keep(dir, Want { elsewhere, ..asked.want(id.into(), message, session) }, now) {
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
/// `session`: taken when it asks to ship, or for a step, or says where its PR
/// stands; none when it is for the session.
pub fn replied(dir: &Path, session: &str, message: i64, text: &str, now: Timestamp) -> Option<std::io::Result<()>> {
    let asked = asked(dir, text)?;
    let state = kept(dir, now);
    if asked.kind != WantKind::Ship && !state.is_ok_and(|s| s.delivers(session, now) || s.has_step(asked.step.as_deref())) {
        return None;
    }
    Some(told(dir, asked.want(gruntas_store::new_id(), message, Some(session.into())), now))
}

/// `[Ship]` pressed on a line about `session`.
pub fn pressed(dir: &Path, session: &str, message: i64, now: Timestamp) -> std::io::Result<()> {
    adopt(dir, now)?;
    told(dir, Asked::ship(Which::default()).want(gruntas_store::new_id(), message, Some(session.into())), now)
}

/// The step `name` asked for by a press on `m`, or a reply to it, about the
/// repository it says, else about its session's.
fn step(dir: &Path, m: &super::Said, name: String, which: Which, message: i64, now: Timestamp) -> std::io::Result<()> {
    let want = Asked::step(name, which).want(gruntas_store::new_id(), message, m.session.clone());
    told(dir, Want { repo: m.repo.clone(), ..want }, now)
}

/// `w` kept, or said that it can't be.
fn told(dir: &Path, w: Want, now: Timestamp) -> std::io::Result<()> {
    keep(dir, w, now).or_else(|_| plain(dir, UNSAVED, now))
}

/// Whether `update` is about one of this module's messages, or asks a
/// session's own message (`ChatItem::Session`) to ship.
pub fn ours(dir: &Path, update: &ChatUpdate, now: Timestamp) -> bool {
    match &update.input {
        ChatInput::Button { reference, .. } => Press::parse(reference).is_some(),
        ChatInput::Reply { item: Some(ChatItem::Decision { decision }), .. } => read(dir).is_ok_and(|s| s.said.iter().any(|m| m.id == *decision)),
        ChatInput::Reply { item: Some(ChatItem::Session { session }), text, .. } => asked(dir, text).is_some() && kept(dir, now).is_ok_and(|s| s.delivers(session, now)),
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
        (Press::Pick(i), _) => match (m.picks.get(usize::from(i)), &m.step) {
            (Some(repo), Some(name)) => step(dir, &super::Said { repo: Some(repo.clone()), ..m.clone() }, name.clone(), Which::default(), to, now),
            (Some(session), None) => pressed(dir, session, to, now),
            (None, _) => plain(dir, GONE, now),
        },
        (Press::Step(name), _) if m.repo.is_some() || m.session.is_some() => step(dir, m, name, Which::default(), to, now),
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

/// A reply to one of this module's messages: to ship, a step, which one, where
/// it stands, or, about one session, what to do next.
fn answered(dir: &Path, m: &super::Said, message: i64, text: &str, direct: Direct<'_>, now: Timestamp) -> std::io::Result<()> {
    let its = asked(dir, text).and_then(|a| Some((a.step?, a.which)));
    if let (Some(_), Some((name, which))) = (&m.repo, its) {
        return step(dir, m, name, which, message, now);
    }
    match (&m.session, &m.step) {
        (Some(session), _) => replied(dir, session, message, text, now).unwrap_or_else(|| chat_route::to_session(dir, session, message, text, direct, now)),
        (None, Some(_)) => plain(dir, "Press the repository to run it for", now),
        (None, None) if m.repo.is_some() => plain(dir, "Nothing reads a reply here. Send that as a message of its own", now),
        // "Which one?": "the login test one", "42".
        (None, None) => match ship::picks(text) {
            Some(which) => told(dir, Asked::ship(which).want(gruntas_store::new_id(), message, None), now),
            None => plain(dir, "Press the one to ship, or reply with its number", now),
        },
    }
}
