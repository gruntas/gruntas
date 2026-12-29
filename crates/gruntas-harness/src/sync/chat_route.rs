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
//! opens a new turn, so it says a new message to reply to, and the message
//! it is on stays as it was.
//!
//! **An end is a new message** (`outcome`). Telegram rings for a message
//! and never for an edit, so a session that is done, failed or crashed is
//! said once more, as a message of its own with the outcome's buttons. It
//! is kept among the lines, with no decision: a press or a reply on it goes
//! where one on a route line does. The route line is edited to the same
//! words, without buttons. A stop is only the edit. A turn may end before
//! the line that began it is kept: that line is said with its end (`say`).
//!
//! **Taken up again** (`End::Resumed`). A session a restart, a crash or a
//! hang cut short is said once more too, on a line of its own that shows it
//! at work (`Line::resumed`), with `[Stop]`; its end edits that line as any
//! other. One given up on (`End::GaveUp`) ends as a failure does, with
//! `[Try again]`: the session told to go on, on a new line.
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
//! when the count changes (`PIN`). A pin the registry refused (one from
//! before pins, say) leaves the message unpinned: it is still edited, and
//! asked to be pinned again no more than once a day (`PIN_AGAIN`). A
//! machine no longer the assistant's edits its message to say the count
//! moved, and keeps it no longer; the registry unpins it as it pins the
//! new machine's.
//!
//! Nothing here logs what the person wrote.

use crate::daemon::lasting;
use gruntas_client::chat::{Button, ChatInput, ChatItem, ChatSend, ChatUpdate, VIA};
use gruntas_client::direction::hooks::{End, HeldSession, Outcome, GO_ON};
use gruntas_client::direction::telegram::{self, Counts, Said, Tap};
use gruntas_client::direction::{Act, Answer, AskKind, Decision, Entrance, Intent, Not, Origin, ReplyTo, Request, SessionState, Undo};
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
pub const NOT_ROUTING: &str = "This machine no longer takes your chats. Send it again as a new message";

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
    /// prompt, nor for the message that says an end.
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
    /// Its outcome was said as a message of its own, which has the buttons:
    /// this line shows none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told_below: bool,
    /// It said the session was taken up again: what it shows until the
    /// session ends or is stopped, in place of its decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<Outcome>,
    /// When it was said first, RFC 3339.
    pub at: String,
}

impl Line {
    fn new(message: i64, sentence: &str, now: Timestamp) -> Line {
        Line { id: uuid(), message, sentence: sentence.to_string(), answers: Vec::new(), not: None, reply_to: None, decision: None, session: None, title: None, project: None, outcome: None, told_below: false, resumed: None, at: now.to_string() }
    }

    /// The request this line sends the action: its sentence, from the chat,
    /// with what was answered and undone so far.
    fn request(&self) -> Request {
        let mut r = Request::new(self.sentence.clone(), Entrance::Chat);
        r.origin = Some(Origin::Chat { chat: VIA.into(), message: self.message });
        r.answers = self.answers.clone();
        r.not = self.not.clone();
        r.reply_to = self.reply_to.clone().map(|session| ReplyTo::Session { session });
        r
    }

    /// `d` shown from now on, and the session it names remembered.
    fn shows(&mut self, d: Decision) {
        if let Decision::Started(s) | Decision::Sent(s) = &d {
            (self.session, self.title, self.project) = (Some(s.session.clone()), Some(s.title.clone()), Some(s.project.clone()));
        }
        self.decision = Some(d);
        self.resumed = None;
    }

    /// `held`'s end `o` shown from now on.
    fn ends(&mut self, o: &Outcome, held: &HeldSession) {
        (self.session, self.title, self.project, self.outcome) = (Some(held.session.clone()), Some(held.title.clone()), Some(held.project.clone()), Some(o.clone()));
    }

    /// Whether it shows a session at work: started, messaged or stopped,
    /// and not a question, a refusal or a message taken back.
    fn works(&self) -> bool {
        matches!(&self.decision, Some(Decision::Started(_))) || matches!(&self.decision, Some(Decision::Sent(s)) if s.act != Act::Withdraw)
    }

