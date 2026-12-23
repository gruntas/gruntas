//! Who started this command (R-ONB-30), decided once, here: an agent
//! (attended or not), a person, or a script.
//!
//! 1. A harness process the plugin registered among the command's
//!    ancestors means an agent, attended or not as the harness registered
//!    it (a registration that says nothing is attended, as everywhere);
//!    with several on the line, the most restricted wins.
//! 2. Otherwise a harness's environment marker means an agent, and with no
//!    registration to say it is watched, an unattended one.
//! 3. Otherwise a terminal on stdin and stderr means a person, and anything
//!    else a script.
//!
//! The classification guards against mistakes and naive injection, not
//! against an agent that deliberately re-parents itself out from under its
//! harness, clears its environment or allocates a terminal: such an agent
//! can already read the key files (D17; the threat model says so).

use super::Ctx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A harness's process, with someone watching it, as the harness
    /// registered it.
    AttendedAgent,
    /// A harness's process, with no one watching it.
    UnattendedAgent,
    /// A terminal on stdin and stderr, and no harness.
    Person,
    /// Anything else: a pipe, cron, CI.
    Script,
}

impl Origin {
    /// Whether an agent started it.
    pub fn is_agent(self) -> bool {
        matches!(self, Origin::AttendedAgent | Origin::UnattendedAgent)
    }

    /// How restricted: the most restricted of several signals wins.
    fn restriction(self) -> u8 {
        match self {
            Origin::Script => 3,
            Origin::UnattendedAgent => 2,
            Origin::AttendedAgent => 1,
            Origin::Person => 0,
        }
    }

    /// The more restricted of two.
    pub fn most_restricted(self, other: Origin) -> Origin {
        if other.restriction() > self.restriction() {
            other
        } else {
            self
        }
    }
}

/// The environment markers harnesses set in what they run. Any one non-empty
/// means an agent.
pub const AGENT_MARKERS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SANDBOX",
    "CODEX_THREAD_ID",
    "GRUNTAS_SESSION",
    "CURSOR_TRACE_ID",
];

/// Whether any harness marker is set.
pub fn has_agent_marker(env: &dyn Fn(&str) -> String) -> bool {
    AGENT_MARKERS.iter().any(|k| !env(k).trim().is_empty())
}

/// The origin from the registrations on the ancestor line (`registered`:
/// each one as the agent class its attendance makes it), the markers and
/// the terminal.
pub fn classify(
    registered: &[Origin],
    env: &dyn Fn(&str) -> String,
    stdin_tty: bool,
    err_tty: bool,
) -> Origin {
    if let Some(first) = registered.first() {
        return registered
            .iter()
            .copied()
            .fold(*first, Origin::most_restricted);
    }
    let terminal = stdin_tty && err_tty;
    match (has_agent_marker(env), terminal) {
        // Attended only as the harness registered it: a terminal is no
        // evidence of it.
        (true, _) => Origin::UnattendedAgent,
        (false, true) => Origin::Person,
        (false, false) => Origin::Script,
    }
}

/// `classify` for this command.
pub fn of(ctx: &Ctx) -> Origin {
    classify(
        &registered(ctx.io.env),
        ctx.io.env,
        ctx.io.stdin_tty,
        ctx.io.err_tty,
    )
}

/// Who added a machine, for its announcement (R-ONB-32): the person, or
/// the agent and its session that the plugin registered on this command's
/// ancestor line.
#[cfg(all(feature = "harness", unix))]
pub fn by(ctx: &Ctx, origin: Origin) -> gruntas_client::store::joined::By {
    use gruntas_client::store::joined::By;
    match origin {
        Origin::Person => By::Person,
        Origin::AttendedAgent | Origin::UnattendedAgent => {
            match crate::mcp::enclosing_sessions(ctx.io.env).first() {
                Some(r) => By::Agent {
                    harness: serde_json::to_value(r.harness)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_default(),
                    session: r.session_id.clone(),
                },
                None => By::Agent {
                    harness: String::new(),
                    session: String::new(),
                },
            }
        }
        Origin::Script => By::Unknown,
    }
}

