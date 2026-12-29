//! "How is it going?" in the chat, answered with no model: from what the
//! daemon knows of the person's held sessions (`HeldSessions`), the route
//! lines this machine said (`chat_route`) and each session's worktree. So
//! it is answered at once, while the assistant runs, and when no account
//! can run it.
//!
//! **Which questions** (`asks`). Only a message that is nothing but such a
//! question, by its form: "how is it going?", "what's running?", "any
//! update on the login test?", "is it done?". What it is about is either
//! general ("it", "the work") or named; a named one must be words of one
//! held session's title and project (`Asked::about`), else the facts cannot
//! answer and the message goes on as any other. One word more ("…and why?")
//! and it is not this either.
//!
//! **Which sessions** (`relevant`). For a general question, those asked for
//! in the chat: started from it, or on one of this machine's route lines;
//! at work or waiting now, or asked about within `RECENT`. The others are
//! only counted. For a named one, the sessions it names, wherever they were
//! started. A stopped one is never listed.
//!
//! **What is said** (`said`): the title, project, state, age, whether files
//! changed, and the PR's link. Never an id, a path, a machine, an account
//! or a model (D19). What this machine cannot see is said as not known.

use gruntas_client::chat::VIA;
use gruntas_client::direction::hooks::HeldSession;
use gruntas_client::direction::ship::Stands;
use gruntas_client::direction::{Origin, SessionState};
use gruntas_client::lists;
use gruntas_client::status::Task;
use jiff::{SignedDuration, Timestamp};

/// How long a session that is no longer at work is still told of, from when
/// it was last asked for.
pub const RECENT: SignedDuration = SignedDuration::from_hours(24);

/// What a session's work came to, as this machine can tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Work {
    /// Whether it changed files; none when this machine cannot see.
    pub changed: Option<bool>,
    /// Its PR's link, as it was reported.
    pub pr: Option<String>,
    /// How that PR stands, when this machine ships it (`ship::stands`).
    pub stands: Option<Stands>,
}

impl Work {
    /// `session`'s, `changed` being what its worktree here says, if it has
    /// one, and `tasks` the boards'. A session on another machine is known
    /// to have changed files only when its board says some are uncommitted:
    /// what it committed is not on the board, so otherwise it is not known.
    pub fn seen(session: &str, changed: Option<bool>, tasks: &[Task]) -> Work {
        let its = tasks.iter().find(|t| t.id == session).map(|t| &t.metadata.gruntas);
        let dirty = its.and_then(|g| g.dirty.as_ref()).filter(|d| d.value).map(|_| true);
        Work { changed: changed.or(dirty), pr: its.and_then(|g| g.pr.as_ref()).map(|p| p.value.clone()), stands: None }
    }
}

/// A question about how work is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The words that name what it is about; none for all of it.
    about: Vec<String>,
}

impl Asked {
    /// Whether it names nothing: it is about all of the work.
    pub fn general(&self) -> bool {
        self.about.is_empty()
    }

    /// Whether it is about `h`: by its title's and project's words.
    fn names(&self, h: &HeldSession) -> bool {
        let words = words(&format!("{} {}", h.title, h.project));
        self.about.iter().all(|w| words.contains(w))
    }
}

/// Words before the question that change nothing of it.
const BEFORE: [&str; 22] = ["hey", "hi", "hello", "ok", "okay", "so", "and", "please", "pls", "gruntas", "can", "could", "would", "will", "you", "tell", "show", "give", "me", "us", "just", "quick"];
/// Words after it that change nothing of it.
const AFTER: [&str; 15] = ["now", "today", "please", "pls", "thanks", "thx", "so", "far", "yet", "again", "currently", "right", "already", "overall", "there"];
/// Words that say the work in general, or join those that name it.
const GENERAL: [&str; 42] = [
    "it", "this", "that", "they", "them", "these", "those", "everything", "anything", "all", "things", "stuff", "the", "a", "an", "my", "our", "your", "we", "of", "on", "in", "for", "with", "at", "work", "session", "sessions", "agent",
    "agents", "task", "tasks", "job", "jobs", "run", "runs", "one", "ones", "project", "repo", "still", "any",
];
/// What a report on work is called.
const REPORT: [&str; 6] = ["status", "update", "updates", "progress", "news", "state"];

