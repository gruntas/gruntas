//! The daemon's entry for Direction's one action (the Direction spec, D1):
//! a `direct` command, start or continue work from a sentence, answered
//! `directed` with the action's decision (`gruntas_client::direction`).
//!
//! Dark until U11: no action is installed (`installed`), and the entry
//! answers `unknown_command`, as a host older than `direct` does, so a
//! sender says "that machine needs updating" and nothing starts. No
//! entrance sends `direct` yet. U11 installs the real action here; a test
//! hands `answer` a `direction::fake::FakeAction`.

use gruntas_client::direction::Action;
use gruntas_client::direction::Request;
use gruntas_client::host_command::{refusal, HostAnswer};

/// The action this daemon runs: none until U11 wires the real one.
pub(crate) fn installed() -> Option<&'static dyn Action> {
    None
}

/// `request` run by `action`, as the answer to its `direct` command from
/// another machine. `wait` is cleared: a machine-to-machine answer is
/// awaited for seconds, not a turn, so the entrance's own daemon follows
/// the session and waits itself (`Request::wait`). The entrance is read as
/// the narrowest once, here, so the action never sees `Entrance::Unknown`
/// and no reader of it can match a wide default for one.
pub(crate) fn answer(action: Option<&dyn Action>, mut request: Request) -> HostAnswer {
    request.wait = false;
    request.entrance = request.entrance.or_narrowest();
    match action {
        Some(a) => HostAnswer::Directed(Box::new(a.direct(request))),
        None => HostAnswer::refused(refusal::UNKNOWN_COMMAND, "this machine does not start work from a sentence yet. Upgrade gruntas on it"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake::{self, FakeAction};
    use gruntas_client::direction::Entrance;

    /// Dark: with no action installed, `direct` is answered as an older
    /// host answers it.
    #[test]
    fn d1_with_no_action_the_entry_answers_as_an_older_host() {
        assert!(installed().is_none());
        let a = answer(installed(), Request::new("fix the login test", Entrance::Terminal));
        assert!(a.needs_updating(), "{a:?}");
    }

    /// The entry answers with the installed action's decision.
    #[test]
    fn d1_the_entry_answers_with_the_actions_decision() {
        let action = FakeAction::every_kind();
        for (sentence, want) in [("fix it", fake::started()), ("carry on sent", fake::sent()), ("which asked", fake::asked())] {
            assert_eq!(answer(Some(&action), Request::new(sentence, Entrance::Mcp)), HostAnswer::Directed(Box::new(want)));
        }
    }

    /// Waiting stays with the entrance's own daemon: the action never
    /// waits on a request from another machine.
    #[test]
    fn d1_a_request_from_another_machine_does_not_wait() {
        let action = FakeAction::every_kind();
        let mut r = Request::new("fix it", Entrance::Terminal);
        r.wait = true;
        answer(Some(&action), r);
        assert!(!action.asked.lock().unwrap()[0].wait);
    }

    /// An entrance a newer machine added reaches the action as a chat: it
    /// never sees `Unknown`.
    #[test]
    fn d13_the_action_never_sees_an_unknown_entrance() {
        let action = FakeAction::every_kind();
        for e in [Entrance::Unknown, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp] {
            answer(Some(&action), Request::new("fix it", e));
        }
        let seen: Vec<Entrance> = action.asked.lock().unwrap().iter().map(|r| r.entrance).collect();
        assert_eq!(seen, [Entrance::Chat, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp]);
    }
}
