//! Lists and decisions' host commands, as the owning daemon answers them
//! (lists-and-decisions spec, D6, D8–D10, D12): `lists`, this machine's
//! lists and decisions, and `decide`, an answer to one of its decisions.
//! Delivered as every host command is (`super::commands`) and answered on
//! the command's own thread; an answer too big for 4 KB goes in the
//! command's answer record on its way out.
//!
//! A `decide` is told `from`, the device that sent it as the command
//! opened: the answerer's device (D10), never what the command claims.
//! `answer` is the one place an answer is authorised and kept, for a
//! `decide` from another device and for `gruntas decide` on this one: the
//! `decide` setting judged as a steer of the list's holder would be (its
//! parent the one its start record names, else the one the list kept),
//! a free-text answer held to `steer` as well, and never the session that
//! opened the decision or one it started (D9), so an agent's answer names
//! its session. Whether a session was started by the asker is read from
//! this machine's start records, as `steer` reads a parent: a session the
//! asker started on another machine is not known here as its child. The first answer wins (D8,
//! `daemon::lists::Store::answer`), but for a person's, which replaces an
//! answer under a rule until the holder applies it (the assistant's D10).

use super::auto::Config;
use crate::daemon::lists::Store;
use crate::steer::{self, Setting};
use gruntas_client::approval::Act;
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{DecideRequest, HostAnswer, ListsQuery};
use gruntas_client::lists::{self, Answerer, Choice, Decision, Refusal};
use gruntas_client::permission;
use gruntas_client::protocol::{Origin, OriginKind};
use std::path::Path;

/// The setting's key in the global config (D9): who may answer a decision.
pub const DECIDE: &str = "decide";

/// The answer to `lists`: `HostAnswer::Lists`, this machine's lists as
/// its daemon keeps them (`daemon::lists::read_page`), or refused with a
/// `lists::Refusal`'s code.
pub(crate) fn lists(c: &Config, query: &ListsQuery) -> HostAnswer {
    let dir = c.socket.parent().unwrap_or(std::path::Path::new("/"));
    match crate::daemon::lists::read_page(dir, query, jiff::Timestamp::now()) {
        // A teammate's session's lists and decisions are theirs, never the
        // owner's to read (the clusters spec, R-CLU-14).
        Ok(mut page) => {
            let theirs = |s: &str| super::teammates::hosted(&c.sessions, s).is_some();
            page.lists.retain(|l| !theirs(&l.holder.session));
            page.decisions.retain(|d| !theirs(&d.opened_by));
            HostAnswer::Lists(Box::new(page))
        }
        Err(r) => HostAnswer::refused(r.code(), r.to_string()),
    }
}

/// The answer to `decide` from the device `from`: `HostAnswer::Decided`,
/// or refused with a `lists::Refusal`'s code. The person is the one this
/// machine's registry key speaks for: answering across people is not built.
pub(crate) fn decide(
    c: &Config,
    host: &str,
    from: &DeviceId,
    request: DecideRequest,
) -> HostAnswer {
    let failed = |why: String| HostAnswer::refused("host_failed", why);
    let Some(dir) = c.socket.parent() else {
        return failed("this machine's daemon has no directory to keep its lists in".into());
    };
    let Some(o) = c.announce.as_ref() else {
        return failed("this host takes no commands".into());
    };
    // A machine that doesn't hold the decision says so, asking nothing of
    // the registry: the owner's answer is the one the asker needs.
    let held = match Store::read(dir, jiff::Timestamp::now()) {
        Ok(s) => s,
        Err(e) => return failed(format!("this machine's lists could not be read: {e}")),
    };
    if held.decision(&request.decision).is_none() {
        return HostAnswer::refused(
            "unknown_decision",
            Refusal::UnknownDecision(lists::clean(&request.decision)).to_string(),
        );
    }
    // A teammate's session's decision is theirs to answer, never the
    // owner's (R-CLU-14).
    if let Some(h) = held
        .decision(&request.decision)
        .and_then(|d| super::teammates::hosted(&c.sessions, &d.opened_by))
    {
        return super::teammates::not_the_owners(&request.decision, &h);
    }
    let user = match (o.keys)(false)
        .map_err(|r| r.message)
        .and_then(|a| a.api.user_id().map_err(|e| e.fix()))
    {
        Ok(user) => user,
        Err(why) => {
            return failed(format!(
                "this machine could not say whose answer it is: {why}"
            ));
        }
    };
    // A permission prompt's Allow (the Telegram spec, D12): judged under
    // the assistant record's current epoch, read again now, and the
    // verified device list.
    let step_up = match &request.approval {
        None => None,
        Some(_) => {
            let (record, _, _) = match super::assistant::followed(c) {
                Ok(held) => held,
                Err(refused) => return refused,
            };
            match (o.keys)(false) {
                Ok(a) => Some(StepUp {
                    machine: host.to_string(),
                    epoch: record.epoch,
                    chain: a.chain,
                    from: *from,
                }),
                Err(r) => {
                    return failed(format!(
                        "this machine could not read your device list: {}",
                        r.message
                    ));
                }
            }
        }
    };
    match answer_with(
        dir,
        &c.sessions,
        &user,
        &from.to_string(),
        &request,
        jiff::Timestamp::now(),
        step_up.as_ref(),
        |_| Ok(()),
    ) {
        Ok(Ok(d)) => HostAnswer::Decided(Box::new(d)),
        Ok(Err(r)) => HostAnswer::refused(r.code(), r.to_string()),
        Err(e) => failed(format!(
            "this machine's lists could not be read or written: {e}"
        )),
    }
}