/// `s`'s words: lower case, apostrophes dropped ("what's" is "whats"), split
/// at anything else that is no letter or digit.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase().replace(['\'', '\u{2019}'], "").split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// The words of `text`'s one clause, a greeting before it and thanks after
/// it apart: none when it says more, as what it adds may be work to do
/// ("how's the login test, fix it").
fn only_clause(text: &str) -> Option<Vec<String>> {
    let mut clauses: Vec<Vec<String>> = Vec::new();
    for l in text.lines() {
        clauses.push(Vec::new());
        // A mark ends a clause only at a word's end: "gruntas.com" is a word.
        for token in l.split_whitespace() {
            clauses.last_mut()?.extend(words(token));
            if token.ends_with([',', ';', ':', '.', '!', '?', '-', '\u{2013}', '\u{2014}']) {
                clauses.push(Vec::new());
            }
        }
    }
    clauses.retain(|c| !c.iter().all(|w| BEFORE.contains(&w.as_str()) || AFTER.contains(&w.as_str())));
    (clauses.len() == 1).then(|| clauses.remove(0))
}

/// `text` as a question about how work is going; none when it is anything
/// else, or anything more.
pub fn asks(text: &str) -> Option<Asked> {
    let all = only_clause(text)?;
    let mut t: Vec<&str> = all.iter().map(String::as_str).collect();
    if t.iter().skip(1).any(|w| ["and", "then", "but"].contains(w)) {
        return None;
    }
    while t.first().is_some_and(|w| BEFORE.contains(w)) {
        t.remove(0);
    }
    while t.last().is_some_and(|w| AFTER.contains(w)) {
        t.pop();
    }
    // "update?" asks; "update" alone could be work to do.
    let marked = text.trim_end().ends_with('?');
    let about = how(&t).or_else(|| what(&t).or_else(|| report(&t, marked)).or_else(|| is_it(&t)).map(<[&str]>::to_vec))?;
    Some(Asked { about: about.iter().filter(|w| !GENERAL.contains(w)).map(|w| w.to_string()).collect() })
}

/// `t` less the ending `end`.
fn without<'a, 'w>(t: &'a [&'w str], end: &[&str]) -> Option<&'a [&'w str]> {
    t.ends_with(end).then(|| &t[..t.len() - end.len()])
}

/// `t` split around the first of `ends` it has: what comes before it, and
/// what it goes on to name ("… going with the login test").
fn around<'a, 'w>(t: &'a [&'w str], ends: &[&[&'w str]]) -> Option<(&'a [&'w str], &'a [&'w str])> {
    ends.iter().find_map(|end| {
        without(t, end).map(|before| (before, &t[t.len()..])).or_else(|| {
            (0..t.len()).find_map(|i| match t[i..].strip_prefix(*end)? {
                ["with" | "on" | "in" | "for", named @ ..] if !named.is_empty() => Some((&t[..i], named)),
                _ => None,
            })
        })
    })
}

/// "How is … going?", "how are … coming along?", "how is it going with …?",
/// "how did … go?", "how far is …?", "how is <named>?", "how's the progress
/// on …?": what it is about.
fn how<'w>(t: &[&'w str]) -> Option<Vec<&'w str>> {
    // Said of work, and to whoever does it: "how are you getting on?" asks
    // after the work, and "how are you doing?" after the assistant.
    const WORKING: [&[&str]; 5] = [&["progressing"], &["coming", "along"], &["coming", "on"], &["getting", "on"], &["getting", "along"]];
    const ENDS: [&[&str]; 3] = [&["going"], &["doing"], &["looking"]];
    let t = match t {
        ["how", "did", rest @ ..] => return around(rest, &[&["go"]]).map(|(before, named)| [before, named].concat()),
        ["how", "far", "is" | "are", rest @ ..] | ["how", "far", "along", "is" | "are", rest @ ..] => return Some(without(rest, &["along"]).unwrap_or(rest).to_vec()),
        ["how", "is" | "are", rest @ ..] | ["hows", rest @ ..] => rest,
        _ => return None,
    };
    let working = around(t, &WORKING);
    let (before, named) = working.or_else(|| around(t, &ENDS)).unwrap_or((t, &[]));
    let before = match before {
        ["you"] if working.is_some() || !named.is_empty() => &[],
        // "How's the progress on …?", as "what's the progress on …?".
        _ => report(before, true).unwrap_or(before),
    };
    Some([before, named].concat())
}

