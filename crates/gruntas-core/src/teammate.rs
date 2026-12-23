//! A teammate's work on a shared machine (the clusters spec, R-CLU-12 –
//! R-CLU-15, D2, D11, D12, D16, D18): the link between a teammate's device
//! and the machine, what the machine holds a teammate's request to before
//! anything starts, who reaches a teammate's session there, and how a
//! machine drops a person whose access ended.
//!
//! **The link** (R-CLU-13). A request and its answer go from one person's
//! device to another person's, end to end between the two devices
//! (`e2e::seal_to_device`): signed by the sending device's key and sealed
//! to the target device's public key, bound to the command's id, the two
//! devices, which way it goes and the workspace. Each side verifies the
//! other through the pinned people list (the person's device-list root)
//! and that person's device list (the device, and its signing key, on it
//! now): `open_request` and `open_answer` take that verified list, never a
//! key the registry names. The registry carries the bytes as it carries a
//! host command, and its word on who sent them admits no one.
//!
//! **The session is the teammate's** (R-CLU-14, D2). A `run` carries a
//! `SessionGrant`: the session id the teammate's device picked, the
//! session key it made, and that key already wrapped under the teammate's
//! user key (`e2e::seal_session_keys`) with the teammate's own session
//! record signature. The machine hosts the session under that id and key,
//! and publishes that wrap: so the transcript opens under the teammate's
//! user key, and never under the owner's, whose devices hold no wrap of
//! it. The key reaches the machine only inside the sealed request.
//!
//! **Admission** (R-CLU-12). `admit` holds a request to every condition,
//! in the spec's order, and refuses with the first that fails — its code
//! and a line naming the machine, the reason, the fix and who can fix it
//! (R-CLU-20) — before a session starts:
//!
//! 1. the teammate is on the machine's pinned, fresh people list, the
//!    registry has not ended their membership, and they share a cluster
//!    with the machine;
//! 2. the request is signed by a device on their verified device list (the
//!    open did that; `admit` holds the list's root to the person's);
//! 3. the machine accepts work, and is not on battery (D11);
//! 4. a shareable instance here serves the task's harness and model (D12);
//! 5. the teammate slot cap has room (D16).
//!
//! **Reach** (R-CLU-14, D11). `reaches`: a teammate reaches only the
//! sessions they started there, and the owner none of them, whatever the
//! machine's `steer` setting says — `steer` governs agents among a
//! person's own sessions, and never crosses people.
//!
//! **Revocation** (R-CLU-15, D18). `Revocations` keeps when each person
//! lost access: removed from the list, from a named cluster, or by the
//! registry's word that their membership ended (dropping access only
//! narrows, so that needs no signature). From then the machine starts no
//! new turn of theirs; a turn already running is stopped once it has not
//! finished `STOP_AFTER` (10 minutes) after the loss, and the machine logs
//! that it did (`stop_line`).
//!
//! Pure code: the shared machine's side is gruntas-harness's
//! `sync::teammates`.

use crate::device_chain::{Chain, Kind};
use crate::e2e::{self, DeviceId, DeviceKey, DevicePublic, SigningKey};
use crate::host_command::{self, HostAnswer, JobRef};
use crate::people_list::PeopleList;
use crate::presence::{AnnouncedInstance, Slots};
use crate::protocol::BudgetLimits;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most sealed bytes a request is: what the registry carries for a
/// host command.
pub const MAX_REQUEST: usize = host_command::MAX_SEALED;
/// The most sealed bytes an answer is.
pub const MAX_ANSWER: usize = host_command::MAX_ANSWER;
/// How long a running turn of a person whose access ended may go on
/// before the machine stops it (R-CLU-15, D18).
pub const STOP_AFTER: u64 = 10 * 60;

/// What a teammate's device asks a shared machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Request {
    /// A task to run once, as a supervisor's `run` (R-ALLOC-3), on any
    /// shareable instance here serving its harness and model.
    Run(Box<TeammateRun>),
    /// Words to a session the teammate started here. Like a run's,
    /// `not_after_ms` is when the sender stops waiting: past it the
    /// machine refuses it, so a request the registry holds back and
    /// delivers again later is never acted on.
    Message {
        session: String,
        text: String,
        not_after_ms: i64,
    },
    /// The current turn of a session the teammate started here, stopped.
    Interrupt { session: String, not_after_ms: i64 },
}

