//! The Telegram entrance's screens (R-DIR-14, D12, D14, D17, D18, D19): what
//! the chat says for each decision, its buttons, what a press of one asks
//! the action next, a session's outcome, and the pinned count. Pure: the
//! daemon's chat routing (gruntas-harness `sync::chat_route`) sends and
//! edits the messages, one per sentence, edited in place.
//!
//! - A start asked first: `Start "<title>" in <project>?` with `[Start]
//!   [Somewhere else]`; then `Started in <project> · <title>` with `[Stop]
//!   [Wrong place]`.
//! - A message: `Sent to "<title>"` with `[Not that one]`. A session named
//!   by words alone is a `session` question with one choice, its title: one
//!   tap confirms it (D5, rule 2).
//! - Done: `✓ Done · <title> · <project>` with `[Open PR #N] [Follow up]`.
//! - A question: at most 3 lines, its choices as buttons.
//! - A failure: one line, the fix's command alone on the next, and one
//!   button, `[Try again]`. Never a button that runs the fix: a fix is a
//!   terminal command, and a tap would run an unsigned sentence with a
//!   terminal's rights (`failure::at_cap`).
//! - The pin (D17): `2 need you · 3 ready · 9 running`.
//!
//! **Screens (D19).** No ids, paths, accounts or models. The machine is
//! named only when the work is queued or cloning (and in the catalog's
//! asleep line). Every string a decision carries came over the wire from
//! another machine: each is cleaned to one line (`lists::clean`), stripped
//! of the relay's bold marks, and held to what a message or a button takes
//! before it is said.

use super::failure::Refusal;
use super::hooks::{End, HeldSession, Outcome, Pr};
use super::{Act, Answer, AskKind, Asked, Decision, SessionRef, SessionState, choice};
use crate::chat::{MAX_BUTTONS, MAX_REFERENCE, MAX_SHORT};

/// The prefix of every reference a route line's button carries: the chat's
/// own presses (`chat::Press`) never start with it.
pub const PREFIX: &str = "dir:";

/// What a route line's button does when pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// `[Start]`: Ask first's yes (D3).
    Start,
    /// `[Somewhere else]`: not in the project routing inferred.
    Elsewhere,
    /// `[Stop]`: stop the session the line started (D11).
    Stop,
    /// `[Wrong place]`: undo the start, and ask again (D12).
    WrongPlace,
    /// `[Not that one]`: withdraw the message, and ask again (D12).
    NotThatOne,
    /// One of a question's choices, by its place among them.
    Pick(u8),
    /// `[Try again]`: a failure's one button, the same sentence again.
    TryAgain,
    /// `[Open PR #N]`: the PR's link.
    OpenPr,
    /// `[Follow up]`: continue the same session (D14).
    FollowUp,
}

impl Tap {
    /// The reference a button carries for it: `dir:` and a short word,
    /// within the chat's `MAX_REFERENCE`.
    pub fn reference(self) -> String {
        let word = match self {
            Tap::Start => "start".to_string(),
            Tap::Elsewhere => "elsewhere".into(),
            Tap::Stop => "stop".into(),
            Tap::WrongPlace => "wrong".into(),
            Tap::NotThatOne => "notthat".into(),
            Tap::Pick(i) => format!("pick:{i}"),
            Tap::TryAgain => "again".into(),
            Tap::OpenPr => "pr".into(),
            Tap::FollowUp => "follow".into(),
        };
        let r = format!("{PREFIX}{word}");
        debug_assert!(r.len() <= MAX_REFERENCE);
        r
    }

    /// The tap a reference names; none for one this build does not know.
    pub fn parse(reference: &str) -> Option<Tap> {
        Some(match reference.strip_prefix(PREFIX)? {
            "start" => Tap::Start,
            "elsewhere" => Tap::Elsewhere,
            "stop" => Tap::Stop,
            "wrong" => Tap::WrongPlace,
            "notthat" => Tap::NotThatOne,
            "again" => Tap::TryAgain,
            "pr" => Tap::OpenPr,
            "follow" => Tap::FollowUp,
            other => Tap::Pick(
                other
                    .strip_prefix("pick:")?
                    .parse()
                    .ok()
                    .filter(|i| usize::from(*i) < MAX_BUTTONS)?,
            ),
        })
    }
}

