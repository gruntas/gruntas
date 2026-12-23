//! Chat routing on the daemon (the Direction spec: D5, D12, D14, D16, D17,
//! R-DIR-14, R-DIR-16): the person's free text in the chat goes to the
//! action first (`gruntas_client::direction::Action`), and only what the
//! rules leave unplaced goes to the assistant.
//!
//! **One message per sentence** (R-DIR-14, D19). A placed sentence gets one
//! message, its *route line*, edited in place through everything after it:
//! the start's yes/no, the start, the message, an undo, a question's answer,
//! a failure's try again and the session's outcome. The line is kept here
//! (`LINES`) by its message's id, which is also the id of the item its
//! buttons and replies come back on (`ChatItem::Decision`, opaque to the
//! registry), with the sentence and the answers given so far, so each press
//! sends the same sentence again to the action with one more answer (the
//! action's own "answered by the same request sent again"). A route line
//! carries no machine label: the machine is named only when the work is
//! queued, cloning or asleep (D19, `direction::telegram`). `[Follow up]`
//! is the one exception: it opens a new turn, so it says a new message to
//! reply to, and the Done line stays as it was.
//!
//! **Undo (D12).** `[Wrong place]` and `[Not that one]` send the sentence
//! again with `Request::not` naming what to undo, and none of the answers
//! the undone request carried (`direction::Not`), so the action stops or
//! withdraws, then asks again: the sentence is kept.
//!
//! **Failover (D16).** A machine that is not the assistant's takes free
//! text only while it routes chats (`sync.routesChats`, on by default while
//! it accepts work): the registry may hand it text whatever its flag says,
//! so the machine enforces its own setting (`Host::routes_chats`). Placed
//! text starts or steers from here. Unplaced text is left unacknowledged
//! with the registry, and the chat is told once that it waits (`WAITING`
//! remembers it was, across a restart). The registry's half (U12): an
//! unacknowledged update of free text is the assistant's machine's when it
//! returns (`chat::Link::ack`); this machine answers it too if it becomes
//! the assistant's first.
//!
//! **The pin (D17).** On the assistant's machine, the count of sessions is
//! one message, sent and pinned once (`ChatSend::Pin`), then edited in place
//! when the count changes (`PIN`). A machine no longer the assistant's
//! edits its pin to say the count moved, and keeps it no longer.
//!
//! Nothing here logs what the person wrote.

use gruntas_client::chat::{Button, ChatInput, ChatItem, ChatSend, ChatUpdate, VIA};
use gruntas_client::direction::hooks::{HeldSession, Outcome};
use gruntas_client::direction::telegram::{self, Counts, Said, Tap};
use gruntas_client::direction::{
    Act, Answer, AskKind, Decision, Entrance, Intent, Not, Origin, ReplyTo, Request, Undo,
};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The route lines this machine said, by their message's id.
pub const LINES: &str = "chat-lines.json";
/// The pinned count's message: its id and what it says.
pub const PIN: &str = "chat-pin.json";
/// How long a route line is kept: a session's Done can come days after its
/// start.
const KEPT: jiff::SignedDuration = jiff::SignedDuration::from_hours(14 * 24);
/// The most route lines kept; past it the oldest go.
const MOST: usize = 500;
/// Held while `LINES` or `PIN` is read and written again: the daemon's two
/// desks both write lines.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What a press or a reply says on a machine that no longer routes chats.
pub const NOT_ROUTING: &str =
    "This machine no longer takes your chats. Send it again as a new message";

/// The action, as the chat hands it a request: `Host::direct`.
pub type Direct<'a> = &'a dyn Fn(Request) -> Decision;

/// One route line: the sentence, what was answered, and what it shows now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    /// Its message's id, and its item's.
    pub id: String,
    /// The person's chat message the sentence came in: the request's
    /// origin, which outcomes go back to (D14).
    pub message: i64,
    pub sentence: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not: Option<Not>,
    /// A reply or a follow-up: the session it continues (D5, rule 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// What it shows: the action's last decision; none for a follow-up's
    /// prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    /// The session it is about, once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The session's title and project, for its outcome and a follow-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The session's outcome, once it said one: it shows that instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// When it was said first, RFC 3339.
    pub at: String,
}

impl Line {
    fn new(message: i64, sentence: &str, now: Timestamp) -> Line {
        Line {
            id: uuid(),
            message,
            sentence: sentence.to_string(),
            answers: Vec::new(),
            not: None,
            reply_to: None,
            decision: None,
            session: None,
            title: None,
            project: None,
            outcome: None,
            at: now.to_string(),
        }
    }

