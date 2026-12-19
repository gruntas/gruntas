//! The PR's refusals (D15, `gruntas_harness::pr`) as the terminal says
//! them: each made the CLI's Problem passes the CLI language's lint for an
//! error screen, says no id, path, account or model (D19), and has one fix.
#![cfg(feature = "harness")]

use gruntas::output::problem::Problem;
use gruntas::output::screen;
use gruntas_harness::pr;

#[test]
fn d15_every_pr_refusal_is_a_problem_with_one_fix_that_passes_the_lint() {
    let title = "Fix the login test";
    let command = "gh pr create --repo 'gruntas/gruntas' --head 'gruntas/fix-the-login-test' --base 'main' --title 'Fix the login test' --body ''".to_string();
    for r in [
        pr::not_pushed(title),
        pr::on_default_branch(title),
        pr::uncommitted(title),
        pr::not_opened(title, command),
    ] {
        let p = Problem::new(&r.code, &r.line).fix(&r.fix.label, &r.fix.command);
        assert_eq!(
            p.fix_command(),
            Some(r.fix.command.as_str()),
            "{}: the fix runs as it is",
            r.code
        );
        let human = p.human(false).join("\n");
        assert_eq!(
            screen::lint_kind(&human, screen::Kind::Error),
            [],
            "{}:\n{human}",
            r.code
        );
        assert_eq!(human.matches('→').count(), 1, "{}: one fix", r.code);
        assert!(
            !r.line.contains('/') && !r.fix.label.contains('/'),
            "{}: no path",
            r.code
        );
        println!("{human}\n");
    }
}
