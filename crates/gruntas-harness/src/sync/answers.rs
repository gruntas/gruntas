//! Answers as signed intents, and the holder's rulings on them (central
//! state D11–D15, D19; R-CST-11 to R-CST-15).
//!
//! **Answering** (`send`) writes a write-once answer intent to the store
//! (`store::intent`), binding the decision as the answerer read it: no
//! machine is asked anything, so the holder's machine may be asleep. The
//! answer then reads, everywhere alike (`status`, the fold's `Progress`):
//! `Sent`, `Queued for <machine>`, then `Accepted by <machine>` or
//! `Refused by <machine>: <reason>` — only those last two are the holder's
//! own word, signed into the list record. A queued intent can be retracted
//! by the device that sent it (`retract`), honoured if the holder sees it
//! before ruling.
//!
//! **Ruling** (`rule`) is the daemon's that hosts the holder session (D13,
//! D16): for each list it holds with an open decision, it judges each
//! agent's intent not yet ruled on with today's `decide` judgement
//! (`sync::lists::permitted`: this machine's `decide` and `steer` settings,
//! the holder's parent from the list, and never the asker or a session it
//! started, by this machine's start records or the intent's ancestry), the
//! first accepted winning; and writes a refusal for every intent the fold
//! refuses on its own (expired, a changed question, an approval that does
//! not verify, free text without the fresh passkey). A person's intent
//! needs no ruling (D12): what makes it a person's is the fold's — an
//! approval key this machine pinned signed it, or this very machine sent it
//! (`gruntas decide` on its own terminal); any other device's "person" is
//! an agent's. The rulings are one list write; then the feed is read again
//! (a second round), so a person's answer in flight wins, and the answer
//! that stands is applied: put into the decision for the holder session,
//! with an `applied` ruling, in one more write. From then on every other
//! answer reads `already_applied`. With the registry unreachable nothing is
//! ruled: the intents wait in the store.

use crate::daemon::lists::Store;
use crate::steer;
use gruntas_client::e2e::{self, DeviceId, SigningKey, SigningPublic};
use gruntas_client::lists::{self, Answerer, Choice, Decision, DecisionState, Refusal};
use gruntas_client::protocol::{Attendance, Origin, OriginKind};
use gruntas_client::store::Kind;
use gruntas_client::store::fold::{self, By, Folded, Progress, Reason, Ruling, Verdict};
use gruntas_client::store::intent::{
    self, Answer, AnswerIntent, Answered, IntentOrigin, PersonKey,
};
use std::path::Path;

use super::shared_lists::{Held, Shared};
use std::sync::Arc;

/// The handles on the shared projects this process writes to
/// (`project_share::scopes`): a list there is the person's too, in the
/// project's store (projects D28), and its answers are in the person's.
pub fn projects() -> Vec<Arc<Shared>> {
    super::project_share::scopes()
        .iter()
        .map(|s| s.lists.clone())
        .collect()
}

/// Every list of this person's the store holds: in their own store, and
/// their own in each shared project's (`projects`, another reader's being
/// theirs to answer).
fn held_lists(shared: &Shared, projects: &[Arc<Shared>]) -> Result<Vec<Held>, String> {
    let mut out = shared.lists(None)?;
    for p in projects {
        match p.lists(None) {
            Ok(more) => out.extend(more.into_iter().filter(|h| p.own(h))),
            Err(why) => eprintln!("gruntas: a shared project's lists could not be read ({why})"),
        }
    }
    Ok(out)
}

/// An answer about to be sent: the decision, the choice, and who gives it.
/// The most refusals of one decision's answers a list record keeps.
pub const MOST_REFUSED: usize = 32;

pub struct Answering {
    pub decision: String,
    pub choice: Choice,
    pub origin: IntentOrigin,
    /// That the person passed the passkey or Face ID for it (D15): a remote
    /// surface's, with its approval key.
    pub verified: bool,
}

/// Where an answer stands, as the CLI and the MCP tools say it (D19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The answer id, hex.
    pub answer: String,
    pub decision: Decision,
    pub progress: Progress,
    /// The holder's machine by name: the one whose head names the holder
    /// session, else the one that wrote the list last.
    pub machine: Option<String>,
    /// Whether a head names the holder session there, and is fresh (D8):
    /// none when no head names it.
    pub online: Option<bool>,
    /// The machine whose ruling the progress names, by name.
    pub ruled_by: Option<String>,
}

