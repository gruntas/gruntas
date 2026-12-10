//! A teammate's work on this shared machine (the clusters spec, R-CLU-12 –
//! R-CLU-15): a command a teammate's device sent through the registry,
//! opened, held to admission or to whose session it reaches, and answered
//! over the same link; the owner's own devices kept out of a teammate's
//! session; a person whose access ended dropped; and a teammate's turn
//! put on the owner's spend ledger. The rules are
//! `gruntas_client::teammate`'s; this module reads them off the machine.
//!
//! **Who sent it.** The registry delivers the command with the workspace
//! and the sender's user id beside it — its word, nothing more. The sender's
//! device list is read from the registry (`people::member_chain`) and must
//! have the root this machine's pinned people list holds for that user;
//! the request must open on this device and carry a signature by a machine
//! on that list (`teammate::open_request`). A delivery that fails any of
//! that is not answered, as a host command that does not open is not: an
//! answer would go to a device that proved nothing.
//!
//! **The session is theirs.** A session a teammate starts here keeps a
//! `teammate.json` in its directory (`Hosted`): whose it is, by device list
//! root and name, the workspace and the shareable instance. `hosted` is
//! what `steer`ing and reading go through: the owner's own devices reach no
//! session that has one (`god`), and a teammate only one whose root is
//! theirs, whatever `steer` says (`teammate::reaches`).
//!
//! **Hosting.** Admission is answered for real: every refusal reaches the
//! teammate before anything starts. A request admitted is answered
//! `teammate_hosting_pending` for now: hosting the session under the
//! teammate's grant needs the registry to take a holder's writes for
//! another person's session (the clusters CC follow-up), and until it does
//! the machine starts nothing it would have to seal to its owner.
//!
//! **Sandbox** (the build decision on the spec's Risks, option a). A
//! teammate's task runs inside the launcher's sandbox (`sandbox`): its
//! `workspace` profile fenced to the task's worktree, the owner's home
//! replaced by an empty one — `.gitconfig`, `.git-credentials`, `.ssh` and
//! every login in it gone — `/run` and its ssh agent empty, and gruntas's
//! home hidden wherever it is. So the task holds none of the owner's git
//! credentials: the teammate pushes from their own machine after
//! collecting.
//!
//! **Revocation.** `stop_due` is the machine's sweep: each person whose
//! work it holds looked at again (`Revocations::observe`), and each turn of
//! theirs running `STOP_AFTER` past their loss interrupted and logged.

use super::people::{self, Me, State};
use super::sharing::Sharing;
use gruntas_api::Client;
use gruntas_api::sync::DeliveredCommand;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{self, DeviceId, DeviceKey, SigningKey};
use gruntas_client::host_command::HostAnswer;
use gruntas_client::people_list::PeopleList;
use gruntas_client::presence::{AnnouncedInstance, Slots};
use gruntas_client::teammate::{self, Asker, Machine, Reacher, Request, Revocations, Turn};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file a teammate's session keeps in its directory.
pub const HOSTED: &str = "teammate.json";

/// Whose a session on this machine is, when it is a teammate's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hosted {
    /// Their device list's root, in hex.
    pub teammate: String,
    /// Their registry user id, and what the people list calls them.
    pub user: String,
    pub name: String,
    pub workspace: String,
    /// The shareable instance the session runs on.
    pub instance: String,
}

impl Hosted {
    pub fn root(&self) -> Option<[u8; 32]> {
        e2e::unhex(&self.teammate)?.try_into().ok()
    }
}

/// `session`'s teammate record, when it is a teammate's. A record that
/// does not read is a teammate's all the same, whose root is none: no one
/// reaches it but the turn's own clients.
pub fn hosted(sessions: &Path, session: &str) -> Option<Hosted> {
    if !crate::log::valid_id(session) {
        return None;
    }
    let bytes = std::fs::read(sessions.join(session).join(HOSTED)).ok()?;
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|_| Hosted { teammate: String::new(), user: String::new(), name: "a teammate".into(), workspace: String::new(), instance: String::new() }))
}

