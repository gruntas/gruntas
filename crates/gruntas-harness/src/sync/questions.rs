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
//! approval), the start path sees the approval resolved on the turn's
//! stream and says so (`QuestionHold::answered`, `answered_elsewhere`):
//! the question is dropped and its decision withdrawn, or marked applied
//! only if this hold gave the session its answer (`Held::given`: the hold's
//! own answer coming back). Answered on the lists but not yet given, it is
//! withdrawn: the session took another answer, or none. A question whose
//! decision was withdrawn or is gone is dropped.
//!
//! **Its session's end** withdraws its questions through one route: outcomes
//! (`outcomes::Reporter::withdrawing`), which every end is reported to; the
//! daemon (U11) wires that, and the hold has no call of its own for it.
//! `tick` drops any a missed end leaves, its session found idle, failed,
//! ended or gone.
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
use gruntas_client::direction::{HeldQuestion, HeldSessions, QuestionHold, SessionState};
use gruntas_client::lists::{self, Choice, DecisionState, NewDecision, Resolution};
use gruntas_client::protocol::{ApprovalDecision, Question, QuestionAnswer};
use gruntas_client::ring::{Class, Item};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The questions held and the offer's state, beside the daemon's other state.
pub const FILE: &str = "held-questions.json";
/// The list a session's questions go on: `session-questions/<session>`.
pub const LIST_PREFIX: &str = "session-questions/";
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
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join(name))?;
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
    /// For each option its decision offers, a to f, the question's own
    /// option it is (empty labels are not offered); empty when it offers
    /// yes or no.
    #[serde(default)]
    picks: Vec<usize>,
    /// Its answer was given to the session (`tick`, just before
    /// `Answerer::answer`): the approval resolving now is that answer, and
    /// its decision is applied, not withdrawn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    given: bool,
}

