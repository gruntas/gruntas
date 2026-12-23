//! gruntas_message and gruntas_interrupt (GA05, R-GOD-6): a `message` or
//! `interrupt` host command to the machine that holds the session, carrying
//! this session's origin (an agent's, with its session id, attendance and
//! this machine's name); the target daemon checks it against its `steer`
//! setting and delivers it. The session is named by its id or by words of
//! its title (Direction, R-DIR-13, D7): words are named first, and more
//! than one session fitting comes back as a pick-one to call again with.

use super::super::{Outcome, arguments, this_session};
use gruntas_api::fail;
use gruntas_client::host_command::{HostAnswer, HostCommand, MAX_STEER_TEXT, refusal, slug_shaped};
use gruntas_client::protocol::{Origin, OriginKind, Registration};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct MessageArgs {
    session: String,
    text: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct InterruptArgs {
    session: String,
}

pub(super) fn message(args: &Value) -> Outcome {
    let a: MessageArgs = arguments(args, "gruntas_message takes a session and a text")?;
    if a.text.trim().is_empty() || a.text.len() > MAX_STEER_TEXT {
        return Err(fail(
            "bad_arguments",
            format!("text is what to tell the session: not empty, at most {MAX_STEER_TEXT} bytes"),
        ));
    }
    to_session(
        &a.session,
        &|k| std::env::var(k).unwrap_or_default(),
        |session| {
            let o = origin(here().as_ref(), crate::cli::this_machine());
            let asked = crate::cli::ask_holder(session, |session| HostCommand::Message {
                session,
                text: a.text,
                origin: o,
            })?;
            said(session, asked)
        },
    )
}

pub(super) fn interrupt(args: &Value) -> Outcome {
    let a: InterruptArgs = arguments(args, "gruntas_interrupt takes a session")?;
    to_session(
        &a.session,
        &|k| std::env::var(k).unwrap_or_default(),
        |session| {
            let o = origin(here().as_ref(), crate::cli::this_machine());
            let asked = crate::cli::ask_holder(session, |session| HostCommand::Interrupt {
                session,
                origin: o,
            })?;
            said(session, asked)
        },
    )
}

/// `steer` asked of the session `given` names (its holder, `ask_holder`),
/// or the pick-one said when more than one fits.
fn to_session(
    given: &str,
    env: &dyn Fn(&str) -> String,
    steer: impl FnOnce(&str) -> Outcome,
) -> Outcome {
    match named(given, env)? {
        Ok(session) => steer(&session),
        Err(pick) => Ok(pick),
    }
}

/// The session `given` names: an id as it is, or words of its title named
/// (D7). More than one fitting is the pick-one the tool answers with
/// (`Err`): their titles, projects and ages to say, and their ids in the
/// data to call again with. None fitting is a tool error.
fn named(
    given: &str,
    env: &dyn Fn(&str) -> String,
) -> Result<Result<String, (String, Value)>, gruntas_api::Error> {
    let given = given.trim();
    // An id, or 8 or more of its first characters, goes to its holder as
    // it did before words (`cli::holder` matches a prefix).
    if crate::cli::direct::id_like(given) {
        return Ok(Ok(given.to_string()));
    }
    let words = gruntas_client::lists::clean(given);
    if words.is_empty() {
        return Err(fail(
            "bad_arguments",
            "session is the session: words of its title, or its id",
        ));
    }
    named_by(&*crate::cli::direct::namer(env)?, &words)
}

fn named_by(
    namer: &dyn gruntas_client::direction::hooks::Namer,
    words: &str,
) -> Result<Result<String, (String, Value)>, gruntas_api::Error> {
    use gruntas_client::direction::hooks::Named;
    let clean = gruntas_client::lists::clean;
    match namer.name(words) {
        Named::One(id) => Ok(Ok(id)),
        Named::PickOne(c) => {
            let said: Vec<String> = c
                .iter()
                .map(|c| {
                    format!(
                        "\"{}\" in {}, started {}",
                        clean(&c.title),
                        clean(&c.project),
                        started(c.age_secs)
                    )
                })
                .collect();
            let data: Vec<Value> = c.iter().map(|c| json!({ "session": c.session, "title": clean(&c.title), "project": clean(&c.project), "ageSecs": c.age_secs })).collect();
            Ok(Err((
                format!(
                    "Nothing sent: more than one session fits. Which one? {}. Call again with more of its words, or its session from the data.",
                    said.join("; ")
                ),
                json!({ "delivered": false, "pickOne": data }),
            )))
        }
        Named::Ask(_) => Err(fail(
            "no_session",
            format!("No session goes by \"{words}\". gruntas_status lists them."),
        )),
    }
}

/// How long ago a candidate started, as the terminal's pick-one says it:
/// `2 h ago`, `just now`.
fn started(age_secs: u64) -> String {
    match crate::cli::direct::age(std::time::Duration::from_secs(age_secs)) {
        now if now == "just now" => now,
        ago => format!("{ago} ago"),
    }
}

/// The session this server runs in, as its plugin registered it.
fn here() -> Option<Registration> {
    this_session(&|k| std::env::var(k).unwrap_or_default())
}

/// Where a steer from the session `from`, on the machine `me`, comes from:
/// an agent, always, so the target holds it to its `steer` setting.
fn origin(from: Option<&Registration>, me: Option<String>) -> Origin {
    Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id: from.map(|r| r.session_id.clone()),
        device: me,
        attendance: from.and_then(|r| r.attendance),
        via: None,
    }
}

