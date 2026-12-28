//! Routing (D5) and naming (D7): U02's [`Router`] and [`Namer`], one
//! [`Routing`] over the person's sessions on every machine (the board's
//! view the action hands it, `HeldSessions`) and their projects
//! ([`Project`]). No model: rules only, and where they cannot tell, a
//! question (0 wrong acts).
//!
//! **The order**, for each request:
//!
//! 0. An `intent` binds (`Request::intent`): `stopAll` stops all; `stop`
//!    stops the session its words name, or when they name none ("", "it")
//!    the one it replies to, else the focus; `message` sends to the session `to` names; `new` is
//!    always new work (rules 3, 5 and 7 pick its project; never the focus,
//!    never rule 6).
//! 1. A **reply** to a session still held goes to it. A reply to one no
//!    longer held is read as no reply: rule 2 and the chat check still
//!    run, but nothing reads the focus for it, and where it would be new
//!    work it asks `Where?` (rules 3 to 5 skipped) until answered.
//! 2. A **verb with a session's title words** (stop, message, tell, ask,
//!    continue): "stop the checkout one", "tell the pairing task to …".
//!    The name runs from after the verb to the first `to`, `whether` or
//!    `if`, a dash on its own, or a word ending in `,` `:` `;`; and to
//!    the first `that`, `about` or `with` once it says something (a
//!    content word, a session word, a bare pronoun): "ask the agent about
//!    …" names "the agent", but "the one about the login test" reads on.
//!    A comma in a list ("stop login, checkout and webhooks") ends no
//!    name, and the list asks. Instruction words never name a session,
//!    save one way: with no name yet, `to`, `whether`, `if`, `about` or a
//!    dash open the instruction ("continue to fix the login test"), and
//!    its words are the evidence. Without a focus they name a session as
//!    a name would; with one, the focus takes it unless they fit another
//!    session better (wholly, or by two words or more, and by more than
//!    they fit the focus): then rule 2 and the focus disagree, and it asks
//!    a pick-one of the focus and those. One fit acts; two or more ask a
//!    pick-one; words with no content ("stop the agent", "the one") ask;
//!    a bare pronoun or nothing ("stop it", "this one", "continue now") is
//!    the focus, and asks without one. Words that fit none: a stop asks which; another verb goes
//!    on to rule 3 when the sentence names a project ("ask codex to … in
//!    gruntas"), else asks. `stop everything` / `stop all` stops all.
//!    **Words that single out no session always ask**, even with one
//!    session held: only a match acts.
//!
//!    From a chat, a sentence that is no request for work (thanks, a
//!    greeting, a question: "what's on today?") is [`Routed::Unplaced`]
//!    here, before any rule could start or message something with it. With
//!    a project named, a question, thanks or praise still is; only `yes`,
//!    `no`, `sure`, `yep` and `nope` open work then.
//! 3. A **named project** (`Request::project`, a `project` answer, or
//!    `in`/`on`/`for` *name* or *name* `repo` in the sentence) picks it,
//!    and beats the focus. Two named ask `Where?` between them.
//! 4. The **focus** takes it: the session started, named or acted on last
//!    at this entrance (and origin), within [`FOCUS_MS`]. Never a failed
//!    or stopped one, and never for another machine's request.
//! 5. At the terminal, the **folder** picks the project: only a folder
//!    inside one of a project's trusted clones on this machine, with no
//!    `..` in it.
//! 6. A project picked by 3 or 5 with work **waiting on the person** asks
//!    once: `New work, or a reply to "<title>"?` (the latest waiting).
//! 7. Nothing names a project: `Where?`, recent work first.
//!
//! **Answers are re-resolved**, never trusted as offered (requests are
//! stateless): a `session` answer (an id from a button, or words from
//! `--session`) is named again among the candidates the question would
//! offer now; a `project` answer must be a project the person has; a
//! `newOrReply` reply is the project's latest waiting session again.
//!
//! **An undo** (`Request::not`, D12) is never routed to its session, and
//! asks until it carries an answer of the kind it would ask: `[Not that
//! one]` a `session` pick-one, `[Wrong place]` `Where?` without the
//! project that held it (unless it is the only one).
//!
//! **Requests at once.** A start can take minutes to begin, and what is
//! typed meanwhile overtakes it. A request's focus is the latest one made by
//! a request before it, in the order they came in (`Router::arrived`), never
//! the last to end:
//!
//! - A start is the focus from when it is held, under the id it is held as
//!   ([`Routing::accepted`]), and under its harness's id once it has one
//!   ([`Routing::began`]).
//! - Before that (being routed, or sent to another machine) it has no
//!   record to name. A request that relies on the focus, or whose words name
//!   that start, waits for it, [`HOLD`] at most, then asks which is meant.
//! - New work that ends with no session (refused, not answered in time, or
//!   asked about) leaves no focus to what comes after it: that asks, and
//!   never acts on the work before it. It may still start elsewhere.
//!
//! **Naming (D7).** A session is named by whole words: every content word
//! (`words::content_words`, stop words and session words gone) must be a
//! word of its title, its project's name, or its harness's name. An id
//! names it too, never shown. A stopped session (`Ended`) is never named.

use super::hooks::{
    Candidate, HeldSession, HeldSessions, Named, Namer, Profile, Route, Routed, Router, StartedBy,
};
use super::words::{self, content_words, in_word, is_session_word};
use super::{
    Act, AskKind, Asked, Choice, Decision, Entrance, Harness, Intent, Not, Origin, ReplyTo,
    Request, SessionRef, SessionState, Undo, choice,
};
use crate::host_command::session_id_shaped;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long the focus lasts (D5, rule 4): 15 minutes.
pub const FOCUS_MS: i64 = 15 * 60 * 1000;

/// How long a request waits for the start it means, while that one has no
/// record yet: past what a start sent to another machine is waited for
/// there, and inside what a terminal waits for its answer.
pub const HOLD: Duration = Duration::from_secs(75);

/// How long a start sent to another machine is named from that machine's
/// answer, until its announcement names it: a few announcements.
const AWAY_MS: i64 = 60 * 1000;

/// Rule 2's verbs.
pub const VERBS: [&str; 5] = ["stop", "message", "tell", "ask", "continue"];

/// Where rule 2's session name ends: these end any name ("tell the agent
/// to …" names "the agent", and asks).
const NAME_ENDS: [&str; 3] = ["to", "whether", "if"];

/// These end a name once it says something: a content word, a session
/// word or a bare pronoun. Only a name of stop words ("the one") reads
/// on: "the one about the login test" reads on to its content words.
const SOFT_NAME_ENDS: [&str; 3] = ["that", "about", "with"];

/// With no name yet, these (and a dash) open the instruction, and the
/// name is empty: "continue to fix the login test", "ask if it passed",
/// "ask about the health check". The rest's words are then the evidence
/// (`Routing::by_lead`).
const LEADING_ENDS: [&str; 4] = ["to", "whether", "if", "about"];

/// A bare pronoun's words, alone or as "this one" / "that one".
const PRONOUNS: [&str; 4] = ["it", "this", "that", "them"];

