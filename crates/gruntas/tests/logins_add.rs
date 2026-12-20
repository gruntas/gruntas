//! Adding a machine offers to copy its accounts (the login copy spec, D7,
//! R-LOGIN-12): `gruntas setup` joining by code, and way A's `gruntas
//! machines add <host>`, end with the question about the machine that
//! added it.
//!
//! Pending acceptance tests for LC05, at the seam the spec's Testing
//! decisions name: the CLI's setup and machines-add flows. LC05 un-ignores
//! each as it builds what it holds.

#![cfg(all(feature = "harness", unix))]

/// D7: at a terminal, adding a machine asks `Copy your accounts from
/// <machine> to this machine? [Y/n]`, which defaults to yes, and on a yes
/// runs the copy from the machine that added it.
#[test]
#[ignore = "LC05: adding a machine asks to copy accounts, defaulting to yes"]
fn lc05_setup_by_code_asks_and_copies_on_yes() {
    todo!("LC05: gruntas setup joining by code at a terminal; Enter copies, n does not");
}

/// D7: with no terminal (`gruntas setup --code-stdin`), setup copies
/// without asking.
#[test]
#[ignore = "LC05: with no terminal, setup copies without asking"]
fn lc05_setup_with_no_terminal_copies_without_asking() {
    todo!("LC05: gruntas setup --code-stdin copies from the machine that added it");
}

/// R-LOGIN-12: way A asks on A's terminal and, on a yes, runs `gruntas
/// providers copy --from <A>` on B over its own ssh once enrolment ends,
/// so the enrolment messages do not change.
#[test]
#[ignore = "LC05: way A asks on the adding machine and copies on the new one"]
fn lc05_way_a_asks_on_a_and_copies_on_b() {
    todo!("LC05: gruntas machines add <host>; the enrolment messages are byte for byte as before");
}

/// R-LOGIN-12: a copy that fails does not fail the add: the machine stays
/// added, and the error names `gruntas providers copy --from <machine>`. A
/// holder with no Claude token gets the hint to run share there.
#[test]
#[ignore = "LC05: a failed copy leaves the machine added and names the command to try again"]
fn lc05_a_failed_copy_leaves_the_machine_added() {
    todo!("LC05: the holder is offline; setup exits 0 with the Couldn't copy accounts line");
}