impl Status {
    /// The answer's state in a line (the spec's Screens).
    pub fn line(&self) -> String {
        let name = |by: &str| self.ruled_by.clone().unwrap_or_else(|| lists::clean(by));
        let machine = self
            .machine
            .clone()
            .unwrap_or_else(|| "the holder's machine".into());
        match &self.progress {
            Progress::Sent => "Sent".into(),
            Progress::Queued if self.online == Some(false) => {
                format!("Queued for {machine} (offline: applied when it is back)")
            }
            Progress::Queued => format!("Queued for {machine}"),
            Progress::Accepted { by, .. } => format!("Accepted by {}", name(by)),
            Progress::Refused {
                by: Some(by),
                reason,
                ..
            } => format!("Refused by {}: {}", name(by), lists::clean(reason)),
            Progress::Refused {
                by: None, reason, ..
            } => format!("Refused: {}", lists::clean(reason)),
            Progress::Replaced => "Replaced by another answer".into(),
            Progress::Retracted => "Retracted".into(),
        }
    }
}

/// The decision `decision` in the store, with the list record holding it.
pub fn find(shared: &Shared, decision: &str) -> Result<Option<(Held, Decision)>, String> {
    find_in(shared, &projects(), decision)
}

/// `find`, in the person's store and the shared projects' `projects`.
pub fn find_in(
    shared: &Shared,
    projects: &[Arc<Shared>],
    decision: &str,
) -> Result<Option<(Held, Decision)>, String> {
    Ok(held_lists(shared, projects)?.into_iter().find_map(|h| {
        let d = h
            .record
            .decisions
            .iter()
            .find(|d| d.id == decision)?
            .clone();
        Some((h, d))
    }))
}

/// `a` written to the store as this device's answer intent, made at `now`
/// (D11): approved by `approver` when it is a remote surface's person's
/// answer. Refused before anything is written when the store does not hold
/// the decision, it was applied or withdrawn already, or the choice is not
/// one it takes. Err when the store is not reached.
pub fn send(
    shared: &Shared,
    a: &Answering,
    approver: Option<&SigningKey>,
    now: jiff::Timestamp,
) -> Result<Result<Status, Refusal>, String> {
    send_in(shared, &projects(), a, approver, now)
}

/// `send`, the decision found in the person's store or a shared project's
/// (`projects`): the intent goes to the person's own store either way.
pub fn send_in(
    shared: &Shared,
    projects: &[Arc<Shared>],
    a: &Answering,
    approver: Option<&SigningKey>,
    now: jiff::Timestamp,
) -> Result<Result<Status, Refusal>, String> {
    let Some((held, d)) = find_in(shared, projects, &a.decision)? else {
        return Ok(Err(Refusal::UnknownDecision(lists::clean(&a.decision))));
    };
    if let Some(r) = closed(&d, a.origin.kind) {
        return Ok(Err(r));
    }
    // A permission prompt is answered live, never through the store (D2).
    if d.permission.is_some() {
        return Ok(Err(Refusal::PersonOnly));
    }
    let choice = match a.choice.cleaned(&d.options) {
        Ok(c) => c,
        Err(r) => return Ok(Err(r)),
    };
    let mut origin = a.origin.clone();
    origin.ancestry.truncate(intent::MAX_ANCESTRY);
    let answer = e2e::hex(&intent::answer_id());
    let intent = AnswerIntent {
        format: intent::INTENT_V1,
        user: shared.person().to_string(),
        list: held.id.to_string(),
        decision: d.id.clone(),
        question: e2e::hex(&intent::question_hash(&d)),
        choice,
        device: shared.device().to_string(),
        origin,
        basis: None,
        generation: shared.chain().generation(),
        answer: answer.clone(),
        created_at: now.to_string(),
        not_after: (now + jiff::SignedDuration::from_secs(intent::INTENT_SECONDS)).to_string(),
        verified: a.verified,
    };
    let (id, sealed) = intent::seal_intent(&intent, approver, shared.ids(), &shared.writer())
        .map_err(|r| r.to_string())?;
    shared.put_once(Kind::Answer, &id, &sealed.bytes)?;
    Ok(status_in(shared, projects, &answer, now)?
        .ok_or_else(|| Refusal::UnknownDecision(lists::clean(&a.decision))))
}

