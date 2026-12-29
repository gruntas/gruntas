//! The start policy (U08, D13: nothing unsigned widens): may a start or a
//! turn run on this machine, and under which profile. The start path (U03)
//! asks it before every start and every turn (`hooks::StartPolicy`).
//!
//! **Who asks** is read as the narrowest of what the start path said
//! (`PolicyAsk::started_by`) and what the entrance and origin say
//! (`Request::started_by`): an unknown entrance, a chat, the assistant,
//! and an MCP call not from inside a session are all a chat.
//!
//! **A chat start** runs only when all of these hold, else it is refused
//! with one line and one fix (D18):
//!
//! 1. this machine has an OS sandbox (Linux today: `sandboxed`), first,
//!    so a Mac is never sent to an opt-in that could not help;
//! 2. the project is authorized on this machine (`gruntas trust --chat`,
//!    kept on the machine, never in the repo: `opted_in`), within the last
//!    `failure::OPT_IN_DAYS` days: past them the start is refused with the
//!    command that renews it (`OptIn::Expired`);
//! 3. this machine started fewer from a chat today than its limit
//!    (`failure::CHAT_STARTS_A_DAY`, unless its person set another at a
//!    terminal there), counted here, on the machine that runs the work
//!    (`ChatStarts`).
//!
//! It runs under `Profile::Chat`: never the repo's allow profile. In a
//! sandbox that hides all but its project it runs any command, on a harness
//! that can be held to one, for as long as the authorization stands; else
//! the safe profile's rules only (the harness's `confine`). What else that profile means is held elsewhere:
//! the permission check (U04) applies it, the PR (U10) ends it and nothing
//! merges, and a permission prompt's Allow from a chat already takes Face
//! ID (the chat-first Telegram spec's D4, `sync::acts`), while a rule never
//! answers one (`sync::rules`).
//!
//! **Taking counts, asking doesn't.** `may` judges a start and counts
//! nothing, so a pre-check is free. `take` judges it and counts it, before
//! anything of it is held, on the machine that runs it, after any confirm
//! (U03, U11); one that can't be counted is refused. A start that then ran
//! nothing is given back (`came_to_nothing`): the same start (its chat
//! message, in the same project) asked again that day is not counted again.
//! What is given back is for that start only and is used once, so no more
//! sessions run than were counted, however often a message is sent again.
//! A start with no chat message to know it by is counted each time.
//!
//! **A chat turn** (a chat's message to a session not started from one)
//! runs under the same limits (D13): `Profile::Chat`, and only on a machine
//! with an OS sandbox. It needs no opt-in and is not counted: the session
//! is already running, started by someone who was not a chat.
//!
//! **What `Allow(Profile::Chat)` obliges.** The policy judges the machine,
//! not the process: for a start or a turn it answers `Allow(Profile::Chat)`,
//! the start path (U03) runs that start or turn inside the OS sandbox,
//! under the chat profile, or refuses it (`no_sandbox`). A session running
//! unsandboxed (started at a terminal with no `--sandbox`) takes a chat
//! turn only once it is confined, never as it is.
//!
//! **No nested start.** A start whose origin is a session this machine
//! holds as chat-started (`chat_started`) is refused, wherever it came
//! from (layer 2 of `hooks::StartPolicy`). An origin session it does not
//! hold, asked from this machine's own daemon, was vouched for by no one,
//! and is held to a chat's limits; asked by another machine's `direct`, the
//! sending daemon vouched for it (layer 1 there).
//!
//! Anything else (a person at a terminal, an agent inside a session not
//! started from a chat) gets the safe profile and the repo's allow profile
//! (D4: in both dial modes).

use super::failure::{self, Fix, Refusal};
use super::hooks::{HeldSession, PolicyAnswer, PolicyAsk, Profile, StartPolicy, StartedBy, Turn};
use super::{Entrance, Origin, Request};
use serde::{Deserialize, Serialize};

/// The code of the refusal for a machine with no OS sandbox (D13). Not one
/// of `failure::Failure`'s: a refusal's code is open, and an older side
/// still shows its line and fix.
pub const NO_SANDBOX: &str = "no_sandbox";

/// The code of the refusal for a start from inside a session started from
/// a chat (D13).
pub const NESTED_START: &str = "nested_start";

