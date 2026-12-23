//! The terminal entrance to Direction's one action (the Direction spec, D1,
//! D3, D11, D12, D18, D19; R-DIR-9, R-DIR-12): `gruntas sessions new
//! "<sentence>"`, `sessions stop [<words>|--all]` and `sessions message
//! <words> "<text>"` hand a sentence to the action, with the intent the
//! command settled (`Intent`), and say what it decided. `attach` and `take`
//! name a session by its words here too ([`resolve`]).
//!
//! - **Questions.** An `asked` decision is put to the person with the
//!   three inputs (`input`), and the same request is sent again with the
//!   answer added. Each is answered by a flag first, so nothing blocks an
//!   agent: `--yes` (Ask first's yes/no, `stop --all`'s), `--project`
//!   (`Where?`), `--session` (which session). With no terminal and no
//!   flag, a question fails `needs_answer`, naming the flag.
//! - **Ask first (D3).** `? Start "<title>" in <project>? [Y/n]`; n asks
//!   `? Where instead?` (the `elsewhere` choice). From the fifth start,
//!   when the action offers `always`, the terminal's question is a
//!   pick-one: `Yes · Yes, and stop asking · No`.
//! - **Go ahead (D3).** A start no Ask-first question came before is a Go
//!   ahead start: it is remembered for 60 seconds ([`GO_AHEAD`]), and a stop
//!   of that session within them asks `? Ask before starting from now on?
//!   [y/N]`.
//! - **Screens (D19).** The project and the title, never an id, path,
//!   account or model; the machine only in the after-line, or when queued
//!   or cloning. Every string a decision carries is cleaned to one line
//!   first ([`cleaned`]). A refusal is one short line and its command alone
//!   on its own line (D18).
//!
//! The action is the daemon's ([`action`]: U11's local path, over its
//! unix socket, `ClientFrame::Direction`), and so is naming ([`namer`]:
//! U02's, over the daemon's view of every machine's sessions). A debug
//! build's tests stand a fake in for it (`GRUNTAS_TEST_DIRECTION`).

use super::Ctx;
use super::input;
use crate::output::problem::{Problem, Question};
use crate::output::{self, Format, ui};
use gruntas_api::{Error, fail};
use gruntas_client::direction::hooks::{Action, Named, Namer};
use gruntas_client::direction::{
    Act, Answer, AskKind, Asked, Choice, Decision, Entrance, Intent, MAX_ANSWERS, Origin, Refusal,
    Request, SessionRef, SessionState, StoppedAll, choice, words,
};
use gruntas_client::lists::clean;
use gruntas_client::shell::operand;
use serde_json::{Value, json};

/// How long after a Go ahead start its stop asks whether to ask first from
/// now on (D3).
pub(crate) const GO_AHEAD: std::time::Duration = std::time::Duration::from_secs(60);

/// What the command asks the action for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    New,
    Stop,
    Message,
}

/// The request `gruntas sessions <verb>` sends for its words and flags,
/// from `folder` (the terminal's, or `--cwd`), inside the registered
/// session `origin` when it runs in one (an agent's shell). Each command
/// settles its intent (D5): new is always new work; stop and stop --all
/// and message are theirs.
pub(crate) fn request(
    verb: Verb,
    args: &[String],
    f: &super::flags::Flags,
    folder: Option<String>,
    origin: Option<Origin>,
) -> Result<Request, Error> {
    let words = args.join(" ");
    let mut r = Request::new(String::new(), Entrance::Terminal);
    let answer = |r: &mut Request, kind: AskKind, choice: &str| {
        r.answers.push(Answer {
            kind,
            choice: choice.into(),
        })
    };
    match verb {
        Verb::New => {
            if clean(&words).is_empty() {
                return Err(
                    Problem::new("missing_argument", "Say what the session should do")
                        .fix("Like this", "gruntas sessions new 'fix the login test'")
                        .into(),
                );
            }
            r.sentence = words;
            r.intent = Some(Intent::New);
            r.folder = folder;
            r.wait = f.wait;
            if !f.project.trim().is_empty() {
                r.project = Some(f.project.trim().to_string());
                answer(&mut r, AskKind::Project, f.project.trim());
            }
            // `--yes` answers Ask first's question when it is asked
            // (`ask`), never ahead: a start it was not asked of is Go
            // ahead's, which says how to stop it (D3).
        }
        Verb::Stop if f.all => {
            if !clean(&words).is_empty() {
                return Err(
                    Problem::new("unexpected_argument", "Stop --all takes no words")
                        .fix(
                            "Stop one session by its words",
                            "gruntas sessions stop <words>",
                        )
                        .into(),
                );
            }
            r.intent = Some(Intent::StopAll);
            if f.yes {
                answer(&mut r, AskKind::ConfirmStopAll, choice::YES);
            }
        }
        Verb::Stop => {
            // No words: the focus (D12).
            r.sentence = clean(&words);
            r.intent = Some(Intent::Stop);
            r.folder = folder;
        }
        Verb::Message => {
            let [to, text @ ..] = args else {
                return Err(message_usage());
            };
            let text = text.join(" ");
            if clean(to).is_empty() || clean(&text).is_empty() {
                return Err(message_usage());
            }
            r.sentence = text;
            r.intent = Some(Intent::Message { to: clean(to) });
            r.folder = folder;
        }
    }
    if !f.session.trim().is_empty() {
        answer(&mut r, AskKind::Session, f.session.trim());
    }
    r.origin = origin;
    // A stop expires an hour after it was sent (D11): its machine judges.
    if matches!(r.intent, Some(Intent::Stop | Intent::StopAll)) {
        r.sent_at_ms = Some(super::sessions::now_ms());
    }
    if let Some(why) = r.unfit() {
        return Err(fail("bad_args", output::fix::capitalised(&why)));
    }
    Ok(r)
}

fn message_usage() -> Error {
    Problem::new("missing_argument", "Name the session, then say the message")
        .fix("Like this", "gruntas sessions message checkout 'use cents'")
        .into()
}

/// The action this machine's entrances hand a sentence to: the daemon's
/// (`sync::direction`), over its unix socket. A debug build's tests stand
/// the fake in (`GRUNTAS_TEST_DIRECTION=fake`).
pub(crate) fn action(env: &dyn Fn(&str) -> String) -> Result<Box<dyn Action>, Error> {
    #[cfg(debug_assertions)]
    if env("GRUNTAS_TEST_DIRECTION") == "fake" {
        return Ok(Box::new(testing::Fake {
            log: env("GRUNTAS_TEST_DIRECTION_LOG"),
            stop_all: env("GRUNTAS_TEST_DIRECTION_STOP_ALL"),
        }));
    }
    Ok(Box::new(Daemon::of(env)?))
}

