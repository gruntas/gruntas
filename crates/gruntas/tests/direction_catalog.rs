//! Direction's failure catalog (D18) as the terminal says it: each
//! refusal made the CLI's Problem (its line, then the one fix's label over
//! its command) passes the CLI language's lint for an error screen, says
//! no id, path, account or model (D19), and has exactly one fix.
#![cfg(feature = "harness")]

use gruntas::output::problem::Problem;
use gruntas::output::screen;
use gruntas_client::direction::failure::{self, Failure};

/// A refusal as the terminal entrance (U05) makes it a Problem.
fn problem(r: &gruntas_client::direction::Refusal) -> Problem {
    Problem::new(&r.code, &r.line).fix(&r.fix.label, &r.fix.command)
}

#[test]
fn d18_every_failure_is_a_problem_with_one_fix_that_passes_the_lint() {
    for f in Failure::ALL {
        let r = failure::example(f);
        let p = problem(&r);
        assert!(p.fix.is_some() && p.why.is_none(), "{f:?}: one line and one fix");
        assert_eq!(p.fix_command(), Some(r.fix.command.as_str()), "{f:?}: the fix runs as it is");
        let human = p.human(false).join("\n");
        assert_eq!(screen::lint_kind(&human, screen::Kind::Error), [], "{f:?}:\n{human}");
        assert_eq!(human.matches('→').count(), 1, "{f:?}: one fix");
        for never in ["0190f3c2", "/home", "claude:", "opus", "sonnet", "anthropic:"] {
            assert!(!r.line.contains(never) && !r.fix.label.contains(never), "{f:?} says {never}");
        }
        println!("{human}\n");
    }
}