impl Request {
    /// When the sender stops waiting, in milliseconds since the Unix epoch.
    pub fn not_after_ms(&self) -> i64 {
        match self {
            Request::Run(r) => r.not_after_ms,
            Request::Message { not_after_ms, .. } | Request::Interrupt { not_after_ms, .. } => {
                *not_after_ms
            }
        }
    }
}

/// A teammate's task (R-CLU-12).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeammateRun {
    /// The workspace whose people list admits the teammate here.
    pub workspace: String,
    /// The repository, as `presence::normalise_origin` writes it.
    pub origin: String,
    /// The harness the task runs on (an instance's kind: `claude`,
    /// `codex`), and its model. Any shareable instance here serving both
    /// will do: the teammate never names the owner's instance.
    pub harness: String,
    pub model: String,
    /// The working tree, as today's transport artifact sealed under a key
    /// that reaches the machine only here (R-CLU-13).
    pub job: JobRef,
    #[serde(default)]
    pub budget: BudgetLimits,
    /// When the teammate's device stops waiting for the answer, in
    /// milliseconds since the Unix epoch, as a `run`'s.
    pub not_after_ms: i64,
    /// The session, the teammate's (R-CLU-14).
    pub grant: SessionGrant,
}

/// A session made by the teammate's device for the machine to host: its
/// id, its key, and that key wrapped under the teammate's user key with
/// the teammate's session record signature over it.
#[derive(Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionGrant {
    pub session: String,
    /// The session key, 64 hex digits.
    pub key: String,
    /// `e2e::seal_session_keys` under the teammate's user key, in hex.
    pub wrapped: String,
    /// `session_record::sign` over it by the teammate's device, in hex.
    pub signature: String,
}

impl std::fmt::Debug for SessionGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionGrant")
            .field("session", &self.session)
            .field("key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl SessionGrant {
    /// The session key, when it is 64 hex digits.
    pub fn key(&self) -> Option<e2e::SessionKey> {
        let b: [u8; 32] = e2e::unhex(&self.key)?.try_into().ok()?;
        Some(e2e::SessionKey::from_bytes(b))
    }
}

/// Which way a message goes, bound into it so a request is never passed
/// off as an answer.
#[derive(Clone, Copy)]
enum Way {
    Request = 1,
    Answer = 2,
}

/// What a message is bound to: which way it goes, the workspace, the
/// command's id (lower case, as the registry keys it) and the two devices.
fn binding(way: Way, workspace: &str, id: &str, from: &DeviceId, to: &DeviceId) -> Vec<u8> {
    let ws = workspace.as_bytes();
    let len = u32::try_from(ws.len()).unwrap_or(u32::MAX);
    [
        &[way as u8][..],
        &len.to_be_bytes(),
        ws,
        &host_command::binding(id, from, to),
    ]
    .concat()
}

/// `r` from `me`, signed by its key `signing`, sealed to the machine `to`
/// under the command id `id` (a fresh UUID of the sender's).
pub fn seal_request(
    r: &Request,
    workspace: &str,
    id: &str,
    me: &DeviceId,
    signing: &SigningKey,
    to: &DevicePublic,
) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(r).map_err(|e| format!("the request does not encode: {e}"))?;
    let sealed = e2e::seal_to_device(
        signing,
        to,
        &binding(Way::Request, workspace, id, me, &to.id()),
        &json,
    )
    .map_err(|e| e.0)?;
    if sealed.len() > MAX_REQUEST {
        return Err(format!(
            "the request seals to {} bytes, more than the registry carries ({MAX_REQUEST})",
            sealed.len()
        ));
    }
    Ok(sealed)
}

/// A request delivered to `me` under `id`, said to be from `from`, opened
/// and checked against `sender`, the teammate's device list as this
/// machine verified it (its root is the one the people list pins for
/// them): the device must be a machine on it now, and its key must have
/// signed the request. `Err` gets no answer: an answer would go to a
/// device that proved nothing.
pub fn open_request(
    sealed: &[u8],
    workspace: &str,
    id: &str,
    from: &DeviceId,
    me: &DeviceKey,
    sender: &Chain,
) -> Result<Request, String> {
    let json = open(
        sealed,
        MAX_REQUEST,
        &binding(Way::Request, workspace, id, from, &me.id()),
        from,
        me,
        sender,
        "request",
    )?;
    serde_json::from_slice(&json).map_err(|e| {
        format!(
            "the request from {from} does not read: {}",
            e.to_string().escape_debug()
        )
    })
}

