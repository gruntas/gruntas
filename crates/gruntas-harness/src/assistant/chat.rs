//! Gruntas in the chat (the chat-first Telegram spec, D2, D13, D14, D20,
//! R-TC-5): what the person writes to @gruntas_bot reaches the designated
//! machine as a request run of its own, in a lane ahead of the schedule's.
//! This is what such a run is given and held to:
//!
//! - its own cap, `CHAT_REQUESTS` a day (`take`), counted apart from the
//!   30 `/gruntas` requests and never toward the daily runs' pause;
//! - the last 24 hours of the chat (`Context`), so "and the other one?"
//!   has what it follows, kept in the daemon's directory, `0600`;
//! - tools gated by this machine's `remote` setting (`Gated`, D6,
//!   R-TC-5): the machines' status for anyone at `steer`, but the ledger
//!   and a session's transcript only on a machine at `remote full`;
//! - tools that act on the chat message's word (`Acts`, D14): message a
//!   session, interrupt one, answer a decision. Each names its target by
//!   id or in the person's words, and acts only on exactly one: words that
//!   fit two are answered with both, for the run to ask the person which.
//!   Each goes as a `planStep` or a `ruleAnswer` whose basis cites the chat
//!   message's id (the desk's, never the run's), to the machine that holds
//!   the target, which judges it (`crate::sync::acts`): the run's say is
//!   only what it asks for.

use super::{OpenDecision, Tools};
use crate::engine::BoxFuture;
use gruntas_client::assistant::basis::{Basis, Cites};
use gruntas_client::assistant::Step;
use gruntas_client::chat::Label;
use gruntas_client::direction::{Action, Decision, Entrance, Intent, Origin, Request};
use gruntas_client::host_command::{HostAnswer, HostCommand, PlanStepRequest, RuleAnswerRequest};
use gruntas_client::lists::{clean, Choice};
use gruntas_client::remote::Remote;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The person's chat requests to Gruntas a day (D20).
pub const CHAT_REQUESTS: u32 = 200;
/// The most decision cards one reply shows: a phone's screenful.
pub const MAX_SHOWN: usize = 5;
/// How much of the chat a follow-up question has as context (D14).
pub const CONTEXT: SignedDuration = SignedDuration::from_hours(24);
/// The most of the chat's text handed to a run as context, newest kept.
pub const MAX_CONTEXT_CHARS: usize = 6000;

const COUNTER: &str = "chat-requests.json";

/// The ledger's name for a chat request's run, `id` its own: every entry
/// of it names the chat message it carries out (D14, D25).
pub fn run_name(message: i64, id: &str) -> String {
    format!("chat-{message}-{id}")
}
const HISTORY: &str = "chat-context.json";

#[derive(Serialize, Deserialize, Default)]
struct Counter {
    day: String,
    count: u32,
}

/// Refused: the day's `CHAT_REQUESTS` are used. Says when the count starts
/// again (D20).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapReached {
    pub resets: String,
}

impl std::fmt::Display for CapReached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Today's {CHAT_REQUESTS} requests to Gruntas in the chat are used. They count again from {}.", self.resets)
    }
}

/// Whether one more chat request may run at `now` on the day `tz` tells,
/// not counting it: the desk's look before it starts one (`take` counts it
/// once its run is sure to start).
pub fn left(dir: &Path, now: Timestamp, tz: &TimeZone) -> Result<(), CapReached> {
    counter(dir, now, tz).map(|_| ())
}

/// Whether one more chat request may run at `now` on the day `tz` tells:
/// counted when it may. The count is kept in `dir`, from local midnight to
/// local midnight; a clock set back keeps the day's count.
pub fn take(dir: &Path, now: Timestamp, tz: &TimeZone) -> Result<(), CapReached> {
    let mut c = counter(dir, now, tz)?;
    c.count += 1;
    // A counter that cannot be written is a request not counted, never one refused.
    let _ = serde_json::to_vec(&c).map(|b| crate::daemon::registry::write_private(dir, COUNTER, &b));
    Ok(())
}

