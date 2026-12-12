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
    format!("{workspace} is on Free, which shares one project — share more on Pro: gruntas billing")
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
pub struct Workspace {
    pub list: PeopleList,
    pub chains: Vec<Chain>,
    pub ring: Vec<WorkspaceKey>,
}

/// A shared project as this device reads it: its keys opened.
#[derive(Debug, Clone)]
pub struct Project {
    pub id: [u8; 32],
    pub keys: ProjectKeys,
    pub tags: Vec<[u8; 32]>,
    pub restricted: Option<String>,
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
        if let Some(c) = people::member_chain(me.api, list.workspace(), &p.user).filter(|c| c.root() == p.root && c.head().seq >= p.device_seq && super::teammates::seen_head(me.home, c).is_ok()) {
            out.push(c);
        }
    }
    out
}

/// The workspace key's generations wrapped to this device, held to the
/// list: the current generation's wrap from a machine of an admin on it,
/// then down its links. Empty when none is wrapped to this device yet.
fn ring(me: &Me, device_key: &DeviceKey, list: &PeopleList, chains: &[Chain]) -> Result<Vec<WorkspaceKey>, Refused> {
    let Some(top) = list.workspace_key() else { return Ok(Vec::new()) };
    let wraps = me.api.workspace_keys(list.workspace()).map_err(api)?;
    for w in wraps.iter().filter(|w| w.generation == top.generation) {
        let Some(from) = DeviceId::parse(&w.from) else { continue };
        let admin_machine = chains.iter().filter(|c| list.is_admin(&c.root())).flat_map(|c| c.devices()).find(|d| d.id() == from && d.kind == DeviceKind::Device);
        let Some(sender) = admin_machine else { continue };
        // A wrap that doesn't open, or opens to a ring the list refuses, is
        // passed over for the next: the registry can withhold a key, never
        // break the read.
        if let Ok(ring) = workspace_key::open_from_admin(&w.sealed, list, &from, &sender.signing, device_key).and_then(|k| workspace_key::ring(list, k)) {
            return Ok(ring);
        }
    }
    Ok(Vec::new())
}

/// `ws` as this device reads it: its pinned list, the people's device
/// lists and this device's workspace keys.
pub fn read(me: &Me, device_key: &DeviceKey, ws: &str) -> Result<Workspace, Refused> {
    let list = people::pinned(me, ws)?;
    let chains = chains(me, &list);
    let ring = ring(me, device_key, &list, &chains)?;
    Ok(Workspace { list, chains, ring })
}

impl Workspace {
    pub fn ws(&self) -> &str {
        self.list.workspace()
    }

    /// `origin`'s blinded tag, when this device holds the workspace key.
    pub fn tag(&self, origin: &str) -> Option<[u8; 32]> {
        workspace_key::origin_tag(self.ring.first()?, self.ws(), origin).ok()
    }

    /// The shared projects whose keys open here.
    pub fn projects(&self) -> Vec<Project> {
        self.list.projects().iter().filter_map(|p| self.open(p)).collect()
    }

    fn open(&self, p: &gruntas_client::people_list::SharedProject) -> Option<Project> {
        let under = self.ring.iter().find(|k| k.generation() == p.generation)?;
        let keys = ProjectKeys::unwrap(&p.keys, under, self.ws(), &p.project).ok()?;
        Some(Project { id: p.project, keys, tags: p.tags.clone(), restricted: p.restricted.clone() })
    }

    /// The shared project `origin` (canonical) is part of, if any.
    pub fn find(&self, origin: &str) -> Option<Project> {
        let tag = self.tag(origin)?;
        self.open(self.list.shared_as(&tag)?)
    }

    /// Who reads `p`: everyone on the list while it is open, but those an
    /// admin removed from it.
    pub fn readers(&self, p: &Project) -> Vec<&Person> {
        let removed = self.list.project(&p.id).map(|x| x.removed.clone()).unwrap_or_default();
        self.list.people().iter().filter(|x| !removed.contains(&x.root)).collect()
    }

    /// The person whose device list holds device `d`.
    pub fn person_of(&self, d: &DeviceId) -> Option<(&Person, String)> {
        let chain = self.chains.iter().find(|c| c.devices().iter().any(|x| x.id() == *d))?;
        let machine = chain.devices().iter().find(|x| x.id() == *d).map(|x| x.name.clone()).unwrap_or_default();
        Some((self.list.person(&chain.root())?, machine))
    }
}

const WRAPPED: &str = "projects/wrapped.json";

