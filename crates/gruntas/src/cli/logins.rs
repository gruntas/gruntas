//! `gruntas providers share` and `gruntas providers copy --from <machine>`
//! (the login copy spec, D6): the two verbs that hand a machine's Claude
//! Code and Codex logins to another of the person's own machines.
//!
//! This file is the terminal's side and nothing else: the arguments, the
//! machine `--from` names, and every line either prints, each rendered
//! from a result type of `gruntas_harness::logins`. The work is the
//! harness's two entry points (`logins::share::share`,
//! `logins::copy::copy`). Adding a machine (LC05) runs a copy through
//! `copy_from`, and says it with `say_copied` and `copy_error`.
//!
//! No line here ever holds a login: the result types carry account names,
//! reasons and a readiness fix, never a login's bytes (R-LOGIN-11).

use super::Ctx;
use super::synced::{keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::DeviceId;
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::copy::{self as copying, Copy};
use gruntas_harness::logins::share::{self as sharing, Share};
use gruntas_harness::logins::{
    Copied, CopyError, NotCopied, ShareError, ShareStep, ShareStopped, Shared,
};
use gruntas_harness::sync::machine_names::Named;
use serde_json::{Value, json};
use std::sync::Arc;

/// A name from another machine or from config, as a terminal shows it.
fn shown(s: &str) -> String {
    super::sync::printable(s)
}

/// One step of a share, as it is told.
fn step_line(step: ShareStep<'_>) -> String {
    match step {
        ShareStep::SigningIn { account } => format!(
            "{}: a browser opens for Claude's sign-in. Approve it in the Claude account this one uses.",
            shown(account)
        ),
        ShareStep::Shareable { account } => {
            format!("{} is shareable with your other machines.", shown(account))
        }
    }
}

fn stopped_words(why: ShareStopped) -> &'static str {
    match why {
        ShareStopped::Cancelled => "the sign-in was cancelled",
        ShareStopped::NotInstalled => "Claude Code isn't installed here",
        ShareStopped::MayBeShown => {
            "Claude Code's screen had no token heading gruntas knows, so all of it was shown; if a token was on it, revoke that token in your Claude account"
        }
        ShareStopped::Failed => "the sign-in failed",
    }
}

fn stopped_code(why: ShareStopped) -> &'static str {
    match why {
        ShareStopped::Cancelled => "cancelled",
        ShareStopped::NotInstalled => "not_installed",
        ShareStopped::MayBeShown => "token_may_be_shown",
        ShareStopped::Failed => "failed",
    }
}

/// A share's summary: how many accounts are shareable now, the ones left
/// as they were, and, when any is, the command another machine runs.
/// `machine` is this machine's name.
fn share_lines(done: &Shared, machine: Option<&str>) -> Vec<String> {
    let hint = || {
        format!(
            "On another machine: gruntas providers copy --from {}",
            machine.map_or_else(|| "<this machine>".to_string(), shown)
        )
    };
    if done.already_shareable {
        return vec![
            "Every Claude account here is already shareable.".to_string(),
            hint(),
        ];
    }
    let n = done.shareable.len();
    let mut first = format!(
        "{n} Claude account{} shareable.",
        if n == 1 { "" } else { "s" }
    );
    if !done.not_shared.is_empty() {
        let left: Vec<String> = done
            .not_shared
            .iter()
            .map(|(a, why)| format!("{} ({})", shown(a), stopped_words(*why)))
            .collect();
        first.push_str(&format!(" Not shared: {}.", left.join(", ")));
    }
    let mut lines = vec![first];
    if n > 0 {
        lines.push(hint());
    }
    lines
}

fn share_data(done: &Shared) -> Value {
    json!({
        "shareable": done.shareable,
        "already_shareable": done.already_shareable,
        "not_shared": done.not_shared.iter().map(|(a, why)| json!({ "account": a, "reason": stopped_code(*why) })).collect::<Vec<_>>(),
    })
}

fn engine(e: &gruntas_harness::engine::EngineError) -> Error {
    fail(&e.code, e.message.clone())
}