/// "What's running?", "what is going on (in …)?", "what are … working on?",
/// "what's the status of …?".
fn what<'a, 'w>(t: &'a [&'w str]) -> Option<&'a [&'w str]> {
    let t = match t {
        ["what", "is" | "are", rest @ ..] | ["whats", rest @ ..] => rest,
        ["where", "are", "we" | "things", rest @ ..] => return Some(rest),
        ["anything", rest @ ..] => rest,
        _ => return None,
    };
    match t {
        ["running" | "happening", rest @ ..] | ["going", "on", rest @ ..] | ["in", "progress", rest @ ..] | ["being", "worked", "on", rest @ ..] => return Some(rest),
        // The one place "you" is the work's: "what are you working on?".
        ["you", "working", "on"] | ["you", "doing"] => return Some(&[]),
        _ => {}
    }
    without(t, &["working", "on"]).or_else(|| without(t, &["doing"])).or_else(|| report(t, true))
}

/// "Any update (on …)?", "the status of …", "status".
fn report<'a, 'w>(t: &'a [&'w str], marked: bool) -> Option<&'a [&'w str]> {
    let (determined, t) = match t {
        ["a" | "an" | "any" | "the" | "current" | "latest", "current" | "latest" | "quick" | "new", rest @ ..] | ["a" | "an" | "any" | "the" | "current" | "latest", rest @ ..] => (true, rest),
        _ => (false, t),
    };
    match t {
        ["status", "update" | "updates"] => Some(&[]),
        [w] if REPORT.contains(w) => (*w != "update" && *w != "state" || determined || marked).then_some(&[]),
        [w, "on" | "of" | "for" | "with", rest @ ..] if REPORT.contains(w) && !rest.is_empty() => Some(rest),
        _ => None,
    }
}

/// "Is … done?", "is … ready?", "has … finished?", "did … finish?".
fn is_it<'a, 'w>(t: &'a [&'w str]) -> Option<&'a [&'w str]> {
    match t {
        ["are", "you", "done" | "finished"] => Some(&[]),
        ["is" | "are", rest @ .., "done" | "finished" | "ready" | "complete" | "completed" | "running" | "going" | "progressing"] | ["has" | "have", rest @ .., "finished" | "started" | "completed" | "failed"] | ["did", rest @ .., "finish" | "start" | "fail"] if !rest.is_empty() => Some(rest),
        _ => None,
    }
}

/// One session as it is told of: what is held, whether the chat asked for
/// it, and when it last did.
#[derive(Debug, Clone)]
pub struct Told {
    pub held: HeldSession,
    pub here: bool,
    pub asked_ms: i64,
}

impl Told {
    /// `held`, `line` being when this machine's chat last started or
    /// messaged it, if it did (`chat_route::asked_at`).
    pub fn of(held: HeldSession, line: Option<Timestamp>) -> Told {
        let chat = matches!(&held.origin, Some(Origin::Chat { chat, .. }) if chat == VIA);
        let asked_ms = line.map_or(held.started_ms, |t| t.as_millisecond().max(held.started_ms));
        Told { here: chat || line.is_some(), asked_ms, held }
    }

    fn at_work(&self) -> bool {
        matches!(self.held.state, SessionState::Queued | SessionState::Cloning | SessionState::Running | SessionState::Waiting | SessionState::Unknown)
    }
}

