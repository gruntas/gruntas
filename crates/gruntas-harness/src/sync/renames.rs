//! Renaming a machine and changing its aliases (the machine names spec,
//! D9–D11; R-NAME-7, R-NAME-8, R-NAME-9): `gruntas machines rename|alias`
//! and gruntas_rename/gruntas_alias, which share `change`.
//!
//! **The rename setting** (D10, R-NAME-8): a person's change, at a terminal
//! or anywhere, always goes through. An agent's is held to this machine's
//! `rename` setting, in the global config beside `steer` and `decide`, with
//! their values and read as they are (`steer::read_key`: none named is the
//! default, one that can't be read the strictest):
//!
//! - `children`: from a session the person started (its start record names
//!   no session that started it). Positive evidence only: a session with no
//!   start record here (a plugin's Claude Code or Codex session, which
//!   gruntas registers but did not start) is never taken as started;
//! - `attended` (the default, attended-or-started): from such a session, or
//!   from one the person is attending;
//! - `any`: from any session.
//!
//! Off that, the change is checked against the record now (so the person is
//! never asked for one that can't be made) and becomes a decision on the
//! session's own `machine-names/<session>` list (outside any project, so
//! on this machine alone), of kind `KIND`, and the
//! call returns at once saying so. The change waits beside the daemon's
//! lists (`PENDING`, one file per decision), and the daemon that rules on
//! the answer applies it (`answered`): a person's answer alone, never a
//! rule's or an agent's (`daemon::lists::Store::answer` refuses those), so
//! a prompt-injected agent cannot reroute the next delegated task quietly.
//!
//! **Audit** (D11, R-NAME-9): every change made rings the person
//! (`ring::Class::MachineName`) with `Applied::ring`'s words: who made it,
//! before and after; a browser's change, which no machine made, is rung by
//! the machine it renamed when its daemon next reads it (`ring_browser`).
//! Keeping the replaced handle as an alias for 7 days and
//! the one undo are the record's (`gruntas_client::machine_names`).

use super::chat::Spoken;
use super::machine_names::{self as kept, Me};
use super::shared_lists::Shared;
use crate::daemon::lists::{Claim, Store};
use crate::steer::{self, Setting};
use gruntas_client::lists::{
    Choice, Decision, DecisionState, ListState, NewDecision, Refusal, Resolution,
};
use gruntas_client::machine_names::{
    Applied, Change, Changed, ChangedBy, Entry, Machine, NameRefusal, Names, NamesError,
    ResolveError, Retired, handle,
};
use gruntas_client::protocol::{Attendance, Origin, OriginKind};
use gruntas_client::ring::{Class, Item};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// The setting's key in the global config (D10).
pub const KEY: &str = "rename";
/// The kind of the decision an agent's change opens: a person's alone to
/// answer.
pub const KIND: &str = "machine-name";
/// The key prefix of the per-session lists those decisions go on.
pub const LIST_PREFIX: &str = "machine-names/";
/// The directory beside the daemon's lists the asked changes wait in.
pub const PENDING: &str = "machine-names";
/// The first option, which makes the change.
const YES: &str = "Yes, make the change";
const NO: &str = "No";

/// The `rename` setting as the global config beside `sessions` names it:
/// `steer`'s values, `attended` by default, `children` when it can't be
/// read.
pub fn setting(sessions: &Path) -> Setting {
    steer::read_key(sessions, KEY)
}

/// Whether a change from `origin` goes through at once under `setting`
/// (D10); else why not, naming the setting and how a person changes it. A
/// person's always does.
pub fn judge(setting: Setting, origin: &Origin, sessions: &Path) -> Result<(), String> {
    let refuse = |who: &str| {
        Err(format!(
            "{who} may not change your machines' names without asking you. This machine's rename setting is {}. To change it, run this in a terminal:\n  gruntas config set rename <{}>",
            setting.name(),
            Setting::NAMES.join("|")
        ))
    };
    if origin.kind != OriginKind::Agent || setting == Setting::Any {
        return Ok(());
    }
    let Some(from) = origin.session_id.as_deref() else {
        return refuse("an agent with no session of its own");
    };
    if started_by_person(sessions, from) {
        return Ok(());
    }
    let unattended =
        origin.attendance == Some(Attendance::Unattended) || steer::unattended_here(sessions, from);
    match setting {
        Setting::Attended if !unattended => Ok(()),
        Setting::Attended => refuse(&format!(
            "session {from}, which runs unattended and which you did not start,"
        )),
        _ => refuse(&format!("session {from}, which you did not start,")),
    }
}