/// `request` answered in the store kept in `dir` (D8–D10), by the person
/// `user` on the device `device`, both the owning daemon's own reading of
/// who sent it: the decision with the answer that won, or the refusal.
/// `sessions` holds this machine's session logs, `config.json` beside it.
pub fn answer(
    dir: &Path,
    sessions: &Path,
    user: &str,
    device: &str,
    request: &DecideRequest,
    now: jiff::Timestamp,
) -> std::io::Result<Result<Decision, Refusal>> {
    answer_if(dir, sessions, user, device, request, now, |_| Ok(()))
}

/// `answer`, given only when `fits` takes the decision as it stands inside
/// the same change (`gruntas decide --brief`: still open, and unchanged
/// since the brief showed it), so nothing lands on a decision that moved on
/// after it was judged.
pub fn answer_if(
    dir: &Path,
    sessions: &Path,
    user: &str,
    device: &str,
    request: &DecideRequest,
    now: jiff::Timestamp,
    fits: impl Fn(&Decision) -> Result<(), Refusal>,
) -> std::io::Result<Result<Decision, Refusal>> {
    answer_with(dir, sessions, user, device, request, now, None, fits)
}

/// What a step-up act from a browser device is judged under (the Telegram
/// spec, D10): this machine's name, the assistant record's current epoch,
/// the verified device list, and the sending device.
pub struct StepUp {
    pub machine: String,
    pub epoch: u64,
    pub chain: gruntas_client::device_chain::Chain,
    pub from: DeviceId,
}