fn share_error(e: &ShareError) -> Error {
    match e {
        // A Problem, whose first line is shown as written: the command's
        // name opens it, in lower case as it is typed.
        // A next step for an agent that ran it: the person runs it, at a
        // terminal, never a command a script runs here.
        ShareError::NoTerminal => Problem::new("no_terminal", "gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve.").fix_elsewhere("Run it at a terminal", "gruntas providers share").into(),
        ShareError::Other(e) => engine(e),
    }
}

/// A copy's summary, from `holder`: what was copied, what was kept, and
/// each account no login came for, with why.
pub(super) fn copy_lines(done: &Copied, holder: &str) -> Vec<String> {
    let holder = shown(holder);
    let names = |v: &mut dyn Iterator<Item = &str>| v.map(shown).collect::<Vec<_>>().join(", ");
    let mut lines = Vec::new();
    if !done.copied.is_empty() {
        lines.push(format!(
            "Copied from {holder}: {}",
            names(&mut done.copied.iter().map(|c| c.account.as_str()))
        ));
    }
    for c in &done.copied {
        if let Some(fix) = &c.fix {
            lines.push(format!(
                "{} isn't ready here yet: {}",
                shown(&c.account),
                shown(fix)
            ));
        }
    }
    if !done.kept.is_empty() {
        lines.push(format!(
            "Kept (already signed in here): {}",
            names(&mut done.kept.iter().map(String::as_str))
        ));
    }
    for (account, why) in &done.not_copied {
        let account = shown(account);
        match why {
            NotCopied::NotShared => lines.push(format!(
                "Not copied: {account} isn't shared yet; run gruntas providers share on {holder}"
            )),
            NotCopied::NotFile => lines.push(format!(
                "Not copied: {account} keeps its login in the system credential store on {holder}"
            )),
            NotCopied::NotInstalled(why) => lines.push(format!(
                "Not copied: {account} couldn't be installed here ({})",
                shown(why)
            )),
            NotCopied::Unreadable => lines.push(format!(
                "Not copied: {account}'s login file couldn't be read on {holder}"
            )),
            NotCopied::TooLarge => {}
        }
    }
    let later: Vec<&str> = done
        .not_copied
        .iter()
        .filter(|(_, why)| *why == NotCopied::TooLarge)
        .map(|(a, _)| a.as_str())
        .collect();
    if !later.is_empty() {
        lines.push(format!(
            "{holder} has more logins than fit in one answer; run the same command again for: {}",
            names(&mut later.into_iter())
        ));
    }
    lines
}

fn not_copied_code(why: &NotCopied) -> &'static str {
    match why {
        NotCopied::NotShared => "not_shared",
        NotCopied::NotFile => "not_file",
        NotCopied::TooLarge => "too_large",
        NotCopied::NotInstalled(_) => "not_installed",
        NotCopied::Unreadable => "unreadable",
    }
}

fn copy_data(done: &Copied, holder: &str) -> Value {
    json!({
        "from": holder,
        "copied": done.copied.iter().map(|c| json!({ "account": c.account, "fix": c.fix })).collect::<Vec<_>>(),
        "kept": done.kept,
        "not_copied": done.not_copied.iter().map(|(a, why)| {
            let detail = match why {
                NotCopied::NotInstalled(why) => Some(why.as_str()),
                _ => None,
            };
            json!({ "account": a, "reason": not_copied_code(why), "detail": detail })
        }).collect::<Vec<_>>(),
    })
}

