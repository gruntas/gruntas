//! The god agent's host commands, as the target daemon answers them (god
//! agent spec, D3–D5): `read`, `changes`, `message` and `interrupt`,
//! delivered as every host command is (`super::commands`) and answered here
//! on the command's own thread. An answer too big for 4 KB goes in the
//! command's answer record on its way out; nothing here knows.
//!
//! `message` and `interrupt` are steering: their origin is checked against
//! the `steer` setting here, the one place both delivery paths go through,
//! before the session is looked at. Then the session's kind picks the path
//! (`run::target`): an interactive Claude Code session through its inbox
//! (`inbox`), a gruntas-run session through the daemon (`run`), any other
//! refused `cant_steer` with the reason.
//!
//! Each slice lives in its own file: `changes` (GA03), `read` (GA04),
//! `inbox` (GA05), `run` (GA06).

use super::announce::Announcer;
use super::auto::Config;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{self, HostAnswer, HostCommand, refusal};
use std::time::{Duration, Instant};

pub mod changes;
pub mod inbox;
pub mod read;
pub mod run;

/// How a session is steered, once the `steer` setting let the origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An interactive Claude Code session (the plugin's mod reads its inbox)
    /// or a pi session (the extension does): its inbox. `unread` is why it is
    /// refused when nothing acks a steer in time.
    Inbox { unread: &'static str },
    /// A session gruntas runs: the daemon's own prompt, steer and interrupt.
    GruntasRun,
}

/// The answer to one of the god agent's commands, `id` the command's.
pub(crate) fn answer(c: &Config, id: &str, command: HostCommand) -> HostAnswer {
    // A teammate's session here is theirs (the clusters spec, R-CLU-14):
    // the owner's devices neither read nor steer it, whatever `steer` says.
    if let HostCommand::Read { session, .. }
    | HostCommand::Message { session, .. }
    | HostCommand::Interrupt { session, .. } = &command
        && let Some(h) = super::teammates::hosted(&c.sessions, session)
    {
        return super::teammates::not_the_owners(session, &h);
    }
    match command {
        HostCommand::Changes { since } => match changes::answer(c, &since) {
            // Who and how much, never what: a teammate's session's changes
            // are not the owner's to read.
            HostAnswer::Changes(mut page) => {
                page.changes
                    .retain(|x| super::teammates::hosted(&c.sessions, &x.session).is_none());
                HostAnswer::Changes(page)
            }
            other => other,
        },
        HostCommand::Read { session, page } => read::answer(c, &session, page.as_deref()),
        HostCommand::Message {
            session,
            text,
            origin,
        } => steer(
            c,
            &session,
            inbox::Steer::Message {
                id: id.to_string(),
                text,
                origin,
                at: now(),
            },
        ),
        HostCommand::Interrupt { session, origin } => steer(
            c,
            &session,
            inbox::Steer::Interrupt {
                id: id.to_string(),
                origin,
                at: now(),
            },
        ),
        _ => HostAnswer::refused("bad_command", "not one of the god agent's commands"),
    }
}

/// A steer of `session`: the `steer` setting first, then the path its kind
/// takes.
fn steer(c: &Config, session: &str, s: inbox::Steer) -> HostAnswer {
    if let Err(why) = crate::steer::allow(
        crate::steer::read(&c.sessions),
        s.origin(),
        session,
        &c.sessions,
    ) {
        return HostAnswer::refused(refusal::STEER_REFUSED, why);
    }
    deliver(c, session, &s)
}

/// `s` given to `session` by the path its kind takes, its origin let
/// already: by the `steer` setting, or for the assistant's plan steps by
/// their basis (`super::plans`).
/// `s` given to `session`, one of the owner's own: a teammate's session
/// is refused here, whichever command (a steer, a plan step, a chat act)
/// got this far (the clusters spec, R-CLU-14).
pub(crate) fn deliver(c: &Config, session: &str, s: &inbox::Steer) -> HostAnswer {
    if let Some(h) = super::teammates::hosted(&c.sessions, session) {
        return super::teammates::not_the_owners(session, &h);
    }
    deliver_any(c, session, s)
}

