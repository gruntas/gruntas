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
//! machine last read it (`super::records::Keeper`, read again whenever its
//! revision changed, at every presence refresh), so a machine follows an
//! `off`, a `move` or a renewal within one refresh, and an offline one on
//! its return (`target`).

use super::auto::Config;
use gruntas_client::assistant::basis::{Setting, Target};
use gruntas_client::assistant::AssistantRecord;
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

/// The target this machine judges the assistant's actions as
/// (`basis::rule_answer`, `basis::plan_step`): the assistant record it
/// holds (`records::Keeper::assistant`, read again at every presence
/// refresh; a handler re-reads it before judging, D11), its own `setting`,
/// its clock `now`. With no
/// record held, the assistant was never on here: the default record, which
/// refuses everything.
pub fn target<'a>(record: Option<&'a AssistantRecord>, machine: DeviceId, setting: Setting, now: jiff::Timestamp) -> Target<'a> {
    static NEVER: std::sync::OnceLock<AssistantRecord> = std::sync::OnceLock::new();
    Target { record: record.unwrap_or_else(|| NEVER.get_or_init(AssistantRecord::default)), machine, setting, now }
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
