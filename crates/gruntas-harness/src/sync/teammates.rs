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
//! teammate before anything starts. A request admitted is handed to the
//! machine's `Start`, which runs it as a `run` is run (the job applied in
//! a fresh worktree, one turn) in a session at the
//! grant's id, its `teammate.json` and `grant.json` written first. The
//! bridge then publishes it as the teammate's (`bridged`): through the
//! holder's calls (`Client::holder_for`), under the key, wrap and record
//! signature their device made, so it opens under their user key and never
//! under the owner's, whose bridge refuses a session with a teammate
//! record it has no grant for.
//!
//! **Slots.** Each teammate's turn running here holds one of the machine's
//! teammate slots from its start to its end (`Running`): admission reads
//! how many are in use from it.
//!
//! **Sandbox** (the build decision on the spec's Risks, option a). A
//! teammate's session is always fenced (`sandbox`): it runs in the
//! launcher's sandbox — Codex's permissions profile, Claude Code's sandbox
//! settings, failing closed where it can't — with gruntas's home hidden
//! wherever it is and the owner's git credentials (`.gitconfig`,
//! `.git-credentials`, git's and `gh`'s config, `.ssh`, `.netrc`, the ssh
//! agent's socket) hidden too. So the task holds none of them: the
//! teammate pushes from their own machine after collecting. Its worktree is
//! one of a repository of its own (`worktree::apart`), holding the job's
//! base and snapshot and nothing else of the clone's — not the owner's
//! unpushed commits, nor other jobs' commits and snapshots — and the clone
//! itself is hidden wherever it is (`Hosted::from`).
//!
//! **Revocation.** `stop_due` is the machine's sweep, run on a timer: each
//! person whose work it holds looked at again (`Revocations::observe`), and
//! each turn of theirs running `STOP_AFTER` past their loss interrupted and
//! logged. The losses are kept in `teammates/revocations.json`, and each
//! answered command in `teammates/answered.json` for as long as the
//! registry may deliver it again, so a restart neither gives a revoked turn
//! a fresh 10 minutes nor runs a request twice.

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
    /// What the session must still reach (`reach`), read when its worktree
    /// was made, before anything of the teammate's ran in it: a worktree
    /// they have written to is not asked where it is.
    #[serde(default)]
    pub reach: Vec<std::path::PathBuf>,
    /// What it is kept from wherever that is, in the home or not, but the
    /// way to `reach`: the clone its repository was made from (`reach` of
    /// it) and the worktrees root, other tasks' worktrees in it.
    #[serde(default)]
    pub from: Vec<std::path::PathBuf>,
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
    // One that is there but can't be read is a teammate's all the same.
    let bytes = match std::fs::read(sessions.join(session).join(HOSTED)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => Vec::new(),
    };
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|_| Hosted { teammate: String::new(), user: String::new(), name: "a teammate".into(), workspace: String::new(), instance: String::new(), reach: Vec::new(), from: Vec::new() }))
}

/// Writes `h` for `session`, all at once.
pub fn host(sessions: &Path, session: &str, h: &Hosted) -> Result<(), String> {
    if !crate::log::valid_id(session) {
        return Err(format!("{session:?} is not a session id"));
    }
    let dir = sessions.join(session);
    crate::log::private_dir(&dir).map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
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
pub fn answer(h: &Host<'_>, d: &DeliveredCommand, now: &Now, revocations: &std::sync::Mutex<Revocations>, sender: &dyn Fn(&str, &str) -> Option<Chain>, deliver: Deliver<'_>, start: Start<'_>) -> Option<(HostAnswer, Vec<u8>)> {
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
            keep_revocations(h.home, &r);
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
            Ok(admitted) => start(&Hosting { admitted, run: *run, user: d.user.clone(), signer: from.to_string() }),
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
pub(crate) fn seen_head(home: &Path, chain: &Chain) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let path = home.join("teammates").join("heads.json");
    // Placement, the CLI and the host read and move it from processes of
    // their own: one at a time, across them too.
    crate::log::private_dir(path.parent().expect("a parent")).map_err(|e| e.to_string())?;
    let _held = heads_lock(&path.with_extension("lock"))?;
    let mut heads: std::collections::BTreeMap<String, u64> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let (root, seq) = (e2e::hex(&chain.root()), chain.head().seq);
    match heads.get(&root) {
        Some(&held) if seq < held => return Err(format!("the registry served their device list at entry {seq}, older than entry {held} this machine has verified")),
        Some(&held) if seq == held => return Ok(()),
        _ => {}
    }
    heads.insert(root, seq);
    let bytes = serde_json::to_vec(&heads).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path)).map_err(|e| format!("{} could not be written: {e}", path.display()))
}

