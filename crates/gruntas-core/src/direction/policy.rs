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
//! 2. the project is opted in on this machine (`gruntas trust --chat`,
//!    kept on the machine, never in the repo: `opted_in`);
//! 3. the person has started fewer than `failure::CHAT_STARTS_A_DAY` from a
//!    chat today, counted here, on the machine that runs the work
//!    (`ChatStarts`).
//!
//! It runs under `Profile::Chat`: the safe profile's rules only, never the
//! repo's allow profile. What else that profile means is held elsewhere:
//! the permission check (U04) applies it, the PR (U10) ends it and nothing
//! merges, and a permission prompt's Allow from a chat already takes Face
//! ID (the chat-first Telegram spec's D4, `sync::acts`), while a rule never
//! answers one (`sync::rules`).
//!
//! **Asking counts.** An allowed chat start is counted when the policy
//! answers it, not when the session starts: ask once per start, on the
//! machine that runs it, after any confirm (U03, U11). A pre-check, a
//! retry or a queued start asked again counts again, which fails closed.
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
    Refusal {
        code: NO_SANDBOX.into(),
        line: "This machine has no sandbox for sessions from a chat".into(),
        fix: Fix {
            label: "Start it at a terminal".into(),
            command: "gruntas sessions new".into(),
        },
    }
}

/// A session started from a chat, or in a turn a chat sent, starts no
/// further work (D13).
pub fn nested_start() -> Refusal {
    Refusal {
        code: NESTED_START.into(),
        line: "A session started from a chat can't start another".into(),
        fix: Fix {
            label: "Start it at a terminal".into(),
            command: "gruntas sessions new".into(),
        },
    }
}

/// The code of the refusal for a chat start this machine could not count
/// toward the cap: an uncounted start would slip past it.
pub const UNCOUNTED: &str = "uncounted";

/// The day's count of chat starts could not be read or kept here.
pub fn uncounted() -> Refusal {
    Refusal {
        code: UNCOUNTED.into(),
        line: "This machine can't count sessions from a chat today".into(),
        fix: Fix {
            label: "Start it at a terminal".into(),
            command: "gruntas sessions new".into(),
        },
    }
}

/// Whether a held session is chat-started for the policy's purposes: by
/// who started it, by the profile it runs under (a start held to a chat's
/// limits is one, whoever asked for it), or while it is in a chat turn.
pub fn chat_started(held: &HeldSession) -> bool {
    held.started_by.or_narrowest() == StartedBy::Chat
        || held.profile.or_narrowest() == Profile::Chat
        || held.chat_turn
}

/// The day's count of chat starts on this machine (D13's cap), kept by the
/// machine that runs the work.
pub trait ChatStarts: Send + Sync {
    /// Count one more chat start today, when fewer than `cap` were: `Ok`
    /// when counted; else the refusal, `failure::at_cap` when the cap is
    /// reached, or why the count could not be kept (the start is refused:
    /// an uncounted start would slip past the cap).
    /// Called once per allowed chat start, as the policy answers it.
    fn take(&self, cap: usize) -> Result<(), Refusal>;
}

/// This machine's held session by its id.
pub type Lookup<'a> = Box<dyn Fn(&str) -> Option<HeldSession> + Send + Sync + 'a>;

/// The start policy over this machine's settings.
pub struct Policy<'a> {
    /// This machine's held session by its id (its own store, never another
    /// machine's).
    pub held: Lookup<'a>,
    /// Whether the project, by its name, is opted in to chat starts on this
    /// machine.
    pub opted_in: Box<dyn Fn(&str) -> bool + Send + Sync + 'a>,
    /// Whether this machine has an OS sandbox that works.
    pub sandboxed: bool,
    pub starts: Box<dyn ChatStarts + 'a>,
}

impl Policy<'_> {
    /// Whether the ask is held to a chat's limits, or refused as a nested
    /// start.
    fn chat(&self, ask: &PolicyAsk) -> Result<bool, Refusal> {
        let derived = Request {
            origin: ask.origin.clone(),
            ..Request::new("", ask.entrance.or_narrowest())
        }
        .started_by();
        // A chat origin is a chat's, whatever entrance it came with.
        let mut chat = derived == StartedBy::Chat
            || matches!(
                ask.entrance.or_narrowest(),
                Entrance::Chat | Entrance::Assistant
            )
            || matches!(ask.origin, Some(Origin::Chat { .. } | Origin::Unknown));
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
}