/// The refusal an answer to `d` meets before it is sent: applied (or
/// answered before the store) already — `already_applied` for a person
/// (D12), `already_answered` for an agent, as today — or withdrawn.
fn closed(d: &Decision, kind: OriginKind) -> Option<Refusal> {
    match (d.state, &d.answer) {
        (DecisionState::Answered | DecisionState::Applied, Some(won))
            if kind == OriginKind::Person =>
        {
            Some(Refusal::AlreadyApplied {
                answer: won.choice.clone(),
            })
        }
        (DecisionState::Answered | DecisionState::Applied, Some(won)) => {
            Some(Refusal::AlreadyAnswered {
                answer: won.choice.clone(),
            })
        }
        (DecisionState::Open, _) => None,
        (state, _) => Some(Refusal::Closed {
            state,
            asked_again: d.asked_again.clone(),
        }),
    }
}

/// The retraction of this device's intent `answer` (R-CST-15), while the
/// holder has not ruled on it or applied it. Err when the store is not
/// reached.
pub fn retract(
    shared: &Shared,
    answer: &str,
    now: jiff::Timestamp,
) -> Result<Result<Status, Refusal>, String> {
    let projects = projects();
    let Some((held, intent, signer)) = intent_of(shared, &projects, answer)? else {
        return Ok(Err(Refusal::Invalid(format!(
            "no answer {} in the store",
            lists::clean(answer)
        ))));
    };
    if signer != shared.device() {
        return Ok(Err(Refusal::NotPermitted {
            why: "an answer is retracted only by the device that sent it".into(),
        }));
    }
    if let Some(r) = held.record.rulings.iter().find(|r| r.answer == answer) {
        let what = if r.verdict == Verdict::Applied {
            "applied"
        } else {
            "ruled on"
        };
        return Ok(Err(Refusal::Invalid(format!(
            "the holder's machine has {what} this answer already, so it can no longer be retracted"
        ))));
    }
    let (id, sealed) = intent::seal_retraction(
        answer,
        &intent.decision,
        &now.to_string(),
        shared.ids(),
        &shared.writer(),
    )
    .map_err(|r| r.to_string())?;
    shared.put_once(Kind::Retraction, &id, &sealed.bytes)?;
    Ok(status_in(shared, &projects, answer, now)?
        .ok_or_else(|| Refusal::Invalid("the retracted answer is no longer in the store".into())))
}

/// The intent `answer` in the store, with its list record and its signer.
fn intent_of(
    shared: &Shared,
    projects: &[Arc<Shared>],
    answer: &str,
) -> Result<Option<(Held, AnswerIntent, DeviceId)>, String> {
    for held in held_lists(shared, projects)? {
        for a in shared.answers(&held.id)? {
            if let Answer::Intent { intent, .. } = a.what
                && intent.answer == answer
            {
                return Ok(Some((held, *intent, a.signer)));
            }
        }
    }
    Ok(None)
}

/// Where the answer `answer` stands, as this device reads the store `now`
/// (D19); none when its intent is not in the store. Only the holder's
/// machine decides whose an answer is (`rule`): a reader shows a browser's
/// approved answer as a person's until the holder's ruling says otherwise,
/// and takes no key on that account.
pub fn status(
    shared: &Shared,
    answer: &str,
    now: jiff::Timestamp,
) -> Result<Option<Status>, String> {
    status_in(shared, &projects(), answer, now)
}

/// `status`, the list read in the person's store or a shared project's.
pub fn status_in(
    shared: &Shared,
    projects: &[Arc<Shared>],
    answer: &str,
    now: jiff::Timestamp,
) -> Result<Option<Status>, String> {
    let Some((held, intent, _)) = intent_of(shared, projects, answer)? else {
        return Ok(None);
    };
    let Some(d) = held
        .record
        .decisions
        .iter()
        .find(|d| d.id == intent.decision)
        .cloned()
    else {
        return Ok(None);
    };
    let host = shared.host_of(&held.record.list.holder.session, now)?;
    let holder = host.map_or(held.signer, |(d, _)| d);
    let answers = shared.answers(&held.id)?;
    let keys = person_keys(shared.chain(), None, &answers);
    let cx = fold::Context {
        list: &held.id,
        holder_device: Some(holder),
        approval_keys: &keys,
        now,
    };
    let folded = fold::fold(&held.record, &answers, &cx);
    let Some(f) = folded.iter().find(|f| f.decision == d.id) else {
        return Ok(None);
    };
    let name = |id: &str| {
        shared
            .chain()
            .devices()
            .iter()
            .find(|x| x.id().to_string() == id)
            .map(|x| lists::clean(&x.name))
    };
    let progress = fold::progress(&held.record, f, answer);
    let ruled_by = match &progress {
        Progress::Accepted { by, .. } | Progress::Refused { by: Some(by), .. } => name(by),
        _ => None,
    };
    Ok(Some(Status {
        answer: answer.to_string(),
        progress,
        decision: d,
        machine: name(&holder.to_string()),
        online: host.map(|(_, fresh)| fresh),
        ruled_by,
    }))
}

