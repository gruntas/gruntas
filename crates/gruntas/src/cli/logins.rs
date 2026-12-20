//! `gruntas providers share` and `gruntas providers copy --from <machine>`
//! (the login copy spec, D6): the two verbs that hand a machine's Claude
//! Code and Codex logins to another of the person's own machines.
//!
//! This file is the terminal's side and nothing else: the arguments, the
//! machine `--from` names, and every line either prints, each rendered
//! from a result type of `gruntas_harness::logins`. The work is the
//! harness's two entry points (`logins::share::share`,
//! `logins::copy::copy`), which answer "not built yet" until their tickets
//! fill them; neither needs a change here.
//!
//! No line here ever holds a login: the result types carry account names,
//! reasons and a readiness fix, never a login's bytes (R-LOGIN-11).

use super::synced::{keys, signed};
use super::Ctx;
use crate::output::problem::Problem;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::copy::{self as copying, Copy};
use gruntas_harness::logins::share::{self as sharing, Share};
use gruntas_harness::logins::{Copied, CopyError, NotCopied, ShareError, ShareStep, ShareStopped, Shared};
use serde_json::{json, Value};
use std::sync::Arc;

/// A name from another machine or from config, as a terminal shows it.
fn shown(s: &str) -> String {
    super::sync::printable(s)
}

/// One step of a share, as it is told.
fn step_line(step: ShareStep<'_>) -> String {
    match step {
        ShareStep::SigningIn { account } => format!("{} — a browser opens for Claude's sign-in. Approve it in the Claude account this one uses.", shown(account)),
        ShareStep::Shareable { account } => format!("{} — shareable with your other machines.", shown(account)),
    }
}

fn stopped_words(why: ShareStopped) -> &'static str {
    match why {
        ShareStopped::Cancelled => "the sign-in was cancelled",
        ShareStopped::Failed => "the sign-in failed",
    }
}

fn stopped_code(why: ShareStopped) -> &'static str {
    match why {
        ShareStopped::Cancelled => "cancelled",
        ShareStopped::Failed => "failed",
    }
}

/// A share's summary: how many accounts are shareable now, the ones left
/// as they were, and, when any is, the command another machine runs.
/// `machine` is this machine's name.
fn share_lines(done: &Shared, machine: Option<&str>) -> Vec<String> {
    let n = done.shareable.len();
    let mut first = format!("{n} Claude account{} shareable.", if n == 1 { "" } else { "s" });
    if !done.not_shared.is_empty() {
        let left: Vec<String> = done.not_shared.iter().map(|(a, why)| format!("{} ({})", shown(a), stopped_words(*why))).collect();
        first.push_str(&format!(" Not shared: {}.", left.join(", ")));
    }
    let mut lines = vec![first];
    if n > 0 {
        lines.push(format!("On another machine: gruntas providers copy --from {}", machine.map_or_else(|| "<this machine>".to_string(), shown)));
    }
    lines
}

fn share_data(done: &Shared) -> Value {
    json!({
        "shareable": done.shareable,
        "not_shared": done.not_shared.iter().map(|(a, why)| json!({ "account": a, "reason": stopped_code(*why) })).collect::<Vec<_>>(),
    })
}

fn engine(e: &gruntas_harness::engine::EngineError) -> Error {
    fail(&e.code, e.message.clone())
}

fn share_error(e: &ShareError) -> Error {
    match e {
        ShareError::NoTerminal => fail("no_terminal", "gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve."),
        ShareError::NotBuilt => fail("not_built", sharing::not_built()),
        ShareError::Other(e) => engine(e),
    }
}

/// A copy's summary, from `holder`: what was copied, what was kept, and
/// each account no login came for, with why.
fn copy_lines(done: &Copied, holder: &str) -> Vec<String> {
    let holder = shown(holder);
    let names = |v: &mut dyn Iterator<Item = &str>| v.map(shown).collect::<Vec<_>>().join(", ");
    let mut lines = Vec::new();
    if !done.copied.is_empty() {
        lines.push(format!("Copied from {holder}: {}", names(&mut done.copied.iter().map(|c| c.account.as_str()))));
    }
    for c in &done.copied {
        if let Some(fix) = &c.fix {
            lines.push(format!("{} isn't ready here yet: {}", shown(&c.account), shown(fix)));
        }
    }
    if !done.kept.is_empty() {
        lines.push(format!("Kept (already signed in here): {}", names(&mut done.kept.iter().map(String::as_str))));
    }
    for (account, why) in &done.not_copied {
        let account = shown(account);
        match why {
            NotCopied::NotShared => lines.push(format!("Not copied: {account} isn't shared yet — run `gruntas providers share` on {holder}")),
            NotCopied::NotFile => lines.push(format!("Not copied: {account} keeps its login in the system credential store on {holder}")),
            NotCopied::NotInstalled(why) => lines.push(format!("Not copied: {account} couldn't be installed here ({})", shown(why))),
            NotCopied::TooLarge => {}
        }
    }
    let later: Vec<&str> = done.not_copied.iter().filter(|(_, why)| *why == NotCopied::TooLarge).map(|(a, _)| a.as_str()).collect();
    if !later.is_empty() {
        lines.push(format!("{holder} has more logins than fit in one answer; run the same command again for: {}", names(&mut later.into_iter())));
    }
    lines
}

