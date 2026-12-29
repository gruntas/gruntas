//! A shared machine's announcement to its teammates, and teammates'
//! machines as placement reads them (the clusters spec, R-CLU-10, R-CLU-17,
//! R-CLU-18; CL05's decision: a second announcement, sealed to each person
//! on the machine's pinned people list who shares a cluster with it).
//!
//! **Publishing.** A machine in a cluster seals its teammates' copy
//! (`Announcement::for_teammates`) to every device on the device lists of
//! the people its pinned people list puts in a cluster with it — everyone
//! for `default`, a named cluster's people for a named one — each list
//! verified from its own entry 0 and held to the root the people list pins
//! (`people::member_chain`). It is signed by the machine, so the registry
//! can neither read it nor write one (`presence::seal_for_teammates`). One
//! copy per workspace, put beside the owner's own announcement with its TTL
//! (`gruntas_api` `put_teammate_presence`).
//!
//! **Reading.** A delegator reads the workspace's copies, keeps those from
//! a device on the verified device list of a person its own pinned people
//! list names, that open on this device, and that name a cluster both are
//! in; each becomes a placement `Candidate` with its `Teammate`.

use super::people::{self, Me, State};
use super::placement::{Candidate, Teammate};
use gruntas_api::Client;
use gruntas_client::device_chain::{Chain, Kind};
use gruntas_client::e2e::{self, DeviceId, DeviceKey, DevicePublic, SigningKey};
use gruntas_client::people_list::{PeopleList, DEFAULT_CLUSTER};
use gruntas_client::presence::{self, Announcement, ClusterRef};

/// Whether `root` is in `cluster` by `l`: everyone on the list is in
/// `default`, a named cluster's people in a named one.
pub fn in_cluster(l: &PeopleList, root: &[u8; 32], cluster: &str) -> bool {
    l.person(root).is_some() && (cluster == DEFAULT_CLUSTER || l.in_cluster(root, cluster))
}

/// The devices a machine of `owner` in `clusters` (of `l`'s workspace)
/// seals its teammates' copy to: every device but a recovery kit of each
/// other person in one of those clusters, from their device list as the
/// registry serves it, verified and held to the root the list pins, its
/// floor for them, and the newest head of theirs this machine (`home`) has
/// verified. A person whose list does not verify gets none.
pub fn recipients(api: &Client, home: &std::path::Path, l: &PeopleList, owner: &[u8; 32], clusters: &[ClusterRef]) -> Vec<DevicePublic> {
    let ws = l.workspace();
    let mut to = Vec::new();
    for p in l.people() {
        // Both in it by the pinned list: the owner's own word that the
        // machine is in a cluster is not enough once the list says otherwise.
        if p.root == *owner || !clusters.iter().any(|c| c.workspace == ws && in_cluster(l, owner, &c.cluster) && in_cluster(l, &p.root, &c.cluster)) {
            continue;
        }
        // Never a cut below the list's floor for them: it could bring back a
        // device they removed since (as `teammate::member` holds requests).
        let Some(chain) = people::member_chain(api, ws, &p.user).filter(|c| c.root() == p.root && c.head().seq >= p.device_seq && super::teammates::seen_head(home, c).is_ok()) else { continue };
        to.extend(chain.devices().iter().filter(|d| d.kind != Kind::Recovery).map(|d| d.device));
    }
    to.truncate(gruntas_client::e2e::MAX_DEVICE_RECIPIENTS);
    to
}

/// Seals `copy` to `to` and publishes it for `ws`, for `ttl` seconds.
pub fn publish(api: &Client, ws: &str, copy: &Announcement, device: &DeviceId, signing: &SigningKey, to: &[DevicePublic], ttl: u64) -> Result<(), String> {
    let sealed = presence::seal_for_teammates(copy, device, signing, to)?;
    api.put_teammate_presence(ws, &sealed, ttl).map_err(|e| super::announce::words(&e))
}

/// The teammates' machines of `ws` this device can see, and the people list
/// they were judged by: none when the person has not joined the list.
pub struct Read {
    pub list: Option<PeopleList>,
    pub machines: Vec<Candidate>,
    /// Why a copy was not taken, by device, for the curious.
    pub unopened: usize,
}

/// How long a workspace this person has no teammate in is taken to still
/// have none: placement reads its teammates' machines every few seconds, and
/// a person working alone has none to find. A teammate who joins is seen
/// within it; once there is one, every read is live.
const ALONE_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// The registry, the workspace and the person's root.
type AloneKey = (String, String, String);
type Alone = std::collections::HashMap<AloneKey, (std::time::Instant, Option<PeopleList>)>;
static ALONE: std::sync::LazyLock<std::sync::Mutex<Alone>> = std::sync::LazyLock::new(Default::default);