/// `flock` on `path`, held while the file lives.
fn heads_lock(path: &Path) -> Result<std::fs::File, String> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path).map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: flock on a descriptor this function owns; released when
        // the returned file closes.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(format!("{} could not be locked: {}", path.display(), std::io::Error::last_os_error()));
        }
    }
    Ok(f)
}

/// The furthest ahead a request's `not_after_ms` may be: the registry
/// holds a command 10 minutes.
pub const MOST_WAIT_MS: i64 = 10 * 60 * 1000;

/// A teammate's request admitted, for the machine to start: the person
/// and instance, the task, and who sent it (their registry user id and the
/// device that signed it, which signed the grant's record too).
pub struct Hosting {
    pub admitted: teammate::Admitted,
    pub run: teammate::TeammateRun,
    pub user: String,
    pub signer: String,
}

/// How an admitted request is started (`sync::commands` on a running
/// host): its answer, `started` once the turn is, else the refusal.
pub type Start<'a> = &'a dyn Fn(&Hosting) -> HostAnswer;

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

/// What a teammate's session is kept out of (option a): what every
/// fenced session is (`launch::hidden`: gruntas's home wherever it is, and
/// the daemon's runtime directory); the owner's whole `home` but the way to
/// each of `keep` (its worktree, and the git directory of the repository of
/// its own it was made from, `worktree::apart`) — every other entry along
/// that way hidden, so no other login, repository or teammate's worktree is
/// in reach, the owner's git credentials named too in case `keep` leads
/// through them; each of `from` (the clone the job came through, and the
/// worktrees root, other tasks' worktrees in it) wherever it is, held as
/// the home is, all of it but the way to `keep`; and the ssh agent's
/// socket `env` names. The backend's own sandbox holds it to these
/// (`TurnContext::fence`).
pub fn sandbox(gruntas_home: &Path, home: Option<&Path>, env: &dyn Fn(&str) -> String, keep: &[std::path::PathBuf], from: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let mut hidden = crate::launch::hidden(gruntas_home, env);
    let mut more: Vec<std::path::PathBuf> = Vec::new();
    if let Some(h) = home {
        let h = h.canonicalize().unwrap_or_else(|_| h.to_path_buf());
        let keep: Vec<std::path::PathBuf> = keep.iter().map(|k| k.canonicalize().unwrap_or_else(|_| k.clone())).filter(|k| k.starts_with(&h)).collect();
        if keep.is_empty() {
            more.push(h.clone());
        } else {
            home_but(&h, &keep, &mut more);
        }
        more.extend(CREDENTIALS.iter().map(|c| h.join(c)));
    }
    // Each of `from`, wherever it is: whole, or, where it leads to a kept
    // place, all of it but the way there; and each under `from` as it is
    // spelled too, where that is a link (macOS's `/var` → `/private/var`).
    let canon_keep: Vec<std::path::PathBuf> = keep.iter().map(|k| k.canonicalize().unwrap_or_else(|_| k.clone())).collect();
    for given in from {
        let f = given.canonicalize().unwrap_or_else(|_| given.to_path_buf());
        let mut these = Vec::new();
        if canon_keep.iter().any(|k| k.starts_with(&f)) {
            home_but(&f, &canon_keep, &mut these);
        } else {
            these.push(f.clone());
        }
        if &f != given {
            let lexical: Vec<std::path::PathBuf> = these.iter().filter_map(|p| p.strip_prefix(&f).ok().map(|r| given.join(r))).collect();
            these.extend(lexical);
        }
        more.extend(these);
    }
    // In the kept git directory, every other worktree's own directory. The
    // rest git in the worktree reads and writes: a repository of the
    // task's own, whose config and objects hold nothing of the owner's.
    for k in keep.iter().filter(|k| k.join("objects").is_dir()) {
        for e in std::fs::read_dir(k.join("worktrees")).into_iter().flatten().flatten() {
            if !keep.contains(&e.path()) {
                more.push(e.path());
            }
        }
    }
    // Each under the home as the owner spells it too, where that is a link
    // (`/home` → `/var/home`): a rule may be matched as either.
    if let Some(h) = home {
        let canon = h.canonicalize().unwrap_or_else(|_| h.to_path_buf());
        if canon != h {
            let lexical: Vec<std::path::PathBuf> = more.iter().filter_map(|p| p.strip_prefix(&canon).ok().map(|r| h.join(r))).collect();
            more.extend(lexical);
        }
    }
    let agent = env("SSH_AUTH_SOCK");
    if Path::new(&agent).is_absolute() {
        more.push(agent.into());
    }
    for p in more.into_iter().flat_map(|p| [p.canonicalize().ok(), Some(p)]).flatten() {
        if !hidden.contains(&p) {
            hidden.push(p);
        }
    }
    hidden
}