/// A button: what it does, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub tap: Tap,
    pub text: String,
}

/// What the chat says: the message's text, and its buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    pub buttons: Vec<Button>,
}

impl Said {
    fn new(text: impl Into<String>, buttons: Vec<Button>) -> Said {
        Said {
            text: text.into(),
            buttons,
        }
    }

    /// The buttons' texts, in order.
    pub fn labels(&self) -> Vec<String> {
        self.buttons.iter().map(|b| b.text.clone()).collect()
    }
}

fn button(tap: Tap, text: &str) -> Button {
    Button {
        tap,
        text: cut(&clean(text), MAX_SHORT),
    }
}

/// The most characters of a line that carries something from the wire.
const MAX_LINE: usize = 200;

/// A wire string on one line, without the relay's bold marks: removed
/// after the invisible characters are, and until none is left, so none
/// hidden or split across another forms one.
fn clean(s: &str) -> String {
    let mut s = crate::lists::clean(s);
    while s.contains("**") {
        s = s.replace("**", "");
    }
    s
}

fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        s.to_string()
    } else {
        s.chars()
            .take(most - 1)
            .chain(std::iter::once('…'))
            .collect()
    }
}

/// A wire string as one line of a message.
fn line(s: &str) -> String {
    cut(&clean(s), MAX_LINE)
}

/// A session's title, as the route line quotes it (D7): cleaned, and held
/// to a title's length.
fn title(s: &SessionRef) -> String {
    cut(&clean(&s.title), super::words::MAX_TITLE)
}

fn project(s: &SessionRef) -> String {
    cut(&clean(&s.project), MAX_SHORT)
}

/// The line under a start's route line that names its machine: only when
/// queued or cloning (D19).
fn where_line(s: &SessionRef) -> Option<String> {
    let machine = s
        .machine
        .as_deref()
        .map(|m| cut(&clean(m), MAX_SHORT))
        .filter(|m| !m.is_empty());
    match s.state {
        SessionState::Queued => Some(match (&s.notice, machine) {
            (Some(n), _) => line(&n.line),
            (None, Some(m)) => format!("Queued on {m}"),
            (None, None) => "Queued".into(),
        }),
        SessionState::Cloning => Some(match machine {
            Some(m) => format!("Getting the clone on {m} first"),
            None => "Getting the clone first".into(),
        }),
        _ => None,
    }
}

/// What the chat says for `d` (R-DIR-14): one message, its buttons.
pub fn said(d: &Decision) -> Said {
    match d {
        Decision::Started(s) => {
            let mut text = format!("Started in {} · {}", project(s), title(s));
            if let Some(w) = where_line(s) {
                text = format!("{text}\n{w}");
            }
            Said::new(
                text,
                vec![
                    button(Tap::Stop, "Stop"),
                    button(Tap::WrongPlace, "Wrong place"),
                ],
            )
        }
        Decision::Sent(s) => match s.act {
            Act::Message if s.message.is_some() => Said::new(
                format!("Sent to \"{}\"", title(s)),
                vec![button(Tap::NotThatOne, "Not that one")],
            ),
            Act::Message | Act::Unknown => {
                Said::new(format!("Sent to \"{}\"", title(s)), Vec::new())
            }
            Act::Stop => Said::new(
                format!("Stopped \"{}\". Its work is kept", title(s)),
                Vec::new(),
            ),
            Act::Withdraw if s.message.is_some() => Said::new(
                format!("Took back your message to \"{}\"", title(s)),
                Vec::new(),
            ),
            Act::Withdraw => Said::new(
                format!("Nothing to take back from \"{}\"", title(s)),
                Vec::new(),
            ),
        },
        Decision::StoppedAll(all) => {
            let n = all.stopped.len();
            let mut text = format!("Stopped {n} session{}", if n == 1 { "" } else { "s" });
            if all.left_running > 0 {
                text = format!("{text}\n+ {} of yours left running", all.left_running);
            }
            Said::new(text, Vec::new())
        }
        Decision::Asked(a) => asked(a),
        Decision::Refused(r) => refused(r),
        Decision::Unplaced => Said::new("Over to the assistant", Vec::new()),
        Decision::Unknown => Said::new("This needs a newer gruntas on that machine", Vec::new()),
    }
}