/// The list `key`'s person was last found alone on (none: no list joined),
/// while that still counts. Never in a debug build's test, which has a
/// teammate join at once, unless it sets `GRUNTAS_TEST_ALONE`.
fn alone(key: &AloneKey) -> Option<Option<PeopleList>> {
    if cfg!(debug_assertions) && std::env::var_os("GRUNTAS_TEST_ALONE").is_none() {
        return None;
    }
    let held = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    held.get(key).filter(|(at, _)| at.elapsed() < ALONE_FOR).map(|(_, l)| l.clone())
}

fn keep_alone(key: AloneKey, list: Option<PeopleList>) {
    ALONE.lock().unwrap_or_else(|e| e.into_inner()).insert(key, (std::time::Instant::now(), list));
}

/// `ws`'s teammates' machines, as `me` (holding `device_key`) reads them.
/// `workspace_name` is what lines call the workspace.
pub fn read(me: &Me, device_key: &DeviceKey, ws: &str, workspace_name: &str) -> Result<Read, String> {
    let mine = me.chain.root();
    let key = (me.api.base_url.clone(), ws.to_string(), e2e::hex(&mine));
    if let Some(list) = alone(&key) {
        return Ok(Read { list, machines: Vec::new(), unopened: 0 });
    }
    let l = match people::read(me, ws).map_err(|e| e.message)? {
        State::Pinned(l) => l,
        State::NoList | State::NotJoined => {
            keep_alone(key, None);
            return Ok(Read { list: None, machines: Vec::new(), unopened: 0 });
        }
    };
    // Nobody else on it: no copy would be opened, so none is asked for.
    if l.people().iter().all(|p| p.root == mine) {
        keep_alone(key, Some(l.clone()));
        return Ok(Read { list: Some(l), machines: Vec::new(), unopened: 0 });
    }
    let served = match me.api.teammate_presences(ws) {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(super::announce::words(&e)),
    };
    let mut chains: Vec<(String, Chain)> = Vec::new();
    let (mut machines, mut unopened) = (Vec::new(), 0);
    for p in served {
        let Some(person) = l.people().iter().find(|x| x.user == p.user && x.root != mine) else { continue };
        let Some(device) = DeviceId::parse(&p.device) else { continue };
        let chain = match chains.iter().find(|(u, _)| *u == p.user) {
            Some((_, c)) => c.clone(),
            None => {
                // Held to the root the list pins, to its floor for them, and
                // to the newest head of theirs this device has verified: a
                // cut of their list could bring back a device they removed.
                let Some(c) = people::member_chain(me.api, ws, &p.user).filter(|c| c.root() == person.root && c.head().seq >= person.device_seq && super::teammates::seen_head(me.home, c).is_ok()) else {
                    unopened += 1;
                    continue;
                };
                chains.push((p.user.clone(), c.clone()));
                c
            }
        };
        let Ok(mut a) = presence::open_from_teammate(&p.sealed, &device, &chain, device_key) else {
            unopened += 1;
            continue;
        };
        // A copy is for one workspace: one listed under another (a registry
        // moving it) is refused, as is a device listed twice.
        if a.teammates.as_ref().is_some_and(|t| t.clusters.iter().any(|c| c.workspace != ws)) || machines.iter().any(|m: &Candidate| m.announcement.device == a.device) {
            unopened += 1;
            continue;
        }
        // Only the clusters of this workspace both people are in.
        if let Some(t) = a.teammates.as_mut() {
            t.clusters.retain(|c| c.workspace == ws && in_cluster(&l, &mine, &c.cluster) && in_cluster(&l, &person.root, &c.cluster));
            if t.clusters.is_empty() {
                continue;
            }
        }
        let teammate = Teammate { owner: person.name.clone(), user: p.user.clone(), root: person.root, device_seq: person.device_seq, workspace: ws.to_string(), workspace_name: workspace_name.to_string(), counted: false };
        machines.push(Candidate { announcement: a, online: p.online, here: false, placed_recently: 0, teammate: Some(teammate), chain_name: None });
    }
    Ok(Read { list: Some(l), machines, unopened })
}

/// The clusters of `l`'s workspace the person `root` can use, by workspace
/// and name: `default`, and each named cluster the list puts them in.
pub fn clusters_of(l: &PeopleList, root: &[u8; 32]) -> Vec<(String, String)> {
    let ws = l.workspace().to_string();
    let mut out = vec![(ws.clone(), DEFAULT_CLUSTER.to_string())];
    out.extend(l.clusters().iter().filter(|c| c.people.contains(root)).map(|c| (ws.clone(), c.name.clone())));
    out
}