/// `st` once the holder's machine ruled on it and, when it accepted,
/// applied it, waiting up to `most` while it is queued, sent or accepted
/// but not yet applied, and that machine is not known to be offline (a
/// machine online rules within a second or two of its feed carrying the
/// answer, and applies an accepted one in its next round, so who answered
/// is there to say); as it stands then.
pub fn settle(shared: &Shared, st: Status, most: std::time::Duration) -> Status {
    let until = std::time::Instant::now() + most;
    let mut st = st;
    while matches!(
        st.progress,
        Progress::Queued | Progress::Sent | Progress::Accepted { applied: false, .. }
    ) && st.online != Some(false)
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(250));
        match status(shared, &st.answer, jiff::Timestamp::now()) {
            Ok(Some(again)) => st = again,
            _ => break,
        }
    }
    st
}

/// The code a holder's refusal is said under: `already_answered` when an
/// earlier answer won, `not_permitted` for today's judgement, else the
/// fold's own (`expired`, `step_up_required`, …).
pub fn refusal_code(p: &Progress) -> Option<&'static str> {
    let Progress::Refused { code, reason, .. } = p else {
        return None;
    };
    Some(match code.as_str() {
        "refused" if reason.contains("already answered") => "already_answered",
        "refused" => "not_permitted",
        "question_changed" => "question_changed",
        "expired" => "expired",
        "approval_invalid" => "approval_invalid",
        "step_up_required" => "step_up_required",
        "retracted" => "retracted",
        "already_applied" => "already_applied",
        "closed" => "decision_closed",
        _ => "invalid",
    })
}

