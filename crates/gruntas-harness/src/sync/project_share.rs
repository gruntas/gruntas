//! Sharing a project with its workspace (the projects spec, R-PRJ-21 to
//! R-PRJ-24, R-PRJ-27, D23–D28, D30, D33), as this device does it.
//!
//! **The workspace key.** The workspace's people list names each
//! generation of it (`people_list::Change::WorkspaceKey`); an admin's
//! device makes generation 1 the first time it shares, and wraps the
//! current one to every person on the list, through the registry
//! (`gruntas_api::projects`), each time it shares or approves a request and
//! whenever it keeps the list (`keep`) — so a person who joined since gets
//! it. A device takes a wrap only as the key the verified list names
//! (`workspace_key::open_from_admin`), from a machine of an admin on it.
//!
//! **Sharing.** `share` on an admin's device signs a share entry carrying
//! a new project key and project id key, wrapped under the workspace key,
//! and the origin's blinded tag; then writes the project's record to its
//! own store, sealed under the project key. A second share of an origin
//! is refused by the list itself, and before that here with the alias it
//! is shared as. On Free a second shared project is refused here, by the
//! registry's word on the plan and the projects shared, before anything
//! is signed (D26). On a member's device `share` files a request, sealed
//! to the admins' devices, which an admin approves in one step
//! (`approve`).
//!
//! **A shared project's store.** Its records live in the project's own
//! central store on the registry (`Client::for_project`), sealed under the
//! project key, named by the project id key, written by any reader's
//! device and opened against the verified device lists of the people on
//! the list (`store::open_shared`). Its lists are read and written through
//! `shared_lists::Shared::for_project`, so after sharing a list's id is
//! the project-scoped one; `adopt` moves this person's unfinished lists of
//! the project there and removes the personal copies (D28). Each machine
//! mirrors its sessions' status lines there, trimmed to a status line
//! (`mirror_status`), and its ledger's activity part (`put_activity`,
//! PJ06's seam), unless it publishes nothing to the project (`publish
//! off`, D30).
//!
//! **What stays on this machine** (`Prefs`, `projects/sharing.json` in
//! gruntas's home): follow or mute per project (D25), publishing off, the
//! notice shown once (D30), and the workspace an origin is bound to here
//! (D24).

use super::people::{self, Me, Refused, refused};
use super::shared_lists;
use gruntas_api::Client;
use gruntas_api::state::{self as wire, Hint, Put};
use gruntas_client::device_chain::{Chain, Kind as DeviceKind};
use gruntas_client::e2e::{self, DeviceId, DeviceKey, DevicePublic, SigningKey};
use gruntas_client::people_list::{Change, KeyEntry, PeopleList, Person, Share};
use gruntas_client::status::{Extension, Task, TaskMetadata};
use gruntas_client::store::fold::ListRecord;
use gruntas_client::store::id_key::ProjectId;
use gruntas_client::store::ledger::{self, ActivityPart, LedgerProject, LedgerRecord};
use gruntas_client::store::project::{self as project_record, ProjectRecord, Repo, Scope};
use gruntas_client::store::session::{self, SessionRecord};
use gruntas_client::store::{self, IdKey, Kind, RecordId, SharedReader, Stored, Write, Writer};
use gruntas_client::user_key::UserKeys;
use gruntas_client::workspace_key::{self, ProjectKeys, WorkspaceKey};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `seal_to_devices`' labels for a member's share request to the admins.
const LABEL_REQUEST: &[u8] = b"gruntas/share-request/v1";
const LABEL_REQUEST_KEY: &[u8] = b"gruntas/share-request/v1-key";
/// The most pages of a project's store one read takes.
const MOST_PAGES: usize = 256;

fn api(e: gruntas_api::Error) -> Refused {
    refused("registry", super::announce::words(&e))
}

/// The line a share past Free's one shared project is refused with (D26):
/// the registry's word on the plan, checked before anything is signed.
pub fn upgrade_line(workspace: &str) -> String {
    format!("{workspace} is on Free, which shares one project. Share more on Pro: gruntas billing")
}

/// The line a second share of one origin is refused with (D23).
pub fn already_shared_line(alias: &str) -> String {
    format!("already shared as {alias}")
}

// ------------------------------------------------------------ workspace

/// A workspace as this device reads it for its shared projects: the
/// verified people list, the people's verified device lists (held to the
/// roots the list names), and the workspace key's generations this device
/// holds, oldest first — none until an admin's device wraps one to it.
#[derive(Clone)]
pub struct Workspace {
    pub list: PeopleList,
    pub chains: Vec<Chain>,
    pub ring: Vec<WorkspaceKey>,
    /// This person's device list root.
    pub me: [u8; 32],
    /// The shared projects' rotated keys wrapped to this person, each from
    /// a machine of an admin on the list (PJ10).
    pub rotations: Vec<Rotation>,
}

/// A shared project's key made again after a reader was taken away, as
/// an admin's machine wrapped it to this person (PJ10, R-PRJ-25).
#[derive(Clone)]
pub struct Rotation {
    pub project: [u8; 32],
    /// The people-list seq it was made at.
    pub since: u64,
    key: workspace_key::RotatedKey,
}

/// A shared project as this device reads it: its keys opened.
#[derive(Debug, Clone)]
pub struct Project {
    pub id: [u8; 32],
    /// Its keys: generation 1 from its share, and the newest rotation this
    /// person was wrapped, if any, which seals.
    pub keys: ProjectKeys,
    pub tags: Vec<[u8; 32]>,
    pub restricted: Option<String>,
    /// Whether this person reads it (`PeopleList::readers`): a person who
    /// doesn't sees its name alone (D25).
    pub reads: bool,
    /// The people-list seq the key that seals was made at: its share's,
    /// or its rotation's.
    pub since: u64,
    /// Whether that key is made late enough to write under: at or after
    /// the last entry that took a reader away. Until an admin's machine
    /// makes one, nothing here is written to the project.
    pub current: bool,
}

impl Project {
    pub fn hex(&self) -> String {
        e2e::hex(&self.id)
    }
}

/// The people's device lists the list names, each verified from entry 0
/// and held to its root, never below the list's floor for them nor below
/// a head this device has seen (as teammates' are, `team::recipients`):
/// this person's own first.
pub fn chains(me: &Me, list: &PeopleList) -> Vec<Chain> {
    let mut out = vec![me.chain.clone()];
    for p in list.people().iter().filter(|p| p.root != me.chain.root()) {
        if let Some(c) = people::member_chain(me.api, list.workspace(), &p.user).filter(|c| {
            c.root() == p.root
                && c.head().seq >= p.device_seq
                && super::teammates::seen_head(me.home, c).is_ok()
        }) {
            out.push(c);
        }
    }
    out
}

/// The machine `from` of an admin on the list.
fn admin_machine<'a>(
    list: &PeopleList,
    chains: &'a [Chain],
    from: &DeviceId,
) -> Option<&'a gruntas_client::device_chain::Device> {
    chains
        .iter()
        .filter(|c| list.is_admin(&c.root()))
        .flat_map(|c| c.devices())
        .find(|d| d.id() == *from && d.kind == DeviceKind::Device)
}