/// Whether the person started `session`: its start record here names no
/// session that started it, nor one it is a subagent of.
fn started_by_person(sessions: &Path, session: &str) -> bool {
    steer::start_of(sessions, session)
        .is_some_and(|s| s.parent.is_none() && s.subagent_of.is_none())
}

/// Who `origin` is, as the record keeps it: the person at this device, or
/// a session on it.
pub fn changed_by(device: &str, origin: &Origin) -> ChangedBy {
    match (origin.kind, &origin.session_id) {
        (OriginKind::Agent, session) => ChangedBy::Session {
            device: device.into(),
            session: session.clone().unwrap_or_default(),
        },
        _ => ChangedBy::Person {
            device: device.into(),
        },
    }
}

/// What a change came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Made, and rung.
    Applied(Box<Applied>),
    /// Waiting for the person's answer to `decision` (D10); nothing changed.
    Asked { decision: String, what: String },
}

impl Outcome {
    /// What the change says to whoever asked for it, naming the handle the
    /// name became (R-NAME-7), or the decision it waits on.
    pub fn message(&self) -> String {
        match self {
            Outcome::Applied(a) => a.message(),
            Outcome::Asked { decision, what } => format!(
                "This machine's rename setting holds the change for the person: decision {decision} asks them to allow it to {what}. Nothing changes until they answer it."
            ),
        }
    }
}

/// Why a change was neither made nor asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameError {
    /// The reference names no machine, or two (D8).
    Resolve(ResolveError),
    /// The record could not be read or written, or the change is refused.
    Names(NamesError),
    /// An agent with no session to hold a decision, off `any`.
    NotPermitted(String),
    /// The decision could not be opened.
    Lists(String),
}

impl RenameError {
    pub fn code(&self) -> &'static str {
        match self {
            RenameError::Resolve(e) => e.code(),
            RenameError::Names(NamesError::Name(n)) => n.code(),
            RenameError::Names(NamesError::Store(_)) => "store_unreachable",
            RenameError::Names(NamesError::Refused(_)) => "names_refused",
            RenameError::Names(NamesError::Unsealed(_)) => "names_unsealed",
            RenameError::Names(NamesError::Conflict { .. }) => "conflict",
            RenameError::NotPermitted(_) => "not_permitted",
            RenameError::Lists(_) => "lists_unwritable",
        }
    }
}

impl fmt::Display for RenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenameError::Resolve(e) => e.fmt(f),
            RenameError::Names(e) => e.fmt(f),
            RenameError::NotPermitted(why) => write!(
                f,
                "{why}; or run it at a terminal, or from a session gruntas knows, which asks you"
            ),
            RenameError::Lists(why) => {
                write!(f, "the decision asking you could not be opened: {why}")
            }
        }
    }
}

impl std::error::Error for RenameError {}

impl From<NamesError> for RenameError {
    fn from(e: NamesError) -> Self {
        RenameError::Names(e)
    }
}

impl From<NameRefusal> for RenameError {
    fn from(e: NameRefusal) -> Self {
        RenameError::Names(NamesError::Name(e))
    }
}

/// Where a change is made from.
pub struct Asking<'a> {
    pub me: &'a Me<'a>,
    /// Who asks for it: a person, or an agent and its session.
    pub origin: &'a Origin,
    /// The person's machines (`machine_names::roster`).
    pub machines: &'a [Machine],
    /// This machine's daemon directory: its lists, and the rings it sends.
    pub dir: &'a Path,
    /// The session logs, the global config beside them.
    pub sessions: &'a Path,
}

