//! The failure catalog (D18): every way the action refuses, each as one
//! short line and exactly one fix. A [`Refusal`] is the wire's Problem:
//! the terminal makes its `output::Problem` of it (the line, then the fix's
//! label over its command), Telegram says the line and offers the fix.
//!
//! The lines follow D19: no ids, paths, accounts or models. The machine is
//! named only when the work is queued, or the machine is asleep.
//!
//! A fix's command is run as it is, pasted or by a script reading
//! `fix_command`. Anything in it that came from someone else (a title, a
//! sentence, a machine's name) is cleaned to one line (`lists::clean`) and
//! made one shell word that POSIX shells and fish read alike
//! (`shell::operand`), never put between double quotes: a title is a
//! person's sentence, and on a chat start an unsigned one.
//!
//! An older side reading a code it does not know ([`Failure::of`] is none)
//! still has the line and the fix to show.

use super::Harness;
use crate::shell::operand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One D18 failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// No machine of the person's can get the project's clone.
    NoClone,
    /// The project's clone is not trusted.
    Untrusted,
    /// The work waits on a machine for a free slot. Said beside a
    /// `started` decision (`SessionRef::notice`), not as a refusal: the
    /// work is accepted (D8).
    Queued,
    /// The harness is not signed in.
    NotSignedIn,
    /// The project is not opted in to sessions started from a chat (D13).
    NotOptedIn,
    /// The person's daily cap of sessions started from a chat is reached
    /// (D13).
    AtCap,
    /// The machine the assistant runs on is asleep.
    AssistantAsleep,
    /// The session crashed, its work kept.
    Crashed,
    /// Every account is out of usage.
    OutOfUsage,
}

impl Failure {
    pub const ALL: [Failure; 9] = [
        Failure::NoClone,
        Failure::Untrusted,
        Failure::Queued,
        Failure::NotSignedIn,
        Failure::NotOptedIn,
        Failure::AtCap,
        Failure::AssistantAsleep,
        Failure::Crashed,
        Failure::OutOfUsage,
    ];

    /// The code a refusal carries, and a script branches on.
    pub fn code(self) -> &'static str {
        match self {
            Failure::NoClone => "no_clone",
            Failure::Untrusted => "untrusted",
            Failure::Queued => "queued",
            Failure::NotSignedIn => "not_signed_in",
            Failure::NotOptedIn => "not_opted_in",
            Failure::AtCap => "at_cap",
            Failure::AssistantAsleep => "assistant_asleep",
            Failure::Crashed => "crashed",
            Failure::OutOfUsage => "out_of_usage",
        }
    }

    pub fn of(code: &str) -> Option<Failure> {
        Failure::ALL.into_iter().find(|f| f.code() == code)
    }
}

/// The one fix a refusal offers: what to do, and the command that does it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    /// As a person reads it: "Wake it".
    pub label: String,
    /// The command, alone: `gruntas machines wake studio`.
    pub command: String,
}

/// A refusal (D18): one short line and exactly one fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    /// A `Failure`'s code, or one a newer side added.
    pub code: String,
    /// The one line: what happened.
    pub line: String,
    pub fix: Fix,
}

impl Refusal {
    fn new(f: Failure, line: String, label: &str, command: impl Into<String>) -> Refusal {
        Refusal {
            code: f.code().into(),
            line,
            fix: Fix {
                label: label.into(),
                command: command.into(),
            },
        }
    }

    /// Its failure, when this side knows the code.
    pub fn failure(&self) -> Option<Failure> {
        Failure::of(&self.code)
    }
}

/// No machine of the person's can get `project`'s clone.
pub fn no_clone(project: &str) -> Refusal {
    Refusal::new(
        Failure::NoClone,
        format!("No machine of yours can get {project}"),
        "Clone it on one, then in the clone run",
        "gruntas trust",
    )
}

/// `project`'s clone is not trusted.
pub fn untrusted(project: &str) -> Refusal {
    Refusal::new(
        Failure::Untrusted,
        format!("{project} is not trusted yet"),
        "In its clone, run",
        "gruntas trust",
    )
}

/// The work waits on `machine` for a free slot: the line a queued start's
/// `SessionRef::notice` carries.
pub fn queued(machine: &str) -> Refusal {
    Refusal::new(
        Failure::Queued,
        format!("Queued on {machine} until a session there ends"),
        "See what runs there",
        "gruntas status",
    )
}

