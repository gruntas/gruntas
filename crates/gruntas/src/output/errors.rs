//! The errors people meet most, as Problems (CLI language D2, L03): what
//! happened, why, and the one command that fixes it. Each is built here
//! once, so every command that meets it says it the same way.

use super::problem::Problem;
use gruntas_api::Error;

/// Sync's keys are missing: this machine was never set up, or never joined.
pub fn not_set_up(why: &str) -> Error {
    Problem::new("not_set_up", "Not set up on this machine")
        .why(why)
        .fix("Set it up", "gruntas setup")
        .into()
}

/// No API key for what needs one.
pub fn not_signed_in(why: &str) -> Error {
    Problem::new("not_authenticated", "Not signed in to gruntas")
        .why(why)
        .fix("Sign in", "gruntas login")
        .into()
}

/// A word that names no command; `fix` is `(label, command)`.
pub fn unknown_command(word: &str, fix: Option<(String, String)>) -> Error {
    let p = Problem::new("unknown_command", format!("No command called {word}"));
    match fix {
        Some((label, cmd)) => p.fix(label, cmd),
        None => p.fix("See the commands", "gruntas help"),
    }
    .into()
}

/// A command group named alone, or with a subcommand it lacks: `typed`
/// is the group as typed, `group` what it is now.
pub fn unknown_subcommand(
    typed: &str,
    sub: Option<&str>,
    group: &str,
    subs: &str,
    near: Option<&str>,
) -> Error {
    let what = match sub {
        Some(t) => format!("No command called {typed} {t}"),
        None => format!("{} needs one more word", super::fix::capitalised(typed)),
    };
    let p = Problem::new("unknown_command", what);
    // A list too long for one line is help's to give.
    let p = if subs.chars().count() <= 60 {
        p.why(format!("It takes {subs}"))
    } else {
        p
    };
    match near {
        Some(near) => p.fix("Did you mean", format!("gruntas {group} {near}")),
        None => p.fix("See them all", format!("gruntas help {group}")),
    }
    .into()
}

/// No machine of the person's answers to `name`.
pub fn no_machine(name: &str) -> Error {
    Problem::new("machine_unknown", format!("No machine called {name}"))
        .fix("See your machines", "gruntas machines")
        .into()
}

/// A machine that stopped announcing, so nothing was sent to it.
pub fn machine_silent(name: &str, seen: &str) -> Error {
    Problem::new("machine_unknown", format!("{name} is not answering"))
        .why(format!("Its server stopped announcing, {seen}"))
        .fix_elsewhere(
            format!("Start the server on {name}"),
            "gruntas server install",
        )
        .into()
}

/// Nothing on any board answers to `target`: `none` says what was looked
/// for, `no session` or `no machine or session`.
pub fn nothing_called(none: &str, target: &str) -> Error {
    Problem::new(
        "no_agent",
        format!("{} called {target}", super::fix::capitalised(none)),
    )
    .fix("See every session", "gruntas status")
    .into()
}

/// No session here answers to `id`.
pub fn no_session(id: &str) -> Error {
    Problem::new("no_session", format!("No session {id} on this machine"))
        .fix("See the sessions here", "gruntas sessions")
        .into()
}

/// A command that needs a session, given none.
pub fn session_needed(verb: &str) -> Error {
    Problem::new("no_session", "Name the session")
        .fix("Like this", format!("gruntas sessions {verb} <id>"))
        .into()
}

/// No project answers to `arg`; `close` names the ones it is near.
pub fn no_project(arg: &str, close: &[String]) -> Error {
    let p = Problem::new("unknown_project", format!("No project called {arg}"));
    // As many close matches as fit on the line.
    let mut named: Vec<&str> = Vec::new();
    for c in close {
        if named.iter().map(|n| n.len() + 4).sum::<usize>() + c.len() > 50 {
            break;
        }
        named.push(c);
    }
    let p = if named.is_empty() {
        p
    } else {
        p.why(format!("Did you mean {}?", named.join(" or ")))
    };
    p.fix("See every project", "gruntas projects").into()
}

/// The named account is not connected here; `here` lists the ones that are.
pub fn no_account(name: &str, here: &[String], connect: &str) -> Error {
    let p = Problem::new("no_account", format!("No account called {name}"));
    let p = if here.is_empty() {
        p.why("No account is connected here")
    } else {
        p.why(format!("Accounts here: {}", here.join(", ")))
    };
    p.fix("Connect it", connect).into()
}

/// No account here can run a turn.
pub fn none_ready(n: usize) -> Error {
    let why = match n {
        0 => "No account is connected here".to_string(),
        1 => "The one account here is not ready".to_string(),
        n => format!("None of the {n} accounts here is ready"),
    };
    Problem::new("none_ready", "Nothing here can run an agent")
        .why(why)
        .fix("Connect an account", "gruntas connect")
        .into()
}

/// Every account of the machine a task was pinned to is at its limit, the
/// first lifting at `until` (A18).
pub fn accounts_limited(machine: &str, until: Option<&str>) -> Error {
    let until = until.map(|u| format!(" until {u}")).unwrap_or_default();
    Problem::new(
        "rate_limited",
        format!("{machine}'s accounts are limited{until}"),
    )
    .fix("Run it elsewhere", "gruntas -p --on any \"…\"")
    .into()
}

/// This machine's server is not running.
pub fn server_down(name: &str) -> Error {
    Problem::new("server_down", format!("{name} is not taking work"))
        .why("Its server is not running")
        .fix("Start it", "gruntas server install")
        .into()
}

/// `key` names no gruntas worktree.
pub fn no_worktree(key: &str) -> Error {
    Problem::new("no_such_worktree", format!("No worktree called {key}"))
        .fix("See the worktrees", "gruntas worktrees")
        .into()
}

