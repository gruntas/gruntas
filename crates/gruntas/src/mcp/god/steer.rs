//! gruntas_message and gruntas_interrupt (GA05, R-GOD-6): a `message` or
//! `interrupt` host command to the machine that holds the session, carrying
//! this session's origin (an agent's, with its session id, attendance and
//! this machine's name); the target daemon checks it against its `steer`
//! setting and delivers it. The session is named by its id or by words of
//! its title (Direction, R-DIR-13, D7): words are named first, and more
//! than one session fitting comes back as a pick-one to call again with.

use super::super::{arguments, this_session, Outcome};
use gruntas_api::fail;
use gruntas_client::host_command::{refusal, slug_shaped, HostAnswer, HostCommand, MAX_STEER_TEXT};
use gruntas_client::protocol::{Origin, OriginKind, Registration};
use serde::Deserialize;
use serde_json::{json, Value};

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
        return Err(fail("bad_arguments", format!("text is what to tell the session: not empty, at most {MAX_STEER_TEXT} bytes")));
    }
    let session = match named(&a.session, &|k| std::env::var(k).unwrap_or_default())? {
        Ok(id) => id,
        Err(pick) => return Ok(pick),
    };
    let o = origin(here().as_ref(), crate::cli::this_machine());
    let asked = crate::cli::ask_holder(&session, |session| HostCommand::Message { session, text: a.text, origin: o })?;
    said(&session, asked)
}

pub(super) fn interrupt(args: &Value) -> Outcome {
    let a: InterruptArgs = arguments(args, "gruntas_interrupt takes a session")?;
    let session = match named(&a.session, &|k| std::env::var(k).unwrap_or_default())? {
        Ok(id) => id,
        Err(pick) => return Ok(pick),
    };
    let o = origin(here().as_ref(), crate::cli::this_machine());
    let asked = crate::cli::ask_holder(&session, |session| HostCommand::Interrupt { session, origin: o })?;
    said(&session, asked)
}

/// The session `given` names: an id as it is, or words of its title named
/// (D7). More than one fitting is the pick-one the tool answers with
/// (`Err`): their titles, projects and ages to say, and their ids in the
/// data to call again with. None fitting is a tool error.
fn named(given: &str, env: &dyn Fn(&str) -> String) -> Result<Result<String, (String, Value)>, gruntas_api::Error> {
    let given = given.trim();
    if gruntas_client::host_command::session_id_shaped(given) {
        return Ok(Ok(given.to_string()));
    }
    let words = gruntas_client::lists::clean(given);
    if words.is_empty() {
        return Err(fail("bad_arguments", "session is the session: words of its title, or its id"));
    }
    named_by(&*crate::cli::direct::namer(env)?, &words)
}

fn named_by(namer: &dyn gruntas_client::direction::hooks::Namer, words: &str) -> Result<Result<String, (String, Value)>, gruntas_api::Error> {
    use gruntas_client::direction::hooks::Named;
    let clean = gruntas_client::lists::clean;
    match namer.name(words) {
        Named::One(id) => Ok(Ok(id)),
        Named::PickOne(c) => {
            let said: Vec<String> = c.iter().map(|c| format!("\"{}\" in {}, started {} min ago", clean(&c.title), clean(&c.project), c.age_secs / 60)).collect();
            let data: Vec<Value> = c.iter().map(|c| json!({ "session": c.session, "title": clean(&c.title), "project": clean(&c.project), "ageSecs": c.age_secs })).collect();
            Ok(Err((format!("Nothing sent: more than one session fits. Which one? {}. Call again with more of its words, or its session from the data.", said.join("; ")), json!({ "delivered": false, "pickOne": data }))))
        }
        Named::Ask(_) => Err(fail("no_session", format!("No session goes by \"{words}\". gruntas_status lists them."))),
    }
}

/// The session this server runs in, as its plugin registered it.
fn here() -> Option<Registration> {
    this_session(&|k| std::env::var(k).unwrap_or_default())
}

/// Where a steer from the session `from`, on the machine `me`, comes from:
/// an agent, always, so the target holds it to its `steer` setting.
fn origin(from: Option<&Registration>, me: Option<String>) -> Origin {
    Origin { role: None, kind: OriginKind::Agent, session_id: from.map(|r| r.session_id.clone()), device: me, attendance: from.and_then(|r| r.attendance), via: None }
}