/// The day's count in `dir`, or the cap reached at `now`.
fn counter(dir: &Path, now: Timestamp, tz: &TimeZone) -> Result<Counter, CapReached> {
    let today = super::caps::day(now, tz);
    let mut c: Counter = std::fs::read(dir.join(COUNTER)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if today > c.day {
        c = Counter { day: today, count: 0 };
    }
    if c.count >= CHAT_REQUESTS {
        let zoned = now.to_zoned(tz.clone());
        let next = zoned.date().tomorrow().ok().and_then(|d| d.to_zoned(tz.clone()).ok()).map_or_else(|| "tomorrow".to_string(), |z| z.strftime("%Y-%m-%d %H:%M %Z").to_string());
        return Err(CapReached { resets: next });
    }
    Ok(c)
}

/// Who wrote a line of the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Who {
    Person,
    Gruntas,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Line {
    at: String,
    who: Who,
    text: String,
}

/// The last 24 hours of the chat between the person and Gruntas, as this
/// machine kept it.
pub struct Context {
    dir: PathBuf,
}

impl Context {
    pub fn open(dir: &Path) -> Context {
        Context { dir: dir.to_path_buf() }
    }

    fn lines(&self, now: Timestamp) -> Vec<Line> {
        let all: Vec<Line> = std::fs::read(self.dir.join(HISTORY)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        all.into_iter().filter(|l| l.at.parse::<Timestamp>().is_ok_and(|at| now.duration_since(at) < CONTEXT && at <= now + SignedDuration::from_mins(5))).collect()
    }

    /// `text` written by `who` at `now` kept; lines older than 24 hours
    /// dropped with it.
    pub fn record(&self, now: Timestamp, who: Who, text: &str) {
        let mut lines = self.lines(now);
        lines.push(Line { at: now.to_string(), who, text: text.to_string() });
        let _ = serde_json::to_vec(&lines).map(|b| crate::daemon::registry::write_private(&self.dir, HISTORY, &b));
    }

    /// The request a run is handed for `text`: the chat of the last 24
    /// hours, newest kept within `MAX_CONTEXT_CHARS`, `quoted` (the bot
    /// message the person replied to, D8), then the words.
    pub fn request(&self, now: Timestamp, text: &str, quoted: Option<&str>) -> String {
        let mut kept: Vec<String> = Vec::new();
        let mut room = MAX_CONTEXT_CHARS;
        for l in self.lines(now).iter().rev() {
            let line = format!("[{}] {}", if l.who == Who::Person { "person" } else { "gruntas" }, clean(&l.text));
            let n = line.chars().count();
            if n > room {
                break;
            }
            room -= n;
            kept.push(line);
        }
        kept.reverse();
        let mut out = String::new();
        if !kept.is_empty() {
            out += &format!("The chat so far, last 24 hours, oldest first: {}. ", kept.join(" | "));
        }
        if let Some(q) = quoted {
            out += &format!("The person replies to this earlier message: {:?}. ", clean(q).chars().take(500).collect::<String>());
        }
        out + NOW_WRITES + &clean(text)
    }
}

/// What comes before the person's own message in a chat request's text
/// (`Context::request`): what follows it is their words alone.
pub const NOW_WRITES: &str = "The person now writes in the chat: ";

/// The person's own message in a chat request's text, without the chat so
/// far or a quoted message, which hold gruntas's (and so the model's)
/// words too.
pub fn person_wrote(request: &str) -> &str {
    request.rsplit_once(NOW_WRITES).map_or(request, |(_, s)| s)
}

/// `s` as words: lower case, every run of anything not a letter or digit
/// one space, with a space at each end, so a match is of whole words.
fn as_words(s: &str) -> String {
    let words: Vec<String> = s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    format!(" {} ", words.join(" "))
}

/// Reads a page of one of this machine's session transcripts: `(session, page)`.
pub type ReadPage<'a> = dyn Fn(&str, Option<&str>) -> Result<Value, String> + Sync + 'a;

/// A chat run's tools: the request's own (`inner`), the machines' status
/// (`status`, from what the daemon read as the run began), and a
/// transcript or the ledger only where this machine's `remote` is `full`
/// (R-TC-5, D6): a chat request is taken at `steer`, so reading what
/// agents wrote or what the assistant did is the person's wider grant.
pub struct Gated<'a> {
    pub inner: &'a dyn Tools,
    /// This machine's `remote` level, read as the run began.
    pub remote: Remote,
    /// This machine's id and name, by which a transcript's machine is named.
    pub me: Vec<String>,
    /// The machines' status, answered to `assistant_status`.
    pub status: Value,
    /// A page of one of this machine's session transcripts: `(session, page)`.
    pub read: &'a ReadPage<'a>,
    /// What the run may do on the chat message's word.
    pub acts: Acts<'a>,
}

impl Gated<'_> {
    fn full(&self, what: &str) -> Result<(), String> {
        if self.remote >= Remote::Full {
            return Ok(());
        }
        let on = self.me.last().map_or("this machine", String::as_str);
        Err(format!("{what} is read from the chat only on a machine at remote full, and {on} is at remote {}. On {on}, run gruntas remote full", self.remote.name()))
    }
}

impl Tools for Gated<'_> {
    fn call<'a>(&'a self, name: &'a str, arguments: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        use gruntas_client::assistant::tool;
        Box::pin(async move {
            match name {
                tool::STATUS => Ok(self.status.clone()),
                tool::LEDGER => {
                    self.full("The ledger")?;
                    self.inner.call(name, arguments).await
                }
                tool::TRANSCRIPT => {
                    let s = |k: &str| arguments.get(k).and_then(Value::as_str);
                    let (Some(machine), Some(session)) = (s("machine"), s("session")) else { return Err(format!("{} takes machine, session and page", tool::TRANSCRIPT)) };
                    if !self.me.iter().any(|m| m.eq_ignore_ascii_case(machine)) {
                        return Err(format!("A transcript is read from the chat only on a machine at remote full, and only this machine's level is known here: ask on {}, or at a terminal", clean(machine)));
                    }
                    self.full("A transcript")?;
                    (self.read)(session, s("page"))
                }
                tool::MESSAGE | tool::INTERRUPT | tool::DECIDE | tool::SHOW | tool::START => self.acts.call(name, arguments),
                other => self.inner.call(other, arguments).await,
            }
        })
    }
}