/// `a`, the machine `me`'s answer to the request `id` from `to`, signed
/// and sealed to that device.
pub fn seal_answer(
    a: &HostAnswer,
    workspace: &str,
    id: &str,
    me: &DeviceId,
    signing: &SigningKey,
    to: &DevicePublic,
) -> Result<Vec<u8>, String> {
    let a = match a {
        HostAnswer::Refused { code, message } => HostAnswer::refused(
            &cut(code, host_command::MAX_CODE),
            cut(message, host_command::MAX_MESSAGE),
        ),
        other => other.clone(),
    };
    let json = serde_json::to_vec(&a).map_err(|e| format!("the answer does not encode: {e}"))?;
    let sealed = e2e::seal_to_device(
        signing,
        to,
        &binding(Way::Answer, workspace, id, me, &to.id()),
        &json,
    )
    .map_err(|e| e.0)?;
    if sealed.len() > MAX_ANSWER {
        return Err(format!(
            "the answer seals to {} bytes, more than the registry carries ({MAX_ANSWER})",
            sealed.len()
        ));
    }
    Ok(sealed)
}

/// The machine `from`'s answer to `me`'s request `id`, opened and checked
/// against `host`, the machine owner's device list as this device verified
/// it through the people list.
pub fn open_answer(
    sealed: &[u8],
    workspace: &str,
    id: &str,
    from: &DeviceId,
    me: &DeviceKey,
    host: &Chain,
) -> Result<HostAnswer, String> {
    let json = open(
        sealed,
        MAX_ANSWER,
        &binding(Way::Answer, workspace, id, from, &me.id()),
        from,
        me,
        host,
        "answer",
    )?;
    serde_json::from_slice(&json).map_err(|e| {
        format!(
            "the answer from {from} does not read: {}",
            e.to_string().escape_debug()
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn open(
    sealed: &[u8],
    most: usize,
    binding: &[u8],
    from: &DeviceId,
    me: &DeviceKey,
    chain: &Chain,
    what: &str,
) -> Result<Vec<u8>, String> {
    // A machine signs: never a recovery kit, and never a browser, whose
    // key lives on a key origin and signs nothing of this.
    let device = chain.devices().iter().find(|d| d.id() == *from && d.kind == Kind::Device).ok_or_else(|| format!("the {what} is from device {from}, which is not a machine on that person's device list"))?;
    e2e::open_from_device(sealed, me, &device.signing, binding, most).map_err(|e| e.0)
}

fn cut(s: &str, most: usize) -> String {
    if s.len() <= most {
        return s.to_string();
    }
    let mut end = most;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

// ------------------------------------------------------------ admission

/// Why a shared machine refuses a teammate's request (R-CLU-12): each is
/// before a session starts. `code` is what the refusal carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// This machine pins no people list for the workspace.
    NoList,
    /// Its pinned list is more than 7 days old (R-CLU-4).
    ListStale,
    /// The person is not on the list, or the registry says their membership
    /// ended (D18).
    NotOnList,
    /// The person and this machine share no cluster.
    NotInCluster,
    /// The device list that signed is not the one the list pins for them.
    DeviceNotListed,
    NotAccepting,
    OnBattery,
    /// No shareable instance here serves the harness and model.
    NoShareable,
    /// The teammate slot cap is full.
    SlotsFull,
    /// The person's access ended while they had work here: no new turn.
    Revoked,
    /// The request came after its sender stopped waiting for it, or names
    /// another workspace than the one it was sealed under.
    BadRequest,
}

impl Refusal {
    pub const ALL: [Refusal; 11] = [
        Refusal::BadRequest,
        Refusal::NoList,
        Refusal::ListStale,
        Refusal::NotOnList,
        Refusal::NotInCluster,
        Refusal::DeviceNotListed,
        Refusal::NotAccepting,
        Refusal::OnBattery,
        Refusal::NoShareable,
        Refusal::SlotsFull,
        Refusal::Revoked,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Refusal::NoList => "no_people_list",
            Refusal::ListStale => "people_list_stale",
            Refusal::NotOnList => "not_on_people_list",
            Refusal::NotInCluster => "not_in_cluster",
            Refusal::DeviceNotListed => "device_not_listed",
            Refusal::NotAccepting => "not_accepting",
            Refusal::OnBattery => "on_battery",
            Refusal::NoShareable => "no_shareable_instance",
            Refusal::SlotsFull => "teammate_slots_full",
            Refusal::Revoked => "access_ended",
            Refusal::BadRequest => "bad_request",
        }
    }
}

/// A shared machine as `admit` reads it, at one moment.
pub struct Machine<'a> {
    /// What the machine is called, and its owner.
    pub name: &'a str,
    pub owner: &'a str,
    /// The workspace's name, for the lines.
    pub workspace: &'a str,
    /// The people list this machine pins for the request's workspace,
    /// verified to its head; none when it pins none.
    pub list: Option<&'a PeopleList>,
    /// Unix seconds by this machine's clock.
    pub now: u64,
    /// The clusters of that workspace this machine is in, by its own
    /// records (`sync::sharing`), less any the registry says are frozen.
    pub clusters: &'a [String],
    /// Registry user ids whose membership of the workspace ended, by the
    /// registry's word (D18): it only narrows.
    pub ended: &'a [String],
    pub accepting: bool,
    pub on_battery: bool,
    /// The instances here marked shareable and present, as announced.
    pub shareable: &'a [AnnouncedInstance],
    /// The teammate slots, in use and the cap.
    pub slots: Slots,
}

/// Who asks: their device list as this machine verified it, and the
/// registry's user id the delivery named (a hint the list must agree with).
pub struct Asker<'a> {
    pub chain: &'a Chain,
    pub user: &'a str,
}

/// A request admitted: the person, as the list names them, and the
/// shareable instance it runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub root: [u8; 32],
    pub name: String,
    pub instance: String,
}