/// Naming (U02) over every machine's sessions, as the daemon holds them:
/// U02's own naming, run here over the daemon's view. A debug build's
/// tests stand a fake in.
pub(crate) fn namer(env: &dyn Fn(&str) -> String) -> Result<Box<dyn Namer>, Error> {
    #[cfg(debug_assertions)]
    if env("GRUNTAS_TEST_DIRECTION") == "fake" {
        return Ok(Box::new(testing::Names));
    }
    let daemon = Daemon::of(env).map_err(|_| namer_dark())?;
    match daemon.call(gruntas_client::direction::LocalCall::Held, None) {
        Ok(gruntas_client::direction::LocalReply::Held { held }) => {
            let held: std::sync::Arc<dyn gruntas_client::direction::HeldSessions> =
                std::sync::Arc::new(Seen(held));
            Ok(Box::new(gruntas_client::direction::routing::Routing::new(
                held,
                Vec::new,
            )))
        }
        _ => Err(namer_dark()),
    }
}

/// The held sessions the daemon said, read-only.
struct Seen(Vec<gruntas_client::direction::HeldSession>);

impl gruntas_client::direction::HeldSessions for Seen {
    fn get(&self, session: &str) -> Option<gruntas_client::direction::HeldSession> {
        self.0.iter().find(|h| h.session == session).cloned()
    }
    fn list(&self) -> Vec<gruntas_client::direction::HeldSession> {
        self.0.clone()
    }
    fn put(&self, _: gruntas_client::direction::HeldSession) {}
    fn remove(&self, _: &str) {}
}

/// This machine's daemon, as an entrance reaches its action.
struct Daemon {
    socket: std::path::PathBuf,
    cwd: String,
}

impl Daemon {
    fn of(env: &dyn Fn(&str) -> String) -> Result<Daemon, Error> {
        let socket =
            gruntas_harness::daemon::socket(env).map_err(|why| fail("no_daemon_dir", why))?;
        let cwd = std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|_| "/".into());
        Ok(Daemon { socket, cwd })
    }

    fn call(
        &self,
        call: gruntas_client::direction::LocalCall,
        wait: Option<std::time::Duration>,
    ) -> Result<gruntas_client::direction::LocalReply, (String, String)> {
        gruntas_harness::sync::direction::call_local(
            &self.socket,
            &self.cwd,
            super::VERSION,
            call,
            wait,
        )
    }
}

/// How long an entrance that waits for the session's turn waits at most.
const TURN_WAIT: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

impl Action for Daemon {
    fn direct(&self, request: Request) -> Decision {
        use gruntas_client::direction::{Fix, LocalCall, LocalReply};
        let wait = request.wait.then_some(TURN_WAIT);
        match self.call(
            LocalCall::Direct {
                request: Box::new(request),
            },
            wait,
        ) {
            Ok(LocalReply::Decided { decision }) => *decision,
            Ok(_) => Decision::Refused(Refusal {
                code: "host_failed".into(),
                line: "This machine's daemon answered something else".into(),
                fix: Fix {
                    label: "Check it".into(),
                    command: "gruntas doctor".into(),
                },
            }),
            Err((code, line)) => {
                let fix = match code.as_str() {
                    "needs_sync" => Fix {
                        label: "Check sync".into(),
                        command: "gruntas doctor".into(),
                    },
                    "needs_updating" => Fix {
                        label: "Restart it on this gruntas".into(),
                        command: "gruntas doctor --fix".into(),
                    },
                    _ => Fix {
                        label: "Start it".into(),
                        command: "gruntas doctor --fix".into(),
                    },
                };
                Decision::Refused(Refusal { code, line, fix })
            }
        }
    }
}

