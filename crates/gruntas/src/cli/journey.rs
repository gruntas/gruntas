//! The journey log (R-ONB-19): what a person is put through, counted. Compiled
//! into debug (test) builds only, as the device-approval switch is, and on
//! only when `GRUNTAS_TEST_JOURNEY_LOG` names a file: one line per question
//! asked, browser opened, link printed, code entered, command run and wait,
//! `kind` then a tab and a detail. A release build has no such code and
//! ignores the variable. A line never holds a link, a code or an answer —
//! only that one happened (a wait holds its milliseconds).

use std::path::PathBuf;
use std::time::Duration;

/// The variable that names the file.
pub const VAR: &str = "GRUNTAS_TEST_JOURNEY_LOG";

// The agent build asks no such questions: only the full build constructs them.
#[cfg_attr(not(feature = "harness"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// A question put to the person (a prompt, a picker, a `[Y/n]`).
    Question(&'a str),
    /// A browser opened for the person.
    Browser,
    /// A link printed for the person to open.
    Link,
    /// A code entered by the person.
    Code,
    /// A command run on the person's behalf (a service manager, a vendor's login).
    Command(&'a str),
    /// Time spent waiting on something outside this process.
    Wait(Duration),
}

impl Event<'_> {
    /// The line this event writes, newline-free.
    pub fn line(&self) -> String {
        let flat = |s: &str| s.lines().next().unwrap_or("").trim().to_string();
        match self {
            Event::Question(what) => format!("question\t{}", flat(what)),
            Event::Browser => "browser\t".into(),
            Event::Link => "link\t".into(),
            Event::Code => "code\t".into(),
            Event::Command(what) => format!("command\t{}", flat(what)),
            Event::Wait(d) => format!("wait\t{}", d.as_millis()),
        }
    }
}

/// The file to write to: `named` when this is a debug build and it names one.
pub fn target(debug: bool, named: &str) -> Option<PathBuf> {
    (debug && !named.is_empty()).then(|| PathBuf::from(named))
}

/// A wait, recorded with its length when dropped: held across a loop that
/// waits on something outside this process, it counts the wait on every way out.
#[must_use = "the wait is recorded when this is dropped"]
pub struct Waiting(std::time::Instant);

/// Starts counting a wait.
pub fn waiting() -> Waiting {
    Waiting(std::time::Instant::now())
}

impl Drop for Waiting {
    fn drop(&mut self) {
        record(Event::Wait(self.0.elapsed()));
    }
}

/// Records `event`, if the log is on. Failing to write is silent: the log
/// must never change what the command does.
pub fn record(event: Event<'_>) {
    #[cfg(debug_assertions)]
    if let Some(path) = target(
        cfg!(debug_assertions),
        &std::env::var(VAR).unwrap_or_default(),
    ) {
        use std::io::Write as _;
        let mut open = std::fs::OpenOptions::new();
        open.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            open.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        if let Ok(mut f) = open.open(path) {
            let _ = writeln!(f, "{}", event.line());
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = event;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_ignores_the_variable() {
        assert_eq!(target(false, "/tmp/journey.log"), None);
        assert_eq!(target(true, ""), None);
        assert_eq!(
            target(true, "/tmp/journey.log"),
            Some(PathBuf::from("/tmp/journey.log"))
        );
    }

    #[test]
    fn a_line_is_one_line_with_no_value_in_it() {
        assert_eq!(
            Event::Question("Keep this machine available?\nIt syncs").line(),
            "question\tKeep this machine available?"
        );
        assert_eq!(
            Event::Wait(Duration::from_millis(1500)).line(),
            "wait\t1500"
        );
        assert_eq!(Event::Link.line(), "link\t");
        assert_eq!(Event::Code.line(), "code\t");
        assert_eq!(Event::Browser.line(), "browser\t");
        assert_eq!(
            Event::Command("systemctl --user enable").line(),
            "command\tsystemctl --user enable"
        );
    }
}
