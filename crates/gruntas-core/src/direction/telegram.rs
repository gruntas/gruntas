//! The Telegram entrance's screens (R-DIR-14, D12, D14, D17, D18, D19): what
//! the chat says for each decision, its buttons, what a press of one asks
//! the action next, a session's outcome, and the pinned count. Pure: the
//! daemon's chat routing (gruntas-harness `sync::chat_route`) sends and
//! edits the messages: a new one for whatever has buttons, as an edit's are
//! not shown, and one for each end of a session.
//!
//! - A start asked first: `Start "<title>" in <project>?` with `[Start]
//!   [Somewhere else]`; then `Started in <project> · <title>` with `[Stop]
//!   [Wrong place]`.
//! - A message: `Sent to "<title>"` with `[Not that one]`. A session named
//!   by words alone is a `session` question with one choice, its title: one
//!   tap confirms it (D5, rule 2).
//! - A turn's end: how the work stands, the title and the project; the end
//!   of the agent's own last answer; and the PR's link, once. With `[Follow
//!   up]`. `✓ PR ready` while its PR is open, saying `Updated PR #N` when
//!   this turn added to it; `✓ Done` only when nothing is left to deliver:
//!   no changes and no open PR, or a merged one; `✓ Branch ready` pushed with
//!   no sign-in to open the PR; `✗ No PR yet` when that failed.
//! - Failed and crashed: the same line, why under it, and no `[Follow up]`,
//!   with the link of a PR still open. A reply to a failed one continues it;
//!   nothing reads a crashed one's messages, and its fix is attach.
//! - Cut short and taken up again: `↻ Restarted · <title> · <project>`, why
//!   under it, with `[Stop]`. Failed after that too: as failed, with `[Try
//!   again]`.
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
use super::hooks::{End, HeldSession, Outcome, Pr, Stands};
use super::{choice, Act, Answer, AskKind, Asked, Decision, SessionRef, SessionState};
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
    /// `[Try again]`: a failure's one button, the same sentence again; on
    /// work gruntas gave up on, the session told to go on.
    TryAgain,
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
            "follow" => Tap::FollowUp,
            other => Tap::Pick(other.strip_prefix("pick:")?.parse().ok().filter(|i| usize::from(*i) < MAX_BUTTONS)?),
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
        Said { text: text.into(), buttons }
    }

    /// The buttons' texts, in order.
    pub fn labels(&self) -> Vec<String> {
        self.buttons.iter().map(|b| b.text.clone()).collect()
    }
}

fn button(tap: Tap, text: &str) -> Button {
    Button { tap, text: cut(&clean(text), MAX_SHORT) }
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
    if s.chars().count() <= most { s.to_string() } else { s.chars().take(most - 1).chain(std::iter::once('…')).collect() }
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
    let machine = s.machine.as_deref().map(|m| cut(&clean(m), MAX_SHORT)).filter(|m| !m.is_empty());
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
            Said::new(text, vec![button(Tap::Stop, "Stop"), button(Tap::WrongPlace, "Wrong place")])
        }
        Decision::Sent(s) => match s.act {
            Act::Message if s.message.is_some() => Said::new(format!("Sent to \"{}\"", title(s)), vec![button(Tap::NotThatOne, "Not that one")]),
            Act::Message | Act::Unknown => Said::new(format!("Sent to \"{}\"", title(s)), Vec::new()),
            Act::Stop => Said::new(format!("Stopped \"{}\". Its work is kept", title(s)), Vec::new()),
            Act::Withdraw if s.message.is_some() => Said::new(format!("Took back your message to \"{}\"", title(s)), Vec::new()),
            Act::Withdraw => Said::new(format!("Nothing to take back from \"{}\"", title(s)), Vec::new()),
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
        AskKind::ConfirmStart => Said::new(question, vec![button(Tap::Start, "Start"), button(Tap::Elsewhere, "Somewhere else")]),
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
                [only] if a.kind == AskKind::Session => format!("{question}\n{}", line(&only.label)),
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
        (AskKind::ConfirmStart, Tap::Elsewhere) => (AskKind::ConfirmStart, choice::ELSEWHERE.to_string()),
        (AskKind::Project | AskKind::Session | AskKind::NewOrReply | AskKind::ConfirmStopAll, Tap::Pick(i)) => (a.kind, a.choices.get(usize::from(i))?.id.clone()),
        _ => return None,
    };
    Some(Answer { kind, choice })
}