/// Every entry of `dir` that is not on the way to one of `keep`, nor one of
/// them, into `out`; each directory on the way looked into in turn. A link
/// is never followed: one on the way is hidden whole.
fn home_but(dir: &Path, keep: &[std::path::PathBuf], out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        out.push(dir.to_path_buf());
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if keep.contains(&p) {
            continue;
        }
        let real_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if real_dir && keep.iter().any(|k| k.starts_with(&p)) {
            home_but(&p, keep, out);
        } else {
            out.push(p);
        }
    }
}

/// What a teammate's session at `cwd` must still reach: the top of its
/// worktree, the git directory it shares with the clone it was made from,
/// and the worktree's own directory in it. Asked once, of the worktree the
/// owner just made (`Hosted::reach`).
pub fn reach(cwd: &Path) -> Vec<std::path::PathBuf> {
    let git = |args: &[&str]| {
        gruntas_api::git::query(cwd).ok()?.args(args).output().ok().filter(|o| o.status.success()).map(|o| std::path::PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
    };
    let canon = |p: std::path::PathBuf| p.canonicalize().unwrap_or(p);
    let mut keep = vec![canon(git(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|| cwd.to_path_buf()))];
    keep.extend(git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).map(canon));
    keep.extend(git(&["rev-parse", "--path-format=absolute", "--git-dir"]).map(canon));
    keep.dedup();
    keep
}

/// Whether the teammate's task left its repository as gruntas can read it
/// after the turn, unsandboxed (`handoff::pack_result`), without being led
/// outside it: `reach` (top, repository, git directory, as `reach` read
/// them when it was made) still what the worktree's `.git` file leads to;
/// no link anywhere in its repository, whose objects a link could take from
/// the owner's; and no alternates, grafts or replace refs, which would
/// read the owner's objects or stand others in for the snapshot.
pub fn untampered(reach: &[std::path::PathBuf]) -> Result<(), String> {
    let [top, common, gitdir] = reach else { return Err("the task's repository is not recorded".into()) };
    let bad = |what: &str| Err(format!("the task changed its repository's {what}, so gruntas does not read it"));
    let canon = |p: &Path| p.canonicalize().ok();
    let dot_git = top.join(".git");
    if !std::fs::symlink_metadata(&dot_git).is_ok_and(|m| m.is_file()) {
        return bad(".git");
    }
    let pointed = |file: &Path, key: &str, base: &Path| -> Option<std::path::PathBuf> {
        let text = std::fs::read_to_string(file).ok()?;
        let at = std::path::PathBuf::from(text.trim().strip_prefix(key).unwrap_or(text.trim()).trim());
        canon(&if at.is_absolute() { at } else { base.join(at) })
    };
    if pointed(&dot_git, "gitdir:", top).as_ref() != canon(gitdir).as_ref() || canon(gitdir).is_none() {
        return bad(".git file");
    }
    if pointed(&gitdir.join("commondir"), "", gitdir).as_ref() != canon(common).as_ref() {
        return bad("commondir");
    }
    for f in ["objects/info/alternates", "objects/info/http-alternates", "info/grafts", "refs/replace"] {
        if std::fs::symlink_metadata(common.join(f)).is_ok() {
            return bad(f);
        }
    }
    if std::fs::read_to_string(common.join("packed-refs")).is_ok_and(|r| r.contains("refs/replace/")) {
        return bad("replace refs");
    }
    let mut dirs = vec![common.clone()];
    while let Some(d) = dirs.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for e in entries {
            let e = e.map_err(|e| format!("{}: {e}", d.display()))?;
            let t = e.file_type().map_err(|e| format!("{}: {e}", e))?;
            if t.is_symlink() {
                return bad(&format!("files ({} is a link)", e.path().display()));
            }
            if t.is_dir() {
                dirs.push(e.path());
            }
        }
    }
    Ok(())
}