/// `change` to the machine `reference` names (D8), asked for from `a`:
/// made and rung when the rename setting lets it (D10, D11), else asked of
/// the person as a decision, nothing changed until they answer.
pub fn change(
    a: &Asking<'_>,
    reference: &str,
    change: &Change,
    now: Timestamp,
) -> Result<Outcome, RenameError> {
    let current = kept::refresh(a.me);
    if let Some(e @ NamesError::Refused(_)) = current.refused {
        return Err(e.into());
    }
    let names = current.names();
    let (machine, _) = names
        .resolve(reference, a.machines, now)
        .map_err(RenameError::Resolve)?;
    let by = changed_by(&a.me.device.to_string(), a.origin);
    match judge(setting(a.sessions), a.origin, a.sessions) {
        Ok(()) => {
            let applied = kept::write(a.me, &machine.device, change, by, a.machines)?;
            if !applied.unchanged {
                ring(a.dir, &applied, now);
            }
            Ok(Outcome::Applied(Box::new(applied)))
        }
        Err(why) => {
            let Some(session) = a.origin.session_id.as_deref().filter(|s| !s.is_empty()) else {
                return Err(RenameError::NotPermitted(why));
            };
            // Checked now, so the person is never asked for a change that
            // can't be made.
            let preview = names
                .clone()
                .apply(&machine.device, change, &by, now, a.machines)?;
            // One that changes nothing writes nothing, and asks nothing.
            if preview.unchanged {
                return Ok(Outcome::Applied(Box::new(preview)));
            }
            let what = proposal(&preview);
            let pending = Pending {
                device: machine.device.clone(),
                change: change.clone(),
                by,
                machines: a.machines.iter().map(Kept::of).collect(),
            };
            let decision = ask(a, session, &what, &why, &pending, now)?;
            Ok(Outcome::Asked { decision, what })
        }
    }
}

/// What the change would do, as the person is asked to allow it.
fn proposal(p: &Applied) -> String {
    let (b, a) = (&p.before, &p.after);
    match &p.change {
        Change::Rename { .. } => format!("rename {} to \"{}\" ({})", b.name, a.name, a.typed()),
        Change::Clear => format!(
            "clear {}'s name, so it shows as {} ({})",
            b.name,
            a.name,
            a.typed()
        ),
        Change::Undo => format!(
            "undo the last change to {}'s names, so it shows as \"{}\" ({})",
            b.name,
            a.name,
            a.typed()
        ),
        Change::AliasAdd { alias } => format!(
            "let {} ({}) also answer to \"{}\"",
            a.name,
            a.typed(),
            handle(alias)
        ),
        Change::AliasRemove { alias } => format!(
            "stop {} ({}) answering to \"{}\"",
            a.name,
            a.typed(),
            handle(alias)
        ),
    }
}

/// A machine as an asked change keeps it, for the check when it is made.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    device: String,
    chain_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tailscale: Option<String>,
}

impl Kept {
    fn of(m: &Machine) -> Kept {
        Kept {
            device: m.device.clone(),
            chain_name: m.chain_name.clone(),
            tailscale: m.tailscale.clone(),
        }
    }

    fn machine(&self) -> Machine {
        Machine {
            device: self.device.clone(),
            chain_name: self.chain_name.clone(),
            tailscale: self.tailscale.clone(),
        }
    }
}

/// A change asked of the person, kept until they answer: the machine, the
/// change, who asked for it, and the person's machines as they were then.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pending {
    device: String,
    change: Change,
    by: ChangedBy,
    machines: Vec<Kept>,
}

fn pending_path(dir: &Path, decision: &str) -> Option<PathBuf> {
    gruntas_client::host_command::session_id_shaped(decision)
        .then(|| dir.join(PENDING).join(format!("{decision}.json")))
}