/// What a question says once it was answered with `what`: a button's text,
/// or what the person typed. Any other line, once a button of it was used.
pub fn chosen(text: &str, what: &str) -> String {
    format!("{text}\n→ {}", cut(&clean(what), MAX_SHORT))
}

/// Whether `text`, a message of its own, says yes or no to a start asked
/// about, and which: one of these words alone, whatever its case, and
/// nothing more than a full stop or `!` after it.
pub fn yes_or_no(text: &str) -> Option<bool> {
    match text.trim().trim_end_matches(['.', '!']).trim_end().to_lowercase().as_str() {
        "yes" | "sure" | "yep" => Some(true),
        "no" | "nope" => Some(false),
        _ => None,
    }
}

/// The most lines and characters of the agent's own words an end carries.
const MAX_SAID_LINES: usize = 4;
const MAX_SAID: usize = 400;

/// The end of `said`, the agent's last answer: its last few lines, each
/// cleaned as any wire string is. Cut, it starts on a word, after a `…`.
/// None when nothing is left to read.
pub fn said_last(said: &str) -> Option<String> {
    let lines: Vec<String> = said.lines().filter(|l| !l.trim_start().starts_with("```")).map(clean).filter(|l| !l.is_empty()).collect();
    let mut room = MAX_SAID;
    let mut last: Vec<String> = Vec::new();
    let mut whole = lines.len() <= MAX_SAID_LINES;
    for l in lines.iter().rev().take(MAX_SAID_LINES) {
        let long = l.chars().count();
        if long > room {
            whole = false;
            // Its end, when no line after it says enough.
            if last.is_empty() {
                let end: String = l.chars().skip(long - room).collect();
                last.push(end.split_once(' ').map_or(end.clone(), |(_, from)| from.to_string()));
            }
            break;
        }
        room -= long;
        last.push(l.clone());
    }
    last.reverse();
    let text = last.join("\n");
    text.chars().any(char::is_alphanumeric).then(|| if whole { text } else { format!("… {text}") })
}

/// The PR's number, from its link's last part.
fn pr_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

/// A session's outcome (D14, D15), said where the work was asked: how its
/// work stands after a turn, what the agent said, and its PR; stopped;
/// failed or crashed, and why.
/// `title` and `project` are the held session's (`HeldSession`).
pub fn outcome(o: &Outcome, title: &str, project: &str) -> Said {
    let crashed_title = title;
    let (title, project) = (cut(&clean(title), super::words::MAX_TITLE), cut(&clean(project), MAX_SHORT));
    let why = o.ended.reason.as_deref().map(line).filter(|r| !r.is_empty());
    // Whatever else is said, a PR that is open is.
    let open = open_pr(o).map(|url| format!("\nIts PR is open: {url}")).unwrap_or_default();
    match o.ended.end {
        End::Done => {
            let (how, under) = finished(o);
            let text = std::iter::once(format!("{how} · {title} · {project}")).chain(under).collect::<Vec<_>>().join("\n");
            Said::new(text, vec![button(Tap::FollowUp, "Follow up")])
        }
        End::Stopped => Said::new(format!("Stopped · {title} · {project}. Its work is kept"), vec![button(Tap::FollowUp, "Follow up")]),
        End::Crashed => {
            let r = super::failure::crashed(crashed_title);
            let why = why.map(|r| format!("{r}. ")).unwrap_or_default();
            Said::new(format!("✗ Crashed · {title} · {project}{open}\n{why}Its work is kept. {}:\n{}", r.fix.label, line(&r.fix.command)), Vec::new())
        }
        End::Resumed => {
            let why = why.map(|r| format!("\n{r}")).unwrap_or_default();
            Said::new(format!("↻ Restarted · {title} · {project}{why}"), vec![button(Tap::Stop, "Stop")])
        }
        // Why, in one line, as the terminal says it (D18).
        End::Failed | End::GaveUp | End::Unknown => {
            let again = if o.ended.end == End::GaveUp { vec![button(Tap::TryAgain, "Try again")] } else { Vec::new() };
            let why = why.map(|r| format!("\n{r}")).unwrap_or_default();
            Said::new(format!("✗ Failed · {title} · {project}{why}{open}"), again)
        }
    }
}