/// `answer_if`, a permission prompt's Allow judged under `step_up`: none,
/// as on a terminal, refuses it.
#[allow(clippy::too_many_arguments)]
pub fn answer_with(
    dir: &Path,
    sessions: &Path,
    user: &str,
    device: &str,
    request: &DecideRequest,
    now: jiff::Timestamp,
    step_up: Option<&StepUp>,
    fits: impl Fn(&Decision) -> Result<(), Refusal>,
) -> std::io::Result<Result<Decision, Refusal>> {
    let o = &request.origin;
    let via = o.via.as_deref().map(lists::clean).filter(|v| !v.is_empty());
    let session = (o.kind == OriginKind::Agent)
        .then(|| o.session_id.clone())
        .flatten();
    let by = Answerer {
        role: None,
        user: user.to_string(),
        device: device.to_string(),
        kind: o.kind,
        session,
        via,
    };
    // A copy of the list from the store, its holder's machine another, is
    // not this machine's to answer (central state D12, D13).
    if !super::shared_lists::judges(
        dir,
        &request.decision,
        |s| here(dir, s),
        |s| hosted(dir, s),
        now,
    ) {
        return Ok(Err(Refusal::UnknownDecision(lists::clean(
            &request.decision,
        ))));
    }
    // Through the store when this process has it, so the answer is in
    // the list record the next write reads (central state D4).
    // A permission prompt's list is the session's own, never the store's.
    let project = Store::read(dir, now).ok().and_then(|s| {
        s.decision(&request.decision)
            .filter(|d| !d.list.starts_with(permission::LIST_PREFIX))
            .map(|d| d.project.clone())
    });
    let shared = project
        .as_ref()
        .and_then(|_| super::shared_lists::installed());
    let done =
        super::shared_lists::update(dir, now, shared.as_deref(), project.as_deref(), |s, _| {
            let d = s
                .decision(&request.decision)
                .ok_or_else(|| Refusal::UnknownDecision(lists::clean(&request.decision)))?;
            fits(d)?;
            // A permission prompt is a person's alone (D12), whatever else
            // would let the caller.
            if d.permission.is_some() && (o.kind != OriginKind::Person || o.role.is_some()) {
                return Err(Refusal::PersonOnly);
            }
            permitted(s, d, o, &[], &request.choice, sessions)?;
            let before = d.answer.clone();
            // A permission prompt's Allow, once (the Telegram spec, D12): its
            // approval spent in this same change, so an answer refused below
            // saves nothing and leaves it unspent. The same Allow again is the
            // decision as it stands.
            if d.permission.is_some()
                && request.choice == Choice::Option(permission::ALLOW.into())
                && before.as_ref().is_none_or(|a| a.choice != request.choice)
            {
                let signature = allow(d, request, sessions, step_up)?;
                s.spend(&signature)?;
            }
            let d = s
                .answer(&request.decision, &request.choice, by.clone(), now)?
                .clone();
            // The first answer, or a person's replacing a rule answer (the
            // assistant's D10): either is news to the holder.
            let holder = s
                .list(&d.project, &d.list)
                .map(|l| l.holder.session.clone())
                .filter(|_| d.answer != before);
            Ok((d, holder))
        })?;
    Ok(done.map(|(d, holder)| {
        // A grouping proposal a person said yes to is the daemon's to apply
        // (projects D17), never the agent's: it comes back closed.
        // So is a change to the machine names an agent asked for (the
        // machine names spec, D10).
        if super::suggestions::apply_proposal(dir, &d, now)
            || super::renames::answered(dir, sessions, &d, now)
            || super::task_trust::answered(dir, &d, now)
        {
            return Store::read(dir, now)
                .ok()
                .and_then(|s| s.decision(&d.id).cloned())
                .unwrap_or(d);
        }
        if let Some(holder) = holder {
            nudge(dir, sessions, &holder, &d, o);
        }
        d
    }))
}

/// Whether a permission prompt's Allow (the Telegram spec, D12) stands:
/// `permissions` here is `allow`, the prompt is not deny-only, and the
/// request carries an approval under a key this machine pinned for the
/// sending browser, at `remote` full, over the prompt's input hash and the
/// current epoch. The approval's signature, to spend once.
fn allow(
    d: &Decision,
    request: &DecideRequest,
    sessions: &Path,
    step_up: Option<&StepUp>,
) -> Result<String, Refusal> {
    let refuse = |why: String| Refusal::NotPermitted { why };
    let p = d
        .permission
        .as_deref()
        .ok_or_else(|| refuse("not a permission prompt".into()))?;
    let setting = super::remote::permission_prompts(sessions);
    if setting != "allow" {
        return Err(refuse(format!(
            "permissions on this machine is {setting}, which lets a phone only deny a prompt. On a terminal there, run gruntas config set permissions allow."
        )));
    }
    let input = p.input.as_ref().filter(|_| !p.deny_only).ok_or_else(|| {
        refuse(format!(
            "{}'s prompt can only be denied from a phone: answer it in the session's own dialog",
            p.tool
        ))
    })?;
    let (Some(approval), Some(up)) = (request.approval.as_ref(), step_up) else {
        return Err(refuse("Allow is a step-up: it needs your approval key's signature, from the phone, or the session's own dialog".into()));
    };
    let input_hash =
        permission::input_hash(&d.opened_by, &p.tool, input).map_err(Refusal::Invalid)?;
    super::remote::accept_step_up(
        sessions,
        &up.machine,
        up.epoch,
        &up.chain,
        &up.from,
        &Act::Permission { input_hash },
        approval,
    )
    .map_err(Refusal::StepUp)?;
    Ok(approval.signature.clone())
}

/// Whether this daemon has `session` registered now.
pub fn here(dir: &Path, session: &str) -> bool {
    crate::daemon::registry::Registry::read(dir)
        .get(session)
        .is_some()
}

/// Whether this daemon hosted `session`: its tasks keep it.
pub fn hosted(dir: &Path, session: &str) -> bool {
    crate::daemon::tasks::Tasks::read(dir)
        .get(session)
        .is_some()
}