/// The shared projects' rotated keys wrapped to this device, each from a
/// machine of an admin on the list (who makes them) or of this person's
/// own (who hands one on to their new machine), for a project the list
/// shares, made between its share and the list's head as this device
/// verified it, at the generation that seq makes; the rest passed over, so
/// a registry can withhold a key, never hand one in, and no key is dated
/// past a removal it would then outlive. None when the registry serves
/// none.
fn rotations(
    me: &Me,
    device_key: &DeviceKey,
    list: &PeopleList,
    chains: &[Chain],
) -> Vec<Rotation> {
    let Ok(wraps) = me.api.project_keys(list.workspace()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for w in wraps {
        let Some(project) = e2e::unhex(&w.project).and_then(|b| <[u8; 32]>::try_from(b).ok())
        else {
            continue;
        };
        let (Some(from), Some(shared)) = (DeviceId::parse(&w.from), list.project(&project)) else {
            continue;
        };
        let own = me
            .chain
            .devices()
            .iter()
            .find(|d| d.id() == from && d.kind == DeviceKind::Device);
        let Some(sender) = admin_machine(list, chains, &from).or(own) else {
            continue;
        };
        let Ok((since, key)) = workspace_key::open_rotation(
            &w.sealed,
            list.workspace(),
            &project,
            &from,
            &sender.signing,
            device_key,
        ) else {
            continue;
        };
        if since <= shared.seq
            || since > list.head().seq
            || ProjectKeys::generation_at(since) != w.generation
        {
            continue;
        }
        out.push(Rotation {
            project,
            since,
            key,
        });
    }
    out
}

/// The newest generation any wrap opens to, by what it opens to and never
/// by the registry's label; an older one only while the current is not
/// wrapped to this device yet (WSROT: a member an admin's machine could
/// not reach when it made it), so what was shared under the older ones
/// still reads.
fn ring(
    me: &Me,
    device_key: &DeviceKey,
    list: &PeopleList,
    chains: &[Chain],
) -> Result<Vec<WorkspaceKey>, Refused> {
    if list.workspace_key().is_none() {
        return Ok(Vec::new());
    }
    let mut best: Vec<WorkspaceKey> = Vec::new();
    for w in me.api.workspace_keys(list.workspace()).map_err(api)? {
        let Some(from) = DeviceId::parse(&w.from) else {
            continue;
        };
        let Some(sender) = admin_machine(list, chains, &from) else {
            continue;
        };
        // A wrap that doesn't open, or opens to a ring the list refuses, is
        // passed over: the registry can withhold a key, never break the
        // read.
        if let Ok(ring) =
            workspace_key::open_from_admin(&w.sealed, list, &from, &sender.signing, device_key)
                .and_then(|k| workspace_key::ring(list, k))
            && ring.len() > best.len()
        {
            best = ring;
            // Generations run from 1 without a gap: nothing beats the current.
            if list
                .workspace_key()
                .is_some_and(|k| k.generation as usize == best.len())
            {
                break;
            }
        }
    }
    Ok(best)
}

/// Why this machine can't wrap or share under the workspace key's current
/// generation: it holds none, or only older ones.
fn no_key(w: &Workspace) -> Refused {
    if w.ring.is_empty() {
        refused(
            "no_workspace_key",
            "this machine holds no workspace key yet. An admin's machine that does wraps it to you when it next runs gruntas",
        )
    } else {
        refused(
            "no_workspace_key",
            "this machine holds an older generation of the workspace key than the people list names. An admin's machine that holds the newest wraps it to you when it next runs gruntas",
        )
    }
}

/// `ws` as this device reads it: its pinned list, the people's device
/// lists and this device's workspace keys.
pub fn read(me: &Me, device_key: &DeviceKey, ws: &str) -> Result<Workspace, Refused> {
    let list = people::pinned(me, ws)?;
    let chains = chains(me, &list);
    let ring = ring(me, device_key, &list, &chains)?;
    let rotations = rotations(me, device_key, &list, &chains);
    Ok(Workspace {
        list,
        chains,
        ring,
        me: me.chain.root(),
        rotations,
    })
}

impl Workspace {
    pub fn ws(&self) -> &str {
        self.list.workspace()
    }

    /// The workspace key's current generation, when this device holds it:
    /// what shares are wrapped under, and what is wrapped to newcomers.
    pub fn current_key(&self) -> Option<&WorkspaceKey> {
        self.ring.last().filter(|k| {
            self.list
                .workspace_key()
                .is_some_and(|e| e.generation == k.generation())
        })
    }

    /// `origin`'s blinded tag, when this device holds the workspace key.
    pub fn tag(&self, origin: &str) -> Option<[u8; 32]> {
        workspace_key::origin_tag(self.ring.first()?, self.ws(), origin).ok()
    }

    /// The shared projects this person reads whose keys open here.
    pub fn projects(&self) -> Vec<Project> {
        self.list
            .projects()
            .iter()
            .filter_map(|p| self.open(p))
            .filter(|p| p.reads)
            .collect()
    }

    /// The shared projects this person does not read (D25, D29): their
    /// names, never their content, are theirs to see.
    pub fn closed(&self) -> Vec<Project> {
        self.list
            .projects()
            .iter()
            .filter_map(|p| self.open(p))
            .filter(|p| !p.reads)
            .collect()
    }

    fn open(&self, p: &gruntas_client::people_list::SharedProject) -> Option<Project> {
        let under = self.ring.iter().find(|k| k.generation() == p.generation)?;
        let first = ProjectKeys::unwrap(&p.keys, under, self.ws(), &p.project).ok()?;
        let reads = self.list.reads(&self.me, &p.project);
        // The latest rotation wrapped here; of two made at one seq (two
        // admins at once), the lower id, as every reader takes it.
        let newest = self
            .rotations
            .iter()
            .filter(|r| r.project == p.project && reads)
            .map(|r| (r.since, first.rotated(r.since, &r.key)))
            .max_by_key(|(since, k)| (*since, std::cmp::Reverse(k.key_id(self.ws(), &p.project))));
        let (since, keys) = newest.unwrap_or((p.seq, first));
        Some(Project {
            id: p.project,
            keys,
            tags: p.tags.clone(),
            restricted: p.restricted.clone(),
            reads,
            since,
            current: reads && since >= p.rotate_after,
        })
    }

    /// The keys this person holds for `p`, each generation: generation 1 and
    /// every rotation wrapped here. What its own older records open under,
    /// to be sealed again under the newest.
    fn held(&self, p: &Project) -> Vec<ProjectKeys> {
        let first = p.keys.at_share();
        std::iter::once(first.clone())
            .chain(
                self.rotations
                    .iter()
                    .filter(|r| r.project == p.id)
                    .map(|r| first.rotated(r.since, &r.key)),
            )
            .collect()
    }

    /// The shared project `origin` (canonical) is part of, if any, read by
    /// this person or not (`Project::reads`).
    pub fn find(&self, origin: &str) -> Option<Project> {
        let tag = self.tag(origin)?;
        self.open(self.list.shared_as(&tag)?)
    }

    /// Who reads `p` (`PeopleList::readers`): its cluster's people while it
    /// is restricted, everyone on the list while open, but those removed.
    pub fn readers(&self, p: &Project) -> Vec<&Person> {
        self.list.readers(&p.id)
    }

    /// The line a person who can't read the project shared for `origin`
    /// sees (D29), naming the cluster of a restricted one; None when there
    /// is none, or they read it. (Everyone holding the workspace key reads
    /// an open project, and one who doesn't hold it can't tell its tag, so
    /// only a restricted project's line is ever shown in this build.)
    pub fn hint(&self, origin: &str, workspace_name: &str) -> Option<String> {
        let p = self.find(origin).filter(|p| !p.reads)?;
        Some(hint_line(workspace_name, p.restricted.as_deref()))
    }

    /// The person whose device list holds device `d`.
    pub fn person_of(&self, d: &DeviceId) -> Option<(&Person, String)> {
        let chain = self
            .chains
            .iter()
            .find(|c| c.devices().iter().any(|x| x.id() == *d))?;
        let machine = chain
            .devices()
            .iter()
            .find(|x| x.id() == *d)
            .map(|x| x.name.clone())
            .unwrap_or_default();
        Some((self.list.person(&chain.root())?, machine))
    }
}

const WRAPPED: &str = "projects/wrapped.json";

/// What this admin's device has wrapped the workspace key to: one
/// `workspace:key id:root:device-list seq` per person, so a person who joins, or
/// adds a machine, after a project is shared is wrapped to the next time.
fn wrapped(home: &Path) -> Vec<String> {
    std::fs::read(home.join(WRAPPED))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The newest workspace key wrapped from this admin's device to every
/// person on the list it has not wrapped it to at their device list as it
/// stands: a newcomer, or a person with a new machine. A person whose
/// device list can't be read, or whose wrap the registry refuses, is left
/// to the next time. How many were wrapped to; the first refusal, if any.
pub fn wrap_missing(me: &Me, w: &Workspace) -> (usize, Option<Refused>) {
    match w.current_key() {
        Some(key) => wrap_to_people(me, w, key, w.list.people()),
        None => (0, None),
    }
}

/// `key` wrapped from this admin's device to each of `people` it has not
/// wrapped it to at their device list as it stands (`wrap_missing`).
fn wrap_to_people(
    me: &Me,
    w: &Workspace,
    key: &WorkspaceKey,
    people: &[Person],
) -> (usize, Option<Refused>) {
    if !w.list.is_admin(&me.chain.root()) {
        return (0, None);
    }
    let mut done = wrapped(me.home);
    let before = done.len();
    let mut first = None;
    for p in people {
        let Some(chain) = w.chains.iter().find(|c| c.root() == p.root) else {
            continue;
        };
        let mark = format!(
            "{}:{}:{}:{}",
            w.ws(),
            e2e::hex(&key.id(w.ws())),
            e2e::hex(&p.root),
            chain.head().seq
        );
        if done.contains(&mark) {
            continue;
        }
        let to: Vec<DevicePublic> = chain
            .devices()
            .iter()
            .filter(|d| d.kind != DeviceKind::Recovery)
            .map(|d| d.device)
            .take(e2e::MAX_DEVICE_RECIPIENTS)
            .collect();
        if to.is_empty() {
            continue;
        }
        let put = workspace_key::seal_to_person_devices(key, w.ws(), &me.device, me.signing, &to)
            .map_err(|e| refused("wrap_refused", e.0))
            .and_then(|sealed| {
                me.api
                    .put_workspace_key(
                        w.ws(),
                        key.generation(),
                        &p.user,
                        &me.device.to_string(),
                        &sealed,
                    )
                    .map_err(api)
            });
        match put {
            Ok(()) => done.push(mark),
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    let n = done.len() - before;
    if n > 0 {
        let path = me.home.join(WRAPPED);
        let _ = std::fs::create_dir_all(path.parent().expect("a parent"));
        let tmp = path.with_extension("tmp");
        let _ = std::fs::write(&tmp, serde_json::to_vec(&done).expect("marks encode"))
            .and_then(|()| std::fs::rename(&tmp, &path));
    }
    (n, first)
}

/// The workspace with a key this admin's device holds: generation 1 made
/// when it has none, wrapped to everyone (this person's own machines
/// first) before it is signed onto the list, so the list never names a
/// key nobody holds; then wrapped to whoever lacks it.
fn keyed(me: &Me, device_key: &DeviceKey, ws: &str, now: u64) -> Result<Workspace, Refused> {
    let mut w = read(me, device_key, ws)?;
    if w.list.workspace_key().is_none() {
        let key = WorkspaceKey::generate(1);
        let entry = KeyEntry {
            generation: 1,
            id: key.id(ws),
            link: Vec::new(),
        };
        if let (_, Some(e)) = wrap_to_people(me, &w, &key, w.list.people()) {
            return Err(e);
        }
        w.ring = vec![key];
        w.list = people::append(me, &w.list, Change::WorkspaceKey(entry), now)?;
    }
    // A person removed since the current generation may hold it: the next
    // one first (WSROT). Lost to another admin's at once: theirs, read
    // again.
    if w.list.workspace_key_due() {
        w = match rotate_workspace_key(me, device_key, &w, now) {
            Ok(w) => w,
            Err(e) => match read(me, device_key, ws) {
                Ok(again) if !again.list.workspace_key_due() => again,
                _ => return Err(e),
            },
        };
    }
    if w.current_key().is_none() {
        return Err(no_key(&w));
    }
    // Everyone must hold the key to read the share: a refusal here is said.
    if let (_, Some(e)) = wrap_missing(me, &w) {
        return Err(e);
    }
    Ok(w)
}

// --------------------------------------------------------------- sharing

/// What to share: a project's first canonical origin, its alias and name,
/// and the other repositories shared as part of it (projects D15: its
/// grouped repos and the siblings the person said yes to in the share's
/// prompt), each tagged on the share as its origin is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub origin: String,
    pub alias: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

impl Target {
    /// `self` with its origin canonical (`project::canonicalise_typed`, the
    /// resolver's form, which tags and project ids are taken over), and its
    /// alias and name ones a terminal shows safely; refused otherwise.
    pub fn canonical(&self) -> Result<Target, Refused> {
        // The resolver's canonical form (D5), a typed one read as itself.
        let origin = gruntas_client::project::canonicalise_typed(&self.origin)
            .filter(|o| o.len() <= 512 && !o.chars().any(char::is_control))
            .ok_or_else(|| {
                refused(
                    "bad_origin",
                    format!(
                        "{} is not a repository origin (like github.com/acme/app)",
                        self.origin.escape_debug()
                    ),
                )
            })?;
        if project_record::check_alias(&self.alias).is_err()
            || self.name.is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
        {
            return Err(refused(
                "bad_alias",
                "the project's alias or name can't be shared as it is",
            ));
        }
        let mut also: Vec<String> = Vec::new();
        for o in &self.also {
            let o = gruntas_client::project::canonicalise_typed(o)
                .filter(|o| o.len() <= 512 && !o.chars().any(char::is_control))
                .ok_or_else(|| {
                    refused(
                        "bad_origin",
                        format!(
                            "{} is not a repository origin (like github.com/acme/app)",
                            o.escape_debug()
                        ),
                    )
                })?;
            if o != origin && !also.contains(&o) {
                also.push(o);
            }
        }
        if also.len() >= gruntas_client::people_list::MOST_TAGS {
            return Err(refused(
                "too_many_repos",
                format!(
                    "a shared project holds at most {} repos",
                    gruntas_client::people_list::MOST_TAGS
                ),
            ));
        }
        Ok(Target {
            origin,
            also,
            ..self.clone()
        })
    }
}

/// What `share` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    /// Shared, open to everyone on the list.
    Shared { project: [u8; 32], readers: usize },
    /// Filed as a request to the admins (a member's device).
    Requested { id: String },
}

/// The alias `p` is shared as: its record's, else `origin`'s default.
fn alias_of(me: &Me, w: &Workspace, p: &Project, origin: &str) -> String {
    ProjectStore::open(me, w, p)
        .view()
        .ok()
        .and_then(|v| v.record)
        .map_or_else(
            || gruntas_client::project::default_alias(origin),
            |r| r.alias,
        )
}

/// `gruntas project share` (R-PRJ-22): on an admin's device, signs the
/// share, making the workspace key first if there is none, and writes the
/// project's record to its store; on a member's, files a request to the
/// admins. Refused when the origin is shared already (`already shared as
/// <alias>`), or on Free when a project is (the upgrade line).
pub fn share(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    workspace_name: &str,
    t: &Target,
    now: u64,
) -> Result<Shared, Refused> {
    let t = &t.canonical()?;
    let list = people::pinned(me, ws)?;
    if !list.is_admin(&me.chain.root()) {
        return request(me, device_key, ws, workspace_name, t);
    }
    let w = read(me, device_key, ws)?;
    for o in std::iter::once(&t.origin).chain(&t.also) {
        if let Some(p) = w.find(o) {
            return Err(refused(
                "already_shared",
                already_shared_line(&alias_of(me, &w, &p, o)),
            ));
        }
    }
    free_allows(me, ws, workspace_name)?;
    let w = keyed(me, device_key, ws, now)?;
    let newest = w.current_key().expect("keyed");
    let keys = ProjectKeys::generate();
    let project = keys.project_id(&t.origin);
    let tags = std::iter::once(&t.origin)
        .chain(&t.also)
        .map(|o| {
            w.tag(o).ok_or_else(|| {
                refused(
                    "no_workspace_key",
                    "the workspace key's first generation is not held here",
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let entry = Share {
        project,
        generation: newest.generation(),
        keys: keys.wrap(newest, ws, &project),
        tags,
    };
    // The project's record goes first: a share signed is never left
    // without its name and alias.
    let p = Project {
        id: project,
        keys: keys.clone(),
        tags: entry.tags.clone(),
        restricted: None,
        reads: true,
        since: 0,
        current: true,
    };
    let record = ProjectRecord {
        id: e2e::hex(&project),
        name: t.name.clone(),
        alias: t.alias.clone(),
        cluster: None,
        scope: Scope::workspace(ws),
        repos: std::iter::once(&t.origin)
            .chain(&t.also)
            .map(|o| Repo {
                origins: vec![o.clone()],
                path: None,
                extra: BTreeMap::new(),
            })
            .collect(),
        extra: BTreeMap::new(),
    };
    ProjectStore::open(me, &w, &p).put_record(&record)?;
    let list =
        people::append(me, &w.list, Change::Share(entry), now).map_err(|r| match r.code {
            "need_pro" => refused("upgrade", upgrade_line(workspace_name)),
            _ => r,
        })?;
    let w = Workspace { list, ..w };
    let p = w
        .projects()
        .into_iter()
        .find(|x| x.id == project)
        .ok_or_else(|| refused("share_refused", "the share does not read back"))?;
    Ok(Shared::Shared {
        project,
        readers: w.readers(&p).len(),
    })
}

/// Refused with the upgrade line when the registry says the workspace is on
/// Free and shares a project already (D26): its word, checked before
/// anything is signed or filed.
fn free_allows(me: &Me, ws: &str, workspace_name: &str) -> Result<(), Refused> {
    let said = me.api.shared_projects(ws).map_err(api)?;
    if said.plan == "free" && !said.projects.is_empty() {
        return Err(refused("upgrade", upgrade_line(workspace_name)));
    }
    Ok(())
}

/// A member's request, as an admin's device opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    /// Who asked: the name the list gives them.
    pub who: String,
    pub target: Target,
}

/// What a member's request seals: the project, bound to the workspace.
#[derive(serde::Serialize, serde::Deserialize)]
struct Asked {
    workspace: String,
    #[serde(flatten)]
    target: Target,
}

fn request(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    workspace_name: &str,
    t: &Target,
) -> Result<Shared, Refused> {
    let w = read(me, device_key, ws)?;
    for o in std::iter::once(&t.origin).chain(&t.also) {
        if let Some(p) = w.find(o) {
            return Err(refused(
                "already_shared",
                already_shared_line(&alias_of(me, &w, &p, o)),
            ));
        }
    }
    free_allows(me, ws, workspace_name)?;
    let to: Vec<DevicePublic> = w
        .chains
        .iter()
        .filter(|c| w.list.is_admin(&c.root()))
        .flat_map(|c| c.devices())
        .filter(|d| d.kind == DeviceKind::Device)
        .map(|d| d.device)
        .take(e2e::MAX_DEVICE_RECIPIENTS)
        .collect();
    if to.is_empty() {
        return Err(refused(
            "no_admin",
            "no admin's machine can be reached to ask. Try again later",
        ));
    }
    let body = serde_json::to_vec(&Asked {
        workspace: ws.to_owned(),
        target: t.clone(),
    })
    .expect("a request encodes");
    let sealed = e2e::seal_to_devices(
        LABEL_REQUEST,
        LABEL_REQUEST_KEY,
        &me.device,
        me.signing,
        &to,
        &body,
    )
    .map_err(|e| refused("request_refused", e.0))?;
    let id = me
        .api
        .file_share_request(ws, &me.device.to_string(), &sealed)
        .map_err(api)?;
    Ok(Shared::Requested { id })
}

/// The share requests open in `ws` that this admin's device opens: each
/// sealed by a machine of a person on the list, the way it named itself.
pub fn requests(me: &Me, device_key: &DeviceKey, ws: &str) -> Result<Vec<Request>, Refused> {
    let w = read(me, device_key, ws)?;
    let mut out = Vec::new();
    for r in me.api.share_requests(ws).map_err(api)? {
        let Some(from) = DeviceId::parse(&r.from) else {
            continue;
        };
        let Some(person) = w.list.people().iter().find(|p| p.user == r.user) else {
            continue;
        };
        let Some(dev) = w
            .chains
            .iter()
            .find(|c| c.root() == person.root)
            .and_then(|c| {
                c.devices()
                    .iter()
                    .find(|d| d.id() == from && d.kind == DeviceKind::Device)
            })
        else {
            continue;
        };
        let Ok(plain) = e2e::open_from_devices(
            &r.sealed,
            LABEL_REQUEST,
            LABEL_REQUEST_KEY,
            &from,
            &dev.signing,
            device_key,
        ) else {
            continue;
        };
        let Ok(asked) = serde_json::from_slice::<Asked>(&plain) else {
            continue;
        };
        let Ok(target) = asked.target.canonical() else {
            continue;
        };
        if asked.workspace != ws {
            continue;
        }
        out.push(Request {
            id: r.id,
            who: person.name.clone(),
            target,
        });
    }
    Ok(out)
}

/// An admin's one-step yes to request `id` (R-PRJ-22): the share made as
/// the member asked, and the request ended — ended too when the origin
/// was shared meanwhile.
pub fn approve(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    workspace_name: &str,
    id: &str,
    now: u64,
) -> Result<(Request, Shared), Refused> {
    let open = requests(me, device_key, ws)?;
    let mut by_id = open.iter().filter(|r| r.id == id);
    let mut by_end = open.iter().filter(|r| !id.is_empty() && r.id.ends_with(id));
    let r = match (by_id.next(), by_end.next(), by_end.next()) {
        (Some(r), _, _) | (None, Some(r), None) => r.clone(),
        _ => {
            return Err(refused(
                "no_request",
                format!("no one share request {id} is open. gruntas project requests lists them"),
            ));
        }
    };
    let done = share(me, device_key, ws, workspace_name, &r.target, now);
    if done.is_ok() || done.as_ref().is_err_and(|e| e.code == "already_shared") {
        let _ = me.api.end_share_request(ws, &r.id);
    }
    done.map(|s| (r, s))
}

// ---------------------------------------------------------- the store

/// A shared project's own store, as this device reads and writes it.
pub struct ProjectStore {
    api: Client,
    /// The workspace and the project's id (hex) its client is on.
    at: (String, String),
    project_keys: ProjectKeys,
    /// The newest project key, which seals every record but its own.
    keys: UserKeys,
    /// Generation 1, which seals the project's record (D25).
    first: UserKeys,
    ids: IdKey,
    /// The readers' device lists: only their devices' records are taken.
    chains: Vec<Chain>,
    /// Everyone's on the list: the project's record is an admin's, who
    /// need not read it.
    all: Vec<Chain>,
    /// Whether this person reads the project: one who doesn't sees its
    /// record alone.
    reads: bool,
    device: DeviceId,
    signing: SigningKey,
    generation: u32,
    /// Who each device belongs to: the person's name and the machine's.
    who: Vec<(DeviceId, String, String)>,
    /// This person's own devices, and the admins' machines.
    own: Vec<DeviceId>,
    admins: Vec<DeviceId>,
    /// The project's id: its record must be about it.
    project: [u8; 32],
    /// gruntas's home, where the views' pins are kept.
    home: PathBuf,
}

/// Where a shared project's views keep a pin per record, in gruntas's home.
const PINS: &str = "projects/pins";
/// The most pins one project's file keeps: past it, those this machine
/// read longest ago go (a withdrawn status line, an old day), never on
/// one snapshot's word that a record is gone.
const MOST_PINS: usize = 4096;
/// How stale a pin's `seen` may get before a view writes it again.
const PIN_SEEN_EVERY: u64 = 24 * 60 * 60;

/// A record's pin as kept: its version and sealed bytes' hash, hex, and
/// when this machine last read it (Unix seconds).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct KeptPin {
    version: u64,
    hash: String,
    #[serde(default)]
    seen: u64,
}

impl KeptPin {
    fn pin(&self) -> Option<store::Pin> {
        let hash = e2e::unhex(&self.hash)?.try_into().ok()?;
        Some(store::Pin {
            version: self.version,
            hash,
        })
    }
}

/// A status line a reader sees (D27): who, which machine, and the
/// session's status trimmed to its line.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLine {
    pub who: String,
    pub machine: String,
    pub record: SessionRecord,
}

/// A list a reader sees, with who wrote it last.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub who: String,
    pub record: ListRecord,
}

/// A day of one machine's activity in the project, as last reported.
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub who: String,
    pub machine: String,
    pub part: ActivityPart,
}

/// What a shared project's readers see (D27): its record, every list (with
/// its tasks and decisions), every reader's status lines and the
/// activity part of every reader's ledger. Never a transcript, which is
/// never sealed to the project.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub record: Option<ProjectRecord>,
    pub lists: Vec<Listed>,
    pub status: Vec<StatusLine>,
    pub activity: Vec<Day>,
    /// Records that did not open, with why: shown, never trusted.
    pub refused: Vec<String>,
}

/// A session's Task cut to its status line (D27): its state and one-line
/// summary (without its report), and of its metadata the project,
/// machine, harness, branch, phase, PR and health — never its history,
/// plan, worktree, account or cost.
pub fn status_line(t: &Task) -> Task {
    let g = &t.metadata.gruntas;
    let kept = Extension {
        state_source: g.state_source,
        health: g.health.clone(),
        project: g.project.clone(),
        machine: g.machine.clone(),
        harness: g.harness.clone(),
        branch: g.branch.clone(),
        phase: g.phase.clone(),
        pr: g.pr.clone(),
        last_activity: g.last_activity.clone(),
        ..Extension::default()
    };
    let mut status = t.status.clone();
    if let Some(m) = status.message.as_mut() {
        m.metadata = None;
    }
    Task {
        id: t.id.clone(),
        status,
        history: Vec::new(),
        metadata: TaskMetadata { gruntas: kept },
    }
}

impl ProjectStore {
    pub fn open(me: &Me, w: &Workspace, p: &Project) -> ProjectStore {
        let who = w
            .chains
            .iter()
            .filter_map(|c| Some((c, w.list.person(&c.root())?.name.clone())))
            .flat_map(|(c, name)| {
                c.devices()
                    .iter()
                    .map(move |d| (d.id(), name.clone(), d.name.clone()))
            })
            .collect();
        let signing =
            SigningKey::from_secret(&*me.signing.secret_bytes()).expect("a signing key reads back");
        let own = me.chain.devices().iter().map(|d| d.id()).collect();
        let admins = w
            .chains
            .iter()
            .filter(|c| w.list.is_admin(&c.root()))
            .flat_map(|c| c.devices())
            .filter(|d| d.kind == DeviceKind::Device)
            .map(|d| d.id())
            .collect();
        let readers: Vec<[u8; 32]> = w.readers(p).iter().map(|x| x.root).collect();
        let chains = w
            .chains
            .iter()
            .filter(|c| readers.contains(&c.root()))
            .cloned()
            .collect();
        ProjectStore {
            api: me.api.for_project(w.ws(), &p.hex()),
            at: (w.ws().to_owned(), p.hex()),
            project_keys: p.keys.clone(),
            keys: p.keys.sealing(),
            first: p.keys.first(),
            ids: p.keys.id_key(),
            chains,
            all: w.chains.clone(),
            reads: p.reads,
            device: me.device,
            signing,
            generation: p.keys.generation(),
            who,
            own,
            admins,
            project: p.id,
            home: me.home.to_path_buf(),
        }
    }

    /// The file this machine keeps the project's pins in.
    fn pins_path(&self) -> PathBuf {
        let ws: String = self
            .at
            .0
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .collect();
        self.home
            .join(PINS)
            .join(format!("{ws}-{}.json", self.at.1))
    }

    /// The pins kept for the project's records, by record id.
    fn pins(&self) -> BTreeMap<String, KeptPin> {
        std::fs::read(self.pins_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// `seen` kept over the pins kept, each record's newer of the two
    /// (another process may have read on since), held to `MOST_PINS` by
    /// dropping those read longest ago. Best effort: a pin not kept is
    /// taken again at the next read.
    fn keep_pins(&self, seen: &BTreeMap<String, KeptPin>) {
        let mut all = self.pins();
        for (id, p) in seen {
            match all.get_mut(id) {
                Some(k) if k.version > p.version => {}
                Some(k) if k.version == p.version && k.hash == p.hash => {
                    k.seen = k.seen.max(p.seen)
                }
                _ => {
                    all.insert(id.clone(), p.clone());
                }
            }
        }
        if all.len() > MOST_PINS {
            // Never one this view took: the cap is soft for what is read.
            let mut by_age: Vec<(u64, String)> = all
                .iter()
                .filter(|(id, _)| !seen.contains_key(*id))
                .map(|(id, p)| (p.seen, id.clone()))
                .collect();
            by_age.sort();
            let over = all.len() - MOST_PINS;
            for (_, id) in by_age.into_iter().take(over) {
                all.remove(&id);
            }
        }
        let path = self.pins_path();
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        let written = std::fs::create_dir_all(path.parent().expect("a parent"))
            .and_then(|()| std::fs::write(&tmp, serde_json::to_vec(&all).expect("pins encode")))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = written {
            eprintln!("gruntas: a shared project's pins could not be kept ({e})");
        }
    }

    /// The project's id key: what its records are named by.
    pub fn ids(&self) -> &IdKey {
        &self.ids
    }

    /// The client on the project's store.
    pub fn client(&self) -> &Client {
        &self.api
    }

    /// The keys a project-scoped `shared_lists::Shared` reads and writes
    /// with, and the readers' device lists.
    pub fn list_keys(&self, chain: &Chain) -> (shared_lists::Keys, IdKey, Vec<Chain>) {
        let signing = SigningKey::from_secret(&*self.signing.secret_bytes())
            .expect("a signing key reads back");
        (
            shared_lists::Keys {
                api: Arc::new(self.api.for_project(&self.at.0, &self.at.1)),
                device: self.device,
                signing,
                keys: self.project_keys.sealing(),
                chain: chain.clone(),
            },
            self.ids.clone(),
            self.chains.clone(),
        )
    }

    fn writer(&self) -> Writer<'_> {
        Writer {
            device: self.device,
            signing: &self.signing,
            keys: &self.keys,
            current_generation: self.generation,
        }
    }

    fn reader(&self) -> SharedReader<'_> {
        SharedReader {
            keys: &self.keys,
            chains: &self.chains,
        }
    }

    fn record_writer(&self) -> Writer<'_> {
        Writer {
            device: self.device,
            signing: &self.signing,
            keys: &self.first,
            current_generation: 1,
        }
    }

    fn record_reader(&self) -> SharedReader<'_> {
        SharedReader {
            keys: &self.first,
            chains: &self.all,
        }
    }

    fn who(&self, d: &DeviceId) -> (String, String) {
        self.who.iter().find(|(x, _, _)| x == d).map_or_else(
            || (d.to_string(), String::new()),
            |(_, n, m)| (n.clone(), m.clone()),
        )
    }

    /// Every live record, every page.
    fn snapshot(&self) -> Result<Vec<wire::Stored>, Refused> {
        let mut feed = self.api.state_feed(0, Duration::ZERO).map_err(api)?;
        let mut pages = 1;
        while feed.more && pages < MOST_PAGES {
            let page = self
                .api
                .state_feed(feed.next, Duration::ZERO)
                .map_err(api)?;
            feed.records.extend(page.records);
            (feed.next, feed.more) = (page.next, page.more);
            pages += 1;
        }
        Ok(feed.records)
    }

    /// A record written at `id` over whatever version the store holds,
    /// tried again when another write wins.
    fn put(
        &self,
        kind: wire::Kind,
        id: RecordId,
        hint: Hint,
        seal: impl Fn(u64, Option<&[u8]>) -> Result<store::Sealed, store::Refusal>,
    ) -> Result<(), Refused> {
        let at = id.to_string();
        for _ in 0..3 {
            let held = self.snapshot()?.into_iter().find(|r| r.id == at);
            let replaces = held.as_ref().map_or(0, |r| r.version);
            let previous = held.as_ref().map(|r| r.sealed.clone());
            let sealed = seal(replaces + 1, previous.as_deref())
                .map_err(|r| refused("seal_refused", r.to_string()))?;
            match self.api.put_state_record(&Put {
                id: &at,
                kind,
                version: replaces + 1,
                replaces,
                hint,
                sealed: &sealed.bytes,
            }) {
                Ok(_) => return Ok(()),
                Err(e) if e.code() == wire::CONFLICT => continue,
                Err(e) => return Err(api(e)),
            }
        }
        Err(refused(
            "registry",
            "the record kept changing in the project's store. Try again",
        ))
    }

    /// This machine's days held in the store, by day: what the ledger
    /// writer's copy is measured against.
    fn own_activity(&self) -> Result<BTreeMap<String, ledger::Activity>, Refused> {
        let mut held = BTreeMap::new();
        for r in self.snapshot()? {
            if !matches!(r.kind, wire::Kind::Ledger) || r.sealed.is_empty() {
                continue;
            }
            let Some(id) = RecordId::parse(&r.id) else {
                continue;
            };
            let stored = Stored {
                id,
                kind: Kind::Ledger,
                version: r.version,
                sealed: r.sealed,
            };
            if let Ok((rec, o)) =
                ledger::open_ledger_shared(&stored, None, &self.ids, &self.reader())
                && o.signer == self.device
                && id == self.ids.ledger(&self.device, &rec.project, &rec.day)
            {
                held.insert(rec.day, rec.activity);
            }
        }
        Ok(held)
    }

    /// The project's record, written over the one held.
    pub fn put_record(&self, record: &ProjectRecord) -> Result<(), Refused> {
        let project = record
            .project()
            .ok_or_else(|| refused("invalid", "the project record's id is not one"))?;
        let id = self.ids.project_record(&project);
        self.put(wire::Kind::Project, id, Hint::None, |v, prev| {
            project_record::seal_project(record, v, prev, &self.ids, &self.record_writer())
                .map(|(_, s)| s)
        })
    }

    /// This machine's session status line, trimmed (`status_line`).
    pub fn put_status(&self, record: &SessionRecord) -> Result<(), Refused> {
        let record = SessionRecord {
            device: self.device.to_string(),
            published_at: record.published_at.clone(),
            task: status_line(&record.task),
        };
        let id = self.ids.session(&record.task.id);
        self.put(wire::Kind::Session, id, Hint::None, |v, prev| {
            session::seal_session(&record, v, prev, &self.ids, &self.writer()).map(|(_, s)| s)
        })
    }

    /// This machine's status line for session `task` removed, when held:
    /// its session left this machine's board.
    pub fn remove_status(&self, task: &str) -> Result<(), Refused> {
        let at = self.ids.session(task).to_string();
        let Some(held) = self
            .snapshot()?
            .into_iter()
            .find(|r| r.id == at && !r.sealed.is_empty())
        else {
            return Ok(());
        };
        // Only this machine's: the session may have moved to another since.
        let Some(id) = RecordId::parse(&at) else {
            return Ok(());
        };
        let stored = Stored {
            id,
            kind: Kind::Session,
            version: held.version,
            sealed: held.sealed.clone(),
        };
        if !session::open_session_shared(&stored, None, &self.ids, &self.reader())
            .is_ok_and(|(_, o)| o.signer == self.device)
        {
            return Ok(());
        }
        match self.api.remove_state_record(&at, held.version) {
            Ok(_) => Ok(()),
            Err(e) if e.code() == wire::CONFLICT || e.status == 404 => Ok(()),
            Err(e) => Err(api(e)),
        }
    }

    /// This machine's day in the project: the activity part alone, never
    /// its cost (D27). The ledger writer calls it through
    /// `Scopes::mirror_activity` for a shared project.
    pub fn put_activity(
        &self,
        project: &[u8; 32],
        day: &str,
        written_at: &str,
        activity: ledger::Activity,
    ) -> Result<(), Refused> {
        let record = LedgerRecord {
            device: self.device.to_string(),
            project: LedgerProject::Project(ProjectId(*project)),
            day: day.to_owned(),
            written_at: written_at.to_owned(),
            activity,
            cost: Vec::new(),
        };
        let id = self.ids.ledger(&self.device, &record.project, day);
        self.put(wire::Kind::Ledger, id, Hint::None, |v, prev| {
            ledger::seal_ledger(&record, v, prev, &self.ids, &self.writer()).map(|(_, s)| s)
        })
    }

    /// A list put in the project's store under its project-scoped id, at
    /// the version after any held there; its id.
    pub fn put_list(&self, record: &ListRecord) -> Result<RecordId, Refused> {
        let id = self.ids.list(
            &self.ids.canonical_project(&record.list.project),
            &record.list.key,
        );
        let body = serde_json::to_vec(record).expect("a list record encodes");
        let hint = if record
            .decisions
            .iter()
            .any(|d| d.state == gruntas_client::lists::DecisionState::Open)
        {
            Hint::NeedsYou
        } else {
            Hint::None
        };
        self.put(wire::Kind::List, id, hint, |version, previous| {
            store::seal(
                &Write {
                    kind: Kind::List,
                    id,
                    version,
                    previous,
                    body: &body,
                },
                &self.writer(),
            )
        })?;
        Ok(id)
    }

    /// `record` put under its project-scoped id only where nothing is held:
    /// whether it was; false when another write is there.
    fn create_list(&self, record: &ListRecord, tombstone: Option<u64>) -> Result<bool, Refused> {
        let id = self.ids.list(
            &self.ids.canonical_project(&record.list.project),
            &record.list.key,
        );
        let body = serde_json::to_vec(record).expect("a list record encodes");
        let hint = if record
            .decisions
            .iter()
            .any(|d| d.state == gruntas_client::lists::DecisionState::Open)
        {
            Hint::NeedsYou
        } else {
            Hint::None
        };
        let mut tombstone = tombstone;
        loop {
            let replaces = tombstone.unwrap_or(0);
            // Over a tombstone, the chain goes on from its empty bytes.
            let previous = tombstone.map(|_| &[][..]);
            let sealed = store::seal(
                &Write {
                    kind: Kind::List,
                    id,
                    version: replaces + 1,
                    previous,
                    body: &body,
                },
                &self.writer(),
            )
            .map_err(|r| refused("seal_refused", r.to_string()))?;
            match self.api.put_state_record(&Put {
                id: &id.to_string(),
                kind: wire::Kind::List,
                version: replaces + 1,
                replaces,
                hint,
                sealed: &sealed.bytes,
            }) {
                Ok(_) => return Ok(true),
                // A tombstone the feed's snapshot leaves out: once more,
                // over it. A live record there is another write's.
                Err(e) if e.code() == wire::CONFLICT && tombstone.is_none() => {
                    match wire::conflict_version(&e) {
                        Some(v)
                            if !self
                                .snapshot()?
                                .iter()
                                .any(|r| r.id == id.to_string() && !r.sealed.is_empty()) =>
                        {
                            tombstone = Some(v)
                        }
                        _ => return Ok(false),
                    }
                }
                Err(e) if e.code() == wire::CONFLICT => return Ok(false),
                Err(e) => return Err(api(e)),
            }
        }
    }

    /// The list record the store holds as `r`, when this person wrote it.
    fn written_by_me(&self, r: &wire::Stored) -> Option<ListRecord> {
        let id = RecordId::parse(&r.id)?;
        let stored = Stored {
            id,
            kind: Kind::List,
            version: r.version,
            sealed: r.sealed.clone(),
        };
        let o = store::open_shared(&stored, None, &self.reader())
            .ok()
            .filter(|o| self.own.contains(&o.signer))?;
        o.body::<ListRecord>().ok()
    }

    /// This person's own records in the project's store sealed under an
    /// older key than the newest (or another key of its generation), sealed
    /// again under it, each opened under the key of `held` it is sealed with (R-PRJ-25: as after a user
    /// key rotation, every writer reseals what it wrote): a list written by
    /// any of `mine`'s devices, a status line or day by this machine. The
    /// project's record stays under generation 1. How many were.
    pub fn reseal(&self, held: &[ProjectKeys], mine: &Chain) -> Result<usize, Refused> {
        let mut n = 0;
        for r in self.snapshot()? {
            let kind = match r.kind {
                wire::Kind::List => Kind::List,
                wire::Kind::Session => Kind::Session,
                wire::Kind::Ledger => Kind::Ledger,
                _ => continue,
            };
            let (Some(id), Ok(g)) = (RecordId::parse(&r.id), e2e::person_generation(&r.sealed))
            else {
                continue;
            };
            if g > self.generation {
                continue;
            }
            let stored = Stored {
                id,
                kind,
                version: r.version,
                sealed: r.sealed.clone(),
            };
            let mine = std::slice::from_ref(mine);
            // At the newest generation, one sealed under another admin's key
            // of it (two who rotated at once, and readers took the other).
            if g == self.generation
                && store::open_shared(
                    &stored,
                    None,
                    &SharedReader {
                        keys: &self.keys,
                        chains: mine,
                    },
                )
                .is_ok()
            {
                continue;
            }
            let Some(o) = held.iter().filter(|k| k.generation() == g).find_map(|k| {
                store::open_shared(
                    &stored,
                    None,
                    &SharedReader {
                        keys: &k.sealing(),
                        chains: mine,
                    },
                )
                .ok()
            }) else {
                continue;
            };
            if kind != Kind::List && o.signer != self.device {
                continue;
            }
            let sealed = store::seal(
                &Write {
                    kind,
                    id,
                    version: r.version + 1,
                    previous: Some(&r.sealed[..]),
                    body: o.body.as_bytes(),
                },
                &self.writer(),
            )
            .map_err(|e| refused("seal_refused", e.to_string()))?;
            match self.api.put_state_record(&Put {
                id: &r.id,
                kind: r.kind,
                version: r.version + 1,
                replaces: r.version,
                hint: r.hint,
                sealed: &sealed.bytes,
            }) {
                Ok(_) => n += 1,
                Err(e) if e.code() == wire::CONFLICT => {}
                Err(e) => return Err(api(e)),
            }
        }
        Ok(n)
    }

    /// What its readers see, every record opened against their device
    /// lists and the pin this machine keeps for it: a record that does not
    /// open, or that the registry rolled back below or forked from a
    /// version this machine read, is named in `refused`, never shown. The
    /// pins move on to what was taken.
    pub fn view(&self) -> Result<View, Refused> {
        let mut v = View::default();
        let kept = self.pins();
        let mut seen: BTreeMap<String, KeptPin> = BTreeMap::new();
        let now = jiff::Timestamp::now().as_second().max(0).cast_unsigned();
        for r in self.snapshot()? {
            // One who doesn't read the project sees its name alone (D25).
            if !self.reads && r.kind != wire::Kind::Project {
                continue;
            }
            let Some(id) = RecordId::parse(&r.id) else {
                continue;
            };
            let kind = match r.kind {
                wire::Kind::Project => Kind::Project,
                wire::Kind::List => Kind::List,
                wire::Kind::Session => Kind::Session,
                wire::Kind::Ledger => Kind::Ledger,
                _ => continue,
            };
            let stored = Stored {
                id,
                kind,
                version: r.version,
                sealed: r.sealed.clone(),
            };
            let refuse = |why: String| format!("{} record {}: {why}", kind.wire(), r.id);
            let pin = kept.get(&r.id).and_then(KeptPin::pin);
            let pin = pin.as_ref();
            let mut take = |o: &store::Opened| {
                seen.insert(
                    r.id.clone(),
                    KeptPin {
                        version: o.pin.version,
                        hash: e2e::hex(&o.pin.hash),
                        seen: now,
                    },
                );
            };
            match kind {
                // Written by an admin's machine, about this project in this
                // workspace: a member's or the registry's record is no name
                // for it.
                Kind::Project => match project_record::open_project_shared(
                    &stored,
                    pin,
                    &self.ids,
                    &self.record_reader(),
                ) {
                    Ok((rec, o))
                        if rec.project() == Some(ProjectId(self.project))
                            && rec.scope == Scope::workspace(&self.at.0)
                            && self.admins.contains(&o.signer) =>
                    {
                        take(&o);
                        v.record = Some(rec);
                    }
                    Ok(_) => v.refused.push(refuse(
                        "it is not this project's record, written by an admin".into(),
                    )),
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
                Kind::Session => {
                    match session::open_session_shared(&stored, pin, &self.ids, &self.reader()) {
                        Ok((rec, o)) => {
                            take(&o);
                            let (who, machine) = self.who(&o.signer);
                            v.status.push(StatusLine {
                                who,
                                machine,
                                record: rec,
                            });
                        }
                        Err(e) => v.refused.push(refuse(e.to_string())),
                    }
                }
                Kind::Ledger => {
                    match ledger::open_ledger_shared(&stored, pin, &self.ids, &self.reader()) {
                        Ok((rec, o)) => {
                            take(&o);
                            let (who, machine) = self.who(&o.signer);
                            v.activity.push(Day {
                                who,
                                machine,
                                part: rec.activity_part(),
                            });
                        }
                        Err(e) => v.refused.push(refuse(e.to_string())),
                    }
                }
                _ => match store::open_shared(&stored, pin, &self.reader())
                    .and_then(|o| Ok((o.body::<ListRecord>()?, o)))
                {
                    Ok((rec, o))
                        if self.ids.list(
                            &self.ids.canonical_project(&rec.list.project),
                            &rec.list.key,
                        ) == id =>
                    {
                        take(&o);
                        let (who, _) = self.who(&o.signer);
                        v.lists.push(Listed { who, record: rec });
                    }
                    Ok(_) => v
                        .refused
                        .push(refuse("it holds another list than its id names".into())),
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
            }
        }
        // Written when a pin moved on, or one is a day stale.
        if seen.iter().any(|(id, p)| {
            kept.get(id).is_none_or(|k| {
                k.version != p.version || k.hash != p.hash || k.seen + PIN_SEEN_EVERY < p.seen
            })
        }) {
            self.keep_pins(&seen);
        }
        Ok(v)
    }
}

/// This person's unfinished lists of `p`'s origins moved from their own
/// store into the project's (D28, R-PRJ-22): each put under its
/// project-scoped id, then its personal copy removed, so none is left.
/// Finished lists stay personal, and so does one whose id another
/// reader's list holds. How many moved.
pub fn adopt(
    w: &Workspace,
    p: &Project,
    project: &ProjectStore,
    personal: &shared_lists::Shared,
) -> Result<usize, Refused> {
    let mut moved = 0;
    let held = project.snapshot()?;
    for mine in personal.lists(None).map_err(|e| refused("registry", e))? {
        let l = &mine.record.list;
        if l.state.is_finished() || w.tag(&l.project).is_none_or(|t| !p.tags.contains(&t)) {
            continue;
        }
        let at = project
            .ids
            .list(&project.ids.canonical_project(&l.project), &l.key)
            .to_string();
        // Put only where nothing is: a list there already is this person's
        // from a move that stopped before its personal copy went, or another
        // reader's of the same key, which is never written over.
        let there = match held.iter().find(|r| r.id == at) {
            Some(r) if !r.sealed.is_empty() => Ok(match project.written_by_me(r) {
                // Changed here while it went to the person's store (publish
                // off, the project not reached): the newer copy wins.
                Some(theirs)
                    if theirs != mine.record
                        && mine.record.list.updated_at.parse::<jiff::Timestamp>().ok()
                            > theirs.list.updated_at.parse::<jiff::Timestamp>().ok() =>
                {
                    match project.put_list(&mine.record) {
                        Ok(_) => true,
                        Err(e) => {
                            eprintln!(
                                "gruntas: your list {} could not move into the shared project yet ({e})",
                                l.key
                            );
                            continue;
                        }
                    }
                }
                // The project's copy is as new or newer (the last writer's
                // clock decides, as for any two machines' writes).
                Some(_) => true,
                None => false,
            }),
            Some(r) => project.create_list(&mine.record, Some(r.version)),
            None => project.create_list(&mine.record, None),
        };
        let there = match there {
            Ok(b) => b,
            Err(e) => {
                eprintln!(
                    "gruntas: your list {} could not move into the shared project yet ({e})",
                    l.key
                );
                continue;
            }
        };
        if !there {
            eprintln!(
                "gruntas: your list {} stays personal: another reader of the project holds a list of that name",
                l.key
            );
            continue;
        }
        match personal.remove_at(&mine.id, mine.version) {
            Ok(()) => moved += 1,
            Err(e) => eprintln!(
                "gruntas: your list {} moved into the shared project; its personal copy goes next time ({e})",
                l.key
            ),
        }
    }
    Ok(moved)
}

// ------------------------------------------------- restricting (PJ10)

/// The line a restriction below Business is refused with (D26).
pub fn business_line(workspace: &str) -> String {
    format!(
        "Restricting a project to a cluster is on Business. {workspace}'s projects stay open to everyone in it: gruntas billing"
    )
}

/// The line a person who can't read a project shared for their repository
/// sees once (D29): naming the cluster of a restricted one.
pub fn hint_line(workspace_name: &str, cluster: Option<&str>) -> String {
    match cluster {
        Some(c) => format!(
            "{workspace_name} has a project for this repo, but you can't see it yet. Ask an admin to add you to the cluster {c}"
        ),
        None => format!(
            "{workspace_name} has a project for this repo, but you can't see it yet. Ask an admin"
        ),
    }
}

const ROTATED: &str = "projects/rotated.json";
const KEY_WRAPS: &str = "projects/key_wraps.json";

fn marks(home: &Path, file: &str) -> Vec<String> {
    std::fs::read(home.join(file))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_marks(home: &Path, file: &str, marks: &[String]) {
    let path = home.join(file);
    let _ = std::fs::create_dir_all(path.parent().expect("a parent"));
    let tmp = path.with_extension("tmp");
    let _ = std::fs::write(&tmp, serde_json::to_vec(marks).expect("marks encode"))
        .and_then(|()| std::fs::rename(&tmp, &path));
}

/// What a reader's request to leave a restricted project seals (D30): the
/// project, bound to the workspace. Sealed to the admins' machines and
/// carried as a share request is.
#[derive(serde::Serialize, serde::Deserialize)]
struct Leaving {
    workspace: String,
    leave: String,
    /// The list's head when they left: a request from before an admin let
    /// them back is stale, and never signed.
    at: u64,
}

/// On an admin's device, the removals readers filed by leaving a project
/// signed onto the list (D30): each from a machine of the person it
/// removes, about a restricted project they read and have read since
/// before they filed it, so a request replayed after an admin let them
/// back signs nothing; each request ended once signed, or once there is
/// nothing to sign. The list as it stands after.
fn sign_leaves(me: &Me, device_key: &DeviceKey, w: Workspace, now: u64) -> Workspace {
    let Ok(open) = me.api.share_requests(w.ws()) else {
        return w;
    };
    let mut list = w.list.clone();
    for r in open {
        let Some(from) = DeviceId::parse(&r.from) else {
            continue;
        };
        let Some(person) = list.people().iter().find(|p| p.user == r.user).cloned() else {
            continue;
        };
        let Some(dev) = w
            .chains
            .iter()
            .find(|c| c.root() == person.root)
            .and_then(|c| {
                c.devices()
                    .iter()
                    .find(|d| d.id() == from && d.kind == DeviceKind::Device)
            })
        else {
            continue;
        };
        let Ok(plain) = e2e::open_from_devices(
            &r.sealed,
            LABEL_REQUEST,
            LABEL_REQUEST_KEY,
            &from,
            &dev.signing,
            device_key,
        ) else {
            continue;
        };
        let Ok(leaving) = serde_json::from_slice::<Leaving>(&plain) else {
            continue;
        };
        let Some(project) = e2e::unhex(&leaving.leave).and_then(|b| <[u8; 32]>::try_from(b).ok())
        else {
            continue;
        };
        if leaving.workspace != w.ws() {
            continue;
        }
        let due = list
            .project(&project)
            .is_some_and(|p| p.restricted.is_some() && p.joined_at(&person.root) <= leaving.at)
            && list.reads(&person.root, &project);
        if due {
            match people::append(me, &list, Change::Removal(project, person.root), now) {
                Ok(l) => list = l,
                Err(_) => continue,
            }
        }
        let _ = me.api.end_share_request(w.ws(), &r.id);
    }
    Workspace { list, ..w }
}

/// Held while this machine makes or wraps a project's key, or makes the
/// workspace key's next generation, so its daemon and a command never make
/// two keys at one seq.
const KEYS_LOCK: &str = "projects/keys.lock";

/// `KEYS_LOCK`, held until the file is dropped; None when it can't be.
fn keys_lock(me: &Me) -> Option<std::fs::File> {
    let lock = std::fs::create_dir_all(me.home.join("projects"))
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(me.home.join(KEYS_LOCK))
        })
        .ok()?;
    lock.lock().ok()?;
    Some(lock)
}

/// On an admin's device, once a person was removed from the list since the
/// workspace key's current generation (`PeopleList::workspace_key_due`),
/// the next one (WSROT): made, its entry's link carrying the current one,
/// wrapped to everyone left (to this person's own machines without fail,
/// so the list never names a key no wrap was made to; anyone else
/// unreachable is wrapped by `wrap_missing` the next time), then signed
/// onto the list.
/// From then on every share is under it, which the removed person never
/// holds. Two admins at once both sign at one seq: the list's chaining
/// takes one, the other's append is refused, and the key it wrapped is one
/// the list names for no one, which every reader passes over. The
/// workspace as it stands after; unchanged when nothing is due.
pub fn rotate_workspace_key(
    me: &Me,
    device_key: &DeviceKey,
    w: &Workspace,
    now: u64,
) -> Result<Workspace, Refused> {
    let mine = me.chain.root();
    if !w.list.workspace_key_due() || !w.list.is_admin(&mine) {
        return Ok(w.clone());
    }
    let _lock = keys_lock(me).ok_or_else(|| {
        refused(
            "keys_locked",
            format!(
                "this machine's key lock ({}) can't be taken",
                me.home.join(KEYS_LOCK).display()
            ),
        )
    })?;
    // Read under the lock: another process here may have made it since.
    let w = read(me, device_key, w.ws())?;
    if !w.list.workspace_key_due() {
        return Ok(w);
    }
    let ws = w.ws().to_owned();
    let current = w.current_key().ok_or_else(|| no_key(&w))?;
    let next = WorkspaceKey::generate(current.generation() + 1);
    let entry = KeyEntry {
        generation: next.generation(),
        id: next.id(&ws),
        link: next.link(current, &ws),
    };
    let (me_first, others): (Vec<Person>, Vec<Person>) = w
        .list
        .people()
        .iter()
        .cloned()
        .partition(|p| p.root == mine);
    if let (_, Some(e)) = wrap_to_people(me, &w, &next, &me_first) {
        return Err(e);
    }
    let _ = wrap_to_people(me, &w, &next, &others);
    let list = people::append(me, &w.list, Change::WorkspaceKey(entry), now)?;
    let mut ring = w.ring;
    ring.push(next);
    Ok(Workspace { list, ring, ..w })
}

/// `p`'s key, sealing now, wrapped to each person of `to` it is not wrapped
/// to yet by this machine (`done`, marks `workspace:project:key id:root:device list seq`),
/// to every device of theirs but a recovery kit. How many; the first
/// refusal, if any.
fn wrap_key(
    me: &Me,
    w: &Workspace,
    p: &Project,
    keys: &ProjectKeys,
    since: u64,
    to: &[(&Person, &Chain)],
    done: &mut Vec<String>,
) -> (usize, Option<Refused>) {
    let kid = keys.key_id(w.ws(), &p.id);
    let (mut n, mut first) = (0, None);
    for (r, c) in to {
        let mark = format!(
            "{}:{}:{}:{}:{}",
            w.ws(),
            p.hex(),
            e2e::hex(&kid),
            e2e::hex(&r.root),
            c.head().seq
        );
        let devices: Vec<DevicePublic> = c
            .devices()
            .iter()
            .filter(|d| d.kind != DeviceKind::Recovery)
            .map(|d| d.device)
            .take(e2e::MAX_DEVICE_RECIPIENTS)
            .collect();
        if done.contains(&mark) || devices.is_empty() {
            continue;
        }
        let put = workspace_key::seal_rotation(
            keys,
            w.ws(),
            &p.id,
            since,
            &me.device,
            me.signing,
            &devices,
        )
        .map_err(|e| refused("wrap_refused", e.0))
        .and_then(|sealed| {
            me.api
                .put_project_key(
                    w.ws(),
                    &p.hex(),
                    keys.generation(),
                    &r.user,
                    &me.device.to_string(),
                    &sealed,
                )
                .map_err(api)
        });
        match put {
            Ok(()) => {
                done.push(mark);
                n += 1;
            }
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    (n, first)
}

/// On an admin's device, each shared project's key made again when a reader
/// was taken away since it was last (R-PRJ-25), and the newest wrapped to
/// every reader it is not wrapped to yet: a person added to its cluster. A
/// reader's own machines hand it on to a machine they add (`wrap_own`). A
/// project never restricted and never left keeps generation 1, which the
/// workspace key carries. A key is made at the list's head, at most once
/// per seq, so none is dated past an entry that would then not rotate it;
/// another admin's, made at the same seq, is told from it by its id. An
/// admin who left the project makes none while another admin could. How
/// many people were wrapped a key; the first refusal, if any.
pub fn rotate_and_wrap(me: &Me, w: &Workspace) -> (usize, Option<Refused>) {
    let mine = me.chain.root();
    if !w.list.is_admin(&mine) {
        return (0, None);
    }
    let Some(_lock) = keys_lock(me) else {
        return (0, None);
    };
    let ws = w.ws().to_owned();
    // Read under the lock: another process here may have made a key since.
    let (mut made, mut done) = (marks(me.home, ROTATED), marks(me.home, KEY_WRAPS));
    let (made_before, done_before) = (made.len(), done.len());
    let (mut n, mut first) = (0, None);
    for sp in w
        .list
        .projects()
        .iter()
        .filter(|sp| sp.rotate_after > sp.seq)
    {
        let Some(p) = w.open(sp) else { continue };
        let others = w
            .list
            .admins()
            .iter()
            .any(|a| *a != mine && !sp.removed.contains(a));
        if sp.removed.contains(&mine) && others {
            continue;
        }
        let readers: Vec<(&Person, &Chain)> = w
            .list
            .readers(&sp.project)
            .into_iter()
            .filter_map(|r| Some((r, w.chains.iter().find(|c| c.root() == r.root)?)))
            .filter(|(_, c)| c.devices().iter().any(|d| d.kind != DeviceKind::Recovery))
            .collect();
        let (keys, since) = if p.current && p.keys.generation() > 1 {
            (p.keys.clone(), p.since)
        } else {
            // The last key this machine made: while late enough and wrapped
            // to every reader, nothing to do; at this seq already, none
            // again (the next entry, at most 3 days off, lets it).
            let prefix = format!("{ws}:{}:", p.hex());
            let last = made
                .iter()
                .filter_map(|m| m.strip_prefix(&prefix)?.split_once(':'))
                .filter_map(|(since, kid)| Some((since.parse::<u64>().ok()?, kid.to_owned())))
                .max_by_key(|(since, _)| *since);
            let head = w.list.head().seq;
            if let Some((since, kid)) = &last
                && ((*since >= sp.rotate_after
                    && readers.iter().all(|(r, c)| {
                        done.contains(&format!(
                            "{prefix}{kid}:{}:{}",
                            e2e::hex(&r.root),
                            c.head().seq
                        ))
                    }))
                    || *since >= head)
            {
                continue;
            }
            let keys = p.keys.at_share().rotate(head);
            made.push(format!(
                "{prefix}{head}:{}",
                e2e::hex(&keys.key_id(&ws, &p.id))
            ));
            (keys, head)
        };
        let (k, e) = wrap_key(me, w, &p, &keys, since, &readers, &mut done);
        n += k;
        if let Some(e) = e {
            first.get_or_insert(e);
        }
    }
    if made.len() > made_before {
        save_marks(me.home, ROTATED, &made);
    }
    if done.len() > done_before {
        save_marks(me.home, KEY_WRAPS, &done);
    }
    (n, first)
}

/// On a reader's machine, the key each of its projects seals under handed
/// on to this person's own machines (a machine added since an admin's
/// wrapped it), once per key and device list.
fn wrap_own(me: &Me, w: &Workspace, projects: &[Project]) {
    let mut done = marks(me.home, KEY_WRAPS);
    let before = done.len();
    let me_person = w.list.person(&me.chain.root()).cloned();
    let Some(person) = me_person else { return };
    for p in projects
        .iter()
        .filter(|p| p.current && p.keys.generation() > 1)
    {
        let mark = format!(
            "{}:{}:{}:own:{}",
            w.ws(),
            p.hex(),
            e2e::hex(&p.keys.key_id(w.ws(), &p.id)),
            me.chain.head().seq
        );
        if done.contains(&mark) {
            continue;
        }
        let mut scratch = Vec::new();
        if wrap_key(
            me,
            w,
            p,
            &p.keys,
            p.since,
            &[(&person, me.chain)],
            &mut scratch,
        )
        .0 > 0
        {
            done.push(mark);
        }
    }
    if done.len() > before {
        save_marks(me.home, KEY_WRAPS, &done);
    }
}

/// What an admin's device does each time it reads the workspace (R-PRJ-25:
/// "on the next admin device online"): signs the removals readers filed,
/// makes the workspace key's next generation once a person was removed
/// from the list (WSROT), makes each project's key again where a reader
/// was taken away, and wraps keys to whoever lacks them. A member's device
/// does nothing. The workspace as it stands after.
pub fn keep(me: &Me, device_key: &DeviceKey, w: Workspace, now: u64) -> Workspace {
    if !w.list.is_admin(&me.chain.root()) {
        return w;
    }
    let w = sign_leaves(me, device_key, w, now);
    let w = match rotate_workspace_key(me, device_key, &w, now) {
        Ok(rotated) => rotated,
        // Lost to another admin's, or refused: read again for theirs, or
        // tried again the next time.
        Err(_) => read(me, device_key, w.ws()).unwrap_or(w),
    };
    let _ = wrap_missing(me, &w);
    if rotate_and_wrap(me, &w).0 == 0 {
        return w;
    }
    // Read again: this machine may have been wrapped a key it just made.
    let rotations = rotations(me, device_key, &w.list, &w.chains);
    Workspace { rotations, ..w }
}

/// A shared project, by an origin of it, on an admin's device: refused
/// when it isn't one, or this person isn't an admin.
fn admin_project(me: &Me, w: &Workspace, origin: &str, verb: &str) -> Result<Project, Refused> {
    if !w.list.is_admin(&me.chain.root()) {
        return Err(refused(
            "not_admin",
            format!("only an admin of the workspace runs gruntas project {verb}"),
        ));
    }
    w.find(origin).ok_or_else(|| {
        refused(
            "not_shared",
            format!("{origin} isn't shared. An admin shares it first: gruntas project share"),
        )
    })
}

/// `gruntas project restrict <cluster>` (D25, R-PRJ-25) on an admin's
/// device: the project restricted to a named cluster's people, its key
/// made again at once and wrapped to them alone. Refused below Business
/// (by the registry's word, before anything is signed), for a cluster the
/// list doesn't have, or one it is restricted to already. Its readers.
pub fn restrict(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    workspace_name: &str,
    origin: &str,
    cluster: &str,
    now: u64,
) -> Result<usize, Refused> {
    let origin = &Target {
        origin: origin.to_owned(),
        alias: "project".into(),
        name: "project".into(),
        also: Vec::new(),
    }
    .canonical()?
    .origin;
    let w = read(me, device_key, ws)?;
    let p = admin_project(me, &w, origin, "restrict")?;
    if me.api.shared_projects(ws).map_err(api)?.plan != "business" {
        return Err(refused("upgrade", business_line(workspace_name)));
    }
    if w.list.cluster(cluster).is_none() {
        return Err(refused(
            "no_such_cluster",
            format!(
                "{workspace_name} has no cluster {cluster}. Create it: gruntas cluster create {cluster}"
            ),
        ));
    }
    if p.restricted.as_deref() == Some(cluster) {
        return Err(refused(
            "already_restricted",
            format!("it is restricted to {cluster} already"),
        ));
    }
    let list = people::append(me, &w.list, Change::Restrict(p.id, cluster.to_owned()), now)
        .map_err(|r| match r.code {
            "need_business" => refused("upgrade", business_line(workspace_name)),
            _ => r,
        })?;
    let w = keep(me, device_key, Workspace { list, ..w }, now);
    Ok(w.list.readers(&p.id).len())
}

/// `gruntas project open` (D25) on an admin's device: a restricted project
/// open to everyone on the list again, its key wrapped to whoever lacks
/// it. Its readers.
pub fn open(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    origin: &str,
    now: u64,
) -> Result<usize, Refused> {
    let origin = &Target {
        origin: origin.to_owned(),
        alias: "project".into(),
        name: "project".into(),
        also: Vec::new(),
    }
    .canonical()?
    .origin;
    let w = read(me, device_key, ws)?;
    let p = admin_project(me, &w, origin, "open")?;
    if p.restricted.is_none() {
        return Err(refused(
            "already_open",
            "it is open to the whole workspace already",
        ));
    }
    let list = people::append(me, &w.list, Change::Open(p.id), now)?;
    let w = keep(me, device_key, Workspace { list, ..w }, now);
    Ok(w.list.readers(&p.id).len())
}

/// What `leave` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Left {
    /// An open project: unfollowed here (D30).
    Unfollowed,
    /// A restricted one: this machine stopped at once, and the removal is
    /// signed (an admin's device) or filed for an admin to sign.
    Left { signed: bool },
}

/// `gruntas project leave` (D30). Leaving an open project is unfollowing
/// it. Leaving a restricted one takes effect here at once — this machine
/// publishes nothing more to it and drops what it holds of it (`lists`,
/// its lists' directory), its unfinished lists going back to the person's
/// own store (`personal`) — and files the removal for an admin to sign: on
/// an admin's own device, signed now. There is no coming back but an admin
/// adding them to its cluster again.
pub fn leave(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    origin: &str,
    lists: Option<&Path>,
    personal: Option<&shared_lists::Shared>,
    now: u64,
) -> Result<Left, Refused> {
    let origin = &Target {
        origin: origin.to_owned(),
        alias: "project".into(),
        name: "project".into(),
        also: Vec::new(),
    }
    .canonical()?
    .origin;
    let w = read(me, device_key, ws)?;
    let p = w
        .find(origin)
        .ok_or_else(|| refused("not_shared", format!("{origin} isn't a shared project")))?;
    let mut prefs = Prefs::load(me.home);
    if p.restricted.is_none() {
        prefs.follow.insert(p.hex(), false);
        prefs
            .save(me.home)
            .map_err(|e| refused("prefs_unsaved", e))?;
        return Ok(Left::Unfollowed);
    }
    if !p.reads {
        return Err(refused("not_a_reader", "you don't read this project"));
    }
    // Each leave binds to its own head: one an admin overtook before this
    // machine saw it must not end this one.
    prefs.left.insert(p.hex(), w.list.head().seq);
    prefs.read.retain(|x| *x != p.hex());
    prefs
        .save(me.home)
        .map_err(|e| refused("prefs_unsaved", e))?;
    if let Some(personal) = personal {
        reclaim(me, &w, &p, personal);
    }
    if let Some(dir) = lists {
        drop_held(dir, &w, &p);
    }
    // An admin signs their own removal; the key is made again by another
    // admin's machine (`rotate_and_wrap`).
    if w.list.is_admin(&me.chain.root()) {
        people::append(me, &w.list, Change::Removal(p.id, me.chain.root()), now)?;
        return Ok(Left::Left { signed: true });
    }
    let to: Vec<DevicePublic> = w
        .chains
        .iter()
        .filter(|c| w.list.is_admin(&c.root()))
        .flat_map(|c| c.devices())
        .filter(|d| d.kind == DeviceKind::Device)
        .map(|d| d.device)
        .take(e2e::MAX_DEVICE_RECIPIENTS)
        .collect();
    if to.is_empty() {
        return Err(refused(
            "no_admin",
            "this machine left the project, but no admin's machine can be reached to sign it. Run this again later",
        ));
    }
    let body = serde_json::to_vec(&Leaving {
        workspace: ws.to_owned(),
        leave: p.hex(),
        at: w.list.head().seq,
    })
    .expect("a leaving encodes");
    let sealed = e2e::seal_to_devices(
        LABEL_REQUEST,
        LABEL_REQUEST_KEY,
        &me.device,
        me.signing,
        &to,
        &body,
    )
    .map_err(|e| refused("request_refused", e.0))?;
    me.api
        .file_share_request(ws, &me.device.to_string(), &sealed)
        .map_err(api)?;
    Ok(Left::Left { signed: false })
}

/// This person's unfinished lists in `p`'s store, which they no longer
/// read, moved back to their own store (D29: one who can't read a project
/// works personally): each opened under a key they held, written by one of
/// their devices, put where no personal list of its key is, then removed
/// from the project. How many.
pub fn reclaim(me: &Me, w: &Workspace, p: &Project, personal: &shared_lists::Shared) -> usize {
    reclaim_where(me, w, p, personal, |l, _| !l.list.state.is_finished())
}

/// `reclaim`, of the person's lists in `p`'s store that `which` takes.
fn reclaim_where(
    me: &Me,
    w: &Workspace,
    p: &Project,
    personal: &shared_lists::Shared,
    which: impl Fn(&ListRecord, &DeviceId) -> bool,
) -> usize {
    let store = ProjectStore::open(me, w, p);
    let Ok(held) = store.snapshot() else { return 0 };
    let mut n = 0;
    for r in held
        .iter()
        .filter(|r| r.kind == wire::Kind::List && !r.sealed.is_empty())
    {
        let (Some(id), Ok(g)) = (RecordId::parse(&r.id), e2e::person_generation(&r.sealed)) else {
            continue;
        };
        let stored = Stored {
            id,
            kind: Kind::List,
            version: r.version,
            sealed: r.sealed.clone(),
        };
        let opened = w
            .held(p)
            .iter()
            .filter(|k| k.generation() == g)
            .find_map(|k| {
                store::open_shared(
                    &stored,
                    None,
                    &SharedReader {
                        keys: &k.sealing(),
                        chains: std::slice::from_ref(me.chain),
                    },
                )
                .ok()
            });
        let Some((record, signer)) =
            opened.and_then(|o| Some((o.body::<ListRecord>().ok()?, o.signer)))
        else {
            continue;
        };
        if !which(&record, &signer) || !personal.create(&record).unwrap_or(false) {
            continue;
        }
        let _ = store.api.remove_state_record(&r.id, r.version);
        n += 1;
    }
    n
}

/// What this machine holds of `p`'s lists in `lists.json` (central state
/// D17: the store's cache), dropped: every list of an origin of `p`. Its
/// queued changes stay in the outbox and go to the person's own store.
pub fn drop_held(dir: &Path, w: &Workspace, p: &Project) {
    let _ = crate::daemon::lists::Store::update(dir, jiff::Timestamp::now(), |s| {
        s.forget(|origin| w.tag(origin).is_some_and(|t| p.tags.contains(&t)));
        Ok(())
    });
}

// -------------------------------------------------------- this machine

const PREFS: &str = "projects/sharing.json";

/// What this machine keeps about shared projects (D24, D25, D30), by
/// project id (hex).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// Followed (true) or muted (false); followed when unsaid.
    pub follow: BTreeMap<String, bool>,
    /// Projects this machine publishes nothing to.
    pub publish_off: Vec<String>,
    /// Projects whose publishing notice this machine has given.
    pub noticed: Vec<String>,
    /// Notices given and not shown yet: the next `gruntas status` or
    /// `gruntas project` command shows them (D33).
    pub pending: Vec<String>,
    /// The workspace an origin is bound to on this machine.
    pub here: BTreeMap<String, String>,
    /// Restricted projects this person left here (D30), each with the
    /// list's head when they left: nothing more is published to them, until
    /// the list signs the removal or says an admin let them back after it.
    pub left: BTreeMap<String, u64>,
    /// Projects this machine has read and written to: one it no longer may
    /// is dropped from it once (R-PRJ-25).
    pub read: Vec<String>,
    /// Projects whose hint this machine has given a non-reader (D29).
    pub hinted: Vec<String>,
    /// Origins this machine writes to a shared project after its
    /// repository was renamed to them (D8: renamed, the default), until the
    /// list holds them: the new origin, and the one the project holds.
    pub renamed: BTreeMap<String, String>,
    /// Renames of a shared project waiting for an admin's answer on this
    /// machine (D8, D33): asked at the next interactive command.
    pub asks: Vec<Rename>,
    /// The renames this machine has asked about (`project:new origin`):
    /// never asked again here.
    pub asked: Vec<String>,
    /// Origins renamed on before their rename was answered, each with the
    /// origin it moved on to last: a no to that one takes them back too.
    pub chained: BTreeMap<String, String>,
}

/// A shared project's repository renamed on this machine (D8): the
/// project (hex), its alias, the origin it was seen under and the new one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rename {
    pub project: String,
    pub alias: String,
    pub was: String,
    pub new: String,
}