/// Words a bare pronoun may carry and still be one: "stop it now",
/// "continue with it".
const FILLER: [&str; 6] = ["please", "pls", "now", "just", "with", "on"];

/// What a sentence may open with before its verb.
const OPENERS: [&str; 13] = [
    "please", "pls", "can", "could", "would", "will", "you", "hey", "hi", "hello", "ok", "okay",
    "just",
];

/// Words that open a chat sentence that is no request for work: thanks
/// and acknowledgements (the assistant's, D5). `ok` and `okay` are
/// openers (`OPENERS`): "ok" alone is still no work.
const NOT_WORK: [&str; 19] = [
    "thanks", "thank", "thx", "ty", "cheers", "cool", "great", "nice", "perfect", "awesome",
    "good", "gm", "lol", "yes", "no", "yep", "nope", "sure", "bye",
];

/// The [`NOT_WORK`] words that open work when a project is named: "no,
/// use cents in shop".
const ANSWERS: [&str; 5] = ["yes", "no", "sure", "yep", "nope"];

/// Words that open a question: the assistant's, even with a project named.
const QUESTIONS: [&str; 16] = [
    "what", "what's", "whats", "how", "how's", "hows", "why", "when", "where", "who", "which",
    "is", "are", "was", "were", "did",
];

/// A project the person has: its name, and where its trusted clones are
/// on this machine (rule 5 reads a folder only against these).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    /// Absolute paths of this machine's trusted clones of it.
    pub clones: Vec<String>,
}

impl Project {
    pub fn named(name: impl Into<String>) -> Project {
        Project {
            name: name.into(),
            clones: Vec::new(),
        }
    }
}

/// Milliseconds since the Unix epoch.
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Routing and naming over the person's sessions and projects.
pub struct Routing {
    held: Arc<dyn HeldSessions>,
    projects: Box<dyn Fn() -> Vec<Project> + Send + Sync>,
    now: Clock,
    moves: Mutex<Moves>,
    /// Told as `Moves::changes` is.
    moved: Condvar,
    hold: Duration,
}

/// What this machine's own requests did and are doing.
#[derive(Default)]
struct Moves {
    /// The focuses, per entrance and origin, by the places of the requests
    /// that made them: a request reads the latest before its own.
    focus: HashMap<String, BTreeMap<u64, Focus>>,
    /// The last place given (`Request::turn`).
    last: u64,
    /// The requests that came in and have not settled, by their places: not
    /// routed yet, or a start with no record yet.
    open: BTreeMap<u64, Open>,
    /// The id a start was held as, to its harness's.
    began: HashMap<String, String>,
    /// Starts another machine answered, until it announces them.
    away: Vec<HeldSession>,
    /// Counts every change here, for a request that waits for one.
    changes: u64,
}

/// A focus: the session, or none after new work that ended with none; and
/// when.
struct Focus {
    session: Option<String>,
    at: i64,
}

#[derive(Clone)]
struct Open {
    /// Its entrance and origin (`focus_key`).
    key: String,
    /// The start it was routed to, as far as it can be named: its title,
    /// project and harness.
    start: Option<HeldSession>,
    /// It waits for one before it: it is no start.
    waits: bool,
}

impl Moves {
    /// `session` the focus of `req`'s entrance and origin at `now`, for what
    /// came in after it; `None` leaves that no focus.
    fn claim(&mut self, req: &Request, session: Option<&str>, now: i64) {
        let turn = req.turn.unwrap_or_else(|| {
            self.last += 1;
            self.last
        });
        // From the oldest only: none is read again for a later one gone.
        self.focus.retain(|_, all| {
            while let Some(f) = all.first_entry()
                && now - f.get().at > FOCUS_MS
            {
                f.remove();
            }
            !all.is_empty()
        });
        let session = session.map(str::to_string);
        let all = self.focus.entry(focus_key(req)).or_default();
        all.insert(turn, Focus { session, at: now });
    }

    fn close(&mut self, req: &Request) -> Option<Open> {
        self.open.remove(&req.turn?)
    }
}

