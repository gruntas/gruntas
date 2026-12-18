//! Fakes of every Direction hook, for the tests of the units that build
//! on a hook before the unit that implements it lands. Never installed
//! outside a test.
//!
//! | Fake | Stands in for |
//! |---|---|
//! | [`FakeAction`] | the action (U11), for the entrances (U05, U06) |
//! | [`FakeRouter`] | routing (U02) |
//! | [`FakeNamer`] | naming (U02) |
//! | [`FakePolicy`] | the start policy (U08), for the start path (U03) |
//! | [`FakeHold`] | the question hold (U09), for the start path (U03) |
//! | [`FakeEnded`] | a session-ended listener (U09, U10) |
//! | [`FakeCheck`] | the daemon's permission check, for the pi gate (U04, U07) |
//! | [`held_session`] | a held-session record |
//! | [`routing_announcement`] | a machine's announcement that it routes chats (U06, U12) |
//!
//! Each fake answers what it was built with, and keeps what it was asked
//! (`asked`, `held`, `ended`) for the test to read.

use super::failure::{self, Failure};
use super::hooks::*;
use super::pi_gate::{CallAsk, PermissionCheck, Verdict};
use super::{Asked, Choice, Decision, Entrance, Harness, Request, SessionRef};
use std::sync::Mutex;

/// A started session, as the fakes name it.
pub fn session_ref() -> SessionRef {
    SessionRef { session: "0190f3c2-0000-7000-8000-00000000d101".into(), title: "Fix the login test".into(), project: "gruntas".into(), harness: Harness::Claude, machine: Some("studio".into()) }
}

pub fn started() -> Decision {
    Decision::Started(session_ref())
}

pub fn sent() -> Decision {
    Decision::Sent(session_ref())
}

/// A pick-one between two projects.
pub fn asked() -> Decision {
    Decision::Asked(Asked {
        id: "project".into(),
        question: "Which project is this for?".into(),
        choices: vec![Choice { id: "gruntas".into(), label: "gruntas".into() }, Choice { id: "cloud".into(), label: "cloud".into() }],
    })
}

/// The catalog's example of `f`.
pub fn refused(f: Failure) -> Decision {
    Decision::Refused(failure::example(f))
}

/// The action, serving fixed decisions. Built with `returning`, it answers
/// that one decision. Built with `every_kind`, the sentence's last word
/// picks: `sent`, `asked`, `refused` (`Failure::NoClone`), else `started`.
pub struct FakeAction {
    fixed: Option<Decision>,
    /// Every request it was sent, in order.
    pub asked: Mutex<Vec<Request>>,
}

impl FakeAction {
    pub fn returning(decision: Decision) -> FakeAction {
        FakeAction { fixed: Some(decision), asked: Mutex::new(Vec::new()) }
    }

    pub fn every_kind() -> FakeAction {
        FakeAction { fixed: None, asked: Mutex::new(Vec::new()) }
    }
}

impl Action for FakeAction {
    fn direct(&self, request: Request) -> Decision {
        let decision = self.fixed.clone().unwrap_or_else(|| match request.sentence.split_whitespace().last().map(str::to_lowercase).as_deref() {
            Some("sent") => sent(),
            Some("asked") => asked(),
            Some("refused") => refused(Failure::NoClone),
            _ => started(),
        });
        self.asked.lock().unwrap().push(request);
        decision
    }
}

/// Routing, answering `routed` to every request.
pub struct FakeRouter {
    pub routed: Routed,
    pub asked: Mutex<Vec<Request>>,
}

impl FakeRouter {
    pub fn new(routed: Routed) -> FakeRouter {
        FakeRouter { routed, asked: Mutex::new(Vec::new()) }
    }

    /// A new session in `gruntas`, titled as D7 titles the sentence.
    pub fn start(project: &str, title: &str) -> FakeRouter {
        FakeRouter::new(Routed::Route(Route::Start { project: project.into(), title: title.into(), harness: None }))
    }
}

impl Router for FakeRouter {
    fn route(&self, request: &Request) -> Routed {
        self.asked.lock().unwrap().push(request.clone());
        self.routed.clone()
    }
}

/// Naming, answering `named` to any words.
pub struct FakeNamer {
    pub named: Named,
    pub asked: Mutex<Vec<String>>,
}

impl FakeNamer {
    pub fn new(named: Named) -> FakeNamer {
        FakeNamer { named, asked: Mutex::new(Vec::new()) }
    }
}

impl Namer for FakeNamer {
    fn name(&self, words: &str) -> Named {
        self.asked.lock().unwrap().push(words.into());
        self.named.clone()
    }
}

/// The start policy, answering `answer` to every ask.
pub struct FakePolicy {
    pub answer: PolicyAnswer,
    pub asked: Mutex<Vec<PolicyAsk>>,
}