/// The question a shared project's rename asks its admin (D8).
pub fn rename_question(r: &Rename) -> String {
    format!(
        "{}'s repo moved to {} (was {}). Is it the same project, renamed (keep lists and rules)? No makes it a different project",
        r.alias, r.new, r.was
    )
}

/// The rename question waiting for an answer, as `gruntas status` shows it
/// off a terminal (D33): renamed meanwhile, the default.
pub fn rename_pending_line(r: &Rename) -> String {
    format!(
        "{}'s repo moved to {} (was {}): kept as {} for now. Renamed, or a different project? You're asked at your next gruntas command in a terminal",
        r.alias, r.new, r.was, r.alias
    )
}

/// What a member's machine says once of a shared project's rename: only an
/// admin adds the new origin for everyone.
pub fn rename_member_line(r: &Rename) -> String {
    format!(
        "{}'s repo moved to {} (was {}): this machine's work there stays in the shared project. An admin adds the new origin for everyone when their machine sees the move",
        r.alias, r.new, r.was
    )
}

impl Prefs {
    fn path(home: &Path) -> PathBuf {
        home.join(PREFS)
    }

    pub fn load(home: &Path) -> Prefs {
        std::fs::read(Self::path(home))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let path = Self::path(home);
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().expect("a parent"))?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(self).expect("prefs encode"))?;
            std::fs::rename(&tmp, &path)
        };
        write().map_err(|e| format!("{} could not be written: {e}", path.display()))
    }

    pub fn followed(&self, project: &str) -> bool {
        self.follow.get(project).copied().unwrap_or(true)
    }

    pub fn publishing(&self, project: &str) -> bool {
        !self.publish_off.iter().any(|p| p == project)
    }

    pub fn set_publishing(&mut self, project: &str, on: bool) {
        self.publish_off.retain(|p| p != project);
        if !on {
            self.publish_off.push(project.to_owned());
        }
    }

    /// The workspace `origin` is bound to here (D24), if one was chosen.
    pub fn bound(&self, origin: &str) -> Option<&str> {
        self.here.get(origin).map(String::as_str)
    }
}

