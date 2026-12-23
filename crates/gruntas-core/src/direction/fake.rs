//! Fakes of every Direction hook, for the tests of the units that build
//! on a hook before the unit that implements it lands. Never installed
//! outside a test.
//!
//! | Fake | Stands in for |
//! |---|---|
//! | [`FakeAction`] | the action (U11), for the entrances (U05, U06) |
//! | [`FakeRouter`] | routing (U02) |
//! | [`FakeNamer`] | naming (U02) |
//! | [`FakeStarter`] | starting (U03), for the action (U11) |
//! | [`FakeHeld`] | the held-session store (U03), for U02, U05, U06, U09, U10 |
//! | [`FakePolicy`] | the start policy (U08), for the start path (U03) |
//! | [`FakeHold`] | the question hold (U09), for the start path (U03) |
//! | [`FakePrOpener`] | the PR (U10), for the daemon and outcomes (U09) |
//! | [`FakeOutcomes`] | outcomes (U09), for the daemon |
//! | [`FakeCheck`] | the daemon's permission check, for the pi gate (U04, U07) |
//! | [`held_session`] | a held-session record |
//! | [`routing_announcement`] | a machine's announcement that it routes chats (U06, U12) |
//!
//! Each fake answers what it was built with, and keeps what it was asked
//! (`asked`, `held`, `reported`) for the test to read.

use super::failure::{self, Failure};
use super::hooks::*;
use super::pi_gate::{CallAsk, PermissionCheck, Verdict};
use super::{
    Act, AskKind, Asked, Choice, Decision, Entrance, Harness, Origin, Request, SessionRef,
    SessionState, StoppedAll, choice,
};
use std::sync::Mutex;

/// The session the fakes name.
pub const SESSION: &str = "0190f3c2-0000-7000-8000-00000000d101";
/// A second session, titled alike (the acceptance test's two checkouts).
pub const OTHER: &str = "0190f3c2-0000-7000-8000-00000000d102";

/// A started session, as the fakes name it.
pub fn session_ref() -> SessionRef {
    SessionRef {
        session: SESSION.into(),
        title: "Fix the login test".into(),
        project: "gruntas".into(),
        harness: Harness::Claude,
        machine: Some("studio".into()),
        state: SessionState::Running,
        act: Act::Message,
        message: None,
        notice: None,
        answered: None,
    }
}

pub fn started() -> Decision {
    Decision::Started(session_ref())
}

/// A start accepted and queued on `studio`, saying the catalog's line.
pub fn queued() -> Decision {
    Decision::Started(SessionRef {
        state: SessionState::Queued,
        notice: Some(failure::queued("studio")),
        ..session_ref()
    })
}

/// The sentence sent to the session as a message, with the message's id
/// (`[Not that one]` hands it back).
pub fn sent() -> Decision {
    Decision::Sent(SessionRef {
        message: Some(MESSAGE.into()),
        ..session_ref()
    })
}

/// The id `sent` gives its message.
pub const MESSAGE: &str = "m-0001";

/// The rules placed nothing: a chat's sentence for the assistant.
pub fn unplaced() -> Decision {
    Decision::Unplaced
}

/// The session stopped.
pub fn stopped() -> Decision {
    Decision::Sent(SessionRef {
        act: Act::Stop,
        ..session_ref()
    })
}

/// `[Not that one]`: the message `sent` carried, withdrawn.
pub fn withdrawn() -> Decision {
    Decision::Sent(SessionRef {
        act: Act::Withdraw,
        message: Some(MESSAGE.into()),
        ..session_ref()
    })
}

/// `stop --all`: one stopped, two of the person's own left running.
pub fn stopped_all() -> Decision {
    Decision::StoppedAll(StoppedAll {
        stopped: vec![session_ref()],
        left_running: 2,
        ..StoppedAll::default()
    })
}

/// A pick-one between two projects.
pub fn asked() -> Decision {
    Decision::Asked(Asked {
        kind: AskKind::Project,
        question: "Where?".into(),
        choices: vec![
            Choice {
                id: "gruntas".into(),
                label: "gruntas".into(),
                detail: None,
            },
            Choice {
                id: "cloud".into(),
                label: "cloud".into(),
                detail: None,
            },
        ],
    })
}