/// The decision asking the person to allow `what`, opened by `session` on
/// its own list (`LIST_PREFIX`), with the change kept beside it first, so
/// an answer never finds none: its id.
fn ask(
    a: &Asking<'_>,
    session: &str,
    what: &str,
    why: &str,
    pending: &Pending,
    now: Timestamp,
) -> Result<String, RenameError> {
    let id = gruntas_store::new_id();
    let path = pending_path(a.dir, &id)
        .ok_or_else(|| RenameError::Lists("a decision id that is not one".into()))?;
    let failed = |e: std::io::Error| RenameError::Lists(e.to_string());
    std::fs::create_dir_all(path.parent().expect("in the directory")).map_err(failed)?;
    crate::daemon::registry::write_private_synced(
        path.parent().expect("in the directory"),
        &format!("{id}.json"),
        &serde_json::to_vec(pending).expect("a pending change encodes"),
    )
    .map_err(failed)?;
    let who = pending.by.to_string();
    let question = format!(
        "{}{} asks to {what}. Allow it?",
        who[..1].to_uppercase(),
        &who[1..]
    );
    // Outside any project, so it never leaves this machine (projects D6):
    // not in a shared project's store, where teammates would read it, and
    // answered where the change waits.
    let project = gruntas_client::project::NOT_A_REPO.to_string();
    let key = format!("{LIST_PREFIX}{session}");
    let opened = super::shared_lists::update(a.dir, now, None, None, |s, _| {
        if s.list(&project, &key).is_none_or(|l| l.state.is_finished()) {
            s.put(
                &project,
                &key,
                Claim {
                    title: "Machine names".into(),
                    reference: None,
                    tasks: Vec::new(),
                    holder: session.into(),
                    started_by: None,
                },
                now,
            )?;
        }
        let new = NewDecision {
            key: format!("{KIND}:{id}"),
            kind: Some(KIND.into()),
            question: question.clone(),
            context: Some(why.to_string()),
            options: vec![YES.into(), NO.into()],
            ..NewDecision::default()
        };
        s.ask(&project, &key, new, session, now, || id.clone())
            .map(|d| d.id.clone())
    });
    match opened {
        Ok(Ok(d)) => Ok(d),
        failed => {
            let _ = std::fs::remove_file(&path);
            Err(RenameError::Lists(match failed {
                Ok(Err(r)) => r.to_string(),
                Err(e) => e.to_string(),
                Ok(Ok(_)) => unreachable!(),
            }))
        }
    }
}

/// An answered decision `d` applied by the daemon that ruled on it (D10),
/// when it asks the person to allow a change: the store's keys installed in
/// this process write it (`shared_lists::installed`), and gruntas's home is
/// the one beside `sessions`. Whether `d` was one.
pub fn answered(dir: &Path, sessions: &Path, d: &Decision, now: Timestamp) -> bool {
    if d.kind.as_deref() != Some(KIND) || pending_path(dir, &d.id).is_none_or(|p| !p.exists()) {
        return false;
    }
    let shared = super::shared_lists::installed();
    let home = sessions.parent().unwrap_or(sessions);
    let registry = shared
        .as_ref()
        .map(|s| super::records::Registry(&s.keys().api));
    let me = shared.as_ref().zip(registry.as_ref()).map(|(s, store)| {
        let k = s.keys();
        Me {
            store,
            user: s.person(),
            chain: &k.chain,
            keys: &k.keys,
            device: k.device,
            signing: &k.signing,
            home,
        }
    });
    apply(dir, d, me.as_ref(), shared.as_deref(), now)
}