/// The approval keys a machine takes (D12): each intent's approval key
/// that `pins` (this machine's `approvalPins`, pinned on a terminal) names
/// for the browser device on the list that sent it — a key nobody pinned
/// proves nothing to the holder. `None`, for a reader's display only: any
/// browser on the list's key.
pub fn person_keys(
    chain: &gruntas_client::device_chain::Chain,
    pins: Option<&[gruntas_client::approval::Pin]>,
    answers: &[Answered],
) -> Vec<PersonKey> {
    let mut out = Vec::new();
    for a in answers {
        let Answer::Intent {
            approval: Some(approval),
            ..
        } = &a.what
        else {
            continue;
        };
        let Some(key) = e2e::unhex(&approval.key).and_then(|k| <[u8; 32]>::try_from(k).ok()) else {
            continue;
        };
        let browser = chain
            .devices()
            .iter()
            .any(|d| d.id() == a.signer && d.kind == gruntas_client::device_chain::Kind::Browser);
        let pinned = pins.is_none_or(|pins| {
            pins.iter().any(|p| {
                p.device.eq_ignore_ascii_case(&a.signer.to_string())
                    && p.fingerprint
                        .eq_ignore_ascii_case(&gruntas_client::approval::fingerprint(&key))
            })
        });
        let k = PersonKey {
            device: a.signer,
            key: SigningPublic(key),
        };
        if browser && pinned && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// What the holder's daemon rules with: its daemon and session
/// directories, and which sessions it hosts.
pub struct Holder<'a> {
    pub dir: &'a Path,
    pub sessions: &'a Path,
    /// Whether this daemon has the session registered now.
    pub here: &'a dyn Fn(&str) -> bool,
    /// Whether this daemon hosted the session: its tasks keep it.
    pub hosted: &'a dyn Fn(&str) -> bool,
}

/// One pass of the holder's daemon over the store (the module's
/// Ruling): rulings written, then what stands applied. The decisions
/// applied, by id.
pub fn rule(h: &Holder<'_>, shared: &Shared, now: jiff::Timestamp) -> Result<Vec<String>, String> {
    rule_in(h, shared, &projects(), now)
}

/// `rule`, over the person's own store and their lists in each shared
/// project's (`scoped`, projects D28): a list there is ruled on through
/// its project's handle, its answers read from the person's store.
pub fn rule_in(
    h: &Holder<'_>,
    shared: &Shared,
    scoped: &[Arc<Shared>],
    now: jiff::Timestamp,
) -> Result<Vec<String>, String> {
    let open = |held: &Held| {
        held.record
            .decisions
            .iter()
            .any(|d| d.state == DecisionState::Open)
    };
    let mut held = shared.lists(None)?;
    // Each project with an open decision, with the handle its lists are
    // written through: the person's own (None), or a shared project's.
    let mut projects: Vec<(String, Option<Arc<Shared>>)> = held
        .iter()
        .filter(|l| open(l))
        .map(|l| (l.record.list.project.clone(), None))
        .collect();
    projects.sort_by(|a, b| a.0.cmp(&b.0));
    projects.dedup_by(|a, b| a.0 == b.0);
    for p in scoped {
        let mine: Vec<Held> = match p.lists(None) {
            Ok(all) => all.into_iter().filter(|l| p.own(l)).collect(),
            Err(why) => {
                eprintln!("gruntas: a shared project's lists could not be read ({why})");
                continue;
            }
        };
        let mut names: Vec<String> = mine
            .iter()
            .filter(|l| open(l))
            .map(|l| l.record.list.project.clone())
            .collect();
        names.sort();
        names.dedup();
        projects.extend(names.into_iter().map(|n| (n, Some(p.clone()))));
        held.extend(mine);
    }
    // A config that does not read pins nothing, and proves nothing either
    // way: no approval is refused on it.
    let pins = super::remote::pins_read(h.sessions);
    let (mut applied, mut failed) = (Vec::new(), Vec::new());
    'projects: for (project, handle) in projects {
        // Rulings, then the feed read again before applying (D13).
        for apply in [false, true] {
            let mut done = Vec::new();
            // A list in the person's own store is ruled on there, its
            // project shared or not (one kept personal, `FOREIGN`).
            let scope = |_: &str| handle.clone();
            let changed = super::shared_lists::update_in(
                h.dir,
                now,
                Some(shared),
                Some(&project),
                scope,
                |s, round| {
                    done.clear();
                    // A ruling or an apply that does not reach the store is not
                    // kept here either: the next pass tries again.
                    round.require_store();
                    if !round.reached() {
                        return Err(Refusal::Invalid(
                            "the store's lists could not be read".into(),
                        ));
                    }
                    for held in round_lists(s, round, &project) {
                        if !holds(h, shared, &held, now) {
                            continue;
                        }
                        let answers = shared.answers(&held.id).map_err(Refusal::Invalid)?;
                        if answers.is_empty() {
                            continue;
                        }
                        let keys = person_keys(
                            shared.chain(),
                            Some(pins.as_deref().unwrap_or_default()),
                            &answers,
                        );
                        let cx = fold::Context {
                            list: &held.id,
                            holder_device: Some(shared.device()),
                            approval_keys: &keys,
                            now,
                        };
                        let folded = fold::fold(&held.record, &answers, &cx);
                        let key = held.record.list.key.clone();
                        for f in &folded {
                            let Some(d) = s
                                .decision(&f.decision)
                                .filter(|d| {
                                    d.state == DecisionState::Open && d.permission.is_none()
                                })
                                .cloned()
                            else {
                                continue;
                            };
                            if apply {
                                done.extend(take(s, round, &key, &d, f, &answers, shared, now));
                            } else {
                                judge(
                                    s,
                                    round,
                                    &key,
                                    &d,
                                    f,
                                    &held,
                                    &answers,
                                    shared,
                                    h.sessions,
                                    pins.is_some(),
                                    now,
                                );
                            }
                        }
                    }
                    Ok(())
                },
            );
            // One project's failure holds back none of the others'.
            match changed {
                Ok(Ok(())) => {}
                Ok(Err(r)) => {
                    failed.push(format!("{}: {r}", lists::clean(&project)));
                    continue 'projects;
                }
                Err(e) => {
                    failed.push(format!(
                        "{}: this machine's lists could not be read or written: {e}",
                        lists::clean(&project)
                    ));
                    continue 'projects;
                }
            }
            // Told only once the store took it.
            for (holder, d, origin) in done {
                // A grouping proposal a person said yes to is the daemon's to
                // apply (projects D17), never the agent's.
                // So is a change to the machine names an agent asked for
                // (the machine names spec, D10).
                if super::suggestions::apply_proposal(h.dir, &d, now)
                    || super::renames::answered(h.dir, h.sessions, &d, now)
                    || super::task_trust::answered(h.dir, &d, now)
                {
                    applied.push(d.id);
                    continue;
                }
                super::lists::nudge(h.dir, h.sessions, &holder, &d, &origin);
                applied.push(d.id);
            }
        }
    }
    sweep(h, shared, &held, now);
    match failed.is_empty() {
        true => Ok(applied),
        false => Err(failed.join("; ")),
    }
}

