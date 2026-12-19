//! A started session's question, held by the daemon that runs it (the
//! Direction spec, D14, D17, R-DIR-11, R-DIR-17): `direction::QuestionHold`.
//!
//! **Held, with no time limit.** The start path hands the question over
//! (`Hold::hold`) instead of keeping a client for 60 seconds. It becomes a
//! decision on the session's own list (`LIST_PREFIX`), outside any project
//! so it never leaves this machine (as the machine names' decisions do),
//! with the question's options as its options, a to f. So the paths that
//! answer decisions answer it: `gruntas decide`, and a ring's buttons in
//! the chat (`chat::decision`). It rings at once, as `decision:<id>`, the
//! event the change log's watch (`rings::observe`) would ring it under, so
//! it rings once, not twice.
//!
//! **One reminder** (`Hold::tick`): still open `REMIND_AFTER` after it was
//! held, it rings once more; then it waits quietly at the top of `gruntas
//! status` (`waiting`), with its age.
//!
//! **Answered.** `tick` finds its decision answered and hands the answer to
//! the session through `Answerer` (the daemon's `approve`), then closes it.
//! Answered at the terminal instead (an attached client answered the
//! approval), the start path calls `answered_elsewhere`, and the decision is
//! withdrawn. A question whose decision was withdrawn or is gone is dropped.
//!
//! **A secret** (`Question::secret`) is never written to the lists: its
//! answer would be kept there. It rings content-free, for the session, and
//! is answered at the terminal (`gruntas sessions attach`).
//!
//! **The phone offer** (D17, `offer`): with two machines or more and no
//! phone paired, the first question that waits `OFFER_AFTER` offers
//! Telegram on `gruntas status`, once (`OFFER`). Never after a phone is
//! paired, nor after the person said no to `gruntas telegram`
//! (`decline_offer`).

use super::chat;
use super::rings;
use crate::daemon::lists::{Claim, Store};
use crate::daemon::registry::write_private_synced;
use gruntas_client::direction::{HeldQuestion, HeldSessions, QuestionHold};
use gruntas_client::lists::{self, Choice, DecisionState, NewDecision, Resolution};
use gruntas_client::protocol::{Question, QuestionAnswer};
use gruntas_client::ring::{Class, Item};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The questions held and the offer's state, beside the daemon's other state.
pub const FILE: &str = "held-questions.json";
/// The list a session's questions go on: `questions/<session>`.
pub const LIST_PREFIX: &str = "questions/";
/// The kind of the decision a question is.
pub const KIND: &str = "question";
/// How long a question is open before its one reminder (D14).
pub const REMIND_AFTER: SignedDuration = SignedDuration::from_mins(30);
/// How long a question waits before it offers Telegram (D17).
pub const OFFER_AFTER: SignedDuration = SignedDuration::from_mins(2);
/// The phone offer, as `gruntas status` says it: the command alone on its
/// own line (D18).
pub const OFFER: [&str; 2] = ["→ Answer from Telegram:", "  gruntas telegram"];
/// The options a question with fewer than two offers: answered in words
/// meanwhile (`gruntas decide <id> --text`).
const YES_NO: [&str; 2] = ["Yes", "No"];

/// Held while `FILE` is read and written: the daemon holds and answers
/// questions, and `gruntas status` marks the offer shown.
const LOCK: &str = "held-questions.lock";

/// `name` in `dir`, locked: one reader-writer at a time, whichever thread
/// or process on this machine (as the lists' store is).
pub(super) fn locked(dir: &Path, name: &str) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(name))?;
    lock.lock()?;
    Ok(lock)
}

/// One question held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Held {
    session: String,
    title: String,
    project: String,
    request: String,
    question: Question,
    /// Its decision's id; none for a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision: Option<String>,
    at: String,
    /// How many times it rang: 1, then 2 after the reminder.
    rings: u32,
}