/// `answered`, writing through `me` (none when this process has no keys:
/// the change is not made) and closing `d` through `shared`: on a person's
/// yes the change is made and rung, and `d` closed applied (withdrawn when
/// it could not be made, said in the daemon's log); on a no, closed applied
/// with nothing changed. Whether `d` asked for a change kept here.
pub fn apply(
    dir: &Path,
    d: &Decision,
    me: Option<&Me<'_>>,
    shared: Option<&Shared>,
    now: Timestamp,
) -> bool {
    let Some(path) = pending_path(dir, &d.id) else {
        return false;
    };
    let Some(p) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Pending>(&b).ok())
    else {
        return false;
    };
    let Some(a) = d
        .answer
        .as_ref()
        .filter(|_| d.state == DecisionState::Answered)
    else {
        return false;
    };
    // `Store::answer` lets no one else answer it; held here too.
    if a.by.kind != OriginKind::Person || a.by.role.is_some() {
        return false;
    }
    let yes =
        matches!(&a.choice, Choice::Option(o) if d.options.first().is_some_and(|f| f.id == *o));
    let outcome = match (yes, me) {
        (false, _) => Resolution::Applied,
        (true, None) => {
            eprintln!(
                "gruntas: the change to your machine names you allowed in decision {} was not made: this machine's keys are not at hand",
                d.id
            );
            Resolution::Withdrawn
        }
        (true, Some(me)) => {
            let machines: Vec<Machine> = p.machines.iter().map(Kept::machine).collect();
            match kept::write(me, &p.device, &p.change, p.by.clone(), &machines) {
                Ok(applied) => {
                    if !applied.unchanged {
                        ring(dir, &applied, now);
                    }
                    Resolution::Applied
                }
                Err(e) => {
                    eprintln!(
                        "gruntas: the change to your machine names you allowed in decision {} was not made: {e}",
                        d.id
                    );
                    Resolution::Withdrawn
                }
            }
        }
    };
    let closed = super::shared_lists::update(
        dir,
        now,
        shared,
        Some(&d.project)
            .filter(|p| *p != gruntas_client::project::NOT_A_REPO)
            .map(String::as_str),
        |s, _| close(s, d, outcome, now),
    );
    if !matches!(closed, Ok(Ok(()))) {
        eprintln!(
            "gruntas: decision {} on your machine names could not be closed",
            d.id
        );
    }
    let _ = std::fs::remove_file(&path);
    true
}

/// `d` closed as `outcome`, and its list finished once nothing on it is
/// open or answered.
fn close(s: &mut Store, d: &Decision, outcome: Resolution, now: Timestamp) -> Result<(), Refusal> {
    s.resolve(&d.id, outcome, None, now)?;
    let rest = s.decisions().iter().any(|o| {
        o.project == d.project
            && o.list == d.list
            && matches!(o.state, DecisionState::Open | DecisionState::Answered)
    });
    if d.list.starts_with(LIST_PREFIX)
        && !rest
        && s.list(&d.project, &d.list)
            .is_some_and(|l| !l.state.is_finished())
    {
        s.set_state(&d.project, &d.list, ListState::Completed, now)?;
    }
    Ok(())
}

/// The ring for a change made (D11): who made it, before and after, sent
/// by this machine's daemon from `dir`'s outbox.
pub fn ring(dir: &Path, applied: &Applied, now: Timestamp) {
    ring_for(
        dir,
        applied,
        &format!(
            "machine_name:{}:{}:{now}",
            applied.after.device,
            applied.ring()
        ),
        now,
    );
}

/// `ring` for `event`, this machine's own id for the change: whether it
/// was queued (an event that rang already does not ring again).
fn ring_for(dir: &Path, applied: &Applied, event: &str, now: Timestamp) -> bool {
    let spoken = Spoken {
        project: None,
        kind: "Machine names".into(),
        text: applied.ring(),
        buttons: Vec::new(),
        item: None,
        answer: false,
    };
    let item = Item::Machine {
        device: applied.after.device.clone(),
    };
    super::rings::ring_saying(dir, Class::MachineName, 1, item, event, now, Some(spoken))
        .unwrap_or_else(|e| {
            eprintln!("gruntas: the ring for a change to your machine names was not queued: {e}");
            false
        })
}

/// The file in the daemon's directory holding this machine's names as its
/// daemon last looked at them, what `ring_browser` finds a change against:
/// its own, so a command that read the record first, the daemon stopped or
/// not, hides no change from it.
pub const SEEN: &str = "machine-names-seen.json";

