//! The assistant's host commands, as their target answers them (the
//! assistant's spec, D4, D6, D9, D11, D12, D15): `repoRead` on the machine
//! that owns the list, `ledger` and `assistantRequest` on the designated
//! machine, `planStep` and `ruleAnswer` on the machine they act on, which
//! judges their basis (`gruntas_client::assistant::basis`) with the
//! assistant record it re-reads first. Delivered as every host command is
//! (`super::commands`), each told `from`, the device that sent it as the
//! command opened.
//!
//! Each slice fills its own: `repoRead` (AS13), `ledger` (AS07, a page
//! of `crate::assistant::ledger`),
//! `planStep` (AS12), `ruleAnswer` (AS10), `assistantRequest` (AS15).
//! Until a slice lands, its answer is `not_yet`, naming the ticket.
//!
//! What every target judges with (D12, D13): the machine's own
//! `assistant` setting (`setting`), and the assistant record as this
//! machine last read it (`Follower`), read again whenever its revision
//! changed, at every presence refresh and before each judgement, so a
//! machine follows an `off`, a `move` or a renewal within one refresh, and
//! an offline one on its return.

use super::auto::Config;
use gruntas_client::assistant::basis::{Setting, Target};
use gruntas_client::assistant::{open_stored, AssistantRecord, Fetched, OpenRecord, RecordKind, RecordRefusal, RecordStore};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{refusal, HostAnswer, HostCommand};
use std::path::Path;

/// The `assistant` setting's key in the global config (R-AST-11).
pub const SETTING: &str = "assistant";

/// This machine's `assistant` setting, from the global config beside the
/// `sessions` directory, as `steer::read` reads `steer`: none named is
/// `on`; a file or value that cannot be read is `off`, so a broken config
/// never lets the assistant act here.
pub fn setting(sessions: &Path) -> Setting {
    let Some(file) = sessions.parent().map(|home| home.join(gruntas_api::home::CONFIG)) else { return Setting::Off };
    let raw = match std::fs::read(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Setting::default(),
        Err(_) => return Setting::Off,
    };
    match serde_json::from_slice::<serde_json::Value>(&raw) {
        Ok(v) => match v.get(SETTING).filter(|v| !v.is_null()) {
            None => Setting::default(),
            Some(v) => match v.as_str() {
                Some("on") => Setting::On,
                _ => Setting::Off,
            },
        },
        Err(_) => Setting::Off,
    }
}

/// The assistant record as this machine follows it: the latest revision
/// it opened, read again only when the store holds a higher one (D3). A
/// record that does not open or check, or a lower revision, is refused and
/// the one held kept; so is a store that says there is none after one was
/// read, which only a hostile registry would.
#[derive(Debug, Clone, Default)]
pub struct Follower {
    revision: u64,
    record: AssistantRecord,
}

/// Why a refresh kept the record held.
#[derive(Debug)]
pub enum Unfollowed {
    /// The store could not be reached.
    Store(String),
    /// What it held did not open or check.
    Record(RecordRefusal),
}

impl std::fmt::Display for Unfollowed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unfollowed::Store(why) => write!(f, "the assistant record could not be read: {why}"),
            Unfollowed::Record(r) => r.fmt(f),
        }
    }
}

impl Follower {
    /// Following from `revision` of `record`, as kept across a restart.
    pub fn from(record: AssistantRecord, revision: u64) -> Follower {
        Follower { revision, record }
    }

    pub fn record(&self) -> &AssistantRecord {
        &self.record
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The record read again if its revision changed (`at.seen` is this
    /// follower's own revision, whatever `at` says): whether it changed.
    pub fn refresh(&mut self, store: &dyn RecordStore, at: &OpenRecord<'_>) -> Result<bool, Unfollowed> {
        let row = match store.get(RecordKind::Assistant, self.revision).map_err(|r| Unfollowed::Store(format!("{}: {}", r.code, r.message)))? {
            Fetched::Unchanged => return Ok(false),
            Fetched::Absent if self.revision == 0 => return Ok(false),
            Fetched::Absent => return Err(Unfollowed::Store(format!("the registry says there is no assistant record after this machine read revision {}", self.revision))),
            Fetched::Record(row) => row,
        };
        let at = OpenRecord { seen: Some(self.revision).filter(|&r| r > 0), ..*at };
        let opened = open_stored(&row, &at).map_err(Unfollowed::Record)?;
        if opened.revision <= self.revision {
            return Ok(false);
        }
        self.revision = opened.revision;
        self.record = opened.record;
        Ok(true)
    }

    /// The target this machine judges the assistant's actions as
    /// (`basis::rule_answer`, `basis::plan_step`): the record held, its
    /// `setting`, its clock `now`.
    pub fn target(&self, machine: DeviceId, setting: Setting, now: jiff::Timestamp) -> Target<'_> {
        Target { record: &self.record, machine, setting, now }
    }
}

/// The answer to one of the assistant's commands from the device `from`.
pub(crate) fn answer(c: &Config, _from: &DeviceId, command: HostCommand) -> HostAnswer {
    match command {
        HostCommand::RepoRead(_) => not_yet("repository reads", "AS13"),
        HostCommand::Ledger(q) => match c.socket.parent() {
            Some(dir) => crate::assistant::ledger::answer(dir, &q),
            None => HostAnswer::refused("host_failed", "this machine's daemon has no directory to keep its ledger in"),
        },
        HostCommand::PlanStep(_) => not_yet("plan steps", "AS12"),
        HostCommand::RuleAnswer(_) => not_yet("rule answers", "AS10"),
        HostCommand::AssistantRequest(_) => not_yet("the assistant's requests", "AS15"),
        _ => HostAnswer::refused("bad_command", "not one of the assistant's commands"),
    }
}

/// The answer of a slice not built yet.
fn not_yet(what: &str, ticket: &str) -> HostAnswer {
    HostAnswer::refused(refusal::NOT_YET, format!("this machine's gruntas does not answer {what} yet ({ticket})"))
}