/// Ask first's yes/no before a start (D3).
pub fn confirm() -> Decision {
    Decision::Asked(Asked {
        kind: AskKind::ConfirmStart,
        question: "Start \"Fix the login test\" in gruntas?".into(),
        choices: vec![
            Choice {
                id: choice::YES.into(),
                label: "Yes".into(),
                detail: None,
            },
            Choice {
                id: choice::NO.into(),
                label: "No".into(),
                detail: None,
            },
        ],
    })
}

/// A pick-one between two sessions titled alike, told apart by project
/// and age.
pub fn pick_session() -> Decision {
    Decision::Asked(Asked {
        kind: AskKind::Session,
        question: "Which one?".into(),
        choices: vec![
            Choice {
                id: SESSION.into(),
                label: "Checkout totals are off".into(),
                detail: Some("shop · 2 h".into()),
            },
            Choice {
                id: OTHER.into(),
                label: "Checkout totals are off".into(),
                detail: Some("shop-api · 10 min".into()),
            },
        ],
    })
}

/// The catalog's example of `f`.
pub fn refused(f: Failure) -> Decision {
    Decision::Refused(failure::example(f))
}

/// The action, serving fixed decisions. Built with `returning`, it answers
/// that one decision. Built with `every_kind`, the sentence's last word
/// picks: `sent`, `stopped`, `all`, `asked`, `confirm`, `pick`, `queued`,
/// `refused` (`Failure::NoClone`), `unplaced`, `withdrawn`, else `started`.
pub struct FakeAction {
    fixed: Option<Decision>,
    /// Every request it was sent, in order.
    pub asked: Mutex<Vec<Request>>,
}

impl FakeAction {
    pub fn returning(decision: Decision) -> FakeAction {
        FakeAction {
            fixed: Some(decision),
            asked: Mutex::new(Vec::new()),
        }
    }