/// `deliver` with no owner's check: the teammate path's, which holds the
/// steer to the teammate's own sessions itself (`teammates::answer`).
pub(crate) fn deliver_any(c: &Config, session: &str, s: &inbox::Steer) -> HostAnswer {
    match run::target(c, session) {
        Ok(Target::Inbox { unread }) => inbox::deliver(c, session, s, unread),
        Ok(Target::GruntasRun) => run::deliver(c, session, s),
        Err(refused) => refused,
    }
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

/// How long the asking side waits for an answer: the target's presence
/// refresh (up to 10 s, D8) and the work, with room.
pub const ASK_WAIT: Duration = Duration::from_secs(30);
/// How often it looks.
const ASK_EVERY: Duration = Duration::from_millis(250);

/// `command` asked of the machine `to`, called `name`, by `a`'s device, and
/// its answer, opened, waited for up to `wait`. A `recorded` answer is
/// followed to its answer record. `Err` is `(code, message)`:
/// `host_outdated` for a host older than the command ("that machine needs
/// updating"), `host_silent` for none in time, `bad_answer`, or the
/// registry's code.
pub fn ask(
    a: &Announcer,
    to: &DeviceId,
    name: &str,
    command: &HostCommand,
    wait: Duration,
) -> Result<HostAnswer, (String, String)> {
    ask_with(
        &a.api, &a.keys, &a.chain, &a.device, to, name, command, wait,
    )
}

/// `ask`, with the pieces of an `Announcer` given apart, for a caller that
/// holds them separately (`gruntas machines wake`).
#[allow(clippy::too_many_arguments)]
pub fn ask_with(
    api: &gruntas_api::Client,
    keys: &gruntas_client::user_key::UserKeys,
    chain: &gruntas_client::device_chain::Chain,
    device: &DeviceId,
    to: &DeviceId,
    name: &str,
    command: &HostCommand,
    wait: Duration,
) -> Result<HostAnswer, (String, String)> {
    ask_as(
        &Announced {
            api,
            keys,
            chain,
            device,
        },
        to,
        name,
        command,
        &super::fleet::command_id(),
        wait,
    )
}

/// The pieces of an `Announcer` `ask_as` asks with.
pub struct Announced<'a> {
    pub api: &'a gruntas_api::Client,
    pub keys: &'a gruntas_client::user_key::UserKeys,
    pub chain: &'a gruntas_client::device_chain::Chain,
    pub device: &'a DeviceId,
}

/// `ask_with`, under the command id `id`, for a caller whose answer binds
/// it (a login copy's, `crate::logins::copy`).
pub fn ask_as(
    a: &Announced<'_>,
    to: &DeviceId,
    name: &str,
    command: &HostCommand,
    id: &str,
    wait: Duration,
) -> Result<HostAnswer, (String, String)> {
    let Announced {
        api,
        keys,
        chain,
        device,
    } = *a;
    let target = to.to_string();
    let sealed = host_command::seal_command(command, id, device, to, keys, chain.generation())
        .map_err(|e| ("seal_failed".to_string(), e))?;
    let registry =
        |e: gruntas_api::Error| (e.code(), format!("{name} could not be asked: {}", e.fix()));
    api.send_host_command(&target, id, &sealed)
        .map_err(registry)?;
    let bad = |e: String| ("bad_answer".to_string(), e);
    let deadline = Instant::now() + wait;
    let answer = loop {
        let s = api.host_command(&target, id).map_err(registry)?;
        if s.answered {
            let sealed = s
                .answer
                .ok_or_else(|| bad(format!("{name} answered with nothing this gruntas reads")))?;
            break host_command::open_answer(&sealed, id, to, device, keys, chain).map_err(bad)?;
        }
        if Instant::now() >= deadline {
            return Err((
                "host_silent".into(),
                format!("{name} didn't answer within {} s", wait.as_secs()),
            ));
        }
        std::thread::sleep(ASK_EVERY);
    };
    let answer = match answer {
        HostAnswer::Recorded => {
            let record = api
                .answer_record(&target, id)
                .map_err(registry)?
                .ok_or_else(|| bad(format!("{name} answered in a record that is not there")))?;
            host_command::open_record(&record.sealed, id, to, device, keys, chain).map_err(bad)?
        }
        answer => answer,
    };
    match answer.refusal_line(name) {
        Some(line) if answer.needs_updating() => Err(("host_outdated".into(), line)),
        _ => Ok(answer),
    }
}