/// Whether this daemon is the one to rule on `held`'s answers (D13, D16),
/// and the holder's machine a person's terminal answer counts on (D12):
/// this daemon when it has the holder registered; else the device whose
/// newest head names the holder session, fresh or stale — so an old host
/// never rules after a handoff while the new one sleeps; with no head
/// naming it, a holder this daemon hosted, or a list it wrote last.
pub fn holds(h: &Holder<'_>, shared: &Shared, held: &Held, now: jiff::Timestamp) -> bool {
    let holder = &held.record.list.holder.session;
    if (h.here)(holder) {
        return true;
    }
    match shared.host_of(holder, now) {
        Ok(Some((device, _))) => device == shared.device(),
        Ok(None) => (h.hosted)(holder) || held.signer == shared.device(),
        Err(_) => false,
    }
}

/// The answer records of decisions no longer open to them — applied by
/// the holder session or withdrawn, or gone from the list — removed from
/// the store by the daemon that rules on the list (D11: tombstoned when
/// their decision closes). Best effort: the next pass tries again.
fn sweep(h: &Holder<'_>, shared: &Shared, held: &[Held], now: jiff::Timestamp) {
    for list in held {
        // Only a decision this list record holds, closed: one it does not
        // hold yet may have been asked since it was read.
        let closed = |decision: &str| {
            list.record
                .decisions
                .iter()
                .find(|d| d.id == decision)
                .is_some_and(|d| {
                    matches!(d.state, DecisionState::Applied | DecisionState::Withdrawn)
                })
        };
        if !list.record.decisions.iter().any(|d| closed(&d.id)) || !holds(h, shared, list, now) {
            continue;
        }
        let Ok(answers) = shared.answers(&list.id) else {
            continue;
        };
        let mine: std::collections::HashSet<&str> = list
            .record
            .decisions
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        for a in &answers {
            let decision = match &a.what {
                Answer::Intent { intent, .. } => intent.decision.as_str(),
                // A retraction of another list's decision is that list's.
                Answer::Retraction { decision, .. } if mine.contains(decision.as_str()) => {
                    decision.as_str()
                }
                Answer::Retraction { .. } => continue,
            };
            if closed(decision)
                && let Err(why) = shared.remove_once(&a.id)
            {
                eprintln!(
                    "gruntas: an answer to a closed decision stays in the store for now ({why})"
                );
            }
        }
    }
}

/// The project's list records the round read, as `lists.json` now holds
/// them adopted (their decisions this machine's copy of the store's).
fn round_lists(s: &Store, round: &super::shared_lists::Round<'_>, project: &str) -> Vec<Held> {
    s.lists()
        .iter()
        .filter(|l| l.project == project)
        .filter_map(|l| round.held(&l.key).cloned())
        .collect()
}