/// A question (R-DIR-14): at most 3 lines, its choices as buttons. Ask
/// first's yes/no is `[Start] [Somewhere else]`: Go ahead is set only at a
/// terminal (D3), so `always` is never offered, and `no` is the message
/// left as it is.
fn asked(a: &Asked) -> Said {
    let question = line(&a.question);
    match a.kind {
        AskKind::ConfirmStart => Said::new(
            question,
            vec![
                button(Tap::Start, "Start"),
                button(Tap::Elsewhere, "Somewhere else"),
            ],
        ),
        AskKind::Unknown => Said::new("This needs a newer gruntas on that machine", Vec::new()),
        AskKind::Project | AskKind::Session | AskKind::NewOrReply | AskKind::ConfirmStopAll => {
            let buttons: Vec<Button> = a
                .choices
                .iter()
                .take(MAX_BUTTONS)
                .enumerate()
                .map(|(i, c)| {
                    let label = clean(&c.label);
                    let text = match c.detail.as_deref().map(clean).filter(|d| !d.is_empty()) {
                        Some(d) => format!("{label} · {d}"),
                        None => label,
                    };
                    button(Tap::Pick(i as u8), &text)
                })
                .filter(|b| !b.text.is_empty())
                .collect();
            // One choice is a confirm (D5, rule 2): the title, said in full
            // above its button, which may be cut.
            let text = match a.choices.as_slice() {
                [only] if a.kind == AskKind::Session => {
                    format!("{question}\n{}", line(&only.label))
                }
                [] => format!("{question}\nReply to this message with your answer"),
                _ => question,
            };
            Said::new(text, buttons)
        }
    }
}

/// A failure (D18): its one line, the fix's command alone on the next, and
/// one button that sends the same sentence again. The fix is never a button
/// that runs it.
fn refused(r: &Refusal) -> Said {
    let head = line(&r.line);
    let label = line(&r.fix.label);
    let command = line(&r.fix.command);
    let text = match (label.is_empty(), command.is_empty()) {
        (_, true) => head,
        (true, false) => format!("{head}\n{command}"),
        (false, false) => format!("{head}. {label}:\n{command}"),
    };
    Said::new(text, vec![button(Tap::TryAgain, "Try again")])
}

/// The answer a press of `tap` gives the question `a`; none for a tap that
/// is not one of its buttons.
pub fn answer(a: &Asked, tap: Tap) -> Option<Answer> {
    let (kind, choice) = match (a.kind, tap) {
        (AskKind::ConfirmStart, Tap::Start) => (AskKind::ConfirmStart, choice::YES.to_string()),
        (AskKind::ConfirmStart, Tap::Elsewhere) => {
            (AskKind::ConfirmStart, choice::ELSEWHERE.to_string())
        }
        (
            AskKind::Project | AskKind::Session | AskKind::NewOrReply | AskKind::ConfirmStopAll,
            Tap::Pick(i),
        ) => (a.kind, a.choices.get(usize::from(i))?.id.clone()),
        _ => return None,
    };
    Some(Answer { kind, choice })
}

