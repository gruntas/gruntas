//! The assistant's host commands, as their target answers them (the
//! assistant's spec, D4, D6, D9, D11, D12, D15): `repoRead` on the machine
//! that owns the list, `ledger` and `assistantRequest` on the designated
//! machine, `planStep` and `ruleAnswer` on the machine they act on, which
//! judges their basis (`gruntas_client::assistant::basis`) with the
//! assistant record it re-reads first. Delivered as every host command is
//! (`super::commands`), each told `from`, the device that sent it as the
//! command opened.
//!
//! Each slice fills its own: `repoRead` (AS13, a read of the list's
//! worktree, `crate::assistant::repo`), `ledger` (AS07, a page of
//! `crate::assistant::ledger`),
//! `planStep` (AS12, `super::plans`, answered by `super::commands`, as a
//! delegation starts as a `start` does), `ruleAnswer` (AS10, `super::rules`),
//! each judged with the record `followed` re-reads, `assistantRequest` (AS15).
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
use gruntas_client::assistant::{open_stored, AssistantRecord, Fetched, OpenRecord, RecordKind, RecordRefusal, RecordStore};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{refusal, HostAnswer, HostCommand, RuleAnswerRequest};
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
pub(crate) fn answer(c: &Config, from: &DeviceId, command: HostCommand) -> HostAnswer {
    match command {
        HostCommand::RepoRead(r) => match c.socket.parent() {
            Some(dir) => crate::assistant::repo::answer(dir, &c.sessions, &r),
            None => HostAnswer::refused("host_failed", "this machine's daemon has no directory to keep its lists in"),
        },
        HostCommand::Ledger(q) => match c.socket.parent() {
            Some(dir) => crate::assistant::ledger::answer(dir, &q),
            None => HostAnswer::refused("host_failed", "this machine's daemon has no directory to keep its ledger in"),
        },
        HostCommand::RuleAnswer(r) => rule_answer(c, from, &r),
        HostCommand::AssistantRequest(_) => not_yet("the assistant's requests", "AS15"),
        _ => HostAnswer::refused("bad_command", "not one of the assistant's commands"),
    }
}

/// A `ruleAnswer` from the device `from` (D9, D12): judged with the
/// assistant record re-read now and this machine's `assistant` setting,
/// then answered in this machine's lists.
fn rule_answer(c: &Config, from: &DeviceId, r: &RuleAnswerRequest) -> HostAnswer {
    let failed = |why: String| HostAnswer::refused("host_failed", why);
    let Some(dir) = c.socket.parent() else { return failed("this machine's daemon has no directory to keep its lists in".into()) };
    let (record, me, user) = match followed(c) {
        Ok(f) => f,
        Err(refused) => return refused,
    };
    let t = target(Some(&record), me, setting(&c.sessions), jiff::Timestamp::now());
    match super::rules::answer(dir, &user, &t, from, r) {
        Ok(Ok(d)) => HostAnswer::Decided(Box::new(d)),
        Ok(Err(refused)) => refused,
        Err(e) => failed(format!("this machine's lists could not be read or written: {e}")),
    }
}

/// The assistant record as this machine follows it, read again from the
/// registry now (D11: re-read before judging), with this machine's device
/// and the person. It is held to the highest revision this machine
/// accepted (`records::seen_assistant`), so nothing is judged under a
/// record the registry rolled back (`reread`). A registry that can't be
/// reached, or an assistant record it holds that this machine refuses,
/// refuses: an `off` or a deleted rule must not be missed. Read only: the
/// presence refresh's `Keeper` keeps what was accepted, so no two writers
/// of its files race.
pub(crate) fn followed(c: &Config) -> Result<(AssistantRecord, DeviceId, String), HostAnswer> {
    let Some(o) = c.announce.as_ref() else { return Err(HostAnswer::refused("host_failed", "this host takes no commands")) };
    let a = (o.keys)(false).map_err(|(_, why)| unread("records_unreachable", why))?;
    let person = a.api.user_id().map_err(|e| unread("records_unreachable", e.fix()))?;
    let floor = c.gruntas_home.as_deref().map_or(0, |h| super::records::seen_assistant(h, &person, &a.device));
    let at = OpenRecord { person: &person, keys: &a.keys, chain: &a.chain, seen: (floor > 0).then_some(floor) };
    let record = reread(&super::records::Registry(&a.api), &at)?;
    Ok((record, a.device, person))
}

/// The assistant record in `store`, opened and held to `at` (its `seen`,
/// the highest revision this machine accepted). A store that cannot be
/// read, a record refused, and none at all after one was accepted, each
/// refuse; none ever written is the default record, which refuses every
/// action.
pub fn reread(store: &dyn RecordStore, at: &OpenRecord<'_>) -> Result<AssistantRecord, HostAnswer> {
    match store.get(RecordKind::Assistant, 0) {
        Err(r) => Err(unread(&r.code, format!("{}: {}", r.code, r.message))),
        Ok(Fetched::Record(row)) => open_stored(&row, at).map(|o| o.record).map_err(|r| unread(r.code(), r.to_string())),
        Ok(Fetched::Absent) if at.seen.is_none() => Ok(AssistantRecord::default()),
        Ok(_) => Err(unread(RecordRefusal::LowerRevision { seen: at.seen.unwrap_or_default(), got: 0 }.code(), format!("the registry holds no assistant record, though this machine accepted revision {}", at.seen.unwrap_or_default()))),
    }
}

/// The refusal of an action this machine could not judge: the record did
/// not read again (`code` says why).
fn unread(code: &str, why: String) -> HostAnswer {
    HostAnswer::refused(code, format!("this machine could not read the assistant record again before judging, so it took nothing: {why}"))
}

/// The first of a refresh's `problems` that leaves the assistant record in
/// doubt: any but a notebook refused, which judging doesn't read. A record
/// the registry holds that this machine refuses (signed by a device its
/// list doesn't show yet, say) may be the one that deleted the rule or
/// turned the assistant off, so nothing is judged under the one held.
pub fn unjudgeable(problems: &[super::records::Problem]) -> Option<&super::records::Problem> {
    problems.iter().find(|p| !matches!(p, super::records::Problem::Refused { kind: gruntas_client::assistant::RecordKind::Notebook, .. }))
}

/// The answer of a slice not built yet.
fn not_yet(what: &str, ticket: &str) -> HostAnswer {
    HostAnswer::refused(refusal::NOT_YET, format!("this machine's gruntas does not answer {what} yet ({ticket})"))
}