impl StartPolicy for Policy<'_> {
    fn may(&self, ask: &PolicyAsk) -> PolicyAnswer {
        let chat = match self.chat(ask) {
            Ok(c) => c,
            Err(r) => return PolicyAnswer::Refuse(r),
        };
        match ask.turn {
            Turn::Turn => {
                let held = ask.session.as_deref().and_then(|s| (self.held)(s));
                if chat
                    || held.as_ref().is_some_and(chat_started)
                    || (held.is_none() && ask.started_by.or_narrowest() == StartedBy::Chat)
                {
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
                if !(self.opted_in)(&ask.project) {
                    return PolicyAnswer::Refuse(failure::not_opted_in(&ask.project));
                }
                match self.starts.take(failure::CHAT_STARTS_A_DAY) {
                    Ok(()) => PolicyAnswer::Allow(Profile::Chat),
                    Err(r) => PolicyAnswer::Refuse(r),
                }
            }
            Turn::Start => PolicyAnswer::Allow(Profile::SafeAllow),
        }
    }
}

/// A day's count held in memory: what a test, or a caller that keeps the
/// count itself, hands the policy.
#[derive(Debug, Default)]
pub struct Counted(pub std::sync::Mutex<usize>);

impl ChatStarts for Counted {
    fn take(&self, cap: usize) -> Result<(), Refusal> {
        let mut n = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if *n >= cap {
            return Err(failure::at_cap(cap, ""));
        }
        *n += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::Harness;
    use crate::direction::fake::{self, FakeHeld, OTHER, SESSION};
    use crate::direction::hooks::HeldSessions;

    fn policy<'a>(opted_in: bool, sandboxed: bool, today: usize, held: &'a FakeHeld) -> Policy<'a> {
        Policy {
            held: Box::new(|s| held.get(s)),
            opted_in: Box::new(move |_| opted_in),
            sandboxed,
            starts: Box::new(Counted(std::sync::Mutex::new(today))),
        }
    }

    struct Shared<'a>(&'a Counted);

    impl ChatStarts for Shared<'_> {
        fn take(&self, cap: usize) -> Result<(), Refusal> {
            self.0.take(cap)
        }
    }

    fn ask(
        turn: Turn,
        entrance: Entrance,
        started_by: StartedBy,
        origin: Option<Origin>,
        session: Option<&str>,
    ) -> PolicyAsk {
        PolicyAsk {
            turn,
            project: "gruntas".into(),
            entrance,
            started_by,
            harness: Harness::Claude,
            session: session.map(String::from),
            origin,
            from_here: true,
        }
    }

    /// D13: a chat start on a machine with no OS sandbox (a Mac) is
    /// refused with the line, and never counted.
    #[test]
    fn d13_a_chat_start_with_no_sandbox_is_refused_with_the_line() {
        let none = FakeHeld::default();
        let count = Counted::default();
        let p = Policy {
            starts: Box::new(Shared(&count)),
            ..policy(true, false, 0, &none)
        };
        let a = ask(Turn::Start, Entrance::Chat, StartedBy::Chat, None, None);
        assert_eq!(p.may(&a), PolicyAnswer::Refuse(no_sandbox()));
        assert_eq!(*count.0.lock().unwrap(), 0, "not counted");
        // Not opted in either: the sandbox is said first, since opting in can't fix it.
        assert_eq!(
            policy(false, false, 0, &none).may(&a),
            PolicyAnswer::Refuse(no_sandbox())
        );
        // A terminal start there is not a chat's, and runs.
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Terminal,
                StartedBy::Terminal,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::SafeAllow)
        );
    }

    /// D13: the 21st chat start of the day is refused; the first 20 run.
    #[test]
    fn d13_the_21st_chat_start_of_the_day_is_refused() {
        let none = FakeHeld::default();
        let p = policy(true, true, 0, &none);
        let a = ask(
            Turn::Start,
            Entrance::Assistant,
            StartedBy::Chat,
            None,
            None,
        );
        for i in 0..failure::CHAT_STARTS_A_DAY {
            assert_eq!(
                p.may(&a),
                PolicyAnswer::Allow(Profile::Chat),
                "start {}",
                i + 1
            );
        }
        let PolicyAnswer::Refuse(r) = p.may(&a) else {
            panic!("the 21st runs")
        };
        assert_eq!(r.failure(), Some(failure::Failure::AtCap));
        assert_eq!(r.fix.command, "gruntas sessions new", "no sentence to echo");
        // A start at a terminal is never counted, nor refused by the cap.
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Terminal,
                StartedBy::Terminal,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::SafeAllow)
        );
    }

    /// D13: a chat's message to a session started at a terminal (Go ahead
    /// or not) runs that turn under a chat's limits; the person's own turn
    /// keeps the session's profile.
    #[test]
    fn d13_a_chat_turn_on_a_terminal_started_session_runs_under_the_limits() {
        let store = FakeHeld::with(vec![HeldSession {
            session: OTHER.into(),
            started_by: StartedBy::Terminal,
            profile: Profile::SafeAllow,
            entrance: Entrance::Terminal,
            origin: None,
            ..fake::held_session()
        }]);
        let p = policy(false, true, failure::CHAT_STARTS_A_DAY, &store);
        let chat = Some(Origin::Chat {
            chat: "telegram".into(),
            message: 7,
        });
        for e in [Entrance::Chat, Entrance::Assistant, Entrance::Unknown] {
            assert_eq!(
                p.may(&ask(
                    Turn::Turn,
                    e,
                    StartedBy::Terminal,
                    chat.clone(),
                    Some(OTHER)
                )),
                PolicyAnswer::Allow(Profile::Chat),
                "{e:?}: no opt-in and no cap for a turn, but the chat profile"
            );
        }
        assert_eq!(
            p.may(&ask(
                Turn::Turn,
                Entrance::Terminal,
                StartedBy::Terminal,
                None,
                Some(OTHER)
            )),
            PolicyAnswer::Allow(Profile::SafeAllow),
            "the person's own turn keeps its profile"
        );
        // An MCP message with no origin is a chat's.
        assert_eq!(
            p.may(&ask(
                Turn::Turn,
                Entrance::Mcp,
                StartedBy::Terminal,
                None,
                Some(OTHER)
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
        // On a machine with no sandbox, a chat turn is refused.
        let mac = policy(true, false, 0, &store);
        assert_eq!(
            mac.may(&ask(
                Turn::Turn,
                Entrance::Chat,
                StartedBy::Terminal,
                chat,
                Some(OTHER)
            )),
            PolicyAnswer::Refuse(no_sandbox())
        );
        // A message from inside a chat-started session is a chat's turn.
        let both = FakeHeld::with(vec![
            fake::held_session(),
            HeldSession {
                session: OTHER.into(),
                started_by: StartedBy::Terminal,
                profile: Profile::SafeAllow,
                ..fake::held_session()
            },
        ]);
        let p = policy(true, true, 0, &both);
        assert_eq!(
            p.may(&ask(
                Turn::Turn,
                Entrance::Mcp,
                StartedBy::Terminal,
                Some(Origin::Session {
                    session: SESSION.into()
                }),
                Some(OTHER)
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
        // A turn of a chat-started session is always under a chat's limits.
        assert_eq!(
            p.may(&ask(
                Turn::Turn,
                Entrance::Terminal,
                StartedBy::Chat,
                None,
                Some(SESSION)
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
    }

    /// D4, D13: a chat start gets the safe profile without the repo's
    /// allow rules; any other start gets both.
    #[test]
    fn d13_a_chat_start_gets_the_safe_profile_without_the_allow_rules() {
        let none = FakeHeld::default();
        let p = policy(true, true, 0, &none);
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Chat,
                StartedBy::Chat,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Terminal,
                StartedBy::Terminal,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::SafeAllow)
        );
        // A start path that says a chat's start is the terminal's is not
        // believed over its entrance.
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Chat,
                StartedBy::Terminal,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Unknown,
                StartedBy::Unknown,
                None,
                None
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
        // A chat origin behind the terminal's entrance is still a chat's.
        let chat = Some(Origin::Chat {
            chat: "telegram".into(),
            message: 7,
        });
        assert_eq!(
            p.may(&ask(
                Turn::Start,
                Entrance::Terminal,
                StartedBy::Terminal,
                chat,
                None
            )),
            PolicyAnswer::Allow(Profile::Chat)
        );
    }
}