/// The PR's number, from its link's last part.
fn pr_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// A session's outcome (D14, D15), said where the work was asked: Done
/// with `[Open PR #N] [Follow up]`, or why there is no PR; stopped; failed.
/// `title` and `project` are the held session's (`HeldSession`).
pub fn outcome(o: &Outcome, title: &str, project: &str) -> Said {
    let crashed_title = title;
    let (title, project) = (
        cut(&clean(title), super::words::MAX_TITLE),
        cut(&clean(project), MAX_SHORT),
    );
    let follow = button(Tap::FollowUp, "Follow up");
    match o.ended.end {
        End::Done => {
            let head = format!("✓ Done · {title} · {project}");
            match &o.pr {
                // Offered only for a link `[Open PR #N]` would say.
                Pr::Opened { url } if pr_link(o).is_some() => {
                    let open = pr_number(url)
                        .map_or_else(|| "Open PR".to_string(), |n| format!("Open PR #{n}"));
                    Said::new(head, vec![button(Tap::OpenPr, &open), follow])
                }
                Pr::Opened { .. } => Said::new(head, vec![follow]),
                Pr::NoChanges => {
                    Said::new(format!("{head}\nNothing changed, so no PR"), vec![follow])
                }
                Pr::NoSignIn { command, .. } => Said::new(
                    format!(
                        "{head}\nPushed. No GitHub sign-in there, so open the PR with:\n{}",
                        line(command)
                    ),
                    vec![follow],
                ),
                Pr::Failed(r) => Said::new(
                    format!("{head}\n{}:\n{}", line(&r.line), line(&r.fix.command)),
                    vec![follow],
                ),
                Pr::NotDone | Pr::Unknown => Said::new(head, vec![follow]),
            }
        }
        End::Stopped => Said::new(
            format!("Stopped · {title} · {project}. Its work is kept"),
            vec![follow],
        ),
        End::Crashed => {
            let r = super::failure::crashed(crashed_title);
            Said::new(
                format!("{}:\n{}", line(&r.line), line(&r.fix.command)),
                vec![follow],
            )
        }
        // Why, in one line, as the terminal says it (D18).
        End::Failed | End::Unknown => match o
            .ended
            .reason
            .as_deref()
            .map(clean)
            .filter(|r| !r.is_empty())
        {
            Some(why) => Said::new(
                format!("✗ Failed · {title} · {project}\n{}", line(&why)),
                vec![follow],
            ),
            None => Said::new(format!("✗ Failed · {title} · {project}"), vec![follow]),
        },
    }
}

/// The PR link an outcome carries, for `[Open PR #N]`: only a link to a
/// pull request by its number, said exactly as given; none for one that
/// would be cut or changed by cleaning.
pub fn pr_link(o: &Outcome) -> Option<String> {
    match &o.pr {
        Pr::Opened { url }
            if url.starts_with("https://")
                && url.chars().count() <= MAX_LINE
                && clean(url) == *url
                && url.contains("/pull/")
                && pr_number(url).is_some() =>
        {
            Some(url.clone())
        }
        _ => None,
    }
}

/// What a press of `[Follow up]` says: a message to reply to.
pub fn follow_up(held_title: &str) -> String {
    format!(
        "What next for \"{}\"? Reply to this message",
        cut(&clean(held_title), super::words::MAX_TITLE)
    )
}

/// What unplaced text on a machine that is not the assistant's says (D16):
/// it waits for the assistant, whose machine is away.
pub fn waiting(assistant: Option<&str>) -> String {
    match assistant
        .map(|m| cut(&clean(m), MAX_SHORT))
        .filter(|m| !m.is_empty())
    {
        Some(m) => format!(
            "Waiting for the assistant. {}",
            super::failure::assistant_asleep(&m).line
        ),
        None => "Waiting for the assistant. Its machine is away".into(),
    }
}

/// The pinned count (D17): how many sessions need the person, are ready
/// (their turn done, taking a follow-up), and are running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub need_you: usize,
    pub ready: usize,
    pub running: usize,
}

impl Counts {
    /// Of the held sessions: waiting on the person or failed need them,
    /// idle ones are ready, queued, cloning and running ones run; stopped
    /// ones are not counted.
    pub fn of(held: &[HeldSession]) -> Counts {
        let mut c = Counts::default();
        for h in held {
            match h.state {
                SessionState::Waiting | SessionState::Failed => c.need_you += 1,
                SessionState::Idle => c.ready += 1,
                SessionState::Running
                | SessionState::Queued
                | SessionState::Cloning
                | SessionState::Unknown => c.running += 1,
                SessionState::Ended => {}
            }
        }
        c
    }

