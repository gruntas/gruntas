//! The daemon's entry for Direction's one action (the Direction spec, D1):
//! a `direct` command, start or continue work from a sentence, answered
//! `directed` with the action's decision (`gruntas_client::direction`).
//!
//! Dark until U11: no action is installed (`installed`), and the entry
//! answers `unknown_command`, as a host older than `direct` does, so a
//! sender says "that machine needs updating" and nothing starts. No
//! entrance sends `direct` yet. U11 installs the real action here; a test
//! hands `answer` a `direction::fake::FakeAction`.

use gruntas_client::direction::{Action, HeldSessions};
use gruntas_client::direction::Request;
use gruntas_client::host_command::{refusal, HostAnswer};

/// The action this daemon runs: none until U11 wires the real one.
pub(crate) fn installed() -> Option<&'static dyn Action> {
    None
}

/// The person's held sessions on every machine (`HeldSessions` over the
/// board, which U11 owns, `direction::hooks`): what the chat's pinned count
/// is counted from (D17). None until U11 installs it, and no pin is said.
pub(crate) fn held() -> Option<&'static dyn HeldSessions> {
    None
}

/// `request` run by `action`, as the answer to its `direct` command from
/// another machine. `wait` is cleared: a machine-to-machine answer is
/// awaited for seconds, not a turn, so the entrance's own daemon follows
/// the session and waits itself (`Request::wait`). The entrance is read as
/// the narrowest once, here, so the action never sees `Entrance::Unknown`
/// and no reader of it can match a wide default for one. It is marked
/// `remote`, which the wire cannot carry, so the start policy judges it
/// as another machine's (`PolicyAsk::from_here` false), and `sent_from` the
/// device that signed it (`from`), which the `steer` setting judges it as.
#[cfg(test)]
pub(crate) fn answer(action: Option<&dyn Action>, request: Request, from: &str) -> HostAnswer {
    answer_at(action, request, from, jiff::Timestamp::now().as_millisecond())
}