/// The sessions of `all` the question `asked` is about at `now`, those that
/// need the person first, then the latest; and how many others are at work,
/// for a general question. None when it names something no session is: the
/// facts cannot answer it.
pub fn relevant(asked: &Asked, all: Vec<Told>, now: Timestamp) -> Option<(Vec<HeldSession>, usize)> {
    let mut held: Vec<Told> = all.into_iter().filter(|t| t.held.state != SessionState::Ended).collect();
    let mut elsewhere = 0;
    if asked.general() {
        elsewhere = held.iter().filter(|t| !t.here && t.at_work()).count();
        let since = (now - RECENT).as_millisecond();
        held.retain(|t| t.here && (t.at_work() || t.asked_ms >= since));
    } else {
        held.retain(|t| asked.names(&t.held));
        if held.is_empty() {
            return None;
        }
    }
    held.sort_by_key(|t| (!matches!(t.held.state, SessionState::Waiting | SessionState::Failed), std::cmp::Reverse(t.held.started_ms)));
    Some((held.into_iter().map(|t| t.held).collect(), elsewhere))
}

/// A held session's text on one line, without the relay's bold marks.
fn line(s: &str, most: usize) -> String {
    let s = lists::clean(s).replace('*', "");
    if s.chars().count() <= most { s } else { s.chars().take(most - 1).chain(std::iter::once('…')).collect() }
}

fn state_words(s: SessionState) -> &'static str {
    match s {
        SessionState::Running | SessionState::Unknown => "Running",
        SessionState::Waiting => "Needs you",
        SessionState::Idle => "Ready",
        SessionState::Failed => "Failed",
        SessionState::Ended => "Stopped",
        SessionState::Queued => "Queued",
        SessionState::Cloning => "Getting the clone",
    }
}

fn age(from_ms: i64, now: Timestamp) -> String {
    match (now.as_millisecond() - from_ms).max(0) / 60_000 {
        m if m < 60 => format!("{} min", m.max(1)),
        m if m < 24 * 60 => format!("{} h", m / 60),
        m => format!("{} d", m / (24 * 60)),
    }
}

/// `url` when it is a pull request's link that can be said as given.
fn pr_link(url: &str) -> Option<&str> {
    let plain = url.starts_with("https://") && url.contains("/pull/") && url.len() <= 200 && url.chars().all(|c| c.is_ascii_graphic());
    plain.then_some(url)
}