/// `harness` is not signed in.
pub fn not_signed_in(harness: Harness) -> Refusal {
    let command = match harness {
        Harness::Claude => "gruntas connect anthropic",
        Harness::Codex => "gruntas connect openai",
        Harness::Pi | Harness::Unknown => "gruntas connect",
    };
    Refusal::new(
        Failure::NotSignedIn,
        format!("{} is not signed in", harness.name()),
        "Sign it in",
        command,
    )
}

/// The command that opts a repo in to sessions started from a chat (D13):
/// run at a terminal, in the repo's clone; stored on that machine, never in
/// the repo. U08 implements exactly this command.
pub const OPT_IN_COMMAND: &str = "gruntas trust --chat";

/// `project` is not opted in to sessions started from a chat (D13).
pub fn not_opted_in(project: &str) -> Refusal {
    Refusal::new(
        Failure::NotOptedIn,
        format!("{project} does not take sessions from a chat yet"),
        "At a terminal, in its clone, run",
        OPT_IN_COMMAND,
    )
}

/// The most sessions a person starts from a chat in a day, counted by the
/// machine that runs the work (D13, assumed).
pub const CHAT_STARTS_A_DAY: usize = 20;

/// The longest sentence the cap's fix echoes, in characters: past it the
/// fix is bare `gruntas sessions new`, so the refusal stays one short line
/// and one fix.
pub const MAX_ECHOED: usize = 80;

/// The person has started `cap` sessions from a chat today (D13): the one
/// fix is to start `sentence` at a terminal, which the cap does not count.
/// A terminal command by design: no entrance makes it a button that runs
/// it, and no agent runs it for the person (it would start an unsigned
/// sentence with a terminal's rights).
pub fn at_cap(cap: usize, sentence: &str) -> Refusal {
    let sentence = crate::lists::clean(sentence);
    // No sentence (the start policy is not handed one) or a long one: the
    // bare command.
    let command = if sentence.trim().is_empty() || sentence.chars().count() > MAX_ECHOED {
        "gruntas sessions new".to_string()
    } else {
        format!("gruntas sessions new {}", operand(&sentence))
    };
    Refusal::new(
        Failure::AtCap,
        format!("You started {cap} sessions from a chat today"),
        "Start it at a terminal",
        command,
    )
}

/// `machine`, where the assistant runs, is asleep.
pub fn assistant_asleep(machine: &str) -> Refusal {
    let machine = crate::lists::clean(machine);
    Refusal::new(
        Failure::AssistantAsleep,
        format!("{machine} is asleep, and the assistant runs there"),
        "Wake it",
        format!("gruntas machines wake {}", operand(&machine)),
    )
}

/// The session `title` crashed, its work kept.
pub fn crashed(title: &str) -> Refusal {
    // Cleaned as the title was (`words::clean`), so the words it echoes
    // are the title's own, joiners and all.
    let title = super::words::clean(title);
    Refusal::new(
        Failure::Crashed,
        format!("{title} stopped. Its work is kept"),
        "Pick it up again",
        format!("gruntas sessions attach {}", operand(&title)),
    )
}

/// Every account is out of usage, until `until` when it is known.
pub fn out_of_usage(until: Option<&str>) -> Refusal {
    let until = until.map(|u| format!(" until {u}")).unwrap_or_default();
    Refusal::new(
        Failure::OutOfUsage,
        format!("Every account is out of usage{until}"),
        "Connect another",
        "gruntas connect",
    )
}