    /// The request this line sends the action: its sentence, from the chat,
    /// with what was answered and undone so far.
    fn request(&self) -> Request {
        let mut r = Request::new(self.sentence.clone(), Entrance::Chat);
        r.origin = Some(Origin::Chat {
            chat: VIA.into(),
            message: self.message,
        });
        r.answers = self.answers.clone();
        r.not = self.not.clone();
        r.reply_to = self
            .reply_to
            .clone()
            .map(|session| ReplyTo::Session { session });
        r
    }

    /// `d` shown from now on, and the session it names remembered.
    fn shows(&mut self, d: Decision) {
        if let Decision::Started(s) | Decision::Sent(s) = &d {
            (self.session, self.title, self.project) = (
                Some(s.session.clone()),
                Some(s.title.clone()),
                Some(s.project.clone()),
            );
        }
        self.decision = Some(d);
    }

    fn said(&self) -> Said {
        if let Some(o) = &self.outcome {
            return telegram::outcome(
                o,
                self.title.as_deref().unwrap_or_default(),
                self.project.as_deref().unwrap_or_default(),
            );
        }
        match &self.decision {
            Some(d) => telegram::said(d),
            None => Said {
                text: telegram::follow_up(self.title.as_deref().unwrap_or_default()),
                buttons: Vec::new(),
            },
        }
    }
}

/// The route lines, oldest first.
#[derive(Default, Serialize, Deserialize)]
struct Lines {
    #[serde(default)]
    lines: Vec<Line>,
}

impl Lines {
    /// As kept, less those older than `KEPT`; none when unreadable.
    fn load(dir: &Path, now: Timestamp) -> Lines {
        let mut l: Lines = std::fs::read(dir.join(LINES))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        l.lines
            .retain(|x| x.at.parse::<Timestamp>().is_ok_and(|at| now < at + KEPT));
        l
    }
}

/// The route line `id`, when this machine said it.
pub fn line(dir: &Path, id: &str, now: Timestamp) -> Option<Line> {
    Lines::load(dir, now).lines.into_iter().find(|l| l.id == id)
}

/// `line` kept, in place of one kept under its id.
fn keep(dir: &Path, line: &Line, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    match all.lines.iter_mut().find(|l| l.id == line.id) {
        Some(l) => *l = line.clone(),
        None => all.lines.push(line.clone()),
    }
    let over = all.lines.len().saturating_sub(MOST);
    all.lines.drain(..over);
    let b = serde_json::to_vec(&all).map_err(std::io::Error::other)?;
    crate::daemon::registry::write_private(dir, LINES, &b)
}

fn buttons(s: &Said) -> Vec<Button> {
    s.buttons
        .iter()
        .map(|b| Button::Press {
            text: b.text.clone(),
            reference: b.tap.reference(),
        })
        .collect()
}

/// `line` said: its first message, or an edit of it (one message per
/// sentence). Kept first, so a press on it finds it.
fn say(dir: &Path, line: &Line, first: bool, now: Timestamp) -> std::io::Result<()> {
    keep(dir, line, now)?;
    let s = line.said();
    let send = if first {
        ChatSend::Message {
            id: line.id.clone(),
            label: None,
            text: s.text.clone(),
            buttons: buttons(&s),
            item: Some(ChatItem::Decision {
                decision: line.id.clone(),
            }),
            ring: None,
        }
    } else {
        ChatSend::Edit {
            of: line.id.clone(),
            label: None,
            text: s.text.clone(),
            buttons: buttons(&s),
        }
    };
    super::follow::say(dir, send, now)
}

/// A message of words, with no buttons and no item.
fn plain(dir: &Path, text: &str, now: Timestamp) -> std::io::Result<()> {
    super::follow::say(
        dir,
        ChatSend::Message {
            id: uuid(),
            label: None,
            text: text.to_string(),
            buttons: Vec::new(),
            item: None,
            ring: None,
        },
        now,
    )
}

/// `r` handed to the action, once it is held to what a host holds every
/// request to (`Request::newer`, `Request::unfit`), as the machine-to-
/// machine entry holds it: the chat's text is unsigned. Why not, as the
/// one line the chat says instead; the action is never called.
fn ask(direct: Direct<'_>, r: Request) -> Result<Decision, String> {
    if let Some(what) = r.newer() {
        return Err(format!(
            "This machine can't read {what}. Update gruntas on it"
        ));
    }
    if let Some(why) = r.unfit() {
        return Err(format!(
            "That can't be sent: {}",
            gruntas_client::lists::clean(&why)
        ));
    }
    Ok(direct(r))
}