/// The answer: `held`, each with its `work`, at `now`; the messages still
/// being `placed`, by their words; and `elsewhere`, how many others are at
/// work.
pub fn said(held: &[HeldSession], work: &[Work], placed: &[String], elsewhere: usize, now: Timestamp) -> String {
    let mut out: Vec<String> = held
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let w = work.get(i).cloned().unwrap_or_default();
            let pr = w.pr.as_deref().and_then(pr_link);
            let files = match (pr, w.changed) {
                (Some(_), _) | (_, Some(true)) => "files changed",
                (None, Some(false)) => "no files changed",
                (None, None) => "file changes not known here",
            };
            // At rest, what counts is where its PR is (OC12).
            let state = match (h.state, w.stands) {
                (SessionState::Idle, Some(stands)) => stands.words(),
                (state, _) => state_words(state),
            };
            let head = format!("{} · {}\n{state} · {} · {files}", line(&h.title, gruntas_client::direction::words::MAX_TITLE), line(&h.project, gruntas_client::chat::MAX_SHORT), age(h.started_ms, now));
            pr.map_or(head.clone(), |url| format!("{head}\n{url}"))
        })
        .collect();
    out.extend(placed.iter().map(|words| format!("Still working on \"{words}\"")));
    if out.is_empty() {
        out.push("Nothing you asked for here is in progress".into());
    }
    if elsewhere > 0 {
        out.push(format!("+ {elsewhere} more at work, not from this chat"));
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake;

    fn now() -> Timestamp {
        Timestamp::from_millisecond(fake::held_session().started_ms).unwrap() + SignedDuration::from_mins(12)
    }

    fn about(text: &str) -> Option<String> {
        asks(text).map(|a| a.about.join(" "))
    }

    /// OC03: a question about how work is going is known by its form, with
    /// what it names.
    #[test]
    fn oc03_a_question_about_how_work_is_going_is_read_with_what_it_names() {
        for t in [
            "How is it going?", "how's it going", "hey, how’s it going so far?", "How are things coming along?", "how did it go?", "what's going on?", "What is running right now?", "what are you working on?", "what are the agents doing?",
            "any updates? thanks!", "Any progress yet?", "status", "Status?", "update?", "what's the status?", "give me a status update", "where are we?", "is it done yet?", "are you done?", "did it finish?", "has it finished?", "tell me the current status",
            "how's progress?", "how is the progress going?", "how are you getting on?", "how are you getting along with it?", "is it ready?", "how is everything progressing?",
        ] {
            assert_eq!(about(t).as_deref(), Some(""), "{t}");
        }
        for (t, named) in [
            ("How is the login test going?", "login test"),
            ("how's the login-test", "login test"),
            ("what's the status of the login test in gruntas?", "login test gruntas"),
            ("any news on gruntas?", "gruntas"),
            ("is the login test done?", "login test"),
            ("what's going on in gruntas?", "gruntas"),
            ("how's the progress on the login test?", "login test"),
            ("how is it going with the login test?", "login test"),
            ("how are you getting on with the login test?", "login test"),
            ("how are you doing with the login test?", "login test"),
            ("how is the login test coming along in gruntas?", "login test gruntas"),
            ("how did it go with the login test?", "login test"),
            ("is the login test ready yet?", "login test"),
            // "Status" is part of the name here, not the question.
            ("how is the status page going?", "status page"),
        ] {
            assert_eq!(about(t).as_deref(), Some(named), "{t}");
        }
    }

    /// OC03: work to do, thanks, and a question that asks more are not it.
    #[test]
    fn oc03_anything_more_than_the_question_is_not_it() {
        for t in [
            "update", "please update", "update the login test", "status page is broken, fix it", "stop it", "how is it going? also add a footer", "how is it going and why did it pick Stripe?", "how's the login test, fix it", "how is the login test\nfix it", "how is it going - stop it", "what's stuck?", "what changed overnight?", "thanks", "", "?", "why is it slow?",
            "fix the login test", "tell the login one to use cents", "make progress on the login test", "what's on today?", "did you fix it?", "how did you go about it?", "is it ready to merge?",
        ] {
            assert_eq!(about(t), None, "{t}");
        }
        // "you" names no session, so the assistant answers a greeting.
        for t in ["how are you?", "how are you doing?", "how are you going?", "are you ready?"] {
            assert_eq!(about(t).as_deref(), Some("you"), "{t}");
        }
        let none = relevant(&asks("how are you doing?").unwrap(), vec![Told::of(fake::held_session(), None)], now());
        assert!(none.is_none());
    }

    /// OC03: a general question lists what the chat asked for and counts the
    /// rest; one that names a session finds it wherever it was started; one
    /// that names nothing held is not answered here.
    #[test]
    fn oc03_the_sessions_told_of_are_the_chats_or_the_ones_named() {
        let chat = fake::held_session();
        let held = |session: &str, title: &str, state| HeldSession { session: session.into(), title: title.into(), state, origin: None, ..chat.clone() };
        let old = HeldSession { session: "old".into(), state: SessionState::Idle, started_ms: chat.started_ms - 3 * 86_400_000, ..chat.clone() };
        let all = || {
            vec![
                Told::of(chat.clone(), None),
                Told::of(held("terminal", "Bump serde", SessionState::Running), None),
                Told::of(held("messaged", "Checkout totals", SessionState::Waiting), Some(now())),
                Told::of(held("stopped", "Gone", SessionState::Ended), Some(now())),
                Told::of(old.clone(), None),
            ]
        };
        let ids = |q: &str| relevant(&asks(q).unwrap(), all(), now()).map(|(h, n)| (h.into_iter().map(|h| h.session).collect::<Vec<_>>(), n));
        assert_eq!(ids("how is it going?"), Some((vec!["messaged".into(), chat.session.clone()], 1)), "the one that needs the person first");
        assert_eq!(ids("how is bump serde going?"), Some((vec!["terminal".into()], 0)));
        assert_eq!(ids("how is the weather going?"), None);
        // Messaged again since: told of though it started days ago.
        let again = Told::of(old.clone(), Some(now()));
        assert_eq!(relevant(&asks("status").unwrap(), vec![again], now()).unwrap().0.len(), 1);
    }

    /// OC03: a session on another machine is told by its board, and what the
    /// board can't say is not known, never "no".
    #[test]
    fn oc03_another_machines_session_is_told_by_its_board() {
        let task = |id: &str, dirty: bool, pr: Option<&str>| -> Task {
            let field = |v: serde_json::Value| serde_json::json!({ "value": v, "source": "harness" });
            let mut g = serde_json::json!({ "dirty": field(dirty.into()) });
            if let Some(pr) = pr {
                g["pr"] = field(pr.into());
            }
            serde_json::from_value(serde_json::json!({ "id": id, "status": { "state": "TASK_STATE_WORKING", "timestamp": "2026-12-27T12:00:00Z" }, "metadata": { "https://gruntas.com/a2a/status/v1": g } })).unwrap()
        };
        let tasks = [task("a", true, None), task("b", false, Some("https://github.com/acme/app/pull/3"))];
        assert_eq!(Work::seen("a", None, &tasks), Work { changed: Some(true), ..Work::default() });
        assert_eq!(Work::seen("b", None, &tasks), Work { pr: Some("https://github.com/acme/app/pull/3".into()), ..Work::default() });
        assert_eq!(Work::seen("b", Some(false), &tasks).changed, Some(false), "its worktree here says");
        assert_eq!(Work::seen("c", None, &tasks), Work::default());
    }

    /// OC03, D19: each session's title, project, state, age, files and PR,
    /// and no id, path or machine.
    #[test]
    fn oc03_the_answer_says_each_sessions_facts_and_no_id_or_path() {
        let h = fake::held_session();
        let idle = HeldSession { title: "Calmer **hero**".into(), state: SessionState::Idle, ..h.clone() };
        let work = [Work { changed: Some(false), ..Work::default() }, Work { pr: Some("https://github.com/gruntas/gruntas/pull/42".into()), ..Work::default() }];
        let text = said(&[h.clone(), idle], &work, &[], 1, now());
        assert_eq!(
            text,
            "Fix the login test · gruntas\nRunning · 12 min · no files changed\n\nCalmer hero · gruntas\nReady · 12 min · files changed\nhttps://github.com/gruntas/gruntas/pull/42\n\n+ 1 more at work, not from this chat"
        );
        assert!(!text.contains(&h.session) && !text.contains(&h.worktree) && !text.contains(&h.machine));
        assert!(said(std::slice::from_ref(&h), &[Work::default()], &[], 0, now()).ends_with("file changes not known here"), "never guessed");
        // OC12: at rest with a PR gruntas ships, where that is; at work, that.
        for (stands, words) in [(Stands::Ready, "PR ready"), (Stands::Shipping, "Shipping"), (Stands::Merged, "Merged")] {
            let w = [Work { stands: Some(stands), ..work[1].clone() }];
            let idle = HeldSession { state: SessionState::Idle, ..h.clone() };
            assert!(said(&[idle], &w, &[], 0, now()).contains(&format!("\n{words} · 12 min")));
            assert!(said(std::slice::from_ref(&h), &w, &[], 0, now()).contains("\nRunning · 12 min"));
        }
        assert!(!said(&[h], &[Work { pr: Some("javascript:x/pull/1".into()), ..Work::default() }], &[], 0, now()).contains("javascript"));
        assert_eq!(said(&[], &[], &[], 0, now()), "Nothing you asked for here is in progress");
    }
}