/// The first answer to `d`, or one replacing a rule answer, told to its
/// list's holder in one line through its steer inbox, when the holder is
/// registered, idle, and `origin` may steer it (D7): best effort, never the
/// delivery, which the holder pulls.
pub(crate) fn nudge(dir: &Path, sessions: &Path, holder: &str, d: &Decision, origin: &Origin) {
    let idle = crate::daemon::registry::Registry::read(dir)
        .get(holder)
        .is_some()
        && crate::daemon::tasks::Tasks::read(dir).idle(holder);
    if !idle || steer::allow(steer::read(sessions), Some(origin), holder, sessions).is_err() {
        return;
    }
    let text = format!(
        "gruntas: decision {} on list {:?} is answered. Call gruntas_decisions to read it, apply it, and gruntas_resolve.",
        d.id, d.list
    );
    if let Err(e) = super::god::inbox::nudge(dir, holder, &text, origin.clone()) {
        eprintln!("gruntas: session {holder} was not nudged of an answer: {e}");
    }
}

/// Whether `origin` may answer `d` with `choice` (D9): never the session
/// that opened it or one it started (by this machine's start records, or
/// the `ancestry` an answer intent names, central state D13); then the
/// `decide` setting, judged as a steer of the list's holder, and for free
/// text `steer` too.
pub(crate) fn permitted(
    s: &Store,
    d: &Decision,
    origin: &Origin,
    ancestry: &[String],
    choice: &Choice,
    sessions: &Path,
) -> Result<(), Refusal> {
    let refuse = |why: String| Refusal::NotPermitted { why };
    // A grouping proposal (projects D17): a person's alone.
    if d.group.is_some() && (origin.kind != OriginKind::Person || origin.role.is_some()) {
        return Err(refuse(
            "only a person answers a proposal to group repos into one project".into(),
        ));
    }
    // An agent's change to the machines' names (machine names D10): a
    // person's alone.
    if d.kind.as_deref() == Some(super::renames::KIND)
        && (origin.kind != OriginKind::Person || origin.role.is_some())
    {
        return Err(refuse(
            "only a person allows an agent's change to your machines' names".into(),
        ));
    }
    if d.kind.as_deref() == Some(super::task_trust::KIND)
        && (origin.kind != OriginKind::Person || origin.role.is_some())
    {
        return Err(refuse(
            "only a person trusts a repository's files for delegated tasks".into(),
        ));
    }
    if origin.kind == OriginKind::Agent {
        // An agent that names no session could be the one that asked.
        let Some(from) = origin.session_id.as_deref() else {
            return Err(refuse("an agent's answer names its session, so it is never the asking session's own: answer from a session gruntas knows, or as a person on a terminal".into()));
        };
        if from == d.opened_by
            || ancestry.contains(&d.opened_by)
            || started_by(sessions, from, &d.opened_by)
        {
            return Err(refuse(format!(
                "session {from} asked decision {}, or was started by the session that did: its answer comes from someone else",
                d.id
            )));
        }
    }
    let list = s
        .list(&d.project, &d.list)
        .ok_or_else(|| Refusal::UnknownList(d.list.clone()))?;
    let holder = &list.holder.session;
    let parent = steer::start_of(sessions, holder)
        .and_then(|s| s.parent)
        .or_else(|| list.holder.started_by.clone());
    let act = format!("answer decisions on the list session {holder} holds");
    steer::judge(
        decide_setting(sessions),
        DECIDE,
        &act,
        Some(origin),
        parent.as_deref(),
        sessions,
    )
    .map_err(refuse)?;
    if matches!(choice, Choice::Text(_)) {
        let act = format!("answer in its own words, which steers session {holder}");
        steer::judge(
            steer::read(sessions),
            steer::KEY,
            &act,
            Some(origin),
            parent.as_deref(),
            sessions,
        )
        .map_err(refuse)?;
    }
    Ok(())
}

/// Whether `session` was started by `ancestor`, or by a session it started,
/// a few levels deep at most, as this machine's start records say.
fn started_by(sessions: &Path, session: &str, ancestor: &str) -> bool {
    let mut at = session.to_string();
    for _ in 0..8 {
        match steer::start_of(sessions, &at).and_then(|s| s.parent) {
            Some(p) if p == ancestor => return true,
            Some(p) => at = p,
            None => return false,
        }
    }
    false
}