/// Why a copy from `holder` wrote nothing: its code and its one line. For
/// the command here and for adding a machine (LC05), which says the line
/// after "Couldn't copy accounts from <machine>:".
pub(super) fn copy_error_line(e: &CopyError, holder: &str) -> (String, String) {
    let holder = shown(holder);
    let (code, line) = match e {
        CopyError::NotYours => (
            "not_your_machine",
            format!("{holder} isn't one of your machines."),
        ),
        CopyError::ThisMachine => (
            "this_machine",
            format!("{holder} is this machine. Name another of your machines."),
        ),
        CopyError::Silent => (
            "host_silent",
            format!(
                "{holder} didn't answer within a minute. Is it online? gruntas machines lists it."
            ),
        ),
        CopyError::Outdated => (
            "host_outdated",
            format!("{holder} needs updating before it can share logins."),
        ),
        CopyError::BadAnswer => (
            "bad_answer",
            format!("The answer from {holder} didn't check out; nothing was written."),
        ),
        CopyError::NothingToShare => (
            "nothing_to_share",
            format!("{holder} has no logins to share."),
        ),
        CopyError::Busy => (
            "copy_running",
            "A copy is already running on this machine.".to_string(),
        ),
        CopyError::NotBuilt => ("not_built", copying::not_built()),
        CopyError::Other(e) => return (e.code.clone(), shown(&e.message)),
    };
    (code.to_string(), line)
}

/// `copy_error_line` as the command's error: a Problem, whose line is
/// shown as written, so a machine's name that opens it keeps its case.
pub(super) fn copy_error(e: &CopyError, holder: &str) -> Error {
    let (code, line) = copy_error_line(e, holder);
    Problem::new(&code, line).into()
}

fn say(ctx: &mut Ctx, lines: &[String], data: Value) -> Result<(), Error> {
    let text = lines.join("\n");
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, text)
}

/// `gruntas providers share [<account>…]`.
pub(super) fn share(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let provider = ProviderAuth {
        config: super::providers::config_path()?,
        credentials: super::providers::credentials_path()?,
        env: ctx.io.env,
    };
    let asked = Share {
        accounts: args,
        provider: &provider,
        interactive: ctx.io.stdin_tty && ctx.io.err_tty,
    };
    // Told on stderr as they happen, around the vendor's own sign-in.
    let err = &mut *ctx.io.stderr;
    let done = sharing::share(&asked, &mut |step| {
        let _ = writeln!(err, "{}", step_line(step));
    })
    .map_err(|e| share_error(&e))?;
    // This machine's name on the person's list, when it is on one.
    let machine = keys(ctx).ok().and_then(|k| {
        k.chain
            .devices()
            .iter()
            .find(|d| d.id() == k.device)
            .map(|d| d.name.clone())
    });
    let lines = share_lines(&done, machine.as_deref());
    if let Some(e) = none_shared(&done, &lines) {
        return Err(e);
    }
    say(ctx, &lines, share_data(&done))
}

/// Nothing made shareable, and something stopped: a failure, exit 1, that
/// carries what a success's data would, for a parser to say why of each
/// account.
fn none_shared(done: &Shared, lines: &[String]) -> Option<Error> {
    if !done.shareable.is_empty() || done.not_shared.is_empty() {
        return None;
    }
    let mut e = Problem::new("not_shared", lines.join("\n"));
    if let Value::Object(data) = share_data(done) {
        for (key, value) in data {
            e = e.data(&key, value);
        }
    }
    Some(e.into())
}

/// The machine `asked` names to copy from (R-LOGIN-5), resolved as every
/// command resolves a machine: a handle, an alias, its name on the list,
/// or the start of its id. Only the person's own machines answer to a name
/// (D1): a browser device, the recovery device, a device removed from the
/// list and a name nothing goes by are `NotYours`, and this machine, `me`,
/// is `ThisMachine`. The outer error is a name two machines answer to.
fn holder_of(
    chain: &Chain,
    named: &Named,
    me: &DeviceId,
    asked: &str,
) -> Result<Result<DeviceId, CopyError>, Error> {
    Ok(
        match super::synced::find_device(chain, named, asked)?.map(|d| d.id()) {
            None => Err(CopyError::NotYours),
            Some(device) if device == *me => Err(CopyError::ThisMachine),
            Some(device) => Ok(device),
        },
    )
}

/// A copy from one machine: the machine as it is shown, and what the copy
/// ended in.
pub(super) struct CopyRun {
    pub holder: String,
    pub outcome: Result<Copied, CopyError>,
}