/// How the work of a turn that finished stands, and the lines under it: what
/// the agent said, what came of the PR, and its link, once. Never Done while
/// a PR is open or something is left to deliver.
fn finished(o: &Outcome) -> (&'static str, Vec<String>) {
    let (open, link) = (open_pr(o), pr_link(o));
    let named = link.as_deref().and_then(pr_number).map_or_else(|| "the PR".to_string(), |n| format!("PR #{n}"));
    // Its own link to the PR goes: the message has it once.
    let said = o.ended.said.as_deref().map(|s| link.as_deref().map_or(s.to_string(), |url| s.replace(url, &named))).and_then(|s| said_last(&s));
    let how = match &o.pr {
        _ if open.is_some() => "✓ PR ready",
        Pr::Opened { .. } | Pr::Updated { .. } => "✓ PR ready",
        Pr::NoSignIn { .. } => "✓ Branch ready",
        Pr::Failed(_) => "✗ No PR yet",
        Pr::Unknown => "✓ Finished",
        Pr::NoChanges | Pr::NotDone => "✓ Done",
    };
    let note = match &o.pr {
        Pr::NoChanges if link.is_some() && open.is_none() => Some("Its PR is merged".to_string()),
        Pr::NoChanges if open.is_none() => Some("Nothing changed, so no PR".into()),
        Pr::NoChanges if said.is_none() => Some(format!("Nothing new for {named}")),
        // Its branch is pushed, so the open one has it.
        Pr::NoSignIn { .. } if open.is_some() => Some(format!("Pushed. No GitHub sign-in there, so {named} was not looked at")),
        Pr::NoSignIn { command, .. } => Some(format!("Pushed. No GitHub sign-in there, so open the PR with:\n{}", line(command))),
        Pr::Failed(r) => Some(format!("{}:\n{}", line(&r.line), line(&r.fix.command))),
        _ => None,
    };
    let said = match (&o.pr, said) {
        (Pr::Updated { .. }, Some(s)) => Some(format!("Updated {named}: {s}")),
        (Pr::Updated { .. }, None) => Some(format!("Updated {named}")),
        (_, s) => s,
    };
    (how, said.into_iter().chain(note).chain(link).collect())
}

/// `url` when it is a link to a pull request by its number, said exactly as
/// given; none for one that would be cut or changed by cleaning.
fn pull(url: &str) -> Option<String> {
    let said_as_given = url.starts_with("https://") && url.chars().count() <= MAX_LINE && clean(url) == url;
    (said_as_given && url.contains("/pull/") && pr_number(url).is_some()).then(|| url.to_string())
}

/// The link of the session's PR while it is open.
pub fn open_pr(o: &Outcome) -> Option<String> {
    match (&o.stands, &o.pr) {
        (Stands::Open { url }, _) | (_, Pr::Opened { url } | Pr::Updated { url }) => pull(url),
        _ => None,
    }
}

/// The link of the session's PR, open or merged.
pub fn pr_link(o: &Outcome) -> Option<String> {
    open_pr(o).or_else(|| match &o.stands {
        Stands::Merged { url } => pull(url),
        _ => None,
    })
}

/// What a press of `[Follow up]` says: a message to reply to.
pub fn follow_up(held_title: &str) -> String {
    format!("What next for \"{}\"? Reply to this message", cut(&clean(held_title), super::words::MAX_TITLE))
}