/// Where a home keeps git's credentials and the keys it pushes with.
const CREDENTIALS: [&str; 7] = [".gitconfig", ".git-credentials", ".config/git", ".config/gh", ".ssh", ".netrc", ".gnupg"];

/// The file beside `HOSTED` holding the teammate's grant, the owner's alone
/// to read: the session key the bridge seals under.
pub const GRANT: &str = "grant.json";

#[derive(Serialize, Deserialize)]
struct Kept {
    grant: teammate::SessionGrant,
    /// The device that signed the grant's record.
    signer: String,
}

/// `session` made a teammate's here, before anything of it exists: `h`
/// written, then the grant beside it, private.
pub fn keep(sessions: &Path, h: &Hosted, grant: &teammate::SessionGrant, signer: &str) -> Result<(), String> {
    let session = &grant.session;
    host(sessions, session, h)?;
    let dir = sessions.join(session);
    let bytes = serde_json::to_vec(&Kept { grant: grant.clone(), signer: signer.to_string() }).map_err(|e| e.to_string())?;
    let (tmp, to) = (dir.join(format!("{GRANT}.tmp")), dir.join(GRANT));
    private_write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &to)).map_err(|e| format!("{} could not be written: {e}", to.display()))
}

#[cfg(unix)]
fn private_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?.write_all(bytes)
}

#[cfg(not(unix))]
fn private_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// A bridge's options for `session`, made the teammate's when it is one
/// (R-CLU-14): its writes the holder's for them (`Client::holder_for`),
/// under their grant. One with a teammate record and no readable grant is
/// refused: it is never published under the owner's key.
pub fn bridged(sessions: &Path, session: &str, o: &mut super::host::Options) -> Result<(), String> {
    let Some(h) = hosted(sessions, session) else { return Ok(()) };
    let refused = |why: String| format!("session {session} is {}'s, a teammate's, and {why} — it is not published", h.name);
    let kept: Kept = std::fs::read(sessions.join(session).join(GRANT)).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| refused("its grant can't be read".into()))?;
    let key = kept.grant.key().ok_or_else(|| refused("its grant's key is not 64 hex digits".into()))?;
    if h.workspace.is_empty() || h.user.is_empty() || kept.grant.session != session {
        return Err(refused("its record does not name whose it is".into()));
    }
    let owner = o.own_api().clone();
    o.api = std::sync::Arc::new(owner.holder_for(&h.workspace, &h.user));
    o.grant = Some(super::host::Granted { keys: e2e::SessionKeys::from(key), wrapped: kept.grant.wrapped.to_ascii_lowercase(), signature: kept.grant.signature, signer: kept.signer, owner });
    Ok(())
}

/// The teammates' turns running on this machine now, each holding a
/// teammate slot until it ends (`Running::hold`).
#[derive(Default)]
pub struct Running(std::sync::Mutex<std::collections::BTreeMap<String, (Turn, String, String)>>);

