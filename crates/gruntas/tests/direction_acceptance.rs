//! Direction's acceptance script: the spec's T3 and T4, and undo. Pending
//! until U11 wires the real action behind every entrance; U11 writes each
//! step from the spec's test, then removes the `#[ignore]`. Until then the
//! action is dark (gruntas-harness `sync::direction`), so each test names
//! what it will hold and stops.
//!
//! Every screen these tests read is held to D19 (no ids, paths, accounts
//! or models; the machine only in the terminal's after-line, or queued,
//! cloning, asleep) and to `output::screen::lint_kind`.
#![cfg(feature = "harness")]

/// T3, from the spec.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T3"]
fn t3_acceptance() {
    todo!("U11: T3 as the Direction spec writes it, through a real entrance and the real action");
}

/// T4, from the spec.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T4"]
fn t4_acceptance() {
    todo!("U11: T4 as the Direction spec writes it, through a real entrance and the real action");
}

/// Undo: what a started session did is taken back as the spec says.
#[test]
#[ignore = "U11 un-pends: the acceptance script, undo"]
fn undo_acceptance() {
    todo!("U11: undo as the Direction spec writes it");
}
