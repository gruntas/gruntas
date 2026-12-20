//! Login copy between two hosts (the login copy spec, D7, D8, R-LOGIN-5 to
//! R-LOGIN-11, R-LOGIN-13): a holder and a target on one person's device
//! list, the target fetching what it lacks.
//!
//! Pending acceptance tests for LC04, at the seam the spec's Testing
//! decisions name: the devregistry-backed host tests, with fake `claude`
//! and `codex` binaries on PATH. LC04 un-ignores each as it builds what it
//! holds. The logins are placeholders that match no vendor prefix, and this
//! file is one of the few that may name Codex's login file
//! (crates/gruntas/tests/codex_compliance.rs).

#![cfg(unix)]

use gruntas_client::host_command::{refusal, HostAnswer};
use gruntas_harness::logins::copy::not_holding;

/// The Claude token the holder shares.
const CLAUDE_LOGIN: &str = "placeholder-shared-login-0001";
/// The bytes of the holder's Codex login.
const CODEX_LOGIN: &str = "{\"placeholder\":\"codex-login-0001\"}";

/// Until LC04 builds the holder, a `logins` command is known and refused
/// `not_yet`, never run as something else.
#[test]
fn lc04_until_it_is_built_a_holder_refuses_not_yet() {
    let HostAnswer::Refused { code, message } = not_holding("arch") else { panic!("not a refusal") };
    assert_eq!(code, refusal::NOT_YET);
    assert!(message.contains("arch") && message.contains("LC04"), "{message}");
}

/// R-LOGIN-5, R-LOGIN-7, R-LOGIN-10, D8: copy creates an account the
/// target lacks, fills one that is not signed in, refreshes one an earlier
/// copy installed, and never touches one the vendor CLI signed in or whose
/// readiness check does not answer. A Claude login lands in `logins`
/// marked received; a Codex login as the account's login file, 0600,
/// replaced by rename. Each account installs whole or not at all.
#[test]
#[ignore = "LC04: gruntas providers copy creates, fills, refreshes and skips per R-LOGIN-10"]
fn lc04_copy_creates_fills_refreshes_and_skips() {
    todo!("LC04: two hosts on one devregistry; the holder has {CLAUDE_LOGIN} and {CODEX_LOGIN}; assert Copied and what is on disk");
}

/// R-LOGIN-6: the holder answers only an active machine on its own
/// verified list: a browser device is refused `not_for_browser`, and a
/// removed device gets nothing it can open.
#[test]
#[ignore = "LC04: a browser and a removed device are refused"]
fn lc04_a_browser_and_a_removed_device_are_refused() {
    todo!("LC04: a browser device sends logins; a machine removed from the list sends logins");
}

/// R-LOGIN-9: an answer that does not check out (another signer, another
/// command id, another recipient) is refused with nothing written.
#[test]
#[ignore = "LC04: an answer that does not check out writes nothing"]
fn lc04_an_answer_that_does_not_check_out_writes_nothing() {
    todo!("LC04: the registry swaps the answer for another command's; CopyError::BadAnswer, and no account or login appears");
}

/// R-LOGIN-5: an answer after 60 seconds is dropped with nothing written,
/// and a second copy on a machine is refused while one runs.
#[test]
#[ignore = "LC04: a late answer is dropped, and one copy runs at a time"]
fn lc04_a_late_answer_is_dropped_and_one_copy_runs_at_a_time() {
    todo!("LC04: CopyError::Silent with a holder that never answers; CopyError::Busy for a second copy");
}

/// R-LOGIN-8: logins that do not fit one answer are named and fetched by
/// the next copy, since installed accounts are then left out.
#[test]
#[ignore = "LC04: logins over one answer are fetched by a second copy"]
fn lc04_logins_over_one_answer_are_fetched_by_a_second_copy() {
    todo!("LC04: a holder with more Codex logins than fit; the first copy names the rest, the second installs them");
}

/// R-LOGIN-13: a holder older than login copy refuses `unknown_command`,
/// said as needing an update.
#[test]
#[ignore = "LC04: an older holder is said to need updating"]
fn lc04_an_older_holder_needs_updating() {
    todo!("LC04: a holder answering unknown_command; CopyError::Outdated");
}

/// R-LOGIN-11: no login byte reaches stdout, stderr, a log, an error, a
/// status report or the registry in the clear, on either machine.
#[test]
#[ignore = "LC04: no login byte is logged or shown on either machine"]
fn lc04_the_bytes_are_never_logged_on_either_machine() {
    todo!("LC04: scan both hosts' logs and outputs, and what the devregistry stored, for {CLAUDE_LOGIN} and {CODEX_LOGIN}");
}