/// `SEEN`'s shape: the machine it is of, and its entry as looked at.
#[derive(Serialize, Deserialize, PartialEq)]
struct Seen {
    device: String,
    entry: Entry,
}

/// The rings for changes a browser made to this machine's own names (D11,
/// R-NAME-9): the key origin that wrote them (MN05) has no machine to ring
/// from, so the renamed machine's daemon rings them when a refresh finds
/// this machine's entry in `after` changed by a browser since it last
/// looked (`SEEN`): one for the name, one for each alias added or removed,
/// one for an undo. Only `machine` rings, as only its entry is looked at;
/// the change's own time is in each event's id, so a re-read or a restart
/// never rings one twice. The first look, with nothing seen before, rings
/// nothing; and a browser's change overtaken by another before the look
/// rings only as that one did. How many rang.
pub fn ring_browser(dir: &Path, machine: &Machine, after: &Names, now: Timestamp) -> usize {
    let is = after
        .machines
        .get(&machine.device)
        .cloned()
        .unwrap_or_default();
    let seen = std::fs::read(dir.join(SEEN))
        .ok()
        .and_then(|b| serde_json::from_slice::<Seen>(&b).ok())
        .filter(|s| s.device == machine.device);
    let rung = match (&seen, &is.changed) {
        // The entry, not only who changed it last: two changes within one
        // second say the same `changed`.
        (
            Some(s),
            Some(
                changed @ Changed {
                    by: ChangedBy::Browser { .. },
                    ..
                },
            ),
        ) if s.entry != is => {
            let was = &s.entry;
            let before = Names {
                machines: [(machine.device.clone(), was.clone())].into(),
            };
            let mut changes = Vec::new();
            if is.previous.is_none() && was.previous.is_some() {
                changes.push(Change::Undo);
            } else {
                if is.name != was.name {
                    changes.push(
                        is.name
                            .clone()
                            .map_or(Change::Clear, |name| Change::Rename { name }),
                    );
                }
                changes.extend(
                    is.aliases
                        .iter()
                        .filter(|a| !was.aliases.contains(a))
                        .map(|a| Change::AliasAdd { alias: a.clone() }),
                );
                changes.extend(
                    was.aliases
                        .iter()
                        .filter(|a| !is.aliases.contains(a))
                        .map(|a| Change::AliasRemove { alias: a.clone() }),
                );
                // A replaced handle still answering, removed: not one that
                // ran out, nor one the machine answers to again.
                let shown = after.view(machine, now).handle;
                let live = |r: &&Retired| r.until.parse::<Timestamp>().is_ok_and(|t| t > now);
                let gone = |r: &&Retired| {
                    !is.retired.iter().any(|i| i.handle == r.handle)
                        && !is.aliases.contains(&r.handle)
                        && shown.as_deref() != Some(r.handle.as_str())
                };
                changes.extend(was.retired.iter().filter(live).filter(gone).map(|r| {
                    Change::AliasRemove {
                        alias: r.handle.clone(),
                    }
                }));
            }
            changes
                .into_iter()
                .filter(|change| {
                    let applied = Applied {
                        change: change.clone(),
                        before: before.view(machine, now),
                        after: after.view(machine, now),
                        by: changed.by.clone(),
                        unchanged: false,
                    };
                    ring_for(
                        dir,
                        &applied,
                        &format!(
                            "machine_name:browser:{}:{}:{}",
                            machine.device,
                            changed.at,
                            applied.ring()
                        ),
                        now,
                    )
                })
                .count()
        }
        _ => 0,
    };
    let looked = Seen {
        device: machine.device.clone(),
        entry: is,
    };
    if seen.as_ref() != Some(&looked) {
        // Kept after the rings: lost, the next look finds the same change,
        // and its rings, queued already, do not ring again.
        if let Err(e) = crate::daemon::registry::write_private_synced(
            dir,
            SEEN,
            &serde_json::to_vec(&looked).expect("an entry encodes"),
        ) {
            eprintln!("gruntas: this machine's names as last looked at were not kept: {e}");
        }
    }
    rung
}
