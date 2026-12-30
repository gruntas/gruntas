//! Auto-upgrade's acceptance tests (the auto-upgrade spec), one module a
//! ticket, against the built binary in a temp home and the fixture
//! releases (`fixture`), each named after the requirement it holds the
//! build to.
//!
//! - `stage`: AU02, staging and the atomic swap (R-AUP-2, 6, 11, 14).
//! - `release_metadata`: AU03, the signed metadata (R-AUP-16, 22).
//! - `daemon`: a machine running a release's daemon, for `check` and
//!   `restart`.
//! - `check`: AU04, the daemon's check and stage (R-AUP-1, 3, 4, 5, 7).
//! - `restart`: AU06, the restart in each run mode (R-AUP-10, 11). AU05's
//!   decision, upgrade-idle and the window (R-AUP-8, 9), is
//!   `gruntas_harness::daemon::upgrade`'s unit tests, on an injected clock;
//!   these restart a daemon it decided to.
//! - `trial`: AU07, the trial and the rollback (R-AUP-12 to 15, 20).
//! - `plugins`: AU08, the plugins from the signed release (R-AUP-16).
//! - `show`: AU09, the state on every machine (R-AUP-17, 18, 19).
//! - `fresh`: a machine just added takes the newest release at once, and
//!   can roll back to the version it joined on (D16, R-AUP-8, R-AUP-13).
//! - `end_to_end`: AU10, all of it together on one detached daemon: staged,
//!   restarted with the plugins, shown, a broken release rolled back and
//!   skipped, a second one pausing, and `gruntas upgrade` resuming.

#![cfg(all(feature = "harness", unix))]

mod check;
#[path = "../common/device_list.rs"]
mod device_list;
mod contract;
mod daemon;
mod end_to_end;
mod fixture;
#[path = "../common/signed.rs"]
mod signed;
mod fresh;
mod plugins;
mod release_metadata;
mod restart;
mod show;
mod stage;
mod trial;