impl Routing {
    /// Over `held` (every machine's sessions) and the person's `projects`
    /// (read on each request; the held sessions' projects count too), on
    /// the system clock.
    pub fn new(
        held: Arc<dyn HeldSessions>,
        projects: impl Fn() -> Vec<Project> + Send + Sync + 'static,
    ) -> Routing {
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        };
        Routing {
            held,
            projects: Box::new(projects),
            now: Box::new(now),
            moves: Mutex::default(),
            moved: Condvar::new(),
            hold: HOLD,
        }
    }

    /// The same, on `now`.
    pub fn with_clock(mut self, now: impl Fn() -> i64 + Send + Sync + 'static) -> Routing {
        self.now = Box::new(now);
        self
    }

    /// The same, a request waiting `hold` at most for a start (`HOLD`).
    pub fn with_hold(mut self, hold: Duration) -> Routing {
        self.hold = hold;
        self
    }

    /// The start `request` asked for is held on this machine as `session`:
    /// the focus from now on, before it begins.
    pub fn accepted(&self, request: &Request, session: &str) {
        if request.remote {
            return;
        }
        self.change(|m, now| {
            m.close(request);
            m.claim(request, Some(session), now);
        });
    }

    /// The start held as `held_as` is its harness's `session` from now on,
    /// and so is a focus on it. Said before its record is renamed.
    pub fn began(&self, held_as: &str, session: &str) {
        self.change(|m, _| {
            for f in m.focus.values_mut().flat_map(BTreeMap::values_mut) {
                if f.session.as_deref() == Some(held_as) {
                    f.session = Some(session.to_string());
                }
            }
            m.began.insert(held_as.to_string(), session.to_string());
        });
    }

    fn moves(&self) -> MutexGuard<'_, Moves> {
        self.moves.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `f` done at the time it is, and those that wait for a change told.
    fn change<T>(&self, f: impl FnOnce(&mut Moves, i64) -> T) -> T {
        let now = (self.now)();
        let mut m = self.moves();
        let done = f(&mut m, now);
        m.changes += 1;
        drop(m);
        self.moved.notify_all();
        done
    }

    /// The id `session` is held under, if its start has begun since.
    fn called(&self, session: &str) -> String {
        let m = self.moves();
        m.began
            .get(session)
            .map_or(session, String::as_str)
            .to_string()
    }

    /// Whether `a` and `b` are one session, by either id of a start that has
    /// begun since, whichever its record has now.
    fn same(&self, a: &str, b: &str) -> bool {
        a.eq_ignore_ascii_case(b) || self.called(a).eq_ignore_ascii_case(&self.called(b))
    }

    /// Every machine's sessions, with the starts sent to another that it
    /// does not announce yet, and a start being renamed once.
    fn sessions(&self) -> Vec<HeldSession> {
        let mut all = self.held.list();
        let now = (self.now)();
        let mut m = self.moves();
        m.away.retain(|a| {
            now - a.started_ms <= AWAY_MS && !all.iter().any(|h| h.session == a.session)
        });
        all.extend(m.away.iter().cloned());
        let renamed: Vec<String> = all
            .iter()
            .filter(|h| {
                m.began
                    .get(&h.session)
                    .is_some_and(|to| all.iter().any(|x| x.session == *to))
            })
            .map(|h| h.session.clone())
            .collect();
        all.retain(|h| !renamed.contains(&h.session));
        all
    }

    /// What `req` relies on of the requests before it, read before the
    /// sessions are: one that settles in between is looked at again.
    fn before(&self, req: &Request) -> Before {
        let m = self.moves();
        let mut b = Before {
            changes: m.changes,
            ..Before::default()
        };
        if req.remote {
            return b;
        }
        let (key, turn) = (focus_key(req), req.turn.unwrap_or(u64::MAX));
        let focus = m.focus.get(&key).and_then(|f| f.range(..turn).next_back());
        let since = focus.map_or(0, |(at, _)| *at);
        let now = (self.now)();
        b.focus = focus
            .filter(|(_, f)| now - f.at <= FOCUS_MS)
            .and_then(|(_, f)| f.session.clone());
        for (at, o) in m.open.range(..turn) {
            let mine = o.key == key;
            b.unsettled |= mine && *at > since;
            b.unrouted |= mine && o.start.is_none() && !o.waits;
            b.starts.extend(o.start.clone());
        }
        b
    }

    /// `req` placed, and whether it relied on a request before it that has
    /// not settled: then the answer is only what is left to say once it has
    /// waited long enough. With what it counted `Moves::changes` as.
    fn place(&self, req: &Request) -> (Routed, bool, u64) {
        let before = self.before(req);
        let changes = before.changes;
        let relies = Cell::new(false);
        let routed = self.placed(req, before, &relies);
        (routed, relies.get(), changes)
    }

    fn placed(&self, req: &Request, before: Before, relies: &Cell<bool>) -> Routed {
        let all = self.sessions();
        let excluded = |h: &HeldSession| {
            let not = req.not.as_ref();
            not.is_some_and(|n| self.same(&h.session, &n.session))
        };
        let mut pool: Vec<HeldSession> = all
            .iter()
            .filter(|h| h.state != SessionState::Ended && !excluded(h))
            .cloned()
            .collect();
        pool.sort_by_key(|h| std::cmp::Reverse(h.started_ms));
        let wrong = match &req.not {
            Some(Not {
                undo: Undo::Start, ..
            }) => all.iter().find(|h| excluded(h)).map(|h| h.project.clone()),
            _ => None,
        };
        // A reply to a session no longer held (stopped, gone): it names
        // no work, and the focus is not what it meant.
        let (reply, stale) = match &req.reply_to {
            Some(ReplyTo::Session { session }) => {
                let held = pool.iter().find(|h| self.same(&h.session, session));
                (held.map(|h| h.session.clone()), held.is_none())
            }
            _ => (None, false),
        };
        let cx = Cx {
            pool,
            wrong,
            projects: self.projects(&all),
            stale,
            before,
            relies,
        };

        match &req.intent {
            Some(Intent::StopAll) => return Routed::Route(Route::StopAll),
            Some(Intent::Stop) => {
                // [Stop] on a session's own line: that one, whatever the
                // focus is.
                if let Some(r) = reply
                    && matches!(self.matching(&req.sentence, &cx.pool), Match::Pronoun)
                {
                    return continued(&r, Act::Stop);
                }
                return self
                    .by_words(req, &cx, &req.sentence, Act::Stop)
                    .unwrap_or_else(|| self.ask(req, cx.pool.clone(), Act::Stop));
            }
            Some(Intent::Message { to }) => {
                return self
                    .by_words(req, &cx, to, Act::Message)
                    .unwrap_or_else(|| self.ask(req, cx.pool.clone(), Act::Message));
            }
            Some(Intent::New) => return self.new_work(req, &cx, false),
            _ => {}
        }

        match &req.not {
            // [Not that one]: another session, picked.
            Some(Not {
                undo: Undo::Message { .. },
                ..
            }) => {
                let named = verb_phrase(&req.sentence).and_then(|vp| {
                    let phrase = vp.lead.unwrap_or(vp.name);
                    match self.matching(&phrase, &cx.pool) {
                        Match::Some(m) => Some(m),
                        _ => None,
                    }
                });
                return self.pick(req, named.unwrap_or_else(|| cx.pool.clone()), Act::Message);
            }
            // [Wrong place]: Where?, without where it went.
            Some(Not {
                undo: Undo::Start, ..
            }) => return self.new_work(req, &cx, true),
            _ => {}
        }

        // Rule 1: a reply. To work no longer held (stopped, gone), the
        // rules go on without it (`Cx::stale`): no focus, and new work asks
        // Where?.
        if let Some(r) = reply {
            return continued(&r, Act::Message);
        }

        // Rule 2: a verb with a session's title words.
        if let Some(vp) = verb_phrase(&req.sentence) {
            let verb = vp.verb.as_str();
            let act = if verb == "stop" {
                Act::Stop
            } else {
                Act::Message
            };
            if verb == "stop" && names_all(&vp.name) {
                return Routed::Route(Route::StopAll);
            }
            if vp.list {
                return self.ask(req, cx.pool.clone(), act);
            }
            let routed = match &vp.lead {
                Some(rest) => self.by_lead(req, &cx, rest, act),
                None => self.by_words(req, &cx, &vp.name, act),
            };
            if let Some(routed) = routed {
                return routed;
            }
            if verb == "stop"
                || (req.project.is_none()
                    && req.answer(AskKind::Project).is_none()
                    && named_projects(&req.sentence, &cx.projects).is_empty())
            {
                return self.ask(req, cx.pool.clone(), act);
            }
        }

        if req.entrance.or_narrowest() == Entrance::Chat
            && req.answers.is_empty()
            && req.project.is_none()
            && !is_work(
                &req.sentence,
                !named_projects(&req.sentence, &cx.projects).is_empty(),
            )
        {
            return Routed::Unplaced;
        }
        self.new_work(req, &cx, true)
    }

    /// Rules 3 to 7: the project, or the focus. `routed` is false for an
    /// intent of new work: no focus, no rule 6.
    fn new_work(&self, req: &Request, cx: &Cx, routed: bool) -> Routed {
        // An undone start asks, even when its session is no longer held
        // and so its project unknown.
        let undo = matches!(
            req.not,
            Some(Not {
                undo: Undo::Start,
                ..
            })
        );
        let only = cx.projects.len() == 1;
        let fits = |p: &str| !undo || only || cx.wrong.as_deref() != Some(p);
        if let Some(answer) = req.answer(AskKind::Project) {
            return match self.known(cx, answer) {
                Some(p) if fits(&p) => self.in_project(req, cx, &p, routed),
                _ => self.where_(cx, cx.projects.clone(), cx.wrong.as_deref()),
            };
        }
        if undo {
            return self.where_(cx, cx.projects.clone(), cx.wrong.as_deref());
        }
        let named = named_projects(&req.sentence, &cx.projects);
        // Read only where it is relied on: it may have to be waited for.
        let focus = || if routed { self.focused(req, cx) } else { None };
        // A reply to stopped work: a project it names (rule 3) still
        // counts, but never the focus's (`focused`) nor rule 5's guess;
        // without a named project, Where? (rule 7).
        let folder = req
            .folder
            .as_deref()
            .filter(|_| !cx.stale && req.entrance.or_narrowest() == Entrance::Terminal)
            .and_then(|f| folder_project(f, &(self.projects)()));
        if req.answer(AskKind::ConfirmStart) == Some(choice::ELSEWHERE) {
            let inferred = req
                .project
                .clone()
                .or_else(|| named.first().map(|n| n.0.clone()))
                .or_else(|| focus().map(|f| f.project))
                .or(folder);
            return self.where_(cx, cx.projects.clone(), inferred.as_deref());
        }
        // Rule 3.
        if let Some(p) = &req.project {
            return match self.known(cx, p) {
                Some(p) => self.in_project(req, cx, &p, routed),
                None => self.where_(cx, cx.projects.clone(), None),
            };
        }
        match named.as_slice() {
            [(p, _)] => return self.in_project(req, cx, p, routed),
            [_, _, ..] => return self.where_(cx, named.into_iter().map(|n| n.0).collect(), None),
            [] => {}
        }
        // Rule 4.
        if let Some(f) = focus() {
            return continued(&f.session, Act::Message);
        }
        // Rule 5.
        if let Some(p) = folder.and_then(|p| self.known(cx, &p)) {
            return self.in_project(req, cx, &p, routed);
        }
        // Rule 7.
        self.where_(cx, cx.projects.clone(), None)
    }

    /// New work in `project`, unless rule 6 asks (`routed`), titled by D7.
    fn in_project(&self, req: &Request, cx: &Cx, project: &str, routed: bool) -> Routed {
        if routed {
            let here: Vec<HeldSession> = cx
                .pool
                .iter()
                .filter(|h| h.project == project)
                .cloned()
                .collect();
            let waiting = here.iter().find(|h| h.state == SessionState::Waiting);
            match req.answer(AskKind::NewOrReply) {
                Some(choice::NEW) => {}
                Some(choice::REPLY) => {
                    return match waiting {
                        Some(w) => continued(&w.session, Act::Message),
                        None => self.ask(req, here, Act::Message),
                    };
                }
                _ if req.answer(AskKind::Session).is_some() => {
                    return self.ask(req, here, Act::Message);
                }
                _ => {
                    if let Some(w) = waiting {
                        return Routed::Ask(Asked {
                            kind: AskKind::NewOrReply,
                            question: format!("New work, or a reply to \"{}\"?", w.title),
                            choices: vec![
                                choice_of(choice::NEW, "New work"),
                                choice_of(choice::REPLY, "Reply"),
                            ],
                        });
                    }
                }
            }
        }
        let span = named_projects(&req.sentence, &cx.projects)
            .into_iter()
            .find(|(p, _)| p == project)
            .and_then(|(_, span)| span);
        Routed::Route(Route::Start {
            project: project.to_string(),
            title: words::title(&req.sentence, span),
            harness: req.harness,
        })
    }

    /// `Where?` among `among`, recent work first, without `not` unless
    /// that leaves nothing to pick.
    fn where_(&self, cx: &Cx, among: Vec<String>, not: Option<&str>) -> Routed {
        let mut picks: Vec<String> = among
            .iter()
            .filter(|p| Some(p.as_str()) != not)
            .cloned()
            .collect();
        if picks.is_empty() {
            picks = among;
        }
        let latest = |p: &str| {
            cx.pool
                .iter()
                .filter(|h| h.project == p)
                .map(|h| h.started_ms)
                .max()
        };
        picks.sort_by(|a, b| latest(b).cmp(&latest(a)).then_with(|| a.cmp(b)));
        Routed::Ask(Asked {
            kind: AskKind::Project,
            question: "Where?".into(),
            choices: picks.iter().map(|p| choice_of(p, p)).collect(),
        })
    }

    /// The session `phrase` names, as rule 2 and the intents read it:
    /// `None` when its words fit no session.
    fn by_words(&self, req: &Request, cx: &Cx, phrase: &str, act: Act) -> Option<Routed> {
        if req.answer(AskKind::Session).is_none() {
            cx.names(phrase);
        }
        Some(match self.matching(phrase, &cx.pool) {
            Match::Some(m) => self.pick(req, m, act),
            // A `session` answer beats a focus set since it was asked.
            Match::Pronoun if req.answer(AskKind::Session).is_some() => {
                self.ask(req, cx.pool.clone(), act)
            }
            Match::Pronoun => match self.focused(req, cx) {
                Some(f) if req.not.is_none() => continued(&f.session, act),
                _ => self.ask(req, cx.pool.clone(), act),
            },
            Match::Vague => self.ask(req, cx.pool.clone(), act),
            Match::None => return None,
        })
    }

    /// Rule 2 when a leading end or a dash emptied the name ("continue to
    /// fix the login test"): the `rest` of the sentence is evidence. With
    /// no focus, it names a session as a name would, and `None` when its
    /// words fit none. With a focus, the focus takes it unless the words
    /// point at another session: one they fit wholly (rule 2), or one that
    /// shares two or more of them, and in either case more of them than
    /// the focus does, or as many (two or more) when both fit wholly. Then rule 2 and the
    /// focus disagree, and it asks: the focus and those sessions. A project
    /// named other than the focus's (rule 3) beats the focus: the words
    /// are read as with no focus, and `None` goes on to rule 3.
    fn by_lead(&self, req: &Request, cx: &Cx, rest: &str, act: Act) -> Option<Routed> {
        if req.answer(AskKind::Session).is_some() || req.not.is_some() {
            return Some(self.ask(req, cx.pool.clone(), act));
        }
        cx.names(rest);
        let focus = self.focused(req, cx).filter(|f| {
            let mut named = req
                .project
                .iter()
                .map(String::as_str)
                .chain(req.answer(AskKind::Project))
                .map(str::to_string)
                .chain(
                    named_projects(&req.sentence, &cx.projects)
                        .into_iter()
                        .map(|n| n.0),
                );
            named.all(|p| p.trim().eq_ignore_ascii_case(&f.project))
        });
        let Some(f) = focus else {
            return match self.matching(rest, &cx.pool) {
                Match::Some(m) => Some(self.pick(req, m, act)),
                Match::None => None,
                Match::Vague | Match::Pronoun => Some(self.ask(req, cx.pool.clone(), act)),
            };
        };
        let want = content_words(rest);
        let score = |h: &HeldSession| {
            let v = vocabulary(h);
            want.iter().filter(|w| v.contains(w)).count()
        };
        let mine = score(&f);
        let others: Vec<HeldSession> = cx
            .pool
            .iter()
            .filter(|h| h.session != f.session)
            .filter(|h| {
                let s = score(h);
                let whole = !want.is_empty() && s == want.len();
                // A whole tie of two or more words is two matches (D7);
                // one shared word ("continue to fix") leaves the focus.
                (s > mine && (whole || s >= 2)) || (whole && s == mine && s >= 2)
            })
            .cloned()
            .collect();
        if others.is_empty() {
            return Some(continued(&f.session, act));
        }
        let mut among = vec![f];
        among.extend(others);
        Some(Routed::Ask(self.pick_one(&among, "Which one?")))
    }

    /// One of `matches`, the sessions the person's words named: the one,
    /// or the one a `session` answer names among them now; else a
    /// pick-one. An undo always asks.
    fn pick(&self, req: &Request, matches: Vec<HeldSession>, act: Act) -> Routed {
        if req.answer(AskKind::Session).is_some() {
            return self.ask(req, matches, act);
        }
        match matches.as_slice() {
            [one] if req.not.is_none() => continued(&one.session, act),
            [_, _, ..] => Routed::Ask(self.pick_one(&matches, "Which one?")),
            _ => Routed::Ask(self.pick_one(&matches, "Which session?")),
        }
    }

    /// Which of `among`, when no words single one out (D7: "words that
    /// leave nothing ask"): always a pick-one, even of one session, unless
    /// a `session` answer names one among them now.
    fn ask(&self, req: &Request, among: Vec<HeldSession>, act: Act) -> Routed {
        if let Some(answer) = req.answer(AskKind::Session) {
            return match self.matching(answer, &among) {
                Match::Some(m) if m.len() == 1 => continued(&m[0].session, act),
                Match::Some(m) => Routed::Ask(self.pick_one(&m, "Which one?")),
                _ => Routed::Ask(self.pick_one(&among, "Which session?")),
            };
        }
        Routed::Ask(self.pick_one(&among, "Which session?"))
    }

    fn pick_one(&self, among: &[HeldSession], question: &str) -> Asked {
        let now = (self.now)();
        let choices = among
            .iter()
            .map(|h| {
                let c = self.candidate(h, now);
                Choice {
                    id: c.session,
                    label: c.title,
                    detail: Some(format!(
                        "{} · {} · {}",
                        c.project,
                        state_words(c.state),
                        age(c.age_secs)
                    )),
                }
            })
            .collect();
        Asked {
            kind: AskKind::Session,
            question: question.into(),
            choices,
        }
    }

    fn candidate(&self, h: &HeldSession, now: i64) -> Candidate {
        Candidate {
            session: h.session.clone(),
            title: h.title.clone(),
            project: h.project.clone(),
            age_secs: (now.saturating_sub(h.started_ms).max(0) / 1000) as u64,
            state: h.state,
        }
    }

    /// The sessions among `pool` that `phrase` names.
    fn matching(&self, phrase: &str, pool: &[HeldSession]) -> Match {
        let t = phrase.trim().trim_end_matches([',', ':', ';']);
        if session_id_shaped(t) {
            let m: Vec<HeldSession> = pool
                .iter()
                .filter(|h| self.same(&h.session, t))
                .cloned()
                .collect();
            return if m.is_empty() {
                Match::None
            } else {
                Match::Some(m)
            };
        }
        let want = content_words(t);
        if want.is_empty() {
            // Only nothing or a bare pronoun is the focus: "the agent" and
            // "the one" describe no session, and ask.
            let session_word = t.split(|c: char| !in_word(c)).any(is_session_word);
            // Filler alone ("now", "please") is nothing too.
            let nothing = t.split_whitespace().all(|w| {
                let w = norm(w);
                w.is_empty() || FILLER.contains(&w.as_str())
            });
            return if !session_word && (nothing || bare_pronoun(t)) {
                Match::Pronoun
            } else {
                Match::Vague
            };
        }
        let m: Vec<HeldSession> = pool
            .iter()
            .filter(|h| want.iter().all(|w| vocabulary(h).contains(w)))
            .cloned()
            .collect();
        if m.is_empty() {
            Match::None
        } else {
            Match::Some(m)
        }
    }

    /// The focus of `req`'s entrance and origin, while it lasts and its
    /// session is held, not failed and not excluded. Another machine's
    /// request has none here: it never reads this machine's focus, as it
    /// never writes it. Nor has a reply to stopped work.
    fn focused(&self, req: &Request, cx: &Cx) -> Option<HeldSession> {
        if req.remote || cx.stale {
            return None;
        }
        if cx.before.unsettled {
            cx.relies.set(true);
            return None;
        }
        let session = cx.before.focus.as_deref()?;
        cx.pool
            .iter()
            .find(|h| self.same(&h.session, session) && h.state != SessionState::Failed)
            .cloned()
    }

    /// The person's projects: the ones given, and every held session's.
    fn projects(&self, all: &[HeldSession]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in (self.projects)()
            .into_iter()
            .map(|p| p.name)
            .chain(all.iter().map(|h| h.project.clone()))
        {
            if !p.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&p)) {
                out.push(p);
            }
        }
        out
    }

    /// `name` as one of the person's projects, in their spelling.
    fn known(&self, cx: &Cx, name: &str) -> Option<String> {
        cx.projects
            .iter()
            .find(|p| p.eq_ignore_ascii_case(name.trim()))
            .cloned()
    }
}