/// One refusal of each failure, as the catalog's tests and the fakes build
/// them: a project `gruntas`, a machine `studio`, a session `Fix the login
/// test`.
pub fn example(f: Failure) -> Refusal {
    match f {
        Failure::NoClone => no_clone("gruntas"),
        Failure::Untrusted => untrusted("gruntas"),
        Failure::Queued => queued("studio"),
        Failure::NotSignedIn => not_signed_in(Harness::Codex),
        Failure::NotOptedIn => not_opted_in("gruntas"),
        Failure::AtCap => at_cap(CHAT_STARTS_A_DAY, "fix the login test in gruntas"),
        Failure::AssistantAsleep => assistant_asleep("studio"),
        Failure::Crashed => crashed("Fix the login test"),
        Failure::OutOfUsage => out_of_usage(Some("18:30")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D18: every failure in the catalog, each with its own code, one line
    /// and exactly one fix, a label and a command.
    #[test]
    fn d18_every_failure_is_one_line_and_one_fix() {
        let mut codes = std::collections::BTreeSet::new();
        for f in Failure::ALL {
            let r = example(f);
            assert_eq!(r.failure(), Some(f));
            assert!(codes.insert(r.code.clone()), "{} twice", r.code);
            assert!(
                !r.line.is_empty() && !r.line.contains('\n'),
                "{f:?}: one line"
            );
            assert!(
                !r.fix.label.is_empty()
                    && !r.fix.command.is_empty()
                    && !r.fix.command.contains('\n'),
                "{f:?}: one fix"
            );
            assert!(r.fix.command.starts_with("gruntas "), "{f:?}: a command");
        }
        assert_eq!(codes.len(), 9);
        for h in [Harness::Claude, Harness::Codex, Harness::Pi] {
            assert!(not_signed_in(h).line.starts_with(h.name()));
        }
        assert_eq!(out_of_usage(None).line, "Every account is out of usage");
        assert_eq!(
            example(Failure::AtCap).fix.command,
            "gruntas sessions new 'fix the login test in gruntas'"
        );
        assert_eq!(example(Failure::NotOptedIn).fix.command, OPT_IN_COMMAND);
    }

    /// A title, sentence or machine name from someone else is one
    /// single-quoted shell word in a fix: nothing in it runs.
    #[test]
    fn d18_a_fix_quotes_what_it_was_handed() {
        use crate::shell::tests::{HOSTILE, fish_word, posix_word};
        for hostile in HOSTILE.iter().copied().filter(|h| !h.starts_with('-')) {
            for (r, prefix) in [
                (crashed(hostile), "gruntas sessions attach "),
                (at_cap(20, hostile), "gruntas sessions new "),
                (assistant_asleep(hostile), "gruntas machines wake "),
            ] {
                let word = r
                    .fix
                    .command
                    .strip_prefix(prefix)
                    .unwrap_or_else(|| panic!("{}", r.fix.command));
                assert_eq!(
                    posix_word(word).as_deref(),
                    Some(hostile),
                    "POSIX: {}",
                    r.fix.command
                );
                assert_eq!(
                    fish_word(word).as_deref(),
                    Some(hostile),
                    "fish: {}",
                    r.fix.command
                );
            }
        }
        assert_eq!(
            assistant_asleep("my mac; id").fix.command,
            "gruntas machines wake 'my mac; id'"
        );
        assert_eq!(
            crashed("--all of it").fix.command,
            "gruntas sessions attach -- '--all of it'"
        );
        // One line, no control character, in all three.
        assert_eq!(
            at_cap(20, "fix\nit\u{1b}[2J").fix.command,
            "gruntas sessions new 'fix it[2J'"
        );
        assert_eq!(
            crashed("fix\nit\u{1b}[2J").fix.command,
            "gruntas sessions attach 'fix it[2J'"
        );
        assert_eq!(
            assistant_asleep("stu\ndio\u{202e}").fix.command,
            "gruntas machines wake 'stu dio'"
        );
        assert_eq!(crashed("fix\nit").line, "fix it stopped. Its work is kept");
        // The title's own cleaning: a joiner inside a Persian word stays, so
        // `attach` names the session by the title's words.
        let persian = "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645} fix";
        assert_eq!(
            crashed(persian).fix.command,
            format!("gruntas sessions attach '{persian}'")
        );
        assert_eq!(
            crashed(&super::super::words::title(persian, None))
                .fix
                .command,
            format!("gruntas sessions attach '{persian}'")
        );
        assert_eq!(
            crashed("check\u{200c}out").fix.command,
            "gruntas sessions attach 'checkout'"
        );
        // A long sentence is not echoed: the fix stays one short line.
        let long = "x ".repeat(41);
        assert_eq!(at_cap(20, &long).fix.command, "gruntas sessions new");
        assert_eq!(at_cap(20, "").fix.command, "gruntas sessions new");
        assert_eq!(
            at_cap(20, &"y".repeat(MAX_ECHOED)).fix.command,
            format!("gruntas sessions new '{}'", "y".repeat(MAX_ECHOED))
        );
    }

    /// D19: the machine is named only when queued or asleep.
    #[test]
    fn d19_the_machine_is_named_only_when_queued_or_asleep() {
        for f in Failure::ALL {
            let r = example(f);
            let says = r.line.contains("studio") || r.fix.label.contains("studio");
            assert_eq!(
                says,
                matches!(f, Failure::Queued | Failure::AssistantAsleep),
                "{f:?}: {}",
                r.line
            );
        }
    }

    /// A newer side's code reads as no failure this side knows, and keeps
    /// its line and fix.
    #[test]
    fn an_unknown_code_keeps_its_line_and_fix() {
        let r: Refusal = serde_json::from_str(r#"{"code":"someFuture","line":"Not yet","fix":{"label":"Update","command":"gruntas upgrade"},"more":1}"#).unwrap();
        assert_eq!(r.failure(), None);
        assert_eq!(r.line, "Not yet");
    }
}
