//! The action (D1, U11): start or continue work from a sentence, over the
//! parts the other units built. The daemon's `direct` entry and every
//! entrance on this machine (gruntas-harness `sync::direction`) run one
//! [`Direct`], built over:
//!
//! - **routing and naming** (U02, `routing::Routing`) over the person's
//!   sessions on every machine;
//! - **starting** (U03, the start path), which asks the start policy (U08)
//!   and places the work (D8);
//! - **the dial** (D3): Ask first asks one `confirmStart` before a start.
//!
//! For each request, in order:
//!
//! 1. A request this side cannot read (`Request::newer`) or that is out of
//!    bounds (`Request::unfit`) is refused, nothing done.
//! 2. **An undo** (`Request::not`, D12) is carried out first: `[Wrong
//!    place]` stops the session (`Route::Continue` with act stop),
//!    `[Not that one]` withdraws its one message (`Route::Withdraw`). Both
//!    are idempotent in the starter, so a resend carrying `not` undoes
//!    nothing twice. A session already gone is no failure of the undo.
//! 3. The sentence is routed. A question is answered as asked; a chat's
//!    unplaced sentence is `unplaced`.
//! 4. **Ask first** (D3): a start from this machine's own entrances, with
//!    the dial on Ask first and no `confirmStart` answer of yes, asks one,
//!    naming the project and the title. `no` starts nothing. A start
//!    another machine placed here was asked about there (`remote`).
//! 5. **Stop everything** (D11): asked once (`confirmStopAll`, naming the
//!    count) unless the request answers it, or came from another machine.
//! 6. The route is carried out by the starter, and for a local request the
//!    router hears of the decision (`Router::acted`), so a start, message
//!    or stop is that entrance's focus at once (T3b, the bare `stop`).
//!    Another machine's request never moves this machine's focus.
//!
//! **As a session ends** ([`end_session`]): the PR first (U10) when the end
//! wants one, then outcomes (U09) with the PR's result.

use super::failure::{Fix, Refusal};
use super::hooks::{
    Action, HeldSessions, Outcome, Outcomes, PrOpener, Route, Routed, Router, SessionEnded,
    StartedBy, Starter,
};
use super::{
    AskKind, Asked, Choice, Decision, HeldSession, Not, Request, SessionState, Undo, choice,
};

/// The code of a start the person said no to at Ask first's question.
pub const DECLINED: &str = "declined";

/// The action, over its parts.
pub struct Direct<'a> {
    router: Box<dyn Router + 'a>,
    starter: Box<dyn Starter + 'a>,
    /// The person's sessions on every machine: what `stop --all`'s question
    /// counts.
    everywhere: Box<dyn HeldSessions + 'a>,
    /// Whether this machine's dial is Ask first (D3), read at each start.
    ask_first: Box<dyn Fn() -> bool + Send + Sync + 'a>,
}

impl<'a> Direct<'a> {
    pub fn new(
        router: impl Router + 'a,
        starter: impl Starter + 'a,
        everywhere: impl HeldSessions + 'a,
        ask_first: impl Fn() -> bool + Send + Sync + 'a,
    ) -> Direct<'a> {
        Direct {
            router: Box::new(router),
            starter: Box::new(starter),
            everywhere: Box::new(everywhere),
            ask_first: Box::new(ask_first),
        }
    }

    fn decide(&self, request: &Request) -> Decision {
        if let Some(what) = request.newer() {
            return Decision::Refused(needs_update(what));
        }
        if let Some(why) = request.unfit() {
            return Decision::Refused(unfit(&why));
        }
        if let Some(not) = &request.not
            && let Some(refused) = self.undo(request, not)
        {
            return Decision::Refused(refused);
        }
        let route = match self.router.route(request) {
            Routed::Route(r) => r,
            Routed::Ask(a) => return Decision::Asked(a),
            Routed::Unplaced => return Decision::Unplaced,
        };
        if let Some(asked) = self.confirm(request, &route) {
            return asked;
        }
        self.starter.start(request, &route)
    }

    /// Carries out `not`'s undo: None when it was done, or nothing was
    /// left to undo; the refusal when it could not be.
    fn undo(&self, request: &Request, not: &Not) -> Option<Refusal> {
        let route = match &not.undo {
            Undo::Start => Route::Continue {
                session: not.session.clone(),
                act: super::Act::Stop,
            },
            Undo::Message { message } => Route::Withdraw {
                session: not.session.clone(),
                message: message.clone(),
            },
            // `Request::newer` refused it already.
            Undo::Unknown => return Some(needs_update("this kind of undo")),
        };
        // The undo is the request's own act: no intent, answer or `not`
        // routes it, and a placed request's settled fields stay as sent.
        let mut undo = request.clone();
        undo.not = None;
        undo.answers = Vec::new();
        match self.starter.start(&undo, &route) {
            Decision::Refused(r) if r.code != "no_session" => Some(r),
            _ => None,
        }
    }

    /// The question asked before `route` runs, when one is (D3, D11).
    fn confirm(&self, request: &Request, route: &Route) -> Option<Decision> {
        if request.remote {
            return None;
        }
        match route {
            Route::Start { project, title, .. } if (self.ask_first)() => {
                match request.answer(AskKind::ConfirmStart) {
                    Some(choice::YES | choice::ALWAYS) => None,
                    // `[Somewhere else]` with a project answer is a yes to that
                    // project (routing took the answer).
                    Some(choice::ELSEWHERE) if request.answer(AskKind::Project).is_some() => None,
                    Some(choice::NO) => Some(Decision::Refused(declined())),
                    _ => Some(Decision::Asked(confirm_start(request, project, title))),
                }
            }
            Route::StopAll => match request.answer(AskKind::ConfirmStopAll) {
                Some(choice::YES) => None,
                Some(_) => Some(Decision::Refused(declined())),
                None => Some(Decision::Asked(confirm_stop_all(self.started_count()))),
            },
            _ => None,
        }
    }

    /// The sessions gruntas started that are not stopped, on every machine.
    fn started_count(&self) -> usize {
        self.everywhere
            .list()
            .iter()
            .filter(|h| h.state != SessionState::Ended)
            .count()
    }
}

