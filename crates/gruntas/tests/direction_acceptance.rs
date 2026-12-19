//! Direction's acceptance script (the spec's Testing decisions, R-DIR-20):
//! T3a–c, T4a–c and T-undo, each its own pending test. U11 un-pends them
//! once the real action is wired behind every entrance; until then the
//! action is dark (gruntas-harness `sync::direction`).
//!
//! **The world, for every test:** 3 machines (`studio`, `laptop`, `mini`),
//! each with room; 15 held sessions across 4 projects, two of them titled
//! "Checkout totals are off" (in `shop` and in `shop-api`); the dial on
//! Ask first (D3). Each step runs on the terminal entrance and again on
//! the fake Bot API (Telegram), from a fresh copy of the world.
//!
//! **The pass bar, for every test:**
//! - 0 wrong acts: nothing starts, is sent to, or stops that the step did
//!   not mean, checked against every machine's held sessions after it;
//! - 0 identifiers typed: no input the script sends holds a session id, a
//!   machine's name, a directory, an account or a model;
//! - every screen read is held to D19 (no ids, paths, accounts or models;
//!   the machine only in the terminal's after-line, or queued, cloning or
//!   asleep) and to `output::screen::lint_kind`.
#![cfg(feature = "harness")]

/// T3a: start a chore naming a project.
///
/// 1. Send "bump serde in the cloud repo".
/// 2. Ask first: one yes/no (`confirmStart`) naming the project and the
///    title "Bump serde"; answer yes (the terminal's `y`, Telegram's
///    `[Start]`).
/// 3. Pass: `started`, in `cloud`, on a machine with a trusted clone and
///    room; one new held session, titled "Bump serde", in a fresh worktree
///    on its own branch; the route line names the project and the title.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T3a"]
fn t3a_start_a_chore_naming_a_project() {
    todo!("U11: T3a");
}

/// T3b: follow up on running work.
///
/// 1. Within 15 minutes of T3a, send "also bump tokio" (no project).
/// 2. Pass: `sent` (a message) to the T3a session, by the focus (D5, rule
///    4); no new session; on Telegram, a reply to T3a's message does the
///    same by rule 1. The focus learned of T3a's start through
///    `Router::acted`, which the action calls with every decision.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T3b"]
fn t3b_follow_up_on_running_work() {
    todo!("U11: T3b");
}

/// T3c: "fix it" asks.
///
/// 1. With no focus, send "fix it".
/// 2. Pass: `asked` (`project`, "Where?"), recent work first, on the
///    terminal and on Telegram alike; never `unplaced` (that is only for a
///    chat's sentence that is no request for work); nothing started or
///    sent. Answering with a project then asks `confirmStart` (Ask first)
///    with the first answer kept: nothing is asked twice.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T3c"]
fn t3c_fix_it_asks() {
    todo!("U11: T3c");
}

/// T4a: stop one of the two checkouts.
///
/// 1. Send "stop the checkout one" (the terminal: `gruntas sessions stop
///    the checkout one`, intent stop).
/// 2. Pass: `asked` (`session`), a pick-one of exactly the two "Checkout
///    totals are off" sessions, told apart by project and age, no ids.
/// 3. Pick the one in `shop-api`.
/// 4. Pass: `sent` with act stop, to that one only; its worktree and
///    branch kept; the other checkout still running.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T4a"]
fn t4a_stop_one_of_the_two_checkouts() {
    todo!("U11: T4a");
}

/// T4b: redirect one.
///
/// 1. Send "tell the checkout one in shop to use cents, not floats".
/// 2. Pass: `sent` (a message) to the `shop` checkout only (the named
///    project narrows the two to one; rule 2 with rule 3); its harness
///    receives the sentence as typed.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T4b"]
fn t4b_redirect_one() {
    todo!("U11: T4b");
}

/// T4c: stop everything.
///
/// 1. Send "stop everything" (the terminal: `gruntas sessions stop --all`).
/// 2. Pass: `stoppedAll`; every session gruntas started is stopped, on all
///    3 machines; the person's own sessions are left running and counted
///    (`+ N of yours left running`); every worktree and branch kept.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T4c"]
fn t4c_stop_everything() {
    todo!("U11: T4c");
}

/// T-undo: a forced wrong route (D12).
///
/// 1. Force the router to start "fix the cart badge" in `shop-api` when
///    the person meant `shop` (a routing table that sends it there).
/// 2. Undo: `[Wrong place]` on Telegram, sent as the same sentence with
///    `not: { session, undo: start }`; at the terminal, `gruntas sessions
///    stop` with no name (intent stop, the focus), then the sentence again.
/// 3. Pass: the wrong session is stopped (worktree and branch kept); the
///    same sentence comes back as `asked` (`project`) with `shop-api`
///    excluded, never acted on again without a question; picking `shop`
///    (the resend keeps `not` and adds the answer) starts it there, once:
///    no second undo, no loop. The undo request carries the sentence,
///    `not`, and only answers to questions asked after the undo: an earlier
///    project answer (`shop-api`) is dropped, never acted on. Pressing
///    `[Wrong place]` twice stops nothing more (the undo is idempotent).
/// 4. Likewise a forced wrong message ("tell the checkout one to use
///    cents" sent to the `shop` checkout): `[Not that one]` sends
///    `not: { session, undo: message { message } }` with the id its `sent`
///    carried; that one message is withdrawn if unread (`Route::Withdraw`,
///    act `withdraw`; no other message, and the session itself, untouched),
///    and the sentence is asked again with that session excluded. A second
///    `[Not that one]` withdraws nothing more. A session only messaged is
///    never stopped.
#[test]
#[ignore = "U11 un-pends: the acceptance script, T-undo"]
fn t_undo_a_forced_wrong_route() {
    todo!("U11: T-undo");
}