/// Whether `given` is a session's id, or the start of one (8 or more of
/// its hex digits and dashes): taken as it is, as before words, never
/// named (`cli::holder` matches a prefix).
pub(crate) fn id_like(given: &str) -> bool {
    gruntas_client::host_command::session_id_shaped(given)
        || (given.len() >= 8 && given.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
}

/// No naming from the daemon (not running, sync off, or older): a session
/// is named by its id.
fn namer_dark() -> Error {
    Problem::new(
        "needs_updating",
        "Name the session by its id: this machine's daemon does not name sessions yet",
    )
    .fix("See them", "gruntas status")
    .into()
}

/// `gruntas sessions new|stop|message`: the request sent, each question
/// asked and answered, and the decision said.
pub(super) fn run(ctx: &mut Ctx, verb: Verb, args: &[String]) -> Result<(), Error> {
    let folder = if ctx.f.cwd.trim().is_empty() {
        std::env::current_dir()
            .ok()
            .map(|d| d.display().to_string())
    } else {
        Some(ctx.f.cwd.trim().to_string())
    };
    let origin = crate::mcp::enclosing_session(ctx.io.env).map(|r| Origin::Session { session: r.session_id }).filter(|o| matches!(o, Origin::Session { session } if gruntas_client::host_command::session_id_shaped(session)));
    let mut r = request(verb, args, &ctx.f, folder, origin)?;
    let action = action(ctx.io.env)?;
    let (decision, asked_first) = drive(ctx, action.as_ref(), &mut r)?;
    finish(ctx, &r, decision, asked_first)
}

/// The request sent until the action stops asking: each question answered
/// and the request sent again with the answer. Whether an Ask-first
/// question came before the decision rides along (a start without one was
/// Go ahead's).
fn drive(ctx: &mut Ctx, action: &dyn Action, r: &mut Request) -> Result<(Decision, bool), Error> {
    let mut asked_first = false;
    for _ in 0..=MAX_ANSWERS {
        let decision = cleaned(action.direct(r.clone()));
        let Decision::Asked(a) = decision else {
            return Ok((decision, asked_first));
        };
        asked_first |= a.kind == AskKind::ConfirmStart;
        let answer = ask(ctx, &a, r)?;
        r.answers.retain(|b| b.kind != answer.kind);
        r.answers.push(answer);
    }
    Err(fail(
        "asked_too_much",
        "Gruntas kept asking, so nothing was done",
    ))
}

/// One question put to the person, or answered by its flag.
fn ask(ctx: &mut Ctx, a: &Asked, r: &Request) -> Result<Answer, Error> {
    let answer = |kind, choice: &str| {
        Ok(Answer {
            kind,
            choice: choice.into(),
        })
    };
    let pick = |ctx: &mut Ctx, q: &Question, choices: &[Choice]| -> Result<String, Error> {
        Ok(choices[input::select(ctx, q, None)?].id.clone())
    };
    match a.kind {
        AskKind::ConfirmStart => {
            if ctx.f.yes {
                return answer(AskKind::ConfirmStart, choice::YES);
            }
            if offers_always(a) {
                let i = input::select(ctx, &start_pick(a), None)?;
                return answer(AskKind::ConfirmStart, START_PICK[i].0);
            }
            let yes = input::confirm(ctx, &start_yes_no(a), None)?;
            answer(
                AskKind::ConfirmStart,
                if yes { choice::YES } else { choice::ELSEWHERE },
            )
        }
        AskKind::ConfirmStopAll => {
            let yes = input::confirm(
                ctx,
                &Question::yes_no("stop_all", question(a)).flag("--yes"),
                ctx.f.yes.then_some(true),
            )?;
            if !yes {
                return Err(output::errors::cancelled());
            }
            answer(AskKind::ConfirmStopAll, choice::YES)
        }
        AskKind::Project if a.choices.is_empty() => {
            let typed = input::text(
                ctx,
                &Question::text("project", where_question(a, r)).flag("--project"),
                None,
            )?;
            answer(AskKind::Project, typed.trim())
        }
        AskKind::Project => {
            let q = Question::select("project", where_question(a, r), labels(&a.choices))
                .flag("--project");
            let id = pick(ctx, &q, &a.choices)?;
            answer(AskKind::Project, &id)
        }
        AskKind::Session if a.choices.is_empty() => {
            let typed = input::text(
                ctx,
                &Question::text("session", question(a)).flag("--session"),
                None,
            )?;
            answer(AskKind::Session, typed.trim())
        }
        AskKind::Session => {
            let q = Question::select("session", question(a), labels(&a.choices))
                .flag("--session")
                .default("<words>");
            let id = pick(ctx, &q, &a.choices)?;
            answer(AskKind::Session, &id)
        }
        AskKind::NewOrReply => {
            if ctx.f.yes {
                return answer(AskKind::NewOrReply, choice::NEW);
            }
            let q =
                Question::select("new_or_reply", question(a), labels(&a.choices)).flag("--session");
            let id = pick(ctx, &q, &a.choices)?;
            answer(AskKind::NewOrReply, &id)
        }
        AskKind::Unknown => Err(needs_updating()),
    }
}

/// Whether Ask first's question offers `Yes, and stop asking` (D3, from
/// the fifth start).
fn offers_always(a: &Asked) -> bool {
    a.choices.iter().any(|c| c.id == choice::ALWAYS)
}

/// The question as asked, without the `?` the input adds.
fn question(a: &Asked) -> String {
    a.question.trim_end_matches('?').to_string() + "?"
}

/// Ask first's yes/no (D3): `? Start "<title>" in <project>? [Y/n]`.
pub(crate) fn start_yes_no(a: &Asked) -> Question {
    Question::yes_no("start", question(a))
        .default("y")
        .flag("--yes")
}

/// The fifth start's pick-one (D3), in order: each answer, and its label.
/// No asks `Where instead?`, as the yes/no's n does.
const START_PICK: [(&str, &str); 3] = [
    (choice::YES, "Yes"),
    (choice::ALWAYS, "Yes, and stop asking"),
    (choice::ELSEWHERE, "No"),
];

/// From the fifth start (D3): `Yes · Yes, and stop asking · No`.
pub(crate) fn start_pick(a: &Asked) -> Question {
    Question::select("start", question(a), START_PICK.map(|(_, label)| label)).flag("--yes")
}

/// `Where?`, or after an Ask-first no, `Where instead?` (D3).
fn where_question(a: &Asked, r: &Request) -> String {
    if r.answer(AskKind::ConfirmStart) == Some(choice::ELSEWHERE) {
        "Where instead?".into()
    } else {
        question(a)
    }
}

/// A pick-one's labels: a choice's label, and what tells two alike apart.
fn labels(choices: &[Choice]) -> Vec<String> {
    choices
        .iter()
        .map(|c| match &c.detail {
            Some(d) => format!("{} · {d}", c.label),
            None => c.label.clone(),
        })
        .collect()
}

/// This side cannot read what the action did.
fn needs_updating() -> Error {
    Problem::new("needs_updating", "This machine needs updating to do that")
        .fix("Update it", "gruntas upgrade")
        .into()
}

/// `d` with every string it carries cleaned to one printable line, as it
/// came from the wire (the action may be another machine's): a title, a
/// project, a machine, a question, a choice and a refusal's line and fix.
/// What a waited session answered keeps its lines, each cleaned.
pub(crate) fn cleaned(d: Decision) -> Decision {
    let s = |s: String| clean(&s);
    let refusal = |r: Refusal| Refusal {
        code: clean(&r.code),
        line: s(r.line),
        fix: gruntas_client::direction::Fix {
            label: s(r.fix.label),
            command: s(r.fix.command),
        },
    };
    let session = |r: SessionRef| SessionRef {
        title: s(r.title),
        project: s(r.project),
        machine: r.machine.map(s),
        message: r.message.map(s),
        notice: r.notice.map(refusal),
        answered: r
            .answered
            .map(|a| a.lines().map(clean).collect::<Vec<_>>().join("\n")),
        ..r
    };
    match d {
        Decision::Started(r) => Decision::Started(session(r)),
        Decision::Sent(r) => Decision::Sent(session(r)),
        Decision::StoppedAll(a) => Decision::StoppedAll(StoppedAll {
            stopped: a.stopped.into_iter().map(session).collect(),
            unreached: a.unreached.into_iter().map(s).collect(),
            ..a
        }),
        Decision::Asked(a) => Decision::Asked(Asked {
            question: s(a.question),
            choices: a
                .choices
                .into_iter()
                .map(|c| Choice {
                    id: c.id,
                    label: s(c.label),
                    detail: c.detail.map(s),
                })
                .collect(),
            ..a
        }),
        Decision::Refused(r) => Decision::Refused(refusal(r)),
        d => d,
    }
}

/// The words a session is named by in a command: its title's content
/// words, or the title itself when it has none (D7), one shell word.
pub(crate) fn named_by(title: &str) -> String {
    let content = words::content_words(title);
    operand(&if content.is_empty() {
        clean(title)
    } else {
        content.join(" ")
    })
}

/// A refusal as the terminal says it (D18): its line, then its one fix's
/// label over its command, alone on its line.
/// What the terminal shows for `d` (no colour, not a Go ahead start), and
/// whether it is an error's screen: a refusal as its problem, a question
/// as its prompt and choices. For the acceptance script's screen checks.
pub fn terminal_screen(d: &Decision) -> (String, bool) {
    match cleaned(d.clone()) {
        Decision::Refused(r) => (problem(&r).human(false).join("\n"), true),
        Decision::Asked(a) => {
            let mut lines = vec![format!("? {}", a.question)];
            lines.extend(a.choices.iter().map(|c| format!("  {}", c.label)));
            (lines.join("\n"), false)
        }
        d => (
            said(&d, false, false)
                .map(|l| l.join("\n"))
                .unwrap_or_default(),
            false,
        ),
    }
}

pub(crate) fn problem(r: &Refusal) -> Problem {
    let code = if gruntas_client::host_command::slug_shaped(&r.code) {
        r.code.as_str()
    } else {
        "refused"
    };
    Problem::new(code, &r.line).fix(&r.fix.label, &r.fix.command)
}

/// What the terminal prints for a decision that is not a question or a
/// refusal (D19): the route line, which names the title and the project,
/// and after a start the machine and how to follow it; a Go ahead start
/// (`go_ahead`) says how to stop it too. Questions and refusals are said
/// as the inputs and the error screen say them ([`screen`] for the whole).
pub(crate) fn said(d: &Decision, go_ahead: bool, colour: bool) -> Result<Vec<String>, Error> {
    let ok = |s: String| output::success(colour, &s);
    let mut out = Vec::new();
    match d {
        Decision::Started(s) => {
            let follow = || {
                ui::hint_lines(
                    colour,
                    "Follow it",
                    &format!("gruntas sessions attach {}", named_by(&s.title)),
                )
            };
            match (s.state, &s.notice) {
                (SessionState::Queued, notice) => {
                    out.push(ok(format!("Accepted \"{}\" in {}", s.title, s.project)));
                    match notice {
                        Some(n) => {
                            out.push(n.line.clone());
                            out.extend(ui::hint_lines(colour, &n.fix.label, &n.fix.command));
                        }
                        None => out.push(format!(
                            "Queued on {} until a session there ends",
                            s.machine.as_deref().unwrap_or("a machine")
                        )),
                    }
                }
                (SessionState::Cloning, _) => {
                    out.push(ok(format!("Accepted \"{}\" in {}", s.title, s.project)));
                    out.push(format!(
                        "{} gets its clone first",
                        s.machine.as_deref().unwrap_or("Its machine")
                    ));
                    out.extend(follow());
                }
                _ => {
                    let on = s
                        .machine
                        .as_deref()
                        .map(|m| format!(" on {m}"))
                        .unwrap_or_default();
                    out.push(ok(format!("Started \"{}\" in {}{on}", s.title, s.project)));
                    out.extend(follow());
                    if go_ahead {
                        out.push("Stop it with gruntas sessions stop".into());
                    }
                }
            }
            if let Some(a) = &s.answered {
                out.push(String::new());
                out.extend(a.lines().map(str::to_string));
            }
        }
        Decision::Sent(s) => out.push(ok(match (s.act, &s.message) {
            (Act::Stop, _) => format!("Stopped \"{}\" in {}. Its work is kept", s.title, s.project),
            (Act::Withdraw, Some(_)) => format!("Took back the message to \"{}\"", s.title),
            (Act::Withdraw, None) => format!("Nothing to take back from \"{}\"", s.title),
            _ => format!("Sent to \"{}\" in {}", s.title, s.project),
        })),
        Decision::StoppedAll(a) => {
            let n = a.stopped.len();
            out.push(ok(match n {
                0 if a.not_stopped > 0 || !a.unreached.is_empty() => {
                    "Stopped no session gruntas started".into()
                }
                0 => "No session gruntas started is running".into(),
                1 => "Stopped 1 session gruntas started".into(),
                n => format!("Stopped {n} sessions gruntas started"),
            }));
            if a.left_running > 0 {
                out.push(format!("+ {} of yours left running", a.left_running));
            }
            // U03: what was not stopped, and where gruntas could not ask, is
            // said, never dropped silently.
            if a.not_stopped > 0 {
                out.push(match a.not_stopped {
                    1 => "1 session gruntas started still runs: steer kept it, or its stop failed"
                        .into(),
                    n => format!(
                        "{n} sessions gruntas started still run: steer kept them, or a stop failed"
                    ),
                });
            }
            if !a.unreached.is_empty() {
                out.push(unreached(&a.unreached));
                out.push("What runs there is not known to be stopped".into());
            }
        }
        Decision::Refused(r) => return Err(problem(r).into()),
        Decision::Unplaced => {
            return Err(
                Problem::new("unplaced", "Gruntas could not tell where that goes")
                    .fix(
                        "Name the project",
                        "gruntas sessions new --project <project> <sentence>",
                    )
                    .into(),
            );
        }
        Decision::Asked(_) | Decision::Unknown => return Err(needs_updating()),
    }
    Ok(out)
}

/// stop --all's line naming the machines it could not reach, within the
/// CLI's 72 columns: as many names as fit, then `and N more`.
fn unreached(machines: &[String]) -> String {
    let line = |k: usize| {
        let more = machines.len() - k;
        let names = machines[..k].join(", ");
        match (k, more) {
            (0, 1) => "Could not reach 1 machine".into(),
            (0, n) => format!("Could not reach {n} machines"),
            (_, 0) => format!("Could not reach {names}"),
            (_, n) => format!("Could not reach {names} and {n} more"),
        }
    };
    (1..=machines.len())
        .rev()
        .map(line)
        .find(|l| l.chars().count() <= 72)
        .unwrap_or_else(|| line(0))
}

/// The whole screen for a decision, as a person reads it with no colour
/// (its tests' view):
/// what [`said`] prints, a question as the input draws it with its
/// choices, and a refusal as the error screen says it.
#[cfg(test)]
pub(crate) fn screen(d: &Decision) -> String {
    let d = cleaned(d.clone());
    match &d {
        Decision::Asked(a) => {
            let mut out = vec![format!("? {}", question(a))];
            out.extend(labels(&a.choices).into_iter().map(|l| format!("  {l}")));
            out.join("\n")
        }
        d => match said(d, false, false) {
            Ok(lines) => lines.join("\n"),
            Err(e) => Problem::from_error(&e)
                .map(|p| p.human(false).join("\n"))
                .unwrap_or_else(|| e.fix()),
        },
    }
}

/// The decision said, and remembered: a Go ahead start for 60 seconds, a
/// stop of one within them asking whether to ask first from now on.
fn finish(ctx: &mut Ctx, r: &Request, d: Decision, asked_first: bool) -> Result<(), Error> {
    // Go ahead's start: the action asked nobody, `--yes` or not.
    let go_ahead = matches!(&d, Decision::Started(s) if !asked_first && s.state == SessionState::Running)
        && r.intent == Some(Intent::New);
    let human = ctx.format == Format::Human;
    let lines = said(&d, go_ahead, ctx.colour)?;
    let now = super::sessions::now_ms();
    if let Decision::Started(s) = &d
        && go_ahead
    {
        remember(ctx, &s.session, now);
    }
    if human {
        for l in &lines {
            let _ = writeln!(ctx.io.stdout, "{l}");
        }
        let _ = ctx.io.stdout.flush();
    } else {
        let summary = lines
            .first()
            .map(|l| l.trim_start_matches('✓').trim().to_string())
            .unwrap_or_default();
        super::sessions::emit_data(ctx, json!(d), summary)?;
    }
    if let Decision::Sent(s) = &d
        && s.act == Act::Stop
        && recently_started(ctx, &s.session, now)
    {
        forget(ctx);
        let q = Question::yes_no("ask_first", "Ask before starting from now on?").safe_default("n");
        if input::confirm(ctx, &q, None)? {
            ask_first_from_now(ctx)?;
            if human {
                let _ = writeln!(
                    ctx.io.stdout,
                    "{}",
                    output::success(ctx.colour, "Gruntas asks before each start from now on")
                );
            }
        }
    }
    Ok(())
}

/// Turns the dial back to Ask first (D3), U08's setting: set from
/// anywhere, since it only narrows.
fn ask_first_from_now(_ctx: &mut Ctx) -> Result<(), Error> {
    let path = crate::config::global_path()?;
    let home = path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    gruntas_harness::start_settings::set_dial(
        &home,
        gruntas_harness::start_settings::Dial::Ask,
        None,
    )
    .map_err(|e| fail("config_unwritable", e))
}

/// Where the last Go ahead start is remembered, in the daemon's runtime
/// directory: its session id and when, for 60 seconds.
fn remembered(ctx: &Ctx) -> Option<std::path::PathBuf> {
    gruntas_harness::daemon::dir(ctx.io.env)
        .ok()
        .map(|d| d.join("direction-go-ahead.json"))
}

fn remember(ctx: &mut Ctx, session: &str, now_ms: i64) {
    let Some(p) = remembered(ctx) else { return };
    // The daemon's directory may not be made yet.
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(
        &p,
        json!({ "session": session, "atMs": now_ms }).to_string(),
    ) {
        let _ = writeln!(
            ctx.io.stderr,
            "gruntas: a stop of it will not ask whether to ask first from now on ({e})"
        );
    }
}

fn forget(ctx: &Ctx) {
    if let Some(p) = remembered(ctx) {
        let _ = std::fs::remove_file(p);
    }
}

/// Whether `session` was started Go ahead within the last 60 seconds.
fn recently_started(ctx: &Ctx, session: &str, now_ms: i64) -> bool {
    let read = remembered(ctx)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    read.is_some_and(|v| {
        within_go_ahead(v["session"].as_str(), v["atMs"].as_i64(), session, now_ms)
    })
}

/// The D3 rule itself: the stopped session is the one started Go ahead,
/// less than 60 seconds ago.
pub(crate) fn within_go_ahead(
    started: Option<&str>,
    at_ms: Option<i64>,
    stopped: &str,
    now_ms: i64,
) -> bool {
    started == Some(stopped)
        && at_ms.is_some_and(|at| (0..GO_AHEAD.as_millis() as i64).contains(&(now_ms - at)))
}

/// `attach` and `take`'s argument, as words or an id (D7, D11): an id as
/// it is; words named by naming, a pick-one asked when more than one
/// session fits, answered by `--session` too. Ids are never shown.
pub(super) fn resolve(ctx: &mut Ctx, args: &[String], verb: &str) -> Result<Vec<String>, Error> {
    let words = args.join(" ");
    if args.len() == 1 && id_like(&args[0]) {
        return Ok(args.to_vec());
    }
    if clean(&words).is_empty() {
        return Err(
            Problem::new("missing_argument", "Name the session, in its title's words")
                .fix("Like this", format!("gruntas sessions {verb} checkout"))
                .into(),
        );
    }
    let namer = namer(ctx.io.env)?;
    match namer.name(&clean(&words)) {
        Named::One(id) => Ok(vec![id]),
        // `--session` answers the pick-one with words that name one.
        Named::PickOne(_) if !clean(&ctx.f.session).is_empty() => {
            match namer.name(&clean(&ctx.f.session)) {
                Named::One(id) => Ok(vec![id]),
                _ => Err(Problem::new(
                    "no_session",
                    format!("No one session goes by \"{}\"", clean(&ctx.f.session)),
                )
                .fix("See them", "gruntas status")
                .into()),
            }
        }
        Named::PickOne(c) => {
            let now = std::time::Duration::from_secs;
            let shown: Vec<String> = c
                .iter()
                .map(|c| {
                    format!(
                        "{} · {} · {}",
                        clean(&c.title),
                        clean(&c.project),
                        age(now(c.age_secs))
                    )
                })
                .collect();
            let i = input::select(
                ctx,
                &Question::select("session", "Which one?", shown)
                    .flag("--session")
                    .default("<words>"),
                None,
            )?;
            Ok(vec![c[i].session.clone()])
        }
        Named::Ask(_) => Err(Problem::new(
            "no_session",
            format!("No session goes by \"{}\"", clean(&words)),
        )
        .fix("See them", "gruntas status")
        .into()),
    }
}

/// How long ago, as a pick-one tells two alike apart: `2 h`, `10 min`.
pub(crate) fn age(d: std::time::Duration) -> String {
    match d.as_secs() {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86_400 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86_400),
    }
}