    pub fn every_kind() -> FakeAction {
        FakeAction {
            fixed: None,
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl Action for FakeAction {
    fn direct(&self, request: Request) -> Decision {
        let decision = self.fixed.clone().unwrap_or_else(|| {
            match request
                .sentence
                .split_whitespace()
                .last()
                .map(str::to_lowercase)
                .as_deref()
            {
                Some("sent") => sent(),
                Some("stopped") => stopped(),
                Some("all") => stopped_all(),
                Some("asked") => asked(),
                Some("confirm") => confirm(),
                Some("pick") => pick_session(),
                Some("queued") => queued(),
                Some("refused") => refused(Failure::NoClone),
                Some("unplaced") => unplaced(),
                Some("withdrawn") => withdrawn(),
                _ => started(),
            }
        });
        self.asked.lock().unwrap().push(request);
        decision
    }
}

/// Routing, answering `routed` to every request, and keeping each
/// decision it is told of (`acted`).
pub struct FakeRouter {
    pub routed: Routed,
    pub asked: Mutex<Vec<Request>>,
    pub acted: Mutex<Vec<(Request, Decision)>>,
}

impl FakeRouter {
    pub fn new(routed: Routed) -> FakeRouter {
        FakeRouter {
            routed,
            asked: Mutex::new(Vec::new()),
            acted: Mutex::new(Vec::new()),
        }
    }

    /// A new session in `project`, titled `title`.
    pub fn start(project: &str, title: &str) -> FakeRouter {
        FakeRouter::new(Routed::Route(Route::Start {
            project: project.into(),
            title: title.into(),
            harness: None,
        }))
    }
}

impl Router for FakeRouter {
    fn route(&self, request: &Request) -> Routed {
        self.asked.lock().unwrap().push(request.clone());
        self.routed.clone()
    }

    fn acted(&self, request: &Request, decision: &Decision) {
        self.acted
            .lock()
            .unwrap()
            .push((request.clone(), decision.clone()));
    }
}

/// Naming, answering `named` to any words.
pub struct FakeNamer {
    pub named: Named,
    pub asked: Mutex<Vec<String>>,
}

impl FakeNamer {
    pub fn new(named: Named) -> FakeNamer {
        FakeNamer {
            named,
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl Namer for FakeNamer {
    fn name(&self, words: &str) -> Named {
        self.asked.lock().unwrap().push(words.into());
        self.named.clone()
    }
}

/// Starting, answering `decision` to every route, keeping each request and
/// route it was handed.
pub struct FakeStarter {
    pub decision: Decision,
    pub asked: Mutex<Vec<(Request, Route)>>,
}

impl FakeStarter {
    pub fn new(decision: Decision) -> FakeStarter {
        FakeStarter {
            decision,
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl Starter for FakeStarter {
    fn start(&self, request: &Request, route: &Route) -> Decision {
        self.asked
            .lock()
            .unwrap()
            .push((request.clone(), route.clone()));
        self.decision.clone()
    }
}

/// The held-session store, in memory.
#[derive(Default)]
pub struct FakeHeld {
    pub held: Mutex<Vec<HeldSession>>,
}

impl FakeHeld {
    pub fn with(held: Vec<HeldSession>) -> FakeHeld {
        FakeHeld {
            held: Mutex::new(held),
        }
    }
}

impl HeldSessions for FakeHeld {
    fn get(&self, session: &str) -> Option<HeldSession> {
        self.held
            .lock()
            .unwrap()
            .iter()
            .find(|h| h.session == session)
            .cloned()
    }

    fn list(&self) -> Vec<HeldSession> {
        self.held.lock().unwrap().clone()
    }

    fn put(&self, held: HeldSession) {
        let mut all = self.held.lock().unwrap();
        all.retain(|h| h.session != held.session);
        all.push(held);
    }

    fn remove(&self, session: &str) {
        self.held.lock().unwrap().retain(|h| h.session != session);
    }
}

/// The start policy, answering `answer` to every ask.
pub struct FakePolicy {
    pub answer: PolicyAnswer,
    pub asked: Mutex<Vec<PolicyAsk>>,
}

impl FakePolicy {
    pub fn new(answer: PolicyAnswer) -> FakePolicy {
        FakePolicy {
            answer,
            asked: Mutex::new(Vec::new()),
        }
    }

    /// Everything allowed, under `profile`.
    pub fn allow(profile: Profile) -> FakePolicy {
        FakePolicy::new(PolicyAnswer::Allow(profile))
    }

    /// Everything refused, as the catalog refuses `f`.
    pub fn refuse(f: Failure) -> FakePolicy {
        FakePolicy::new(PolicyAnswer::Refuse(failure::example(f)))
    }
}

impl StartPolicy for FakePolicy {
    fn may(&self, ask: &PolicyAsk) -> PolicyAnswer {
        self.asked.lock().unwrap().push(ask.clone());
        self.answer.clone()
    }
}

/// The question hold, keeping each question it is handed, and each
/// approval said answered (`answered`, as `(session, request)`).
#[derive(Default)]
pub struct FakeHold {
    pub held: Mutex<Vec<HeldQuestion>>,
    pub answered: Mutex<Vec<(String, String)>>,
}

impl QuestionHold for FakeHold {
    fn hold(&self, question: HeldQuestion) {
        self.held.lock().unwrap().push(question);
    }
    fn answered(&self, session: &str, request: &str) {
        self.answered
            .lock()
            .unwrap()
            .push((session.to_string(), request.to_string()));
    }
}

/// The PR, answering `pr` to every end it is handed, and keeping each.
pub struct FakePrOpener {
    pub pr: Pr,
    pub asked: Mutex<Vec<(SessionEnded, HeldSession)>>,
}

impl FakePrOpener {
    pub fn new(pr: Pr) -> FakePrOpener {
        FakePrOpener {
            pr,
            asked: Mutex::new(Vec::new()),
        }
    }

    /// A PR opened at a fixed link.
    pub fn opened() -> FakePrOpener {
        FakePrOpener::new(Pr::Opened {
            url: "https://github.com/gruntas/gruntas/pull/1".into(),
        })
    }
}

impl PrOpener for FakePrOpener {
    fn open(&self, ended: &SessionEnded, held: &HeldSession) -> Pr {
        self.asked
            .lock()
            .unwrap()
            .push((ended.clone(), held.clone()));
        self.pr.clone()
    }
}

/// Outcomes, keeping each it is told.
#[derive(Default)]
pub struct FakeOutcomes {
    pub reported: Mutex<Vec<Outcome>>,
}

impl Outcomes for FakeOutcomes {
    fn report(&self, outcome: &Outcome) {
        self.reported.lock().unwrap().push(outcome.clone());
    }
}

/// A session's end as the daemon runs it (`hooks`, "As a session ends"):
/// the PR first when the end wants one, then outcomes with its result.
/// The real one, `action::end_session`, which the daemon runs.
pub fn end_session(
    ended: &SessionEnded,
    held: &HeldSession,
    pr: &dyn PrOpener,
    outcomes: &dyn Outcomes,
) -> Outcome {
    super::action::end_session(ended, held, pr, outcomes)
}

/// The daemon's permission check, answering `verdict` to every call: None
/// is the daemon not answering.
pub struct FakeCheck {
    pub verdict: Option<Verdict>,
    pub asked: Mutex<Vec<(String, CallAsk)>>,
}

impl FakeCheck {
    pub fn new(verdict: Option<Verdict>) -> FakeCheck {
        FakeCheck {
            verdict,
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl PermissionCheck for FakeCheck {
    fn check(&self, session: &str, ask: &CallAsk) -> Option<Verdict> {
        self.asked
            .lock()
            .unwrap()
            .push((session.into(), ask.clone()));
        self.verdict.clone()
    }
}

/// A held-session record: started from a chat message, in `gruntas` on
/// `studio`, under the chat profile.
pub fn held_session() -> HeldSession {
    HeldSession {
        session: SESSION.into(),
        title: "Fix the login test".into(),
        project: "gruntas".into(),
        machine: "studio".into(),
        worktree: "/home/someone/.gruntas/worktrees/gruntas/fix-the-login-test".into(),
        branch: "gruntas/fix-the-login-test".into(),
        entrance: Entrance::Chat,
        origin: Some(Origin::Chat {
            chat: "telegram".into(),
            message: 4242,
        }),
        harness: Harness::Claude,
        profile: Profile::Chat,
        rollover: true,
        started_by: StartedBy::Chat,
        started_ms: 1_790_000_000_000,
        state: SessionState::Running,
        chat_turn: false,
    }
}

/// A machine's announcement saying it routes chats.
pub fn routing_announcement() -> crate::presence::Announcement {
    crate::presence::Announcement {
        device: "00".repeat(16),
        name: "studio".into(),
        os: "macos".into(),
        version: "dev".into(),
        routes_chats: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fake action serves every kind of decision.
    #[test]
    fn the_fake_action_serves_every_kind() {
        let a = FakeAction::every_kind();
        let kinds: Vec<&str> = [
            "fix the login test",
            "carry on sent",
            "stop it stopped",
            "stop all",
            "which one asked",
            "no clone refused",
            "busy queued",
            "thanks unplaced",
            "not that one withdrawn",
        ]
        .iter()
        .map(|s| a.direct(Request::new(*s, Entrance::Terminal)).kind())
        .collect();
        assert_eq!(
            kinds,
            [
                "started",
                "sent",
                "sent",
                "stoppedAll",
                "asked",
                "refused",
                "started",
                "unplaced",
                "sent"
            ]
        );
        assert_eq!(
            a.direct(Request::new("not that one withdrawn", Entrance::Chat)),
            withdrawn()
        );
        assert_eq!(a.asked.lock().unwrap().len(), 10);
        for d in [
            started(),
            queued(),
            sent(),
            stopped(),
            stopped_all(),
            asked(),
            confirm(),
            pick_session(),
            refused(Failure::AtCap),
            unplaced(),
            withdrawn(),
        ] {
            assert_eq!(
                FakeAction::returning(d.clone()).direct(Request::new("anything", Entrance::Chat)),
                d
            );
        }
    }

    /// Each hook's fake answers what it was built with and keeps what it
    /// was asked.
    #[test]
    fn every_hook_has_a_fake() {
        let r = FakeRouter::start("gruntas", "Fix the login test");
        assert!(matches!(
            r.route(&Request::new(
                "fix the login test in gruntas",
                Entrance::Mcp
            )),
            Routed::Route(Route::Start { .. })
        ));
        assert_eq!(r.asked.lock().unwrap().len(), 1);
        r.acted(
            &Request::new("fix the login test in gruntas", Entrance::Mcp),
            &started(),
        );
        assert_eq!(
            r.acted.lock().unwrap()[0].1,
            started(),
            "the focus hears of the start"
        );

        let n = FakeNamer::new(Named::PickOne(vec![Candidate {
            session: "s1".into(),
            title: "Fix the login test".into(),
            project: "gruntas".into(),
            age_secs: 60,
            state: SessionState::Waiting,
        }]));
        assert!(matches!(n.name("the login one"), Named::PickOne(c) if c.len() == 1));

        let s = FakeStarter::new(stopped());
        let route = Route::Continue {
            session: SESSION.into(),
            act: Act::Stop,
        };
        assert_eq!(
            s.start(
                &Request::new("stop the login one", Entrance::Terminal),
                &route
            ),
            stopped()
        );
        assert_eq!(s.asked.lock().unwrap()[0].1, route);

        let store = FakeHeld::default();
        store.put(held_session());
        store.put(HeldSession {
            title: "Renamed".into(),
            ..held_session()
        });
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.get(SESSION).unwrap().title, "Renamed");
        assert!(store.get(OTHER).is_none());
        store.remove(SESSION);
        assert!(store.list().is_empty());

        let ask = PolicyAsk {
            turn: Turn::Start,
            project: "gruntas".into(),
            entrance: Entrance::Chat,
            started_by: StartedBy::Chat,
            harness: Harness::Pi,
            session: None,
            origin: None,
            from_here: true,
        };
        assert_eq!(
            FakePolicy::allow(Profile::Chat).may(&ask),
            PolicyAnswer::Allow(Profile::Chat)
        );
        assert!(
            matches!(FakePolicy::refuse(Failure::NotOptedIn).may(&ask), PolicyAnswer::Refuse(r) if r.failure() == Some(Failure::NotOptedIn))
        );

        let hold = FakeHold::default();
        hold.hold(HeldQuestion {
            session: "s1".into(),
            title: "Fix the login test".into(),
            request: "r1".into(),
            question: crate::protocol::Question {
                id: "q".into(),
                header: String::new(),
                question: "Merge it?".into(),
                options: vec![],
                multi_select: false,
                secret: false,
            },
        });
        assert_eq!(hold.held.lock().unwrap().len(), 1);

        let call = CallAsk {
            ask: "a1".into(),
            call: "c1".into(),
            tool: "bash".into(),
            input: serde_json::Value::Null,
        };
        assert_eq!(
            FakeCheck::new(Some(Verdict::Allow)).check("s1", &call),
            Some(Verdict::Allow)
        );
        assert_eq!(FakeCheck::new(None).check("s1", &call), None);

        let held: HeldSession =
            serde_json::from_value(serde_json::to_value(held_session()).unwrap()).unwrap();
        assert_eq!(held, held_session());
        assert!(routing_announcement().routes_chats);
    }

    /// As a session ends: the PR first, only for a done session with
    /// changes; then outcomes, with the PR's result.
    #[test]
    fn a_session_ends_pr_first_then_outcomes() {
        let held = held_session();
        let ended = |end, changed| SessionEnded {
            session: SESSION.into(),
            branch: held.branch.clone(),
            changed,
            end,
            reason: None,
        };
        let (pr, outcomes) = (FakePrOpener::opened(), FakeOutcomes::default());
        let done = end_session(&ended(End::Done, true), &held, &pr, &outcomes);
        assert!(matches!(done.pr, Pr::Opened { .. }));
        assert_eq!(pr.asked.lock().unwrap().len(), 1);
        assert_eq!(
            end_session(&ended(End::Done, false), &held, &pr, &outcomes).pr,
            Pr::NoChanges
        );
        for end in [End::Stopped, End::Failed, End::Crashed, End::Unknown] {
            assert_eq!(
                end_session(&ended(end, true), &held, &pr, &outcomes).pr,
                Pr::NotDone,
                "{end:?}: no PR, the branch kept"
            );
        }
        assert_eq!(
            pr.asked.lock().unwrap().len(),
            1,
            "the PR is asked only for a done session with changes"
        );
        assert_eq!(
            outcomes.reported.lock().unwrap().len(),
            6,
            "every end is reported"
        );
    }
}