/// How long a stop waits for an asleep machine (the Direction spec, D11):
/// one sent longer ago than this when it arrives does nothing. The registry
/// holds a command for 10 minutes (`commands::HELD`), so until it holds a
/// stop longer, that is a stop's effective expiry.
pub const STOP_EXPIRES: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Whether `request` is a stop (a stop, stop --all, or an undo's stop) sent
/// (`Request::sent_at_ms`, the sender's clock) longer than
/// [`STOP_EXPIRES`] before `now_ms` (this machine's): it expired, and does
/// nothing (D11). One that says no send time is judged by the registry's
/// hold alone.
pub fn expired(request: &Request, now_ms: i64) -> bool {
    use gruntas_client::direction::{Intent, Not, Undo};
    let stop = matches!(request.intent, Some(Intent::Stop | Intent::StopAll)) || matches!(request.not, Some(Not { undo: Undo::Start, .. }));
    stop && request.sent_at_ms.is_some_and(|sent| now_ms.saturating_sub(sent) > STOP_EXPIRES.as_millis() as i64)
}

/// `request`, arriving at `now_ms`, as `answer` answers it; an expired
/// stop is refused, nothing done (D11).
pub(crate) fn answer_at(action: Option<&dyn Action>, mut request: Request, from: &str, now_ms: i64) -> HostAnswer {
    if expired(&request, now_ms) {
        return HostAnswer::refused("stop_expired", "the stop waited over an hour for this machine, so nothing was stopped");
    }
    request.wait = false;
    request.entrance = request.entrance.or_narrowest();
    request.remote = true;
    request.sent_from = Some(from.to_string());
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

    const SENDER: &str = "laptop-device";

    /// Dark: with no action installed, `direct` is answered as an older
    /// host answers it.
    #[test]
    fn d1_with_no_action_the_entry_answers_as_an_older_host() {
        assert!(installed().is_none());
        let a = answer(installed(), Request::new("fix the login test", Entrance::Terminal), SENDER);
        assert!(a.needs_updating(), "{a:?}");
    }

    /// D11: a stop sent over an hour before it arrives does nothing: the
    /// action is never asked. A start, a stop within the hour, or one that
    /// says no send time, is.
    #[test]
    fn d11_an_expired_stop_on_an_asleep_machine_does_nothing() {
        use gruntas_client::direction::{Intent, Not, Undo};
        let now = 1_790_000_000_000_i64;
        let hour = STOP_EXPIRES.as_millis() as i64;
        let action = FakeAction::every_kind();
        let sent = |r: Request, at: i64| Request { sent_at_ms: Some(at), ..r };
        let with = |intent| Request { intent: Some(intent), ..Request::new("", Entrance::Terminal) };
        for r in [with(Intent::Stop), with(Intent::StopAll), Request { not: Some(Not { session: fake::SESSION.into(), undo: Undo::Start }), ..Request::new("fix it", Entrance::Chat) }] {
            let a = answer_at(Some(&action), sent(r.clone(), now - hour - 1), SENDER, now);
            assert!(matches!(&a, HostAnswer::Refused { code, .. } if code == "stop_expired"), "{a:?}");
            assert!(!expired(&sent(r.clone(), now - hour), now), "within the hour it stops");
            assert!(!expired(&r, now), "no send time: the registry's hold alone");
        }
        assert!(action.asked.lock().unwrap().is_empty(), "nothing was done");
        assert!(!expired(&sent(with(Intent::New), now - 2 * hour), now), "only a stop expires");
        answer_at(Some(&action), sent(with(Intent::Stop), now - 5_000), SENDER, now);
        assert_eq!(action.asked.lock().unwrap().len(), 1);
    }

    /// D17: the chat's pinned count is counted from the person's held
    /// sessions on every machine (`Live::sessions`); U11 installs them.
    #[test]
    #[ignore = "U11 un-pends: the held sessions on every machine, which the chat's pin counts"]
    fn u11_the_pin_counts_the_held_sessions_on_every_machine() {
        assert!(held().is_some());
    }

    /// D14: a chat-started session's outcome edits its route line to Done
    /// with [Open PR #N] [Follow up] (`chat_route::outcome`): U11 calls it
    /// from where U09 reports outcomes (`hooks::Outcomes`), on the machine
    /// that said the line.
    #[test]
    #[ignore = "U11 un-pends: outcomes reported to the chat's route line (chat_route::outcome)"]
    fn u11_an_outcome_is_said_on_its_route_line() {
        // U11 wires hooks::Outcomes to sync::chat_route::outcome for a
        // session whose origin is the chat, with the real action.
        assert!(installed().is_some(), "U11 installs the action, and with it reports outcomes to the chat");
    }

    /// The entry answers with the installed action's decision.
    #[test]
    fn d1_the_entry_answers_with_the_actions_decision() {
        let action = FakeAction::every_kind();
        for (sentence, want) in [("fix it", fake::started()), ("carry on sent", fake::sent()), ("which asked", fake::asked())] {
            assert_eq!(answer(Some(&action), Request::new(sentence, Entrance::Mcp), SENDER), HostAnswer::Directed(Box::new(want)));
        }
    }

    /// Waiting stays with the entrance's own daemon: the action never
    /// waits on a request from another machine.
    #[test]
    fn d1_a_request_from_another_machine_does_not_wait() {
        let action = FakeAction::every_kind();
        let mut r = Request::new("fix it", Entrance::Terminal);
        r.wait = true;
        answer(Some(&action), r, SENDER);
        assert!(!action.asked.lock().unwrap()[0].wait);
    }

    /// An entrance a newer machine added reaches the action as a chat: it
    /// never sees `Unknown`.
    #[test]
    fn d13_the_action_never_sees_an_unknown_entrance() {
        let action = FakeAction::every_kind();
        for e in [Entrance::Unknown, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp] {
            answer(Some(&action), Request::new("fix it", e), SENDER);
        }
        let seen: Vec<Entrance> = action.asked.lock().unwrap().iter().map(|r| r.entrance).collect();
        assert_eq!(seen, [Entrance::Chat, Entrance::Chat, Entrance::Assistant, Entrance::Terminal, Entrance::Mcp]);
        assert!(action.asked.lock().unwrap().iter().all(|r| r.remote), "every one is another machine's");
    }

    /// No sender can say a request is this machine's own: `remote` is not
    /// on the wire, and the entry marks every request it answers.
    #[test]
    fn d13_a_sender_cannot_claim_a_request_is_local() {
        let claimed: Request = serde_json::from_value(serde_json::json!({"sentence": "fix it", "entrance": "mcp", "remote": false, "fromHere": true})).unwrap();
        assert!(!claimed.remote, "read from the wire, not yet marked");
        let named: Request = serde_json::from_value(serde_json::json!({"sentence": "fix it", "entrance": "mcp", "sentFrom": "someone-else"})).unwrap();
        assert_eq!(named.sent_from, None, "no sender names its own signer");
        assert!(serde_json::to_value(&Request { remote: true, ..Request::new("x", Entrance::Mcp) }).unwrap().get("remote").is_none(), "never sent");
        let action = FakeAction::every_kind();
        answer(Some(&action), claimed, SENDER);
        assert!(action.asked.lock().unwrap()[0].remote);
        assert_eq!(action.asked.lock().unwrap()[0].sent_from.as_deref(), Some(SENDER), "the signer, not a claim");
    }
}