/// What a debug build's tests stand in for the action and naming, as U01's
/// fakes answer: the sentence's last word picks the decision
/// (`fake::FakeAction::every_kind`), a command's intent is honoured, and a
/// question answered is not asked again.
#[cfg(debug_assertions)]
pub(crate) mod testing {
    use super::*;
    use gruntas_client::direction::fake::{self, FakeAction};
    use gruntas_client::direction::hooks::Candidate;

    /// `log`, when set, is a file each request is added to, one JSON line
    /// apiece: what the terminal sent, for its tests to read.
    pub(crate) struct Fake {
        pub(crate) log: String,
        /// What a confirmed stop --all answers: `kept` (steer kept one, none
        /// stopped), `unreached` (two machines not asked), `unreached-only`
        /// (none stopped, six long-named machines not asked), else U01's fake.
        pub(crate) stop_all: String,
    }

    /// stop --all's decision for `how`, as [`Fake::stop_all`] reads it.
    pub(crate) fn stopped_all(how: &str) -> Decision {
        match (how, fake::stopped_all()) {
            ("kept", Decision::StoppedAll(a)) => Decision::StoppedAll(StoppedAll {
                stopped: vec![],
                not_stopped: 1,
                ..a
            }),
            ("unreached", Decision::StoppedAll(a)) => Decision::StoppedAll(StoppedAll {
                unreached: vec!["studio".into(), "laptop".into()],
                ..a
            }),
            ("unreached-only", Decision::StoppedAll(a)) => Decision::StoppedAll(StoppedAll {
                stopped: vec![],
                unreached: [
                    "studio-mac-mini",
                    "build-box-in-the-office",
                    "the-long-named-laptop",
                    "laptop",
                    "nas",
                    "pi",
                ]
                .map(String::from)
                .to_vec(),
                ..a
            }),
            (_, d) => d,
        }
    }

