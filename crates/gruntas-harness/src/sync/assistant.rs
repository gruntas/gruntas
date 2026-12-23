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
//!
//! What every target judges with (D12, D13): the machine's own
//! `assistant` setting (`setting`), and the assistant record as this
//! machine last read it (`super::records::Keeper`, read again whenever its
//! revision changed, at every presence refresh), so a machine follows an
//! `off`, a `move` or a renewal within one refresh, and an offline one on
//! its return (`target`).

use super::auto::Config;
use gruntas_client::assistant::attributed::{self, ReadError};
use gruntas_client::assistant::basis::{Setting, Target};
use gruntas_client::assistant::{AssistantRecord, OpenRecord, RecordRefusal, RecordStore};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{AssistantAsk, HostAnswer, HostCommand, RuleAnswerRequest};
use gruntas_client::lists::ListsPage;
use std::path::Path;

/// The `assistant` setting's key in the global config (R-AST-11).
pub const SETTING: &str = "assistant";

/// This machine's `assistant` setting, from the global config beside the
/// `sessions` directory, as `steer::read` reads `steer`: none named is
/// `on`; a file or value that cannot be read is `off`, so a broken config
/// never lets the assistant act here.
pub fn setting(sessions: &Path) -> Setting {
    let Some(file) = sessions
        .parent()
        .map(|home| home.join(gruntas_api::home::CONFIG))
    else {
        return Setting::Off;
    };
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
pub fn target<'a>(
    record: Option<&'a AssistantRecord>,
    machine: DeviceId,
    setting: Setting,
    now: jiff::Timestamp,
) -> Target<'a> {
    static NEVER: std::sync::OnceLock<AssistantRecord> = std::sync::OnceLock::new();
    Target {
        record: record.unwrap_or_else(|| NEVER.get_or_init(AssistantRecord::default)),
        machine,
        setting,
        now,
    }
}

/// The answer to one of the assistant's commands from the device `from`.
/// `sent` is when the command was sent, by which a request times itself.
pub(crate) fn answer(
    c: &Config,
    from: &DeviceId,
    sent: std::time::Instant,
    command: HostCommand,
) -> HostAnswer {
    match command {
        HostCommand::RepoRead(r) => match c.socket.parent() {
            Some(dir) => crate::assistant::repo::answer(dir, &c.sessions, &r),
            None => HostAnswer::refused(
                "host_failed",
                "this machine's daemon has no directory to keep its lists in",
            ),
        },
        HostCommand::Ledger(q) => match c.socket.parent() {
            Some(dir) => crate::assistant::ledger::answer(dir, &q),
            None => HostAnswer::refused(
                "host_failed",
                "this machine's daemon has no directory to keep its ledger in",
            ),
        },
        HostCommand::RuleAnswer(r) => rule_answer(c, from, &r),
        HostCommand::AssistantRequest(a) => request(c, sent, &a),
        _ => HostAnswer::refused("bad_command", "not one of the assistant's commands"),
    }
}