/// What a request finds of those before it (`Routing::before`).
#[derive(Default)]
struct Before {
    changes: u64,
    /// The focus, while it lasts.
    focus: Option<String>,
    /// One since the focus was made has not settled, and may be the focus.
    unsettled: bool,
    /// One is not routed yet, and may be a start.
    unrouted: bool,
    /// The starts with no record yet, from any entrance.
    starts: Vec<HeldSession>,
}

struct Cx<'a> {
    /// The sessions routing may name: held, not stopped, not excluded,
    /// latest first.
    pool: Vec<HeldSession>,
    /// After `[Wrong place]`: the project that held the undone start.
    wrong: Option<String>,
    projects: Vec<String>,
    /// The request replies to a session no longer held.
    stale: bool,
    before: Before,
    /// Set as the request relies on one before it that has not settled.
    relies: &'a Cell<bool>,
}

impl Cx<'_> {
    /// `phrase` is about to name a session by its words: relied on when it
    /// fits a start that has no record yet, or may.
    fn names(&self, phrase: &str) {
        let want = content_words(phrase);
        if want.is_empty() || session_id_shaped(phrase.trim()) {
            return;
        }
        let fits = |h: &HeldSession| {
            let v = vocabulary(h);
            want.iter().all(|w| v.contains(w))
        };
        if self.before.unrouted || self.before.starts.iter().any(fits) {
            self.relies.set(true);
        }
    }
}