    impl Action for Fake {
        fn direct(&self, r: Request) -> Decision {
            if !self.log.is_empty()
                && let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&self.log)
            {
                use std::io::Write as _;
                let _ = writeln!(f, "{}", serde_json::to_string(&r).unwrap_or_default());
            }
            let answered = |k| r.answer(k);
            match &r.intent {
                Some(Intent::StopAll) if answered(AskKind::ConfirmStopAll) == Some(choice::YES) => {
                    stopped_all(&self.stop_all)
                }
                Some(Intent::StopAll) => Decision::Asked(Asked {
                    kind: AskKind::ConfirmStopAll,
                    question: "Stop 1 session gruntas started?".into(),
                    choices: vec![],
                }),
                Some(Intent::Stop)
                    if r.sentence.ends_with("pick") && answered(AskKind::Session).is_none() =>
                {
                    fake::pick_session()
                }
                Some(Intent::Stop) => fake::stopped(),
                Some(Intent::Message { .. }) => fake::sent(),
                _ => {
                    let d = FakeAction::every_kind().direct(r.clone());
                    let last = r
                        .sentence
                        .split_whitespace()
                        .last()
                        .unwrap_or_default()
                        .to_lowercase();
                    let mut d = match (&d, last.as_str()) {
                        (_, "fifth") => match fake::confirm() {
                            Decision::Asked(mut a) => {
                                a.choices.push(Choice {
                                    id: choice::ALWAYS.into(),
                                    label: "Yes, and stop asking".into(),
                                    detail: None,
                                });
                                Decision::Asked(a)
                            }
                            d => d,
                        },
                        (_, "cloning") => Decision::Started(SessionRef {
                            state: SessionState::Cloning,
                            ..fake::session_ref()
                        }),
                        (_, code)
                            if code != "queued"
                                && gruntas_client::direction::Failure::of(code).is_some() =>
                        {
                            fake::refused(
                                gruntas_client::direction::Failure::of(code)
                                    .unwrap_or(gruntas_client::direction::Failure::NoClone),
                            )
                        }
                        _ => d,
                    };
                    if let Decision::Asked(a) = &d {
                        match (a.kind, answered(a.kind)) {
                            (AskKind::ConfirmStart, Some(choice::ELSEWHERE))
                                if answered(AskKind::Project).is_none() =>
                            {
                                d = fake::asked()
                            }
                            (_, Some(_)) => d = fake::started(),
                            _ => {}
                        }
                    }
                    if let Decision::Started(s) = &mut d
                        && r.wait
                    {
                        s.answered = Some(
                            "Fixed it: the test waited on a clock.\nAll 212 tests pass.".into(),
                        );
                    }
                    d
                }
            }
        }
    }

    /// Naming: an id as it is; words ending in `pick` fit the two
    /// checkouts; `nothing` fits none; anything else the fakes' session.
    pub(crate) struct Names;

    impl Namer for Names {
        fn name(&self, words: &str) -> Named {
            if words.ends_with("pick") {
                let c = |session: &str, project: &str, age_secs| Candidate {
                    session: session.into(),
                    title: "Checkout totals are off".into(),
                    project: project.into(),
                    age_secs,
                    state: SessionState::Running,
                };
                return Named::PickOne(vec![
                    c(fake::SESSION, "shop", 7200),
                    c(fake::OTHER, "shop-api", 600),
                ]);
            }
            if words.ends_with("nothing") {
                return Named::Ask(Asked {
                    kind: AskKind::Session,
                    question: "Which session?".into(),
                    choices: vec![],
                });
            }
            Named::One(fake::SESSION.into())
        }
    }
}

