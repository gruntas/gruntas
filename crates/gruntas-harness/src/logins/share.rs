//! `gruntas providers share`'s entry point (the login copy spec, D3,
//! R-LOGIN-1, R-LOGIN-2): makes Claude Code accounts' logins ones that can
//! be handed to the person's other machines, and keeps each in the
//! credentials file's `logins`, marked made here.
//!
//! LC03 builds it. Until then it answers `ShareError::NotBuilt`, after the
//! one check that needs nothing else: with nobody at a terminal it fails
//! at once, having changed nothing.

use super::{ShareError, ShareStep, Shared};
use crate::connect::ProviderAuth;

/// What `share` is asked.
pub struct Share<'a> {
    /// The accounts named; none means every Claude Code account here whose
    /// login is not shared yet.
    pub accounts: &'a [String],
    /// config.json, the credentials file and the environment.
    pub provider: &'a ProviderAuth<'a>,
    /// Whether a person is at this terminal.
    pub interactive: bool,
}

/// Makes the accounts' logins shareable, telling `on` each step as it
/// happens.
pub fn share(asked: &Share<'_>, _on: &mut dyn FnMut(ShareStep<'_>)) -> Result<Shared, ShareError> {
    if !asked.interactive {
        return Err(ShareError::NoTerminal);
    }
    Err(ShareError::NotBuilt)
}

/// What `ShareError::NotBuilt` says.
pub fn not_built() -> String {
    super::not_built("gruntas providers share", "LC03")
}