/// Free text, `text` in the person's message `message`, handed to the
/// action first (D5): placed, its route line is said; refused before the
/// action (`ask`), its one line. Whether it is unplaced, which says
/// nothing and is the assistant's. An error once the action was handed it
/// is never unplaced: the action may have acted.
pub fn take(
    dir: &Path,
    text: &str,
    message: i64,
    direct: Direct<'_>,
    now: Timestamp,
) -> std::io::Result<bool> {
    let mut line = Line::new(message, text, now);
    let d = match ask(direct, line.request()) {
        Ok(d) => d,
        Err(why) => return plain(dir, &why, now).map(|()| false),
    };
    if d == Decision::Unplaced {
        return Ok(true);
    }
    line.shows(d);
    say(dir, &line, true, now)?;
    Ok(false)
}

/// The updates whose unplaced text this machine told the chat waits for
/// the assistant (D16), by id, with when: left unacknowledged with the
/// registry, which hands them to the assistant's machine, and neither
/// routed nor said again here, after a restart too.
pub const WAITING: &str = "chat-waiting.json";
/// How long a text is remembered as said to wait: as long as the registry
/// holds an update unacknowledged.
const WAITS: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);
const MOST_WAITING: usize = 200;

fn waiting_all(dir: &Path, now: Timestamp) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = std::fs::read(dir.join(WAITING))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    all.retain(|(_, at)| at.parse::<Timestamp>().is_ok_and(|at| now < at + WAITS));
    all
}

/// Whether the chat was told the update `id` waits for the assistant.
pub fn waits(dir: &Path, id: &str, now: Timestamp) -> bool {
    waiting_all(dir, now).iter().any(|(x, _)| x == id)
}

/// The update `id` remembered as said to wait (`WAITING`); the oldest go
/// past `MOST_WAITING`.
pub fn wait(dir: &Path, id: &str, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = waiting_all(dir, now);
    if all.iter().any(|(x, _)| x == id) {
        return Ok(());
    }
    all.push((id.to_string(), now.to_string()));
    let over = all.len().saturating_sub(MOST_WAITING);
    all.drain(..over);
    let b = serde_json::to_vec(&all).map_err(std::io::Error::other)?;
    crate::daemon::registry::write_private_synced(dir, WAITING, &b)
}

/// What unplaced text says on a machine that is not the assistant's (D16):
/// that it waits for the assistant on `assistant`, its machine.
pub fn waiting(dir: &Path, assistant: Option<&str>, now: Timestamp) -> std::io::Result<()> {
    plain(dir, &telegram::waiting(assistant), now)
}

/// Whether `update` is about one of this machine's route lines: a press of
/// one of their buttons, or a reply to one.
pub fn ours(dir: &Path, update: &ChatUpdate, now: Timestamp) -> bool {
    match &update.input {
        ChatInput::Button { reference, .. } => Tap::parse(reference).is_some(),
        ChatInput::Reply {
            item: Some(ChatItem::Decision { decision }),
            ..
        } => line(dir, decision, now).is_some(),
        _ => false,
    }
}

/// A press of a route line's button, or a reply to one, taken: the same
/// sentence sent again with what the press adds, and the line edited with
/// the action's decision. A press that no longer fits what the line shows
/// does nothing. Whether what it says was kept: the desk takes the update
/// before this runs, so it acts at most once either way.
///
/// `routes`: whether this machine routes the person's chats now (it is the
/// assistant's, or `Host::routes_chats`). A machine that does not takes
/// only what reduces, whatever the registry hands it: `[Stop]`, `[Wrong
/// place]`, `[Not that one]` and `[Open PR #N]`; anything else is answered
/// with one line, and runs nothing (D16).
pub fn press(
    dir: &Path,
    update: &ChatUpdate,
    direct: Direct<'_>,
    routes: bool,
    now: Timestamp,
) -> bool {
    if !routes {
        let reduces = match &update.input {
            ChatInput::Button { reference, .. } => matches!(
                Tap::parse(reference),
                Some(Tap::Stop | Tap::WrongPlace | Tap::NotThatOne | Tap::OpenPr)
            ),
            _ => false,
        };
        if !reduces {
            return plain(dir, NOT_ROUTING, now).is_ok();
        }
    }
    let done = match &update.input {
        ChatInput::Button {
            reference,
            item: ChatItem::Decision { decision },
            ..
        } => match (Tap::parse(reference), line(dir, decision, now)) {
            (Some(tap), Some(line)) => tapped(dir, line, tap, direct, now),
            _ => plain(dir, "This is no longer open.", now),
        },
        ChatInput::Button { .. } => plain(dir, "This is no longer open.", now),
        ChatInput::Reply {
            message,
            text,
            item: Some(ChatItem::Decision { decision }),
            ..
        } => match line(dir, decision, now) {
            Some(line) => replied(dir, line, *message, text, direct, now),
            None => return true,
        },
        _ => return true,
    };
    done.is_ok()
}

