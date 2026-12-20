//! `gruntas providers copy --from <machine>`'s entry point, and the
//! holder's answer (the login copy spec, D7, D8, R-LOGIN-5 to R-LOGIN-10):
//! the target sends the holder a `logins` host command, opens the answer
//! (`gruntas_client::logins::open`) and installs what it lacks.
//!
//! LC04 builds both sides. Until then the target answers
//! `CopyError::NotBuilt` and a holder refuses the command
//! `unknown_command`, as a holder older than login copy does.

use super::{Copied, CopyError};
use crate::connect::ProviderAuth;
use gruntas_client::e2e::{DeviceId, DeviceKey};
use gruntas_client::host_command::{refusal, HostAnswer};
use std::time::Duration;

/// How long the target waits for the holder's answer (R-LOGIN-5): one that
/// comes later is dropped, with nothing written.
pub const WAIT: Duration = Duration::from_secs(60);

/// What `copy` is asked. The holder is resolved already: one of the
/// person's own machines on this machine's verified device list, and not
/// this machine.
pub struct Copy<'a> {
    /// This device's keys, list and signed registry client.
    pub asker: &'a crate::sync::announce::Announcer,
    /// This device's key, which the holder's answer is sealed to.
    pub key: &'a DeviceKey,
    /// The holder, and its name as the person's machines are shown.
    pub holder: DeviceId,
    pub holder_name: &'a str,
    /// config.json, the credentials file and the environment.
    pub provider: &'a ProviderAuth<'a>,
}

/// Fetches the holder's logins and installs those this machine lacks.
pub fn copy(_asked: &Copy<'_>) -> Result<Copied, CopyError> {
    Err(CopyError::NotBuilt)
}

/// What `CopyError::NotBuilt` says.
pub fn not_built() -> String {
    super::not_built("gruntas providers copy", "LC04")
}

/// A holder's answer to a `logins` command until LC04 builds it: the
/// refusal, code and words, of a holder older than login copy, which does
/// not know the command (R-LOGIN-13). A release cut between this build and
/// LC04 is such a holder, so a target tells the two apart by nothing and
/// says of both that the machine needs updating (`CopyError::Outdated`).
pub fn not_holding() -> HostAnswer {
    HostAnswer::refused(refusal::UNKNOWN_COMMAND, "this machine does not know the command \"logins\". Upgrade gruntas on it")
}