/// `run` from `who` held to `m`, in R-CLU-12's order: the first condition
/// that fails is the refusal and its line; else the person and the
/// instance it runs on. `revoked` is `Revocations::revoked` for them.
pub fn admit(
    m: &Machine<'_>,
    who: &Asker<'_>,
    run: &TeammateRun,
    revoked: bool,
) -> Result<Admitted, (Refusal, String)> {
    let person = member(m, who)?;
    if revoked {
        return Err((
            Refusal::Revoked,
            format!(
                "{}'s access to {} ended, so it starts no new turn of theirs. An admin of {} can add them again: gruntas workspace invite {}",
                person.name, m.name, m.workspace, person.name
            ),
        ));
    }
    if !m.accepting {
        return Err((
            Refusal::NotAccepting,
            format!(
                "{} isn't taking tasks now. {} can turn it on: gruntas server accept on",
                m.name, m.owner
            ),
        ));
    }
    if m.on_battery {
        return Err((
            Refusal::OnBattery,
            format!(
                "{} is on battery. It takes work again on mains power",
                m.name
            ),
        ));
    }
    let Some(instance) = m
        .shareable
        .iter()
        .find(|i| i.ready && i.kind == run.harness && i.models.contains(&run.model))
    else {
        return Err((
            Refusal::NoShareable,
            format!(
                "{} has no account teammates can use for {} {}. {} can add one: gruntas cluster join default --account <api-key account>",
                m.name, run.harness, run.model, m.owner
            ),
        ));
    };
    if m.slots.in_use >= m.slots.total {
        return Err((
            Refusal::SlotsFull,
            format!(
                "{} has no room for teammates ({} of {} in use). It frees up when a task ends",
                m.name, m.slots.in_use, m.slots.total
            ),
        ));
    }
    Ok(Admitted {
        root: person.root,
        name: person.name,
        instance: instance.name.clone(),
    })
}

/// The person `who` is on `m`'s list, fresh, sharing a cluster with it:
/// R-CLU-12's first two conditions. Steering a session already running
/// (`reaches`) is held to these too, so a person removed reaches nothing.
pub fn member(
    m: &Machine<'_>,
    who: &Asker<'_>,
) -> Result<crate::people_list::Person, (Refusal, String)> {
    let Some(list) = m.list else {
        return Err((
            Refusal::NoList,
            format!(
                "{} has no people list for {}, so it takes only {}'s work. {} can join: gruntas workspace join",
                m.name, m.workspace, m.owner, m.owner
            ),
        ));
    };
    if list.stale(m.now) {
        return Err((
            Refusal::ListStale,
            format!(
                "{} hasn't heard from {}'s people list in 7 days. It's taking only {}'s work until an admin of {} starts any of their machines",
                m.name, m.workspace, m.owner, m.workspace
            ),
        ));
    }
    // By the registry's user id first, only to find whom the request says
    // it is; the root the list pins for them decides.
    let Some(person) = list
        .people()
        .iter()
        .find(|p| p.user == who.user)
        .filter(|_| !m.ended.iter().any(|u| u == who.user))
    else {
        return Err((
            Refusal::NotOnList,
            format!(
                "you aren't on {}'s people list as {} pins it. An admin of {} can add you: gruntas workspace invite <you>",
                m.workspace, m.name, m.workspace
            ),
        ));
    };
    // Never a list older than the one the admin verified when adding them:
    // a registry serving a cut of it would bring back a device removed
    // since (the people list's per-person floor).
    if person.root != who.chain.root() || who.chain.head().seq < person.device_seq {
        return Err((
            Refusal::DeviceNotListed,
            format!(
                "the request was signed on a machine list that isn't the one {}'s people list pins for {}. Start it from one of your machines, or join again: gruntas workspace join",
                m.workspace, person.name
            ),
        ));
    }
    if !m.clusters.iter().any(|c| list.in_cluster(&person.root, c)) {
        return Err((
            Refusal::NotInCluster,
            format!(
                "{} isn't in a cluster you're in. See yours: gruntas cluster",
                m.name
            ),
        ));
    }
    Ok(person.clone())
}

