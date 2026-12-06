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
        out + "The person now writes in the chat: " + &clean(text)
    }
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
        Err(format!("{what} is read from the chat only on a machine at `remote full`, and {on} is at `remote {}`: on {on}, run `gruntas remote full`", self.remote.name()))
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
                        return Err(format!("A transcript is read from the chat only on a machine at `remote full`, and only this machine's level is known here: ask on {}, or at a terminal", clean(machine)));
                    }
                    self.full("A transcript")?;
                    (self.read)(session, s("page"))
                }
                tool::MESSAGE | tool::INTERRUPT | tool::DECIDE => self.acts.call(name, arguments),
                other => self.inner.call(other, arguments).await,
            }
        })
    }
}

/// One session a chat run may name: its machine, and what tells it apart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    /// Its machine's device id.
    pub machine: String,
    /// Its machine's name, as the chat shows it.
    pub name: String,
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Its status line, the agent's words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl Known {
    /// "<machine> · <project> · <branch>", as the chat labels it (D8).
    pub fn label(&self) -> String {
        Label { machine: self.name.clone(), project: self.project.as_deref().map(short), session: Some(self.branch.clone().unwrap_or_else(|| self.session.chars().take(8).collect())), kind: "Session".into() }.line()
    }

    fn words(&self) -> String {
        [Some(&self.name), Some(&self.session), self.project.as_ref(), self.branch.as_ref(), self.summary.as_ref()].into_iter().flatten().map(|s| s.to_lowercase()).collect::<Vec<_>>().join(" ")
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
    pub message: i64,
    /// The assistant record's epoch the run was judged under.
    pub epoch: u64,
    /// The sessions on the person's machines.
    pub sessions: Vec<Known>,
    /// The open decisions on the person's machines.
    pub decisions: Vec<OpenDecision>,
    /// Each machine's name by its device id.
    pub names: Vec<(String, String)>,
    pub ask: &'a Ask<'a>,
}

/// Words that name no session or decision by themselves.
const FILLER: [&str; 12] = ["the", "one", "that", "this", "session", "agent", "decision", "question", "and", "for", "with", "about"];

/// The words in `words` that tell a target apart: lower case, three
/// letters or more, `FILLER` left out.
fn tokens(words: &str) -> Vec<String> {
    words.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 3 && !FILLER.contains(w)).map(String::from).collect()
}

/// The one of `all` that `words` names: by its id, or every token found
/// in its words. None or several: said, with what there is, and nothing
/// is done (D9).
fn one<'k, T>(all: &'k [T], words: &str, what: &str, id: impl Fn(&T) -> &str, text: impl Fn(&T) -> String, label: impl Fn(&T) -> String) -> Result<&'k T, String> {
    if let Some(t) = all.iter().find(|t| id(t).eq_ignore_ascii_case(words.trim())) {
        return Ok(t);
    }
    let want = tokens(words);
    if want.is_empty() {
        return Err(format!("{words:?} names no {what}: give its id, or the person's words for it"));
    }
    let found: Vec<&T> = all.iter().filter(|t| {
        let have = text(t);
        want.iter().all(|w| have.contains(w.as_str()))
    }).collect();
    let listed = |ts: &[&T]| ts.iter().take(10).map(|t| format!("{} ({})", label(t), id(t))).collect::<Vec<_>>().join("; ");
    match found.as_slice() {
        [t] => Ok(*t),
        [] => Err(format!("No {what} matches {:?}; nothing was done. There are: {}", clean(words), if all.is_empty() { "none".into() } else { listed(&all.iter().collect::<Vec<_>>()) })),
        many => Err(format!("{} {what}s match {:?}: {}. Ask the person which one they mean; nothing was done.", many.len(), clean(words), listed(many))),
    }
}

impl Acts<'_> {
    fn basis(&self) -> Basis {
        Basis { epoch: self.epoch, cites: Cites::Chat { message: self.message } }
    }

    fn name(&self, machine: &str) -> String {
        self.names.iter().find(|(id, _)| id.eq_ignore_ascii_case(machine)).map_or_else(|| machine.to_string(), |(_, n)| n.clone())
    }

    /// `command` asked of `machine`: its answer, or its refusal in words.
    fn asked(&self, machine: &str, command: &HostCommand) -> Result<HostAnswer, String> {
        match (self.ask)(machine, command) {
            Ok(HostAnswer::Refused { message, .. }) => Err(format!("{} refused: {}", self.name(machine), clean(&message))),
            Ok(a) => Ok(a),
            Err((_, message)) => Err(clean(&message)),
        }
    }

    fn session(&self, words: &str) -> Result<&Known, String> {
        one(&self.sessions, words, "session", |k| &k.session, Known::words, Known::label)
    }

    fn call(&self, name: &str, arguments: &Value) -> Result<Value, String> {
        use gruntas_client::assistant::tool;
        let s = |k: &str| arguments.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty());
        let origin = crate::sync::plans::origin();
        match name {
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
                let text = |o: &OpenDecision| format!("{} {} {} {}", self.name(&o.machine), o.decision.project, o.decision.list, o.decision.question).to_lowercase();
                let o = one(&self.decisions, words, "decision", |o| &o.decision.id, text, label)?;
                let d = &o.decision;
                let Some(chosen) = d.options.iter().find(|x| x.id.eq_ignore_ascii_case(option) || clean(&x.label).eq_ignore_ascii_case(option)) else {
                    let options = d.options.iter().map(|x| format!("{} ({})", x.id, clean(&x.label))).collect::<Vec<_>>().join(", ");
                    return Err(format!("The decision {:?} has no option {:?}; its options: {options}. Nothing was done.", clean(&d.question), clean(option)));
                };
                let command = HostCommand::RuleAnswer(RuleAnswerRequest { decision: d.id.clone(), choice: Choice::Option(chosen.id.clone()), origin, basis: self.basis() });
                self.asked(&o.machine, &command)?;
                Ok(json!({ "answered": clean(&chosen.label), "decision": clean(&d.question), "to": label(o), "chatMessage": self.message }))
            }
            other => Err(format!("{other} is not one of the chat's acts")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let acts = Acts { message: 1, epoch: 1, sessions: Vec::new(), decisions: Vec::new(), names: Vec::new(), ask: &|_, _| Err(("none".into(), "no machine".into())) };
        Gated { inner: &Inner, remote, me: vec!["abcd".into(), "studio".into()], status: json!({ "machines": [{ "name": "studio", "online": true }] }), read, acts }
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
            assert!(e.contains("`remote full`") && e.contains("gruntas remote full") && e.contains(remote.name()), "{e}");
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