/// Writes `h` for `session`, all at once.
pub fn host(sessions: &Path, session: &str, h: &Hosted) -> Result<(), String> {
    if !crate::log::valid_id(session) {
        return Err(format!("{session:?} is not a session id"));
    }
    let dir = sessions.join(session);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
    let (tmp, to) = (dir.join(format!("{HOSTED}.tmp")), dir.join(HOSTED));
    let bytes = serde_json::to_vec(h).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &to)).map_err(|e| format!("{} could not be written: {e}", to.display()))
}

/// The refusal the owner's own devices get for a teammate's session
/// (R-CLU-14): they see who and how much, never what.
pub fn not_the_owners(session: &str, h: &Hosted) -> HostAnswer {
    HostAnswer::refused("teammate_session", format!("session {session} is {}'s, a teammate's — you see who uses this machine and how much (gruntas machines), never their sessions", h.name))
}

/// This machine: who it is, and its owner.
pub struct Host<'a> {
    pub api: &'a Client,
    /// gruntas's home, where the pins and `sharing.json` are.
    pub home: &'a Path,
    pub sessions: &'a Path,
    pub device: &'a DeviceKey,
    pub signing: &'a SigningKey,
    /// The owner's verified device list and user keys, and registry id.
    pub chain: &'a Chain,
    pub keys: &'a UserKeys,
    pub user: &'a str,
    /// This machine's name and its owner's, for the lines.
    pub name: &'a str,
    pub owner: &'a str,
}

/// What this machine is now, as admission reads it.
pub struct Now {
    /// Unix seconds.
    pub now: u64,
    pub accepting: bool,
    pub on_battery: bool,
    /// Every instance here, as announced (`announce::instances`).
    pub instances: Vec<AnnouncedInstance>,
    pub agent_slots: u32,
    /// Teammate slots in use now.
    pub in_use: u32,
    /// Named clusters the registry says are frozen (R-CLU-5a): a freeze
    /// only narrows, so its word is taken.
    pub frozen: Vec<String>,
    /// User ids whose membership the registry says ended (D18).
    pub ended: Vec<String>,
}

/// The people list this machine pins for `ws`, verified to its head: none
/// when it pins none, or the list does not verify.
pub fn list(h: &Host<'_>, ws: &str) -> Option<PeopleList> {
    let me = Me { api: h.api, chain: h.chain, epoch: 0, device: h.device.id(), signing: h.signing, keys: h.keys, user: h.user.to_string(), name: h.owner.to_string(), home: h.home };
    match people::read(&me, ws) {
        Ok(State::Pinned(l)) => Some(l),
        Ok(_) => None,
        Err(e) => {
            eprintln!("gruntas: {ws}'s people list did not verify on this machine, so it takes no teammate's work: {}", e.message);
            None
        }
    }
}

/// Holds what a `Machine` borrows.
pub struct Read {
    pub list: Option<PeopleList>,
    /// What the list calls this machine's owner, else the host's word.
    pub owner: Option<String>,
    pub clusters: Vec<String>,
    pub shareable: Vec<AnnouncedInstance>,
    pub slots: Slots,
}

/// This machine as `teammate::admit` reads it for `ws`: its pinned list,
/// the clusters of `ws` it is in by its own records less frozen ones, the
/// instances marked shareable here and ready, and its teammate slots.
pub fn read(list: Option<PeopleList>, sharing: &Sharing, ws: &str, now: &Now) -> Read {
    let clusters = sharing.joined().filter(|m| m.workspace == ws && !now.frozen.contains(&m.cluster)).map(|m| m.cluster.clone()).collect();
    let shareable = now.instances.iter().filter(|i| sharing.shareable.contains(&i.name)).cloned().collect();
    let total = sharing.cap(now.agent_slots);
    Read { list, owner: None, clusters, shareable, slots: Slots { in_use: now.in_use.min(total), total } }
}