/// The publishing notice (D30, R-PRJ-27).
pub fn notice_line(alias: &str, workspace_name: &str, readers: usize) -> String {
    let people = if readers == 1 {
        "1 person".to_owned()
    } else {
        format!("{readers} people")
    };
    format!(
        "{alias} is shared with {workspace_name}: your agents' status here is visible to {people}. Keep this machine's work private: gruntas project publish off"
    )
}

/// The publishing notice given once per machine and project: queued the
/// first time, for the next interactive command to show (`take_notices`);
/// never again here, nor while this machine publishes nothing to it.
/// Whether it was queued now.
pub fn notice(
    home: &Path,
    project: &str,
    alias: &str,
    workspace_name: &str,
    readers: usize,
) -> bool {
    let mut prefs = Prefs::load(home);
    if prefs.noticed.iter().any(|p| p == project) || !prefs.publishing(project) {
        return false;
    }
    prefs.noticed.push(project.to_owned());
    prefs
        .pending
        .push(notice_line(alias, workspace_name, readers));
    prefs.save(home).is_ok()
}

/// The notices queued and not shown yet, taken: each is shown once.
pub fn take_notices(home: &Path) -> Vec<String> {
    let mut prefs = Prefs::load(home);
    if prefs.pending.is_empty() {
        return Vec::new();
    }
    let out = std::mem::take(&mut prefs.pending);
    match prefs.save(home) {
        Ok(()) => out,
        Err(_) => Vec::new(),
    }
}