/// A `ruleAnswer` from the device `from` (D9, D12): judged with the
/// assistant record re-read now and this machine's `assistant` setting,
/// then answered in this machine's lists.
fn rule_answer(c: &Config, from: &DeviceId, r: &RuleAnswerRequest) -> HostAnswer {
    let failed = |why: String| HostAnswer::refused("host_failed", why);
    let Some(dir) = c.socket.parent() else {
        return failed("this machine's daemon has no directory to keep its lists in".into());
    };
    let (record, me, user) = match followed(c) {
        Ok(f) => f,
        Err(refused) => return refused,
    };
    let t = target(
        Some(&record),
        me,
        setting(&c.sessions),
        jiff::Timestamp::now(),
    );
    match super::rules::answer(dir, &user, &t, from, r) {
        Ok(Ok(d)) => HostAnswer::Decided(Box::new(d)),
        Ok(Err(refused)) => refused,
        Err(e) => failed(format!(
            "this machine's lists could not be read or written: {e}"
        )),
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
    let Some(o) = c.announce.as_ref() else {
        return Err(HostAnswer::refused(
            "host_failed",
            "this host takes no commands",
        ));
    };
    let a = (o.keys)(false).map_err(|r| unread("records_unreachable", r.message))?;
    let person = a
        .api
        .user_id()
        .map_err(|e| unread("records_unreachable", e.fix()))?;
    let home = c.gruntas_home.as_deref();
    let floor = home.map_or(0, |h| super::records::seen_assistant(h, &person, &a.device));
    let epoch = home.map_or(0, |h| {
        super::records::seen_assistant_epoch(h, &person, &a.device)
    });
    let pins = home.map_or_else(Vec::new, super::remote::pins_in);
    let attributed = home.is_some_and(|h| super::records::seen_attributed(h, &person, &a.device));
    let floors = home.map_or_else(Default::default, |h| {
        super::records::seen_floors(h, &person, &a.device)
    });
    let at = OpenRecord {
        person: &person,
        keys: &a.keys,
        chain: &a.chain,
        seen: (floor > 0).then_some(floor),
        pins: &pins,
        epoch,
        attributed,
        floors: &floors,
    };
    let record = reread(&super::records::Registry(&a.api), &at)?;
    Ok((record, a.device, person))
}

/// The assistant record in `store`, opened and held to `at` (its `seen`,
/// the highest revision this machine accepted). A store that cannot be
/// read, a record refused, and none at all after one was accepted, each
/// refuse; none ever written is the default record, which refuses every
/// action.
pub fn reread(store: &dyn RecordStore, at: &OpenRecord<'_>) -> Result<AssistantRecord, HostAnswer> {
    match attributed::follow(store, at) {
        Err(ReadError::Store(r)) => Err(unread(&r.code, format!("{}: {}", r.code, r.message))),
        Err(ReadError::Record(r)) => Err(unread(r.code(), r.to_string())),
        Ok(Some(f)) => Ok(f.opened.record),
        Ok(None) if at.seen.is_none() => Ok(AssistantRecord::default()),
        Ok(None) => Err(unread(
            RecordRefusal::LowerRevision {
                seen: at.seen.unwrap_or_default(),
                got: 0,
            }
            .code(),
            format!(
                "the registry holds no assistant record, though this machine accepted revision {}",
                at.seen.unwrap_or_default()
            ),
        )),
    }
}

/// The refusal of an action this machine could not judge: the record did
/// not read again (`code` says why).
fn unread(code: &str, why: String) -> HostAnswer {
    HostAnswer::refused(
        code,
        format!(
            "this machine could not read the assistant record again before judging, so it took nothing: {why}"
        ),
    )
}

/// The first of a refresh's `problems` that leaves the assistant record in
/// doubt: any but a notebook refused, which judging doesn't read. A record
/// the registry holds that this machine refuses (signed by a device its
/// list doesn't show yet, say) may be the one that deleted the rule or
/// turned the assistant off, so nothing is judged under the one held.
pub fn unjudgeable(problems: &[super::records::Problem]) -> Option<&super::records::Problem> {
    problems.iter().find(|p| {
        !matches!(
            p,
            super::records::Problem::Refused {
                kind: gruntas_client::assistant::RecordKind::Notebook,
                ..
            }
        )
    })
}

/// One run at a time on this machine (D2): the person's requests take the
/// designated daemon's turn (`super::designated::TURN`), so a request never
/// runs beside one the schedule started, nor writes the ledger beside it.
use super::designated::TURN as REQUEST_TURN;

/// How long after it was sent a request is answered at the latest, its
/// delivery, its wait for the turn and its run together: the registry
/// drops a command it holds 10 minutes after it was sent, and with it any
/// answer later, so the run is cut to what is left of that.
pub const REQUEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(9 * 60);

/// What a run leaves of the budget for the notebook's write and the answer.
const ANSWER_ROOM: std::time::Duration = std::time::Duration::from_secs(30);

/// The least a counted run is given: a request with less left once its
/// inputs are read is refused `busy`, uncounted.
const LEAST_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The least a run is started with: a request that waited longer for its
/// turn is refused `busy`, uncounted, to be asked again.
const LEAST_RUN: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// This machine as the assistant's, judged now for a request: the keys,
/// the person, the record re-read from the registry, held by `keeper`.
struct Designated {
    a: super::announce::Announcer,
    person: String,
    signing: gruntas_client::e2e::SigningKey,
    keeper: super::records::Keeper,
    record: AssistantRecord,
    designation: gruntas_client::assistant::Designation,
}

impl Designated {
    /// Refused when the assistant is off, on another machine, or its lease
    /// lapsed, by the assistant record read again now.
    fn judge(c: &Config, home: &Path, now: jiff::Timestamp) -> Result<Designated, HostAnswer> {
        let failed = |why: String| HostAnswer::refused("host_failed", why);
        let unreachable = |why: String| {
            HostAnswer::refused(
                "records_unreachable",
                format!("this machine could not read the assistant's records: {why}"),
            )
        };
        let Some(o) = c.announce.as_ref() else {
            return Err(failed("this host takes no requests".into()));
        };
        let a = (o.keys)(false).map_err(|r| unreachable(r.message))?;
        let person = a.api.user_id().map_err(|e| unreachable(e.fix()))?;
        let signing = gruntas_client::keystore::Keystore::new(home)
            .signing_key()
            .map_err(|why| {
                failed(format!(
                    "this machine's signing key could not be read: {why}"
                ))
            })?;
        let mut keeper = super::records::Keeper::new(a.device, Some(home.to_path_buf()));
        if let Some(p) = unjudgeable(&keeper.refresh(
            &super::records::Registry(&a.api),
            &super::records::Reader {
                person: &person,
                keys: &a.keys,
                chain: &a.chain,
            },
        )) {
            return Err(unreachable(p.to_string()));
        }
        let record = keeper
            .assistant()
            .map(|o| o.record.clone())
            .unwrap_or_default();
        let designation = designated(&record, &a.device, now)?;
        Ok(Designated {
            a,
            person,
            signing,
            keeper,
            record,
            designation,
        })
    }

    /// The record as the keeper holds it now (read again by every write),
    /// judged again: an `off`, a `move` or a lapse while a request waited
    /// refuses it as at the start.
    fn again(&mut self, now: jiff::Timestamp) -> Result<(), HostAnswer> {
        let record = self
            .keeper
            .assistant()
            .map(|o| o.record.clone())
            .unwrap_or_default();
        self.designation = designated(&record, &self.a.device, now)?;
        self.record = record;
        Ok(())
    }

    /// The notebook changed by `change`, written as this machine, the
    /// designated one.
    fn write(
        &mut self,
        change: impl FnMut(&mut gruntas_client::assistant::Notebook),
    ) -> Result<u64, super::records::Problem> {
        let reader = super::records::Reader {
            person: &self.person,
            keys: &self.a.keys,
            chain: &self.a.chain,
        };
        self.keeper.update_notebook(
            &super::records::Registry(&self.a.api),
            &reader,
            &self.signing,
            change,
        )
    }
}

/// The designation in `record` if it is this machine's (`me`) and its
/// lease runs at `now`; refused naming which it isn't.
pub(crate) fn designated(
    record: &AssistantRecord,
    me: &DeviceId,
    now: jiff::Timestamp,
) -> Result<gruntas_client::assistant::Designation, HostAnswer> {
    let Some(d) = record.current().cloned() else {
        return Err(HostAnswer::refused(
            "assistant_off",
            "the assistant is off. Turn it on from a terminal: gruntas assistant on",
        ));
    };
    if !d.device.eq_ignore_ascii_case(&me.to_string()) {
        return Err(HostAnswer::refused(
            "not_designated",
            "this machine is not the assistant's any more: ask again, and the request goes to the one it moved to",
        ));
    }
    if gruntas_client::assistant::designation::lease_lapses(&d).is_none_or(|at| now > at) {
        return Err(HostAnswer::refused(
            "lease_lapsed",
            "the assistant's lease lapsed. Renew it from a terminal: gruntas assistant on",
        ));
    }
    Ok(d)
}

/// The adapter for the designation's harness and account on this machine
/// (its `config.json` beside `home`), its runs started in the daemon's `dir`.
fn request_adapter(
    home: &Path,
    dir: &Path,
    d: &gruntas_client::assistant::Designation,
) -> Result<Box<dyn crate::assistant::Adapter>, HostAnswer> {
    let account = d.account.as_str();
    let refused = |why: String| HostAnswer::refused("harness_refused", why);
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let raw = std::fs::read(home.join(gruntas_api::home::CONFIG))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .unwrap_or_default();
    // The parser's own words may quote a value, a key in an env say: never sent.
    let Ok(mut cfg) = crate::instances::from_config_json(&raw) else {
        return Err(refused("this machine's accounts in config.json could not be read. Run gruntas providers list there to see why".into()));
    };
    // Stored keys and received logins, as every launch reads them.
    cfg.keys_from = Some(home.join(gruntas_api::home::CREDENTIALS));
    let instances = crate::instances::Registry::resolve(&cfg, &env);
    let Ok(resolved) = instances.get(account) else {
        return Err(refused(format!(
            "this machine has no account {:?} for the assistant's runs. Run gruntas providers list there to see them",
            account.escape_debug().to_string()
        )));
    };
    let harness = crate::assistant::Harness::designated(d.harness.as_deref(), resolved.kind)
        .map_err(|why| {
            refused(format!(
                "{:?}: {}",
                account.escape_debug().to_string(),
                gruntas_client::lists::clean(&why)
            ))
        })?;
    let cwd = dir.join("assistant");
    std::fs::create_dir_all(&cwd).map_err(|e| {
        HostAnswer::refused(
            "host_failed",
            format!("the assistant's run directory could not be made: {e}"),
        )
    })?;
    crate::assistant::adapter(harness, resolved, cwd).map_err(|e| refused(e.to_string()))
}

/// The request turn, waited for until `until`: none once less than
/// `LEAST_RUN` would be left with it, taken or not.
///
/// A chat request waits ahead of the schedule's runs (D20): while one
/// waits, none of theirs takes the turn (`super::designated::scheduled_turn`).
fn request_turn(
    until: std::time::Instant,
    chat: bool,
) -> Option<std::sync::MutexGuard<'static, ()>> {
    let _waiting = chat.then(super::designated::ChatWaiting::new);
    loop {
        if until.saturating_duration_since(std::time::Instant::now()) < LEAST_RUN {
            return None;
        }
        match REQUEST_TURN.try_lock() {
            Ok(g) => return Some(g),
            Err(std::sync::TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// An `assistantRequest` (D15): the person's words, run on this machine
/// when it is the designated one, answered with the run's reply once it
/// ends. Refused, naming why, from a session that runs unattended (as it
/// says, or as this machine's own logs say of it or the session it is a
/// subagent of), when the assistant is off, on another machine or its lease
/// lapsed, when its account can't run it, and once the day's
/// `caps::REQUESTS` are used; `busy`, uncounted, when the runs before it
/// or a late delivery leave too little of `REQUEST_BUDGET`.
fn request(c: &Config, sent: std::time::Instant, ask: &AssistantAsk) -> HostAnswer {
    use gruntas_client::protocol::Attendance;
    let until = sent + REQUEST_BUDGET;
    let unattended_here = ask
        .origin
        .session_id
        .as_deref()
        .is_some_and(|s| crate::steer::unattended_here(&c.sessions, s));
    if ask.origin.attendance == Some(Attendance::Unattended) || unattended_here {
        return HostAnswer::refused(
            "unattended",
            "Gruntas takes requests only from a session a person is at, and this one runs unattended",
        );
    }
    start(c, until, &ask.text, Lane::Person)
}

/// Which of the person's ways of asking a request came by: `/gruntas` (30
/// a day, one turn among the schedule's) or the chat (D13, D20), whose cap
/// the chat's desk keeps (`assistant::chat::take`) and hands in to be taken
/// once the run is sure to start: never for a request refused `busy`,
/// paused, or by the designation.
#[derive(Clone, Copy)]
enum Lane<'a> {
    Person,
    /// With the chat message's id, which every act of its run cites (D14).
    Chat(&'a Take<'a>, i64),
}

/// One more of the day's chat requests counted, or the line saying the cap
/// is reached (`super::chat::Host::ask`).
pub(crate) type Take<'a> = dyn Fn() -> Result<(), String> + Sync + 'a;

/// One of the person's chat messages to Gruntas (D2, D13), `text` being
/// what its run is handed (`assistant::chat::Context::request`): run at
/// once, in a lane of its own (`Lane::Chat`: its own cap, taking the turn
/// ahead of the schedule's runs), and answered with the run's reply, or
/// refused naming why in a line the chat shows as it is. Its origin is the
/// person's, `via: telegram`, so the unattended refusal of `/gruntas`
/// does not apply; `remote` was judged by the caller (`ChatAct::admit`).
/// `take` counts it against the chat's cap once its run is sure to start.
/// `message` is the chat message's id, which the run's acts cite (D14).
pub(crate) fn chat_request(c: &Config, text: &str, message: i64, take: &Take<'_>) -> HostAnswer {
    start(
        c,
        std::time::Instant::now() + REQUEST_BUDGET,
        text,
        Lane::Chat(take, message),
    )
}

fn start(c: &Config, until: std::time::Instant, text: &str, lane: Lane<'_>) -> HostAnswer {
    let (Some(dir), Some(home)) = (c.socket.parent(), c.gruntas_home.clone()) else {
        return HostAnswer::refused("host_failed", "this host takes no requests");
    };
    let mut d = match Designated::judge(c, &home, jiff::Timestamp::now()) {
        Ok(d) => d,
        Err(refused) => return refused,
    };
    let adapter = match request_adapter(&home, dir, &d.designation) {
        Ok(a) => a,
        Err(refused) => return refused,
    };
    let Some(_turn) = request_turn(until, matches!(lane, Lane::Chat(..))) else {
        return busy();
    };
    run_request(c, &mut d, dir, adapter, text, until, lane)
}

/// Refused, uncounted: too little of the request's time is left to run it.
fn busy() -> HostAnswer {
    HostAnswer::refused(
        "busy",
        "too little of this request's time is left to run it, after the requests before it: ask again in a few minutes (this one was not counted)",
    )
}

/// The request's run, ending by `until` with `ANSWER_ROOM` left, on
/// inputs read now under the record judged again, and what it kept: the
/// brief, or the plan it proposed (one at most), and the ledger's head,
/// written in the notebook; the reply. Counted once its inputs are read,
/// with at least `LEAST_LIMIT` left to run; a run that then fails counted
/// too.
fn run_request(
    c: &Config,
    d: &mut Designated,
    dir: &Path,
    adapter: Box<dyn crate::assistant::Adapter>,
    text: &str,
    until: std::time::Instant,
    lane: Lane<'_>,
) -> HostAnswer {
    use crate::assistant::{Inputs, RunError, Runner, ledger, request as asked};
    let failed = |why: String| HostAnswer::refused("host_failed", why);
    let now = jiff::Timestamp::now();
    if let Err(refused) = d.again(now) {
        return refused;
    }
    let kind = asked::kind(text);
    let decisions = open_decisions(&d.a, &d.designation.reach, dir, now);
    let head = d
        .keeper
        .notebook()
        .and_then(|o| o.record.ledger_head.clone());
    let opened = match head.as_deref() {
        Some(head) => ledger::Ledger::adopt(dir, head, now),
        None => ledger::Ledger::open(dir, now),
    };
    let book = match opened {
        Ok(l) => l,
        Err(e) => return failed(format!("this machine's ledger could not be opened: {e}")),
    };
    let left = || {
        until
            .saturating_duration_since(std::time::Instant::now())
            .saturating_sub(ANSWER_ROOM)
    };
    if left() < LEAST_LIMIT {
        return busy();
    }
    let tz = jiff::tz::TimeZone::system();
    match lane {
        Lane::Person => {
            let mut used = None;
            if let Err(p) = d.write(|n| used = crate::assistant::caps::request(n, now, &tz).err()) {
                // Off or moved since: the record the write read again says so.
                return match (&p, d.again(now)) {
                    (super::records::Problem::NotWriter(_), Err(refused)) => refused,
                    _ => HostAnswer::refused(
                        "records_unreachable",
                        format!("this machine could not write the assistant's notebook: {p}"),
                    ),
                };
            }
            if let Some(u) = used {
                return HostAnswer::refused("requests_used", u.to_string());
            }
        }
        Lane::Chat(take, _) => {
            // Paused (today's runs used) is said in a line, though a chat
            // request is not counted toward it (D20), nor toward its own cap.
            let paused = d.keeper.notebook().and_then(|o| {
                o.record
                    .pause
                    .as_ref()
                    .filter(|_| o.record.caps.day == crate::assistant::caps::day(now, &tz))
                    .map(|p| crate::assistant::caps::Paused(p.reason))
            });
            if let Some(p) = paused {
                return HostAnswer::refused("paused", p.to_string());
            }
            // Sure to start now: counted against the chat's own cap.
            if let Err(used) = take() {
                return HostAnswer::refused("chat_requests_used", used);
            }
        }
    }
    let notebook = d
        .keeper
        .notebook()
        .map(|o| o.record.clone())
        .unwrap_or_default();
    // A chat request reads as the person's chat style says (D8).
    let style = match lane {
        Lane::Chat(..) => c.gruntas_home.as_deref().map(crate::assistant::chat_style),
        Lane::Person => None,
    };
    let inputs = Inputs {
        decisions: decisions.clone(),
        record: Some(d.record.clone()),
        notebook: Some(notebook.clone()),
        request: Some(asked::words(text)),
        style,
        ..Inputs::default()
    };
    let id = || gruntas_client::e2e::hex(&gruntas_client::e2e::random::<4>());
    let tools = asked::Asked::new(
        d.record.clone(),
        notebook,
        decisions,
        dir.to_path_buf(),
        format!("plan-{}", id()),
    );
    // A chat run's tools are held to this machine's `remote` (R-TC-5, D6).
    let read = |session: &str, page: Option<&str>| match super::god::answer(
        c,
        &super::fleet::command_id(),
        HostCommand::Read {
            session: session.to_string(),
            page: page.map(String::from),
        },
    ) {
        HostAnswer::Page(p) => serde_json::to_value(p).map_err(|e| e.to_string()),
        HostAnswer::Refused { message, .. } => Err(message),
        _ => Err("the transcript could not be read".to_string()),
    };
    // A chat run acts on its message's word (D14): each act sent to the
    // machine that holds its target, which judges it (`super::acts`).
    let a = &d.a;
    let ask = |machine: &str, command: &HostCommand| match DeviceId::parse(machine) {
        Some(to) => super::god::ask(
            a,
            &to,
            &shown_name(&a.chain, machine),
            command,
            super::god::ASK_WAIT,
        ),
        None => Err((
            "bad_machine".to_string(),
            format!("{machine:?} is not one of the person's machines"),
        )),
    };
    let gated = match lane {
        Lane::Chat(_, message) => {
            let sessions = known_sessions(a);
            let names = a
                .chain
                .devices()
                .iter()
                .map(|x| {
                    (
                        x.id().to_string(),
                        shown_name(&a.chain, &x.id().to_string()),
                    )
                })
                .collect();
            let acts = crate::assistant::chat::Acts::new(
                message,
                d.record.epoch,
                sessions.clone(),
                inputs.decisions.clone(),
                names,
                &ask,
            )
            .with_action(
                super::direction::installed(),
                crate::assistant::chat::person_wrote(text),
            );
            Some(crate::assistant::chat::Gated {
                inner: &tools,
                remote: super::remote::level(&c.sessions),
                me: me(&a.chain, &a.device),
                status: machines_status(
                    &a.api,
                    &a.chain,
                    &a.device,
                    &d.designation.reach,
                    &sessions,
                ),
                read: &read,
                acts,
            })
        }
        Lane::Person => None,
    };
    let inner: &dyn crate::assistant::Tools = match &gated {
        Some(g) => g,
        None => &tools,
    };
    // A chat run's entries name its chat message (D14, D25).
    let run = match lane {
        Lane::Chat(_, message) => crate::assistant::chat::run_name(message, &id()),
        Lane::Person => format!("request-{}", id()),
    };
    let ledgered = ledger::Ledgered {
        ledger: &book,
        run,
        tools: inner,
    };
    let limit = left();
    let ended = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => {
            runtime.block_on(Runner::limited(adapter, limit).run(kind, &inputs, &ledgered))
        }
        Err(e) => return failed(format!("the request's run could not start: {e}")),
    };
    let end = match ended {
        Ok(end) => end,
        Err(e @ RunError::Refused(_)) => {
            return HostAnswer::refused("harness_refused", e.to_string());
        }
        Err(e @ RunError::TimedOut) => return HostAnswer::refused("run_timed_out", e.to_string()),
        Err(e @ RunError::Failed(_)) => return HostAnswer::refused("run_failed", e.to_string()),
    };
    let plan = tools.proposed();
    let (record, brief, at) = (
        d.record.clone(),
        format!("b-{}", id()),
        jiff::Timestamp::now(),
    );
    let mut reply = None;
    let kept = d.write(|n| {
        asked::store(n, &record, plan.as_ref(), at);
        n.ledger_head = book.head();
        reply = Some(asked::reply(
            kind,
            &inputs,
            &end.output,
            &brief,
            &at.to_string(),
            n,
            plan.as_ref(),
        ));
    });
    match (kept, reply) {
        (Ok(_), Some(r)) => HostAnswer::Reply(Box::new(r)),
        (Err(p), _) => failed(format!(
            "the run ended, but the notebook could not be written: {p}"
        )),
        (Ok(_), None) => failed("the run ended with nothing kept".into()),
    }
}

/// The open decisions across the machines in `reach` that are announced
/// now (this one's read here, the others' asked with a `lists`), each with
/// the machine that owns it: what a request's run is handed. A machine
/// that doesn't answer is left out.
fn open_decisions(
    a: &super::announce::Announcer,
    reach: &[String],
    dir: &Path,
    now: jiff::Timestamp,
) -> Vec<crate::assistant::OpenDecision> {
    use gruntas_client::host_command::ListsQuery;
    let me = a.device.to_string();
    let online: Vec<String> = a
        .api
        .list_presences()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.online)
        .map(|p| p.device.to_ascii_lowercase())
        .collect();
    let mine = crate::daemon::lists::read_page(dir, &ListsQuery::default(), now).ok();
    let others: Vec<DeviceId> = reach
        .iter()
        .filter(|r| !r.eq_ignore_ascii_case(&me) && online.contains(&r.to_ascii_lowercase()))
        .filter_map(|r| DeviceId::parse(r))
        .collect();
    let asked: Vec<Option<(String, ListsPage)>> = std::thread::scope(|s| {
        let threads: Vec<_> = others
            .iter()
            .map(|d| {
                s.spawn(move || {
                    match super::god::ask(
                        a,
                        d,
                        &d.to_string(),
                        &HostCommand::Lists(ListsQuery::default()),
                        super::god::ASK_WAIT,
                    ) {
                        Ok(HostAnswer::Lists(page)) => Some((d.to_string(), *page)),
                        _ => None,
                    }
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap_or_default())
            .collect()
    });
    owned(
        mine.map(|p| (me, p))
            .into_iter()
            .chain(asked.into_iter().flatten())
            .collect(),
    )
}

/// The open decisions in `pages`, each machine's `lists` answer, this
/// machine's first, each decision once with the machine that owns it. A
/// machine also holds the store's copy of another's list (central state
/// D4), so a decision can come back from two: it is kept with the one whose
/// page has its list's holder registered there (any health but
/// `NOT_SERVING`, which a daemon says of a holder it doesn't have), the one
/// that judges an answer to it (`shared_lists::judges`); else with the
/// first that gave it.
fn owned(pages: Vec<(String, ListsPage)>) -> Vec<crate::assistant::OpenDecision> {
    use gruntas_client::lists::DecisionState;
    let held_by = |page: &ListsPage, d: &gruntas_client::lists::Decision| {
        page.lists.iter().any(|l| {
            l.project == d.project
                && l.key == d.list
                && l.holder
                    .health
                    .is_some_and(|h| h != gruntas_client::status::Health::NotServing)
        })
    };
    let mut found: Vec<(crate::assistant::OpenDecision, bool)> = Vec::new();
    for (machine, page) in &pages {
        for decision in page
            .decisions
            .iter()
            .filter(|d| d.state == DecisionState::Open)
        {
            let held = held_by(page, decision);
            match found.iter_mut().find(|(f, _)| f.decision.id == decision.id) {
                Some((f, was_held)) if held && !*was_held => {
                    *f = crate::assistant::OpenDecision {
                        machine: machine.clone(),
                        decision: decision.clone(),
                    };
                    *was_held = true;
                }
                Some(_) => {}
                None => found.push((
                    crate::assistant::OpenDecision {
                        machine: machine.clone(),
                        decision: decision.clone(),
                    },
                    held,
                )),
            }
        }
    }
    found.into_iter().map(|(d, _)| d).collect()
}

/// The machine `id`'s name as the chat shows it (its labels, the run's
/// `assistant_status`): the person's device list's name for it, cut as a
/// ring's label is (`ring::machine_name`); its device id when the list
/// gives it none.
pub(crate) fn shown_name(chain: &gruntas_client::device_chain::Chain, id: &str) -> String {
    let named = chain
        .devices()
        .iter()
        .find(|x| x.id().to_string().eq_ignore_ascii_case(id))
        .map(|x| gruntas_client::lists::clean(&x.name))
        .filter(|n| !n.trim().is_empty());
    gruntas_client::ring::machine_name(&named.unwrap_or_else(|| id.to_string()))
}

/// The names a chat run knows this machine (`device`) by, for a transcript
/// asked for by machine (`assistant::chat::Gated::me`): its device id, the
/// device list's name for it, and the name the chat shows (`shown_name`),
/// last, as the run's refusals name it.
pub(crate) fn me(chain: &gruntas_client::device_chain::Chain, device: &DeviceId) -> Vec<String> {
    let id = device.to_string();
    let listed = chain
        .devices()
        .iter()
        .find(|x| x.id() == *device)
        .map(|x| gruntas_client::lists::clean(&x.name))
        .filter(|n| !n.trim().is_empty());
    let mut me = vec![id.clone()];
    for n in listed.into_iter().chain(Some(shown_name(chain, &id))) {
        me.retain(|m| m != &n);
        me.push(n);
    }
    me
}

/// The machines' status a chat run is told (`assistant_status`): each
/// machine in the designation's `reach`, by name, and whether it is
/// online; and the sessions on the person's machines (`known_sessions`),
/// each with its label but no id, to name in an act in the person's words.
fn machines_status(
    api: &gruntas_api::Client,
    chain: &gruntas_client::device_chain::Chain,
    device: &DeviceId,
    reach: &[String],
    sessions: &[crate::assistant::chat::Known],
) -> serde_json::Value {
    let online: Vec<String> = api
        .list_presences()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.online)
        .map(|p| p.device.to_ascii_lowercase())
        .collect();
    let me = device.to_string();
    let machines: Vec<serde_json::Value> = reach
        .iter()
        .map(|m| {
            let name = shown_name(chain, m);
            serde_json::json!({ "machine": m, "name": name, "online": online.contains(&m.to_ascii_lowercase()), "designated": m.eq_ignore_ascii_case(&me) })
        })
        .collect();
    let sessions: Vec<serde_json::Value> = sessions
        .iter()
        .map(crate::assistant::chat::Known::shown)
        .collect();
    serde_json::json!({ "machines": machines, "sessions": sessions })
}

/// The sessions on the person's machines, as their status boards say
/// them: what a chat run names in an act (`assistant::chat::Acts`). A
/// board that can't be read leaves its machine's out.
fn known_sessions(a: &super::announce::Announcer) -> Vec<crate::assistant::chat::Known> {
    let Ok(boards) = super::boards::read(&a.api, &a.keys, &a.chain) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in boards {
        let Ok(board) = r.board else { continue };
        let name = shown_name(&a.chain, &r.device);
        let online = r.online;
        for t in board.tasks {
            let g = t.metadata.gruntas;
            let summary = t
                .status
                .message
                .as_ref()
                .map(|m| gruntas_client::lists::clean(&m.summary()))
                .filter(|s| !s.is_empty());
            out.push(crate::assistant::chat::Known {
                machine: r.device.clone(),
                name: name.clone(),
                online,
                session: t.id,
                project: g.project.map(|f| gruntas_client::lists::clean(&f.value)),
                branch: g.branch.map(|f| gruntas_client::lists::clean(&f.value)),
                summary,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use gruntas_client::device_chain::{Chain, Kind, Subject};

    /// One list holding one open decision, as a machine's `lists` answer
    /// shows it, the list's holder registered there or not.
    fn page(held: bool) -> gruntas_client::lists::ListsPage {
        use crate::daemon::lists::{Claim, Store};
        use gruntas_client::lists::NewDecision;
        let dir =
            std::env::temp_dir().join(format!("gruntas-dc01-owned-{}-{held}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = jiff::Timestamp::from_second(1_800_000_000).unwrap();
        Store::update(&dir, now, |s| {
            s.put(
                "github.com/someone/billing",
                "train",
                Claim {
                    title: "Train".into(),
                    holder: "holder".into(),
                    ..Claim::default()
                },
                now,
            )?;
            let ask = NewDecision {
                key: "q".into(),
                question: "Merge billing now?".into(),
                options: vec!["Merge".into(), "Wait".into()],
                ..NewDecision::default()
            };
            s.ask(
                "github.com/someone/billing",
                "train",
                ask,
                "holder",
                now,
                || "d1".into(),
            )
            .map(drop)
        })
        .unwrap()
        .unwrap();
        let store = Store::read(&dir, now).unwrap();
        let health = |_: &str| held.then_some((gruntas_client::status::Health::Serving, None));
        let page = crate::daemon::lists::page(&store, &Default::default(), now, &health).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        page
    }

    /// DC01: a decision two machines give (the owner's, and the store's
    /// copy another holds) is handed to the run once, with the machine that
    /// has its list's holder, wherever that one comes in the order.
    #[test]
    fn dc01_a_decision_two_machines_give_is_kept_once_with_its_holders_machine() {
        let machines = |d: Vec<crate::assistant::OpenDecision>| {
            d.into_iter()
                .map(|d| (d.machine, d.decision.id))
                .collect::<Vec<_>>()
        };
        let one = |m: &str| vec![(m.to_string(), "d1".to_string())];
        assert_eq!(
            machines(super::owned(vec![
                ("desk".into(), page(true)),
                ("laptop".into(), page(false))
            ])),
            one("desk")
        );
        assert_eq!(
            machines(super::owned(vec![
                ("desk".into(), page(false)),
                ("laptop".into(), page(true))
            ])),
            one("laptop"),
            "the holder's machine, not the first"
        );
        assert_eq!(
            machines(super::owned(vec![
                ("desk".into(), page(false)),
                ("laptop".into(), page(false))
            ])),
            one("desk"),
            "no holder anywhere: the first"
        );
    }

    /// R-LOGIN-4: a request's run on an account whose token another machine
    /// handed this one carries it, as the scheduled runs do.
    #[cfg(unix)]
    #[test]
    fn lc03_a_requests_run_on_a_received_account_carries_its_token() {
        use crate::assistant::{Run, RunKind, Tools};
        use std::os::unix::fs::PermissionsExt;
        const TOKEN: &str = "placeholder-shared-login-request-0001";
        struct NoTools;
        impl Tools for NoTools {
            fn call<'a>(
                &'a self,
                _: &'a str,
                _: &'a serde_json::Value,
            ) -> crate::engine::BoxFuture<'a, Result<serde_json::Value, String>> {
                Box::pin(async { Ok(serde_json::json!({})) })
            }
        }
        let root =
            std::env::temp_dir().join(format!("gruntas-lc03-request-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, dir) = (root.join("gruntas"), root.join("claude"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        // A Claude Code that writes its environment down, then runs as the
        // assistant's fake does.
        let fake = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude/fake-claude-assistant");
        let bin = root.join("claude-assistant");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nenv > \"$CLAUDE_CONFIG_DIR/env-assistant\"\nexec '{}' \"$@\"\n",
                fake.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = serde_json::json!({ "instances": { "claude:received": { "kind": "claude-code", "binary": bin, "configDir": dir, "env": { "FAKE_ASSISTANT_SCRIPT": "say done" } } } });
        std::fs::write(
            home.join(gruntas_api::home::CONFIG),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        let store = crate::oauth::Store::new(home.join(gruntas_api::home::CREDENTIALS));
        store
            .save_login(
                "claude:received",
                &gruntas_client::logins::Login::new(TOKEN.as_bytes().to_vec()),
                crate::oauth::LoginOrigin::Received,
            )
            .unwrap();
        let designation = serde_json::from_value(serde_json::json!({ "device": "00", "account": "claude:received", "epoch": 1, "reach": [], "leaseStart": "2026-01-01T00:00:00Z", "brief": "" })).unwrap();
        let Ok(adapter) = super::request_adapter(&home, &root.join("daemon"), &designation) else {
            panic!("the account is refused")
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _ = rt.block_on(adapter.run(
            &Run {
                kind: RunKind::Triage,
                model: None,
                prompt: "go".into(),
            },
            &NoTools,
        ));
        let env = std::fs::read_to_string(dir.join("env-assistant")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        // Which variable carries it is `claude/shared_login.rs`'s alone to say.
        assert_eq!(
            env.lines()
                .filter(|l| l.ends_with(&format!("={TOKEN}")))
                .count(),
            1,
            "the run carries the token once"
        );
    }

    use gruntas_client::e2e::{DeviceKey, SigningKey};

    fn one(name: &str) -> (Chain, gruntas_client::e2e::DeviceId) {
        let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
        let subject = Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: device.public(),
            signing: signing.public(),
        };
        (
            Chain::start(subject, &signing, None, 1_790_000_000)
                .unwrap()
                .0,
            device.id(),
        )
    }

    /// The chat's label and the run's own names agree: the name the chat
    /// shows is one the run knows this machine by.
    #[test]
    fn tc05_the_chat_shows_this_machine_by_a_name_its_run_knows() {
        let (chain, id) = one("studio mac");
        let shown = super::shown_name(&chain, &id.to_string());
        assert_eq!(shown, "studio-mac");
        assert_eq!(
            super::me(&chain, &id),
            [id.to_string(), "studio mac".into(), "studio-mac".into()]
        );
        // A machine the list doesn't name: its device id, never a literal.
        let (other, _) = one("laptop");
        let id = id.to_string();
        assert_eq!(
            super::shown_name(&other, &id),
            gruntas_client::ring::machine_name(&id)
        );
        assert_ne!(super::shown_name(&other, &id), "machine");
    }
}