impl Read {
    pub fn machine<'a>(&'a self, h: &'a Host<'_>, ws: &'a str, now: &'a Now) -> Machine<'a> {
        Machine { name: h.name, owner: self.owner.as_deref().unwrap_or(h.owner), workspace: ws, list: self.list.as_ref(), now: now.now, clusters: &self.clusters, ended: &now.ended, accepting: now.accepting, on_battery: now.on_battery, shareable: &self.shareable, slots: self.slots }
    }
}

/// How a teammate's steer is given to their session: `god::deliver` on a
/// running host.
pub type Deliver<'a> = &'a dyn Fn(&str, super::god::inbox::Steer) -> HostAnswer;

/// A delivered command from a teammate, answered: the answer, and its
/// bytes sealed to the sending device; none when it did not open (said
/// once, as a host command that does not open is). `sender` reads the
/// teammate's device list (`people::member_chain` on a running host).
pub fn answer(h: &Host<'_>, d: &DeliveredCommand, now: &Now, revocations: &std::sync::Mutex<Revocations>, sender: &dyn Fn(&str, &str) -> Option<Chain>, deliver: Deliver<'_>) -> Option<(HostAnswer, Vec<u8>)> {
    let id = d.id.to_ascii_lowercase();
    let said = |why: String| eprintln!("gruntas: a teammate's command delivered to this machine ({}) did not open, and is not answered: {why}", id.escape_debug());
    let Some(from) = DeviceId::parse(&d.from) else {
        said(format!("the registry names its sender {:?}, which is no device id", d.from.escape_debug().to_string()));
        return None;
    };
    let ws = d.workspace.as_str();
    let Some(chain) = sender(ws, &d.user) else {
        said(format!("the device list of user {} could not be read or verified", d.user.escape_debug()));
        return None;
    };
    let request = match teammate::open_request(&d.sealed, ws, &id, &from, h.device, &chain) {
        Ok(r) => r,
        Err(e) => {
            said(e);
            return None;
        }
    };
    let sharing = Sharing::load(h.home).unwrap_or_else(|e| {
        eprintln!("gruntas: {e}; this machine shares nothing until it reads");
        Sharing::default()
    });
    let mut read = read(list(h, ws), &sharing, ws, now);
    read.owner = read.list.as_ref().and_then(|l| l.person(&h.chain.root())).map(|p| p.name.clone());
    let m = read.machine(h, ws, now);
    let asker = Asker { chain: &chain, user: &d.user };
    // The person's standing seen again on every request, so one removed
    // since is revoked from the first time this machine hears of it.
    // Never an older cut of a member's device list than this machine has
    // seen: a registry serving one would bring back a device removed
    // since. Kept only for someone the pinned list names.
    if teammate::member(&m, &asker).is_ok()
        && let Err(e) = seen_head(h.home, &chain)
    {
        said(e);
        return None;
    }
    let revoked = {
        let mut r = revocations.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = m.list.and_then(|l| l.people().iter().find(|p| p.user == d.user)) {
            r.observe(&m, &[(p.root, p.user.clone())]);
        }
        r.revoked(&chain.root())
    };
    // Late, or claiming to wait longer than the registry holds a command:
    // a request can't be replayed past that, whatever its sender said.
    let now_ms = i64::try_from(now.now).unwrap_or(i64::MAX).saturating_mul(1000);
    let late = now_ms > request.not_after_ms() || request.not_after_ms().saturating_sub(now_ms) > MOST_WAIT_MS;
    let answer = match request {
        _ if late => HostAnswer::refused(teammate::Refusal::BadRequest.code(), format!("the request reached {} after you stopped waiting for it, so nothing was done — send it again", h.name)),
        Request::Run(run) if run.workspace != ws => HostAnswer::refused(teammate::Refusal::BadRequest.code(), format!("the task names workspace {} but came under {ws}", run.workspace.escape_debug())),
        Request::Run(run) => match teammate::admit(&m, &asker, &run, revoked) {
            Err((refusal, line)) => HostAnswer::refused(refusal.code(), line),
            Ok(admitted) => {
                eprintln!("gruntas: {} would run a task here on {}; this gruntas doesn't host a teammate's session yet", admitted.name, admitted.instance);
                HostAnswer::refused(PENDING, format!("{} would take this task on {}, but its gruntas can't host a teammate's session yet — run it on your own machine for now", h.name, admitted.instance))
            }
        },
        Request::Message { session, text, .. } => steer(h, &m, &asker, revoked, &session, deliver, |origin| super::god::inbox::Steer::Message { id: id.clone(), text, origin, at: jiff::Timestamp::now().to_string() }),
        Request::Interrupt { session, .. } => steer(h, &m, &asker, revoked, &session, deliver, |origin| super::god::inbox::Steer::Interrupt { id: id.clone(), origin, at: jiff::Timestamp::now().to_string() }),
    };
    let to = chain.devices().iter().find(|x| x.id() == from).map(|x| x.device)?;
    match teammate::seal_answer(&answer, ws, &id, &h.device.id(), h.signing, &to) {
        Ok(sealed) => Some((answer, sealed)),
        Err(e) => {
            eprintln!("gruntas: the answer to a teammate's command ({}) could not be sealed: {e}", id.escape_debug());
            None
        }
    }
}