// ------------------------------------------------------- renames (D8)

/// The answer to a shared project's rename on this machine (D8). Renamed,
/// on an admin's machine: the new origin's tag added to the project by a
/// signed people-list entry (kind 15), so every reader's work there goes
/// to it, and the project's record takes it as current — the project
/// keeps its id, keys and lists. Renamed, on a member's: this machine
/// keeps writing the new origin's work to it until an admin's machine
/// adds it. A different project: this machine stops, and what it wrote
/// to the project under the new origin goes back — its status lines
/// withdrawn, and the person's lists of it moved to `personal` when given.
/// Whether the new origin was added for everyone.
pub fn answer_rename(
    me: &Me,
    device_key: &DeviceKey,
    ws: &str,
    r: &Rename,
    renamed: bool,
    personal: Option<&shared_lists::Shared>,
    now: u64,
) -> Result<bool, Refused> {
    let settle = |prefs: &mut Prefs, keep: bool| {
        prefs.asks.retain(|a| a != r);
        if !keep && prefs.renamed.get(&r.new) == Some(&r.was) {
            prefs.renamed.remove(&r.new);
        }
    };
    let save = |keep: bool| {
        let mut prefs = Prefs::load(me.home);
        settle(&mut prefs, keep);
        prefs.save(me.home).map_err(|e| refused("not_saved", e))
    };
    if !renamed {
        // Read first: unread, the question stays, to be answered again.
        let w = read(me, device_key, ws)?;
        // Every origin this machine took as the project's on the way to
        // this one (renamed on before an answer) goes with it.
        let mut prefs = Prefs::load(me.home);
        let mut gone: Vec<String> = prefs
            .chained
            .iter()
            .filter(|(_, to)| **to == r.new)
            .map(|(o, _)| o.clone())
            .collect();
        gone.push(r.new.clone());
        gone.retain(|o| prefs.renamed.get(o) == Some(&r.was));
        for o in &gone {
            prefs.renamed.remove(o);
            prefs.chained.remove(o);
        }
        prefs.asks.retain(|a| a != r);
        prefs.save(me.home).map_err(|e| refused("not_saved", e))?;
        if let Some(p) = w.find(&r.was).filter(|p| p.hex() == r.project && p.reads) {
            for origin in gone
                .iter()
                .filter(|o| w.tag(o).is_some_and(|t| !p.tags.contains(&t)))
            {
                take_back(me, &w, &p, origin, personal);
            }
        }
        return Ok(false);
    }
    let w = read(me, device_key, ws)?;
    if !w.list.is_admin(&me.chain.root()) {
        save(true)?;
        return Ok(false);
    }
    let p = admin_project(me, &w, &r.was, "share")?;
    if p.hex() != r.project {
        return Err(refused(
            "not_shared",
            format!("{} is another project's now. Nothing was added", r.was),
        ));
    }
    let tag = w.tag(&r.new).ok_or_else(|| {
        refused(
            "no_workspace_key",
            "this machine holds no workspace key yet",
        )
    })?;
    let w = match w.list.shared_as(&tag) {
        Some(x) if x.project == p.id => w,
        Some(_) => {
            return Err(refused(
                "already_shared",
                format!("{} is shared as another project", r.new),
            ));
        }
        None => Workspace {
            list: people::append(me, &w.list, Change::AddOrigin(p.id, tag), now)?,
            ..w
        },
    };
    // The project's record takes the new origin as current (best effort:
    // the list is what routes work).
    let p = w.find(&r.new).unwrap_or(p);
    let store = ProjectStore::open(me, &w, &p);
    if let Ok(Some(mut record)) = store.view().map(|v| v.record)
        && !record.origins().any(|o| o == r.new)
    {
        super::projects::join(&mut record, &r.was, &r.new);
        if let Err(e) = store.put_record(&record) {
            eprintln!(
                "gruntas: {}'s record in the shared project still names {} ({e})",
                r.alias, r.was
            );
        }
    }
    save(false)?;
    Ok(true)
}

