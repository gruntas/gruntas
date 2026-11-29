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
//! each judged with the record `followed` re-reads, `assistantRequest` (AS15, `request`).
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
use gruntas_client::host_command::{refusal, AssistantAsk, HostAnswer, HostCommand, RuleAnswerRequest};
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
        HostCommand::AssistantRequest(a) => request(c, &a),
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

/// One run of the person's requests at a time on this machine (D2); the
/// rest wait their turn, in the order they came.
static REQUEST_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// An `assistantRequest` (D15): the person's words, run on this machine
/// when it is the designated one, answered with the run's reply once it
/// ends. Refused, naming why, from a session that runs unattended, on a
/// machine that is not the designated one or whose lease lapsed, and once
/// the day's `caps::REQUESTS` are used: counted in the notebook before
/// the run, a run that fails counted too.
fn request(c: &Config, ask: &AssistantAsk) -> HostAnswer {
    use crate::assistant::{caps, ledger, request as asked, Harness, Inputs, RunError, Runner};
    use gruntas_client::assistant::designation::lease_lapses;
    use gruntas_client::protocol::Attendance;
    if ask.origin.attendance == Some(Attendance::Unattended) {
        return HostAnswer::refused("unattended", "Gruntas takes requests only from a session a person is at, and this one runs unattended");
    }
    let failed = |why: String| HostAnswer::refused("host_failed", why);
    let unreachable = |why: String| HostAnswer::refused("records_unreachable", format!("this machine could not read the assistant's records: {why}"));
    let (Some(dir), Some(o), Some(home)) = (c.socket.parent(), c.announce.as_ref(), c.gruntas_home.clone()) else { return failed("this host takes no requests".into()) };
    let a = match (o.keys)(false) {
        Ok(a) => a,
        Err((_, why)) => return unreachable(why),
    };
    let person = match a.api.user_id() {
        Ok(p) => p,
        Err(e) => return unreachable(e.fix()),
    };
    let signing = match gruntas_client::keystore::Keystore::new(&home).signing_key() {
        Ok(k) => k,
        Err(why) => return failed(format!("this machine's signing key could not be read: {why}")),
    };
    let store = super::records::Registry(&a.api);
    let reader = super::records::Reader { person: &person, keys: &a.keys, chain: &a.chain };
    let mut keeper = super::records::Keeper::new(a.device, Some(home.clone()));
    if let Some(p) = unjudgeable(&keeper.refresh(&store, &reader)) {
        return unreachable(p.to_string());
    }
    let record = keeper.assistant().map(|o| o.record.clone()).unwrap_or_default();
    let now = jiff::Timestamp::now();
    let me = a.device.to_string();
    let Some(d) = record.designation.clone() else { return HostAnswer::refused("assistant_off", "the assistant is off: `gruntas assistant on` on a terminal turns it on") };
    if !d.device.eq_ignore_ascii_case(&me) {
        return HostAnswer::refused("not_designated", "this machine is not the assistant's any more: ask again, and the request goes to the one it moved to");
    }
    if lease_lapses(&d).is_none_or(|at| now > at) {
        return HostAnswer::refused("lease_lapsed", "the assistant's lease lapsed: `gruntas assistant on` on a terminal renews it");
    }
    let tz = jiff::tz::TimeZone::system();
    let mut used = None;
    if let Err(p) = keeper.update_notebook(&store, &reader, &signing, |n| used = caps::request(n, now, &tz).err()) {
        return unreachable(p.to_string());
    }
    if let Some(u) = used {
        return HostAnswer::refused("requests_used", u.to_string());
    }
    let notebook = keeper.notebook().map(|o| o.record.clone()).unwrap_or_default();

    // The adapter for the designated account, on this machine.
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let raw = std::fs::read(home.join(gruntas_api::home::CONFIG)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).unwrap_or_default();
    let instances = match crate::instances::from_config_json(&raw) {
        Ok(cfg) => crate::instances::Registry::resolve(&cfg, &env),
        Err(why) => return failed(format!("this machine's accounts could not be read: {why}")),
    };
    let refused = |why: String| HostAnswer::refused("harness_refused", why);
    let Ok(account) = instances.get(&d.account) else { return refused(format!("this machine has no account {:?} for the assistant's runs: `gruntas providers list` shows them", d.account.escape_debug().to_string())) };
    let Some(harness) = Harness::of_kind(account.kind) else { return refused(format!("{:?} is no harness's account", d.account.escape_debug().to_string())) };
    let cwd = dir.join("assistant");
    if let Err(e) = std::fs::create_dir_all(&cwd) {
        return failed(format!("the assistant's run directory could not be made: {e}"));
    }
    let adapter = match crate::assistant::adapter(harness, account, cwd) {
        Ok(a) => a,
        Err(e) => return refused(e.to_string()),
    };

    let kind = asked::kind(&ask.text);
    let decisions = open_decisions(&a, &d.reach, dir, now);
    let inputs = Inputs { decisions: decisions.clone(), record: Some(record.clone()), notebook: Some(notebook.clone()), request: Some(asked::words(&ask.text)), ..Inputs::default() };
    let opened = match notebook.ledger_head.as_deref() {
        Some(head) => ledger::Ledger::adopt(dir, head, now),
        None => ledger::Ledger::open(dir, now),
    };
    let book = match opened {
        Ok(l) => l,
        Err(e) => return failed(format!("this machine's ledger could not be opened: {e}")),
    };
    let stamp = now.as_millisecond();
    let tools = asked::Asked::new(record, notebook, decisions, dir.to_path_buf(), format!("p{stamp}"));
    let ledgered = ledger::Ledgered { ledger: &book, run: format!("request-{stamp}"), tools: &tools };
    let ended = {
        let _turn = REQUEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(r) => r,
            Err(e) => return failed(format!("the request's run could not start: {e}")),
        };
        runtime.block_on(Runner::new(adapter).run(kind, &inputs, &ledgered))
    };
    let end = match ended {
        Ok(end) => end,
        Err(e @ RunError::Refused(_)) => return refused(e.to_string()),
        Err(e @ RunError::TimedOut) => return HostAnswer::refused("run_timed_out", e.to_string()),
        Err(e @ RunError::Failed(_)) => return HostAnswer::refused("run_failed", e.to_string()),
    };

    // Kept: the brief or the plans, and the ledger's head.
    let plans = tools.proposed();
    let at = jiff::Timestamp::now().to_string();
    let mut reply = None;
    let kept = keeper.update_notebook(&store, &reader, &signing, |n| {
        for p in &plans {
            if !n.plans.iter().any(|q| q.id == p.id) {
                n.plans.push(p.clone());
            }
        }
        n.ledger_head = book.head();
        reply = Some(asked::reply(kind, &inputs, &end.output, &format!("b{stamp}"), &at, n, plans.last()));
    });
    match (kept, reply) {
        (Ok(_), Some(r)) => HostAnswer::Reply(Box::new(r)),
        (Err(p), _) => failed(format!("the run ended, but the notebook could not be written: {p}")),
        (Ok(_), None) => failed("the run ended with nothing kept".into()),
    }
}