/// The action's decision on `$r` (`ask`); refused, its one line said and
/// the function returns.
macro_rules! asked {
    ($dir:expr, $direct:expr, $now:expr, $r:expr) => {
        match ask($direct, $r) {
            Ok(d) => d,
            Err(why) => return plain($dir, &why, $now),
        }
    };
}

fn tapped(
    dir: &Path,
    mut line: Line,
    tap: Tap,
    direct: Direct<'_>,
    now: Timestamp,
) -> std::io::Result<()> {
    // Only a button the line shows now: a Stop on a line showing Sent to,
    // or one already showing Stopped, does nothing.
    if !line.said().buttons.iter().any(|b| b.tap == tap) {
        return Ok(());
    }
    if let Some(o) = &line.outcome {
        return match tap {
            Tap::OpenPr => match telegram::pr_link(o) {
                Some(url) => plain(dir, &url, now),
                None => Ok(()),
            },
            Tap::FollowUp => {
                let mut prompt = Line::new(line.message, "", now);
                (
                    prompt.reply_to,
                    prompt.session,
                    prompt.title,
                    prompt.project,
                ) = (
                    line.session.clone(),
                    line.session.clone(),
                    line.title.clone(),
                    line.project.clone(),
                );
                say(dir, &prompt, true, now)
            }
            _ => Ok(()),
        };
    }
    let Some(shown) = line.decision.clone() else {
        return Ok(());
    };
    match (&shown, tap) {
        (Decision::Asked(a), Tap::Start | Tap::Elsewhere | Tap::Pick(_)) => {
            let Some(answer) = telegram::answer(a, tap) else {
                return Ok(());
            };
            line.answers.retain(|x| x.kind != answer.kind);
            line.answers.push(answer);
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Started(s), Tap::Stop) => {
            let mut r = line.request();
            (r.sentence, r.intent, r.reply_to, r.answers, r.not) = (
                String::new(),
                Some(Intent::Stop),
                Some(ReplyTo::Session {
                    session: s.session.clone(),
                }),
                Vec::new(),
                None,
            );
            line.shows(asked!(dir, direct, now, r));
        }
        // D12: undo, then ask again with the sentence kept and none of the
        // undone request's answers.
        (Decision::Started(s), Tap::WrongPlace) => {
            (line.not, line.answers, line.reply_to) = (
                Some(Not {
                    session: s.session.clone(),
                    undo: Undo::Start,
                }),
                Vec::new(),
                None,
            );
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Sent(s), Tap::NotThatOne) if s.act == Act::Message => {
            let Some(message) = s.message.clone() else {
                return Ok(());
            };
            (line.not, line.answers, line.reply_to) = (
                Some(Not {
                    session: s.session.clone(),
                    undo: Undo::Message { message },
                }),
                Vec::new(),
                None,
            );
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Refused(_), Tap::TryAgain) => {
            line.shows(asked!(dir, direct, now, line.request()))
        }
        _ => return Ok(()),
    }
    say(dir, &line, false, now)
}

/// A reply to a route line: an answer to its question when it offered no
/// choices; otherwise a new sentence of its own, continuing the line's
/// session when it has one (D5, rule 1; D14: a reply to Done continues the
/// same session).
fn replied(
    dir: &Path,
    mut line: Line,
    message: i64,
    text: &str,
    direct: Direct<'_>,
    now: Timestamp,
) -> std::io::Result<()> {
    // Only [Start] and [Somewhere else] answer a confirm: a word typed
    // there never does (D3).
    if line.outcome.is_none()
        && let Some(Decision::Asked(a)) = &line.decision
        && a.choices.is_empty()
        && !matches!(a.kind, AskKind::Unknown | AskKind::ConfirmStart)
    {
        let kind = a.kind;
        line.answers.retain(|x| x.kind != kind);
        line.answers.push(Answer {
            kind,
            choice: text.to_string(),
        });
        line.shows(asked!(dir, direct, now, line.request()));
        return say(dir, &line, false, now);
    }
    let mut next = Line::new(message, text, now);
    next.reply_to = line.session.clone();
    let d = asked!(dir, direct, now, next.request());
    if d == Decision::Unplaced {
        return plain(dir, "Send that as a message of its own, not a reply.", now);
    }
    next.shows(d);
    say(dir, &next, true, now)
}