// ---------------------------------------------------------------- reach

/// Who asks to reach a session on a shared machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reacher<'a> {
    /// One of the machine owner's own devices.
    Owner,
    /// A teammate, by their device list's root.
    Teammate(&'a [u8; 32]),
}

/// Whether `who` reaches a session whose starter is `teammate` (none for
/// one of the owner's own), whatever `steer` says (R-CLU-14, D11): a
/// teammate their own sessions and nobody else's; the owner their own and
/// no teammate's.
pub fn reaches(who: Reacher<'_>, teammate: Option<&[u8; 32]>) -> bool {
    match (who, teammate) {
        (Reacher::Owner, None) => true,
        (Reacher::Teammate(me), Some(starter)) => me == starter,
        _ => false,
    }
}

// ----------------------------------------------------------- revocation

/// A teammate's turn running on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub session: String,
    pub teammate: [u8; 32],
    pub name: String,
}

/// When each person whose work this machine holds lost access (R-CLU-15),
/// by device list root, in Unix seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revocations(BTreeMap<[u8; 32], u64>);

impl Revocations {
    /// Each person in `held` looked at again at `now`, against `m` (its
    /// list, its clusters, the registry's ended memberships): one who no
    /// longer passes `member` is revoked from the first time it is seen,
    /// and one who passes again (re-added) is not. A stale list is a loss
    /// for everyone it held: a registry that withholds a removal delays it
    /// by the staleness window at most (D8). A list not read at all (none
    /// pinned, one that did not verify, a registry that didn't answer) is a
    /// loss too: otherwise a registry that withheld a removal and then
    /// stopped serving a list that verifies would keep a running turn going
    /// past the window. A list that verifies again with them on it restores
    /// access, as a re-add does.
    pub fn observe(&mut self, m: &Machine<'_>, held: &[([u8; 32], String)]) {
        let Some(list) = m.list else {
            for (root, _) in held {
                self.0.entry(*root).or_insert(m.now);
            }
            return;
        };
        let fresh = !list.stale(m.now);
        for (root, user) in held {
            let still = fresh
                && list.person(root).is_some_and(|p| p.user == *user)
                && !m.ended.iter().any(|u| u == user)
                && m.clusters.iter().any(|c| list.in_cluster(root, c));
            if still {
                self.0.remove(root);
            } else {
                self.0.entry(*root).or_insert(m.now);
            }
        }
    }

    /// Since when `root` has had no access here, if it has not.
    pub fn since(&self, root: &[u8; 32]) -> Option<u64> {
        self.0.get(root).copied()
    }

    pub fn revoked(&self, root: &[u8; 32]) -> bool {
        self.0.contains_key(root)
    }

    /// Each person's loss, by root: what a machine keeps across restarts,
    /// so a restart never gives a revoked turn a fresh 10 minutes.
    pub fn entries(&self) -> impl Iterator<Item = (&[u8; 32], u64)> {
        self.0.iter().map(|(r, at)| (r, *at))
    }

    /// Losses kept by `entries`.
    pub fn from_entries(e: impl IntoIterator<Item = ([u8; 32], u64)>) -> Revocations {
        Revocations(e.into_iter().collect())
    }

    /// The turns in `running` to stop at `now`: their person's access ended
    /// `STOP_AFTER` or more ago.
    pub fn due<'a>(&self, running: &'a [Turn], now: u64) -> impl Iterator<Item = &'a Turn> + 'a {
        let lost = self.0.clone();
        running.iter().filter(move |t| {
            lost.get(&t.teammate)
                .is_some_and(|at| now >= at.saturating_add(STOP_AFTER))
        })
    }
}