enum Match {
    Some(Vec<HeldSession>),
    /// No content words, and not a bare pronoun: "the agent", "the one".
    /// Asks.
    Vague,
    /// Nothing, or a bare pronoun: "", "it", "this one". The focus.
    Pronoun,
    /// Content words that fit no session.
    None,
}

impl Router for Routing {
    fn arrived(&self, request: &Request) -> Option<u64> {
        let key = focus_key(request);
        Some(self.change(|m, _| {
            m.last += 1;
            m.open.insert(
                m.last,
                Open {
                    key,
                    start: None,
                    waits: false,
                },
            );
            m.last
        }))
    }

    fn route(&self, request: &Request) -> Routed {
        let until = Instant::now() + self.hold;
        let routed = loop {
            let (routed, relies, changes) = self.place(request);
            let left = until.saturating_duration_since(Instant::now());
            if !relies || left.is_zero() {
                break routed;
            }
            // One after it that names its session does not wait for it.
            let mut m = self.moves();
            let me = request.turn.and_then(|t| m.open.get_mut(&t));
            if me.is_some_and(|o| !std::mem::replace(&mut o.waits, true)) {
                m.changes += 1;
                self.moved.notify_all();
                continue;
            }
            let _ = self
                .moved
                .wait_timeout_while(m, left, |m| m.changes == changes);
        };
        if request.remote {
            return routed;
        }
        self.change(|m, now| match &routed {
            Routed::Route(Route::Start {
                project,
                title,
                harness,
            }) => {
                if let Some(o) = request.turn.and_then(|t| m.open.get_mut(&t)) {
                    o.start = Some(stand_in(
                        title,
                        project,
                        harness.unwrap_or(Harness::Unknown),
                        now,
                    ));
                }
            }
            Routed::Route(Route::Continue { session, .. }) => {
                m.close(request);
                m.claim(request, Some(session), now);
            }
            // New work, asked about: where, or whether it is new. Or what
            // was undone, asked again: not about the session ruled out.
            Routed::Ask(a) if a.kind != AskKind::Session || request.not.is_some() => {
                m.close(request);
                m.claim(request, None, now);
            }
            _ => drop(m.close(request)),
        });
        routed
    }