impl Action for Direct<'_> {
    fn direct(&self, request: Request) -> Decision {
        let decision = self.decide(&request);
        // The focus lives with the entrance: only this machine's own
        // requests move it (`Router::acted`).
        if !request.remote {
            self.router.acted(&request, &decision);
        }
        decision
    }
}

/// Ask first's yes/no (D3), naming the project and the title. From the
/// fifth start at a terminal it also offers "Yes, and stop asking"; that is
/// the terminal's to count and offer, so only `yes`, `no` and `[Somewhere
/// else]` are offered here.
pub fn confirm_start(request: &Request, project: &str, title: &str) -> Asked {
    let mut choices = vec![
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
    ];
    if request.entrance.or_narrowest() != super::Entrance::Terminal
        || request.started_by() != StartedBy::Terminal
    {
        choices.push(Choice {
            id: choice::ELSEWHERE.into(),
            label: "Somewhere else".into(),
            detail: None,
        });
    }
    Asked {
        kind: AskKind::ConfirmStart,
        question: format!("Start \"{title}\" in {project}?"),
        choices,
    }
}

/// `stop --all`'s yes/no, naming the count (D11).
pub fn confirm_stop_all(count: usize) -> Asked {
    let n = if count == 1 {
        "1 session".to_string()
    } else {
        format!("{count} sessions")
    };
    Asked {
        kind: AskKind::ConfirmStopAll,
        question: format!("Stop {n} gruntas started?"),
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
    }
}

/// Nothing started: the person said no.
pub fn declined() -> Refusal {
    Refusal {
        code: DECLINED.into(),
        line: "Nothing was started or stopped".into(),
        fix: Fix {
            label: "Send it again when you want it".into(),
            command: "gruntas sessions new".into(),
        },
    }
}

fn needs_update(what: &str) -> Refusal {
    Refusal {
        code: crate::host_command::refusal::UNKNOWN_COMMAND.into(),
        line: format!("This machine does not know {what} yet"),
        fix: Fix {
            label: "Update gruntas on it".into(),
            command: "gruntas upgrade".into(),
        },
    }
}

fn unfit(why: &str) -> Refusal {
    Refusal {
        code: "bad_request".into(),
        line: format!("That could not be read: {why}"),
        fix: Fix {
            label: "Say it again".into(),
            command: "gruntas sessions new".into(),
        },
    }
}

