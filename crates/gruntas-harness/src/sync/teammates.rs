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
//! settings, failing closed where it can't — as an allow list: gruntas's
//! home wherever it is, the owner's whole home (git credentials, `.ssh`,
//! the ssh agent's socket and all), the clone and the worktrees root each
//! hidden whole, and only the task's own worktree and repository, and the
//! home's toolchain where the backend can read it back read-only, read
//! back inside them. So what is made in them after the turn starts is
//! hidden too, and Claude Code's own file tools are held to the same list
//! (`claude::fence_guard`). So the task holds none of them: the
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
    Some(serde_json::from_slice(&bytes).unwrap_or_else(|_| Hosted {
        teammate: String::new(),
        user: String::new(),
        name: "a teammate".into(),
        workspace: String::new(),
        instance: String::new(),
        reach: Vec::new(),
        from: Vec::new(),
    }))
}

/// Writes `h` for `session`, all at once.
pub fn host(sessions: &Path, session: &str, h: &Hosted) -> Result<(), String> {
    if !crate::log::valid_id(session) {
        return Err(format!("{session:?} is not a session id"));
    }
    let dir = sessions.join(session);
    crate::log::private_dir(&dir)
        .map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
    let (tmp, to) = (dir.join(format!("{HOSTED}.tmp")), dir.join(HOSTED));
    let bytes = serde_json::to_vec(h).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, &to))
        .map_err(|e| format!("{} could not be written: {e}", to.display()))
}

/// The refusal the owner's own devices get for a teammate's session
/// (R-CLU-14): they see who and how much, never what.
pub fn not_the_owners(session: &str, h: &Hosted) -> HostAnswer {
    HostAnswer::refused(
        "teammate_session",
        format!(
            "session {session} is {}'s, a teammate's. You see who uses this machine and how much, never their sessions. See gruntas machines",
            h.name
        ),
    )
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
    let me = Me {
        api: h.api,
        chain: h.chain,
        epoch: 0,
        device: h.device.id(),
        signing: h.signing,
        keys: h.keys,
        user: h.user.to_string(),
        name: h.owner.to_string(),
        home: h.home,
    };
    match people::read(&me, ws) {
        Ok(State::Pinned(l)) => Some(l),
        Ok(_) => None,
        Err(e) => {
            eprintln!(
                "gruntas: {ws}'s people list did not verify on this machine, so it takes no teammate's work: {}",
                e.message
            );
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
    let clusters = sharing
        .joined()
        .filter(|m| m.workspace == ws && !now.frozen.contains(&m.cluster))
        .map(|m| m.cluster.clone())
        .collect();
    let shareable = now
        .instances
        .iter()
        .filter(|i| sharing.shareable.contains(&i.name))
        .cloned()
        .collect();
    let total = sharing.cap(now.agent_slots);
    Read {
        list,
        owner: None,
        clusters,
        shareable,
        slots: Slots {
            in_use: now.in_use.min(total),
            total,
        },
    }
}

impl Read {
    pub fn machine<'a>(&'a self, h: &'a Host<'_>, ws: &'a str, now: &'a Now) -> Machine<'a> {
        Machine {
            name: h.name,
            owner: self.owner.as_deref().unwrap_or(h.owner),
            workspace: ws,
            list: self.list.as_ref(),
            now: now.now,
            clusters: &self.clusters,
            ended: &now.ended,
            accepting: now.accepting,
            on_battery: now.on_battery,
            shareable: &self.shareable,
            slots: self.slots,
        }
    }
}

/// How a teammate's steer is given to their session: `god::deliver` on a
/// running host.
pub type Deliver<'a> = &'a dyn Fn(&str, super::god::inbox::Steer) -> HostAnswer;