/// The holder's rulings on `d` (D13): each agent's intent not yet ruled on,
/// judged as today, the first accepted winning; and a refusal, with its
/// reason, for each the fold refuses on its own while the decision is open.
#[allow(clippy::too_many_arguments)]
fn judge(
    s: &Store,
    round: &super::shared_lists::Round<'_>,
    key: &str,
    d: &Decision,
    f: &Folded,
    held: &Held,
    answers: &[Answered],
    shared: &Shared,
    sessions: &Path,
    pins_read: bool,
    now: jiff::Timestamp,
) {
    // Ruled: by this machine, or accepted or applied by any. Another's
    // refusal (an old host's) is not this machine's word.
    let me = shared.device().to_string();
    let ruled = |answer: &str| {
        held.record.rulings.iter().any(|r| {
            r.answer == answer && (r.by == me || !matches!(r.verdict, Verdict::Refused { .. }))
        })
    };
    let ruling = |answer: &str, verdict: Verdict| Ruling {
        answer: answer.to_string(),
        decision: d.id.clone(),
        verdict,
        by: shared.device().to_string(),
        at: now.to_string(),
    };
    // At most `MOST_REFUSED` refusals a decision kept in the list record, so
    // answers sent over and over cannot push it past the store's cap; the
    // rest read as the fold says, unruled.
    let mut room = MOST_REFUSED.saturating_sub(
        held.record
            .rulings
            .iter()
            .filter(|r| r.decision == d.id && matches!(r.verdict, Verdict::Refused { .. }))
            .count(),
    );
    let mut refuse = |answer: &str, reason: String| {
        if room > 0 {
            room -= 1;
            round.rule(key, ruling(answer, Verdict::Refused { reason }));
        }
    };
    for (answer, reason) in &f.ignored {
        // Never on a moment's word: `invalid` hangs on this machine's clock
        // now, `approval_invalid` on a config that read.
        let own = matches!(
            reason,
            Reason::QuestionChanged | Reason::Expired | Reason::StepUpRequired
        ) || (*reason == Reason::ApprovalInvalid && pins_read);
        if own && !ruled(answer) {
            refuse(answer, reason.to_string());
        }
    }
    let mut accepted =
        held.record.rulings.iter().any(|r| {
            r.decision == d.id && matches!(r.verdict, Verdict::Accepted | Verdict::Applied)
        });
    // In the order they were made, by their signed time.
    let mut queued: Vec<&AnswerIntent> = f
        .queued
        .iter()
        .filter_map(|a| intent_in(answers, a))
        .collect();
    queued.sort_by(|a, b| {
        (a.created_at.parse::<jiff::Timestamp>().ok(), &a.answer)
            .cmp(&(b.created_at.parse().ok(), &b.answer))
    });
    for i in queued {
        let first = held
            .record
            .rulings
            .iter()
            .chain(round.ruled().iter())
            .find(|r| {
                r.decision == d.id && matches!(r.verdict, Verdict::Accepted | Verdict::Applied)
            })
            .and_then(|r| intent_in(answers, &r.answer));
        let refused = if let Some(won) = first.filter(|_| accepted) {
            Some(
                Refusal::AlreadyAnswered {
                    answer: won.choice.clone(),
                }
                .to_string(),
            )
        } else {
            super::lists::permitted(
                s,
                d,
                &origin(&i.origin, OriginKind::Agent),
                &i.origin.ancestry,
                &i.choice,
                sessions,
            )
            .err()
            .map(|r| r.to_string())
        };
        match refused {
            Some(reason) => refuse(&i.answer, reason),
            None => {
                accepted = true;
                round.rule(key, ruling(&i.answer, Verdict::Accepted));
            }
        }
    }
}

/// The answer standing on `d` applied (D12, D13): put into the decision
/// for the holder session, an `applied` ruling naming it and a `replaced`
/// one each answer it stood over. Whom to nudge of it once the store took
/// it: the holder session, the decision, the answer's origin.
#[allow(clippy::too_many_arguments)]
fn take(
    s: &mut Store,
    round: &super::shared_lists::Round<'_>,
    key: &str,
    d: &Decision,
    f: &Folded,
    answers: &[Answered],
    shared: &Shared,
    now: jiff::Timestamp,
) -> Option<(String, Decision, Origin)> {
    let e = f.effective.as_ref().filter(|e| !e.applied)?;
    let i = e.answer.as_deref().and_then(|a| intent_in(answers, a))?;
    let o = &i.origin;
    let kind = if e.by == By::Person {
        OriginKind::Person
    } else {
        OriginKind::Agent
    };
    let via = o.via.as_deref().map(lists::clean).filter(|v| !v.is_empty());
    // Never a role on the intent's word: an answer under a rule is the
    // assistant's, which takes its own path (`sync::rules`).
    let by = Answerer {
        role: None,
        user: i.user.clone(),
        device: i.device.clone(),
        kind,
        session: o.session.clone().filter(|_| kind == OriginKind::Agent),
        via,
    };
    if let Err(r) = s.answer(&d.id, &e.choice, by, now) {
        eprintln!(
            "gruntas: the answer standing on decision {} was not applied: {r}",
            lists::clean(&d.id)
        );
        return None;
    }
    let ruling = |answer: &str, verdict| Ruling {
        answer: answer.to_string(),
        decision: d.id.clone(),
        verdict,
        by: shared.device().to_string(),
        at: now.to_string(),
    };
    round.rule(key, ruling(&i.answer, Verdict::Applied));
    // What it stood over stays said so once the decision is closed.
    for r in &f.replaced {
        round.rule(key, ruling(r, Verdict::Replaced));
    }
    let holder = s.list(&d.project, &d.list)?.holder.session.clone();
    Some((holder, s.decision(&d.id)?.clone(), origin(o, kind)))
}