/// Copies this machine's missing logins from `machine`, printing nothing:
/// `copy` below and adding a machine (LC05) both run it, and each says the
/// outcome in its own place (`say_copied`, `copy_error`). The outer error
/// is this machine's own: not set up, its keys unreadable, a name two
/// machines answer to.
pub(super) fn copy_from(ctx: &mut Ctx, machine: &str) -> Result<CopyRun, Error> {
    // Not set up says so first; then the list brought up to date from the
    // registry and verified, as before anything is sealed, so a machine
    // removed since this one last looked is no longer one to copy from.
    keys(ctx)?;
    super::synced::current(ctx)?;
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas providers copy")?;
    let named = super::synced::named(ctx, &k, &api);
    let name = |device: &DeviceId| {
        named
            .shown(&device.to_string())
            .unwrap_or_else(|| super::agents::name_of(&k, &device.to_string()))
    };
    let device = match holder_of(&k.chain, &named, &k.device, machine)? {
        Ok(device) => device,
        Err(CopyError::ThisMachine) => {
            return Ok(CopyRun {
                holder: name(&k.device),
                outcome: Err(CopyError::ThisMachine),
            });
        }
        Err(e) => {
            return Ok(CopyRun {
                holder: machine.to_string(),
                outcome: Err(e),
            });
        }
    };
    let holder = name(&device);
    let key = super::sync::keystore(ctx)?
        .device()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| crate::output::errors::not_set_up("This machine holds no sync keys yet"))?;
    let provider = ProviderAuth {
        config: super::providers::config_path()?,
        credentials: super::providers::credentials_path()?,
        env: ctx.io.env,
    };
    let asker = gruntas_harness::sync::announce::Announcer {
        api: Arc::new(api),
        keys: k.user,
        chain: k.chain,
        device: k.device,
    };
    let outcome = copying::copy(&Copy {
        asker: &asker,
        key: &key,
        holder: device,
        holder_name: &holder,
        provider: &provider,
    })
    .and_then(nothing_is_an_error);
    Ok(CopyRun { holder, outcome })
}

/// A copy that names no account at all has a line of its own, never an
/// empty summary.
fn nothing_is_an_error(done: Copied) -> Result<Copied, CopyError> {
    if done.copied.is_empty() && done.kept.is_empty() && done.not_copied.is_empty() {
        return Err(CopyError::NothingToShare);
    }
    Ok(done)
}

/// A copy's summary, said: for `copy` and for adding a machine (LC05).
pub(super) fn say_copied(ctx: &mut Ctx, done: &Copied, holder: &str) -> Result<(), Error> {
    say(ctx, &copy_lines(done, holder), copy_data(done, holder))
}