/// A session's end as the daemon runs it (`hooks`, "As a session ends"):
/// the PR first when the end wants one (U10), then outcomes (U09) with its
/// result.
pub fn end_session(
    ended: &SessionEnded,
    held: &HeldSession,
    pr: &dyn PrOpener,
    outcomes: &dyn Outcomes,
) -> Outcome {
    let pr = if ended.wants_pr() {
        pr.open(ended, held)
    } else {
        ended.no_pr()
    };
    let outcome = Outcome {
        ended: ended.clone(),
        pr,
    };
    outcomes.report(&outcome);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::fake::{self, FakeHeld, FakeRouter, FakeStarter, SESSION};
    use crate::direction::{Answer, Entrance, Intent};
    use std::sync::Arc;

    fn action(
        routed: Routed,
        ask_first: bool,
    ) -> (Direct<'static>, Arc<FakeRouter>, Arc<FakeStarter>) {
        let (r, s) = (
            Arc::new(FakeRouter::new(routed)),
            Arc::new(FakeStarter::new(fake::started())),
        );
        (
            Direct::new(
                r.clone(),
                s.clone(),
                FakeHeld::with(vec![fake::held_session()]),
                move || ask_first,
            ),
            r,
            s,
        )
    }

    fn start() -> Routed {
        Routed::Route(Route::Start {
            project: "cloud".into(),
            title: "Bump serde".into(),
            harness: None,
        })
    }

    /// D3: Ask first asks one yes/no naming the project and the title;
    /// yes starts, no does not, and Go ahead starts at once.
    #[test]
    fn d3_ask_first_asks_once_before_a_start() {
        let (a, _, s) = action(start(), true);
        let d = a.direct(Request::new(
            "bump serde in the cloud repo",
            Entrance::Terminal,
        ));
        assert!(
            matches!(&d, Decision::Asked(q) if q.kind == AskKind::ConfirmStart && q.question.contains("Bump serde") && q.question.contains("cloud")),
            "{d:?}"
        );
        assert!(
            s.asked.lock().unwrap().is_empty(),
            "nothing started before the yes"
        );
        let mut yes = Request::new("bump serde in the cloud repo", Entrance::Terminal);
        yes.answers = vec![Answer {
            kind: AskKind::ConfirmStart,
            choice: choice::YES.into(),
        }];
        assert_eq!(a.direct(yes.clone()), fake::started());
        yes.answers[0].choice = choice::NO.into();
        assert!(matches!(a.direct(yes), Decision::Refused(r) if r.code == DECLINED));
        assert_eq!(s.asked.lock().unwrap().len(), 1);
        let (go, _, _) = action(start(), false);
        assert_eq!(
            go.direct(Request::new(
                "bump serde in the cloud repo",
                Entrance::Terminal
            )),
            fake::started()
        );
        // A start another machine placed here was asked about there.
        let (a, _, _) = action(start(), true);
        let placed = Request {
            remote: true,
            ..Request::new("bump serde", Entrance::Chat)
        };
        assert_eq!(a.direct(placed), fake::started());
    }

    /// D11: stop --all asks once, naming the count.
    #[test]
    fn d11_stop_all_asks_naming_the_count() {
        let (a, _, s) = action(Routed::Route(Route::StopAll), false);
        let r = Request {
            intent: Some(Intent::StopAll),
            ..Request::new("", Entrance::Terminal)
        };
        assert!(
            matches!(a.direct(r.clone()), Decision::Asked(q) if q.kind == AskKind::ConfirmStopAll && q.question.contains("1 session"))
        );
        assert!(s.asked.lock().unwrap().is_empty());
        let yes = Request {
            answers: vec![Answer {
                kind: AskKind::ConfirmStopAll,
                choice: choice::YES.into(),
            }],
            ..r
        };
        a.direct(yes);
        assert_eq!(s.asked.lock().unwrap()[0].1, Route::StopAll);
    }

    /// D12: an undo is carried out first (a stop, or the message's
    /// withdrawal), then the sentence is routed again.
    #[test]
    fn d12_an_undo_runs_before_the_sentence_is_routed_again() {
        let (a, r, s) = action(
            Routed::Ask(Asked {
                kind: AskKind::Project,
                question: "Where?".into(),
                choices: vec![],
            }),
            true,
        );
        let wrong = Request {
            not: Some(Not {
                session: SESSION.into(),
                undo: Undo::Start,
            }),
            ..Request::new("fix the cart badge", Entrance::Chat)
        };
        assert!(matches!(a.direct(wrong), Decision::Asked(_)));
        let msg = Request {
            not: Some(Not {
                session: SESSION.into(),
                undo: Undo::Message {
                    message: fake::MESSAGE.into(),
                },
            }),
            ..Request::new("tell the checkout one to use cents", Entrance::Chat)
        };
        a.direct(msg);
        let routes: Vec<Route> = s
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|(_, r)| r.clone())
            .collect();
        assert_eq!(
            routes,
            [
                Route::Continue {
                    session: SESSION.into(),
                    act: crate::direction::Act::Stop
                },
                Route::Withdraw {
                    session: SESSION.into(),
                    message: fake::MESSAGE.into()
                }
            ]
        );
        assert!(
            r.asked.lock().unwrap().iter().all(|q| q.not.is_some()),
            "routed with the session excluded"
        );
    }

    /// A request this side cannot read, or out of bounds, does nothing.
    #[test]
    fn a_newer_or_unfit_request_is_refused_and_nothing_runs() {
        let (a, r, s) = action(start(), false);
        let newer = Request {
            needs: vec!["somethingNew".into()],
            ..Request::new("fix it", Entrance::Terminal)
        };
        assert!(matches!(a.direct(newer), Decision::Refused(x) if x.code == "unknown_command"));
        assert!(
            matches!(a.direct(Request::new("", Entrance::Terminal)), Decision::Refused(x) if x.code == "bad_request")
        );
        assert!(r.asked.lock().unwrap().is_empty() && s.asked.lock().unwrap().is_empty());
    }
}