    fn acted(&self, request: &Request, decision: &Decision) {
        if request.remote {
            return;
        }
        self.change(|m, now| {
            // A start still open was never held here (`accepted`).
            let start = m.close(request).is_some_and(|o| o.start.is_some());
            match decision {
                Decision::Started(s) | Decision::Sent(s)
                    if matches!(s.act, Act::Message | Act::Stop) =>
                {
                    if s.state == SessionState::Ended {
                        m.away.retain(|a| a.session != s.session);
                    } else if start {
                        m.away.push(away(s, now));
                    }
                    m.claim(request, Some(&s.session), now);
                }
                // No session, whatever it says: refused, no answer in
                // time (it may still start there), or a question.
                _ if start => m.claim(request, None, now),
                _ => {}
            }
        });
    }
}

/// The start another machine answered as `s`, as it will announce it.
fn away(s: &SessionRef, now: i64) -> HeldSession {
    HeldSession {
        session: s.session.clone(),
        machine: s.machine.clone().unwrap_or_default(),
        state: s.state,
        ..stand_in(&s.title, &s.project, s.harness, now)
    }
}

/// A start with no record here, by what is known of it.
fn stand_in(title: &str, project: &str, harness: Harness, now: i64) -> HeldSession {
    HeldSession {
        session: String::new(),
        title: title.to_string(),
        project: project.to_string(),
        machine: String::new(),
        worktree: String::new(),
        branch: String::new(),
        entrance: Entrance::Unknown,
        origin: None,
        harness,
        profile: Profile::Unknown,
        rollover: false,
        started_by: StartedBy::Unknown,
        started_ms: now,
        state: SessionState::Unknown,
        chat_turn: false,
    }
}

impl Namer for Routing {
    fn name(&self, words: &str) -> Named {
        let mut pool: Vec<HeldSession> = self
            .held
            .list()
            .into_iter()
            .filter(|h| h.state != SessionState::Ended)
            .collect();
        pool.sort_by_key(|h| std::cmp::Reverse(h.started_ms));
        match self.matching(words, &pool) {
            Match::Some(m) if m.len() == 1 => Named::One(m[0].session.clone()),
            Match::Some(m) => {
                let now = (self.now)();
                Named::PickOne(m.iter().map(|h| self.candidate(h, now)).collect())
            }
            _ => Named::Ask(self.pick_one(&pool, "Which session?")),
        }
    }
}

fn continued(session: &str, act: Act) -> Routed {
    Routed::Route(Route::Continue {
        session: session.to_string(),
        act,
    })
}

fn choice_of(id: &str, label: &str) -> Choice {
    Choice {
        id: id.into(),
        label: label.into(),
        detail: None,
    }
}

/// The focus's key: the entrance, and the origin's session or chat
/// adapter, never a chat message's id.
fn focus_key(req: &Request) -> String {
    let origin = match &req.origin {
        Some(Origin::Session { session }) => format!("session:{session}"),
        Some(Origin::Chat { chat, .. }) => format!("chat:{chat}"),
        _ => String::new(),
    };
    format!("{:?}/{origin}", req.entrance.or_narrowest())
}

/// The words that name `h`: its title's, its project's and its harness's.
fn vocabulary(h: &HeldSession) -> Vec<String> {
    let harness = match h.harness {
        Harness::Claude => "claude code",
        Harness::Codex => "codex",
        Harness::Pi => "pi",
        Harness::Unknown => "",
    };
    let mut v = content_words(&h.title);
    v.extend(content_words(&h.project));
    v.push(h.project.to_lowercase());
    v.extend(content_words(harness));
    v
}

/// A word as rule 2 and the project phrase read it: lower case, without
/// the punctuation at its edges, a phone's curly apostrophe (`’`) as `'`.
fn norm(token: &str) -> String {
    token
        .trim_matches(|c: char| !c.is_alphanumeric())
        .replace('\u{2019}', "'")
        .to_lowercase()
}

/// Rule 2's reading of a sentence: its verb and the session name after it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VerbPhrase {
    verb: String,
    name: String,
    /// When a leading `to` / `whether` / `if` / `about` or a dash emptied
    /// the name: the rest of the sentence, whose words are still evidence
    /// of the session meant ("continue to fix the login test").
    lead: Option<String>,
    /// The name is a list ("stop login, checkout and webhooks"): it singles
    /// out no session, and asks.
    list: bool,
}