    /// Whether it is the message that said a session's end (`outcome`).
    fn says_an_end(&self) -> bool {
        self.decision.is_none() && self.outcome.is_some()
    }

    fn said(&self) -> Said {
        if let Some(o) = self.outcome.as_ref().or(self.resumed.as_ref()) {
            let s = telegram::outcome(o, self.title.as_deref().unwrap_or_default(), self.project.as_deref().unwrap_or_default());
            return if self.told_below { Said { buttons: Vec::new(), ..s } } else { s };
        }
        match &self.decision {
            Some(d) => telegram::said(d),
            None => Said { text: telegram::follow_up(self.title.as_deref().unwrap_or_default()), buttons: Vec::new() },
        }
    }

    /// Its message, said first.
    fn first(&self) -> ChatSend {
        let s = self.said();
        ChatSend::Message { id: self.id.clone(), label: None, buttons: buttons(&s), text: s.text, item: Some(ChatItem::Decision { decision: self.id.clone() }), ring: None }
    }

    /// Its message, edited to what it shows now.
    fn edit(&self) -> ChatSend {
        let s = self.said();
        ChatSend::Edit { of: self.id.clone(), label: None, buttons: buttons(&s), text: s.text }
    }
}

/// The route lines, oldest first.
#[derive(Default, Deserialize)]
struct Lines {
    #[serde(default)]
    lines: Vec<Line>,
}