/// The highest head of each teammate's device list this machine has
/// verified, by root, kept in `teammates/heads.json`: `chain` older than
/// it is refused, and newer moves it up.
fn seen_head(home: &Path, chain: &Chain) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let path = home.join("teammates").join("heads.json");
    let mut heads: std::collections::BTreeMap<String, u64> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let (root, seq) = (e2e::hex(&chain.root()), chain.head().seq);
    match heads.get(&root) {
        Some(&held) if seq < held => return Err(format!("the registry served their device list at entry {seq}, older than entry {held} this machine has verified")),
        Some(&held) if seq == held => return Ok(()),
        _ => {}
    }
    heads.insert(root, seq);
    let bytes = serde_json::to_vec(&heads).map_err(|e| e.to_string())?;
    crate::log::private_dir(path.parent().expect("a parent")).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| format!("{} could not be written: {e}", path.display()))
}

/// The furthest ahead a request's `not_after_ms` may be: the registry
/// holds a command 10 minutes.
pub const MOST_WAIT_MS: i64 = 10 * 60 * 1000;

/// What an admitted request is answered until this machine hosts a
/// teammate's session.
pub const PENDING: &str = "teammate_hosting_pending";

/// A teammate's steer of `session`: they must still be on the list, in a
/// cluster with this machine, and it must be a session they started here.
/// The machine's `steer` setting is not read: it governs agents among the
/// owner's own sessions, and a teammate's reach is their own sessions,
/// at every setting (R-CLU-14, D11).
fn steer(h: &Host<'_>, m: &Machine<'_>, asker: &Asker<'_>, revoked: bool, session: &str, deliver: Deliver<'_>, made: impl FnOnce(gruntas_client::protocol::Origin) -> super::god::inbox::Steer) -> HostAnswer {
    let person = match teammate::member(m, asker) {
        Ok(p) => p,
        Err((refusal, line)) => return HostAnswer::refused(refusal.code(), line),
    };
    let starter = hosted(h.sessions, session).and_then(|x| x.root());
    if revoked || !teammate::reaches(Reacher::Teammate(&person.root), starter.as_ref()) {
        return HostAnswer::refused("not_your_session", format!("{} has no session {session} of yours — you reach only the sessions you started there", h.name));
    }
    let origin = gruntas_client::protocol::Origin { kind: gruntas_client::protocol::OriginKind::Person, session_id: None, device: Some(person.name.clone()), attendance: None, via: None, role: None };
    deliver(session, made(origin))
}