fn not_copied_code(why: &NotCopied) -> &'static str {
    match why {
        NotCopied::NotShared => "not_shared",
        NotCopied::NotFile => "not_file",
        NotCopied::TooLarge => "too_large",
        NotCopied::NotInstalled(_) => "not_installed",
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

fn copy_error(e: &CopyError, holder: &str) -> Error {
    let holder = shown(holder);
    match e {
        CopyError::NotYours => fail("not_your_machine", format!("{holder} isn't one of your machines.")),
        CopyError::ThisMachine => fail("this_machine", format!("{holder} is this machine. Name another of your machines.")),
        CopyError::Silent => fail("host_silent", format!("{holder} didn't answer within a minute — is it online? `gruntas machines` lists it.")),
        CopyError::Outdated => fail("host_outdated", format!("{holder} needs updating before it can share logins.")),
        CopyError::BadAnswer => fail("bad_answer", format!("The answer from {holder} didn't check out; nothing was written.")),
        CopyError::NothingToShare => fail("nothing_to_share", format!("{holder} has no logins to share.")),
        CopyError::Busy => fail("copy_running", "A copy is already running on this machine."),
        CopyError::NotBuilt => fail("not_built", copying::not_built()),
        CopyError::Other(e) => engine(e),
    }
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
    let provider = ProviderAuth { config: super::providers::config_path()?, credentials: super::providers::credentials_path()?, env: ctx.io.env };
    let asked = Share { accounts: args, provider: &provider, interactive: ctx.io.stdin_tty && ctx.io.err_tty };
    // Told on stderr as they happen, around the vendor's own sign-in.
    let done = sharing::share(&asked, &mut |step| eprintln!("{}", step_line(step))).map_err(|e| share_error(&e))?;
    // This machine's name on the person's list, when it is on one.
    let machine = keys(ctx).ok().and_then(|k| k.chain.devices().iter().find(|d| d.id() == k.device).map(|d| d.name.clone()));
    say(ctx, &share_lines(&done, machine.as_deref()), share_data(&done))
}

/// `gruntas providers copy --from <machine>`.
pub(super) fn copy(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(fail("unexpected_argument", format!("gruntas providers copy takes --from <machine> and nothing else, and got {:?}", args.join(" "))));
    }
    let asked = ctx.f.from.trim().to_string();
    if asked.is_empty() {
        return Err(Problem::new("missing_argument", "Name the machine to copy from").why("gruntas machines lists yours").fix("Like this", "gruntas providers copy --from <machine>").into());
    }
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas providers copy")?;
    // Resolved as every command resolves a machine: a handle, an alias, its
    // name on the list. Only the person's own machines are on it (D1).
    let named = super::synced::named(ctx, &k, &api);
    let Some(device) = super::synced::find_device(&k.chain, &named, &asked)?.map(|d| d.id()) else { return Err(copy_error(&CopyError::NotYours, &asked)) };
    let holder = named.shown(&device.to_string()).unwrap_or_else(|| super::agents::name_of(&k, &device.to_string()));
    if device == k.device {
        return Err(copy_error(&CopyError::ThisMachine, &holder));
    }
    let key = super::sync::keystore(ctx)?.device().map_err(|e| fail("keys_unreadable", e))?.ok_or_else(|| crate::output::errors::not_set_up("This machine holds no sync keys yet"))?;
    let provider = ProviderAuth { config: super::providers::config_path()?, credentials: super::providers::credentials_path()?, env: ctx.io.env };
    let asker = gruntas_harness::sync::announce::Announcer { api: Arc::new(api), keys: k.user, chain: k.chain, device: k.device };
    let done = copying::copy(&Copy { asker: &asker, key: &key, holder: device, holder_name: &holder, provider: &provider }).map_err(|e| copy_error(&e, &holder))?;
    say(ctx, &copy_lines(&done, &holder), copy_data(&done, &holder))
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
        assert_eq!(step_line(ShareStep::SigningIn { account: "claude:elvinas-herder" }), "claude:elvinas-herder — a browser opens for Claude's sign-in. Approve it in the Claude account this one uses.");
        assert_eq!(step_line(ShareStep::Shareable { account: "claude:elvinas-herder" }), "claude:elvinas-herder — shareable with your other machines.");
        let done = Shared { shareable: vec!["claude:elvinas-herder".into(), "claude:elvinas-herder-2".into(), "claude:primevise".into()], not_shared: vec![("claude:trip1".into(), ShareStopped::Cancelled)] };
        assert_eq!(share_lines(&done, Some("primevise-arch")), ["3 Claude accounts shareable. Not shared: claude:trip1 (the sign-in was cancelled).", "On another machine: gruntas providers copy --from primevise-arch"]);
        let one = Shared { shareable: vec!["claude:work".into()], not_shared: vec![] };
        assert_eq!(share_lines(&one, Some("arch")), ["1 Claude account shareable.", "On another machine: gruntas providers copy --from arch"]);
        let none = Shared { shareable: vec![], not_shared: vec![("claude:a".into(), ShareStopped::Failed), ("claude:b".into(), ShareStopped::Cancelled)] };
        assert_eq!(share_lines(&none, Some("arch")), ["0 Claude accounts shareable. Not shared: claude:a (the sign-in failed), claude:b (the sign-in was cancelled)."]);
        assert_eq!(share_data(&done)["not_shared"], json!([{ "account": "claude:trip1", "reason": "cancelled" }]));
    }

    #[test]
    fn lc02_share_says_each_error() {
        let e = share_error(&ShareError::NoTerminal);
        assert_eq!((e.code().as_str(), fix(e).as_str()), ("no_terminal", "gruntas providers share needs a terminal: Claude's sign-in opens a browser for you to approve."));
        let e = share_error(&ShareError::NotBuilt);
        assert_eq!((e.code().as_str(), fix(e).as_str()), ("not_built", "gruntas providers share is not built yet (LC03)"));
        assert_eq!(fix(share_error(&ShareError::Other(EngineError::new("no_instance", "no account named claude:x")))), "no account named claude:x");
    }

    /// The spec's Screens, copy: each line as written there.
    #[test]
    fn lc02_copy_prints_the_screens_lines() {
        let account = |a: &str| CopiedAccount { account: a.into(), fix: None };
        let done = Copied {
            copied: vec![account("claude:elvinas-herder"), account("claude:primevise"), account("claude:trip1")],
            kept: vec!["claude".into()],
            not_copied: vec![("claude:elvinas-herder-2".into(), NotCopied::NotShared), ("codex".into(), NotCopied::NotFile)],
        };
        assert_eq!(
            copy_lines(&done, "primevise-arch"),
            [
                "Copied from primevise-arch: claude:elvinas-herder, claude:primevise, claude:trip1",
                "Kept (already signed in here): claude",
                "Not copied: claude:elvinas-herder-2 isn't shared yet — run `gruntas providers share` on primevise-arch",
                "Not copied: codex keeps its login in the system credential store on primevise-arch",
            ]
        );
        let partial = Copied {
            copied: vec![CopiedAccount { account: "codex:a".into(), fix: Some("install Codex".into()) }],
            kept: vec![],
            not_copied: vec![("codex:b".into(), NotCopied::TooLarge), ("codex:c".into(), NotCopied::NotInstalled("its directory could not be written".into())), ("codex:d".into(), NotCopied::TooLarge)],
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
        assert_eq!(copy_data(&partial, "arch")["not_copied"][1], json!({ "account": "codex:c", "reason": "not_installed", "detail": "its directory could not be written" }));
        // Every reason the holder gives has its line.
        for r in gruntas_client::logins::Reason::ALL {
            assert_eq!(not_copied_code(&NotCopied::from(r)), r.code());
        }
    }

    #[test]
    fn lc02_copy_says_each_error() {
        let said = |e: CopyError| {
            let e = copy_error(&e, "primevise-arch");
            (e.code(), fix(e))
        };
        for (e, code, line) in [
            (CopyError::Silent, "host_silent", "primevise-arch didn't answer within a minute — is it online? `gruntas machines` lists it."),
            (CopyError::Outdated, "host_outdated", "primevise-arch needs updating before it can share logins."),
            (CopyError::NotYours, "not_your_machine", "primevise-arch isn't one of your machines."),
            (CopyError::BadAnswer, "bad_answer", "The answer from primevise-arch didn't check out; nothing was written."),
            (CopyError::NothingToShare, "nothing_to_share", "primevise-arch has no logins to share."),
            (CopyError::Busy, "copy_running", "A copy is already running on this machine."),
            (CopyError::ThisMachine, "this_machine", "primevise-arch is this machine. Name another of your machines."),
            (CopyError::NotBuilt, "not_built", "gruntas providers copy is not built yet (LC04)"),
        ] {
            assert_eq!(said(e), (code.to_string(), line.to_string()));
        }
    }

    /// A name from another machine reaches the terminal without anything
    /// that could move the cursor.
    #[test]
    fn lc02_names_from_elsewhere_are_shown_clean() {
        let lines = copy_lines(&Copied { copied: vec![], kept: vec!["cl\u{1b}[2Jaude".into()], not_copied: vec![] }, "ar\u{7}ch");
        assert!(lines.iter().all(|l| !l.chars().any(char::is_control)), "{lines:?}");
    }
}