/// No home directory to keep `what` in.
pub fn no_home(what: &str) -> Error {
    Problem::new("no_home", format!("No home directory to keep {what} in"))
        .why("Set HOME, then run it again")
        .into()
}

/// A flag the command does not take.
pub fn unknown_flag(flag: &str, near: Option<&str>, help: &str) -> Error {
    let p = Problem::new("bad_flag", format!("No flag called {flag} here"));
    let p = match near {
        Some(near) => p.why(format!("Did you mean {near}?")),
        None => p,
    };
    p.fix("See its flags", help).into()
}

/// A flag given with no value.
pub fn flag_needs_value(flag: &str, help: &str) -> Error {
    Problem::new("bad_flag", format!("{flag} needs a value"))
        .fix("See its flags", help)
        .into()
}

/// Nothing was confirmed, so nothing changed: the end of a cancelled input.
pub fn cancelled() -> Error {
    Problem::new("selection_cancelled", "Cancelled, nothing changed").into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{Format, error, screen};

    /// R-CLI-1, L16: an error in four parts, in colour; its twin without is
    /// the binary's own (`error-not-signed-in`, in tests/cli_screens.rs).
    #[test]
    fn r_cli_1_an_error_in_colour_as_a_golden() {
        let text = format!(
            "$ gruntas whoami\n{}\n",
            error(
                &not_signed_in("There is no key to check"),
                Format::Human,
                false,
                true
            )
        );
        let file = std::path::PathBuf::from(format!(
            "{}/tests/fixtures/screens/error-not-signed-in.colour.txt",
            env!("CARGO_MANIFEST_DIR")
        ));
        if std::env::var_os("GRUNTAS_BLESS").is_some() {
            std::fs::write(&file, &text).unwrap();
        }
        assert_eq!(
            text,
            std::fs::read_to_string(&file).unwrap_or_default(),
            "error-not-signed-in.colour changed (GRUNTAS_BLESS=1 rewrites it)"
        );
    }

    /// A18: the refusal of a task for a machine whose accounts are all at
    /// their limit, as a golden, which `r_cli_13` lints.
    #[test]
    fn a18_a_limited_machines_refusal_as_a_golden() {
        let text = format!(
            "$ gruntas -p --on primevise-mbp-x86 \"…\"\n{}\n",
            error(
                &accounts_limited("primevise-mbp-x86", Some("18:30")),
                Format::Human,
                false,
                false
            )
        );
        let file = std::path::PathBuf::from(format!(
            "{}/tests/fixtures/screens/error-accounts-limited.txt",
            env!("CARGO_MANIFEST_DIR")
        ));
        if std::env::var_os("GRUNTAS_BLESS").is_some() {
            std::fs::write(&file, &text).unwrap();
        }
        assert_eq!(
            text,
            std::fs::read_to_string(&file).unwrap_or_default(),
            "error-accounts-limited changed (GRUNTAS_BLESS=1 rewrites it)"
        );
    }

    /// R-CLI-2, L03: the common errors' screens pass the lint, carry no
    /// code, and keep `fix` in JSON.
    #[test]
    fn r_cli_2_the_common_errors_pass_the_lint() {
        let all = [
            not_set_up("This machine holds no keys yet"),
            not_signed_in("Billing is a workspace's"),
            unknown_command(
                "pairing",
                Some(("To add a machine".into(), "gruntas machines add".into())),
            ),
            unknown_command("zzzz", None),
            unknown_subcommand(
                "machines",
                Some("frob"),
                "machines",
                "add, remove, rename or wake",
                Some("rename"),
            ),
            unknown_subcommand("cluster", None, "cluster", "create, show or share", None),
            no_machine("studio"),
            machine_silent("mbp-x86", "last seen 2h ago"),
            nothing_called("no machine or session", "abc123"),
            no_session("abc123"),
            session_needed("show"),
            no_project("grunt", &["gruntas (github.com/trip1/gruntas)".into()]),
            no_account(
                "work",
                &[
                    "claude".into(),
                    "claude:herder".into(),
                    "claude:trip1".into(),
                ],
                "gruntas connect anthropic --name work",
            ),
            none_ready(2),
            server_down("primevise-arch"),
            accounts_limited("primevise-mbp-x86", Some("18:30")),
            accounts_limited("primevise-mbp-x86", None),
            no_worktree("feature-x"),
            no_home("the gruntas plugin"),
            unknown_flag("--nope", Some("--note"), "gruntas help push"),
            flag_needs_value("--resume", "gruntas help"),
            cancelled(),
        ];
        assert_eq!(all.len(), 22);
        for e in &all {
            for colour in [false, true] {
                let human = error(e, Format::Human, false, colour);
                let plain = regex_lite::Regex::new("\x1b\\[[0-9;]*m")
                    .unwrap()
                    .replace_all(&human, "")
                    .into_owned();
                // What was typed, which the screen echoes.
                let typed = "$ gruntas pairing zzzz frob studio mbp-x86 abc123 grunt work feature-x --nope --resume\n";
                assert_eq!(
                    screen::lint_kind(&format!("{typed}{plain}"), screen::Kind::Error),
                    [],
                    "{plain}"
                );
                assert!(!plain.contains(&e.code()), "no code: {plain}");
            }
            let json: serde_json::Value =
                serde_json::from_str(&error(e, Format::Json, false, false)).unwrap();
            for key in [
                "error",
                "fix",
                "message",
                "fix_command",
                "question",
                "retryable",
            ] {
                assert!(json["error"].get(key).is_some(), "{key} in {json}");
            }
        }
    }
}