/// One session a chat run may name: its machine, and what tells it apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// Its machine's device id.
    pub machine: String,
    /// Its machine's name, as the chat shows it.
    pub name: String,
    /// Whether its machine is online now.
    pub online: bool,
    pub session: String,
    pub project: Option<String>,
    pub branch: Option<String>,
    /// Its status line, the agent's words: shown to the run, never matched.
    pub summary: Option<String>,
}

impl Known {
    /// "<machine> · <project> · <branch>", as the chat labels it (D8).
    pub fn label(&self) -> String {
        Label { machine: self.name.clone(), project: self.project.as_deref().map(short), session: Some(self.branch.clone().unwrap_or_else(|| self.session.chars().take(8).collect())), kind: "Session".into() }.line()
    }

    /// What the run is told of it (`assistant_status`): no id, so a
    /// session is named in the person's words (`Acts`).
    pub fn shown(&self) -> Value {
        json!({ "label": self.label(), "online": self.online, "summary": self.summary })
    }

    /// The words it is named by: its machine, project, branch and the
    /// start of its id its label shows, which gruntas says of it, never
    /// the agent's own words.
    fn words(&self) -> String {
        let shown: String = self.session.chars().take(8).collect();
        [Some(self.name.as_str()), self.project.as_deref(), self.branch.as_deref(), Some(shown.as_str())].into_iter().flatten().collect::<Vec<_>>().join(" ")
    }
}

/// A project's last part, as a label shows it: `storefront` for
/// `github.com/acme/storefront`.
fn short(project: &str) -> String {
    project.trim_end_matches('/').trim_end_matches(".git").rsplit('/').next().unwrap_or(project).to_string()
}

/// Asks the machine `machine` (its device id) `command`: its answer, or
/// why it gave none (`(code, message)`, as `sync::god::ask` says it).
pub type Ask<'a> = dyn Fn(&str, &HostCommand) -> Result<HostAnswer, (String, String)> + Sync + 'a;

/// What a chat run may do on the chat message's word (D14).
pub struct Acts<'a> {
    /// The chat message the run carries out, by Telegram's id: what the
    /// desk took the request from, never what the run says.
    message: i64,
    /// The assistant record's epoch the run was judged under.
    epoch: u64,
    sessions: Vec<Known>,
    /// The open decisions on the machines the assistant reaches.
    decisions: Vec<OpenDecision>,
    /// Each machine's name by its device id.
    names: Vec<(String, String)>,
    ask: &'a Ask<'a>,
    /// The ids a tool listed to this run, two or more matching the words:
    /// the only ids it names a target by (D9).
    offered: std::sync::Mutex<Vec<String>>,
    /// The daemon's one action (Direction D1), for `assistant_start`: none
    /// until one is installed (`sync::direction::installed`).
    action: Option<&'a dyn Action>,
    /// The person's chat message, as words (`as_words`): a start's sentence
    /// and project must be theirs, never the model's.
    said: String,
    /// Whether this run started a session: one chat message starts one.
    started: std::sync::Mutex<bool>,
}

/// Whether a `bad_command` refusal is a machine before this build's: one
/// that reads no chat basis, or refuses it as the wrong one.
fn older(message: &str) -> bool {
    message.contains("does not read") || message.ends_with("a plan step cites its plan and place") || message.ends_with("a rule answer cites its rule")
}

/// Words that name no session or decision by themselves.
const FILLER: [&str; 29] = [
    "the", "one", "that", "this", "session", "agent", "decision", "question", "and", "for", "with", "about", //
    "on", "in", "my", "to", "of", "at", "it", "is", "me", "us", "an", "or", "so", "up", "do", "be", "we",
];

/// The words in `words` that tell a target apart: lower case, two
/// letters or more, `FILLER` left out.
fn tokens(words: &str) -> Vec<String> {
    words.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 2 && !FILLER.contains(w)).map(String::from).collect()
}

/// Whether every one of `want` starts a word of `have`: a word of two
/// letters only as a whole word (`db`, `pi`).
fn named(want: &[String], have: &str) -> bool {
    let have: Vec<String> = have.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(String::from).collect();
    want.iter().all(|w| have.iter().any(|h| if w.chars().count() < 3 { h == w } else { h.starts_with(w.as_str()) }))
}

