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

use super::auto::Config;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{refusal, HostAnswer, HostCommand};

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