/// What this machine wrote to `p` under `origin`, which isn't `p`'s (a
/// rename answered "a different project"), taken back: its status lines
/// withdrawn, and the lists of `origin` it wrote last moved to `personal`.
/// Best effort, each said.
fn take_back(
    me: &Me,
    w: &Workspace,
    p: &Project,
    origin: &str,
    personal: Option<&shared_lists::Shared>,
) {
    let store = ProjectStore::open(me, w, p);
    let Ok(held) = store.snapshot() else {
        eprintln!(
            "gruntas: what this machine wrote to the shared project under {origin} could not be read to take it back"
        );
        return;
    };
    for r in held
        .iter()
        .filter(|r| r.kind == wire::Kind::Session && !r.sealed.is_empty())
    {
        let Some(id) = RecordId::parse(&r.id) else {
            continue;
        };
        let stored = Stored {
            id,
            kind: Kind::Session,
            version: r.version,
            sealed: r.sealed.clone(),
        };
        let Ok((rec, o)) = session::open_session_shared(&stored, None, &store.ids, &store.reader())
        else {
            continue;
        };
        if o.signer == me.device
            && rec
                .task
                .metadata
                .gruntas
                .project
                .as_ref()
                .is_some_and(|f| f.value == origin)
            && let Err(e) = store.api.remove_state_record(&r.id, r.version)
        {
            eprintln!(
                "gruntas: a status line under {origin} stays in the shared project for now ({})",
                api(e)
            );
        }
    }
    if let Some(personal) = personal {
        // This machine's alone: another of the person's may still write
        // the origin's lists to the project, its own answer not given.
        reclaim_where(me, w, p, personal, |l, signer| {
            l.list.project == origin && *signer == me.device
        });
    }
}