/// Rule 2: the verb a sentence opens with, and the session name after it.
fn verb_phrase(sentence: &str) -> Option<VerbPhrase> {
    let tokens: Vec<&str> = sentence.split_whitespace().collect();
    let at = tokens
        .iter()
        .position(|t| !OPENERS.contains(&norm(t).as_str()))?;
    let verb = norm(tokens[at]);
    if !VERBS.contains(&verb.as_str()) {
        return None;
    }
    let mut name: Vec<&str> = Vec::new();
    let mut lead = None;
    let mut list = false;
    let rest = &tokens[at + 1..];
    for (i, t) in rest.iter().enumerate() {
        let word = norm(t);
        // A dash on its own, or with no name yet a LEADING_ENDS word, opens
        // the instruction ("continue to fix the login test", "ask about
        // …"): the name is empty, and the rest is evidence.
        if name.is_empty() && (is_dash(t) || LEADING_ENDS.contains(&word.as_str())) {
            lead = Some(rest[i + 1..].join(" "));
            break;
        }
        // A dash on its own ends any name: "tell it - add a health check".
        // So does a NAME_ENDS word.
        if is_dash(t) || NAME_ENDS.contains(&word.as_str()) {
            break;
        }
        // A SOFT_NAME_ENDS word ends a name that already says something:
        // a content word, a session word ("ask the agent about …"), or a
        // bare pronoun ("tell this one that …"). Only stop words ("the
        // one") read on: "the one about the login test".
        if !name.is_empty() && SOFT_NAME_ENDS.contains(&word.as_str()) {
            let said = name.join(" ");
            if !content_words(&said).is_empty()
                || name.iter().any(|w| is_session_word(&norm(w)))
                || bare_pronoun(&said)
            {
                break;
            }
        }
        name.push(t);
        // A `,` `:` or `;` ends any name: "tell the agent: …", "tell it, …",
        // save a list's comma ("stop login, checkout and webhooks"): that
        // name reads on, and asks.
        if t.ends_with([',', ':', ';']) {
            if t.ends_with(',') && lists_on(&name.join(" "), &rest[i + 1..]) {
                list = true;
                continue;
            }
            break;
        }
    }
    Some(VerbPhrase {
        verb,
        name: name.join(" "),
        lead,
        list,
    })
}

/// Whether the words after a name's comma go on with a list: `and` / `or`
/// next, or one word then `and` / `or` or another comma ("login, checkout
/// and webhooks", "pairing, login, checkout"), or, after a `named` item
/// that says something, one last word that does too ("login, checkout";
/// "it, rebase" is an instruction).
fn lists_on(named: &str, after: &[&str]) -> bool {
    let joins = |t: &str| matches!(norm(t).as_str(), "and" | "or");
    match after {
        [next, ..] if joins(next) => true,
        [item, then, ..] => {
            !content_words(item).is_empty()
                && (joins(then) || (item.ends_with(',') && content_words(then).len() == 1))
        }
        [item] => {
            item.ends_with(',')
                || (!content_words(named).is_empty() && !content_words(item).is_empty())
        }
        [] => false,
    }
}

/// Whether `token` is a dash on its own: `-`, `--`, `–`, `—`.
fn is_dash(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| matches!(c, '-' | '\u{2013}' | '\u{2014}'))
}

/// Whether `phrase` is a bare pronoun: "it", "this", "that", "them",
/// "this one", "that one", with any politeness ("it now", "with it").
fn bare_pronoun(phrase: &str) -> bool {
    let w: Vec<String> = phrase
        .split_whitespace()
        .map(norm)
        .filter(|w| !w.is_empty() && !FILLER.contains(&w.as_str()))
        .collect();
    match w.as_slice() {
        [p] => PRONOUNS.contains(&p.as_str()),
        [p, one] => (p == "this" || p == "that") && one == "one",
        _ => false,
    }
}

/// Whether a stop's words name every session: "everything", "all of them".
fn names_all(phrase: &str) -> bool {
    let w = content_words(phrase);
    !w.is_empty()
        && w.iter()
            .all(|w| ["all", "everything", "every", "everyone", "them"].contains(&w.as_str()))
        && w.iter().any(|w| w != "them")
}

/// Whether a chat's sentence asks for work: not thanks, a greeting alone,
/// or a question. With a project `named`, only [`ANSWERS`] open work
/// among the acknowledgements ("no, use cents in shop" is rule 3's;
/// "thanks, it's fine on shop now" and "what's failing in shop?" the
/// assistant's).
fn is_work(sentence: &str, named: bool) -> bool {
    let tokens: Vec<String> = sentence
        .split_whitespace()
        .map(norm)
        .filter(|t| !t.is_empty())
        .collect();
    let skip = [
        "please", "pls", "hey", "hi", "hello", "can", "could", "would", "will", "you", "just",
        "ok", "okay",
    ];
    let first = tokens.iter().find(|t| !skip.contains(&t.as_str()));
    match first {
        None => false,
        Some(t) if QUESTIONS.contains(&t.as_str()) => false,
        Some(t) if named && ANSWERS.contains(&t.as_str()) => true,
        Some(t) => !NOT_WORK.contains(&t.as_str()),
    }
}

/// The projects `sentence` names, each with the byte range of its phrase
/// for the title (`in`/`on`/`for` [`the`] *name* [`repo`|`project`], or
/// *name* `repo`|`project`), in the order named. A name with neither
/// names nothing: "fix the shop cart" is not the shop project.
fn named_projects(
    sentence: &str,
    projects: &[String],
) -> Vec<(String, Option<std::ops::Range<usize>>)> {
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut start = None;
    for (i, c) in sentence
        .char_indices()
        .chain(std::iter::once((sentence.len(), ' ')))
    {
        match (start, in_word(c) && i < sentence.len()) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                tokens.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    // Each word without the `-_.'` at its edges: "gruntas." is gruntas.
    let tokens: Vec<(usize, usize)> = tokens
        .into_iter()
        .map(|(s, e)| {
            let w = &sentence[s..e];
            let lead = w.len() - w.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
            let trail = w.len() - w.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
            (s + lead, (e - trail).max(s + lead))
        })
        .filter(|(s, e)| s < e)
        .collect();
    let word = |i: usize| sentence[tokens[i].0..tokens[i].1].to_lowercase();
    let mut out: Vec<(String, Option<std::ops::Range<usize>>)> = Vec::new();
    for i in 0..tokens.len() {
        let Some(p) = projects.iter().find(|p| p.to_lowercase() == word(i)) else {
            continue;
        };
        let mut from = i;
        if from > 0 && word(from - 1) == "the" {
            from -= 1;
        }
        let lead = from > 0 && ["in", "on", "for"].contains(&word(from - 1).as_str());
        let tail = i + 1 < tokens.len()
            && ["repo", "repository", "project"].contains(&word(i + 1).as_str());
        if !lead && !tail {
            continue;
        }
        let a = if lead {
            tokens[from - 1].0
        } else {
            tokens[from].0
        };
        let b = if tail { tokens[i + 1].1 } else { tokens[i].1 };
        if !out.iter().any(|(q, _)| q == p) {
            out.push((p.clone(), Some(a..b)));
        }
    }
    out
}

/// The project whose trusted clone holds `folder` (rule 5), the deepest
/// when clones nest. A folder with `.` or `..` in it, or not absolute,
/// names none: it is the sender's to choose.
fn folder_project(folder: &str, projects: &[Project]) -> Option<String> {
    let f = Path::new(folder);
    if !f.is_absolute()
        || f.components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    projects
        .iter()
        .flat_map(|p| p.clones.iter().map(move |c| (p, Path::new(c))))
        .filter(|(_, c)| {
            c.is_absolute()
                && !c
                    .components()
                    .any(|x| matches!(x, Component::ParentDir | Component::CurDir))
                && f.starts_with(c)
        })
        .max_by_key(|(_, c)| c.components().count())
        .map(|(p, _)| p.name.clone())
}

/// A session's state as a pick-one says it.
fn state_words(s: SessionState) -> &'static str {
    match s {
        SessionState::Running | SessionState::Unknown => "running",
        SessionState::Waiting => "needs you",
        SessionState::Idle => "ready",
        SessionState::Failed => "failed",
        SessionState::Ended => "stopped",
        SessionState::Queued => "queued",
        SessionState::Cloning => "cloning",
    }
}