/// This machine has no OS sandbox, so it runs no session from a chat: the
/// one fix is to start it at a terminal, which no chat limit holds.
pub fn no_sandbox() -> Refusal {
    Refusal { code: NO_SANDBOX.into(), line: "This machine has no sandbox for sessions from a chat".into(), fix: Fix { label: "Start it at a terminal".into(), command: "gruntas sessions new".into() } }
}

/// A session started from a chat, or in a turn a chat sent, starts no
/// further work (D13).
pub fn nested_start() -> Refusal {
    Refusal { code: NESTED_START.into(), line: "A session started from a chat can't start another".into(), fix: Fix { label: "Start it at a terminal".into(), command: "gruntas sessions new".into() } }
}

/// The code of the refusal for a chat start this machine could not count
/// toward the cap: an uncounted start would slip past it.
pub const UNCOUNTED: &str = "uncounted";

/// The day's count of chat starts could not be read or kept here.
pub fn uncounted() -> Refusal {
    Refusal { code: UNCOUNTED.into(), line: "This machine can't count sessions from a chat today".into(), fix: Fix { label: "Start it at a terminal".into(), command: "gruntas sessions new".into() } }
}

/// Whether a held session is chat-started for the policy's purposes: by
/// who started it, by the profile it runs under (a start held to a chat's
/// limits is one, whoever asked for it), or while it is in a chat turn.
pub fn chat_started(held: &HeldSession) -> bool {
    held.started_by.or_narrowest() == StartedBy::Chat || held.profile.or_narrowest() == Profile::Chat || held.chat_turn
}

/// The machine's limit on chat starts could not be read, so none is taken:
/// a limit guessed could be higher than the one its person set. `command`
/// sets it again.
pub fn no_limit(command: &str) -> Refusal {
    Refusal { code: UNCOUNTED.into(), line: "This machine's limit on sessions from a chat can't be read".into(), fix: Fix { label: "At a terminal there, run".into(), command: command.into() } }
}

/// The day's count of chat starts on this machine, and its limit (D13's
/// cap), kept by the machine that runs the work. `start` names the start
/// (`start_key`), when it can be known again.
pub trait ChatStarts: Send + Sync {
    /// Whether `take` would answer `Ok` now; counts nothing.
    fn room(&self, start: Option<&str>) -> Result<(), Refusal>;
    /// Count one more chat start today, when fewer than the limit were:
    /// `Ok` when counted, or when `start` was already and came to nothing;
    /// else the refusal, `failure::at_cap` when the limit is reached, or
    /// why the count could not be kept (the start is refused: an uncounted
    /// start would slip past the limit).
    fn take(&self, start: Option<&str>) -> Result<(), Refusal>;
    /// `start`, taken, ran nothing: asked again today, it is not counted
    /// again, once. One that can't be written stays counted.
    fn came_to_nothing(&self, start: &str);
}

/// A day's chat starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub count: usize,
    /// The starts counted today that may be running, by `start_key`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    began: Vec<String>,
    /// Those counted today that came to nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    nothing: Vec<String>,
}

impl Tally {
    /// `count` starts taken, none known by name.
    pub fn of(count: usize) -> Tally {
        Tally { count, ..Tally::default() }
    }

    /// `start` counted, under `cap`: `ChatStarts::take`.
    pub fn take(&mut self, cap: usize, start: Option<&str>) -> Result<(), Refusal> {
        let again = start.and_then(|s| self.nothing.iter().position(|n| n == s));
        // Counted already: it has its place, unless the limit is lower now.
        if self.count >= cap && (again.is_none() || self.count > cap) {
            return Err(failure::at_cap(cap, ""));
        }
        match again {
            Some(i) => drop(self.nothing.remove(i)),
            None => self.count += 1,
        }
        self.began.extend(start.map(String::from));
        Ok(())
    }

    /// `ChatStarts::came_to_nothing`: whether it was counted today. One of
    /// the day before is not: today's count never had it.
    pub fn came_to_nothing(&mut self, start: &str) -> bool {
        let Some(i) = self.began.iter().position(|n| n == start) else { return false };
        self.nothing.push(self.began.remove(i));
        true
    }
}

/// What a chat start is known by when it is asked again: the chat message
/// it came in, and its project. None for one from no chat message.
fn start_key(ask: &PolicyAsk) -> Option<String> {
    match &ask.origin {
        Some(Origin::Chat { chat, message }) => Some(format!("{chat} {message} {}", ask.project)),
        _ => None,
    }
}

