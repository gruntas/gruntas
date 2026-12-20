//! Login copy, the Claude half (the login copy spec, D3, R-LOGIN-1 to
//! R-LOGIN-4): `gruntas providers share` makes a Claude Code account's
//! login one another machine can be handed, and an account whose login was
//! received is launched with it.
//!
//! Pending acceptance tests for LC03, at the seam the spec's Testing
//! decisions name: the harness's share entry point and Claude backend, with
//! a fake `claude` on PATH that prints a fixed token and accepts it. LC03
//! un-ignores each as it builds what it holds. The token is a placeholder
//! that matches no vendor prefix, and this file is one of the few that may
//! name Claude Code's token variable (crates/gruntas/tests/claude_compliance.rs).

#![cfg(unix)]

use gruntas_harness::connect::ProviderAuth;
use gruntas_harness::logins::share::{share, Share};
use gruntas_harness::logins::{ShareError, ShareStep};
use std::path::PathBuf;

/// The token the fake `claude` prints.
const TOKEN: &str = "placeholder-shared-login-0001";

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-logins-share-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// R-LOGIN-1: off a terminal, share fails at once, having changed nothing.
/// Held already: the entry point's first check.
#[test]
fn lc03_share_off_a_terminal_fails_at_once_and_changes_nothing() {
    let d = scratch("no-terminal");
    let env = |_: &str| String::new();
    let provider = ProviderAuth { config: d.join("config.json"), credentials: d.join("credentials.json"), env: &env };
    let mut steps = 0;
    let got = share(&Share { accounts: &[], provider: &provider, interactive: false }, &mut |_: ShareStep<'_>| steps += 1);
    assert_eq!(got, Err(ShareError::NoTerminal));
    assert_eq!(steps, 0);
    assert!(!d.join("config.json").exists() && !d.join("credentials.json").exists(), "nothing was written");
    let _ = std::fs::remove_dir_all(d);
}

/// R-LOGIN-2, R-LOGIN-3: with no names, every Claude Code account with no
/// shared token gets one: the guidance step, the vendor's sign-in command
/// run with that account's config directory, the token kept in the
/// credentials file's `logins`, marked made here. With names, those
/// accounts, a new token replacing the one a named account had.
#[test]
#[ignore = "LC03: gruntas providers share makes and keeps a Claude token per account"]
fn lc03_share_makes_and_keeps_a_token_for_each_claude_account() {
    let d = scratch("makes");
    let env = |_: &str| String::new();
    let provider = ProviderAuth { config: d.join("config.json"), credentials: d.join("credentials.json"), env: &env };
    let got = share(&Share { accounts: &[], provider: &provider, interactive: true }, &mut |_| {});
    assert_ne!(got, Err(ShareError::NotBuilt), "the share entry point is built");
    todo!("LC03: a fake claude on PATH prints {TOKEN}; assert each step, the summary, and the logins entry marked made");
}

/// R-LOGIN-2: an account whose sign-in fails or is cancelled keeps whatever
/// it had, and the summary names it with why.
#[test]
#[ignore = "LC03: a failed or cancelled sign-in keeps what the account had"]
fn lc03_a_failed_or_cancelled_sign_in_keeps_what_the_account_had() {
    todo!("LC03: the fake claude exits non-zero, then is interrupted; the logins entry is as it was and Shared::not_shared names the account");
}

/// R-LOGIN-4: an account whose `logins` entry was received by copy is
/// launched, checked for readiness and asked its auth status with the
/// token in Claude Code's token variable; every other Claude Code launch
/// clears that variable, so one exported in a shell never applies.
#[test]
#[ignore = "LC03: a received Claude login is launched in Claude Code's token variable, cleared everywhere else"]
fn lc03_a_received_login_is_launched_with_the_token_and_every_other_launch_clears_it() {
    todo!("LC03: the fake claude records its environment; a received account sees {TOKEN}, a vendor-signed-in one sees the variable unset though the test exports it");
}

/// R-LOGIN-11: the token reaches no output: not the terminal when share
/// captures it, not stdout, stderr, a log, an error or a process listing.
#[test]
#[ignore = "LC03: the captured token never reaches the terminal, a log or an error"]
fn lc03_the_token_is_never_shown_or_logged() {
    todo!("LC03: scan every output and log of the runs above for {TOKEN}");
}