/// The open decisions across the machines in `reach` that are announced
/// now (this one's read here, the others' asked with a `lists`), each with
/// the machine that owns it: what a request's run is handed. A machine
/// that doesn't answer is left out.
fn open_decisions(a: &super::announce::Announcer, reach: &[String], dir: &Path, now: jiff::Timestamp) -> Vec<crate::assistant::OpenDecision> {
    use gruntas_client::host_command::ListsQuery;
    use gruntas_client::lists::DecisionState;
    let me = a.device.to_string();
    let online: Vec<String> = a.api.list_presences().unwrap_or_default().into_iter().filter(|p| p.online).map(|p| p.device.to_ascii_lowercase()).collect();
    let open = |machine: &str, decisions: Vec<gruntas_client::lists::Decision>| decisions.into_iter().filter(|d| d.state == DecisionState::Open).map(|decision| crate::assistant::OpenDecision { machine: machine.to_string(), decision }).collect::<Vec<_>>();
    let mut found = crate::daemon::lists::read_page(dir, &ListsQuery::default(), now).map(|p| open(&me, p.decisions)).unwrap_or_default();
    let others: Vec<DeviceId> = reach.iter().filter(|r| !r.eq_ignore_ascii_case(&me) && online.contains(&r.to_ascii_lowercase())).filter_map(|r| DeviceId::parse(r)).collect();
    let asked: Vec<Vec<crate::assistant::OpenDecision>> = std::thread::scope(|s| {
        let threads: Vec<_> = others
            .iter()
            .map(|d| {
                s.spawn(move || match super::god::ask(a, d, &d.to_string(), &HostCommand::Lists(ListsQuery::default()), super::god::ASK_WAIT) {
                    Ok(HostAnswer::Lists(page)) => open(&d.to_string(), page.decisions),
                    _ => Vec::new(),
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap_or_default()).collect()
    });
    found.extend(asked.into_iter().flatten());
    found
}

/// The answer of a slice not built yet.
fn not_yet(what: &str, ticket: &str) -> HostAnswer {
    HostAnswer::refused(refusal::NOT_YET, format!("this machine's gruntas does not answer {what} yet ({ticket})"))
}
