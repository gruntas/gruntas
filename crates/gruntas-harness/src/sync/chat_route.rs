//! Chat routing on the daemon (the Direction spec: D5, D12, D14, D16, D17,
//! R-DIR-14, R-DIR-16): the person's free text in the chat goes to the
//! action first (`gruntas_client::direction::Action`), and only what the
//! rules leave unplaced goes to the assistant.
//!
//! **One message per event, each one answerable** (OC11, amends R-DIR-14 and
//! D19). A placed sentence gets a message of its own, its *line*, which rings.
//! What comes next of it is a new message too whenever it has buttons: the
//! relay shows none on an edit, and an edit makes no phone ring. The line
//! before it is then edited to show what was chosen, without its buttons
//! (`Line::chosen`). What needs no button (a stop, a message taken back) is
//! an edit of the line it was asked on. A line is kept here (`LINES`) by its
//! message's id, which is also the id of the item its buttons and replies
//! come back on (`ChatItem::Decision`, opaque to the registry), with the
//! sentence and the answers given so far, so each press sends the same
//! sentence again to the action with one more answer (the action's own
//! "answered by the same request sent again"). A line carries no machine
//! label: the machine is named only when the work is queued, cloning or
//! asleep (D19, `direction::telegram`). `[Follow up]` opens a new turn, so it
//! says a new message to reply to, and the message it is on stays as it was.
//!
//! **A press acts once** (`claim`): while one is being carried out, another
//! press of the same line, or a word typed for it, does nothing.
//!
//! **An end is said once** (`outcome`), as a new message with its own button:
//! a turn that finished, failed or crashed. It is kept among the lines, with
//! no decision: a press or a reply on it goes where one on any line does.
//! Each line that showed the work running keeps its words and loses its
//! buttons. A stop says nothing new: the person did it, and what did it said
//! so. Work placed on another machine is said to be over by that machine,
//! which has none of these lines: they lose their buttons here once it
//! announces that the turn ended (`ended_elsewhere`). A turn may end before
//! the line that began it is kept: its end was said then, and the line is
//! kept without being said (`say`).
//!
//! **What stands is remembered** (`Lines::standing`): when nobody could ask
//! GitHub where the session's PR stands, the last end that knew counts, so a
//! task with an open PR is not called Done for want of a network.
//!
//! **A word typed for a start** (`word`; amends D3): "yes" or "no" (or
//! "sure", "yep", "nope") as a message of its own answers `Start …?` when
//! that is the newest thing this machine said in the chat, was said within
//! `WORD_FOR` before it, and is the only question open: no other line asks
//! anything, and no session or agent on this machine waits for an answer
//! (`questions::any_open`, `rings::prompted`), and no session on another
//! machine is announced as waiting for one (`chat::Host::asked_elsewhere`).
//! That one is seen an announcement late (`announce::EVERY`, and what
//! `direction::daemon` keeps of it), so a yes typed within those seconds of
//! its question can still start the work. While the other machines can't be
//! read, a word answers nothing. It answers nothing else: a
//! session's own question, or one that needs Face ID, is none of these
//! lines. In any other case it is a sentence as any other.
//!
//! **Taken up again** (`End::Resumed`). A session a restart, a crash or a
//! hang cut short is said once more too, on a line of its own that shows it
//! at work (`Line::resumed`), with `[Stop]`; its end takes that button as it
//! does any other line's. One given up on (`End::GaveUp`) ends as a failure
//! does, with `[Try again]`: the session told to go on, on a new line.
//!
//! **Undo (D12).** `[Wrong place]` and `[Not that one]` send the sentence
//! again with `Request::not` naming what to undo, and none of the answers
//! the undone request carried (`direction::Not`), so the action stops or
//! withdraws, then asks again: the sentence is kept. An undo or a stop that
//! was refused is said, and the line keeps its buttons: the work still runs.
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

