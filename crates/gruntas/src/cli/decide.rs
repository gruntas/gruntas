//! `gruntas decide <decision> <option|text…>` (lists-and-decisions R-DEC-8,
//! D9, D10): an answer to one of this machine's decisions, given as its
//! owning daemon takes every answer (`sync::lists::answer`).
//!
//! Run from within an agent's session (its harness among this process's
//! ancestors), it is that agent's answer, terminal or not, held to the
//! setting and never the asking session's own. Otherwise, on a terminal it
//! is a person's answer, which passes the `decide` setting as a person
//! passes `steer`; off one an agent's with no session (a script), which
//! is refused (`sync::lists::answer`).
//!
//! A terminal is taken as a person's, as `config set steer` takes one
//! (D9): an agent that leaves its session's process tree for a terminal of
//! its own (`tmux new -d`, `setsid` under `script`) is not found by
//! `mcp::enclosing_session`, and answers as a person. Ancestry makes that a
//! deliberate act, not an accident; proving a person is there would take
//! a confirmation the agent can't give, which this build doesn't ask. The person is the one this
//! machine's registry key speaks for, the device this machine. A decision
//! on another machine is answered there, or by an agent with gruntas_decide.

use super::synced::{keys, signed};
use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::host_command::DecideRequest;
use gruntas_client::lists::{clean, Choice, OPTION_IDS};
use gruntas_client::protocol::{Origin, OriginKind};
use serde_json::json;

pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [decision, words @ ..] = args else { return Err(usage()) };
    if words.is_empty() {
        return Err(usage());
    }
    let choice = match words {
        [one] if OPTION_IDS.contains(&one.as_str()) => Choice::Option(one.clone()),
        _ => Choice::Text(words.join(" ")),
    };
    let origin = match crate::mcp::enclosing_session(ctx.io.env) {
        Some(r) => Origin { role: None, kind: OriginKind::Agent, session_id: Some(r.session_id), device: None, attendance: r.attendance, via: None },
        None => Origin { role: None, kind: if super::chain::attended(ctx) { OriginKind::Person } else { OriginKind::Agent }, session_id: None, device: None, attendance: None, via: None },
    };
    let k = keys(ctx)?;
    let user = signed(ctx, &k, "gruntas decide")?.user_id()?;
    let env = ctx.io.env;
    let dir = gruntas_harness::daemon::dir(env).map_err(|e| fail("no_daemon_dir", e))?;
    let sessions = gruntas_harness::log::sessions_dir(env)?;
    let request = DecideRequest { decision: decision.trim().to_string(), choice, origin };
    let decided = gruntas_harness::sync::lists::answer(&dir, &sessions, &user, &k.device.to_string(), &request, jiff::Timestamp::now())
        .map_err(|e| fail("lists_unreadable", format!("this machine's lists could not be read or written: {e}")))?;
    let d = match decided {
        Ok(d) => d,
        Err(r) if r.code() == "unknown_decision" => return Err(fail(r.code(), format!("{r} — `gruntas decide` answers this machine's decisions; one on another machine is answered there, or by an agent with gruntas_decide"))),
        Err(r) => return Err(fail(r.code(), r.to_string())),
    };
    let won = d.answer.as_ref().map(|a| match &a.choice {
        Choice::Option(o) => format!("option {o} ({})", d.options.iter().find(|x| x.id == *o).map(|x| clean(&x.label)).unwrap_or_default()),
        Choice::Text(t) => format!("{:?}", clean(t)),
    });
    let summary = format!("Decision {} is answered: {}", d.id, won.unwrap_or_default());
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = json!({ "decision": d.id, "state": d.state, "answer": d.answer });
    super::sessions::emit_data(ctx, data, summary)
}

fn usage() -> Error {
    fail("missing_argument", "pass the decision and the answer: `gruntas decide <decision-id> <a-f | your answer in words>`")
}
