//! gruntas_start (the Direction spec, R-DIR-13): any agent's entrance to
//! Direction's one action. It takes only `sentence`, `project` and `wait`,
//! and never prompts: a question comes back as the decision, with a say
//! line that tells the agent how to answer it. The request carries the
//! calling session as its origin, so the work's outcome goes back to that
//! session's inbox (D14). The decision's strings are cleaned before they
//! are said (`cli::direct::cleaned`).

use super::{Outcome, arguments, this_session};
use gruntas_api::fail;
use gruntas_client::direction::{Answer, AskKind, Decision, Entrance, Intent, Origin, Request};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    sentence: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    wait: bool,
}

/// The tool, as tools/list offers it.
pub(super) fn schemas() -> Vec<Value> {
    vec![json!({
        "name": "gruntas_start",
        "description": "Start new work from a sentence, as the person would say it: gruntas puts it in the right project on a machine with room, in a fresh worktree, and says where it went. Use it when the person asks for work to be done in another session or project. It never asks you anything: when gruntas needs to know where, it says so, and you call it again with project. The work's outcome comes back to this session.",
        "inputSchema": { "type": "object", "required": ["sentence"], "properties": {
            "sentence": { "type": "string", "maxLength": gruntas_client::direction::MAX_SENTENCE, "description": "What the session should do, in the person's words." },
            "project": { "type": "string", "description": "The project it is for, by its name, when gruntas asked where." },
            "wait": { "type": "boolean", "description": "Answer once the session's first turn has, with what it said (default false)." }
        }, "additionalProperties": false }
    })]
}

/// The tool `name` called with `args`; None for another tool.
pub(super) fn call(name: &str, args: &Value, env: &dyn Fn(&str) -> String) -> Option<Outcome> {
    (name == "gruntas_start").then(|| start(args, env))
}

/// The request gruntas_start sends: always new work (D5), from an agent,
/// with the calling session as its origin when it runs in one.
fn request(a: StartArgs, caller: Option<String>) -> Result<Request, gruntas_api::Error> {
    let mut r = Request::new(a.sentence, Entrance::Mcp);
    r.intent = Some(Intent::New);
    r.wait = a.wait;
    if let Some(p) = a
        .project
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
    {
        r.answers.push(Answer {
            kind: AskKind::Project,
            choice: p.clone(),
        });
        r.project = Some(p);
    }
    r.origin = caller.map(|session| Origin::Session { session });
    match r.unfit() {
        Some(why) => Err(fail("bad_arguments", why)),
        None => Ok(r),
    }
}

fn start(args: &Value, env: &dyn Fn(&str) -> String) -> Outcome {
    let a: StartArgs = arguments(
        args,
        "gruntas_start takes a sentence, and optionally project and wait",
    )?;
    let caller = this_session(env)
        .map(|r| r.session_id)
        .filter(|s| gruntas_client::host_command::session_id_shaped(s));
    let r = request(a, caller)?;
    let action = crate::cli::direct::action(env)?;
    said(&action.direct(r))
}

/// The decision as the agent reads it: a refusal as one line with its
/// command alone on the next (D18), anything else as the say line and the
/// decision.
fn said(d: &Decision) -> Outcome {
    match crate::cli::direct::cleaned(d.clone()) {
        Decision::Refused(r) => Err(fail(
            if gruntas_client::host_command::slug_shaped(&r.code) {
                &r.code
            } else {
                "refused"
            },
            format!("{}\n{}", r.line, r.fix.command),
        )),
        d => crate::cli::direct::mcp_result(&d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::failure::Failure;
    use gruntas_client::direction::fake::{self, FakeAction};
    use gruntas_client::direction::hooks::Action;

    const CALLER: &str = "0190f3c2-0000-7000-8000-00000000c001";

    /// R-DIR-13: gruntas_start's schema takes only sentence, project and
    /// wait, and nothing else is read.
    #[test]
    fn r_dir_13_gruntas_start_takes_only_sentence_project_and_wait() {
        let s = &schemas()[0];
        let mut props: Vec<&String> = s["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        props.sort();
        assert_eq!(props, ["project", "sentence", "wait"]);
        assert_eq!(s["inputSchema"]["required"], json!(["sentence"]));
        assert_eq!(s["inputSchema"]["additionalProperties"], false);
        let e = arguments::<StartArgs>(&json!({"sentence": "fix it", "yes": true}), "x")
            .err()
            .unwrap();
        assert_eq!(
            e.code(),
            "bad_arguments",
            "a flag a terminal answers with is not taken"
        );
    }

    /// It never prompts: every decision, a question included, comes back
    /// at once as a result the agent reads, with no id in its say line.
    #[test]
    fn r_dir_13_it_never_prompts_and_says_each_decision() {
        for d in [
            fake::started(),
            fake::queued(),
            fake::asked(),
            fake::confirm(),
            fake::sent(),
            fake::stopped_all(),
        ] {
            let (say, data) = said(&d).unwrap();
            assert!(!say.contains(fake::SESSION), "D19: {say}");
            assert_eq!(data["decision"], json!(d.kind()));
        }
        let (say, _) = said(&fake::asked()).unwrap();
        assert!(say.contains("Where?") && say.contains("project"), "{say}");
        let e = said(&fake::refused(Failure::NoClone)).unwrap_err();
        assert_eq!(e.code(), "no_clone");
        assert!(
            e.fix().ends_with("\ngruntas trust"),
            "D18: the command alone on its own line: {}",
            e.fix()
        );
    }

    /// Its outcome goes back to the calling session's inbox: the request
    /// carries that session as its origin, is always new work, and is an
    /// agent's start, never a chat's.
    #[test]
    fn r_dir_13_the_outcome_goes_to_the_callers_inbox() {
        let a = FakeAction::every_kind();
        let r = request(
            StartArgs {
                sentence: "fix the login test".into(),
                project: Some("gruntas".into()),
                wait: true,
            },
            Some(CALLER.into()),
        )
        .unwrap();
        a.direct(r);
        let sent = &a.asked.lock().unwrap()[0];
        assert_eq!(
            sent.origin,
            Some(Origin::Session {
                session: CALLER.into()
            })
        );
        assert_eq!(
            (sent.entrance, sent.intent.clone(), sent.wait),
            (Entrance::Mcp, Some(Intent::New), true)
        );
        assert_eq!(sent.answer(AskKind::Project), Some("gruntas"));
        assert_eq!(
            sent.started_by(),
            gruntas_client::direction::StartedBy::Agent
        );
        assert!(
            sent.answer(AskKind::ConfirmStart).is_none(),
            "an agent never says yes for the person"
        );
    }
}