/// gruntas_start's result for a decision (R-DIR-13): the say line an
/// agent reads, and the decision as data. It never prompts: a question is
/// said with how to answer it.
pub(crate) fn mcp_result(d: &Decision) -> Result<(String, Value), Error> {
    let d = cleaned(d.clone());
    let say = match &d {
        Decision::Asked(a) if a.kind == AskKind::Project => {
            let choices = a
                .choices
                .iter()
                .map(|c| c.label.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Nothing started. {} {choices}. Call gruntas_start again with project set to one of them.",
                question(a)
            )
        }
        Decision::Asked(a) if a.kind == AskKind::ConfirmStart => format!(
            "Nothing started: {} The person answers this at a terminal, so tell them, or ask them to start it there.",
            question(a)
        ),
        Decision::Asked(a) => format!("Nothing started: {}", question(a)),
        Decision::Refused(r) => return Err(problem(r).into()),
        d => said(d, false, false)?
            .iter()
            .map(|l| l.trim_start_matches('✓').trim_start_matches('→').trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    Ok((say, json!(d)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::failure::{self, Failure};
    use gruntas_client::direction::fake::{self, OTHER, SESSION};

    /// The request `gruntas sessions <verb> …` sends, its flags read as the
    /// command line reads them.
    fn terminal_request(args: &[&str]) -> Request {
        let all: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let (f, positionals, parsed) = super::super::flags::parse(&all);
        parsed.unwrap();
        let verb = match positionals[0].as_str() {
            "new" => Verb::New,
            "stop" => Verb::Stop,
            "message" => Verb::Message,
            v => panic!("{v}"),
        };
        request(verb, &positionals[1..], &f, Some("/src/app".into()), None).unwrap()
    }

    /// U05 (from U01's pending tests): the terminal says each decision with
    /// no id, the after-line names the machine (D19), and stop --all says
    /// how many of the person's own it left running (D11).
    #[test]
    fn u05_the_terminal_says_each_decision_with_no_id_and_names_the_machine_after() {
        for d in [
            fake::started(),
            fake::queued(),
            fake::sent(),
            fake::stopped(),
            fake::stopped_all(),
            fake::asked(),
            fake::confirm(),
            fake::pick_session(),
            fake::refused(Failure::AtCap),
        ] {
            let screen = screen(&d);
            assert!(
                !screen.contains(SESSION) && !screen.contains(OTHER),
                "D19: no ids: {screen}"
            );
            assert!(
                !screen.contains("claude") && !screen.contains("/home"),
                "D19: no model or path: {screen}"
            );
        }
        // The after-line is the start's ✓ line; the attach hint follows it.
        let started = screen(&fake::started());
        assert!(
            started.lines().next().unwrap().contains("studio"),
            "D19: the after-line names the machine: {started}"
        );
        assert!(
            screen(&fake::stopped_all()).contains("+ 2 of yours left running"),
            "D11"
        );
        let r = mcp_result(&fake::asked()).unwrap();
        assert!(r.0.contains("Where?"));
        assert!(r.1.to_string().contains("Where?"));
    }

    /// U03: stop --all says the sessions gruntas started it did not stop
    /// and the machines it could not reach, never dropping them silently;
    /// with none stopped and one kept, it does not say none is running.
    #[test]
    fn u03_stop_all_says_what_it_did_not_stop_and_where_it_could_not_ask() {
        let kept = screen(&testing::stopped_all("kept"));
        assert!(
            kept.starts_with("✓ Stopped no session gruntas started\n"),
            "{kept}"
        );
        assert!(!kept.contains("is running"), "{kept}");
        assert!(
            kept.contains(
                "1 session gruntas started still runs: steer kept it, or its stop failed"
            ),
            "{kept}"
        );
        let two = screen(&Decision::StoppedAll(StoppedAll {
            not_stopped: 2,
            ..StoppedAll::default()
        }));
        assert!(
            two.starts_with(
                "✓ Stopped no session gruntas started\n2 sessions gruntas started still run"
            ),
            "{two}"
        );
        let unreached = screen(&testing::stopped_all("unreached"));
        assert!(
            unreached.contains("✓ Stopped 1 session gruntas started"),
            "{unreached}"
        );
        assert!(
            unreached.contains(
                "Could not reach studio, laptop\nWhat runs there is not known to be stopped"
            ),
            "{unreached}"
        );
        // None stopped, one machine not asked: not "none is running".
        let only = screen(&Decision::StoppedAll(StoppedAll {
            unreached: vec!["studio".into()],
            ..StoppedAll::default()
        }));
        assert_eq!(
            only,
            "✓ Stopped no session gruntas started\nCould not reach studio\nWhat runs there is not known to be stopped"
        );
        // Many long names: as many as fit in 72 columns, then the rest counted.
        let many = screen(&testing::stopped_all("unreached-only"));
        assert!(
            many.starts_with("✓ Stopped no session gruntas started\n"),
            "{many}"
        );
        assert!(
            many.contains("Could not reach studio-mac-mini, build-box-in-the-office and 4 more\n"),
            "{many}"
        );
        assert!(many.lines().all(|l| l.chars().count() <= 72), "{many}");
        assert_eq!(
            super::unreached(&["x".repeat(80)]),
            "Could not reach 1 machine"
        );
        assert_eq!(
            super::unreached(&["x".repeat(80), "y".into()]),
            "Could not reach 2 machines"
        );
        let none = screen(&Decision::StoppedAll(StoppedAll::default()));
        assert_eq!(none, "✓ No session gruntas started is running");
        for s in [kept, unreached] {
            assert!(
                !s.contains(SESSION) && !s.contains(OTHER),
                "D19: no ids: {s}"
            );
        }
    }

    /// Only the queued, cloning and after-line screens name the machine
    /// (D19), and a sent message or stop says the title and the project.
    #[test]
    fn d19_the_machine_is_named_only_after_a_start() {
        assert!(screen(&fake::queued()).contains("studio"));
        for d in [fake::sent(), fake::stopped(), fake::withdrawn()] {
            let s = screen(&d);
            assert!(
                s.contains("Fix the login test") && !s.contains("studio"),
                "{s}"
            );
        }
        assert!(
            screen(&fake::stopped()).contains("Its work is kept"),
            "D11: a stop keeps the worktree and branch"
        );
    }

    #[test]
    fn u05_flags_answer_every_question() {
        let r = terminal_request(&["new", "fix it", "--project", "gruntas", "--yes"]);
        assert_eq!(r.answer(AskKind::Project), Some("gruntas"));
        assert_eq!(
            r.answer(AskKind::ConfirmStart),
            None,
            "--yes answers Ask first when it asks, so Go ahead is told apart"
        );
        assert_eq!(r.entrance, Entrance::Terminal);
        let r = terminal_request(&["stop", "--all", "--yes"]);
        assert_eq!(
            (r.intent.clone(), r.answer(AskKind::ConfirmStopAll)),
            (Some(Intent::StopAll), Some(choice::YES))
        );
        let r = terminal_request(&["stop", "checkout", "--session", "the shop one"]);
        assert_eq!(r.answer(AskKind::Session), Some("the shop one"));
        assert!(terminal_request(&["new", "fix it", "--wait"]).wait);
    }

    #[test]
    fn u05_each_command_says_its_intent() {
        assert_eq!(
            terminal_request(&["new", "stop the login flicker"]).intent,
            Some(Intent::New)
        );
        let stop = terminal_request(&["stop"]);
        assert_eq!(
            (stop.intent.clone(), stop.sentence.as_str()),
            (Some(Intent::Stop), ""),
            "the focus"
        );
        assert!(
            stop.sent_at_ms.is_some() && terminal_request(&["stop", "--all"]).sent_at_ms.is_some(),
            "a stop says when it was sent (D11)"
        );
        assert_eq!(terminal_request(&["new", "fix it"]).sent_at_ms, None);
        assert_eq!(
            terminal_request(&["stop", "the", "checkout", "one"]).sentence,
            "the checkout one"
        );
        let msg = terminal_request(&["message", "checkout", "use cents"]);
        assert_eq!(
            (msg.intent.clone(), msg.sentence.as_str()),
            (
                Some(Intent::Message {
                    to: "checkout".into()
                }),
                "use cents"
            )
        );
        assert_eq!(
            terminal_request(&["new", "fix it"]).folder.as_deref(),
            Some("/src/app"),
            "D5 rule 5: the folder picks the project"
        );
    }

    /// A command missing what it needs fails with one line and one fix,
    /// before anything is sent.
    #[test]
    fn d18_a_command_missing_its_words_says_so_in_one_line() {
        let f = super::super::flags::Flags::default();
        for (verb, args) in [
            (Verb::New, vec![]),
            (Verb::Message, vec!["checkout".to_string()]),
            (Verb::Message, vec![]),
        ] {
            let e = request(verb, &args, &f, None, None).unwrap_err();
            let p = Problem::from_error(&e).unwrap();
            assert!(p.fix.is_some() && p.why.is_none(), "{verb:?}");
        }
        let mut all = super::super::flags::Flags::default();
        all.all = true;
        assert!(
            request(Verb::Stop, &["x".to_string()], &all, None, None).is_err(),
            "stop --all takes no words"
        );
    }

    /// D3: Ask first's yes/no defaults to yes and is answered by --yes;
    /// from the fifth start the pick-one is Yes · Yes, and stop asking · No.
    #[test]
    fn d3_ask_first_and_the_fifth_starts_pick_one() {
        let Decision::Asked(a) = fake::confirm() else {
            unreachable!()
        };
        let q = start_yes_no(&a);
        assert_eq!(
            (q.message.as_str(), q.default.as_deref(), q.flag.as_deref()),
            (
                "Start \"Fix the login test\" in gruntas?",
                Some("y"),
                Some("--yes")
            )
        );
        assert!(!offers_always(&a));
        let mut fifth = a.clone();
        fifth.choices.push(Choice {
            id: choice::ALWAYS.into(),
            label: "Yes, and stop asking".into(),
            detail: None,
        });
        assert!(offers_always(&fifth));
        assert_eq!(
            start_pick(&fifth).choices,
            ["Yes", "Yes, and stop asking", "No"]
        );
        assert_eq!(
            START_PICK.map(|(id, _)| id),
            [choice::YES, choice::ALWAYS, choice::ELSEWHERE],
            "No asks Where instead?"
        );
        // n asks Where instead?
        let mut r = Request::new("fix it", Entrance::Terminal);
        let Decision::Asked(w) = fake::asked() else {
            unreachable!()
        };
        assert_eq!(where_question(&w, &r), "Where?");
        r.answers.push(Answer {
            kind: AskKind::ConfirmStart,
            choice: choice::ELSEWHERE.into(),
        });
        assert_eq!(where_question(&w, &r), "Where instead?");
    }

    /// D3: a stop within 60 seconds of a Go ahead start of the same session
    /// asks; later, or of another session, it does not.
    #[test]
    fn d3_a_stop_within_60_seconds_of_a_go_ahead_start_asks() {
        assert!(within_go_ahead(
            Some(SESSION),
            Some(1_000),
            SESSION,
            1_000 + 59_999
        ));
        assert!(!within_go_ahead(
            Some(SESSION),
            Some(1_000),
            SESSION,
            1_000 + 60_000
        ));
        assert!(!within_go_ahead(Some(SESSION), Some(1_000), OTHER, 2_000));
        assert!(!within_go_ahead(None, None, SESSION, 2_000));
        assert!(
            !within_go_ahead(Some(SESSION), Some(5_000), SESSION, 2_000),
            "a start from the future is not recent"
        );
    }

    /// Every string a decision carries is cleaned before it is said: a
    /// title with an escape or a newline is one plain line.
    #[test]
    fn d19_a_decision_from_the_wire_is_cleaned_before_it_is_said() {
        let hostile = SessionRef {
            title: "Fix\nit\u{1b}[2J".into(),
            project: "shop\r\nX".into(),
            machine: Some("stu\u{202e}dio".into()),
            ..fake::session_ref()
        };
        let s = screen(&Decision::Started(hostile));
        assert!(
            !s.contains('\u{1b}') && !s.contains('\r') && !s.contains('\u{202e}'),
            "{s:?}"
        );
        assert!(s.lines().next().unwrap().contains("Fix it[2J"), "{s}");
        let Decision::Refused(r) = cleaned(Decision::Refused(Refusal {
            line: "a\nb".into(),
            ..failure::example(Failure::NoClone)
        })) else {
            unreachable!()
        };
        assert_eq!(r.line, "a b");
    }

    /// D18: each refusal is a Problem of one line and one fix.
    #[test]
    fn d18_each_refusal_is_one_line_and_its_command() {
        for f in Failure::ALL {
            let s = screen(&fake::refused(f));
            assert_eq!(s.matches('→').count(), 1, "{s}");
            assert!(
                s.lines().any(|l| l.starts_with("    gruntas ")),
                "the command alone on its line: {s}"
            );
        }
    }

    /// A pick-one tells two alike sessions apart by project and age.
    #[test]
    fn d7_a_pick_one_says_project_and_age() {
        let Decision::Asked(a) = fake::pick_session() else {
            unreachable!()
        };
        assert_eq!(
            labels(&a.choices),
            [
                "Checkout totals are off · shop · 2 h",
                "Checkout totals are off · shop-api · 10 min"
            ]
        );
        assert_eq!(age(std::time::Duration::from_secs(7200)), "2 h");
        // An id, or 8 or more of its first characters, is taken as it is.
        for id in [SESSION, "01a0ec7b", "01A0EC7B-0000"] {
            assert!(id_like(id), "{id}");
        }
        for words in ["checkout", "0190f3c", "fix the login test", "deadbeef pick"] {
            assert!(!id_like(words), "{words}");
        }
        assert_eq!(named_by("Fix the login test"), "'fix login test'");
        assert_eq!(named_by("Do it"), "'Do it'");
    }
}