/// Whether a project takes sessions from a chat on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptIn {
    /// Never authorized here, or taken back.
    No,
    /// Authorized more than `failure::OPT_IN_DAYS` days ago, or by a record
    /// that does not say when.
    Expired,
    Yes,
}

/// This machine's held session by its id.
pub type Lookup<'a> = Box<dyn Fn(&str) -> Option<HeldSession> + Send + Sync + 'a>;

/// The start policy over this machine's settings.
pub struct Policy<'a> {
    /// This machine's held session by its id (its own store, never another
    /// machine's).
    pub held: Lookup<'a>,
    /// Whether the project, by its name, is authorized for chat starts on
    /// this machine now.
    pub opted_in: Box<dyn Fn(&str) -> OptIn + Send + Sync + 'a>,
    /// Whether this machine has an OS sandbox that works.
    pub sandboxed: bool,
    pub starts: Box<dyn ChatStarts + 'a>,
}

impl Policy<'_> {
    /// Whether the ask is held to a chat's limits, or refused as a nested
    /// start.
    fn chat(&self, ask: &PolicyAsk) -> Result<bool, Refusal> {
        let derived = Request { origin: ask.origin.clone(), ..Request::new("", ask.entrance.or_narrowest()) }.started_by();
        // A chat origin is a chat's, whatever entrance it came with.
        let mut chat = derived == StartedBy::Chat || matches!(ask.entrance.or_narrowest(), Entrance::Chat | Entrance::Assistant) || matches!(ask.origin, Some(Origin::Chat { .. } | Origin::Unknown));
        // For a start, `started_by` is the asker's; for a turn, the
        // session's, which says nothing of who sent the message.
        if ask.turn == Turn::Start {
            chat |= ask.started_by.or_narrowest() == StartedBy::Chat;
        }
        if let Some(Origin::Session { session }) = &ask.origin {
            match (self.held)(session) {
                Some(h) if chat_started(&h) => {
                    if ask.turn == Turn::Start {
                        return Err(nested_start());
                    }
                    chat = true;
                }
                Some(_) => {}
                None => chat |= ask.from_here,
            }
        }
        Ok(chat)
    }

    /// `ask` judged, `count` asked of the day's count for a chat start
    /// that passed everything else.
    fn judge(&self, ask: &PolicyAsk, count: impl FnOnce(&dyn ChatStarts, Option<&str>) -> Result<(), Refusal>) -> PolicyAnswer {
        let chat = match self.chat(ask) {
            Ok(c) => c,
            Err(r) => return PolicyAnswer::Refuse(r),
        };
        match ask.turn {
            Turn::Turn => {
                let held = ask.session.as_deref().and_then(|s| (self.held)(s));
                if chat || held.as_ref().is_some_and(chat_started) || (held.is_none() && ask.started_by.or_narrowest() == StartedBy::Chat) {
                    if !self.sandboxed {
                        return PolicyAnswer::Refuse(no_sandbox());
                    }
                    return PolicyAnswer::Allow(Profile::Chat);
                }
                // A turn keeps the profile its session started under
                // (R-DIR-8); one not held here gets no more than the safe
                // profile.
                PolicyAnswer::Allow(held.map_or(Profile::Safe, |h| h.profile.or_narrowest()))
            }
            Turn::Start if chat => {
                if !self.sandboxed {
                    return PolicyAnswer::Refuse(no_sandbox());
                }
                match (self.opted_in)(&ask.project) {
                    OptIn::Yes => {}
                    OptIn::No => return PolicyAnswer::Refuse(failure::not_opted_in(&ask.project)),
                    OptIn::Expired => return PolicyAnswer::Refuse(failure::opt_in_expired(&ask.project)),
                }
                match count(&*self.starts, start_key(ask).as_deref()) {
                    Ok(()) => PolicyAnswer::Allow(Profile::Chat),
                    Err(r) => PolicyAnswer::Refuse(r),
                }
            }
            Turn::Start => PolicyAnswer::Allow(Profile::SafeAllow),
        }
    }
}