// ------------------------------------------------- the process's scopes

/// What a process needs to open its person's shared projects.
pub struct Opener {
    /// This machine's lists' directory (`lists.json`), where what it holds
    /// of a project it no longer reads is dropped from; none to leave it.
    pub lists: Option<PathBuf>,
    pub api: Client,
    pub chain: Chain,
    pub keys: UserKeys,
    pub epoch: u64,
    pub device: DeviceId,
    pub device_key: DeviceKey,
    pub signing: SigningKey,
    pub user: String,
    pub home: PathBuf,
    pub workspace: String,
    pub workspace_name: String,
}

impl Opener {
    pub fn me(&self) -> Me<'_> {
        Me {
            api: &self.api,
            chain: &self.chain,
            epoch: self.epoch,
            device: self.device,
            signing: &self.signing,
            keys: &self.keys,
            user: self.user.clone(),
            name: String::new(),
            home: &self.home,
        }
    }
}

/// One shared project this process writes to: its store and its
/// project-scoped list handle.
pub struct Scoped {
    pub project: Project,
    pub store: ProjectStore,
    pub lists: Arc<shared_lists::Shared>,
    /// Its alias, the workspace's name and how many others read it: what
    /// the publishing notice says.
    pub alias: String,
    pub workspace_name: String,
    pub others: usize,
    home: PathBuf,
}

/// This machine's days held in each shared project's store, by device and
/// project, then by day, as this process last read or wrote them
/// (`Scopes::mirror_activity`): the store is read once a process.
type Mirrored = BTreeMap<(String, [u8; 32]), BTreeMap<String, ledger::Activity>>;
static MIRRORED: Mutex<Mirrored> = Mutex::new(BTreeMap::new());

/// How a process opens what its shared projects need: blocking.
pub type OpenScopes =
    Box<dyn Fn() -> Result<(Opener, Arc<shared_lists::Shared>), String> + Send + Sync>;

struct Installed {
    open: OpenScopes,
    held: Mutex<Option<(Instant, Arc<Scopes>)>>,
}

/// The shared projects a process writes to, as `Scopes::open` found them.
pub struct Scopes {
    workspace: Option<Workspace>,
    pub scoped: Vec<Arc<Scoped>>,
    workspace_name: String,
    home: PathBuf,
}

/// How long the process's view of its shared projects is kept.
const SCOPES_FOR: Duration = Duration::from_secs(5 * 60);
/// How long a view that failed to open is kept.
const RETRY_AFTER: Duration = Duration::from_secs(30);

static INSTALLED: std::sync::OnceLock<Installed> = std::sync::OnceLock::new();

/// Sets how this process opens its shared projects (`open` builds what it
/// needs, blocking): from then on, a list change in a shared project's
/// repository is written to the project's store (`shared_lists::update`),
/// and a session's status line is mirrored there (`mirror_status`).
pub fn install(open: OpenScopes) {
    let _ = INSTALLED.set(Installed {
        open,
        held: Mutex::new(None),
    });
}

fn installed() -> Option<Arc<Scopes>> {
    let s = INSTALLED.get()?;
    let mut h = s.held.lock().unwrap_or_else(|e| e.into_inner());
    // A view that failed to open is kept a short while only, so a list
    // write in a shared project goes to its own store again soon.
    if let Some((at, held)) = h.as_ref()
        && at.elapsed()
            < if held.workspace.is_some() {
                SCOPES_FOR
            } else {
                RETRY_AFTER
            }
    {
        return Some(held.clone());
    }
    let fresh = Arc::new(match (s.open)() {
        Ok((o, personal)) => Scopes::open(&o, &personal),
        Err(_) => Scopes {
            workspace: None,
            scoped: Vec::new(),
            workspace_name: String::new(),
            home: PathBuf::new(),
        },
    });
    *h = Some((Instant::now(), fresh.clone()));
    Some(fresh)
}

impl Scopes {
    /// `open_at` now.
    pub fn open(o: &Opener, personal: &Arc<shared_lists::Shared>) -> Scopes {
        Self::open_at(
            o,
            personal,
            jiff::Timestamp::now().as_second().max(0).cast_unsigned(),
        )
    }

    /// The shared projects `o`'s machine writes to at `now` (Unix seconds):
    /// every one shared in its key's workspace that this person reads,
    /// under a key made since a reader was last taken away (R-PRJ-25), but
    /// those it publishes nothing to or left (D30); none while the people
    /// list is stale (R-CLU-4), so a registry withholding a removal keeps
    /// no one publishing past the list's 7 days. Its own records under an
    /// older key are sealed again, and the person's unfinished lists of
    /// each move in (D28, D29). On an admin's machine, what `keep` does
    /// first. A project this machine read and no longer may is dropped.
    pub fn open_at(o: &Opener, personal: &Arc<shared_lists::Shared>, now: u64) -> Scopes {
        let me = o.me();
        let Ok(w) = read(&me, &o.device_key, &o.workspace) else {
            return Scopes {
                workspace: None,
                scoped: Vec::new(),
                workspace_name: o.workspace_name.clone(),
                home: o.home.clone(),
            };
        };
        let w = keep(&me, &o.device_key, w, now);
        let mut prefs = Prefs::load(&o.home);
        let before = prefs.clone();
        let reads: Vec<Project> = w.projects();
        // Removed, or left here: dropped once (R-PRJ-25, D30). A removal an
        // admin signed ends this machine's own leaving: the list says it.
        for p in w.list.projects().iter().filter_map(|sp| w.open(sp)) {
            if prefs.read.contains(&p.hex()) && (!p.reads || prefs.left.contains_key(&p.hex())) {
                reclaim(&me, &w, &p, personal);
                if let Some(dir) = &o.lists {
                    drop_held(dir, &w, &p);
                }
                prefs.read.retain(|x| *x != p.hex());
            }
            if !p.reads
                && w.list
                    .project(&p.id)
                    .is_some_and(|x| x.removed.contains(&w.me))
                && prefs.left.remove(&p.hex()).is_some()
            {
                prefs.follow.insert(p.hex(), false);
            }
            // Opened before an admin signed it: leaving it is unfollowing.
            if p.restricted.is_none() && prefs.left.remove(&p.hex()).is_some() {
                prefs.follow.insert(p.hex(), false);
            }
            // Let back after it, whether or not this machine saw the
            // removal: an admin's act, which leaving here doesn't outlast.
            if p.reads
                && prefs.left.get(&p.hex()).is_some_and(|at| {
                    w.list
                        .project(&p.id)
                        .is_some_and(|x| x.joined_at(&w.me) > *at)
                })
            {
                prefs.left.remove(&p.hex());
            }
        }
        wrap_own(&me, &w, &reads);
        let fresh = !w.list.stale(now);
        let scoped: Vec<Arc<Scoped>> = reads
            .into_iter()
            .filter(|p| fresh && p.current && prefs.publishing(&p.hex()) && !prefs.left.contains_key(&p.hex()))
            .filter(|p| p.tags.iter().all(|t| bound_elsewhere(&prefs, &w, t).is_none()))
            .map(|p| {
                let store = ProjectStore::open(&me, &w, &p);
                if let Err(e) = store.reseal(&w.held(&p), &o.chain) {
                    eprintln!("gruntas: your records in a shared project could not all be sealed under its new key yet ({e})");
                }
                let (keys, ids, chains) = store.list_keys(&o.chain);
                let lists = Arc::new(shared_lists::Shared::for_project(keys, personal.person().to_owned(), ids, personal.clone(), chains));
                if let Err(e) = adopt(&w, &p, &store, personal) {
                    eprintln!("gruntas: your lists could not all move into the shared project yet ({e})");
                }
                let alias = store.view().ok().and_then(|v| v.record).map_or_else(|| p.hex()[..8].to_owned(), |r| r.alias);
                let others = w.readers(&p).len().saturating_sub(1);
                Arc::new(Scoped { project: p, store, lists, alias, workspace_name: o.workspace_name.clone(), others, home: o.home.clone() })
            })
            .collect();
        for s in &scoped {
            if !prefs.read.contains(&s.project.hex()) {
                prefs.read.push(s.project.hex());
            }
        }
        if prefs != before {
            let _ = prefs.save(&o.home);
        }
        Scopes {
            workspace: Some(w),
            scoped,
            workspace_name: o.workspace_name.clone(),
            home: o.home.clone(),
        }
    }