impl Held {
    fn since(&self, now: Timestamp) -> SignedDuration {
        self.at.parse::<Timestamp>().map_or(SignedDuration::ZERO, |t| now.duration_since(t).max(SignedDuration::ZERO))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    held: Vec<Held>,
    /// The phone offer was shown (D17).
    #[serde(default)]
    offered: bool,
    /// The person said no to Telegram.
    #[serde(default)]
    declined: bool,
}

fn with<T>(dir: &Path, f: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
    let _held = locked(dir, LOCK)?;
    let mut s = read(dir)?;
    let before = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    let out = f(&mut s);
    let after = serde_json::to_vec(&s).map_err(std::io::Error::other)?;
    if after != before {
        write_private_synced(dir, FILE, &after)?;
    }
    Ok(out)
}

fn read(dir: &Path) -> std::io::Result<State> {
    match std::fs::read(dir.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{FILE} does not read: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e),
    }
}

/// How an answer reaches the session: the daemon's `approve` for
/// `request`, `allow` with `answers`. Whether it was taken; false leaves
/// the question held, to try again on the next look.
pub trait Answerer {
    fn answer(&self, session: &str, request: &str, answers: Vec<QuestionAnswer>) -> bool;
}

/// The daemon's question hold, over the state in `dir` (the daemon's).
pub struct Hold {
    dir: PathBuf,
    sessions: Arc<dyn HeldSessions>,
    clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Hold {
    /// The hold in `dir`, naming each question's project from `sessions`.
    pub fn new(dir: PathBuf, sessions: Arc<dyn HeldSessions>) -> Hold {
        Hold::with_clock(dir, sessions, Box::new(Timestamp::now))
    }

    /// `new`, on `clock`: a test's.
    pub fn with_clock(dir: PathBuf, sessions: Arc<dyn HeldSessions>, clock: Box<dyn Fn() -> Timestamp + Send + Sync>) -> Hold {
        Hold { dir, sessions, clock }
    }

    /// `q` held at `now`: its decision opened and rung, or for a secret,
    /// a content-free ring for its session.
    pub fn hold_at(&self, q: HeldQuestion, now: Timestamp) -> std::io::Result<()> {
        let session = self.sessions.get(&q.session);
        if let Some(h) = &session
            && let Err(e) = super::outcomes::needs_you(&self.dir, h, &q.question.question)
        {
            eprintln!("gruntas: session {}'s question was not said to its caller: {e}", q.session);
        }
        let project = session.map(|h| h.project).unwrap_or_default();
        let decision = if q.question.secret {
            rings::ring(&self.dir, Class::Stalled, 1, Item::Session { session: q.session.clone() }, &format!("question:{}:{}", q.session, q.request), now)?;
            None
        } else {
            let id = open(&self.dir, &q, &project, now)?;
            ring(&self.dir, &id, "decision", now)?;
            Some(id)
        };
        let held = Held { session: q.session, title: q.title, project, request: q.request, question: q.question, decision, at: now.to_string(), rings: 1 };
        with(&self.dir, |s| {
            s.held.retain(|h| !(h.session == held.session && h.request == held.request && h.question.id == held.question.id));
            s.held.push(held);
        })
    }

    /// One look at `now`: each answered question handed to its session
    /// and closed; each withdrawn one dropped; each open one `REMIND_AFTER`
    /// old rung once more. The daemon calls it every few seconds.
    pub fn tick(&self, answerer: &dyn Answerer, now: Timestamp) -> std::io::Result<()> {
        let store = Store::read(&self.dir, now)?;
        let held = read(&self.dir)?.held;
        let (mut done, mut reminded) = (Vec::new(), Vec::new());
        for h in &held {
            let Some(id) = &h.decision else {
                if h.rings < 2 && h.since(now) >= REMIND_AFTER {
                    rings::ring(&self.dir, Class::Stalled, 1, Item::Session { session: h.session.clone() }, &format!("question:{}:{}:reminder", h.session, h.request), now)?;
                    reminded.push(key(h));
                }
                continue;
            };
            match store.decision(id) {
                Some(d) if d.state == DecisionState::Open => {
                    if h.rings < 2 && h.since(now) >= REMIND_AFTER {
                        ring(&self.dir, id, "reminder", now)?;
                        reminded.push(key(h));
                    }
                }
                Some(d) if d.state == DecisionState::Answered => {
                    let Some(a) = &d.answer else { continue };
                    if answerer.answer(&h.session, &h.request, vec![answer_of(&h.question, &a.choice)]) {
                        let _ = Store::update(&self.dir, now, |s| close(s, id, Resolution::Applied, now));
                        done.push(key(h));
                    }
                }
                _ => done.push(key(h)),
            }
        }
        with(&self.dir, |s| {
            s.held.retain(|h| !done.contains(&key(h)));
            for h in s.held.iter_mut().filter(|h| reminded.contains(&key(h))) {
                h.rings = 2;
            }
        })
    }

    /// `session`'s question for `request` answered where it was asked (an
    /// attached client answered the approval): its decision withdrawn.
    pub fn answered_elsewhere(&self, session: &str, request: &str, now: Timestamp) -> std::io::Result<()> {
        let gone = with(&self.dir, |s| {
            let gone: Vec<Held> = s.held.iter().filter(|h| h.session == session && h.request == request).cloned().collect();
            s.held.retain(|h| !(h.session == session && h.request == request));
            gone
        })?;
        for id in gone.iter().filter_map(|h| h.decision.as_deref()) {
            let _ = Store::update(&self.dir, now, |s| close(s, id, Resolution::Withdrawn, now));
        }
        Ok(())
    }
}

impl QuestionHold for Hold {
    fn hold(&self, question: HeldQuestion) {
        let session = question.session.clone();
        if let Err(e) = self.hold_at(question, (self.clock)()) {
            eprintln!("gruntas: session {session}'s question could not be held: {e}");
        }
    }
}

fn key(h: &Held) -> (String, String, String) {
    (h.session.clone(), h.request.clone(), h.question.id.clone())
}

/// `q`'s decision opened on its session's own list, outside any project:
/// its id.
fn open(dir: &Path, q: &HeldQuestion, project: &str, now: Timestamp) -> std::io::Result<String> {
    let cut = |s: &str, most: usize| -> String {
        let s = lists::clean(s);
        if s.chars().count() > most { format!("{}…", s.chars().take(most - 1).collect::<String>()) } else { s }
    };
    let mut options: Vec<String> = q.question.options.iter().take(lists::MAX_OPTIONS).map(|o| cut(&o.label, lists::MAX_OPTION)).filter(|o| !o.is_empty()).collect();
    if options.len() < lists::MIN_OPTIONS {
        options = YES_NO.map(String::from).to_vec();
    }
    let question = cut(if q.question.question.trim().is_empty() { &q.question.header } else { &q.question.question }, lists::MAX_QUESTION);
    let context = [cut(&q.title, 40), project.rsplit('/').next().unwrap_or_default().to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let home = gruntas_client::project::NOT_A_REPO;
    let list = format!("{LIST_PREFIX}{}", q.session);
    let new = NewDecision { key: format!("{KIND}:{}:{}", q.request, q.question.id), kind: Some(KIND.into()), question, context: Some(context).filter(|c| !c.is_empty()), options, reversible: true, ..NewDecision::default() };
    let opened = Store::update(dir, now, |s| {
        if s.list(home, &list).is_none_or(|l| l.state.is_finished()) {
            s.put(home, &list, Claim { title: "Questions".into(), reference: None, tasks: Vec::new(), holder: q.session.clone(), started_by: None }, now)?;
        }
        s.ask(home, &list, new, &q.session, now, gruntas_store::new_id).map(|d| d.id.clone())
    })?;
    opened.map_err(|r| std::io::Error::other(r.to_string()))
}

/// The decision `id` rung, with its buttons, as `<what>:<id>`.
fn ring(dir: &Path, id: &str, what: &str, now: Timestamp) -> std::io::Result<bool> {
    let store = Store::read(dir, now)?;
    let Some(d) = store.decision(id) else { return Ok(false) };
    let item = Item::Decision { decision: d.id.clone(), project: d.project.clone(), list: d.list.clone() };
    rings::ring_saying(dir, Class::Decision, 1, item, &format!("{what}:{id}"), now, Some(chat::decision(d)))
}

/// `id` closed, and its list finished once nothing on it is open.
fn close(s: &mut Store, id: &str, outcome: Resolution, now: Timestamp) -> Result<(), lists::Refusal> {
    let d = s.resolve(id, outcome, None, now)?.clone();
    let rest = s.decisions().iter().any(|o| o.project == d.project && o.list == d.list && matches!(o.state, DecisionState::Open | DecisionState::Answered));
    if !rest && d.list.starts_with(LIST_PREFIX) && s.list(&d.project, &d.list).is_some_and(|l| !l.state.is_finished()) {
        s.set_state(&d.project, &d.list, lists::ListState::Completed, now)?;
    }
    Ok(())
}

/// The answer to `q` that `choice` gives: the option picked, by its label
/// as the harness offered it, or the words written.
fn answer_of(q: &Question, choice: &Choice) -> QuestionAnswer {
    let text = |t: &str| QuestionAnswer { id: q.id.clone(), picked: Vec::new(), text: Some(t.to_string()) };
    match choice {
        Choice::Text(t) => text(t),
        Choice::Option(o) => {
            let i = lists::OPTION_IDS.iter().position(|id| id == o).unwrap_or(usize::MAX);
            match q.options.get(i).filter(|_| q.options.len() >= lists::MIN_OPTIONS) {
                Some(picked) => QuestionAnswer { id: q.id.clone(), picked: vec![picked.label.clone()], text: None },
                None => text(YES_NO.get(i).copied().unwrap_or_default()),
            }
        }
    }
}

/// A question waiting on the person, as `gruntas status` shows it at its
/// top (D14).
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub session: String,
    pub title: String,
    pub project: String,
    pub question: String,
    pub age: SignedDuration,
}

/// The questions held in `dir`, oldest first.
pub fn waiting(dir: &Path, now: Timestamp) -> Vec<Waiting> {
    let mut v: Vec<Waiting> = read(dir)
        .map(|s| s.held)
        .unwrap_or_default()
        .into_iter()
        .map(|h| Waiting { age: h.since(now), session: h.session, title: h.title, project: h.project, question: if h.question.question.trim().is_empty() { h.question.header } else { h.question.question } })
        .collect();
    v.sort_by_key(|w| std::cmp::Reverse(w.age));
    v
}

/// Whether `gruntas status` offers Telegram now (D17): `machines` of the
/// person's, two or more, no phone paired (`phone`), the offer neither
/// shown nor declined, and a question that has waited `OFFER_AFTER`.
/// Marked shown as it says yes, so it is shown once.
pub fn offer(dir: &Path, machines: usize, phone: bool, now: Timestamp) -> bool {
    if machines < 2 || phone {
        return false;
    }
    with(dir, |s| {
        let due = !s.offered && !s.declined && s.held.iter().any(|h| h.since(now) >= OFFER_AFTER);
        s.offered |= due;
        due
    })
    .unwrap_or(false)
}

/// The person said no to Telegram: the offer is never shown.
pub fn decline_offer(dir: &Path) -> std::io::Result<()> {
    with(dir, |s| s.declined = true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use gruntas_client::chat::{ChatInput, ChatItem, ChatUpdate, Press};
    use gruntas_client::direction::fake::{self, FakeHeld, SESSION};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::protocol::{Origin, OriginKind, QuestionOption};

    /// A daemon directory and the session logs beside a home, for one test.
    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("gruntas-u09-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (dir, sessions) = (home.join("daemon"), home.join("sessions"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        // A phone may answer here (the chat's acts need `remote` on).
        std::fs::write(home.join(gruntas_api::home::CONFIG), r#"{"remote":"full"}"#).unwrap();
        (dir, sessions)
    }

    fn t0() -> Timestamp {
        "2026-12-19T09:00:00Z".parse().unwrap()
    }

    fn question(options: &[&str]) -> HeldQuestion {
        let options = options.iter().map(|o| QuestionOption { label: (*o).into(), description: String::new() }).collect();
        HeldQuestion { session: SESSION.into(), title: "Fix the login test".into(), request: "req-1".into(), question: Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options, multi_select: false, secret: false } }
    }

    /// The hold on a clock the test moves, over the fake's held session.
    fn hold(dir: &Path, clock: Arc<Mutex<Timestamp>>) -> Hold {
        let sessions: Arc<dyn HeldSessions> = Arc::new(FakeHeld::with(vec![fake::held_session()]));
        Hold::with_clock(dir.to_path_buf(), sessions, Box::new(move || *clock.lock().unwrap()))
    }

    /// The answers the daemon would `approve` with.
    #[derive(Default)]
    struct Approve(Mutex<Vec<(String, String, Vec<QuestionAnswer>)>>);

    impl Answerer for Approve {
        fn answer(&self, session: &str, request: &str, answers: Vec<QuestionAnswer>) -> bool {
            self.0.lock().unwrap().push((session.into(), request.into(), answers));
            true
        }
    }

    fn decision_of(dir: &Path) -> String {
        read(dir).unwrap().held[0].decision.clone().unwrap()
    }

    /// D14: held with no time limit; rung as it is held, once more at 30
    /// minutes, and then it waits quietly (U01's pending test, un-pended).
    #[test]
    fn u09_a_held_question_outlives_the_client_and_rings_twice() {
        let (dir, _) = dirs("rings");
        let clock = Arc::new(Mutex::new(t0()));
        let hold = hold(&dir, clock.clone());
        hold.hold(question(&[]));
        let none = Approve::default();
        let at = |secs: i64| {
            *clock.lock().unwrap() = t0() + SignedDuration::from_secs(secs);
            hold.tick(&none, t0() + SignedDuration::from_secs(secs)).unwrap();
            let held: Vec<String> = waiting(&dir, t0() + SignedDuration::from_secs(secs)).into_iter().map(|w| w.session).collect();
            (held, rings::rung_for(&dir, &decision_of(&dir)).len())
        };
        assert_eq!(at(0).1, 1, "rung as it is held");
        assert_eq!(at(61).0, [SESSION], "still held past the 60 seconds an attached client held it");
        assert_eq!(at(29 * 60).1, 1);
        assert_eq!(at(30 * 60).1, 2, "one reminder at 30 minutes");
        assert_eq!(at(4 * 3600), (vec![SESSION.to_string()], 2), "then it waits quietly");
        assert!(none.0.lock().unwrap().is_empty(), "nothing answered it");
        // The change log's watch rings the same decision under the same
        // event, so it is not rung a third time.
        let store = Store::read(&dir, t0()).unwrap();
        let d = store.decision(&decision_of(&dir)).unwrap();
        assert_eq!((d.options.len(), d.reversible), (2, true), "a question with no options takes yes or no, in one tap");
    }

    /// D14: answered by `gruntas decide` (the daemon's `decide`, as the CLI
    /// sends it): the session gets the option it offered, by its label.
    #[test]
    fn u09_gruntas_decide_answers_the_held_question() {
        let (dir, sessions) = dirs("decide");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait for review"]));
        let id = decision_of(&dir);
        let person = Origin { role: None, kind: OriginKind::Person, session_id: None, device: None, attendance: None, via: None };
        let request = DecideRequest { decision: id.clone(), choice: Choice::Option("b".into()), origin: person, approval: None };
        super::super::lists::answer(&dir, &sessions, "user", "desk", &request, t0()).unwrap().unwrap();
        let approve = Approve::default();
        hold.tick(&approve, t0() + SignedDuration::from_secs(90)).unwrap();
        let answered = approve.0.lock().unwrap().clone();
        assert_eq!(answered, [(SESSION.to_string(), "req-1".to_string(), vec![QuestionAnswer { id: "q".into(), picked: vec!["Wait for review".into()], text: None }])]);
        assert!(waiting(&dir, t0()).is_empty(), "answered, it is no longer held");
        assert_eq!(Store::read(&dir, t0()).unwrap().decision(&id).unwrap().state, DecisionState::Applied);
        // Applied once: a later look answers nothing again.
        hold.tick(&approve, t0() + SignedDuration::from_secs(120)).unwrap();
        assert_eq!(approve.0.lock().unwrap().len(), 1);
    }

    /// D14: answered by a ring's button in the chat: the card the ring
    /// carries has the options as buttons, and a press answers it.
    #[test]
    fn u09_a_ring_button_answers_the_held_question() {
        let (dir, sessions) = dirs("button");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait for review"]));
        let id = decision_of(&dir);
        let card = chat::decision(Store::read(&dir, t0()).unwrap().decision(&id).unwrap());
        assert_eq!(card.buttons.len(), 2, "the options, as buttons: {card:?}");
        let device = gruntas_client::e2e::DeviceId([7; 16]);
        let m = chat::Machine { dir: &dir, sessions: &sessions, name: "studio", user: "user", device: &device };
        let press = ChatUpdate { id: "0190f3c2-0000-7000-8000-0000000000aa".into(), at: t0().to_string(), input: ChatInput::Button { to: 7, reference: Press::Option("a".into()).reference(), item: ChatItem::Decision { decision: id.clone() } } };
        struct Nowhere;
        impl rings::Ringer for Nowhere {
            fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), rings::Unsent> {
                Ok(())
            }
            fn chat(&self, _: &gruntas_client::chat::ChatSend) -> Result<(), rings::Unsent> {
                Ok(())
            }
        }
        assert_eq!(chat::handle(&m, &press, &Nowhere, t0()), chat::Handled::Done);
        let approve = Approve::default();
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(approve.0.lock().unwrap()[0].2, vec![QuestionAnswer { id: "q".into(), picked: vec!["Merge".into()], text: None }]);
    }

    /// D14: answered at the terminal (an attached client took the
    /// approval): its decision is withdrawn, and it rings no more.
    #[test]
    fn u09_answered_at_the_terminal_withdraws_it() {
        let (dir, _) = dirs("terminal");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait"]));
        let id = decision_of(&dir);
        hold.answered_elsewhere(SESSION, "req-1", t0()).unwrap();
        assert!(waiting(&dir, t0()).is_empty());
        assert_eq!(Store::read(&dir, t0()).unwrap().decision(&id).unwrap().state, DecisionState::Withdrawn);
    }

    /// A secret's answer is never kept in the lists: it is held and rung
    /// content-free, answered at the terminal.
    #[test]
    fn u09_a_secret_is_held_without_a_decision() {
        let (dir, _) = dirs("secret");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        let mut q = question(&[]);
        q.question.secret = true;
        hold.hold(q);
        assert!(Store::read(&dir, t0()).unwrap().decisions().is_empty());
        assert_eq!(waiting(&dir, t0()).len(), 1);
    }

    /// D17: after machine 2, the first question that waits 2 minutes offers
    /// Telegram, once; never with a phone paired, nor once declined.
    #[test]
    fn u09_the_phone_offer_shows_once_after_machine_two() {
        let (dir, _) = dirs("offer");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&[]));
        let later = t0() + OFFER_AFTER;
        assert!(!offer(&dir, 2, false, t0() + SignedDuration::from_secs(119)), "not before it waited 2 minutes");
        assert!(!offer(&dir, 1, false, later), "not with one machine");
        assert!(!offer(&dir, 2, true, later), "not with a phone paired");
        assert!(offer(&dir, 2, false, later), "offered");
        assert!(!offer(&dir, 2, false, later + SignedDuration::from_mins(10)), "once");

        let (dir, _) = dirs("declined");
        let hold = super::tests::hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&[]));
        decline_offer(&dir).unwrap();
        assert!(!offer(&dir, 3, false, later), "never once declined");
    }
}