/// `gruntas providers copy --from <machine>`.
pub(super) fn copy(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(Problem::new(
            "unexpected_argument",
            format!(
                "gruntas providers copy takes --from <machine> and nothing else, and got {:?}",
                args.join(" ")
            ),
        )
        .fix("Like this", "gruntas providers copy --from <machine>")
        .into());
    }
    let asked = ctx.f.from.trim().to_string();
    if asked.is_empty() {
        return Err(
            Problem::new("missing_argument", "Name the machine to copy from")
                .why("gruntas machines lists yours")
                .fix("Like this", "gruntas providers copy --from <machine>")
                .into(),
        );
    }
    let run = copy_from(ctx, &asked)?;
    let done = run.outcome.map_err(|e| copy_error(&e, &run.holder))?;
    say_copied(ctx, &done, &run.holder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_harness::engine::EngineError;
    use gruntas_harness::logins::CopiedAccount;

    fn fix(e: Error) -> String {
        e.fix()
    }

    /// The spec's Screens, share: each line as written there.
    #[test]
    fn lc02_share_prints_the_screens_lines() {
        assert_eq!(
            step_line(ShareStep::SigningIn {
                account: "claude:elvinas-herder"
            }),
            "claude:elvinas-herder: a browser opens for Claude's sign-in. Approve it in the Claude account this one uses."
        );
        assert_eq!(
            step_line(ShareStep::Shareable {
                account: "claude:elvinas-herder"
            }),
            "claude:elvinas-herder is shareable with your other machines."
        );
        let done = Shared {
            shareable: vec![
                "claude:elvinas-herder".into(),
                "claude:elvinas-herder-2".into(),
                "claude:primevise".into(),
            ],
            not_shared: vec![("claude:trip1".into(), ShareStopped::Cancelled)],
            ..Shared::default()
        };
        assert_eq!(
            share_lines(&done, Some("primevise-arch")),
            [
                "3 Claude accounts shareable. Not shared: claude:trip1 (the sign-in was cancelled).",
                "On another machine: gruntas providers copy --from primevise-arch"
            ]
        );
        let one = Shared {
            shareable: vec!["claude:work".into()],
            ..Shared::default()
        };
        assert_eq!(
            share_lines(&one, Some("arch")),
            [
                "1 Claude account shareable.",
                "On another machine: gruntas providers copy --from arch"
            ]
        );
        let none = Shared {
            not_shared: vec![
                ("claude:a".into(), ShareStopped::Failed),
                ("claude:b".into(), ShareStopped::Cancelled),
                ("claude:c".into(), ShareStopped::NotInstalled),
            ],
            ..Shared::default()
        };
        assert_eq!(
            share_lines(&none, Some("arch")),
            [
                "0 Claude accounts shareable. Not shared: claude:a (the sign-in failed), claude:b (the sign-in was cancelled), claude:c (Claude Code isn't installed here)."
            ]
        );
        let already = Shared {
            already_shareable: true,
            ..Shared::default()
        };
        assert_eq!(
            share_lines(&already, Some("arch")),
            [
                "Every Claude account here is already shareable.",
                "On another machine: gruntas providers copy --from arch"
            ]
        );
        let shown = Shared {
            not_shared: vec![("claude:a".into(), ShareStopped::MayBeShown)],
            ..Shared::default()
        };
        assert_eq!(
            share_data(&shown)["not_shared"],
            json!([{ "account": "claude:a", "reason": "token_may_be_shown" }])
        );
        for l in share_lines(&shown, None)
            .iter()
            .chain(&share_lines(&none, None))
        {
            assert!(!l.contains('\u{2014}') && !l.contains('`'), "R-CLI-13: {l}");
        }
        assert_eq!(
            share_data(&done)["not_shared"],
            json!([{ "account": "claude:trip1", "reason": "cancelled" }])
        );
    }

    #[test]
    fn lc02_share_says_each_error() {
        // As a person reads it: the command's name as it is typed, never capitalised.
        let e = share_error(&ShareError::NoTerminal);
        assert_eq!(e.code(), "no_terminal");
        assert_eq!(
            crate::output::error(&e, Format::Human, false, false),
            "✗ gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve.\n\n→ Run it at a terminal:\n    gruntas providers share"
        );
        let body = crate::output::error_body(&e);
        assert_eq!(
            body["message"],
            "gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve."
        );
        // An agent is told the next step, and never handed it to run here.
        assert_eq!(
            fix(e.clone()),
            "gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve. Run it at a terminal: gruntas providers share"
        );
        assert_eq!(body["fix_command"], serde_json::Value::Null);
        assert_eq!(
            fix(share_error(&ShareError::Other(EngineError::new(
                "no_instance",
                "no account named claude:x"
            )))),
            "no account named claude:x"
        );
    }

    /// The spec's Screens, copy: each line as written there.
    #[test]
    fn lc02_copy_prints_the_screens_lines() {
        let account = |a: &str| CopiedAccount {
            account: a.into(),
            fix: None,
        };
        let done = Copied {
            copied: vec![
                account("claude:elvinas-herder"),
                account("claude:primevise"),
                account("claude:trip1"),
            ],
            kept: vec!["claude".into()],
            not_copied: vec![
                ("claude:elvinas-herder-2".into(), NotCopied::NotShared),
                ("codex".into(), NotCopied::NotFile),
            ],
        };
        assert_eq!(
            copy_lines(&done, "primevise-arch"),
            [
                "Copied from primevise-arch: claude:elvinas-herder, claude:primevise, claude:trip1",
                "Kept (already signed in here): claude",
                "Not copied: claude:elvinas-herder-2 isn't shared yet; run gruntas providers share on primevise-arch",
                "Not copied: codex keeps its login in the system credential store on primevise-arch",
            ]
        );
        let partial = Copied {
            copied: vec![CopiedAccount {
                account: "codex:a".into(),
                fix: Some("install Codex".into()),
            }],
            kept: vec![],
            not_copied: vec![
                ("codex:b".into(), NotCopied::TooLarge),
                (
                    "codex:c".into(),
                    NotCopied::NotInstalled("its directory could not be written".into()),
                ),
                ("codex:d".into(), NotCopied::TooLarge),
            ],
        };
        assert_eq!(
            copy_lines(&partial, "arch"),
            [
                "Copied from arch: codex:a",
                "codex:a isn't ready here yet: install Codex",
                "Not copied: codex:c couldn't be installed here (its directory could not be written)",
                "arch has more logins than fit in one answer; run the same command again for: codex:b, codex:d",
            ]
        );
        assert_eq!(
            copy_data(&partial, "arch")["not_copied"][1],
            json!({ "account": "codex:c", "reason": "not_installed", "detail": "its directory could not be written" })
        );
        let unreadable = Copied {
            not_copied: vec![("codex:e".into(), NotCopied::Unreadable)],
            ..Copied::default()
        };
        assert_eq!(
            copy_lines(&unreadable, "arch"),
            ["Not copied: codex:e's login file couldn't be read on arch"]
        );
        // Every reason the holder gives has its line.
        for r in gruntas_client::logins::Reason::ALL {
            assert_eq!(not_copied_code(&NotCopied::from(r)), r.code());
        }
    }

    #[test]
    fn lc02_copy_says_each_error() {
        let said = |e: CopyError| {
            let e = copy_error(&e, "primevise-arch");
            (
                e.code(),
                crate::output::error_body(&e)["message"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        };
        for (e, code, line) in [
            (
                CopyError::Silent,
                "host_silent",
                "primevise-arch didn't answer within a minute. Is it online? gruntas machines lists it.",
            ),
            (
                CopyError::Outdated,
                "host_outdated",
                "primevise-arch needs updating before it can share logins.",
            ),
            (
                CopyError::NotYours,
                "not_your_machine",
                "primevise-arch isn't one of your machines.",
            ),
            (
                CopyError::BadAnswer,
                "bad_answer",
                "The answer from primevise-arch didn't check out; nothing was written.",
            ),
            (
                CopyError::NothingToShare,
                "nothing_to_share",
                "primevise-arch has no logins to share.",
            ),
            (
                CopyError::Busy,
                "copy_running",
                "A copy is already running on this machine.",
            ),
            (
                CopyError::ThisMachine,
                "this_machine",
                "primevise-arch is this machine. Name another of your machines.",
            ),
            (
                CopyError::NotBuilt,
                "not_built",
                "gruntas providers copy is not built yet (LC04)",
            ),
        ] {
            assert_eq!(said(e), (code.to_string(), line.to_string()));
        }
        // A machine's name opens the line as it is written, never capitalised.
        let e = copy_error(&CopyError::NotYours, "no-such-machine");
        assert_eq!(
            crate::output::error(&e, Format::Human, false, false),
            "✗ no-such-machine isn't one of your machines."
        );
        assert_eq!(
            copy_error_line(&CopyError::Silent, "arch").1,
            "arch didn't answer within a minute. Is it online? gruntas machines lists it."
        );
        let e = copy_error(
            &CopyError::Other(EngineError::new("host_failed", "arch refused: \u{1b}[2Jno")),
            "arch",
        );
        assert_eq!(
            (
                e.code().as_str(),
                crate::output::error(&e, Format::Human, false, false).as_str()
            ),
            ("host_failed", "✗ arch refused: [2Jno")
        );
    }

    /// R-LOGIN-5, D1: `--from` takes one of the person's own machines and
    /// no other device, and never this machine.
    #[test]
    fn lc02_copy_resolves_only_another_of_the_persons_own_machines() {
        use gruntas_client::device_chain::{Change, Kind, Subject};
        use gruntas_client::e2e::{DeviceKey, SigningKey};
        let subject = |name: &str, kind: Kind| {
            let (d, s) = (DeviceKey::generate(), SigningKey::generate());
            (
                Subject {
                    kind,
                    name: name.into(),
                    os: if kind == Kind::Device {
                        "linux".into()
                    } else {
                        String::new()
                    },
                    device: d.public(),
                    signing: s.public(),
                },
                s,
            )
        };
        let ((x86, signing), (kit, kit_key)) = (
            subject("x86", Kind::Device),
            subject("recovery", Kind::Recovery),
        );
        let (arch, browser, gone) = (
            subject("primevise-arch", Kind::Device).0,
            subject("Chrome on macOS", Kind::Browser).0,
            subject("old-mini", Kind::Device).0,
        );
        let (chain, start) =
            Chain::start(x86.clone(), &signing, Some((kit.clone(), &kit_key)), 1).unwrap();
        let (chain, _) = chain
            .batch(
                &start.newest,
                vec![
                    Change::Add(arch.clone()),
                    Change::Add(browser.clone()),
                    Change::Add(gone.clone()),
                ],
                x86.id(),
                &signing,
                2,
            )
            .unwrap();
        let (chain, _) = chain
            .batch(
                &start.newest,
                vec![Change::Remove(gone.clone())],
                x86.id(),
                &signing,
                3,
            )
            .unwrap();
        let me = x86.id();
        let roster = gruntas_harness::sync::machine_names::roster_of(
            &chain,
            &me.to_string(),
            &Default::default(),
            None,
        );
        let named = Named::new(Default::default(), roster);
        let found = |asked: &str| holder_of(&chain, &named, &me, asked).unwrap();
        assert_eq!(found("primevise-arch"), Ok(arch.id()));
        assert_eq!(found("PRIMEVISE-ARCH"), Ok(arch.id()), "in any case");
        assert_eq!(
            found(&arch.id().to_string()[..8]),
            Ok(arch.id()),
            "by the start of its id"
        );
        assert_eq!(found("x86"), Err(CopyError::ThisMachine));
        assert_eq!(found(&me.to_string()), Err(CopyError::ThisMachine));
        for (what, device) in [
            ("a browser device", &browser),
            ("the recovery device", &kit),
            ("a removed machine", &gone),
        ] {
            assert_eq!(
                found(&device.name),
                Err(CopyError::NotYours),
                "{what}, by name"
            );
            assert_eq!(
                found(&device.id().to_string()),
                Err(CopyError::NotYours),
                "{what}, by id"
            );
        }
        assert_eq!(
            found("a-teammates-machine"),
            Err(CopyError::NotYours),
            "a name nothing goes by"
        );
        assert_eq!(found(""), Err(CopyError::NotYours));
    }

    /// A copy that names no account is the holder having nothing to share,
    /// never a blank line.
    #[test]
    fn lc02_a_copy_that_names_no_account_says_the_holder_has_none() {
        assert_eq!(
            nothing_is_an_error(Copied::default()),
            Err(CopyError::NothingToShare)
        );
        for done in [
            Copied {
                copied: vec![CopiedAccount {
                    account: "claude:a".into(),
                    fix: None,
                }],
                ..Copied::default()
            },
            Copied {
                kept: vec!["claude".into()],
                ..Copied::default()
            },
            Copied {
                not_copied: vec![("codex".into(), NotCopied::NotFile)],
                ..Copied::default()
            },
        ] {
            assert_eq!(nothing_is_an_error(done.clone()), Ok(done.clone()));
            assert!(
                copy_lines(&done, "arch").iter().all(|l| !l.is_empty())
                    && !copy_lines(&done, "arch").is_empty()
            );
        }
    }

    /// A name from another machine reaches the terminal without anything
    /// that could move the cursor.
    #[test]
    fn lc02_names_from_elsewhere_are_shown_clean() {
        let lines = copy_lines(
            &Copied {
                copied: vec![],
                kept: vec!["cl\u{1b}[2Jaude".into()],
                not_copied: vec![],
            },
            "ar\u{7}ch",
        );
        assert!(
            lines.iter().all(|l| !l.chars().any(char::is_control)),
            "{lines:?}"
        );
    }
}