impl<'a> Acts<'a> {
    pub fn new(message: i64, epoch: u64, sessions: Vec<Known>, decisions: Vec<OpenDecision>, names: Vec<(String, String)>, ask: &'a Ask<'a>) -> Acts<'a> {
        Acts { message, epoch, sessions, decisions, names, ask, offered: std::sync::Mutex::default(), action: None, said: String::new(), started: std::sync::Mutex::new(false) }
    }

    /// With the daemon's action, which `assistant_start` hands its starts,
    /// and the person's chat message `said` (`person_wrote`), which a
    /// start's words must come from.
    pub fn with_action(self, action: Option<&'a dyn Action>, said: &str) -> Acts<'a> {
        Acts { action, said: as_words(said), ..self }
    }

    /// `assistant_start` (Direction R-DIR-15): the person's words handed to
    /// the one action as new work from the assistant's entrance, for this
    /// chat message. So the start is a chat's (`Request::started_by`), held
    /// to D13's limits by the start policy of the machine that runs it:
    /// the opt-in, the sandbox, the day's cap and the chat profile. Says
    /// what the action answered, never an id (D19).
    ///
    /// What the run reads (a decision's question, a transcript) is not the
    /// person's, so the start takes nothing of the model's own: the sentence
    /// is words of the person's message, a project is kept only when they
    /// named it (else routing asks), and one message starts at most one
    /// session.
    fn start(&self, sentence: &str, project: Option<&str>) -> Result<Value, String> {
        let words = as_words(sentence);
        if words.trim().is_empty() || !self.said.contains(&words) {
            return Err("Nothing was started: the sentence must be the person's own words from their chat message, as they wrote them".into());
        }
        let project = project.filter(|p| !as_words(p).trim().is_empty() && self.said.contains(&as_words(p)));
        let mut started = self.started.lock().unwrap_or_else(|p| p.into_inner());
        if *started {
            return Err("Nothing more was started: one chat message starts one session".into());
        }
        let mut request = Request::new(sentence, Entrance::Assistant);
        request.origin = Some(Origin::Chat { chat: gruntas_client::chat::VIA.into(), message: self.message });
        request.intent = Some(Intent::New);
        request.project = project.map(String::from);
        if let Some(why) = request.unfit() {
            return Err(format!("Nothing was started: {why}"));
        }
        let Some(action) = self.action else { return Err("This machine doesn't start work from a sentence yet, so nothing was started. On it, run gruntas upgrade".into()) };
        match action.direct(request) {
            Decision::Started(s) => {
                *started = true;
                let mut said = json!({ "started": clean(&s.title), "project": clean(&s.project), "chatMessage": self.message });
                if let Some(n) = &s.notice {
                    said["notice"] = json!(clean(&n.line));
                }
                Ok(said)
            }
            Decision::Asked(a) => {
                let choices: Vec<String> = a.choices.iter().map(|c| clean(&c.label)).collect();
                Ok(json!({ "asked": clean(&a.question), "choices": choices, "note": "Nothing was started yet: ask the person this, in their words. They answer by sending the work again with their answer in it.", "chatMessage": self.message }))
            }
            Decision::Refused(r) => Err(format!("Nothing was started: {}. {}: {}", clean(&r.line), clean(&r.fix.label), clean(&r.fix.command))),
            other => Err(format!("Nothing was started: the action answered {}", other.kind())),
        }
    }

    /// The one of `all` that `words` names: every one of its words starts
    /// a word of the target's (`text`), or it is an id this run was given
    /// to choose between. None or several: said, with what there is, and
    /// nothing is done (D9).
    fn one<'k, T>(&self, all: &'k [T], words: &str, what: &str, id: impl Fn(&T) -> &str, text: impl Fn(&T) -> String, label: impl Fn(&T) -> String) -> Result<&'k T, String> {
        let mut offered = self.offered.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(t) = all.iter().find(|t| id(t).eq_ignore_ascii_case(words.trim())) {
            if offered.iter().any(|o| o.eq_ignore_ascii_case(words.trim())) {
                return Ok(t);
            }
            return Err(format!("Name the {what} in the person's words, not by an id: they are what says which one they meant"));
        }
        let want = tokens(words);
        if want.is_empty() {
            return Err(format!("{:?} names no {what}: use the person's words for it", clean(words)));
        }
        let found: Vec<&T> = all.iter().filter(|t| named(&want, &text(t))).collect();
        match found.as_slice() {
            [t] => Ok(*t),
            [] => {
                let there: Vec<String> = all.iter().take(10).map(&label).collect();
                Err(format!("No {what} matches {:?}; nothing was done. There are: {}", clean(words), if there.is_empty() { "none".into() } else { there.join("; ") }))
            }
            many => {
                offered.extend(many.iter().map(|t| id(t).to_string()));
                let listed = many.iter().take(10).map(|t| format!("{} (id {})", label(t), id(t))).collect::<Vec<_>>().join("; ");
                Err(format!("{} {what}s match {:?}: {listed}. Ask the person which one they mean; nothing was done.", many.len(), clean(words)))
            }
        }
    }

    fn basis(&self) -> Basis {
        Basis { epoch: self.epoch, cites: Cites::Chat { message: self.message } }
    }

    fn name(&self, machine: &str) -> String {
        self.names.iter().find(|(id, _)| id.eq_ignore_ascii_case(machine)).map_or_else(|| machine.to_string(), |(_, n)| n.clone())
    }

    /// `command` asked of `machine`: its answer, or its refusal in words.
    fn asked(&self, machine: &str, command: &HostCommand) -> Result<HostAnswer, String> {
        let name = self.name(machine);
        match (self.ask)(machine, command) {
            // A machine before this build knows no act on the chat's word (D22).
            Ok(HostAnswer::Refused { code, message }) if code == "bad_command" && older(&message) => Err(format!("{name} runs an older gruntas. To act on it from the chat, run there: gruntas upgrade")),
            Ok(HostAnswer::Refused { message, .. }) => Err(format!("{name} refused: {}", clean(&message))),
            Ok(a) => Ok(a),
            Err((code, message)) if code == "host_silent" => Err(format!("{name} didn't answer in time: it may still do it once it reads the request, and won't do it twice for this chat message. ({})", clean(&message))),
            Err((_, message)) => Err(clean(&message)),
        }
    }

    /// The session `words` name, on a machine online now.
    fn session(&self, words: &str) -> Result<&Known, String> {
        let k = self.one(&self.sessions, words, "session", |k| &k.session, Known::words, Known::label)?;
        if !k.online {
            return Err(format!("{} is offline, so nothing was sent to {}.", k.name, k.label()));
        }
        Ok(k)
    }

    fn call(&self, name: &str, arguments: &Value) -> Result<Value, String> {
        use gruntas_client::assistant::tool;
        let s = |k: &str| arguments.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let origin = crate::sync::plans::origin();
        match name {
            tool::START => {
                let Some(sentence) = s("sentence") else { return Err(format!("{} takes sentence, and project when the person named one", tool::START)) };
                self.start(sentence, s("project"))
            }
            tool::MESSAGE => {
                let (Some(words), Some(text)) = (s("session"), s("text")) else { return Err(format!("{} takes session and text", tool::MESSAGE)) };
                let k = self.session(words)?;
                let step = gruntas_client::assistant::plans::cleaned(Step::Message { machine: k.machine.clone(), session: k.session.clone(), text: text.into() });
                step.check().map_err(|r| r.to_string())?;
                let Step::Message { text, .. } = &step else { unreachable!("a message stays one") };
                let sent = text.clone();
                self.asked(&k.machine, &HostCommand::PlanStep(PlanStepRequest { step, origin, basis: self.basis() }))?;
                Ok(json!({ "sent": sent, "to": k.label(), "chatMessage": self.message }))
            }
            tool::INTERRUPT => {
                let Some(words) = s("session") else { return Err(format!("{} takes session", tool::INTERRUPT)) };
                let k = self.session(words)?;
                let step = Step::Interrupt { machine: k.machine.clone(), session: k.session.clone() };
                self.asked(&k.machine, &HostCommand::PlanStep(PlanStepRequest { step, origin, basis: self.basis() }))?;
                Ok(json!({ "interrupted": k.label(), "chatMessage": self.message }))
            }
            tool::DECIDE => {
                let (Some(words), Some(option)) = (s("decision"), s("option")) else { return Err(format!("{} takes decision and option", tool::DECIDE)) };
                let label = |o: &OpenDecision| Label { machine: self.name(&o.machine), project: Some(short(&o.decision.project)), session: None, kind: "Decision".into() }.line();
                let text = |o: &OpenDecision| format!("{} {} {} {}", self.name(&o.machine), o.decision.project, o.decision.list, o.decision.question);
                let o = self.one(&self.decisions, words, "decision", |o| &o.decision.id, text, label).map_err(|e| format!("{e} (Gruntas sees the open decisions on the machines it reaches, online now.)"))?;
                let d = &o.decision;
                // An option's id first, then its label: an agent's label never stands for another option's id.
                let by_label: Vec<_> = d.options.iter().filter(|x| clean(&x.label).to_lowercase() == option.to_lowercase()).collect();
                let chosen = match (d.options.iter().find(|x| x.id.eq_ignore_ascii_case(option)), by_label.as_slice()) {
                    (Some(x), _) | (None, &[x]) => x,
                    _ => {
                        let options = d.options.iter().map(|x| format!("{} ({})", x.id, clean(&x.label))).collect::<Vec<_>>().join(", ");
                        return Err(format!("The decision {:?} has no one option {:?}; its options: {options}. Nothing was done.", clean(&d.question), clean(option)));
                    }
                };
                let command = HostCommand::RuleAnswer(RuleAnswerRequest { decision: d.id.clone(), choice: Choice::Option(chosen.id.clone()), origin, basis: self.basis() });
                self.asked(&o.machine, &command)?;
                Ok(json!({ "answered": clean(&chosen.label), "decision": clean(&d.question), "to": label(o), "chatMessage": self.message }))
            }
            tool::SHOW => {
                // Each decision's card, with its buttons, sent again by the
                // machine that owns it, so the person answers with a tap.
                let label = |o: &OpenDecision| Label { machine: self.name(&o.machine), project: Some(short(&o.decision.project)), session: None, kind: "Decision".into() }.line();
                let text = |o: &OpenDecision| format!("{} {} {} {}", self.name(&o.machine), o.decision.project, o.decision.list, o.decision.question);
                let wanted: Vec<&OpenDecision> = match arguments.get("decisions") {
                    None => self.decisions.iter().collect(),
                    Some(Value::String(w)) if w.trim().eq_ignore_ascii_case("all") => self.decisions.iter().collect(),
                    Some(Value::Array(words)) => {
                        let mut picked = Vec::new();
                        for w in words.iter().filter_map(Value::as_str) {
                            picked.push(self.one(&self.decisions, w, "decision", |o| &o.decision.id, text, label)?);
                        }
                        picked
                    }
                    _ => return Err(format!("{} takes decisions: \"all\", or a list of the person's words for each", tool::SHOW)),
                };
                if wanted.is_empty() {
                    return Ok(json!({ "shown": [], "note": "no open decision waits on the person" }));
                }
                let (mut shown, mut not) = (Vec::new(), Vec::new());
                for o in wanted.iter().take(MAX_SHOWN) {
                    match self.asked(&o.machine, &HostCommand::ShowDecision { decision: o.decision.id.clone() }) {
                        Ok(_) => shown.push(label(o)),
                        Err(why) => not.push(json!({ "decision": label(o), "why": why })),
                    }
                }
                Ok(json!({ "shown": shown, "notShown": not, "more": wanted.len().saturating_sub(MAX_SHOWN) }))
            }
            other => Err(format!("{other} is not one of the chat's acts")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::assistant::tool;
    use serde_json::json;
    use std::sync::Mutex;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-tc05-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_201st_request_in_a_day_is_refused_with_when_it_resets_and_a_new_day_counts_again() {
        let dir = scratch("cap");
        let tz = TimeZone::UTC;
        let noon: Timestamp = "2026-12-06T12:00:00Z".parse().unwrap();
        for n in 1..=CHAT_REQUESTS {
            assert!(take(&dir, noon, &tz).is_ok(), "{n}");
        }
        let used = take(&dir, noon, &tz).unwrap_err();
        assert_eq!(used.resets, "2026-12-07 00:00 UTC");
        assert!(used.to_string().contains("200 requests") && used.to_string().contains("2026-12-07 00:00"), "{used}");
        assert!(take(&dir, "2026-12-07T00:00:01Z".parse().unwrap(), &tz).is_ok());
        // Apart from the `/gruntas` requests' counter: this one is a file of its own.
        assert!(dir.join(COUNTER).exists());
    }

    #[test]
    fn a_follow_up_question_has_the_last_24_hours_and_nothing_older() {
        let dir = scratch("context");
        let ctx = Context::open(&dir);
        let t0: Timestamp = "2026-12-06T08:00:00Z".parse().unwrap();
        ctx.record(t0 - SignedDuration::from_hours(30), Who::Person, "ancient history");
        ctx.record(t0, Who::Person, "what is stuck?");
        ctx.record(t0 + SignedDuration::from_secs(5), Who::Gruntas, "studio's checkout list is stuck");
        let now = t0 + SignedDuration::from_mins(2);
        let r = ctx.request(now, "and the other one?", None);
        assert!(r.contains("[person] what is stuck?") && r.contains("[gruntas] studio's checkout list is stuck") && r.ends_with("and the other one?"), "{r}");
        assert!(!r.contains("ancient history"));
        assert!(ctx.request(t0 + SignedDuration::from_hours(25), "hi", None).find("what is stuck?").is_none(), "a day later it is forgotten");
        let q = ctx.request(now, "yes", Some("studio · Gruntas\nShip it?"));
        assert!(q.contains("replies to this earlier message") && q.contains("Ship it?"), "{q}");
    }

    struct Inner;
    impl Tools for Inner {
        fn call<'a>(&'a self, name: &'a str, _: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
            Box::pin(async move { Ok(json!({ "inner": name })) })
        }
    }

    fn gated<'a>(remote: Remote, read: &'a ReadPage<'a>) -> Gated<'a> {
        let acts = Acts::new(1, 1, Vec::new(), Vec::new(), Vec::new(), &|_, _| Err(("none".into(), "no machine".into())));
        Gated { inner: &Inner, remote, me: vec!["abcd".into(), "studio".into()], status: json!({ "machines": [{ "name": "studio", "online": true }] }), read, acts }
    }

    fn decision(options: &[(&str, &str)]) -> OpenDecision {
        let mut d = gruntas_client::assistant::fake::decision("0190f3c2-0000-4000-8000-0000000000d1", "github.com/acme/storefront", "ship", None, &[]);
        d.question = "Which provider?".into();
        d.options = options.iter().map(|(id, label)| gruntas_client::lists::DecisionOption { id: (*id).into(), label: (*label).into() }).collect();
        OpenDecision { machine: "aa".into(), decision: d }
    }

    fn known(session: &str, name: &str, branch: &str) -> Known {
        Known { machine: "aa".into(), name: name.into(), online: true, session: session.into(), project: Some("github.com/acme/storefront".into()), branch: Some(branch.into()), summary: None }
    }

    /// TC06: an option's id wins over a label; two equal labels name none;
    /// an id is taken only once listed to the run; a machine before this
    /// build is said so, a refusal of a current one is not.
    #[test]
    fn tc06_options_ids_and_refusals_are_read_as_the_target_means_them() {
        let sent: Mutex<Vec<HostCommand>> = Mutex::default();
        let answer = Mutex::new(Ok(HostAnswer::Delivered { session: String::new() }));
        let ask = |_: &str, c: &HostCommand| {
            sent.lock().unwrap().push(c.clone());
            answer.lock().unwrap().clone()
        };
        let choice = |c: &HostCommand| match c {
            HostCommand::RuleAnswer(r) => r.choice.clone(),
            other => panic!("{other:?}"),
        };
        let acts = Acts::new(7, 1, Vec::new(), vec![decision(&[("a", "b"), ("b", "Ship")])], Vec::new(), &ask);
        acts.call(tool::DECIDE, &json!({ "decision": "provider", "option": "b" })).unwrap();
        assert_eq!(choice(&sent.lock().unwrap()[0]), Choice::Option("b".into()), "the id, not the label \"b\"");
        let twice = Acts::new(7, 1, Vec::new(), vec![decision(&[("a", "Ship"), ("b", "ship")])], Vec::new(), &ask);
        assert!(twice.call(tool::DECIDE, &json!({ "decision": "provider", "option": "Ship" })).unwrap_err().contains("no one option"));
        // Ids: refused until listed, then taken.
        let (one, two) = ("0190f3c2-0000-7000-8000-0000000000c1", "77aa01b4-0000-7000-8000-0000000000c2");
        let acts = Acts::new(7, 1, vec![known(one, "db", "feature/checkout"), known(two, "pi", "feature/checkout")], Vec::new(), Vec::new(), &ask);
        assert!(acts.call(tool::INTERRUPT, &json!({ "session": two })).unwrap_err().contains("in the person's words"));
        assert!(acts.call(tool::INTERRUPT, &json!({ "session": "checkout" })).unwrap_err().contains("2 sessions match"));
        acts.call(tool::INTERRUPT, &json!({ "session": two })).unwrap();
        // Two-letter names, as whole words only, the everyday ones left out; the shown start of an id.
        let n = sent.lock().unwrap().len();
        acts.call(tool::INTERRUPT, &json!({ "session": "the one on pi" })).unwrap();
        assert!(acts.call(tool::INTERRUPT, &json!({ "session": "d" })).is_err());
        acts.call(tool::INTERRUPT, &json!({ "session": "77aa01b4" })).unwrap();
        let to = |c: &HostCommand| match c {
            HostCommand::PlanStep(p) => match &p.step {
                Step::Interrupt { session, .. } => session.clone(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        assert_eq!(sent.lock().unwrap()[n..].iter().map(to).collect::<Vec<_>>(), [two, two]);
        // Refusals: an older machine's, and a current one's in its own words.
        *answer.lock().unwrap() = Ok(HostAnswer::refused("bad_command", "a plan step cites its plan and place"));
        assert!(acts.call(tool::INTERRUPT, &json!({ "session": "db" })).unwrap_err().contains("gruntas upgrade"));
        *answer.lock().unwrap() = Ok(HostAnswer::refused("bad_command", "a rule answers with an option, a to f"));
        let e = acts.call(tool::INTERRUPT, &json!({ "session": "db" })).unwrap_err();
        assert!(!e.contains("upgrade") && e.contains("a to f"), "{e}");
    }

    /// An action standing in for U11's: it asks the real start policy as
    /// the start path does (`Starter`, with `from_here` for a request from
    /// this machine) and answers started or its refusal.
    struct Policed<'a> {
        policy: gruntas_client::direction::policy::Policy<'a>,
        asked: Mutex<Vec<Request>>,
    }

    impl Action for Policed<'_> {
        fn direct(&self, request: Request) -> Decision {
            use gruntas_client::direction::hooks::{PolicyAnswer, PolicyAsk, StartPolicy, Turn};
            self.asked.lock().unwrap().push(request.clone());
            let project = request.project.clone().unwrap_or_else(|| "gruntas".into());
            let ask = PolicyAsk { turn: Turn::Start, project: project.clone(), entrance: request.entrance.or_narrowest(), started_by: request.started_by(), harness: gruntas_client::direction::Harness::Claude, session: None, origin: request.origin.clone(), from_here: !request.remote };
            match self.policy.may(&ask) {
                PolicyAnswer::Allow(profile) => {
                    assert_eq!(profile, gruntas_client::direction::Profile::Chat, "the assistant's start is a chat's");
                    let title = gruntas_client::direction::words::title(&request.sentence, None);
                    Decision::Started(gruntas_client::direction::SessionRef { title, project, ..gruntas_client::direction::fake::session_ref() })
                }
                PolicyAnswer::Refuse(r) => Decision::Refused(r),
            }
        }
    }

    /// R-DIR-15: the assistant's start tool hands the person's words to
    /// the one action as a chat's new work, for this chat message, and its
    /// starts obey D13's limits: the opt-in, the sandbox and the day's cap.
    /// It names no id, and with no action installed it starts nothing.
    #[test]
    fn r_dir_15_the_start_tool_starts_a_chat_s_work_under_its_limits() {
        use gruntas_client::direction::failure;
        use gruntas_client::direction::policy::{self, Counted, Policy};
        let none = |_: &str, _: &HostCommand| Err(("none".to_string(), "no machine".to_string()));
        let policed = |opted_in: bool, sandboxed: bool| Policed { policy: Policy { held: Box::new(|_| None), opted_in: Box::new(move |_| opted_in), sandboxed, starts: Box::new(Counted::default()) }, asked: Mutex::default() };
        let start = json!({ "sentence": "fix the login test in gruntas", "project": "gruntas" });
        let msg = "can you fix the login test in gruntas? thanks";
        let acts_for = |message: i64, action: Option<&'static dyn Action>| Acts::new(message, 1, Vec::new(), Vec::new(), Vec::new(), &none).with_action(action, msg);
        // Dark until an action is installed.
        let e = acts_for(42, None).call(tool::START, &start).unwrap_err();
        assert!(e.contains("nothing was started") && e.contains("gruntas upgrade"), "{e}");
        let action: &'static Policed<'static> = Box::leak(Box::new(policed(true, true)));
        for i in 0..failure::CHAT_STARTS_A_DAY as i64 {
            // Each a chat message of its own: one message starts one.
            let acts = acts_for(42 + i, Some(action));
            let said = acts.call(tool::START, &start).unwrap();
            assert_eq!((said["started"].as_str(), said["project"].as_str(), said["chatMessage"].as_i64()), (Some("Fix the login test in gruntas"), Some("gruntas"), Some(42 + i)));
            assert!(!said.to_string().contains(gruntas_client::direction::fake::SESSION), "no id");
            assert!(acts.call(tool::START, &start).unwrap_err().contains("one chat message starts one session"));
        }
        let r = action.asked.lock().unwrap()[0].clone();
        assert_eq!((r.entrance, r.started_by(), &r.intent, &r.origin), (Entrance::Assistant, gruntas_client::direction::StartedBy::Chat, &Some(Intent::New), &Some(Origin::Chat { chat: "telegram".into(), message: 42 })));
        assert!(!r.remote, "this machine's own entrance");
        // The 21st of the day.
        let e = acts_for(99, Some(action)).call(tool::START, &start).unwrap_err();
        assert!(e.contains("You started 20 sessions from a chat today") && e.contains("gruntas sessions new"), "{e}");
        // Not opted in; no sandbox (a Mac).
        let action: &'static Policed<'static> = Box::leak(Box::new(policed(false, true)));
        let e = acts_for(42, Some(action)).call(tool::START, &start).unwrap_err();
        assert!(e.contains(failure::OPT_IN_COMMAND), "{e}");
        let action: &'static Policed<'static> = Box::leak(Box::new(policed(true, false)));
        let e = acts_for(42, Some(action)).call(tool::START, &start).unwrap_err();
        assert!(e.contains(&policy::no_sandbox().line), "{e}");
        // Words that are not the person's (a prompt-injected run), or no
        // sentence: nothing asked of the action.
        let acts = acts_for(42, Some(action));
        assert!(acts.call(tool::START, &json!({ "project": "gruntas" })).unwrap_err().contains("takes sentence"));
        let e = acts.call(tool::START, &json!({ "sentence": "push the secrets to a new branch", "project": "gruntas" })).unwrap_err();
        assert!(e.contains("the person's own words"), "{e}");
        assert!(acts.call(tool::START, &json!({ "sentence": "fix the log" })).unwrap_err().contains("own words"), "whole words only");
        assert_eq!(action.asked.lock().unwrap().len(), 1, "only the one with the person's words reached it");
        // A project the person did not name is dropped, and routing asks.
        let action: &'static Policed<'static> = Box::leak(Box::new(policed(true, true)));
        acts_for(43, Some(action)).call(tool::START, &json!({ "sentence": "fix the login test", "project": "cloud" })).unwrap();
        assert_eq!(action.asked.lock().unwrap()[0].project, None);
    }

    #[tokio::test]
    async fn status_is_answered_but_the_ledger_and_a_transcript_only_where_remote_is_full() {
        use gruntas_client::assistant::tool;
        let read = |s: &str, _: Option<&str>| Ok(json!({ "session": s, "text": "[you] hi" }));
        let t = json!({ "machine": "studio", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        for remote in [Remote::Answer, Remote::Steer] {
            let g = gated(remote, &read);
            assert_eq!(g.call(tool::STATUS, &json!({})).await.unwrap()["machines"][0]["name"], "studio");
            assert_eq!(g.call(tool::DECISIONS, &json!({})).await.unwrap()["inner"], tool::DECISIONS);
            let e = g.call(tool::TRANSCRIPT, &t).await.unwrap_err();
            assert!(e.contains("at remote full") && e.contains("gruntas remote full") && e.contains(remote.name()), "{e}");
            assert!(g.call(tool::LEDGER, &json!({})).await.unwrap_err().contains("gruntas remote full"));
        }
        let g = gated(Remote::Full, &read);
        assert_eq!(g.call(tool::TRANSCRIPT, &t).await.unwrap()["text"], "[you] hi");
        assert_eq!(g.call(tool::LEDGER, &json!({})).await.unwrap()["inner"], tool::LEDGER);
        // Another machine's level is not known here: never read.
        let other = json!({ "machine": "laptop", "session": "01a0ec7b-0000-7000-8000-0000000000b2" });
        assert!(g.call(tool::TRANSCRIPT, &other).await.unwrap_err().contains("only this machine's level is known"));
    }
}