    /// The pinned message: `2 need you · 3 ready · 9 running`.
    pub fn pin(&self) -> String {
        format!(
            "{} need you · {} ready · {} running",
            self.need_you, self.ready, self.running
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::Choice;
    use crate::direction::failure::{self, Failure};
    use crate::direction::fake::{self, OTHER, SESSION};
    use crate::direction::hooks::SessionEnded;

    fn ids_said(s: &Said) -> bool {
        let all = format!("{} {}", s.text, s.labels().join(" "));
        all.contains(SESSION) || all.contains(OTHER) || all.contains(fake::MESSAGE)
    }

    /// R-DIR-14: each decision's message and buttons, with no id (D19).
    #[test]
    fn r_dir_14_each_decision_says_its_line_and_buttons() {
        let s = said(&fake::started());
        assert_eq!(
            (s.text.as_str(), s.labels()),
            (
                "Started in gruntas · Fix the login test",
                vec!["Stop".to_string(), "Wrong place".into()]
            )
        );
        let s = said(&fake::sent());
        assert_eq!(
            (s.text.as_str(), s.labels()),
            (
                "Sent to \"Fix the login test\"",
                vec!["Not that one".to_string()]
            )
        );
        let s = said(&fake::confirm());
        assert_eq!(
            (s.text.as_str(), s.labels()),
            (
                "Start \"Fix the login test\" in gruntas?",
                vec!["Start".to_string(), "Somewhere else".into()]
            )
        );
        assert_eq!(
            said(&fake::stopped()).text,
            "Stopped \"Fix the login test\". Its work is kept"
        );
        assert_eq!(
            said(&fake::withdrawn()).text,
            "Took back your message to \"Fix the login test\""
        );
        assert_eq!(
            said(&fake::stopped_all()).text,
            "Stopped 1 session\n+ 2 of yours left running"
        );
        assert_eq!(said(&fake::asked()).labels(), ["gruntas", "cloud"]);
        assert_eq!(
            said(&fake::pick_session()).labels(),
            [
                "Checkout totals are off · shop · 2 h",
                "Checkout totals are off · shop-api · 10 min"
            ]
        );
        for d in [
            fake::started(),
            fake::queued(),
            fake::sent(),
            fake::stopped(),
            fake::withdrawn(),
            fake::stopped_all(),
            fake::asked(),
            fake::confirm(),
            fake::pick_session(),
            fake::unplaced(),
            Decision::Unknown,
        ] {
            let s = said(&d);
            assert!(!ids_said(&s), "D19: {s:?}");
            assert!(s.buttons.len() <= MAX_BUTTONS);
            assert!(
                s.buttons
                    .iter()
                    .all(|b| !b.text.is_empty() && b.text.chars().count() <= MAX_SHORT)
            );
        }
    }

    /// D19: the machine is named only when the work is queued or cloning.
    #[test]
    fn d19_the_machine_is_named_only_when_queued_or_cloning() {
        assert!(!said(&fake::started()).text.contains("studio"));
        assert!(!said(&fake::sent()).text.contains("studio"));
        assert_eq!(
            said(&fake::queued()).text,
            "Started in gruntas · Fix the login test\nQueued on studio until a session there ends"
        );
        let Decision::Started(s) = fake::started() else {
            unreachable!()
        };
        assert!(
            said(&Decision::Started(SessionRef {
                state: SessionState::Cloning,
                ..s
            }))
            .text
            .ends_with("Getting the clone on studio first")
        );
    }

    /// D5 rule 2, R-DIR-14: a session named by words alone is shown by its
    /// title, and confirmed with one tap.
    #[test]
    fn r_dir_14_a_session_named_by_words_is_confirmed_with_one_tap() {
        let one = Asked {
            kind: AskKind::Session,
            question: "Send it to this one?".into(),
            choices: vec![Choice {
                id: SESSION.into(),
                label: "Checkout totals are off".into(),
                detail: None,
            }],
        };
        let s = said(&Decision::Asked(one.clone()));
        assert_eq!(
            (s.text.as_str(), s.labels()),
            (
                "Send it to this one?\nCheckout totals are off",
                vec!["Checkout totals are off".to_string()]
            )
        );
        assert_eq!(
            answer(&one, s.buttons[0].tap),
            Some(Answer {
                kind: AskKind::Session,
                choice: SESSION.into()
            })
        );
    }

    /// A press answers the question it was under, and nothing else.
    #[test]
    fn a_press_answers_its_own_question() {
        let Decision::Asked(confirm) = fake::confirm() else {
            unreachable!()
        };
        assert_eq!(
            answer(&confirm, Tap::Start),
            Some(Answer {
                kind: AskKind::ConfirmStart,
                choice: choice::YES.into()
            })
        );
        assert_eq!(
            answer(&confirm, Tap::Elsewhere),
            Some(Answer {
                kind: AskKind::ConfirmStart,
                choice: choice::ELSEWHERE.into()
            })
        );
        assert_eq!(answer(&confirm, Tap::Pick(0)), None);
        let Decision::Asked(r#where) = fake::asked() else {
            unreachable!()
        };
        assert_eq!(
            answer(&r#where, Tap::Pick(1)),
            Some(Answer {
                kind: AskKind::Project,
                choice: "cloud".into()
            })
        );
        assert_eq!(answer(&r#where, Tap::Pick(7)), None);
        assert_eq!(answer(&r#where, Tap::Start), None);
        for t in [
            Tap::Start,
            Tap::Elsewhere,
            Tap::Stop,
            Tap::WrongPlace,
            Tap::NotThatOne,
            Tap::Pick(0),
            Tap::Pick(7),
            Tap::TryAgain,
            Tap::OpenPr,
            Tap::FollowUp,
        ] {
            assert!(crate::chat::reference_shaped(&t.reference()), "{t:?}");
            assert_eq!(Tap::parse(&t.reference()), Some(t));
            assert_eq!(
                crate::chat::Press::parse(&t.reference()),
                None,
                "never one of the chat's own presses"
            );
        }
        for r in [
            "dir:pick:8",
            "dir:pick:-1",
            "dir:pick:x",
            "dir:",
            "start",
            "dir:always",
            "option:a",
        ] {
            assert_eq!(Tap::parse(r), None, "{r}");
        }
    }

    /// Questions take at most 3 lines (R-DIR-14), whatever the wire says.
    #[test]
    fn r_dir_14_a_question_takes_at_most_three_lines() {
        let long = Asked {
            kind: AskKind::Project,
            question: "Where?\nline two\n\nline three\nline four **bold**".into(),
            choices: (0..12)
                .map(|i| Choice {
                    id: format!("p{i}"),
                    label: format!("project\n{i}"),
                    detail: Some("x\ny".into()),
                })
                .collect(),
        };
        let s = said(&Decision::Asked(long));
        assert_eq!(s.text.lines().count(), 1, "{s:?}");
        assert!(!s.text.contains("**"));
        assert_eq!(s.buttons.len(), MAX_BUTTONS);
        assert!(s.buttons.iter().all(|b| !b.text.contains('\n')));
        for d in [fake::asked(), fake::confirm(), fake::pick_session()] {
            assert!(said(&d).text.lines().count() <= 3);
        }
    }

    /// D18: a failure is one line, the command alone on its own line, and
    /// one button, which never runs the fix.
    #[test]
    fn d18_a_failure_is_one_line_and_one_button() {
        for f in Failure::ALL {
            let r = failure::example(f);
            let s = said(&Decision::Refused(r.clone()));
            let lines: Vec<&str> = s.text.lines().collect();
            assert_eq!(lines.len(), 2, "{f:?}: {s:?}");
            assert!(lines[0].starts_with(&r.line), "{f:?}");
            assert_eq!(lines[1], r.fix.command, "{f:?}: the command alone");
            assert_eq!(
                s.labels(),
                ["Try again"],
                "{f:?}: one button, never the fix"
            );
            assert_eq!(
                f == Failure::AssistantAsleep || f == Failure::Queued,
                s.text.contains("studio"),
                "{f:?}: D19"
            );
        }
        // Hostile wire strings stay on their lines.
        let r = Refusal {
            code: "x".into(),
            line: "bad\nline **x**".into(),
            fix: failure::Fix {
                label: "do\nthis".into(),
                command: "gruntas a\nb".into(),
            },
        };
        assert_eq!(
            said(&Decision::Refused(r)).text,
            "bad line x. do this:\ngruntas a b"
        );
        // Bold marks hidden by invisible characters, or split, never form.
        for hostile in [
            "*\u{200b}*Allow*\u{200b}*",
            "*\u{200b}**\u{200b}*x",
            "***Allow***",
        ] {
            let r = Refusal {
                code: "x".into(),
                line: hostile.into(),
                fix: failure::Fix {
                    label: "f".into(),
                    command: "c".into(),
                },
            };
            assert!(
                !said(&Decision::Refused(r)).text.contains("**"),
                "{hostile:?}"
            );
        }
    }

    /// D14, D15: Done with Open PR #N and Follow up; or why there is none.
    #[test]
    fn d14_done_says_the_pr_and_follow_up() {
        let h = fake::held_session();
        let ended = SessionEnded {
            session: SESSION.into(),
            branch: h.branch.clone(),
            changed: true,
            end: End::Done,
            reason: None,
        };
        let o = Outcome {
            ended: ended.clone(),
            pr: Pr::Opened {
                url: "https://github.com/gruntas/gruntas/pull/42".into(),
            },
        };
        let s = outcome(&o, &h.title, &h.project);
        assert_eq!(
            (s.text.as_str(), s.labels()),
            (
                "✓ Done · Fix the login test · gruntas",
                vec!["Open PR #42".to_string(), "Follow up".into()]
            )
        );
        assert_eq!(
            pr_link(&o).as_deref(),
            Some("https://github.com/gruntas/gruntas/pull/42")
        );
        // Only a pull request's link, by its number, as given: never cut
        // or changed.
        for url in [
            format!(
                "https://github.com/gruntas/gruntas/pull/42?{}",
                "a".repeat(300)
            ),
            "https://evil.example/x".into(),
            "https://github.com/a/b/pull/7\u{200b}".into(),
            "http://github.com/a/b/pull/7".into(),
        ] {
            let o = Outcome {
                ended: ended.clone(),
                pr: Pr::Opened { url: url.clone() },
            };
            assert_eq!(pr_link(&o), None, "{url}");
            assert_eq!(
                outcome(&o, &h.title, &h.project).labels(),
                ["Follow up"],
                "no button that would open nothing: {url}"
            );
        }
        let none = outcome(
            &Outcome {
                ended: ended.clone(),
                pr: Pr::NoChanges,
            },
            &h.title,
            &h.project,
        );
        assert_eq!(none.labels(), ["Follow up"]);
        let no_sign_in = outcome(
            &Outcome {
                ended: ended.clone(),
                pr: Pr::NoSignIn {
                    branch: h.branch.clone(),
                    command: "gh pr create --head gruntas/fix".into(),
                },
            },
            &h.title,
            &h.project,
        );
        assert!(
            no_sign_in
                .text
                .ends_with("\ngh pr create --head gruntas/fix"),
            "{no_sign_in:?}"
        );
        let stopped = outcome(
            &Outcome {
                ended: SessionEnded {
                    end: End::Stopped,
                    ..ended.clone()
                },
                pr: Pr::NotDone,
            },
            &h.title,
            &h.project,
        );
        assert!(stopped.text.starts_with("Stopped"));
        for o in [
            o,
            Outcome {
                ended: SessionEnded {
                    end: End::Crashed,
                    ..ended
                },
                pr: Pr::NotDone,
            },
        ] {
            let s = outcome(&o, &h.title, &h.project);
            assert!(
                !s.text.contains(SESSION)
                    && !s.text.contains("studio")
                    && !s.text.contains(&h.worktree),
                "D19: {s:?}"
            );
        }
    }

    /// D17: the pinned count.
    #[test]
    fn d17_the_pin_counts_need_you_ready_and_running() {
        let at = |state| HeldSession {
            state,
            ..fake::held_session()
        };
        let held: Vec<HeldSession> = [
            SessionState::Waiting,
            SessionState::Failed,
            SessionState::Idle,
            SessionState::Idle,
            SessionState::Idle,
            SessionState::Running,
            SessionState::Queued,
            SessionState::Ended,
        ]
        .into_iter()
        .map(at)
        .collect();
        assert_eq!(Counts::of(&held).pin(), "2 need you · 3 ready · 2 running");
    }

    /// D16: unplaced text off the assistant's machine says it waits.
    #[test]
    fn d16_unplaced_text_says_it_waits_for_the_assistant() {
        assert_eq!(
            waiting(Some("studio")),
            "Waiting for the assistant. studio is asleep, and the assistant runs there"
        );
        assert_eq!(
            waiting(None),
            "Waiting for the assistant. Its machine is away"
        );
    }
}