/// A delivered command from a teammate, answered: the answer, and its
/// bytes sealed to the sending device; none when it did not open (said
/// once, as a host command that does not open is). `sender` reads the
/// teammate's device list (`people::member_chain` on a running host).
pub fn answer(
    h: &Host<'_>,
    d: &DeliveredCommand,
    now: &Now,
    revocations: &std::sync::Mutex<Revocations>,
    sender: &dyn Fn(&str, &str) -> Option<Chain>,
    deliver: Deliver<'_>,
    start: Start<'_>,
) -> Option<(HostAnswer, Vec<u8>)> {
    let id = d.id.to_ascii_lowercase();
    let said = |why: String| {
        eprintln!(
            "gruntas: a teammate's command delivered to this machine ({}) did not open, and is not answered: {why}",
            id.escape_debug()
        )
    };
    let Some(from) = DeviceId::parse(&d.from) else {
        said(format!(
            "the registry names its sender {:?}, which is no device id",
            d.from.escape_debug().to_string()
        ));
        return None;
    };
    let ws = d.workspace.as_str();
    let Some(chain) = sender(ws, &d.user) else {
        said(format!(
            "the device list of user {} could not be read or verified",
            d.user.escape_debug()
        ));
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
    read.owner = read
        .list
        .as_ref()
        .and_then(|l| l.person(&h.chain.root()))
        .map(|p| p.name.clone());
    let m = read.machine(h, ws, now);
    let asker = Asker {
        chain: &chain,
        user: &d.user,
    };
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
        if let Some(p) = m
            .list
            .and_then(|l| l.people().iter().find(|p| p.user == d.user))
        {
            r.observe(&m, &[(p.root, p.user.clone())]);
            keep_revocations(h.home, &r);
        }
        r.revoked(&chain.root())
    };
    // Late, or claiming to wait longer than the registry holds a command:
    // a request can't be replayed past that, whatever its sender said.
    let now_ms = i64::try_from(now.now)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let late = now_ms > request.not_after_ms()
        || request.not_after_ms().saturating_sub(now_ms) > MOST_WAIT_MS;
    let answer = match request {
        _ if late => HostAnswer::refused(
            teammate::Refusal::BadRequest.code(),
            format!(
                "the request reached {} after you stopped waiting for it, so nothing was done. Send it again",
                h.name
            ),
        ),
        Request::Run(run) if run.workspace != ws => HostAnswer::refused(
            teammate::Refusal::BadRequest.code(),
            format!(
                "the task names workspace {} but came under {ws}",
                run.workspace.escape_debug()
            ),
        ),
        Request::Run(run) => match teammate::admit(&m, &asker, &run, revoked) {
            Err((refusal, line)) => HostAnswer::refused(refusal.code(), line),
            Ok(admitted) => start(&Hosting {
                admitted,
                run: *run,
                user: d.user.clone(),
                signer: from.to_string(),
            }),
        },
        Request::Message { session, text, .. } => {
            steer(h, &m, &asker, revoked, &session, deliver, |origin| {
                super::god::inbox::Steer::Message {
                    id: id.clone(),
                    text,
                    origin,
                    at: jiff::Timestamp::now().to_string(),
                }
            })
        }
        Request::Interrupt { session, .. } => {
            steer(h, &m, &asker, revoked, &session, deliver, |origin| {
                super::god::inbox::Steer::Interrupt {
                    id: id.clone(),
                    origin,
                    at: jiff::Timestamp::now().to_string(),
                }
            })
        }
    };
    let to = chain
        .devices()
        .iter()
        .find(|x| x.id() == from)
        .map(|x| x.device)?;
    match teammate::seal_answer(&answer, ws, &id, &h.device.id(), h.signing, &to) {
        Ok(sealed) => Some((answer, sealed)),
        Err(e) => {
            eprintln!(
                "gruntas: the answer to a teammate's command ({}) could not be sealed: {e}",
                id.escape_debug()
            );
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
    let mut heads: std::collections::BTreeMap<String, u64> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let (root, seq) = (e2e::hex(&chain.root()), chain.head().seq);
    match heads.get(&root) {
        Some(&held) if seq < held => {
            return Err(format!(
                "the registry served their device list at entry {seq}, older than entry {held} this machine has verified"
            ));
        }
        Some(&held) if seq == held => return Ok(()),
        _ => {}
    }
    heads.insert(root, seq);
    let bytes = serde_json::to_vec(&heads).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("{} could not be written: {e}", path.display()))
}

/// `flock` on `path`, held while the file lives.
fn heads_lock(path: &Path) -> Result<std::fs::File, String> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o
        .open(path)
        .map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: flock on a descriptor this function owns; released when
        // the returned file closes.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(format!(
                "{} could not be locked: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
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
fn steer(
    h: &Host<'_>,
    m: &Machine<'_>,
    asker: &Asker<'_>,
    revoked: bool,
    session: &str,
    deliver: Deliver<'_>,
    made: impl FnOnce(gruntas_client::protocol::Origin) -> super::god::inbox::Steer,
) -> HostAnswer {
    let person = match teammate::member(m, asker) {
        Ok(p) => p,
        Err((refusal, line)) => return HostAnswer::refused(refusal.code(), line),
    };
    let starter = hosted(h.sessions, session).and_then(|x| x.root());
    if revoked || !teammate::reaches(Reacher::Teammate(&person.root), starter.as_ref()) {
        return HostAnswer::refused(
            "not_your_session",
            format!(
                "{} has no session {session} of yours. You reach only the sessions you started there",
                h.name
            ),
        );
    }
    let origin = gruntas_client::protocol::Origin {
        kind: gruntas_client::protocol::OriginKind::Person,
        session_id: None,
        device: Some(person.name.clone()),
        attendance: None,
        via: None,
        role: None,
    };
    deliver(session, made(origin))
}

/// The machine's revocation sweep (R-CLU-15): each person in `running`
/// looked at again against `m`, then each turn of a person whose access
/// ended `STOP_AFTER` or more ago interrupted through `interrupt` and
/// logged. The lines logged, in order.
pub fn stop_due(
    m: &Machine<'_>,
    revocations: &mut Revocations,
    running: &[(Turn, String)],
    interrupt: &dyn Fn(&str),
) -> Vec<String> {
    let held: Vec<([u8; 32], String)> = running
        .iter()
        .map(|(t, user)| (t.teammate, user.clone()))
        .collect();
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

/// What a teammate's session reaches (option a), as an allow list: kept
/// out of what every fenced session is (`launch::hidden`: gruntas's home
/// wherever it is, and the daemon's runtime directory), the owner's whole
/// `home`, each of `from` (the clone the job came through, and the
/// worktrees root, where every task's worktree and repository is made)
/// and the ssh agent's socket `env` names — each whole, so what is made
/// in one after the turn starts (another task's worktree, a file in the
/// home) is hidden as well — and inside them reading back only `keep`
/// (its worktree and the git directories of the repository of its own it
/// was made from, `worktree::apart`) and the toolchain the home holds
/// (`TOOLCHAIN`). Each path as spelled and as it leads, where a link is on
/// the way (`/home` → `/var/home`, macOS's `/var` → `/private/var`): a
/// rule may be matched as either. The backend's own sandbox holds it to
/// these (`TurnContext::fence`); its own process, which runs outside that,
/// keeps its state where it always does.
pub fn sandbox(
    gruntas_home: &Path,
    home: Option<&Path>,
    env: &dyn Fn(&str) -> String,
    keep: &[std::path::PathBuf],
    from: &[std::path::PathBuf],
) -> crate::launch::Fence {
    let mut roots: Vec<std::path::PathBuf> = crate::launch::hidden(gruntas_home, env);
    if let Some(h) = home {
        roots.push(h.to_path_buf());
        roots.extend(CREDENTIALS.iter().map(|c| h.join(c)));
    }
    roots.extend(from.iter().cloned());
    let agent = env("SSH_AUTH_SOCK");
    if Path::new(&agent).is_absolute() {
        roots.push(agent.into());
    }
    let open = spellings(keep, &roots);
    // All of `keep` but its first, the worktree's top, are git directories
    // (`reach`).
    let gits = spellings(keep.get(1..).unwrap_or_default(), &roots);
    // One inside another hidden one goes: the outer holds it, and Codex's
    // sandbox can't hide a path inside one it already hid.
    let hidden = spellings(&roots, &roots);
    let hidden: Vec<std::path::PathBuf> = hidden
        .iter()
        .filter(|h| !hidden.iter().any(|o| o != *h && h.starts_with(o)))
        .cloned()
        .collect();
    // The toolchain in the home: none that is, or holds, something hidden
    // but the home itself.
    let tools: Vec<std::path::PathBuf> = home
        .map(|h| {
            TOOLCHAIN
                .iter()
                .map(|t| h.join(t))
                .filter(|t| t.is_dir())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|t| {
            !roots
                .iter()
                .any(|r| Some(r.as_path()) != home && (r.starts_with(t) || t.starts_with(r)))
        })
        .collect();
    let tools = spellings(&tools, &roots);
    crate::launch::Fence {
        hidden,
        open,
        gits,
        tools,
    }
}

/// Each of `paths` as given and as it leads; and, under each of `roots`
/// spelled through a link, as spelled through it too.
fn spellings(
    paths: &[std::path::PathBuf],
    roots: &[std::path::PathBuf],
) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = Vec::new();
    let mut add = |p: std::path::PathBuf| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    for p in paths {
        let real = p.canonicalize().unwrap_or_else(|_| p.clone());
        add(p.clone());
        add(real.clone());
        for r in roots {
            let r_real = r.canonicalize().unwrap_or_else(|_| r.clone());
            if &r_real != r
                && let Ok(rest) = real.strip_prefix(&r_real)
            {
                add(r.join(rest));
            }
        }
    }
    out
}

/// Where a home keeps the toolchain a task builds and runs its code with,
/// and nothing of the owner's logins: compilers, interpreters, version
/// managers' installs and shims, and the packages they fetched — never
/// `.cargo` whole (`credentials.toml`), nor a version manager's own
/// config, which may hold secrets in its environment.
const TOOLCHAIN: [&str; 22] = [
    ".cargo/bin",
    ".cargo/registry",
    ".cargo/git",
    ".rustup",
    ".local/bin",
    ".local/share/mise/installs",
    ".local/share/mise/shims",
    ".local/state/mise",
    ".nvm/versions",
    ".volta/bin",
    ".volta/tools",
    ".bun/bin",
    ".deno/bin",
    ".pyenv/versions",
    ".pyenv/shims",
    ".rbenv/versions",
    ".rbenv/shims",
    ".asdf/installs",
    ".asdf/shims",
    "go/bin",
    "go/pkg/mod",
    ".sdkman/candidates",
];

/// What a teammate's session at `cwd` must still reach: the top of its
/// worktree, the git directory it shares with the clone it was made from,
/// and the worktree's own directory in it. Asked once, of the worktree the
/// owner just made (`Hosted::reach`).
pub fn reach(cwd: &Path) -> Vec<std::path::PathBuf> {
    let git = |args: &[&str]| {
        gruntas_api::git::query(cwd)
            .ok()?
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| std::path::PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
    };
    let canon = |p: std::path::PathBuf| p.canonicalize().unwrap_or(p);
    let mut keep = vec![canon(
        git(&["rev-parse", "--show-toplevel"]).unwrap_or_else(|| cwd.to_path_buf()),
    )];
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
    let [top, common, gitdir] = reach else {
        return Err("the task's repository is not recorded".into());
    };
    let bad = |what: &str| {
        Err(format!(
            "the task changed its repository's {what}, so gruntas does not read it"
        ))
    };
    let canon = |p: &Path| p.canonicalize().ok();
    let dot_git = top.join(".git");
    if !std::fs::symlink_metadata(&dot_git).is_ok_and(|m| m.is_file()) {
        return bad(".git");
    }
    let pointed = |file: &Path, key: &str, base: &Path| -> Option<std::path::PathBuf> {
        let text = std::fs::read_to_string(file).ok()?;
        let at =
            std::path::PathBuf::from(text.trim().strip_prefix(key).unwrap_or(text.trim()).trim());
        canon(&if at.is_absolute() { at } else { base.join(at) })
    };
    if pointed(&dot_git, "gitdir:", top).as_ref() != canon(gitdir).as_ref()
        || canon(gitdir).is_none()
    {
        return bad(".git file");
    }
    if pointed(&gitdir.join("commondir"), "", gitdir).as_ref() != canon(common).as_ref() {
        return bad("commondir");
    }
    // A `commondir` in the repository itself would lead git run there
    // (`worktree::drop_apart`) to another one, the owner's clone included.
    for f in [
        "commondir",
        "objects/info/alternates",
        "objects/info/http-alternates",
        "info/grafts",
        "refs/replace",
    ] {
        if std::fs::symlink_metadata(common.join(f)).is_ok() {
            return bad(f);
        }
    }
    if std::fs::read_to_string(common.join("packed-refs"))
        .is_ok_and(|r| r.contains("refs/replace/"))
    {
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
const CREDENTIALS: [&str; 7] = [
    ".gitconfig",
    ".git-credentials",
    ".config/git",
    ".config/gh",
    ".ssh",
    ".netrc",
    ".gnupg",
];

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
pub fn keep(
    sessions: &Path,
    h: &Hosted,
    grant: &teammate::SessionGrant,
    signer: &str,
) -> Result<(), String> {
    let session = &grant.session;
    host(sessions, session, h)?;
    let dir = sessions.join(session);
    let bytes = serde_json::to_vec(&Kept {
        grant: grant.clone(),
        signer: signer.to_string(),
    })
    .map_err(|e| e.to_string())?;
    let (tmp, to) = (dir.join(format!("{GRANT}.tmp")), dir.join(GRANT));
    private_write(&tmp, &bytes)
        .and_then(|()| std::fs::rename(&tmp, &to))
        .map_err(|e| format!("{} could not be written: {e}", to.display()))
}

#[cfg(unix)]
fn private_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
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
    let Some(h) = hosted(sessions, session) else {
        return Ok(());
    };
    let refused = |why: String| {
        format!(
            "session {session} is {}'s, a teammate's, and {why}, so it is not published",
            h.name
        )
    };
    let kept: Kept = std::fs::read(sessions.join(session).join(GRANT))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| refused("its grant can't be read".into()))?;
    let key = kept
        .grant
        .key()
        .ok_or_else(|| refused("its grant's key is not 64 hex digits".into()))?;
    if h.workspace.is_empty() || h.user.is_empty() || kept.grant.session != session {
        return Err(refused("its record does not name whose it is".into()));
    }
    let owner = o.own_api().clone();
    o.api = std::sync::Arc::new(owner.holder_for(&h.workspace, &h.user));
    o.grant = Some(super::host::Granted {
        keys: e2e::SessionKeys::from(key),
        wrapped: kept.grant.wrapped.to_ascii_lowercase(),
        signature: kept.grant.signature,
        signer: kept.signer,
        owner,
    });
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
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<String, (Turn, String, String)>> {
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
        r.insert(
            session.clone(),
            (t, user.to_string(), workspace.to_string()),
        );
        Some(Held(self, session))
    }

    /// Teammate slots in use.
    pub fn in_use(&self) -> u32 {
        u32::try_from(self.lock().len()).unwrap_or(u32::MAX)
    }

    /// The turns running in `workspace`, each with its person's user id.
    pub fn in_workspace(&self, workspace: &str) -> Vec<(Turn, String)> {
        self.lock()
            .values()
            .filter(|(_, _, ws)| ws == workspace)
            .map(|(t, user, _)| (t.clone(), user.clone()))
            .collect()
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
    let kept: std::collections::BTreeMap<String, u64> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    Revocations::from_entries(
        kept.into_iter()
            .filter_map(|(r, at)| Some((e2e::unhex(&r)?.try_into().ok()?, at))),
    )
}

/// `r` kept for the next start, said once when it can't be.
pub fn keep_revocations(home: &Path, r: &Revocations) {
    let kept: std::collections::BTreeMap<String, u64> =
        r.entries().map(|(root, at)| (e2e::hex(root), at)).collect();
    if let Err(e) = write_private_json(&home.join("teammates").join("revocations.json"), &kept) {
        eprintln!(
            "gruntas: the teammates whose access ended could not be kept, so a restart would give their running turns 10 more minutes: {e}"
        );
    }
}

/// How long an answered teammate's command is remembered: as long as the
/// registry may deliver it again (10 minutes, then an hour's grace).
pub const ANSWERED_FOR: u64 = 70 * 60;

/// The answer sealed for teammate's command `id`, when this machine gave
/// it in the last `ANSWERED_FOR` (`teammates/answered.json`).
pub fn answered(home: &Path, id: &str, now: u64) -> Option<Vec<u8>> {
    let (at, sealed) = read_answered(home).remove(id)?;
    (now < at.saturating_add(ANSWERED_FOR))
        .then(|| e2e::unhex(&sealed))
        .flatten()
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
    std::fs::read(home.join("teammates").join("answered.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_private_json(path: &Path, v: &impl Serialize) -> Result<(), String> {
    crate::log::private_dir(path.parent().expect("a parent")).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    private_write(&tmp, &bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{} could not be written: {e}", path.display()))
}

/// A turn of `session` ended on this machine: when it is a teammate's, its
/// spend goes on the owner's ledger (R-CLU-24, `spend::record`).
pub fn turn_ended(home: &Path, sessions: &Path, session: &str, spend: &crate::budget::Spend) {
    let Some(h) = hosted(sessions, session) else {
        return;
    };
    let turn = crate::spend::Turn::of(&h.teammate, &h.name, &h.instance, session, spend);
    if let Err(e) = crate::spend::record(home, &turn) {
        eprintln!(
            "gruntas: {}'s turn in session {session} could not be put on the spend ledger: {e}",
            h.name
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An owner's machine as a teammate's task finds it: a home with git
    /// credentials, a toolchain and a clone in it, gruntas's home elsewhere,
    /// the task's worktree and repository of its own in the worktrees root
    /// and another task's beside them, and an owner's clone outside the home.
    struct Machine {
        root: std::path::PathBuf,
        home: std::path::PathBuf,
        gruntas: std::path::PathBuf,
        wts: std::path::PathBuf,
        worktree: std::path::PathBuf,
        own: std::path::PathBuf,
        clone: std::path::PathBuf,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            let root = std::env::temp_dir()
                .join(format!("gruntas-teammate-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let home = root.join("home");
            let wts = home.join(".local/share/gruntas/worktrees");
            let m = Machine {
                gruntas: root.join("elsewhere/.gruntas"),
                worktree: wts.join("0123456789abcdef/app-1"),
                own: wts.join("apart/aa.git"),
                clone: root.join("srv/app"),
                wts,
                home,
                root,
            };
            for d in [
                &m.home.join(".ssh"),
                &m.gruntas,
                &m.worktree,
                &m.own.join("objects"),
                &m.own.join("worktrees/app-1"),
                &m.wts.join("fedcba9876543210/app-2"),
                &m.wts.join("apart/bb.git/objects"),
                &m.clone.join(".git/objects"),
                &m.home.join("code/app/.git/objects"),
                &m.home.join(".aws"),
                &m.home.join(".cargo/bin"),
                &m.home.join(".rustup/toolchains"),
            ] {
                std::fs::create_dir_all(d).unwrap();
            }
            std::fs::write(
                m.home.join(".git-credentials"),
                "https://maya:token@github.com\n",
            )
            .unwrap();
            std::fs::write(m.home.join(".cargo/credentials.toml"), "token = \"x\"\n").unwrap();
            std::fs::write(m.own.join("config"), "[core]\n\tbare = true\n").unwrap();
            std::fs::write(m.own.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            std::fs::write(
                m.own.join("worktrees/app-1/HEAD"),
                "0000000000000000000000000000000000000000\n",
            )
            .unwrap();
            std::fs::write(m.own.join("worktrees/app-1/commondir"), "../..\n").unwrap();
            m
        }

        fn env(&self) -> impl Fn(&str) -> String + use<> {
            let (user, agent) = (
                self.home.display().to_string(),
                self.root.join("agent.sock").display().to_string(),
            );
            move |k: &str| match k {
                "HOME" => user.clone(),
                "SSH_AUTH_SOCK" => agent.clone(),
                _ => String::new(),
            }
        }

        fn fence(&self) -> crate::launch::Fence {
            let keep = [
                self.worktree.clone(),
                self.own.clone(),
                self.own.join("worktrees/app-1"),
            ];
            sandbox(
                &self.gruntas,
                Some(&self.home),
                &self.env(),
                &keep,
                &[
                    self.clone.clone(),
                    self.clone.join(".git"),
                    self.wts.clone(),
                ],
            )
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_teammates_session_reaches_its_own_worktree_and_the_toolchain_and_nothing_else_of_the_owners()
     {
        let m = Machine::new("sandbox");
        let fence = m.fence();
        let (home, wts) = (&m.home, &m.wts);
        for h in [
            home.join(".gitconfig"),
            home.join(".git-credentials"),
            home.join(".ssh/id_ed25519"),
            home.join(".config/gh"),
            home.join(".gruntas"),
            m.gruntas.clone(),
            m.root.join("agent.sock"),
            home.join(".aws/credentials"),
            wts.join("fedcba9876543210/app-2/src"),
            wts.join("apart/bb.git/objects"),
            home.join("code/app/.git/objects/pack"),
            m.clone.join(".git/objects/pack"),
            m.clone.join("src"),
            home.join(".cargo/credentials.toml"),
            home.join(".cargo/config.toml"),
        ] {
            assert!(!fence.reaches(&h), "{} is in reach: {fence:?}", h.display());
        }
        for seen in [
            m.worktree.join("src/main.rs"),
            m.own.join("objects"),
            m.own.join("worktrees/app-1/HEAD"),
            home.join(".cargo/bin/cargo"),
            home.join(".rustup/toolchains/stable"),
            std::path::PathBuf::from("/usr/bin/sh"),
        ] {
            assert!(
                fence.reaches(&seen),
                "{} is not in reach: {fence:?}",
                seen.display()
            );
        }
        // What is made after the turn starts is hidden too: the fence holds
        // the home and the worktrees root whole, and names nothing in them
        // but what it reads back.
        let (late, next) = (home.join("notes.txt"), wts.join("apart/cc.git"));
        std::fs::write(&late, "made mid-turn").unwrap();
        std::fs::create_dir_all(next.join("objects")).unwrap();
        std::fs::create_dir_all(wts.join("9999999999999999/app-3")).unwrap();
        for h in [
            late.clone(),
            next.join("objects"),
            wts.join("9999999999999999/app-3/src"),
        ] {
            assert!(!fence.reaches(&h), "{} is in reach", h.display());
        }
        // A link in the worktree leads only where the task could go itself,
        // its `..` taken either way.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&late, m.worktree.join("notes")).unwrap();
            std::os::unix::fs::symlink(home, m.worktree.join("home")).unwrap();
            for h in [
                m.worktree.join("notes"),
                m.worktree.join("home/.ssh"),
                m.worktree.join("home/new-file"),
                m.worktree.join("src/../home/.aws"),
            ] {
                assert!(!fence.reaches(&h), "{} is in reach", h.display());
            }
        }
    }

    #[test]
    fn each_backends_sandbox_holds_the_allow_list() {
        let m = Machine::new("backends");
        let fence = m.fence();
        // Claude Code: the home denied whole, the worktree and the toolchain
        // read back; no `Read` rule that would win over the worktree's.
        let claude = crate::launch::claude_fence(&fence);
        assert_eq!(claude["sandbox"]["failIfUnavailable"], true);
        let fs = &claude["sandbox"]["filesystem"];
        let has = |v: &serde_json::Value, p: &std::path::Path| {
            v.as_array()
                .unwrap()
                .iter()
                .any(|x| x.as_str() == Some(&*p.display().to_string()))
        };
        assert!(
            has(&fs["denyRead"], &m.home)
                && has(&fs["allowRead"], &m.worktree)
                && has(&fs["allowRead"], &m.own)
                && has(&fs["allowRead"], &m.home.join(".cargo/bin")),
            "{claude}"
        );
        let rules: Vec<&str> = claude["permissions"]["deny"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r.as_str())
            .collect();
        assert!(
            !rules
                .iter()
                .any(|r| r.contains(&*format!("/{}/**", m.home.display()))),
            "{rules:?}"
        );
        // Claude Code's own check (its file tools, an `@` mention) still
        // meets a rule for each entry there at launch off the way in.
        for p in [
            m.home.join(".ssh"),
            m.home.join(".cargo/credentials.toml"),
            m.wts.join("fedcba9876543210"),
            m.wts.join("apart/bb.git"),
        ] {
            assert!(
                rules.contains(&&*format!("Read(/{}/**)", p.display())),
                "{} has no rule: {rules:?}",
                p.display()
            );
        }
        let launch = crate::claude::Launch {
            model: "m".into(),
            resume: None,
            effort: None,
            plan: false,
            disallowed: Vec::new(),
            mcp: Vec::new(),
            fence: Some(fence.clone()),
            foreign: true,
            sources: None,
            repo_settings: None,
            instructions: None,
            lowest: false,
        };
        let args = crate::claude::args(&launch, &[]);
        let settings: serde_json::Value =
            serde_json::from_str(&args[args.iter().position(|a| a == "--settings").unwrap() + 1])
                .unwrap();
        let gruntas = m.gruntas.display().to_string();
        assert!(
            settings["permissions"]["deny"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p.as_str() == Some(&*format!("Read(/{gruntas})"))),
            "the path itself, not only what is under it"
        );
        // Codex: each hidden path `none`; the repository re-opened as a path
        // it writes, with everything in it read-only.
        let profile = crate::launch::codex_fence(&fence, &m.worktree, true).join(" ");
        for want in [
            format!("\"{}\"=\"none\"", m.home.display()),
            format!("\"{}\"=\"write\"", m.own.display()),
            format!("\"{}\"=\"read\"", m.own.join("config").display()),
        ] {
            assert!(profile.contains(&want), "{want} not in {profile}");
        }
        assert!(
            !profile.contains(".cargo/bin"),
            "a toolchain Codex could only write stays hidden: {profile}"
        );
        assert!(
            !profile.contains(&format!(
                "\"{}\"=\"read\"",
                m.worktree.join("build.sh").display()
            )),
            "the project is written whole where the mode writes: {profile}"
        );
    }

    #[test]
    fn claudes_own_tools_are_held_to_the_allow_list() {
        let m = Machine::new("guard");
        let fence = m.fence();
        // Claude's own tools, which run outside its sandbox, held to it by
        // the fence guard.
        let call = |tool: &str, args: serde_json::Value| {
            crate::claude::fence_guard(
                &fence,
                &m.worktree,
                &serde_json::json!({"tool_name": tool, "tool_input": args}),
            )
        };
        let denied = |v: serde_json::Value| v["hookSpecificOutput"]["permissionDecision"] == "deny";
        std::fs::write(m.home.join("late.txt"), "made mid-turn").unwrap();
        let cases: Vec<(bool, &str, serde_json::Value)> = vec![
            (
                true,
                "Read",
                serde_json::json!({"file_path": m.home.join("late.txt")}),
            ),
            (
                true,
                "Read",
                serde_json::json!({"file_path": "../../../../../.git-credentials"}),
            ),
            (
                true,
                "Grep",
                serde_json::json!({"pattern": "token", "path": m.wts}),
            ),
            (
                true,
                "Glob",
                serde_json::json!({"pattern": format!("{}/**/*.txt", m.home.display())}),
            ),
            (
                false,
                "Edit",
                serde_json::json!({"file_path": "src/main.rs"}),
            ),
            (false, "Grep", serde_json::json!({"pattern": "fn main"})),
            (
                false,
                "Read",
                serde_json::json!({"file_path": m.home.join(".cargo/bin/cargo")}),
            ),
            // A `~`, which Claude Code takes from the home; a glob climbing out;
            // any tool that names a path, not only the file tools.
            (
                true,
                "Read",
                serde_json::json!({"file_path": "~/.ssh/id_ed25519"}),
            ),
            (
                true,
                "Glob",
                serde_json::json!({"pattern": "../../../../.ssh/*"}),
            ),
            (
                true,
                "SomeNewTool",
                serde_json::json!({"path": m.home.join(".aws")}),
            ),
            (
                true,
                "Glob",
                serde_json::json!({"pattern": "/hom?/*/.ssh/*"}),
            ),
            (
                true,
                "Grep",
                serde_json::json!({"pattern": "x", "glob": "../../*"}),
            ),
            // Blanks Claude Code trims before it looks the path up.
            (
                true,
                "Grep",
                serde_json::json!({"pattern": "token", "path": format!(" {}", m.home.display())}),
            ),
            (
                true,
                "Grep",
                serde_json::json!({"pattern": "token", "path": " ~/"}),
            ),
            // A file another tool reads itself.
            (
                true,
                "Workflow",
                serde_json::json!({"scriptPath": m.home.join("run.js")}),
            ),
            // Nothing writes the repository's git directory gruntas's own git
            // reads later, nor, through a tool it doesn't know, the toolchain.
            (
                true,
                "Write",
                serde_json::json!({"file_path": m.own.join("config")}),
            ),
            (
                true,
                "Write",
                serde_json::json!({"file_path": m.own.join("worktrees/app-1/commondir")}),
            ),
            (
                true,
                "SomeNewTool",
                serde_json::json!({"path": m.home.join(".cargo/bin/cargo")}),
            ),
            (
                false,
                "Read",
                serde_json::json!({"file_path": m.own.join("config")}),
            ),
            (
                true,
                "Grep",
                serde_json::json!({"pattern": ".", "path": format!("\u{feff}{}", m.home.display())}),
            ),
            (
                true,
                "LSP",
                serde_json::json!({"filePath": m.home.join(".ssh/id_ed25519")}),
            ),
        ];
        for (refused, tool, args) in cases {
            assert_eq!(denied(call(tool, args.clone())), refused, "{tool} {args}");
        }
        // A worktree that looks like a git directory is still written.
        std::fs::write(m.worktree.join("HEAD"), "").unwrap();
        std::fs::create_dir_all(m.worktree.join("objects")).unwrap();
        assert!(!denied(call(
            "Write",
            serde_json::json!({"file_path": "src/new.rs"})
        )));
        // The toolchain is read, never written.
        assert!(denied(call(
            "Write",
            serde_json::json!({"file_path": m.home.join(".cargo/bin/cargo")})
        )));
        assert!(!denied(call(
            "Write",
            serde_json::json!({"file_path": "src/new.rs"})
        )));
        // A dangling link the task made leads where a write through it lands.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(m.home.join(".cargo/config.toml"), m.worktree.join("x"))
                .unwrap();
            assert!(denied(call("Write", serde_json::json!({"file_path": "x"}))));
            assert!(denied(call("Read", serde_json::json!({"file_path": "x"}))));
            // A relative path is taken from where Claude Code's shell is
            // now (the hook's `cwd`, after a `cd` in the worktree), not
            // from where the session started: a link there to the home is
            // refused, though the same name at the top is not there at all.
            let sub = m.worktree.join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            std::os::unix::fs::symlink(m.home.join("late.txt"), sub.join("y")).unwrap();
            let at = |cwd: &std::path::Path, tool: &str, args: serde_json::Value| {
                crate::claude::fence_guard(
                    &fence,
                    &m.worktree,
                    &serde_json::json!({"tool_name": tool, "tool_input": args, "cwd": cwd}),
                )
            };
            assert!(
                !denied(call("Read", serde_json::json!({"file_path": "y"}))),
                "nothing at the top: the case below proves the cwd"
            );
            assert!(denied(at(
                &sub,
                "Read",
                serde_json::json!({"file_path": "y"})
            )));
            assert!(denied(at(
                &sub,
                "Write",
                serde_json::json!({"file_path": "y"})
            )));
            assert!(!denied(at(
                &sub,
                "Write",
                serde_json::json!({"file_path": "new.rs"})
            )));
            // A shell outside the fence (it can't be, but the input says so):
            // refused, whatever the path.
            assert!(denied(at(
                &m.home,
                "Read",
                serde_json::json!({"file_path": "late.txt"})
            )));
            assert!(denied(at(
                &m.home,
                "Grep",
                serde_json::json!({"pattern": "x"})
            )));
            assert!(denied(at(
                std::path::Path::new("rel"),
                "Read",
                serde_json::json!({"file_path": "src/main.rs"})
            )));
        }
    }

    /// The allow list as Codex's own sandbox holds it, end to end: run
    /// where Codex is installed (`codex sandbox`, Linux), else skipped. A
    /// file and a second task's repository made after the fence is drawn
    /// are unreadable; the task still reads its repository and builds and
    /// runs its code.
    #[cfg(target_os = "linux")]
    #[test]
    fn codexs_sandbox_hides_what_is_made_mid_turn_and_runs_the_task() {
        let m = Machine::new("codex");
        // Codex's own config kept out of it: a home of its own.
        let codex_home = m.root.join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        let codex = || {
            let mut c = std::process::Command::new("codex");
            c.env("CODEX_HOME", &codex_home).arg("sandbox");
            c
        };
        // Where Codex or its sandbox can't run here (not installed, no user
        // namespaces), there is nothing to hold it to.
        if !codex()
            .args(["--", "true"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            eprintln!("codex's sandbox does not run here: skipped");
            return;
        }
        std::fs::write(
            m.worktree.join("build.sh"),
            "printf 'built\\n' > out.txt && cat out.txt\n",
        )
        .unwrap();
        let fence = m.fence();
        // Made mid-turn, after the fence was drawn.
        std::fs::write(m.home.join("notes.txt"), "secret").unwrap();
        let next = m.wts.join("apart/cc.git");
        std::fs::create_dir_all(next.join("objects")).unwrap();
        std::fs::write(next.join("config"), "theirs").unwrap();
        let script = format!(
            "sh build.sh; cat {cfg} >/dev/null && echo own-config; echo x >> {cfg} 2>/dev/null || echo config-read-only; cat {notes} 2>/dev/null || echo notes-hidden; cat {next} 2>/dev/null || echo next-hidden; ls -a {wts} {wts}/apart 2>&1",
            cfg = m.own.join("config").display(),
            notes = m.home.join("notes.txt").display(),
            next = next.join("config").display(),
            wts = m.wts.display()
        );
        let out = codex()
            .args(crate::launch::codex_fence(&fence, &m.worktree, true))
            .args(["--", "sh", "-c", &script])
            .current_dir(&m.worktree)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines[..5],
            [
                "built",
                "own-config",
                "config-read-only",
                "notes-hidden",
                "next-hidden"
            ],
            "{said}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // In the worktrees root, only the way to the task's own: no other
        // task's, made before the turn or during it.
        assert!(
            !said.contains("fedcba9876543210")
                && !said.contains("bb.git")
                && !said.contains("cc.git")
                && said.contains("aa.git"),
            "{said}"
        );
    }

    #[test]
    fn a_teammates_backend_inherits_no_credential_but_its_own_login() {
        let vars = [
            "GH_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "SSH_AUTH_SOCK",
            "DATABASE_URL",
            "OP_SESSION_acme",
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "PATH",
            "HOME",
            "GRUNTAS_PORT_BASE",
        ];
        let gone = crate::launch::secret_env(vars.iter().map(|s| s.to_string()));
        assert_eq!(
            gone,
            [
                "GH_TOKEN",
                "AWS_SECRET_ACCESS_KEY",
                "SSH_AUTH_SOCK",
                "DATABASE_URL",
                "OP_SESSION_acme"
            ]
        );
    }

    #[test]
    fn a_restart_keeps_the_losses_and_the_answered_commands() {
        let home =
            std::env::temp_dir().join(format!("gruntas-teammate-kept-{}", std::process::id()));
        let r = Revocations::from_entries([([7; 32], 1000)]);
        keep_revocations(&home, &r);
        assert_eq!(revocations(&home), r, "the loss's time, not the restart's");
        remember(&home, "c1", b"sealed", 1000).unwrap();
        assert_eq!(
            answered(&home, "c1", 1000 + ANSWERED_FOR - 1).as_deref(),
            Some(&b"sealed"[..])
        );
        assert_eq!(
            answered(&home, "c1", 1000 + ANSWERED_FOR),
            None,
            "past what the registry delivers again"
        );
        assert_eq!(answered(&home, "c2", 1000), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_teammate_slot_is_held_while_the_turn_runs() {
        let running = Running::default();
        let turn = |s: &str| Turn {
            session: s.into(),
            teammate: [1; 32],
            name: "Dana".into(),
        };
        let one = running.hold(turn("a"), "u", "w").unwrap();
        assert!(
            running.hold(turn("a"), "u", "w").is_none(),
            "one slot per session"
        );
        let two = running.hold(turn("b"), "u", "w").unwrap();
        assert_eq!(
            (
                running.in_use(),
                running.in_workspace("w").len(),
                running.in_workspace("x").len()
            ),
            (2, 2, 0)
        );
        drop(one);
        assert_eq!(running.in_use(), 1);
        drop(two);
        assert_eq!(running.in_use(), 0);
    }

    #[test]
    fn a_session_with_no_teammate_record_is_the_owners() {
        let root =
            std::env::temp_dir().join(format!("gruntas-teammate-hosted-{}", std::process::id()));
        let id = "00000001-0000-7000-8000-000000000000";
        assert!(hosted(&root, id).is_none());
        let h = Hosted {
            teammate: "ab".repeat(32),
            user: "u".into(),
            name: "Dana".into(),
            workspace: "w".into(),
            instance: "work-api".into(),
            reach: Vec::new(),
            from: Vec::new(),
        };
        host(&root, id, &h).unwrap();
        assert_eq!(hosted(&root, id), Some(h));
        // One that does not read is still a teammate's, whom no one reaches.
        std::fs::write(root.join(id).join(HOSTED), "not json").unwrap();
        assert_eq!(hosted(&root, id).and_then(|h| h.root()), None);
        assert!(hosted(&root, "../etc").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A home whose `.local/share` is a link elsewhere (a dotfiles setup):
    /// the worktree under it is read back, not denied with the link.
    #[cfg(unix)]
    #[test]
    fn a_worktree_under_a_linked_directory_in_the_home_stays_readable() {
        let root = std::env::temp_dir().join(format!(
            "gruntas-teammate-linked-share-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let (home, data) = (root.join("home"), root.join("data/share"));
        std::fs::create_dir_all(home.join(".local")).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(data.join("gruntas/worktrees/0123/app-1")).unwrap();
        std::os::unix::fs::symlink(&data, home.join(".local/share")).unwrap();
        let wts = home.join(".local/share/gruntas/worktrees");
        let keep = wts.join("0123/app-1").canonicalize().unwrap();
        let fence = sandbox(
            &root.join(".gruntas"),
            Some(&home),
            &|_: &str| String::new(),
            std::slice::from_ref(&keep),
            std::slice::from_ref(&wts),
        );
        let rules = crate::launch::claude_fence(&fence)["permissions"]["deny"].to_string();
        for spelled in [home.join(".local/share"), wts.clone(), wts.join("0123")] {
            assert!(
                !rules.contains(&format!("\"Read(/{}/**)\"", spelled.display())),
                "{} denied: {rules}",
                spelled.display()
            );
        }
        assert!(
            rules.contains(&format!("\"Read(/{}/**)\"", home.join(".ssh").display())),
            "{rules}"
        );
        assert!(fence.reaches(&wts.join("0123/app-1/src/main.rs")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A clone reached through a link (macOS's `/var` is `/private/var`) is
    /// hidden as it is spelled and as it resolves, and the worktree read
    /// back under both: a rule may match either.
    #[cfg(unix)]
    #[test]
    fn a_clone_reached_through_a_link_is_hidden_and_the_worktree_read_back_under_both_spellings() {
        // The temp directory resolved first (macOS's is under `/var`, itself
        // a link), so the only link here is the one this test makes.
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("gruntas-teammate-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (real, link) = (root.join("private/srv"), root.join("srv"));
        std::fs::create_dir_all(real.join("app/.git/objects")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let clone = link.join("app");
        // The task's worktree, as `reach` reads it (resolved), in a
        // worktrees root named through the link.
        std::fs::create_dir_all(real.join("wts/0123/app-1")).unwrap();
        let keep = real.canonicalize().unwrap().join("wts/0123/app-1");
        let fence = sandbox(
            &root.join(".gruntas"),
            None,
            &|_: &str| String::new(),
            std::slice::from_ref(&keep),
            &[clone.clone(), clone.join(".git"), link.join("wts")],
        );
        for p in [
            clone.join(".git/objects/pack"),
            real.join("app/.git/objects/pack"),
            clone.join("src"),
            link.join("wts/9999/app-2"),
            real.join("wts/9999/app-2"),
        ] {
            assert!(
                fence.hidden.iter().any(|h| p.starts_with(h)),
                "{} is not hidden: {fence:?}",
                p.display()
            );
        }
        for p in [keep.clone(), link.join("wts/0123/app-1")] {
            assert!(
                fence.open.contains(&p),
                "{} is not read back: {fence:?}",
                p.display()
            );
        }
        // Claude Code's own rules leave the worktree, reached through the
        // link, alone.
        let rules = crate::launch::claude_fence(&fence)["permissions"]["deny"].to_string();
        assert!(
            !rules.contains(&format!("\"Read(/{}/**)\"", link.display()))
                && !rules.contains(&format!("\"Read(/{}/**)\"", link.join("wts").display())),
            "{rules}"
        );
        // Codex writes the project whole, whichever spelling the session's
        // directory has.
        std::fs::write(keep.join("main.rs"), "").unwrap();
        for cwd in [keep.clone(), link.join("wts/0123/app-1")] {
            let profile = crate::launch::codex_fence(&fence, &cwd, true).join(" ");
            assert!(!profile.contains("main.rs"), "{profile}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