impl FakePolicy {
    pub fn new(answer: PolicyAnswer) -> FakePolicy {
        FakePolicy { answer, asked: Mutex::new(Vec::new()) }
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

/// The question hold, keeping each question it is handed.
#[derive(Default)]
pub struct FakeHold {
    pub held: Mutex<Vec<HeldQuestion>>,
}

impl QuestionHold for FakeHold {
    fn hold(&self, question: HeldQuestion) {
        self.held.lock().unwrap().push(question);
    }
}

/// A session-ended listener, keeping each end it is told.
#[derive(Default)]
pub struct FakeEnded {
    pub ended: Mutex<Vec<SessionEnded>>,
}

impl EndedListener for FakeEnded {
    fn ended(&self, ended: &SessionEnded) {
        self.ended.lock().unwrap().push(ended.clone());
    }
}

/// The daemon's permission check, answering `verdict` to every call: None
/// is the daemon not answering.
pub struct FakeCheck {
    pub verdict: Option<Verdict>,
    pub asked: Mutex<Vec<(String, CallAsk)>>,
}

impl FakeCheck {
    pub fn new(verdict: Option<Verdict>) -> FakeCheck {
        FakeCheck { verdict, asked: Mutex::new(Vec::new()) }
    }
}

impl PermissionCheck for FakeCheck {
    fn check(&self, session: &str, ask: &CallAsk) -> Option<Verdict> {
        self.asked.lock().unwrap().push((session.into(), ask.clone()));
        self.verdict.clone()
    }
}

/// A held-session record: started from a chat, in `gruntas`, safe.
pub fn held_session() -> HeldSession {
    HeldSession {
        title: "Fix the login test".into(),
        project: "gruntas".into(),
        entrance: Entrance::Chat,
        branch: "gruntas/fix-the-login-test".into(),
        harness: Harness::Claude,
        profile: Profile::Chat,
        rollover: true,
        started_by: StartedBy::Chat,
    }
}

/// A machine's announcement saying it routes chats.
pub fn routing_announcement() -> crate::presence::Announcement {
    crate::presence::Announcement { device: "00".repeat(16), name: "studio".into(), os: "macos".into(), version: "dev".into(), routes_chats: true, ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fake action serves started, sent, asked and refused.
    #[test]
    fn the_fake_action_serves_every_kind() {
        let a = FakeAction::every_kind();
        let kinds: Vec<&str> = ["fix the login test", "carry on sent", "which one asked", "no clone refused"].iter().map(|s| a.direct(Request::new(*s, Entrance::Terminal)).kind()).collect();
        assert_eq!(kinds, ["started", "sent", "asked", "refused"]);
        assert_eq!(a.asked.lock().unwrap().len(), 4);
        for d in [started(), sent(), asked(), refused(Failure::AtCap)] {
            assert_eq!(FakeAction::returning(d.clone()).direct(Request::new("anything", Entrance::Chat)), d);
        }
    }

    /// Each hook's fake answers what it was built with and keeps what it
    /// was asked.
    #[test]
    fn every_hook_has_a_fake() {
        let r = FakeRouter::start("gruntas", "Fix the login test");
        assert!(matches!(r.route(&Request::new("fix the login test in gruntas", Entrance::Mcp)), Routed::Route(Route::Start { .. })));
        assert_eq!(r.asked.lock().unwrap().len(), 1);

        let n = FakeNamer::new(Named::PickOne(vec![Candidate { session: "s1".into(), title: "Fix the login test".into() }]));
        assert!(matches!(n.name("the login one"), Named::PickOne(c) if c.len() == 1));

        let ask = PolicyAsk { turn: Turn::Start, project: "gruntas".into(), entrance: Entrance::Chat, started_by: StartedBy::Chat, harness: Harness::Pi };
        assert_eq!(FakePolicy::allow(Profile::Chat).may(&ask), PolicyAnswer::Allow(Profile::Chat));
        assert!(matches!(FakePolicy::refuse(Failure::NotOptedIn).may(&ask), PolicyAnswer::Refuse(r) if r.failure() == Some(Failure::NotOptedIn)));

        let hold = FakeHold::default();
        hold.hold(HeldQuestion { session: "s1".into(), title: "Fix the login test".into(), question: crate::protocol::Question { id: "q".into(), header: String::new(), question: "Merge it?".into(), options: vec![], multi_select: false, secret: false } });
        assert_eq!(hold.held.lock().unwrap().len(), 1);

        let ended = FakeEnded::default();
        ended.ended(&SessionEnded { session: "s1".into(), branch: "gruntas/x".into(), changed: true });
        assert!(ended.ended.lock().unwrap()[0].changed);

        let call = CallAsk { call: "c1".into(), tool: "bash".into(), input: serde_json::Value::Null };
        assert_eq!(FakeCheck::new(Some(Verdict::Allow)).check("s1", &call), Some(Verdict::Allow));
        assert_eq!(FakeCheck::new(None).check("s1", &call), None);

        let held: HeldSession = serde_json::from_value(serde_json::to_value(held_session()).unwrap()).unwrap();
        assert_eq!(held, held_session());
        assert!(routing_announcement().routes_chats);
    }
}