/// An age as a pick-one says it: "4 min", "2 h", "3 d".
fn age(secs: u64) -> String {
    match secs {
        s if s < 3600 => format!("{} min", (s / 60).max(1)),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 2's (sentence, verb, name) cases.
    const VERB_PHRASES: [(&str, &str, &str); 23] = [
        (
            "stop login, checkout and webhooks",
            "stop",
            "login, checkout and webhooks",
        ),
        ("stop the checkout one", "stop", "the checkout one"),
        (
            "tell the pairing task to use the new socket",
            "tell",
            "the pairing task",
        ),
        (
            "please ask the webhooks one whether it retried",
            "ask",
            "the webhooks one",
        ),
        (
            "message the dark mode one: try again",
            "message",
            "the dark mode one:",
        ),
        (
            "continue with the login one",
            "continue",
            "with the login one",
        ),
        ("tell it to rebase", "tell", "it"),
        ("ask it whether it retried", "ask", "it"),
        (
            "stop the one about the login test",
            "stop",
            "the one about the login test",
        ),
        (
            "stop the one that keeps failing",
            "stop",
            "the one that keeps failing",
        ),
        ("tell the agent to add a health check", "tell", "the agent"),
        ("tell this one to rebase", "tell", "this one"),
        ("tell them to wait", "tell", "them"),
        // Round 4: a session word stops at a soft end; `,` `:` `;` end any
        // name.
        ("ask the agent about the health check", "ask", "the agent"),
        ("tell the agent: add a health check", "tell", "the agent:"),
        ("tell it, add a health check", "tell", "it,"),
        // The sweep: a bare "this one" stops at a soft end, a dash ends a
        // name, and a leading `to` / `if` / `about` is the instruction's.
        ("ask this one about the health check", "ask", "this one"),
        ("tell the agent - add a health check", "tell", "the agent"),
        ("continue to fix the login test", "continue", ""),
        ("ask if the login test passes", "ask", ""),
        ("ask about the health check", "ask", ""),
        (
            "tell that one that the login test passes",
            "tell",
            "that one",
        ),
        ("fix it", "", ""),
    ];

    #[test]
    fn rule_2_reads_the_verb_and_the_name_after_it() {
        rule_2_leading_ends();
        rule_2_lists();
        for (s, verb, name) in VERB_PHRASES {
            let want = (!verb.is_empty()).then(|| (verb.to_string(), name.to_string()));
            assert_eq!(verb_phrase(s).map(|v| (v.verb, v.name)), want, "{s:?}");
        }
        rule_2_pronouns_and_all();
    }

    /// A leading end or dash empties the name and keeps the rest.
    fn rule_2_leading_ends() {
        let lead = |s: &str| verb_phrase(s).and_then(|v| v.lead);
        assert_eq!(
            lead("continue to fix the login test").as_deref(),
            Some("fix the login test")
        );
        assert_eq!(
            lead("continue - fix the login test").as_deref(),
            Some("fix the login test")
        );
        assert_eq!(
            lead("ask whether the login test passes").as_deref(),
            Some("the login test passes")
        );
        assert_eq!(lead("tell it to rebase"), None);
        assert_eq!(lead("tell the agent - rebase"), None);
    }

    /// A list's comma ends no name.
    fn rule_2_lists() {
        let list = |s: &str| verb_phrase(s).is_some_and(|v| v.list);
        assert!(list("stop login, checkout and webhooks"));
        assert!(list("tell pairing, login and checkout to rebase"));
        assert!(list("stop login, checkout, webhooks"));
        assert!(!list("tell it, add a health check"));
        assert!(!list("tell it, add tests and docs"));
        assert!(!list("stop 0190f3c2-0000-7000-8000-000000000004, now"));
    }

    fn rule_2_pronouns_and_all() {
        assert!(bare_pronoun("it") && bare_pronoun("this one") && bare_pronoun("with it"));
        assert!(!bare_pronoun("the one") && !bare_pronoun("the agent") && !bare_pronoun(""));
        assert!(
            names_all("everything")
                && names_all("all of them")
                && names_all("all sessions")
                && !names_all("them")
                && !names_all("the checkout one")
        );
    }

    #[test]
    fn a_project_is_named_by_a_phrase_never_a_bare_word() {
        let p = vec![
            "gruntas".to_string(),
            "shop".to_string(),
            "shop-api".to_string(),
            "docs".to_string(),
        ];
        let s = "add a status badge on the docs repo";
        assert_eq!(
            named_projects(s, &p),
            vec![("docs".to_string(), Some(19..35))]
        );
        assert_eq!(&s[19..35], "on the docs repo");
        assert_eq!(named_projects("fix it in gruntas.", &p)[0].0, "gruntas");
        assert!(named_projects("fix the shop cart", &p).is_empty());
        assert_eq!(
            named_projects("fix the bug in shop-api", &p)[0].0,
            "shop-api",
            "shop is not inside shop-api"
        );
    }

    #[test]
    fn the_folder_is_read_only_against_trusted_clones() {
        let p = vec![
            Project {
                name: "web".into(),
                clones: vec!["/home/p/src/web".into()],
            },
            Project {
                name: "nested".into(),
                clones: vec!["/home/p/src/web/nested".into()],
            },
        ];
        assert_eq!(
            folder_project("/home/p/src/web/app", &p).as_deref(),
            Some("web")
        );
        assert_eq!(
            folder_project("/home/p/src/web/nested/x", &p).as_deref(),
            Some("nested")
        );
        assert_eq!(folder_project("/home/p/src/web/../../etc", &p), None);
        assert_eq!(folder_project("/home/p/src/website", &p), None);
        assert_eq!(folder_project("src/web", &p), None);
    }

    #[test]
    fn a_chat_sentence_that_asks_no_work_is_the_assistants() {
        for s in [
            "thanks, that's all for today",
            "what's on today?",
            "how's the checkout one going?",
            "hi",
            "ok",
            "what\u{2019}s on today?",
            "how\u{2019}s it going?",
        ] {
            assert!(!is_work(s, false), "{s}");
        }
        for s in [
            "fix it",
            "can you fix the login test?",
            "hey, bump serde",
            "add a health check",
            "ok, fix the login test",
            "okay bump serde",
        ] {
            assert!(is_work(s, false), "{s}");
        }
        // A named project makes an acknowledgement's sentence work, never
        // a question.
        assert!(is_work("no, use cents in shop", true));
        assert!(is_work("ok, fix the login test in gruntas", true));
        assert!(!is_work("what's failing in shop?", true));
        assert!(!is_work("how\u{2019}s it going in shop?", true));
        for s in [
            "thanks, it's fine on shop now",
            "great, deployed on shop",
            "cheers, all good in gruntas",
        ] {
            assert!(!is_work(s, true), "{s}");
        }
        assert!(is_work("sure, bump serde in gruntas", true));
    }
}