impl StartPolicy for Policy<'_> {
    fn may(&self, ask: &PolicyAsk) -> PolicyAnswer {
        self.judge(ask, |starts, start| starts.room(start))
    }

    fn take(&self, ask: &PolicyAsk) -> PolicyAnswer {
        self.judge(ask, |starts, start| starts.take(start))
    }

    fn came_to_nothing(&self, ask: &PolicyAsk) {
        if let Some(start) = start_key(ask) {
            self.starts.came_to_nothing(&start);
        }
    }
}

/// A day's count held in memory, under the default limit: what a test, or
/// a caller that keeps the count itself, hands the policy.
#[derive(Debug, Default)]
pub struct Counted(std::sync::Mutex<Tally>);

impl Counted {
    /// With `count` starts taken today already.
    pub fn of(count: usize) -> Counted {
        Counted(std::sync::Mutex::new(Tally::of(count)))
    }

    /// How many it counted.
    pub fn count(&self) -> usize {
        self.lock().count
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Tally> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl ChatStarts for Counted {
    fn room(&self, start: Option<&str>) -> Result<(), Refusal> {
        self.lock().clone().take(failure::CHAT_STARTS_A_DAY, start)
    }

    fn take(&self, start: Option<&str>) -> Result<(), Refusal> {
        self.lock().take(failure::CHAT_STARTS_A_DAY, start)
    }

    fn came_to_nothing(&self, start: &str) {
        self.lock().came_to_nothing(start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::fake::{self, FakeHeld, OTHER, SESSION};
    use crate::direction::hooks::HeldSessions;
    use crate::direction::Harness;

    fn policy<'a>(opted_in: bool, sandboxed: bool, today: usize, held: &'a FakeHeld) -> Policy<'a> {
        Policy { held: Box::new(|s| held.get(s)), opted_in: Box::new(move |_| if opted_in { OptIn::Yes } else { OptIn::No }), sandboxed, starts: Box::new(Counted::of(today)) }
    }

    struct Shared<'a>(&'a Counted);

    impl ChatStarts for Shared<'_> {
        fn room(&self, start: Option<&str>) -> Result<(), Refusal> {
            self.0.room(start)
        }
        fn take(&self, start: Option<&str>) -> Result<(), Refusal> {
            self.0.take(start)
        }
        fn came_to_nothing(&self, start: &str) {
            self.0.came_to_nothing(start)
        }
    }

    fn ask(turn: Turn, entrance: Entrance, started_by: StartedBy, origin: Option<Origin>, session: Option<&str>) -> PolicyAsk {
        PolicyAsk { turn, project: "gruntas".into(), entrance, started_by, harness: Harness::Claude, session: session.map(String::from), origin, from_here: true }
    }