/// A teammate slot held, let go when dropped.
pub struct Held<'a>(&'a Running, String);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

impl Running {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<String, (Turn, String, String)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The slot `t` holds from now until the `Held` is dropped: none when
    /// its session already holds one.
    pub fn hold(&self, t: Turn, user: &str, workspace: &str) -> Option<Held<'_>> {
        let mut r = self.lock();
        if r.contains_key(&t.session) {
            return None;
        }
        let session = t.session.clone();
        r.insert(session.clone(), (t, user.to_string(), workspace.to_string()));
        Some(Held(self, session))
    }

    /// Teammate slots in use.
    pub fn in_use(&self) -> u32 {
        u32::try_from(self.lock().len()).unwrap_or(u32::MAX)
    }

    /// The turns running in `workspace`, each with its person's user id.
    pub fn in_workspace(&self, workspace: &str) -> Vec<(Turn, String)> {
        self.lock().values().filter(|(_, _, ws)| ws == workspace).map(|(t, user, _)| (t.clone(), user.clone())).collect()
    }

    /// The workspaces any turn here runs under.
    pub fn workspaces(&self) -> std::collections::BTreeSet<String> {
        self.lock().values().map(|(_, _, ws)| ws.clone()).collect()
    }
}

/// The teammates' turns running in this process (the host daemon's), each
/// holding a teammate slot: what admission and the announcement count.
pub fn running() -> &'static Running {
    static R: std::sync::OnceLock<Running> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// The losses this machine keeps (`Revocations`), from
/// `teammates/revocations.json`; none when it has none or can't read it.
pub fn revocations(home: &Path) -> Revocations {
    let path = home.join("teammates").join("revocations.json");
    let kept: std::collections::BTreeMap<String, u64> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Revocations::from_entries(kept.into_iter().filter_map(|(r, at)| Some((e2e::unhex(&r)?.try_into().ok()?, at))))
}

/// `r` kept for the next start, said once when it can't be.
pub fn keep_revocations(home: &Path, r: &Revocations) {
    let kept: std::collections::BTreeMap<String, u64> = r.entries().map(|(root, at)| (e2e::hex(root), at)).collect();
    if let Err(e) = write_private_json(&home.join("teammates").join("revocations.json"), &kept) {
        eprintln!("gruntas: the teammates whose access ended could not be kept, so a restart would give their running turns 10 more minutes: {e}");
    }
}

/// How long an answered teammate's command is remembered: as long as the
/// registry may deliver it again (10 minutes, then an hour's grace).
pub const ANSWERED_FOR: u64 = 70 * 60;

/// The answer sealed for teammate's command `id`, when this machine gave
/// it in the last `ANSWERED_FOR` (`teammates/answered.json`).
pub fn answered(home: &Path, id: &str, now: u64) -> Option<Vec<u8>> {
    let (at, sealed) = read_answered(home).remove(id)?;
    (now < at.saturating_add(ANSWERED_FOR)).then(|| e2e::unhex(&sealed)).flatten()
}

/// `sealed`, the answer to `id`, remembered at `now`; the expired let go.
pub fn remember(home: &Path, id: &str, sealed: &[u8], now: u64) -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_answered(home);
    all.retain(|_, (at, _)| now < at.saturating_add(ANSWERED_FOR));
    all.insert(id.to_string(), (now, e2e::hex(sealed)));
    write_private_json(&home.join("teammates").join("answered.json"), &all)
}