/// The target's answer as the tool says it: delivered, nothing running, or
/// its refusal as a tool error under its own code.
fn said(session: &str, (machine, answer): (String, HostAnswer)) -> Outcome {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let (session, machine) = (clean(session), clean(&machine));
    match &answer {
        HostAnswer::Delivered { .. } => Ok((format!("Delivered to session {session} on {machine}."), json!({ "delivered": true, "session": session, "machine": machine }))),
        HostAnswer::Refused { code, .. } if code == refusal::NOTHING_RUNNING => Ok((format!("Nothing is running in session {session} on {machine}: there was no turn to stop."), json!({ "delivered": false, "nothingRunning": true, "session": session, "machine": machine }))),
        HostAnswer::Refused { code, .. } => Err(fail(if slug_shaped(code) { code } else { "refused" }, clean(&answer.refusal_line(&machine).unwrap_or_default()))),
        _ => Err(fail("bad_answer", format!("{machine} answered the steer as another command"))),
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
        use gruntas_client::direction::fake::{FakeNamer, OTHER, SESSION};
        use gruntas_client::direction::hooks::{Candidate, Named};
        use gruntas_client::direction::SessionState;
        let env = |_: &str| String::new();
        assert_eq!(named(SESSION, &env).unwrap().unwrap(), SESSION, "an id is taken as it is");
        let one = FakeNamer::new(Named::One(SESSION.into()));
        assert_eq!(named_by(&one, "the login one").unwrap().unwrap(), SESSION);
        assert_eq!(one.asked.lock().unwrap()[0], "the login one");
        let c = |s: &str, p: &str| Candidate { session: s.into(), title: "Checkout totals are off".into(), project: p.into(), age_secs: 600, state: SessionState::Running };
        let two = FakeNamer::new(Named::PickOne(vec![c(SESSION, "shop"), c(OTHER, "shop-api")]));
        let (text, data) = named_by(&two, "checkout").unwrap().unwrap_err();
        assert!(!text.contains(SESSION) && text.contains("shop-api"), "{text}");
        assert_eq!(data["pickOne"][1]["session"], OTHER);
        let none = FakeNamer::new(Named::Ask(gruntas_client::direction::Asked { kind: gruntas_client::direction::AskKind::Session, question: "Which?".into(), choices: vec![] }));
        assert_eq!(named_by(&none, "nothing").unwrap_err().code(), "no_session");
    }

    /// GA05 (R-GOD-6): a steer carries this session's origin, an agent's,
    /// and the tool says what the target answered: delivered, nothing
    /// running, or its refusal under its own code.
    #[test]
    fn ga05_a_steer_carries_this_sessions_origin() {
        let r = Registration { session_id: "01a0ec7b-0000-7000-8000-0000000000c1".into(), harness: PluginHarness::Claude, harness_pid: Some(7), config_home: None, cwd: None, repository: None, transcript_path: None, attendance: Some(Attendance::Unattended) };
        let o = origin(Some(&r), Some("laptop".into()));
        assert_eq!(o, Origin { role: None, kind: OriginKind::Agent, session_id: Some(r.session_id.clone()), device: Some("laptop".into()), attendance: Some(Attendance::Unattended), via: None });
        assert_eq!(origin(None, None).kind, OriginKind::Agent);

        let at = |a: HostAnswer| said(SESSION, ("desk".into(), a));
        let (text, v) = at(HostAnswer::Delivered { session: SESSION.into() }).unwrap();
        assert_eq!((text.as_str(), &v["delivered"]), ("Delivered to session 01a0ec7b-0000-7000-8000-0000000000a1 on desk.", &json!(true)));
        let (text, v) = at(HostAnswer::refused(refusal::NOTHING_RUNNING, "nothing is running")).unwrap();
        assert!(text.starts_with("Nothing is running") && v["nothingRunning"] == true, "{text}");
        let e = at(HostAnswer::refused(refusal::STEER_REFUSED, "session x may not steer it\nfor sure")).unwrap_err();
        assert_eq!((e.code(), e.fix()), (refusal::STEER_REFUSED.to_string(), "desk: session x may not steer itfor sure".to_string()));
        assert_eq!(at(HostAnswer::refused("not a code!", "no")).unwrap_err().code(), "refused");
        assert_eq!(at(HostAnswer::Pong { session: None, remote: None }).unwrap_err().code(), "bad_answer");
    }
}