    /// The shared project `origin`'s work is written to, if any: none once
    /// this machine publishes nothing to it, or binds `origin` to another
    /// workspace (D24, D30), read at each call so a change made by another
    /// process holds at once.
    pub fn find(&self, origin: &str) -> Option<Arc<Scoped>> {
        let w = self.workspace.as_ref()?;
        let prefs = Prefs::load(&self.home);
        let tag = tag_here(w, &prefs, origin)?;
        let s = self.scoped.iter().find(|s| s.project.tags.contains(&tag))?;
        (prefs.publishing(&s.project.hex())
            && !prefs.left.contains_key(&s.project.hex())
            && prefs.bound(origin).is_none_or(|ws| ws == w.ws()))
        .then(|| s.clone())
    }

    /// The non-reader's line (D29) queued once per machine and project, for
    /// the next interactive command to show (`take_notices`), when `origin`
    /// is a project shared in the workspace this person can't read — and
    /// didn't leave. Whether it was queued now.
    pub fn hint(&self, origin: &str) -> bool {
        let Some(w) = self.workspace.as_ref() else {
            return false;
        };
        let (Some(p), Some(line)) = (w.find(origin), w.hint(origin, &self.workspace_name)) else {
            return false;
        };
        let mut prefs = Prefs::load(&self.home);
        // Not for a restricted project they left; for an open one they left
        // while it was restricted, "ask an admin" is the way back.
        if prefs.hinted.contains(&p.hex())
            || prefs.left.contains_key(&p.hex())
            || (p.restricted.is_some()
                && w.list
                    .project(&p.id)
                    .is_some_and(|x| x.removed.contains(&w.me)))
        {
            return false;
        }
        prefs.hinted.push(p.hex());
        prefs.pending.push(line);
        prefs.save(&self.home).is_ok()
    }

    /// A repository of `was` renamed to `new` on this machine (D8), when
    /// `was` is the origin of a shared project this person reads (or one
    /// this machine took as such, a rename not answered yet): `new`'s work
    /// goes to the project from now on here (renamed, the default, which a
    /// headless or agent's session takes, D33). The first time on this
    /// machine it is asked "renamed or a different project?" at the next
    /// interactive command (`answer_rename`): an admin's yes adds `new` for
    /// everyone, a member's keeps it for this machine until an admin's
    /// does, and a no stops it here. Nothing when another share holds `new`
    /// (that project's), or the project holds it already. Whether `was` is
    /// a shared project's.
    pub fn renamed(&self, was: &str, new: &str) -> bool {
        let Some(w) = self.workspace.as_ref() else {
            return false;
        };
        let mut prefs = Prefs::load(&self.home);
        // Renamed again before an answer: the origin the project holds.
        let held = match prefs.renamed.get(was) {
            Some(o) if w.tag(was).is_some_and(|t| w.list.shared_as(&t).is_none()) => o.clone(),
            _ => was.to_owned(),
        };
        let (Some(p), Some(tag)) = (w.find(&held).filter(|p| p.reads), w.tag(new)) else {
            return false;
        };
        // A question about the origin it moved from is moot now, and may be
        // asked again should it come back.
        let moot = |prefs: &mut Prefs| {
            prefs.asks.retain(|a| a.new != was);
            prefs.asked.retain(|a| *a != format!("{}:{was}", p.hex()));
        };
        if p.tags.contains(&tag) || w.list.shared_as(&tag).is_some() {
            if p.tags.contains(&tag) && was != held {
                // Back to an origin the project holds: the ones on the way
                // are no longer the project's, nothing left to ask.
                moot(&mut prefs);
                let on_way: Vec<String> = prefs
                    .chained
                    .iter()
                    .filter(|(_, to)| to.as_str() == was)
                    .map(|(o, _)| o.clone())
                    .collect();
                for o in on_way.iter().chain([&was.to_owned()]) {
                    prefs.renamed.remove(o);
                    prefs.chained.remove(o);
                }
                if let Err(e) = prefs.save(&self.home) {
                    eprintln!(
                        "gruntas: {was} moved to {new}, but this machine could not keep that: {e}"
                    );
                }
            }
            return p.tags.contains(&tag);
        }
        prefs.renamed.insert(new.to_owned(), held.clone());
        if was != held {
            moot(&mut prefs);
            for to in prefs.chained.values_mut().filter(|to| to.as_str() == was) {
                new.clone_into(to);
            }
            prefs.chained.insert(was.to_owned(), new.to_owned());
        }
        prefs.chained.remove(new);
        let asked = format!("{}:{new}", p.hex());
        if !prefs.asked.contains(&asked) {
            prefs.asked.push(asked);
            let alias = self
                .scoped
                .iter()
                .find(|s| s.project.id == p.id)
                .map_or_else(|| p.hex()[..8].to_owned(), |s| s.alias.clone());
            prefs.asks.push(Rename {
                project: p.hex(),
                alias,
                was: held,
                new: new.to_owned(),
            });
        }
        if let Err(e) = prefs.save(&self.home) {
            eprintln!("gruntas: {was} moved to {new}, but this machine could not keep that: {e}");
        }
        true
    }

    /// A session's status line withdrawn from its shared project: it left
    /// this machine's board.
    pub fn withdraw(&self, task: &Task) -> Result<(), Refused> {
        let Some(origin) = task
            .metadata
            .gruntas
            .project
            .as_ref()
            .map(|f| f.value.clone())
        else {
            return Ok(());
        };
        // Withdrawn even after `publish off`: what was published goes.
        let Some(tag) = self
            .workspace
            .as_ref()
            .and_then(|w| tag_here(w, &Prefs::load(&self.home), &origin))
        else {
            return Ok(());
        };
        match self.scoped.iter().find(|s| s.project.tags.contains(&tag)) {
            Some(s) => s.store.remove_status(&task.id),
            None => Ok(()),
        }
    }

    /// The activity part of this machine's ledger copied to the shared
    /// projects it publishes to (D27). `days` are the ledger's records this
    /// machine wrote, each with the origin it names: per project and day,
    /// the activity of every repository of that project here, summed, as
    /// one record stamped with the newest of theirs. Never the cost part.
    /// Written only where the store doesn't hold that figure, as this
    /// process last read or wrote it, so a copy that failed goes again
    /// next time. The first refusal is returned; the rest are tried, but
    /// not in a project whose store couldn't be read.
    pub fn mirror_activity(&self, days: &[(&str, &LedgerRecord)]) -> Result<(), Refused> {
        type Copy = (Arc<Scoped>, String, ledger::Activity);
        // By project and day: its project, the newest time, the sum.
        let mut due: BTreeMap<([u8; 32], String), Copy> = BTreeMap::new();
        for (origin, r) in days {
            let Some(s) = self.find(origin) else { continue };
            let e = due
                .entry((s.project.id, r.day.clone()))
                .or_insert_with(|| (s.clone(), String::new(), ledger::Activity::default()));
            if r.written_at > e.1 {
                e.1.clone_from(&r.written_at);
            }
            e.2.sessions = e.2.sessions.saturating_add(r.activity.sessions);
            e.2.turns = e.2.turns.saturating_add(r.activity.turns);
            e.2.active_minutes = e.2.active_minutes.saturating_add(r.activity.active_minutes);
        }
        let mut mirrored = MIRRORED.lock().unwrap_or_else(|e| e.into_inner());
        let mut first = None;
        let mut unread: Vec<[u8; 32]> = Vec::new();
        for ((id, day), (s, at, sum)) in due {
            let key = (s.store.device.to_string(), id);
            if !mirrored.contains_key(&key) {
                if unread.contains(&id) {
                    continue;
                }
                match s.store.own_activity() {
                    Ok(h) => {
                        mirrored.insert(key.clone(), h);
                    }
                    Err(e) => {
                        unread.push(id);
                        first.get_or_insert(e);
                        continue;
                    }
                }
            }
            let held = mirrored.entry(key).or_default();
            if held.get(&day) == Some(&sum) {
                continue;
            }
            match s.store.put_activity(&id, &day, &at, sum) {
                Ok(()) => {
                    held.insert(day, sum);
                }
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// A session's status line mirrored to its shared project's store,
    /// when its project is one of these; the publishing notice queued the
    /// first time (D30).
    pub fn mirror(&self, record: &SessionRecord) -> Result<(), Refused> {
        let Some(origin) = record
            .task
            .metadata
            .gruntas
            .project
            .as_ref()
            .map(|f| f.value.clone())
        else {
            return Ok(());
        };
        let Some(s) = self.find(&origin) else {
            self.hint(&origin);
            return Ok(());
        };
        notice(
            &s.home,
            &s.project.hex(),
            &s.alias,
            &s.workspace_name,
            s.others,
        );
        s.store.put_status(record)
    }
}

/// `origin`'s tag in `w`; for one no share holds that this machine took
/// as a shared project's renamed origin (D8), the tag of the origin the
/// project holds.
fn tag_here(w: &Workspace, prefs: &Prefs, origin: &str) -> Option<[u8; 32]> {
    let tag = w.tag(origin)?;
    if w.list.shared_as(&tag).is_some() {
        return Some(tag);
    }
    Some(
        prefs
            .renamed
            .get(origin)
            .and_then(|was| w.tag(was))
            .filter(|t| w.list.shared_as(t).is_some())
            .unwrap_or(tag),
    )
}

/// A repository of `was` renamed to `new` on this machine (D8), when `was`
/// is the origin of a shared project this person reads, and no share holds
/// `new`. See `Scopes::renamed`. Whether `was` is a shared project's.
pub fn renamed(was: &str, new: &str) -> bool {
    if let Some(s) = installed() {
        return s.renamed(was, new);
    }
    // A process that writes to no shared project opens them for this alone.
    let Some(open) = RENAMES.get() else {
        return false;
    };
    match open() {
        Ok((o, personal)) => Scopes::open(&o, &personal).renamed(was, new),
        Err(_) => false,
    }
}

static RENAMES: std::sync::OnceLock<OpenScopes> = std::sync::OnceLock::new();

/// Sets how a process that writes to no shared project (`install` not
/// called) opens them to tell a shared project's rename from a personal
/// one (`renamed`), and for nothing else.
pub fn install_for_renames(open: OpenScopes) {
    let _ = RENAMES.set(open);
}

/// The shared project this process writes `origin`'s work to, if any: one
/// shared in its workspace, which this machine publishes to.
pub fn scope_for(origin: &str) -> Option<Arc<Scoped>> {
    installed()?.find(origin)
}

/// Whether `origin` is part of a project shared in this person's
/// workspace, whether they read it, publish to it or neither, a repo of it
/// renamed here counted too (projects D17, D8): no grouping reaches one.
/// False in a process that opens no workspace's projects, or for a person
/// with no workspace; None when a workspace is held and couldn't be read,
/// or this device can't tell its projects' repos yet.
pub fn shared(origin: &str) -> Option<bool> {
    let Some(s) = installed() else {
        return Some(false);
    };
    let Some(w) = s.workspace.as_ref() else {
        return s.workspace_name.is_empty().then_some(false);
    };
    let Some(tag) = tag_here(w, &Prefs::load(&s.home), origin) else {
        return w.list.projects().is_empty().then_some(false);
    };
    Some(w.list.shared_as(&tag).is_some())
}

/// Whether this process tells shared projects at all: one that doesn't
/// never joins a repo on its own (projects D15).
pub fn judged() -> bool {
    INSTALLED.get().is_some()
}

/// Every shared project this process writes to.
pub fn scopes() -> Vec<Arc<Scoped>> {
    installed().map(|h| h.scoped.clone()).unwrap_or_default()
}

/// The workspace `origin`, tagged `tag` in `w`, is bound to on this
/// machine instead of `w`'s, if any.
fn bound_elsewhere<'a>(prefs: &'a Prefs, w: &Workspace, tag: &[u8; 32]) -> Option<&'a str> {
    prefs
        .here
        .iter()
        .find(|(o, ws)| *ws != w.ws() && w.tag(o).as_ref() == Some(tag))
        .map(|(_, ws)| ws.as_str())
}

/// A session's status line withdrawn from its shared project's store, when
/// it left this machine's board; best effort.
pub fn withdraw_status(task: &Task) {
    if let Some(scopes) = installed() {
        let _ = scopes.withdraw(task);
    }
}

/// The ledger's activity part copied to the shared projects this machine
/// publishes to (`Scopes::mirror_activity`), after the ledger writer wrote
/// `days`; best effort, said once.
pub fn mirror_activity(days: &[(&str, &LedgerRecord)]) {
    if days.is_empty() {
        return;
    }
    let Some(scopes) = installed() else { return };
    if let Err(e) = scopes.mirror_activity(days) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            eprintln!(
                "gruntas: a day's activity could not be published to the shared project ({e})"
            )
        });
    }
}

/// A session's status line mirrored to its shared project's store, when
/// its project is one this machine publishes to; best effort, said once.
pub fn mirror_status(record: &SessionRecord) {
    let Some(scopes) = installed() else { return };
    if let Err(e) = scopes.mirror(record) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            eprintln!("gruntas: a status line could not be published to the shared project ({e})")
        });
    }
}
