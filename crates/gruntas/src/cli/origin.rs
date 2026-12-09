//! Who started this command (R-ONB-30), decided once, here: an agent
//! (attended or not), a person, or a script. Today from the harness's
//! environment markers and the terminal; the harness processes the plugin
//! registers among the ancestors join in OB12. The classification guards
//! against mistakes and naive injection, not an agent that deliberately
//! allocates a terminal.

use super::Ctx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A harness's process, with someone watching it, as the harness
    /// registered it.
    #[allow(dead_code)] // built once the registration is read (OB12)
    AttendedAgent,
    /// A harness's process, with no one watching it.
    UnattendedAgent,
    /// A terminal on stdin and stderr, and no harness.
    Person,
    /// Anything else: a pipe, cron, CI.
    Script,
}

#[allow(dead_code)] // the breakers (OB13) and the way-A command (OB12) read it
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

/// The origin from the markers and the terminal. A marker means an agent;
/// attended is only as the harness registered it (R-ONB-30), and until that
/// registration is read (OB12) a terminal is no evidence of it, so a marker
/// alone is the more restricted unattended agent. No marker with a terminal
/// is a person; neither is a script.
pub fn classify(env: &dyn Fn(&str) -> String, stdin_tty: bool, err_tty: bool) -> Origin {
    let terminal = stdin_tty && err_tty;
    match (has_agent_marker(env), terminal) {
        (true, _) => Origin::UnattendedAgent,
        (false, true) => Origin::Person,
        (false, false) => Origin::Script,
    }
}

/// `classify` for this command.
pub fn of(ctx: &Ctx) -> Origin {
    classify(ctx.io.env, ctx.io.stdin_tty, ctx.io.err_tty)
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
        assert_eq!(classify(&with(&[]), true, true), Origin::Person);
    }

    #[test]
    fn a_harness_marker_is_an_agent() {
        assert_eq!(
            classify(&with(&["CLAUDECODE"]), false, false),
            Origin::UnattendedAgent
        );
        assert_eq!(
            classify(&with(&["CODEX_THREAD_ID"]), false, true),
            Origin::UnattendedAgent
        );
        // A terminal is no evidence the harness registered it as attended.
        assert_eq!(
            classify(&with(&["CLAUDECODE"]), true, true),
            Origin::UnattendedAgent
        );
    }

    #[test]
    fn neither_is_a_script() {
        assert_eq!(classify(&with(&[]), false, false), Origin::Script);
        assert_eq!(classify(&with(&[]), true, false), Origin::Script);
        assert_eq!(classify(&with(&[]), false, true), Origin::Script);
    }

    #[test]
    fn an_empty_marker_is_not_one() {
        assert_eq!(
            classify(&|_: &str| " ".to_string(), true, true),
            Origin::Person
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