use crate::daemon::lasting;
use gruntas_client::chat::{Button, ChatInput, ChatItem, ChatSend, ChatUpdate, VIA};
use gruntas_client::direction::hooks::{End, HeldSession, Outcome, Pr, Stands, GO_ON};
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
/// How long after a start was asked about a typed word still answers it.
pub const WORD_FOR: jiff::SignedDuration = jiff::SignedDuration::from_mins(10);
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
    /// The session's outcome: on the message that said it, what it shows; on
    /// a line that showed the work, that it is over, with no button left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// What was chosen of its buttons, or typed for it, once the answer was
    /// said on a message of its own: shown under its words, with no button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    /// It said the session was taken up again: what it shows until the
    /// session ends or is stopped, in place of its decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed: Option<Outcome>,
    /// The machine that runs its session announced that the work is over
    /// (`ended_elsewhere`): it keeps its words, with no button.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
    /// When it was said first, RFC 3339.
    pub at: String,
}

impl Line {
    fn new(message: i64, sentence: &str, now: Timestamp) -> Line {
        Line { id: uuid(), message, sentence: sentence.to_string(), answers: Vec::new(), not: None, reply_to: None, decision: None, session: None, title: None, project: None, outcome: None, chosen: None, resumed: None, over: false, at: now.to_string() }
    }

    /// The line that follows this one: the same sentence with what was
    /// answered so far, as a message of its own.
    fn next(&self, now: Timestamp) -> Line {
        Line { id: uuid(), at: now.to_string(), outcome: None, chosen: None, resumed: None, over: false, ..self.clone() }
    }