/// What the machine logs when it stops a turn (R-CLU-15).
pub fn stop_line(t: &Turn, workspace: &str) -> String {
    format!(
        "stopped {}'s running turn in session {}: their access to {workspace} ended 10 minutes ago, and the turn had not finished",
        t.name, t.session
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_teammate_reaches_their_own_sessions_and_the_owner_none_of_theirs() {
        let (a, b) = ([1; 32], [2; 32]);
        assert!(reaches(Reacher::Teammate(&a), Some(&a)));
        assert!(!reaches(Reacher::Teammate(&a), Some(&b)));
        assert!(
            !reaches(Reacher::Teammate(&a), None),
            "never the owner's own"
        );
        assert!(reaches(Reacher::Owner, None));
        assert!(
            !reaches(Reacher::Owner, Some(&a)),
            "the owner sees who and how much, never what"
        );
    }

    #[test]
    fn every_refusal_has_its_own_code() {
        let mut codes: Vec<_> = Refusal::ALL.iter().map(|r| r.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), Refusal::ALL.len());
    }

    fn person(name: &str) -> (Chain, DeviceKey, SigningKey) {
        let (d, k) = (DeviceKey::generate(), SigningKey::generate());
        let subject = crate::device_chain::Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: d.public(),
            signing: k.public(),
        };
        (
            Chain::start(subject, &k, None, 1_790_000_000).unwrap().0,
            d,
            k,
        )
    }

    #[test]
    fn the_link_opens_only_on_its_target_from_a_device_on_the_senders_list() {
        let (dana, laptop, laptop_key) = person("laptop");
        let (maya, desk, desk_key) = person("desk");
        let (_, other, _) = person("box");
        let id = "0b9e1e4a-8a51-4c3e-9f0d-2f3c1d1e7a10";
        let r = Request::Interrupt {
            session: "s".into(),
            not_after_ms: 0,
        };
        let sealed =
            seal_request(&r, "acme", id, &laptop.id(), &laptop_key, &desk.public()).unwrap();
        assert_eq!(
            open_request(&sealed, "acme", id, &laptop.id(), &desk, &dana).unwrap(),
            r
        );
        // Another device, another workspace, another id, another sender's
        // list: none opens.
        assert!(open_request(&sealed, "acme", id, &laptop.id(), &other, &dana).is_err());
        assert!(open_request(&sealed, "other", id, &laptop.id(), &desk, &dana).is_err());
        assert!(
            open_request(
                &sealed,
                "acme",
                "0b9e1e4a-8a51-4c3e-9f0d-2f3c1d1e7a11",
                &laptop.id(),
                &desk,
                &dana
            )
            .is_err()
        );
        assert!(
            open_request(&sealed, "acme", id, &laptop.id(), &desk, &maya)
                .unwrap_err()
                .contains("not a machine on that person's device list")
        );
        // A byte changed anywhere does not open.
        for i in [0, 1, 5, 40, sealed.len() - 1] {
            let mut bad = sealed.clone();
            bad[i] ^= 1;
            assert!(
                open_request(&bad, "acme", id, &laptop.id(), &desk, &dana).is_err(),
                "byte {i}"
            );
        }
        // Sealed to the desk by a key that is not the laptop's: refused.
        let forged = seal_request(&r, "acme", id, &laptop.id(), &desk_key, &desk.public()).unwrap();
        assert!(open_request(&forged, "acme", id, &laptop.id(), &desk, &dana).is_err());
        // The answer comes back the other way, and is never a request.
        let a = HostAnswer::refused("not_accepting", "x".repeat(10_000));
        let answer = seal_answer(&a, "acme", id, &desk.id(), &desk_key, &laptop.public()).unwrap();
        assert!(
            matches!(open_answer(&answer, "acme", id, &desk.id(), &laptop, &maya).unwrap(), HostAnswer::Refused { message, .. } if message.len() == host_command::MAX_MESSAGE)
        );
        let back = seal_request(&r, "acme", id, &desk.id(), &desk_key, &laptop.public()).unwrap();
        assert!(
            open_answer(&back, "acme", id, &desk.id(), &laptop, &maya).is_err(),
            "a request is never an answer"
        );
    }

    #[test]
    fn a_grant_is_never_printed_with_its_key() {
        let g = SessionGrant {
            session: "s".into(),
            key: "ab".repeat(32),
            wrapped: String::new(),
            signature: String::new(),
        };
        assert!(!format!("{g:?}").contains("abab"));
    }
}