/// The machine's revocation sweep (R-CLU-15): each person in `running`
/// looked at again against `m`, then each turn of a person whose access
/// ended `STOP_AFTER` or more ago interrupted through `interrupt` and
/// logged. The lines logged, in order.
pub fn stop_due(m: &Machine<'_>, revocations: &mut Revocations, running: &[(Turn, String)], interrupt: &dyn Fn(&str)) -> Vec<String> {
    let held: Vec<([u8; 32], String)> = running.iter().map(|(t, user)| (t.teammate, user.clone())).collect();
    revocations.observe(m, &held);
    let turns: Vec<Turn> = running.iter().map(|(t, _)| t.clone()).collect();
    let mut said = Vec::new();
    for t in revocations.due(&turns, m.now) {
        interrupt(&t.session);
        let line = teammate::stop_line(t, m.workspace);
        eprintln!("gruntas: {line}");
        said.push(line);
    }
    said
}

/// The sandbox a teammate's task runs in (option a): `workspace`, fenced
/// to `worktree`, with `gruntas_home` hidden and the owner's `home`
/// replaced by an empty one. Nothing is added to its reach: no other
/// directory, and none of the owner's skills.
pub fn sandbox(worktree: &Path, gruntas_home: &Path, home: Option<&Path>) -> crate::sandbox::Plan {
    use crate::sandbox::{By, Plan, Profile, Sandbox};
    let by = if crate::sandbox::in_container() { By::Container } else { By::Bubblewrap };
    Plan::new(Sandbox { profile: Profile::Workspace, by }, worktree, &[worktree.to_path_buf()], &[], &[], &[gruntas_home.to_path_buf()], home)
}

/// A turn of `session` ended on this machine: when it is a teammate's, its
/// spend goes on the owner's ledger (R-CLU-24, `spend::record`).
pub fn turn_ended(home: &Path, sessions: &Path, session: &str, spend: &crate::budget::Spend) {
    let Some(h) = hosted(sessions, session) else { return };
    let turn = crate::spend::Turn::of(&h.teammate, &h.name, &h.instance, session, spend);
    if let Err(e) = crate::spend::record(home, &turn) {
        eprintln!("gruntas: {}'s turn in session {session} could not be put on the spend ledger: {e}", h.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_teammates_task_is_fenced_to_its_worktree_with_no_credentials_and_no_gruntas_home() {
        let root = std::env::temp_dir().join(format!("gruntas-teammate-sandbox-{}", std::process::id()));
        let (home, worktree, gruntas) = (root.join("home"), root.join("worktrees/app-1"), root.join("elsewhere/.gruntas"));
        for d in [&home.join(".ssh"), &worktree, &gruntas] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join(".gitconfig"), "[credential]\n\thelper = store\n").unwrap();
        std::fs::write(home.join(".git-credentials"), "https://maya:token@github.com\n").unwrap();
        let plan = sandbox(&worktree, &gruntas, Some(&home));
        assert_eq!(plan.profile, crate::sandbox::Profile::Workspace);
        assert!(plan.writable.contains(&worktree), "{:?}", plan.writable);
        assert!(!plan.hides(&worktree.join("src/main.rs")));
        for hidden in [home.join(".gitconfig"), home.join(".git-credentials"), home.join(".ssh/id_ed25519"), gruntas.join("keys"), gruntas.join("sessions")] {
            assert!(plan.hides(&hidden), "{} is visible", hidden.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_session_with_no_teammate_record_is_the_owners() {
        let root = std::env::temp_dir().join(format!("gruntas-teammate-hosted-{}", std::process::id()));
        let id = "00000001-0000-7000-8000-000000000000";
        assert!(hosted(&root, id).is_none());
        let h = Hosted { teammate: "ab".repeat(32), user: "u".into(), name: "Dana".into(), workspace: "w".into(), instance: "work-api".into() };
        host(&root, id, &h).unwrap();
        assert_eq!(hosted(&root, id), Some(h));
        // One that does not read is still a teammate's, whom no one reaches.
        std::fs::write(root.join(id).join(HOSTED), "not json").unwrap();
        assert_eq!(hosted(&root, id).and_then(|h| h.root()), None);
        assert!(hosted(&root, "../etc").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