/// The `decide` setting as the global config names it (D9): `steer`'s
/// values, `attended` by default, `children` when it can't be read.
pub fn decide_setting(sessions: &Path) -> Setting {
    steer::read_key(sessions, DECIDE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::lists::Claim;
    use crate::daemon::registry::Registry;
    use crate::protocol::{Attendance, LogBody, LogEvent};
    use gruntas_client::lists::{DecisionState, ListState, NewDecision, NewTask, TASKS_PAGE};
    use gruntas_client::protocol::{Activity, PluginHarness, Registration};
    use gruntas_client::status::Health;

    const PROJECT: &str = "github.com/acme/app";
    const HOLDER: &str = "01a0ec7b-0000-7000-8000-0000000000a1";
    const PARENT: &str = "01a0ec7b-0000-7000-8000-0000000000b1";
    const CHILD: &str = "01a0ec7b-0000-7000-8000-0000000000b2";
    const ATTENDED: &str = "01a0ec7b-0000-7000-8000-0000000000c1";
    const UNATTENDED: &str = "01a0ec7b-0000-7000-8000-0000000000c2";
    const STRANGER: &str = "01a0ec7b-0000-7000-8000-0000000000c3";
    const GONE: &str = "01a0ec7b-0000-7000-8000-0000000000a2";
    const D1: &str = "0190f3c2-0000-4000-8000-0000000000d1";
    const D2: &str = "0190f3c2-0000-4000-8000-0000000000d2";
    const D3: &str = "0190f3c2-0000-4000-8000-0000000000d3";
    const USER: &str = "usr_person";
    const DESK: &str = "d35c";

    fn start(sessions: &Path, id: &str, parent: Option<&str>, attendance: Option<Attendance>) {
        let dir = sessions.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let e = LogEvent {
            id: id.into(),
            parent_id: None,
            session_id: id.into(),
            time_ms: 1,
            body: LogBody::SessionStarted {
                cwd: "/r".into(),
                gruntas_version: "t".into(),
                protocol_version: 1,
                parent_session_id: None,
                agent: None,
                attendance,
                started_by_session_id: parent.map(String::from),
                fenced: false,
            },
        };
        std::fs::write(
            dir.join(crate::log::EVENTS_FILE),
            format!("{}\n", serde_json::to_string(&e).unwrap()),
        )
        .unwrap();
    }

    /// A home whose daemon owns two lists: `train`, held by `HOLDER`
    /// (started by `PARENT`), with decisions D1 and D2 that `HOLDER` asked;
    /// and `old`, whose holder `GONE` has left no log, the list's word of
    /// its starter (`PARENT`) all there is, with D3.
    fn home(name: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let home =
            std::env::temp_dir().join(format!("gruntas-decide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (sessions, dir) = (home.join("sessions"), home.join("daemon"));
        std::fs::create_dir_all(&dir).unwrap();
        start(&sessions, HOLDER, Some(PARENT), Some(Attendance::Attended));
        start(&sessions, PARENT, None, Some(Attendance::Unattended));
        start(&sessions, CHILD, Some(HOLDER), Some(Attendance::Attended));
        start(&sessions, ATTENDED, None, Some(Attendance::Attended));
        start(&sessions, UNATTENDED, None, Some(Attendance::Unattended));
        let t0 = jiff::Timestamp::now();
        let ask = |key: &str| NewDecision {
            key: key.into(),
            question: "Which store?".into(),
            options: vec!["json".into(), "sqlite".into()],
            ..NewDecision::default()
        };
        Store::update(&dir, t0, |s| {
            s.put(
                PROJECT,
                "train",
                Claim {
                    title: "Train".into(),
                    holder: HOLDER.into(),
                    started_by: Some(PARENT.into()),
                    ..Claim::default()
                },
                t0,
            )?;
            s.ask(PROJECT, "train", ask("store"), HOLDER, t0, || D1.into())?;
            s.ask(PROJECT, "train", ask("name"), HOLDER, t0, || D2.into())?;
            s.put(
                PROJECT,
                "old",
                Claim {
                    title: "Old".into(),
                    holder: GONE.into(),
                    started_by: Some(PARENT.into()),
                    ..Claim::default()
                },
                t0,
            )?;
            s.ask(PROJECT, "old", ask("store"), GONE, t0, || D3.into())
                .map(|_| ())
        })
        .unwrap()
        .unwrap();
        (home, sessions, dir)
    }

    fn agent(session: &str) -> Origin {
        Origin {
            role: None,
            kind: OriginKind::Agent,
            session_id: Some(session.into()),
            device: Some("claims to be the desk".into()),
            attendance: None,
            via: Some("chat\u{7}".into()),
        }
    }

    fn person() -> Origin {
        Origin {
            role: None,
            kind: OriginKind::Person,
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        }
    }

    fn setting(home: &Path, decide: &str, steer: &str) {
        std::fs::write(
            home.join(gruntas_api::home::CONFIG),
            format!(r#"{{"decide":"{decide}","steer":"{steer}"}}"#),
        )
        .unwrap();
    }

    fn give(
        sessions: &Path,
        dir: &Path,
        decision: &str,
        choice: Choice,
        origin: Origin,
    ) -> Result<Decision, Refusal> {
        answer(
            dir,
            sessions,
            USER,
            DESK,
            &DecideRequest {
                decision: decision.into(),
                choice,
                origin,
                approval: None,
            },
            jiff::Timestamp::now(),
        )
        .unwrap()
    }

    /// D8, D10: the first answer wins and is kept with who gave it (the
    /// person and device the daemon read, the origin's kind, session and
    /// channel); the same answer again succeeds, a different one is
    /// refused `already_answered`, naming the one that won.
    #[test]
    fn ld04_the_first_answer_wins_and_records_who_gave_it() {
        let (home, sessions, dir) = home("first");
        let first = give(
            &sessions,
            &dir,
            D1,
            Choice::Option("b".into()),
            agent(ATTENDED),
        )
        .unwrap();
        assert_eq!(first.state, DecisionState::Answered);
        let a = first.answer.clone().unwrap();
        assert_eq!(a.choice, Choice::Option("b".into()));
        assert_eq!(
            a.by,
            Answerer {
                role: None,
                user: USER.into(),
                device: DESK.into(),
                kind: OriginKind::Agent,
                session: Some(ATTENDED.into()),
                via: Some("chat".into())
            }
        );
        // The same answer again, from anyone permitted, is the decision as it stands.
        assert_eq!(
            give(
                &sessions,
                &dir,
                D1,
                Choice::Option("b".into()),
                agent(PARENT)
            )
            .unwrap(),
            first
        );
        let other = give(
            &sessions,
            &dir,
            D1,
            Choice::Option("a".into()),
            agent(ATTENDED),
        )
        .unwrap_err();
        assert_eq!(
            (other.code(), other.to_string()),
            (
                "already_answered",
                r#"already answered: option "b""#.to_string()
            )
        );
        assert_eq!(
            give(
                &sessions,
                &dir,
                D1,
                Choice::Text("json, please".into()),
                agent(ATTENDED)
            )
            .unwrap_err()
            .code(),
            "already_answered"
        );
        // It was kept: a restart reads the answer that won.
        assert_eq!(
            Store::load(&dir, jiff::Timestamp::now())
                .unwrap()
                .decision(D1)
                .unwrap()
                .answer
                .as_ref(),
            Some(&a)
        );
        // Free text is the same answer once cleaned; a person's has no session.
        let text = give(
            &sessions,
            &dir,
            D2,
            Choice::Text("sqlite,\tbut later".into()),
            person(),
        )
        .unwrap();
        assert_eq!(
            text.answer.as_ref().unwrap().by,
            Answerer {
                role: None,
                user: USER.into(),
                device: DESK.into(),
                kind: OriginKind::Person,
                session: None,
                via: None
            }
        );
        assert_eq!(
            give(
                &sessions,
                &dir,
                D2,
                Choice::Text("sqlite, but later".into()),
                person()
            )
            .unwrap()
            .answer,
            text.answer
        );
        let refused = give(&sessions, &dir, D2, Choice::Text("json".into()), person()).unwrap_err();
        assert_eq!(
            refused.to_string(),
            r#"already answered: "sqlite, but later""#
        );
        // An option the decision has not, and a decision not here.
        assert_eq!(
            give(&sessions, &dir, D3, Choice::Option("c".into()), person())
                .unwrap_err()
                .code(),
            "bad_arguments"
        );
        assert_eq!(
            give(
                &sessions,
                &dir,
                "0190f3c2-0000-4000-8000-0000000000ff",
                Choice::Option("a".into()),
                person()
            )
            .unwrap_err()
            .code(),
            "unknown_decision"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// D9: `decide` judged as a steer of the holder would be, a refusal
    /// naming the setting and how a person changes it; a person passes; a
    /// free-text answer held to `steer` too; the asking session and those
    /// it started never answer; a gone holder judged by the starter the list
    /// kept.
    #[test]
    fn ld04_decide_is_held_to_the_decide_and_steer_settings() {
        let (home, sessions, dir) = home("settings");
        let a = || Choice::Option("a".into());
        let cases = [
            ("children", PARENT, true),
            ("children", ATTENDED, false),
            ("attended", ATTENDED, true),
            ("attended", PARENT, true),
            ("attended", UNATTENDED, false),
            ("any", UNATTENDED, true),
            ("any", STRANGER, true),
        ];
        for (decide, who, ok) in cases {
            setting(&home, decide, "any");
            let got = give(&sessions, &dir, D1, a(), agent(who));
            assert_eq!(got.is_ok(), ok, "{decide} from {who}: {got:?}");
            if let Err(e) = got {
                let why = e.to_string();
                assert_eq!(e.code(), "not_permitted");
                assert!(
                    why.contains(&format!("decide setting is {decide}"))
                        && why.contains("gruntas config set decide")
                        && why.contains("on a terminal"),
                    "{why}"
                );
            }
        }
        setting(&home, "children", "children");
        give(&sessions, &dir, D1, a(), person()).unwrap();
        setting(&home, "any", "any");
        for who in [HOLDER, CHILD] {
            let e = give(&sessions, &dir, D1, a(), agent(who)).unwrap_err();
            assert!(
                e.code() == "not_permitted" && e.to_string().contains("asked decision"),
                "{who}: {e}"
            );
        }
        // An agent that names no session could be the asker: refused, even under `any`.
        let e = give(
            &sessions,
            &dir,
            D1,
            a(),
            Origin {
                session_id: None,
                ..agent(STRANGER)
            },
        )
        .unwrap_err();
        assert!(
            e.code() == "not_permitted" && e.to_string().contains("names its session"),
            "{e}"
        );
        setting(&home, "any", "children");
        let e = give(
            &sessions,
            &dir,
            D2,
            Choice::Text("sqlite".into()),
            agent(ATTENDED),
        )
        .unwrap_err();
        assert!(
            e.code() == "not_permitted" && e.to_string().contains("steer setting is children"),
            "{e}"
        );
        assert!(
            Store::load(&dir, jiff::Timestamp::now())
                .unwrap()
                .decision(D2)
                .unwrap()
                .answer
                .is_none(),
            "a refusal writes nothing"
        );
        give(
            &sessions,
            &dir,
            D2,
            Choice::Text("sqlite".into()),
            agent(PARENT),
        )
        .unwrap();
        setting(&home, "children", "children");
        assert_eq!(
            give(&sessions, &dir, D3, a(), agent(ATTENDED))
                .unwrap_err()
                .code(),
            "not_permitted"
        );
        give(&sessions, &dir, D3, a(), agent(PARENT)).unwrap();
        // A config that does not read is the strictest; none is the default.
        std::fs::write(home.join(gruntas_api::home::CONFIG), "{nope").unwrap();
        assert_eq!(decide_setting(&sessions), Setting::Children);
        std::fs::remove_file(home.join(gruntas_api::home::CONFIG)).unwrap();
        assert_eq!(decide_setting(&sessions), Setting::Attended);
        let _ = std::fs::remove_dir_all(&home);
    }

    fn config(home: &Path) -> Config {
        Config {
            socket: home.join("daemon").join("s.sock"),
            sessions: home.join("sessions"),
            version: "t".into(),
            gruntas_home: None,
            build: Box::new(|_, _| Err(("unbuilt".into(), "no bridges here".into()))),
            policy: Box::new(|| Err("off".into())),
            ready: Box::new(|| Ok(())),
            bridged: Default::default(),
            paid_pause: crate::sync::auto::PAID_PAUSE,
            parked_recheck: crate::sync::auto::PARKED_RECHECK,
            lease_held_wait: crate::sync::auto::LEASE_HELD_WAIT,
            announce: None,
        }
    }

    fn page(c: &Config, q: ListsQuery) -> gruntas_client::lists::ListsPage {
        match lists(c, &q) {
            HostAnswer::Lists(p) => *p,
            other => panic!("{other:?}"),
        }
    }

    /// R-LIST-4, R-LIST-5: a `lists` answers this machine's lists with
    /// their counts, holder health (gone once deregistered) and open
    /// decisions; one list's tasks in pages of 50, then its decisions.
    #[test]
    fn ld02_lists_answers_the_machines_lists_and_a_page_of_tasks() {
        let home = std::env::temp_dir().join(format!("gruntas-ld02-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let c = config(&home);
        let dir = c.socket.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Registry::default();
        r.apply(&Activity::Register(Registration {
            session_id: "live".into(),
            harness: PluginHarness::Claude,
            harness_pid: None,
            config_home: None,
            cwd: None,
            repository: None,
            transcript_path: None,
            attendance: None,
        }));
        r.save(&dir).unwrap();
        let now = jiff::Timestamp::now();
        let tasks: Vec<NewTask> = (0..60)
            .map(|i| NewTask {
                id: format!("t{i}"),
                title: format!("task {i}"),
                ..NewTask::default()
            })
            .collect();
        Store::update(&dir, now, |store| {
            store.put(
                PROJECT,
                "big",
                Claim {
                    title: "Big".into(),
                    tasks,
                    holder: "live".into(),
                    ..Claim::default()
                },
                now,
            )?;
            store.put(
                PROJECT,
                "orphan",
                Claim {
                    title: "Orphan".into(),
                    holder: "gone".into(),
                    ..Claim::default()
                },
                now,
            )?;
            let ask = NewDecision {
                key: "q".into(),
                question: "Which?".into(),
                options: vec!["x".into(), "y".into()],
                blocks: vec!["t0".into()],
                ..NewDecision::default()
            };
            store
                .ask(PROJECT, "big", ask, "live", now, || {
                    "0190f3c2-0000-4000-8000-0000000000d1".into()
                })
                .map(|_| ())
        })
        .unwrap()
        .unwrap();

        let all = page(&c, ListsQuery::default());
        assert_eq!(all.lists.len(), 2);
        let (big, orphan) = (&all.lists[0], &all.lists[1]);
        assert_eq!(
            (
                big.counts.total,
                big.counts.blocked,
                big.open_decisions,
                big.state
            ),
            (60, 1, 1, ListState::Waiting)
        );
        assert_eq!(big.holder.health, Some(Health::Serving));
        assert_eq!(
            (orphan.holder.health, orphan.state),
            (Some(Health::NotServing), ListState::Working),
            "gone, its state unchanged"
        );
        assert!(all.tasks.is_none() && all.next.is_none());
        assert_eq!(all.decisions.len(), 1);

        let first = page(
            &c,
            ListsQuery {
                key: Some("big".into()),
                ..ListsQuery::default()
            },
        );
        let t = first.tasks.as_ref().unwrap();
        assert_eq!((t.from, t.total, t.tasks.len()), (0, 60, TASKS_PAGE));
        assert_eq!(
            (first.next.as_deref(), first.decisions.len()),
            (Some("t50"), 0)
        );
        let rest = page(
            &c,
            ListsQuery {
                key: Some("big".into()),
                page: first.next.clone(),
                ..ListsQuery::default()
            },
        );
        let t = rest.tasks.as_ref().unwrap();
        assert_eq!(
            (t.from, t.tasks.len(), t.tasks[0].id.as_str()),
            (50, 10, "t50")
        );
        assert!(rest.lists.is_empty() && rest.next.is_none());
        assert_eq!(rest.decisions.len(), 1);

        let only = page(
            &c,
            ListsQuery {
                project: Some("github.com/acme/other".into()),
                ..ListsQuery::default()
            },
        );
        assert!(only.lists.is_empty() && only.decisions.is_empty());
        let HostAnswer::Refused { code, .. } = lists(
            &c,
            &ListsQuery {
                key: Some("nope".into()),
                ..ListsQuery::default()
            },
        ) else {
            panic!("an unknown list")
        };
        assert_eq!(code, "unknown_list");
        let HostAnswer::Refused { code, .. } = lists(
            &c,
            &ListsQuery {
                page: Some("zz".into()),
                ..ListsQuery::default()
            },
        ) else {
            panic!("a bad page")
        };
        assert_eq!(code, "bad_arguments");
        let _ = std::fs::remove_dir_all(&home);
    }
}