impl Held {
    fn since(&self, now: Timestamp) -> SignedDuration {
        self.at
            .parse::<Timestamp>()
            .map_or(SignedDuration::ZERO, |t| {
                now.duration_since(t).max(SignedDuration::ZERO)
            })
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

/// `name` in `dir`, locked if it frees within `BRIEFLY`: for the CLI
/// (`gruntas status`, `gruntas telegram`), which never waits on the daemon.
pub(super) fn locked_briefly(dir: &Path, name: &str) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(dir.join(name))?;
    let until = std::time::Instant::now() + BRIEFLY;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    format!("{name} is busy"),
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// How long the CLI waits for the daemon's lock before it lets it be.
const BRIEFLY: std::time::Duration = std::time::Duration::from_millis(500);

fn with<T>(dir: &Path, f: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
    with_lock(dir, locked(dir, LOCK)?, f)
}

/// `with`, for the CLI: never blocked on the daemon (`locked_briefly`).
fn with_briefly<T>(dir: &Path, f: impl FnOnce(&mut State) -> T) -> std::io::Result<T> {
    with_lock(dir, locked_briefly(dir, LOCK)?, f)
}

fn with_lock<T>(
    dir: &Path,
    _held: std::fs::File,
    f: impl FnOnce(&mut State) -> T,
) -> std::io::Result<T> {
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

/// How an answer reaches the session: the daemon's `approve` for
/// `request`, with `decision` (`decision_for`) and `answers`. Whether it
/// was taken; false leaves the question held, to try again on the next
/// look.
pub trait Answerer {
    fn answer(
        &self,
        session: &str,
        request: &str,
        decision: ApprovalDecision,
        answers: Vec<QuestionAnswer>,
    ) -> bool;
}

/// Whether `q`, held for `request`, is the tool call itself (a call that
/// asks no questions of its own, `start_engine::questions_of`): its id is
/// the request's, with no question's id after a `/`.
pub fn is_call(request: &str, q: &Question) -> bool {
    q.id == request
}

/// A held tool call's decision (`is_call`, opened not reversible): its No,
/// the option that refuses the call. A No is answered by a tap, as a
/// permission prompt's Deny is; only its Yes takes Face ID (R-DIR-14).
/// None for any other decision, an agent's own of the same shape among
/// them: only the daemon's own lists (`LIST_PREFIX`, outside any project)
/// hold calls, and nothing unsigned widens past them (D13).
pub fn call_no(d: &lists::Decision) -> Option<Choice> {
    let held = d.project == gruntas_client::project::NOT_A_REPO && d.list.starts_with(LIST_PREFIX);
    if !held || d.kind.as_deref() != Some(KIND) || d.reversible || d.options.len() != YES_NO.len() {
        return None;
    }
    d.options
        .iter()
        .find(|o| o.label == YES_NO[1])
        .map(|o| Choice::Option(o.id.clone()))
}

/// What `answers` to `request`'s questions tell its approval (D10, D13,
/// D14), failing closed: a held tool call runs only on its Yes; its No, or
/// any words typed instead, refuse it. An agent's own questions are
/// answered, so their approval allows, carrying the answers.
pub fn decision_for(request: &str, answers: &[QuestionAnswer]) -> ApprovalDecision {
    let yes = |a: &QuestionAnswer| {
        a.picked.is_empty()
            && a.text
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(YES_NO[0]))
    };
    match answers.iter().find(|a| a.id == request) {
        Some(call) if yes(call) => ApprovalDecision::Allow,
        Some(_) => ApprovalDecision::Deny,
        None if answers.is_empty() => ApprovalDecision::Deny,
        None => ApprovalDecision::Allow,
    }
}

/// The daemon's question hold, over the state in `dir` (the daemon's).
pub struct Hold {
    dir: PathBuf,
    sessions: Arc<dyn HeldSessions>,
    clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    forward: Option<Arc<dyn super::outcomes::Forward>>,
}

impl Hold {
    /// The hold in `dir`, naming each question's project from `sessions`.
    pub fn new(dir: PathBuf, sessions: Arc<dyn HeldSessions>) -> Hold {
        Hold::with_clock(dir, sessions, Box::new(Timestamp::now))
    }

    /// `new`, on `clock`: a test's.
    pub fn with_clock(
        dir: PathBuf,
        sessions: Arc<dyn HeldSessions>,
        clock: Box<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Hold {
        Hold {
            dir,
            sessions,
            clock,
            forward: None,
        }
    }

    /// This hold, saying its questions to a caller on another machine
    /// through `forward` (`outcomes::Ask`).
    pub fn forwarding(mut self, forward: Arc<dyn super::outcomes::Forward>) -> Hold {
        self.forward = Some(forward);
        self
    }

    /// `q` held at `now`: its decision opened and rung, or for a secret,
    /// a content-free ring for its session.
    pub fn hold_at(&self, q: HeldQuestion, now: Timestamp) -> std::io::Result<()> {
        let session = self.sessions.get(&q.session);
        if let Some(h) = &session
            && let Err(e) = super::outcomes::needs_you(
                &self.dir,
                self.forward.as_deref(),
                h,
                &q.question.question,
            )
        {
            eprintln!(
                "gruntas: session {}'s question was not said to its caller: {e}",
                q.session
            );
        }
        let project = session.map(|h| h.project).unwrap_or_default();
        let (decision, picks) = if q.question.secret {
            rings::ring(
                &self.dir,
                Class::Stalled,
                1,
                Item::Session {
                    session: q.session.clone(),
                },
                &format!("question:{}:{}", q.session, q.request),
                now,
            )?;
            (None, Vec::new())
        } else {
            let (id, picks) = open(&self.dir, &q, &project, now)?;
            ring(&self.dir, &id, "decision", now)?;
            (Some(id), picks)
        };
        let held = Held {
            session: q.session,
            title: q.title,
            project,
            request: q.request,
            question: q.question,
            decision,
            at: now.to_string(),
            rings: 1,
            picks,
            given: false,
        };
        with(&self.dir, |s| {
            s.held.retain(|h| {
                !(h.session == held.session
                    && h.request == held.request
                    && h.question.id == held.question.id)
            });
            s.held.push(held);
        })
    }

    /// One look at `now`: each answered question handed to its session
    /// and closed; each withdrawn one dropped; each open one `REMIND_AFTER`
    /// old rung once more. The daemon calls it every few seconds.
    pub fn tick(&self, answerer: &dyn Answerer, now: Timestamp) -> std::io::Result<()> {
        // A question whose session is gone, or whose turn ended (done,
        // failed, crashed or stopped), waits on nothing: withdrawn.
        let held = read(&self.dir)?.held;
        let mut over: Vec<&str> = held
            .iter()
            .map(|h| h.session.as_str())
            .filter(|s| {
                self.sessions.get(s).is_none_or(|h| {
                    matches!(
                        h.state,
                        SessionState::Idle | SessionState::Failed | SessionState::Ended
                    )
                })
            })
            .collect();
        over.dedup();
        for session in over {
            withdraw(&self.dir, session, now)?;
        }
        let store = Store::read(&self.dir, now)?;
        let held = read(&self.dir)?.held;
        let (mut done, mut reminded) = (Vec::new(), Vec::new());
        for h in &held {
            let Some(id) = &h.decision else {
                if h.rings < 2 && h.since(now) >= REMIND_AFTER {
                    rings::ring(
                        &self.dir,
                        Class::Stalled,
                        1,
                        Item::Session {
                            session: h.session.clone(),
                        },
                        &format!("question:{}:{}:reminder", h.session, h.request),
                        now,
                    )?;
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
                    // Marked given before it is given: the approval may
                    // resolve, and `answered_elsewhere` run, before `answer`
                    // returns. No longer held (resolved meanwhile), it is
                    // not given at all.
                    if !given(&self.dir, h, true)? {
                        continue;
                    }
                    let answers = vec![answer_of(&h.question, &h.picks, &a.choice)];
                    if answerer.answer(
                        &h.session,
                        &h.request,
                        decision_for(&h.request, &answers),
                        answers,
                    ) {
                        // Held on when it would not close, to close on the
                        // next look; the answer given again is the same one.
                        match Store::update(&self.dir, now, |s| applied(s, id, now)) {
                            Ok(Ok(())) => done.push(key(h)),
                            Ok(Err(r)) => eprintln!(
                                "gruntas: question {id} was answered but did not close: {r}"
                            ),
                            Err(e) => eprintln!(
                                "gruntas: question {id} was answered but did not close: {e}"
                            ),
                        }
                    } else {
                        // Not taken: not given, to try again on the next look.
                        given(&self.dir, h, false)?;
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
    /// attached client answered the approval, the turn was stopped, or this
    /// hold's own answer came back): no longer held, its decision applied
    /// only if this hold gave the session its answer (`Held::given`);
    /// otherwise withdrawn, answered on the lists or not.
    pub fn answered_elsewhere(
        &self,
        session: &str,
        request: &str,
        now: Timestamp,
    ) -> std::io::Result<()> {
        drop_where(&self.dir, now, true, |h| {
            h.session == session && h.request == request
        })
    }
}

/// Every question `session` holds in `dir` withdrawn: what a session's end
/// does, as `outcomes::Reporter` reports it.
pub fn withdraw(dir: &Path, session: &str, now: Timestamp) -> std::io::Result<()> {
    drop_where(dir, now, false, |h| h.session == session)
}

/// `h`, still held, marked `given` (or not); whether it was still held.
fn given(dir: &Path, h: &Held, given: bool) -> std::io::Result<bool> {
    with(dir, |s| {
        let found = s.held.iter_mut().find(|o| key(o) == key(h));
        found.map(|o| o.given = given).is_some()
    })
}

/// The questions `which` picks no longer held, their decisions withdrawn;
/// when the session `took` an answer, one whose answer this hold gave it
/// (`Held::given`) applied.
fn drop_where(
    dir: &Path,
    now: Timestamp,
    took: bool,
    which: impl Fn(&Held) -> bool,
) -> std::io::Result<()> {
    let gone = with(dir, |s| {
        let gone: Vec<Held> = s.held.iter().filter(|h| which(h)).cloned().collect();
        s.held.retain(|h| !which(h));
        gone
    })?;
    for (id, given) in gone
        .iter()
        .filter_map(|h| Some((h.decision.as_deref()?, h.given)))
    {
        let settle = |s: &mut Store| match s.decision(id).map(|d| d.state) {
            Some(DecisionState::Answered) if took && given => applied(s, id, now),
            Some(DecisionState::Open | DecisionState::Answered) => {
                close(s, id, Resolution::Withdrawn, now)
            }
            _ => Ok(()),
        };
        match Store::update(dir, now, settle) {
            Ok(Ok(())) => {}
            Ok(Err(r)) => eprintln!("gruntas: question {id} was not withdrawn: {r}"),
            Err(e) => eprintln!("gruntas: question {id} was not withdrawn: {e}"),
        }
    }
    Ok(())
}

impl QuestionHold for Hold {
    fn hold(&self, question: HeldQuestion) {
        let session = question.session.clone();
        if let Err(e) = self.hold_at(question, (self.clock)()) {
            eprintln!("gruntas: session {session}'s question could not be held: {e}");
        }
    }

    fn answered(&self, session: &str, request: &str) {
        if let Err(e) = self.answered_elsewhere(session, request, (self.clock)()) {
            eprintln!("gruntas: session {session}'s answered question was not put away: {e}");
        }
    }
}

fn key(h: &Held) -> (String, String, String) {
    (h.session.clone(), h.request.clone(), h.question.id.clone())
}

/// `q`'s decision opened on its session's own list, outside any project:
/// its id, and the question's option each of its options is (`Held::picks`).
fn open(
    dir: &Path,
    q: &HeldQuestion,
    project: &str,
    now: Timestamp,
) -> std::io::Result<(String, Vec<usize>)> {
    let cut = |s: &str, most: usize| -> String {
        let s = lists::clean(s);
        if s.chars().count() > most {
            format!("{}…", s.chars().take(most - 1).collect::<String>())
        } else {
            s
        }
    };
    let (mut picks, mut options): (Vec<usize>, Vec<String>) = q
        .question
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| (i, cut(&o.label, lists::MAX_OPTION)))
        .filter(|(_, o)| !o.is_empty())
        .take(lists::MAX_OPTIONS)
        .unzip();
    if options.len() < lists::MIN_OPTIONS {
        (picks, options) = (Vec::new(), YES_NO.map(String::from).to_vec());
    }
    let question = cut(
        if q.question.question.trim().is_empty() {
            &q.question.header
        } else {
            &q.question.question
        },
        lists::MAX_QUESTION,
    );
    let context = [
        cut(&q.title, 40),
        project.rsplit('/').next().unwrap_or_default().to_string(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let home = gruntas_client::project::NOT_A_REPO;
    let list = format!("{LIST_PREFIX}{}", q.session);
    let new = NewDecision {
        key: format!("{KIND}:{}:{}", q.request, q.question.id),
        kind: Some(KIND.into()),
        question,
        context: Some(context).filter(|c| !c.is_empty()),
        options,
        reversible: !is_call(&q.request, &q.question),
        ..NewDecision::default()
    };
    let opened = Store::update(dir, now, |s| {
        if s.list(home, &list).is_none_or(|l| l.state.is_finished()) {
            s.put(
                home,
                &list,
                Claim {
                    title: "Questions".into(),
                    reference: None,
                    tasks: Vec::new(),
                    holder: q.session.clone(),
                    started_by: None,
                },
                now,
            )?;
        }
        s.ask(home, &list, new, &q.session, now, gruntas_store::new_id)
            .map(|d| d.id.clone())
    })?;
    opened
        .map_err(|r| std::io::Error::other(r.to_string()))
        .map(|id| (id, picks))
}

/// The decision `id` rung, with its buttons, as `<what>:<id>`.
fn ring(dir: &Path, id: &str, what: &str, now: Timestamp) -> std::io::Result<bool> {
    let store = Store::read(dir, now)?;
    let Some(d) = store.decision(id) else {
        return Ok(false);
    };
    let item = Item::Decision {
        decision: d.id.clone(),
        project: d.project.clone(),
        list: d.list.clone(),
    };
    rings::ring_saying(
        dir,
        Class::Decision,
        1,
        item,
        &format!("{what}:{id}"),
        now,
        Some(chat::decision(d)),
    )
}

/// `id` closed, and its list finished once nothing on it is open.
fn close(
    s: &mut Store,
    id: &str,
    outcome: Resolution,
    now: Timestamp,
) -> Result<(), lists::Refusal> {
    let d = s.resolve(id, outcome, None, now)?.clone();
    let rest = s.decisions().iter().any(|o| {
        o.project == d.project
            && o.list == d.list
            && matches!(o.state, DecisionState::Open | DecisionState::Answered)
    });
    if !rest
        && d.list.starts_with(LIST_PREFIX)
        && s.list(&d.project, &d.list)
            .is_some_and(|l| !l.state.is_finished())
    {
        s.set_state(&d.project, &d.list, lists::ListState::Completed, now)?;
    }
    Ok(())
}

/// `id`, answered, closed as applied; one already closed (the approval
/// resolved, `answered_elsewhere`, got there first) is left as it is.
fn applied(s: &mut Store, id: &str, now: Timestamp) -> Result<(), lists::Refusal> {
    match s.decision(id).map(|d| d.state) {
        Some(DecisionState::Answered) => close(s, id, Resolution::Applied, now),
        _ => Ok(()),
    }
}

/// The answer to `q` that `choice` gives: the option picked, by its label
/// as the harness offered it (through `picks`, the question's option each
/// decision option is), or the words written.
fn answer_of(q: &Question, picks: &[usize], choice: &Choice) -> QuestionAnswer {
    let text = |t: &str| QuestionAnswer {
        id: q.id.clone(),
        picked: Vec::new(),
        text: Some(t.to_string()),
    };
    match choice {
        Choice::Text(t) => text(t),
        Choice::Option(o) => {
            let i = lists::OPTION_IDS
                .iter()
                .position(|id| id == o)
                .unwrap_or(usize::MAX);
            match picks.get(i).and_then(|&p| q.options.get(p)) {
                Some(picked) => QuestionAnswer {
                    id: q.id.clone(),
                    picked: vec![picked.label.clone()],
                    text: None,
                },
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
        .map(|h| Waiting {
            age: h.since(now),
            session: h.session,
            title: h.title,
            project: h.project,
            question: if h.question.question.trim().is_empty() {
                h.question.header
            } else {
                h.question.question
            },
        })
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
    with_briefly(dir, |s| {
        let due = !s.offered && !s.declined && s.held.iter().any(|h| h.since(now) >= OFFER_AFTER);
        s.offered |= due;
        due
    })
    .unwrap_or(false)
}

/// The person said no to Telegram: the offer is never shown.
pub fn decline_offer(dir: &Path) -> std::io::Result<()> {
    with_briefly(dir, |s| s.declined = true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::chat::{ChatInput, ChatItem, ChatUpdate, Press};
    use gruntas_client::direction::fake::{self, FakeHeld, SESSION};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::protocol::{Origin, OriginKind, QuestionOption};
    use std::sync::Mutex;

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
        let options = options
            .iter()
            .map(|o| QuestionOption {
                label: (*o).into(),
                description: String::new(),
            })
            .collect();
        HeldQuestion {
            session: SESSION.into(),
            title: "Fix the login test".into(),
            request: "req-1".into(),
            question: Question {
                id: "q".into(),
                header: String::new(),
                question: "Merge it?".into(),
                options,
                multi_select: false,
                secret: false,
            },
        }
    }

    /// The hold on a clock the test moves, over the fake's held session.
    fn hold(dir: &Path, clock: Arc<Mutex<Timestamp>>) -> Hold {
        let sessions: Arc<dyn HeldSessions> = Arc::new(FakeHeld::with(vec![fake::held_session()]));
        Hold::with_clock(
            dir.to_path_buf(),
            sessions,
            Box::new(move || *clock.lock().unwrap()),
        )
    }

    /// The answers the daemon would `approve` with.
    #[derive(Default)]
    struct Approve(
        Mutex<Vec<(String, String, Vec<QuestionAnswer>)>>,
        Mutex<Vec<ApprovalDecision>>,
    );

    impl Answerer for Approve {
        fn answer(
            &self,
            session: &str,
            request: &str,
            decision: ApprovalDecision,
            answers: Vec<QuestionAnswer>,
        ) -> bool {
            self.0
                .lock()
                .unwrap()
                .push((session.into(), request.into(), answers));
            self.1.lock().unwrap().push(decision);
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
            hold.tick(&none, t0() + SignedDuration::from_secs(secs))
                .unwrap();
            let held: Vec<String> = waiting(&dir, t0() + SignedDuration::from_secs(secs))
                .into_iter()
                .map(|w| w.session)
                .collect();
            (held, rings::rung_for(&dir, &decision_of(&dir)).len())
        };
        assert_eq!(at(0).1, 1, "rung as it is held");
        assert_eq!(
            at(61).0,
            [SESSION],
            "still held past the 60 seconds an attached client held it"
        );
        assert_eq!(at(29 * 60).1, 1);
        assert_eq!(at(30 * 60).1, 2, "one reminder at 30 minutes");
        assert_eq!(
            at(4 * 3600),
            (vec![SESSION.to_string()], 2),
            "then it waits quietly"
        );
        assert!(none.0.lock().unwrap().is_empty(), "nothing answered it");
        // The change log's watch rings the same decision under the same
        // event, so it is not rung a third time.
        let store = Store::read(&dir, t0()).unwrap();
        let d = store.decision(&decision_of(&dir)).unwrap();
        assert_eq!(
            (d.options.len(), d.reversible),
            (2, true),
            "a question with no options takes yes or no, in one tap"
        );
    }

    /// A tool call held as itself (no questions of its own: its id the
    /// request's), as `start_engine::questions_of` holds it.
    fn call(request: &str) -> HeldQuestion {
        let q = question(&[]);
        HeldQuestion {
            request: request.into(),
            question: Question {
                id: request.into(),
                header: "Bash".into(),
                question: "Bash rm -rf build".into(),
                ..q.question
            },
            ..q
        }
    }

    /// Review round 1 (security 1, D10, D13, D14): a held tool call runs
    /// only on its Yes. Its No refuses it, and so do words typed instead;
    /// an agent's own question still allows, carrying its answer. A call
    /// is not reversible, so a tap in the chat cannot allow it: it takes
    /// Face ID, and nothing is answered meanwhile.
    #[test]
    fn u11_a_no_to_a_held_call_refuses_it_and_a_chat_tap_cannot_allow_it() {
        let (dir, sessions) = dirs("call-no");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        let approve = Approve::default();
        let person = || Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        };
        let answer = |choice: Choice| {
            let id = read(&dir)
                .unwrap()
                .held
                .last()
                .unwrap()
                .decision
                .clone()
                .unwrap();
            let request = DecideRequest {
                decision: id,
                choice,
                origin: person(),
                approval: None,
            };
            super::super::lists::answer(&dir, &sessions, "user", "desk", &request, t0())
                .unwrap()
                .unwrap();
            hold.tick(&approve, t0()).unwrap();
            approve.1.lock().unwrap().last().copied()
        };
        hold.hold(call("req-no"));
        assert_eq!(
            answer(Choice::Option("b".into())),
            Some(ApprovalDecision::Deny),
            "No refuses the call"
        );
        hold.hold(call("req-text"));
        assert_eq!(
            answer(Choice::Text("go ahead".into())),
            Some(ApprovalDecision::Deny),
            "words typed instead refuse it"
        );
        hold.hold(call("req-yes"));
        assert_eq!(
            answer(Choice::Option("a".into())),
            Some(ApprovalDecision::Allow),
            "Yes runs it"
        );
        hold.hold(question(&["Merge", "Wait"]));
        assert_eq!(
            answer(Choice::Option("b".into())),
            Some(ApprovalDecision::Allow),
            "an agent's question is answered"
        );
        assert_eq!(decision_for("r", &[]), ApprovalDecision::Deny);
        // A tap in the chat on a held call: refused for Face ID.
        hold.hold(call("req-tap"));
        let id = read(&dir)
            .unwrap()
            .held
            .last()
            .unwrap()
            .decision
            .clone()
            .unwrap();
        assert!(
            !Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .reversible
        );
        let device = gruntas_client::e2e::DeviceId([7; 16]);
        let m = chat::Machine {
            dir: &dir,
            sessions: &sessions,
            name: "studio",
            user: "user",
            device: &device,
        };
        let press = ChatUpdate {
            id: "0190f3c2-0000-7000-8000-0000000000ab".into(),
            at: t0().to_string(),
            input: ChatInput::Button {
                to: 7,
                reference: Press::Option("a".into()).reference(),
                item: ChatItem::Decision {
                    decision: id.clone(),
                },
            },
        };
        struct Nowhere;
        impl rings::Ringer for Nowhere {
            fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), rings::Unsent> {
                Ok(())
            }
            fn chat(&self, _: &gruntas_client::chat::ChatSend) -> Result<(), rings::Unsent> {
                Ok(())
            }
        }
        let before = approve.1.lock().unwrap().len();
        chat::handle(&m, &press, &Nowhere, t0());
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Open,
            "a tap does not answer a call"
        );
        assert_eq!(
            approve.1.lock().unwrap().len(),
            before,
            "nothing allowed it"
        );
        // Review round 2 (R-DIR-14): its card is a permission prompt's,
        // Deny by a tap and Allow with Face ID; and the Deny, pressed,
        // refuses the call with no Face ID.
        let card = chat::decision(Store::read(&dir, t0()).unwrap().decision(&id).unwrap());
        assert!(
            matches!(
                card.buttons.as_slice(),
                [chat::Btn::Deny, chat::Btn::FaceId { .. }]
            ),
            "{card:?}"
        );
        let deny = ChatUpdate {
            id: "0190f3c2-0000-7000-8000-0000000000ac".into(),
            at: t0().to_string(),
            input: ChatInput::Button {
                to: 7,
                reference: Press::Deny.reference(),
                item: ChatItem::Decision {
                    decision: id.clone(),
                },
            },
        };
        assert_eq!(chat::handle(&m, &deny, &Nowhere, t0()), chat::Handled::Done);
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(
            approve.1.lock().unwrap().last().copied(),
            Some(ApprovalDecision::Deny),
            "a tap's No refuses it"
        );
        assert_eq!(approve.1.lock().unwrap().len(), before + 1);
        // An agent's own question has no Deny: a Deny pressed there is not taken.
        assert!(
            call_no(
                Store::read(&dir, t0())
                    .unwrap()
                    .decisions()
                    .iter()
                    .find(|d| d.reversible)
                    .unwrap()
            )
            .is_none()
        );
    }

    /// Review round 3 (D13): an agent's own decision shaped as a held call
    /// (`gruntas_ask`, kind `question`, Yes/No, not reversible) is not one.
    /// Its card is the plain Face ID one, and a Deny pressed on it answers
    /// nothing; a held call's Deny still refuses the call.
    #[test]
    fn u11_an_agents_own_yes_no_question_is_not_a_held_call() {
        let (dir, sessions) = dirs("lookalike");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        let approve = Approve::default();
        let ask = NewDecision {
            key: "backups".into(),
            kind: Some(KIND.into()),
            question: "Keep the backups?".into(),
            options: YES_NO.iter().map(|o| (*o).into()).collect(),
            reversible: false,
            ..NewDecision::default()
        };
        let id = Store::update(&dir, t0(), |s| {
            s.put(
                "github.com/acme/app",
                "train",
                Claim {
                    title: "Train".into(),
                    holder: SESSION.into(),
                    ..Claim::default()
                },
                t0(),
            )?;
            s.ask("github.com/acme/app", "train", ask, SESSION, t0(), || {
                "0190f3c2-0000-7000-8000-00000000d001".into()
            })
            .map(|d| d.id.clone())
        })
        .unwrap()
        .unwrap();
        let d = Store::read(&dir, t0())
            .unwrap()
            .decision(&id)
            .unwrap()
            .clone();
        assert_eq!(
            (d.kind.as_deref(), d.reversible, d.options.len()),
            (Some(KIND), false, 2)
        );
        assert!(
            call_no(&d).is_none(),
            "an agent's own decision is no held call"
        );
        let card = chat::decision(&d);
        assert!(
            matches!(card.buttons.as_slice(), [chat::Btn::FaceId { .. }]),
            "{card:?}"
        );
        struct Nowhere;
        impl rings::Ringer for Nowhere {
            fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), rings::Unsent> {
                Ok(())
            }
            fn chat(&self, _: &gruntas_client::chat::ChatSend) -> Result<(), rings::Unsent> {
                Ok(())
            }
        }
        let device = gruntas_client::e2e::DeviceId([7; 16]);
        let m = chat::Machine {
            dir: &dir,
            sessions: &sessions,
            name: "studio",
            user: "user",
            device: &device,
        };
        let deny = |n: u8, decision: &str| ChatUpdate {
            id: format!("0190f3c2-0000-7000-8000-0000000000{n:02x}"),
            at: t0().to_string(),
            input: ChatInput::Button {
                to: 7,
                reference: Press::Deny.reference(),
                item: ChatItem::Decision {
                    decision: decision.into(),
                },
            },
        };
        chat::handle(&m, &deny(0xb1, &id), &Nowhere, t0());
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Open,
            "a Deny does not answer it"
        );
        // A held call's Deny still refuses the call, by a tap.
        hold.hold(call("req-call"));
        let call_id = read(&dir)
            .unwrap()
            .held
            .last()
            .unwrap()
            .decision
            .clone()
            .unwrap();
        assert_eq!(
            chat::handle(&m, &deny(0xb2, &call_id), &Nowhere, t0()),
            chat::Handled::Done
        );
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(
            approve.1.lock().unwrap().as_slice(),
            [ApprovalDecision::Deny]
        );
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Open
        );
    }

    /// D14: answered by `gruntas decide` (the daemon's `decide`, as the CLI
    /// sends it): the session gets the option it offered, by its label.
    #[test]
    fn u09_gruntas_decide_answers_the_held_question() {
        let (dir, sessions) = dirs("decide");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait for review"]));
        let id = decision_of(&dir);
        let person = Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        };
        let request = DecideRequest {
            decision: id.clone(),
            choice: Choice::Option("b".into()),
            origin: person,
            approval: None,
        };
        super::super::lists::answer(&dir, &sessions, "user", "desk", &request, t0())
            .unwrap()
            .unwrap();
        let approve = Approve::default();
        hold.tick(&approve, t0() + SignedDuration::from_secs(90))
            .unwrap();
        let answered = approve.0.lock().unwrap().clone();
        assert_eq!(
            answered,
            [(
                SESSION.to_string(),
                "req-1".to_string(),
                vec![QuestionAnswer {
                    id: "q".into(),
                    picked: vec!["Wait for review".into()],
                    text: None
                }]
            )]
        );
        assert!(
            waiting(&dir, t0()).is_empty(),
            "answered, it is no longer held"
        );
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Applied
        );
        // Applied once: a later look answers nothing again.
        hold.tick(&approve, t0() + SignedDuration::from_secs(120))
            .unwrap();
        assert_eq!(approve.0.lock().unwrap().len(), 1);
    }

    /// The option picked is the one shown: an option with no label is not
    /// offered, and the letters after it still name theirs; with fewer than
    /// two left, yes or no is offered and said in words.
    #[test]
    fn u09_the_option_picked_is_the_one_shown() {
        let q = question(&["", "Merge", "Wait"]).question;
        let (dir, _) = dirs("picks");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["", "Merge", "Wait"]));
        let held = read(&dir).unwrap().held[0].clone();
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(held.decision.as_deref().unwrap())
                .unwrap()
                .options
                .len(),
            2
        );
        assert_eq!(
            answer_of(&q, &held.picks, &Choice::Option("a".into())).picked,
            ["Merge"]
        );
        assert_eq!(
            answer_of(&q, &held.picks, &Choice::Option("b".into())).picked,
            ["Wait"]
        );
        let one = question(&["", "Merge"]).question;
        assert_eq!(
            answer_of(&one, &[], &Choice::Option("a".into())),
            QuestionAnswer {
                id: "q".into(),
                picked: Vec::new(),
                text: Some("Yes".into())
            }
        );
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
        let m = chat::Machine {
            dir: &dir,
            sessions: &sessions,
            name: "studio",
            user: "user",
            device: &device,
        };
        let press = ChatUpdate {
            id: "0190f3c2-0000-7000-8000-0000000000aa".into(),
            at: t0().to_string(),
            input: ChatInput::Button {
                to: 7,
                reference: Press::Option("a".into()).reference(),
                item: ChatItem::Decision {
                    decision: id.clone(),
                },
            },
        };
        struct Nowhere;
        impl rings::Ringer for Nowhere {
            fn ring(&self, _: &gruntas_client::ring::RingRequest) -> Result<(), rings::Unsent> {
                Ok(())
            }
            fn chat(&self, _: &gruntas_client::chat::ChatSend) -> Result<(), rings::Unsent> {
                Ok(())
            }
        }
        assert_eq!(
            chat::handle(&m, &press, &Nowhere, t0()),
            chat::Handled::Done
        );
        let approve = Approve::default();
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(
            approve.0.lock().unwrap()[0].2,
            vec![QuestionAnswer {
                id: "q".into(),
                picked: vec!["Merge".into()],
                text: None
            }]
        );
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
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Withdrawn
        );
    }

