//! `gruntas assistant ask <words…>` (the assistant's D15, R-AST-13): the
//! person's words handed to the assistant, what `/gruntas <words>` in
//! Claude Code runs (the plugin's mod, `hooks/usage.ts`, which takes only
//! words the person entered at the prompt).
//!
//! Accepted only from an attended session: run from within an agent's
//! session (its harness among this process's ancestors) that was not
//! started unattended. Anything else (a script, a cron job, a terminal
//! with no session) is refused before anything is sent: a person on a
//! terminal reads the brief with `gruntas brief` instead.
//!
//! The words go to the designated machine as an `assistantRequest`, from
//! whichever machine this is, which runs them as a request (a brief for
//! "brief me") and answers when the run ends: within the 10 minutes the
//! registry holds a command, a run before it included. A designated machine whose presence lapsed is said
//! at once, with nothing sent. The machine counts the day's 30 requests,
//! and refuses an unattended session's again.
//!
//! A same-user process is not kept out: the model in an attended session
//! may run this from its shell too, as the threat model accepts of
//! same-user processes. It reads what the person could read, proposes a
//! plan only the person approves on a terminal (where `gruntas ok` prints
//! its stored steps), and uses the day's requests.
//!
//! Codex has no `/gruntas`: Codex 0.172 plugins carry skills, hooks and
//! MCP servers but no slash commands, and a skill is invoked as `$name`
//! with the model reading it, not as a command run with the person's
//! words. The command refuses nothing for being in Codex.

use super::Ctx;
use super::synced::{keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::host_command::{AssistantAsk, HostAnswer, HostCommand, MAX_STEER_TEXT};
use gruntas_client::lists::clean;
use gruntas_client::protocol::{Attendance, Origin, OriginKind};
use gruntas_harness::sync::records::{Keeper, Reader, Registry};
use serde_json::json;
use std::time::Duration;

/// How long the answer is waited for: about as long as the registry holds
/// the command (10 minutes), within which the designated machine answers
/// (`sync::assistant::REQUEST_BUDGET`); less than the mod's 10 minutes, so
/// this says why it stopped, not the mod.
const WAIT: Duration = Duration::from_secs(9 * 60 + 30);

pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let text = args.join(" ").trim().to_string();
    if text.is_empty() {
        return Err(Problem::new("bad_arguments", "Say what to ask")
            .why("A request, an intent such as \"billing ships today, the rest waits\", or a question about what Gruntas did")
            .fix("Like this", "gruntas assistant ask brief me")
            .into());
    }
    if text.len() > MAX_STEER_TEXT {
        return Err(fail(
            "bad_arguments",
            format!("a request is at most {MAX_STEER_TEXT} bytes"),
        ));
    }
    let Some(session) = crate::mcp::enclosing_session(ctx.io.env) else {
        return Err(Problem::new(
            "unattended",
            "Gruntas takes requests only from a session a person is at",
        )
        .why("Type /gruntas <words> in Claude Code. On a terminal, the brief is one command away")
        .fix("See the brief", "gruntas brief")
        .into());
    };
    let sessions = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    if session.attendance == Some(Attendance::Unattended)
        || gruntas_harness::steer::unattended_here(&sessions, &session.session_id)
    {
        return Err(fail(
            "unattended",
            "Gruntas takes requests only from a session a person is at, and this one runs unattended",
        ));
    }
    let origin = Origin {
        role: None,
        kind: OriginKind::Agent,
        session_id: Some(session.session_id),
        device: crate::cli::this_machine(),
        attendance: session.attendance,
        via: None,
    };

    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas assistant ask")?;
    let person = api.user_id()?;
    let mut keeper = Keeper::new(k.device, None);
    let reader = Reader {
        person: &person,
        keys: &k.user,
        chain: &k.chain,
    };
    if let Some(p) = keeper
        .refresh(&Registry(&api), &reader)
        .into_iter()
        .find(|p| {
            !matches!(
                p,
                gruntas_harness::sync::records::Problem::Refused {
                    kind: gruntas_client::assistant::RecordKind::Notebook,
                    ..
                }
            )
        })
    {
        return Err(fail(
            &p.code(),
            format!("the assistant record could not be read: {p}"),
        ));
    }
    let Some(d) = keeper.assistant().and_then(|o| o.record.current().cloned()) else {
        return Err(Problem::new("assistant_off", "The assistant is off")
            .fix_elsewhere("Turn it on, on a terminal", "gruntas assistant on")
            .into());
    };
    let device = gruntas_client::e2e::DeviceId::parse(&d.device)
        .ok_or_else(|| fail("bad_record", "the assistant record names no device id"))?;
    let name = k
        .chain
        .devices()
        .iter()
        .find(|x| x.id() == device)
        .map_or_else(
            || {
                format!(
                    "device {}",
                    clean(&d.device.chars().take(8).collect::<String>())
                )
            },
            |x| clean(&x.name),
        );

    // D15: an offline designated machine is said at once, nothing sent.
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    if !presences
        .iter()
        .any(|p| p.online && p.device.eq_ignore_ascii_case(&d.device))
    {
        return Err(fail(
            "assistant_offline",
            format!(
                "{name}, the assistant's machine, is offline, so nothing was sent: ask again once it is back"
            ),
        ));
    }

    let a = super::synced::announcer(ctx, false)?;
    if ctx.format == Format::Human && ctx.io.err_tty {
        let _ = writeln!(
            ctx.io.stderr,
            "gruntas: asked Gruntas on {name}. It answers when its run ends, within about 10 minutes…"
        );
    }
    let command = HostCommand::AssistantRequest(AssistantAsk { text, origin });
    let answer = gruntas_harness::sync::god::ask(&a, &device, &name, &command, WAIT)
        .map_err(|(code, why)| fail(&code, why))?;
    let reply = match answer {
        HostAnswer::Reply(r) => r,
        HostAnswer::Refused { code, message } => return Err(fail(&clean(&code), clean(&message))),
        _ => {
            return Err(fail(
                "bad_answer",
                format!("{name} answered the request as something else"),
            ));
        }
    };
    // Model-written, kept clean by the daemon; cleaned again here, line by line.
    let shown = reply.text.lines().map(clean).collect::<Vec<_>>().join("\n");
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{shown}");
        return Ok(());
    }
    let data = json!({ "machine": name, "text": shown, "plan": reply.plan.as_deref().map(clean), "brief": reply.brief.as_deref().map(clean) });
    super::sessions::emit_data(ctx, data, format!("Gruntas answered from {name}"))
}