    /// D13: a chat start on a machine with no OS sandbox (a Mac) is
    /// refused with the line, and never counted.
    #[test]
    fn d13_a_chat_start_with_no_sandbox_is_refused_with_the_line() {
        let none = FakeHeld::default();
        let count = Counted::default();
        let p = Policy { starts: Box::new(Shared(&count)), ..policy(true, false, 0, &none) };
        let a = ask(Turn::Start, Entrance::Chat, StartedBy::Chat, None, None);
        assert_eq!(p.take(&a), PolicyAnswer::Refuse(no_sandbox()));
        assert_eq!(count.count(), 0, "not counted");
        // Not opted in either: the sandbox is said first, since opting in can't fix it.
        assert_eq!(policy(false, false, 0, &none).may(&a), PolicyAnswer::Refuse(no_sandbox()));
        // A terminal start there is not a chat's, and runs.
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Terminal, StartedBy::Terminal, None, None)), PolicyAnswer::Allow(Profile::SafeAllow));
    }

    /// D13, OC14: 50 chat starts run in a day unless the person set another
    /// number; the 51st is refused, saying the number.
    #[test]
    fn d13_the_51st_chat_start_of_the_day_is_refused() {
        assert_eq!(failure::CHAT_STARTS_A_DAY, 50);
        let none = FakeHeld::default();
        let p = policy(true, true, 0, &none);
        let a = ask(Turn::Start, Entrance::Assistant, StartedBy::Chat, None, None);
        for i in 0..failure::CHAT_STARTS_A_DAY {
            assert_eq!(p.take(&a), PolicyAnswer::Allow(Profile::Chat), "start {}", i + 1);
        }
        let PolicyAnswer::Refuse(r) = p.take(&a) else { panic!("the 51st runs") };
        assert_eq!(r.failure(), Some(failure::Failure::AtCap));
        assert_eq!(r.line, "This machine's limit of 50 sessions a day from a chat is reached");
        assert_eq!(p.may(&a), PolicyAnswer::Refuse(r.clone()), "a look says so too");
        assert_eq!(r.fix.command, "gruntas sessions new", "no sentence to echo");
        // A start at a terminal is never counted, nor refused by the cap.
        assert_eq!(p.take(&ask(Turn::Start, Entrance::Terminal, StartedBy::Terminal, None, None)), PolicyAnswer::Allow(Profile::SafeAllow));
    }

    /// OC14: looking counts nothing; a start that ran nothing, asked again,
    /// is not counted twice, at the limit too. What it had is its own alone
    /// and is used once, so a message sent again and again runs no more
    /// sessions than are counted.
    #[test]
    fn oc14_the_same_start_is_counted_once_and_a_look_never() {
        let none = FakeHeld::default();
        let count = Counted::of(failure::CHAT_STARTS_A_DAY - 1);
        let p = Policy { starts: Box::new(Shared(&count)), ..policy(true, true, 0, &none) };
        let from = |message: i64| ask(Turn::Start, Entrance::Chat, StartedBy::Chat, Some(Origin::Chat { chat: "telegram".into(), message }), None);
        for _ in 0..3 {
            assert_eq!(p.may(&from(7)), PolicyAnswer::Allow(Profile::Chat));
        }
        assert_eq!(count.count(), failure::CHAT_STARTS_A_DAY - 1, "a look counts nothing");
        // Tried, and tried again, at the limit: one start.
        for _ in 0..3 {
            assert_eq!(p.take(&from(7)), PolicyAnswer::Allow(Profile::Chat));
            p.came_to_nothing(&from(7));
        }
        assert_eq!(count.count(), failure::CHAT_STARTS_A_DAY);
        let other = PolicyAsk { project: "shop".into(), ..from(7) };
        assert!(matches!(p.take(&from(8)), PolicyAnswer::Refuse(_)) && matches!(p.take(&other), PolicyAnswer::Refuse(_)), "no other start takes its place");
        assert_eq!(p.take(&from(7)), PolicyAnswer::Allow(Profile::Chat));
        assert!(matches!(p.take(&from(7)), PolicyAnswer::Refuse(_)), "it runs now: the same message runs no second one uncounted");
        // One known by no chat message, or never counted, gives nothing back.
        let count = Counted::default();
        let p = Policy { starts: Box::new(Shared(&count)), ..policy(true, true, 0, &none) };
        let unknown = ask(Turn::Start, Entrance::Mcp, StartedBy::Chat, None, None);
        p.came_to_nothing(&from(7));
        for a in [&unknown, &from(7)] {
            p.take(a);
            p.came_to_nothing(&unknown);
        }
        p.take(&unknown);
        assert_eq!(count.count(), 3);
    }

    /// OC14: under a limit lowered below what was counted, nothing more
    /// starts, one that came to nothing included.
    #[test]
    fn oc14_a_lowered_limit_holds_at_once() {
        let mut day = Tally::default();
        for s in ["a", "b", "c"] {
            day.take(3, Some(s)).unwrap();
        }
        assert!(day.came_to_nothing("a"));
        assert_eq!(day.take(2, Some("a")), Err(failure::at_cap(2, "")));
        assert_eq!(day.take(2, Some("d")), Err(failure::at_cap(2, "")));
        day.take(3, Some("a")).unwrap();
        assert_eq!((day.count, day.take(1, None).unwrap_err().line.as_str()), (3, "This machine's limit of 1 session a day from a chat is reached"));
    }

    /// D13: a chat's message to a session started at a terminal (Go ahead
    /// or not) runs that turn under a chat's limits; the person's own turn
    /// keeps the session's profile.
    #[test]
    fn d13_a_chat_turn_on_a_terminal_started_session_runs_under_the_limits() {
        let store = FakeHeld::with(vec![HeldSession { session: OTHER.into(), started_by: StartedBy::Terminal, profile: Profile::SafeAllow, entrance: Entrance::Terminal, origin: None, ..fake::held_session() }]);
        let p = policy(false, true, failure::CHAT_STARTS_A_DAY, &store);
        let chat = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
        for e in [Entrance::Chat, Entrance::Assistant, Entrance::Unknown] {
            assert_eq!(p.may(&ask(Turn::Turn, e, StartedBy::Terminal, chat.clone(), Some(OTHER))), PolicyAnswer::Allow(Profile::Chat), "{e:?}: no opt-in and no cap for a turn, but the chat profile");
        }
        assert_eq!(p.may(&ask(Turn::Turn, Entrance::Terminal, StartedBy::Terminal, None, Some(OTHER))), PolicyAnswer::Allow(Profile::SafeAllow), "the person's own turn keeps its profile");
        // An MCP message with no origin is a chat's.
        assert_eq!(p.may(&ask(Turn::Turn, Entrance::Mcp, StartedBy::Terminal, None, Some(OTHER))), PolicyAnswer::Allow(Profile::Chat));
        // On a machine with no sandbox, a chat turn is refused.
        let mac = policy(true, false, 0, &store);
        assert_eq!(mac.may(&ask(Turn::Turn, Entrance::Chat, StartedBy::Terminal, chat, Some(OTHER))), PolicyAnswer::Refuse(no_sandbox()));
        // A message from inside a chat-started session is a chat's turn.
        let both = FakeHeld::with(vec![fake::held_session(), HeldSession { session: OTHER.into(), started_by: StartedBy::Terminal, profile: Profile::SafeAllow, ..fake::held_session() }]);
        let p = policy(true, true, 0, &both);
        assert_eq!(p.may(&ask(Turn::Turn, Entrance::Mcp, StartedBy::Terminal, Some(Origin::Session { session: SESSION.into() }), Some(OTHER))), PolicyAnswer::Allow(Profile::Chat));
        // A turn of a chat-started session is always under a chat's limits.
        assert_eq!(p.may(&ask(Turn::Turn, Entrance::Terminal, StartedBy::Chat, None, Some(SESSION))), PolicyAnswer::Allow(Profile::Chat));
    }

    /// D13: an authorization that ran out refuses a chat start with one line
    /// and the one command that renews it, uncounted; a terminal's start and
    /// a turn of a session already running need none.
    #[test]
    fn d13_an_expired_authorization_refuses_a_chat_start_with_the_command_that_renews_it() {
        let store = FakeHeld::with(vec![fake::held_session()]);
        let count = Counted::default();
        let p = Policy { opted_in: Box::new(|_| OptIn::Expired), starts: Box::new(Shared(&count)), ..policy(true, true, 0, &store) };
        let PolicyAnswer::Refuse(r) = p.take(&ask(Turn::Start, Entrance::Chat, StartedBy::Chat, None, None)) else { panic!("an expired authorization starts") };
        assert_eq!(r, failure::opt_in_expired("gruntas"));
        assert_eq!((r.line.lines().count(), r.fix.command.as_str()), (1, failure::OPT_IN_COMMAND));
        assert_ne!(r.line, failure::not_opted_in("gruntas").line, "it says it ran out");
        assert_eq!(count.count(), 0, "not counted");
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Terminal, StartedBy::Terminal, None, None)), PolicyAnswer::Allow(Profile::SafeAllow));
        assert_eq!(p.may(&ask(Turn::Turn, Entrance::Chat, StartedBy::Chat, None, Some(SESSION))), PolicyAnswer::Allow(Profile::Chat), "a running session goes on, asking");
    }

    /// D4, D13: a chat start gets the safe profile without the repo's
    /// allow rules; any other start gets both.
    #[test]
    fn d13_a_chat_start_gets_the_safe_profile_without_the_allow_rules() {
        let none = FakeHeld::default();
        let p = policy(true, true, 0, &none);
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Chat, StartedBy::Chat, None, None)), PolicyAnswer::Allow(Profile::Chat));
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Terminal, StartedBy::Terminal, None, None)), PolicyAnswer::Allow(Profile::SafeAllow));
        // A start path that says a chat's start is the terminal's is not
        // believed over its entrance.
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Chat, StartedBy::Terminal, None, None)), PolicyAnswer::Allow(Profile::Chat));
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Unknown, StartedBy::Unknown, None, None)), PolicyAnswer::Allow(Profile::Chat));
        // A chat origin behind the terminal's entrance is still a chat's.
        let chat = Some(Origin::Chat { chat: "telegram".into(), message: 7 });
        assert_eq!(p.may(&ask(Turn::Start, Entrance::Terminal, StartedBy::Terminal, chat, None)), PolicyAnswer::Allow(Profile::Chat));
    }

}