/// What this admin's device has wrapped the workspace key to: one
/// `workspace:key id:root:device-list seq` per person, so a person who joins, or
/// adds a machine, after a project is shared is wrapped to the next time.
fn wrapped(home: &Path) -> Vec<String> {
    std::fs::read(home.join(WRAPPED)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The newest workspace key wrapped from this admin's device to every
/// person on the list it has not wrapped it to at their device list as it
/// stands: a newcomer, or a person with a new machine. A person whose
/// device list can't be read, or whose wrap the registry refuses, is left
/// to the next time. How many were wrapped to; the first refusal, if any.
pub fn wrap_missing(me: &Me, w: &Workspace) -> (usize, Option<Refused>) {
    let Some(key) = w.ring.last() else { return (0, None) };
    if !w.list.is_admin(&me.chain.root()) {
        return (0, None);
    }
    let mut done = wrapped(me.home);
    let before = done.len();
    let mut first = None;
    for p in w.list.people() {
        let Some(chain) = w.chains.iter().find(|c| c.root() == p.root) else { continue };
        let mark = format!("{}:{}:{}:{}", w.ws(), e2e::hex(&key.id(w.ws())), e2e::hex(&p.root), chain.head().seq);
        if done.contains(&mark) {
            continue;
        }
        let to: Vec<DevicePublic> = chain.devices().iter().filter(|d| d.kind != DeviceKind::Recovery).map(|d| d.device).take(e2e::MAX_DEVICE_RECIPIENTS).collect();
        if to.is_empty() {
            continue;
        }
        let put = workspace_key::seal_to_person_devices(key, w.ws(), &me.device, me.signing, &to)
            .map_err(|e| refused("wrap_refused", e.0))
            .and_then(|sealed| me.api.put_workspace_key(w.ws(), key.generation(), &p.user, &me.device.to_string(), &sealed).map_err(api));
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
        let _ = std::fs::write(&tmp, serde_json::to_vec(&done).expect("marks encode")).and_then(|()| std::fs::rename(&tmp, &path));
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
        let entry = KeyEntry { generation: 1, id: key.id(ws), link: Vec::new() };
        w.ring = vec![key];
        if let (_, Some(e)) = wrap_missing(me, &w) {
            return Err(e);
        }
        w.list = people::append(me, &w.list, Change::WorkspaceKey(entry), now)?;
    }
    if w.ring.is_empty() {
        return Err(refused("no_workspace_key", "this machine holds no workspace key yet — an admin's machine that does wraps it to you when it next runs gruntas"));
    }
    // Everyone must hold the key to read the share: a refusal here is said.
    if let (_, Some(e)) = wrap_missing(me, &w) {
        return Err(e);
    }
    Ok(w)
}

// --------------------------------------------------------------- sharing

/// What to share: a project's first canonical origin, its alias and name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Target {
    pub origin: String,
    pub alias: String,
    pub name: String,
}

impl Target {
    /// `self` with its origin canonical (`presence::normalise_origin`, the
    /// resolver's form, which tags and project ids are taken over), and its
    /// alias and name ones a terminal shows safely; refused otherwise.
    pub fn canonical(&self) -> Result<Target, Refused> {
        // A canonical origin (`github.com/acme/app`) reads as itself.
        let url = if self.origin.contains("://") || self.origin.split('/').next().is_some_and(|h| h.contains(':')) { self.origin.clone() } else { format!("https://{}", self.origin.trim()) };
        let origin = gruntas_client::presence::normalise_origin(&url).filter(|o| o.len() <= 512 && !o.chars().any(char::is_control)).ok_or_else(|| refused("bad_origin", format!("{} is not a repository origin — like github.com/acme/app", self.origin.escape_debug())))?;
        if project_record::check_alias(&self.alias).is_err() || self.name.is_empty() || self.name.len() > 256 || self.name.chars().any(char::is_control) {
            return Err(refused("bad_alias", "the project's alias or name can't be shared as it is"));
        }
        Ok(Target { origin, ..self.clone() })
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
    ProjectStore::open(me, w, p).view().ok().and_then(|v| v.record).map_or_else(|| gruntas_client::project::default_alias(origin), |r| r.alias)
}

/// `gruntas project share` (R-PRJ-22): on an admin's device, signs the
/// share, making the workspace key first if there is none, and writes the
/// project's record to its store; on a member's, files a request to the
/// admins. Refused when the origin is shared already (`already shared as
/// <alias>`), or on Free when a project is (the upgrade line).
pub fn share(me: &Me, device_key: &DeviceKey, ws: &str, workspace_name: &str, t: &Target, now: u64) -> Result<Shared, Refused> {
    let t = &t.canonical()?;
    let list = people::pinned(me, ws)?;
    if !list.is_admin(&me.chain.root()) {
        return request(me, device_key, ws, workspace_name, t);
    }
    let w = read(me, device_key, ws)?;
    if let Some(p) = w.find(&t.origin) {
        return Err(refused("already_shared", already_shared_line(&alias_of(me, &w, &p, &t.origin))));
    }
    free_allows(me, ws, workspace_name)?;
    let w = keyed(me, device_key, ws, now)?;
    let newest = w.ring.last().expect("keyed");
    let keys = ProjectKeys::generate();
    let project = keys.project_id(&t.origin);
    let tag = w.tag(&t.origin).ok_or_else(|| refused("no_workspace_key", "the workspace key's first generation is not held here"))?;
    let entry = Share { project, generation: newest.generation(), keys: keys.wrap(newest, ws, &project), tags: vec![tag] };
    // The project's record goes first: a share signed is never left
    // without its name and alias.
    let p = Project { id: project, keys: keys.clone(), tags: entry.tags.clone(), restricted: None };
    let record = ProjectRecord { id: e2e::hex(&project), name: t.name.clone(), alias: t.alias.clone(), cluster: None, scope: Scope::workspace(ws), repos: vec![Repo { origins: vec![t.origin.clone()], path: None, extra: BTreeMap::new() }], extra: BTreeMap::new() };
    ProjectStore::open(me, &w, &p).put_record(&record)?;
    let list = people::append(me, &w.list, Change::Share(entry), now).map_err(|r| match r.code {
        "need_pro" => refused("upgrade", upgrade_line(workspace_name)),
        _ => r,
    })?;
    let w = Workspace { list, ..w };
    let p = w.projects().into_iter().find(|x| x.id == project).ok_or_else(|| refused("share_refused", "the share does not read back"))?;
    Ok(Shared::Shared { project, readers: w.readers(&p).len() })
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

fn request(me: &Me, device_key: &DeviceKey, ws: &str, workspace_name: &str, t: &Target) -> Result<Shared, Refused> {
    let w = read(me, device_key, ws)?;
    if let Some(p) = w.find(&t.origin) {
        return Err(refused("already_shared", already_shared_line(&alias_of(me, &w, &p, &t.origin))));
    }
    free_allows(me, ws, workspace_name)?;
    let to: Vec<DevicePublic> = w.chains.iter().filter(|c| w.list.is_admin(&c.root())).flat_map(|c| c.devices()).filter(|d| d.kind == DeviceKind::Device).map(|d| d.device).take(e2e::MAX_DEVICE_RECIPIENTS).collect();
    if to.is_empty() {
        return Err(refused("no_admin", "no admin's machine can be reached to ask — try again later"));
    }
    let body = serde_json::to_vec(&Asked { workspace: ws.to_owned(), target: t.clone() }).expect("a request encodes");
    let sealed = e2e::seal_to_devices(LABEL_REQUEST, LABEL_REQUEST_KEY, &me.device, me.signing, &to, &body).map_err(|e| refused("request_refused", e.0))?;
    let id = me.api.file_share_request(ws, &me.device.to_string(), &sealed).map_err(api)?;
    Ok(Shared::Requested { id })
}

/// The share requests open in `ws` that this admin's device opens: each
/// sealed by a machine of a person on the list, the way it named itself.
pub fn requests(me: &Me, device_key: &DeviceKey, ws: &str) -> Result<Vec<Request>, Refused> {
    let w = read(me, device_key, ws)?;
    let mut out = Vec::new();
    for r in me.api.share_requests(ws).map_err(api)? {
        let Some(from) = DeviceId::parse(&r.from) else { continue };
        let Some(person) = w.list.people().iter().find(|p| p.user == r.user) else { continue };
        let Some(dev) = w.chains.iter().find(|c| c.root() == person.root).and_then(|c| c.devices().iter().find(|d| d.id() == from && d.kind == DeviceKind::Device)) else { continue };
        let Ok(plain) = e2e::open_from_devices(&r.sealed, LABEL_REQUEST, LABEL_REQUEST_KEY, &from, &dev.signing, device_key) else { continue };
        let Ok(asked) = serde_json::from_slice::<Asked>(&plain) else { continue };
        let Ok(target) = asked.target.canonical() else { continue };
        if asked.workspace != ws {
            continue;
        }
        out.push(Request { id: r.id, who: person.name.clone(), target });
    }
    Ok(out)
}

/// An admin's one-step yes to request `id` (R-PRJ-22): the share made as
/// the member asked, and the request ended — ended too when the origin
/// was shared meanwhile.
pub fn approve(me: &Me, device_key: &DeviceKey, ws: &str, workspace_name: &str, id: &str, now: u64) -> Result<(Request, Shared), Refused> {
    let open = requests(me, device_key, ws)?;
    let mut by_id = open.iter().filter(|r| r.id == id);
    let mut by_end = open.iter().filter(|r| !id.is_empty() && r.id.ends_with(id));
    let r = match (by_id.next(), by_end.next(), by_end.next()) {
        (Some(r), _, _) | (None, Some(r), None) => r.clone(),
        _ => return Err(refused("no_request", format!("no one share request {id} is open — gruntas project requests lists them"))),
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
    keys: UserKeys,
    ids: IdKey,
    chains: Vec<Chain>,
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
    let kept = Extension { state_source: g.state_source, health: g.health.clone(), project: g.project.clone(), machine: g.machine.clone(), harness: g.harness.clone(), branch: g.branch.clone(), phase: g.phase.clone(), pr: g.pr.clone(), last_activity: g.last_activity.clone(), ..Extension::default() };
    let mut status = t.status.clone();
    if let Some(m) = status.message.as_mut() {
        m.metadata = None;
    }
    Task { id: t.id.clone(), status, history: Vec::new(), metadata: TaskMetadata { gruntas: kept } }
}

impl ProjectStore {
    pub fn open(me: &Me, w: &Workspace, p: &Project) -> ProjectStore {
        let who = w.chains.iter().filter_map(|c| Some((c, w.list.person(&c.root())?.name.clone()))).flat_map(|(c, name)| c.devices().iter().map(move |d| (d.id(), name.clone(), d.name.clone()))).collect();
        let signing = SigningKey::from_secret(&*me.signing.secret_bytes()).expect("a signing key reads back");
        let own = me.chain.devices().iter().map(|d| d.id()).collect();
        let admins = w.chains.iter().filter(|c| w.list.is_admin(&c.root())).flat_map(|c| c.devices()).filter(|d| d.kind == DeviceKind::Device).map(|d| d.id()).collect();
        ProjectStore { api: me.api.for_project(w.ws(), &p.hex()), at: (w.ws().to_owned(), p.hex()), project_keys: p.keys.clone(), keys: p.keys.sealing(), ids: p.keys.id_key(), chains: w.chains.clone(), device: me.device, signing, generation: 1, who, own, admins, project: p.id }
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
        let signing = SigningKey::from_secret(&*self.signing.secret_bytes()).expect("a signing key reads back");
        (shared_lists::Keys { api: Arc::new(self.api.for_project(&self.at.0, &self.at.1)), device: self.device, signing, keys: self.project_keys.sealing(), chain: chain.clone() }, self.ids.clone(), self.chains.clone())
    }

    fn writer(&self) -> Writer<'_> {
        Writer { device: self.device, signing: &self.signing, keys: &self.keys, current_generation: self.generation }
    }

    fn reader(&self) -> SharedReader<'_> {
        SharedReader { keys: &self.keys, chains: &self.chains }
    }

    fn who(&self, d: &DeviceId) -> (String, String) {
        self.who.iter().find(|(x, _, _)| x == d).map_or_else(|| (d.to_string(), String::new()), |(_, n, m)| (n.clone(), m.clone()))
    }

    /// Every live record, every page.
    fn snapshot(&self) -> Result<Vec<wire::Stored>, Refused> {
        let mut feed = self.api.state_feed(0, Duration::ZERO).map_err(api)?;
        let mut pages = 1;
        while feed.more && pages < MOST_PAGES {
            let page = self.api.state_feed(feed.next, Duration::ZERO).map_err(api)?;
            feed.records.extend(page.records);
            (feed.next, feed.more) = (page.next, page.more);
            pages += 1;
        }
        Ok(feed.records)
    }

    /// A record written at `id` over whatever version the store holds,
    /// tried again when another write wins.
    fn put(&self, kind: wire::Kind, id: RecordId, hint: Hint, seal: impl Fn(u64, Option<&[u8]>) -> Result<store::Sealed, store::Refusal>) -> Result<(), Refused> {
        let at = id.to_string();
        for _ in 0..3 {
            let held = self.snapshot()?.into_iter().find(|r| r.id == at);
            let replaces = held.as_ref().map_or(0, |r| r.version);
            let previous = held.as_ref().map(|r| r.sealed.clone());
            let sealed = seal(replaces + 1, previous.as_deref()).map_err(|r| refused("seal_refused", r.to_string()))?;
            match self.api.put_state_record(&Put { id: &at, kind, version: replaces + 1, replaces, hint, sealed: &sealed.bytes }) {
                Ok(_) => return Ok(()),
                Err(e) if e.code() == wire::CONFLICT => continue,
                Err(e) => return Err(api(e)),
            }
        }
        Err(refused("registry", "the record kept changing in the project's store — try again"))
    }

    /// The project's record, written over the one held.
    pub fn put_record(&self, record: &ProjectRecord) -> Result<(), Refused> {
        let project = record.project().ok_or_else(|| refused("invalid", "the project record's id is not one"))?;
        let id = self.ids.project_record(&project);
        self.put(wire::Kind::Project, id, Hint::None, |v, prev| project_record::seal_project(record, v, prev, &self.ids, &self.writer()).map(|(_, s)| s))
    }

    /// This machine's session status line, trimmed (`status_line`).
    pub fn put_status(&self, record: &SessionRecord) -> Result<(), Refused> {
        let record = SessionRecord { device: self.device.to_string(), published_at: record.published_at.clone(), task: status_line(&record.task) };
        let id = self.ids.session(&record.task.id);
        self.put(wire::Kind::Session, id, Hint::None, |v, prev| session::seal_session(&record, v, prev, &self.ids, &self.writer()).map(|(_, s)| s))
    }

    /// This machine's status line for session `task` removed, when held:
    /// its session left this machine's board.
    pub fn remove_status(&self, task: &str) -> Result<(), Refused> {
        let at = self.ids.session(task).to_string();
        let Some(held) = self.snapshot()?.into_iter().find(|r| r.id == at && !r.sealed.is_empty()) else { return Ok(()) };
        // Only this machine's: the session may have moved to another since.
        let Some(id) = RecordId::parse(&at) else { return Ok(()) };
        let stored = Stored { id, kind: Kind::Session, version: held.version, sealed: held.sealed.clone() };
        if !session::open_session_shared(&stored, None, &self.ids, &self.reader()).is_ok_and(|(_, o)| o.signer == self.device) {
            return Ok(());
        }
        match self.api.remove_state_record(&at, held.version) {
            Ok(_) => Ok(()),
            Err(e) if e.code() == wire::CONFLICT || e.status == 404 => Ok(()),
            Err(e) => Err(api(e)),
        }
    }

    /// This machine's day in the project: the activity part alone, never
    /// its cost (D27). PJ06's ledger writer calls it for a shared project.
    pub fn put_activity(&self, project: &[u8; 32], day: &str, written_at: &str, activity: ledger::Activity) -> Result<(), Refused> {
        let record = LedgerRecord { device: self.device.to_string(), project: LedgerProject::Project(ProjectId(*project)), day: day.to_owned(), written_at: written_at.to_owned(), activity, cost: Vec::new() };
        let id = self.ids.ledger(&self.device, &record.project, day);
        self.put(wire::Kind::Ledger, id, Hint::None, |v, prev| ledger::seal_ledger(&record, v, prev, &self.ids, &self.writer()).map(|(_, s)| s))
    }

    /// A list put in the project's store under its project-scoped id, at
    /// the version after any held there; its id.
    pub fn put_list(&self, record: &ListRecord) -> Result<RecordId, Refused> {
        let id = self.ids.list(&self.ids.canonical_project(&record.list.project), &record.list.key);
        let body = serde_json::to_vec(record).expect("a list record encodes");
        let hint = if record.decisions.iter().any(|d| d.state == gruntas_client::lists::DecisionState::Open) { Hint::NeedsYou } else { Hint::None };
        self.put(wire::Kind::List, id, hint, |version, previous| store::seal(&Write { kind: Kind::List, id, version, previous, body: &body }, &self.writer()))?;
        Ok(id)
    }

    /// `record` put under its project-scoped id only where nothing is held:
    /// whether it was; false when another write is there.
    fn create_list(&self, record: &ListRecord, tombstone: Option<u64>) -> Result<bool, Refused> {
        let id = self.ids.list(&self.ids.canonical_project(&record.list.project), &record.list.key);
        let body = serde_json::to_vec(record).expect("a list record encodes");
        let hint = if record.decisions.iter().any(|d| d.state == gruntas_client::lists::DecisionState::Open) { Hint::NeedsYou } else { Hint::None };
        let mut tombstone = tombstone;
        loop {
            let replaces = tombstone.unwrap_or(0);
            // Over a tombstone, the chain goes on from its empty bytes.
            let previous = tombstone.map(|_| &[][..]);
            let sealed = store::seal(&Write { kind: Kind::List, id, version: replaces + 1, previous, body: &body }, &self.writer()).map_err(|r| refused("seal_refused", r.to_string()))?;
            match self.api.put_state_record(&Put { id: &id.to_string(), kind: wire::Kind::List, version: replaces + 1, replaces, hint, sealed: &sealed.bytes }) {
                Ok(_) => return Ok(true),
                // A tombstone the feed's snapshot leaves out: once more,
                // over it. A live record there is another write's.
                Err(e) if e.code() == wire::CONFLICT && tombstone.is_none() => match wire::conflict_version(&e) {
                    Some(v) if !self.snapshot()?.iter().any(|r| r.id == id.to_string() && !r.sealed.is_empty()) => tombstone = Some(v),
                    _ => return Ok(false),
                },
                Err(e) if e.code() == wire::CONFLICT => return Ok(false),
                Err(e) => return Err(api(e)),
            }
        }
    }

    /// The list record the store holds as `r`, when this person wrote it.
    fn written_by_me(&self, r: &wire::Stored) -> Option<ListRecord> {
        let id = RecordId::parse(&r.id)?;
        let stored = Stored { id, kind: Kind::List, version: r.version, sealed: r.sealed.clone() };
        let o = store::open_shared(&stored, None, &self.reader()).ok().filter(|o| self.own.contains(&o.signer))?;
        o.body::<ListRecord>().ok()
    }

    /// What its readers see, every record opened against their device
    /// lists; a record that does not open is named in `refused`, never
    /// shown.
    pub fn view(&self) -> Result<View, Refused> {
        let mut v = View::default();
        for r in self.snapshot()? {
            let Some(id) = RecordId::parse(&r.id) else { continue };
            let kind = match r.kind {
                wire::Kind::Project => Kind::Project,
                wire::Kind::List => Kind::List,
                wire::Kind::Session => Kind::Session,
                wire::Kind::Ledger => Kind::Ledger,
                _ => continue,
            };
            let stored = Stored { id, kind, version: r.version, sealed: r.sealed.clone() };
            let refuse = |why: String| format!("{} record {}: {why}", kind.wire(), r.id);
            match kind {
                // Written by an admin's machine, about this project in this
                // workspace: a member's or the registry's record is no name
                // for it.
                Kind::Project => match project_record::open_project_shared(&stored, None, &self.ids, &self.reader()) {
                    Ok((rec, o)) if rec.project() == Some(ProjectId(self.project)) && rec.scope == Scope::workspace(&self.at.0) && self.admins.contains(&o.signer) => v.record = Some(rec),
                    Ok(_) => v.refused.push(refuse("it is not this project's record, written by an admin".into())),
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
                Kind::Session => match session::open_session_shared(&stored, None, &self.ids, &self.reader()) {
                    Ok((rec, o)) => {
                        let (who, machine) = self.who(&o.signer);
                        v.status.push(StatusLine { who, machine, record: rec });
                    }
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
                Kind::Ledger => match ledger::open_ledger_shared(&stored, None, &self.ids, &self.reader()) {
                    Ok((rec, o)) => {
                        let (who, machine) = self.who(&o.signer);
                        v.activity.push(Day { who, machine, part: rec.activity_part() });
                    }
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
                _ => match store::open_shared(&stored, None, &self.reader()).and_then(|o| Ok((o.body::<ListRecord>()?, o))) {
                    Ok((rec, o)) if self.ids.list(&self.ids.canonical_project(&rec.list.project), &rec.list.key) == id => {
                        let (who, _) = self.who(&o.signer);
                        v.lists.push(Listed { who, record: rec });
                    }
                    Ok(_) => v.refused.push(refuse("it holds another list than its id names".into())),
                    Err(e) => v.refused.push(refuse(e.to_string())),
                },
            }
        }
        Ok(v)
    }
}

/// This person's unfinished lists of `p`'s origins moved from their own
/// store into the project's (D28, R-PRJ-22): each put under its
/// project-scoped id, then its personal copy removed, so none is left.
/// Finished lists stay personal, and so does one whose id another
/// reader's list holds. How many moved.
pub fn adopt(w: &Workspace, p: &Project, project: &ProjectStore, personal: &shared_lists::Shared) -> Result<usize, Refused> {
    let mut moved = 0;
    let held = project.snapshot()?;
    for mine in personal.lists(None).map_err(|e| refused("registry", e))? {
        let l = &mine.record.list;
        if l.state.is_finished() || w.tag(&l.project).is_none_or(|t| !p.tags.contains(&t)) {
            continue;
        }
        let at = project.ids.list(&project.ids.canonical_project(&l.project), &l.key).to_string();
        // Put only where nothing is: a list there already is this person's
        // from a move that stopped before its personal copy went, or another
        // reader's of the same key, which is never written over.
        let there = match held.iter().find(|r| r.id == at) {
            Some(r) if !r.sealed.is_empty() => Ok(match project.written_by_me(r) {
                // Changed here while it went to the person's store (publish
                // off, the project not reached): the newer copy wins.
                Some(theirs) if theirs != mine.record && mine.record.list.updated_at.parse::<jiff::Timestamp>().ok() > theirs.list.updated_at.parse::<jiff::Timestamp>().ok() => match project.put_list(&mine.record) {
                    Ok(_) => true,
                    Err(e) => {
                        eprintln!("gruntas: your list {} could not move into the shared project yet ({e})", l.key);
                        continue;
                    }
                },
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
                eprintln!("gruntas: your list {} could not move into the shared project yet ({e})", l.key);
                continue;
            }
        };
        if !there {
            eprintln!("gruntas: your list {} stays personal: another reader of the project holds a list of that name", l.key);
            continue;
        }
        match personal.remove_at(&mine.id, mine.version) {
            Ok(()) => moved += 1,
            Err(e) => eprintln!("gruntas: your list {} moved into the shared project; its personal copy goes next time ({e})", l.key),
        }
    }
    Ok(moved)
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
}

impl Prefs {
    fn path(home: &Path) -> PathBuf {
        home.join(PREFS)
    }

    pub fn load(home: &Path) -> Prefs {
        std::fs::read(Self::path(home)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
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
    let people = if readers == 1 { "1 person".to_owned() } else { format!("{readers} people") };
    format!("{alias} is shared with {workspace_name}: your agents' status here is visible to {people}. Keep this machine's work private: gruntas project publish off")
}

/// The publishing notice given once per machine and project: queued the
/// first time, for the next interactive command to show (`take_notices`);
/// never again here, nor while this machine publishes nothing to it.
/// Whether it was queued now.
pub fn notice(home: &Path, project: &str, alias: &str, workspace_name: &str, readers: usize) -> bool {
    let mut prefs = Prefs::load(home);
    if prefs.noticed.iter().any(|p| p == project) || !prefs.publishing(project) {
        return false;
    }
    prefs.noticed.push(project.to_owned());
    prefs.pending.push(notice_line(alias, workspace_name, readers));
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

// ------------------------------------------------- the process's scopes

/// What a process needs to open its person's shared projects.
pub struct Opener {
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
        Me { api: &self.api, chain: &self.chain, epoch: self.epoch, device: self.device, signing: &self.signing, keys: &self.keys, user: self.user.clone(), name: String::new(), home: &self.home }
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

/// How a process opens what its shared projects need: blocking.
pub type OpenScopes = Box<dyn Fn() -> Result<(Opener, Arc<shared_lists::Shared>), String> + Send + Sync>;

struct Installed {
    open: OpenScopes,
    held: Mutex<Option<(Instant, Arc<Scopes>)>>,
}

/// The shared projects a process writes to, as `Scopes::open` found them.
pub struct Scopes {
    workspace: Option<Workspace>,
    pub scoped: Vec<Arc<Scoped>>,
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
    let _ = INSTALLED.set(Installed { open, held: Mutex::new(None) });
}

fn installed() -> Option<Arc<Scopes>> {
    let s = INSTALLED.get()?;
    let mut h = s.held.lock().unwrap_or_else(|e| e.into_inner());
    // A view that failed to open is kept a short while only, so a list
    // write in a shared project goes to its own store again soon.
    if let Some((at, held)) = h.as_ref()
        && at.elapsed() < if held.workspace.is_some() { SCOPES_FOR } else { RETRY_AFTER }
    {
        return Some(held.clone());
    }
    let fresh = Arc::new(match (s.open)() {
        Ok((o, personal)) => Scopes::open(&o, &personal),
        Err(_) => Scopes { workspace: None, scoped: Vec::new() },
    });
    *h = Some((Instant::now(), fresh.clone()));
    Some(fresh)
}

impl Scopes {
    /// The shared projects `o`'s machine writes to: every one shared in
    /// its key's workspace whose keys open here, but those it publishes
    /// nothing to (D30). The person's unfinished lists of each move in as
    /// it is opened (D28).
    pub fn open(o: &Opener, personal: &Arc<shared_lists::Shared>) -> Scopes {
        let me = o.me();
        let Ok(w) = read(&me, &o.device_key, &o.workspace) else { return Scopes { workspace: None, scoped: Vec::new() } };
        // An admin's machine hands the key to whoever joined, or added a
        // machine, since it last did.
        let _ = wrap_missing(&me, &w);
        let prefs = Prefs::load(&o.home);
        let scoped = w
            .projects()
            .into_iter()
            .filter(|p| prefs.publishing(&p.hex()))
            .filter(|p| p.tags.iter().all(|t| bound_elsewhere(&prefs, &w, t).is_none()))
            .map(|p| {
                let store = ProjectStore::open(&me, &w, &p);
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
        Scopes { workspace: Some(w), scoped }
    }

    /// The shared project `origin`'s work is written to, if any: none once
    /// this machine publishes nothing to it, or binds `origin` to another
    /// workspace (D24, D30), read at each call so a change made by another
    /// process holds at once.
    pub fn find(&self, origin: &str) -> Option<Arc<Scoped>> {
        let w = self.workspace.as_ref()?;
        let tag = w.tag(origin)?;
        let s = self.scoped.iter().find(|s| s.project.tags.contains(&tag))?;
        let prefs = Prefs::load(&s.home);
        (prefs.publishing(&s.project.hex()) && prefs.bound(origin).is_none_or(|ws| ws == w.ws())).then(|| s.clone())
    }

    /// A session's status line withdrawn from its shared project: it left
    /// this machine's board.
    pub fn withdraw(&self, task: &Task) -> Result<(), Refused> {
        let Some(origin) = task.metadata.gruntas.project.as_ref().map(|f| f.value.clone()) else { return Ok(()) };
        // Withdrawn even after `publish off`: what was published goes.
        let Some(tag) = self.workspace.as_ref().and_then(|w| w.tag(&origin)) else { return Ok(()) };
        match self.scoped.iter().find(|s| s.project.tags.contains(&tag)) {
            Some(s) => s.store.remove_status(&task.id),
            None => Ok(()),
        }
    }

    /// A session's status line mirrored to its shared project's store,
    /// when its project is one of these; the publishing notice queued the
    /// first time (D30).
    pub fn mirror(&self, record: &SessionRecord) -> Result<(), Refused> {
        let Some(origin) = record.task.metadata.gruntas.project.as_ref().map(|f| f.value.clone()) else { return Ok(()) };
        let Some(s) = self.find(&origin) else { return Ok(()) };
        notice(&s.home, &s.project.hex(), &s.alias, &s.workspace_name, s.others);
        s.store.put_status(record)
    }
}

/// The shared project this process writes `origin`'s work to, if any: one
/// shared in its workspace, which this machine publishes to.
pub fn scope_for(origin: &str) -> Option<Arc<Scoped>> {
    installed()?.find(origin)
}

/// Every shared project this process writes to.
pub fn scopes() -> Vec<Arc<Scoped>> {
    installed().map(|h| h.scoped.clone()).unwrap_or_default()
}

/// The workspace `origin`, tagged `tag` in `w`, is bound to on this
/// machine instead of `w`'s, if any.
fn bound_elsewhere<'a>(prefs: &'a Prefs, w: &Workspace, tag: &[u8; 32]) -> Option<&'a str> {
    prefs.here.iter().find(|(o, ws)| *ws != w.ws() && w.tag(o).as_ref() == Some(tag)).map(|(_, ws)| ws.as_str())
}

/// A session's status line withdrawn from its shared project's store, when
/// it left this machine's board; best effort.
pub fn withdraw_status(task: &Task) {
    if let Some(scopes) = installed() {
        let _ = scopes.withdraw(task);
    }
}

/// A session's status line mirrored to its shared project's store, when
/// its project is one this machine publishes to; best effort, said once.
pub fn mirror_status(record: &SessionRecord) {
    let Some(scopes) = installed() else { return };
    if let Err(e) = scopes.mirror(record) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| eprintln!("gruntas: a status line could not be published to the shared project ({e})"));
    }
}