fn intent_in<'a>(answers: &'a [Answered], answer: &str) -> Option<&'a AnswerIntent> {
    answers.iter().find_map(|a| match &a.what {
        Answer::Intent { intent, .. } if intent.answer == answer => Some(&**intent),
        _ => None,
    })
}

/// An intent's origin as today's judgement takes one, as the `kind` the
/// fold counts it (a "person" no approval key or holder's terminal proves
/// is an agent, D12): its attendance the sender's word, as a remote
/// origin's is.
fn origin(o: &IntentOrigin, kind: OriginKind) -> Origin {
    let attendance = Some(if o.attended {
        Attendance::Attended
    } else {
        Attendance::Unattended
    });
    Origin {
        role: None,
        kind,
        session_id: o.session.clone(),
        device: None,
        attendance,
        via: o.via.clone(),
    }
}

/// The origin of an answer from `session` on this machine (an agent's), or
/// from no session (a person's on a terminal, or a script's): its
/// ancestry read from this machine's start records, nearest first, at most
/// `MAX_ANCESTRY` (D11).
pub fn origin_of(
    kind: OriginKind,
    session: Option<&str>,
    attended: bool,
    via: Option<String>,
    sessions: &Path,
) -> IntentOrigin {
    let mut ancestry = Vec::new();
    let mut at = session.map(str::to_string);
    while let Some(s) = at.take() {
        if ancestry.len() >= intent::MAX_ANCESTRY {
            break;
        }
        if let Some(p) = steer::start_of(sessions, &s).and_then(|s| s.parent) {
            ancestry.push(p.clone());
            at = Some(p);
        }
    }
    IntentOrigin {
        kind,
        session: session.map(str::to_string),
        attended,
        via,
        role: None,
        ancestry,
    }
}

/// The answer as a surface says who gave it (the spec's Screens): an
/// agent's marked as one, with its session.
pub fn answered_by(d: &Decision) -> Option<String> {
    let a = d.answer.as_ref()?;
    Some(match (a.by.kind, a.by.session.as_deref()) {
        (OriginKind::Agent, Some(s)) => format!("Answered by an agent ({})", lists::clean(s)),
        (OriginKind::Agent, None) => "Answered by an agent".into(),
        _ => "Answered by you".into(),
    })
}

/// How long after a failed pass the ruler tries again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// The daemon's ruler: a thread that runs `rule` each time `wake` is
/// called — the feed (`sync::feed`) carried answer, retraction or list
/// records, the first poll from 0 carrying every one, so a machine back
/// from sleep rules on what waited — over the store handle the process
/// installed.
pub struct Ruler {
    wake: std::sync::mpsc::SyncSender<()>,
}

impl Ruler {
    /// Starts the thread for the daemon whose directory is `dir`.
    pub fn spawn(dir: std::path::PathBuf, sessions: std::path::PathBuf) -> Option<Ruler> {
        let (wake, rx) = std::sync::mpsc::sync_channel::<()>(1);
        let spawned = std::thread::Builder::new().name("gruntas-ruler".into()).spawn(move || {
            // After a pass that failed, another at `RETRY` even with no
            // record carried: an answer must not wait on an unrelated one.
            let mut retry = false;
            loop {
                match rx.recv_timeout(if retry { RETRY } else { std::time::Duration::from_secs(3600) }) {
                    Ok(()) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) if retry => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                }
                while rx.try_recv().is_ok() {}
                let Some(shared) = super::shared_lists::installed() else {
                    retry = true;
                    continue;
                };
                let here = |s: &str| super::lists::here(&dir, s);
                let hosted = |s: &str| super::lists::hosted(&dir, s);
                let h = Holder { dir: &dir, sessions: &sessions, here: &here, hosted: &hosted };
                retry = match rule(&h, &shared, jiff::Timestamp::now()) {
                    Ok(_) => false,
                    Err(why) => {
                        eprintln!("gruntas: answers to this machine's lists could not be ruled on ({why}); they wait in the store, tried again in a minute");
                        true
                    }
                };
            }
        });
        match spawned {
            Ok(_) => Some(Ruler { wake }),
            Err(e) => {
                eprintln!("gruntas: this machine cannot rule on answers to its lists: {e}");
                None
            }
        }
    }

    /// Another pass, once the one running ends.
    pub fn wake(&self) {
        let _ = self.wake.try_send(());
    }
}