    /// The person's answer on the lists, as `gruntas decide` sends it.
    fn decide(dir: &Path, sessions: &Path, id: &str, option: &str) {
        let person = Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        };
        let request = DecideRequest {
            decision: id.into(),
            choice: Choice::Option(option.into()),
            origin: person,
            approval: None,
        };
        super::super::lists::answer(dir, sessions, "user", "desk", &request, t0())
            .unwrap()
            .unwrap();
    }

    /// The daemon's `approve`, whose approval resolves on the turn's stream
    /// before it returns: the hold hears it (`answered_elsewhere`) while its
    /// own answer is still being given.
    struct Resolving<'a>(&'a Hold, Approve);

    impl Answerer for Resolving<'_> {
        fn answer(
            &self,
            session: &str,
            request: &str,
            decision: ApprovalDecision,
            answers: Vec<QuestionAnswer>,
        ) -> bool {
            self.0.answered_elsewhere(session, request, t0()).unwrap();
            self.1.answer(session, request, decision, answers)
        }
    }

    /// The hold's own answer comes back on the turn's stream as the
    /// approval resolved: `tick` gave it, so its decision is applied, not
    /// withdrawn; resolved again after that, and a look after that, close
    /// nothing again and answer nothing.
    #[test]
    fn u09_its_own_answer_coming_back_applies_it() {
        let (dir, sessions) = dirs("own-answer");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait for review"]));
        let id = decision_of(&dir);
        decide(&dir, &sessions, &id, "a");
        let approve = Resolving(&hold, Approve::default());
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(approve.1.0.lock().unwrap().len(), 1, "given once");
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Applied
        );
        hold.answered_elsewhere(SESSION, "req-1", t0()).unwrap();
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Applied
        );
        let later = Approve::default();
        hold.tick(&later, t0() + REMIND_AFTER).unwrap();
        assert!(later.0.lock().unwrap().is_empty());
        assert_eq!(rings::rung_for(&dir, &id).len(), 1);
    }

    /// Answered on the lists, but the approval resolved before a look gave
    /// that answer (the terminal answered, or the turn was stopped): the
    /// session never got the person's answer, so its decision is withdrawn,
    /// not applied, and a look gives it nothing.
    #[test]
    fn u09_answered_here_but_resolved_before_given_withdraws_it() {
        let (dir, sessions) = dirs("not-given");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait for review"]));
        let id = decision_of(&dir);
        decide(&dir, &sessions, &id, "a");
        hold.answered_elsewhere(SESSION, "req-1", t0()).unwrap();
        assert!(waiting(&dir, t0()).is_empty());
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Withdrawn
        );
        let approve = Approve::default();
        hold.tick(&approve, t0()).unwrap();
        assert!(approve.0.lock().unwrap().is_empty(), "nothing given");
    }

    /// Two questions in one approval, both answered on the lists: the first
    /// given resolves the approval; the second, never given, is withdrawn.
    #[test]
    fn u09_only_the_answer_given_is_applied() {
        let (dir, sessions) = dirs("two-in-one");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait"]));
        let mut second = question(&["Now", "Later"]);
        second.question.id = "q2".into();
        hold.hold(second);
        let ids: Vec<String> = read(&dir)
            .unwrap()
            .held
            .iter()
            .map(|h| h.decision.clone().unwrap())
            .collect();
        for id in &ids {
            decide(&dir, &sessions, id, "a");
        }
        let approve = Resolving(&hold, Approve::default());
        hold.tick(&approve, t0()).unwrap();
        assert_eq!(approve.1.0.lock().unwrap().len(), 1, "only the first given");
        let store = Store::read(&dir, t0()).unwrap();
        let states: Vec<_> = ids
            .iter()
            .map(|id| store.decision(id).unwrap().state)
            .collect();
        assert_eq!(states, [DecisionState::Applied, DecisionState::Withdrawn]);
        assert!(waiting(&dir, t0()).is_empty());
    }

    /// A question outlives no session: its session's end withdraws it, and
    /// a look drops one whose session is gone or whose turn ended, a
    /// secret's too.
    #[test]
    fn u09_a_sessions_end_withdraws_its_question() {
        let (dir, _) = dirs("ended");
        let hold = hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&["Merge", "Wait"]));
        let id = decision_of(&dir);
        withdraw(&dir, SESSION, t0()).unwrap();
        assert!(
            waiting(&dir, t0()).is_empty(),
            "no longer at the top of status"
        );
        assert_eq!(
            Store::read(&dir, t0())
                .unwrap()
                .decision(&id)
                .unwrap()
                .state,
            DecisionState::Withdrawn
        );
        hold.tick(&Approve::default(), t0() + REMIND_AFTER).unwrap();
        assert_eq!(
            rings::rung_for(&dir, &id).len(),
            1,
            "no reminder for a session that ended"
        );

        // A crash nobody reported: the next look finds the session failed,
        // or gone, and drops its questions, a secret's too.
        for state in [Some(SessionState::Failed), None] {
            let (dir, _) = dirs(&format!("gone-{state:?}"));
            let sessions: Vec<_> = state
                .map(|state| gruntas_client::direction::HeldSession {
                    state,
                    ..fake::held_session()
                })
                .into_iter()
                .collect();
            let hold = Hold::with_clock(
                dir.clone(),
                Arc::new(FakeHeld::with(sessions)),
                Box::new(t0),
            );
            hold.hold(question(&["Merge", "Wait"]));
            let mut secret = question(&[]);
            (secret.request, secret.question.secret) = ("req-2".into(), true);
            hold.hold(secret);
            assert_eq!(waiting(&dir, t0()).len(), 2);
            let id = decision_of(&dir);
            hold.tick(&Approve::default(), t0()).unwrap();
            assert!(waiting(&dir, t0()).is_empty(), "{state:?}");
            assert_eq!(
                Store::read(&dir, t0())
                    .unwrap()
                    .decision(&id)
                    .unwrap()
                    .state,
                DecisionState::Withdrawn
            );
        }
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
        assert!(
            !offer(&dir, 2, false, t0() + SignedDuration::from_secs(119)),
            "not before it waited 2 minutes"
        );
        assert!(!offer(&dir, 1, false, later), "not with one machine");
        assert!(!offer(&dir, 2, true, later), "not with a phone paired");
        assert!(offer(&dir, 2, false, later), "offered");
        assert!(
            !offer(&dir, 2, false, later + SignedDuration::from_mins(10)),
            "once"
        );

        let (dir, _) = dirs("declined");
        let hold = super::tests::hold(&dir, Arc::new(Mutex::new(t0())));
        hold.hold(question(&[]));
        decline_offer(&dir).unwrap();
        assert!(!offer(&dir, 3, false, later), "never once declined");
    }
}