fn read_answered(home: &Path) -> std::collections::BTreeMap<String, (u64, String)> {
    std::fs::read(home.join("teammates").join("answered.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_private_json(path: &Path, v: &impl Serialize) -> Result<(), String> {
    crate::log::private_dir(path.parent().expect("a parent")).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    private_write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| format!("{} could not be written: {e}", path.display()))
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
    fn a_teammates_session_is_kept_from_the_owners_git_credentials_and_the_gruntas_home() {
        let root = std::env::temp_dir().join(format!("gruntas-teammate-sandbox-{}", std::process::id()));
        let (home, gruntas) = (root.join("home"), root.join("elsewhere/.gruntas"));
        for d in [&home.join(".ssh"), &gruntas] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join(".git-credentials"), "https://maya:token@github.com\n").unwrap();
        let agent = root.join("agent.sock").display().to_string();
        let user = home.display().to_string();
        let env = |k: &str| match k {
            "HOME" => user.clone(),
            "SSH_AUTH_SOCK" => agent.clone(),
            _ => String::new(),
        };
        // The task's worktree, made from a repository of its own; another
        // task's beside it; the owner's clones, in the home and outside it.
        let wts = home.join(".local/share/gruntas/worktrees");
        let (worktree, other) = (wts.join("0123456789abcdef/app-1"), wts.join("fedcba9876543210/app-2"));
        let (own, theirs) = (wts.join("apart/aa.git"), wts.join("apart/bb.git"));
        let mine = own.join("worktrees/app-1");
        let (clone, aws) = (root.join("srv/app"), home.join(".aws"));
        for d in [&worktree, &other, &own.join("objects"), &mine, &theirs.join("objects"), &clone.join(".git/objects"), &home.join("code/app/.git/objects"), &aws, &home.join(".local/bin")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let from = [clone.clone(), clone.join(".git")];
        let hidden = sandbox(&gruntas, Some(&home), &env, &[worktree.clone(), own.clone(), mine.clone()], &from);
        let hides = |p: &std::path::Path| hidden.iter().any(|h| p.starts_with(h));
        for h in [home.join(".gitconfig"), home.join(".git-credentials"), home.join(".ssh/id_ed25519"), home.join(".config/gh"), home.join(".gruntas"), gruntas.clone(), root.join("agent.sock"), aws.join("credentials"), other.join("src"), home.join("code/app/.git/objects/pack"), clone.join(".git/objects/pack"), clone.join("src"), home.join(".local/bin/tool"), theirs.join("objects")] {
            assert!(hides(&h), "{} is not hidden: {hidden:?}", h.display());
        }
        for seen in [worktree.join("src/main.rs"), own.join("objects"), mine.join("HEAD")] {
            assert!(!hides(&seen), "{} is hidden", seen.display());
        }
        // A worktrees root outside the home is held as the home is: other
        // tasks' worktrees and repositories hidden, the way to this one not.
        let (out, keep) = (root.join("data/worktrees"), root.join("data/worktrees/0123456789abcdef/app-3"));
        let (out_own, out_other) = (out.join("apart/cc.git"), out.join("fedcba9876543210/app-4"));
        for d in [&keep, &out_own.join("objects"), &out_other, &out.join("apart/dd.git/objects")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let hidden = sandbox(&gruntas, Some(&home), &env, &[keep.clone(), out_own.clone()], std::slice::from_ref(&out));
        let hides = |p: &std::path::Path| hidden.iter().any(|h| p.starts_with(h));
        assert!(hides(&out_other.join("src")) && hides(&out.join("apart/dd.git/objects")), "{hidden:?}");
        assert!(!hides(&keep.join("src")) && !hides(&out_own.join("objects")), "{hidden:?}");
        // Each backend's own sandbox holds them: Claude Code's settings,
        // failing closed, and Codex's profile.
        let claude = crate::launch::claude_sandbox(&hidden);
        assert_eq!(claude["sandbox"]["failIfUnavailable"], true);
        let creds = home.canonicalize().unwrap().join(".git-credentials").display().to_string();
        assert!(claude["sandbox"]["filesystem"]["denyRead"].as_array().unwrap().iter().any(|p| p.as_str() == Some(&*creds)));
        let launch = crate::claude::Launch { model: "m".into(), resume: None, effort: None, plan: false, disallowed: Vec::new(), mcp: Vec::new(), fence: Some(hidden.clone()), foreign: true };
        let args = crate::claude::args(&launch, &[]);
        let settings: serde_json::Value = serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1]).unwrap();
        assert!(settings["permissions"]["deny"].as_array().unwrap().iter().any(|p| p.as_str() == Some(&*format!("Read(/{creds})"))), "the file itself, not only what is under it");
        assert!(crate::launch::codex_profile(&hidden, true).join(" ").contains(&format!("{}\"=\"none\"", gruntas.display())));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_teammates_backend_inherits_no_credential_but_its_own_login() {
        let vars = ["GH_TOKEN", "AWS_SECRET_ACCESS_KEY", "SSH_AUTH_SOCK", "DATABASE_URL", "OP_SESSION_acme", "ANTHROPIC_API_KEY", "OPENAI_API_KEY", "PATH", "HOME", "GRUNTAS_PORT_BASE"];
        let gone = crate::launch::secret_env(vars.iter().map(|s| s.to_string()));
        assert_eq!(gone, ["GH_TOKEN", "AWS_SECRET_ACCESS_KEY", "SSH_AUTH_SOCK", "DATABASE_URL", "OP_SESSION_acme"]);
    }

    #[test]
    fn a_restart_keeps_the_losses_and_the_answered_commands() {
        let home = std::env::temp_dir().join(format!("gruntas-teammate-kept-{}", std::process::id()));
        let r = Revocations::from_entries([([7; 32], 1000)]);
        keep_revocations(&home, &r);
        assert_eq!(revocations(&home), r, "the loss's time, not the restart's");
        remember(&home, "c1", b"sealed", 1000).unwrap();
        assert_eq!(answered(&home, "c1", 1000 + ANSWERED_FOR - 1).as_deref(), Some(&b"sealed"[..]));
        assert_eq!(answered(&home, "c1", 1000 + ANSWERED_FOR), None, "past what the registry delivers again");
        assert_eq!(answered(&home, "c2", 1000), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_teammate_slot_is_held_while_the_turn_runs() {
        let running = Running::default();
        let turn = |s: &str| Turn { session: s.into(), teammate: [1; 32], name: "Dana".into() };
        let one = running.hold(turn("a"), "u", "w").unwrap();
        assert!(running.hold(turn("a"), "u", "w").is_none(), "one slot per session");
        let two = running.hold(turn("b"), "u", "w").unwrap();
        assert_eq!((running.in_use(), running.in_workspace("w").len(), running.in_workspace("x").len()), (2, 2, 0));
        drop(one);
        assert_eq!(running.in_use(), 1);
        drop(two);
        assert_eq!(running.in_use(), 0);
    }

    #[test]
    fn a_session_with_no_teammate_record_is_the_owners() {
        let root = std::env::temp_dir().join(format!("gruntas-teammate-hosted-{}", std::process::id()));
        let id = "00000001-0000-7000-8000-000000000000";
        assert!(hosted(&root, id).is_none());
        let h = Hosted { teammate: "ab".repeat(32), user: "u".into(), name: "Dana".into(), workspace: "w".into(), instance: "work-api".into(), reach: Vec::new(), from: Vec::new() };
        host(&root, id, &h).unwrap();
        assert_eq!(hosted(&root, id), Some(h));
        // One that does not read is still a teammate's, whom no one reaches.
        std::fs::write(root.join(id).join(HOSTED), "not json").unwrap();
        assert_eq!(hosted(&root, id).and_then(|h| h.root()), None);
        assert!(hosted(&root, "../etc").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A clone reached through a link (macOS's `/var` is `/private/var`) is
    /// hidden as it is spelled and as it resolves: a rule may match either.
    #[cfg(unix)]
    #[test]
    fn a_clone_reached_through_a_link_is_hidden_under_both_spellings() {
        let root = std::env::temp_dir().join(format!("gruntas-teammate-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (real, link) = (root.join("private/srv"), root.join("srv"));
        std::fs::create_dir_all(real.join("app/.git/objects")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let clone = link.join("app");
        let hidden = sandbox(&root.join(".gruntas"), None, &|_: &str| String::new(), &[], &[clone.clone(), clone.join(".git")]);
        for p in [clone.join(".git/objects/pack"), real.join("app/.git/objects/pack"), clone.join("src")] {
            assert!(hidden.iter().any(|h| p.starts_with(h)), "{} is not hidden: {hidden:?}", p.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