/// A session's outcome (D14), said where it was asked: the route line that
/// started or messaged `held` edited to Done (with its PR) or why not, and
/// `[Follow up]`; a new message when this machine has no such line. Only
/// for a session asked from the chat (its origin is the chat's). Called on
/// the machine that said the line (outcomes, U09).
pub fn outcome(dir: &Path, o: &Outcome, held: &HeldSession, now: Timestamp) -> std::io::Result<()> {
    let Some(Origin::Chat { chat, message }) = &held.origin else {
        return Ok(());
    };
    if chat != VIA {
        return Ok(());
    }
    let found = Lines::load(dir, now)
        .lines
        .into_iter()
        .rev()
        .find(|l| l.session.as_deref() == Some(held.session.as_str()) && l.decision.is_some());
    let first = found.is_none();
    let mut line = found.unwrap_or_else(|| Line::new(*message, "", now));
    (line.session, line.title, line.project, line.outcome) = (
        Some(held.session.clone()),
        Some(held.title.clone()),
        Some(held.project.clone()),
        Some(o.clone()),
    );
    say(dir, &line, first, now)
}

/// Whether this machine said a route line that started or messaged
/// `session`: its outcome edits that line.
pub fn has_line(dir: &Path, session: &str, now: Timestamp) -> bool {
    Lines::load(dir, now)
        .lines
        .iter()
        .any(|l| l.session.as_deref() == Some(session) && l.decision.is_some())
}

/// The pinned count's message, as kept.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Pinned {
    id: String,
    text: String,
    /// Whether its `Pin` was said: one that failed is said again.
    #[serde(default)]
    pinned: bool,
}

fn pinned_write(dir: &Path, p: &Pinned) -> std::io::Result<()> {
    let b = serde_json::to_vec(p).map_err(std::io::Error::other)?;
    crate::daemon::registry::write_private(dir, PIN, &b)
}

/// What the pinned count says once this machine is no longer the
/// assistant's: the new one pins its own.
pub const PIN_MOVED: &str = "The count moved with the assistant to its machine";

/// The pinned count (D17) said as `counts` says it: sent and pinned once,
/// then edited in place when it changes, never sent again; a pin that
/// could not be said is said again. Nothing while it was never pinned and
/// nothing runs.
pub fn pin(dir: &Path, counts: Counts, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let kept: Option<Pinned> = std::fs::read(dir.join(PIN))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let text = counts.pin();
    let mut p = match kept {
        Some(p) if p.text == text && p.pinned => return Ok(()),
        Some(p) if p.text == text => p,
        Some(p) => {
            super::follow::say(
                dir,
                ChatSend::Edit {
                    of: p.id.clone(),
                    label: None,
                    text: text.clone(),
                    buttons: Vec::new(),
                },
                now,
            )?;
            let p = Pinned { text, ..p };
            pinned_write(dir, &p)?;
            p
        }
        None if counts == Counts::default() => return Ok(()),
        None => {
            let id = uuid();
            super::follow::say(
                dir,
                ChatSend::Message {
                    id: id.clone(),
                    label: None,
                    text: text.clone(),
                    buttons: Vec::new(),
                    item: None,
                    ring: None,
                },
                now,
            )?;
            // Kept as soon as it is said, so a failure after never says a
            // second one.
            let p = Pinned {
                id,
                text,
                pinned: false,
            };
            pinned_write(dir, &p)?;
            p
        }
    };
    if !p.pinned {
        super::follow::say(dir, ChatSend::Pin { of: p.id.clone() }, now)?;
        p.pinned = true;
        pinned_write(dir, &p)?;
    }
    Ok(())
}

/// The pinned count let go on a machine no longer the assistant's (D17):
/// its message says where the count went, and it is kept no longer, so the
/// count is pinned afresh if the assistant comes back.
pub fn unpin(dir: &Path, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let Some(p) = std::fs::read(dir.join(PIN))
        .ok()
        .and_then(|b| serde_json::from_slice::<Pinned>(&b).ok())
    else {
        return Ok(());
    };
    super::follow::say(
        dir,
        ChatSend::Edit {
            of: p.id,
            label: None,
            text: PIN_MOVED.into(),
            buttons: Vec::new(),
        },
        now,
    )?;
    std::fs::remove_file(dir.join(PIN))
}

fn uuid() -> String {
    let h = gruntas_client::e2e::hex(&gruntas_client::e2e::random::<16>());
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}