/// The target's answer as the tool says it: delivered, nothing running, or
/// its refusal as a tool error under its own code.
fn said(session: &str, (machine, answer): (String, HostAnswer)) -> Outcome {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let (session, machine) = (clean(session), clean(&machine));
    match &answer {
        HostAnswer::Delivered { .. } => Ok((
            format!("Delivered to session {session} on {machine}."),
            json!({ "delivered": true, "session": session, "machine": machine }),
        )),
        HostAnswer::Refused { code, .. } if code == refusal::NOTHING_RUNNING => Ok((
            format!(
                "Nothing is running in session {session} on {machine}: there was no turn to stop."
            ),
            json!({ "delivered": false, "nothingRunning": true, "session": session, "machine": machine }),
        )),
        HostAnswer::Refused { code, .. } => Err(fail(
            if slug_shaped(code) { code } else { "refused" },
            clean(&answer.refusal_line(&machine).unwrap_or_default()),
        )),
        _ => Err(fail(
            "bad_answer",
            format!("{machine} answered the steer as another command"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::protocol::{Attendance, PluginHarness};

    const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000a1";

    /// R-DIR-13: gruntas_message and gruntas_interrupt take words: an id
    /// as it is, one session named, or a pick-one with no id in its text.
    #[test]
    fn r_dir_13_a_steer_names_its_session_by_words() {
        use gruntas_client::direction::SessionState;
        use gruntas_client::direction::fake::{FakeNamer, OTHER, SESSION};
        use gruntas_client::direction::hooks::{Candidate, Named};
        let env = |_: &str| String::new();
        assert_eq!(
            named(SESSION, &env).unwrap().unwrap(),
            SESSION,
            "an id is taken as it is"
        );
        let one = FakeNamer::new(Named::One(SESSION.into()));
        assert_eq!(named_by(&one, "the login one").unwrap().unwrap(), SESSION);
        assert_eq!(one.asked.lock().unwrap()[0], "the login one");
        let c = |s: &str, p: &str| Candidate {
            session: s.into(),
            title: "Checkout totals are off".into(),
            project: p.into(),
            age_secs: 600,
            state: SessionState::Running,
        };
        let two = FakeNamer::new(Named::PickOne(vec![
            c(SESSION, "shop"),
            c(OTHER, "shop-api"),
        ]));
        let (text, data) = named_by(&two, "checkout").unwrap().unwrap_err();
        assert!(
            !text.contains(SESSION) && text.contains("shop-api"),
            "{text}"
        );
        assert!(
            text.contains("started 10 min ago")
                && started(7200) == "2 h ago"
                && started(5) == "just now",
            "{text}"
        );
        assert_eq!(data["pickOne"][1]["session"], OTHER);
        let none = FakeNamer::new(Named::Ask(gruntas_client::direction::Asked {
            kind: gruntas_client::direction::AskKind::Session,
            question: "Which?".into(),
            choices: vec![],
        }));
        assert_eq!(named_by(&none, "nothing").unwrap_err().code(), "no_session");
    }

    /// An id, or 8 or more of its first characters, still goes to its
    /// holder as it did before words, naming dark or not; words wait for
    /// naming, and say so.
    #[test]
    fn r_dir_13_an_id_prefix_still_reaches_its_holder() {
        let dark = |_: &str| String::new();
        let reached = |given: &str| {
            let seen = std::cell::RefCell::new(None);
            let out = to_session(given, &dark, |s| {
                *seen.borrow_mut() = Some(s.to_string());
                Ok((String::new(), json!({})))
            });
            (seen.into_inner(), out)
        };
        for given in [SESSION, "01a0ec7b", " 01a0ec7b-0000 "] {
            assert_eq!(reached(given).0.as_deref(), Some(given.trim()), "{given}");
        }
        let (seen, out) = reached("checkout totals");
        assert_eq!(seen, None, "words are named first");
        let e = out.unwrap_err();
        assert_eq!(e.code(), "needs_updating");
        assert!(e.fix().contains("by its id"), "{}", e.fix());
        assert_eq!(reached("01a0ec7").0, None, "under 8 is words");
    }

    /// GA05 (R-GOD-6): a steer carries this session's origin, an agent's,
    /// and the tool says what the target answered: delivered, nothing
    /// running, or its refusal under its own code.
    #[test]
    fn ga05_a_steer_carries_this_sessions_origin() {
        let r = Registration {
            session_id: "01a0ec7b-0000-7000-8000-0000000000c1".into(),
            harness: PluginHarness::Claude,
            harness_pid: Some(7),
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: Some(Attendance::Unattended),
        };
        let o = origin(Some(&r), Some("laptop".into()));
        assert_eq!(
            o,
            Origin {
                role: None,
                kind: OriginKind::Agent,
                session_id: Some(r.session_id.clone()),
                device: Some("laptop".into()),
                attendance: Some(Attendance::Unattended),
                via: None
            }
        );
        assert_eq!(origin(None, None).kind, OriginKind::Agent);

        let at = |a: HostAnswer| said(SESSION, ("desk".into(), a));
        let (text, v) = at(HostAnswer::Delivered {
            session: SESSION.into(),
        })
        .unwrap();
        assert_eq!(
            (text.as_str(), &v["delivered"]),
            (
                "Delivered to session 01a0ec7b-0000-7000-8000-0000000000a1 on desk.",
                &json!(true)
            )
        );
        let (text, v) = at(HostAnswer::refused(
            refusal::NOTHING_RUNNING,
            "nothing is running",
        ))
        .unwrap();
        assert!(
            text.starts_with("Nothing is running") && v["nothingRunning"] == true,
            "{text}"
        );
        let e = at(HostAnswer::refused(
            refusal::STEER_REFUSED,
            "session x may not steer it\nfor sure",
        ))
        .unwrap_err();
        assert_eq!(
            (e.code(), e.fix()),
            (
                refusal::STEER_REFUSED.to_string(),
                "desk: session x may not steer itfor sure".to_string()
            )
        );
        assert_eq!(
            at(HostAnswer::refused("not a code!", "no"))
                .unwrap_err()
                .code(),
            "refused"
        );
        assert_eq!(
            at(HostAnswer::Pong {
                session: None,
                remote: None
            })
            .unwrap_err()
            .code(),
            "bad_answer"
        );
    }
}