impl Lines {
    /// As kept, less those older than `KEPT`; none when unreadable.
    fn load(dir: &Path, now: Timestamp) -> Lines {
        let mut l: Lines = std::fs::read(lasting::path(dir, LINES)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        l.lines.retain(|x| x.at.parse::<Timestamp>().is_ok_and(|at| now < at + KEPT));
        l
    }

    /// Kept, less the oldest past `MOST`. Called with `WRITING` held.
    fn save(&self, dir: &Path) -> std::io::Result<()> {
        let over = self.lines.len().saturating_sub(MOST);
        let b = serde_json::to_vec(&serde_json::json!({ "lines": &self.lines[over..] })).map_err(std::io::Error::other)?;
        crate::daemon::registry::write_private(&lasting::at(dir, LINES), LINES, &b)
    }

    /// Whether `session`'s end `o` was said already: by the end's own id,
    /// or, with none, as what the session's latest line shows, which a
    /// sentence that continued it since is not.
    fn told(&self, session: &str, o: &Outcome) -> bool {
        let mut lines = self.lines.iter().rev().filter(|l| l.session.as_deref() == Some(session) && (l.outcome.is_some() || l.decision.is_some()));
        match &o.ended.id {
            Some(id) => lines.any(|l| l.outcome.as_ref().is_some_and(|x| x.ended.id.as_ref() == Some(id))),
            None => lines.next().is_some_and(|l| l.outcome.as_ref() == Some(o)),
        }
    }

    /// The messages that said an end, by their ids.
    fn ends(&self) -> Vec<String> {
        self.lines.iter().filter(|l| l.says_an_end()).map(|l| l.id.clone()).collect()
    }

    /// The end said of the work `line` shows, none of `since`: its
    /// session's; or, while it shows it waiting for its turn, the one its
    /// sentence began, whatever id that has since. One that came before the
    /// message `line` sent (both ids are in the order they were made) was
    /// only told late: an earlier turn's.
    fn ended(&self, line: &Line, since: &[String]) -> Option<&Line> {
        let waits = matches!(&line.decision, Some(Decision::Started(s)) if matches!(s.state, SessionState::Queued | SessionState::Cloning));
        let its = |e: &Line| e.session == line.session || (waits && e.message == line.message);
        let sent = match &line.decision {
            Some(Decision::Sent(s)) => s.message.as_deref(),
            _ => None,
        };
        let after = |e: &Line| match (e.outcome.as_ref().and_then(|o| o.ended.id.as_deref()), sent) {
            (Some(end), Some(sent)) => end > sent,
            _ => true,
        };
        if !line.works() || line.outcome.is_some() {
            return None;
        }
        self.lines.iter().rev().find(|e| e.says_an_end() && !since.contains(&e.id) && its(e) && after(e))
    }

    /// The route lines `held`'s end is shown on: each still showing it at
    /// work, or, with none, the latest that started or messaged it. With
    /// `waited`, also one from the person's message `message` that showed
    /// it waiting for its turn, under the id it had until it began.
    fn to_edit(&self, held: &HeldSession, message: i64, waited: bool) -> Vec<usize> {
        let waits = |l: &&Line| l.message == message && l.outcome.is_none() && matches!(&l.decision, Some(Decision::Started(s)) if matches!(s.state, SessionState::Queued | SessionState::Cloning));
        let was = self.lines.iter().find(waits).filter(|_| waited).and_then(|l| l.session.as_deref());
        let its = |l: &Line| l.works() && l.session.is_some() && (l.session.as_deref() == Some(held.session.as_str()) || l.session.as_deref() == was);
        let open: Vec<usize> = (0..self.lines.len()).filter(|&i| its(&self.lines[i]) && self.lines[i].outcome.is_none()).collect();
        if open.is_empty() { self.lines.iter().rposition(its).into_iter().collect() } else { open }
    }
}

/// The route line `id`, when this machine said it.
pub fn line(dir: &Path, id: &str, now: Timestamp) -> Option<Line> {
    Lines::load(dir, now).lines.into_iter().find(|l| l.id == id)
}

/// The messages that have said an end so far (`say`'s `since`).
fn ends(dir: &Path, now: Timestamp) -> Vec<String> {
    Lines::load(dir, now).ends()
}

fn buttons(s: &Said) -> Vec<Button> {
    s.buttons.iter().map(|b| Button::Press { text: b.text.clone(), reference: b.tap.reference() }).collect()
}

/// `line` said: its first message, or an edit of it (one message per
/// sentence). Kept first, in place of one kept under its id, so a press on
/// it finds it. `since`: the ends said before the action was asked. Its
/// work may have ended since, before there was a line to edit: it then
/// shows that end, never work that runs, with no button.
fn say(dir: &Path, line: &mut Line, first: bool, since: &[String], now: Timestamp) -> std::io::Result<()> {
    // Held until it is said: an end told meanwhile edits it after.
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    if let Some(e) = all.ended(line, since) {
        (line.session, line.title, line.project, line.outcome, line.told_below) = (e.session.clone(), e.title.clone(), e.project.clone(), e.outcome.clone(), true);
    }
    match all.lines.iter_mut().find(|l| l.id == line.id) {
        Some(l) => *l = line.clone(),
        None => all.lines.push(line.clone()),
    }
    all.save(dir)?;
    super::follow::say(dir, if first { line.first() } else { line.edit() }, now)
}

/// A message of words, with no buttons and no item.
fn plain(dir: &Path, text: &str, now: Timestamp) -> std::io::Result<()> {
    super::follow::say(dir, ChatSend::Message { id: uuid(), label: None, text: text.to_string(), buttons: Vec::new(), item: None, ring: None }, now)
}

/// `r` handed to the action, once it is held to what a host holds every
/// request to (`Request::newer`, `Request::unfit`), as the machine-to-
/// machine entry holds it: the chat's text is unsigned. Why not, as the
/// one line the chat says instead; the action is never called.
fn ask(direct: Direct<'_>, r: Request) -> Result<Decision, String> {
    if let Some(what) = r.newer() {
        return Err(format!("This machine can't read {what}. Update gruntas on it"));
    }
    if let Some(why) = r.unfit() {
        return Err(format!("That can't be sent: {}", gruntas_client::lists::clean(&why)));
    }
    Ok(direct(r))
}

/// Free text, `text` in the person's message `message`, handed to the
/// action first (D5): placed, its route line is said; refused before the
/// action (`ask`), its one line. Whether it is unplaced, which says
/// nothing and is the assistant's. An error once the action was handed it
/// is never unplaced: the action may have acted.
pub fn take(dir: &Path, text: &str, message: i64, direct: Direct<'_>, now: Timestamp) -> std::io::Result<bool> {
    let mut line = Line::new(message, text, now);
    let since = ends(dir, now);
    let d = match ask(direct, line.request()) {
        Ok(d) => d,
        Err(why) => return plain(dir, &why, now).map(|()| false),
    };
    if d == Decision::Unplaced {
        return Ok(true);
    }
    line.shows(d);
    say(dir, &mut line, true, &since, now)?;
    Ok(false)
}

/// The action's decision on a start the assistant asked for in `sentence`,
/// for the person's message `message`, that came once its run had stopped
/// waiting: said as a message of its own. A start gets its route line; what
/// started nothing says why, or what is still to be answered, and is sent
/// again by the person, as its run was told.
pub fn late(dir: &Path, sentence: &str, message: i64, d: &Decision, now: Timestamp) -> std::io::Result<()> {
    let quoted = super::chat_asks::quote(sentence);
    match d {
        Decision::Started(_) => {
            let mut line = Line::new(message, sentence, now);
            line.shows(d.clone());
            // A message has one start of the assistant's, so an end said for
            // it is that start's, whenever it was said.
            say(dir, &mut line, true, &[], now)
        }
        Decision::Asked(a) => plain(dir, &format!("Nothing was started yet for \"{quoted}\". {} Send it again with your answer in it", gruntas_client::lists::clean(&a.question)), now),
        d => plain(dir, &format!("Nothing was started for \"{quoted}\".\n{}", telegram::said(d).text), now),
    }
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
    let mut all: Vec<(String, String)> = std::fs::read(lasting::path(dir, WAITING)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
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
    crate::daemon::registry::write_private_synced(&lasting::at(dir, WAITING), WAITING, &b)
}

/// What unplaced text says on a machine that is not the assistant's (D16):
/// that it waits for the assistant on `assistant`, its machine.
pub fn waiting(dir: &Path, assistant: Option<&str>, now: Timestamp) -> std::io::Result<()> {
    plain(dir, &telegram::waiting(assistant), now)
}

/// Whether `update` is about one of this machine's route lines: a press of
/// one of their buttons, or a reply to one.
pub fn ours(dir: &Path, update: &ChatUpdate, now: Timestamp) -> bool {
    if super::ship::chat::ours(dir, update, now) {
        return true;
    }
    match &update.input {
        ChatInput::Button { reference, .. } => Tap::parse(reference).is_some(),
        ChatInput::Reply { item: Some(ChatItem::Decision { decision }), .. } => line(dir, decision, now).is_some(),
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
pub fn press(dir: &Path, update: &ChatUpdate, direct: Direct<'_>, routes: bool, now: Timestamp) -> bool {
    if !routes {
        let reduces = match &update.input {
            ChatInput::Button { reference, .. } => matches!(Tap::parse(reference), Some(Tap::Stop | Tap::WrongPlace | Tap::NotThatOne | Tap::OpenPr)),
            _ => false,
        };
        if !reduces {
            return plain(dir, NOT_ROUTING, now).is_ok();
        }
    }
    if let Some(done) = super::ship::chat::press(dir, update, direct, now) {
        return done.is_ok();
    }
    let since = ends(dir, now);
    let done = match &update.input {
        ChatInput::Button { reference, item: ChatItem::Decision { decision }, .. } => match (Tap::parse(reference), line(dir, decision, now)) {
            (Some(tap), Some(line)) => tapped(dir, line, tap, direct, &since, now),
            _ => plain(dir, "This is no longer open.", now),
        },
        ChatInput::Button { .. } => plain(dir, "This is no longer open.", now),
        ChatInput::Reply { message, text, item: Some(ChatItem::Decision { decision }), .. } => match line(dir, decision, now) {
            Some(line) => replied(dir, line, (*message, text), direct, &since, now),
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

fn tapped(dir: &Path, mut line: Line, tap: Tap, direct: Direct<'_>, since: &[String], now: Timestamp) -> std::io::Result<()> {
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
            // Asks to ship it (OC12): the approval is Face ID's.
            Tap::Ship => match &line.session {
                Some(session) => super::ship::chat::pressed(dir, session, line.message, now),
                None => Ok(()),
            },
            // Its session told to go on, once: this message gives up its
            // button, and a new one says what came of it.
            Tap::TryAgain => {
                line.told_below = true;
                say(dir, &mut line, false, since, now)?;
                let mut again = Line::new(line.message, GO_ON, now);
                again.reply_to = line.session.clone();
                again.shows(asked!(dir, direct, now, again.request()));
                say(dir, &mut again, true, since, now)
            }
            Tap::FollowUp => {
                let mut prompt = Line::new(line.message, "", now);
                (prompt.reply_to, prompt.session, prompt.title, prompt.project) = (line.session.clone(), line.session.clone(), line.title.clone(), line.project.clone());
                say(dir, &mut prompt, true, since, now)
            }
            _ => Ok(()),
        };
    }
    let Some(shown) = line.decision.clone() else { return Ok(()) };
    match (&shown, tap) {
        (Decision::Asked(a), Tap::Start | Tap::Elsewhere | Tap::Pick(_)) => {
            let Some(answer) = telegram::answer(a, tap) else { return Ok(()) };
            line.answers.retain(|x| x.kind != answer.kind);
            line.answers.push(answer);
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Started(s), Tap::Stop) => {
            let mut r = line.request();
            (r.sentence, r.intent, r.reply_to, r.answers, r.not) = (String::new(), Some(Intent::Stop), Some(ReplyTo::Session { session: s.session.clone() }), Vec::new(), None);
            line.shows(asked!(dir, direct, now, r));
        }
        // D12: undo, then ask again with the sentence kept and none of the
        // undone request's answers.
        (Decision::Started(s), Tap::WrongPlace) => {
            (line.not, line.answers, line.reply_to) = (Some(Not { session: s.session.clone(), undo: Undo::Start }), Vec::new(), None);
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Sent(s), Tap::NotThatOne) if s.act == Act::Message => {
            let Some(message) = s.message.clone() else { return Ok(()) };
            (line.not, line.answers, line.reply_to) = (Some(Not { session: s.session.clone(), undo: Undo::Message { message } }), Vec::new(), None);
            line.shows(asked!(dir, direct, now, line.request()));
        }
        (Decision::Refused(_), Tap::TryAgain) => line.shows(asked!(dir, direct, now, line.request())),
        _ => return Ok(()),
    }
    say(dir, &mut line, false, since, now)
}

/// A reply to a route line: an answer to its question when it offered no
/// choices; otherwise a new sentence of its own, continuing the line's
/// session when it has one (D5, rule 1; D14: a reply to Done continues the
/// same session).
fn replied(dir: &Path, mut line: Line, (message, text): (i64, &str), direct: Direct<'_>, since: &[String], now: Timestamp) -> std::io::Result<()> {
    // Only [Start] and [Somewhere else] answer a confirm: a word typed
    // there never does (D3).
    if line.outcome.is_none()
        && let Some(Decision::Asked(a)) = &line.decision
        && a.choices.is_empty()
        && !matches!(a.kind, AskKind::Unknown | AskKind::ConfirmStart)
    {
        let kind = a.kind;
        line.answers.retain(|x| x.kind != kind);
        line.answers.push(Answer { kind, choice: text.to_string() });
        line.shows(asked!(dir, direct, now, line.request()));
        return say(dir, &mut line, false, since, now);
    }
    // "Ship it", or "why isn't it merged?": never the session's (OC12).
    if let Some(done) = line.session.as_deref().and_then(|s| super::ship::chat::replied(dir, s, message, text, now)) {
        return done;
    }
    let mut next = Line::new(message, text, now);
    next.reply_to = line.session.clone();
    let d = asked!(dir, direct, now, next.request());
    if d == Decision::Unplaced {
        return plain(dir, "Send that as a message of its own, not a reply.", now);
    }
    next.shows(d);
    say(dir, &mut next, true, since, now)
}

/// `text`, from the person's message `message`, sent to `session` as a reply
/// to a line about it is, on a line of its own (a ship's `[Send to the
/// session]`, and a reply to what a ship said).
pub fn to_session(dir: &Path, session: &str, message: i64, text: &str, direct: Direct<'_>, now: Timestamp) -> std::io::Result<()> {
    let since = ends(dir, now);
    let mut line = Line::new(message, text, now);
    line.reply_to = Some(session.to_string());
    line.shows(asked!(dir, direct, now, line.request()));
    say(dir, &mut line, true, &since, now)
}

/// A session's outcome (D14), said where it was asked, for a session asked
/// from the chat (its origin is the chat's), on the machine that runs it
/// (outcomes, U09).
///
/// - Every route line still showing the session at work is edited to the
///   outcome, or, with none, its latest.
/// - Done, failed or crashed is also said as a message of its own, with the
///   outcome's buttons, which the edited lines then leave to it: an edit
///   makes no phone ring. Once per end (`Lines::told`).
/// - A stop is the person's own: the lines are edited, and nothing new said.
/// - One taken up again is no end: a line of its own says so, at work, and
///   those that show it at work stay as they are.
pub fn outcome(dir: &Path, o: &Outcome, held: &HeldSession, now: Timestamp) -> std::io::Result<()> {
    let Some(Origin::Chat { chat, message }) = &held.origin else { return Ok(()) };
    if chat != VIA {
        return Ok(());
    }
    // Held from the read to the write: the same end reported twice at once
    // is said once.
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    if all.told(&held.session, o) {
        return Ok(());
    }
    let before = Lines { lines: all.lines.clone() };
    if o.ended.end == End::Resumed {
        let mut line = Line::new(*message, "", now);
        line.shows(Decision::Started(super::start::session_ref(held)));
        line.resumed = Some(o.clone());
        let send = line.first();
        all.lines.push(line);
        all.save(dir)?;
        return super::follow::say(dir, send, now).inspect_err(|_| drop(before.save(dir)));
    }
    let rings = o.ended.end != End::Stopped;
    let mut sends = Vec::new();
    for i in all.to_edit(held, *message, rings) {
        let l = &mut all.lines[i];
        l.ends(o, held);
        l.told_below |= rings;
        sends.push(l.edit());
    }
    if rings {
        let mut end = Line::new(*message, "", now);
        end.ends(o, held);
        sends.push(end.first());
        all.lines.push(end);
    }
    all.save(dir)?;
    // Not to be said after all: not told either, so a report made again is.
    super::follow::say_all(dir, sends, now).inspect_err(|_| drop(before.save(dir)))
}

/// Whether this machine said a route line that started or messaged
/// `session`: its outcome edits that line.
pub fn has_line(dir: &Path, session: &str, now: Timestamp) -> bool {
    Lines::load(dir, now).lines.iter().any(|l| l.session.as_deref() == Some(session) && l.decision.is_some())
}

/// How long a message whose pin was refused stays unpinned before it is
/// asked again.
const PIN_AGAIN: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// The pinned count's message, as kept.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Pinned {
    id: String,
    text: String,
    /// Its `Pin` was said, and not refused since.
    #[serde(default)]
    pinned: bool,
    /// When its `Pin` was last said, or refused, RFC 3339. None before the
    /// first, and for one kept by a gruntas that took a refused pin for pinned:
    /// said again, once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<String>,
}

impl Pinned {
    /// As kept in `dir`; none when there is none, or it does not read.
    fn read(dir: &Path) -> Option<Pinned> {
        std::fs::read(lasting::path(dir, PIN)).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    /// Whether its `Pin` is to be said at `now`. A clock set back by days
    /// does not put it off for them.
    fn due(&self, now: Timestamp) -> bool {
        let asked = self.asked.as_deref().and_then(|a| a.parse::<Timestamp>().ok());
        asked.is_none_or(|at| !self.pinned && now.duration_since(at).abs() >= PIN_AGAIN)
    }
}

fn pinned_write(dir: &Path, p: &Pinned) -> std::io::Result<()> {
    let b = serde_json::to_vec(p).map_err(std::io::Error::other)?;
    crate::daemon::registry::write_private(&lasting::at(dir, PIN), PIN, &b)
}

/// What the pinned count says once this machine is no longer the
/// assistant's: the new one pins its own.
pub const PIN_MOVED: &str = "The count moved with the assistant to its machine";

/// The pinned count (D17) said as `counts` says it: sent and pinned once,
/// then edited in place when it changes, never sent again; a pin that
/// could not be said is said again, and one refused is, a day later
/// (`PIN_AGAIN`). Nothing while it was never pinned and nothing runs.
pub fn pin(dir: &Path, counts: Counts, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let text = counts.pin();
    let mut p = match Pinned::read(dir) {
        Some(p) if p.text == text => p,
        Some(p) => {
            super::follow::say(dir, ChatSend::Edit { of: p.id.clone(), label: None, text: text.clone(), buttons: Vec::new() }, now)?;
            let p = Pinned { text, ..p };
            pinned_write(dir, &p)?;
            p
        }
        None if counts == Counts::default() => return Ok(()),
        None => {
            let id = uuid();
            super::follow::say(dir, ChatSend::Message { id: id.clone(), label: None, text: text.clone(), buttons: Vec::new(), item: None, ring: None }, now)?;
            // Kept as soon as it is said, so a failure after never says a
            // second one.
            let p = Pinned { id, text, pinned: false, asked: None };
            pinned_write(dir, &p)?;
            p
        }
    };
    if p.due(now) {
        super::follow::say(dir, ChatSend::Pin { of: p.id.clone() }, now)?;
        (p.pinned, p.asked) = (true, Some(now.to_string()));
        pinned_write(dir, &p)?;
    }
    Ok(())
}

/// The `Pin` of the message `of` was refused at `now`, or never reached the
/// registry (`follow::flush`): the count, when it is that message, is not
/// pinned, and is asked again after `PIN_AGAIN`.
pub(super) fn not_pinned(dir: &Path, of: &str, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    match Pinned::read(dir) {
        Some(p) if p.id == of => pinned_write(dir, &Pinned { pinned: false, asked: Some(now.to_string()), ..p }),
        _ => Ok(()),
    }
}

/// The pinned count let go on a machine no longer the assistant's (D17):
/// its message says where the count went, and it is kept no longer, so the
/// count is pinned afresh if the assistant comes back. Its `Pin`, if it
/// still waits to be sent, is not: it would take the new machine's place.
pub fn unpin(dir: &Path, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let Some(p) = Pinned::read(dir) else { return Ok(()) };
    super::follow::unsay_pin(dir, &p.id)?;
    super::follow::say(dir, ChatSend::Edit { of: p.id, label: None, text: PIN_MOVED.into(), buttons: Vec::new() }, now)?;
    std::fs::remove_file(lasting::path(dir, PIN))
}

/// Whether a route line was said for the person's chat message `message`.
pub fn said_for(dir: &Path, message: i64, now: Timestamp) -> bool {
    Lines::load(dir, now).lines.iter().any(|l| l.message == message)
}

/// When this machine's chat last started or messaged `held`, by its lines.
/// A session placed on another machine may have begun under another id than
/// its line has: its title and project say it then. The message that said
/// an end asked for nothing.
pub fn asked_at(dir: &Path, held: &HeldSession, now: Timestamp) -> Option<Timestamp> {
    let same = |l: &&Line| l.session.as_deref() == Some(held.session.as_str()) || (l.session.is_some() && l.title.as_deref() == Some(held.title.as_str()) && l.project.as_deref() == Some(held.project.as_str()));
    Lines::load(dir, now).lines.iter().filter(|l| !l.says_an_end()).filter(same).filter_map(|l| l.at.parse().ok()).max()
}

/// What `session`'s outcomes said here: whether any changed files, and the
/// latest PR's link.
pub fn ended_with(dir: &Path, session: &str, now: Timestamp) -> (bool, Option<String>) {
    let lines = Lines::load(dir, now).lines;
    let outcomes = || lines.iter().filter(|l| l.session.as_deref() == Some(session)).filter_map(|l| l.outcome.as_ref());
    (outcomes().any(|o| o.ended.changed), outcomes().filter_map(telegram::pr_link).next_back())
}

/// Each session whose outcomes here said an opened PR, with the latest's
/// link.
pub fn opened(dir: &Path, now: Timestamp) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = Vec::new();
    for l in Lines::load(dir, now).lines {
        if let (Some(session), Some(url)) = (l.session, l.outcome.as_ref().and_then(telegram::pr_link)) {
            all.retain(|(s, _)| *s != session);
            all.push((session, url));
        }
    }
    all
}

fn uuid() -> String {
    let h = gruntas_client::e2e::hex(&gruntas_client::e2e::random::<16>());
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}