/// The `cluster` committed in the repository's `.gruntas/config.json`
/// around `cwd` (D20): read as data, never run, and only when it names a
/// cluster as one is spelled.
pub fn repo_cluster(cwd: &std::path::Path) -> Option<String> {
    let out = gruntas_api::git::query(cwd).ok()?.args(["rev-parse", "--show-toplevel"]).output().ok().filter(|o| o.status.success())?;
    let root = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let text = std::fs::read_to_string(root.join(".gruntas/config.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let c = v.get("cluster")?.as_str()?.trim();
    (c == DEFAULT_CLUSTER || gruntas_client::people_list::check_cluster(c).is_ok()).then(|| c.to_string())
}

/// The cluster attached to the project of the repository around `cwd`
/// (the projects spec, D22, R-PRJ-18), from its Project record: the
/// store's when `shared` reaches it, else as kept in the daemon's
/// directory `dir`. Read only: the record holding the directory's origin,
/// or the one this machine last saw it under (a rename not reconciled
/// yet, which the next command settles). None outside a project, for a
/// project with none, and in a teammate's task's worktree, whose files are
/// not the person's word.
pub fn project_cluster(dir: &std::path::Path, shared: Option<&super::shared_lists::Shared>, cwd: &std::path::Path) -> Option<super::placement::ProjectCluster> {
    if crate::worktree::in_apart(cwd) {
        return None;
    }
    let resolution = gruntas_client::project::resolve(cwd);
    let key = resolution.key()?;
    let seen = resolution.project().and_then(|p| super::projects::seen(dir, &p.common_dir));
    let records = super::projects::records(dir, shared);
    let holds = |origin: &str| records.iter().find(|k| k.record.origins().any(|o| o == origin));
    let kept = holds(&key).or_else(|| seen.as_deref().and_then(holds))?;
    super::placement::ProjectCluster::of(&kept.record.alias, kept.record.cluster.as_deref()?)
}

/// What placing from `cwd` is held to, and the teammates' machines it may
/// place on, for the workspace `api`'s key belongs to (D21): none when
/// anything that needs is missing — the person reads as in no workspace.
pub fn team(api: &Client, chain: &Chain, keys: &gruntas_client::user_key::UserKeys, device: DeviceId, home: &std::path::Path, cwd: &std::path::Path, strict: bool) -> (super::placement::Team, Vec<Candidate>) {
    let now = jiff::Timestamp::now().as_second().max(0) as u64;
    let mut t = super::placement::Team { cluster: repo_cluster(cwd), strict, now, ..Default::default() };
    let store = gruntas_client::keystore::Keystore::new(home);
    let (Ok(key), Ok(signing), Ok(device_key)) = (api.verify_key(), store.signing_key(), store.device_key()) else { return (t, Vec::new()) };
    if key.workspace.is_empty() {
        return (t, Vec::new());
    }
    let me = Me { api, chain, epoch: 0, device, signing: &signing, keys, user: key.user_id.clone(), name: String::new(), home };
    // The key's workspace (D21), then every other one this person pins, so
    // `cluster:<workspace>/<name>` reaches it and an unqualified name in
    // two is refused (R-CLU-17). Unpinned placement stays in the first.
    let mut workspaces = vec![key.workspace.clone()];
    workspaces.extend(people::workspaces(&me).into_iter().filter(|w| *w != key.workspace));
    let mut machines = Vec::new();
    for ws in workspaces {
        let name = if ws == key.workspace && !key.workspace_name.is_empty() { key.workspace_name.clone() } else { ws.clone() };
        let Ok(r) = read(&me, &device_key, &ws, &name) else { continue };
        if let Some(l) = &r.list {
            t.clusters.extend(clusters_of(l, &chain.root()));
            if ws == key.workspace {
                t.workspace = Some(ws.clone());
            }
        }
        machines.extend(r.machines);
    }
    limited(&mut t, &mut machines, key.machine_limit.as_ref());
    (t, machines)
}

/// The person's machine limit and 30-day set, as the registry's key
/// self-check gives them, put where placement reads them (D17, R-CLU-18,
/// R-CLU-23): the limit and how many machines count now, and which
/// teammates' machines already count. A registry that does not say leaves
/// both unset, and its lease is then the only fence.
pub fn limited(t: &mut super::placement::Team, machines: &mut [Candidate], said: Option<&gruntas_api::MachineLimit>) {
    let Some(m) = said else { return };
    t.limit = m.limit.map(|n| (n, u32::try_from(m.counted.len()).unwrap_or(u32::MAX)));
    for c in machines {
        if let Some(tm) = c.teammate.as_mut() {
            tm.counted = m.counts(&c.announcement.device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person found alone in a workspace is taken to be for `ALONE_FOR`,
    /// in that workspace only.
    #[test]
    fn a_workspace_without_teammates_is_not_read_again_at_once() {
        unsafe { std::env::set_var("GRUNTAS_TEST_ALONE", "1") };
        let key = |ws: &str| ("http://127.0.0.1:9/v1".to_string(), ws.to_string(), "root".to_string());
        assert!(alone(&key("acme")).is_none());
        keep_alone(key("acme"), None);
        assert_eq!(alone(&key("acme")), Some(None));
        assert!(alone(&key("other")).is_none());
    }
}