    /// `next`, asking again without what `not` undoes (D12): the sentence
    /// kept, none of the undone request's answers, and nothing of its session.
    fn undoing(&self, not: Not, now: Timestamp) -> Line {
        Line { not: Some(not), answers: Vec::new(), reply_to: None, session: None, title: None, project: None, ..self.next(now) }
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

    /// Whether it shows a session at work, with buttons to act on it.
    fn live(&self) -> bool {
        self.works() && !self.said().buttons.is_empty()
    }

    /// Whether it is the message that said a session's end (`outcome`).
    fn says_an_end(&self) -> bool {
        self.decision.is_none() && self.outcome.is_some()
    }

    /// Whether it asks something not answered yet.
    fn asks(&self) -> bool {
        matches!(self.decision, Some(Decision::Asked(_))) && self.chosen.is_none() && self.outcome.is_none()
    }

    fn said(&self) -> Said {
        let shows = |o: &Outcome| telegram::outcome(o, self.title.as_deref().unwrap_or_default(), self.project.as_deref().unwrap_or_default());
        let s = match (&self.decision, &self.resumed, &self.outcome) {
            (_, Some(o), _) | (None, None, Some(o)) => shows(o),
            (Some(d), None, _) => telegram::said(d),
            (None, None, None) => Said { text: telegram::follow_up(self.title.as_deref().unwrap_or_default()), buttons: Vec::new() },
        };
        match &self.chosen {
            Some(what) => Said { text: telegram::chosen(&s.text, what), buttons: Vec::new() },
            None if self.over || (self.outcome.is_some() && !self.says_an_end()) => Said { buttons: Vec::new(), ..s },
            None => s,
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

    /// `line` kept, in place of one kept under its id.
    fn keep(&mut self, line: Line) {
        match self.lines.iter_mut().find(|l| l.id == line.id) {
            Some(l) => *l = line,
            None => self.lines.push(line),
        }
    }

    /// `o` as this chat keeps and says it: the last lines of what the agent
    /// said, and, when nobody could ask where the session's PR stands, what
    /// the session's latest end that knew says of it. A branch pushed with
    /// no PR opened then is still to be delivered when this turn changed
    /// nothing.
    fn standing(&self, o: &Outcome) -> Outcome {
        let mut o = o.clone();
        o.ended.said = o.ended.said.as_deref().and_then(telegram::said_last);
        o.ended.asked = None;
        let session = o.ended.session.clone();
        let ends = || self.lines.iter().rev().filter(|l| l.says_an_end() && l.session.as_deref() == Some(session.as_str())).filter_map(|l| l.outcome.as_ref());
        if o.stands.unknown() && telegram::open_pr(&o).is_none() {
            let known = ends().find_map(|e| match (&e.stands, telegram::open_pr(e)) {
                (_, Some(url)) => Some(Stands::Open { url }),
                (Stands::Unknown, None) => None,
                (s, None) => Some(s.clone()),
            });
            o.stands = known.unwrap_or_default();
        }
        let undelivered = ends().find(|e| e.ended.end == End::Done).map(|e| &e.pr).filter(|pr| match pr {
            Pr::NoSignIn { .. } => true,
            Pr::Failed(r) => r.code == crate::pr::code::PR_NOT_OPENED,
            _ => false,
        });
        if o.pr == Pr::NoChanges
            && telegram::pr_link(&o).is_none()
            && let Some(pr) = undelivered
        {
            o.pr = pr.clone();
        }
        o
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

    /// The lines `held`'s end closes: each still showing it at work. With
    /// `waited`, also one from the person's message `message` that showed
    /// it waiting for its turn, under the id it had until it began.
    fn to_edit(&self, held: &HeldSession, message: i64, waited: bool) -> Vec<usize> {
        let waits = |l: &&Line| l.message == message && l.outcome.is_none() && matches!(&l.decision, Some(Decision::Started(s)) if matches!(s.state, SessionState::Queued | SessionState::Cloning));
        let was = self.lines.iter().find(waits).filter(|_| waited).and_then(|l| l.session.as_deref());
        let its = |l: &Line| l.works() && l.session.is_some() && (l.session.as_deref() == Some(held.session.as_str()) || l.session.as_deref() == was);
        (0..self.lines.len()).filter(|&i| its(&self.lines[i]) && self.lines[i].outcome.is_none()).collect()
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

/// The lines a press, a reply or a word is being carried out for, by id.
static CLAIMED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A line being answered, until this is dropped.
struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        CLAIMED.lock().unwrap_or_else(|p| p.into_inner()).retain(|id| *id != self.0);
    }
}

/// The line `id` taken to be answered: the desk of taps and the one of typed
/// text are on two threads, and a start pressed and said yes to at once
/// starts once. None while another has it.
fn claim(id: &str) -> Option<Claim> {
    let mut all = CLAIMED.lock().unwrap_or_else(|p| p.into_inner());
    if all.iter().any(|x| x == id) {
        return None;
    }
    all.push(id.to_string());
    Some(Claim(id.to_string()))
}

/// `line` said, and kept first, so a press on it finds it. `was`: the line
/// it came of, and what was chosen there. With buttons, `line` is a message
/// of its own and that one shows what was chosen; with none, that one is
/// edited to it, unless it says an end, whose words stay. `since`: the ends
/// said before the action was asked. Its work may have ended since, before
/// there was a line: that was said, so a line of its own says nothing more.
fn say(dir: &Path, mut line: Line, was: Option<(&Line, &str)>, since: &[String], now: Timestamp) -> std::io::Result<()> {
    // Held until it is said: an end told meanwhile edits it after.
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    let over = all.ended(&line, since).cloned();
    if let Some(e) = &over {
        (line.session, line.title, line.project, line.outcome) = (e.session.clone(), e.title.clone(), e.project.clone(), e.outcome.clone());
    }
    let mut sends = Vec::new();
    match was {
        Some((was, _)) if line.said().buttons.is_empty() && !was.says_an_end() => {
            (line.id, line.at) = (was.id.clone(), was.at.clone());
            sends.push(line.edit());
        }
        Some((was, chosen)) => {
            // As it is kept now: its work may have ended meanwhile.
            let mut was = all.lines.iter().find(|l| l.id == was.id).unwrap_or(was).clone();
            was.chosen = Some(chosen.to_string());
            sends.push(was.edit());
            all.keep(was);
            sends.push(line.first());
        }
        None if over.is_some() => {}
        None => sends.push(line.first()),
    }
    all.keep(line);
    all.save(dir)?;
    super::follow::say_all(dir, sends, now)
}

/// `line`, answered `chosen` with nothing to come of it: it shows that, and
/// nothing else is said.
fn close(dir: &Path, line: Line, chosen: &str, now: Timestamp) -> std::io::Result<()> {
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    let line = Line { chosen: Some(chosen.into()), ..line };
    let edit = line.edit();
    all.keep(line);
    all.save(dir)?;
    super::follow::say(dir, edit, now)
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
    say(dir, line, None, &since, now)?;
    Ok(false)
}

/// `text`, typed at `at` as a message of its own, taken as the answer to the
/// start asked about, when it is one (the module docs, "A word typed for a
/// start"): yes as a press of `[Start]` is, no as a start not made. None
/// when it is not, and then nothing was done: it is a sentence as any other.
pub fn word(dir: &Path, text: &str, at: Timestamp, direct: Direct<'_>, now: Timestamp) -> Option<std::io::Result<()>> {
    let yes = telegram::yes_or_no(text)?;
    let (id, said) = super::follow::newest(dir)?;
    // Typed after it was said, by Telegram's clock, which has whole seconds.
    if at.as_second() < said.as_second() || at > said + WORD_FOR {
        return None;
    }
    // Another question is open: the word could be its answer.
    if super::questions::any_open(dir, now) || super::rings::prompted(dir) {
        return None;
    }
    let asked = || {
        let mut open = Lines::load(dir, now).lines.into_iter().filter(Line::asks);
        open.next().filter(|l| open.next().is_none() && l.id == id && matches!(&l.decision, Some(Decision::Asked(a)) if a.kind == AskKind::ConfirmStart))
    };
    asked()?;
    // Being answered already, by a press: this says the same.
    let Some(_claim) = claim(&id) else { return Some(Ok(())) };
    let Some(line) = asked() else { return Some(Ok(())) };
    if yes {
        return Some(tapped(dir, line, Tap::Start, direct, &ends(dir, now), now));
    }
    Some(close(dir, line, "No. Nothing was started", now))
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
            say(dir, line, None, &[], now)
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
    match &update.input {
        ChatInput::Button { reference, .. } => Tap::parse(reference).is_some(),
        ChatInput::Reply { item: Some(ChatItem::Decision { decision }), .. } => line(dir, decision, now).is_some(),
        _ => false,
    }
}

/// A press of a route line's button, or a reply to one, taken: the same
/// sentence sent again with what the press adds, and the action's decision
/// said (`say`). A press that no longer fits what the line shows, or of one
/// being answered already, does nothing. Whether what it says was kept: the
/// desk takes the update before this runs, so it acts at most once either
/// way.
///
/// `routes`: whether this machine routes the person's chats now (it is the
/// assistant's, or `Host::routes_chats`). A machine that does not takes
/// only what reduces, whatever the registry hands it: `[Stop]`, `[Wrong
/// place]` and `[Not that one]`; anything else is answered with one line,
/// and runs nothing (D16).
pub fn press(dir: &Path, update: &ChatUpdate, direct: Direct<'_>, routes: bool, now: Timestamp) -> bool {
    if !routes {
        let reduces = match &update.input {
            ChatInput::Button { reference, .. } => matches!(Tap::parse(reference), Some(Tap::Stop | Tap::WrongPlace | Tap::NotThatOne)),
            _ => false,
        };
        if !reduces {
            return plain(dir, NOT_ROUTING, now).is_ok();
        }
    }
    let since = ends(dir, now);
    let done = match &update.input {
        ChatInput::Button { reference, item: ChatItem::Decision { decision }, .. } => {
            let Some(_claim) = claim(decision) else { return true };
            match (Tap::parse(reference), line(dir, decision, now)) {
                (Some(tap), Some(line)) => tapped(dir, line, tap, direct, &since, now),
                _ => plain(dir, "This is no longer open.", now),
            }
        }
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

/// What a press of `[Stop]`, `[Wrong place]` or `[Not that one]` came to,
/// said on `next`; refused, why is said and `line` stays as it is, its
/// buttons too: its work still runs, or its message still waits.
fn reduced(dir: &Path, line: &Line, chosen: &str, mut next: Line, d: Decision, since: &[String], now: Timestamp) -> std::io::Result<()> {
    if matches!(d, Decision::Refused(_)) {
        return plain(dir, &telegram::said(&d).text, now);
    }
    next.shows(d);
    say(dir, next, Some((line, chosen)), since, now)
}

fn tapped(dir: &Path, line: Line, tap: Tap, direct: Direct<'_>, since: &[String], now: Timestamp) -> std::io::Result<()> {
    // Only a button the line shows now: a Stop on a line showing Sent to,
    // or one already showing Stopped, does nothing.
    let Some(chosen) = line.said().buttons.into_iter().find(|b| b.tap == tap).map(|b| b.text) else { return Ok(()) };
    let mut next = line.next(now);
    if line.says_an_end() {
        return match tap {
            // Its session told to go on, once: this message gives up its
            // button, and a new one says what came of it.
            Tap::TryAgain => {
                let mut again = Line { reply_to: line.session.clone(), ..Line::new(line.message, GO_ON, now) };
                again.shows(asked!(dir, direct, now, again.request()));
                say(dir, again, Some((&line, &chosen)), since, now)
            }
            Tap::FollowUp => {
                let prompt = Line { reply_to: line.session.clone(), sentence: String::new(), answers: Vec::new(), not: None, ..next };
                say(dir, prompt, None, since, now)
            }
            _ => Ok(()),
        };
    }
    match (line.decision.clone(), tap) {
        (Some(Decision::Asked(a)), Tap::Start | Tap::Elsewhere | Tap::Pick(_)) => {
            let Some(answer) = telegram::answer(&a, tap) else { return Ok(()) };
            next.answers.retain(|x| x.kind != answer.kind);
            next.answers.push(answer);
        }
        (Some(Decision::Started(s)), Tap::Stop) => {
            let mut r = line.request();
            (r.sentence, r.intent, r.reply_to, r.answers, r.not) = (String::new(), Some(Intent::Stop), Some(ReplyTo::Session { session: s.session }), Vec::new(), None);
            let d = asked!(dir, direct, now, r);
            return reduced(dir, &line, &chosen, next, d, since, now);
        }
        // D12: undo, then ask again.
        (Some(Decision::Started(s)), Tap::WrongPlace) => {
            let next = line.undoing(Not { session: s.session, undo: Undo::Start }, now);
            let d = asked!(dir, direct, now, next.request());
            return reduced(dir, &line, &chosen, next, d, since, now);
        }
        (Some(Decision::Sent(s)), Tap::NotThatOne) if s.act == Act::Message => {
            let Some(message) = s.message else { return Ok(()) };
            let next = line.undoing(Not { session: s.session, undo: Undo::Message { message } }, now);
            let d = asked!(dir, direct, now, next.request());
            return reduced(dir, &line, &chosen, next, d, since, now);
        }
        (Some(Decision::Refused(_)), Tap::TryAgain) => {}
        _ => return Ok(()),
    }
    let d = asked!(dir, direct, now, next.request());
    // A No is what the person said: not told back to them, with a way to
    // try again.
    if matches!(&d, Decision::Refused(r) if r.code == gruntas_client::direction::action::DECLINED) {
        return close(dir, line, &chosen, now);
    }
    next.shows(d);
    say(dir, next, Some((&line, &chosen)), since, now)
}

/// A reply to a route line: an answer to its question when it offered no
/// choices; otherwise a new sentence of its own, continuing the line's
/// session when it has one (D5, rule 1; D14: a reply to Done continues the
/// same session).
fn replied(dir: &Path, line: Line, (message, text): (i64, &str), direct: Direct<'_>, since: &[String], now: Timestamp) -> std::io::Result<()> {
    // Only [Start] and [Somewhere else], or a word that is no reply
    // (`word`), answer a confirm: one typed there never does (D3).
    if line.asks()
        && let Some(Decision::Asked(a)) = &line.decision
        && a.choices.is_empty()
        && !matches!(a.kind, AskKind::Unknown | AskKind::ConfirmStart)
    {
        let Some(_claim) = claim(&line.id) else { return Ok(()) };
        let mut next = line.next(now);
        next.answers.retain(|x| x.kind != a.kind);
        next.answers.push(Answer { kind: a.kind, choice: text.to_string() });
        next.shows(asked!(dir, direct, now, next.request()));
        return say(dir, next, Some((&line, text)), since, now);
    }
    let mut next = Line { reply_to: line.session.clone(), ..Line::new(message, text, now) };
    let d = asked!(dir, direct, now, next.request());
    if d == Decision::Unplaced {
        return plain(dir, "Send that as a message of its own, not a reply.", now);
    }
    next.shows(d);
    say(dir, next, None, since, now)
}

/// A session's outcome (D14), said where it was asked, for a session asked
/// from the chat (its origin is the chat's), on the machine that runs it
/// (outcomes, U09).
///
/// - It is said as a message of its own, with its button: an edit makes no
///   phone ring. Once per end (`Lines::told`).
/// - Every line still showing the session at work keeps its words and loses
///   its buttons.
/// - A stop is the person's own, and nothing new is said.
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
    let o = &all.standing(o);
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
        let shown = !l.said().buttons.is_empty();
        l.ends(o, held);
        if shown {
            sends.push(l.edit());
        }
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

/// Whether a route line still shows work with buttons to act on it.
pub fn any_live(dir: &Path, now: Timestamp) -> bool {
    Lines::load(dir, now).lines.iter().any(Line::live)
}

/// The lines whose work another machine ran to its end, by the sessions it
/// announces (`held`, those with no worktree here): each keeps its words and
/// loses its buttons. That machine says the end itself. A line that messaged
/// a session is over once a turn ended after it, by the two machines' clocks.
/// A session no machine announces may be on one that is away: nothing is
/// known of it, and its lines stay as they are.
pub fn ended_elsewhere(dir: &Path, held: &[HeldSession], now: Timestamp) -> std::io::Result<()> {
    let over = |l: &Line| {
        let its = |h: &HeldSession| h.worktree.is_empty() && l.session.is_some() && (l.session.as_ref() == Some(&h.session) || l.session == h.accepted_as);
        let began = matches!(&l.decision, Some(Decision::Started(_)));
        let since = |ms: i64| began || l.at.parse::<Timestamp>().is_ok_and(|at| ms >= at.as_millisecond());
        held.iter().any(|h| its(h) && matches!(h.state, SessionState::Idle | SessionState::Failed) && h.ended_ms.is_some_and(since))
    };
    let _held = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Lines::load(dir, now);
    let closed: Vec<usize> = (0..all.lines.len()).filter(|&i| all.lines[i].live() && over(&all.lines[i])).collect();
    if closed.is_empty() {
        return Ok(());
    }
    let before = Lines { lines: all.lines.clone() };
    let mut sends = Vec::new();
    for i in closed {
        all.lines[i].over = true;
        sends.push(all.lines[i].edit());
    }
    all.save(dir)?;
    super::follow::say_all(dir, sends, now).inspect_err(|_| drop(before.save(dir)))
}

/// Whether this machine said a route line that started or messaged
/// `session`: its outcome edits that line.
pub fn has_line(dir: &Path, session: &str, now: Timestamp) -> bool {
    Lines::load(dir, now).lines.iter().any(|l| l.session.as_deref() == Some(session) && l.decision.is_some())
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
    crate::daemon::registry::write_private(&lasting::at(dir, PIN), PIN, &b)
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
    let kept: Option<Pinned> = std::fs::read(lasting::path(dir, PIN)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let text = counts.pin();
    let mut p = match kept {
        Some(p) if p.text == text && p.pinned => return Ok(()),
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
            let p = Pinned { id, text, pinned: false };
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
    let Some(p) = std::fs::read(lasting::path(dir, PIN)).ok().and_then(|b| serde_json::from_slice::<Pinned>(&b).ok()) else { return Ok(()) };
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

fn uuid() -> String {
    let h = gruntas_client::e2e::hex(&gruntas_client::e2e::random::<16>());
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}