/// What unplaced text on a machine that is not the assistant's says (D16):
/// it waits for the assistant, whose machine is away.
pub fn waiting(assistant: Option<&str>) -> String {
    match assistant.map(|m| cut(&clean(m), MAX_SHORT)).filter(|m| !m.is_empty()) {
        Some(m) => format!("Waiting for the assistant. {}", super::failure::assistant_asleep(&m).line),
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
                SessionState::Running | SessionState::Queued | SessionState::Cloning | SessionState::Unknown => c.running += 1,
                SessionState::Ended => {}
            }
        }
        c
    }

    /// The pinned message: `2 need you · 3 ready · 9 running`.
    pub fn pin(&self) -> String {
        format!("{} need you · {} ready · {} running", self.need_you, self.ready, self.running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direction::failure::{self, Failure};
    use crate::direction::fake::{self, OTHER, SESSION};
    use crate::direction::hooks::SessionEnded;
    use crate::direction::Choice;

    fn ids_said(s: &Said) -> bool {
        let all = format!("{} {}", s.text, s.labels().join(" "));
        all.contains(SESSION) || all.contains(OTHER) || all.contains(fake::MESSAGE)
    }

    /// R-DIR-14: each decision's message and buttons, with no id (D19).
    #[test]
    fn r_dir_14_each_decision_says_its_line_and_buttons() {
        let s = said(&fake::started());
        assert_eq!((s.text.as_str(), s.labels()), ("Started in gruntas · Fix the login test", vec!["Stop".to_string(), "Wrong place".into()]));
        let s = said(&fake::sent());
        assert_eq!((s.text.as_str(), s.labels()), ("Sent to \"Fix the login test\"", vec!["Not that one".to_string()]));
        let s = said(&fake::confirm());
        assert_eq!((s.text.as_str(), s.labels()), ("Start \"Fix the login test\" in gruntas?", vec!["Start".to_string(), "Somewhere else".into()]));
        assert_eq!(said(&fake::stopped()).text, "Stopped \"Fix the login test\". Its work is kept");
        assert_eq!(said(&fake::withdrawn()).text, "Took back your message to \"Fix the login test\"");
        assert_eq!(said(&fake::stopped_all()).text, "Stopped 1 session\n+ 2 of yours left running");
        assert_eq!(said(&fake::asked()).labels(), ["gruntas", "cloud"]);
        assert_eq!(said(&fake::pick_session()).labels(), ["Checkout totals are off · shop · 2 h", "Checkout totals are off · shop-api · 10 min"]);
        for d in [fake::started(), fake::queued(), fake::sent(), fake::stopped(), fake::withdrawn(), fake::stopped_all(), fake::asked(), fake::confirm(), fake::pick_session(), fake::unplaced(), Decision::Unknown] {
            let s = said(&d);
            assert!(!ids_said(&s), "D19: {s:?}");
            assert!(s.buttons.len() <= MAX_BUTTONS);
            assert!(s.buttons.iter().all(|b| !b.text.is_empty() && b.text.chars().count() <= MAX_SHORT));
        }
    }

    /// OC04, D19: work taken up again says why, with its stop; work given up
    /// on says why, with a way to try again. No id, path or machine.
    #[test]
    fn oc04_work_taken_up_again_or_given_up_on_says_why() {
        let end = |end, why: &str| outcome(&Outcome { ended: SessionEnded { session: SESSION.into(), branch: "gruntas/x".into(), changed: false, end, reason: Some(why.into()), id: None, said: None, asked: None }, pr: Pr::NotDone, stands: Stands::Unknown }, "Fix the login test", "gruntas");
        let s = end(End::Resumed, "gruntas restarted, so it goes on where it was");
        assert_eq!((s.text.as_str(), s.labels()), ("↻ Restarted · Fix the login test · gruntas\ngruntas restarted, so it goes on where it was", vec!["Stop".to_string()]));
        let s = end(End::GaveUp, "It went quiet for too long again");
        assert_eq!((s.text.as_str(), s.labels()), ("✗ Failed · Fix the login test · gruntas\nIt went quiet for too long again", vec!["Try again".to_string()]));
        assert_eq!(s.buttons[0].tap, Tap::TryAgain);
    }

    /// D19: the machine is named only when the work is queued or cloning.
    #[test]
    fn d19_the_machine_is_named_only_when_queued_or_cloning() {
        assert!(!said(&fake::started()).text.contains("studio"));
        assert!(!said(&fake::sent()).text.contains("studio"));
        assert_eq!(said(&fake::queued()).text, "Started in gruntas · Fix the login test\nQueued on studio until a session there ends");
        let Decision::Started(s) = fake::started() else { unreachable!() };
        assert!(said(&Decision::Started(SessionRef { state: SessionState::Cloning, ..s })).text.ends_with("Getting the clone on studio first"));
    }

    /// D5 rule 2, R-DIR-14: a session named by words alone is shown by its
    /// title, and confirmed with one tap.
    #[test]
    fn r_dir_14_a_session_named_by_words_is_confirmed_with_one_tap() {
        let one = Asked { kind: AskKind::Session, question: "Send it to this one?".into(), choices: vec![Choice { id: SESSION.into(), label: "Checkout totals are off".into(), detail: None }] };
        let s = said(&Decision::Asked(one.clone()));
        assert_eq!((s.text.as_str(), s.labels()), ("Send it to this one?\nCheckout totals are off", vec!["Checkout totals are off".to_string()]));
        assert_eq!(answer(&one, s.buttons[0].tap), Some(Answer { kind: AskKind::Session, choice: SESSION.into() }));
    }

    /// A press answers the question it was under, and nothing else.
    #[test]
    fn a_press_answers_its_own_question() {
        let Decision::Asked(confirm) = fake::confirm() else { unreachable!() };
        assert_eq!(answer(&confirm, Tap::Start), Some(Answer { kind: AskKind::ConfirmStart, choice: choice::YES.into() }));
        assert_eq!(answer(&confirm, Tap::Elsewhere), Some(Answer { kind: AskKind::ConfirmStart, choice: choice::ELSEWHERE.into() }));
        assert_eq!(answer(&confirm, Tap::Pick(0)), None);
        let Decision::Asked(r#where) = fake::asked() else { unreachable!() };
        assert_eq!(answer(&r#where, Tap::Pick(1)), Some(Answer { kind: AskKind::Project, choice: "cloud".into() }));
        assert_eq!(answer(&r#where, Tap::Pick(7)), None);
        assert_eq!(answer(&r#where, Tap::Start), None);
        for t in [Tap::Start, Tap::Elsewhere, Tap::Stop, Tap::WrongPlace, Tap::NotThatOne, Tap::Pick(0), Tap::Pick(7), Tap::TryAgain, Tap::FollowUp] {
            assert!(crate::chat::reference_shaped(&t.reference()), "{t:?}");
            assert_eq!(Tap::parse(&t.reference()), Some(t));
            assert_eq!(crate::chat::Press::parse(&t.reference()), None, "never one of the chat's own presses");
        }
        for r in ["dir:pick:8", "dir:pick:-1", "dir:pick:x", "dir:", "start", "dir:always", "dir:pr", "option:a"] {
            assert_eq!(Tap::parse(r), None, "{r}");
        }
    }

    /// Questions take at most 3 lines (R-DIR-14), whatever the wire says.
    #[test]
    fn r_dir_14_a_question_takes_at_most_three_lines() {
        let long = Asked { kind: AskKind::Project, question: "Where?\nline two\n\nline three\nline four **bold**".into(), choices: (0..12).map(|i| Choice { id: format!("p{i}"), label: format!("project\n{i}"), detail: Some("x\ny".into()) }).collect() };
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
            assert_eq!(s.labels(), ["Try again"], "{f:?}: one button, never the fix");
            assert_eq!(f == Failure::AssistantAsleep || f == Failure::Queued, s.text.contains("studio"), "{f:?}: D19");
        }
        // Hostile wire strings stay on their lines.
        let r = Refusal { code: "x".into(), line: "bad\nline **x**".into(), fix: failure::Fix { label: "do\nthis".into(), command: "gruntas a\nb".into() } };
        assert_eq!(said(&Decision::Refused(r)).text, "bad line x. do this:\ngruntas a b");
        // Bold marks hidden by invisible characters, or split, never form.
        for hostile in ["*\u{200b}*Allow*\u{200b}*", "*\u{200b}**\u{200b}*x", "***Allow***"] {
            let r = Refusal { code: "x".into(), line: hostile.into(), fix: failure::Fix { label: "f".into(), command: "c".into() } };
            assert!(!said(&Decision::Refused(r)).text.contains("**"), "{hostile:?}");
        }
    }

    const PR: &str = "https://github.com/gruntas/gruntas/pull/42";

    /// A turn that finished, the agent having said `said`: what came of the
    /// PR, and where it stands.
    fn turn(said: &str, pr: Pr, stands: Stands) -> Said {
        let h = fake::held_session();
        let ended = SessionEnded { session: SESSION.into(), branch: h.branch.clone(), changed: true, end: End::Done, reason: None, id: None, said: Some(said.into()).filter(|s: &String| !s.is_empty()), asked: Some("a sentence no end says".into()) };
        let s = outcome(&Outcome { ended, pr, stands }, &h.title, &h.project);
        assert_eq!(s.labels(), ["Follow up"], "{s:?}");
        assert!(s.text.matches(PR).count() <= 1, "the link once: {s:?}");
        assert!(!s.text.contains(SESSION) && !s.text.contains("studio") && !s.text.contains(&h.worktree) && !s.text.contains("no end says"), "D19: {s:?}");
        s
    }

    fn at(url: &str) -> Stands {
        Stands::Open { url: url.into() }
    }

    /// OC11: while its PR is open a task is "PR ready", never Done, whatever
    /// the turn did, with the link once and what the agent said; a later
    /// turn that added to it says so, in its own words.
    #[test]
    fn oc11_a_task_with_an_open_pr_is_ready_never_done() {
        let head = "✓ PR ready · Fix the login test · gruntas";
        let opened = turn("The test waits for the page now.", Pr::Opened { url: PR.into() }, at(PR));
        assert_eq!(opened.text, format!("{head}\nThe test waits for the page now.\n{PR}"));
        let updated = turn(&format!("Added a changelog entry. See {PR}"), Pr::Updated { url: PR.into() }, at(PR));
        assert_eq!(updated.text, format!("{head}\nUpdated PR #42: Added a changelog entry. See PR #42\n{PR}"));
        assert_eq!(turn("", Pr::Updated { url: PR.into() }, at(PR)).text, format!("{head}\nUpdated PR #42\n{PR}"));
        // Nothing changed: what it answered, and the PR all the same.
        assert_eq!(turn("It runs in 2 s.", Pr::NoChanges, at(PR)).text, format!("{head}\nIt runs in 2 s.\n{PR}"));
        assert_eq!(turn("", Pr::NoChanges, at(PR)).text, format!("{head}\nNothing new for PR #42\n{PR}"));
        // What it did could not be pushed: why, and the PR.
        let r = Refusal { code: "x".into(), line: "It left changes it did not commit".into(), fix: failure::Fix { label: "f".into(), command: "gruntas sessions attach x".into() } };
        assert_eq!(turn("Half way.", Pr::Failed(r.clone()), at(PR)).text, format!("{head}\nHalf way.\nIt left changes it did not commit:\ngruntas sessions attach x\n{PR}"));
        // Not delivered at all is not Done either.
        assert_eq!(turn("Half way.", Pr::Failed(r), Stands::None).text, "✗ No PR yet · Fix the login test · gruntas\nHalf way.\nIt left changes it did not commit:\ngruntas sessions attach x");
        let no_sign_in = Pr::NoSignIn { branch: "gruntas/fix".into(), command: "gh pr create --head gruntas/fix".into() };
        assert_eq!(turn("", no_sign_in.clone(), Stands::Unknown).text, "✓ Branch ready · Fix the login test · gruntas\nPushed. No GitHub sign-in there, so open the PR with:\ngh pr create --head gruntas/fix");
        let known = turn("", no_sign_in, at(PR)).text;
        assert!(known.starts_with(head) && known.ends_with(PR) && !known.contains("gh pr create"), "no second PR offered: {known}");
    }

    /// OC11: Done is for work with nothing left to deliver, and says what
    /// the agent said, also when nothing changed.
    #[test]
    fn oc11_done_is_nothing_left_to_deliver() {
        let head = "✓ Done · Fix the login test · gruntas";
        assert_eq!(turn("The test is not flaky: it fails on a real bug.", Pr::NoChanges, Stands::None).text, format!("{head}\nThe test is not flaky: it fails on a real bug.\nNothing changed, so no PR"));
        assert_eq!(turn("", Pr::NoChanges, Stands::Unknown).text, format!("{head}\nNothing changed, so no PR"));
        assert_eq!(turn("Thanks!", Pr::NoChanges, Stands::Merged { url: PR.into() }).text, format!("{head}\nThanks!\nIts PR is merged\n{PR}"));
    }

    /// A PR's link is said only as given: one to a pull request, by its
    /// number, never cut or changed. The work is still not Done.
    #[test]
    fn a_link_that_is_no_pull_requests_is_not_said() {
        for url in [format!("{PR}?{}", "a".repeat(300)), "https://evil.example/x".into(), "https://github.com/a/b/pull/7\u{200b}".into(), "http://github.com/a/b/pull/7".into()] {
            assert_eq!(turn("", Pr::Opened { url: url.clone() }, at(&url)).text, "✓ PR ready · Fix the login test · gruntas", "{url}");
        }
    }

    /// OC11: the end of what the agent said, a few lines, cleaned as any
    /// wire string is.
    #[test]
    fn oc11_an_end_carries_the_last_lines_the_agent_said() {
        assert_eq!(said_last("one\n\ntwo"), Some("one\ntwo".into()));
        assert_eq!(said_last("1\n2\n3\n4\n5\n```\n6\n```").as_deref(), Some("… 3\n4\n5\n6"));
        assert_eq!(said_last("**Done**\u{202e} and\tdusted *\u{200b}*x**").as_deref(), Some("Done and dusted x"));
        for nothing in ["", " \n ", "```\n```", "--"] {
            assert_eq!(said_last(nothing), None, "{nothing:?}");
        }
        let long = said_last(&"many words here ".repeat(200)).unwrap();
        assert!(long.chars().count() <= MAX_SAID + 2 && long.starts_with("… ") && long.ends_with("many words here"), "{long}");
        // A line too long to add is left out whole.
        assert_eq!(said_last(&format!("{}\nThe end", "x ".repeat(300))).as_deref(), Some("… The end"));
    }

    /// OC11: yes and no, and the words for them, only alone.
    #[test]
    fn oc11_yes_and_no_are_words_of_their_own() {
        for (yes, words) in [(true, ["yes", "Yes.", " sure! ", "YEP"]), (false, ["no", "No.", "nope", "Nope!"])] {
            assert!(words.iter().all(|w| yes_or_no(w) == Some(yes)), "{words:?}");
        }
        for w in ["", ".", "yes please", "yes?", "no, in shop", "always", "ok", "y", "start", "yes yes"] {
            assert_eq!(yes_or_no(w), None, "{w}");
        }
    }

    /// Stopped, failed and crashed: why, and a PR still open.
    #[test]
    fn d14_a_broken_turn_says_why_and_the_open_pr() {
        let h = fake::held_session();
        let end = |end, reason: Option<&str>, stands| {
            let ended = SessionEnded { session: SESSION.into(), branch: h.branch.clone(), changed: false, end, reason: reason.map(String::from), id: None, said: None, asked: None };
            outcome(&Outcome { ended, pr: Pr::NotDone, stands }, &h.title, &h.project)
        };
        assert!(end(End::Stopped, None, Stands::Unknown).text.starts_with("Stopped"));
        assert_eq!(end(End::Crashed, None, Stands::Unknown).text, "✗ Crashed · Fix the login test · gruntas\nIts work is kept. Pick it up again:\ngruntas sessions attach 'Fix the login test'");
        assert!(end(End::Crashed, Some("the harness was killed"), Stands::None).text.contains("\nthe harness was killed. Its work is kept"), "why, when it is known");
        assert!(end(End::Crashed, None, at(PR)).text.contains(&format!("\nIts PR is open: {PR}\nIts work is kept")));
        assert_eq!(end(End::Failed, Some("It ran out"), at(PR)).text, format!("✗ Failed · Fix the login test · gruntas\nIt ran out\nIts PR is open: {PR}"));
        for s in [end(End::Crashed, None, at(PR)), end(End::Failed, None, Stands::None)] {
            assert!(!s.text.contains(SESSION) && !s.text.contains("studio") && !s.text.contains(&h.worktree), "D19: {s:?}");
        }
    }

    /// D17: the pinned count.
    #[test]
    fn d17_the_pin_counts_need_you_ready_and_running() {
        let at = |state| HeldSession { state, ..fake::held_session() };
        let held: Vec<HeldSession> = [SessionState::Waiting, SessionState::Failed, SessionState::Idle, SessionState::Idle, SessionState::Idle, SessionState::Running, SessionState::Queued, SessionState::Ended].into_iter().map(at).collect();
        assert_eq!(Counts::of(&held).pin(), "2 need you · 3 ready · 2 running");
    }

    /// D16: unplaced text off the assistant's machine says it waits.
    #[test]
    fn d16_unplaced_text_says_it_waits_for_the_assistant() {
        assert_eq!(waiting(Some("studio")), "Waiting for the assistant. studio is asleep, and the assistant runs there");
        assert_eq!(waiting(None), "Waiting for the assistant. Its machine is away");
    }
}
