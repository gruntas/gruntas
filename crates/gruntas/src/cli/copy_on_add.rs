//! Adding a machine ends with the offer to copy the accounts of the machine
//! that added it (the login copy spec, D7, R-LOGIN-12): `Copy your accounts
//! from <machine> to this machine? [Y/n]`, yes by default. With no terminal
//! the copy runs without the question. A copy that fails never fails the
//! add: the machine stays added, and the lines name the command to try
//! again.
//!
//! A code-pairing join (`gruntas setup`, bare `gruntas`, `--code-stdin`)
//! asks here and copies here (`after_join`). Way A asks on the adding
//! machine and runs the copy on the new one over its own ssh
//! (`way_a::copy_over`), with `wanted` and `say_failed` from here. The copy
//! itself, and every line of its summary, is `logins`'s.

use super::Ctx;
use crate::output::Format;
use crate::output::problem::Question;
use gruntas_api::Error;
use gruntas_client::e2e::DeviceId;
use gruntas_harness::logins::CopyError;

/// D7's question: from `from` to this machine, or to `to` when the accounts
/// go to a machine other than the one asking (way A).
fn question(from: &str, to: Option<&str>) -> String {
    format!(
        "Copy your accounts from {from} to {}?",
        to.unwrap_or("this machine")
    )
}

/// Whether to copy: at a terminal the person says, Enter alone a yes; with
/// no terminal, yes without a question (D7). Esc or Ctrl-C is a no.
pub(super) fn wanted(ctx: &mut Ctx, from: &str, to: Option<&str>) -> bool {
    if !super::input::terminal(ctx) {
        return true;
    }
    super::input::confirm(
        ctx,
        &Question::yes_no("copy_accounts", question(from, to)).default("y"),
        None,
    )
    .unwrap_or(false)
}

/// A copy from `holder` that failed for `why`, said so the add still stands
/// (R-LOGIN-12, Screens): a `!` line, wrapped to 72 columns, then the
/// command that tries again under its label (CLI language D1: no
/// semicolon, and not a `→`, which is the screen's one next action). The
/// copy runs on the new machine: `gruntas` here, or, from the machine that
/// added it over ssh (way A), `remote`, the command that runs gruntas there.
fn failed_lines(holder: &str, why: &str, remote: Option<&str>) -> Vec<String> {
    let holder = super::sync::printable(holder);
    let why = super::sync::printable(why.trim())
        .trim_end_matches('.')
        .to_string();
    let mut lines = crate::output::ui::wrap(
        &format!("Couldn't copy accounts from {holder}: {why}."),
        70,
        "",
        "  ",
    );
    lines.push("  The machine is added. To try again:".into());
    lines.push(format!(
        "    {} providers copy --from {holder}",
        remote.unwrap_or("gruntas")
    ));
    lines
}

/// `failed_lines`, said on stderr, the first as a warning.
pub(super) fn say_failed(ctx: &mut Ctx, holder: &str, why: &str, remote: Option<&str>) {
    let lines = failed_lines(holder, why, remote);
    ctx.warn(&lines[0]);
    for line in &lines[1..] {
        let _ = writeln!(ctx.io.stderr, "{line}");
    }
}

/// A line of the copy's outcome, said where its summary is: stdout, or
/// with `--json`, whose stdout is the command's own, stderr.
pub(super) fn say_line(ctx: &mut Ctx, line: &str) {
    let _ = if ctx.format == Format::Human {
        writeln!(ctx.io.stdout, "{line}")
    } else {
        writeln!(ctx.io.stderr, "{line}")
    };
}

/// A holder with nothing to share is no failure: the line says so, with
/// no `!` and nothing to try again.
pub(super) fn nothing_to_share(holder: &str) -> String {
    super::logins::copy_error_line(&CopyError::NothingToShare, holder).1
}

/// The name `device` has on this machine's verified list, or its id.
fn name_of(ctx: &Ctx, device: &DeviceId) -> String {
    super::synced::keys(ctx)
        .ok()
        .and_then(|k| {
            k.chain
                .devices()
                .iter()
                .find(|d| d.id() == *device)
                .map(|d| d.name.clone())
        })
        .unwrap_or_else(|| device.to_string())
}

/// The end of a code-pairing join: asks about `from`, the machine that
/// added this one, and on a yes copies from it and says the summary. A
/// summary goes to stdout as `providers copy` says it, or with `--json`,
/// whose stdout is the command's own, to stderr as words.
pub(super) fn after_join(ctx: &mut Ctx, from: &DeviceId) {
    let name = name_of(ctx, from);
    if !wanted(ctx, &name, None) {
        return;
    }
    // The holder as the copy shows it, in every line after the question.
    let (holder, why) = match super::logins::copy_from(ctx, &from.to_string()) {
        Ok(super::logins::CopyRun {
            holder,
            outcome: Ok(done),
        }) => {
            if ctx.format == Format::Human {
                let _ = super::logins::say_copied(ctx, &done, &holder);
            } else {
                for line in super::logins::copy_lines(&done, &holder) {
                    let _ = writeln!(ctx.io.stderr, "{line}");
                }
            }
            return;
        }
        Ok(super::logins::CopyRun {
            holder,
            outcome: Err(CopyError::NothingToShare),
        }) => return say_line(ctx, &nothing_to_share(&holder)),
        Ok(super::logins::CopyRun {
            holder,
            outcome: Err(e),
        }) => {
            let why = super::logins::copy_error_line(&e, &holder).1;
            (holder, why)
        }
        Err(e) => (name, message(&e)),
    };
    say_failed(ctx, &holder, &why, None);
}

/// An error's one line, as a person reads it.
fn message(e: &Error) -> String {
    crate::output::error_body(e)["message"]
        .as_str()
        .map_or_else(|| e.fix(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spec's Screens, adding a machine: the question, and the lines a
    /// failed copy is said in, in the CLI language (72 columns, no
    /// semicolon).
    #[test]
    fn lc05_adding_a_machine_says_the_screens_lines() {
        assert_eq!(
            question("primevise-arch", None),
            "Copy your accounts from primevise-arch to this machine?"
        );
        assert_eq!(
            question("primevise-arch", Some("studio")),
            "Copy your accounts from primevise-arch to studio?"
        );
        let lines = failed_lines(
            "primevise-arch",
            "primevise-arch didn't answer within a minute. Is it online? gruntas machines lists it.",
            None,
        );
        assert_eq!(
            lines,
            [
                "Couldn't copy accounts from primevise-arch: primevise-arch didn't",
                "  answer within a minute. Is it online? gruntas machines lists it.",
                "  The machine is added. To try again:",
                "    gruntas providers copy --from primevise-arch",
            ]
        );
        // Way A says the command that runs it on the new machine.
        assert_eq!(
            failed_lines(
                "laptop",
                "studio needs updating before it can copy accounts",
                Some("ssh studio .local/bin/gruntas")
            )[3],
            "    ssh studio .local/bin/gruntas providers copy --from laptop"
        );
        assert_eq!(nothing_to_share("laptop"), "laptop has no logins to share.");
        // With the `! ` it is said under.
        assert!(
            lines
                .iter()
                .all(|l| l.chars().count() + 2 <= 72 && !l.contains(';')),
            "{lines:?}"
        );
        // Nothing from another machine moves the cursor.
        assert!(
            failed_lines("ar\u{1b}[2Jch", "no\u{7}pe", None)
                .iter()
                .all(|l| !l.chars().any(char::is_control))
        );
    }
}