/// Every session the plugin registered whose harness process is among this
/// command's ancestors, as the agent its attendance makes it.
#[cfg(all(feature = "harness", unix))]
fn registered(env: &dyn Fn(&str) -> String) -> Vec<Origin> {
    use gruntas_client::protocol::Attendance;
    crate::mcp::enclosing_sessions(env)
        .iter()
        .map(|r| match r.attendance {
            Some(Attendance::Unattended) => Origin::UnattendedAgent,
            // One whose record says nothing (an older plugin) is attended.
            Some(Attendance::Attended) | None => Origin::AttendedAgent,
        })
        .collect()
}

/// The lean build has no daemon, so no registrations.
#[cfg(not(all(feature = "harness", unix)))]
fn registered(_: &dyn Fn(&str) -> String) -> Vec<Origin> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(set: &'static [&'static str]) -> impl Fn(&str) -> String {
        move |k| {
            if set.contains(&k) {
                "1".into()
            } else {
                String::new()
            }
        }
    }

    #[test]
    fn a_terminal_is_a_person() {
        assert_eq!(classify(&[], &with(&[]), true, true), Origin::Person);
    }

    #[test]
    fn a_harness_marker_is_an_agent() {
        assert_eq!(
            classify(&[], &with(&["CLAUDECODE"]), false, false),
            Origin::UnattendedAgent
        );
        assert_eq!(
            classify(&[], &with(&["CODEX_THREAD_ID"]), false, true),
            Origin::UnattendedAgent
        );
        // A terminal is no evidence the harness registered it as attended.
        assert_eq!(
            classify(&[], &with(&["CLAUDECODE"]), true, true),
            Origin::UnattendedAgent
        );
    }

    #[test]
    fn neither_is_a_script() {
        assert_eq!(classify(&[], &with(&[]), false, false), Origin::Script);
        assert_eq!(classify(&[], &with(&[]), true, false), Origin::Script);
        assert_eq!(classify(&[], &with(&[]), false, true), Origin::Script);
    }

    #[test]
    fn an_empty_marker_is_not_one() {
        assert_eq!(
            classify(&[], &|_: &str| " ".to_string(), true, true),
            Origin::Person
        );
    }

    #[test]
    fn a_registered_harness_is_an_agent_as_registered() {
        let none = with(&[]);
        assert_eq!(
            classify(&[Origin::AttendedAgent], &none, false, false),
            Origin::AttendedAgent
        );
        assert_eq!(
            classify(&[Origin::UnattendedAgent], &none, true, true),
            Origin::UnattendedAgent
        );
        // A registration outranks a marker, and a terminal.
        assert_eq!(
            classify(&[Origin::AttendedAgent], &with(&["CLAUDECODE"]), true, true),
            Origin::AttendedAgent
        );
        // Several on the line: the most restricted.
        assert_eq!(
            classify(
                &[Origin::AttendedAgent, Origin::UnattendedAgent],
                &none,
                false,
                false
            ),
            Origin::UnattendedAgent
        );
        assert_eq!(
            classify(
                &[Origin::UnattendedAgent, Origin::AttendedAgent],
                &none,
                false,
                false
            ),
            Origin::UnattendedAgent
        );
    }

    #[test]
    fn disagreeing_signals_take_the_most_restricted() {
        assert_eq!(
            Origin::Person.most_restricted(Origin::Script),
            Origin::Script
        );
        assert_eq!(
            Origin::AttendedAgent.most_restricted(Origin::UnattendedAgent),
            Origin::UnattendedAgent
        );
        assert_eq!(
            Origin::Person.most_restricted(Origin::AttendedAgent),
            Origin::AttendedAgent
        );
        assert_eq!(
            Origin::UnattendedAgent.most_restricted(Origin::Person),
            Origin::UnattendedAgent
        );
    }
}
